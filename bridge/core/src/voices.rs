//! Custom voices kept on this computer: WAV validation, normalization, resampling,
//! and durable storage in `<data_dir>/voices/<id>/` (surviving Voice off/on and model upgrades).

use data_encoding::BASE64;
use serde::{Deserialize, Serialize};
use std::{
    f64::consts::PI,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use uuid::Uuid;

/// The announcer's voice slot, used only to announce agent names.
pub(crate) const ANNOUNCER: &str = "announcer";

/// The eight built-in agent voice slots in display order, matching `app/ui/voice.js`.
pub const BUILTIN_VOICES: [(&str, &str); 8] = [
    ("default", "Default"),
    ("miles", "Miles"),
    ("hugh", "Hugh"),
    ("edwin", "Edwin"),
    ("maeve", "Maeve"),
    ("bryony", "Bryony"),
    ("delia", "Delia"),
    ("pippa", "Pippa"),
];

/// Output sample rate of NeuTTS Mini 1 and Phonon 40M (and stored normalized custom recordings).
pub(crate) const VOICE_SAMPLE_RATE: u32 = 24_000;
/// Input sample rate expected by Fluid Speech Pro (`unimatrix-speech`).
const STT_SAMPLE_RATE: u32 = 16_000;
const MAX_WAV_BYTES: usize = 20 * 1024 * 1024;
const MIN_DURATION_SECS: f64 = 3.0;
const MAX_DURATION_SECS: f64 = 15.0;
const MIN_RMS: f64 = 0.003; // ~ -50 dBFS
const TARGET_RMS: f64 = 0.1; // -20 dBFS
const PEAK_LIMIT: f64 = 0.89; // ~ -1 dBFS
const MAX_CLIPPED_RATIO: f64 = 0.01;
const MAX_NAME_CHARS: usize = 40;
const MAX_TRANSCRIPT_CHARS: usize = 400;

/// Metadata for one user-imported voice, stored in `<data_dir>/voices/<id>/meta.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomVoice {
    pub id: String,
    pub name: String,
    pub transcript: String,
    pub lang: String,
    /// Safe filename of the kept normalized recording inside `<data_dir>/voices/<id>/` (`<name>.wav`).
    pub wav_file: String,
    pub duration_ms: u32,
    pub created_at: i64,
    /// Plain-language warnings returned by NeuTTS's encoder, if any.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// One entry returned by `GET /v1/voices` for Apps and Playful.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceListItem {
    pub id: String,
    pub label: String,
    pub custom: bool,
    /// True when the active model cannot speak this voice (e.g. custom voices while Phonon is speaking).
    pub resting: bool,
    pub machine_id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
}

/// Validated recording preview returned before importing a custom voice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceSamplePreview {
    pub transcript: String,
    pub duration_ms: u32,
    pub rate: u32,
    /// Normalized 24 kHz mono 16-bit LE PCM, base64-encoded for immediate playback.
    pub pcm: String,
    /// Present if local speech-to-text could not run, so the Words field stays editable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript_error: Option<String>,
}

/// One spoken preview clip for Bridge Settings playback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpokenAudio {
    pub rate: u32,
    /// 16-bit little-endian mono PCM, base64-encoded.
    pub pcm: String,
    pub voice: String,
}

/// Internal reference passed into the active speaking backend for a custom voice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CustomVoiceRef {
    pub id: String,
    pub mtv_path: PathBuf,
    pub transcript: String,
    pub lang: String,
}

/// Result of validating, normalizing, and resampling a source WAV file.
#[derive(Clone, Debug)]
pub(crate) struct PreparedWav {
    pub duration_ms: u32,
    /// Normalized 24 kHz mono 16-bit WAV bytes to keep on disk as `<name>.wav`.
    pub wav_24k: Vec<u8>,
    /// Normalized 24 kHz mono 16-bit LE PCM bytes (for preview playback).
    pub pcm_24k: Vec<u8>,
    /// Normalized 16 kHz mono 16-bit LE PCM bytes (for local speech-to-text).
    pub pcm_16k: Vec<u8>,
}

impl PreparedWav {
    pub(crate) fn pcm_24k_base64(&self) -> String {
        BASE64.encode(&self.pcm_24k)
    }
}

/// Whether `name` matches one of the built-in voice slots or the announcer (ignoring case).
pub(crate) fn is_builtin_voice_name(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.eq_ignore_ascii_case(ANNOUNCER)
        || BUILTIN_VOICES.iter().any(|(id, label)| trimmed.eq_ignore_ascii_case(id) || trimmed.eq_ignore_ascii_case(label))
}

/// Whether `name` is one of the eight built-in agent slots (`default`..`pippa`).
pub(crate) fn is_builtin_slot_id(name: &str) -> bool {
    BUILTIN_VOICES.iter().any(|(id, _)| *id == name)
}

