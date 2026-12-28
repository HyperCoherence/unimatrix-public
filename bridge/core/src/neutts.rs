//! NeuTTS Mini 1 by Neuphonic, running in its own helper process (`unimatrix-voice`) so its
//! bundled `ggml` never clashes with `unimatrix-speech`, native faults stay isolated, and voice
//! cloning frees the encoder's memory immediately.
//!
//! Built-in voices (English from the listening test, `amelia` as announcer, and native German,
//! French, Spanish, and Portuguese voices) and the ~1 KB text front-end tables come with the
//! program and need no download. Backbone and decoder download when NeuTTS is picked with Voice on;
//! the voice encoder downloads on demand when the first custom voice is imported.

use crate::{
    speaker::{
        remove_retired_revisions, write_atomically, BoxFuture, DownloadFile, Fetcher, SpeakError, SpeakRequest, Spoken, VoiceEngine,
        VoiceModel, ANNOUNCER, COULD_NOT,
    },
    voices::VOICE_SAMPLE_RATE,
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, Command},
};

const REPO: &str = "neuphonic/neutts-mini-1";
const REVISION: &str = "0d00c58515ae2063ef41a9781a64005a0bab6ed0";

const BACKBONE_FILE: (&str, &str, u64) = (
    "neutts-backbone-q8_0.gguf",
    "03385d49ed39ff33cb560cb996b4d687c2bd504d9f9cc4bc1e829ee6deb7c119",
    54_083_840,
);
const DECODER_FILE: (&str, &str, u64) = (
    "neutts-decoder-q8_0.gguf",
    "3d08dd4dc9ba827b15aa14dc6e3f84bf5fee78d72f4e70ceb204090025bdc72d",
    24_452_704,
);
const ENCODER_FILE: (&str, &str, u64) = (
    "neutts-voice-encoder-q8_0.gguf",
    "716fae94ff76eabd4dca162e6b07f37f4c8b020478bf67ee84dc0b7f9a7a4f08",
    49_207_712,
);

const HELPER: &str = "unimatrix-voice";
const NO_AVX2: &str = "This computer's processor does not support AVX2, which the speaking voice needs.";
pub(crate) const START_FAILED: &str = "NeuTTS Mini 1 could not be started on this computer.";
const LOAD_LIMIT: Duration = Duration::from_secs(120);
const SPEAK_LIMIT: Duration = Duration::from_secs(90);
const EVICT_LIMIT: Duration = Duration::from_secs(5);
const ENCODE_LIMIT: Duration = Duration::from_secs(120);
/// 30 seconds at 24 kHz mono f32 is ~2.88 MB; 16 MiB leaves ample headroom while capping bad frames.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

/// `UMV1` frame constants matching `crates/voice/src/main.rs`.
const FRAME: &[u8; 4] = b"UMV1";
const SPOKEN: u8 = 0;
const FAILED: u8 = 1;
const READY: u8 = 2;
const OK: u8 = 3;
const CUT: u8 = 4;
const NOTHING: u8 = 5;
const SPEAK: u8 = 0;
const EVICT: u8 = 1;

fn avx2_supported() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        true
    }
}

struct BundledVoice {
    key: &'static str,
    file: &'static str,
    lang: &'static str,
    transcript: &'static str,
    bytes: &'static [u8],
}

