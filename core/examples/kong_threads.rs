//! How tract's runs of the piano model scale across threads.
use clara_core::piano;
fn main() {
    let t = piano::PianoTranscriber::new().unwrap();
    let mel = vec![-20.0f32; 1001 * 229];
    for threads in [1usize, 2, 4] {
        let start = std::time::Instant::now();
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| t.run_segment(mel.clone()).unwrap());
            }
        });
        println!("{threads} concurrent segments: {:?}", start.elapsed());
    }
}
