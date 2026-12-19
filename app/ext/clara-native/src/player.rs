//! Playing the synthesized score on the default output device with `cpal`
//! (the pattern Anna uses), with a position the UI polls for the cursor.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};

/// Samples of the current score at [`clara_core::synth::SAMPLE_RATE`].
static SAMPLES: Mutex<Option<Arc<Vec<f32>>>> = Mutex::new(None);
/// Playback position in seconds, as f64 bits.
static POSITION: AtomicU64 = AtomicU64::new(0);
static PLAYING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
/// Bumped on every play, so an old playback thread knows it was replaced.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn set_samples(samples: Option<Vec<f32>>) {
    stop();
    *SAMPLES.lock().unwrap() = samples.map(Arc::new);
}

pub fn has_samples() -> bool {
    SAMPLES.lock().unwrap().is_some()
}

pub fn position() -> f64 {
    f64::from_bits(POSITION.load(Ordering::Relaxed))
}

pub fn playing() -> bool {
    PLAYING.load(Ordering::Relaxed)
}

pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

/// Start playing from `from` seconds on a thread of its own.
pub fn play(from: f64) -> Result<(), String> {
    let samples = SAMPLES.lock().unwrap().clone().ok_or("Nothing to play yet.")?;
    start(samples, from, true)
}

/// Play a short sound (a note being edited), leaving the score's samples
/// and playback position as they are.
pub fn audition(samples: Vec<f32>) -> Result<(), String> {
    start(Arc::new(samples), 0.0, false)
}

fn start(samples: Arc<Vec<f32>>, from: f64, track: bool) -> Result<(), String> {
    stop();
    let generation = GENERATION.load(Ordering::SeqCst);
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("No speaker or headphones were found.")?;
    let supported = device.default_output_config().map_err(|e| format!("The speaker cannot play: {e}"))?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.config();
    STOP.store(false, Ordering::SeqCst);
    if track {
        POSITION.store(from.max(0.0).to_bits(), Ordering::Relaxed);
        PLAYING.store(true, Ordering::SeqCst);
    }
    let played = Arc::new(AtomicU64::new(0f64.to_bits()));
    let heard = played.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let stream = match format {
            SampleFormat::F32 => output_stream::<f32>(&device, &config, samples.clone(), from, heard.clone()),
            SampleFormat::I16 => output_stream::<i16>(&device, &config, samples.clone(), from, heard.clone()),
            SampleFormat::U16 => output_stream::<u16>(&device, &config, samples.clone(), from, heard.clone()),
            SampleFormat::I32 => output_stream::<i32>(&device, &config, samples.clone(), from, heard.clone()),
            SampleFormat::F64 => output_stream::<f64>(&device, &config, samples.clone(), from, heard.clone()),
            other => Err(format!("The speaker's sample format ({other}) is not supported.")),
        };
        let stream = match stream.and_then(|s| s.play().map(|_| s).map_err(|e| format!("The speaker did not start: {e}"))) {
            Ok(s) => {
                let _ = tx.send(Ok(()));
                s
            }
            Err(e) => {
                if track {
                    PLAYING.store(false, Ordering::SeqCst);
                }
                let _ = tx.send(Err(e));
                return;
            }
        };
        let total = samples.len() as f64 / clara_core::synth::SAMPLE_RATE as f64;
        let at = || f64::from_bits(played.load(Ordering::Relaxed));
        while !STOP.load(Ordering::Relaxed) && at() < total && GENERATION.load(Ordering::SeqCst) == generation {
            if track {
                POSITION.store(at().to_bits(), Ordering::Relaxed);
            }
            thread::sleep(Duration::from_millis(15));
        }
        drop(stream);
        if track && GENERATION.load(Ordering::SeqCst) == generation {
            PLAYING.store(false, Ordering::SeqCst);
        }
    });
    rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "The speaker did not answer.".to_string())?
}

fn output_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    samples: Arc<Vec<f32>>,
    from: f64,
    played: Arc<AtomicU64>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels.max(1) as usize;
    let device_rate = config.sample_rate.0 as f64;
    let source_rate = clara_core::synth::SAMPLE_RATE as f64;
    let step = source_rate / device_rate;
    let mut at = from * source_rate;
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                for frame in data.chunks_mut(channels) {
                    // Linear interpolation from the synth's rate to the device's.
                    let i = at as usize;
                    let frac = (at - i as f64) as f32;
                    let a = samples.get(i).copied().unwrap_or(0.0);
                    let b = samples.get(i + 1).copied().unwrap_or(0.0);
                    let v = a + (b - a) * frac;
                    at += step;
                    for out in frame.iter_mut() {
                        *out = T::from_sample(v);
                    }
                }
                played.store((at / source_rate).to_bits(), Ordering::Relaxed);
            },
            |e| eprintln!("clara: speaker error: {e}"),
            None,
        )
        .map_err(|e| format!("The speaker cannot play: {e}"))
}
