//! Accompaniment: chord recognition on the beat grid, and a two-hand piano
//! accompaniment (no melody) written from the chords.
//!
//! Recognition scores every beat's pitch-class profile (duration × loudness,
//! with the lowest notes counted again as the bass) against chord templates,
//! then a Viterbi pass picks the chord sequence: changing chord costs less on
//! a downbeat than in mid-measure, so harmonic rhythm comes out as measures
//! and half measures rather than flickering with passing notes.

use serde::Serialize;

use crate::score::{spell, DIVISIONS};

/// Chord qualities, with their intervals above the root and the weight each
/// tone has when matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Major,
    Minor,
    Dominant7,
    Major7,
    Minor7,
    Diminished,
    Sus4,
}

const QUALITIES: [Quality; 7] = [
    Quality::Major,
    Quality::Minor,
    Quality::Dominant7,
    Quality::Major7,
    Quality::Minor7,
    Quality::Diminished,
    Quality::Sus4,
];

impl Quality {
    pub fn intervals(self) -> &'static [u8] {
        match self {
            Quality::Major => &[0, 4, 7],
            Quality::Minor => &[0, 3, 7],
            Quality::Dominant7 => &[0, 4, 7, 10],
            Quality::Major7 => &[0, 4, 7, 11],
            Quality::Minor7 => &[0, 3, 7, 10],
            Quality::Diminished => &[0, 3, 6],
            Quality::Sus4 => &[0, 5, 7],
        }
    }
    /// The suffix of a chord symbol: C, Cm, C7, Cmaj7, Cm7, Cdim, Csus4.
    pub fn suffix(self) -> &'static str {
        match self {
            Quality::Major => "",
            Quality::Minor => "m",
            Quality::Dominant7 => "7",
            Quality::Major7 => "maj7",
            Quality::Minor7 => "m7",
            Quality::Diminished => "dim",
            Quality::Sus4 => "sus4",
        }
    }
    /// MusicXML's `<kind>`.
    pub fn musicxml_kind(self) -> &'static str {
        match self {
            Quality::Major => "major",
            Quality::Minor => "minor",
            Quality::Dominant7 => "dominant",
            Quality::Major7 => "major-seventh",
            Quality::Minor7 => "minor-seventh",
            Quality::Diminished => "diminished",
            Quality::Sus4 => "suspended-fourth",
        }
    }
    /// How much evidence a quality needs over a plain triad.
    fn complexity(self) -> f64 {
        match self {
            Quality::Major | Quality::Minor => 0.0,
            Quality::Dominant7 => 0.10,
            Quality::Minor7 => 0.14,
            Quality::Major7 => 0.14,
            Quality::Diminished => 0.12,
            Quality::Sus4 => 0.20,
        }
    }
    fn weight(self, interval: u8) -> f64 {
        match interval {
            0 => 1.0,
            3 | 4 => 1.0,
            7 => 0.8,
            _ => 0.9,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Chord {
    /// Pitch class of the root, 0 = C.
    pub root: u8,
    pub quality: Quality,
    /// Pitch class of the bass when it is not the root (a slash chord).
    pub bass: Option<u8>,
}

impl Chord {
    pub fn pitch_classes(&self) -> Vec<u8> {
        self.quality.intervals().iter().map(|i| (self.root + i) % 12).collect()
    }
    pub fn bass_pc(&self) -> u8 {
        self.bass.unwrap_or(self.root)
    }
}

/// A chord over a span of the grid (divisions from the grid origin).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChordSpan {
    pub start: i64,
    pub end: i64,
    pub chord: Chord,
}

/// A note on the grid, as the score builder quantized it.
#[derive(Debug, Clone, Copy)]
pub struct GridNote {
    pub start: i64,
    pub dur: i64,
    pub pitch: u8,
    pub velocity: u8,
}

/// Accompaniment styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Sustained chords in both hands, struck once a measure or chord.
    Block,
    /// Bass on the strong beats and chords on every beat (oom-pah; a waltz in 3/4).
    Pop,
    /// A broken-chord left hand in eighths under sustained right-hand chords.
    Ballad,
    /// A piano cover: the song's melody in the right hand, with a chord tone
    /// under its strong-beat notes, over a broken-chord left hand.
    Cover,
}

impl Style {
    pub fn parse(s: &str) -> Option<Style> {
        match s {
            "block" => Some(Style::Block),
            "pop" => Some(Style::Pop),
            "ballad" => Some(Style::Ballad),
            "cover" => Some(Style::Cover),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Style::Block => "block",
            Style::Pop => "pop",
            Style::Ballad => "ballad",
            Style::Cover => "cover",
        }
    }
}

// ------------------------------------------------------------ recognition

const BEAT: i64 = DIVISIONS as i64;

/// Pitch-class profiles per beat: (all notes, bass notes, total weight).
fn beat_profiles(notes: &[GridNote], n_beats: usize) -> Vec<([f64; 12], [f64; 12], f64)> {
    // A melody's passing and neighbour tones say little about the harmony:
    // a note that is the top voice when struck, above middle C, counts half.
    let melody: Vec<bool> = notes
        .iter()
        .map(|n| {
            n.pitch >= 60
                && notes.iter().any(|o| o.pitch < n.pitch && o.start <= n.start && o.start + o.dur > n.start)
                && !notes.iter().any(|o| o.pitch > n.pitch && o.start <= n.start && o.start + o.dur > n.start)
        })
        .collect();
    let mut out = vec![([0.0f64; 12], [0.0f64; 12], 0.0f64); n_beats];
    // Where the latest bass note was struck: notes held from before it were
    // let go (or re-pedalled) when the left hand moved on.
    let mut bass_since = i64::MIN;
    for (b, (chroma, bass, total)) in out.iter_mut().enumerate() {
        let (b0, b1) = (b as i64 * BEAT, (b as i64 + 1) * BEAT);
        // The bass: the lowest note sounding, or a new one struck a little
        // above a bass held (under the pedal) from before.
        let mut lowest: Option<(u8, f64)> = None;
        let mut lowest_struck: Option<(u8, f64)> = None;
        for (n, &top) in notes.iter().zip(&melody) {
            let overlap = (n.start + n.dur).min(b1) - n.start.max(b0);
            if overlap <= 0 {
                continue;
            }
            // A note struck in this beat counts more than one held into it.
            let struck = if n.start >= b0 { 1.0 } else { 0.6 };
            let voice = if top { 0.5 } else { 1.0 };
            let w = overlap as f64 / BEAT as f64 * (0.3 + n.velocity as f64 / 127.0) * struck * voice;
            chroma[(n.pitch % 12) as usize] += w;
            *total += w;
            if n.start >= bass_since && lowest.is_none_or(|(p, _)| n.pitch < p) {
                lowest = Some((n.pitch, w));
            }
            if n.start >= b0 && lowest_struck.is_none_or(|(p, _)| n.pitch < p) {
                lowest_struck = Some((n.pitch, w));
            }
        }
        // Only a note at most a fourth above a held bass takes over from it
        // (C-flat to D-flat in a pop ballad); higher ones are accompaniment
        // over a bass that rings on (on the POP909 solo renders, chord
        // accuracy by duration rises from 0.90 to 0.92).
        let struck = lowest_struck.filter(|&(p, _)| p < 60 && lowest.is_none_or(|(h, _)| p <= h + 5));
        if struck.is_some() {
            bass_since = b0;
        }
        let lowest = struck.or(lowest);
        if let Some((p, w)) = lowest {
            // Only a low note is a bass; a melody alone has none.
            if p < 60 {
                bass[(p % 12) as usize] += w.max(0.2);
            }
        }
    }
    out
}

