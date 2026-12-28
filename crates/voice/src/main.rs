//! `unimatrix-voice --serve <backbone> <decoder> [--data-dir <dir>]`:
//! loads NeuTTS Mini 1 once and stays running, answering speech requests over
//! stdin/stdout with `UMV1` frames so the Bridge Service speaks with low latency
//! and isolated native memory.
//!
//! `unimatrix-voice encode <backbone> <decoder> <encoder> <wav> <out_mtv> <lang> <transcript> [--data-dir <dir>]`:
//! clones one 24 kHz mono 16-bit WAV recording into a `.mtv` voice file via
//! `neutts_voice_create_ex`, prints `{"warnings":[...],"warning_bits":N}` to
//! stdout, and exits so the voice encoder's memory is released immediately.

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ffi::OsString,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use unimatrix_voice::Synthesized;

/// Each answer on stdout starts with these bytes, then kind (1 byte), body length (u32 LE), and body.
const FRAME: &[u8; 4] = b"UMV1";
const SPOKEN: u8 = 0;
const FAILED: u8 = 1;
const READY: u8 = 2;
const OK: u8 = 3;
const CUT: u8 = 4;
const NOTHING: u8 = 5;

/// Each request on stdin starts with kind (1 byte), body length (u32 LE), and body.
const SPEAK: u8 = 0;
const EVICT: u8 = 1;

const MAX_REQUEST_BYTES: usize = 1024 * 1024;

#[derive(Debug, Deserialize, Serialize, PartialEq)]
struct SpeakRequest {
    text: String,
    #[serde(default = "default_lang")]
    lang: String,
    voice_id: String,
    voice_path: PathBuf,
    transcript: String,
    #[serde(default = "default_lang")]
    voice_lang: String,
    #[serde(default)]
    seed: u64,
}

fn default_lang() -> String {
    "en".to_string()
}

#[derive(Debug, Serialize)]
struct EncodeResult {
    warnings: Vec<&'static str>,
    warning_bits: u32,
}

struct CachedVoice {
    path: PathBuf,
    mtime: Option<SystemTime>,
    transcript: String,
    voice_lang: String,
    voice: unimatrix_voice::Voice,
}

struct Server {
    model: unimatrix_voice::Model,
    voices: HashMap<String, CachedVoice>,
}

impl Server {
    fn open(backbone: &Path, decoder: &Path, data_dir: Option<&Path>) -> Result<Self> {
        let model = unimatrix_voice::Model::open(backbone, decoder, data_dir)?;
        Ok(Self { model, voices: HashMap::new() })
    }

    fn speak(&mut self, req: &SpeakRequest) -> Result<Synthesized> {
        let mtime = std::fs::metadata(&req.voice_path).and_then(|m| m.modified()).ok();
        let needs_load = match self.voices.get(&req.voice_id) {
            Some(cached) => {
                cached.path != req.voice_path
                    || cached.mtime != mtime
                    || cached.transcript != req.transcript
                    || cached.voice_lang != req.voice_lang
            }
            None => true,
        };
        if needs_load {
            // Drop any previous handle before opening the replacement.
            self.voices.remove(&req.voice_id);
            let voice = self.model.open_voice(&req.voice_path, &req.transcript, &req.voice_lang)?;
            self.voices.insert(
                req.voice_id.clone(),
                CachedVoice {
                    path: req.voice_path.clone(),
                    mtime,
                    transcript: req.transcript.clone(),
                    voice_lang: req.voice_lang.clone(),
                    voice,
                },
            );
        }
        let cached = self.voices.get(&req.voice_id).expect("voice was just inserted");
        self.model.synthesize(&cached.voice, &req.text, &req.lang, req.seed)
    }

    fn evict(&mut self, voice_id: &str) {
        self.voices.remove(voice_id);
    }
}

struct EncodeArgs {
    backbone: PathBuf,
    decoder: PathBuf,
    encoder: PathBuf,
    wav: PathBuf,
    out_mtv: PathBuf,
    lang: String,
    transcript: String,
    data_dir: Option<PathBuf>,
}

