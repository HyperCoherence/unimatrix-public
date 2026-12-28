//! Text to speech and local voice cloning on the machine itself, with NeuTTS Mini 1.
//!
//! Runs in a program of its own, `unimatrix-voice`, so `neutts`'s bundled `ggml`
//! never clashes with `unimatrix-speech`'s copy, C++ faults cannot stop the Bridge
//! Service, and voice cloning frees the encoder's memory as soon as it finishes.

use anyhow::{anyhow, Context, Result};
use std::{
    ffi::{c_char, c_int, CStr, CString},
    path::Path,
    ptr::NonNull,
    rc::Rc,
};

/// NeuTTS Mini 1 outputs 24 kHz mono floating-point samples in [-1, 1].
pub const SAMPLE_RATE: u32 = 24_000;

/// Bit flags returned by `neutts_voice_create_ex` (`neutts.h`).
pub const WARN_SHORT: u32 = 1 << 0;
pub const WARN_LONG: u32 = 1 << 1;
pub const WARN_EDGE_NOISE: u32 = 1 << 2;
pub const WARN_TIMING: u32 = 1 << 3;
pub const WARN_TRANSCRIPT: u32 = 1 << 4;
pub const WARN_NOISY: u32 = 1 << 5;
pub const WARN_PHONE: u32 = 1 << 6;
pub const WARN_ECHO: u32 = 1 << 7;

mod ffi {
    use super::*;

    pub const NEUTTS_OK: c_int = 0;
    pub const NEUTTS_ERR_INVALID_ARG: c_int = 1;
    pub const NEUTTS_NEURAL_ENGINE_OFF: c_int = 2;

    #[repr(C)]
    pub struct NeuttsModel {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct NeuttsVoice {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct NeuttsAudio {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct NeuttsOptions {
        pub n_threads: c_int,
        pub data_dir: *const c_char,
        pub neural_engine: c_int,
        pub telemetry: c_int,
        pub reserved: [c_int; 4],
    }

    extern "C" {
        pub fn neutts_last_error() -> *const c_char;
        pub fn neutts_options_default() -> NeuttsOptions;
        pub fn neutts_model_open(
            backbone_path: *const c_char,
            decoder_path: *const c_char,
            options: *const NeuttsOptions,
            out_model: *mut *mut NeuttsModel,
        ) -> c_int;
        pub fn neutts_model_close(model: *mut NeuttsModel);
        pub fn neutts_voice_open(
            model: *mut NeuttsModel,
            voice_path: *const c_char,
            transcript: *const c_char,
            language: *const c_char,
            out_voice: *mut *mut NeuttsVoice,
        ) -> c_int;
        pub fn neutts_voice_close(voice: *mut NeuttsVoice);
        pub fn neutts_voice_create_ex(
            model: *mut NeuttsModel,
            encoder_path: *const c_char,
            samples: *const f32,
            n_samples: usize,
            sample_rate: c_int,
            transcript: *const c_char,
            language: *const c_char,
            out_path: *const c_char,
            out_warnings: *mut u32,
        ) -> c_int;
        pub fn neutts_synthesize(
            model: *mut NeuttsModel,
            voice: *const NeuttsVoice,
            text: *const c_char,
            language: *const c_char,
            seed: u64,
            out_audio: *mut *mut NeuttsAudio,
        ) -> c_int;
        pub fn neutts_audio_samples(audio: *const NeuttsAudio, out_n_samples: *mut usize) -> *const f32;
        pub fn neutts_audio_cut_short(audio: *const NeuttsAudio) -> c_int;
        pub fn neutts_audio_free(audio: *mut NeuttsAudio);
        pub fn neutts_telemetry_enabled() -> c_int;
    }