const BUNDLED_VOICES: [BundledVoice; 20] = [
    // English built-in slots from the listening test (voice-zero CC0 + VCTK CC BY 4.0).
    BundledVoice {
        key: "default",
        file: "default.mtv",
        lang: "en",
        transcript: "This is a LibriVox recording. All LibriVox recordings are in the public domain.",
        bytes: include_bytes!("../voices/default.mtv"),
    },
    BundledVoice {
        key: "miles",
        file: "miles.mtv",
        lang: "en",
        transcript: "If the red of the second bow falls upon the green of the first, the result is to give a bow with an abnormally wide yellow band.",
        bytes: include_bytes!("../voices/miles.mtv"),
    },
    BundledVoice {
        key: "hugh",
        file: "hugh.mtv",
        lang: "en",
        transcript: "If the red of the second bow falls upon the green of the first, the result is to give a bow with an abnormally wide yellow band,",
        bytes: include_bytes!("../voices/hugh.mtv"),
    },
    BundledVoice {
        key: "edwin",
        file: "edwin.mtv",
        lang: "en",
        transcript: "If the red of the second bow falls upon the green of a first, the result is to give a bow with an abnormally wide yellow band,",
        bytes: include_bytes!("../voices/edwin.mtv"),
    },
    BundledVoice {
        key: "maeve",
        file: "maeve.mtv",
        lang: "en",
        transcript: "If the red of the second bow falls upon the green of the first, the result is to give a bow with an abnormally wide yellow band.",
        bytes: include_bytes!("../voices/maeve.mtv"),
    },
    BundledVoice {
        key: "bryony",
        file: "bryony.mtv",
        lang: "en",
        transcript: "All LibriVox recordings are in the public domain. For more information or to volunteer, please visit Librivox.org.",
        bytes: include_bytes!("../voices/bryony.mtv"),
    },
    BundledVoice {
        key: "delia",
        file: "delia.mtv",
        lang: "en",
        transcript: "If the red of a second bough falls upon the green of the first, the result is to give a bow with an abnormally wide yellow band,",
        bytes: include_bytes!("../voices/delia.mtv"),
    },
    BundledVoice {
        key: "pippa",
        file: "pippa.mtv",
        lang: "en",
        transcript: "If the red of the second bow falls upon the green of the first, the result is to give a bow with an ordinarily wide yellow band.",
        bytes: include_bytes!("../voices/pippa.mtv"),
    },
    // Announcer: NeuTTS's own amelia (Mozilla Common Voice, CC0 1.0).
    BundledVoice {
        key: ANNOUNCER,
        file: "announcer.mtv",
        lang: "en",
        transcript: "It is part of the National Underground Railroad Network",
        bytes: include_bytes!("../voices/announcer.mtv"),
    },
    // German, French, Spanish, Portuguese: NeuTTS's own FLEURS voices (CC BY 4.0 audio).
    BundledVoice {
        key: "de-felix",
        file: "de-felix.mtv",
        lang: "de",
        transcript: "Man darf gespannt sein, was aus der Tastatur werden wird, wenn etwas",
        bytes: include_bytes!("../voices/de-felix.mtv"),
    },
    BundledVoice {
        key: "de-jonas",
        file: "de-jonas.mtv",
        lang: "de",
        transcript: "jeden, vom König bis zum einfachen Bürger.",
        bytes: include_bytes!("../voices/de-jonas.mtv"),
    },
    BundledVoice {
        key: "de-lena",
        file: "de-lena.mtv",
        lang: "de",
        transcript: "Partikeln – Neutronen und Protonen.",
        bytes: include_bytes!("../voices/de-lena.mtv"),
    },
    BundledVoice {
        key: "fr-louis",
        file: "fr-louis.mtv",
        lang: "fr",
        transcript: "très vivante des penchants spirituels de Muhammad.",
        bytes: include_bytes!("../voices/fr-louis.mtv"),
    },
    BundledVoice {
        key: "fr-chloe",
        file: "fr-chloe.mtv",
        lang: "fr",
        transcript: "Il peut être tiré en fil fin, qui peut être tordu et tressé.",
        bytes: include_bytes!("../voices/fr-chloe.mtv"),
    },
    BundledVoice {
        key: "fr-camille",
        file: "fr-camille.mtv",
        lang: "fr",
        transcript: "Il peut être tiré en fil fin, qui peut être tordu",
        bytes: include_bytes!("../voices/fr-camille.mtv"),
    },
    BundledVoice {
        key: "es-diego",
        file: "es-diego.mtv",
        lang: "es",
        transcript: "Sus adeptos se proponen adoptar ciertas formas de vida",
        bytes: include_bytes!("../voices/es-diego.mtv"),
    },
    BundledVoice {
        key: "es-carmen",
        file: "es-carmen.mtv",
        lang: "es",
        transcript: "Un ejemplo es visitar, tomar fotografías",
        bytes: include_bytes!("../voices/es-carmen.mtv"),
    },
    BundledVoice {
        key: "es-lucia",
        file: "es-lucia.mtv",
        lang: "es",
        transcript: "en las aves que todavía las asemejan a los dinosaurios.",
        bytes: include_bytes!("../voices/es-lucia.mtv"),
    },
    BundledVoice {
        key: "pt-rafael",
        file: "pt-rafael.mtv",
        lang: "pt",
        transcript: "quilômetros de espessura no lado visível",
        bytes: include_bytes!("../voices/pt-rafael.mtv"),
    },
    BundledVoice {
        key: "pt-beatriz",
        file: "pt-beatriz.mtv",
        lang: "pt",
        transcript: "pode decidir que criar um bebê não é do interesse deles,",
        bytes: include_bytes!("../voices/pt-beatriz.mtv"),
    },
];

/// Text front-end acronym tables (~1.1 KB total) expected by `neutts_model_open --data-dir`.
const BUNDLED_DATA: [(&str, &[u8]); 6] = [
    ("base/acronyms.txt", include_bytes!("../neutts-data/base/acronyms.txt")),
    ("english/acronyms.txt", include_bytes!("../neutts-data/english/acronyms.txt")),
    ("german/acronyms.txt", include_bytes!("../neutts-data/german/acronyms.txt")),
    ("french/acronyms.txt", include_bytes!("../neutts-data/french/acronyms.txt")),
    ("spanish/acronyms.txt", include_bytes!("../neutts-data/spanish/acronyms.txt")),
    ("portuguese/acronyms.txt", include_bytes!("../neutts-data/portuguese/acronyms.txt")),
];

