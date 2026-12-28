//! Agents' spoken lines, made on this machine and sent to the Apps as audio, so no App needs a
//! voice of its own.
//!
//! Two models stand behind one [`VoiceEngine`] interface: Phonon 40M Multilingual (default,
//! in-process via `ptts`) and NeuTTS Mini 1 (through `unimatrix-voice`, supporting local custom
//! voices). Everything shared — voice slot names, sentence chunking, verified CDN/Hugging Face
//! downloads, switching without cutting off speech, and falling back so nobody falls silent — lives
//! here.

use crate::{
    neutts::Neutts,
    phonon::Phonon,
    voices::{is_builtin_slot_id, CustomVoiceRef, VoiceStore},
};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

pub use crate::phonon::VoiceQuality;
pub(crate) use crate::voices::ANNOUNCER;

/// Primary CDN mirroring the voice models and voices using the same `/resolve/` layout as Hugging Face.
pub(crate) const CDN_BASE: &str = "https://unimatrix-cdn.hypercoherence.com";
/// Fallback origin if the CDN is unreachable.
pub(crate) const HF_BASE: &str = "https://huggingface.co";

/// Plain user-facing sentence when speaking fails.
pub(crate) const COULD_NOT: &str = "The sentence could not be spoken.";

/// Safe per-call character budget so NeuTTS stays well below its 30-second limit.
const MAX_CHUNK_CHARS: usize = 220;
/// Shortest piece we will still try to split in half on [`SpeakError::Cut`].
const MIN_SPLIT_CHARS: usize = 20;

/// Which speaking model the owner picked in the Bridge Service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoiceModel {
    Neutts,
    #[default]
    Phonon,
}

impl VoiceModel {
    pub fn as_str(self) -> &'static str {
        match self {
            VoiceModel::Neutts => "neutts",
            VoiceModel::Phonon => "phonon",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "neutts" | "neutts-mini-1" => Some(VoiceModel::Neutts),
            "phonon" | "phonon-40m" => Some(VoiceModel::Phonon),
            _ => None,
        }
    }

    pub(crate) fn other(self) -> Self {
        match self {
            VoiceModel::Neutts => VoiceModel::Phonon,
            VoiceModel::Phonon => VoiceModel::Neutts,
        }
    }

    pub(crate) fn display_name(self) -> &'static str {
        match self {
            VoiceModel::Neutts => "NeuTTS Mini 1",
            VoiceModel::Phonon => "Phonon 40M",
        }
    }
}

/// Whether `name` is a known built-in voice slot an App may ask for: the announcer or one of the
/// seven named agent voices (not `"default"`, which is the unset slot).
pub(crate) fn is_known_voice_slot(name: &str) -> bool {
    name == ANNOUNCER || (name != "default" && is_builtin_slot_id(name))
}

/// One sentence, spoken: mono samples at `rate`.
#[derive(Debug)]
pub(crate) struct Spoken {
    pub rate: u32,
    pub samples: Vec<f32>,
    /// The voice it was said in: the one asked for, or `"default"` when that one is not here.
    pub voice: String,
}

/// Structured failure returned by [`VoiceEngine::speak`] so `Speaker` can split on `Cut`, skip
/// `Nothing`, and fall back to the standby engine on `StartFailed` without matching error strings.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SpeakError {
    Cut,
    Nothing,
    StartFailed(String),
    Failed(String),
}

impl SpeakError {
    fn into_message(self) -> String {
        match self {
            SpeakError::Cut => COULD_NOT.to_string(),
            SpeakError::Nothing => "That is not a sentence to say.".to_string(),
            SpeakError::StartFailed(message) | SpeakError::Failed(message) => message,
        }
    }
}

/// One pinned file a voice backend needs downloaded and SHA-256 verified.
#[derive(Clone, Debug)]
pub(crate) struct DownloadFile {
    pub relpath: String,
    pub local_path: PathBuf,
    pub sha256: &'static str,
    pub size: u64,
}

/// One spoken chunk handed to a [`VoiceEngine`] backend.
#[derive(Clone, Debug)]
pub(crate) struct SpeakRequest {
    pub text: String,
    pub slot: Option<String>,
    pub custom: Option<CustomVoiceRef>,
    pub lang: String,
}

pub(crate) type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The narrow border each speaking model implements (`neutts.rs`, `phonon.rs`).
pub(crate) trait VoiceEngine: Send + Sync {
    fn id(&self) -> VoiceModel;
    fn supports_custom_voices(&self) -> bool;
    fn set_root(&self, root: &Path);
    fn files(&self) -> Vec<DownloadFile>;
    fn folder(&self) -> PathBuf;
    fn names_dir(&self) -> PathBuf;
    fn ready(&self) -> bool;
    fn install_error(&self) -> Option<String>;
    fn start_error(&self) -> Option<String>;
    fn clear_start_error(&self);
    fn set_on_change(&self, on_change: Arc<dyn Fn() + Send + Sync>);
    fn cleanup_after_download(&self);
    fn after_download<'a>(&'a self, fetcher: &'a Fetcher) -> BoxFuture<'a, Result<(), String>>;
    fn warm(&self);
    fn speak<'a>(&'a self, req: SpeakRequest, fetcher: &'a Fetcher) -> BoxFuture<'a, Result<Spoken, SpeakError>>;
    fn stop(&self);
    fn stopped<'a>(&'a self) -> BoxFuture<'a, ()>;
}

