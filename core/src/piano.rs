//! Audio to note events with a piano-specific model: the note model of Kong
//! et al., "High-resolution Piano Transcription with Pedals by Regressing
//! Onset and Offset Times" (ByteDance, 2020; weights CC BY 4.0, inference code
//! MIT, see `assets/NOTICE.md`), trained on MAESTRO. Runs on-device with ONNX
//! Runtime (feature `onnxruntime`) or `tract`.
//!
//! A port of `piano_transcription_inference`: the log-mel front end
//! (torchlibrosa's, with librosa's Slaney mel filters) is computed here; the
//! ONNX graph (`tools/export_kong.py`) takes it and returns onset and offset
//! regressions, frame activations and velocities at 100 frames a second; the
//! regression post-processor turns those into notes with sub-frame timing.

use std::sync::Arc;

use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;
use tract_onnx::prelude::*;

use crate::audio::{resample, Audio};
use crate::transcribe::NoteEvent;
use crate::Error;

const MODEL: &[u8] = include_bytes!("../assets/kong_note.onnx");

pub const SAMPLE_RATE: u32 = 16_000;
const N_FFT: usize = 2048;
const HOP: usize = 160; // 100 frames a second
const N_MELS: usize = 229;
const FMIN: f64 = 30.0;
const FMAX: f64 = 8000.0;
const SEGMENT: usize = 160_000; // 10 s
const SEGMENT_FRAMES: usize = SEGMENT / HOP + 1; // 1001 (centered frames)
const KEYS: usize = 88;
const MIDI_OFFSET: u8 = 21;
const FPS: f64 = 100.0;

/// Frames of context kept on each inner side of a segment (1 s).
pub const MARGIN: usize = 100;

const ONSET_THRESHOLD: f32 = 0.3;
const OFFSET_THRESHOLD: f32 = 0.3;
const FRAME_THRESHOLD: f32 = 0.1;
const VELOCITY_SCALE: f32 = 128.0;

type Plan = Arc<TypedRunnableModel>;

fn rt<E: std::fmt::Display>(e: E) -> Error {
    Error::Model(e.to_string())
}

/// The runtime that runs the model.
enum Engine {
    /// ONNX Runtime: one session, its threads splitting each segment.
    #[cfg(feature = "onnxruntime")]
    Ort(std::sync::Mutex<ort::session::Session>),
    /// tract: segments run side by side, one per core.
    Tract(Plan),
}

#[cfg(feature = "onnxruntime")]
fn ort_session() -> Result<ort::session::Session, Error> {
    use ort::session::builder::{AutoDevicePolicy, GraphOptimizationLevel};
    use std::sync::Mutex;
    // ONNX Runtime allows one environment a process; keep it for good.
    static ENVIRONMENT: Mutex<Option<ort::environment::Environment>> = Mutex::new(None);
    let env = {
        let mut env = ENVIRONMENT.lock().unwrap_or_else(|e| e.into_inner());
        if env.is_none() {
            *env = Some(ort::init().with_name("clara").build().map_err(rt)?);
        }
        env.clone().unwrap()
    };
    // The CPU only: on macOS the default policy would add CoreML, whose
    // numbers differ from those the port was checked against.
    ort::session::Session::builder(&env)
        .map_err(rt)?
        .with_auto_device(AutoDevicePolicy::PreferCPU)
        .map_err(rt)?
        .with_optimization_level(GraphOptimizationLevel::All)
        .map_err(rt)?
        .commit_from_memory(MODEL)
        .map_err(rt)
}

// ------------------------------------------------------------ front end

fn hz_to_mel(f: f64) -> f64 {
    // Slaney: linear below 1 kHz, logarithmic above.
    let f_sp = 200.0 / 3.0;
    let min_log_hz = 1000.0;
    let min_log_mel = min_log_hz / f_sp;
    let logstep = 6.4f64.ln() / 27.0;
    if f >= min_log_hz { min_log_mel + (f / min_log_hz).ln() / logstep } else { f / f_sp }
}