    #[cfg(windows)]
    extern "C" {
        pub fn setlocale(category: c_int, locale: *const c_char) -> *const c_char;
    }
}

/// Switches the Windows UCRT narrow-path locale to UTF-8 so `fopen` and `stat`
/// inside static `neutts` handle any user folder name.
#[cfg(windows)]
fn enable_utf8_paths() {
    const LC_CTYPE: c_int = 2;
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // Safety: c".UTF-8" is a valid static NUL-terminated string, called once before FFI I/O.
        unsafe { ffi::setlocale(LC_CTYPE, c".UTF-8".as_ptr()) };
    });
}

#[cfg(not(windows))]
fn enable_utf8_paths() {}

fn last_error() -> String {
    // Safety: neutts_last_error takes no arguments and returns a thread-local NUL-terminated pointer (or null).
    let ptr = unsafe { ffi::neutts_last_error() };
    if ptr.is_null() {
        String::new()
    } else {
        // Safety: ptr is non-null and points to neutts's thread-local NUL-terminated error string,
        // which stays valid until the next neutts call on this thread.
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }
}

fn c_path(path: &Path, label: &str) -> Result<CString> {
    let text = path.to_str().ok_or_else(|| anyhow!("{label} path is not valid UTF-8."))?;
    CString::new(text).with_context(|| format!("{label} path contains a zero byte."))
}

fn c_text(text: &str, label: &str) -> Result<CString> {
    CString::new(text).with_context(|| format!("{label} contains a zero byte."))
}

/// Decodes `NEUTTS_VOICE_WARN_*` bits into stable lowercase warning names.
pub fn decode_warnings(bits: u32) -> Vec<&'static str> {
    let mut names = Vec::new();
    for (flag, name) in [
        (WARN_SHORT, "short"),
        (WARN_LONG, "long"),
        (WARN_EDGE_NOISE, "edge_noise"),
        (WARN_TIMING, "timing"),
        (WARN_TRANSCRIPT, "transcript"),
        (WARN_NOISY, "noisy"),
        (WARN_PHONE, "phone"),
        (WARN_ECHO, "echo"),
    ] {
        if bits & flag != 0 {
            names.push(name);
        }
    }
    names
}

pub fn telemetry_enabled() -> bool {
    // Safety: pure query with no pointer arguments.
    unsafe { ffi::neutts_telemetry_enabled() != 0 }
}

struct ModelInner {
    raw: NonNull<ffi::NeuttsModel>,
}

impl Drop for ModelInner {
    fn drop(&mut self) {
        // Safety: handle came from neutts_model_open and every Voice holds an Rc to this
        // ModelInner, so all voices are closed before this runs.
        unsafe { ffi::neutts_model_close(self.raw.as_ptr()) };
    }
}

pub struct Model {
    inner: Rc<ModelInner>,
}

pub struct Voice {
    raw: NonNull<ffi::NeuttsVoice>,
    // Keeps the model alive until after `Drop::drop` closes this voice handle.
    model: Rc<ModelInner>,
}

impl Drop for Voice {
    fn drop(&mut self) {
        // Safety: handle came from neutts_voice_open, is freed once here, and `self.model`
        // is dropped only after `Drop::drop` finishes, so the model is still open.
        unsafe { ffi::neutts_voice_close(self.raw.as_ptr()) };
    }
}

struct AudioGuard(NonNull<ffi::NeuttsAudio>);

impl Drop for AudioGuard {
    fn drop(&mut self) {
        // Safety: handle came from neutts_synthesize and is freed once here.
        unsafe { ffi::neutts_audio_free(self.0.as_ptr()) };
    }
}

/// Outcome of one synthesis call.
pub enum Synthesized {
    /// Complete 24 kHz mono floating-point samples in [-1, 1].
    Audio(Vec<f32>),
    /// The text exceeded the engine's 30 second single-call limit.
    Cut,
    /// The engine found nothing to say in the text.
    Nothing,
}

