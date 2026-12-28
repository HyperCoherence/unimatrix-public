//! Voice messages: an App records the user, and this machine turns the
//! recording into text with Fluid Speech Pro before the Voice Agent reads it, so
//! no key is needed and the recording never leaves the user's computers.
//!
//! The model is downloaded when the user switches voice messages on in the
//! Bridge Service and deleted when they switch them off. Recordings are heard by
//! the program `unimatrix-speech`, kept running with its model loaded, so a
//! message is heard at once, and a fault in the speech engine cannot stop the
//! Bridge Service or its agents. A copy that stops is started again, and one that heard
//! a recording over two minutes is ended for another, which gives its memory back.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    process::Stdio,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use crate::{
    speaker::{Speaker, Spoken, VoiceModel, VoiceQuality, ANNOUNCER, CDN_BASE, HF_BASE},
    voices::VoiceStore,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::Semaphore,
    task::JoinHandle,
};

/// The rate an App records at, and the speech engine hears.
pub(crate) const SAMPLE_RATE: u32 = 16_000;
/// Five minutes of 16 kHz mono 16-bit samples. A sealed message holds them packed with Opus, and only two minutes as
/// samples, which is all an App that sends those records.
pub(crate) const MAX_RECORDING_BYTES: usize = 5 * 60 * SAMPLE_RATE as usize * 2;
/// Two minutes. A copy of the program that heard a longer recording than this is ended, as its working memory stays as
/// large as the longest recording needed, about 5 GB with four and a half minutes. parakeet.cpp computes everything in
/// one buffer that ggml only ever makes larger (`Backend` in its `src/backend.cpp`, `ggml_gallocr` in `ggml-alloc.c`).
const LONG_RECORDING_BYTES: usize = 2 * 60 * SAMPLE_RATE as usize * 2;
/// Under half a second is a slip of the finger, not a message.
pub(crate) const MIN_RECORDING_BYTES: usize = 16_000;
const TRANSCRIBE_LIMIT: Duration = Duration::from_secs(300);
/// Loading the model into memory, from a slow disk at worst.
const LOAD_LIMIT: Duration = Duration::from_secs(180);
const HELPER: &str = "unimatrix-speech";
const COULD_NOT: &str = "The recording could not be turned into text.";

/// Each answer from `unimatrix-speech --serve` starts with these bytes, then its kind,
/// the length of its body and the body (`crates/speech/src/main.rs`). A recording goes in
/// as how it is wanted (`PLAIN` or `WITH_TIMES`), its length and its samples.
const FRAME: &[u8; 4] = b"UMS1";
const HEARD: u8 = 0;
const FAILED: u8 = 1;
const READY: u8 = 2;
/// The engine's JSON: the words, and when each was said.
const TIMED: u8 = 3;
const PLAIN: u8 = 0;
const WITH_TIMES: u8 = 1;

/// Fluid Speech Pro by FluidVoice, at 8 bits: NVIDIA's Parakeet TDT 0.6B v3
/// trained further, under CC BY 4.0. Measured on 15 November 2026 against the
/// Whisper large-v3-turbo used before, on English: as accurate on short messages,
/// far better on long ones, and about a second per message on the processor alone
/// (the Assistant draft, section 9, in the git history before 0.7.78).
const FLUID_SPEECH_PATH: &str =
    "FluidVoice-Labs/fluid-speech-pro-gguf/resolve/fee970d9ac83f6d236632d39b67cbec12f5a9020/fluid-speech-pro-q8_0.gguf";

#[derive(Clone, Debug)]
pub(crate) struct Model {
    pub file: &'static str,
    pub url: String,
    pub fallback_url: Option<String>,
    pub sha256: String,
    pub bytes: u64,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            file: "fluid-speech-pro-q8_0.gguf",
            // Served from the UniMatrix CDN first, with the pinned Hugging Face revision as fallback.
            url: format!("{CDN_BASE}/{FLUID_SPEECH_PATH}"),
            fallback_url: Some(format!("{HF_BASE}/{FLUID_SPEECH_PATH}")),
            sha256: "1b9c613fe3b058895885105e696c203a1a0b47c37eace80d18b51e20dcdc5ffd".into(),
            bytes: 940_663_968,
        }
    }
}

/// Models an earlier version downloaded, deleted when voice messages are switched
/// on or off, so an update does not leave hundreds of megabytes behind.
const RETIRED_MODELS: &[&str] = &["ggml-large-v3-turbo-q5_0.bin"];

/// What the Bridge Service shows about voice messages.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VoiceMessages {
    pub on: bool,
    /// How much of the speech-to-text model has arrived, while it downloads.
    pub downloading: Option<u8>,
    /// How much of the picked speaking voice model has arrived, while it downloads.
    pub voice_downloading: Option<u8>,
    /// Why recordings can't be heard here.
    pub error: Option<String>,
    /// Why agents' lines can't be said with the picked model. Recordings are heard all the same.
    pub voice_error: Option<String>,
    /// The speaking model the owner picked: "phonon" (default) or "neutts".
    pub model: String,
    /// Which model is actually speaking right now ("phonon" or "neutts"), or None if neither is ready.
    pub active_model: Option<String>,
    /// Plain-language reason when another model stands in for the picked one.
    pub fallback_reason: Option<String>,
    /// Active Phonon weight quantization: "q4k" (4-bit, default) or "q8" (8-bit).
    pub quality: String,
}

impl Default for VoiceMessages {
    fn default() -> Self {
        Self {
            on: false,
            downloading: None,
            voice_downloading: None,
            error: None,
            voice_error: None,
            model: VoiceModel::default().as_str().to_string(),
            active_model: None,
            fallback_reason: None,
            quality: VoiceQuality::default().as_str().to_string(),
        }
    }
}

impl VoiceMessages {
    /// Recordings can be heard here, also when the speaking voice is missing.
    pub fn ready(&self) -> bool {
        self.on && self.downloading.is_none() && self.error.is_none()
    }
}

/// What was said in a recording. Its words come with their times only when those were asked for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Heard {
    pub text: String,
    #[serde(default)]
    pub words: Vec<Word>,
}

/// One word, with the punctuation after it, and when it was said, in seconds from the recording's start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Word {
    pub w: String,
    pub start: f64,
    pub end: f64,
}

/// Turns one recording into text with the model at the path given, with the time of each word when the last is true.
pub(crate) type Transcribe =
    Arc<dyn Fn(PathBuf, Vec<u8>, bool) -> Pin<Box<dyn Future<Output = Result<Heard, String>> + Send>> + Send + Sync>;

/// Says one sentence in a voice (or default) and language (or English).
pub(crate) type Say =
    Arc<dyn Fn(String, Option<String>, Option<String>) -> Pin<Box<dyn Future<Output = Result<Spoken, String>> + Send>> + Send + Sync>;

/// The real voice: delegates to the active speaking model behind [`Speaker`].
pub(crate) fn sayer(speaker: Arc<Speaker>) -> Say {
    Arc::new(move |text, voice, lang| {
        let speaker = speaker.clone();
        Box::pin(async move { speaker.speak(text, voice, lang).await })
    })
}

pub(crate) fn transcriber(hearing: Arc<Hearing>) -> Transcribe {
    Arc::new(move |model, recording, times| {
        let hearing = hearing.clone();
        Box::pin(async move {
            let helper = helper_path().ok_or("This Bridge Service was installed without voice messages.")?;
            hearing.hear_and_renew(&helper, &model, &recording, times).await
        })
    })
}

/// `unimatrix-speech --serve`, running with its model loaded. It ends when this is dropped.
struct Listener {
    model: PathBuf,
    /// The program itself. Only the tests' stand-in has none.
    child: Option<Child>,
    stdin: Box<dyn AsyncWrite + Send + Unpin>,
    stdout: Box<dyn AsyncRead + Send + Unpin>,
}