/// Resolves a built-in voice slot + spoken language to its bundled NeuTTS `.mtv` voice.
/// For `de`, `fr`, `es`, `pt`, maps each male/female slot to NeuTTS's native voice(s) of the same sex,
/// spreading the four slots across multiple native voices where a language has more than one.
fn resolve_bundled_voice(slot: Option<&str>, lang: &str) -> &'static BundledVoice {
    let key = match (slot, lang) {
        (Some(ANNOUNCER), _) => ANNOUNCER,
        (slot, "de") => match slot.unwrap_or("default") {
            "default" | "hugh" => "de-felix",
            "miles" | "edwin" => "de-jonas",
            "maeve" | "bryony" | "delia" | "pippa" => "de-lena",
            _ => "de-felix",
        },
        (slot, "fr") => match slot.unwrap_or("default") {
            "default" | "miles" | "hugh" | "edwin" => "fr-louis",
            "maeve" | "delia" => "fr-chloe",
            "bryony" | "pippa" => "fr-camille",
            _ => "fr-louis",
        },
        (slot, "es") => match slot.unwrap_or("default") {
            "default" | "miles" | "hugh" | "edwin" => "es-diego",
            "maeve" | "delia" => "es-carmen",
            "bryony" | "pippa" => "es-lucia",
            _ => "es-diego",
        },
        (slot, "pt") => match slot.unwrap_or("default") {
            "default" | "miles" | "hugh" | "edwin" => "pt-rafael",
            "maeve" | "bryony" | "delia" | "pippa" => "pt-beatriz",
            _ => "pt-rafael",
        },
        (slot, _) => slot.unwrap_or("default"),
    };
    BUNDLED_VOICES
        .iter()
        .find(|voice| voice.key == key)
        .unwrap_or(&BUNDLED_VOICES[0])
}

#[derive(Serialize)]
struct HelperSpeakRequest<'a> {
    text: &'a str,
    lang: &'a str,
    voice_id: &'a str,
    voice_path: &'a Path,
    transcript: &'a str,
    voice_lang: &'a str,
    seed: u64,
}

#[derive(Deserialize)]
struct HelperEncodeOutput {
    #[serde(default)]
    warnings: Vec<String>,
}

/// Maps `unimatrix-voice encode` warning codes to plain-English sentences for the Voices window.
pub(crate) fn warning_message(code: &str) -> String {
    match code {
        "short" => "The recording is short; 5 to 8 seconds works best.".to_string(),
        "long" => "The recording is long; 5 to 8 seconds works best.".to_string(),
        "edge_noise" => "There may be sound before the first word or after the last.".to_string(),
        "timing" => "Some word timings may be off.".to_string(),
        "transcript" => "The words may not match the recording.".to_string(),
        "noisy" => "The recording is noisy, so the voice may be too.".to_string(),
        "phone" => "The recording sounds narrow, like a phone call.".to_string(),
        "echo" => "The recording has echo, so the voice may too.".to_string(),
        other => other.to_string(),
    }
}

/// Running `unimatrix-voice --serve` child process. Ends when dropped.
struct VoiceProcess {
    model_dir: PathBuf,
    child: Option<Child>,
    stdin: Box<dyn AsyncWrite + Send + Unpin>,
    stdout: Box<dyn AsyncRead + Send + Unpin>,
}

impl VoiceProcess {
    fn alive(&mut self) -> bool {
        self.child.as_mut().is_none_or(|child| matches!(child.try_wait(), Ok(None)))
    }
}

type ChangeCallback = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

fn notify_change(slot: &ChangeCallback) {
    let cb = slot.lock().expect("voice change lock").clone();
    if let Some(cb) = cb {
        cb();
    }
}

pub(crate) struct Neutts {
    root: Mutex<PathBuf>,
    pub(crate) helper: Mutex<Option<PathBuf>>,
    /// Empty while a sentence is being spoken, then put back unless `generation` changed.
    running: Arc<tokio::sync::Mutex<Option<VoiceProcess>>>,
    /// Incremented on `stop()`, so an in-flight sentence finishes before the helper exits.
    generation: Arc<AtomicU64>,
    /// Set when `unimatrix-voice --serve` fails to start; while set, `Speaker` prefers the standby model.
    start_error: Arc<Mutex<Option<String>>>,
    on_change: ChangeCallback,
    #[cfg(test)]
    pub(crate) skip_warm: std::sync::atomic::AtomicBool,
}

impl Neutts {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root: Mutex::new(root),
            helper: Mutex::new(helper_path()),
            running: Arc::new(tokio::sync::Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(0)),
            start_error: Arc::new(Mutex::new(None)),
            on_change: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            skip_warm: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn dir(&self) -> PathBuf {
        self.root.lock().expect("root lock").join("neutts").join(REVISION)
    }

    fn data_dir(&self) -> PathBuf {
        self.dir().join("data")
    }

    fn voices_dir(&self) -> PathBuf {
        self.dir().join("voices")
    }

    fn backbone_path(&self) -> PathBuf {
        self.dir().join(BACKBONE_FILE.0)
    }

    fn decoder_path(&self) -> PathBuf {
        self.dir().join(DECODER_FILE.0)
    }

    pub(crate) fn encoder_file(&self) -> DownloadFile {
        DownloadFile {
            relpath: format!("{REPO}/resolve/{REVISION}/{}", ENCODER_FILE.0),
            local_path: self.dir().join(ENCODER_FILE.0),
            sha256: ENCODER_FILE.1,
            size: ENCODER_FILE.2,
        }
    }