/// Sample sentence spoken when previewing a voice in Bridge Settings.
pub(crate) fn sample_sentence(lang: &str) -> &'static str {
    match lang {
        "de" => "So klinge ich.",
        "fr" => "Voici le son de ma voix.",
        "es" => "Así es como sueno.",
        "pt" => "É assim que eu soo.",
        _ => "This is how I sound.",
    }
}

/// Derives a safe `<name>.wav` filename for Windows, macOS, and Linux from a display name.
fn safe_wav_filename(name: &str) -> String {
    let mut cleaned = String::new();
    let mut prev_space = false;
    for ch in name.trim().chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
                prev_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
                prev_space = true;
            }
        } else {
            cleaned.push(ch);
            prev_space = false;
        }
    }
    let mut stem: String = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace()).chars().take(80).collect();
    stem = stem.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    if stem.is_empty() {
        stem = "voice".to_string();
    }
    let head = stem.split('.').next().unwrap_or(&stem);
    if is_windows_reserved(head) {
        stem.push_str("_voice");
    }
    format!("{stem}.wav")
}

fn is_windows_reserved(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Validates, normalizes, and resamples a local WAV file for cloning and transcription.
pub(crate) fn prepare_wav(path: &Path) -> Result<PreparedWav, String> {
    let meta = std::fs::metadata(path).map_err(|error| {
        tracing::warn!("could not inspect recording {}: {error}", path.display());
        "That recording could not be read.".to_string()
    })?;
    if meta.len() as usize > MAX_WAV_BYTES {
        return Err("That recording is too large. Use a 5 to 8 second WAV file.".to_string());
    }
    let bytes = std::fs::read(path).map_err(|error| {
        tracing::warn!("could not read recording {}: {error}", path.display());
        "That recording could not be read.".to_string()
    })?;
    prepare_wav_bytes(&bytes)
}

fn prepare_wav_bytes(bytes: &[u8]) -> Result<PreparedWav, String> {
    if bytes.len() > MAX_WAV_BYTES {
        return Err("That recording is too large. Use a 5 to 8 second WAV file.".to_string());
    }
    let (mono, sample_rate) = parse_wav_bytes(bytes)?;
    let duration_s = mono.len() as f64 / f64::from(sample_rate);
    if duration_s < MIN_DURATION_SECS {
        return Err(format!("{duration_s:.1} seconds is too short. Choose a WAV of 5 to 8 seconds."));
    }
    if duration_s > MAX_DURATION_SECS {
        return Err(format!("{duration_s:.1} seconds is too long. Choose a WAV of 5 to 8 seconds."));
    }
    let mut sum_sq = 0.0f64;
    let mut peak = 0.0f64;
    let mut clipped = 0usize;
    for &s in &mono {
        if !s.is_finite() {
            clipped += 1;
            continue;
        }
        let v = f64::from(s);
        let abs = v.abs();
        sum_sq += v * v;
        if abs > peak {
            peak = abs;
        }
        if abs >= 0.999 {
            clipped += 1;
        }
    }
    let rms = (sum_sq / mono.len() as f64).sqrt();
    if rms < MIN_RMS {
        return Err("That recording is too quiet or silent.".to_string());
    }
    if clipped as f64 / mono.len() as f64 > MAX_CLIPPED_RATIO {
        return Err("That recording is clipped. Use a cleaner recording.".to_string());
    }
    // Normalize RMS to -20 dBFS while capping peaks at -1 dBFS so no clipping is introduced.
    let gain = (TARGET_RMS / rms).min(PEAK_LIMIT / peak.max(1e-9));
    let normalized: Vec<f32> = mono
        .iter()
        .map(|&s| {
            let v = if s.is_finite() { f64::from(s) * gain } else { 0.0 };
            v.clamp(-PEAK_LIMIT, PEAK_LIMIT) as f32
        })
        .collect();

    let resampled_24k = resample(&normalized, sample_rate, VOICE_SAMPLE_RATE);
    let resampled_16k = resample(&normalized, sample_rate, STT_SAMPLE_RATE);
    let pcm_24k = f32_to_i16_le(&resampled_24k);
    let pcm_16k = f32_to_i16_le(&resampled_16k);
    let wav_24k = encode_wav_i16(&pcm_24k, VOICE_SAMPLE_RATE);
    let duration_ms = (duration_s * 1000.0).round() as u32;
    Ok(PreparedWav { duration_ms, wav_24k, pcm_24k, pcm_16k })
}

/// Parses an uncompressed RIFF/WAVE file (16/24/32-bit PCM int or 32-bit IEEE float, 8–192 kHz)
/// and averages multi-channel audio down to mono f32.
fn parse_wav_bytes(bytes: &[u8]) -> Result<(Vec<f32>, u32), String> {
    let invalid = || "Choose a plain uncompressed WAV file.".to_string();
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(invalid());
    }
    let mut format: u16 = 0;
    let mut channels: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut bits: u16 = 0;
    let mut at = 12usize;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().expect("four bytes")) as usize;
        let body = at + 8;
        let left = bytes.len() - body;
        if id == b"fmt " && size >= 16 && left >= 16 {
            format = u16::from_le_bytes([bytes[body], bytes[body + 1]]);
            channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]);
            sample_rate = u32::from_le_bytes(bytes[body + 4..body + 8].try_into().expect("four bytes"));
            bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
            if format == 0xFFFE && size >= 26 && left >= 26 {
                format = u16::from_le_bytes([bytes[body + 24], bytes[body + 25]]);
            }
        } else if id == b"data" {
            let is_float = format == 3 && bits == 32;
            let is_pcm = format == 1 && matches!(bits, 16 | 24 | 32);
            if channels == 0 || !(8_000..=192_000).contains(&sample_rate) || !(is_float || is_pcm) {
                return Err(invalid());
            }
            let width = (bits / 8) as usize;
            let ch = channels as usize;
            let data_len = size.min(left);
            let frames = data_len / (width * ch);
            if frames == 0 {
                return Err(invalid());
            }
            let mut out = vec![0.0f32; frames];
            let scale = 1.0 / ch as f32;
            for (frame, slot) in out.iter_mut().enumerate() {
                let mut sum = 0.0f32;
                for c in 0..ch {
                    let off = body + (frame * ch + c) * width;
                    let sample = if is_float {
                        f32::from_le_bytes(bytes[off..off + 4].try_into().expect("four bytes"))
                    } else {
                        let raw = match bits {
                            16 => (i16::from_le_bytes([bytes[off], bytes[off + 1]]) as i32) << 16,
                            24 => ((bytes[off] as i32) << 8) | ((bytes[off + 1] as i32) << 16) | ((bytes[off + 2] as i32) << 24),
                            32 => i32::from_le_bytes(bytes[off..off + 4].try_into().expect("four bytes")),
                            _ => return Err(invalid()),
                        };
                        (raw as f64 / 2_147_483_648.0) as f32
                    };
                    sum += sample;
                }
                *slot = sum * scale;
            }
            return Ok((out, sample_rate));
        }
        if size > left {
            break;
        }
        at = body + size + (size & 1);
    }
    Err(invalid())
}