impl Listener {
    fn alive(&mut self) -> bool {
        self.child.as_mut().is_none_or(|child| matches!(child.try_wait(), Ok(None)))
    }
}

/// Starts the speech program at the first path and loads the model at the second.
type Start = Arc<dyn Fn(PathBuf, PathBuf) -> Pin<Box<dyn Future<Output = Result<Listener, String>> + Send>> + Send + Sync>;

/// The one running copy of the speech program, started when it is first needed or
/// warmed up, and started again when it has stopped.
pub(crate) struct Hearing {
    /// Empty while a copy hears a recording, and put back once it has answered.
    running: tokio::sync::Mutex<Option<Listener>>,
    /// Goes up when voice messages are switched off, so a copy hearing a recording then
    /// is let go once it has answered.
    generation: AtomicU64,
    start: Start,
}

impl Default for Hearing {
    fn default() -> Self {
        Self {
            running: tokio::sync::Mutex::default(),
            generation: AtomicU64::default(),
            start: Arc::new(|helper: PathBuf, model: PathBuf| Box::pin(async move { start(&helper, &model).await })),
        }
    }
}

impl Hearing {
    /// Loads the model ahead of the first recording.
    pub(crate) async fn warm(&self, helper: &Path, model: &Path) {
        self.warm_since(self.generation.load(Ordering::SeqCst), helper, model).await;
    }

    /// The same, unless voice messages were switched off after `generation`.
    async fn warm_since(&self, generation: u64, helper: &Path, model: &Path) {
        let mut running = self.running.lock().await;
        if self.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        let listener = self.ready(running.take(), helper, model).await;
        // Switched off while it loaded, it is let go.
        if self.generation.load(Ordering::SeqCst) == generation {
            *running = listener.ok();
        }
    }

    /// Stops the running copy, now or as soon as it has answered or loaded.
    pub(crate) fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut running) = self.running.try_lock() {
            *running = None;
        }
    }

    /// Waits until no copy is running: one hearing a recording or loading finishes first, and
    /// one left is stopped and has ended, so its model file is free to delete.
    pub(crate) async fn stopped(&self) {
        let listener = self.running.lock().await.take();
        if let Some(Listener { child: Some(mut child), .. }) = listener {
            let _ = child.kill().await;
        }
    }

    /// What was said in a recording, as `hear` has it. After a long one another copy loads by itself, so the next
    /// recording is heard at once too: the answer does not wait for it, and a recording that comes meanwhile does.
    async fn hear_and_renew(self: &Arc<Self>, helper: &Path, model: &Path, recording: &[u8], times: bool) -> Result<Heard, String> {
        let generation = self.generation.load(Ordering::SeqCst);
        let heard = self.hear(helper, model, recording, times).await;
        if recording.len() > LONG_RECORDING_BYTES {
            let (hearing, helper, model) = (self.clone(), helper.to_path_buf(), model.to_path_buf());
            tokio::spawn(async move { hearing.warm_since(generation, &helper, &model).await });
        }
        heard
    }

    /// What was said in a recording, and with `times` when each word was, heard by the running
    /// copy. One that stopped since its last recording is started again, once. One that heard a
    /// long recording is ended.
    pub(crate) async fn hear(&self, helper: &Path, model: &Path, recording: &[u8], times: bool) -> Result<Heard, String> {
        let generation = self.generation.load(Ordering::SeqCst);
        let mut running = self.running.lock().await;
        let mut started_again = false;
        loop {
            let fresh = running.as_ref().is_none_or(|listener| listener.model != model);
            // Held here while it hears, so a copy whose answer nobody waits for any more, as when the App went away,
            // ends with this call. Kept, it would give that answer to the next recording.
            let mut listener = self.ready(running.take(), helper, model).await?;
            let answer = tokio::time::timeout(TRANSCRIBE_LIMIT, ask(&mut listener.stdin, &mut listener.stdout, recording, times)).await;
            match answer {
                Ok(Ok(heard)) => {
                    let long = recording.len() > LONG_RECORDING_BYTES;
                    if !long && self.generation.load(Ordering::SeqCst) == generation {
                        *running = Some(listener);
                    }
                    return heard;
                }
                Ok(Err(error)) => {
                    if fresh || started_again {
                        tracing::warn!("{HELPER} stopped while hearing a recording: {error}");
                        return Err(COULD_NOT.into());
                    }
                    started_again = true;
                }
                Err(_) => return Err("Turning the recording into text took too long.".into()),
            }
        }
    }

    /// The running copy when it is alive and has `model`, or else a new one, once that is loaded.
    async fn ready(&self, running: Option<Listener>, helper: &Path, model: &Path) -> Result<Listener, String> {
        if let Some(mut listener) = running {
            if listener.model == model && listener.alive() {
                return Ok(listener);
            }
        }
        (self.start)(helper.to_path_buf(), model.to_path_buf()).await
    }
}

async fn start(helper: &Path, model: &Path) -> Result<Listener, String> {
    let loading = Instant::now();
    let mut command = Command::new(helper);
    command.arg(model).arg("--serve").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    {
        // No console window for it.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|error| {
        tracing::warn!("{HELPER} did not start: {error}");
        COULD_NOT.to_string()
    })?;
    // What it says about itself goes to the log, and its pipe never fills.
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::warn!("{HELPER}: {line}");
            }
        });
    }
    let (Some(stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(COULD_NOT.into());
    };
    match tokio::time::timeout(LOAD_LIMIT, read_frame(&mut stdout)).await {
        Ok(Ok((READY, _))) => {
            tracing::info!(ms = loading.elapsed().as_millis() as u64, "the speech model is loaded");
            Ok(Listener { model: model.to_path_buf(), child: Some(child), stdin: Box::new(stdin), stdout: Box::new(stdout) })
        }
        Ok(Ok((kind, _))) => {
            tracing::warn!("{HELPER} answered {kind} before it was ready");
            Err(COULD_NOT.into())
        }
        Ok(Err(error)) => {
            let ended = child.wait().await.map(|status| status.to_string()).unwrap_or_default();
            tracing::warn!("{HELPER} did not load the model ({ended}): {error}");
            Err(COULD_NOT.into())
        }
        Err(_) => {
            tracing::warn!("{HELPER} took longer than {LOAD_LIMIT:?} to load the model");
            Err(COULD_NOT.into())
        }
    }
}

/// Hands the program a recording and reads its answer: the words, with `times` each with its time,
/// or a failure in words. An error is the program itself failing, such as having stopped.
async fn ask(
    stdin: &mut (impl AsyncWrite + Unpin),
    stdout: &mut (impl AsyncRead + Unpin),
    recording: &[u8],
    times: bool,
) -> std::io::Result<Result<Heard, String>> {
    let length = u32::try_from(recording.len()).map_err(|_| std::io::Error::other("the recording is too long"))?;
    stdin.write_all(&[if times { WITH_TIMES } else { PLAIN }]).await?;
    stdin.write_all(&length.to_le_bytes()).await?;
    stdin.write_all(recording).await?;
    stdin.flush().await?;
    match read_frame(stdout).await? {
        (HEARD, body) if !times => Ok(Ok(Heard { text: String::from_utf8_lossy(&body).trim().to_string(), words: Vec::new() })),
        // One recording went in, so one answer is in the list.
        (TIMED, body) if times => match serde_json::from_slice::<Vec<Heard>>(&body).map(|heard| heard.into_iter().next()) {
            Ok(Some(heard)) => Ok(Ok(Heard { text: heard.text.trim().to_string(), ..heard })),
            unreadable => {
                tracing::warn!("{HELPER} gave a recording's words in a way that cannot be read: {:?}", unreadable.err());
                Ok(Err(COULD_NOT.into()))
            }
        },
        (FAILED, body) => {
            tracing::warn!("{HELPER} could not hear a recording: {}", String::from_utf8_lossy(&body));
            Ok(Err(COULD_NOT.into()))
        }
        (kind, _) => Err(std::io::Error::other(format!("an answer of kind {kind}"))),
    }
}