fn main() {
    std::env::set_var("NEUTTS_TELEMETRY", "0");
    std::env::set_var("DO_NOT_TRACK", "1");
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_ansi(false).with_env_filter("warn").init();

    #[cfg(target_arch = "x86_64")]
    if !std::is_x86_feature_detected!("avx2") {
        eprintln!("This computer's processor does not support AVX2, which the speaking voice needs.");
        std::process::exit(1);
    }

    if let Err(error) = run(std::env::args_os().skip(1).collect()) {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}

fn run(raw_args: Vec<OsString>) -> Result<()> {
    let mut data_dir: Option<PathBuf> = None;
    let mut positional: Vec<OsString> = Vec::new();
    let mut serve_flag = false;

    let mut iter = raw_args.into_iter();
    while let Some(arg) = iter.next() {
        if arg == "--data-dir" {
            let val = iter.next().ok_or_else(|| anyhow!("--data-dir requires a folder."))?;
            data_dir = Some(PathBuf::from(val));
        } else if arg == "--serve" {
            serve_flag = true;
        } else {
            positional.push(arg);
        }
    }

    if serve_flag {
        if positional.len() != 2 {
            anyhow::bail!("usage: unimatrix-voice --serve <backbone> <decoder> [--data-dir <dir>]");
        }
        return serve(Path::new(&positional[0]), Path::new(&positional[1]), data_dir.as_deref());
    }

    if positional.first().is_some_and(|a| a == "encode") {
        if positional.len() != 8 {
            anyhow::bail!(
                "usage: unimatrix-voice encode <backbone> <decoder> <encoder> <wav> <out_mtv> <lang> <transcript> [--data-dir <dir>]"
            );
        }
        let lang = positional[6].to_str().ok_or_else(|| anyhow!("The language is not valid UTF-8."))?.to_string();
        let transcript = positional[7].to_str().ok_or_else(|| anyhow!("The transcript is not valid UTF-8."))?.to_string();
        return encode(EncodeArgs {
            backbone: PathBuf::from(&positional[1]),
            decoder: PathBuf::from(&positional[2]),
            encoder: PathBuf::from(&positional[3]),
            wav: PathBuf::from(&positional[4]),
            out_mtv: PathBuf::from(&positional[5]),
            lang,
            transcript,
            data_dir,
        });
    }

    anyhow::bail!(
        "usage:\n  unimatrix-voice --serve <backbone> <decoder> [--data-dir <dir>]\n  unimatrix-voice encode <backbone> <decoder> <encoder> <wav> <out_mtv> <lang> <transcript> [--data-dir <dir>]"
    );
}

fn serve(backbone: &Path, decoder: &Path, data_dir: Option<&Path>) -> Result<()> {
    let mut server = Server::open(backbone, decoder, data_dir)?;
    let (mut input, mut output) = (std::io::stdin().lock(), std::io::stdout().lock());
    write_answer(&mut output, READY, b"")?;

    while let Some((kind, body)) = read_request(&mut input)? {
        match kind {
            SPEAK => {
                let parsed: Result<SpeakRequest> = serde_json::from_slice(&body).context("The speak request is not valid JSON.");
                match parsed.and_then(|req| server.speak(&req)) {
                    Ok(Synthesized::Audio(samples)) => {
                        let mut pcm = Vec::with_capacity(samples.len() * 4);
                        for sample in samples {
                            pcm.extend_from_slice(&sample.to_le_bytes());
                        }
                        write_answer(&mut output, SPOKEN, &pcm)?;
                    }
                    Ok(Synthesized::Cut) => write_answer(&mut output, CUT, b"")?,
                    Ok(Synthesized::Nothing) => write_answer(&mut output, NOTHING, b"")?,
                    Err(error) => write_answer(&mut output, FAILED, format!("{error:#}").as_bytes())?,
                }
            }
            EVICT => match std::str::from_utf8(&body) {
                Ok(voice_id) => {
                    server.evict(voice_id);
                    write_answer(&mut output, OK, b"")?;
                }
                Err(error) => write_answer(&mut output, FAILED, format!("The voice ID is not valid UTF-8: {error}.").as_bytes())?,
            },
            other => anyhow::bail!("The voice helper received an unknown request kind ({other})."),
        }
    }
    Ok(())
}

fn encode(args: EncodeArgs) -> Result<()> {
    let samples = unimatrix_voice::read_wav(&args.wav)?;
    let mut model = unimatrix_voice::Model::open(&args.backbone, &args.decoder, args.data_dir.as_deref())?;
    let warning_bits = model.create_voice(
        &args.encoder,
        &samples,
        unimatrix_voice::SAMPLE_RATE,
        &args.transcript,
        &args.lang,
        &args.out_mtv,
    )?;
    let result = EncodeResult { warnings: unimatrix_voice::decode_warnings(warning_bits), warning_bits };
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, &result)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
fn write_request(output: &mut impl Write, kind: u8, body: &[u8]) -> std::io::Result<()> {
    output.write_all(&[kind])?;
    output.write_all(&(body.len() as u32).to_le_bytes())?;
    output.write_all(body)?;
    output.flush()
}

fn read_request(input: &mut impl Read) -> Result<Option<(u8, Vec<u8>)>> {
    let mut kind = [0u8; 1];
    match input.read_exact(&mut kind) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let mut length = [0u8; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    anyhow::ensure!(length <= MAX_REQUEST_BYTES, "The voice request of {length} bytes is too large.");
    let mut body = vec![0u8; length];
    input.read_exact(&mut body)?;
    Ok(Some((kind[0], body)))
}

fn write_answer(output: &mut impl Write, kind: u8, body: &[u8]) -> std::io::Result<()> {
    output.write_all(FRAME)?;
    output.write_all(&[kind])?;
    output.write_all(&(body.len() as u32).to_le_bytes())?;
    output.write_all(body)?;
    output.flush()
}

#[cfg(test)]
fn read_answer(input: &mut impl Read) -> Result<(u8, Vec<u8>)> {
    let mut magic = [0u8; 4];
    input.read_exact(&mut magic)?;
    anyhow::ensure!(&magic == FRAME, "unexpected frame header {:?}", magic);
    let mut kind = [0u8; 1];
    input.read_exact(&mut kind)?;
    let mut length = [0u8; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    let mut body = vec![0u8; length];
    input.read_exact(&mut body)?;
    Ok((kind[0], body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frames_round_trip_as_the_bridge_reads_and_writes_them() {
        let mut answers = Vec::new();
        write_answer(&mut answers, READY, b"").unwrap();
        let samples: Vec<u8> = [0.25f32, -0.5f32].into_iter().flat_map(f32::to_le_bytes).collect();
        write_answer(&mut answers, SPOKEN, &samples).unwrap();
        write_answer(&mut answers, OK, b"").unwrap();
        write_answer(&mut answers, CUT, b"").unwrap();
        write_answer(&mut answers, NOTHING, b"").unwrap();
        write_answer(&mut answers, FAILED, b"voice missing").unwrap();

        let mut cursor = Cursor::new(answers);
        assert_eq!(read_answer(&mut cursor).unwrap(), (READY, Vec::new()));
        assert_eq!(read_answer(&mut cursor).unwrap(), (SPOKEN, samples));
        assert_eq!(read_answer(&mut cursor).unwrap(), (OK, Vec::new()));
        assert_eq!(read_answer(&mut cursor).unwrap(), (CUT, Vec::new()));
        assert_eq!(read_answer(&mut cursor).unwrap(), (NOTHING, Vec::new()));
        assert_eq!(read_answer(&mut cursor).unwrap(), (FAILED, b"voice missing".to_vec()));

        let req = SpeakRequest {
            text: "The build is green.".into(),
            lang: "en".into(),
            voice_id: "default".into(),
            voice_path: PathBuf::from("voice.mtv"),
            transcript: "Reference line.".into(),
            voice_lang: "en".into(),
            seed: 42,
        };
        let mut requests = Vec::new();
        let encoded = serde_json::to_vec(&req).unwrap();
        write_request(&mut requests, SPEAK, &encoded).unwrap();
        write_request(&mut requests, EVICT, b"custom-1").unwrap();

        let mut cursor = Cursor::new(requests);
        let (kind, body) = read_request(&mut cursor).unwrap().unwrap();
        assert_eq!(kind, SPEAK);
        assert_eq!(serde_json::from_slice::<SpeakRequest>(&body).unwrap(), req);
        assert_eq!(read_request(&mut cursor).unwrap(), Some((EVICT, b"custom-1".to_vec())));
        assert_eq!(read_request(&mut cursor).unwrap(), None);
    }
}
