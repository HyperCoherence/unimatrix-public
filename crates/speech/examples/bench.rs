//! Times transcription, for choosing a model or a build:
//! cargo run --release -p unimatrix-speech --features gpu --example bench -- <model> <wav>...
use std::time::Instant;
use unimatrix_speech::{samples, Transcriber, SAMPLE_RATE};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let started = Instant::now();
    let transcriber = Transcriber::load(args[0].as_ref()).unwrap();
    println!("load {:.2} s", started.elapsed().as_secs_f32());
    for wav in &args[1..] {
        let bytes = std::fs::read(wav).unwrap();
        // The samples follow the "data" chunk of a 16 kHz mono 16-bit file.
        let data = bytes.windows(4).position(|w| w == b"data").expect("not a WAV file") + 8;
        let pcm = samples(&bytes[data..]);
        let started = Instant::now();
        let text = transcriber.transcribe(&pcm).unwrap();
        let seconds = pcm.len() as f32 / SAMPLE_RATE as f32;
        println!("{wav}: {seconds:.1} s in {:.2} s\n  {text}", started.elapsed().as_secs_f32());
    }
}
