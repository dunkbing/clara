//! Notes for each context margin, to check how little overlap is enough.
//!     kong_margin OUT_DIR AUDIO.wav...   writes OUT_DIR/<name>.m<margin>.json
use clara_core::{audio, piano};
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let t = piano::PianoTranscriber::new().unwrap();
    for wav in &args[2..] {
        let a = audio::decode(std::fs::read(wav).unwrap(), Some("wav")).unwrap();
        let name = std::path::Path::new(wav).file_stem().unwrap().to_str().unwrap();
        for margin in [250usize, 100, 50] {
            let start = std::time::Instant::now();
            let out = t.outputs_with_margin(&a, margin, |_| {}).unwrap();
            let notes = piano::notes_from_outputs(&out);
            println!("{name} margin {margin}: {} notes in {:?}", notes.len(), start.elapsed());
            std::fs::write(format!("{}/{name}.m{margin}.json", args[1]), serde_json::to_string(&notes).unwrap()).unwrap();
        }
    }
}
