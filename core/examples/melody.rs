//! Dev probe: the melody `melody::extract` finds in a notes.json, as JSON.
//! cargo run --release -p clara-core --example melody -- notes.json > melody.json
use clara_core::{melody, transcribe::NoteEvent};

fn main() {
    let path = std::env::args().nth(1).expect("notes.json");
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let notes: Vec<NoteEvent> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|n| NoteEvent {
            start: n["start"].as_f64().unwrap(),
            end: n["end"].as_f64().unwrap(),
            pitch: n["pitch"].as_u64().unwrap() as u8,
            velocity: n["velocity"].as_u64().unwrap() as u8,
        })
        .collect();
    println!("{}", serde_json::to_string(&melody::extract(&notes)).unwrap());
}