/// Optional Hugging Face token on this computer (`HF_TOKEN` or `~/.cache/huggingface/token`),
/// used only if a download falls back to Hugging Face for a gated repo. Never printed or logged.
fn hf_token() -> Option<String> {
    if let Ok(token) = std::env::var("HF_TOKEN") {
        let trimmed = token.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    let path = PathBuf::from(home).join(".cache").join("huggingface").join("token");
    let token = std::fs::read_to_string(path).ok()?;
    let trimmed = token.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Where a downloaded file stages before atomic rename: its own name with `.part` added.
pub(crate) fn part_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".part");
    path.with_file_name(name)
}

/// Creates parent folders as needed and writes `bytes` to `path` via `<name>.part` + rename.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = part_path(path);
    std::fs::write(&partial, bytes)?;
    std::fs::rename(&partial, path)
}

/// Deletes every entry in `folder` other than `keep_revision`.
pub(crate) fn remove_retired_revisions(folder: &Path, keep_revision: &str) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy() != keep_revision {
            let path = entry.path();
            let result = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            if let Err(error) = result {
                tracing::warn!("could not delete retired voice folder {}: {error}", path.display());
            }
        }
    }
}

/// Shared verified downloader: tries UniMatrix's CDN first, then Hugging Face with `hf_token()`.
pub(crate) struct Fetcher {
    /// Where files are fetched from: the CDN, then Hugging Face. Only a test sets others.
    pub(crate) origins: Mutex<[String; 2]>,
    http: reqwest::Client,
}

impl Fetcher {
    pub(crate) fn new() -> Self {
        Self {
            origins: Mutex::new([CDN_BASE.to_string(), HF_BASE.to_string()]),
            http: reqwest::Client::new(),
        }
    }

    pub(crate) fn download_urls(&self, relpath: &str) -> [String; 2] {
        let origins = self.origins.lock().expect("origins lock").clone();
        origins.map(|origin| format!("{origin}/{relpath}"))
    }

    /// Downloads one file from the CDN first, falling back to Hugging Face with `hf_token()`,
    /// verifying exact byte length and SHA-256. Never prints or logs the token.
    pub(crate) async fn fetch_verified(
        &self,
        relpath: &str,
        sha256: &str,
        size: u64,
        timeout: Duration,
        mut on_bytes: impl FnMut(u64),
    ) -> Result<Vec<u8>, String> {
        let urls = self.download_urls(relpath);
        let mut last_error = "The speaking voice could not be downloaded.".to_string();
        let mut unavailable_count = 0usize;
        for (index, url) in urls.iter().enumerate() {
            let mut request = self.http.get(url).timeout(timeout);
            if index > 0 {
                if let Some(token) = hf_token() {
                    request = request.bearer_auth(token);
                }
            }
            let response = match request.send().await {
                Ok(response) => match response.error_for_status() {
                    Ok(ok) => ok,
                    Err(error) => {
                        let status = error.status().map(|s| s.as_u16());
                        tracing::warn!("voice download failed from {url} (HTTP {:?})", status);
                        if matches!(status, Some(401 | 403 | 404)) {
                            unavailable_count += 1;
                        }
                        last_error = "The speaking voice could not be downloaded.".to_string();
                        continue;
                    }
                },
                Err(error) => {
                    tracing::warn!("voice download failed from {url}: {error}");
                    last_error = "The speaking voice could not be downloaded.".to_string();
                    continue;
                }
            };
            let mut response = response;
            let mut bytes = Vec::with_capacity(size as usize);
            let mut cut_off = false;
            loop {
                match response.chunk().await {
                    Ok(Some(chunk)) => {
                        bytes.extend_from_slice(&chunk);
                        on_bytes(bytes.len() as u64);
                    }
                    Ok(None) => break,
                    Err(error) => {
                        tracing::warn!("voice download cut off from {url}: {error}");
                        last_error = "The download of the speaking voice was cut off.".to_string();
                        cut_off = true;
                        break;
                    }
                }
            }
            if cut_off {
                continue;
            }
            if bytes.len() as u64 != size || hex::encode(Sha256::digest(&bytes)) != sha256 {
                tracing::warn!("voice file damaged from {url} ({} bytes)", bytes.len());
                last_error = "The speaking voice arrived damaged.".to_string();
                continue;
            }
            return Ok(bytes);
        }
        if unavailable_count == urls.len() {
            return Err("The speaking voice files are not available on our CDN or Hugging Face.".to_string());
        }
        Err(last_error)
    }

