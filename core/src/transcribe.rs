//! Audio to note events with the Basic Pitch model (Spotify, Apache-2.0),
//! run on-device with the pure-Rust `tract` ONNX runtime.
//!
//! This is a port of `basic_pitch.inference.run_inference` and
//! `basic_pitch.note_creation.output_to_notes_polyphonic` (pitch bends left out).

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use serde::Serialize;
use tract_onnx::prelude::*;

use crate::audio::{resample, Audio};
use crate::Error;

const MODEL: &[u8] = include_bytes!("../assets/basic_pitch_nmp.onnx");

pub const SAMPLE_RATE: u32 = 22_050;
const FFT_HOP: usize = 256;
const ANNOT_N_FRAMES: usize = 172; // 86 fps * 2 s
const AUDIO_N_SAMPLES: usize = 22_050 * 2 - FFT_HOP; // 43844
const N_OVERLAPPING_FRAMES: usize = 30;
const OVERLAP_LEN: usize = N_OVERLAPPING_FRAMES * FFT_HOP;
const HOP_SIZE: usize = AUDIO_N_SAMPLES - OVERLAP_LEN;
const N_PITCHES: usize = 88;
const MIDI_OFFSET: u8 = 21;
const MAGIC_ALIGNMENT_OFFSET: f64 = 0.0018;
const ENERGY_TOL: usize = 11;

/// A transcribed note, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct NoteEvent {
    pub start: f64,
    pub end: f64,
    /// MIDI note number, 21 (A0) to 108 (C8).
    pub pitch: u8,
    /// 1 to 127.
    pub velocity: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct Settings {
    /// Minimum onset activation for a note to start (0..1). Default 0.5.
    pub onset_threshold: f32,
    /// Minimum frame activation for a note to continue (0..1). Default 0.3.
    pub frame_threshold: f32,
    /// Notes shorter than this are dropped. Default 127.7 ms.
    pub min_note_ms: f32,
    /// Use the "melodia trick" to recover notes without a clear onset.
    pub melodia_trick: bool,
    /// Lowest and highest MIDI pitch to keep.
    pub min_pitch: u8,
    pub max_pitch: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            onset_threshold: 0.5,
            frame_threshold: 0.3,
            min_note_ms: 127.7,
            melodia_trick: true,
            min_pitch: 21,
            max_pitch: 108,
        }
    }
}

/// Frame-wise model output, `n_frames x 88`, row major.
pub struct Posteriorgram {
    pub n_frames: usize,
    pub note: Vec<f32>,
    pub onset: Vec<f32>,
}

type Plan = Arc<TypedRunnableModel>;

pub struct Transcriber {
    plan: Plan,
}

impl Transcriber {
    pub fn new() -> Result<Self, Error> {
        let plan = tract_onnx::onnx()
            .model_for_read(&mut std::io::Cursor::new(MODEL))
            .and_then(|m| m.with_input_fact(0, f32::fact([1, AUDIO_N_SAMPLES, 1]).into()))
            .and_then(|m| m.into_optimized())
            .and_then(|m| m.into_runnable())
            .map_err(|e| Error::Model(e.to_string()))?;
        Ok(Transcriber { plan })
    }