fn mel_to_hz(m: f64) -> f64 {
    let f_sp = 200.0 / 3.0;
    let min_log_hz = 1000.0;
    let min_log_mel = min_log_hz / f_sp;
    let logstep = 6.4f64.ln() / 27.0;
    if m >= min_log_mel { min_log_hz * (logstep * (m - min_log_mel)).exp() } else { f_sp * m }
}

/// `librosa.filters.mel(sr=16000, n_fft=2048, n_mels=229, fmin=30, fmax=8000)`
/// (Slaney scale and area normalization): `N_MELS` rows of `N_FFT/2+1`.
fn mel_filters() -> Vec<Vec<f32>> {
    let n_bins = N_FFT / 2 + 1;
    let fft_freqs: Vec<f64> = (0..n_bins).map(|i| i as f64 * SAMPLE_RATE as f64 / N_FFT as f64).collect();
    let (lo, hi) = (hz_to_mel(FMIN), hz_to_mel(FMAX));
    let mel_f: Vec<f64> = (0..N_MELS + 2).map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (N_MELS + 1) as f64)).collect();
    (0..N_MELS)
        .map(|i| {
            let enorm = 2.0 / (mel_f[i + 2] - mel_f[i]);
            fft_freqs
                .iter()
                .map(|&f| {
                    let lower = (f - mel_f[i]) / (mel_f[i + 1] - mel_f[i]);
                    let upper = (mel_f[i + 2] - f) / (mel_f[i + 2] - mel_f[i + 1]);
                    (lower.min(upper).max(0.0) * enorm) as f32
                })
                .collect()
        })
        .collect()
}

/// The log-mel spectrogram of one segment, `SEGMENT_FRAMES × N_MELS`, as
/// torchlibrosa computes it: centered frames (reflect padding), a periodic
/// Hann window, power spectrum, mel filters, `10·log10(max(x, 1e-10))`.
pub struct FrontEnd {
    fft: Arc<dyn rustfft::Fft<f32>>,
    window: Vec<f32>,
    /// Per mel band: the first FFT bin it covers and its weights from there.
    filters: Vec<(usize, Vec<f32>)>,
}

impl FrontEnd {
    pub fn new() -> Self {
        let window = (0..N_FFT).map(|n| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / N_FFT as f64).cos()) as f32).collect();
        let filters = mel_filters()
            .into_iter()
            .map(|row| {
                let first = row.iter().position(|&w| w > 0.0).unwrap_or(0);
                let last = row.iter().rposition(|&w| w > 0.0).unwrap_or(0);
                (first, row[first..=last.max(first)].to_vec())
            })
            .collect();
        FrontEnd { fft: FftPlanner::new().plan_fft_forward(N_FFT), window, filters }
    }

    pub fn logmel(&self, segment: &[f32]) -> Vec<f32> {
        assert_eq!(segment.len(), SEGMENT);
        let pad = N_FFT / 2;
        // Reflect padding: x[pad], ..., x[1], x[0..], x[n-2], ...
        let at = |i: isize| -> f32 {
            let n = SEGMENT as isize;
            let j = if i < 0 { -i } else if i >= n { 2 * (n - 1) - i } else { i };
            segment[j as usize]
        };
        let mut out = vec![0.0f32; SEGMENT_FRAMES * N_MELS];
        let mut buf = vec![Complex32::new(0.0, 0.0); N_FFT];
        let mut power = vec![0.0f32; N_FFT / 2 + 1];
        for t in 0..SEGMENT_FRAMES {
            let start = (t * HOP) as isize - pad as isize;
            for (k, b) in buf.iter_mut().enumerate() {
                *b = Complex32::new(at(start + k as isize) * self.window[k], 0.0);
            }
            self.fft.process(&mut buf);
            for (p, b) in power.iter_mut().zip(&buf) {
                *p = b.norm_sqr();
            }
            for (m, (first, w)) in self.filters.iter().enumerate() {
                let e: f32 = w.iter().zip(&power[*first..]).map(|(a, b)| a * b).sum();
                out[t * N_MELS + m] = 10.0 * e.max(1e-10).log10();
            }
        }
        out
    }
}

