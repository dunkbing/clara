//! Melody extraction: the one line a listener would sing back, picked out of
//! a polyphonic transcription of a whole song.
//!
//! The transcribed notes become a pitch salience per frame (velocity, a
//! broad register preference and a bonus for the top voice), and a Viterbi
//! path through pitch and rest states favours staying on a note and small
//! steps. Runs of the path become notes that start where the transcription
//! struck them, split where it heard a fresh attack on the same pitch.
//!
//! Tuned on ten POP909 songs rendered as full mixes (melody on a voice or
//! lead patch, sub-melody, accompaniment, bass and drums), transcribed with
//! Basic Pitch: note F1 0.72 against the true melody (onsets within 100 ms),
//! where the top note at each onset scores 0.48. Most of the misses are
//! repeated notes sung legato, which the transcription hears as one.

use crate::transcribe::NoteEvent;

const FPS: f64 = 50.0;
/// The pitch range searched, E3 to C6: voices and lead lines. Higher notes
/// in a transcription of a song are mostly overtones.
const LO: u8 = 52;
const HI: u8 = 84;
/// Salience of the rest state: below it, a frame is silence.
const REST: f64 = 0.45;
/// Cost per semitone of a leap, and of any change of pitch.
const JUMP: f64 = 0.12;
const SWITCH: f64 = 0.6;
/// Cost of starting or ending a phrase.
const REST_SWITCH: f64 = 0.6;
/// Extra salience for the highest pitch sounding in a frame.
const TOP: f64 = 0.4;
/// Width (semitones) of the register preference around the song's centre.
const WIDTH: f64 = 22.0;
/// A same-pitch note that follows another without this gap (seconds) is a
/// fragment of it unless struck harder (by `REATTACK`).
const GAP: f64 = 0.03;
const REATTACK: f64 = 1.2;
/// How far back (seconds) a run's start moves to the onset of the
/// transcribed note it lies in.
const LOOK_BACK: f64 = 0.3;
/// The second transcription's strikes split notes only when it hears this
/// share of the melody's onsets: the melody itself is struck.
const STRUCK: f64 = 0.85;
const MIN_FRAMES: usize = 3;
/// A sung melody stays within about ten semitones below its median: notes
/// lower than that around them (within `REGISTER_WINDOW` s) are backing.
const BELOW_MEDIAN: u8 = 10;
const REGISTER_WINDOW: f64 = 8.0;

/// The melody of `notes`, a monophonic line in time order.
pub fn extract(notes: &[NoteEvent]) -> Vec<NoteEvent> {
    extract_with_attacks(notes, None)
}

/// `extract`, with a second transcription's notes as evidence of attacks:
/// a same-pitch note of `struck` starting within 50 ms marks a fresh
/// strike, not a fragment. The piano model fires on struck notes and
/// hardly on sustained voices, so a melody re-struck on a piano, guitar or
/// synth keeps its repeated notes (F1 0.91 to 0.96 on the synthetic test
/// tune). The evidence is used only when it hears most of the melody's
/// onsets: under a sung melody, a piano accompaniment that doubles its
/// pitch would split held notes (POP909 mixes 0.69 with it, 0.72 without).
pub fn extract_with_attacks(notes: &[NoteEvent], struck: Option<&[NoteEvent]>) -> Vec<NoteEvent> {
    let plain = line(notes, None);
    let Some(struck) = struck else { return plain };
    let heard = plain.iter().filter(|n| struck.iter().any(|x| x.pitch == n.pitch && (x.start - n.start).abs() <= 0.05)).count();
    if plain.is_empty() || (heard as f64) < STRUCK * plain.len() as f64 {
        return plain;
    }
    line(notes, Some(struck))
}