    pub(crate) fn helper_installed(&self) -> Option<PathBuf> {
        self.helper.lock().expect("voice helper lock").clone().filter(|p| p.is_file())
    }

    fn record_start_failure(&self) {
        *self.start_error.lock().expect("start_error lock") = Some(START_FAILED.to_string());
        notify_change(&self.on_change);
    }

    /// Writes the bundled ~1.1 KB acronym tables into `<neutts>/<rev>/data/` if missing.
    fn materialize_data(&self) -> Result<PathBuf, String> {
        let data_dir = self.data_dir();
        for (rel, bytes) in BUNDLED_DATA {
            let path = data_dir.join(rel);
            if std::fs::metadata(&path).is_ok_and(|meta| meta.len() == bytes.len() as u64) {
                continue;
            }
            write_atomically(&path, bytes).map_err(|error| {
                tracing::warn!("could not save voice data {}: {error}", path.display());
                "The voice data could not be saved.".to_string()
            })?;
        }
        Ok(data_dir)
    }

    /// Writes one bundled `.mtv` voice into `<neutts>/<rev>/voices/` if missing.
    fn materialize_voice(&self, voice: &BundledVoice) -> Result<PathBuf, String> {
        let path = self.voices_dir().join(voice.file);
        if std::fs::metadata(&path).is_ok_and(|meta| meta.len() == voice.bytes.len() as u64) {
            return Ok(path);
        }
        write_atomically(&path, voice.bytes).map_err(|error| {
            tracing::warn!("could not save voice file {}: {error}", path.display());
            "The voice file could not be saved.".to_string()
        })?;
        Ok(path)
    }

    async fn acquire_running(&self, current: Option<VoiceProcess>) -> Result<VoiceProcess, SpeakError> {
        let model_dir = self.dir();
        if let Some(mut proc) = current {
            if proc.model_dir == model_dir && proc.alive() {
                return Ok(proc);
            }
        }
        let Some(helper) = self.helper_installed() else {
            self.record_start_failure();
            return Err(SpeakError::StartFailed(START_FAILED.to_string()));
        };
        let Ok(data_dir) = self.materialize_data() else {
            self.record_start_failure();
            return Err(SpeakError::StartFailed(START_FAILED.to_string()));
        };
        match start_serve(&helper, &self.backbone_path(), &self.decoder_path(), &data_dir, model_dir).await {
            Ok(proc) => {
                if self.start_error.lock().expect("start_error lock").take().is_some() {
                    notify_change(&self.on_change);
                }
                Ok(proc)
            }
            Err(()) => {
                self.record_start_failure();
                Err(SpeakError::StartFailed(START_FAILED.to_string()))
            }
        }
    }

    /// Evicts a cached voice handle from the running helper so its `.mtv` file can be replaced or
    /// removed. Drops the helper if the evict fails or times out so Windows releases the handle.
    pub(crate) async fn evict(&self, voice_id: &str) {
        let mut guard = self.running.lock().await;
        let Some(mut proc) = guard.take() else { return };
        if !proc.alive() {
            return;
        }
        match tokio::time::timeout(EVICT_LIMIT, send_evict(&mut proc.stdin, &mut proc.stdout, voice_id)).await {
            Ok(Ok(())) => *guard = Some(proc),
            Ok(Err(error)) => tracing::warn!("{HELPER} evict failed for {voice_id}: {error}"),
            Err(_) => tracing::warn!("{HELPER} evict timed out for {voice_id}; dropping helper"),
        }
    }

