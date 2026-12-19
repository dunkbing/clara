//! Score editing: the notes of a score as the editor changes them (a
//! [`Draft`]), the commands that change them, the selection and undo.
//!
//! A draft is what the sheet shows, on the grid: notes in sixteenths
//! ([`DIVISIONS`] to the quarter) on two staves, one voice per staff (notes
//! that start together are a chord and share a length), the chord symbols,
//! key, meter and tempo. [`Draft::score`] lays it out as measures again.
//! Edits work as notation editors' do: a note put down where others sound
//! replaces them; lengthening a chord takes the place of what followed it.

use serde::{Deserialize, Serialize};

use crate::chords::{self, Chord, ChordSpan, Style};
use crate::score::{self, key_alters, spell, spell_with, Score, DIVISIONS};

/// Ticks in a quarter note.
const Q: i64 = DIVISIONS as i64;

/// Natural pitch classes of the letters C D E F G A B.
const LETTER_PC: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];

/// How many undo steps are kept.
const UNDO_DEPTH: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Note {
    /// Stable while the note is edited: selections and the sheet's noteheads
    /// name notes by it.
    pub id: u32,
    /// 0 the right hand (upper staff), 1 the left.
    pub staff: u8,
    /// Ticks from the start of the first measure.
    pub start: i64,
    pub dur: i64,
    pub pitch: u8,
    pub velocity: u8,
    /// A spelling chosen in the editor (-1 flat, 0 natural, 1 sharp); none:
    /// spelled by the key and the chord.
    pub alter: Option<i8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub notes: Vec<Note>,
    /// Chord symbols over spans of ticks.
    pub chords: Vec<ChordSpan>,
    pub tempo_bpm: f32,
    pub beats_per_measure: u8,
    pub key_fifths: i8,
    pub minor: bool,
    /// The measures the score has at least (empty ones at the end stay).
    pub measures: usize,
    /// The arrangement the notes were written as.
    pub style: Option<Style>,
    /// The loudness an accompaniment is written at, to write it again for
    /// an edited chord.
    pub velocity: u8,
    next_id: u32,
}

impl Draft {
    pub fn new(tempo_bpm: f32, beats_per_measure: u8, key_fifths: i8, minor: bool, style: Option<Style>) -> Draft {
        Draft {
            notes: Vec::new(),
            chords: Vec::new(),
            tempo_bpm,
            beats_per_measure,
            key_fifths,
            minor,
            measures: 1,
            style,
            velocity: 70,
            next_id: 1,
        }
    }

    pub fn measure_len(&self) -> i64 {
        self.beats_per_measure as i64 * Q
    }

    /// The measures the sheet shows: enough for every note, and at least
    /// `measures`.
    pub fn measure_count(&self) -> usize {
        let end = self.notes.iter().map(|n| n.start + n.dur).max().unwrap_or(0);
        let ml = self.measure_len();
        (((end + ml - 1) / ml) as usize).max(self.measures).max(1)
    }

