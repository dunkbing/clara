//! Dev probe: the piano cover from saved transcriptions, without transcribing again.
//! cargo run --release -p clara-core --example cover -- notes.json heard.json out_dir [audio file] [width]
//! (notes.json and heard.json as the CLI writes them for `--accompaniment cover`).
use clara_core::{chords::Style, engrave, score, transcribe::NoteEvent, Model};

fn load(path: &str) -> Vec<NoteEvent> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    v.as_array()
        .unwrap()
        .iter()
        .map(|n| NoteEvent {
            start: n["start"].as_f64().unwrap(),
            end: n["end"].as_f64().unwrap(),
            pitch: n["pitch"].as_u64().unwrap() as u8,
            velocity: n["velocity"].as_u64().unwrap() as u8,
        })
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (notes, heard) = (load(&args[1]), load(&args[2]));
    let out = std::path::Path::new(&args[3]);
    std::fs::create_dir_all(out).unwrap();
    let loudness = match args.get(4) {
        Some(path) => clara_core::audio::loudness(&clara_core::audio::decode(std::fs::read(path).unwrap(), None).unwrap()),
        None => Vec::new(),
    };
    let settings = score::ScoreSettings { accompaniment: Some(Style::Cover), loudness, ..Model::Piano.score_settings() };
    let sc = score::build_with_melody(&notes, Some(&heard), &settings);
    let width = args.get(5).and_then(|w| w.parse().ok()).unwrap_or(900.0);
    let sheet = engrave::engrave(&sc, &engrave::Layout { width, staff_space: 7.0, title: Some("cover".into()) });
    std::fs::write(out.join("score.json"), serde_json::to_string_pretty(&sc).unwrap()).unwrap();
    std::fs::write(out.join("sheet.svg"), engrave::to_svg(&sheet, &[])).unwrap();
    std::fs::write(out.join("score.mid"), clara_core::export::midi(&sc)).unwrap();
    eprintln!("{} measures, key fifths {} {}", sc.measures.len(), sc.key_fifths, if sc.minor { "minor" } else { "major" });
}