/// The scale degrees (root pitch classes) and qualities of a key's diatonic
/// chords, relative to its tonic.
fn diatonic(minor: bool) -> &'static [(u8, Quality)] {
    // The diatonic sevenths too: a pop ballad's i7 or IVmaj7 voiced without
    // its third is still the key's own chord, not a dominant seventh.
    if minor {
        &[(0, Quality::Minor), (2, Quality::Diminished), (3, Quality::Major), (5, Quality::Minor), (7, Quality::Major), (8, Quality::Major), (10, Quality::Major), (7, Quality::Dominant7), (0, Quality::Minor7), (3, Quality::Major7), (5, Quality::Minor7), (8, Quality::Major7)]
    } else {
        &[(0, Quality::Major), (2, Quality::Minor), (4, Quality::Minor), (5, Quality::Major), (7, Quality::Major), (9, Quality::Minor), (11, Quality::Diminished), (7, Quality::Dominant7), (0, Quality::Major7), (2, Quality::Minor7), (4, Quality::Minor7), (5, Quality::Major7), (9, Quality::Minor7)]
    }
}

fn key_tonic(fifths: i8, minor: bool) -> u8 {
    let major = (fifths as i32 * 7).rem_euclid(12) as u8;
    if minor { (major + 9) % 12 } else { major }
}

/// How well `chord` explains a beat's profile (higher is better).
fn emission(chroma: &[f64; 12], bass: &[f64; 12], root: u8, q: Quality, prior: f64) -> f64 {
    let total: f64 = chroma.iter().sum();
    let bass_total: f64 = bass.iter().sum();
    let mut member = [false; 12];
    let mut fit = 0.0;
    for &i in q.intervals() {
        let pc = ((root + i) % 12) as usize;
        member[pc] = true;
        fit += chroma[pc] / total * q.weight(i);
    }
    for pc in 0..12 {
        if !member[pc] {
            fit -= 0.6 * chroma[pc] / total;
        }
    }
    if bass_total > 0.0 {
        let on_root = bass[root as usize] / bass_total;
        let on_tone: f64 = (0..12).filter(|&pc| member[pc] && pc != root as usize).map(|pc| bass[pc] / bass_total).sum();
        fit += 0.45 * on_root + 0.08 * on_tone - 0.2 * (1.0 - on_root - on_tone);
    }
    fit - q.complexity() + prior
}

/// Recognizes the chords of `notes` (on a grid of `measure_len` divisions per
/// measure) in the key given by `fifths` and `minor`. Spans cover the music
/// from its first note to its last, without gaps except silences (no chord).
pub fn recognize(notes: &[GridNote], measure_len: i64, fifths: i8, minor: bool) -> Vec<ChordSpan> {
    let end = notes.iter().map(|n| n.start + n.dur).max().unwrap_or(0);
    let n_beats = ((end + BEAT - 1) / BEAT).max(0) as usize;
    if n_beats == 0 {
        return Vec::new();
    }
    let profiles = beat_profiles(notes, n_beats);
    let tonic = key_tonic(fifths, minor);
    let scale = diatonic(minor);

    // States: every root × quality, and "no chord" (silence) last.
    let states: Vec<(u8, Quality)> = (0..12u8).flat_map(|r| QUALITIES.iter().map(move |&q| (r, q))).collect();
    let nc = states.len();
    let n_states = nc + 1;
    let beats_per_measure = (measure_len / BEAT).max(1);
    let change_cost = |beat: usize| {
        let in_measure = beat as i64 % beats_per_measure;
        if in_measure == 0 {
            0.12
        } else if beats_per_measure % 2 == 0 && in_measure == beats_per_measure / 2 {
            0.30
        } else {
            0.65
        }
    };
    let quiet = profiles.iter().map(|p| p.2).fold(0.0, f64::max) * 0.05;

    let emit = |b: usize| -> Vec<f64> {
        let (chroma, bass, total) = &profiles[b];
        let mut e = vec![0.0; n_states];
        if *total <= quiet {
            e[nc] = 0.2;
            return e;
        }
        for (s, &(root, q)) in states.iter().enumerate() {
            // Diatonic chords are likelier, the primary ones (I, IV, V) most.
            let degree = (root + 12 - tonic) % 12;
            let prior = match scale.iter().find(|&&(d, dq)| d == degree && dq == q) {
                Some(_) if matches!(degree, 0 | 5 | 7) => 0.09,
                Some(_) => 0.05,
                None => 0.0,
            };
            e[s] = emission(chroma, bass, root, q, prior);
        }
        e[nc] = -1.0;
        e
    };

    let mut score = emit(0);
    let mut back: Vec<Vec<usize>> = Vec::with_capacity(n_beats);
    back.push((0..n_states).collect());
    for b in 1..n_beats {
        let e = emit(b);
        let (best_prev, best_val) = score.iter().enumerate().fold((0, f64::MIN), |acc, (i, &v)| if v > acc.1 { (i, v) } else { acc });
        let cost = change_cost(b);
        let mut next = vec![0.0; n_states];
        let mut from = vec![0usize; n_states];
        for s in 0..n_states {
            let stay = score[s];
            let switch = best_val - cost;
            if stay >= switch {
                next[s] = stay + e[s];
                from[s] = s;
            } else {
                next[s] = switch + e[s];
                from[s] = best_prev;
            }
        }
        score = next;
        back.push(from);
    }
    let mut s = score.iter().enumerate().fold((0, f64::MIN), |acc, (i, &v)| if v > acc.1 { (i, v) } else { acc }).0;
    let mut path = vec![0usize; n_beats];
    for b in (0..n_beats).rev() {
        path[b] = s;
        s = back[b][s];
    }

    // Merge beats into spans, and name the bass of each span.
    let mut spans: Vec<ChordSpan> = Vec::new();
    let mut b = 0;
    while b < n_beats {
        let s = path[b];
        let mut e = b + 1;
        while e < n_beats && path[e] == s {
            e += 1;
        }
        if s != nc {
            let (root, quality) = states[s];
            let mut bass = [0.0; 12];
            for p in &profiles[b..e] {
                for pc in 0..12 {
                    bass[pc] += p.1[pc];
                }
            }
            let total: f64 = bass.iter().sum();
            let (top, w) = bass.iter().enumerate().fold((0, 0.0), |acc, (i, &v)| if v > acc.1 { (i, v) } else { acc });
            let mut chord = Chord { root, quality, bass: None };
            let top = top as u8;
            if total > 0.0 && w / total >= 0.6 && top != root && chord.pitch_classes().contains(&top) {
                chord.bass = Some(top);
            }
            spans.push(ChordSpan { start: b as i64 * BEAT, end: e as i64 * BEAT, chord });
        }
        b = e;
    }
    spans
}