    /// Run the model over the whole recording. `progress` is called with a
    /// fraction in 0..=1 after each 2 s window.
    pub fn posteriorgram(
        &self,
        audio: &Audio,
        mut progress: impl FnMut(f32),
    ) -> Result<Posteriorgram, Error> {
        let audio = resample(audio, SAMPLE_RATE);
        let original_len = audio.samples.len();
        let mut padded = vec![0.0f32; OVERLAP_LEN / 2];
        padded.extend_from_slice(&audio.samples);

        let n_windows = padded.len().div_ceil(HOP_SIZE).max(1);
        let n_olap = N_OVERLAPPING_FRAMES / 2;
        let kept_per_window = ANNOT_N_FRAMES - 2 * n_olap;
        let mut note = Vec::with_capacity(n_windows * kept_per_window * N_PITCHES);
        let mut onset = Vec::with_capacity(note.capacity());
        let mut window = vec![0.0f32; AUDIO_N_SAMPLES];
        for w in 0..n_windows {
            let start = w * HOP_SIZE;
            window.fill(0.0);
            let end = (start + AUDIO_N_SAMPLES).min(padded.len());
            if start < end {
                window[..end - start].copy_from_slice(&padded[start..end]);
            }
            let input: Tensor =
                tract_ndarray::Array3::from_shape_vec((1, AUDIO_N_SAMPLES, 1), window.clone())
                    .map_err(|e| Error::Model(e.to_string()))?
                    .into();
            let outputs = self
                .plan
                .run(tvec!(input.into()))
                .map_err(|e| Error::Model(e.to_string()))?;
            // Graph outputs are, in order: onset (88), note (88), contour (264).
            let onset_out = outputs[0].to_plain_array_view::<f32>().map_err(|e| Error::Model(e.to_string()))?;
            let note_out = outputs[1].to_plain_array_view::<f32>().map_err(|e| Error::Model(e.to_string()))?;
            for f in n_olap..ANNOT_N_FRAMES - n_olap {
                for p in 0..N_PITCHES {
                    note.push(note_out[[0, f, p]]);
                    onset.push(onset_out[[0, f, p]]);
                }
            }
            progress((w + 1) as f32 / n_windows as f32);
        }
        // Trim to the number of frames the original audio covers.
        let n_expected = ((original_len as f64 / HOP_SIZE as f64) * kept_per_window as f64) as usize;
        let n_frames = n_expected.min(note.len() / N_PITCHES);
        note.truncate(n_frames * N_PITCHES);
        onset.truncate(n_frames * N_PITCHES);
        Ok(Posteriorgram { n_frames, note, onset })
    }

    pub fn transcribe(
        &self,
        audio: &Audio,
        settings: &Settings,
        progress: impl FnMut(f32),
    ) -> Result<Vec<NoteEvent>, Error> {
        let pg = self.posteriorgram(audio, progress)?;
        Ok(notes_from_posteriorgram(&pg, settings))
    }
}

fn frame_time(frame: usize) -> f64 {
    let original = frame as f64 * FFT_HOP as f64 / SAMPLE_RATE as f64;
    let window_number = (frame / ANNOT_N_FRAMES) as f64;
    let window_offset = (FFT_HOP as f64 / SAMPLE_RATE as f64)
        * (ANNOT_N_FRAMES as f64 - AUDIO_N_SAMPLES as f64 / FFT_HOP as f64)
        + MAGIC_ALIGNMENT_OFFSET;
    original - window_offset * window_number
}