/// One answer: its kind and body. Anything that is not a frame is an error.
async fn read_frame(stdout: &mut (impl AsyncRead + Unpin)) -> std::io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 9];
    stdout.read_exact(&mut head).await?;
    if &head[..4] != FRAME {
        return Err(std::io::Error::other(format!("it wrote {:?} where an answer belongs", String::from_utf8_lossy(&head))));
    }
    let length = u32::from_le_bytes(head[5..9].try_into().expect("four bytes")) as usize;
    if length > 1024 * 1024 {
        return Err(std::io::Error::other("an answer longer than any message"));
    }
    let mut body = vec![0u8; length];
    stdout.read_exact(&mut body).await?;
    Ok((head[4], body))
}

pub(crate) struct Speech {
    /// Where the model is kept.
    pub(crate) dir: Mutex<PathBuf>,
    /// `unimatrix-speech`, where it was found.
    pub(crate) helper: Mutex<Option<PathBuf>>,
    pub(crate) model: Mutex<Model>,
    state: Mutex<VoiceMessages>,
    download: Mutex<Option<JoinHandle<()>>>,
    /// One recording at a time, so two never compete for the processor.
    one_at_a_time: Semaphore,
    hearing: Arc<Hearing>,
    pub(crate) transcribe: Mutex<Transcribe>,
    /// The speaking voice (Phonon 40M or NeuTTS Mini 1), which says agents' lines for the Apps.
    /// Its model downloads with the speech model, into the same folder, and is loaded while voice messages are on.
    pub(crate) speaker: Arc<Speaker>,
    pub(crate) say: Mutex<Say>,
    /// Agents' lines being said now, and a wake-up when the last is done.
    lines: AtomicUsize,
    quiet: tokio::sync::Notify,
}

/// An agent's line being said, counted while it lasts, so names said ahead wait for it.
struct LineSaying<'a>(&'a Speech);

impl<'a> LineSaying<'a> {
    fn new(speech: &'a Speech) -> Self {
        speech.lines.fetch_add(1, Ordering::SeqCst);
        Self(speech)
    }
}

impl Drop for LineSaying<'_> {
    fn drop(&mut self) {
        if self.0.lines.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.quiet.notify_waiters();
        }
    }
}

impl Speech {
    pub(crate) fn new(dir: PathBuf, voices: Arc<VoiceStore>) -> Self {
        let hearing = Arc::new(Hearing::default());
        let speaker = Arc::new(Speaker::new(dir.clone(), voices));
        Self {
            dir: Mutex::new(dir),
            helper: Mutex::new(helper_path()),
            model: Mutex::default(),
            state: Mutex::default(),
            download: Mutex::default(),
            one_at_a_time: Semaphore::new(1),
            transcribe: Mutex::new(transcriber(hearing.clone())),
            hearing,
            say: Mutex::new(sayer(speaker.clone())),
            speaker,
            lines: AtomicUsize::new(0),
            quiet: tokio::sync::Notify::new(),
        }
    }

    /// Keeps both models in `dir`.
    pub(crate) fn keep_in(&self, dir: PathBuf) {
        *self.dir.lock().expect("dir lock") = dir.clone();
        self.speaker.set_root(dir);
    }

    /// `unimatrix-speech` is here, so Voice can work on this machine.
    pub(crate) fn installed(&self) -> bool {
        self.helper.lock().expect("helper lock").is_some()
    }

    /// Agents' lines can be said here: voice messages are on and either the picked speaking model or
    /// its standby is ready.
    pub(crate) fn speaks(&self) -> bool {
        self.status().ready() && self.speaker.ready()
    }

    /// Says one sentence for an App, in `voice` (or default) and `lang` (or English). A name in the
    /// announcer's voice is said once and kept; an agent's line is always said afresh, and goes before names.
    pub(crate) async fn speak(&self, text: String, voice: Option<String>, lang: Option<String>) -> Result<Spoken, String> {
        let name = voice.as_deref() == Some(ANNOUNCER);
        if name {
            if let Some(kept) = self.kept_name(&text) {
                return Ok(kept);
            }
        }
        let _line = (!name).then(|| LineSaying::new(self));
        let asked = Instant::now();
        let say = self.say.lock().expect("say lock").clone();
        let spoken = say(text.clone(), voice, lang).await;
        if let Ok(spoken) = &spoken {
            tracing::info!(
                seconds = format!("{:.1}", spoken.samples.len() as f64 / spoken.rate.max(1) as f64),
                ms = asked.elapsed().as_millis() as u64,
                voice = spoken.voice,
                "a sentence said"
            );
            // Said in the default voice, because the announcer's was not here, it is not kept.
            if name && spoken.voice == ANNOUNCER {
                self.keep_name(&text, spoken);
            }
        }
        spoken
    }

    /// Where a name is kept: its text's SHA-256, so any name makes a plain file name.
    fn name_path(&self, text: &str) -> PathBuf {
        self.speaker.names_dir().join(format!("{}.pcm", hex::encode(Sha256::digest(text.as_bytes()))))
    }

    /// A name said and kept already.
    pub(crate) fn has_name(&self, text: &str) -> bool {
        self.name_path(text).is_file()
    }