    pub fn add_note(&mut self, staff: u8, start: i64, dur: i64, pitch: u8, velocity: u8) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.notes.push(Note { id, staff, start, dur, pitch, velocity, alter: None });
        id
    }

    pub fn note(&self, id: u32) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    /// The chords of a staff in order: (start, length, notes low to high).
    pub fn chords_of(&self, staff: u8) -> Vec<(i64, i64, Vec<&Note>)> {
        let mut out: Vec<(i64, i64, Vec<&Note>)> = Vec::new();
        for n in self.notes.iter().filter(|n| n.staff == staff) {
            match out.last_mut() {
                Some(last) if last.0 == n.start => {
                    last.1 = last.1.max(n.dur);
                    last.2.push(n);
                }
                _ => out.push((n.start, n.dur, vec![n])),
            }
        }
        out
    }

    /// Keep the draft notatable: notes in order, one of each pitch per
    /// chord, a chord's notes one length, ending by the next chord.
    pub fn tidy(&mut self) {
        for n in self.notes.iter_mut() {
            n.pitch = n.pitch.clamp(21, 108);
            n.start = n.start.max(0);
            n.velocity = n.velocity.clamp(1, 127);
        }
        self.notes.retain(|n| n.dur > 0);
        self.notes.sort_by_key(|n| (n.staff, n.start, n.pitch, n.id));
        self.notes.dedup_by(|b, a| a.staff == b.staff && a.start == b.start && a.pitch == b.pitch);
        let mut i = 0;
        while i < self.notes.len() {
            let mut j = i;
            let mut dur = 0;
            while j < self.notes.len() && self.notes[j].staff == self.notes[i].staff && self.notes[j].start == self.notes[i].start {
                dur = dur.max(self.notes[j].dur);
                j += 1;
            }
            if j < self.notes.len() && self.notes[j].staff == self.notes[i].staff {
                dur = dur.min(self.notes[j].start - self.notes[i].start);
            }
            for n in &mut self.notes[i..j] {
                n.dur = dur;
            }
            i = j;
        }
        self.chords.retain(|c| c.end > c.start && c.end > 0);
        for c in self.chords.iter_mut() {
            c.start = c.start.max(0);
        }
        self.chords.sort_by_key(|c| c.start);
    }

    /// The draft laid out as a score.
    pub fn score(&self) -> Score {
        score::layout(self)
    }

    /// Put a chord of `pitches` down at `start` for `dur` on `staff`,
    /// replacing what sounds there: notes ringing into it end where it
    /// starts, notes starting in it go. Returns the new notes' ids.
    fn put(&mut self, staff: u8, start: i64, dur: i64, pitches: &[(u8, u8)]) -> Vec<u32> {
        self.clear_range(staff, start, start + dur, &[]);
        pitches.iter().map(|&(p, v)| self.add_note(staff, start, dur, p, v)).collect()
    }

    /// Clear `from..to` of a staff, except the notes `keep`.
    fn clear_range(&mut self, staff: u8, from: i64, to: i64, keep: &[u32]) {
        self.notes.retain(|n| n.staff != staff || keep.contains(&n.id) || n.start < from || n.start >= to);
        for n in self.notes.iter_mut() {
            if n.staff == staff && !keep.contains(&n.id) && n.start < from && n.start + n.dur > from {
                n.dur = from - n.start;
            }
        }
    }

    /// A pitch on a diatonic step (C4 = 28), with the key's sharps or flats.
    pub fn pitch_of_step(&self, diatonic: i32) -> u8 {
        let step = diatonic.rem_euclid(7) as usize;
        let octave = diatonic.div_euclid(7);
        let alters = key_alters(self.key_fifths);
        ((octave + 1) * 12 + LETTER_PC[step] + alters[step] as i32).clamp(21, 108) as u8
    }

    /// The pitch named by `letter` (with the key's accidental) nearest
    /// `near`; with `above`, the nearest one above it.
    fn pitch_of_letter(&self, letter: char, near: u8, above: bool) -> Option<u8> {
        let step = "CDEFGAB".find(letter.to_ascii_uppercase())?;
        let mut best: Option<u8> = None;
        for octave in 0..9 {
            let p = self.pitch_of_step(octave * 7 + step as i32);
            if above && p <= near {
                continue;
            }
            let better = match best {
                None => true,
                Some(b) => (p as i32 - near as i32).abs() < (b as i32 - near as i32).abs(),
            };
            if better {
                best = Some(p);
            }
        }
        best
    }

    /// The key's scale, as pitch classes.
    fn scale(&self) -> [bool; 12] {
        let alters = key_alters(self.key_fifths);
        let mut pcs = [false; 12];
        for step in 0..7 {
            pcs[(LETTER_PC[step] + alters[step] as i32).rem_euclid(12) as usize] = true;
        }
        if self.minor {
            // The raised seventh is as much the key's as the flat one.
            let tonic = tonic_pc(self.key_fifths, true) as usize;
            pcs[(tonic + 11) % 12] = true;
        }
        pcs
    }

    /// How a note is spelled: (step, alter, octave).
    pub fn spelling(&self, n: &Note) -> (u8, i8, i8) {
        n.alter.and_then(|a| spell_with(n.pitch, a)).unwrap_or_else(|| {
            let chord = self.chords.iter().find(|c| c.start <= n.start && n.start < c.end);
            chord
                .and_then(|c| chords::spell_tone(n.pitch, &c.chord, &chords::Symbol::new(&c.chord, self.key_fifths, self.minor)))
                .unwrap_or_else(|| spell(n.pitch, self.key_fifths, self.minor))
        })
    }

    pub fn note_name(&self, n: &Note) -> String {
        let (step, alter, octave) = self.spelling(n);
        format!("{}{}{}", ["C", "D", "E", "F", "G", "A", "B"][step as usize], ["♭", "", "♯"][(alter + 1) as usize], octave)
    }

    /// Transpose notes (by id; all with `None`) by semitones.
    fn transpose_notes(&mut self, ids: Option<&[u32]>, by: i32) {
        for n in self.notes.iter_mut() {
            if ids.is_none_or(|ids| ids.contains(&n.id)) {
                n.pitch = (n.pitch as i32 + by).clamp(21, 108) as u8;
                n.alter = None;
            }
        }
    }

    fn transpose_chords(&mut self, by: i32) {
        let shift = |pc: u8| (pc as i32 + by).rem_euclid(12) as u8;
        for c in self.chords.iter_mut() {
            c.chord.root = shift(c.chord.root);
            c.chord.bass = c.chord.bass.map(shift);
        }
    }

    /// Write the accompaniment again over `from..to` from its chords (block,
    /// pop and ballad accompaniments are their chords).
    fn rearrange(&mut self, from: i64, to: i64) {
        let Some(style) = self.style.filter(|s| matches!(s, Style::Block | Style::Pop | Style::Ballad)) else {
            return;
        };
        let spans: Vec<ChordSpan> = self.chords.iter().filter(|c| c.start < to && c.end > from).copied().collect();
        for staff in 0..2 {
            self.clear_range(staff, from, to, &[]);
        }
        let hands = chords::arrange(&spans, style, self.measure_len(), self.velocity);
        for (staff, notes) in hands.iter().enumerate() {
            for n in notes.iter().filter(|n| n.start >= from && n.start < to) {
                self.add_note(staff as u8, n.start, n.dur.min(to - n.start), n.pitch, n.velocity);
            }
        }
    }

    /// Set the chord symbol starting at `tick` (`None` removes it).
    fn set_chord(&mut self, tick: i64, chord: Option<Chord>) -> Result<(i64, i64), String> {
        let end_of_score = self.measure_count() as i64 * self.measure_len();
        let at = self.chords.iter().position(|c| c.start <= tick && tick < c.end);
        let range = match (at, chord) {
            (Some(i), None) => {
                if self.chords[i].start != tick {
                    return Err("No chord symbol starts there.".into());
                }
                let removed = self.chords.remove(i);
                // The chord before carries on over the gap it leaves.
                if i > 0 && self.chords[i - 1].end == removed.start {
                    self.chords[i - 1].end = removed.end;
                }
                (removed.start, removed.end)
            }
            (None, None) => return Err("No chord symbol starts there.".into()),
            (Some(i), Some(chord)) if self.chords[i].start == tick => {
                self.chords[i].chord = chord;
                (self.chords[i].start, self.chords[i].end)
            }
            (Some(i), Some(chord)) => {
                let end = self.chords[i].end;
                self.chords[i].end = tick;
                self.chords.insert(i + 1, ChordSpan { start: tick, end, chord });
                (tick, end)
            }
            (None, Some(chord)) => {
                let end = self.chords.iter().map(|c| c.start).filter(|&s| s > tick).min().unwrap_or(end_of_score.max(tick + self.measure_len()));
                self.chords.push(ChordSpan { start: tick, end, chord });
                self.chords.sort_by_key(|c| c.start);
                (tick, end)
            }
        };
        Ok(range)
    }

    /// Shift every note and chord symbol from `at` on by `by` ticks (a
    /// measure inserted or taken out).
    fn shift_from(&mut self, at: i64, by: i64) {
        for n in self.notes.iter_mut() {
            if n.start >= at {
                n.start += by;
            } else if n.start + n.dur > at {
                n.dur = at - n.start;
            }
        }
        for c in self.chords.iter_mut() {
            if c.start >= at {
                c.start += by;
                c.end += by;
            } else if c.end > at {
                c.end = (c.end + by).max(at);
            }
        }
    }
}

/// The pitch class of a key's tonic.
fn tonic_pc(fifths: i8, minor: bool) -> u8 {
    let major = (fifths as i32 * 7).rem_euclid(12) as u8;
    if minor {
        (major + 9) % 12
    } else {
        major
    }
}

/// The key signature with the fewest accidentals for a tonic.
fn key_for_tonic(pc: u8, minor: bool) -> i8 {
    const MAJOR: [i8; 12] = [0, -5, 2, -3, 4, -1, 6, 1, -4, 3, -2, 5];
    const MINOR: [i8; 12] = [-3, 4, -1, -6, 1, -4, 3, -2, 5, 0, -5, 2];
    if minor {
        MINOR[pc as usize % 12]
    } else {
        MAJOR[pc as usize % 12]
    }
}

/// A key from its name as people type it: "D", "D major", "Bbm",
/// "F# minor", "c minor". Returns (fifths, minor).
pub fn parse_key(text: &str) -> Option<(i8, bool)> {
    let text = text.trim();
    let (pc, rest) = chords::parse_note_name(text)?;
    let rest = rest.trim().to_lowercase();
    let minor = match rest.as_str() {
        "" | "major" | "maj" | "dur" => text.chars().next()?.is_lowercase() && !rest.contains("maj"),
        "m" | "min" | "minor" | "moll" => true,
        _ => return None,
    };
    // The spelling chooses the signature: C# major has seven sharps, Db five flats.
    let letter = text.chars().next()?.to_ascii_uppercase();
    let base: i32 = if minor {
        match letter {
            'A' => 0,
            'B' => 2,
            'C' => -3,
            'D' => -1,
            'E' => 1,
            'F' => -4,
            'G' => -2,
            _ => return None,
        }
    } else {
        match letter {
            'C' => 0,
            'D' => 2,
            'E' => 4,
            'F' => -1,
            'G' => 1,
            'A' => 3,
            'B' => 5,
            _ => return None,
        }
    };
    let natural = chords::parse_note_name(&letter.to_string())?.0;
    let accidental = ((pc as i32 - natural as i32 + 6).rem_euclid(12)) - 6;
    let fifths = base + accidental * 7;
    (-7..=7).contains(&fifths).then_some((fifths as i8, minor))
}

