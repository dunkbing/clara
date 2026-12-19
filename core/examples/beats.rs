//! Dev probe: beat times for a notes.json, as the score builder finds them.
//! cargo run --release -p clara-core --example beats -- notes.json piano|general > beats.json
use clara_core::{score, transcribe::NoteEvent, Model};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&args[1]).unwrap()).unwrap();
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
    let model = Model::parse(args.get(2).map(String::as_str).unwrap_or("piano")).unwrap_or_default();
    let s = model.score_settings();
    let cleaned = score::clean(&notes, &s);
    let beats = score::beat_times(&notes, &s);
    println!("{}", serde_json::json!({ "beats": beats, "notes": cleaned }));
}