/// Resamples mono f32 audio using a Hann-windowed sinc filter so downsampling avoids aliasing.
fn resample(samples: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if from_rate == to_rate || samples.is_empty() {
        return samples.to_vec();
    }
    let ratio = f64::from(to_rate) / f64::from(from_rate);
    let out_len = ((samples.len() as f64) * ratio).round().max(1.0) as usize;
    let cutoff = ratio.min(1.0);
    const TAPS: isize = 8;
    let radius = (TAPS as f64 / cutoff).ceil() as isize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let center = (i as f64) / ratio;
        let base = center.floor() as isize;
        let mut acc = 0.0f64;
        let mut weight_sum = 0.0f64;
        for k in (base - radius)..=(base + radius) {
            if k < 0 || k as usize >= samples.len() {
                continue;
            }
            let dist = center - k as f64;
            let norm_dist = dist / radius as f64;
            if norm_dist.abs() >= 1.0 {
                continue;
            }
            let x = PI * dist * cutoff;
            let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
            let window = 0.5 * (1.0 + (PI * norm_dist).cos());
            let w = sinc * window;
            acc += f64::from(samples[k as usize]) * w;
            weight_sum += w;
        }
        let sample = if weight_sum.abs() > 1e-9 { acc / weight_sum } else { 0.0 };
        out.push(sample.clamp(-1.0, 1.0) as f32);
    }
    out
}

fn f32_to_i16_le(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        let pcm = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&pcm.to_le_bytes());
    }
    out
}

fn encode_wav_i16(pcm_le: &[u8], sample_rate: u32) -> Vec<u8> {
    let data_len = pcm_le.len() as u32;
    let byte_rate = sample_rate * 2;
    let mut out = Vec::with_capacity(44 + pcm_le.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm_le);
    out
}

/// Inputs needed to commit a newly encoded custom voice into [`VoiceStore`].
pub(crate) struct NewCustomVoice<'a> {
    pub id: &'a str,
    pub name: String,
    pub transcript: String,
    pub lang: String,
    pub duration_ms: u32,
    pub wav_24k: &'a [u8],
    pub encoded_mtv_path: &'a Path,
    pub warnings: Vec<String>,
}

