//! Command-line front end, used for testing the pipeline on desktop.
//!
//! clara <input audio/video> <output dir> [--tempo BPM] [--meter N] [--width PT] [--accompaniment block|pop|ballad|cover] [--model piano|general]

use std::path::Path;
use std::time::Instant;

use clara_core::{engrave, export, score};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: clara <input> <output dir> [--tempo BPM] [--meter N] [--width PT] [--accompaniment block|pop|ballad|cover] [--model piano|general]");
        std::process::exit(2);
    }
    let input = Path::new(&args[1]);
    let out = Path::new(&args[2]);
    std::fs::create_dir_all(out).expect("create output dir");
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|v| v.parse::<f32>().ok());

    let bytes = std::fs::read(input).expect("read input");
    let ext = input.extension().and_then(|e| e.to_str());
    let t = Instant::now();
    let model = args
        .iter()
        .position(|a| a == "--model")
        .and_then(|i| args.get(i + 1))
        .map(|v| clara_core::Model::parse(v).expect("--model takes piano or general"))
        .unwrap_or_default();
    let fail = |e: clara_core::Error| -> ! {
        eprintln!("error: {e}");
        std::process::exit(1)
    };
    let audio = clara_core::audio::decode(bytes, ext).unwrap_or_else(|e| fail(e));
    let duration = audio.duration();
    let notes = clara_core::transcribe(&audio, model, |_| {}).unwrap_or_else(|e| fail(e));
    eprintln!("{:.1}s of audio -> {} notes in {:?}", duration, notes.len(), t.elapsed());
    let style = args
        .iter()
        .position(|a| a == "--accompaniment")
        .and_then(|i| args.get(i + 1))
        .map(|v| clara_core::chords::Style::parse(v).expect("--accompaniment takes block, pop, ballad or cover"));
    // A cover's melody comes from Basic Pitch, which hears voices.
    let melody_notes = match (style, model) {
        (Some(clara_core::chords::Style::Cover), clara_core::Model::Piano) => {
            let t = Instant::now();
            let n = clara_core::transcribe(&audio, clara_core::Model::General, |_| {}).unwrap_or_else(|e| fail(e));
            eprintln!("melody source: {} notes in {:?}", n.len(), t.elapsed());
            Some(n)
        }
        _ => None,
    };

    let settings = score::ScoreSettings {
        remove_overtones: model.score_settings().remove_overtones,
        min_velocity: model.score_settings().min_velocity,
        ghost_filter: model.score_settings().ghost_filter,
        tempo_bpm: flag("--tempo"),
        beats_per_measure: flag("--meter").map(|v| v as u8),
        accompaniment: style,
        loudness: clara_core::audio::loudness(&audio),
        ..Default::default()
    };
    let t = Instant::now();
    let sc = score::build_with_melody(&notes, melody_notes.as_deref(), &settings);
    let title = input.file_stem().and_then(|s| s.to_str()).unwrap_or("Untitled").to_string();
    let layout = engrave::Layout { width: flag("--width").unwrap_or(820.0), staff_space: 7.0, title: Some(title.clone()) };
    let sheet = engrave::engrave(&sc, &layout);
    if !sc.chords.is_empty() {
        let chords: Vec<&str> = sc.chords.iter().map(|c| c.text.as_str()).collect();
        eprintln!("chords: {}", chords.join(" "));
    }
    eprintln!(
        "score: {} measures, {}/{} at {:.0} BPM, key fifths {} {} ({:?})",
        sc.measures.len(), sc.beats_per_measure, sc.beat_unit, sc.tempo_bpm, sc.key_fifths,
        if sc.minor { "minor" } else { "major" }, t.elapsed()
    );

    let w = |name: &str, data: &[u8]| std::fs::write(out.join(name), data).expect("write output");
    w("notes.json", serde_json::to_string(&notes).unwrap().as_bytes());
    if let Some(heard) = &melody_notes {
        w("heard.json", serde_json::to_string(heard).unwrap().as_bytes());
    }
    w("cleaned.json", serde_json::to_string(&score::clean(&notes, &settings)).unwrap().as_bytes());
    w("score.json", serde_json::to_string_pretty(&sc).unwrap().as_bytes());
    w("sheet.json", serde_json::to_string(&sheet).unwrap().as_bytes());
    w("sheet.svg", engrave::to_svg(&sheet, &[]).as_bytes());
    w("score.musicxml", export::musicxml(&sc, &title).as_bytes());
    w("score.mid", &export::midi(&sc));
    w("performance.mid", &export::performance_midi(&notes));
    let t = Instant::now();
    w("playback.wav", &clara_core::playback_wav(&sc));
    eprintln!("synthesized playback in {:?}; wrote {}", t.elapsed(), out.display());
}