    /// A kept name: its rate (4 bytes) and then 16-bit samples, all little-endian.
    fn kept_name(&self, text: &str) -> Option<Spoken> {
        let bytes = std::fs::read(self.name_path(text)).ok()?;
        let rate = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?);
        let samples = bytes[4..].chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32767.0).collect();
        Some(Spoken { rate, samples, voice: ANNOUNCER.into() })
    }

    fn keep_name(&self, text: &str, spoken: &Spoken) {
        let path = self.name_path(text);
        let mut bytes = spoken.rate.to_le_bytes().to_vec();
        bytes.extend(spoken.samples.iter().flat_map(|sample| ((sample.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()));
        let partial = path.with_extension("part");
        let kept = std::fs::create_dir_all(self.speaker.names_dir())
            .and_then(|_| std::fs::write(&partial, &bytes))
            .and_then(|_| std::fs::rename(&partial, &path));
        if let Err(error) = kept {
            tracing::warn!("a name could not be kept: {error}");
        }
    }

    /// Lets go of every kept name but `names`.
    pub(crate) fn keep_only_names(&self, names: &[String]) {
        let wanted: std::collections::HashSet<PathBuf> = names.iter().map(|name| self.name_path(name)).collect();
        let Ok(entries) = std::fs::read_dir(self.speaker.names_dir()) else { return };
        for path in entries.flatten().map(|entry| entry.path()) {
            if !wanted.contains(&path) {
                remove_if_there(&path);
            }
        }
    }

    /// Returns once no agent's line is being said, so a name said ahead never holds one up.
    pub(crate) async fn lines_said(&self) {
        loop {
            let quiet = self.quiet.notified();
            tokio::pin!(quiet);
            quiet.as_mut().enable();
            if self.lines.load(Ordering::SeqCst) == 0 {
                return;
            }
            quiet.await;
        }
    }

    /// Starts the speech program and loads its model, so the first message is heard at once.
    fn warm(&self) {
        let helper = self.helper.lock().expect("helper lock").clone().filter(|helper| helper.is_file());
        if let (Some(helper), Some(model)) = (helper, self.ready_model()) {
            let hearing = self.hearing.clone();
            tokio::spawn(async move { hearing.warm(&helper, &model).await });
        }
    }

    pub(crate) fn status(&self) -> VoiceMessages {
        let mut status = self.state.lock().expect("speech lock").clone();
        status.model = self.speaker.model().as_str().to_string();
        status.quality = self.speaker.quality().as_str().to_string();
        if status.on {
            if status.voice_error.is_none() {
                status.voice_error = self.speaker.picked_start_error();
            }
            status.active_model = self.speaker.active_model().map(|model| model.as_str().to_string());
            status.fallback_reason = self.speaker.fallback_reason(status.voice_downloading.is_some());
        } else {
            status.active_model = None;
            status.fallback_reason = None;
        }
        status
    }

    /// Picks Phonon 40M or NeuTTS Mini 1. While Voice is on, switches without restarting the Bridge
    /// Service and without cutting off any sentence being spoken; downloads only the picked model if
    /// missing, keeping the other model's files on disk.
    pub(crate) fn set_model(self: &Arc<Self>, model: VoiceModel, done: impl Fn() + Send + Sync + 'static) {
        let previous = self.speaker.model();
        self.speaker.set_model(model);
        self.speaker.clear_start_errors();
        let done: Arc<dyn Fn() + Send + Sync> = Arc::new(done);
        self.sync_voice_change(done, || {
            if previous != model {
                self.speaker.stop_other();
            }
        });
    }

    /// Picks 4-bit (`q4k`) or 8-bit (`q8`) Phonon weights. Downloads only when Voice is on and Phonon
    /// is the picked model; otherwise stores the choice without downloading Phonon.
    pub(crate) fn set_quality(self: &Arc<Self>, quality: VoiceQuality, done: impl Fn() + Send + Sync + 'static) {
        self.speaker.set_quality(quality);
        let done: Arc<dyn Fn() + Send + Sync> = Arc::new(done);
        if self.speaker.model() != VoiceModel::Phonon {
            done();
            return;
        }
        self.sync_voice_change(done, || {
            self.speaker.remove_unused_phonon_weights();
        });
    }

    /// Shared follow-up for `set_model` and `set_quality`: if Voice is on and the speech model is
    /// already here, stops any running voice download and either warms the ready model or downloads it.
    fn sync_voice_change(self: &Arc<Self>, done: Arc<dyn Fn() + Send + Sync>, on_ready: impl FnOnce()) {
        self.speaker.set_on_change(done.clone());
        if !self.status().on {
            done();
            return;
        }
        let expected = self.model.lock().expect("model lock").bytes;
        let stt_present = std::fs::metadata(self.model_path()).is_ok_and(|file| file.len() == expected);
        if !stt_present {
            done();
            return;
        }
        let mut download = self.download.lock().expect("download lock");
        if let Some(task) = download.take() {
            task.abort();
        }
        if self.speaker.picked_ready() {
            on_ready();
            self.set_status(|state| {
                state.voice_downloading = None;
                state.voice_error = None;
            });
            self.speaker.warm();
            done();
            return;
        }
        self.spawn_voice_download(&mut download, done);
    }

    fn begin_voice_download(&self, done: &(dyn Fn() + Send + Sync)) -> u64 {
        let total = self.speaker.picked_total_bytes().max(1);
        self.set_status(|state| {
            state.voice_downloading = Some(0);
            state.voice_error = None;
        });
        if self.speaker.ready() {
            self.speaker.warm();
        }
        done();
        total
    }

    async fn finish_voice_download(&self, total: u64, done: &(dyn Fn() + Send + Sync)) {
        let outcome = self
            .speaker
            .download_picked(|arrived| {
                let percent = (arrived * 100 / total).min(99) as u8;
                self.set_status(|state| state.voice_downloading = Some(percent));
            })
            .await;
        self.set_status(|state| {
            state.voice_downloading = None;
            state.voice_error = outcome.as_ref().err().cloned();
        });
        if outcome.is_ok() {
            self.speaker.warm();
            tracing::info!(model = self.speaker.model().as_str(), "speaking voice is ready");
        } else if let Err(error) = &outcome {
            tracing::warn!("speaking voice did not download: {error}");
        }
        done();
    }

    fn spawn_voice_download(self: &Arc<Self>, slot: &mut Option<JoinHandle<()>>, done: Arc<dyn Fn() + Send + Sync>) {
        let total = self.begin_voice_download(done.as_ref());
        let speech = self.clone();
        *slot = Some(tokio::spawn(async move {
            speech.finish_voice_download(total, done.as_ref()).await;
        }));
    }

    fn set_status(&self, change: impl FnOnce(&mut VoiceMessages)) {
        change(&mut self.state.lock().expect("speech lock"));
    }

    fn model_path(&self) -> PathBuf {
        self.dir.lock().expect("dir lock").join(self.model.lock().expect("model lock").file)
    }

    /// Deletes the models of earlier versions, and any of their downloads left unfinished.
    fn remove_retired(&self) {
        let dir = self.dir.lock().expect("dir lock").clone();
        for retired in RETIRED_MODELS {
            let path = dir.join(retired);
            remove_if_there(&part_path(&path));
            remove_if_there(&path);
        }
    }

    /// The model, once voice messages are on and it is all here.
    pub(crate) fn ready_model(&self) -> Option<PathBuf> {
        self.status().ready().then(|| self.model_path())
    }

    /// Voice messages on: ready at once when the model is here, otherwise it is
    /// fetched. `done` is called whenever that changes what the Apps may send.
    pub(crate) fn switch_on(self: &Arc<Self>, done: impl Fn() + Send + Sync + 'static) {
        let done: Arc<dyn Fn() + Send + Sync> = Arc::new(done);
        self.speaker.set_on_change(done.clone());
        let mut download = self.download.lock().expect("download lock");
        if download.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        self.speaker.clear_start_errors();
        self.remove_retired();
        let expected = self.model.lock().expect("model lock").bytes;
        let present = std::fs::metadata(self.model_path()).is_ok_and(|file| file.len() == expected);
        if !self.installed() {
            self.set_status(|state| {
                *state = VoiceMessages {
                    on: true,
                    error: Some("This Bridge Service was installed without voice messages.".into()),
                    downloading: None,
                    ..Default::default()
                }
            });
            done();
            return;
        }
        if present {
            self.set_status(|state| *state = VoiceMessages { on: true, ..Default::default() });
            self.warm();
            if self.speaker.picked_ready() {
                self.speaker.warm();
                done();
                return;
            }
            self.spawn_voice_download(&mut download, done);
            return;
        }
        self.set_status(|state| *state = VoiceMessages { on: true, downloading: Some(0), error: None, ..Default::default() });
        let speech = self.clone();
        *download = Some(tokio::spawn(async move {
            let outcome = speech.fetch().await;
            let failed = outcome.is_err();
            speech.set_status(|state| {
                state.downloading = None;
                state.error = outcome.err();
            });
            done();
            if failed {
                return;
            }
            speech.warm();
            if !speech.speaker.picked_ready() {
                let total = speech.begin_voice_download(done.as_ref());
                speech.finish_voice_download(total, done.as_ref()).await;
                return;
            }
            speech.speaker.warm();
            done();
        }));
    }

    /// Voice messages off: any download stops, speech and voice helpers stop, and both speaking
    /// models and the STT model are deleted. User custom voices in `<data_dir>/voices/` are never touched.
    pub(crate) fn switch_off(self: &Arc<Self>) {
        if let Some(task) = self.download.lock().expect("download lock").take() {
            task.abort();
        }
        self.hearing.stop();
        self.set_status(|state| *state = VoiceMessages::default());
        let model = self.model_path();
        remove_if_there(&part_path(&model));
        let stt_left = std::fs::remove_file(&model).is_err() && model.exists();
        self.remove_retired();
        self.speaker.remove_all();
        if stt_left || self.speaker.model_folders_exist() {
            // A running helper still holds open file handles on Windows: wait for it to end, then delete.
            let speech = self.clone();
            tokio::spawn(async move {
                speech.hearing.stopped().await;
                speech.speaker.stopped_all().await;
                for _ in 0..20 {
                    if speech.status().on {
                        return;
                    }
                    let _ = std::fs::remove_file(&model);
                    speech.speaker.remove_all();
                    if !model.exists() && !speech.speaker.model_folders_exist() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                if model.exists() {
                    tracing::warn!("could not delete {}", model.display());
                }
            });
        }
    }

    /// Downloads the model beside where it goes, checks it, then moves it in. Tries the CDN first,
    /// falling back to Hugging Face if configured.
    async fn fetch(&self) -> Result<(), String> {
        let model = self.model.lock().expect("model lock").clone();
        let path = self.model_path();
        let part = part_path(&path);
        let failed = |error: &dyn std::fmt::Display| {
            tracing::warn!("the speech model did not download: {error}");
            "The speech model could not be downloaded.".to_string()
        };
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir).await.map_err(|error| failed(&error))?;
        }
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(60))
            .build()
            .map_err(|error| failed(&error))?;
        let mut urls = vec![model.url.clone()];
        if let Some(fallback) = model.fallback_url.clone().filter(|url| url != &model.url) {
            urls.push(fallback);
        }
        let mut last_error = "The speech model could not be downloaded.".to_string();
        for url in urls {
            let mut response = match client.get(&url).send().await.and_then(|response| response.error_for_status()) {
                Ok(response) => response,
                Err(error) => {
                    last_error = failed(&error);
                    continue;
                }
            };
            let mut file = tokio::fs::File::create(&part).await.map_err(|error| failed(&error))?;
            let mut hasher = Sha256::new();
            let mut arrived: u64 = 0;
            let mut cut_off = false;
            loop {
                match response.chunk().await {
                    Ok(Some(chunk)) => {
                        hasher.update(&chunk);
                        file.write_all(&chunk).await.map_err(|error| failed(&error))?;
                        arrived += chunk.len() as u64;
                        let percent = (arrived * 100 / model.bytes.max(1)).min(99) as u8;
                        self.set_status(|state| state.downloading = Some(percent));
                    }
                    Ok(None) => break,
                    Err(error) => {
                        last_error = failed(&error);
                        cut_off = true;
                        break;
                    }
                }
            }
            if cut_off {
                let _ = tokio::fs::remove_file(&part).await;
                continue;
            }
            file.flush().await.map_err(|error| failed(&error))?;
            drop(file);
            if hex::encode(hasher.finalize()) != model.sha256 {
                let _ = tokio::fs::remove_file(&part).await;
                tracing::warn!("the speech model arrived damaged from {url} ({arrived} bytes)");
                last_error = "The speech model arrived damaged.".into();
                continue;
            }
            tokio::fs::rename(&part, &path).await.map_err(|error| failed(&error))?;
            tracing::info!("the speech model is ready");
            return Ok(());
        }
        Err(last_error)
    }

    /// What was said in a recording of 16 kHz mono 16-bit samples, and with `times` when each word was.
    pub(crate) async fn transcribe(&self, model: PathBuf, recording: Vec<u8>, times: bool) -> Result<Heard, String> {
        let asked = Instant::now();
        let _turn = self.one_at_a_time.acquire().await.map_err(|_| "Voice messages are stopping.".to_string())?;
        let waited = asked.elapsed();
        let transcribe = self.transcribe.lock().expect("transcribe lock").clone();
        // 16 kHz, two bytes a sample.
        let seconds = recording.len() as f64 / 32_000.0;
        let heard = transcribe(model, recording, times).await;
        tracing::info!(
            seconds = format!("{seconds:.1}"),
            waited_ms = waited.as_millis() as u64,
            hearing_ms = (asked.elapsed() - waited).as_millis() as u64,
            heard = heard.is_ok(),
            piece = times,
            "a voice message"
        );
        heard
    }
}

