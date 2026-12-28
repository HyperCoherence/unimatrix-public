//! A spoken sentence, packed small enough for a phone on a weak connection.
//!
//! A machine says an agent's sentence and an App plays it. Sent as 16-bit samples, a second
//! of speech is 48 KB before base64, more than a phone on a poor mobile link takes in, and
//! the App's other answers wait behind it. Packed with Opus it is about 3 KB.
//!
//! The packing is ours on both ends, so it has no container: a header, then each 20 ms
//! frame with its length. The header says how many samples the sentence had and how many
//! the encoder put in front, so the App gets back exactly as many as were said, and
//! sentences played one after another join without a gap or a click.
//!
//! A recording goes the other way packed the same, at 16 kHz: two minutes of speech are
//! 360 KB rather than 3.8 MB, so a phone on a weak link sends it in seconds.

use unsafe_libopus::{
    opus_decode, opus_decoder_create, opus_decoder_destroy, opus_encode_float, opus_encoder_create, opus_encoder_ctl,
    opus_encoder_destroy, OpusDecoder, OpusEncoder, OPUS_APPLICATION_VOIP, OPUS_GET_LOOKAHEAD_REQUEST, OPUS_OK,
    OPUS_SET_BITRATE_REQUEST, OPUS_SET_COMPLEXITY_REQUEST, OPUS_SET_SIGNAL_REQUEST, OPUS_SIGNAL_VOICE,
};

/// About 3 KB a second, which Opus makes clear speech of.
const BITRATE: i32 = 24_000;
/// Halfway: packs a 5-second sentence in about 40 ms, where the most takes 65 ms for no
/// smaller a sentence. Making the sentence takes about a second.
const COMPLEXITY: i32 = 5;
/// The first byte, so a later packing is told apart.
const FORMAT: u8 = 1;
/// Format, samples put in front, samples said.
const HEADER: usize = 1 + 2 + 4;
/// No Opus frame is longer.
const MAX_PACKET: usize = 1275;
/// A sentence is far shorter: ten minutes at 48 kHz.
const MAX_SAMPLES: usize = 48_000 * 600;

/// Whether Opus takes samples at this rate.
pub fn packs(rate: u32) -> bool {
    matches!(rate, 8_000 | 12_000 | 16_000 | 24_000 | 48_000)
}

/// 20 ms at the rate.
fn frame_len(rate: u32) -> usize {
    rate as usize / 50
}

struct Encoder(*mut OpusEncoder);

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: made by opus_encoder_create, and dropped once.
        unsafe { opus_encoder_destroy(self.0) }
    }
}

struct Decoder(*mut OpusDecoder);

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: made by opus_decoder_create, and dropped once.
        unsafe { opus_decoder_destroy(self.0) }
    }
}

/// Packs mono samples between -1 and 1. `None` when Opus does not take the rate, or the
/// sentence is too long to be one.
pub fn pack(samples: &[f32], rate: u32) -> Option<Vec<u8>> {
    if !packs(rate) || samples.len() > MAX_SAMPLES {
        return None;
    }
    let frame = frame_len(rate);
    let mut error = 0;
    // SAFETY: the arguments are checked above, and the encoder is destroyed when dropped.
    let encoder = Encoder(unsafe { opus_encoder_create(rate as i32, 1, OPUS_APPLICATION_VOIP, &mut error) });
    if error != OPUS_OK || encoder.0.is_null() {
        return None;
    }
    let mut ahead: i32 = 0;
    // SAFETY: a live encoder, and the requests' arguments are of the types they take.
    unsafe {
        opus_encoder_ctl!(encoder.0, OPUS_SET_BITRATE_REQUEST, BITRATE);
        opus_encoder_ctl!(encoder.0, OPUS_SET_COMPLEXITY_REQUEST, COMPLEXITY);
        opus_encoder_ctl!(encoder.0, OPUS_SET_SIGNAL_REQUEST, OPUS_SIGNAL_VOICE);
        opus_encoder_ctl!(encoder.0, OPUS_GET_LOOKAHEAD_REQUEST, &mut ahead);
    }
    let ahead = ahead.max(0) as usize;
    // The encoder holds back `ahead` samples, so silence after the sentence pushes its end out.
    let total = samples.len() + ahead;
    let mut input: Vec<f32> = samples.iter().map(|sample| sample.clamp(-1.0, 1.0)).collect();
    input.resize(total.div_ceil(frame) * frame, 0.0);

    let mut packed = Vec::with_capacity(HEADER + input.len() / 8);
    packed.push(FORMAT);
    packed.extend_from_slice(&(ahead as u16).to_le_bytes());
    packed.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    let mut packet = [0u8; MAX_PACKET];
    for chunk in input.chunks_exact(frame) {
        // SAFETY: `chunk` holds one frame of samples and `packet` the most one frame packs into.
        let written = unsafe { opus_encode_float(encoder.0, chunk.as_ptr(), frame as i32, packet.as_mut_ptr(), MAX_PACKET as i32) };
        if written < 0 {
            return None;
        }
        packed.extend_from_slice(&(written as u16).to_le_bytes());
        packed.extend_from_slice(&packet[..written as usize]);
    }
    Some(packed)
}