impl Default for FrontEnd {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------- model

/// The model's outputs over a recording, frame-major (`frames × 88`).
pub struct Outputs {
    pub frames: usize,
    pub onset: Vec<f32>,
    pub offset: Vec<f32>,
    pub frame: Vec<f32>,
    pub velocity: Vec<f32>,
}

pub struct PianoTranscriber {
    engine: Engine,
    front: FrontEnd,
}

impl PianoTranscriber {
    /// Loads the model on ONNX Runtime when the `onnxruntime` feature is on,
    /// else on tract.
    pub fn new() -> Result<Self, Error> {
        #[cfg(feature = "onnxruntime")]
        return Ok(PianoTranscriber { engine: Engine::Ort(std::sync::Mutex::new(ort_session()?)), front: FrontEnd::new() });
        #[cfg(not(feature = "onnxruntime"))]
        Self::with_tract()
    }

    /// Loads the model on tract (pure Rust, slower).
    pub fn with_tract() -> Result<Self, Error> {
        let plan = tract_onnx::onnx()
            .model_for_read(&mut std::io::Cursor::new(MODEL))
            .and_then(|m| m.with_input_fact(0, f32::fact([1, SEGMENT_FRAMES, N_MELS]).into()))
            .and_then(|m| m.into_optimized())
            .and_then(|m| m.into_runnable())
            .map_err(|e| Error::Model(e.to_string()))?;
        Ok(PianoTranscriber { engine: Engine::Tract(plan), front: FrontEnd::new() })
    }

    /// One segment's outputs: (onset, offset, frame, velocity), each
    /// `SEGMENT_FRAMES × 88`.
    pub fn run_segment(&self, logmel: Vec<f32>) -> Result<[Vec<f32>; 4], Error> {
        let plan = match &self.engine {
            #[cfg(feature = "onnxruntime")]
            Engine::Ort(session) => {
                let input = ort::value::Tensor::from_array(([1usize, SEGMENT_FRAMES, N_MELS], logmel)).map_err(rt)?;
                let mut session = session.lock().unwrap_or_else(|e| e.into_inner());
                let out = session.run(ort::inputs!["logmel" => input]).map_err(rt)?;
                let take = |name: &str| -> Result<Vec<f32>, Error> {
                    let (_, v) = out[name].try_extract_tensor::<f32>().map_err(rt)?;
                    Ok(v.to_vec())
                };
                return Ok([take("reg_onset")?, take("reg_offset")?, take("frame")?, take("velocity")?]);
            }
            Engine::Tract(plan) => plan,
        };
        let input = tract_ndarray::Array3::from_shape_vec((1, SEGMENT_FRAMES, N_MELS), logmel)
            .map_err(|e| Error::Model(e.to_string()))?;
        let out = plan.run(tvec!(input.into_tensor().into())).map_err(|e| Error::Model(e.to_string()))?;
        let take = |i: usize| -> Result<Vec<f32>, Error> {
            let view = out[i].to_plain_array_view::<f32>().map_err(|e| Error::Model(e.to_string()))?;
            Ok(view.iter().copied().collect())
        };
        Ok([take(0)?, take(1)?, take(2)?, take(3)?])
    }