/// Distinguishes pinned `neutts` v2.0.1's `NEUTTS_ERR_INVALID_ARG` refusals
/// (`runtime/src/neutts.cpp` lines 162, 202, and 465) from unexpected errors.
fn classify_invalid_text(reason: &str) -> Option<Synthesized> {
    if reason.starts_with("the text is too long") {
        Some(Synthesized::Cut)
    } else if reason == "empty text" || reason == "nothing to say in the text" {
        Some(Synthesized::Nothing)
    } else {
        None
    }
}

impl Model {
    pub fn open(backbone: &Path, decoder: &Path, data_dir: Option<&Path>) -> Result<Self> {
        anyhow::ensure!(!telemetry_enabled(), "Voice telemetry is enabled in this build.");
        enable_utf8_paths();
        let backbone_c = c_path(backbone, "Backbone")?;
        let decoder_c = c_path(decoder, "Decoder")?;
        let data_c = data_dir.map(|dir| c_path(dir, "Data directory")).transpose()?;

        // Safety: pure value initializer with no pointer arguments.
        let mut opts = unsafe { ffi::neutts_options_default() };
        opts.data_dir = data_c.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        opts.neural_engine = ffi::NEUTTS_NEURAL_ENGINE_OFF;
        opts.telemetry = 0;

        let mut raw: *mut ffi::NeuttsModel = std::ptr::null_mut();
        // Safety: all C strings and options outlive the call; out_model is writable.
        let status = unsafe { ffi::neutts_model_open(backbone_c.as_ptr(), decoder_c.as_ptr(), &opts, &mut raw) };
        if status != ffi::NEUTTS_OK {
            return Err(anyhow!("The voice model could not be opened: {}.", last_error()));
        }
        let raw = NonNull::new(raw).ok_or_else(|| anyhow!("The voice model opened without a handle."))?;
        Ok(Self { inner: Rc::new(ModelInner { raw }) })
    }

    /// Opens an encoded `.mtv` voice file, holding a reference to this model so it stays open.
    pub fn open_voice(&mut self, voice_path: &Path, transcript: &str, language: &str) -> Result<Voice> {
        let path_c = c_path(voice_path, "Voice")?;
        let transcript_c = c_text(transcript, "Transcript")?;
        let lang_c = c_text(language, "Language")?;
        let mut raw: *mut ffi::NeuttsVoice = std::ptr::null_mut();
        // Safety: model handle is live, all C strings outlive the call, and out_voice is writable.
        let status = unsafe {
            ffi::neutts_voice_open(self.inner.raw.as_ptr(), path_c.as_ptr(), transcript_c.as_ptr(), lang_c.as_ptr(), &mut raw)
        };
        if status != ffi::NEUTTS_OK {
            return Err(anyhow!("The voice {} could not be opened: {}.", voice_path.display(), last_error()));
        }
        let raw = NonNull::new(raw).ok_or_else(|| anyhow!("The voice opened without a handle."))?;
        Ok(Voice { raw, model: Rc::clone(&self.inner) })
    }

    /// Encodes a mono floating-point recording into a `.mtv` voice file, returning `NEUTTS_VOICE_WARN_*` bits.
    pub fn create_voice(
        &mut self,
        encoder: &Path,
        samples: &[f32],
        sample_rate: u32,
        transcript: &str,
        language: &str,
        out_path: &Path,
    ) -> Result<u32> {
        let encoder_c = c_path(encoder, "Encoder")?;
        let transcript_c = c_text(transcript, "Transcript")?;
        let lang_c = c_text(language, "Language")?;
        let out_c = c_path(out_path, "Output")?;
        let rate = c_int::try_from(sample_rate).context("The recording sample rate is out of range.")?;
        let mut warnings: u32 = 0;
        // Safety: model handle is live, samples slice and C strings outlive the call, and warnings is writable.
        let status = unsafe {
            ffi::neutts_voice_create_ex(
                self.inner.raw.as_ptr(),
                encoder_c.as_ptr(),
                samples.as_ptr(),
                samples.len(),
                rate,
                transcript_c.as_ptr(),
                lang_c.as_ptr(),
                out_c.as_ptr(),
                &mut warnings,
            )
        };
        if status != ffi::NEUTTS_OK {
            return Err(anyhow!("The voice could not be created: {}.", last_error()));
        }
        Ok(warnings)
    }