    /// Downloads any missing files in `files`, verifying size and SHA-256 and renaming atomically.
    pub(crate) async fn download_files(&self, files: &[DownloadFile], arrived: impl Fn(u64)) -> Result<(), String> {
        let mut done = 0u64;
        for file in files {
            if std::fs::metadata(&file.local_path).is_ok_and(|meta| meta.len() == file.size) {
                done += file.size;
                arrived(done);
                continue;
            }
            let bytes = self
                .fetch_verified(&file.relpath, file.sha256, file.size, Duration::from_secs(30 * 60), |so_far| {
                    arrived(done + so_far)
                })
                .await?;
            write_atomically(&file.local_path, &bytes).map_err(|error| {
                tracing::warn!("could not save speaking voice file {}: {error}", file.local_path.display());
                "The speaking voice could not be saved.".to_string()
            })?;
            done += file.size;
            arrived(done);
        }
        Ok(())
    }
}

/// Splits long text into natural sentence/clause chunks no longer than `max_chars` characters,
/// preserving every word so NeuTTS never hits its 30-second cutoff silently.
pub(crate) fn split_for_speech(text: &str, max_chars: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.chars().count() <= max_chars {
        return vec![trimmed.to_string()];
    }
    let mut chunks = Vec::new();
    let mut rest = trimmed;
    while !rest.is_empty() {
        if rest.chars().count() <= max_chars {
            chunks.push(rest.to_string());
            break;
        }
        let cut = best_split_byte(rest, max_chars);
        let (head, tail) = rest.split_at(cut);
        let head = head.trim();
        if !head.is_empty() {
            chunks.push(head.to_string());
        }
        rest = tail.trim_start();
    }
    chunks
}

fn best_split_byte(text: &str, max_chars: usize) -> usize {
    let limit_byte = text
        .char_indices()
        .nth(max_chars)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len());
    let window = &text[..limit_byte];
    // Prefer sentence endings, then clause punctuation, then whitespace.
    for separators in [&['.', '!', '?'][..], &[';', ':', ','][..]] {
        if let Some(pos) = window.rfind(|c: char| separators.contains(&c)) {
            let after = pos + window[pos..].chars().next().map_or(1, char::len_utf8);
            if after >= window.len() / 3 {
                return after;
            }
        }
    }
    if let Some(pos) = window.rfind(char::is_whitespace) {
        if pos > 0 {
            return pos;
        }
    }
    limit_byte
}

/// Speaks `text` on `engine`, splitting pieces in half on [`SpeakError::Cut`] and skipping
/// [`SpeakError::Nothing`].
async fn speak_on_engine(
    engine: &dyn VoiceEngine,
    fetcher: &Fetcher,
    text: &str,
    slot: Option<String>,
    custom: Option<CustomVoiceRef>,
    lang: &str,
) -> Result<Spoken, SpeakError> {
    let mut queue: VecDeque<String> = split_for_speech(text, MAX_CHUNK_CHARS).into();
    if queue.is_empty() {
        return Err(SpeakError::Nothing);
    }
    let mut combined = Vec::new();
    let mut rate = 24_000u32;
    let mut spoken_voice = "default".to_string();
    let mut got_any = false;

    while let Some(piece) = queue.pop_front() {
        let req = SpeakRequest {
            text: piece.clone(),
            slot: slot.clone(),
            custom: custom.clone(),
            lang: lang.to_string(),
        };
        match engine.speak(req, fetcher).await {
            Ok(part) => {
                if !got_any {
                    rate = part.rate;
                    spoken_voice = part.voice;
                    got_any = true;
                } else {
                    // Short natural breath between split clauses (~80 ms).
                    combined.resize(combined.len() + (rate as usize * 80 / 1000), 0.0);
                }
                combined.extend_from_slice(&part.samples);
            }
            Err(SpeakError::Nothing) => continue,
            Err(SpeakError::Cut) => {
                let len = piece.chars().count();
                if len < MIN_SPLIT_CHARS {
                    return Err(SpeakError::Failed(COULD_NOT.to_string()));
                }
                let parts = split_for_speech(&piece, (len / 2).max(1));
                if parts.len() < 2 {
                    return Err(SpeakError::Failed(COULD_NOT.to_string()));
                }
                for sub in parts.into_iter().rev() {
                    queue.push_front(sub);
                }
            }
            Err(err) => return Err(err),
        }
    }

    if !got_any {
        return Err(SpeakError::Nothing);
    }
    Ok(Spoken { rate, samples: combined, voice: spoken_voice })
}