    /// Runs a short-lived `unimatrix-voice encode` process to clone a 24 kHz mono 16-bit WAV into
    /// `.mtv`, returning any plain-language warnings reported by NeuTTS.
    pub(crate) async fn encode_voice(
        &self,
        wav_path: &Path,
        out_mtv: &Path,
        lang: &str,
        transcript: &str,
    ) -> Result<Vec<String>, String> {
        if let Some(error) = self.install_error() {
            return Err(error);
        }
        let helper = self
            .helper_installed()
            .ok_or_else(|| "This Bridge Service was installed without the NeuTTS voice helper.".to_string())?;
        if !self.ready() {
            return Err("NeuTTS Mini 1 is not ready on this machine yet.".to_string());
        }
        let encoder = self.encoder_file();
        if !std::fs::metadata(&encoder.local_path).is_ok_and(|m| m.len() == encoder.size) {
            return Err("The NeuTTS voice encoder is not downloaded yet.".to_string());
        }
        let data_dir = self.materialize_data()?;

        let mut command = helper_command(&helper);
        command
            .arg("encode")
            .arg(self.backbone_path())
            .arg(self.decoder_path())
            .arg(&encoder.local_path)
            .arg(wav_path)
            .arg(out_mtv)
            .arg(lang)
            .arg(transcript)
            .arg("--data-dir")
            .arg(&data_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let output = tokio::time::timeout(ENCODE_LIMIT, command.output())
            .await
            .map_err(|_| "Making the voice took too long.".to_string())?
            .map_err(|error| {
                tracing::warn!("{HELPER} encode did not start: {error}");
                "The voice could not be made from that recording.".to_string()
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            tracing::warn!("{HELPER} encode failed ({}): {stderr}", output.status);
            return Err("The voice could not be made from that recording.".to_string());
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let parsed: HelperEncodeOutput = serde_json::from_str(stdout.trim()).map_err(|error| {
            tracing::warn!("{HELPER} encode returned unreadable output: {error}");
            "The voice could not be made from that recording.".to_string()
        })?;
        Ok(parsed.warnings.iter().map(|code| warning_message(code)).collect())
    }
}

impl VoiceEngine for Neutts {
    fn id(&self) -> VoiceModel {
        VoiceModel::Neutts
    }

    fn supports_custom_voices(&self) -> bool {
        true
    }

    fn set_root(&self, root: &Path) {
        *self.root.lock().expect("root lock") = root.to_path_buf();
        self.clear_start_error();
        self.stop();
    }

    fn files(&self) -> Vec<DownloadFile> {
        let dir = self.dir();
        [BACKBONE_FILE, DECODER_FILE]
            .into_iter()
            .map(|(name, sha256, size)| DownloadFile {
                relpath: format!("{REPO}/resolve/{REVISION}/{name}"),
                local_path: dir.join(name),
                sha256,
                size,
            })
            .collect()
    }

    fn folder(&self) -> PathBuf {
        self.root.lock().expect("root lock").join("neutts")
    }

    fn names_dir(&self) -> PathBuf {
        self.dir().join("names")
    }

    fn ready(&self) -> bool {
        if !avx2_supported() || self.helper_installed().is_none() {
            return false;
        }
        let dir = self.dir();
        [BACKBONE_FILE, DECODER_FILE]
            .iter()
            .all(|(name, _, size)| std::fs::metadata(dir.join(name)).is_ok_and(|meta| meta.len() == *size))
    }

    fn install_error(&self) -> Option<String> {
        if !avx2_supported() {
            return Some(NO_AVX2.to_string());
        }
        self.helper_installed()
            .is_none()
            .then(|| "This Bridge Service was installed without the NeuTTS voice helper.".to_string())
    }

    fn start_error(&self) -> Option<String> {
        self.start_error.lock().expect("start_error lock").clone()
    }

    fn clear_start_error(&self) {
        *self.start_error.lock().expect("start_error lock") = None;
    }

    fn set_on_change(&self, on_change: Arc<dyn Fn() + Send + Sync>) {
        *self.on_change.lock().expect("voice change lock") = Some(on_change);
    }

    fn cleanup_after_download(&self) {
        remove_retired_revisions(&self.folder(), REVISION);
    }

    fn after_download<'a>(&'a self, _fetcher: &'a Fetcher) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.materialize_data()?;
            self.materialize_voice(resolve_bundled_voice(None, "en"))?;
            self.materialize_voice(resolve_bundled_voice(Some(ANNOUNCER), "en"))?;
            Ok(())
        })
    }

    fn warm(&self) {
        #[cfg(test)]
        if self.skip_warm.load(Ordering::SeqCst) {
            return;
        }
        if !self.ready() {
            return;
        }
        let Some(helper) = self.helper_installed() else { return };
        let data_dir = match self.materialize_data() {
            Ok(dir) => dir,
            Err(_) => {
                self.record_start_failure();
                return;
            }
        };
        let backbone = self.backbone_path();
        let decoder = self.decoder_path();
        let model_dir = self.dir();
        let running = self.running.clone();
        let generation_ref = self.generation.clone();
        let expected_gen = generation_ref.load(Ordering::SeqCst);
        let start_error = self.start_error.clone();
        let on_change = self.on_change.clone();
        tokio::spawn(async move {
            let mut guard = running.lock().await;
            if generation_ref.load(Ordering::SeqCst) != expected_gen {
                return;
            }
            if guard.as_mut().is_some_and(|p| p.model_dir == model_dir && p.alive()) {
                return;
            }
            match start_serve(&helper, &backbone, &decoder, &data_dir, model_dir).await {
                Ok(proc) => {
                    if generation_ref.load(Ordering::SeqCst) == expected_gen {
                        *start_error.lock().expect("start_error lock") = None;
                        *guard = Some(proc);
                    }
                }
                Err(()) => {
                    if generation_ref.load(Ordering::SeqCst) == expected_gen {
                        *start_error.lock().expect("start_error lock") = Some(START_FAILED.to_string());
                        drop(guard);
                        notify_change(&on_change);
                    }
                }
            }
        });
    }