// ----------------------------------------------------------------- naming

/// A chord symbol's parts, spelled in the key: root letter and alteration,
/// suffix, and the bass of a slash chord.
#[derive(Debug, Clone, Serialize)]
pub struct Symbol {
    pub root_step: u8,
    pub root_alter: i8,
    pub suffix: &'static str,
    pub bass: Option<(u8, i8)>,
    pub kind: &'static str,
}

/// Letters above a chord's root for each interval: thirds are 2 letters
/// up, fifths 4, sevenths 6 (a diminished fifth is a fifth, not a fourth).
const INTERVAL_STEPS: [u8; 12] = [0, 1, 1, 2, 2, 3, 4, 4, 5, 5, 6, 6];

/// Spells `midi` as a tone of `chord` named by `sym` (the B-flat of a
/// B-flat chord, not an A-sharp). `None` when it is not a chord tone.
pub fn spell_tone(midi: u8, chord: &Chord, sym: &Symbol) -> Option<(u8, i8, i8)> {
    let pc = midi % 12;
    let interval = (pc + 12 - chord.root) % 12;
    if !chord.quality.intervals().contains(&interval) {
        return None;
    }
    let (step, alter) = letter_for(sym.root_step, INTERVAL_STEPS[interval as usize], pc)?;
    let octave = ((midi as i32 - alter as i32 - LETTER_PC[step as usize]).div_euclid(12) - 1) as i8;
    Some((step, alter, octave))
}

/// Natural pitch classes of the letters C D E F G A B.
const LETTER_PC: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];

/// The letter `steps` above `letter` with the alteration that makes it pitch
/// class `pc`, or `None` past a single sharp or flat.
fn letter_for(letter: u8, steps: u8, pc: u8) -> Option<(u8, i8)> {
    let step = (letter + steps) % 7;
    let alter = (pc as i32 - LETTER_PC[step as usize] + 6).rem_euclid(12) - 6;
    (alter.abs() <= 1).then_some((step, alter as i8))
}

impl Symbol {
    pub fn new(chord: &Chord, fifths: i8, minor: bool) -> Symbol {
        // The root, spelled by its scale degree: chromatic chords are named as
        // harmony names them (bII, bIII, #IV, bVI, bVII: Bb in C, not A#).
        let tonic = key_tonic(fifths, minor);
        let (tonic_step, _, _) = spell(60 + tonic, fifths, minor);
        const DEGREE_STEPS: [u8; 12] = [0, 1, 1, 2, 2, 3, 3, 4, 5, 5, 6, 6];
        let degree = (chord.root + 12 - tonic) % 12;
        let (root_step, root_alter) = letter_for(tonic_step, DEGREE_STEPS[degree as usize], chord.root).unwrap_or_else(|| {
            let (step, alter, _) = spell(60 + chord.root, fifths, minor);
            (step, alter)
        });
        // A slash chord's bass is one of its tones: name it by its interval
        // above the root (the third of G is B, never Cb).
        let bass = chord.bass.map(|pc| {
            let interval = (pc + 12 - chord.root) % 12;
            letter_for(root_step, INTERVAL_STEPS[interval as usize], pc).unwrap_or_else(|| {
                let (step, alter, _) = spell(60 + pc, fifths, minor);
                (step, alter)
            })
        });
        Symbol { root_step, root_alter, suffix: chord.quality.suffix(), bass, kind: chord.quality.musicxml_kind() }
    }
    /// Plain text, with # and b: "F#m7", "Bb/D".
    pub fn text(&self) -> String {
        let letter = |step: u8, alter: i8| {
            let mut s = String::from(["C", "D", "E", "F", "G", "A", "B"][step as usize]);
            s += match alter {
                1 => "#",
                -1 => "b",
                _ => "",
            };
            s
        };
        let mut s = letter(self.root_step, self.root_alter) + self.suffix;
        if let Some((step, alter)) = self.bass {
            s += "/";
            s += &letter(step, alter);
        }
        s
    }
}

/// A pitch class from a note name as people type it: "C", "F#", "Bb", "E♭".
/// Returns the pitch class and the rest of the text.
pub fn parse_note_name(text: &str) -> Option<(u8, &str)> {
    let mut chars = text.char_indices();
    let (_, letter) = chars.next()?;
    let natural = match letter.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let mut pc = natural as i32;
    let mut rest = &text[letter.len_utf8()..];
    for (sym, by) in [("#", 1), ("♯", 1), ("b", -1), ("♭", -1)] {
        if let Some(r) = rest.strip_prefix(sym) {
            pc += by;
            rest = r;
            break;
        }
    }
    Some((pc.rem_euclid(12) as u8, rest))
}

/// A chord from its symbol as people type it: "Am7", "F#", "Bbmaj7",
/// "Gsus4", "C/E", "Bdim", "Cmin", "C-7", "CM7".
pub fn parse_chord(text: &str) -> Option<Chord> {
    let text = text.trim();
    let (body, bass) = match text.split_once('/') {
        Some((b, bass)) => (b, Some(parse_note_name(bass.trim()).filter(|(_, r)| r.is_empty())?.0)),
        None => (text, None),
    };
    let (root, suffix) = parse_note_name(body.trim())?;
    let quality = match suffix.trim() {
        "" | "maj" | "M" | "major" => Quality::Major,
        "m" | "min" | "-" | "minor" => Quality::Minor,
        "7" | "dom7" => Quality::Dominant7,
        "maj7" | "M7" | "Δ" | "Δ7" | "ma7" => Quality::Major7,
        "m7" | "min7" | "-7" => Quality::Minor7,
        "dim" | "°" | "o" | "dim7" | "°7" | "o7" => Quality::Diminished,
        "sus4" | "sus" => Quality::Sus4,
        _ => return None,
    };
    let bass = bass.filter(|&b| b != root);
    Some(Chord { root, quality, bass })
}