/// Speaks `text` on `primary`, falling back at once to `standby` when `primary` fails to start.
async fn speak_with_fallback(
    primary: &dyn VoiceEngine,
    standby: Option<&dyn VoiceEngine>,
    fetcher: &Fetcher,
    voices: &VoiceStore,
    text: &str,
    voice: Option<&str>,
    lang: &str,
) -> Result<Spoken, String> {
    let resolve = |engine: &dyn VoiceEngine| -> (Option<String>, Option<CustomVoiceRef>) {
        match voice {
            Some(name) if is_known_voice_slot(name) => (Some(name.to_string()), None),
            Some(id) if engine.supports_custom_voices() => match voices.ref_for(id) {
                Some(custom) => (None, Some(custom)),
                None => (None, None),
            },
            _ => (None, None),
        }
    };

    let (slot, custom) = resolve(primary);
    match speak_on_engine(primary, fetcher, text, slot, custom, lang).await {
        Ok(spoken) => Ok(spoken),
        Err(SpeakError::StartFailed(reason)) => {
            if let Some(other) = standby.filter(|engine| engine.ready()) {
                let (slot, custom) = resolve(other);
                speak_on_engine(other, fetcher, text, slot, custom, lang)
                    .await
                    .map_err(SpeakError::into_message)
            } else {
                Err(reason)
            }
        }
        Err(err) => Err(err.into_message()),
    }
}

pub(crate) struct Speaker {
    picked: Mutex<VoiceModel>,
    neutts: Arc<Neutts>,
    phonon: Arc<Phonon>,
    voices: Arc<VoiceStore>,
    fetcher: Arc<Fetcher>,
}

impl Speaker {
    pub(crate) fn new(root: PathBuf, voices: Arc<VoiceStore>) -> Self {
        Self {
            picked: Mutex::new(VoiceModel::default()),
            neutts: Arc::new(Neutts::new(root.clone())),
            phonon: Arc::new(Phonon::new(root)),
            voices,
            fetcher: Arc::new(Fetcher::new()),
        }
    }

    /// The one border mapping a [`VoiceModel`] choice to its [`VoiceEngine`] implementation.
    fn backend(&self, model: VoiceModel) -> &dyn VoiceEngine {
        match model {
            VoiceModel::Neutts => self.neutts.as_ref(),
            VoiceModel::Phonon => self.phonon.as_ref(),
        }
    }

    /// The model that actually speaks right now: prefers the picked one when ready and healthy,
    /// else the standby model if ready and healthy, else whichever is ready (so a failed helper
    /// is tried again on each line when no standby model is installed).
    fn active_backend(&self) -> Option<&dyn VoiceEngine> {
        let picked = self.model();
        let primary = self.backend(picked);
        let standby = self.backend(picked.other());
        if primary.ready() && primary.start_error().is_none() {
            return Some(primary);
        }
        if standby.ready() && standby.start_error().is_none() {
            return Some(standby);
        }
        if primary.ready() {
            return Some(primary);
        }
        if standby.ready() {
            return Some(standby);
        }
        None
    }

    #[cfg(test)]
    pub(crate) fn origins(&self) -> &Mutex<[String; 2]> {
        &self.fetcher.origins
    }

    #[cfg(test)]
    pub(crate) fn neutts_helper(&self) -> &Mutex<Option<PathBuf>> {
        &self.neutts.helper
    }

    pub(crate) fn set_on_change(&self, on_change: Arc<dyn Fn() + Send + Sync>) {
        self.neutts.set_on_change(on_change.clone());
        self.phonon.set_on_change(on_change);
    }

    pub(crate) fn clear_start_errors(&self) {
        self.neutts.clear_start_error();
        self.phonon.clear_start_error();
    }

    pub(crate) fn picked_start_error(&self) -> Option<String> {
        self.backend(self.model()).start_error()
    }

    pub(crate) fn set_root(&self, root: PathBuf) {
        self.neutts.set_root(&root);
        self.phonon.set_root(&root);
    }

    pub(crate) fn model(&self) -> VoiceModel {
        *self.picked.lock().expect("voice model lock")
    }

    pub(crate) fn set_model(&self, model: VoiceModel) {
        *self.picked.lock().expect("voice model lock") = model;
    }

    pub(crate) fn quality(&self) -> VoiceQuality {
        self.phonon.quality()
    }

    pub(crate) fn set_quality(&self, quality: VoiceQuality) {
        self.phonon.set_quality(quality);
    }

    /// Whether the picked model is ready on this computer.
    pub(crate) fn picked_ready(&self) -> bool {
        self.backend(self.model()).ready()
    }

    /// Total download bytes of the picked model.
    pub(crate) fn picked_total_bytes(&self) -> u64 {
        self.backend(self.model()).files().iter().map(|file| file.size).sum()
    }

    /// Whether any speaking model (picked or standby) is ready to speak right now.
    pub(crate) fn ready(&self) -> bool {
        self.active_backend().is_some()
    }

    /// Which model is actually speaking right now, if any.
    pub(crate) fn active_model(&self) -> Option<VoiceModel> {
        self.active_backend().map(VoiceEngine::id)
    }

    /// Whether the model currently speaking supports user-imported custom voices.
    pub(crate) fn supports_custom_voices(&self) -> bool {
        self.active_backend().is_some_and(VoiceEngine::supports_custom_voices)
    }

