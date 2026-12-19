//! Decoding audio (or the audio track of a video) to mono `f32`, and resampling.

use std::io::Cursor;

use symphonia::core::audio::sample::Sample;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::Error;

/// Mono audio at a known sample rate.
#[derive(Debug, Clone)]
pub struct Audio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

impl Audio {
    pub fn duration(&self) -> f64 {
        self.samples.len() as f64 / self.sample_rate as f64
    }
}

/// Decode a whole audio or video file held in memory. `extension` (such as
/// `"mp4"`) helps the probe but is optional: the format is read from the bytes.
pub fn decode(bytes: Vec<u8>, extension: Option<&str>) -> Result<Audio, Error> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = extension {
        hint.with_extension(ext.trim_start_matches('.'));
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| Error::Decode(format!("unsupported or unrecognised file: {e}")))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| Error::Decode("the file has no audio track".into()))?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| Error::Decode("the audio track has no codec parameters".into()))?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| Error::Decode(format!("this audio codec is not supported: {e}")))?;
    let track_id = track.id;

    let mut mono: Vec<f32> = Vec::new();
    let mut interleaved: Vec<f32> = Vec::new();
    let mut sample_rate = 0u32;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::IoError(_)) => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(Error::Decode(e.to_string())),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let spec = buf.spec();
                sample_rate = spec.rate();
                let channels = spec.channels().count().max(1);
                interleaved.resize(buf.samples_interleaved(), f32::MID);
                buf.copy_to_slice_interleaved(&mut interleaved);
                mono.reserve(interleaved.len() / channels);
                let scale = 1.0 / channels as f32;
                for frame in interleaved.chunks_exact(channels) {
                    mono.push(frame.iter().sum::<f32>() * scale);
                }
            }
            Err(SymError::DecodeError(_)) => continue,
            Err(SymError::IoError(_)) => break,
            Err(e) => return Err(Error::Decode(e.to_string())),
        }
    }
    if mono.is_empty() || sample_rate == 0 {
        return Err(Error::Decode("no audio could be decoded".into()));
    }
    Ok(Audio { samples: mono, sample_rate })
}

/// Band-limited resampling with a Blackman-windowed sinc kernel.
/// Seconds between the values of [`loudness`].
pub const LOUDNESS_HOP: f64 = 0.1;

/// The loudness of `audio`: its RMS level over each [`LOUDNESS_HOP`].
pub fn loudness(audio: &Audio) -> Vec<f32> {
    let hop = ((audio.sample_rate as f64 * LOUDNESS_HOP).round() as usize).max(1);
    audio
        .samples
        .chunks(hop)
        .map(|c| (c.iter().map(|x| x * x).sum::<f32>() / c.len() as f32).sqrt())
        .collect()
}

pub fn resample(audio: &Audio, to_rate: u32) -> Audio {
    if audio.sample_rate == to_rate {
        return audio.clone();
    }
    let from = audio.sample_rate as f64;
    let to = to_rate as f64;
    let ratio = to / from;
    // Cut off a little below the lower Nyquist frequency.
    let cutoff = 0.94 * ratio.min(1.0);
    const HALF_TAPS: i64 = 24;
    let half_width = HALF_TAPS as f64 / cutoff;
    // The kernel, tabulated finely and interpolated: computing a sine and
    // two cosines per tap cost more than everything after decoding.
    const RES: f64 = 512.0; // table entries per input sample
    let kernel = |t: f64| {
        let x = t * cutoff;
        let w_pos = t / half_width; // -1..1
        let window = 0.42 + 0.5 * (std::f64::consts::PI * w_pos).cos() + 0.08 * (2.0 * std::f64::consts::PI * w_pos).cos();
        let sinc = if x.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
        sinc * window
    };
    let table_len = (half_width * RES).ceil() as usize + 2;
    let table: Vec<f64> = (0..table_len).map(|i| if (i as f64) / RES <= half_width { kernel(i as f64 / RES) } else { 0.0 }).collect();
    let lookup = |t: f64| {
        let p = t.abs() * RES;
        let i = p as usize;
        if i + 1 >= table_len {
            return 0.0;
        }
        let f = p - i as f64;
        table[i] * (1.0 - f) + table[i + 1] * f
    };
    let input = &audio.samples;
    let n_out = ((input.len() as f64) * ratio).floor() as usize;
    let mut out = Vec::with_capacity(n_out);
    for j in 0..n_out {
        let center = j as f64 / ratio;
        let lo = (center - half_width).ceil().max(0.0) as i64;
        let hi = ((center + half_width).floor() as i64).min(input.len() as i64 - 1);
        let mut acc = 0.0f64;
        let mut norm = 0.0f64;
        for i in lo..=hi {
            let k = lookup(i as f64 - center);
            acc += input[i as usize] as f64 * k;
            norm += k;
        }
        out.push(if norm.abs() > 1e-12 { (acc / norm) as f32 } else { 0.0 });
    }
    Audio { samples: out, sample_rate: to_rate }
}

/// Encode mono `f32` samples as a 16-bit PCM WAV file.
pub fn encode_wav(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_round_trip_and_resample() {
        let sr = 44_100;
        let tone: Vec<f32> = (0..sr)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sr as f32).sin() * 0.5)
            .collect();
        let wav = encode_wav(&tone, sr);
        let audio = decode(wav, Some("wav")).unwrap();
        assert_eq!(audio.sample_rate, sr);
        assert_eq!(audio.samples.len(), tone.len());
        let down = resample(&audio, 22_050);
        assert_eq!(down.samples.len(), 22_050);
        // A 440 Hz tone keeps its amplitude after resampling.
        let peak = down.samples[1000..21000].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.5).abs() < 0.02, "peak {peak}");
    }
}
