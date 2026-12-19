//! Clara's Rust side, imported by `App.tsx` from `clara-native`.
//!
//! Everything runs on the device: decoding (Symphonia), transcription
//! (Basic Pitch on the pure-Rust `tract` runtime), notation, engraving,
//! MusicXML/MIDI export and the playback synthesizer all come from
//! `clara-core`. Heavy work runs on the runtime's blocking threads.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use nsh_core::file_dialog::FileFilter;
use nsh_core::picker::{FilePickRequest, PickedStatus};
use nsh_core::prelude::*;
use clara_core::chords::Style;
use clara_core::audio::Audio;
use clara_core::edit::{Command, Editor};
use clara_core::{engrave, export, score, synth, transcribe, Model};

mod player;

/// What the nshm exports to TSX.
#[native_module("clara-native")]
fn native(registry: &mut Registry) {
    registry.module::<Scribe>();
}

const EXTENSIONS: [&str; 16] = [
    "mp3", "m4a", "aac", "wav", "flac", "ogg", "oga", "opus", "aif", "aiff", "caf", "mp4", "m4v", "mov",
    "mkv", "webm",
];

struct Session {
    title: String,
    /// The decoded recording, kept to listen again with the other model.
    audio: Audio,
    model: Model,
    notes: Vec<transcribe::NoteEvent>,
    /// What a cover's melody is taken from when `model` is the piano model,
    /// which hears voices poorly: Basic Pitch's notes, heard when a cover is
    /// first asked for.
    melody: Option<Vec<transcribe::NoteEvent>>,
    duration: f64,
    settings: score::ScoreSettings,
    /// The score as the editor has it, with its undo history.
    editor: Editor,
    /// `editor`'s draft laid out (engraved, played and exported).
    score: score::Score,
    /// Edited drafts of the other arrangements, to come back to.
    kept: Vec<(Option<Style>, Editor)>,
    /// The playback samples are out of date (rendered again on play).
    stale: bool,
}

impl Session {
    /// Lay the draft out again after it changed; playback is rendered again
    /// when next played.
    fn refresh(&mut self) {
        self.score = self.editor.draft.score();
        self.stale = true;
        player::set_samples(None);
    }
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
/// Progress of the running job, as f32 bits (0..=1).
static PROGRESS: AtomicU32 = AtomicU32::new(0);
static STAGE: Mutex<String> = Mutex::new(String::new());

fn set_stage(stage: &str, progress: f32) {
    *STAGE.lock().unwrap() = stage.to_string();
    PROGRESS.store(progress.to_bits(), Ordering::Relaxed);
}

/// The arrangement new files get: the last one chosen.
static ARRANGEMENT: Mutex<Option<Style>> = Mutex::new(None);
/// The model new files are heard with: the last one chosen.
static MODEL: Mutex<Model> = Mutex::new(Model::Piano);

fn model_name(m: Model) -> &'static str {
    m.name()
}

/// A cover needs its melody source: Basic Pitch's notes when the piano
/// model listened (None when the notes themselves will do).
fn needs_melody(model: Model, style: Option<Style>) -> bool {
    style == Some(Style::Cover) && model == Model::Piano
}

/// Listen to `audio` with Basic Pitch for a cover's melody, reporting
/// progress between `from` and `to`.
fn hear_melody(audio: &Audio, from: f32, to: f32) -> Result<Vec<transcribe::NoteEvent>, String> {
    set_stage("Listening for the melody", from);
    clara_core::transcribe(audio, Model::General, |p| PROGRESS.store((from + (to - from) * p).to_bits(), Ordering::Relaxed))
        .map_err(|e| e.to_string())
}

type Heard = (Vec<transcribe::NoteEvent>, Option<Vec<transcribe::NoteEvent>>, score::ScoreSettings, clara_core::edit::Draft);

/// Transcribe `audio` with `model` and notate it, reporting progress.
fn listen(audio: &Audio, model: Model) -> Result<Heard, String> {
    let style = *ARRANGEMENT.lock().unwrap();
    let both = needs_melody(model, style);
    let split = if both { 0.7 } else { 0.93 };
    set_stage("Listening for notes", 0.08);
    let notes = clara_core::transcribe(audio, model, |p| PROGRESS.store((0.08 + (split - 0.08) * p).to_bits(), Ordering::Relaxed))
        .map_err(|e| e.to_string())?;
    if notes.is_empty() {
        return Err("No notes were heard in this file.".into());
    }
    let melody = if both { Some(hear_melody(audio, split, 0.93)?) } else { None };
    set_stage("Writing the score", 0.94);
    let settings = score::ScoreSettings { accompaniment: style, loudness: clara_core::audio::loudness(audio), ..model.score_settings() };
    let draft = score::draft_with_melody(&notes, melody.as_deref(), &settings);
    Ok((notes, melody, settings, draft))
}

