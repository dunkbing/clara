//! Compares the Rust port of the piano model with the Python reference
//! (`tools/export_kong.py ... AUDIO.wav` writes the reference tensors).
//!
//!     cargo run --release -p clara-core --example kong_parity -- EXPORT_DIR AUDIO.wav OUT.json

use clara_core::{audio, piano};

fn npy(path: &str) -> (Vec<usize>, Vec<f32>) {
    let b = std::fs::read(path).expect(path);
    assert_eq!(&b[..6], b"\x93NUMPY");
    let hlen = u16::from_le_bytes([b[8], b[9]]) as usize;
    let header = std::str::from_utf8(&b[10..10 + hlen]).unwrap();
    assert!(header.contains("'<f4'"), "{header}");
    let shape: Vec<usize> = header.split("'shape': (").nth(1).unwrap().split(')').next().unwrap()
        .split(',').filter_map(|s| s.trim().parse().ok()).collect();
    let data = b[10 + hlen..].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    (shape, data)
}

fn diff(a: &[f32], b: &[f32]) -> (f32, f32) {
    let max = a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
    let mean = a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32;
    (max, mean)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (dir, wav, out) = (&args[1], &args[2], &args[3]);
    let a = audio::decode(std::fs::read(wav).unwrap(), Some("wav")).unwrap();
    let a16 = audio::resample(&a, piano::SAMPLE_RATE);
    let mut seg = a16.samples[..160_000.min(a16.samples.len())].to_vec();
    seg.resize(160_000, 0.0);

    let front = piano::FrontEnd::new();
    let (shape, ref_mel) = npy(&format!("{dir}/ref_logmel.npy"));
    let mel = front.logmel(&seg);
    let (mx, mean) = diff(&mel, &ref_mel);
    println!("logmel {shape:?}: max |diff| {mx:.3} dB, mean {mean:.4} dB (resamplers differ)");

    let t = piano::PianoTranscriber::new().unwrap();
    let start = std::time::Instant::now();
    let outs = t.run_segment(ref_mel.clone()).unwrap();
    println!("one segment on the reference log-mel: {:?}", start.elapsed());
    for (name, o) in ["reg_onset", "reg_offset", "frame", "velocity"].iter().zip(&outs) {
        let (_, r) = npy(&format!("{dir}/ref_out_{name}.npy"));
        let (mx, mean) = diff(o, &r);
        println!("  {name}: max |diff| {mx:.2e}, mean {mean:.2e}");
    }

    let start = std::time::Instant::now();
    let notes = t.transcribe(&a, |_| {}).unwrap();
    println!("{:.1} s of audio -> {} notes in {:?}", a.duration(), notes.len(), start.elapsed());
    std::fs::write(out, serde_json::to_string(&notes).unwrap()).unwrap();
}