fn line(notes: &[NoteEvent], struck: Option<&[NoteEvent]>) -> Vec<NoteEvent> {
    let cands: Vec<&NoteEvent> = notes.iter().filter(|n| (LO..=HI).contains(&n.pitch) && n.end - n.start >= 0.05).collect();
    if cands.is_empty() {
        return Vec::new();
    }
    let frames = (cands.iter().map(|n| n.end).fold(0.0, f64::max) * FPS) as usize + 2;
    let pitches = (HI - LO + 1) as usize;

    // The register's centre: the 60th percentile of pitch, weighted by
    // duration and velocity.
    let centre = {
        let mut v: Vec<(u8, f64)> = cands.iter().map(|n| (n.pitch, (n.end - n.start) * n.velocity as f64)).collect();
        v.sort_by_key(|x| x.0);
        let total: f64 = v.iter().map(|x| x.1).sum();
        let mut acc = 0.0;
        v.iter().find(|x| {
            acc += x.1;
            acc >= total * 0.6
        })
        .map_or(66, |x| x.0) as f64
    };

    let mut sal = vec![0.0f64; frames * pitches];
    for n in &cands {
        let a = (n.start * FPS) as usize;
        let b = ((n.end * FPS) as usize).max(a + 1).min(frames);
        let w = n.velocity as f64 / 127.0 * (-0.5 * ((n.pitch as f64 - centre) / WIDTH).powi(2)).exp();
        let p = (n.pitch - LO) as usize;
        for t in a..b {
            sal[t * pitches + p] += w;
        }
    }
    for t in 0..frames {
        let row = &mut sal[t * pitches..(t + 1) * pitches];
        if let Some(top) = row.iter().rposition(|&s| s > 0.0) {
            row[top] *= 1.0 + TOP;
        }
    }

    // Viterbi over pitches 0..pitches and the rest state `pitches`.
    let states = pitches + 1;
    let rest = pitches;
    let mut score = vec![0.0f64; states];
    let mut next = vec![0.0f64; states];
    let mut back = vec![0u8; frames * states];
    for t in 0..frames {
        for q in 0..states {
            let (mut best, mut arg) = (f64::MIN, 0usize);
            for (p, &s) in score.iter().enumerate() {
                let cost = match (p == rest, q == rest) {
                    (true, true) => 0.0,
                    (true, false) | (false, true) => REST_SWITCH,
                    (false, false) if p == q => 0.0,
                    (false, false) => SWITCH + JUMP * (p as f64 - q as f64).abs(),
                };
                if s - cost > best {
                    best = s - cost;
                    arg = p;
                }
            }
            back[t * states + q] = arg as u8;
            next[q] = best + if q == rest { REST } else { sal[t * pitches + q] };
        }
        std::mem::swap(&mut score, &mut next);
    }
    let mut s = (0..states).max_by(|&a, &b| score[a].total_cmp(&score[b])).unwrap_or(rest);
    let mut path = vec![0usize; frames];
    for t in (0..frames).rev() {
        path[t] = s;
        s = back[t * states + s] as usize;
    }

    // Fresh attacks per pitch (frames): a gap before them in that pitch's
    // notes, or a harder strike than the note they follow.
    let mut attacks: Vec<Vec<usize>> = vec![Vec::new(); pitches];
    {
        let mut by_pitch: Vec<Vec<&NoteEvent>> = vec![Vec::new(); pitches];
        for n in &cands {
            by_pitch[(n.pitch - LO) as usize].push(n);
        }
        for (p, list) in by_pitch.iter_mut().enumerate() {
            list.sort_by(|a, b| a.start.total_cmp(&b.start));
            let (mut prev_end, mut prev_vel) = (f64::MIN, 0.0);
            for n in list.iter() {
                let heard = struck.is_some_and(|a| a.iter().any(|x| x.pitch == n.pitch && (x.start - n.start).abs() <= 0.05));
                if n.start - prev_end >= GAP || n.velocity as f64 >= REATTACK * prev_vel || heard {
                    attacks[p].push((n.start * FPS) as usize);
                }
                prev_end = prev_end.max(n.end);
                prev_vel = n.velocity as f64;
            }
        }
    }

    // Runs of the path become notes, cut at fresh attacks; onsets snap to the
    // transcribed onset when one is within 3 frames.
    let mut out: Vec<NoteEvent> = Vec::new();
    let mut t = 0;
    while t < frames {
        let s = path[t];
        if s == rest {
            t += 1;
            continue;
        }
        let mut u = t;
        while u < frames && path[u] == s {
            u += 1;
        }
        let mut cuts: Vec<usize> = vec![t];
        cuts.extend(attacks[s].iter().copied().filter(|&o| o > t && o < u));
        cuts.dedup();
        for (k, &a) in cuts.iter().enumerate() {
            let b = cuts.get(k + 1).copied().unwrap_or(u);
            if b - a < MIN_FRAMES {
                continue;
            }
            let near = attacks[s].iter().copied().filter(|&o| o.abs_diff(a) <= 3).min_by_key(|&o| o.abs_diff(a));
            let pitch = LO + s as u8;
            let mut start = near.unwrap_or(a) as f64 / FPS;
            if k == 0 && near.is_none() {
                // The path often reaches a note late (it was still on the
                // last one's tail): start where the transcription struck it,
                // shortening the note before.
                let at = a as f64 / FPS;
                let struck_at = cands
                    .iter()
                    .filter(|n| n.pitch == pitch && n.start <= at && n.end >= at && n.start >= at - LOOK_BACK)
                    .map(|n| n.start)
                    .fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x))));
                if let Some(o) = struck_at {
                    start = o;
                    while let Some(last) = out.last_mut() {
                        if last.end <= start {
                            break;
                        }
                        if start - last.start < MIN_FRAMES as f64 / FPS {
                            out.pop();
                        } else {
                            last.end = start;
                            break;
                        }
                    }
                }
            }
            let velocity = cands
                .iter()
                .filter(|n| n.pitch == pitch && n.start < b as f64 / FPS && n.end > a as f64 / FPS)
                .map(|n| n.velocity)
                .max()
                .unwrap_or(80);
            out.push(NoteEvent { start, end: b as f64 / FPS, pitch, velocity });
        }
        t = u;
    }
    let pitches: Vec<u8> = out.iter().map(|n| n.pitch).collect();
    let keep: Vec<bool> = out
        .iter()
        .map(|n| {
            let mut near: Vec<u8> =
                out.iter().zip(&pitches).filter(|(m, _)| (m.start - n.start).abs() <= REGISTER_WINDOW).map(|(_, &p)| p).collect();
            near.sort_unstable();
            n.pitch + BELOW_MEDIAN >= near[near.len() / 2]
        })
        .collect();
    out.into_iter().zip(keep).filter(|(_, k)| *k).map(|(n, _)| n).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(start: f64, end: f64, pitch: u8, velocity: u8) -> NoteEvent {
        NoteEvent { start, end, pitch, velocity }
    }

    #[test]
    fn picks_the_tune_over_chords() {
        // A rising tune over sustained C major chords, plus a quiet overtone.
        let mut notes = vec![];
        for (k, p) in [72u8, 74, 76, 77, 79, 77, 76, 74].iter().enumerate() {
            let t = k as f64 * 0.5;
            notes.push(n(t, t + 0.45, *p, 100));
        }
        for bar in 0..2 {
            let t = bar as f64 * 2.0;
            for p in [48u8, 55, 60, 64] {
                notes.push(n(t, t + 1.9, p, 70));
            }
        }
        notes.push(n(1.0, 1.4, 96, 40));
        let m = extract(&notes);
        let pitches: Vec<u8> = m.iter().map(|x| x.pitch).collect();
        assert_eq!(pitches, vec![72, 74, 76, 77, 79, 77, 76, 74]);
        assert!((m[3].start - 1.5).abs() < 0.03);
    }

    #[test]
    fn a_late_path_starts_at_the_strike() {
        // A held G, then an A struck under its tail: the A starts at its own
        // onset, not where the path left the G.
        let notes = vec![n(0.0, 1.2, 67, 100), n(1.0, 2.0, 69, 90), n(1.0, 2.0, 57, 70)];
        let m = extract(&notes);
        let got: Vec<(u8, i64)> = m.iter().map(|x| (x.pitch, (x.start * 10.0).round() as i64)).collect();
        assert_eq!(got, vec![(67, 0), (69, 10)]);
        assert!(m[0].end <= m[1].start + 1e-9);
    }

    #[test]
    fn strikes_split_only_a_struck_melody() {
        // One long E heard as two fragments; a second transcription strikes
        // its second half. With no other evidence of striking it stays one
        // note; when the second transcription hears every onset, it splits.
        let notes = vec![n(0.0, 0.5, 64, 100), n(0.5, 1.0, 64, 95), n(1.0, 1.5, 67, 100), n(1.5, 2.0, 65, 100)];
        let some = vec![n(0.5, 0.9, 64, 80)];
        let all = vec![n(0.0, 0.4, 64, 80), n(0.5, 0.9, 64, 80), n(1.0, 1.4, 67, 80), n(1.5, 1.9, 65, 80)];
        assert_eq!(extract_with_attacks(&notes, Some(&some)).len(), 3);
        assert_eq!(extract_with_attacks(&notes, Some(&all)).len(), 4);
    }

    #[test]
    fn repeated_strikes_stay_separate_and_fragments_merge() {
        // Two struck Gs, then one long A heard as two fragments.
        let notes = vec![n(0.0, 0.45, 67, 100), n(0.5, 0.98, 67, 100), n(1.0, 1.6, 69, 100), n(1.6, 2.4, 69, 60)];
        let m = extract(&notes);
        let got: Vec<(u8, i64)> = m.iter().map(|x| (x.pitch, (x.start * 10.0).round() as i64)).collect();
        assert_eq!(got, vec![(67, 0), (67, 5), (69, 10)]);
    }
}