    fn speak<'a>(&'a self, req: SpeakRequest, _fetcher: &'a Fetcher) -> BoxFuture<'a, Result<Spoken, SpeakError>> {
        Box::pin(async move {
            if !self.ready() {
                return Err(SpeakError::Failed("Voice messages are switched off on this machine.".to_string()));
            }
            let (voice_id, voice_path, transcript, voice_lang, spoken_voice) = if let Some(custom) = req.custom {
                (custom.id.clone(), custom.mtv_path, custom.transcript, custom.lang, custom.id)
            } else {
                let bundled = resolve_bundled_voice(req.slot.as_deref(), &req.lang);
                let path = self.materialize_voice(bundled).map_err(SpeakError::Failed)?;
                let spoken_label = if req.slot.as_deref() == Some(ANNOUNCER) {
                    ANNOUNCER.to_string()
                } else {
                    bundled.key.to_string()
                };
                (
                    bundled.key.to_string(),
                    path,
                    bundled.transcript.to_string(),
                    bundled.lang.to_string(),
                    spoken_label,
                )
            };

            let payload = serde_json::to_vec(&HelperSpeakRequest {
                text: &req.text,
                lang: &req.lang,
                voice_id: &voice_id,
                voice_path: &voice_path,
                transcript: &transcript,
                voice_lang: &voice_lang,
                seed: 0,
            })
            .map_err(|error| {
                tracing::warn!("could not encode speak request: {error}");
                SpeakError::Failed(COULD_NOT.to_string())
            })?;

            let generation = self.generation.load(Ordering::SeqCst);
            let mut guard = self.running.lock().await;
            let mut restarted = false;
            loop {
                let fresh = guard.as_ref().is_none_or(|p| p.model_dir != self.dir());
                let mut proc = self.acquire_running(guard.take()).await?;
                let answer = tokio::time::timeout(SPEAK_LIMIT, send_speak(&mut proc.stdin, &mut proc.stdout, &payload)).await;
                match answer {
                    Ok(Ok(Ok(samples))) => {
                        if self.generation.load(Ordering::SeqCst) == generation {
                            *guard = Some(proc);
                        }
                        return Ok(Spoken { rate: VOICE_SAMPLE_RATE, samples, voice: spoken_voice });
                    }
                    Ok(Ok(Err(err))) => {
                        if self.generation.load(Ordering::SeqCst) == generation {
                            *guard = Some(proc);
                        }
                        return Err(err);
                    }
                    Ok(Err(error)) => {
                        if fresh || restarted {
                            tracing::warn!("{HELPER} stopped while speaking: {error}");
                            return Err(SpeakError::Failed(COULD_NOT.to_string()));
                        }
                        restarted = true;
                    }
                    Err(_) => return Err(SpeakError::Failed("Speaking that sentence took too long.".to_string())),
                }
            }
        })
    }

    fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut guard) = self.running.try_lock() {
            *guard = None;
        }
    }

    fn stopped<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            self.generation.fetch_add(1, Ordering::SeqCst);
            let proc = self.running.lock().await.take();
            if let Some(VoiceProcess { child: Some(mut child), .. }) = proc {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
        })
    }
}

fn helper_command(helper: &Path) -> Command {
    let mut command = Command::new(helper);
    command.env("NEUTTS_TELEMETRY", "0").env("DO_NOT_TRACK", "1").kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

async fn start_serve(
    helper: &Path,
    backbone: &Path,
    decoder: &Path,
    data_dir: &Path,
    model_dir: PathBuf,
) -> Result<VoiceProcess, ()> {
    let loading = Instant::now();
    let mut command = helper_command(helper);
    command
        .arg("--serve")
        .arg(backbone)
        .arg(decoder)
        .arg("--data-dir")
        .arg(data_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        tracing::warn!("{HELPER} did not start: {error}");
    })?;
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::warn!("{HELPER}: {line}");
            }
        });
    }
    let (Some(stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(());
    };
    match tokio::time::timeout(LOAD_LIMIT, read_frame(&mut stdout)).await {
        Ok(Ok((READY, _))) => {
            tracing::info!(ms = loading.elapsed().as_millis() as u64, "NeuTTS Mini 1 is loaded");
            Ok(VoiceProcess { model_dir, child: Some(child), stdin: Box::new(stdin), stdout: Box::new(stdout) })
        }
        Ok(Ok((kind, _))) => {
            tracing::warn!("{HELPER} answered {kind} before it was ready");
            Err(())
        }
        Ok(Err(error)) => {
            let ended = child.wait().await.map(|status| status.to_string()).unwrap_or_default();
            tracing::warn!("{HELPER} did not load the model ({ended}): {error}");
            Err(())
        }
        Err(_) => {
            tracing::warn!("{HELPER} took longer than {LOAD_LIMIT:?} to load the model");
            Err(())
        }
    }
}

async fn send_speak(
    stdin: &mut (impl AsyncWrite + Unpin),
    stdout: &mut (impl AsyncRead + Unpin),
    payload: &[u8],
) -> std::io::Result<Result<Vec<f32>, SpeakError>> {
    let length = u32::try_from(payload.len()).map_err(|_| std::io::Error::other("the speak request is too large"))?;
    stdin.write_all(&[SPEAK]).await?;
    stdin.write_all(&length.to_le_bytes()).await?;
    stdin.write_all(payload).await?;
    stdin.flush().await?;
    match read_frame(stdout).await? {
        (SPOKEN, body) if body.len() % 4 == 0 => {
            let samples = body
                .chunks_exact(4)
                .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
                .collect();
            Ok(Ok(samples))
        }
        (CUT, _) => Ok(Err(SpeakError::Cut)),
        (NOTHING, _) => Ok(Err(SpeakError::Nothing)),
        (FAILED, body) => {
            let reason = String::from_utf8_lossy(&body).trim().to_string();
            tracing::warn!("{HELPER} could not speak a sentence: {reason}");
            Ok(Err(SpeakError::Failed(COULD_NOT.to_string())))
        }
        (kind, _) => Err(std::io::Error::other(format!("unexpected answer kind {kind}"))),
    }
}