/// How many samples a packing holds, from its header alone, so a limit is kept before
/// anything is unpacked. `None` when it is not a packing of this kind.
pub fn samples_in(packed: &[u8]) -> Option<usize> {
    (packed.len() >= HEADER && packed[0] == FORMAT).then(|| u32::from_le_bytes([packed[3], packed[4], packed[5], packed[6]]) as usize)
}

/// Unpacks a sentence into 16-bit samples at the rate it was packed at: exactly as many as
/// were said.
pub fn unpack(packed: &[u8], rate: u32) -> Result<Vec<i16>, String> {
    let broken = || "the audio came broken".to_string();
    if !packs(rate) {
        return Err(format!("audio cannot be unpacked at {rate} Hz"));
    }
    if samples_in(packed).is_none() {
        return Err("the audio is packed in a newer way. Update this program.".into());
    }
    let ahead = u16::from_le_bytes([packed[1], packed[2]]) as usize;
    let said = u32::from_le_bytes([packed[3], packed[4], packed[5], packed[6]]) as usize;
    if said > MAX_SAMPLES {
        return Err(broken());
    }
    let mut error = 0;
    // SAFETY: the rate is checked above, and the decoder is destroyed when dropped.
    let decoder = Decoder(unsafe { opus_decoder_create(rate as i32, 1, &mut error) });
    if error != OPUS_OK || decoder.0.is_null() {
        return Err(broken());
    }
    // The longest frame Opus has is 120 ms.
    let most = rate as usize * 120 / 1000;
    let mut samples = Vec::with_capacity(ahead + said + most);
    let mut frame = vec![0i16; most];
    let mut rest = &packed[HEADER..];
    while rest.len() >= 2 && samples.len() < ahead + said {
        let length = u16::from_le_bytes([rest[0], rest[1]]) as usize;
        let packet = rest.get(2..2 + length).ok_or_else(broken)?;
        rest = &rest[2 + length..];
        // SAFETY: `packet` is `length` bytes, and `frame` holds the longest frame there is.
        let decoded = unsafe { opus_decode(decoder.0, packet.as_ptr(), length as i32, frame.as_mut_ptr(), most as i32, 0) };
        if decoded < 0 {
            return Err(broken());
        }
        samples.extend_from_slice(&frame[..decoded as usize]);
    }
    if samples.len() < ahead + said {
        return Err(broken());
    }
    Ok(samples[ahead..ahead + said].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Something like a voice: a pitch that wanders, with its overtones, rising and falling.
    fn sentence(rate: u32, seconds: f32) -> Vec<f32> {
        let count = (rate as f32 * seconds) as usize;
        let mut phase = 0.0f32;
        (0..count)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let pitch = 140.0 + 30.0 * (t * 2.3).sin();
                phase += std::f32::consts::TAU * pitch / rate as f32;
                let loudness = 0.5 * (0.5 + 0.5 * (t * 3.1).sin()).powi(2);
                loudness * (phase.sin() + 0.5 * (2.0 * phase).sin() + 0.25 * (3.0 * phase).sin()) / 1.75
            })
            .collect()
    }

    fn rms(samples: impl Iterator<Item = f32>) -> f32 {
        let (sum, count) = samples.fold((0.0f64, 0usize), |(sum, count), s| (sum + (s as f64).powi(2), count + 1));
        (sum / count.max(1) as f64).sqrt() as f32
    }

    #[test]
    fn a_sentence_comes_back_as_long_and_as_loud_and_small() {
        let said = sentence(24_000, 5.0);
        let started = Instant::now();
        let packed = pack(&said, 24_000).unwrap();
        let packing = started.elapsed();
        let started = Instant::now();
        let heard = unpack(&packed, 24_000).unwrap();
        let unpacking = started.elapsed();
        println!("5 s at 24 kHz: {} bytes packed, from {}; packed in {packing:?}, unpacked in {unpacking:?}", packed.len(), said.len() * 2);

        assert_eq!(heard.len(), said.len());
        // Five seconds at 24 kbps is 15 KB; well under 40 KB, where it was 240 KB.
        assert!(packed.len() < 40_000, "{} bytes", packed.len());
        let before = rms(said.iter().copied());
        let after = rms(heard.iter().map(|&s| s as f32 / 32768.0));
        assert!((after / before - 1.0).abs() < 0.2, "{before} became {after}");
        // In step with what was said, not shifted by the encoder's look-ahead of 6.5 ms. Opus keeps
        // the sound of speech rather than its exact wave, so it may sit a fraction of a millisecond off.
        let lag = |shift: isize| -> f64 {
            (2400..said.len() - 2400)
                .map(|i| said[i] as f64 * heard[(i as isize + shift) as usize] as f64)
                .sum()
        };
        let best = (-100..=100).max_by(|a, b| lag(*a).total_cmp(&lag(*b))).unwrap();
        assert!(best.abs() <= 24, "the sentence came back {best} samples off");
    }

    #[test]
    fn every_rate_opus_takes_packs_and_others_do_not() {
        for rate in [8_000, 12_000, 16_000, 24_000, 48_000] {
            let said = sentence(rate, 0.73);
            assert_eq!(unpack(&pack(&said, rate).unwrap(), rate).unwrap().len(), said.len(), "{rate} Hz");
        }
        assert!(pack(&sentence(22_050, 1.0), 22_050).is_none());
        assert!(!packs(44_100));
    }

    #[test]
    fn silence_and_nothing_pack_too() {
        assert!(unpack(&pack(&[], 24_000).unwrap(), 24_000).unwrap().is_empty());
        let heard = unpack(&pack(&[0.0; 1000], 24_000).unwrap(), 24_000).unwrap();
        assert_eq!(heard.len(), 1000);
        assert!(heard.iter().all(|s| s.abs() < 50));
    }

    #[test]
    fn a_broken_packing_is_refused() {
        let packed = pack(&sentence(24_000, 1.0), 24_000).unwrap();
        assert!(unpack(&packed[..packed.len() / 2], 24_000).is_err());
        assert!(unpack(&packed[..3], 24_000).is_err());
        let mut later = packed.clone();
        later[0] = 2;
        assert!(unpack(&later, 24_000).unwrap_err().contains("newer way"));
        assert!(unpack(&packed, 44_100).is_err());
    }

    #[test]
    fn a_packings_length_is_read_from_its_header_alone() {
        let said = sentence(16_000, 2.0);
        let packed = pack(&said, 16_000).unwrap();
        assert_eq!(samples_in(&packed), Some(said.len()));
        assert_eq!(samples_in(&packed[..HEADER]), Some(said.len()), "before any frame");
        assert_eq!(samples_in(&packed[..3]), None);
        assert_eq!(samples_in(b"RIFF....WAVE"), None);
    }
}