/// What `Command::Navigate` moves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Nav {
    Next,
    Prev,
    NextMeasure,
    PrevMeasure,
    /// The note above in the chord.
    Up,
    Down,
}

/// What the editor can be asked to do. Selection commands change no notes
/// and are not undone.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Command {
    /// Select notes by id (`extend`: add them, or take them out when all
    /// are selected already).
    Select { ids: Vec<u32>, #[serde(default)] extend: bool },
    SelectAll,
    /// Select a measure (0-based) of a staff, or of both.
    SelectMeasure { measure: usize, #[serde(default)] staff: Option<u8> },
    Navigate { to: Nav },
    /// Put the input caret on a staff at a tick, clearing the selection.
    Caret { staff: u8, tick: i64 },
    ClearSelection,
    /// The length new notes get (and the selection, if any).
    Duration { ticks: i64 },
    Dot,
    /// Transpose the selection by semitones.
    Pitch { by: i32 },
    /// Move the selection by steps of the key's scale.
    Step { by: i32 },
    /// Spell the selection the other way (C♯ / D♭).
    Respell,
    /// Move the selection in time by ticks.
    Shift { by: i64 },
    /// Move the selection to a staff (the other one when `None`).
    Staff { #[serde(default)] to: Option<u8> },
    Velocity { by: i32 },
    Delete,
    /// Put a note down at a place on the sheet (a staff, a tick and a
    /// diatonic step); into the chord there if one starts there.
    Add { staff: u8, tick: i64, diatonic: i32 },
    /// Put the note named by a letter down at the caret, near the last
    /// note; with `chord`, add it above the selected chord.
    Letter { letter: char, #[serde(default)] chord: bool },
    /// A rest at the caret: the caret moves on by the input length.
    Rest,
    Copy,
    Cut,
    Paste,
    /// Set the chord symbol at a tick ("" removes it).
    ChordSymbol { tick: i64, text: String },
    /// Change the key signature, by name ("Bb major") or fifths; with
    /// `transpose`, the notes move to the new key too.
    Key {
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        fifths: Option<i8>,
        #[serde(default)]
        minor: Option<bool>,
        #[serde(default)]
        transpose: bool,
    },
    /// Transpose the whole score (and its key) by semitones.
    Transpose { by: i32 },
    Meter { beats: u8 },
    Tempo { bpm: f32 },
    /// Insert an empty measure before measure `measure` (0-based).
    InsertMeasure { measure: usize },
    DeleteMeasure { measure: usize },
    /// Move everything by ticks against the barlines (a misplaced downbeat).
    Offset { by: i64 },
    Undo,
    Redo,
}

impl Command {
    /// What undo calls this change; `None` for commands that change no notes.
    fn label(&self) -> Option<&'static str> {
        Some(match self {
            Command::Select { .. }
            | Command::SelectAll
            | Command::SelectMeasure { .. }
            | Command::Navigate { .. }
            | Command::Caret { .. }
            | Command::ClearSelection
            | Command::Copy
            | Command::Undo
            | Command::Redo => return None,
            Command::Duration { .. } | Command::Dot => "Length",
            Command::Pitch { .. } | Command::Step { .. } => "Pitch",
            Command::Respell => "Spelling",
            Command::Shift { .. } => "Move",
            Command::Staff { .. } => "Change hand",
            Command::Velocity { .. } => "Loudness",
            Command::Delete => "Delete",
            Command::Add { .. } | Command::Letter { .. } => "Add note",
            Command::Rest => "Rest",
            Command::Cut => "Cut",
            Command::Paste => "Paste",
            Command::ChordSymbol { .. } => "Chord",
            Command::Key { .. } => "Key",
            Command::Transpose { .. } => "Transpose",
            Command::Meter { .. } => "Time signature",
            Command::Tempo { .. } => "Tempo",
            Command::InsertMeasure { .. } => "Insert measure",
            Command::DeleteMeasure { .. } => "Delete measure",
            Command::Offset { .. } => "Move barlines",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Caret {
    pub staff: u8,
    pub tick: i64,
}

#[derive(Debug, Clone)]
struct Snapshot {
    label: String,
    draft: Draft,
    selection: Vec<u32>,
    edited: bool,
}

/// A draft with its selection, input caret, clipboard and undo history.
#[derive(Debug, Clone)]
pub struct Editor {
    pub draft: Draft,
    /// Selected notes, by id.
    pub selection: Vec<u32>,
    /// Where typed notes go.
    pub caret: Option<Caret>,
    /// The length typed and added notes get.
    pub input: i64,
    /// Whether the draft was changed by hand since it was written.
    pub edited: bool,
    clipboard: Vec<Note>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

/// The editor's state for the UI.
#[derive(Debug, Clone, Serialize)]
pub struct State {
    pub selection: Vec<u32>,
    pub caret: Option<CaretInfo>,
    /// The input length in ticks (a quarter is 4).
    pub duration: i64,
    pub undo: Option<String>,
    pub redo: Option<String>,
    pub edited: bool,
    pub selected: Option<Selected>,
    /// The chord symbol where the selection or caret is.
    pub chord: Option<ChordInfo>,
    pub clipboard: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CaretInfo {
    pub staff: u8,
    pub tick: i64,
    /// 0-based.
    pub measure: usize,
    /// 1-based, in quarters.
    pub beat: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Selected {
    pub notes: usize,
    /// The pitches of a selection in one chord ("C4 E4 G4"), else a count.
    pub text: String,
    pub measure: usize,
    pub beat: f64,
    pub last_measure: usize,
    /// The first chord's length in ticks.
    pub duration: i64,
    pub staff: u8,
    pub velocity: u8,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChordInfo {
    pub tick: i64,
    /// Where the symbol starts (it may start before `tick`).
    pub start: i64,
    pub text: String,
}

impl Editor {
    pub fn new(draft: Draft) -> Editor {
        Editor {
            draft,
            selection: Vec::new(),
            caret: None,
            input: Q,
            edited: false,
            clipboard: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// Replace the whole draft (the score written again), as one step undo
    /// takes back.
    pub fn replace(&mut self, label: &str, draft: Draft) {
        self.push_undo(label);
        self.draft = draft;
        self.selection.clear();
        self.caret = None;
        self.edited = false;
    }

    fn push_undo(&mut self, label: &str) {
        self.undo.push(Snapshot { label: label.into(), draft: self.draft.clone(), selection: self.selection.clone(), edited: self.edited });
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Run a command. Returns whether the notes changed (the sheet must be
    /// engraved again).
    pub fn apply(&mut self, cmd: Command) -> Result<bool, String> {
        match cmd {
            Command::Undo => return Ok(self.step_history(true)),
            Command::Redo => return Ok(self.step_history(false)),
            _ => {}
        }
        let Some(label) = cmd.label() else {
            self.select(cmd)?;
            return Ok(false);
        };
        let before = self.draft.clone();
        let selection = self.selection.clone();
        let result = self.edit(cmd);
        self.draft.tidy();
        self.selection.retain(|id| self.draft.notes.iter().any(|n| n.id == *id));
        match result {
            Ok(()) if self.draft != before => {
                self.undo.push(Snapshot { label: label.into(), draft: before, selection, edited: self.edited });
                if self.undo.len() > UNDO_DEPTH {
                    self.undo.remove(0);
                }
                self.redo.clear();
                self.edited = true;
                Ok(true)
            }
            Ok(()) => Ok(false),
            Err(e) => {
                self.draft = before;
                self.selection = selection;
                Err(e)
            }
        }
    }

    fn step_history(&mut self, back: bool) -> bool {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some(snap) = from.pop() else { return false };
        to.push(Snapshot { label: snap.label.clone(), draft: std::mem::replace(&mut self.draft, snap.draft), selection: std::mem::replace(&mut self.selection, snap.selection), edited: self.edited });
        self.edited = snap.edited;
        self.caret = None;
        true
    }

    /// The selected notes' chords: (staff, start), in order.
    fn selected_groups(&self) -> Vec<(u8, i64)> {
        let mut groups: Vec<(u8, i64)> =
            self.draft.notes.iter().filter(|n| self.selection.contains(&n.id)).map(|n| (n.staff, n.start)).collect();
        groups.sort();
        groups.dedup();
        groups
    }

    fn select_group(&mut self, staff: u8, start: i64) {
        self.selection = self.draft.notes.iter().filter(|n| n.staff == staff && n.start == start).map(|n| n.id).collect();
        self.focus();
    }

    /// Put the caret where the selection starts and take its length for
    /// the next notes.
    fn focus(&mut self) {
        let first = self.draft.notes.iter().filter(|n| self.selection.contains(&n.id)).min_by_key(|n| (n.start, n.staff));
        if let Some(n) = first {
            self.caret = Some(Caret { staff: n.staff, tick: n.start });
            self.input = n.dur;
        }
    }

    fn select(&mut self, cmd: Command) -> Result<(), String> {
        match cmd {
            Command::Select { ids, extend } => {
                let ids: Vec<u32> = ids.into_iter().filter(|id| self.draft.note(*id).is_some()).collect();
                if extend {
                    if ids.iter().all(|id| self.selection.contains(id)) {
                        self.selection.retain(|id| !ids.contains(id));
                    } else {
                        for id in ids {
                            if !self.selection.contains(&id) {
                                self.selection.push(id);
                            }
                        }
                    }
                } else {
                    self.selection = ids;
                }
                self.focus();
            }
            Command::SelectAll => {
                self.selection = self.draft.notes.iter().map(|n| n.id).collect();
                self.focus();
            }
            Command::SelectMeasure { measure, staff } => {
                let ml = self.draft.measure_len();
                let (from, to) = (measure as i64 * ml, (measure as i64 + 1) * ml);
                self.selection = self
                    .draft
                    .notes
                    .iter()
                    .filter(|n| n.start >= from && n.start < to && staff.is_none_or(|s| s == n.staff))
                    .map(|n| n.id)
                    .collect();
                self.focus();
                if self.selection.is_empty() {
                    self.caret = Some(Caret { staff: staff.unwrap_or(0), tick: from });
                }
            }
            Command::Navigate { to } => self.navigate(to),
            Command::Caret { staff, tick } => {
                self.selection.clear();
                self.caret = Some(Caret { staff: staff.min(1), tick: tick.max(0) });
            }
            Command::ClearSelection => self.selection.clear(),
            Command::Copy => {
                self.clipboard = self.selected_notes();
                if self.clipboard.is_empty() {
                    return Err("Select notes to copy.".into());
                }
            }
            _ => unreachable!("an edit is not a selection command"),
        }
        Ok(())
    }

    fn selected_notes(&self) -> Vec<Note> {
        self.draft.notes.iter().filter(|n| self.selection.contains(&n.id)).copied().collect()
    }

    fn navigate(&mut self, to: Nav) {
        let groups = self.selected_groups();
        let anchor = match to {
            Nav::Prev | Nav::PrevMeasure => groups.first().copied(),
            _ => groups.last().copied(),
        }
        .or(self.caret.map(|c| (c.staff, c.tick)));
        let Some((staff, tick)) = anchor else {
            // Nothing selected and no caret: start at the first chord.
            if let Some((start, _, _)) = self.draft.chords_of(0).first() {
                let start = *start;
                self.select_group(0, start);
            }
            return;
        };
        let starts: Vec<i64> = self.draft.chords_of(staff).iter().map(|c| c.0).collect();
        let ml = self.draft.measure_len();
        let has_selection = !groups.is_empty();
        match to {
            Nav::Next | Nav::Prev => {
                let found = if to == Nav::Next {
                    starts.iter().copied().find(|&s| if has_selection { s > tick } else { s >= tick })
                } else {
                    starts.iter().copied().rev().find(|&s| s < tick)
                };
                match found {
                    Some(s) => self.select_group(staff, s),
                    None if !has_selection => {
                        let t = if to == Nav::Next { tick + self.input } else { (tick - self.input).max(0) };
                        self.caret = Some(Caret { staff, tick: t });
                    }
                    None => {}
                }
            }
            Nav::NextMeasure | Nav::PrevMeasure => {
                let m = tick.div_euclid(ml) + if to == Nav::NextMeasure { 1 } else { -1 };
                if m < 0 || m as usize >= self.draft.measure_count() {
                    return;
                }
                let (from, until) = (m * ml, (m + 1) * ml);
                match starts.iter().copied().find(|&s| s >= from && s < until) {
                    Some(s) => self.select_group(staff, s),
                    None => {
                        self.selection.clear();
                        self.caret = Some(Caret { staff, tick: from });
                    }
                }
            }
            Nav::Up | Nav::Down => {
                let Some(&(staff, start)) = groups.first() else { return };
                let chord: Vec<Note> =
                    self.draft.notes.iter().filter(|n| n.staff == staff && n.start == start).copied().collect();
                let whole = chord.iter().all(|n| self.selection.contains(&n.id));
                let pick = if whole || self.selection.len() != 1 {
                    if to == Nav::Up { chord.last() } else { chord.first() }
                } else {
                    let i = chord.iter().position(|n| n.id == self.selection[0]).unwrap_or(0);
                    if to == Nav::Up { chord.get(i + 1) } else { i.checked_sub(1).and_then(|i| chord.get(i)) }
                };
                if let Some(n) = pick {
                    self.selection = vec![n.id];
                }
            }
        }
    }

    fn need_selection(&self) -> Result<(), String> {
        if self.selection.is_empty() {
            Err("Select notes first.".into())
        } else {
            Ok(())
        }
    }

    /// The pitch typed letters are placed near: the top of the chord before
    /// the caret on its staff, or the staff's middle.
    fn reference_pitch(&self, staff: u8, tick: i64) -> u8 {
        self.draft
            .notes
            .iter()
            .filter(|n| n.staff == staff && n.start < tick)
            .max_by_key(|n| (n.start, n.pitch))
            .map(|n| n.pitch)
            .unwrap_or(if staff == 0 { 71 } else { 50 })
    }

    fn set_length(&mut self, groups: &[(u8, i64)], ticks: impl Fn(i64) -> Option<i64>) {
        let selected = self.selection.clone();
        for &(staff, start) in groups {
            let Some(old) = self.draft.notes.iter().find(|n| n.staff == staff && n.start == start).map(|n| n.dur) else {
                continue;
            };
            let Some(len) = ticks(old) else { continue };
            let ids: Vec<u32> =
                self.draft.notes.iter().filter(|n| n.staff == staff && n.start == start).map(|n| n.id).collect();
            // A selected chord further on keeps its place.
            let keep: Vec<u32> = ids.iter().chain(&selected).copied().collect();
            self.draft.clear_range(staff, start + 1, start + len, &keep);
            for n in self.draft.notes.iter_mut().filter(|n| ids.contains(&n.id)) {
                n.dur = len;
            }
        }
    }

    fn edit(&mut self, cmd: Command) -> Result<(), String> {
        let ml = self.draft.measure_len();
        match cmd {
            Command::Duration { ticks } => {
                let ticks = ticks.clamp(1, 4 * ml);
                self.input = ticks;
                let groups = self.selected_groups();
                self.set_length(&groups, |_| Some(ticks));
            }
            Command::Dot => {
                let dotted = |d: i64| matches!(d, 3 | 6 | 12 | 24);
                let toggle = move |d: i64| {
                    if dotted(d) {
                        Some(d * 2 / 3)
                    } else if d % 2 == 0 {
                        Some(d * 3 / 2)
                    } else {
                        None
                    }
                };
                let groups = self.selected_groups();
                if groups.is_empty() {
                    self.input = toggle(self.input).unwrap_or(self.input);
                } else {
                    self.set_length(&groups, toggle);
                    if let Some(n) = self.selected_notes().first() {
                        self.input = n.dur;
                    }
                }
            }
            Command::Pitch { by } => {
                self.need_selection()?;
                let ids = self.selection.clone();
                self.draft.transpose_notes(Some(&ids), by);
            }
            Command::Step { by } => {
                self.need_selection()?;
                let scale = self.draft.scale();
                let dir = by.signum();
                for _ in 0..by.unsigned_abs() {
                    for n in self.draft.notes.iter_mut().filter(|n| self.selection.contains(&n.id)) {
                        let mut p = n.pitch as i32 + dir;
                        while !scale[p.rem_euclid(12) as usize] {
                            p += dir;
                        }
                        n.pitch = p.clamp(21, 108) as u8;
                        n.alter = None;
                    }
                }
            }
            Command::Respell => {
                self.need_selection()?;
                let ids = self.selection.clone();
                for id in ids {
                    let Some(n) = self.draft.note(id).copied() else { continue };
                    let (_, alter, _) = self.draft.spelling(&n);
                    // The spellings of a pitch within a sharp or flat, in turn.
                    let options: Vec<i8> = [-1i8, 0, 1].into_iter().filter(|&a| spell_with(n.pitch, a).is_some()).collect();
                    let i = options.iter().position(|&a| a == alter).unwrap_or(0);
                    let next = options[(i + 1) % options.len()];
                    if let Some(m) = self.draft.notes.iter_mut().find(|m| m.id == id) {
                        m.alter = Some(next);
                    }
                }
            }
            Command::Shift { by } => {
                self.need_selection()?;
                let earliest = self.selected_notes().iter().map(|n| n.start).min().unwrap_or(0);
                let by = by.max(-earliest);
                for n in self.draft.notes.iter_mut().filter(|n| self.selection.contains(&n.id)) {
                    n.start += by;
                }
                self.focus();
            }
            Command::Staff { to } => {
                self.need_selection()?;
                for n in self.draft.notes.iter_mut().filter(|n| self.selection.contains(&n.id)) {
                    n.staff = to.unwrap_or(1 - n.staff).min(1);
                }
            }
            Command::Velocity { by } => {
                self.need_selection()?;
                for n in self.draft.notes.iter_mut().filter(|n| self.selection.contains(&n.id)) {
                    n.velocity = (n.velocity as i32 + by).clamp(1, 127) as u8;
                }
            }
            Command::Delete => {
                self.need_selection()?;
                let first = self.selected_notes().into_iter().min_by_key(|n| (n.start, n.staff));
                self.draft.notes.retain(|n| !self.selection.contains(&n.id));
                self.selection.clear();
                self.caret = first.map(|n| Caret { staff: n.staff, tick: n.start });
            }
            Command::Add { staff, tick, diatonic } => {
                let staff = staff.min(1);
                let tick = tick.max(0);
                let pitch = self.draft.pitch_of_step(diatonic);
                let chord: Vec<Note> =
                    self.draft.notes.iter().filter(|n| n.staff == staff && n.start == tick).copied().collect();
                let id = if let Some(same) = chord.iter().find(|n| n.pitch == pitch) {
                    same.id
                } else if let Some(first) = chord.first() {
                    self.draft.add_note(staff, tick, first.dur, pitch, first.velocity)
                } else {
                    let velocity = self.typical_velocity(staff);
                    self.draft.put(staff, tick, self.input, &[(pitch, velocity)])[0]
                };
                self.selection = vec![id];
                let dur = self.draft.note(id).map(|n| n.dur).unwrap_or(self.input);
                self.caret = Some(Caret { staff, tick: tick + dur });
            }
            Command::Letter { letter, chord } => {
                if chord {
                    let groups = self.selected_groups();
                    let &(staff, start) = groups.first().ok_or("Select a chord to add a note to.")?;
                    let top = self.draft.notes.iter().filter(|n| n.staff == staff && n.start == start).max_by_key(|n| n.pitch).copied();
                    let top = top.ok_or("Select a chord to add a note to.")?;
                    let pitch = self.draft.pitch_of_letter(letter, top.pitch, true).ok_or("Notes are named A to G.")?;
                    let id = self.draft.add_note(staff, start, top.dur, pitch, top.velocity);
                    self.selection = vec![id];
                } else {
                    let caret = self.caret.unwrap_or(Caret { staff: 0, tick: 0 });
                    let near = self.reference_pitch(caret.staff, caret.tick);
                    let pitch = self.draft.pitch_of_letter(letter, near, false).ok_or("Notes are named A to G.")?;
                    let velocity = self.typical_velocity(caret.staff);
                    let ids = self.draft.put(caret.staff, caret.tick, self.input, &[(pitch, velocity)]);
                    self.selection = ids;
                    self.caret = Some(Caret { staff: caret.staff, tick: caret.tick + self.input });
                }
            }
            Command::Rest => {
                let caret = self.caret.unwrap_or(Caret { staff: 0, tick: 0 });
                self.draft.clear_range(caret.staff, caret.tick, caret.tick + self.input, &[]);
                self.selection.clear();
                self.caret = Some(Caret { staff: caret.staff, tick: caret.tick + self.input });
            }
            Command::Cut => {
                self.need_selection()?;
                self.clipboard = self.selected_notes();
                self.draft.notes.retain(|n| !self.selection.contains(&n.id));
                let first = self.clipboard.iter().min_by_key(|n| (n.start, n.staff));
                self.caret = first.map(|n| Caret { staff: n.staff, tick: n.start });
                self.selection.clear();
            }
            Command::Paste => {
                if self.clipboard.is_empty() {
                    return Err("Copy notes first.".into());
                }
                let caret = self.caret.ok_or("Choose where to paste: select a note or click the staff.")?;
                let origin = self.clipboard.iter().map(|n| n.start).min().unwrap_or(0);
                let end = self.clipboard.iter().map(|n| n.start + n.dur).max().unwrap_or(origin);
                let one_staff = self.clipboard.iter().all(|n| n.staff == self.clipboard[0].staff);
                let staff_of = |n: &Note| if one_staff { caret.staff } else { n.staff };
                let clip = self.clipboard.clone();
                let mut staves: Vec<u8> = clip.iter().map(staff_of).collect();
                staves.sort();
                staves.dedup();
                for &s in &staves {
                    self.draft.clear_range(s, caret.tick, caret.tick + end - origin, &[]);
                }
                let mut ids = Vec::new();
                for n in &clip {
                    let id = self.draft.add_note(staff_of(n), caret.tick + n.start - origin, n.dur, n.pitch, n.velocity);
                    if let Some(m) = self.draft.notes.iter_mut().find(|m| m.id == id) {
                        m.alter = n.alter;
                    }
                    ids.push(id);
                }
                self.selection = ids;
                self.caret = Some(Caret { staff: caret.staff, tick: caret.tick + end - origin });
            }
            Command::ChordSymbol { tick, text } => {
                let chord = if text.trim().is_empty() {
                    None
                } else {
                    Some(chords::parse_chord(&text).ok_or_else(|| format!("“{}” is not a chord this editor knows (try C, Am, G7, Fmaj7, Dm7, Bdim, Gsus4 or C/E).", text.trim()))?)
                };
                let (from, to) = self.draft.set_chord(tick.max(0), chord)?;
                self.draft.rearrange(from, to);
                self.selection.clear();
            }
            Command::Key { text, fifths, minor, transpose } => {
                let (fifths, minor) = match text {
                    Some(t) => parse_key(&t).ok_or_else(|| format!("“{}” is not a key (try G major, F# minor or Bb).", t.trim()))?,
                    None => (fifths.unwrap_or(self.draft.key_fifths).clamp(-7, 7), minor.unwrap_or(self.draft.minor)),
                };
                if transpose {
                    let old = tonic_pc(self.draft.key_fifths, self.draft.minor) as i32;
                    let new = tonic_pc(fifths, minor) as i32;
                    let mut by = (new - old).rem_euclid(12);
                    if by > 6 {
                        by -= 12;
                    }
                    self.draft.transpose_notes(None, by);
                    self.draft.transpose_chords(by);
                }
                self.draft.key_fifths = fifths;
                self.draft.minor = minor;
            }
            Command::Transpose { by } => {
                let tonic = (tonic_pc(self.draft.key_fifths, self.draft.minor) as i32 + by).rem_euclid(12) as u8;
                self.draft.transpose_notes(None, by);
                self.draft.transpose_chords(by);
                self.draft.key_fifths = key_for_tonic(tonic, self.draft.minor);
            }
            Command::Meter { beats } => {
                if !(1..=12).contains(&beats) {
                    return Err("A measure has 1 to 12 beats.".into());
                }
                let total = self.draft.measures as i64 * ml;
                self.draft.beats_per_measure = beats;
                let new_ml = self.draft.measure_len();
                self.draft.measures = ((total + new_ml - 1) / new_ml).max(1) as usize;
            }
            Command::Tempo { bpm } => {
                if !(20.0..=400.0).contains(&bpm) {
                    return Err("The tempo is 20 to 400 beats a minute.".into());
                }
                self.draft.tempo_bpm = bpm;
            }
            Command::InsertMeasure { measure } => {
                let count = self.draft.measure_count();
                let at = measure.min(count) as i64 * ml;
                self.draft.shift_from(at, ml);
                self.draft.measures = count + 1;
            }
            Command::DeleteMeasure { measure } => {
                let count = self.draft.measure_count();
                if count <= 1 {
                    return Err("The score needs a measure.".into());
                }
                if measure >= count {
                    return Err("There is no such measure.".into());
                }
                let at = measure as i64 * ml;
                self.draft.notes.retain(|n| n.start < at || n.start >= at + ml);
                self.draft.chords.retain(|c| c.start < at || c.end > at + ml || c.start >= at + ml);
                for c in self.draft.chords.iter_mut().filter(|c| c.start >= at && c.start < at + ml) {
                    c.start = at + ml;
                }
                self.draft.shift_from(at + ml, -ml);
                self.draft.measures = count - 1;
            }
            Command::Offset { by } => {
                let earliest = self.draft.notes.iter().map(|n| n.start).min().unwrap_or(0);
                let by = by.max(-earliest);
                for n in self.draft.notes.iter_mut() {
                    n.start += by;
                }
                for c in self.draft.chords.iter_mut() {
                    c.start += by;
                    c.end += by;
                }
                // A measure left empty at the start goes.
                let first = self.draft.notes.iter().map(|n| n.start).min().unwrap_or(0);
                let drop = first.div_euclid(ml) * ml;
                if drop > 0 {
                    for n in self.draft.notes.iter_mut() {
                        n.start -= drop;
                    }
                    for c in self.draft.chords.iter_mut() {
                        c.start -= drop;
                        c.end -= drop;
                    }
                }
                self.draft.measures = 1;
                self.draft.measures = self.draft.measure_count();
            }
            _ => unreachable!("a selection command is not an edit"),
        }
        Ok(())
    }

    /// The loudness new notes on a staff get: the staff's median.
    fn typical_velocity(&self, staff: u8) -> u8 {
        let mut v: Vec<u8> = self.draft.notes.iter().filter(|n| n.staff == staff).map(|n| n.velocity).collect();
        if v.is_empty() {
            return 72;
        }
        v.sort_unstable();
        v[v.len() / 2]
    }

    pub fn state(&self) -> State {
        let ml = self.draft.measure_len();
        let place = |tick: i64| (tick.div_euclid(ml) as usize, (tick.rem_euclid(ml)) as f64 / Q as f64 + 1.0);
        let caret = self.caret.map(|c| {
            let (measure, beat) = place(c.tick);
            CaretInfo { staff: c.staff, tick: c.tick, measure, beat }
        });
        let notes = self.selected_notes();
        let selected = notes.first().map(|first| {
            let first = notes.iter().min_by_key(|n| (n.start, n.staff, n.pitch)).unwrap_or(first);
            let last = notes.iter().map(|n| n.start).max().unwrap_or(first.start);
            let one_chord = notes.iter().all(|n| n.start == first.start && n.staff == first.staff);
            let text = if one_chord {
                notes.iter().map(|n| self.draft.note_name(n)).collect::<Vec<_>>().join(" ")
            } else {
                format!("{} notes", notes.len())
            };
            let (measure, beat) = place(first.start);
            let mut v: Vec<u8> = notes.iter().map(|n| n.velocity).collect();
            v.sort_unstable();
            Selected {
                notes: notes.len(),
                text,
                measure,
                beat,
                last_measure: place(last).0,
                duration: first.dur,
                staff: first.staff,
                velocity: v[v.len() / 2],
            }
        });
        let tick = notes.iter().map(|n| n.start).min().or(self.caret.map(|c| c.tick));
        let chord = tick.map(|tick| {
            let c = self.draft.chords.iter().find(|c| c.start <= tick && tick < c.end);
            ChordInfo {
                tick,
                start: c.map(|c| c.start).unwrap_or(tick),
                text: c.map(|c| chords::Symbol::new(&c.chord, self.draft.key_fifths, self.draft.minor).text()).unwrap_or_default(),
            }
        });
        State {
            selection: self.selection.clone(),
            caret,
            duration: self.input,
            undo: self.undo.last().map(|s| s.label.clone()),
            redo: self.redo.last().map(|s| s.label.clone()),
            edited: self.edited,
            selected,
            chord,
            clipboard: self.clipboard.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C major, 4/4: a right-hand C D E F in quarters over a left-hand C
    /// whole note.
    fn simple() -> Editor {
        let mut d = Draft::new(100.0, 4, 0, false, None);
        for (i, p) in [60u8, 62, 64, 65].iter().enumerate() {
            d.add_note(0, i as i64 * Q, Q, *p, 80);
        }
        d.add_note(1, 0, 4 * Q, 48, 70);
        d.tidy();
        d.measures = d.measure_count();
        Editor::new(d)
    }

    fn pitches(e: &Editor, staff: u8) -> Vec<(i64, i64, u8)> {
        e.draft.notes.iter().filter(|n| n.staff == staff).map(|n| (n.start, n.dur, n.pitch)).collect()
    }

    fn id_at(e: &Editor, staff: u8, start: i64) -> u32 {
        e.draft.notes.iter().find(|n| n.staff == staff && n.start == start).unwrap().id
    }

    #[test]
    fn pitch_edits_undo_and_redo() {
        let mut e = simple();
        let d = id_at(&e, 0, Q);
        e.apply(Command::Select { ids: vec![d], extend: false }).unwrap();
        assert!(e.apply(Command::Pitch { by: 1 }).unwrap());
        assert_eq!(e.draft.note(d).unwrap().pitch, 63);
        e.apply(Command::Step { by: 1 }).unwrap(); // D# is not in C: up to E... from 63 the next scale tone is 64
        assert_eq!(e.draft.note(d).unwrap().pitch, 64);
        e.apply(Command::Pitch { by: 12 }).unwrap();
        assert_eq!(e.draft.note(d).unwrap().pitch, 76);
        assert_eq!(e.state().undo.as_deref(), Some("Pitch"));
        e.apply(Command::Undo).unwrap();
        e.apply(Command::Undo).unwrap();
        e.apply(Command::Undo).unwrap();
        assert_eq!(e.draft.note(d).unwrap().pitch, 62);
        assert!(!e.edited);
        e.apply(Command::Redo).unwrap();
        assert_eq!(e.draft.note(d).unwrap().pitch, 63);
        assert!(e.edited);
        // Selection commands are not undo steps.
        e.apply(Command::ClearSelection).unwrap();
        assert_eq!(e.state().undo.as_deref(), Some("Pitch"));
    }

    #[test]
    fn lengthening_replaces_what_follows() {
        let mut e = simple();
        let c = id_at(&e, 0, 0);
        e.apply(Command::Select { ids: vec![c], extend: false }).unwrap();
        e.apply(Command::Duration { ticks: 2 * Q }).unwrap();
        assert_eq!(pitches(&e, 0), vec![(0, 8, 60), (8, 4, 64), (12, 4, 65)]);
        e.apply(Command::Dot).unwrap();
        assert_eq!(pitches(&e, 0), vec![(0, 12, 60), (12, 4, 65)]);
        // Shortening leaves a rest.
        e.apply(Command::Duration { ticks: 2 }).unwrap();
        assert_eq!(pitches(&e, 0), vec![(0, 2, 60), (12, 4, 65)]);
        let score = e.draft.score();
        let rh = &score.measures[0].staves[0];
        assert_eq!(rh[0].base, 8);
        assert!(rh[1].notes.is_empty(), "a rest after the shortened note");
    }

    #[test]
    fn typed_letters_go_at_the_caret_near_the_last_note() {
        let mut e = simple();
        let f = id_at(&e, 0, 3 * Q);
        e.apply(Command::Select { ids: vec![f], extend: false }).unwrap();
        // The caret is on the F: typing G replaces it, then A follows.
        e.apply(Command::Letter { letter: 'g', chord: false }).unwrap();
        e.apply(Command::Letter { letter: 'A', chord: false }).unwrap();
        assert_eq!(pitches(&e, 0), vec![(0, 4, 60), (4, 4, 62), (8, 4, 64), (12, 4, 67), (16, 4, 69)]);
        assert_eq!(e.draft.measure_count(), 2);
        // Shift adds above the selected chord.
        e.apply(Command::Letter { letter: 'c', chord: true }).unwrap();
        assert_eq!(pitches(&e, 0).last(), Some(&(16, 4, 72)));
        // A rest moves on; B lands after it.
        e.apply(Command::Rest).unwrap();
        e.apply(Command::Letter { letter: 'b', chord: false }).unwrap();
        assert_eq!(pitches(&e, 0).last(), Some(&(24, 4, 71)));
    }

    #[test]
    fn letters_take_the_key() {
        let mut d = Draft::new(100.0, 4, -1, false, None); // F major: B is B-flat
        d.measures = 1;
        let mut e = Editor::new(d);
        e.apply(Command::Caret { staff: 0, tick: 0 }).unwrap();
        e.apply(Command::Letter { letter: 'b', chord: false }).unwrap();
        assert_eq!(pitches(&e, 0), vec![(0, 4, 70)]);
        assert_eq!(e.state().selected.unwrap().text, "B♭4");
        e.apply(Command::Respell).unwrap();
        assert_eq!(e.state().selected.unwrap().text, "A♯4");
    }

    #[test]
    fn clicks_add_notes_and_chords() {
        let mut e = simple();
        // E4 is diatonic 4 * 7 + 2 = 30; G4 = 32.
        e.apply(Command::Add { staff: 0, tick: 0, diatonic: 32 }).unwrap();
        assert_eq!(pitches(&e, 0)[..2], [(0, 4, 60), (0, 4, 67)]);
        // A place where nothing starts: the new note cuts the one ringing.
        e.apply(Command::Duration { ticks: 2 }).unwrap();
        e.apply(Command::Add { staff: 1, tick: 8, diatonic: 25 }).unwrap(); // A3... diatonic 25 = 3 * 7 + 4 = G3
        assert_eq!(pitches(&e, 1), vec![(0, 8, 48), (8, 2, 55)]);
    }

    #[test]
    fn moving_and_changing_hands() {
        let mut e = simple();
        let e4 = id_at(&e, 0, 2 * Q);
        e.apply(Command::Select { ids: vec![e4], extend: false }).unwrap();
        e.apply(Command::Shift { by: -2 }).unwrap();
        assert_eq!(pitches(&e, 0), vec![(0, 4, 60), (4, 2, 62), (6, 4, 64), (12, 4, 65)]);
        e.apply(Command::Staff { to: None }).unwrap();
        assert_eq!(pitches(&e, 1), vec![(0, 6, 48), (6, 4, 64)]);
        e.apply(Command::Delete).unwrap();
        assert_eq!(pitches(&e, 1), vec![(0, 6, 48)]);
        assert_eq!(e.caret, Some(Caret { staff: 1, tick: 6 }));
    }

    #[test]
    fn navigation_walks_chords_and_measures() {
        let mut e = simple();
        e.apply(Command::Navigate { to: Nav::Next }).unwrap();
        assert_eq!(e.selection, vec![id_at(&e, 0, 0)]);
        e.apply(Command::Navigate { to: Nav::Next }).unwrap();
        assert_eq!(e.selection, vec![id_at(&e, 0, Q)]);
        e.apply(Command::Navigate { to: Nav::Prev }).unwrap();
        assert_eq!(e.selection, vec![id_at(&e, 0, 0)]);
        e.apply(Command::InsertMeasure { measure: 0 }).unwrap();
        assert_eq!(pitches(&e, 1), vec![(16, 16, 48)]);
        assert_eq!(e.draft.measure_count(), 2);
        e.apply(Command::SelectMeasure { measure: 0, staff: None }).unwrap();
        assert!(e.selection.is_empty());
        e.apply(Command::Navigate { to: Nav::NextMeasure }).unwrap();
        assert_eq!(e.selection, vec![id_at(&e, 0, 16)]);
        e.apply(Command::DeleteMeasure { measure: 0 }).unwrap();
        assert_eq!(pitches(&e, 0)[0], (0, 4, 60));
        assert_eq!(e.draft.measure_count(), 1);
    }

    #[test]
    fn copy_and_paste_replace_at_the_caret() {
        let mut e = simple();
        let ids: Vec<u32> = e.draft.notes.iter().filter(|n| n.staff == 0 && n.start < 2 * Q).map(|n| n.id).collect();
        e.apply(Command::Select { ids, extend: false }).unwrap();
        e.apply(Command::Copy).unwrap();
        e.apply(Command::Caret { staff: 0, tick: 2 * Q }).unwrap();
        e.apply(Command::Paste).unwrap();
        assert_eq!(pitches(&e, 0), vec![(0, 4, 60), (4, 4, 62), (8, 4, 60), (12, 4, 62)]);
        assert_eq!(e.selection.len(), 2);
    }

    #[test]
    fn chord_symbols_split_and_rewrite_an_accompaniment() {
        let mut d = Draft::new(100.0, 4, 0, false, Some(Style::Block));
        d.chords = vec![ChordSpan { start: 0, end: 32, chord: chords::parse_chord("C").unwrap() }];
        let hands = chords::arrange(&d.chords, Style::Block, 16, 70);
        for (s, notes) in hands.iter().enumerate() {
            for n in notes {
                d.add_note(s as u8, n.start, n.dur, n.pitch, n.velocity);
            }
        }
        d.tidy();
        d.measures = 2;
        let mut e = Editor::new(d);
        e.apply(Command::ChordSymbol { tick: 16, text: "Am".into() }).unwrap();
        assert_eq!(e.draft.chords.len(), 2);
        assert_eq!(e.draft.chords[1].start, 16);
        let second: Vec<u8> = e.draft.notes.iter().filter(|n| n.start == 16).map(|n| n.pitch % 12).collect();
        assert!(!second.is_empty() && second.iter().all(|pc| [9, 0, 4].contains(pc)), "{second:?}");
        assert!(e.apply(Command::ChordSymbol { tick: 16, text: "H7".into() }).is_err());
        e.apply(Command::ChordSymbol { tick: 16, text: "".into() }).unwrap();
        assert_eq!(e.draft.chords.len(), 1);
        assert_eq!(e.draft.chords[0].end, 32);
        let score = e.draft.score();
        assert_eq!(score.chords.len(), 1);
        assert_eq!(score.chords[0].text, "C");
    }

    #[test]
    fn keys_transpose_and_meters() {
        assert_eq!(parse_key("D major"), Some((2, false)));
        assert_eq!(parse_key("Bbm"), Some((-5, true)));
        assert_eq!(parse_key("F# minor"), Some((3, true)));
        assert_eq!(parse_key("C#"), Some((7, false)));
        assert_eq!(parse_key("e"), Some((1, true)));
        assert_eq!(parse_key("H"), None);
        let mut e = simple();
        e.apply(Command::Key { text: Some("D".into()), fifths: None, minor: None, transpose: true }).unwrap();
        assert_eq!(e.draft.key_fifths, 2);
        assert_eq!(pitches(&e, 0)[0].2, 62);
        e.apply(Command::Transpose { by: 1 }).unwrap();
        assert_eq!(e.draft.key_fifths, -3); // E-flat, not D-sharp
        assert_eq!(pitches(&e, 0)[0].2, 63);
        e.apply(Command::Meter { beats: 2 }).unwrap();
        let score = e.draft.score();
        assert_eq!(score.measures.len(), 2);
        assert_eq!(score.beats_per_measure, 2);
        e.apply(Command::Offset { by: 4 }).unwrap();
        assert_eq!(pitches(&e, 0)[0].0, 4);
        e.apply(Command::Offset { by: 4 }).unwrap();
        // A whole measure of nothing at the start goes.
        assert_eq!(pitches(&e, 0)[0].0, 0);
    }

    #[test]
    fn the_sheet_names_its_notes() {
        let e = simple();
        let score = e.draft.score();
        let ids: Vec<u32> = score.measures[0].staves[0].iter().flat_map(|ev| ev.notes.iter().map(|p| p.note)).collect();
        let expected: Vec<u32> = e.draft.notes.iter().filter(|n| n.staff == 0).map(|n| n.id).collect();
        assert_eq!(ids, expected);
    }
    #[test]
    fn the_engraving_places_notes_for_the_editor() {
        let mut e = simple();
        e.apply(Command::ChordSymbol { tick: 0, text: "C".into() }).unwrap();
        let sheet = crate::engrave::engrave(&e.draft.score(), &crate::engrave::Layout::default());
        assert_eq!(sheet.staves.len(), 2 * sheet.systems.len());
        // Columns run left to right and forward in time on each system.
        for w in sheet.columns.windows(2) {
            if w[0].system == w[1].system {
                assert!(w[0].x <= w[1].x && w[0].tick <= w[1].tick, "{:?}", w);
            }
        }
        let ticks: Vec<i64> = sheet.columns.iter().map(|c| c.tick).collect();
        for t in [0, 4, 8, 12, 16] {
            assert!(ticks.contains(&t), "{ticks:?}");
        }
        // Every note has a notehead.
        let heads: Vec<u32> = sheet
            .items
            .iter()
            .filter_map(|i| match i {
                crate::engrave::Item::Glyph { note: Some(n), .. } => Some(*n),
                _ => None,
            })
            .collect();
        for n in &e.draft.notes {
            assert!(heads.contains(&n.id));
        }
        assert_eq!(sheet.chords.len(), 1);
        assert_eq!(sheet.chords[0].tick, 0);
    }
}