    /// Synthesizes `text` into 24 kHz mono floating-point samples.
    pub fn synthesize(&mut self, voice: &Voice, text: &str, language: &str, seed: u64) -> Result<Synthesized> {
        anyhow::ensure!(Rc::ptr_eq(&self.inner, &voice.model), "The voice belongs to a different model.");
        let text_c = c_text(text, "Text")?;
        let lang_c = c_text(language, "Language")?;
        let mut audio: *mut ffi::NeuttsAudio = std::ptr::null_mut();
        // Safety: model and voice handles are live and belong together; C strings outlive the call and out_audio is writable.
        let status = unsafe {
            ffi::neutts_synthesize(self.inner.raw.as_ptr(), voice.raw.as_ptr(), text_c.as_ptr(), lang_c.as_ptr(), seed, &mut audio)
        };
        if status != ffi::NEUTTS_OK {
            let reason = last_error();
            if status == ffi::NEUTTS_ERR_INVALID_ARG {
                if let Some(outcome) = classify_invalid_text(&reason) {
                    return Ok(outcome);
                }
            }
            return Err(anyhow!("The text could not be spoken: {reason}."));
        }
        let guard = AudioGuard(NonNull::new(audio).ok_or_else(|| anyhow!("The voice engine returned no audio."))?);
        // Safety: guard owns a live neutts_audio handle returned by neutts_synthesize.
        if unsafe { ffi::neutts_audio_cut_short(guard.0.as_ptr()) != 0 } {
            return Ok(Synthesized::Cut);
        }
        let mut count: usize = 0;
        // Safety: guard owns a live neutts_audio handle and count is writable.
        let ptr = unsafe { ffi::neutts_audio_samples(guard.0.as_ptr(), &mut count) };
        let samples = if count == 0 || ptr.is_null() {
            Vec::new()
        } else {
            // Safety: ptr is non-null and points to `count` contiguous f32 samples valid until guard drops.
            unsafe { std::slice::from_raw_parts(ptr, count) }.to_vec()
        };
        Ok(Synthesized::Audio(samples))
    }
}

/// Reads a 24 kHz mono 16-bit PCM WAV file into floating-point samples in [-1, 1].
pub fn read_wav(path: &Path) -> Result<Vec<f32>> {
    let bytes = std::fs::read(path).with_context(|| format!("The recording {} could not be read.", path.display()))?;
    anyhow::ensure!(
        bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE",
        "The recording must be a 24 kHz mono 16-bit WAV file."
    );
    let (mut format_ok, mut at) = (false, 12usize);
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]) as usize;
        let body = at + 8;
        let left = bytes.len() - body;
        if id == b"fmt " && size >= 16 && left >= 16 {
            let audio_format = u16::from_le_bytes([bytes[body], bytes[body + 1]]);
            let channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]);
            let rate = u32::from_le_bytes([bytes[body + 4], bytes[body + 5], bytes[body + 6], bytes[body + 7]]);
            let bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
            anyhow::ensure!(
                audio_format == 1 && channels == 1 && rate == SAMPLE_RATE && bits == 16,
                "The recording must be a 24 kHz mono 16-bit WAV file."
            );
            format_ok = true;
        } else if id == b"data" {
            anyhow::ensure!(format_ok, "The recording must be a 24 kHz mono 16-bit WAV file.");
            let data = &bytes[body..body + size.min(left)];
            anyhow::ensure!(data.len() >= 2, "The recording has no audio data.");
            return Ok(data
                .chunks_exact(2)
                .map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.0)
                .collect());
        }
        if size > left {
            break;
        }
        at = body.saturating_add(size).saturating_add(size & 1);
    }
    Err(anyhow!("The recording must be a 24 kHz mono 16-bit WAV file."))
}
