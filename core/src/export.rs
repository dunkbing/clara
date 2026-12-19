//! Export a [`Score`] as MusicXML 4.0 (partwise, one piano part with two
//! staves) and as a Standard MIDI File.

use crate::chords::Symbol;
use crate::score::{Score, DIVISIONS};
use crate::transcribe::NoteEvent;

const STEPS: [&str; 7] = ["C", "D", "E", "F", "G", "A", "B"];

fn note_type(base: u8) -> &'static str {
    match base {
        1 => "whole",
        2 => "half",
        4 => "quarter",
        8 => "eighth",
        16 => "16th",
        _ => "32nd",
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A `<harmony>` element: a chord symbol, `offset` divisions after the note
/// that follows it.
fn harmony(sym: &Symbol, offset: u32) -> String {
    let part = |tag: &str, step: u8, alter: i8| {
        let mut x = format!("<{tag}><{tag}-step>{}</{tag}-step>", STEPS[step as usize]);
        if alter != 0 {
            x += &format!("<{tag}-alter>{alter}</{tag}-alter>");
        }
        x + &format!("</{tag}>")
    };
    let mut x = String::from("      <harmony>");
    x += &part("root", sym.root_step, sym.root_alter);
    x += &format!("<kind text=\"{}\">{}</kind>", sym.suffix, sym.kind);
    if let Some((step, alter)) = sym.bass {
        x += &part("bass", step, alter);
    }
    if offset > 0 {
        x += &format!("<offset>{offset}</offset>");
    }
    x + "<staff>1</staff></harmony>\n"
}

pub fn musicxml(score: &Score, title: &str) -> String {
    let mut x = String::new();
    x += r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?>
<!DOCTYPE score-partwise PUBLIC "-//Recordare//DTD MusicXML 4.0 Partwise//EN" "http://www.musicxml.org/dtds/partwise.dtd">
<score-partwise version="4.0">
"#;
    x += &format!("  <work><work-title>{}</work-title></work>\n", escape(title));
    x += "  <identification><encoding><software>Clara</software></encoding></identification>\n";
    x += "  <part-list>\n    <score-part id=\"P1\"><part-name>Piano</part-name></score-part>\n  </part-list>\n";
    x += "  <part id=\"P1\">\n";
    let measure_len = score.measure_len();
    for (m, measure) in score.measures.iter().enumerate() {
        x += &format!("    <measure number=\"{}\">\n", measure.number);
        if m == 0 {
            x += &format!(
                "      <attributes>\n        <divisions>{DIVISIONS}</divisions>\n        <key><fifths>{}</fifths><mode>{}</mode></key>\n        <time><beats>{}</beats><beat-type>{}</beat-type></time>\n        <staves>2</staves>\n        <clef number=\"1\"><sign>G</sign><line>2</line></clef>\n        <clef number=\"2\">{}</clef>\n      </attributes>\n",
                score.key_fifths,
                if score.minor { "minor" } else { "major" },
                score.beats_per_measure,
                score.beat_unit,
                if score.lower_treble { "<sign>G</sign><line>2</line>" } else { "<sign>F</sign><line>4</line>" }
            );
            x += &format!(
                "      <direction placement=\"above\"><direction-type><metronome><beat-unit>quarter</beat-unit><per-minute>{}</per-minute></metronome></direction-type><sound tempo=\"{}\"/></direction>\n",
                score.tempo_bpm.round(),
                score.tempo_bpm.round()
            );
        }
        for (s, events) in measure.staves.iter().enumerate() {
            if s == 1 {
                x += &format!("      <backup><duration>{measure_len}</duration></backup>\n");
            }
            for ev in events {
                if s == 0 {
                    // Chord symbols that start within this event, before it.
                    for c in score.chords.iter().filter(|c| c.measure == m && c.offset >= ev.offset && c.offset < ev.offset + ev.duration) {
                        x += &harmony(&c.symbol, c.offset - ev.offset);
                    }
                }
                if ev.notes.is_empty() {
                    x += "      <note>";
                    if ev.measure_rest {
                        x += "<rest measure=\"yes\"/>";
                    } else {
                        x += "<rest/>";
                    }
                    x += &format!("<duration>{}</duration><voice>{}</voice>", ev.duration, s * 4 + 1);
                    if !ev.measure_rest {
                        x += &format!("<type>{}</type>", note_type(ev.base));
                        for _ in 0..ev.dots {
                            x += "<dot/>";
                        }
                    }
                    x += &format!("<staff>{}</staff></note>\n", s + 1);
                    continue;
                }
                for (i, p) in ev.notes.iter().enumerate() {
                    x += "      <note>";
                    if i > 0 {
                        x += "<chord/>";
                    }
                    x += &format!("<pitch><step>{}</step>", STEPS[p.step as usize]);
                    if p.alter != 0 {
                        x += &format!("<alter>{}</alter>", p.alter);
                    }
                    x += &format!("<octave>{}</octave></pitch><duration>{}</duration>", p.octave, ev.duration);
                    if p.tie_stop {
                        x += "<tie type=\"stop\"/>";
                    }
                    if p.tie_start {
                        x += "<tie type=\"start\"/>";
                    }
                    x += &format!("<voice>{}</voice><type>{}</type>", s * 4 + 1, note_type(ev.base));
                    for _ in 0..ev.dots {
                        x += "<dot/>";
                    }
                    x += &format!("<staff>{}</staff>", s + 1);
                    if p.tie_start || p.tie_stop {
                        x += "<notations>";
                        if p.tie_stop {
                            x += "<tied type=\"stop\"/>";
                        }
                        if p.tie_start {
                            x += "<tied type=\"start\"/>";
                        }
                        x += "</notations>";
                    }
                    x += "</note>\n";
                }
            }
        }
        if m + 1 == score.measures.len() {
            x += "      <barline location=\"right\"><bar-style>light-heavy</bar-style></barline>\n";
        }
        x += "    </measure>\n";
    }
    x += "  </part>\n</score-partwise>\n";
    x
}

fn vlq(mut v: u32, out: &mut Vec<u8>) {
    let mut buf = [0u8; 5];
    let mut i = 4;
    buf[i] = (v & 0x7f) as u8;
    v >>= 7;
    while v > 0 {
        i -= 1;
        buf[i] = ((v & 0x7f) as u8) | 0x80;
        v >>= 7;
    }
    out.extend_from_slice(&buf[i..]);
}

/// A type-0 Standard MIDI File of note events at a fixed tempo.
pub fn midi_from_events(notes: &[(f64, f64, u8, u8)], tempo_bpm: f32) -> Vec<u8> {
    const PPQ: u32 = 480;
    let us_per_beat = (60_000_000.0 / tempo_bpm.max(1.0)) as u32;
    let ticks = |sec: f64| (sec * tempo_bpm as f64 / 60.0 * PPQ as f64).round().max(0.0) as u32;
    let mut evs: Vec<(u32, u8, u8, u8)> = Vec::new(); // (tick, kind order, pitch, vel)
    for &(start, end, pitch, vel) in notes {
        let a = ticks(start);
        let b = ticks(end).max(a + 1);
        evs.push((a, 1, pitch, vel.max(1)));
        evs.push((b, 0, pitch, 0));
    }
    evs.sort();
    let mut track = Vec::new();
    vlq(0, &mut track);
    track.extend_from_slice(&[0xff, 0x51, 0x03]);
    track.extend_from_slice(&us_per_beat.to_be_bytes()[1..]);
    vlq(0, &mut track);
    track.extend_from_slice(&[0xc0, 0x00]); // Acoustic Grand Piano
    let mut last = 0;
    for (tick, kind, pitch, vel) in evs {
        vlq(tick - last, &mut track);
        last = tick;
        track.extend_from_slice(&[if kind == 1 { 0x90 } else { 0x80 }, pitch, vel]);
    }
    vlq(0, &mut track);
    track.extend_from_slice(&[0xff, 0x2f, 0x00]);
    let mut out = Vec::new();
    out.extend_from_slice(b"MThd");
    out.extend_from_slice(&6u32.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&(PPQ as u16).to_be_bytes());
    out.extend_from_slice(b"MTrk");
    out.extend_from_slice(&(track.len() as u32).to_be_bytes());
    out.extend_from_slice(&track);
    out
}

/// The notated score as (start s, end s, pitch, velocity), ties merged.
pub fn score_notes(score: &Score) -> Vec<(f64, f64, u8, u8)> {
    let mut out: Vec<(f64, f64, u8, u8)> = Vec::new();
    let mut open: Vec<(usize, u8, usize)> = Vec::new(); // (staff, pitch, index in out)
    for (_, staff, ev) in score.events() {
        for p in &ev.notes {
            if p.tie_stop {
                if let Some(pos) = open.iter().position(|o| o.0 == staff && o.1 == p.midi) {
                    let idx = open[pos].2;
                    out[idx].1 = ev.time + ev.seconds;
                    if !p.tie_start {
                        open.remove(pos);
                    }
                    continue;
                }
            }
            out.push((ev.time, ev.time + ev.seconds, p.midi, p.velocity));
            if p.tie_start {
                open.push((staff, p.midi, out.len() - 1));
            }
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// MIDI of the notated score.
pub fn midi(score: &Score) -> Vec<u8> {
    midi_from_events(&score_notes(score), score.tempo_bpm)
}

/// MIDI of the raw performance (unquantized), at 120 BPM.
pub fn performance_midi(notes: &[NoteEvent]) -> Vec<u8> {
    let v: Vec<(f64, f64, u8, u8)> = notes.iter().map(|n| (n.start, n.end, n.pitch, n.velocity)).collect();
    midi_from_events(&v, 120.0)
}