    /// Runs the model over the recording in 10 s segments, on every core,
    /// and stitches them together keeping `margin` frames of context on each
    /// inner side (the reference keeps 250, overlapping segments by half;
    /// [`MARGIN`] does as well with far less overlap). `progress` gets a
    /// fraction in 0..=1 per segment.
    pub fn outputs_with_margin(&self, audio: &Audio, margin: usize, progress: impl FnMut(f32) + Send) -> Result<Outputs, Error> {
        let audio = resample(audio, SAMPLE_RATE);
        let len = audio.samples.len().max(1);
        let per = SEGMENT_FRAMES - 1; // 1000 frames kept per segment at most
        let hop = (per - 2 * margin) * HOP;
        let n = if len <= SEGMENT { 1 } else { (len - SEGMENT).div_ceil(hop) + 1 };
        let padded_len = (n - 1) * hop + SEGMENT;
        let mut x = audio.samples.clone();
        x.resize(padded_len, 0.0);
        let starts: Vec<usize> = (0..n).map(|i| i * hop).collect();

        // tract runs a segment on one core: run one per core. ONNX Runtime
        // spreads each segment over the cores itself.
        let threads = match self.engine {
            Engine::Tract(_) => std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 8).min(n),
            #[cfg(feature = "onnxruntime")]
            Engine::Ort(_) => 1,
        };
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done = std::sync::Mutex::new((0usize, progress));
        let results: Vec<std::sync::Mutex<Option<Result<[Vec<f32>; 4], Error>>>> = (0..n).map(|_| std::sync::Mutex::new(None)).collect();
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    let seg = &x[starts[i]..starts[i] + SEGMENT];
                    let r = self.run_segment(self.front.logmel(seg));
                    *results[i].lock().unwrap() = Some(r);
                    let mut d = done.lock().unwrap();
                    d.0 += 1;
                    let fraction = d.0 as f32 / n as f32;
                    (d.1)(fraction);
                });
            }
        });
        let segments: Vec<[Vec<f32>; 4]> =
            results.into_iter().map(|m| m.into_inner().unwrap().expect("every segment ran")).collect::<Result<_, _>>()?;

        // Stitch: with one segment keep all its frames; else drop each
        // segment's extra last frame and its context margins, except at the
        // recording's two ends.
        let mut out = Outputs { frames: 0, onset: Vec::new(), offset: Vec::new(), frame: Vec::new(), velocity: Vec::new() };
        for (i, seg) in segments.iter().enumerate() {
            let (a, b) = if n == 1 {
                (0, SEGMENT_FRAMES)
            } else if i == 0 {
                (0, per - margin)
            } else if i == n - 1 {
                (margin, per)
            } else {
                (margin, per - margin)
            };
            for (dst, src) in [&mut out.onset, &mut out.offset, &mut out.frame, &mut out.velocity].into_iter().zip(seg) {
                dst.extend_from_slice(&src[a * KEYS..b * KEYS]);
            }
            out.frames += b - a;
        }
        Ok(out)
    }

    pub fn outputs(&self, audio: &Audio, progress: impl FnMut(f32) + Send) -> Result<Outputs, Error> {
        self.outputs_with_margin(audio, MARGIN, progress)
    }

    /// Transcribes a recording of a piano.
    pub fn transcribe(&self, audio: &Audio, progress: impl FnMut(f32) + Send) -> Result<Vec<NoteEvent>, Error> {
        let out = self.outputs(audio, progress)?;
        let mut notes = notes_from_outputs(&out);
        let end = audio.duration();
        notes.retain(|n| n.start < end);
        for n in notes.iter_mut() {
            n.end = n.end.min(end).max(n.start + 0.01);
        }
        Ok(notes)
    }
}

// --------------------------------------------------------- post-process

/// Peaks of a regression curve: frames where it exceeds `threshold` and
/// rises for `neighbour` frames before and falls for as many after, with the
/// sub-frame shift of the true peak (Kong et al., section III-D).
fn peaks(x: &[f32], threshold: f32, neighbour: usize) -> (Vec<bool>, Vec<f32>) {
    let n = x.len();
    let mut hit = vec![false; n];
    let mut shift = vec![0.0f32; n];
    if n <= 2 * neighbour {
        return (hit, shift);
    }
    for i in neighbour..n - neighbour {
        if x[i] <= threshold {
            continue;
        }
        let monotonic = (0..neighbour).all(|k| x[i - k] >= x[i - k - 1] && x[i + k] >= x[i + k + 1]);
        if !monotonic {
            continue;
        }
        hit[i] = true;
        shift[i] = if x[i - 1] > x[i + 1] {
            (x[i + 1] - x[i - 1]) / (x[i] - x[i + 1]) / 2.0
        } else {
            (x[i + 1] - x[i - 1]) / (x[i] - x[i - 1]) / 2.0
        };
        if !shift[i].is_finite() {
            shift[i] = 0.0;
        }
    }
    (hit, shift)
}