async fn send_evict(
    stdin: &mut (impl AsyncWrite + Unpin),
    stdout: &mut (impl AsyncRead + Unpin),
    voice_id: &str,
) -> std::io::Result<()> {
    let body = voice_id.as_bytes();
    let length = u32::try_from(body.len()).map_err(|_| std::io::Error::other("voice id too long"))?;
    stdin.write_all(&[EVICT]).await?;
    stdin.write_all(&length.to_le_bytes()).await?;
    stdin.write_all(body).await?;
    stdin.flush().await?;
    match read_frame(stdout).await? {
        (OK, _) => Ok(()),
        (FAILED, body) => Err(std::io::Error::other(String::from_utf8_lossy(&body).into_owned())),
        (kind, _) => Err(std::io::Error::other(format!("unexpected evict answer kind {kind}"))),
    }
}

async fn read_frame(stdout: &mut (impl AsyncRead + Unpin)) -> std::io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 9];
    stdout.read_exact(&mut head).await?;
    if &head[..4] != FRAME {
        return Err(std::io::Error::other(format!(
            "unexpected frame header {:?}",
            String::from_utf8_lossy(&head)
        )));
    }
    let length = u32::from_le_bytes(head[5..9].try_into().expect("four bytes")) as usize;
    if length > MAX_ANSWER_BYTES {
        return Err(std::io::Error::other("an answer longer than any spoken sentence"));
    }
    let mut body = vec![0u8; length];
    stdout.read_exact(&mut body).await?;
    Ok((head[4], body))
}