// ------------------------------------------------------------ arrangement

/// The right hand's chord, voice-led from the previous one: the inversion
/// of the chord, in close position between F3 and A5, that moves least.
fn voice(chord: &Chord, previous: &[u8]) -> Vec<u8> {
    let pcs = chord.pitch_classes();
    let mut best: Option<(i32, Vec<u8>)> = None;
    for low in 53u8..=67 {
        if !pcs.contains(&(low % 12)) {
            continue;
        }
        // Stack the chord's tones upward from `low`, each once.
        let mut v = vec![low];
        let mut p = low;
        while v.len() < pcs.len() {
            p += 1;
            if pcs.contains(&(p % 12)) && !v.iter().any(|&x| x % 12 == p % 12) {
                v.push(p);
            }
        }
        if *v.last().unwrap() > 81 {
            continue;
        }
        let cost = if previous.is_empty() {
            // Start around middle C.
            (v[0] as i32 - 60).abs()
        } else {
            let centre = |x: &[u8]| x.iter().map(|&p| p as i32).sum::<i32>() * 12 / x.len() as i32;
            let shared = v.iter().filter(|p| previous.contains(p)).count() as i32;
            (centre(&v) - centre(previous)).abs() - shared * 6
        };
        if best.as_ref().is_none_or(|b| cost < b.0) {
            best = Some((cost, v));
        }
    }
    best.map(|b| b.1).unwrap_or_else(|| pcs.iter().map(|&pc| 60 + pc).collect())
}

/// The left hand's bass note: the chord's bass in E2..E3, nearest the last.
fn bass_note(pc: u8, previous: Option<u8>) -> u8 {
    let target = previous.unwrap_or(45) as i32;
    (40u8..=52).filter(|p| p % 12 == pc).min_by_key(|&p| (p as i32 - target).abs()).unwrap_or(48)
}

/// The chord tone nearest `target` (a MIDI pitch).
fn nearest_tone(chord: &Chord, target: i32) -> u8 {
    let pcs = chord.pitch_classes();
    (target - 6..=target + 6).filter(|p| pcs.contains(&((p.rem_euclid(12)) as u8))).min_by_key(|p| (p - target).abs()).unwrap_or(target) as u8
}

/// Writes a two-hand accompaniment for `spans`: `[right hand, left hand]`.
pub fn arrange(spans: &[ChordSpan], style: Style, measure_len: i64, velocity: u8) -> [Vec<GridNote>; 2] {
    let mut rh: Vec<GridNote> = Vec::new();
    let mut lh: Vec<GridNote> = Vec::new();
    let rh_vel = velocity.saturating_sub(12).max(40);
    let lh_vel = velocity.max(50);
    let beats = (measure_len / BEAT).max(1);
    let mut voicing: Vec<u8> = Vec::new();
    let mut bass: Option<u8> = None;
    let push_chord = |out: &mut Vec<GridNote>, pitches: &[u8], start: i64, dur: i64, vel: u8| {
        for &pitch in pitches {
            out.push(GridNote { start, dur, pitch, velocity: vel });
        }
    };

    for span in spans {
        let chord = span.chord;
        voicing = voice(&chord, &voicing);
        let b = bass_note(chord.bass_pc(), bass);
        bass = Some(b);
        // Points where the chord is struck again: the span's start and each
        // barline in it.
        let mut starts = vec![span.start];
        let mut m = (span.start / measure_len + 1) * measure_len;
        while m < span.end {
            starts.push(m);
            m += measure_len;
        }
        for (k, &s) in starts.iter().enumerate() {
            let e = starts.get(k + 1).copied().unwrap_or(span.end);
            match style {
                Style::Block => {
                    push_chord(&mut rh, &voicing, s, e - s, rh_vel);
                    push_chord(&mut lh, &[b, b + 12], s, e - s, lh_vel);
                }
                Style::Pop => {
                    // Right hand: the chord on every beat.
                    let mut t = s;
                    while t < e {
                        let d = BEAT.min(e - t);
                        push_chord(&mut rh, &voicing, t, d, rh_vel);
                        t += d;
                    }
                    // Left hand: bass on the downbeat (and the fifth on the
                    // half measure in even meters); in 3/4, one beat only.
                    let fifth = nearest_tone(&chord, b as i32 + 7);
                    let fifth = if fifth as i32 - b as i32 > 9 { fifth - 12 } else { fifth };
                    let mut t = s;
                    while t < e {
                        let in_measure = (t.rem_euclid(measure_len)) / BEAT;
                        let half = beats / 2;
                        let (pitch, len) = if beats == 3 {
                            (if t == s { Some(b) } else { None }, BEAT)
                        } else if beats % 2 == 0 && in_measure == half && t != s {
                            (Some(fifth), half * BEAT)
                        } else if t == s || in_measure == 0 {
                            (Some(b), if beats % 2 == 0 { half * BEAT } else { BEAT })
                        } else {
                            (None, BEAT)
                        };
                        let len = len.min(e - t).max(1);
                        if let Some(p) = pitch {
                            lh.push(GridNote { start: t, dur: len, pitch: p, velocity: lh_vel });
                        }
                        t += len;
                    }
                }
                // The cover's hands come from `cover`.
                Style::Cover => {}
                Style::Ballad => {
                    push_chord(&mut rh, &voicing, s, e - s, rh_vel);
                    // Left hand: bass, fifth, octave, tenth, octave, fifth, ...
                    let up = [
                        b,
                        nearest_tone(&chord, b as i32 + 7),
                        nearest_tone(&chord, b as i32 + 12),
                        nearest_tone(&chord, b as i32 + 16),
                    ];
                    let pattern = [up[0], up[1], up[2], up[3], up[2], up[1]];
                    let eighth = BEAT / 2;
                    let mut t = s;
                    let mut i = 0;
                    while t < e {
                        let d = eighth.min(e - t);
                        lh.push(GridNote { start: t, dur: d, pitch: pattern[i % pattern.len()], velocity: lh_vel });
                        t += d;
                        i += 1;
                    }
                }
            }
        }
    }
    rh.sort_by_key(|n| (n.start, n.pitch));
    lh.sort_by_key(|n| (n.start, n.pitch));
    [rh, lh]
}