/// `note_detection_with_onset_offset_regress`, per key: a note starts at an
/// onset peak and ends at the next onset, or at the offset peak or where the
/// frame activation fades, whichever the reference picks, or after 6 s.
pub fn notes_from_outputs(out: &Outputs) -> Vec<NoteEvent> {
    let column = |v: &[f32], k: usize| -> Vec<f32> { (0..out.frames).map(|t| v[t * KEYS + k]).collect() };
    let mut notes = Vec::new();
    for k in 0..KEYS {
        let (onset, onset_shift) = peaks(&column(&out.onset, k), ONSET_THRESHOLD, 2);
        let (offset, offset_shift) = peaks(&column(&out.offset, k), OFFSET_THRESHOLD, 4);
        let frame = column(&out.frame, k);
        let velocity = column(&out.velocity, k);
        let mut push = |bgn: usize, fin: usize, off_shift: f32| {
            let start = (bgn as f64 + onset_shift[bgn] as f64) / FPS;
            let end = (fin as f64 + off_shift as f64) / FPS;
            let v = (velocity[bgn] * VELOCITY_SCALE) as i32;
            notes.push(NoteEvent { start, end: end.max(start + 0.01), pitch: MIDI_OFFSET + k as u8, velocity: v.clamp(1, 127) as u8 });
        };
        let mut bgn: Option<usize> = None;
        let mut frame_gone: Option<usize> = None;
        let mut offset_at: Option<usize> = None;
        let last = out.frames.saturating_sub(1);
        for i in 0..out.frames {
            if onset[i] {
                if let Some(b) = bgn {
                    // Another onset while the note sounds: a repeated note.
                    push(b, i.saturating_sub(1), 0.0);
                    frame_gone = None;
                    offset_at = None;
                }
                bgn = Some(i);
            }
            let Some(b) = bgn else { continue };
            if i <= b {
                continue;
            }
            if frame[i] <= FRAME_THRESHOLD && frame_gone.is_none() {
                frame_gone = Some(i);
            }
            if offset[i] && offset_at.is_none() {
                offset_at = Some(i);
            }
            if let Some(gone) = frame_gone {
                let fin = match offset_at {
                    Some(o) if o - b > gone.saturating_sub(o) => o,
                    _ => gone,
                };
                push(b, fin, offset_shift[fin]);
                bgn = None;
                frame_gone = None;
                offset_at = None;
            } else if i - b >= 600 || i == last {
                push(b, i, offset_shift[i]);
                bgn = None;
                frame_gone = None;
                offset_at = None;
            }
        }
    }
    notes.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.pitch.cmp(&b.pitch)));
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mel_scale_round_trips() {
        for f in [30.0, 440.0, 1000.0, 4000.0, 8000.0] {
            assert!((mel_to_hz(hz_to_mel(f)) - f).abs() < 1e-6);
        }
        let filters = mel_filters();
        assert_eq!(filters.len(), N_MELS);
        assert!(filters.iter().all(|row| row.iter().any(|&w| w > 0.0)));
    }

    #[test]
    fn regression_peaks_have_subframe_shifts() {
        let x = [0.0, 0.0, 0.15, 0.30, 0.40, 0.35, 0.20, 0.05, 0.0, 0.0];
        let (hit, shift) = peaks(&x, 0.3, 2);
        assert_eq!(hit.iter().position(|&h| h), Some(4));
        assert!(shift[4] > 0.0 && shift[4] < 0.5, "{}", shift[4]);
    }

    #[test]
    fn notes_from_a_synthetic_posteriorgram() {
        // One key: an onset peak at frame 10, sounding until frame 40.
        let frames = 80;
        let mut out = Outputs { frames, onset: vec![0.0; frames * KEYS], offset: vec![0.0; frames * KEYS], frame: vec![0.0; frames * KEYS], velocity: vec![0.0; frames * KEYS] };
        let k = 39; // C4
        for (t, v) in [(8, 0.2), (9, 0.5), (10, 0.9), (11, 0.5), (12, 0.2)] {
            out.onset[t * KEYS + k] = v;
        }
        for t in 10..40 {
            out.frame[t * KEYS + k] = 0.9;
        }
        out.velocity[10 * KEYS + k] = 0.5;
        let notes = notes_from_outputs(&out);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].pitch, 60);
        assert!((notes[0].start - 0.10).abs() < 0.005 && (notes[0].end - 0.40).abs() < 0.005, "{:?}", notes[0]);
        assert_eq!(notes[0].velocity, 64);
    }
}