    /// Plain-language reason when a standby model is speaking in place of the picked one.
    pub(crate) fn fallback_reason(&self, downloading_voice: bool) -> Option<String> {
        let picked = self.model();
        let active = self.active_model()?;
        if active == picked {
            return None;
        }
        let primary = self.backend(picked);
        if downloading_voice {
            Some(format!("Speaking with {} while {} downloads.", active.display_name(), picked.display_name()))
        } else if primary.start_error().is_some() {
            Some(format!("Speaking with {} because {} could not be started.", active.display_name(), picked.display_name()))
        } else if primary.install_error().is_some() {
            Some(format!(
                "Speaking with {} because {} is not available on this computer.",
                active.display_name(),
                picked.display_name()
            ))
        } else {
            Some(format!("Speaking with {} because {} is not on this computer.", active.display_name(), picked.display_name()))
        }
    }

    /// Announcer name cache directory for whichever model is active (or picked).
    pub(crate) fn names_dir(&self) -> PathBuf {
        self.active_backend()
            .unwrap_or_else(|| self.backend(self.model()))
            .names_dir()
    }

    /// Downloads only the picked model's files, keeping the other model's files on disk.
    /// Once ready, stops the other model cleanly without cutting off an in-flight sentence.
    pub(crate) async fn download_picked(&self, arrived: impl Fn(u64)) -> Result<(), String> {
        let picked = self.model();
        let engine = self.backend(picked);
        if let Some(error) = engine.install_error() {
            return Err(error);
        }
        let files = engine.files();
        self.fetcher.download_files(&files, arrived).await?;
        engine.cleanup_after_download();
        engine.after_download(&self.fetcher).await?;
        engine.clear_start_error();
        self.backend(picked.other()).stop();
        Ok(())
    }

    pub(crate) fn remove_unused_phonon_weights(&self) {
        self.phonon.remove_unused_weights();
    }

    /// Stops the unpicked model cleanly without cutting off any sentence being spoken.
    pub(crate) fn stop_other(&self) {
        self.backend(self.model().other()).stop();
    }

    /// Stops both models cleanly without cutting off any sentence being spoken.
    pub(crate) fn stop_all(&self) {
        self.neutts.stop();
        self.phonon.stop();
    }

    /// Waits for both models to release their process/file handles (used before deleting on Voice off).
    pub(crate) async fn stopped_all(&self) {
        self.neutts.stopped().await;
        self.phonon.stopped().await;
    }