/// Where a model downloads to before it is checked: its own name with `.part` added.
fn part_path(model: &Path) -> PathBuf {
    let mut name = model.file_name().unwrap_or_default().to_owned();
    name.push(".part");
    model.with_file_name(name)
}

fn remove_if_there(path: &Path) {
    if let Err(error) = std::fs::remove_file(path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!("could not delete {}: {error}", path.display());
        }
    }
}

/// `unimatrix-speech`, installed beside the Bridge Service.
fn helper_path() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.with_file_name(format!("{HELPER}{}", std::env::consts::EXE_SUFFIX));
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real program and model: `UNIMATRIX_SPEECH_HELPER`, `UNIMATRIX_SPEECH_MODEL`
    /// and `UNIMATRIX_SPEECH_SAMPLE`, a raw 16 kHz mono 16-bit recording. With
    /// `UNIMATRIX_SPEECH_WORDS`, the words it must hear; without, "UniMatrix".
    #[tokio::test]
    #[ignore = "needs unimatrix-speech, the model and a recording"]
    async fn the_running_program_hears_one_recording_after_another_without_loading_again() {
        let path = |name: &str| PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set")));
        let recording = std::fs::read(path("UNIMATRIX_SPEECH_SAMPLE")).unwrap();
        let words = std::env::var("UNIMATRIX_SPEECH_WORDS").unwrap_or_else(|_| "UniMatrix".into());
        let (helper, model) = (path("UNIMATRIX_SPEECH_HELPER"), path("UNIMATRIX_SPEECH_MODEL"));
        let hearing = Hearing::default();
        let loading = Instant::now();
        hearing.warm(&helper, &model).await;
        let loaded = loading.elapsed();
        for take in 0..3 {
            let asked = Instant::now();
            let text = hearing.hear(&helper, &model, &recording, false).await.unwrap().text;
            let took = asked.elapsed();
            println!("loaded in {loaded:?}; take {take} heard in {took:?}: {text}");
            // A name the model has not learned can come out in two words: "Uni Matrix".
            let plain = |text: &str| text.to_lowercase().replace([' ', ',', '.'], "");
            assert!(plain(&text).contains(&plain(&words)), "{text}");
        }
        let pid = hearing.running.lock().await.as_ref().unwrap().child.as_ref().unwrap().id();
        hearing.hear(&helper, &model, &recording, false).await.unwrap();
        assert_eq!(hearing.running.lock().await.as_ref().unwrap().child.as_ref().unwrap().id(), pid, "the same copy heard every recording");
        // A copy that dies is started again, and the recording is still heard.
        hearing.running.lock().await.as_mut().unwrap().child.as_mut().unwrap().kill().await.unwrap();
        let text = hearing.hear(&helper, &model, &recording, false).await.unwrap().text;
        assert!(!text.is_empty());
        assert_ne!(hearing.running.lock().await.as_ref().unwrap().child.as_ref().unwrap().id(), pid, "a new copy heard it");
    }

    /// A recording packed with Opus, as an App sends it now, is heard as the same words as its samples:
    /// `UNIMATRIX_SPEECH_HELPER`, `UNIMATRIX_SPEECH_MODEL` and `UNIMATRIX_SPEECH_SAMPLE`, 16 kHz mono
    /// 16-bit samples of speech.
    #[tokio::test]
    #[ignore = "needs unimatrix-speech, the model and a recording"]
    async fn a_recording_packed_with_opus_is_heard_as_the_same_words() {
        let path = |name: &str| PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set")));
        let recording = std::fs::read(path("UNIMATRIX_SPEECH_SAMPLE")).unwrap();
        let (helper, model) = (path("UNIMATRIX_SPEECH_HELPER"), path("UNIMATRIX_SPEECH_MODEL"));
        let samples: Vec<f32> = recording.chunks_exact(2).map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0).collect();
        let packed = unimatrix_speech_codec::pack(&samples, SAMPLE_RATE).unwrap();
        let unpacked: Vec<u8> = unimatrix_speech_codec::unpack(&packed, SAMPLE_RATE).unwrap().iter().flat_map(|sample| sample.to_le_bytes()).collect();
        let hearing = Hearing::default();
        hearing.warm(&helper, &model).await;
        let as_said = hearing.hear(&helper, &model, &recording, false).await.unwrap().text;
        let as_packed = hearing.hear(&helper, &model, &unpacked, false).await.unwrap().text;
        let seconds = samples.len() as f32 / SAMPLE_RATE as f32;
        println!("{seconds:.1} s: {} bytes as samples, {} packed ({:.1}x smaller)", recording.len(), packed.len(), recording.len() as f32 / packed.len() as f32);
        println!("as samples: {as_said}\npacked:     {as_packed}");
        let words = |text: &str| text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_string).collect::<Vec<_>>();
        assert_eq!(words(&as_packed), words(&as_said));
    }

    /// Switching voice off deletes the model even while the program has it loaded, or is
    /// loading it: `UNIMATRIX_SPEECH_HELPER` and `UNIMATRIX_SPEECH_MODEL`, copied first.
    #[tokio::test]
    #[ignore = "needs unimatrix-speech and the model"]
    async fn switching_off_deletes_the_model_the_running_program_holds() {
        let path = |name: &str| PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set")));
        let dir = tempfile::tempdir().unwrap();
        let speech = Arc::new(Speech::new(dir.path().to_path_buf(), Arc::new(VoiceStore::new(dir.path().join("voices")))));
        let file = speech.model.lock().unwrap().file;
        std::fs::copy(path("UNIMATRIX_SPEECH_MODEL"), dir.path().join(file)).unwrap();
        speech.model.lock().unwrap().bytes = std::fs::metadata(dir.path().join(file)).unwrap().len();
        crate::speaker::tests::pretend_downloaded_phonon(dir.path(), VoiceQuality::Q4k);
        *speech.helper.lock().unwrap() = Some(path("UNIMATRIX_SPEECH_HELPER"));
        let wait_for = |what: &'static str, done: Box<dyn Fn() -> bool>| async move {
            for _ in 0..200 {
                if done() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("{what} did not happen");
        };
        for (round, loaded) in [(0, true), (1, false)] {
            // `warm` runs the real program, as the Bridge Service does.
            let warm = |speech: &Arc<Speech>| {
                let (hearing, helper, model) = (speech.hearing.clone(), path("UNIMATRIX_SPEECH_HELPER"), dir.path().join(file));
                tokio::spawn(async move { hearing.warm(&helper, &model).await })
            };
            speech.switch_on(|| {});
            assert!(speech.status().ready(), "round {round}");
            let warming = warm(&speech);
            if loaded {
                warming.await.unwrap();
                assert!(speech.hearing.running.lock().await.is_some(), "loaded and running");
            } else {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            speech.switch_off();
            let model = dir.path().join(file);
            wait_for("the model's deletion", Box::new(move || !model.exists())).await;
            speech.hearing.stopped().await;
            assert!(speech.hearing.running.lock().await.is_none(), "round {round}: nothing left running");
            // Put it back for the next round.
            std::fs::copy(path("UNIMATRIX_SPEECH_MODEL"), dir.path().join(file)).unwrap();
            crate::speaker::tests::pretend_downloaded_phonon(dir.path(), VoiceQuality::Q4k);
        }
    }

    #[tokio::test]
    async fn a_speech_program_that_fails_is_reported_in_words() {
        let missing = std::env::temp_dir().join("no-such-unimatrix-speech");
        let hearing = Hearing::default();
        let refused = hearing.hear(&missing, Path::new("model.bin"), &[0; 32], false).await.unwrap_err();
        assert_eq!(refused, COULD_NOT);
        // One that starts but never says it is ready, such as this test program given other
        // arguments, is stopped and reported the same way.
        let wrong = std::env::current_exe().unwrap();
        let refused = hearing.hear(&wrong, Path::new("model.bin"), &[0; 32], false).await.unwrap_err();
        assert_eq!(refused, COULD_NOT);
        assert!(hearing.running.lock().await.is_none());
    }

    /// The program's side of `ask`, as `crates/speech/src/main.rs` answers.
    async fn answer(to: &mut (impl AsyncWrite + Unpin), kind: u8, body: &[u8]) -> std::io::Result<()> {
        to.write_all(FRAME).await?;
        to.write_all(&[kind]).await?;
        to.write_all(&(body.len() as u32).to_le_bytes()).await?;
        to.write_all(body).await
    }

    /// One recording as the program reads it: how it is wanted, its length and its samples.
    async fn next(from: &mut (impl AsyncRead + Unpin)) -> std::io::Result<(u8, Vec<u8>)> {
        let mut head = [0u8; 5];
        from.read_exact(&mut head).await?;
        let mut recording = vec![0u8; u32::from_le_bytes(head[1..].try_into().unwrap()) as usize];
        from.read_exact(&mut recording).await?;
        Ok((head[0], recording))
    }

    /// A speech program that needs no model: each copy answers every recording with its own number.
    struct StandIn {
        hearing: Arc<Hearing>,
        /// Each copy that loads uses up one of the first, and each answer one of the second. Without one it waits.
        loads: Arc<Semaphore>,
        answers: Arc<Semaphore>,
        started: Arc<AtomicUsize>,
        ended: Arc<AtomicUsize>,
    }

    impl StandIn {
        fn new(loads: usize, answers: usize) -> Self {
            let (loads, answers) = (Arc::new(Semaphore::new(loads)), Arc::new(Semaphore::new(answers)));
            let (started, ended) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
            let start: Start = {
                let (loads, answers, started, ended) = (loads.clone(), answers.clone(), started.clone(), ended.clone());
                Arc::new(move |_: PathBuf, model: PathBuf| {
                    let copy = started.fetch_add(1, Ordering::SeqCst) + 1;
                    let (loads, answers, ended) = (loads.clone(), answers.clone(), ended.clone());
                    Box::pin(async move {
                        loads.acquire().await.unwrap().forget();
                        let (stdin, mut recordings) = tokio::io::duplex(1 << 16);
                        let (mut out, stdout) = tokio::io::duplex(1 << 16);
                        tokio::spawn(async move {
                            // Until the Bridge Service lets go of it, which closes both.
                            while next(&mut recordings).await.is_ok() {
                                answers.acquire().await.unwrap().forget();
                                if answer(&mut out, HEARD, format!("copy {copy}").as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                            ended.fetch_add(1, Ordering::SeqCst);
                        });
                        Ok(Listener { model, child: None, stdin: Box::new(stdin), stdout: Box::new(stdout) })
                    })
                })
            };
            Self { hearing: Arc::new(Hearing { start, ..Hearing::default() }), loads, answers, started, ended }
        }

        /// Has a recording of so many bytes heard, and says which copy did.
        fn hear(&self, bytes: usize) -> impl Future<Output = String> {
            let hearing = self.hearing.clone();
            async move {
                let recording = vec![0; bytes];
                let heard = hearing.hear_and_renew(Path::new("speech"), Path::new("model"), &recording, false);
                tokio::time::timeout(Duration::from_secs(60), heard).await.expect("an answer").unwrap().text
            }
        }

        /// How many copies began to load and how many have ended, once everything has come to rest.
        async fn copies(&self) -> (usize, usize) {
            tokio::time::sleep(Duration::from_secs(1)).await;
            (self.started.load(Ordering::SeqCst), self.ended.load(Ordering::SeqCst))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_long_recording_another_copy_takes_over() {
        let program = StandIn::new(1, 100);
        for bytes in [MIN_RECORDING_BYTES, LONG_RECORDING_BYTES, MIN_RECORDING_BYTES] {
            assert_eq!(program.hear(bytes).await, "copy 1");
        }
        assert_eq!(program.copies().await, (1, 0), "up to two minutes the same copy hears them all");

        assert_eq!(program.hear(LONG_RECORDING_BYTES + 2).await, "copy 1", "answered, though no other copy can load yet");
        assert_eq!(program.copies().await, (2, 1), "it has ended, and another loads with nobody asking");
        let meanwhile = tokio::spawn(program.hear(MIN_RECORDING_BYTES));
        assert_eq!(program.copies().await, (2, 1));
        assert!(!meanwhile.is_finished(), "a recording that comes meanwhile waits for it");
        program.loads.add_permits(1);
        assert_eq!(meanwhile.await.unwrap(), "copy 2");
        assert_eq!(program.hear(MAX_RECORDING_BYTES).await, "copy 2");
        program.loads.add_permits(1);
        assert_eq!(program.copies().await, (3, 2), "and so after each long one");
    }

    #[tokio::test(start_paused = true)]
    async fn a_recording_right_behind_a_long_one_starts_the_other_copy_itself() {
        let program = StandIn::new(5, 100);
        let long = tokio::spawn(program.hear(LONG_RECORDING_BYTES + 2));
        let behind = tokio::spawn(program.hear(MIN_RECORDING_BYTES));
        assert_eq!(long.await.unwrap(), "copy 1");
        assert_eq!(behind.await.unwrap(), "copy 2");
        assert_eq!(program.copies().await, (2, 1), "and no third one loads");
    }

    #[tokio::test(start_paused = true)]
    async fn with_voice_switched_off_no_copy_is_left_after_a_long_recording() {
        // Switched off right after the answer, before another copy began to load.
        let program = StandIn::new(5, 100);
        assert_eq!(program.hear(LONG_RECORDING_BYTES + 2).await, "copy 1");
        program.hearing.stop();
        assert_eq!(program.copies().await, (1, 1));

        // While the other copy loads.
        let program = StandIn::new(1, 100);
        assert_eq!(program.hear(LONG_RECORDING_BYTES + 2).await, "copy 1");
        assert_eq!(program.copies().await, (2, 1));
        program.hearing.stop();
        program.loads.add_permits(1);
        assert_eq!(program.copies().await, (2, 2));

        // While the recording is heard.
        let program = StandIn::new(5, 0);
        let heard = tokio::spawn(program.hear(LONG_RECORDING_BYTES + 2));
        assert_eq!(program.copies().await, (1, 0));
        program.hearing.stop();
        program.answers.add_permits(1);
        assert_eq!(heard.await.unwrap(), "copy 1");
        assert_eq!(program.copies().await, (1, 1));
        assert!(program.hearing.running.lock().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_nobody_waited_for_never_goes_to_the_next_recording() {
        let program = StandIn::new(5, 0);
        let left = tokio::spawn(program.hear(MIN_RECORDING_BYTES));
        assert_eq!(program.copies().await, (1, 0));
        // As when the App that sent it goes away.
        left.abort();
        program.answers.add_permits(2);
        assert_eq!(program.hear(MIN_RECORDING_BYTES).await, "copy 2");
        assert_eq!(program.copies().await, (2, 1));
    }

    #[tokio::test]
    async fn a_recording_goes_in_with_its_length_and_the_words_come_back_framed() {
        let (mut bridge_in, mut program_out) = tokio::io::duplex(1 << 16);
        let (mut program_in, mut bridge_out) = tokio::io::duplex(1 << 16);
        let program = tokio::spawn(async move {
            assert_eq!(next(&mut program_in).await.unwrap(), (PLAIN, vec![1, 2, 3, 4]));
            answer(&mut program_out, HEARD, b" Add tests. ").await.unwrap();
            assert_eq!(next(&mut program_in).await.unwrap(), (WITH_TIMES, vec![5, 6]));
            let timed = br#"[{"text":" Add tests.","frame_sec":0.080000,"words":[{"w":"Add","start":0.240,"end":0.400,"conf":0.9912},{"w":"tests.","start":0.480,"end":0.960,"conf":0.9801}],"tokens":[{"id":7,"t":0.240,"conf":0.9912}]}]"#;
            answer(&mut program_out, TIMED, timed).await.unwrap();
            // Silence with times: no text and no words.
            assert_eq!(next(&mut program_in).await.unwrap(), (WITH_TIMES, vec![0; 4]));
            answer(&mut program_out, TIMED, br#"[{"text":"","words":[],"tokens":[]}]"#).await.unwrap();
            next(&mut program_in).await.unwrap();
            answer(&mut program_out, FAILED, b"the recording could not be transcribed").await.unwrap();
            // Words with no times where times were asked for.
            next(&mut program_in).await.unwrap();
            answer(&mut program_out, HEARD, b"Add tests.").await.unwrap();
            // Then something that is not an answer, as stray output from the engine would be.
            program_out.write_all(b"loading weights...").await.unwrap();
        });
        let plain = Heard { text: "Add tests.".into(), words: Vec::new() };
        assert_eq!(ask(&mut bridge_out, &mut bridge_in, &[1, 2, 3, 4], false).await.unwrap(), Ok(plain));
        let word = |w: &str, start: f64, end: f64| Word { w: w.into(), start, end };
        let timed = Heard { text: "Add tests.".into(), words: vec![word("Add", 0.24, 0.4), word("tests.", 0.48, 0.96)] };
        assert_eq!(ask(&mut bridge_out, &mut bridge_in, &[5, 6], true).await.unwrap(), Ok(timed));
        assert_eq!(ask(&mut bridge_out, &mut bridge_in, &[0; 4], true).await.unwrap(), Ok(Heard::default()));
        assert_eq!(ask(&mut bridge_out, &mut bridge_in, &[0; 8], false).await.unwrap(), Err(COULD_NOT.into()));
        assert!(ask(&mut bridge_out, &mut bridge_in, &[0; 8], true).await.is_err(), "an answer of the other kind is the program failing");
        program.await.unwrap();
        let stray = read_frame(&mut bridge_in).await.unwrap_err();
        assert!(stray.to_string().contains("where an answer belongs"), "{stray}");
    }

    #[test]
    fn a_model_downloads_beside_itself_under_its_own_name() {
        assert_eq!(part_path(Path::new("speech/fluid-speech-pro-q8_0.gguf")), Path::new("speech/fluid-speech-pro-q8_0.gguf.part"));
        assert_eq!(part_path(Path::new("speech/ggml-large-v3-turbo-q5_0.bin")), Path::new("speech/ggml-large-v3-turbo-q5_0.bin.part"));
    }

    #[test]
    fn switching_off_deletes_the_model_and_those_of_earlier_versions_only() {
        let dir = tempfile::tempdir().unwrap();
        let speech = Arc::new(Speech::new(dir.path().to_path_buf(), Arc::new(VoiceStore::new(dir.path().join("voices")))));
        let current = speech.model.lock().unwrap().file;
        for name in [current, "fluid-speech-pro-q8_0.gguf.part", "ggml-large-v3-turbo-q5_0.bin", "ggml-large-v3-turbo-q5_0.bin.part", "notes.txt"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        speech.switch_off();
        let left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["notes.txt"]);
    }

    #[tokio::test]
    async fn switching_on_after_an_update_deletes_the_model_of_the_earlier_version() {
        let dir = tempfile::tempdir().unwrap();
        let speech = Arc::new(Speech::new(dir.path().to_path_buf(), Arc::new(VoiceStore::new(dir.path().join("voices")))));
        let current = speech.model.lock().unwrap().file;
        std::fs::write(dir.path().join("ggml-large-v3-turbo-q5_0.bin"), b"x").unwrap();
        let bytes = speech.model.lock().unwrap().bytes;
        std::fs::File::create(dir.path().join(current)).unwrap().set_len(bytes).unwrap();
        crate::speaker::tests::pretend_downloaded_phonon(dir.path(), VoiceQuality::Q4k);
        *speech.helper.lock().unwrap() = Some(dir.path().join("unimatrix-speech"));
        speech.switch_on(|| {});
        assert!(speech.status().ready());
        assert!(speech.speaks());
        assert!(!dir.path().join("ggml-large-v3-turbo-q5_0.bin").exists());
        assert!(dir.path().join(current).exists());
    }

    #[tokio::test]
    async fn a_speaking_voice_that_does_not_download_leaves_the_old_files_and_the_hearing() {
        let dir = tempfile::tempdir().unwrap();
        let speech = Arc::new(Speech::new(dir.path().to_path_buf(), Arc::new(VoiceStore::new(dir.path().join("voices")))));
        let current = {
            let mut model = speech.model.lock().unwrap();
            model.bytes = 1;
            model.file
        };
        std::fs::write(dir.path().join(current), b"x").unwrap();
        let old = dir.path().join("phonon").join("an-earlier-revision").join("model.q4k.gguf");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, b"old").unwrap();
        *speech.helper.lock().unwrap() = Some(dir.path().join("unimatrix-speech"));
        let voice_helper = dir.path().join("unimatrix-voice");
        std::fs::write(&voice_helper, b"helper").unwrap();
        *speech.speaker.neutts_helper().lock().unwrap() = Some(voice_helper);
        speech.speaker.set_model(VoiceModel::Neutts);
        // Both origins answer 404 to everything.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, axum::Router::<()>::new()).await });
        *speech.speaker.origins().lock().unwrap() = [origin.clone(), origin];

        // Switched on with NeuTTS, then switched to Phonon Q8, neither present at either origin.
        for switch_to_phonon in [false, true] {
            let told = Arc::new(Mutex::new(Vec::new()));
            let done = {
                let (speech, told) = (speech.clone(), told.clone());
                move || told.lock().unwrap().push(speech.status().voice_error)
            };
            if switch_to_phonon {
                speech.speaker.set_model(VoiceModel::Phonon);
                speech.set_quality(VoiceQuality::Q8, done);
            } else {
                speech.switch_on(done);
            }
            let download = speech.download.lock().unwrap().take().unwrap();
            download.await.unwrap();

            let failed = Some("The speaking voice files are not available on our CDN or Hugging Face.".to_string());
            assert_eq!(*told.lock().unwrap(), [None, failed.clone()], "a new try clears it, and the window hears of the failure");
            let status = speech.status();
            assert_eq!((status.voice_error.clone(), status.error.clone()), (failed, None));
            assert!(status.ready(), "recordings are still heard");
            assert!(!speech.speaks());
            assert!(old.exists(), "nothing is deleted before the new voice is here");
        }
    }

    #[tokio::test]
    async fn switching_between_models_downloads_nothing_when_both_are_present() {
        let dir = tempfile::tempdir().unwrap();
        let speech = Arc::new(Speech::new(dir.path().to_path_buf(), Arc::new(VoiceStore::new(dir.path().join("voices")))));
        let current = {
            let mut model = speech.model.lock().unwrap();
            model.bytes = 1;
            model.file
        };
        std::fs::write(dir.path().join(current), b"x").unwrap();
        *speech.helper.lock().unwrap() = Some(dir.path().join("unimatrix-speech"));
        crate::speaker::tests::pretend_downloaded_neutts(dir.path(), &speech.speaker);
        crate::speaker::tests::pretend_downloaded_phonon(dir.path(), VoiceQuality::Q4k);

        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().fallback(move || {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                axum::http::StatusCode::NOT_FOUND
            }
        });
        tokio::spawn(async move { axum::serve(listener, app).await });
        *speech.speaker.origins().lock().unwrap() = [origin.clone(), origin];

        speech.switch_on(|| {});
        assert_eq!(speech.status().active_model.as_deref(), Some("phonon"));

        speech.set_model(VoiceModel::Neutts, || {});
        assert_eq!(speech.status().model, "neutts");
        assert_eq!(speech.status().active_model.as_deref(), Some("neutts"));
        assert!(dir.path().join("phonon").exists(), "Phonon files stay");

        speech.set_model(VoiceModel::Phonon, || {});
        assert_eq!(speech.status().model, "phonon");
        assert_eq!(speech.status().active_model.as_deref(), Some("phonon"));
        assert!(dir.path().join("neutts").exists(), "NeuTTS files stay");
        assert_eq!(hits.load(Ordering::SeqCst), 0, "switching back and forth downloads nothing");
    }

    #[tokio::test]
    async fn with_neutts_missing_phonon_speaks_and_status_reports_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let speech = Arc::new(Speech::new(dir.path().to_path_buf(), Arc::new(VoiceStore::new(dir.path().join("voices")))));
        let current = {
            let mut model = speech.model.lock().unwrap();
            model.bytes = 1;
            model.file
        };
        std::fs::write(dir.path().join(current), b"x").unwrap();
        *speech.helper.lock().unwrap() = Some(dir.path().join("unimatrix-speech"));
        let voice_helper = dir.path().join("unimatrix-voice");
        std::fs::write(&voice_helper, b"helper").unwrap();
        *speech.speaker.neutts_helper().lock().unwrap() = Some(voice_helper);
        // Only Phonon is downloaded; NeuTTS is picked but missing.
        speech.speaker.set_model(VoiceModel::Neutts);
        crate::speaker::tests::pretend_downloaded_phonon(dir.path(), VoiceQuality::Q4k);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, axum::Router::<()>::new()).await });
        *speech.speaker.origins().lock().unwrap() = [origin.clone(), origin];

        speech.switch_on(|| {});
        let download = speech.download.lock().unwrap().take().unwrap();
        download.await.unwrap();

        let status = speech.status();
        assert!(speech.speaks(), "Phonon keeps speaking when NeuTTS is missing");
        assert_eq!(status.model, "neutts");
        assert_eq!(status.active_model.as_deref(), Some("phonon"));
        assert!(status.fallback_reason.as_deref().is_some_and(|r| r.contains("Phonon 40M")));
        assert_eq!(
            status.voice_error.as_deref(),
            Some("The speaking voice files are not available on our CDN or Hugging Face.")
        );
    }

    #[test]
    fn switching_off_deletes_both_models_but_keeps_custom_voices() {
        let dir = tempfile::tempdir().unwrap();
        let voices_dir = dir.path().join("custom-voices");
        let saved = voices_dir.join("custom-1");
        std::fs::create_dir_all(&saved).unwrap();
        std::fs::write(saved.join("Robin.wav"), b"wav").unwrap();

        let speech = Arc::new(Speech::new(dir.path().join("speech"), Arc::new(VoiceStore::new(voices_dir))));
        let speech_dir = dir.path().join("speech");
        crate::speaker::tests::pretend_downloaded_neutts(&speech_dir, &speech.speaker);
        crate::speaker::tests::pretend_downloaded_phonon(&speech_dir, VoiceQuality::Q4k);
        assert!(speech.speaker.ready());
        speech.switch_off();
        assert!(!speech.speaker.ready());
        assert!(!speech_dir.join("neutts").exists());
        assert!(!speech_dir.join("phonon").exists());
        assert!(saved.join("Robin.wav").is_file(), "custom voices survive Voice off");
    }
}
