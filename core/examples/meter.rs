//! Dev probe: beats, meter and downbeat phase for a notes.json.
//! cargo run --release -p clara-core --example meter -- notes.json piano|general [score.json]
//! With a third argument, also writes the notes-mode chord symbols there, timed in seconds; with a fourth, the notes-mode score.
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
    let (beats, meter, phase) = score::meter_probe(&notes, &model.score_settings());
    let (fifths, minor) = score::key_probe(&notes, &model.score_settings());
    if let Some(out) = args.get(3) {
        let chords: Vec<_> = score::chord_probe(&notes, &model.score_settings())
            .into_iter()
            .map(|(start, end, span, symbol)| {
                serde_json::json!({ "start": start, "end": end, "tick": span.start, "tick_end": span.end, "root": span.chord.root, "symbol": symbol })
            })
            .collect();
        std::fs::write(out, serde_json::to_string(&chords).unwrap()).unwrap();
    }
    if let Some(out) = args.get(4) {
        let sc = score::build_with_melody(&notes, None, &model.score_settings());
        std::fs::write(out, serde_json::to_string(&sc).unwrap()).unwrap();
    }
    println!("{}", serde_json::json!({ "beats": beats, "meter": meter, "phase": phase, "fifths": fifths, "minor": minor }));
}
