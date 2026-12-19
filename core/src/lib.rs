//! Clara core: offline audio/video to playable piano sheet music.
//!
//! Pipeline: [`audio::decode`] → [`transcribe()`] (the piano model,
//! [`piano::PianoTranscriber`], or Basic Pitch, [`transcribe::Transcriber`]) → [`score::build`]
//! → [`engrave::engrave`] (a draw list for a Canvas) / [`export`] (MusicXML,
//! MIDI) / [`synth::render`] (WAV for playback). Everything runs on-device.

pub mod audio;
pub mod chords;
pub mod engrave;
pub mod export;
pub mod glyphs;
pub mod edit;
pub mod melody;
pub mod piano;
pub mod score;
pub mod synth;
pub mod transcribe;

#[derive(Debug, Clone)]
pub enum Error {
    Decode(String),
    Model(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Decode(m) => write!(f, "could not read the audio: {m}"),
            Error::Model(m) => write!(f, "transcription failed: {m}"),
        }
    }
}

impl std::error::Error for Error {}

/// Which model listens for the notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Model {
    /// Kong et al.'s piano model (MAESTRO-trained): for piano recordings.
    #[default]
    Piano,
    /// Spotify's Basic Pitch: any instrument, singing, a band (less exact).
    General,
}

impl Model {
    pub fn parse(s: &str) -> Option<Model> {
        match s {
            "piano" => Some(Model::Piano),
            "general" => Some(Model::General),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Model::Piano => "piano",
            Model::General => "general",
        }
    }
    /// Score settings for this model's notes: Basic Pitch's need clearing
    /// of overtone and other ghosts; the piano model's are clean (removing
    /// "overtones" would remove real octaves, and short soft notes real
    /// repeated ones).
    pub fn score_settings(self) -> score::ScoreSettings {
        match self {
            Model::Piano => score::ScoreSettings { remove_overtones: false, ghost_filter: false, min_velocity: 1, ..Default::default() },
            Model::General => score::ScoreSettings::default(),
        }
    }
}

/// Transcribes decoded audio into performed notes. Each model is loaded the
/// first time it is used and kept. `progress` gets a fraction in 0..=1.
pub fn transcribe(audio: &audio::Audio, model: Model, progress: impl FnMut(f32) + Send) -> Result<Vec<transcribe::NoteEvent>, Error> {
    use std::sync::{Arc, Mutex};
    fn cached<T>(slot: &Mutex<Option<Arc<T>>>, load: impl FnOnce() -> Result<T, Error>) -> Result<Arc<T>, Error> {
        let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(Arc::new(load()?));
        }
        Ok(slot.clone().unwrap())
    }
    static PIANO: Mutex<Option<Arc<piano::PianoTranscriber>>> = Mutex::new(None);
    static GENERAL: Mutex<Option<Arc<transcribe::Transcriber>>> = Mutex::new(None);
    match model {
        Model::Piano => cached(&PIANO, piano::PianoTranscriber::new)?.transcribe(audio, progress),
        Model::General => cached(&GENERAL, transcribe::Transcriber::new)?.transcribe(audio, &transcribe::Settings::default(), progress),
    }
}

/// Decode and transcribe a file's bytes into performed notes.
pub fn transcribe_file(
    bytes: Vec<u8>,
    extension: Option<&str>,
    model: Model,
    progress: impl FnMut(f32) + Send,
) -> Result<(Vec<transcribe::NoteEvent>, f64), Error> {
    let audio = audio::decode(bytes, extension)?;
    let duration = audio.duration();
    let notes = transcribe(&audio, model, progress)?;
    Ok((notes, duration))
}

/// Render the notated score to a WAV file's bytes for playback.
pub fn playback_wav(score: &score::Score) -> Vec<u8> {
    let samples = synth::render(&export::score_notes(score), synth::SAMPLE_RATE);
    audio::encode_wav(&samples, synth::SAMPLE_RATE)
}
