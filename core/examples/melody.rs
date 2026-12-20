//! Dev probe: the melody `melody::extract` finds in a notes.json, as JSON.
//! cargo run --release -p clara-core --example melody -- notes.json [attacks.json] > melody.json
//! With a second transcription, `melody::extract_with_attacks` (a cover's melody).
use clara_core::{melody, transcribe::NoteEvent};

fn main() {
    let load = |path: &str| -> Vec<NoteEvent> {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        v
        .as_array()
        .unwrap()
        .iter()
        .map(|n| NoteEvent {
            start: n["start"].as_f64().unwrap(),
            end: n["end"].as_f64().unwrap(),
            pitch: n["pitch"].as_u64().unwrap() as u8,
            velocity: n["velocity"].as_u64().unwrap() as u8,
        })
        .collect()
    };
    let args: Vec<String> = std::env::args().collect();
    let notes = load(&args[1]);
    let line = match args.get(2) {
        Some(attacks) => melody::extract_with_attacks(&notes, Some(&load(attacks))),
        None => melody::extract(&notes),
    };
    println!("{}", serde_json::to_string(&line).unwrap());
}