    /// Removes both models' folders (`neutts/` and `phonon/`), never touching `<data_dir>/voices/`.
    pub(crate) fn remove_all(&self) {
        self.clear_start_errors();
        self.stop_all();
        for folder in [self.neutts.folder(), self.phonon.folder()] {
            if let Err(error) = std::fs::remove_dir_all(&folder) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("could not delete {}: {error}", folder.display());
                }
            }
        }
    }

    /// Whether either model folder is still on disk (for Windows async retry after Voice off).
    pub(crate) fn model_folders_exist(&self) -> bool {
        self.neutts.folder().exists() || self.phonon.folder().exists()
    }

    /// Warms whichever model will speak now.
    pub(crate) fn warm(&self) {
        if let Some(engine) = self.active_backend() {
            engine.warm();
        }
    }

    /// Says one sentence through the active model, chunking long text safely, retrying on `CUT`,
    /// skipping `NOTHING`, and falling back to the standby model immediately on a startup failure.
    pub(crate) async fn speak(&self, text: String, voice: Option<String>, lang: Option<String>) -> Result<Spoken, String> {
        let lang = match lang.as_deref() {
            Some(code) => unimatrix_protocol::spoken_lang(code)
                .ok_or_else(|| format!("Unsupported language: {code}"))?
                .to_string(),
            None => "en".to_string(),
        };
        let primary = self
            .active_backend()
            .ok_or_else(|| "Voice messages are switched off on this machine.".to_string())?;
        let standby = self.backend(primary.id().other());

        // Hold the custom-voice read lock from `ref_for` until the last piece is spoken so a
        // remake or removal cannot swap or delete the `.mtv` file while the helper is reading it.
        let _use_guard = match voice.as_deref() {
            Some(name) if !is_known_voice_slot(name) => Some(self.voices.lock_use_read().await),
            _ => None,
        };

        speak_with_fallback(primary, Some(standby), &self.fetcher, &self.voices, &text, voice.as_deref(), &lang).await
    }

    /// Ensures the NeuTTS voice encoder is downloaded (on demand, only when cloning a custom voice).
    pub(crate) async fn ensure_encoder(&self) -> Result<PathBuf, String> {
        if let Some(error) = self.neutts.install_error() {
            return Err(error);
        }
        let file = self.neutts.encoder_file();
        self.fetcher.download_files(&[file.clone()], |_| {}).await?;
        Ok(file.local_path)
    }

    /// Downloads the encoder if needed and encodes a normalized WAV into `.mtv`, returning engine warnings.
    pub(crate) async fn encode_custom_voice(
        &self,
        wav_path: &Path,
        out_mtv: &Path,
        lang: &str,
        transcript: &str,
    ) -> Result<Vec<String>, String> {
        self.ensure_encoder().await?;
        self.neutts.encode_voice(wav_path, out_mtv, lang, transcript).await
    }

    /// Evicts a custom voice from the running NeuTTS helper so its `.mtv` can be replaced or removed.
    pub(crate) async fn evict_custom_voice(&self, voice_id: &str) {
        self.neutts.evict(voice_id).await;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{neutts, phonon, voices::NewCustomVoice};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Creates fake NeuTTS files + helper on `speaker` so tests never hit the network.
    pub(crate) fn pretend_downloaded_neutts(root: &Path, speaker: &Speaker) {
        let helper = neutts::tests::pretend_downloaded(root);
        *speaker.neutts_helper().lock().unwrap() = Some(helper);
        speaker.neutts.skip_warm.store(true, Ordering::SeqCst);
    }

    /// Creates fake Phonon files of `quality` in `root`.
    pub(crate) fn pretend_downloaded_phonon(root: &Path, quality: VoiceQuality) {
        phonon::tests::pretend_downloaded_quality(root, quality);
    }

    struct FakeEngine {
        id: VoiceModel,
        custom: bool,
        respond: Box<dyn Fn(SpeakRequest) -> Result<Spoken, SpeakError> + Send + Sync>,
    }

    impl VoiceEngine for FakeEngine {
        fn id(&self) -> VoiceModel {
            self.id
        }
        fn supports_custom_voices(&self) -> bool {
            self.custom
        }
        fn set_root(&self, _root: &Path) {}
        fn files(&self) -> Vec<DownloadFile> {
            Vec::new()
        }
        fn folder(&self) -> PathBuf {
            PathBuf::new()
        }
        fn names_dir(&self) -> PathBuf {
            PathBuf::new()
        }
        fn ready(&self) -> bool {
            true
        }
        fn install_error(&self) -> Option<String> {
            None
        }
        fn start_error(&self) -> Option<String> {
            None
        }
        fn clear_start_error(&self) {}
        fn set_on_change(&self, _on_change: Arc<dyn Fn() + Send + Sync>) {}
        fn cleanup_after_download(&self) {}
        fn after_download<'a>(&'a self, _fetcher: &'a Fetcher) -> BoxFuture<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
        fn warm(&self) {}
        fn speak<'a>(&'a self, req: SpeakRequest, _fetcher: &'a Fetcher) -> BoxFuture<'a, Result<Spoken, SpeakError>> {
            let result = (self.respond)(req);
            Box::pin(async move { result })
        }
        fn stop(&self) {}
        fn stopped<'a>(&'a self) -> BoxFuture<'a, ()> {
            Box::pin(async {})
        }
    }

    #[test]
    fn voice_model_parses_and_defaults_to_phonon() {
        assert_eq!(VoiceModel::default(), VoiceModel::Phonon);
        assert_eq!(VoiceModel::parse("neutts"), Some(VoiceModel::Neutts));
        assert_eq!(VoiceModel::parse("Phonon"), Some(VoiceModel::Phonon));
        assert_eq!(VoiceModel::parse("other"), None);
        let urls = Fetcher::new().download_urls("neuphonic/neutts-mini-1/resolve/rev/neutts-backbone-q8_0.gguf");
        assert_eq!(urls[0], "https://unimatrix-cdn.hypercoherence.com/neuphonic/neutts-mini-1/resolve/rev/neutts-backbone-q8_0.gguf");
        assert_eq!(urls[1], "https://huggingface.co/neuphonic/neutts-mini-1/resolve/rev/neutts-backbone-q8_0.gguf");
    }

    #[test]
    fn long_text_splits_into_safe_chunks_without_dropping_words() {
        let short = "The build is green.";
        assert_eq!(split_for_speech(short, MAX_CHUNK_CHARS), vec![short]);

        let long = "The first sentence finishes cleanly here. The second sentence adds more detail about what changed in the parser, the store, and the HTTP layer. The third sentence explains how the tests cover switching between NeuTTS and Phonon without losing any speech or downloading twice.";
        let chunks = split_for_speech(long, 120);
        assert!(chunks.len() >= 3, "chunks={chunks:?}");
        for chunk in &chunks {
            assert!(chunk.chars().count() <= 120, "chunk too long: {chunk}");
        }
        assert_eq!(chunks.join(" "), long, "every word is preserved");
    }

    #[tokio::test]
    async fn cut_splits_until_every_word_is_said_and_nothing_is_skipped() {
        let spoken_pieces = Arc::new(Mutex::new(Vec::<String>::new()));
        let recorded = spoken_pieces.clone();
        let engine = FakeEngine {
            id: VoiceModel::Neutts,
            custom: true,
            respond: Box::new(move |req| {
                if req.text.chars().all(|c| !c.is_alphanumeric()) {
                    return Err(SpeakError::Nothing);
                }
                if req.text.chars().count() > 30 {
                    return Err(SpeakError::Cut);
                }
                recorded.lock().unwrap().push(req.text);
                Ok(Spoken { rate: 24_000, samples: vec![0.1; 4], voice: "default".into() })
            }),
        };
        let fetcher = Fetcher::new();
        let line = "Every single word in this long sentence must be spoken in order without dropping anything.";
        let spoken = speak_on_engine(&engine, &fetcher, line, None, None, "en").await.unwrap();
        let pieces = spoken_pieces.lock().unwrap().clone();
        assert!(pieces.len() >= 4, "expected recursive half-splits, got {pieces:?}");
        assert!(pieces.iter().all(|p| p.chars().count() <= 30));
        assert_eq!(pieces.join(" "), line, "every word is spoken in order");
        assert!(spoken.samples.len() > pieces.len() * 4);

        // Symbols-only line returns NOTHING -> plain sentence error.
        let empty = speak_on_engine(&engine, &fetcher, "... --- !!!", None, None, "en").await.unwrap_err();
        assert_eq!(empty.into_message(), "That is not a sentence to say.");

        // A piece shorter than 20 chars that still returns Cut fails with a plain error.
        let always_cut = FakeEngine {
            id: VoiceModel::Neutts,
            custom: true,
            respond: Box::new(|_| Err(SpeakError::Cut)),
        };
        let failed = speak_on_engine(&always_cut, &fetcher, "Too short.", None, None, "en").await.unwrap_err();
        assert_eq!(failed.into_message(), COULD_NOT);
    }

    #[tokio::test]
    async fn a_helper_that_cannot_start_falls_back_to_phonon_immediately() {
        let dir = tempfile::tempdir().unwrap();
        let voices = Arc::new(VoiceStore::new(dir.path().join("voices")));
        let mtv = dir.path().join("seed.mtv");
        std::fs::write(&mtv, b"fake-mtv").unwrap();
        let custom = voices
            .save_new(NewCustomVoice {
                id: "custom-robin",
                name: "Robin".into(),
                transcript: "Hello.".into(),
                lang: "en".into(),
                duration_ms: 5_000,
                wav_24k: b"RIFF-wav",
                encoded_mtv_path: &mtv,
                warnings: Vec::new(),
            })
            .unwrap();

        // 1. Same-line fallback: NeuTTS fails to start, standby Phonon speaks the line at once in default voice.
        let primary = FakeEngine {
            id: VoiceModel::Neutts,
            custom: true,
            respond: Box::new(|_| Err(SpeakError::StartFailed(neutts::START_FAILED.to_string()))),
        };
        let standby = FakeEngine {
            id: VoiceModel::Phonon,
            custom: false,
            respond: Box::new(|req| {
                assert!(req.custom.is_none(), "standby Phonon receives no custom voice");
                assert!(req.slot.is_none(), "custom voice falls back to default on standby");
                Ok(Spoken { rate: 24_000, samples: vec![0.25; 4], voice: "default".into() })
            }),
        };
        let fetcher = Fetcher::new();
        let spoken = speak_with_fallback(&primary, Some(&standby), &fetcher, &voices, "Hello.", Some(&custom.id), "en")
            .await
            .unwrap();
        assert_eq!(spoken.voice, "default");

        // Custom voice resting on Phonon (primary) also resolves to default in one place here.
        let on_phonon = speak_with_fallback(&standby, None, &fetcher, &voices, "Hello.", Some(&custom.id), "en")
            .await
            .unwrap();
        assert_eq!(on_phonon.voice, "default");

        // 2. Real Neutts with a helper that cannot start records start_error in warm and speak and hands over to Phonon.
        let speaker = Speaker::new(dir.path().to_path_buf(), voices);
        speaker.set_model(VoiceModel::Neutts);
        pretend_downloaded_neutts(dir.path(), &speaker);
        speaker.neutts.skip_warm.store(false, Ordering::SeqCst);
        pretend_downloaded_phonon(dir.path(), VoiceQuality::Q4k);

        let notified = Arc::new(tokio::sync::Notify::new());
        let wake = notified.clone();
        speaker.set_on_change(Arc::new(move || wake.notify_one()));

        assert_eq!(speaker.active_model(), Some(VoiceModel::Neutts));
        speaker.warm();
        tokio::time::timeout(Duration::from_secs(5), notified.notified()).await.unwrap();
        assert_eq!(speaker.picked_start_error().as_deref(), Some(neutts::START_FAILED));
        assert_eq!(speaker.active_model(), Some(VoiceModel::Phonon), "Phonon stands in after failed warm");
        let reason = speaker.fallback_reason(false).unwrap();
        assert!(reason.contains("could not be started"), "unexpected reason: {reason}");
        assert!(!reason.contains("is not on this computer"));

        // Clearing start errors (as Try again / switch_on does) restores NeuTTS as the active attempt.
        speaker.clear_start_errors();
        assert_eq!(speaker.picked_start_error(), None);
        assert_eq!(speaker.active_model(), Some(VoiceModel::Neutts));

        // Failed start in speak also returns StartFailed and records start_error so Phonon stands in.
        let err = speaker
            .neutts
            .speak(
                SpeakRequest { text: "Hello.".into(), slot: None, custom: None, lang: "en".into() },
                &speaker.fetcher,
            )
            .await
            .unwrap_err();
        assert_eq!(err, SpeakError::StartFailed(neutts::START_FAILED.to_string()));
        assert_eq!(speaker.picked_start_error().as_deref(), Some(neutts::START_FAILED));
        assert_eq!(speaker.active_model(), Some(VoiceModel::Phonon), "Phonon stands in after failed speak start");
    }

    #[tokio::test]
    async fn a_voice_not_downloaded_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let speaker = Speaker::new(dir.path().to_path_buf(), Arc::new(VoiceStore::new(dir.path().join("voices"))));
        assert!(!speaker.ready());
        assert!(speaker.speak("Hello.".into(), None, Some("en".into())).await.unwrap_err().contains("switched off"));
        assert!(speaker.speak("Hello.".into(), None, Some("zz".into())).await.unwrap_err().contains("Unsupported language"));
    }

    #[test]
    fn with_neutts_missing_phonon_speaks_and_status_explains_why() {
        let dir = tempfile::tempdir().unwrap();
        let speaker = Speaker::new(dir.path().to_path_buf(), Arc::new(VoiceStore::new(dir.path().join("voices"))));
        speaker.set_model(VoiceModel::Neutts);
        assert_eq!(speaker.model(), VoiceModel::Neutts);
        assert!(!speaker.ready());

        pretend_downloaded_phonon(dir.path(), VoiceQuality::Q4k);
        assert!(!speaker.picked_ready(), "NeuTTS is still missing");
        assert!(speaker.ready(), "nobody falls silent: Phonon stands in");
        assert_eq!(speaker.active_model(), Some(VoiceModel::Phonon));
        assert!(!speaker.supports_custom_voices(), "custom voices rest while Phonon stands in");
        assert!(speaker.fallback_reason(true).unwrap().contains("Phonon 40M"));
        assert!(speaker.fallback_reason(false).unwrap().contains("NeuTTS Mini 1"));

        // Once NeuTTS arrives, NeuTTS takes over and fallback clears.
        pretend_downloaded_neutts(dir.path(), &speaker);
        assert!(speaker.picked_ready());
        assert_eq!(speaker.active_model(), Some(VoiceModel::Neutts));
        assert!(speaker.supports_custom_voices());
        assert_eq!(speaker.fallback_reason(false), None);
    }

    #[tokio::test]
    async fn switching_to_other_model_and_back_downloads_nothing_the_second_time() {
        let dir = tempfile::tempdir().unwrap();
        let speaker = Speaker::new(dir.path().to_path_buf(), Arc::new(VoiceStore::new(dir.path().join("voices"))));
        pretend_downloaded_neutts(dir.path(), &speaker);
        pretend_downloaded_phonon(dir.path(), VoiceQuality::Q4k);
        phonon::tests::pretend_announcer(dir.path());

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
        *speaker.origins().lock().unwrap() = [origin.clone(), origin];

        speaker.set_model(VoiceModel::Neutts);
        assert!(speaker.picked_ready());
        speaker.download_picked(|_| {}).await.unwrap();
        assert_eq!(speaker.active_model(), Some(VoiceModel::Neutts));
        assert!(dir.path().join("phonon").exists(), "Phonon files stay when switching to NeuTTS");

        speaker.set_model(VoiceModel::Phonon);
        assert!(speaker.picked_ready());
        speaker.download_picked(|_| {}).await.unwrap();
        assert_eq!(speaker.active_model(), Some(VoiceModel::Phonon));
        assert!(dir.path().join("neutts").exists(), "NeuTTS files stay when switching back to Phonon");
        assert_eq!(hits.load(Ordering::SeqCst), 0, "switching back and forth downloads nothing");
    }

    #[test]
    fn removing_all_deletes_both_models_but_never_custom_voices() {
        let dir = tempfile::tempdir().unwrap();
        let voices_dir = dir.path().join("voices");
        let custom_dir = voices_dir.join("custom-keep");
        std::fs::create_dir_all(&custom_dir).unwrap();
        std::fs::write(custom_dir.join("Robin.wav"), b"wav").unwrap();

        let speaker = Speaker::new(dir.path().to_path_buf(), Arc::new(VoiceStore::new(voices_dir)));
        pretend_downloaded_neutts(dir.path(), &speaker);
        pretend_downloaded_phonon(dir.path(), VoiceQuality::Q4k);
        assert!(speaker.ready());

        speaker.remove_all();
        assert!(!speaker.ready());
        assert!(!dir.path().join("neutts").exists());
        assert!(!dir.path().join("phonon").exists());
        assert!(custom_dir.join("Robin.wav").is_file(), "custom voices are never deleted on Voice off");
    }
}