/// Write the score again from the transcription (a new tempo or meter, or
/// another model's notes), as a step undo takes back.
fn rebuild(s: &mut Session, label: &str) -> String {
    let draft = score::draft_with_melody(&s.notes, s.melody.as_deref(), &s.settings);
    s.editor.replace(label, draft);
    s.refresh();
    summary(s)
}

/// Render the playback samples if the score changed since.
fn ensure_samples(s: &mut Session) {
    if s.stale || !player::has_samples() {
        player::set_samples(Some(synth::render(&export::score_notes(&s.score), synth::SAMPLE_RATE)));
        s.stale = false;
    }
}

fn summary(s: &Session) -> String {
    serde_json::json!({
        "title": s.title,
        "duration": s.duration,
        "notes": s.notes.len(),
        "measures": s.score.measures.len(),
        "tempo": s.score.tempo_bpm.round(),
        "meter": s.score.beats_per_measure,
        "keyFifths": s.score.key_fifths,
        "minor": s.score.minor,
        "seconds": s.score.duration_seconds(),
        "arrangement": s.score.accompaniment.unwrap_or("notes"),
        "chords": s.score.chords.len(),
        "model": model_name(s.model),
        "edited": s.editor.edited,
    })
    .to_string()
}

/// Decode, transcribe and notate a file's bytes (on a blocking thread).
fn run_pipeline(name: String, bytes: Vec<u8>) -> Result<String, String> {
    let ext = std::path::Path::new(&name).extension().and_then(|e| e.to_str()).map(str::to_lowercase);
    set_stage("Reading audio", 0.02);
    let audio = clara_core::audio::decode(bytes, ext.as_deref()).map_err(|e| e.to_string())?;
    let model = *MODEL.lock().unwrap();
    let (notes, melody, settings, draft) = listen(&audio, model)?;
    let title = std::path::Path::new(&name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .replace(['_', '-'], " ");
    let score = draft.score();
    let editor = Editor::new(draft);
    let mut session =
        Session { title, duration: audio.duration(), audio, model, notes, melody, settings, editor, score, kept: Vec::new(), stale: true };
    set_stage("Preparing playback", 0.97);
    ensure_samples(&mut session);
    let out = summary(&session);
    *SESSION.lock().unwrap() = Some(session);
    set_stage("Done", 1.0);
    Ok(out)
}

/// Decode `%XX` escapes in a `file:` URL's path.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn output_dir(base: Option<PathBuf>) -> Result<PathBuf, String> {
    let dir = base.ok_or("This device has no app folder to save to.")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn safe_name(title: &str) -> String {
    let s: String = title.chars().map(|c| if c.is_alphanumeric() || c == ' ' { c } else { '_' }).collect();
    let s = s.trim().to_string();
    if s.is_empty() { "score".into() } else { s }
}

fn edit_result(s: &Session, changed: bool) -> String {
    let summary: serde_json::Value = serde_json::from_str(&summary(s)).unwrap_or_default();
    serde_json::json!({ "state": s.editor.state(), "changed": changed, "summary": summary }).to_string()
}

/// Offline audio/video to piano sheet music.
#[module]
pub struct Scribe;

#[module]
impl Scribe {
    /// Shows the file picker for an audio or video file and transcribes it.
    /// Resolves to a JSON summary of the score, or "" when cancelled.
    pub async fn open() -> Result<String, String> {
        // No stage while the user chooses: the UI shows progress only once
        // there is one.
        set_stage("", 0.0);
        let mut request = FilePickRequest::new(false, 1);
        request.filters = vec![FileFilter::new("Audio or video", EXTENSIONS)];
        let files = pick_files(request).await;
        let Some(file) = files.into_iter().next() else {
            return Ok(String::new());
        };
        if file.status == PickedStatus::TooLarge {
            return Err("That file is too large (over 512 MB).".into());
        }
        let name = file.name.clone();
        let bytes = file.data.bytes().to_vec();
        Self::transcribe_bytes(name, bytes).await
    }

    /// Transcribes a file's bytes (`name` gives its extension). Resolves to
    /// a JSON summary of the score.
    pub async fn transcribe_bytes(name: String, bytes: Vec<u8>) -> Result<String, String> {
        set_stage("Starting", 0.0);
        blocking(move || run_pipeline(name, bytes)).await.map_err(|e| e.to_string())?
    }

    /// The running job's progress, 0 to 1.
    pub fn progress() -> f64 {
        f32::from_bits(PROGRESS.load(Ordering::Relaxed)) as f64
    }

    /// What the running job is doing.
    pub fn stage() -> String {
        STAGE.lock().unwrap().clone()
    }

    /// The current score engraved for a width in points, as JSON (glyph
    /// paths, draw items, systems and the playback cursor).
    pub fn sheet(width: f64, staff_space: f64) -> Result<String, String> {
        let guard = SESSION.lock().unwrap();
        let s = guard.as_ref().ok_or("No score yet.")?;
        let layout = engrave::Layout {
            width: width as f32,
            staff_space: staff_space as f32,
            title: Some(s.title.clone()),
        };
        let sheet = engrave::engrave(&s.score, &layout);
        serde_json::to_string(&sheet).map_err(|e| e.to_string())
    }

    /// Notates the transcription again with a tempo (0: detect) and beats
    /// per measure (0: detect). Resolves to the new JSON summary.
    pub async fn rescore(tempo: f64, meter: u32) -> Result<String, String> {
        blocking(move || {
            let mut guard = SESSION.lock().unwrap();
            let s = guard.as_mut().ok_or("No score yet.")?;
            s.settings.tempo_bpm = (tempo > 0.0).then_some(tempo as f32);
            s.settings.beats_per_measure = (meter > 0).then_some(meter as u8);
            Ok(rebuild(s, "Tempo and meter"))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Switches between the transcription ("notes"), a piano cover of the
    /// melody over the chords ("cover") and an accompaniment written from the
    /// recognized chords ("block", "pop" or "ballad"), for this score and the
    /// files opened after it. Resolves to the new JSON summary, or "" when no
    /// file is open. A first cover of a piano-model transcription listens
    /// again for the melody (reported by `progress` and `stage`).
    pub async fn arrange(style: String) -> Result<String, String> {
        let style = match style.as_str() {
            "notes" | "" => None,
            other => Some(Style::parse(other).ok_or_else(|| format!("Unknown arrangement: {other}"))?),
        };
        *ARRANGEMENT.lock().unwrap() = style;
        blocking(move || {
            let audio = match SESSION.lock().unwrap().as_ref() {
                None => return Ok(String::new()),
                Some(s) if needs_melody(s.model, style) && s.melody.is_none() => Some(s.audio.clone()),
                Some(_) => None,
            };
            let melody = match audio {
                Some(audio) => Some(hear_melody(&audio, 0.05, 0.9)?),
                None => None,
            };
            set_stage("Writing the score", 0.94);
            let mut guard = SESSION.lock().unwrap();
            let Some(s) = guard.as_mut() else { return Ok(String::new()) };
            if melody.is_some() {
                s.melody = melody;
            }
            let current = s.settings.accompaniment;
            s.settings.accompaniment = style;
            // Keep this arrangement's edits to come back to; take up the
            // new one's where it was edited before.
            let fresh = || Editor::new(score::draft_with_melody(&s.notes, s.melody.as_deref(), &s.settings));
            let next = match s.kept.iter().position(|(k, _)| *k == style) {
                Some(i) => s.kept.remove(i).1,
                None => fresh(),
            };
            let previous = std::mem::replace(&mut s.editor, next);
            if previous.edited {
                s.kept.retain(|(k, _)| *k != current);
                s.kept.push((current, previous));
            }
            s.refresh();
            let out = summary(s);
            set_stage("Done", 1.0);
            Ok(out)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Chooses the model that listens: "piano" (a piano recording) or
    /// "general" (any instrument, a song). Applies to the files opened after
    /// this and, when one is open, hears it again. Resolves to the new JSON
    /// summary, or "" when no file is open.
    pub async fn listen_with(model: String) -> Result<String, String> {
        let model = Model::parse(&model).ok_or_else(|| format!("Unknown model: {model}"))?;
        *MODEL.lock().unwrap() = model;
        player::stop();
        blocking(move || {
            let audio = match SESSION.lock().unwrap().as_ref() {
                Some(s) if s.model != model => s.audio.clone(),
                Some(s) => return Ok(summary(s)),
                None => return Ok(String::new()),
            };
            let (notes, melody, settings, draft) = listen(&audio, model)?;
            let mut guard = SESSION.lock().unwrap();
            let s = guard.as_mut().ok_or("No score yet.")?;
            (s.model, s.notes, s.melody, s.settings) = (model, notes, melody, settings);
            s.editor.replace("Listen again", draft);
            // Kept edits were of the other model's notes.
            s.kept.clear();
            s.refresh();
            set_stage("Done", 1.0);
            Ok(summary(s))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// The model new files are heard with: "piano" or "general".
    pub fn model() -> String {
        MODEL.lock().unwrap().name().to_string()
    }

    /// Plays the score from `from` seconds (the synthesized piano).
    pub async fn play(from: f64) -> Result<(), String> {
        blocking(move || {
            {
                let mut guard = SESSION.lock().unwrap();
                let s = guard.as_mut().ok_or("Nothing to play yet.")?;
                ensure_samples(s);
            }
            player::play(from)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Edits the score: `command` is an editor command as JSON (`{"op":
    /// "pitch", "by": 1}`, see `clara_core::edit::Command`). Resolves to
    /// JSON: the editor's `state`, whether the notes `changed` (engrave
    /// again) and the score's `summary`.
    pub fn edit(command: String) -> Result<String, String> {
        let cmd: Command = serde_json::from_str(&command).map_err(|e| format!("Not an editor command: {e}"))?;
        let mut guard = SESSION.lock().unwrap();
        let s = guard.as_mut().ok_or("No score yet.")?;
        let changed = s.editor.apply(cmd)?;
        if changed {
            player::stop();
            s.refresh();
        }
        Ok(edit_result(s, changed))
    }

    /// The editor's state as `edit` gives it, with nothing changed.
    pub fn edit_state() -> Result<String, String> {
        let guard = SESSION.lock().unwrap();
        let s = guard.as_ref().ok_or("No score yet.")?;
        Ok(edit_result(s, false))
    }

    /// Plays the selected notes briefly (hearing a note as it is edited).
    pub async fn audition() -> Result<(), String> {
        let notes: Vec<(f64, f64, u8, u8)> = {
            let guard = SESSION.lock().unwrap();
            let Some(s) = guard.as_ref() else { return Ok(()) };
            let selected: Vec<&clara_core::edit::Note> =
                s.editor.draft.notes.iter().filter(|n| s.editor.selection.contains(&n.id)).collect();
            let first = selected.iter().map(|n| n.start).min();
            // The first chord of the selection.
            selected.iter().filter(|n| Some(n.start) == first).take(10).map(|n| (0.0, 0.5, n.pitch, n.velocity.max(60))).collect()
        };
        if notes.is_empty() || player::playing() {
            return Ok(());
        }
        blocking(move || player::audition(synth::render(&notes, synth::SAMPLE_RATE))).await.map_err(|e| e.to_string())?
    }

    /// Stops playback.
    pub fn stop() {
        player::stop();
    }

    /// The playback position in seconds.
    pub fn position() -> f64 {
        player::position()
    }

    /// Whether the score is playing.
    pub fn playing() -> bool {
        player::playing()
    }

    /// Transcribes a local file by path or `file:` URL (a desktop drop).
    pub async fn transcribe_path(path: String) -> Result<String, String> {
        let path = path.strip_prefix("file://").map(percent_decode).unwrap_or(path);
        set_stage("Starting", 0.0);
        blocking(move || {
            let bytes = std::fs::read(&path).map_err(|e| format!("Could not open the file: {e}"))?;
            let name = std::path::Path::new(&path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("audio")
                .to_string();
            run_pipeline(name, bytes)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Saves the score as MusicXML ("musicxml"), MIDI ("midi") or SVG
    /// ("svg") in the app's data folder; resolves to the file's path.
    pub async fn export(kind: String) -> Result<String, String> {
        let dir = output_dir(nsh_core::data_dir())?;
        blocking(move || {
            let guard = SESSION.lock().unwrap();
            let s = guard.as_ref().ok_or("No score yet.")?;
            let (ext, bytes) = match kind.as_str() {
                "musicxml" => ("musicxml", export::musicxml(&s.score, &s.title).into_bytes()),
                "midi" => ("mid", export::midi(&s.score)),
                "svg" => {
                    let layout = engrave::Layout { width: 820.0, staff_space: 7.0, title: Some(s.title.clone()) };
                    ("svg", engrave::to_svg(&engrave::engrave(&s.score, &layout), &[]).into_bytes())
                }
                other => return Err(format!("Unknown export format: {other}")),
            };
            let name = match s.score.accompaniment {
                Some("cover") => format!("{} (piano cover)", s.title),
                Some(style) => format!("{} ({style} accompaniment)", s.title),
                None => s.title.clone(),
            };
            let path = dir.join(format!("{}.{ext}", safe_name(&name)));
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            Ok(path.to_string_lossy().into_owned())
        })
        .await
        .map_err(|e| e.to_string())?
    }
}