/// Spans with the breaks between them (up to four measures, where nothing
/// was heard: a drum fill, a riser) bridged by holding the chord before.
pub fn bridge_gaps(spans: &[ChordSpan], measure_len: i64) -> Vec<ChordSpan> {
    let mut out: Vec<ChordSpan> = spans.to_vec();
    for k in 0..out.len().saturating_sub(1) {
        let next = out[k + 1].start;
        if next > out[k].end && next - out[k].end <= 4 * measure_len {
            out[k].end = next;
        }
    }
    out
}

/// The song's left-hand groove: the eighth-note offsets within a measure
/// where its low notes (below G3) usually start, from the quantized
/// transcription. An offset counts when at least half of the measures with
/// a bass start there; at most one and a half per beat are kept (the most
/// common), and the downbeat always. None when the bass is too sparse.
pub fn groove(notes: &[GridNote], measure_len: i64) -> Option<Vec<i64>> {
    let eighth = BEAT / 2;
    let slots = (measure_len / eighth).max(1) as usize;
    let mut per_measure: std::collections::BTreeMap<i64, Vec<bool>> = std::collections::BTreeMap::new();
    for n in notes.iter().filter(|n| n.pitch < 55) {
        let m = n.start.div_euclid(measure_len);
        let slot = ((n.start - m * measure_len) as f64 / eighth as f64).round() as usize;
        if slot < slots {
            per_measure.entry(m).or_insert_with(|| vec![false; slots])[slot] = true;
        }
    }
    let measures: Vec<&Vec<bool>> = per_measure.values().filter(|v| v.iter().filter(|&&x| x).count() >= 2).collect();
    if measures.len() < 4 {
        return None;
    }
    let share: Vec<f64> = (0..slots).map(|k| measures.iter().filter(|v| v[k]).count() as f64 / measures.len() as f64).collect();
    let mut chosen: Vec<usize> = (1..slots).filter(|&k| share[k] >= 0.5).collect();
    chosen.sort_by(|&a, &b| share[b].total_cmp(&share[a]));
    chosen.truncate((measure_len / BEAT * 3 / 2) as usize - 1);
    chosen.push(0);
    chosen.sort_unstable();
    (chosen.len() >= 2).then(|| chosen.into_iter().map(|k| k as i64 * eighth).collect())
}

/// What a piano cover is made from.
pub struct CoverParts<'a> {
    pub spans: &'a [ChordSpan],
    /// The melody, quantized.
    pub melody: &'a [GridNote],
    /// The song's notes (quantized) the right hand's figures in the
    /// melody's rests are taken from.
    pub figures: &'a [GridNote],
    pub groove: Option<&'a [i64]>,
    pub measure_len: i64,
    pub velocity: u8,
    pub fast: bool,
    pub fifths: i8,
    pub minor: bool,
    /// Each measure's texture, from the recording's loudness: 0 soft,
    /// 1 medium, 2 loud (measures past the end are medium).
    pub levels: &'a [u8],
}

