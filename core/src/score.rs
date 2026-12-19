//! From performed notes (seconds) to a notated two-staff piano score:
//! clean-up, beat tracking, meter and key detection, quantization,
//! hand separation, pitch spelling and notatable durations with ties.

use serde::Serialize;

use crate::chords::{self, GridNote, Style, Symbol};
use crate::edit::{Draft, Note};
use crate::melody;
use crate::transcribe::NoteEvent;

/// Grid divisions per beat (quarter note). 4 = sixteenth-note grid.
pub const DIVISIONS: u32 = 4;

#[derive(Debug, Clone)]
pub struct ScoreSettings {
    /// Fixed tempo in BPM; `None` estimates it.
    pub tempo_bpm: Option<f32>,
    /// Fixed beats per measure (3 or 4, etc.); `None` estimates 3 or 4.
    pub beats_per_measure: Option<u8>,
    /// Fixed split: notes at or above this MIDI pitch go to the right hand.
    /// `None` separates the hands adaptively.
    pub split_pitch: Option<u8>,
    /// Drop notes quieter than this velocity (1..127).
    pub min_velocity: u8,
    /// Drop notes that look like overtones of a louder simultaneous note.
    pub remove_overtones: bool,
    /// Drop very short notes, and short soft ones (a general model's ghosts;
    /// on the piano model's notes this would drop fast repeated notes).
    pub ghost_filter: bool,
    /// Write an accompaniment in this style from the recognized chords
    /// instead of transcribing the notes.
    pub accompaniment: Option<Style>,
    /// The recording's loudness ([`crate::audio::loudness`]): a piano cover
    /// follows its dynamics, sparer where it is quiet and fuller where it is
    /// loud. Empty: one texture throughout.
    pub loudness: Vec<f32>,
}