/// `unimatrix-voice`, installed beside the Bridge Service.
fn helper_path() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.with_file_name(format!("{HELPER}{}", std::env::consts::EXE_SUFFIX));
    path.is_file().then_some(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn pretend_downloaded(root: &Path) -> PathBuf {
        let dir = root.join("neutts").join(REVISION);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, _, size) in [BACKBONE_FILE, DECODER_FILE] {
            std::fs::File::create(dir.join(name)).unwrap().set_len(size).unwrap();
        }
        let helper = root.join(format!("{HELPER}{}", std::env::consts::EXE_SUFFIX));
        if !helper.is_file() {
            std::fs::write(&helper, b"helper").unwrap();
        }
        helper
    }

    #[test]
    fn bundled_voices_cover_all_slots_and_five_languages_with_same_sex() {
        assert_eq!(BUNDLED_VOICES.len(), 20);
        for voice in &BUNDLED_VOICES {
            assert!(!voice.bytes.is_empty(), "{} has bytes", voice.key);
            assert!(!voice.transcript.is_empty(), "{} has transcript", voice.key);
        }
        // English built-in slots map 1-to-1.
        for slot in ["default", "miles", "hugh", "edwin", "maeve", "bryony", "delia", "pippa", ANNOUNCER] {
            let resolved = resolve_bundled_voice(Some(slot), "en");
            assert_eq!(resolved.key, slot);
            assert_eq!(resolved.lang, "en");
        }
        // Announcer stays amelia in every language.
        for lang in ["en", "de", "fr", "es", "pt"] {
            assert_eq!(resolve_bundled_voice(Some(ANNOUNCER), lang).key, ANNOUNCER);
        }
        // German spreads 4 male slots over felix and jonas, and uses lena for female slots.
        assert_eq!(resolve_bundled_voice(None, "de").key, "de-felix");
        assert_eq!(resolve_bundled_voice(Some("miles"), "de").key, "de-jonas");
        assert_eq!(resolve_bundled_voice(Some("hugh"), "de").key, "de-felix");
        assert_eq!(resolve_bundled_voice(Some("edwin"), "de").key, "de-jonas");
        for female in ["maeve", "bryony", "delia", "pippa"] {
            assert_eq!(resolve_bundled_voice(Some(female), "de").key, "de-lena");
        }
        // French spreads 4 female slots over chloe and camille, and uses louis for male slots.
        for male in ["default", "miles", "hugh", "edwin"] {
            assert_eq!(resolve_bundled_voice(Some(male), "fr").key, "fr-louis");
        }
        assert_eq!(resolve_bundled_voice(Some("maeve"), "fr").key, "fr-chloe");
        assert_eq!(resolve_bundled_voice(Some("bryony"), "fr").key, "fr-camille");
        // Spanish spreads 4 female slots over carmen and lucia, and uses diego for male slots.
        assert_eq!(resolve_bundled_voice(Some("default"), "es").key, "es-diego");
        assert_eq!(resolve_bundled_voice(Some("maeve"), "es").key, "es-carmen");
        assert_eq!(resolve_bundled_voice(Some("bryony"), "es").key, "es-lucia");
        // Portuguese uses rafael (male) and beatriz (female).
        assert_eq!(resolve_bundled_voice(Some("default"), "pt").key, "pt-rafael");
        assert_eq!(resolve_bundled_voice(Some("maeve"), "pt").key, "pt-beatriz");
    }

    #[test]
    fn bundled_data_and_voices_materialize_cleanly_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let neutts = Neutts::new(dir.path().to_path_buf());
        let data_dir = neutts.materialize_data().unwrap();
        assert!(data_dir.join("base/acronyms.txt").is_file());
        assert!(data_dir.join("german/acronyms.txt").is_file());
        let voice = neutts.materialize_voice(resolve_bundled_voice(Some("miles"), "en")).unwrap();
        assert!(voice.is_file());
        assert_eq!(std::fs::metadata(&voice).unwrap().len(), 172_712);
    }

    #[tokio::test]
    async fn helper_frame_protocol_round_trips_speak_cut_nothing_and_evict() {
        let (mut bridge_in, mut helper_out) = tokio::io::duplex(1 << 16);
        let (mut helper_in, mut bridge_out) = tokio::io::duplex(1 << 16);

        let helper = tokio::spawn(async move {
            // 1. SPOKEN
            let mut head = [0u8; 5];
            helper_in.read_exact(&mut head).await.unwrap();
            assert_eq!(head[0], SPEAK);
            let len = u32::from_le_bytes(head[1..5].try_into().unwrap()) as usize;
            let mut body = vec![0u8; len];
            helper_in.read_exact(&mut body).await.unwrap();
            let samples: Vec<u8> = [0.25f32, -0.5f32].into_iter().flat_map(f32::to_le_bytes).collect();
            helper_out.write_all(FRAME).await.unwrap();
            helper_out.write_all(&[SPOKEN]).await.unwrap();
            helper_out.write_all(&(samples.len() as u32).to_le_bytes()).await.unwrap();
            helper_out.write_all(&samples).await.unwrap();

            // 2. CUT
            helper_in.read_exact(&mut head).await.unwrap();
            assert_eq!(head[0], SPEAK);
            let len = u32::from_le_bytes(head[1..5].try_into().unwrap()) as usize;
            let mut body = vec![0u8; len];
            helper_in.read_exact(&mut body).await.unwrap();
            helper_out.write_all(FRAME).await.unwrap();
            helper_out.write_all(&[CUT]).await.unwrap();
            helper_out.write_all(&0u32.to_le_bytes()).await.unwrap();

            // 3. NOTHING
            helper_in.read_exact(&mut head).await.unwrap();
            assert_eq!(head[0], SPEAK);
            let len = u32::from_le_bytes(head[1..5].try_into().unwrap()) as usize;
            let mut body = vec![0u8; len];
            helper_in.read_exact(&mut body).await.unwrap();
            helper_out.write_all(FRAME).await.unwrap();
            helper_out.write_all(&[NOTHING]).await.unwrap();
            helper_out.write_all(&0u32.to_le_bytes()).await.unwrap();

            // 4. FAILED (raw helper message is logged, never returned to callers)
            helper_in.read_exact(&mut head).await.unwrap();
            assert_eq!(head[0], SPEAK);
            let len = u32::from_le_bytes(head[1..5].try_into().unwrap()) as usize;
            let mut body = vec![0u8; len];
            helper_in.read_exact(&mut body).await.unwrap();
            let raw = b"C:\\secret\\path\\voice.mtv failed";
            helper_out.write_all(FRAME).await.unwrap();
            helper_out.write_all(&[FAILED]).await.unwrap();
            helper_out.write_all(&(raw.len() as u32).to_le_bytes()).await.unwrap();
            helper_out.write_all(raw).await.unwrap();

            // 5. EVICT
            helper_in.read_exact(&mut head).await.unwrap();
            assert_eq!(head[0], EVICT);
            let len = u32::from_le_bytes(head[1..5].try_into().unwrap()) as usize;
            let mut id = vec![0u8; len];
            helper_in.read_exact(&mut id).await.unwrap();
            assert_eq!(id, b"custom-1");
            helper_out.write_all(FRAME).await.unwrap();
            helper_out.write_all(&[OK]).await.unwrap();
            helper_out.write_all(&0u32.to_le_bytes()).await.unwrap();
        });

        let samples = send_speak(&mut bridge_out, &mut bridge_in, br#"{"text":"Hi"}"#).await.unwrap().unwrap();
        assert_eq!(samples, [0.25f32, -0.5f32]);
        assert_eq!(send_speak(&mut bridge_out, &mut bridge_in, br#"{"text":"long"}"#).await.unwrap(), Err(SpeakError::Cut));
        assert_eq!(send_speak(&mut bridge_out, &mut bridge_in, br#"{"text":"..."}"#).await.unwrap(), Err(SpeakError::Nothing));
        assert_eq!(
            send_speak(&mut bridge_out, &mut bridge_in, br#"{"text":"bad"}"#).await.unwrap(),
            Err(SpeakError::Failed(COULD_NOT.to_string()))
        );
        send_evict(&mut bridge_out, &mut bridge_in, "custom-1").await.unwrap();
        helper.await.unwrap();
    }
}
