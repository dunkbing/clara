use clara_core::{audio, piano};
use std::time::Instant;
fn main() {
    let wav = std::env::args().nth(1).unwrap();
    let a = audio::decode(std::fs::read(&wav).unwrap(), Some("wav")).unwrap();
    let t0 = Instant::now();
    let a16 = audio::resample(&a, piano::SAMPLE_RATE);
    println!("resample: {:?}", t0.elapsed());
    let front = piano::FrontEnd::new();
    let t0 = Instant::now();
    let mel = front.logmel(&a16.samples[..160_000]);
    println!("logmel (1 segment): {:?}", t0.elapsed());
    let t = piano::PianoTranscriber::new().unwrap();
    let t0 = Instant::now();
    let out = t.outputs(&a, |f| eprintln!("  {:.2} at {:?}", f, t0.elapsed())).unwrap();
    println!("outputs: {:?}", t0.elapsed());
    let t0 = Instant::now();
    let n = piano::notes_from_outputs(&out);
    println!("post-process: {:?} ({} notes)", t0.elapsed(), n.len());
    drop(mel);
}