impl Default for ScoreSettings {
    fn default() -> Self {
        ScoreSettings {
            tempo_bpm: None,
            beats_per_measure: None,
            split_pitch: None,
            min_velocity: 20,
            remove_overtones: true,
            ghost_filter: true,
            accompaniment: None,
            loudness: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Score {
    pub tempo_bpm: f32,
    pub beats_per_measure: u8,
    pub beat_unit: u8,
    /// Grid divisions per beat.
    pub divisions: u32,
    /// Key signature: sharps (positive) or flats (negative).
    pub key_fifths: i8,
    pub minor: bool,
    /// The lower staff uses a treble clef (a high left-hand part).
    pub lower_treble: bool,
    pub measures: Vec<Measure>,
    /// Chord symbols (accompaniment only), in order.
    pub chords: Vec<ChordAt>,
    /// The accompaniment's style, or `None` for a transcription.
    pub accompaniment: Option<&'static str>,
}

/// A chord symbol placed in a measure.
#[derive(Debug, Clone, Serialize)]
pub struct ChordAt {
    /// Index into `Score::measures`.
    pub measure: usize,
    /// Divisions from the start of the measure.
    pub offset: u32,
    /// Where the chord starts in the recording, in seconds.
    pub seconds: f64,
    pub symbol: Symbol,
    pub text: String,
}

impl Score {
    pub fn measure_len(&self) -> u32 {
        self.beats_per_measure as u32 * self.divisions
    }
    pub fn seconds_per_division(&self) -> f64 {
        60.0 / self.tempo_bpm as f64 / self.divisions as f64
    }
    pub fn duration_seconds(&self) -> f64 {
        self.measures.len() as f64 * self.measure_len() as f64 * self.seconds_per_division()
    }
    /// Every event, with its measure index and staff.
    pub fn events(&self) -> impl Iterator<Item = (usize, usize, &Event)> {
        self.measures.iter().enumerate().flat_map(|(m, measure)| {
            measure
                .staves
                .iter()
                .enumerate()
                .flat_map(move |(s, evs)| evs.iter().map(move |e| (m, s, e)))
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Measure {
    pub number: u32,
    /// `[right hand (treble), left hand (bass)]`.
    pub staves: [Vec<Event>; 2],
}

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub id: u32,
    /// Divisions from the start of the measure.
    pub offset: u32,
    /// Length in divisions.
    pub duration: u32,
    /// 1 whole, 2 half, 4 quarter, 8 eighth, 16 sixteenth.
    pub base: u8,
    pub dots: u8,
    /// A rest that fills the whole measure (drawn as a centred whole rest).
    pub measure_rest: bool,
    /// Empty for a rest.
    pub notes: Vec<Pitch>,
    /// Start and length in seconds at the score tempo (for playback).
    pub time: f64,
    pub seconds: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Pitch {
    pub midi: u8,
    /// 0..=6 for C D E F G A B.
    pub step: u8,
    /// -1 flat, 0 natural, 1 sharp.
    pub alter: i8,
    pub octave: i8,
    pub velocity: u8,
    /// Tied to the same pitch in the next event of this staff.
    pub tie_start: bool,
    /// Tied from the previous event.
    pub tie_stop: bool,
    /// The editor's note this is (or is a tied piece of): [`Note::id`].
    pub note: u32,
}

impl Pitch {
    /// Diatonic step number: C4 = 28 (4 * 7), D4 = 29, ...
    pub fn diatonic(&self) -> i32 {
        self.octave as i32 * 7 + self.step as i32
    }
}

// ---------------------------------------------------------------- clean-up

pub fn clean(notes: &[NoteEvent], s: &ScoreSettings) -> Vec<NoteEvent> {
    let mut v: Vec<NoteEvent> = notes
        .iter()
        .copied()
        .filter(|n| n.velocity >= s.min_velocity)
        // A general model's ghosts: blips, and short soft notes.
        .filter(|n| !s.ghost_filter || (n.end - n.start >= 0.05 && !(n.end - n.start < 0.12 && n.velocity < 40)))
        .collect();
    v.sort_by(|a, b| a.start.total_cmp(&b.start));
    if s.remove_overtones {
        // Overtone intervals above a fundamental: octave, 12th, 2 octaves,
        // 2 octaves + major 3rd, 2 octaves + 5th.
        const HARMONICS: [(u8, f32); 5] = [(12, 0.7), (19, 0.8), (24, 0.9), (28, 0.9), (31, 0.9)];
        let mut keep = vec![true; v.len()];
        for i in 0..v.len() {
            let n = v[i];
            let mut j = i;
            while j > 0 && n.start - v[j - 1].start < 0.06 {
                j -= 1;
            }
            let mut k = j;
            while k < v.len() && v[k].start - n.start < 0.06 {
                let m = v[k];
                if k != i {
                    for (h, ratio) in HARMONICS {
                        if m.pitch + h == n.pitch
                            && (n.velocity as f32) < m.velocity as f32 * ratio
                            && n.end <= m.end + 0.25
                        {
                            keep[i] = false;
                        }
                    }
                }
                k += 1;
            }
        }
        v = v.into_iter().zip(keep).filter(|(_, k)| *k).map(|(n, _)| n).collect();
    }
    v
}

// --------------------------------------------------------- beat tracking

const FPS: f64 = 100.0;

fn onset_envelope(notes: &[NoteEvent], len_frames: usize) -> Vec<f64> {
    let mut env = vec![0.0f64; len_frames];
    for n in notes {
        let c = n.start * FPS;
        let w = n.velocity as f64 / 127.0 * if n.pitch < 55 { 1.3 } else { 1.0 };
        let lo = (c - 4.0).floor().max(0.0) as usize;
        let hi = ((c + 4.0).ceil() as usize).min(len_frames.saturating_sub(1));
        for (t, e) in env.iter_mut().enumerate().take(hi + 1).skip(lo) {
            let d = t as f64 - c;
            *e += w * (-0.5 * (d / 1.5).powi(2)).exp();
        }
    }
    env
}

/// Beat period in frames, by autocorrelation with a tempo prior.
fn estimate_period(env: &[f64]) -> f64 {
    let min_lag = (FPS * 60.0 / 200.0) as usize; // 200 BPM
    let max_lag = (FPS * 60.0 / 45.0) as usize; // 45 BPM
    let mut best = (f64::MIN, FPS * 60.0 / 100.0);
    for lag in min_lag..=max_lag.min(env.len().saturating_sub(1)) {
        let ac: f64 = (0..env.len() - lag).map(|t| env[t] * env[t + lag]).sum();
        let bpm = FPS * 60.0 / lag as f64;
        // Prefer tempos near 100 BPM (log-Gaussian, one octave wide).
        let prior = (-0.5 * ((bpm / 100.0).log2() / 0.9).powi(2)).exp();
        let score = ac * prior;
        if score > best.0 {
            best = (score, lag as f64);
        }
    }
    best.1
}

/// Dynamic-programming beat tracker (Ellis 2007). Returns beat times in seconds.
fn track_beats(env: &[f64], period: f64) -> Vec<f64> {
    let n = env.len();
    if n == 0 {
        return vec![0.0];
    }
    let max_e = env.iter().cloned().fold(1e-9, f64::max);
    let env: Vec<f64> = env.iter().map(|e| e / max_e).collect();
    let alpha = 400.0;
    let mut score = env.clone();
    let mut back = vec![usize::MAX; n];
    let lo_off = (period * 0.5).round() as usize;
    let hi_off = (period * 2.0).round() as usize;
    for t in 0..n {
        let mut best = (0.0f64, usize::MAX);
        for off in lo_off.max(1)..=hi_off {
            if off > t {
                break;
            }
            let tau = t - off;
            let pen = -alpha * ((off as f64 / period).ln()).powi(2);
            let v = score[tau] + pen;
            if best.1 == usize::MAX || v > best.0 {
                best = (v, tau);
            }
        }
        if best.1 != usize::MAX && best.0 > 0.0 {
            score[t] = env[t] + best.0;
            back[t] = best.1;
        }
    }
    // Start the backtrace at the best-scoring frame in the last period.
    let tail_start = n.saturating_sub(period.ceil() as usize + 1);
    let mut t = (tail_start..n).max_by(|&a, &b| score[a].total_cmp(&score[b])).unwrap_or(n - 1);
    let mut beats = vec![t];
    while back[t] != usize::MAX {
        t = back[t];
        beats.push(t);
    }
    beats.reverse();
    beats.into_iter().map(|f| f as f64 / FPS).collect()
}

/// Beat grid: beat times extended before and after the tracked beats.
struct BeatGrid {
    times: Vec<f64>,
}

impl BeatGrid {
    fn new(mut beats: Vec<f64>, period_s: f64, first_onset: f64, last_end: f64) -> Self {
        if beats.is_empty() {
            beats.push(first_onset);
        }
        // Beat 0 is the beat nearest the first onset (within a quarter beat).
        let tol = period_s * 0.25;
        while beats[0] > first_onset + tol {
            let b = beats[0] - period_s;
            beats.insert(0, b);
        }
        while beats.len() > 1 && beats[1] <= first_onset + tol {
            beats.remove(0);
        }
        while *beats.last().unwrap() < last_end + period_s * 4.0 {
            let b = beats.last().unwrap() + period_s;
            beats.push(b);
        }
        BeatGrid { times: beats }
    }

    /// Continuous beat position of a time.
    fn position(&self, t: f64) -> f64 {
        let b = &self.times;
        if t <= b[0] {
            return (t - b[0]) / (b[1] - b[0]);
        }
        let i = match b.binary_search_by(|x| x.total_cmp(&t)) {
            Ok(i) => return i as f64,
            Err(i) => i - 1,
        };
        if i + 1 >= b.len() {
            let last = b.len() - 1;
            return last as f64 + (t - b[last]) / (b[last] - b[last - 1]);
        }
        i as f64 + (t - b[i]) / (b[i + 1] - b[i])
    }

    /// The time at a continuous beat position (the inverse of `position`).
    fn time(&self, pos: f64) -> f64 {
        let b = &self.times;
        let i = (pos.floor().max(0.0) as usize).min(b.len() - 2);
        b[i] + (pos - i as f64) * (b[i + 1] - b[i])
    }
}

/// The phase (a time) that best aligns a straight beat grid of period `p` s.
fn grid_phase(notes: &[NoteEvent], p: f64, first_onset: f64) -> f64 {
    let score = |ph: f64| {
        notes
            .iter()
            .map(|n| (2.0 * std::f64::consts::PI * (n.start - ph) / p).cos() * n.velocity as f64)
            .sum::<f64>()
    };
    (0..24)
        .map(|k| first_onset + p * k as f64 / 24.0)
        .max_by(|a, b| score(*a).total_cmp(&score(*b)))
        .unwrap_or(first_onset)
}

/// Share of onsets that land on an off-beat sixteenth of a straight grid.
/// The share of onsets on the given sixteenths of a beat of `p` seconds
/// (0 on the beat, 2 the off-beat eighth, 1 and 3 the off-beat sixteenths).
fn sixteenth_share(notes: &[NoteEvent], p: f64, first_onset: f64, which: &[i64]) -> f64 {
    let phase = grid_phase(notes, p, first_onset);
    let hits = notes
        .iter()
        .filter(|n| {
            let x = (n.start - phase) / p;
            let k = ((x - x.floor()) * 4.0).round() as i64 % 4;
            which.contains(&k)
        })
        .count();
    hits as f64 / notes.len().max(1) as f64
}

/// One note per onset time (within 30 ms): a chord counts once.
fn distinct_onsets(notes: &[NoteEvent]) -> Vec<NoteEvent> {
    let mut v: Vec<NoteEvent> = notes.to_vec();
    v.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut out: Vec<NoteEvent> = Vec::new();
    for n in v {
        if out.last().is_none_or(|l| n.start - l.start > 0.03) {
            out.push(n);
        }
    }
    out
}

fn off_sixteenth_share(notes: &[NoteEvent], p: f64, first_onset: f64) -> f64 {
    sixteenth_share(notes, p, first_onset, &[1, 3])
}

/// Cosine similarity of two beat feature vectors, None if either is silent.
fn cosine(a: &[f64], b: &[f64]) -> Option<f64> {
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    (aa > 0.0 && bb > 0.0).then(|| ab / (aa * bb).sqrt())
}

/// Beats per measure from bar-level repetition: music repeats its patterns
/// (harmony, bass, accents) every measure, so beat features resemble those
/// a measure or two later. Similarity falls off with distance whatever the
/// meter, so the similarity-by-lag curve is detrended (a line in log lag)
/// and its peaks at lags 4 and 8 weighed against those at 3, 6 and 9.
/// Accent contrast alone could not tell 3 from 4 on real performances.
fn meter_from_repetition(features: &[Vec<f64>]) -> Option<u8> {
    const MAX_LAG: usize = 12;
    if features.len() < 4 * MAX_LAG {
        return None;
    }
    let curve: Vec<f64> = (1..=MAX_LAG)
        .map(|lag| {
            let sims: Vec<f64> = features.iter().zip(&features[lag..]).filter_map(|(a, b)| cosine(a, b)).collect();
            sims.iter().sum::<f64>() / sims.len().max(1) as f64
        })
        .collect();
    let xs: Vec<f64> = (1..=MAX_LAG).map(|l| (l as f64).ln()).collect();
    let n = MAX_LAG as f64;
    let (mx, my) = (xs.iter().sum::<f64>() / n, curve.iter().sum::<f64>() / n);
    let sxy: f64 = xs.iter().zip(&curve).map(|(x, y)| (x - mx) * (y - my)).sum();
    let sxx: f64 = xs.iter().map(|x| (x - mx).powi(2)).sum();
    let slope = sxy / sxx;
    let residual = |lag: usize| curve[lag - 1] - (my + slope * (xs[lag - 1] - mx));
    let four = (residual(4) + residual(8)) / 2.0;
    let three = (residual(3) + residual(6) + residual(9)) / 3.0;
    Some(if four >= three { 4 } else { 3 })
}

/// Choose beats per measure (3 or 4) from bar-level repetition, and the
/// downbeat phase from accents.
fn estimate_meter(notes: &[NoteEvent], grid: &BeatGrid, fixed: Option<u8>) -> (u8, usize) {
    let n_beats = grid.times.len();
    let mut accent = vec![0.0f64; n_beats];
    // Per beat: the pitch classes of the onsets within it, then the bass
    // pitch classes on the beat (doubled), then the accent.
    let mut features = vec![vec![0.0f64; 25]; n_beats];
    for n in notes {
        let p = grid.position(n.start);
        let w = n.velocity as f64 / 127.0;
        let pc = (n.pitch % 12) as usize;
        let within = p.floor().max(0.0) as usize;
        if within < n_beats {
            features[within][pc] += w;
        }
        let b = p.round();
        if (p - b).abs() < 0.15 && b >= 0.0 && (b as usize) < n_beats {
            let bass = if n.pitch < 55 { 1.6 } else { 1.0 };
            let long = (n.end - n.start).min(2.0) + 0.3;
            accent[b as usize] += w * bass * long;
            if n.pitch < 55 {
                features[b as usize][12 + pc] += 2.0 * w;
            }
        }
    }
    for (f, a) in features.iter_mut().zip(&accent) {
        f[24] = *a;
    }
    let novelty = harmonic_novelty(notes, grid);
    let candidates: Vec<u8> = match fixed {
        Some(m) => vec![m.max(1)],
        None => match meter_from_repetition(&features) {
            Some(m) => vec![m],
            None => vec![4, 3],
        },
    };
    // How much more a cue is on a phase's beats than off them, in
    // standard deviations of the cue.
    let contrast = |cue: &[f64], m: usize, phase: usize| {
        let (mut on, mut on_n, mut off, mut off_n) = (0.0, 0, 0.0, 0);
        for (i, a) in cue.iter().enumerate() {
            if i % m == phase {
                on += a;
                on_n += 1;
            } else {
                off += a;
                off_n += 1;
            }
        }
        let mean = cue.iter().sum::<f64>() / cue.len().max(1) as f64;
        let sd = (cue.iter().map(|a| (a - mean).powi(2)).sum::<f64>() / cue.len().max(1) as f64).sqrt().max(1e-9);
        (on / on_n.max(1) as f64 - off / off_n.max(1) as f64) / sd
    };
    let mut results: Vec<(f64, u8, usize)> = Vec::new();
    for m in candidates {
        for phase in 0..m as usize {
            // Accents (loud, long and low notes on the beat) and harmonic
            // change: chords change on downbeats. A pianist's melody often
            // crowds onto the half bar (Haru Haru's pickups), where accents
            // alone put the barline.
            let score = (contrast(&accent, m as usize, phase) + contrast(&novelty, m as usize, phase))
                * if m == 4 { 1.15 } else { 1.0 };
            results.push((score, m, phase));
        }
    }
    let max = results.iter().map(|r| r.0).fold(f64::MIN, f64::max);
    let min = results.iter().map(|r| r.0).fold(f64::MAX, f64::min);
    let bonus = 0.3 * (max - min);
    let best = results
        .into_iter()
        .map(|(sc, m, ph)| (sc + if ph == 0 { bonus } else { 0.0 }, m, ph))
        .fold((f64::MIN, 4u8, 0usize), |b, r| if r.0 > b.0 { r } else { b });
    (best.1, best.2)
}

/// Per beat, how much the harmony of the two beats from it differs from the
/// two before it (1 − the cosine of their pitch-class profiles, each note
/// counted for how long it sounds in each beat, bass notes more).
fn harmonic_novelty(notes: &[NoteEvent], grid: &BeatGrid) -> Vec<f64> {
    let n_beats = grid.times.len();
    let mut chroma = vec![[0.0f64; 12]; n_beats];
    for n in notes {
        let (s, e) = (grid.position(n.start), grid.position(n.end));
        let w = n.velocity as f64 / 127.0 * if n.pitch < 55 { 1.5 } else { 1.0 };
        let first = s.floor().max(0.0) as usize;
        let last = (e.ceil().max(0.0) as usize).min(n_beats);
        for (k, c) in chroma.iter_mut().enumerate().take(last).skip(first) {
            let overlap = e.min(k as f64 + 1.0) - s.max(k as f64);
            if overlap > 0.0 {
                c[(n.pitch % 12) as usize] += overlap * w;
            }
        }
    }
    let mut novelty = vec![0.0; n_beats];
    for i in 2..n_beats.saturating_sub(2) {
        let mut before = [0.0; 12];
        let mut after = [0.0; 12];
        for pc in 0..12 {
            before[pc] = chroma[i - 2][pc] + chroma[i - 1][pc];
            after[pc] = chroma[i][pc] + chroma[i + 1][pc];
        }
        let dot: f64 = (0..12).map(|pc| before[pc] * after[pc]).sum();
        let norm = |v: &[f64; 12]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
        novelty[i] = 1.0 - dot / (norm(&before) * norm(&after)).max(1e-9);
    }
    novelty
}

// ------------------------------------------------------------------- key

// Aarden-Essen key profiles (pitch-class frequencies in the Essen folksong
// collection), matched against note counts: 13 of 14 keys right on the
// MAESTRO excerpts, where Krumhansl's profiles over duration got 7.
const MAJOR_PROFILE: [f64; 12] = [17.77, 0.15, 14.93, 0.16, 19.8, 11.36, 0.29, 22.06, 0.15, 8.15, 0.23, 4.95];
const MINOR_PROFILE: [f64; 12] = [18.26, 0.74, 14.05, 16.86, 0.7, 14.44, 0.7, 18.62, 4.57, 1.93, 7.38, 1.76];

fn correlation(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let ma = a.iter().sum::<f64>() / 12.0;
    let mb = b.iter().sum::<f64>() / 12.0;
    let (mut num, mut da, mut db) = (0.0, 0.0, 0.0);
    for i in 0..12 {
        num += (a[i] - ma) * (b[i] - mb);
        da += (a[i] - ma).powi(2);
        db += (b[i] - mb).powi(2);
    }
    num / (da * db).sqrt().max(1e-12)
}

/// Key finding (Krumhansl–Schmuckler correlation, Aarden–Essen profiles,
/// each note counted once). Returns (fifths, minor).
fn estimate_key(notes: &[NoteEvent]) -> (i8, bool) {
    let mut hist = [0.0f64; 12];
    for n in notes {
        hist[(n.pitch % 12) as usize] += 1.0;
    }
    let mut best = (f64::MIN, 0i8, false);
    for tonic in 0..12 {
        let mut major = [0.0; 12];
        let mut minor = [0.0; 12];
        for i in 0..12 {
            major[(tonic + i) % 12] = MAJOR_PROFILE[i];
            minor[(tonic + i) % 12] = MINOR_PROFILE[i];
        }
        let total: f64 = hist.iter().sum::<f64>().max(1e-9);
        for (profile, is_minor) in [(major, false), (minor, true)] {
            // Less the share of notes the key signature would need accidentals
            // for (a minor key's raised seventh is its own): keys a fifth apart
            // can correlate alike, as A-flat and D-flat major do for Let It Go,
            // where G is common and G-flat all but absent.
            let scale: &[usize] = if is_minor { &[0, 2, 3, 5, 7, 8, 10, 11] } else { &[0, 2, 4, 5, 7, 9, 11] };
            let inside: f64 = scale.iter().map(|&d| hist[(tonic + d) % 12]).sum();
            let r = correlation(&hist, &profile) - 0.75 * (1.0 - inside / total);
            if r > best.0 {
                let major_tonic = if is_minor { (tonic + 3) % 12 } else { tonic };
                // Pitch class -> fifths, preferring at most 6 accidentals,
                // and flats at 6: G-flat major, E-flat minor.
                let mut fifths = ((major_tonic * 7) % 12) as i8;
                if fifths > 5 {
                    fifths -= 12;
                }
                best = (r, fifths, is_minor);
            }
        }
    }
    (best.1, best.2)
}

/// A major key and its relative minor share their notes, so note counts
/// alone often take one for the other. The chords tell them apart: switch
/// to the relative key when its tonic chord sounds well over twice as long
/// as the found key's (Haru Haru's C♭maj7–D♭–E♭m never touches G♭).
fn relative_mode(q: &[QNote], measure_len: i64, (fifths, minor): (i8, bool)) -> (i8, bool) {
    let spans = chords::recognize(q, measure_len, fifths, minor);
    let tonic = |fifths: i8, minor: bool| {
        let major = (fifths as i32 * 7).rem_euclid(12) as u8;
        if minor { (major + 9) % 12 } else { major }
    };
    let (home, other) = (tonic(fifths, minor), tonic(fifths, !minor));
    let lasting = |root: u8, minor: bool| -> i64 {
        spans
            .iter()
            .filter(|s| s.chord.root == root && s.chord.bass.is_none_or(|b| b == root))
            .filter(|s| {
                use chords::Quality::*;
                if minor { matches!(s.chord.quality, Minor | Minor7) } else { matches!(s.chord.quality, Major | Major7) }
            })
            .map(|s| s.end - s.start)
            .sum()
    };
    let total: i64 = spans.iter().map(|s| s.end - s.start).sum();
    let (here, there) = (lasting(home, minor), lasting(other, !minor));
    if there as f64 > 2.5 * here as f64 && there as f64 > 0.15 * total as f64 {
        (fifths, !minor)
    } else {
        (fifths, minor)
    }
}

// -------------------------------------------------------------- spelling

const NATURAL_PC: [u8; 7] = [0, 2, 4, 5, 7, 9, 11];
const SHARP_ORDER: [u8; 7] = [3, 0, 4, 1, 5, 2, 6]; // F C G D A E B
const FLAT_ORDER: [u8; 7] = [6, 2, 5, 1, 4, 0, 3]; // B E A D G C F

/// The alteration each letter has in a key signature.
pub fn key_alters(fifths: i8) -> [i8; 7] {
    let mut alters = [0i8; 7];
    if fifths > 0 {
        for &s in SHARP_ORDER.iter().take(fifths as usize) {
            alters[s as usize] = 1;
        }
    } else {
        for &s in FLAT_ORDER.iter().take((-fifths) as usize) {
            alters[s as usize] = -1;
        }
    }
    alters
}

/// Spell a MIDI pitch in a key. Returns (step, alter, octave).
pub fn spell(midi: u8, fifths: i8, minor: bool) -> (u8, i8, i8) {
    let pc = (midi % 12) as i32;
    let alters = key_alters(fifths);
    let in_key = |step: usize| (NATURAL_PC[step] as i32 + alters[step] as i32).rem_euclid(12);
    let finish = |step: usize, alter: i8| {
        let octave = ((midi as i32 - alter as i32 - NATURAL_PC[step] as i32) / 12 - 1) as i8;
        (step as u8, alter, octave)
    };
    for step in 0..7 {
        if in_key(step) == pc {
            return finish(step, alters[step]);
        }
    }
    // Chromatic. In minor keys, raise the 6th and 7th degrees (sharpward).
    let major_tonic = ((fifths as i32 * 7).rem_euclid(12)) as i32;
    let tonic = if minor { (major_tonic + 9) % 12 } else { major_tonic };
    let degree = (pc - tonic).rem_euclid(12);
    let sharpward = fifths >= 0 || (minor && (degree == 11 || degree == 9));
    for step in 0..7 {
        let target = if sharpward { in_key(step) + 1 } else { in_key(step) - 1 };
        if target.rem_euclid(12) == pc {
            let alter = alters[step] + if sharpward { 1 } else { -1 };
            if alter.abs() <= 1 {
                return finish(step, alter);
            }
        }
    }
    // Fall back to plain sharps.
    let sharp_steps = [0, 0, 1, 1, 2, 3, 3, 4, 4, 5, 5, 6];
    let step = sharp_steps[pc as usize];
    finish(step, (pc - NATURAL_PC[step] as i32) as i8)
}

// ----------------------------------------------------------------- hands

/// A quantized note: start and length in divisions from the grid origin.
type QNote = GridNote;

/// Assign each note to a hand (0 right, 1 left).
/// How loud each measure of a recording is, as a cover's texture: 0 soft,
/// 1 medium, 2 loud. Each measure's level (the median of it and its
/// neighbours) is ranked within the song: the quietest fifth is soft and
/// the loudest two fifths loud, if also more than 4 dB under (or within
/// 4 dB of) the song's loud level, its 90th-percentile measure; a song that
/// keeps one level stays medium. No level holds for a single measure. All
/// medium without a loudness curve. Measure `k` is the grid's ticks from
/// `k * measure_len`, with tick 0 at beat `origin / DIVISIONS` of `grid`.
fn measure_levels(loudness: &[f32], grid: &BeatGrid, origin: i64, measure_len: i64, n_measures: i64) -> Vec<u8> {
    let n = n_measures.max(0) as usize;
    if loudness.is_empty() || n == 0 {
        return vec![1; n];
    }
    let at = |tick: i64| grid.time((tick + origin) as f64 / DIVISIONS as f64);
    let db: Vec<f64> = (0..n as i64)
        .map(|k| {
            let a = ((at(k * measure_len) / crate::audio::LOUDNESS_HOP).floor().max(0.0) as usize).min(loudness.len());
            let b = ((at((k + 1) * measure_len) / crate::audio::LOUDNESS_HOP).ceil().max(0.0) as usize).clamp(a, loudness.len());
            let frames = &loudness[a..b];
            let rms = if frames.is_empty() { 0.0 } else { (frames.iter().map(|x| (x * x) as f64).sum::<f64>() / frames.len() as f64).sqrt() };
            20.0 * (rms + 1e-6).log10()
        })
        .collect();
    let quantile = |v: &[f64], q: f64| {
        let mut sorted = v.to_vec();
        sorted.sort_by(f64::total_cmp);
        sorted[((sorted.len() - 1) as f64 * q).round() as usize]
    };
    let reference = quantile(&db, 0.9);
    let smooth: Vec<f64> = (0..n)
        .map(|k| {
            let mut w: Vec<f64> = db[k.saturating_sub(1)..(k + 2).min(n)].to_vec();
            w.sort_by(f64::total_cmp);
            w[w.len() / 2]
        })
        .collect();
    let (quiet, loud) = (quantile(&smooth, 0.2), quantile(&smooth, 0.6));
    let mut levels: Vec<u8> = smooth
        .iter()
        .map(|&x| {
            if x < quiet && x < reference - 4.0 {
                0
            } else if x > loud && x > reference - 4.0 {
                2
            } else {
                1
            }
        })
        .collect();
    // A level held for one measure takes the one before it.
    for k in 1..n {
        if levels[k] != levels[k - 1] && levels.get(k + 1).is_some_and(|&next| next != levels[k]) {
            levels[k] = levels[k - 1];
        }
    }
    levels
}

/// Which hand plays each note (0 right, 1 left).
fn separate_hands(notes: &[QNote], split: Option<u8>) -> Vec<usize> {
    if let Some(sp) = split {
        return notes.iter().map(|n| if n.pitch >= sp { 0 } else { 1 }).collect();
    }
    let mut hands = vec![0usize; notes.len()];
    let (mut rh_run, mut lh_run) = (67.0f64, 50.0f64);
    let mut i = 0;
    while i < notes.len() {
        let (rh, lh) = (rh_run, lh_run);
        let mut j = i;
        while j < notes.len() && notes[j].start == notes[i].start {
            j += 1;
        }
        let mut idx: Vec<usize> = (i..j).collect();
        idx.sort_by_key(|&k| notes[k].pitch);
        // Where the hands are: halfway between where they were and where
        // the notes within a beat put them, if those fall into a left and a
        // right hand (a melody dropping below middle C over a low left hand
        // stays in the right).
        let (rh, lh) = match hand_centers(notes, notes[i].start) {
            Some((left, right)) => ((rh + right) / 2.0, (lh + left) / 2.0),
            None => (rh, lh),
        };
        // Try every split of this onset cluster: lowest k notes to the left hand.
        let mut best = (f64::MAX, 0usize);
        for k in 0..=idx.len() {
            let mut cost = 0.0;
            let (left, right) = idx.split_at(k);
            for &q in left {
                let p = notes[q].pitch as f64;
                cost += (p - lh).abs();
                // Above E4 the bass staff needs ledger lines.
                if p > 64.0 {
                    cost += (p - 64.0) * 3.0;
                }
            }
            for &q in right {
                let p = notes[q].pitch as f64;
                cost += (p - rh).abs();
                // Below A3 the treble staff needs ledger lines.
                if p < 57.0 {
                    cost += (57.0 - p) * 3.0;
                }
            }
            for part in [left, right] {
                if let (Some(&a), Some(&b)) = (part.first(), part.last()) {
                    let span = notes[b].pitch as f64 - notes[a].pitch as f64;
                    if span > 12.0 {
                        cost += (span - 12.0) * 8.0;
                    }
                }
            }
            if cost < best.0 {
                best = (cost, k);
            }
        }
        let (left, right) = idx.split_at(best.1);
        for &q in left {
            hands[q] = 1;
        }
        for &q in right {
            hands[q] = 0;
        }
        let (mut rh, mut lh) = (rh_run, lh_run);
        let mean = |part: &[usize]| part.iter().map(|&q| notes[q].pitch as f64).sum::<f64>() / part.len() as f64;
        if !right.is_empty() {
            rh = 0.7 * rh + 0.3 * mean(right);
        }
        if !left.is_empty() {
            lh = 0.7 * lh + 0.3 * mean(left);
        }
        rh = rh.max(62.0);
        lh = lh.min(55.0);
        // Keep the hands apart.
        if rh - lh < 7.0 {
            let mid = (rh + lh) / 2.0;
            rh = mid + 3.5;
            lh = mid - 3.5;
        }
        (rh_run, lh_run) = (rh, lh);
        i = j;
    }
    hands
}

/// Where the hands are around `at`: the pitches struck within a beat
/// split into a low and a high group (1-D two-means), as (left, right)
/// centres; `None` unless the groups lie well apart.
fn hand_centers(notes: &[QNote], at: i64) -> Option<(f64, f64)> {
    let reach = DIVISIONS as i64;
    let mut p: Vec<f64> = notes.iter().filter(|n| (n.start - at).abs() <= reach).map(|n| n.pitch as f64).collect();
    if p.len() < 3 {
        return None;
    }
    p.sort_by(f64::total_cmp);
    let total: f64 = p.iter().sum();
    let total_sq: f64 = p.iter().map(|x| x * x).sum();
    let (mut sum, mut sq) = (0.0, 0.0);
    let mut best: Option<(f64, f64, f64)> = None;
    for k in 1..p.len() {
        sum += p[k - 1];
        sq += p[k - 1] * p[k - 1];
        let (n1, n2) = (k as f64, (p.len() - k) as f64);
        let sse = (sq - sum * sum / n1) + ((total_sq - sq) - (total - sum) * (total - sum) / n2);
        if best.is_none_or(|b| sse < b.0) {
            best = Some((sse, sum / n1, (total - sum) / n2));
        }
    }
    // A left hand: low (centred at most at A3) and well apart from the right.
    best.and_then(|(_, left, right)| (right - left >= 9.0 && left <= 57.0).then_some((left, right)))
}

// ------------------------------------------------------------- durations

/// Notatable lengths in divisions (with DIVISIONS = 4): (length, base, dots).
const VALUES: [(u32, u8, u8); 8] = [
    (16, 1, 0),
    (12, 2, 1),
    (8, 2, 0),
    (6, 4, 1),
    (4, 4, 0),
    (3, 8, 1),
    (2, 8, 0),
    (1, 16, 0),
];

/// Whether a value of `len` sixteenths may start at `offset` in the measure
/// without hiding the beat. Inside a beat, the sixteenth–eighth–sixteenth
/// and sixteenth–dotted-eighth figures are written whole, not tied.
fn fits(offset: u32, len: u32, measure_len: u32) -> bool {
    match len {
        16 => offset == 0 && measure_len == 16,
        12 | 8 | 6 | 4 => offset % 4 == 0,
        3 => offset % 4 <= 1,
        2 => offset % 2 == 0 || offset % 4 == 1,
        _ => true,
    }
}

/// Split a span inside one measure into notatable pieces.
fn decompose(mut offset: u32, mut len: u32, measure_len: u32) -> Vec<(u32, u32, u8, u8)> {
    let mut out = Vec::new();
    while len > 0 {
        let &(d, base, dots) = VALUES
            .iter()
            .find(|(d, ..)| *d <= len && fits(offset, *d, measure_len))
            .unwrap_or(&(1, 16, 0));
        out.push((offset, d, base, dots));
        offset += d;
        len -= d;
    }
    out
}

// ----------------------------------------------------------------- build

/// One staff's timeline before splitting into measures: (start, len, pitches).
type Span = (i64, i64, Vec<(u8, u8)>);

fn staff_spans(notes: &[&QNote]) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let mut i = 0;
    while i < notes.len() {
        let start = notes[i].start;
        let mut j = i;
        let mut pitches: Vec<(u8, u8)> = Vec::new();
        let mut dur = 1;
        while j < notes.len() && notes[j].start == start {
            if !pitches.iter().any(|p| p.0 == notes[j].pitch) {
                pitches.push((notes[j].pitch, notes[j].velocity));
            }
            dur = dur.max(notes[j].dur);
            j += 1;
        }
        if j < notes.len() {
            let gap_to_next = notes[j].start - start;
            // Fill short gaps before the next chord (an early release, not a rest).
            if gap_to_next > dur && gap_to_next - dur <= 2 && gap_to_next - dur < dur {
                dur = gap_to_next;
            }
            dur = dur.min(gap_to_next);
        }
        pitches.sort();
        spans.push((start, dur.max(1), pitches));
        i = j;
    }
    spans
}

/// A note held just past a barline is almost always a late release (a decay
/// tail), not a tie into the next measure: it clutters the sheet with a tied
/// sixteenth. Clip overhangs of up to an eighth to the barline; and end the
/// piece at the barline after its last onset, however long the last chord
/// rings (a pedalled decay is not more measures of music).
fn trim_barline_overhangs(q: &mut [QNote], measure_len: i64) {
    let last_start = q.iter().map(|n| n.start).max().unwrap_or(0);
    let final_barline = (last_start.div_euclid(measure_len) + 1) * measure_len;
    for n in q.iter_mut() {
        if n.start + n.dur > final_barline {
            n.dur = (final_barline - n.start).max(1);
        }
        let end = n.start + n.dur;
        let over = end.rem_euclid(measure_len);
        let barline = end - over;
        if over == 0 || n.start >= barline {
            continue;
        }
        if over <= DIVISIONS as i64 / 2 {
            n.dur = barline - n.start;
        }
    }
}

/// Build a notated score from transcribed notes.
/// The beat grid and tempo of cleaned, non-empty notes.
fn beat_grid(notes: &[NoteEvent], s: &ScoreSettings) -> (BeatGrid, f32) {
    let first_onset = notes.iter().map(|n| n.start).fold(f64::MAX, f64::min);
    let last_end = notes.iter().map(|n| n.end).fold(0.0, f64::max);

    // Beats.
    let len_frames = ((last_end + 2.0) * FPS) as usize;
    let env = onset_envelope(&notes, len_frames);
    let mut period = match s.tempo_bpm {
        Some(bpm) => FPS * 60.0 / bpm as f64,
        None => estimate_period(&env),
    };
    if s.tempo_bpm.is_none() {
        // Choose the tempo octave that notates most simply: if many onsets
        // would fall on off-beat sixteenths, count twice as fast instead.
        let half = period / 2.0;
        // Likewise a slow beat with many onsets halfway between beats (the
        // beat tracker locked onto half notes): count those as beats.
        let bpm = FPS * 60.0 / period;
        if FPS * 60.0 / half <= 190.0
            && (off_sixteenth_share(&notes, period / FPS, first_onset) > 0.22
                || (bpm < 70.0 && sixteenth_share(&distinct_onsets(&notes), period / FPS, first_onset, &[2]) > 0.3))
        {
            period = half;
        }
    }
    let beats = if s.tempo_bpm.is_some() {
        // Fixed tempo: a straight grid phased to the strongest onsets.
        let p = period / FPS;
        let phase = grid_phase(&notes, p, first_onset);
        let mut v = vec![phase];
        while *v.last().unwrap() < last_end {
            v.push(v.last().unwrap() + p);
        }
        v
    } else {
        track_beats(&env, period)
    };
    let intervals: Vec<f64> = beats.windows(2).map(|w| w[1] - w[0]).collect();
    let median_interval = if intervals.is_empty() {
        period / FPS
    } else {
        let mut v = intervals.clone();
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 2]
    };
    let grid = BeatGrid::new(beats, median_interval, first_onset, last_end);
    let tempo_bpm = s.tempo_bpm.unwrap_or((60.0 / median_interval) as f32);
    (grid, tempo_bpm)
}

/// Beat times of the notes as `build` finds them (for tools/meter probes).
#[doc(hidden)]
pub fn beat_times(notes: &[NoteEvent], s: &ScoreSettings) -> Vec<f64> {
    let notes = clean(notes, s);
    if notes.is_empty() {
        return Vec::new();
    }
    beat_grid(&notes, s).0.times
}

/// Dev probe: the beat times, beats per measure and the index of the first
/// downbeat, as the score builder finds them.
#[doc(hidden)]
pub fn meter_probe(notes: &[NoteEvent], s: &ScoreSettings) -> (Vec<f64>, u8, usize) {
    let notes = clean(notes, s);
    if notes.is_empty() {
        return (Vec::new(), 4, 0);
    }
    let (grid, _) = beat_grid(&notes, s);
    let (bpm, phase) = estimate_meter(&notes, &grid, s.beats_per_measure);
    (grid.times, bpm, phase)
}

/// Dev probe: the key the score builder finds, as (fifths, minor).
#[doc(hidden)]
pub fn key_probe(notes: &[NoteEvent], s: &ScoreSettings) -> (i8, bool) {
    let d = draft_with_melody(notes, None, s);
    (d.key_fifths, d.minor)
}

/// Dev probe: the notes-mode chord symbols with their start and end in the
/// recording, in seconds (for comparing with timed chord labels).
#[doc(hidden)]
pub fn chord_probe(notes: &[NoteEvent], s: &ScoreSettings) -> Vec<(f64, f64, chords::ChordSpan, Symbol)> {
    let (d, timing) = draft_and_timing(notes, None, s);
    let at = |tick: i64| timing.as_ref().map_or(0.0, |(grid, offset)| grid.time((tick + offset) as f64 / DIVISIONS as f64));
    d.chords.iter().map(|c| (at(c.start), at(c.end), *c, Symbol::new(&c.chord, d.key_fifths, d.minor))).collect()
}

pub fn build(notes: &[NoteEvent], s: &ScoreSettings) -> Score {
    build_with_melody(notes, None, s)
}

/// `build`, with the notes a cover's melody is taken from when they are not
/// `notes` (the piano model hears a song's voice poorly; Basic Pitch well).
pub fn build_with_melody(notes: &[NoteEvent], melody_source: Option<&[NoteEvent]>, s: &ScoreSettings) -> Score {
    draft_with_melody(notes, melody_source, s).score()
}

/// What `build_with_melody` engraves, as notes on the grid the editor can
/// change ([`Draft`]).
pub fn draft_with_melody(notes: &[NoteEvent], melody_source: Option<&[NoteEvent]>, s: &ScoreSettings) -> Draft {
    draft_and_timing(notes, melody_source, s).0
}

/// `draft_with_melody`, and where the draft sits in the recording: the beat
/// grid and the grid tick (in divisions) of the draft's tick 0.
fn draft_and_timing(notes: &[NoteEvent], melody_source: Option<&[NoteEvent]>, s: &ScoreSettings) -> (Draft, Option<(BeatGrid, i64)>) {
    let raw = notes;
    let notes = clean(notes, s);
    let empty = || Draft::new(s.tempo_bpm.unwrap_or(100.0), s.beats_per_measure.unwrap_or(4), 0, false, s.accompaniment);
    if notes.is_empty() {
        return (empty(), None);
    }
    let (grid, tempo_bpm) = beat_grid(&notes, s);

    // Meter and downbeat. Measures start `phase` beats into the grid; if the
    // phase is not 0 the first measure starts before the grid (pickup).
    let (bpm, phase) = estimate_meter(&notes, &grid, s.beats_per_measure);
    let measure_len = bpm as u32 * DIVISIONS;
    let origin_beat = if phase == 0 { 0 } else { phase as i64 - bpm as i64 };
    let origin = origin_beat * DIVISIONS as i64;

    // Quantize.
    let quantize = |n: &NoteEvent| {
            let pos = grid.position(n.start);
            let p8 = (pos * 2.0).round() / 2.0;
            let snapped = if (pos - p8).abs() <= 0.14 { p8 } else { (pos * 4.0).round() / 4.0 };
            let a = (snapped * DIVISIONS as f64).round() as i64 - origin;
            // Note ends are less precise than onsets: prefer the nearest beat,
            // then the nearest eighth, then the sixteenth grid.
            let end_beats = grid.position(n.end);
            let d = DIVISIONS as f64;
            let b = if (end_beats - end_beats.round()).abs() <= 0.3 && end_beats.round() * d > a as f64 + origin as f64 {
                (end_beats.round() * d) as i64
            } else if ((end_beats * 2.0) - (end_beats * 2.0).round()).abs() <= 0.3 {
                ((end_beats * 2.0).round() * d / 2.0) as i64
            } else {
                (end_beats * d).round() as i64
            } - origin;
            QNote { start: a.max(0), dur: (b - a).max(1), pitch: n.pitch, velocity: n.velocity }
    };
    let mut q: Vec<QNote> = notes.iter().map(quantize).collect();
    trim_barline_overhangs(&mut q, measure_len as i64);
    q.sort_by_key(|n| (n.start, n.pitch));

    let (key_fifths, minor) = relative_mode(&q, measure_len as i64, estimate_key(&notes));
    let mut arrange_velocity = 70;
    let (staves, spans): ([Vec<QNote>; 2], Vec<chords::ChordSpan>) = match s.accompaniment {
        None => {
            let hands = separate_hands(&q, s.split_pitch);
            let mut staves: [Vec<QNote>; 2] = [Vec::new(), Vec::new()];
            for (n, h) in q.iter().zip(hands) {
                staves[h].push(*n);
            }
            // Chord symbols over the transcription, as on a pianist's sheet;
            // none over a melody heard alone before the first bass (a pickup).
            let ml = measure_len as i64;
            let first_bass = q.iter().filter(|n| n.pitch < 60).map(|n| n.start.div_euclid(ml) * ml).min().unwrap_or(0);
            let mut spans = chords::bridge_gaps(&chords::recognize(&q, ml, key_fifths, minor), ml);
            spans.retain(|sp| sp.end > first_bass);
            (staves, spans)
        }
        Some(Style::Cover) => {
            // With a separate melody source (Basic Pitch, for the piano model),
            // chords and groove are found from both transcriptions: chord
            // accuracy on the POP909 mixes rises from 0.75 to 0.81 (major and
            // minor, by duration), and Basic Pitch hears a song's bass better.
            let heard: Vec<QNote> = match melody_source {
                Some(src) => {
                    let general = crate::Model::General.score_settings();
                    let mut v: Vec<QNote> = clean(src, &ScoreSettings { accompaniment: None, ..general }).iter().map(quantize).collect();
                    trim_barline_overhangs(&mut v, measure_len as i64);
                    v
                }
                None => Vec::new(),
            };
            let mut both: Vec<QNote> = q.iter().chain(&heard).copied().collect();
            both.sort_by_key(|n| (n.start, n.pitch));
            let spans = chords::bridge_gaps(&chords::recognize(&both, measure_len as i64, key_fifths, minor), measure_len as i64);
            // With a separate melody source, this transcription's notes tell
            // re-struck notes from fragments.
            let tune = match melody_source {
                Some(source) => melody::extract_with_attacks(source, Some(raw)),
                None => melody::extract(raw),
            };
            let fast = tempo_bpm >= 110.0;
            // At a fast tempo a singer's sixteenths read better as eighths.
            let eighths = |n: &NoteEvent| {
                let half = DIVISIONS as f64 / 2.0;
                let snap = |t: f64| ((grid.position(t) * 2.0).round() * half) as i64 - origin;
                let a = snap(n.start);
                QNote { start: a.max(0), dur: (snap(n.end) - a).max(half as i64), pitch: n.pitch, velocity: n.velocity }
            };
            let mut line: Vec<QNote> = tune.iter().map(|n| if fast { eighths(n) } else { quantize(n) }).collect();
            trim_barline_overhangs(&mut line, measure_len as i64);
            let mut v: Vec<u8> = q.iter().map(|n| n.velocity).collect();
            v.sort_unstable();
            let velocity = v[v.len() / 2].clamp(60, 95);
            let groove = chords::groove(&both, measure_len as i64);
            let figures: &[QNote] = if heard.is_empty() { &q } else { &heard };
            let last = spans.iter().map(|sp| sp.end).max().unwrap_or(0);
            let levels = measure_levels(&s.loudness, &grid, origin, measure_len as i64, (last + measure_len as i64 - 1) / measure_len as i64);
            let parts = chords::CoverParts {
                spans: &spans,
                melody: &line,
                figures,
                groove: groove.as_deref(),
                measure_len: measure_len as i64,
                velocity,
                fast,
                fifths: key_fifths,
                minor,
                levels: &levels,
            };
            (chords::cover(&parts), spans)
        }
        Some(style) => {
            let spans = chords::recognize(&q, measure_len as i64, key_fifths, minor);
            let mut v: Vec<u8> = q.iter().map(|n| n.velocity).collect();
            v.sort_unstable();
            let velocity = v[v.len() / 2].clamp(55, 90);
            arrange_velocity = velocity;
            (chords::arrange(&spans, style, measure_len as i64, velocity), spans)
        }
    };
    // One length per chord, up to the next onset, as the sheet shows them;
    // leading measures empty in both hands are dropped.
    let mut draft = Draft::new(tempo_bpm, bpm, key_fifths, minor, s.accompaniment);
    draft.velocity = arrange_velocity;
    let ml = measure_len as i64;
    let first = staves.iter().flatten().map(|n| n.start).min().unwrap_or(0);
    let shift = first.div_euclid(ml) * ml;
    for (staff, list) in staves.iter().enumerate() {
        let mut sorted: Vec<&QNote> = list.iter().collect();
        sorted.sort_by_key(|n| (n.start, n.pitch));
        for (start, len, pitches) in staff_spans(&sorted) {
            for (pitch, velocity) in pitches {
                draft.add_note(staff as u8, start - shift, len, pitch, velocity);
            }
        }
    }
    draft.chords = spans
        .iter()
        .filter(|sp| sp.end - shift > 0)
        .map(|sp| chords::ChordSpan { start: (sp.start - shift).max(0), end: sp.end - shift, chord: sp.chord })
        .collect();
    draft.tidy();
    draft.measures = draft.measure_count();
    (draft, Some((grid, origin + shift)))
}

/// Spell `midi` with the alteration `alter` (a spelling the editor chose):
/// the letter it makes, or `None` past a single sharp or flat.
pub fn spell_with(midi: u8, alter: i8) -> Option<(u8, i8, i8)> {
    let pc = midi as i32 - alter as i32;
    let step = NATURAL_PC.iter().position(|&n| (n as i32 - pc).rem_euclid(12) == 0)?;
    let octave = ((midi as i32 - alter as i32 - NATURAL_PC[step] as i32).div_euclid(12) - 1) as i8;
    Some((step as u8, alter, octave))
}

/// Lay out a draft as measures of events: chords and rests split at
/// barlines into notatable values and tied across them.
pub(crate) fn layout(d: &Draft) -> Score {
    let measure_len = d.measure_len() as u32;
    let key_fifths = d.key_fifths;
    let minor = d.minor;
    let spd = 60.0 / d.tempo_bpm as f64 / DIVISIONS as f64;
    let lh: Vec<&Note> = d.notes.iter().filter(|n| n.staff == 1).collect();
    let lh_high = lh.iter().filter(|n| n.pitch >= 57).count();
    let lower_treble = !lh.is_empty() && lh_high as f64 >= lh.len() as f64 * 0.8;
    let n_measures = d.measure_count();
    let total = n_measures as i64 * measure_len as i64;

    let mut measures: Vec<Measure> = (0..n_measures)
        .map(|i| Measure { number: i as u32 + 1, staves: [Vec::new(), Vec::new()] })
        .collect();
    let mut next_id = 0u32;
    let symbols: Vec<(&chords::ChordSpan, Symbol)> =
        d.chords.iter().map(|span| (span, Symbol::new(&span.chord, key_fifths, minor))).collect();

    for staff in 0..2u8 {
        // Fill the timeline with chords and rests.
        let mut timeline: Vec<(i64, i64, Vec<&Note>)> = Vec::new();
        let mut cursor = 0i64;
        for (start, len, group) in d.chords_of(staff) {
            if start > cursor {
                timeline.push((cursor, start - cursor, Vec::new()));
            }
            let start = start.max(cursor);
            let len = len.min(total - start);
            if len <= 0 {
                continue;
            }
            timeline.push((start, len, group));
            cursor = start + len;
        }
        if cursor < total {
            timeline.push((cursor, total - cursor, Vec::new()));
        }

        // Split at barlines and into notatable pieces, tying notes across them.
        for (start, len, group) in timeline {
            let mut pieces: Vec<(usize, u32, u32, u8, u8)> = Vec::new();
            let mut pos = start;
            let stop = start + len;
            while pos < stop {
                let m = (pos / measure_len as i64) as usize;
                let m_end = (m as i64 + 1) * measure_len as i64;
                let seg_end = stop.min(m_end);
                let off = (pos - m as i64 * measure_len as i64) as u32;
                for (o, d, base, dots) in decompose(off, (seg_end - pos) as u32, measure_len) {
                    pieces.push((m, o, d, base, dots));
                }
                pos = seg_end;
            }
            let n_pieces = pieces.len();
            for (k, (m, offset, duration, base, dots)) in pieces.into_iter().enumerate() {
                let abs = m as u32 * measure_len + offset;
                // In an accompaniment, spell chord tones as the chord names them.
                let chord = symbols.iter().find(|(span, _)| span.start <= abs as i64 && (abs as i64) < span.end);
                let notes: Vec<Pitch> = group
                    .iter()
                    .map(|n| {
                        let midi = n.pitch;
                        let (step, alter, octave) = n
                            .alter
                            .and_then(|a| spell_with(midi, a))
                            .or_else(|| chord.and_then(|(span, sym)| chords::spell_tone(midi, &span.chord, sym)))
                            .unwrap_or_else(|| spell(midi, key_fifths, minor));
                        Pitch {
                            midi,
                            step,
                            alter,
                            octave,
                            velocity: n.velocity,
                            tie_start: k + 1 < n_pieces,
                            tie_stop: k > 0,
                            note: n.id,
                        }
                    })
                    .collect();
                measures[m].staves[staff as usize].push(Event {
                    id: next_id,
                    offset,
                    duration,
                    base,
                    dots,
                    measure_rest: false,
                    notes,
                    time: abs as f64 * spd,
                    seconds: duration as f64 * spd,
                });
                next_id += 1;
            }
        }
    }

    // Merge rests that fill a whole measure into one measure rest.
    for (m, measure) in measures.iter_mut().enumerate() {
        for staff in measure.staves.iter_mut() {
            if staff.iter().all(|e| e.notes.is_empty()) {
                let id = staff.first().map(|e| e.id).unwrap_or(next_id);
                *staff = vec![Event {
                    id,
                    offset: 0,
                    duration: measure_len,
                    base: 1,
                    dots: 0,
                    measure_rest: true,
                    notes: Vec::new(),
                    time: (m as u32 * measure_len) as f64 * spd,
                    seconds: measure_len as f64 * spd,
                }];
            }
        }
    }

    let chords: Vec<ChordAt> = symbols
        .iter()
        .filter(|(span, _)| span.start < total)
        .map(|(span, symbol)| {
            let m = (span.start / measure_len as i64) as usize;
            ChordAt {
                measure: m,
                offset: (span.start - m as i64 * measure_len as i64) as u32,
                seconds: span.start as f64 * spd,
                symbol: symbol.clone(),
                text: symbol.text(),
            }
        })
        .collect();

    Score {
        tempo_bpm: d.tempo_bpm,
        beats_per_measure: d.beats_per_measure,
        beat_unit: 4,
        divisions: DIVISIONS,
        key_fifths,
        minor,
        lower_treble,
        measures,
        chords,
        accompaniment: d.style.map(Style::name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spelling() {
        assert_eq!(spell(60, 0, false), (0, 0, 4)); // C4
        assert_eq!(spell(61, 0, false), (0, 1, 4)); // C#4
        assert_eq!(spell(61, -1, false), (1, -1, 4)); // Db4 in F
        assert_eq!(spell(66, 1, false), (3, 1, 4)); // F#4 in G
        assert_eq!(spell(68, 0, true), (4, 1, 4)); // G#4 in A minor
        assert_eq!(spell(61, -1, true), (0, 1, 4)); // C#4 in D minor (leading tone)
        assert_eq!(spell(70, -2, false), (6, -1, 4)); // Bb4 in Bb
        assert_eq!(spell(71, 0, false), (6, 0, 4)); // B4
        assert_eq!(spell(72, 0, false), (0, 0, 5)); // C5
    }

    #[test]
    fn decomposition() {
        assert_eq!(decompose(0, 16, 16), vec![(0, 16, 1, 0)]);
        assert_eq!(decompose(2, 6, 16), vec![(2, 2, 8, 0), (4, 4, 4, 0)]);
        assert_eq!(decompose(0, 6, 16), vec![(0, 6, 4, 1)]);
        assert_eq!(decompose(0, 12, 12), vec![(0, 12, 2, 1)]);
        // Sixteenth–eighth–sixteenth and sixteenth–dotted eighth, untied;
        // an eighth across the beat is still tied.
        assert_eq!(decompose(1, 2, 16), vec![(1, 2, 8, 0)]);
        assert_eq!(decompose(5, 3, 16), vec![(5, 3, 8, 1)]);
        assert_eq!(decompose(3, 2, 16), vec![(3, 1, 16, 0), (4, 1, 16, 0)]);
    }

    /// Notes of I–IV–V7–I in a key (`tonic`, major or minor), a melody on
    /// top, one chord a second.
    fn cadence(tonic: u8, minor: bool) -> Vec<NoteEvent> {
        let third = if minor { 3 } else { 4 };
        let chords: [Vec<u8>; 4] = [
            vec![0, 12 + third, 19],
            vec![5, 12 + if minor { 8 } else { 9 }, 24],
            vec![7, 11 + 12, 14 + 12, 17 + 12],
            vec![0, 12 + third, 19],
        ];
        let melody: [[u8; 4]; 4] = [[24 + third, 26, 24 + third, 31], [29, 31, 29, 24 + third], [26, 23 + 12, 26, 31], [24, 31, 24 + third, 24]];
        let mut notes = Vec::new();
        for (i, chord) in chords.iter().enumerate() {
            let t = 1.0 + i as f64;
            for &p in chord {
                notes.push(NoteEvent { start: t, end: t + 0.95, pitch: 36 + tonic + p, velocity: 70 });
            }
            for (k, &p) in melody[i].iter().enumerate() {
                let s = t + k as f64 * 0.25;
                notes.push(NoteEvent { start: s, end: s + 0.24, pitch: 48 + tonic + p, velocity: 85 });
            }
        }
        notes
    }

    #[test]
    fn keys_of_cadences() {
        assert_eq!(estimate_key(&cadence(0, false)), (0, false)); // C major
        assert_eq!(estimate_key(&cadence(7, false)), (1, false)); // G major
        assert_eq!(estimate_key(&cadence(3, false)), (-3, false)); // E-flat major
        assert_eq!(estimate_key(&cadence(9, true)), (0, true)); // A minor
        assert_eq!(estimate_key(&cadence(0, true)), (-3, true)); // C minor
    }

    #[test]
    fn steady_quarters_make_four_four() {
        // C major scale at 120 BPM, quarter notes, with a louder bass note each bar.
        let mut notes = Vec::new();
        for i in 0..16 {
            let t = 1.0 + i as f64 * 0.5;
            notes.push(NoteEvent { start: t, end: t + 0.45, pitch: 60 + [0, 2, 4, 5, 7, 9, 11, 12][i % 8], velocity: 80 });
            if i % 4 == 0 {
                notes.push(NoteEvent { start: t, end: t + 1.9, pitch: 48, velocity: 100 });
            }
        }
        let score = build(&notes, &ScoreSettings::default());
        assert!((score.tempo_bpm - 120.0).abs() < 3.0, "tempo {}", score.tempo_bpm);
        assert_eq!(score.beats_per_measure, 4);
        let rh = &score.measures[0].staves[0];
        assert_eq!(rh.len(), 4, "{rh:?}");
        assert!(rh.iter().all(|e| e.base == 4 && e.notes.len() == 1));
        let lh = &score.measures[0].staves[1];
        assert_eq!(lh[0].notes[0].midi, 48);
        assert_eq!(lh[0].base, 1, "bass whole note: {lh:?}");
    }
}