/// Durable local store for user-imported voices in `<data_dir>/voices/<id>/`.
///
/// Lock order across the codebase is always `mutate` -> `in_use` -> `Neutts::running`.
pub(crate) struct VoiceStore {
    dir: PathBuf,
    /// Held across add, update, and remove (from validation through saving) so two mutations never cross.
    mutate: Mutex<()>,
    /// Shared by speaking in a custom voice (from `ref_for` until the last piece is said) and exclusive
    /// for update/remove around evicting from the helper and swapping files on disk.
    in_use: RwLock<()>,
}

impl VoiceStore {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir, mutate: Mutex::new(()), in_use: RwLock::new(()) }
    }

    pub(crate) async fn lock_mutate(&self) -> MutexGuard<'_, ()> {
        self.mutate.lock().await
    }

    pub(crate) async fn lock_use_read(&self) -> RwLockReadGuard<'_, ()> {
        self.in_use.read().await
    }

    pub(crate) async fn lock_use_write(&self) -> RwLockWriteGuard<'_, ()> {
        self.in_use.write().await
    }

    fn ensure_dir(&self) -> Result<(), String> {
        #[cfg(unix)]
        let result = crate::drives::keep_private(&self.dir).map(|_| ());
        #[cfg(not(unix))]
        let result = std::fs::create_dir_all(&self.dir);
        result.map_err(|error| {
            tracing::warn!("could not create voices folder {}: {error}", self.dir.display());
            "The voices folder could not be created.".to_string()
        })
    }

    fn voice_dir(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    pub(crate) fn mtv_path(&self, id: &str) -> PathBuf {
        self.voice_dir(id).join("voice.mtv")
    }

    pub(crate) fn wav_path(&self, voice: &CustomVoice) -> PathBuf {
        self.voice_dir(&voice.id).join(&voice.wav_file)
    }

    /// Lists all custom voices sorted case-insensitively by display name.
    pub(crate) fn list(&self) -> Vec<CustomVoice> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut voices = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let meta_path = path.join("meta.json");
            let mtv_path = path.join("voice.mtv");
            if !mtv_path.is_file() {
                continue;
            }
            match std::fs::read_to_string(&meta_path) {
                Ok(raw) => match serde_json::from_str::<CustomVoice>(&raw) {
                    Ok(voice) => voices.push(voice),
                    Err(error) => tracing::warn!("could not parse voice metadata in {}: {error}", path.display()),
                },
                Err(error) => tracing::warn!("could not read voice metadata in {}: {error}", path.display()),
            }
        }
        voices.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        voices
    }

    pub(crate) fn get(&self, id: &str) -> Option<CustomVoice> {
        if !is_safe_voice_id(id) {
            return None;
        }
        let dir = self.voice_dir(id);
        if !dir.join("voice.mtv").is_file() {
            return None;
        }
        let raw = std::fs::read_to_string(dir.join("meta.json")).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub(crate) fn has(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    pub(crate) fn find_by_id_or_name(&self, id_or_name: &str) -> Option<CustomVoice> {
        let query = id_or_name.trim();
        if query.is_empty() {
            return None;
        }
        if let Some(exact) = self.get(query) {
            return Some(exact);
        }
        self.list().into_iter().find(|v| v.name.eq_ignore_ascii_case(query))
    }

    pub(crate) fn ref_for(&self, id: &str) -> Option<CustomVoiceRef> {
        let voice = self.get(id)?;
        Some(CustomVoiceRef {
            mtv_path: self.mtv_path(&voice.id),
            id: voice.id,
            transcript: voice.transcript,
            lang: voice.lang,
        })
    }

    /// Validates display name, transcript, and language, checking name uniqueness against built-in
    /// slots and existing custom voices (ignoring case, excluding `exclude_id`).
    pub(crate) fn validate_fields(
        &self,
        name: &str,
        transcript: &str,
        lang: &str,
        exclude_id: Option<&str>,
    ) -> Result<(String, String, String), String> {
        let name = name.trim().to_string();
        let name_len = name.chars().count();
        if name_len == 0 || name_len > MAX_NAME_CHARS {
            return Err(format!("Give the voice a name of 1 to {MAX_NAME_CHARS} characters."));
        }
        if is_builtin_voice_name(&name) {
            return Err("That name is already used by a built-in voice.".to_string());
        }
        for existing in self.list() {
            if exclude_id.is_some_and(|id| id == existing.id) {
                continue;
            }
            if existing.name.eq_ignore_ascii_case(&name) {
                return Err("A voice with that name already exists.".to_string());
            }
        }
        let transcript = transcript.trim().to_string();
        let transcript_len = transcript.chars().count();
        if transcript_len == 0 || transcript_len > MAX_TRANSCRIPT_CHARS {
            return Err(format!("Enter the words spoken in the recording (1 to {MAX_TRANSCRIPT_CHARS} characters)."));
        }
        let lang = unimatrix_protocol::spoken_lang(lang)
            .ok_or_else(|| "Unsupported language. Use en, de, fr, es, or pt.".to_string())?
            .to_string();
        Ok((name, transcript, lang))
    }

    /// Creates a new custom voice directory atomically from prepared WAV bytes and an encoded `.mtv` file.
    /// Callers must hold [`Self::lock_mutate`].
    pub(crate) fn save_new(&self, input: NewCustomVoice<'_>) -> Result<CustomVoice, String> {
        let (name, transcript, lang) = self.validate_fields(&input.name, &input.transcript, &input.lang, None)?;
        self.ensure_dir()?;
        let wav_file = safe_wav_filename(&name);
        let staging = self.dir.join(format!(".staging-{}", input.id));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).map_err(|error| {
            tracing::warn!("could not create staging folder {}: {error}", staging.display());
            "The voice could not be saved.".to_string()
        })?;

        let write_result: Result<CustomVoice, String> = (|| {
            std::fs::write(staging.join(&wav_file), input.wav_24k).map_err(|error| {
                tracing::warn!("could not write kept recording for {}: {error}", input.id);
                "The recording copy could not be saved.".to_string()
            })?;
            std::fs::copy(input.encoded_mtv_path, staging.join("voice.mtv")).map_err(|error| {
                tracing::warn!("could not copy encoded voice for {}: {error}", input.id);
                "The encoded voice could not be saved.".to_string()
            })?;
            let voice = CustomVoice {
                id: input.id.to_string(),
                name,
                transcript,
                lang,
                wav_file,
                duration_ms: input.duration_ms,
                created_at: unix_now(),
                warnings: input.warnings,
            };
            let json = serde_json::to_vec_pretty(&voice).map_err(|error| {
                tracing::warn!("could not serialize voice metadata for {}: {error}", input.id);
                "The voice metadata could not be saved.".to_string()
            })?;
            std::fs::write(staging.join("meta.json"), json).map_err(|error| {
                tracing::warn!("could not write voice metadata for {}: {error}", input.id);
                "The voice metadata could not be saved.".to_string()
            })?;
            let final_dir = self.voice_dir(input.id);
            std::fs::rename(&staging, &final_dir).map_err(|error| {
                tracing::warn!("could not commit voice folder {}: {error}", final_dir.display());
                "The voice could not be saved.".to_string()
            })?;
            Ok(voice)
        })();

        if write_result.is_err() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        write_result
    }

    /// Updates a custom voice's name (renaming its kept `<name>.wav` copy too) and optionally
    /// replaces its encoded `voice.mtv` and warnings after re-encoding.
    ///
    /// Stages `.part` files first, renames the WAV, then swaps `voice.mtv` and `meta.json` in order
    /// with rollback on failure so a partial error leaves the old voice intact.
    /// Callers must hold [`Self::lock_mutate`] and [`Self::lock_use_write`].
    pub(crate) fn update(
        &self,
        id: &str,
        name: String,
        transcript: String,
        lang: String,
        new_mtv_path: Option<&Path>,
        new_warnings: Option<Vec<String>>,
    ) -> Result<CustomVoice, String> {
        self.update_with_meta_rename(id, name, transcript, lang, new_mtv_path, new_warnings, |from, to| std::fs::rename(from, to))
    }

    fn update_with_meta_rename(
        &self,
        id: &str,
        name: String,
        transcript: String,
        lang: String,
        new_mtv_path: Option<&Path>,
        new_warnings: Option<Vec<String>>,
        rename_meta: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
    ) -> Result<CustomVoice, String> {
        let existing = self.get(id).ok_or_else(|| "That voice is no longer on this machine.".to_string())?;
        let (name, transcript, lang) = self.validate_fields(&name, &transcript, &lang, Some(id))?;
        let dir = self.voice_dir(id);
        let new_wav_file = safe_wav_filename(&name);

        let updated = CustomVoice {
            id: existing.id.clone(),
            name,
            transcript,
            lang,
            wav_file: new_wav_file.clone(),
            duration_ms: existing.duration_ms,
            created_at: existing.created_at,
            warnings: new_warnings.unwrap_or(existing.warnings),
        };
        let json = serde_json::to_vec_pretty(&updated).map_err(|error| {
            tracing::warn!("could not serialize voice metadata for {id}: {error}");
            "The voice metadata could not be saved.".to_string()
        })?;

        let mtv_live = dir.join("voice.mtv");
        let mtv_part = dir.join("voice.mtv.part");
        let mtv_bak = dir.join("voice.mtv.bak");
        let meta_live = dir.join("meta.json");
        let meta_part = dir.join("meta.json.part");

        // 1. Stage both `.part` files before touching any live file.
        if let Some(mtv_src) = new_mtv_path {
            if let Err(error) = std::fs::copy(mtv_src, &mtv_part) {
                tracing::warn!("could not stage updated voice for {id}: {error}");
                let _ = std::fs::remove_file(&mtv_part);
                return Err("The updated voice could not be saved.".to_string());
            }
        }
        if let Err(error) = std::fs::write(&meta_part, &json) {
            tracing::warn!("could not stage voice metadata for {id}: {error}");
            let _ = std::fs::remove_file(&mtv_part);
            let _ = std::fs::remove_file(&meta_part);
            return Err("The voice metadata could not be saved.".to_string());
        }

        // 2. Rename kept `<name>.wav` if the sanitized filename changed.
        let old_wav = dir.join(&existing.wav_file);
        let new_wav = dir.join(&new_wav_file);
        let mut wav_renamed = false;
        if new_wav_file != existing.wav_file && old_wav.is_file() {
            if let Err(error) = std::fs::rename(&old_wav, &new_wav) {
                tracing::warn!("could not rename kept recording for {id}: {error}");
                let _ = std::fs::remove_file(&mtv_part);
                let _ = std::fs::remove_file(&meta_part);
                return Err("The kept recording could not be renamed.".to_string());
            }
            wav_renamed = true;
        }

        let rollback_wav = |renamed: bool| {
            if renamed {
                if let Err(error) = std::fs::rename(&new_wav, &old_wav) {
                    tracing::warn!("could not restore kept recording for {id} after failed update: {error}");
                }
            }
        };

        // 3. Swap `voice.mtv` (keeping a backup so a failed `meta.json` swap can roll it back).
        let mut mtv_swapped = false;
        if new_mtv_path.is_some() {
            let _ = std::fs::remove_file(&mtv_bak);
            if let Err(error) = std::fs::rename(&mtv_live, &mtv_bak) {
                tracing::warn!("could not back up voice file for {id}: {error}");
                rollback_wav(wav_renamed);
                let _ = std::fs::remove_file(&mtv_part);
                let _ = std::fs::remove_file(&meta_part);
                return Err("The updated voice could not be saved.".to_string());
            }
            if let Err(error) = std::fs::rename(&mtv_part, &mtv_live) {
                tracing::warn!("could not move updated voice into place for {id}: {error}");
                let _ = std::fs::rename(&mtv_bak, &mtv_live);
                rollback_wav(wav_renamed);
                let _ = std::fs::remove_file(&mtv_part);
                let _ = std::fs::remove_file(&meta_part);
                return Err("The updated voice could not be saved.".to_string());
            }
            mtv_swapped = true;
        }

        // 4. Swap `meta.json` into place; roll everything back if this fails.
        if let Err(error) = rename_meta(&meta_part, &meta_live) {
            tracing::warn!("could not commit voice metadata for {id}: {error}");
            if mtv_swapped {
                if let Err(restore_err) = std::fs::rename(&mtv_bak, &mtv_live) {
                    tracing::warn!("could not restore voice file for {id} after failed update: {restore_err}");
                }
            }
            rollback_wav(wav_renamed);
            let _ = std::fs::remove_file(&meta_part);
            let _ = std::fs::remove_file(&mtv_part);
            return Err("The voice metadata could not be saved.".to_string());
        }

        if mtv_swapped {
            let _ = std::fs::remove_file(&mtv_bak);
        }
        Ok(updated)
    }

    /// Removes a custom voice by exact ID or case-insensitive display name.
    /// Callers must hold [`Self::lock_mutate`] and [`Self::lock_use_write`].
    pub(crate) fn remove(&self, id_or_name: &str) -> Result<CustomVoice, String> {
        let voice = self
            .find_by_id_or_name(id_or_name)
            .ok_or_else(|| "That voice is no longer on this machine.".to_string())?;
        let dir = self.voice_dir(&voice.id);
        std::fs::remove_dir_all(&dir).map_err(|error| {
            tracing::warn!("could not remove voice folder {}: {error}", dir.display());
            "The voice could not be removed.".to_string()
        })?;
        Ok(voice)
    }

    /// Reads the kept `<name>.wav` recording for a custom voice as base64 16-bit LE mono PCM
    /// so Bridge Settings can play it back when reopening the voice.
    pub(crate) fn read_recording(&self, id: &str) -> Result<SpokenAudio, String> {
        let voice = self.get(id).ok_or_else(|| "That voice is no longer on this machine.".to_string())?;
        let bytes = std::fs::read(self.wav_path(&voice))
            .map_err(|_| "The kept recording for this voice is missing.".to_string())?;
        let (mono, rate) = parse_wav_bytes(&bytes)?;
        let pcm = f32_to_i16_le(&mono);
        Ok(SpokenAudio { rate, pcm: BASE64.encode(&pcm), voice: voice.id })
    }
}