/// A piano cover: `[right hand, left hand]`.
///
/// The right hand is the melody, moved by octaves to sit around A4 and made
/// monophonic, harmonized from the chords: two chord tones under notes on a
/// downbeat, half measure or chord change, one under other notes that start
/// on a beat and last one. Where the melody rests for two beats or more,
/// the song's own figures fill in, or else the chord and an arpeggio. The left
/// hand plays the song's `groove` (bass, octave, fifth, ...), or without
/// one a broken chord in eighths: bass, fifth, octave, tenth, or bass,
/// fifth, octave, fifth when `fast`; the bass with an open fifth on each
/// downbeat and chord change.
///
/// That is the medium texture. Where the recording is soft the right hand
/// adds a chord tone only on strong beats and the left holds the bass and
/// fifth; where it is loud the right hand puts up to three chord tones under
/// the melody's strong notes, in octaves where it sits below C5, and the
/// left plays the bass in octaves with chords on the other beats. Soft measures are played
/// quieter and loud ones louder.
pub fn cover(parts: &CoverParts) -> [Vec<GridNote>; 2] {
    let CoverParts { spans, melody, figures, groove, measure_len, velocity, fast, fifths, minor, levels } = *parts;
    let level_at = |t: i64| levels.get(t.div_euclid(measure_len).max(0) as usize).copied().unwrap_or(1);
    let louder = |v: u8, t: i64| match level_at(t) {
        0 => v.saturating_sub(12).max(30),
        2 => v.saturating_add(10).min(120),
        _ => v,
    };
    let lh_vel = velocity.saturating_sub(15).max(40);
    let fill_vel = velocity.saturating_sub(20).max(35);

    // Right hand: one line. Of notes on the same onset keep the loudest,
    // then the higher; cut each note at the next onset.
    let mut line: Vec<GridNote> = melody.to_vec();
    line.sort_by_key(|n| (n.start, std::cmp::Reverse(n.velocity), std::cmp::Reverse(n.pitch)));
    line.dedup_by_key(|n| n.start);
    for k in 0..line.len().saturating_sub(1) {
        let next = line[k + 1].start;
        line[k].dur = line[k].dur.min(next - line[k].start);
    }
    line.retain(|n| n.dur > 0);
    if !line.is_empty() {
        let mut p: Vec<u8> = line.iter().map(|n| n.pitch).collect();
        p.sort_unstable();
        let median = p[p.len() / 2] as i32;
        let shift = ((69 - median) as f64 / 12.0).round() as i32 * 12;
        for n in &mut line {
            n.pitch = (n.pitch as i32 + shift).clamp(48, 96) as u8;
        }
    }
    let span_at = |t: i64| spans.iter().find(|s| s.start <= t && t < s.end);
    let half = (measure_len / BEAT / 2).max(1) * BEAT;
    let even = measure_len / BEAT % 2 == 0;
    let mut rh: Vec<GridNote> = Vec::new();
    for n in &line {
        rh.push(*n);
        let Some(span) = span_at(n.start) else { continue };
        let pos = n.start.rem_euclid(measure_len);
        let strong = pos == 0 || (even && pos == half) || n.start == span.start;
        let on_beat = pos % BEAT == 0;
        // Loud: the melody in octaves (below C5), chord tones between.
        if level_at(n.start) == 2 && on_beat && n.dur >= BEAT / 2 && n.pitch < 72 {
            let top = n.pitch + 12;
            rh.push(GridNote { start: n.start, dur: n.dur, pitch: top, velocity: n.velocity });
            let pcs = span.chord.pitch_classes();
            let wanted = if strong { 2 } else { 1 };
            let mut used = vec![n.pitch % 12];
            for q in (n.pitch + 3..=top - 3).rev() {
                if used.len() > wanted {
                    break;
                }
                if pcs.contains(&(q % 12)) && !used.contains(&(q % 12)) {
                    used.push(q % 12);
                    rh.push(GridNote { start: n.start, dur: n.dur, pitch: q, velocity: fill_vel });
                }
            }
            continue;
        }
        let count = match level_at(n.start) {
            0 => usize::from(strong && n.dur >= BEAT / 2),
            2 if strong && n.dur >= BEAT / 2 => 3,
            2 if on_beat && n.dur >= BEAT / 2 => 2,
            _ if strong && n.dur >= BEAT / 2 => 2,
            _ if on_beat && n.dur >= BEAT => 1,
            _ => 0,
        };
        // The highest chord tones a third to a tenth below (an octave for a
        // full chord), on distinct pitch classes other than the melody's.
        let pcs = span.chord.pitch_classes();
        let mut used = vec![n.pitch % 12];
        let reach = if count >= 3 { 12 } else { 15 };
        for q in (n.pitch as i32 - reach..=n.pitch as i32 - 3).rev() {
            if used.len() > count || q < 55 {
                break;
            }
            let pc = q.rem_euclid(12) as u8;
            if pcs.contains(&pc) && !used.contains(&pc) {
                used.push(pc);
                rh.push(GridNote { start: n.start, dur: n.dur, pitch: q as u8, velocity: fill_vel });
            }
        }
    }
    // Where the melody rests two beats or more, the song's own figures fill
    // in: its top line between C4 and C6, chord tones on the beats and notes
    // of the key between them, an eighth at the shortest. Where it has too
    // few (under one per two beats), the chord and an arpeggio through it.
    let tonic = key_tonic(fifths, minor);
    let in_key: Vec<u8> = (if minor { [0u8, 2, 3, 5, 7, 8, 10, 11] } else { [0u8, 2, 4, 5, 7, 9, 11, 11] }).iter().map(|d| (tonic + d) % 12).collect();
    let mut voicing: Vec<u8> = Vec::new();
    let mut cursor = 0i64;
    let end = spans.last().map_or(0, |s| s.end);
    let mut rests: Vec<(i64, i64)> = Vec::new();
    for n in &line {
        if n.start - cursor >= 2 * BEAT {
            rests.push((cursor, n.start));
        }
        cursor = cursor.max(n.start + n.dur);
    }
    if end - cursor >= 2 * BEAT {
        rests.push((cursor, end));
    }
    let eighth = BEAT / 2;
    for (r0, r1) in rests {
        // From the first beat in the rest, a measure (or chord) at a time.
        let mut t = (r0 + BEAT - 1).div_euclid(BEAT) * BEAT;
        while t < r1 {
            let Some(span) = span_at(t) else {
                t = spans.iter().map(|s| s.start).filter(|&x| x > t).min().unwrap_or(r1);
                continue;
            };
            let next_bar = (t.div_euclid(measure_len) + 1) * measure_len;
            let stop = span.end.min(next_bar).min(r1);
            let pcs = span.chord.pitch_classes();
            // The figure: one note per eighth, the highest.
            let mut figure: Vec<GridNote> = Vec::new();
            for n in figures.iter().filter(|n| (60..=84).contains(&n.pitch)) {
                let a = (n.start as f64 / eighth as f64).round() as i64 * eighth;
                if a < t || a >= stop {
                    continue;
                }
                let pc = n.pitch % 12;
                let fits = if a % BEAT == 0 { pcs.contains(&pc) } else { in_key.contains(&pc) };
                if !fits {
                    continue;
                }
                match figure.iter_mut().find(|f| f.start == a) {
                    Some(f) if f.pitch >= n.pitch => {}
                    Some(f) => f.pitch = n.pitch,
                    None => figure.push(GridNote { start: a, dur: n.dur.max(eighth), pitch: n.pitch, velocity: fill_vel + 8 }),
                }
            }
            figure.sort_by_key(|f| f.start);
            for k in 0..figure.len() {
                let next = figure.get(k + 1).map_or(stop, |f| f.start);
                figure[k].dur = figure[k].dur.min(next - figure[k].start).min(stop - figure[k].start);
            }
            if figure.len() as i64 * 2 * BEAT >= stop - t && !figure.is_empty() {
                for f in &figure {
                    rh.push(*f);
                    // A chord tone under the figure's notes on the beat.
                    if f.start % BEAT == 0 {
                        if let Some(q) = (f.pitch as i32 - 9..=f.pitch as i32 - 3).rev().find(|&q| q >= 55 && pcs.contains(&(q.rem_euclid(12) as u8)) && q.rem_euclid(12) as u8 != f.pitch % 12) {
                            rh.push(GridNote { start: f.start, dur: f.dur, pitch: q as u8, velocity: fill_vel });
                        }
                    }
                }
            } else {
                // The chord for a beat, then an arpeggio through it in eighths:
                // up from its second note to the octave of its first, and back.
                voicing = voice(&span.chord, &voicing);
                let v: Vec<u8> = voicing.iter().copied().filter(|&p| p >= 55).collect();
                if !v.is_empty() {
                    let d = BEAT.min(stop - t);
                    for &p in &v {
                        rh.push(GridNote { start: t, dur: d, pitch: p, velocity: fill_vel });
                    }
                    let mut up: Vec<u8> = v[1..].to_vec();
                    up.push(v[0] + 12);
                    let mut cycle = up.clone();
                    cycle.extend(up.iter().rev().skip(1).take(up.len().saturating_sub(2)));
                    let mut b = t + d;
                    let mut i = 0;
                    while b < stop {
                        let d = eighth.min(stop - b);
                        rh.push(GridNote { start: b, dur: d, pitch: cycle[i % cycle.len()], velocity: fill_vel });
                        b += d;
                        i += 1;
                    }
                }
            }
            t = stop;
        }
    }

    // Left hand, a chord (or the part of it in one measure, where the
    // texture changes within it) at a time.
    let mut lh: Vec<GridNote> = Vec::new();
    let mut bass: Option<u8> = None;
    let mut pieces: Vec<ChordSpan> = Vec::new();
    for span in spans {
        let mut start = span.start;
        while start < span.end {
            let mut end = span.end;
            let mut m = (start.div_euclid(measure_len) + 1) * measure_len;
            while m < span.end {
                if level_at(m) != level_at(start) {
                    end = m;
                    break;
                }
                m += measure_len;
            }
            pieces.push(ChordSpan { start, end, chord: span.chord });
            start = end;
        }
    }
    for span in &pieces {
        let chord = span.chord;
        let level = level_at(span.start);
        let b = bass_note(chord.bass_pc(), bass);
        bass = Some(b);
        let fifth = nearest_tone(&chord, b as i32 + 7);
        let fifth = if fifth > b + 9 { fifth - 12 } else { fifth };
        let octave = nearest_tone(&chord, b as i32 + 12);
        let tenth = nearest_tone(&chord, b as i32 + 16);
        if level == 0 {
            // Soft: the bass and its fifth, held, struck again each measure.
            let mut t = span.start;
            while t < span.end {
                let stop = span.end.min((t.div_euclid(measure_len) + 1) * measure_len);
                for p in [b, fifth] {
                    if p >= b {
                        lh.push(GridNote { start: t, dur: stop - t, pitch: p, velocity: lh_vel });
                    }
                }
                t = stop;
            }
            continue;
        }
        if level == 2 {
            // Loud: the bass in octaves where a measure or the chord starts,
            // a close chord above it on the other beats (or groove onsets).
            // A close chord of up to three tones from the first chord tone
            // above the bass, within C3..D4 (the bass staff).
            let pcs = chord.pitch_classes();
            let low = (b + 3..=b + 15).find(|&p| pcs.contains(&(p % 12)) && p >= 48).unwrap_or(b + 12);
            let mut triad = vec![low];
            let mut p = low;
            while triad.len() < 3 && p < 62 {
                p += 1;
                if pcs.contains(&(p % 12)) && !triad.iter().any(|&x| x % 12 == p % 12) {
                    triad.push(p);
                }
            }
            let mut onsets: Vec<i64> = Vec::new();
            let mut m = span.start.div_euclid(measure_len) * measure_len;
            while m < span.end {
                onsets.extend((0..measure_len / BEAT).map(|k| m + k * BEAT));
                m += measure_len;
            }
            onsets.retain(|&t| t > span.start && t < span.end);
            onsets.insert(0, span.start);
            for k in 0..onsets.len() {
                let t = onsets[k];
                let stop = onsets.get(k + 1).copied().unwrap_or(span.end).min(t + BEAT);
                let v = lh_vel;
                if t == span.start || t.rem_euclid(measure_len) == 0 {
                    for p in [b.saturating_sub(12), b] {
                        lh.push(GridNote { start: t, dur: stop - t, pitch: p, velocity: v });
                    }
                } else {
                    for &p in &triad {
                        lh.push(GridNote { start: t, dur: stop - t, pitch: p, velocity: v.saturating_sub(8) });
                    }
                }
            }
            continue;
        }
        // Onsets in this span: the span's start, then the pattern's.
        let mut onsets: Vec<(i64, u8)> = Vec::new();
        match groove {
            Some(g) => {
                let bounce = [octave, fifth, octave, b];
                let mut m = span.start.div_euclid(measure_len) * measure_len;
                while m < span.end {
                    let mut i = 0;
                    for &o in g {
                        let t = m + o;
                        if t > span.start && t < span.end {
                            onsets.push((t, if o == 0 { b } else { bounce[i % bounce.len()] }));
                            i += usize::from(o != 0);
                        }
                    }
                    m += measure_len;
                }
            }
            None => {
                let pattern: Vec<u8> = if fast { vec![b, fifth, octave, fifth] } else { vec![b, fifth, octave, tenth, octave, fifth] };
                let step = BEAT / 2;
                let mut t = span.start;
                let mut i = 0usize;
                while t < span.end {
                    if t != span.start && t.rem_euclid(measure_len) == 0 {
                        i = 0;
                    }
                    if t != span.start {
                        onsets.push((t, pattern[i % pattern.len()]));
                    }
                    t += step;
                    i += 1;
                }
            }
        }
        onsets.insert(0, (span.start, b));
        for k in 0..onsets.len() {
            let (t, p) = onsets[k];
            let stop = onsets.get(k + 1).map_or(span.end, |o| o.0).min(t + half.max(BEAT));
            lh.push(GridNote { start: t, dur: stop - t, pitch: p, velocity: lh_vel });
            // An open fifth on the downbeat and at a chord change.
            if p == b && (t.rem_euclid(measure_len) == 0 || t == span.start) && fifth > b {
                lh.push(GridNote { start: t, dur: stop - t, pitch: fifth, velocity: lh_vel });
            }
        }
    }
    for n in rh.iter_mut().chain(lh.iter_mut()) {
        n.velocity = louder(n.velocity, n.start);
    }
    rh.sort_by_key(|n| (n.start, n.pitch));
    lh.sort_by_key(|n| (n.start, n.pitch));
    [rh, lh]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(start: i64, dur: i64, pitch: u8) -> GridNote {
        GridNote { start, dur, pitch, velocity: 80 }
    }

    #[test]
    fn recognizes_a_cadence() {
        // C | F | G7 | C in 4/4, a melody on top of block chords.
        let mut notes = Vec::new();
        let chords: [&[u8]; 4] = [&[48, 52, 55], &[41, 57, 60], &[43, 53, 59], &[48, 52, 55]];
        let melody = [[64, 62, 64, 67], [69, 67, 65, 69], [67, 65, 62, 71], [72, 67, 64, 60]];
        for (m, chord) in chords.iter().enumerate() {
            let s = m as i64 * 16;
            for &p in *chord {
                notes.push(note(s, 16, p));
            }
            for (k, &p) in melody[m].iter().enumerate() {
                notes.push(note(s + k as i64 * 4, 4, p));
            }
        }
        let spans = recognize(&notes, 16, 0, false);
        let names: Vec<String> = spans.iter().map(|s| Symbol::new(&s.chord, 0, false).text()).collect();
        assert_eq!(names, ["C", "F", "G7", "C"], "{spans:?}");
        assert_eq!(spans[1].start, 16);
    }

    #[test]
    fn slash_chord_and_spelling() {
        // Bb major over D in F major.
        let notes = vec![note(0, 16, 50), note(0, 16, 58), note(0, 16, 62), note(0, 16, 65)];
        let spans = recognize(&notes, 16, -1, false);
        assert_eq!(spans.len(), 1);
        assert_eq!(Symbol::new(&spans[0].chord, -1, false).text(), "Bb/D");
    }

    #[test]
    fn chromatic_chords_are_spelled_by_degree() {
        let name = |root, quality, bass, fifths, minor| Symbol::new(&Chord { root, quality, bass }, fifths, minor).text();
        assert_eq!(name(10, Quality::Major7, None, 0, false), "Bbmaj7"); // bVII in C
        assert_eq!(name(6, Quality::Diminished, None, 0, false), "F#dim"); // #IV in C
        assert_eq!(name(7, Quality::Dominant7, Some(11), -3, false), "G7/B"); // V7/vi in Eb
        assert_eq!(name(8, Quality::Dominant7, None, 4, true), "G#7"); // V7 in C# minor
        assert_eq!(name(2, Quality::Major, Some(6), -3, true), "D/F#"); // V/V in C minor
        let bb = Chord { root: 10, quality: Quality::Major7, bass: None };
        let sym = Symbol::new(&bb, 0, false);
        assert_eq!(spell_tone(70, &bb, &sym), Some((6, -1, 4))); // Bb4, not A#4
        assert_eq!(spell_tone(69, &bb, &sym), Some((5, 0, 4))); // A4, the seventh
        assert_eq!(spell_tone(60, &bb, &sym), None);
    }

    #[test]
    fn voice_leading_keeps_common_tones() {
        let c = Chord { root: 0, quality: Quality::Major, bass: None };
        let f = Chord { root: 5, quality: Quality::Major, bass: None };
        let v1 = voice(&c, &[]);
        let v2 = voice(&f, &v1);
        assert!(v2.iter().any(|p| v1.contains(p)), "{v1:?} -> {v2:?}");
        assert!(v2.iter().all(|&p| (53..=81).contains(&p)));
    }

    #[test]
    fn groove_is_the_common_bass_rhythm() {
        // A bass on beats 1, 2-and and 3 in most of 8 measures, with noise.
        let ml = 4 * BEAT;
        let mut notes = Vec::new();
        for m in 0..8 {
            for o in [0, BEAT * 3 / 2, 2 * BEAT] {
                if !(m == 3 && o == 2 * BEAT) {
                    notes.push(note(m * ml + o, BEAT / 2, 40));
                }
            }
            if m % 3 == 0 {
                notes.push(note(m * ml + 3 * BEAT + BEAT / 2, BEAT / 2, 43));
            }
            notes.push(note(m * ml, ml, 64)); // a high note is no bass
        }
        assert_eq!(groove(&notes, ml), Some(vec![0, BEAT * 3 / 2, 2 * BEAT]));
        assert_eq!(groove(&notes[..3], ml), None);
    }

    #[test]
    fn cover_keeps_the_melody_on_top() {
        let ml = 4 * BEAT;
        let c = Chord { root: 0, quality: Quality::Major, bass: None };
        let g = Chord { root: 7, quality: Quality::Major, bass: None };
        let spans = [ChordSpan { start: 0, end: ml, chord: c }, ChordSpan { start: ml, end: 3 * ml, chord: g }];
        // A sung line an octave low (moved up), with a rest in measure 3.
        let melody = [note(0, BEAT, 52), note(BEAT, BEAT, 55), note(2 * BEAT, 2 * BEAT, 60), note(ml, 2 * BEAT, 59), note(ml + 2 * BEAT, 2 * BEAT, 62)];
        let parts = CoverParts { spans: &spans, melody: &melody, figures: &[], groove: None, measure_len: ml, velocity: 80, fast: false, fifths: 0, minor: false, levels: &[] };
        let [rh, lh] = cover(&parts);
        // The melody moves up an octave, so its median is near A4.
        let top = |t: i64| rh.iter().filter(|n| n.start == t).map(|n| n.pitch).max();
        assert_eq!(top(0), Some(64));
        assert_eq!(top(ml), Some(71));
        // Two chord tones under the downbeat, one under beat 2's quarter.
        assert_eq!(rh.iter().filter(|n| n.start == 0).count(), 3);
        assert_eq!(rh.iter().filter(|n| n.start == BEAT).count(), 2);
        // The rest in measure 3 (no figures to take) is the G chord, then its arpeggio.
        let fill: Vec<u8> = rh.iter().filter(|n| n.start == 2 * ml).map(|n| n.pitch % 12).collect();
        assert!(fill.len() >= 3 && fill.iter().all(|p| [7, 11, 2].contains(p)));
        // The left hand: bass and open fifth on each downbeat, at most up to E4.
        assert!(lh.iter().any(|n| n.start == 0 && n.pitch % 12 == 0) && lh.iter().any(|n| n.start == 0 && n.pitch % 12 == 7));
        assert!(lh.iter().all(|n| n.pitch <= 64));
    }

    #[test]
    fn cover_follows_the_dynamics() {
        let ml = 4 * BEAT;
        let c = Chord { root: 0, quality: Quality::Major, bass: None };
        let spans = [ChordSpan { start: 0, end: 2 * ml, chord: c }];
        let melody = [note(0, BEAT, 64), note(BEAT, BEAT, 67), note(ml, BEAT, 64), note(ml + BEAT, BEAT, 67)];
        let parts = CoverParts { spans: &spans, melody: &melody, figures: &[], groove: None, measure_len: ml, velocity: 80, fast: false, fifths: 0, minor: false, levels: &[0, 2] };
        let [rh, lh] = cover(&parts);
        // Soft: the bass and fifth held through the measure, one chord tone
        // under the downbeat and none under beat 2, played quieter.
        let soft: Vec<&GridNote> = lh.iter().filter(|n| n.start < ml).collect();
        assert_eq!(soft.len(), 2, "{soft:?}");
        assert!(soft.iter().all(|n| n.start == 0 && n.dur == ml));
        assert_eq!(rh.iter().filter(|n| n.start == 0).count(), 2);
        assert_eq!(rh.iter().filter(|n| n.start == BEAT).count(), 1);
        // Loud: the bass in octaves on the downbeat, chords on beats 2-4 in
        // the bass staff, the melody in octaves, played louder.
        let down: Vec<u8> = lh.iter().filter(|n| n.start == ml).map(|n| n.pitch).collect();
        assert_eq!(down.len(), 2);
        assert_eq!(down[1] - down[0], 12);
        for k in 1..4 {
            let chord: Vec<&GridNote> = lh.iter().filter(|n| n.start == ml + k * BEAT).collect();
            assert_eq!(chord.len(), 3);
            assert!(chord.iter().all(|n| (48..=62).contains(&n.pitch) && [0, 4, 7].contains(&(n.pitch % 12))));
        }
        assert!(rh.iter().any(|n| n.start == ml && n.pitch == 76));
        let vel = |t: i64| rh.iter().find(|n| n.start == t).unwrap().velocity;
        assert!(vel(0) < vel(ml));
    }
}