#[derive(PartialEq)]
struct Peak(f32, usize);
impl Eq for Peak {}
impl PartialOrd for Peak {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Peak {
    fn cmp(&self, other: &Self) -> Ordering {
        // Highest value first; among equal values the lowest index first,
        // like numpy's argmax.
        self.0.total_cmp(&other.0).then_with(|| other.1.cmp(&self.1))
    }
}

/// Decode the posteriorgram into notes (Basic Pitch's polyphonic decoder).
pub fn notes_from_posteriorgram(pg: &Posteriorgram, s: &Settings) -> Vec<NoteEvent> {
    let n = pg.n_frames;
    if n < 3 {
        return Vec::new();
    }
    let idx = |t: usize, p: usize| t * N_PITCHES + p;
    let mut frames = pg.note.clone();
    let mut onsets = pg.onset.clone();

    // Constrain the pitch range.
    let lo = s.min_pitch.saturating_sub(MIDI_OFFSET) as usize;
    let hi = (s.max_pitch.saturating_sub(MIDI_OFFSET) as usize + 1).min(N_PITCHES);
    for t in 0..n {
        for p in (0..lo).chain(hi..N_PITCHES) {
            frames[idx(t, p)] = 0.0;
            onsets[idx(t, p)] = 0.0;
        }
    }

    // Infer extra onsets from sharp rises in frame activation (n_diff = 2).
    let mut diff = vec![0.0f32; n * N_PITCHES];
    let mut max_diff = 0.0f32;
    for t in 2..n {
        for p in 0..N_PITCHES {
            let d1 = frames[idx(t, p)] - frames[idx(t - 1, p)];
            let d2 = frames[idx(t, p)] - frames[idx(t - 2, p)];
            let d = d1.min(d2).max(0.0);
            diff[idx(t, p)] = d;
            max_diff = max_diff.max(d);
        }
    }
    let max_onset = onsets.iter().cloned().fold(0.0f32, f32::max);
    if max_diff > 0.0 {
        let scale = max_onset / max_diff;
        for (o, d) in onsets.iter_mut().zip(&diff) {
            *o = o.max(d * scale);
        }
    }

    // Onset peaks over time, at or above the threshold, latest first.
    let mut peaks: Vec<(usize, usize)> = Vec::new();
    for t in 1..n - 1 {
        for p in 0..N_PITCHES {
            let v = onsets[idx(t, p)];
            if v >= s.onset_threshold && v > onsets[idx(t - 1, p)] && v > onsets[idx(t + 1, p)] {
                peaks.push((t, p));
            }
        }
    }
    peaks.reverse();

    let min_len = (s.min_note_ms / 1000.0 * (SAMPLE_RATE as f32 / FFT_HOP as f32)).round() as usize;
    let mut remaining = frames.clone();
    let mut notes: Vec<(usize, usize, usize, f32)> = Vec::new();
    let mean = |a: usize, b: usize, p: usize| -> f32 {
        let sum: f32 = (a..b).map(|t| frames[idx(t, p)]).sum();
        sum / (b - a).max(1) as f32
    };

    for &(start, p) in &peaks {
        if start >= n - 1 {
            continue;
        }
        let mut i = start + 1;
        let mut k = 0;
        while i < n - 1 && k < ENERGY_TOL {
            if remaining[idx(i, p)] < s.frame_threshold {
                k += 1;
            } else {
                k = 0;
            }
            i += 1;
        }
        i -= k;
        if i - start <= min_len {
            continue;
        }
        for t in start..i {
            remaining[idx(t, p)] = 0.0;
            if p + 1 < N_PITCHES {
                remaining[idx(t, p + 1)] = 0.0;
            }
            if p > 0 {
                remaining[idx(t, p - 1)] = 0.0;
            }
        }
        notes.push((start, i, p, mean(start, i, p)));
    }

    if s.melodia_trick {
        let mut heap: BinaryHeap<Peak> = remaining
            .iter()
            .enumerate()
            .filter(|(_, v)| **v > s.frame_threshold)
            .map(|(i, v)| Peak(*v, i))
            .collect();
        while let Some(Peak(v, flat)) = heap.pop() {
            if remaining[flat] != v || v <= s.frame_threshold {
                continue; // stale entry: this cell was cleared since
            }
            let (i_mid, p) = (flat / N_PITCHES, flat % N_PITCHES);
            remaining[flat] = 0.0;
            let clear = |remaining: &mut Vec<f32>, t: usize| {
                remaining[idx(t, p)] = 0.0;
                if p + 1 < N_PITCHES {
                    remaining[idx(t, p + 1)] = 0.0;
                }
                if p > 0 {
                    remaining[idx(t, p - 1)] = 0.0;
                }
            };
            // Forward.
            let mut i = i_mid + 1;
            let mut k = 0;
            while i < n - 1 && k < ENERGY_TOL {
                if remaining[idx(i, p)] < s.frame_threshold {
                    k += 1;
                } else {
                    k = 0;
                }
                clear(&mut remaining, i);
                i += 1;
            }
            let i_end = i - 1 - k;
            // Backward.
            let mut i = i_mid as isize - 1;
            let mut k = 0isize;
            while i > 0 && k < ENERGY_TOL as isize {
                if remaining[idx(i as usize, p)] < s.frame_threshold {
                    k += 1;
                } else {
                    k = 0;
                }
                clear(&mut remaining, i as usize);
                i -= 1;
            }
            let i_start = (i + 1 + k).max(0) as usize;
            if i_end <= i_start || i_end - i_start <= min_len {
                continue;
            }
            notes.push((i_start, i_end, p, mean(i_start, i_end, p)));
        }
    }

    let mut events: Vec<NoteEvent> = notes
        .into_iter()
        .map(|(a, b, p, amp)| NoteEvent {
            start: frame_time(a).max(0.0),
            end: frame_time(b).max(0.0),
            pitch: p as u8 + MIDI_OFFSET,
            velocity: ((amp * 127.0).round() as i32).clamp(1, 127) as u8,
        })
        .collect();
    events.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.pitch.cmp(&b.pitch)));
    events
}
