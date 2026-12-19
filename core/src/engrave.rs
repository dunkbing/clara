//! Engraving: lays out a two-staff piano [`Score`] into systems and returns a
//! flat draw list (glyphs, lines, polygons, curves, text) in points, ready for
//! an HTML-style Canvas 2D context (`Path2D` from SVG path data) or SVG.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::glyphs::{self, Glyph};
use crate::score::{key_alters, Event, Score, DIVISIONS};

#[derive(Debug, Clone)]
pub struct Layout {
    /// Width of the sheet in points.
    pub width: f32,
    /// Size of one staff space in points (staff height = 4 spaces).
    pub staff_space: f32,
    pub title: Option<String>,
}

impl Default for Layout {
    fn default() -> Self {
        Layout { width: 800.0, staff_space: 7.0, title: None }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "t")]
pub enum Item {
    /// A glyph from `Sheet::glyphs`: translate to (x, y), scale by s
    /// (sy, if present, for the vertical axis), fill the path.
    #[serde(rename = "g")]
    Glyph {
        n: &'static str,
        x: f32,
        y: f32,
        s: f32,
        #[serde(skip_serializing_if = "Option::is_none")]
        sy: Option<f32>,
        /// The event this glyph belongs to (for playback highlighting).
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<u32>,
        /// A notehead's note ([`crate::edit::Note::id`], for the editor).
        #[serde(skip_serializing_if = "Option::is_none")]
        note: Option<u32>,
    },
    #[serde(rename = "l")]
    Line { x1: f32, y1: f32, x2: f32, y2: f32, w: f32 },
    /// A filled polygon (beams), as flat x, y pairs.
    #[serde(rename = "p")]
    Poly { pts: Vec<f32> },
    /// A filled SVG path in sheet coordinates (ties).
    #[serde(rename = "c")]
    Curve { d: String },
    #[serde(rename = "x")]
    Text { x: f32, y: f32, text: String, size: f32, bold: bool, align: &'static str },
}

/// A playback position: one column of simultaneous events.
#[derive(Debug, Clone, Serialize)]
pub struct CursorStop {
    pub time: f64,
    pub x: f32,
    pub system: usize,
    /// The events that start here.
    pub ids: Vec<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemBox {
    pub y: f32,
    pub height: f32,
    pub first_measure: u32,
}

/// A staff of a system, for placing notes by pointer: the y of its top
/// line, and the diatonic step there (C4 = 28).
#[derive(Debug, Clone, Serialize)]
pub struct StaffBox {
    pub system: usize,
    pub staff: usize,
    pub top: f32,
    pub step: i32,
}

/// A point on a system's time line: the x where a tick is drawn (each
/// column of events, and each barline).
#[derive(Debug, Clone, Serialize)]
pub struct Column {
    pub system: usize,
    pub x: f32,
    pub tick: i64,
}

/// Where a chord symbol is drawn, and the tick it starts at.
#[derive(Debug, Clone, Serialize)]
pub struct ChordBox {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub tick: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Sheet {
    pub width: f32,
    pub height: f32,
    pub staff_space: f32,
    /// Glyph name → SVG path data in staff spaces (y down).
    pub glyphs: BTreeMap<&'static str, &'static str>,
    pub items: Vec<Item>,
    pub systems: Vec<SystemBox>,
    pub cursor: Vec<CursorStop>,
    pub staves: Vec<StaffBox>,
    pub columns: Vec<Column>,
    pub chords: Vec<ChordBox>,
}

// Staff-space constants (Bravura engraving defaults).
const STAFF_LINE: f32 = 0.13;
const STEM: f32 = 0.12;
const LEDGER: f32 = 0.16;
const LEDGER_EXT: f32 = 0.4;
const BARLINE: f32 = 0.16;
const THICK_BARLINE: f32 = 0.5;
const BEAM: f32 = 0.5;
const BEAM_SPACING: f32 = 0.75;
const HEAD_W: f32 = 1.18;
const STAFF_GAP: f32 = 6.0; // between treble bottom and bass top
const SYSTEM_H: f32 = 4.0 + STAFF_GAP + 4.0;
const SYSTEM_GAP: f32 = 7.5;
const LEFT: f32 = 2.5; // left margin up to the system's start line
const RIGHT: f32 = 1.0;

const TREBLE_TOP: i32 = 38; // F5
const BASS_TOP: i32 = 26; // A3

fn staff_top_offset(staff: usize) -> f32 {
    if staff == 0 {
        0.0
    } else {
        4.0 + STAFF_GAP
    }
}

/// Clef context: the diatonic step on each staff's top line.
#[derive(Clone, Copy)]
struct Staves {
    tops: [i32; 2],
}

impl Staves {
    fn new(score: &Score) -> Self {
        Staves { tops: [TREBLE_TOP, if score.lower_treble { TREBLE_TOP } else { BASS_TOP }] }
    }
    fn top_diatonic(&self, staff: usize) -> i32 {
        self.tops[staff]
    }
    /// y of a diatonic step relative to the staff's top line, in spaces.
    fn step_y(&self, staff: usize, d: i32) -> f32 {
        (self.tops[staff] - d) as f32 * 0.5
    }
    fn mid_line(&self, staff: usize) -> i32 {
        self.tops[staff] - 4
    }
    fn treble(&self, staff: usize) -> bool {
        self.tops[staff] == TREBLE_TOP
    }
}

fn notehead(base: u8) -> Glyph {
    match base {
        1 => glyphs::NOTEHEAD_WHOLE,
        2 => glyphs::NOTEHEAD_HALF,
        _ => glyphs::NOTEHEAD_BLACK,
    }
}

fn accidental_glyph(alter: i8) -> Glyph {
    match alter {
        1 => glyphs::ACCIDENTAL_SHARP,
        -1 => glyphs::ACCIDENTAL_FLAT,
        _ => glyphs::ACCIDENTAL_NATURAL,
    }
}

fn digit(d: u32) -> Glyph {
    [
        glyphs::TIME_SIG_0,
        glyphs::TIME_SIG_1,
        glyphs::TIME_SIG_2,
        glyphs::TIME_SIG_3,
        glyphs::TIME_SIG_4,
        glyphs::TIME_SIG_5,
        glyphs::TIME_SIG_6,
        glyphs::TIME_SIG_7,
        glyphs::TIME_SIG_8,
        glyphs::TIME_SIG_9,
    ][(d % 10) as usize]
}

/// Per-note layout facts worked out before drawing.
#[derive(Clone)]
struct NoteInfo {
    d: i32,
    alter: i8,
    show_accidental: bool,
    acc_column: usize,
    /// Notehead moved to the other side of the stem (a second in a chord).
    flipped: bool,
    midi: u8,
    tie_start: bool,
    note: u32,
}

#[derive(Clone)]
struct EventInfo {
    staff: usize,
    measure: usize,
    ev: Event,
    notes: Vec<NoteInfo>,
    acc_columns: usize,
    stem_up: bool,
    beam_group: Option<usize>,
    // Filled during drawing:
    x: f32,
    system: usize,
    stem_x: f32,
    stem_end: f32,
}

fn default_stem_up(st: &Staves, staff: usize, ds: &[i32]) -> bool {
    let mid = st.mid_line(staff);
    let hi = ds.iter().max().copied().unwrap_or(mid);
    let lo = ds.iter().min().copied().unwrap_or(mid);
    // The note farthest from the middle line decides.
    (hi - mid) <= (mid - lo)
}

fn analyse(score: &Score) -> (Vec<EventInfo>, Vec<Vec<usize>>) {
    let st = Staves::new(score);
    let key = key_alters(score.key_fifths);
    let mut infos: Vec<EventInfo> = Vec::new();
    for (m, measure) in score.measures.iter().enumerate() {
        for (staff, events) in measure.staves.iter().enumerate() {
            // Accidentals in force in this measure: diatonic step -> alter.
            let mut state: BTreeMap<i32, i8> = BTreeMap::new();
            for ev in events {
                let mut notes: Vec<NoteInfo> = ev
                    .notes
                    .iter()
                    .map(|p| {
                        let d = p.diatonic();
                        let current = *state.get(&d).unwrap_or(&key[p.step as usize]);
                        let show = !p.tie_stop && current != p.alter;
                        state.insert(d, p.alter);
                        NoteInfo {
                            d,
                            alter: p.alter,
                            show_accidental: show,
                            acc_column: 0,
                            flipped: false,
                            midi: p.midi,
                            tie_start: p.tie_start,
                            note: p.note,
                        }
                    })
                    .collect();
                notes.sort_by_key(|n| n.d);
                // Stack accidentals in columns, top down, a sixth apart.
                let mut placed: Vec<(i32, usize)> = Vec::new();
                let mut acc_columns = 0;
                for n in notes.iter_mut().rev() {
                    if !n.show_accidental {
                        continue;
                    }
                    let mut col = 0;
                    while placed.iter().any(|&(d, c)| c == col && (d - n.d).abs() < 6) {
                        col += 1;
                    }
                    n.acc_column = col;
                    placed.push((n.d, col));
                    acc_columns = acc_columns.max(col + 1);
                }
                let ds: Vec<i32> = notes.iter().map(|n| n.d).collect();
                infos.push(EventInfo {
                    staff,
                    measure: m,
                    stem_up: default_stem_up(&st, staff, &ds),
                    ev: ev.clone(),
                    notes,
                    acc_columns,
                    beam_group: None,
                    x: 0.0,
                    system: 0,
                    stem_x: 0.0,
                    stem_end: 0.0,
                });
            }
        }
    }

    // Beam groups: consecutive eighths/sixteenths in the same beat.
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut i = 0;
    while i < infos.len() {
        let beamable = |e: &EventInfo| !e.ev.notes.is_empty() && e.ev.base >= 8;
        if !beamable(&infos[i]) {
            i += 1;
            continue;
        }
        let beat = infos[i].ev.offset / DIVISIONS;
        let mut j = i + 1;
        while j < infos.len()
            && infos[j].staff == infos[i].staff
            && infos[j].measure == infos[i].measure
            && beamable(&infos[j])
            && infos[j].ev.offset / DIVISIONS == beat
        {
            j += 1;
        }
        if j - i >= 2 {
            let all: Vec<i32> = (i..j).flat_map(|k| infos[k].notes.iter().map(|n| n.d)).collect();
            let up = default_stem_up(&st, infos[i].staff, &all);
            for k in i..j {
                infos[k].beam_group = Some(groups.len());
                infos[k].stem_up = up;
            }
            groups.push((i..j).collect());
        }
        i = j;
    }

    // Seconds in chords: move one notehead to the other side of the stem.
    for e in infos.iter_mut() {
        if e.ev.base == 1 && e.notes.len() > 1 {
            // Whole notes have no stem; treat as stem up.
        }
        let n = e.notes.len();
        if e.stem_up {
            for k in 1..n {
                if e.notes[k].d - e.notes[k - 1].d == 1 && !e.notes[k - 1].flipped {
                    e.notes[k].flipped = true;
                }
            }
        } else {
            for k in (0..n.saturating_sub(1)).rev() {
                if e.notes[k + 1].d - e.notes[k].d == 1 && !e.notes[k + 1].flipped {
                    e.notes[k].flipped = true;
                }
            }
        }
    }
    (infos, groups)
}

/// Ideal horizontal space after a column, by the time to the next column.
fn column_space(dt: u32) -> f32 {
    1.9 + 1.25 * (dt.max(1) as f32).log2()
}

struct MeasureLayout {
    /// (offset, x from the measure start, natural width) per column.
    columns: Vec<(u32, f32, f32)>,
    width: f32,
}

fn measure_layout(score: &Score, infos: &[EventInfo], m: usize) -> MeasureLayout {
    let measure_len = score.measure_len();
    let evs: Vec<&EventInfo> = infos.iter().filter(|e| e.measure == m).collect();
    let mut offsets: Vec<u32> = evs.iter().filter(|e| !e.ev.measure_rest).map(|e| e.ev.offset).collect();
    offsets.sort();
    offsets.dedup();
    if offsets.is_empty() {
        return MeasureLayout { columns: vec![(0, 1.0, 6.0)], width: 7.0 };
    }
    let mut columns = Vec::new();
    let mut x = 1.0;
    for (k, &off) in offsets.iter().enumerate() {
        let next = offsets.get(k + 1).copied().unwrap_or(measure_len);
        let at: Vec<&&EventInfo> = evs.iter().filter(|e| e.ev.offset == off && !e.ev.measure_rest).collect();
        let acc = at.iter().map(|e| e.acc_columns).max().unwrap_or(0) as f32;
        let flipped_left = at.iter().any(|e| !e.stem_up && e.notes.iter().any(|n| n.flipped));
        let flipped_right = at.iter().any(|e| e.stem_up && e.notes.iter().any(|n| n.flipped));
        let dots = at.iter().map(|e| e.ev.dots).max().unwrap_or(0) as f32;
        let flag = at.iter().any(|e| e.beam_group.is_none() && e.stem_up && e.ev.base >= 8 && !e.notes.is_empty());
        let whole = at.iter().any(|e| e.ev.base == 1 && !e.notes.is_empty());
        x += acc * 1.15 + if flipped_left { HEAD_W } else { 0.0 };
        let mut space = column_space(next - off);
        let min = HEAD_W
            + 0.6
            + if flipped_right { HEAD_W } else { 0.0 }
            + dots * 0.6
            + if flag { 0.9 } else { 0.0 }
            + if whole { 0.6 } else { 0.0 };
        space = space.max(min);
        columns.push((off, x, space));
        x += space;
    }
    MeasureLayout { columns, width: x + 0.4 }
}

fn header_width(score: &Score, with_time: bool) -> f32 {
    0.8 + 2.9 + score.key_fifths.unsigned_abs() as f32 * 1.0 + if with_time { 2.4 } else { 0.0 } + 1.0
}

struct Painter {
    sp: f32,
    items: Vec<Item>,
    used: BTreeMap<&'static str, &'static str>,
}

impl Painter {
    fn glyph(&mut self, g: Glyph, x: f32, y: f32, id: Option<u32>) {
        self.used.insert(g.name, g.path);
        self.items.push(Item::Glyph { n: g.name, x: x * self.sp, y: y * self.sp, s: self.sp, sy: None, id, note: None });
    }
    fn notehead(&mut self, g: Glyph, x: f32, y: f32, id: Option<u32>, note: u32) {
        self.used.insert(g.name, g.path);
        self.items.push(Item::Glyph { n: g.name, x: x * self.sp, y: y * self.sp, s: self.sp, sy: None, id, note: Some(note) });
    }
    fn glyph_scaled(&mut self, g: Glyph, x: f32, y: f32, sx: f32, sy: f32) {
        self.used.insert(g.name, g.path);
        self.items.push(Item::Glyph {
            n: g.name,
            x: x * self.sp,
            y: y * self.sp,
            s: sx * self.sp,
            sy: Some(sy * self.sp),
            id: None,
            note: None,
        });
    }
    fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, w: f32) {
        let s = self.sp;
        self.items.push(Item::Line { x1: x1 * s, y1: y1 * s, x2: x2 * s, y2: y2 * s, w: w * s });
    }
    fn poly(&mut self, pts: &[(f32, f32)]) {
        let s = self.sp;
        self.items.push(Item::Poly { pts: pts.iter().flat_map(|&(x, y)| [x * s, y * s]).collect() });
    }
    fn text(&mut self, x: f32, y: f32, text: String, size: f32, bold: bool, align: &'static str) {
        let s = self.sp;
        self.items.push(Item::Text { x: x * s, y: y * s, text, size: size * s, bold, align });
    }
    /// A tie or slur: a filled crescent from (x1, y) to (x2, y), bulging by dir.
    fn tie(&mut self, x1: f32, x2: f32, y: f32, above: bool) {
        let s = self.sp;
        let dir = if above { -1.0 } else { 1.0 };
        let len = (x2 - x1).max(0.5);
        let h = (0.35 + len * 0.06).min(0.9) * dir;
        let t = 0.22 * dir;
        let (ax, bx) = (x1 + len * 0.25, x1 + len * 0.75);
        let f = |v: f32| format!("{:.2}", v * s);
        let d = format!(
            "M{} {}C{} {} {} {} {} {}C{} {} {} {} {} {}Z",
            f(x1), f(y),
            f(ax), f(y + h), f(bx), f(y + h), f(x2), f(y),
            f(bx), f(y + h - t), f(ax), f(y + h - t), f(x1), f(y),
        );
        self.items.push(Item::Curve { d });
    }
}

/// Rough advance of `text` in a serif face, in units of its size.
fn text_width(text: &str) -> f32 {
    text.chars()
        .map(|c| match c {
            'A'..='Z' => 0.68,
            'm' => 0.78,
            'i' | 'j' | 'l' | 't' => 0.28,
            'a'..='z' => 0.48,
            '0'..='9' => 0.52,
            '/' => 0.3,
            _ => 0.5,
        })
        .sum()
}

/// Draws a chord symbol with its baseline at `y`: the root letter, a small
/// SMuFL sharp or flat, the suffix, then "/" and the bass of a slash chord.
/// Returns where the symbol ends.
fn chord_symbol(p: &mut Painter, x: f32, y: f32, sym: &crate::chords::Symbol) -> f32 {
    const SIZE: f32 = 1.75;
    const LETTERS: [&str; 7] = ["C", "D", "E", "F", "G", "A", "B"];
    let mut x = x;
    let name = |p: &mut Painter, x: &mut f32, step: u8, alter: i8| {
        let letter = LETTERS[step as usize];
        p.text(*x, y, letter.to_string(), SIZE, false, "left");
        *x += text_width(letter) * SIZE;
        let g = match alter {
            1 => Some(glyphs::ACCIDENTAL_SHARP),
            -1 => Some(glyphs::ACCIDENTAL_FLAT),
            _ => None,
        };
        if let Some(g) = g {
            p.glyph_scaled(g, *x + 0.05, y - SIZE * 0.45, 0.62, 0.62);
            *x += g.advance * 0.62 + 0.15;
        }
    };
    name(p, &mut x, sym.root_step, sym.root_alter);
    if !sym.suffix.is_empty() {
        p.text(x, y, sym.suffix.to_string(), SIZE * 0.85, false, "left");
        x += text_width(sym.suffix) * SIZE * 0.85;
    }
    if let Some((step, alter)) = sym.bass {
        p.text(x, y, "/".to_string(), SIZE, false, "left");
        x += text_width("/") * SIZE;
        name(p, &mut x, step, alter);
    }
    x
}

/// Chooses where systems end, as Knuth-Plass chooses line breaks: the
/// breaks that minimise how far systems are stretched beyond their natural
/// width, where a last system left nearly empty (a lone final measure) costs
/// as much as a badly stretched one. `avail(first)` is the room for measures
/// on the first system or a later one.
fn break_systems(measures: &[MeasureLayout], avail: impl Fn(bool) -> f32) -> Vec<(usize, usize)> {
    let n = measures.len();
    // best[i]: the least cost of laying out measures i.. ; next[i]: where
    // the system starting at i ends.
    let mut best = vec![f32::INFINITY; n + 1];
    let mut next = vec![n; n + 1];
    best[n] = 0.0;
    for i in (0..n).rev() {
        let room = avail(i == 0);
        let mut w = 0.0;
        for j in i + 1..=n {
            w += measures[j - 1].width;
            if w > room && j > i + 1 {
                break;
            }
            let fill = (w / room).min(1.0);
            let cost = if j == n {
                let short = (0.5 - fill).max(0.0);
                short * short * 40.0
            } else {
                (1.0 - fill) * (1.0 - fill) * 10.0
            } + 0.1;
            if cost + best[j] < best[i] {
                best[i] = cost + best[j];
                next[i] = j;
            }
        }
    }
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < n {
        ranges.push((i, next[i]));
        i = next[i];
    }
    ranges
}

/// Lay out the whole score.
pub fn engrave(score: &Score, layout: &Layout) -> Sheet {
    let sp = layout.staff_space;
    let st = Staves::new(score);
    let content = layout.width / sp - LEFT - RIGHT;
    let (mut infos, groups) = analyse(score);
    let n_measures = score.measures.len();
    let measures: Vec<MeasureLayout> = (0..n_measures).map(|m| measure_layout(score, &infos, m)).collect();

    // Break into systems.
    let mut systems_ranges = break_systems(&measures, |first| content - header_width(score, first));
    if n_measures == 0 {
        systems_ranges.push((0, 0));
    }

    let mut p = Painter { sp, items: Vec::new(), used: BTreeMap::new() };
    let top_margin = if layout.title.is_some() { 9.0 } else { 5.0 };
    if let Some(title) = &layout.title {
        p.text(layout.width / sp / 2.0, 3.5, title.clone(), 2.2, true, "center");
        // Tempo mark: a small quarter note, then "= N".
        let (nx, ny) = (LEFT + 0.2, top_margin - 2.0);
        p.glyph_scaled(glyphs::NOTEHEAD_BLACK, nx, ny, 0.75, 0.75);
        p.line(nx + HEAD_W * 0.75 - STEM * 0.5, ny - 0.1, nx + HEAD_W * 0.75 - STEM * 0.5, ny - 2.4, STEM);
        p.text(nx + 1.4, ny + 0.45, format!("= {}", score.tempo_bpm.round() as i32), 1.3, true, "left");
    }

    let mut system_boxes = Vec::new();
    let mut staff_boxes: Vec<StaffBox> = Vec::new();
    let mut columns: Vec<Column> = Vec::new();
    let mut chord_boxes: Vec<ChordBox> = Vec::new();
    let measure_len = score.measure_len() as i64;
    let mut event_pos: BTreeMap<u32, usize> = BTreeMap::new(); // event id -> infos index
    for (k, e) in infos.iter().enumerate() {
        event_pos.insert(e.ev.id, k);
    }
    let mut system_ends: Vec<f32> = Vec::new();
    let mut system_starts: Vec<f32> = Vec::new();

    for (si, &(m0, m1)) in systems_ranges.iter().enumerate() {
        let y0 = top_margin + si as f32 * (SYSTEM_H + SYSTEM_GAP);
        let x_start = LEFT;
        let x_end = LEFT + content;
        system_boxes.push(SystemBox { y: (y0 - 3.0) * sp, height: (SYSTEM_H + 6.0) * sp, first_measure: m0 as u32 + 1 });
        for staff in 0..2 {
            staff_boxes.push(StaffBox { system: si, staff, top: (y0 + staff_top_offset(staff)) * sp, step: st.top_diatonic(staff) });
        }
        system_ends.push(x_end);

        // Brace and start line.
        p.glyph_scaled(glyphs::BRACE, x_start - 1.25, y0 + SYSTEM_H, SYSTEM_H / 4.0, SYSTEM_H / 4.0);
        p.line(x_start, y0, x_start, y0 + SYSTEM_H, BARLINE);
        // Measure number.
        if m0 < n_measures && si > 0 {
            p.text(x_start, y0 - 1.6, score.measures[m0].number.to_string(), 1.1, false, "left");
        }

        // Clefs, key signature, time signature.
        let mut x = x_start + 0.8;
        p.glyph(glyphs::G_CLEF, x, y0 + 3.0, None);
        if st.treble(1) {
            p.glyph(glyphs::G_CLEF, x, y0 + staff_top_offset(1) + 3.0, None);
        } else {
            p.glyph(glyphs::F_CLEF, x, y0 + staff_top_offset(1) + 1.0, None);
        }
        x += 2.9;
        let fifths = score.key_fifths;
        const SHARPS: [i32; 7] = [38, 35, 39, 36, 33, 37, 34];
        const FLATS: [i32; 7] = [34, 37, 33, 36, 32, 35, 31];
        for i in 0..fifths.unsigned_abs() as usize {
            let (g, d) = if fifths > 0 {
                (glyphs::ACCIDENTAL_SHARP, SHARPS[i])
            } else {
                (glyphs::ACCIDENTAL_FLAT, FLATS[i])
            };
            p.glyph(g, x, y0 + st.step_y(0, d), None);
            let lower_d = if st.treble(1) { d } else { d - 14 };
            p.glyph(g, x, y0 + staff_top_offset(1) + st.step_y(1, lower_d), None);
            x += 1.0;
        }
        if si == 0 {
            x += 0.6;
            for staff in 0..2 {
                let top = y0 + staff_top_offset(staff);
                let num = score.beats_per_measure as u32;
                let den = score.beat_unit as u32;
                for (val, cy) in [(num, top + 1.0), (den, top + 3.0)] {
                    let digits: Vec<u32> = val.to_string().chars().map(|c| c.to_digit(10).unwrap()).collect();
                    let w: f32 = digits.iter().map(|&d| digit(d).advance).sum();
                    let mut dx = x + (1.8 - w) / 2.0;
                    for d in digits {
                        p.glyph(digit(d), dx, cy, None);
                        dx += digit(d).advance;
                    }
                }
            }
            x += 1.8;
        }
        x += 1.0;
        system_starts.push(x);

        // Justify the measures across the system.
        let natural: f32 = (m0..m1).map(|m| measures[m].width).sum();
        let avail = x_end - x;
        let is_last = si + 1 == systems_ranges.len();
        let stretch = if is_last && natural < avail * 0.75 { 1.0 } else { avail / natural.max(1e-3) };
        let line_end = if stretch == 1.0 && is_last { x + natural } else { x_end };
        system_ends[si] = line_end;
        for staff in 0..2 {
            let top = y0 + staff_top_offset(staff);
            for l in 0..5 {
                p.line(x_start, top + l as f32, line_end, top + l as f32, STAFF_LINE);
            }
        }

        let mut symbol_end = f32::MIN;
        for m in m0..m1 {
            let ml = &measures[m];
            let mw = ml.width * stretch;
            let measure_x = x;
            let m_tick = m as i64 * measure_len;
            columns.push(Column { system: si, x: measure_x * sp, tick: m_tick });
            for &(off, cx, _) in &ml.columns {
                if off > 0 || score.measures[m].staves.iter().any(|st| st.iter().any(|e| !e.measure_rest)) {
                    columns.push(Column { system: si, x: (measure_x + cx * stretch + HEAD_W / 2.0) * sp, tick: m_tick + off as i64 });
                }
            }
            for k in 0..infos.len() {
                if infos[k].measure != m {
                    continue;
                }
                let e = &mut infos[k];
                e.system = si;
                if e.ev.measure_rest {
                    e.x = measure_x + mw / 2.0 - 0.56;
                } else if let Some(&(_, cx, _)) = ml.columns.iter().find(|c| c.0 == e.ev.offset) {
                    e.x = measure_x + cx * stretch;
                }
            }
            // Chord symbols above the upper staff, at their columns.
            // A symbol that would run into the one before moves right.
            for c in score.chords.iter().filter(|c| c.measure == m) {
                let cx = ml.columns.iter().filter(|col| col.0 <= c.offset).map(|col| col.1).last().unwrap_or(0.0);
                let at = (measure_x + cx * stretch - 0.2).max(symbol_end + 0.6);
                symbol_end = chord_symbol(&mut p, at, y0 - 2.9, &c.symbol);
                chord_boxes.push(ChordBox {
                    x: (at - 0.3) * sp,
                    y: (y0 - 2.9 - 1.75) * sp,
                    w: (symbol_end - at + 0.6) * sp,
                    h: 2.3 * sp,
                    tick: m as i64 * measure_len + c.offset as i64,
                });
            }
            x += mw;
            if m + 1 == m1 {
                columns.push(Column { system: si, x: x * sp, tick: (m as i64 + 1) * measure_len });
            }
            // Barline (final double bar at the very end).
            if m + 1 == n_measures {
                p.line(x - 0.9, y0, x - 0.9, y0 + SYSTEM_H, BARLINE);
                p.line(x - THICK_BARLINE / 2.0, y0, x - THICK_BARLINE / 2.0, y0 + SYSTEM_H, THICK_BARLINE);
            } else {
                p.line(x, y0, x, y0 + SYSTEM_H, BARLINE);
            }
        }
    }

    let system_y = |si: usize| top_margin + si as f32 * (SYSTEM_H + SYSTEM_GAP);

    // Stems: positions and default lengths.
    for e in infos.iter_mut() {
        if e.notes.is_empty() || e.ev.base == 1 {
            continue;
        }
        let top = system_y(e.system) + staff_top_offset(e.staff);
        let hi = top + st.step_y(e.staff, e.notes.last().unwrap().d);
        let lo = top + st.step_y(e.staff, e.notes[0].d);
        let mid = top + 2.0;
        if e.stem_up {
            e.stem_x = e.x + HEAD_W - STEM / 2.0;
            e.stem_end = (hi - 3.5).min(mid);
        } else {
            e.stem_x = e.x + STEM / 2.0;
            e.stem_end = (lo + 3.5).max(mid);
        }
    }

    // Beams: fit a line through the group's stem ends.
    for g in &groups {
        let first = &infos[g[0]];
        let last = &infos[*g.last().unwrap()];
        if first.system != last.system {
            continue;
        }
        let up = first.stem_up;
        let (x1, x2) = (first.stem_x, last.stem_x);
        let dx = (x2 - x1).max(0.01);
        let mut slope = (last.stem_end - first.stem_end) / dx;
        slope = slope.clamp(-1.0 / dx.max(1.0) * 1.0, 1.0 / dx.max(1.0) * 1.0).clamp(-0.25, 0.25);
        let mut y1 = first.stem_end;
        // Shift so every stem is long enough.
        for &k in g {
            let e = &infos[k];
            let top = system_y(e.system) + staff_top_offset(e.staff);
            let y_beam = y1 + slope * (e.stem_x - x1);
            if up {
                let need = top + st.step_y(e.staff, e.notes.last().unwrap().d) - 3.0;
                if y_beam > need {
                    y1 -= y_beam - need;
                }
            } else {
                let need = top + st.step_y(e.staff, e.notes[0].d) + 3.0;
                if y_beam < need {
                    y1 += need - y_beam;
                }
            }
        }
        for &k in g {
            let e = &mut infos[k];
            e.stem_end = y1 + slope * (e.stem_x - x1);
        }
        let dir = if up { 1.0 } else { -1.0 };
        let y2 = y1 + slope * dx;
        // Primary beam.
        p.poly(&[(x1 - STEM / 2.0, y1), (x2 + STEM / 2.0, y2), (x2 + STEM / 2.0, y2 + BEAM * dir), (x1 - STEM / 2.0, y1 + BEAM * dir)]);
        // Secondary beams for sixteenths.
        let off = BEAM_SPACING * dir;
        for (i, &k) in g.iter().enumerate() {
            if infos[k].ev.base < 16 {
                continue;
            }
            let xa = infos[k].stem_x;
            let next16 = g.get(i + 1).map(|&n| infos[n].ev.base >= 16).unwrap_or(false);
            let prev16 = i > 0 && infos[g[i - 1]].ev.base >= 16;
            let seg = if next16 {
                Some((xa, infos[g[i + 1]].stem_x))
            } else if !prev16 {
                if i + 1 < g.len() {
                    Some((xa, xa + 1.1))
                } else {
                    Some((xa - 1.1, xa))
                }
            } else {
                None
            };
            if let Some((sa, sb)) = seg {
                let ya = y1 + slope * (sa - x1) + off;
                let yb = y1 + slope * (sb - x1) + off;
                p.poly(&[(sa - STEM / 2.0, ya), (sb + STEM / 2.0, yb), (sb + STEM / 2.0, yb + BEAM * dir), (sa - STEM / 2.0, ya + BEAM * dir)]);
            }
        }
    }

    // Draw events.
    for e in infos.iter() {
        let top = system_y(e.system) + staff_top_offset(e.staff);
        let id = Some(e.ev.id);
        if e.notes.is_empty() {
            let (g, y) = match (e.ev.measure_rest, e.ev.base) {
                (true, _) | (_, 1) => (glyphs::REST_WHOLE, top + 1.0),
                (_, 2) => (glyphs::REST_HALF, top + 2.0),
                (_, 4) => (glyphs::REST_QUARTER, top + 2.0),
                (_, 8) => (glyphs::REST_8TH, top + 2.0),
                _ => (glyphs::REST_16TH, top + 2.0),
            };
            p.glyph(g, e.x, y, id);
            if e.ev.dots > 0 && !e.ev.measure_rest {
                p.glyph(glyphs::AUGMENTATION_DOT, e.x + g.advance + 0.4, top + 1.5, id);
            }
            continue;
        }
        let head = notehead(e.ev.base);
        let head_w = head.advance;
        let flip_dx = if e.stem_up { head_w - STEM } else { -(head_w - STEM) };
        let any_right_flip = e.stem_up && e.notes.iter().any(|n| n.flipped);
        for n in &e.notes {
            let y = top + st.step_y(e.staff, n.d);
            let hx = if n.flipped { e.x + flip_dx } else { e.x };
            p.notehead(head, hx, y, id, n.note);
            // Ledger lines.
            let top_d = st.top_diatonic(e.staff);
            let bottom_d = top_d - 8;
            let mut ledgers: Vec<i32> = Vec::new();
            let mut d = top_d + 2;
            while d <= n.d {
                ledgers.push(d);
                d += 2;
            }
            let mut d = bottom_d - 2;
            while d >= n.d {
                ledgers.push(d);
                d -= 2;
            }
            for ld in ledgers {
                let ly = top + st.step_y(e.staff, ld);
                p.line(hx - LEDGER_EXT, ly, hx + head_w + LEDGER_EXT, ly, LEDGER);
            }
            if n.show_accidental {
                let g = accidental_glyph(n.alter);
                let left_edge = e.x - if e.notes.iter().any(|m| m.flipped) && !e.stem_up { head_w } else { 0.0 };
                let ax = left_edge - 0.25 - g.advance - n.acc_column as f32 * 1.15;
                p.glyph(g, ax, y, id);
            }
            for dot in 0..e.ev.dots {
                let dy = if n.d % 2 == 0 { -0.5 } else { 0.0 };
                let dx = e.x + head_w + 0.35 + if any_right_flip { head_w } else { 0.0 } + dot as f32 * 0.5;
                p.glyph(glyphs::AUGMENTATION_DOT, dx, y + dy, id);
            }
        }
        if e.ev.base == 1 {
            continue;
        }
        // Stem.
        let (y_from, y_to) = if e.stem_up {
            (top + st.step_y(e.staff, e.notes[0].d) - 0.15, e.stem_end)
        } else {
            (top + st.step_y(e.staff, e.notes.last().unwrap().d) + 0.15, e.stem_end)
        };
        p.line(e.stem_x, y_from, e.stem_x, y_to, STEM);
        if e.beam_group.is_none() && e.ev.base >= 8 {
            let g = match (e.ev.base, e.stem_up) {
                (8, true) => glyphs::FLAG_8TH_UP,
                (8, false) => glyphs::FLAG_8TH_DOWN,
                (_, true) => glyphs::FLAG_16TH_UP,
                (_, false) => glyphs::FLAG_16TH_DOWN,
            };
            p.glyph(g, e.stem_x - STEM / 2.0, e.stem_end, id);
        }
    }

    // Ties: to the same pitch in the next event of the staff.
    for (k, e) in infos.iter().enumerate() {
        for n in e.notes.iter().filter(|n| n.tie_start) {
            let next = infos[k + 1..]
                .iter()
                .find(|o| o.staff == e.staff && o.notes.iter().any(|m| m.midi == n.midi));
            let top = system_y(e.system) + staff_top_offset(e.staff);
            let y = top + st.step_y(e.staff, n.d);
            let above = if e.notes.len() > 1 {
                n.d * 2 >= e.notes[0].d + e.notes.last().unwrap().d
            } else {
                !e.stem_up
            };
            let dy = if above { -0.45 } else { 0.45 };
            let head_w = notehead(e.ev.base).advance;
            match next {
                Some(o) if o.system == e.system => {
                    p.tie(e.x + head_w * 0.75, o.x + head_w * 0.25, y + dy, above);
                }
                Some(o) => {
                    p.tie(e.x + head_w * 0.75, system_ends[e.system] - 0.3, y + dy, above);
                    let top2 = system_y(o.system) + staff_top_offset(o.staff);
                    let y2 = top2 + st.step_y(o.staff, n.d) + dy;
                    p.tie(system_starts[o.system] - 0.8, o.x + head_w * 0.25, y2, above);
                }
                None => {}
            }
        }
    }

    // Playback cursor: one stop per distinct start time.
    let mut stops: BTreeMap<(u64, usize), CursorStop> = BTreeMap::new();
    for e in &infos {
        let key = ((e.ev.time * 1000.0).round() as u64, e.system);
        let stop = stops.entry(key).or_insert(CursorStop { time: e.ev.time, x: e.x * sp, system: e.system, ids: Vec::new() });
        stop.x = stop.x.min(e.x * sp);
        stop.ids.push(e.ev.id);
    }
    let mut cursor: Vec<CursorStop> = stops.into_values().collect();
    cursor.sort_by(|a, b| a.time.total_cmp(&b.time));
    let _ = event_pos;

    let n_systems = systems_ranges.len().max(1);
    let height = (top_margin + n_systems as f32 * (SYSTEM_H + SYSTEM_GAP) + 1.0) * sp;
    Sheet {
        width: layout.width,
        height,
        staff_space: sp,
        glyphs: p.used,
        items: p.items,
        systems: system_boxes,
        cursor,
        staves: staff_boxes,
        columns,
        chords: chord_boxes,
    }
}

/// Render a sheet as a standalone SVG document (for export and tests).
pub fn to_svg(sheet: &Sheet, highlight: &[u32]) -> String {
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\"><rect width=\"100%\" height=\"100%\" fill=\"#fff\"/>",
        w = sheet.width,
        h = sheet.height
    );
    for item in &sheet.items {
        match item {
            Item::Glyph { n, x, y, s, sy, id, .. } => {
                let fill = if id.map(|i| highlight.contains(&i)).unwrap_or(false) { "#d33" } else { "#111" };
                out += &format!(
                    "<path transform=\"translate({x:.2} {y:.2}) scale({s:.3} {sy:.3})\" fill=\"{fill}\" d=\"{d}\"/>",
                    sy = sy.unwrap_or(*s),
                    d = sheet.glyphs[n]
                );
            }
            Item::Line { x1, y1, x2, y2, w } => {
                out += &format!("<line x1=\"{x1:.2}\" y1=\"{y1:.2}\" x2=\"{x2:.2}\" y2=\"{y2:.2}\" stroke=\"#111\" stroke-width=\"{w:.2}\"/>");
            }
            Item::Poly { pts } => {
                let s: Vec<String> = pts.chunks(2).map(|c| format!("{:.2},{:.2}", c[0], c[1])).collect();
                out += &format!("<polygon fill=\"#111\" points=\"{}\"/>", s.join(" "));
            }
            Item::Curve { d } => out += &format!("<path fill=\"#111\" d=\"{d}\"/>"),
            Item::Text { x, y, text, size, bold, align } => {
                let anchor = match *align {
                    "center" => "middle",
                    "right" => "end",
                    _ => "start",
                };
                out += &format!(
                    "<text x=\"{x:.2}\" y=\"{y:.2}\" font-family=\"Georgia, serif\" font-size=\"{size:.1}\" font-weight=\"{}\" text-anchor=\"{anchor}\">{}</text>",
                    if *bold { "bold" } else { "normal" },
                    text.replace('&', "&amp;").replace('<', "&lt;")
                );
            }
        }
    }
    out + "</svg>"
}
