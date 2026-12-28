//! Speech to text on the machine itself, with Fluid Speech Pro (parakeet.cpp), so
//! a voice message needs no key and never leaves the user's computers.
//!
//! It runs in a program of its own, `unimatrix-speech`, which the Bridge
//! Service starts for each message. A fault in parakeet.cpp then cannot stop the
//! Bridge Service or its agents, and the model's memory is given back at once.
//!
//! Fluid Speech Pro, by FluidVoice, is NVIDIA's Parakeet TDT 0.6B v3 trained
//! further, under CC BY 4.0. It hears a recording at once, with punctuation and
//! capitals, and can say when each word was said, so an App can have a long one
//! heard in pieces while the user still talks.

use anyhow::{anyhow, Context, Result};
use std::{
    ffi::{c_char, c_int, CStr, CString},
    path::Path,
    ptr::NonNull,
};

/// Fluid Speech Pro listens to 16 kHz mono.
pub const SAMPLE_RATE: usize = 16_000;

/// parakeet.cpp's C API (`parakeet.cpp/include/parakeet_capi.h`), the part used here.
mod ffi {
    use super::*;

    #[repr(C)]
    pub struct Context {
        _private: [u8; 0],
    }

    extern "C" {
        pub fn parakeet_capi_load(gguf_path: *const c_char) -> *mut Context;
        pub fn parakeet_capi_load_error() -> *const c_char;
        pub fn parakeet_capi_free(ctx: *mut Context);
        /// `decoder` 0 picks the model's own head; the result is freed with `parakeet_capi_free_string`.
        pub fn parakeet_capi_transcribe_pcm(ctx: *mut Context, samples: *const f32, n_samples: c_int, sample_rate: c_int, decoder: c_int) -> *mut c_char;
        /// Several clips at once, one after another in `samples_concat` and as long as `n_samples` says, which must add up
        /// to all of it. Gives a JSON array with a `{"text","words","tokens"}` for each, freed the same way.
        pub fn parakeet_capi_transcribe_pcm_batch_json(
            ctx: *mut Context,
            samples_concat: *const f32,
            n_samples: *const c_int,
            n_clips: c_int,
            sample_rate: c_int,
            decoder: c_int,
        ) -> *mut c_char;
        pub fn parakeet_capi_free_string(text: *mut c_char);
        pub fn parakeet_capi_last_error(ctx: *mut Context) -> *const c_char;
        /// `src/threads.cpp`.
        pub fn unimatrix_parakeet_set_threads(threads: c_int);
    }
}

pub struct Transcriber {
    context: NonNull<ffi::Context>,
}

impl Transcriber {
    pub fn load(model: &Path) -> Result<Self> {
        // parakeet.cpp opens the file by a narrow path, which Windows reads in the
        // local code page: a user folder with letters outside it would not open. So
        // the program moves into the model's folder, which takes any name, and
        // names the file alone.
        let mut name = model.as_os_str().to_owned();
        if let (Some(dir), Some(file)) = (model.parent().filter(|dir| !dir.as_os_str().is_empty()), model.file_name()) {
            std::env::set_current_dir(dir).with_context(|| format!("the speech model's folder {} could not be opened", dir.display()))?;
            name = file.to_owned();
        }
        let name = name.to_str().ok_or_else(|| anyhow!("the speech model's name is not valid text"))?;
        let name = CString::new(name).context("the speech model's name has a zero byte")?;
        // The compute threads spin while they wait, so more than the processor's
        // cores slows everything: half its threads, which is its cores where each
        // core runs two, and no more than 16, beyond which little is gained.
        let threads = std::thread::available_parallelism().map_or(4, |count| count.get() / 2).clamp(1, 16);
        // Safety: called before the model loads, from the only thread there is.
        unsafe { ffi::unimatrix_parakeet_set_threads(threads as c_int) };
        // Safety: a NUL-terminated path, read during the call.
        let context = NonNull::new(unsafe { ffi::parakeet_capi_load(name.as_ptr()) }).ok_or_else(|| {
            // Safety: never NULL, and valid until the next load on this thread.
            let reason = unsafe { CStr::from_ptr(ffi::parakeet_capi_load_error()) }.to_string_lossy().into_owned();
            anyhow!("the speech model {} could not be loaded: {reason}", model.display())
        })?;
        Ok(Self { context })
    }

    /// The words in a recording of 16 kHz mono 16-bit samples.
    pub fn transcribe(&self, pcm: &[i16]) -> Result<String> {
        let samples = floats(pcm);
        let count = c_int::try_from(samples.len()).context("the recording is too long")?;
        // Safety: the samples outlive the call, which only reads them.
        let text = unsafe { ffi::parakeet_capi_transcribe_pcm(self.context.as_ptr(), samples.as_ptr(), count, SAMPLE_RATE as c_int, 0) };
        self.taken(text).map(|text| text.trim().to_string())
    }

    /// The words in a recording, and when each was said, as the engine's own JSON: an array of one
    /// `{"text","words":[{"w","start","end","conf"}],"tokens"}`, its times in seconds.
    pub fn hear(&self, pcm: &[i16]) -> Result<String> {
        let samples = floats(pcm);
        let count = c_int::try_from(samples.len()).context("the recording is too long")?;
        // Safety: the samples and their one count outlive the call, which only reads them, and the count is all of them.
        let json = unsafe { ffi::parakeet_capi_transcribe_pcm_batch_json(self.context.as_ptr(), samples.as_ptr(), &count, 1, SAMPLE_RATE as c_int, 0) };
        self.taken(json)
    }

    /// Takes over a string the engine allocated, or says why there is none.
    fn taken(&self, text: *mut c_char) -> Result<String> {
        let Some(text) = NonNull::new(text) else {
            // Safety: the context is alive, and the message is copied before anything else runs on it.
            let reason = unsafe { ffi::parakeet_capi_last_error(self.context.as_ptr()) };
            let reason = if reason.is_null() { String::new() } else { unsafe { CStr::from_ptr(reason) }.to_string_lossy().into_owned() };
            return Err(anyhow!("the recording could not be transcribed: {reason}"));
        };
        // Safety: a NUL-terminated string parakeet.cpp allocated, freed once, here.
        let taken = unsafe { CStr::from_ptr(text.as_ptr()) }.to_string_lossy().into_owned();
        unsafe { ffi::parakeet_capi_free_string(text.as_ptr()) };
        Ok(taken)
    }
}

impl Drop for Transcriber {
    fn drop(&mut self) {
        // Safety: the context came from parakeet_capi_load and is freed once.
        unsafe { ffi::parakeet_capi_free(self.context.as_ptr()) };
    }
}

/// Samples between -1 and 1, as the engine takes them.
fn floats(pcm: &[i16]) -> Vec<f32> {
    pcm.iter().map(|&sample| sample as f32 / 32768.0).collect()
}

/// 16-bit little-endian samples, as the App records them.
pub fn samples(bytes: &[u8]) -> Vec<i16> {
    bytes.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect()
}