fn is_safe_voice_id(id: &str) -> bool {
    id.starts_with("custom-") && id.len() > 7 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_wav(sample_rate: u32, channels: u16, seconds: f64, amp: f32) -> Vec<u8> {
        let frames = (f64::from(sample_rate) * seconds) as usize;
        let mut pcm = Vec::with_capacity(frames * usize::from(channels) * 2);
        for i in 0..frames {
            let t = i as f64 / f64::from(sample_rate);
            let sample = ((2.0 * PI * 220.0 * t).sin() as f32 * amp).clamp(-1.0, 1.0);
            let q = (sample * 32767.0).round() as i16;
            for _ in 0..channels {
                pcm.extend_from_slice(&q.to_le_bytes());
            }
        }
        let data_len = pcm.len() as u32;
        let block_align = channels * 2;
        let byte_rate = sample_rate * u32::from(block_align);
        let mut out = Vec::with_capacity(44 + pcm.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(&pcm);
        out
    }

    #[test]
    fn wav_validation_rejects_bad_short_long_silent_and_clipped_files() {
        assert!(prepare_wav_bytes(b"not a wav").unwrap_err().contains("uncompressed WAV"));
        // Compressed format (format code 6 = A-law).
        let mut compressed = make_wav(24_000, 1, 5.0, 0.2);
        compressed[20] = 6;
        assert!(prepare_wav_bytes(&compressed).unwrap_err().contains("uncompressed WAV"));

        assert!(prepare_wav_bytes(&make_wav(24_000, 1, 2.0, 0.2)).unwrap_err().contains("too short"));
        assert!(prepare_wav_bytes(&make_wav(24_000, 1, 16.0, 0.2)).unwrap_err().contains("too long"));
        assert!(prepare_wav_bytes(&make_wav(24_000, 1, 5.0, 0.0005)).unwrap_err().contains("too quiet"));

        // Clipped: square wave at full scale (>1% samples at |x| >= 0.999).
        let mut clipped = make_wav(24_000, 1, 5.0, 0.2);
        for chunk in clipped[44..].chunks_exact_mut(2) {
            chunk.copy_from_slice(&i16::MAX.to_le_bytes());
        }
        assert!(prepare_wav_bytes(&clipped).unwrap_err().contains("clipped"));
    }

    #[test]
    fn wav_validation_normalizes_and_resamples_stereo_44100_to_24k_mono() {
        let wav = make_wav(44_100, 2, 5.0, 0.05);
        let prepared = prepare_wav_bytes(&wav).unwrap();
        assert!((4950..=5050).contains(&prepared.duration_ms), "duration_ms={}", prepared.duration_ms);
        assert_eq!(&prepared.wav_24k[0..4], b"RIFF");
        assert_eq!(&prepared.wav_24k[8..12], b"WAVE");
        assert_eq!(u16::from_le_bytes([prepared.wav_24k[22], prepared.wav_24k[23]]), 1, "mono");
        assert_eq!(u32::from_le_bytes(prepared.wav_24k[24..28].try_into().unwrap()), 24_000, "24 kHz");
        // 5 seconds at 24 kHz * 2 bytes = 240,000 bytes; at 16 kHz * 2 bytes = 160,000 bytes.
        assert!((239_000..=241_000).contains(&prepared.pcm_24k.len()));
        assert!((159_000..=161_000).contains(&prepared.pcm_16k.len()));

        // Re-parsing normalized output confirms RMS near -20 dBFS (0.1) and peaks <= -1 dBFS (0.89).
        let (samples, rate) = parse_wav_bytes(&prepared.wav_24k).unwrap();
        assert_eq!(rate, 24_000);
        let rms = (samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum::<f64>() / samples.len() as f64).sqrt();
        let peak = samples.iter().map(|&s| s.abs()).fold(0.0f32, f32::max);
        assert!((0.08..=0.12).contains(&rms), "normalized RMS {rms}");
        assert!(peak <= 0.90, "peak {peak}");
    }

    #[test]
    fn safe_wav_filename_handles_special_chars_dots_and_reserved_names() {
        assert_eq!(safe_wav_filename("Robin"), "Robin.wav");
        assert_eq!(safe_wav_filename("  Robin: Studio/1?  "), "Robin Studio 1.wav");
        assert_eq!(safe_wav_filename("CON"), "CON_voice.wav");
        assert_eq!(safe_wav_filename("..."), "voice.wav");
    }

    #[test]
    fn custom_voice_store_adds_lists_renames_updates_and_removes_voices() {
        let dir = tempfile::tempdir().unwrap();
        let store = VoiceStore::new(dir.path().join("voices"));
        let tmp_mtv = dir.path().join("temp.mtv");
        std::fs::write(&tmp_mtv, b"fake-mtv-v1").unwrap();

        let created = store
            .save_new(NewCustomVoice {
                id: "custom-1111",
                name: "Robin".into(),
                transcript: "Hello from the studio.".into(),
                lang: "en".into(),
                duration_ms: 5_200,
                wav_24k: b"RIFF-wav-bytes",
                encoded_mtv_path: &tmp_mtv,
                warnings: vec!["The recording is noisy.".into()],
            })
            .unwrap();
        assert_eq!(created.wav_file, "Robin.wav");
        assert!(store.wav_path(&created).is_file());
        assert!(store.mtv_path(&created.id).is_file());
        assert_eq!(created.warnings, ["The recording is noisy."]);
        assert_eq!(store.list(), [created.clone()]);

        // Name collision checks (case-insensitive + built-in slots).
        assert!(store.validate_fields("robin", "Words.", "en", None).unwrap_err().contains("already exists"));
        assert!(store.validate_fields("Miles", "Words.", "en", None).unwrap_err().contains("built-in"));
        assert!(store.validate_fields("Announcer", "Words.", "en", None).unwrap_err().contains("built-in"));

        // Rename moves the kept <name>.wav copy too, and keeps existing warnings when not re-encoded.
        let renamed = store
            .update(&created.id, "Robin Desk".into(), created.transcript.clone(), "en".into(), None, None)
            .unwrap();
        assert_eq!(renamed.wav_file, "Robin Desk.wav");
        assert!(!dir.path().join("voices").join(&created.id).join("Robin.wav").exists());
        assert!(store.wav_path(&renamed).is_file());
        assert_eq!(renamed.warnings, ["The recording is noisy."]);

        // Re-encode replaces voice.mtv and updates transcript, language, and warnings.
        let tmp_mtv2 = dir.path().join("temp2.mtv");
        std::fs::write(&tmp_mtv2, b"fake-mtv-v2").unwrap();
        let reencoded = store
            .update(&created.id, "Robin Desk".into(), "Hallo aus dem Studio.".into(), "de".into(), Some(&tmp_mtv2), Some(Vec::new()))
            .unwrap();
        assert_eq!(reencoded.lang, "de");
        assert!(reencoded.warnings.is_empty());
        assert_eq!(std::fs::read(store.mtv_path(&created.id)).unwrap(), b"fake-mtv-v2");

        // Remove by case-insensitive name.
        let removed = store.remove("robin desk").unwrap();
        assert_eq!(removed.id, created.id);
        assert!(store.list().is_empty());
        assert!(!dir.path().join("voices").join(&created.id).exists());
    }

    #[test]
    fn failed_update_halfway_restores_old_voice_whole() {
        let dir = tempfile::tempdir().unwrap();
        let store = VoiceStore::new(dir.path().join("voices"));
        let old_mtv = dir.path().join("old.mtv");
        let new_mtv = dir.path().join("new.mtv");
        std::fs::write(&old_mtv, b"old-mtv-bytes").unwrap();
        std::fs::write(&new_mtv, b"new-mtv-bytes").unwrap();

        let original = store
            .save_new(NewCustomVoice {
                id: "custom-rollback",
                name: "Robin".into(),
                transcript: "Old words.".into(),
                lang: "en".into(),
                duration_ms: 5_000,
                wav_24k: b"RIFF-old-wav",
                encoded_mtv_path: &old_mtv,
                warnings: vec!["The recording is noisy.".into()],
            })
            .unwrap();

        let error = store
            .update_with_meta_rename(
                &original.id,
                "Robin Renamed".into(),
                "New words.".into(),
                "de".into(),
                Some(&new_mtv),
                Some(Vec::new()),
                |_, _| Err(std::io::Error::other("simulated disk failure")),
            )
            .unwrap_err();
        assert_eq!(error, "The voice metadata could not be saved.");

        // The old voice, its WAV filename, its .mtv bytes, and its metadata are all intact.
        let after = store.get(&original.id).expect("old voice still readable");
        assert_eq!(after, original);
        let voice_dir = dir.path().join("voices").join(&original.id);
        assert!(voice_dir.join("Robin.wav").is_file(), "old WAV restored");
        assert!(!voice_dir.join("Robin Renamed.wav").exists(), "renamed WAV rolled back");
        assert_eq!(std::fs::read(store.mtv_path(&original.id)).unwrap(), b"old-mtv-bytes", "old .mtv restored");
        assert!(!voice_dir.join("voice.mtv.part").exists());
        assert!(!voice_dir.join("voice.mtv.bak").exists());
        assert!(!voice_dir.join("meta.json.part").exists());
    }
}
