//! `unimatrix-speech <model>`: reads a recording of 16 kHz mono 16-bit
//! little-endian samples on stdin and writes what was said to stdout.
//!
//! `unimatrix-speech <model> --serve`: loads the model once and stays running, as the
//! Bridge Service keeps it, so a recording is heard without waiting for the model. It
//! answers "ready" once the model is loaded, then hears one recording after another
//! until stdin closes. Each recording comes in as how it is wanted (one byte: `PLAIN` or
//! `WITH_TIMES`), its length in bytes (4 bytes, little-endian) and then its samples. Each
//! answer goes out as `FRAME`, its kind (one byte), the length of its body (4 bytes,
//! little-endian) and the body: the words, the engine's JSON with the time of each word,
//! or why they could not be heard. `bridge/core/src/speech.rs` reads them.
use std::{
    io::{Read, Write},
    path::Path,
};

/// Each answer starts with these bytes, so anything else on stdout is noticed rather than read as words.
const FRAME: &[u8; 4] = b"UMS1";
const HEARD: u8 = 0;
const FAILED: u8 = 1;
const READY: u8 = 2;
/// The words and when each was said, for a recording that asked `WITH_TIMES`.
const TIMED: u8 = 3;
/// How a recording is wanted: its words alone, or also when each was said.
const PLAIN: u8 = 0;
const WITH_TIMES: u8 = 1;
/// Longer than the five minutes a message may hold, so a length past it is a fault.
const MAX_RECORDING_BYTES: usize = 16 * 1024 * 1024;

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_ansi(false).with_env_filter("warn").init();
    let mut args = std::env::args_os().skip(1);
    let model = args.next().ok_or_else(|| anyhow::anyhow!("usage: unimatrix-speech <model> [--serve]"))?;
    if args.next().is_some_and(|arg| arg == "--serve") {
        return serve(model.as_ref());
    }
    let mut recording = Vec::new();
    std::io::stdin().read_to_end(&mut recording)?;
    let text = unimatrix_speech::Transcriber::load(model.as_ref())?.transcribe(&unimatrix_speech::samples(&recording))?;
    std::io::stdout().write_all(text.as_bytes())?;
    Ok(())
}

fn serve(model: &Path) -> anyhow::Result<()> {
    let transcriber = unimatrix_speech::Transcriber::load(model)?;
    let (mut input, mut output) = (std::io::stdin().lock(), std::io::stdout().lock());
    answer(&mut output, READY, b"")?;
    loop {
        let mut wanted = [0u8; 1];
        match input.read_exact(&mut wanted) {
            Ok(()) => {}
            // The Bridge Service closed it: nothing more to hear.
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        let [wanted] = wanted;
        anyhow::ensure!(matches!(wanted, PLAIN | WITH_TIMES), "a recording asked for in an unknown way ({wanted})");
        let mut length = [0u8; 4];
        input.read_exact(&mut length)?;
        let length = u32::from_le_bytes(length) as usize;
        anyhow::ensure!(length <= MAX_RECORDING_BYTES, "a recording of {length} bytes is longer than any message");
        let mut recording = vec![0u8; length];
        input.read_exact(&mut recording)?;
        let samples = unimatrix_speech::samples(&recording);
        let (kind, heard) = if wanted == WITH_TIMES { (TIMED, transcriber.hear(&samples)) } else { (HEARD, transcriber.transcribe(&samples)) };
        match heard {
            Ok(text) => answer(&mut output, kind, text.as_bytes())?,
            Err(error) => answer(&mut output, FAILED, format!("{error:#}").as_bytes())?,
        }
    }
}

fn answer(output: &mut impl Write, kind: u8, body: &[u8]) -> std::io::Result<()> {
    output.write_all(FRAME)?;
    output.write_all(&[kind])?;
    output.write_all(&(body.len() as u32).to_le_bytes())?;
    output.write_all(body)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_framed_as_the_bridge_reads_it() {
        let mut out = Vec::new();
        answer(&mut out, HEARD, b"Hello.").unwrap();
        assert_eq!(&out[..4], b"UMS1");
        assert_eq!(out[4], 0);
        assert_eq!(u32::from_le_bytes(out[5..9].try_into().unwrap()), 6);
        assert_eq!(&out[9..], b"Hello.");
    }
}
