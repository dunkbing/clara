//! A small additive piano synthesizer (no samples, no SoundFont): inharmonic
//! partials with two-stage decay, velocity-dependent brightness, a hammer
//! noise burst and a damper on release. Used to play the sheet back offline.

pub const SAMPLE_RATE: u32 = 44_100;

/// Render notes `(start s, end s, midi pitch, velocity)` to mono samples.
pub fn render(notes: &[(f64, f64, u8, u8)], sample_rate: u32) -> Vec<f32> {
    let sr = sample_rate as f64;
    let total = notes.iter().map(|n| n.1).fold(0.0, f64::max) + 2.5;
    let mut out = vec![0.0f32; (total * sr) as usize + 1];
    let mut noise_state: u32 = 0x1234_5678;
    for &(start, end, midi, vel) in notes {
        let f0 = 440.0 * 2f64.powf((midi as f64 - 69.0) / 12.0);
        let v = vel as f64 / 127.0;
        let amp = 0.16 * v.powf(1.4);
        let b = 3e-5 * 2f64.powf((midi as f64 - 21.0) / 18.0);
        let tau2 = (9.0 * 2f64.powf(-(midi as f64 - 21.0) / 20.0)).clamp(0.25, 9.0);
        let tau1 = tau2 / 6.0;
        let release = 0.09 + 0.25 * (1.0 - (midi as f64 - 21.0) / 87.0).max(0.0) * 0.4;
        let i0 = (start * sr) as usize;
        let i_off = ((end.max(start + 0.05)) * sr) as usize;
        let i_stop = (i_off + (release * 7.0 * sr) as usize).min(out.len());
        let tilt = 0.32 - 0.2 * v;
        // Partials as complex rotators with per-sample decay.
        let mut partials: Vec<[f64; 6]> = Vec::new(); // re, im, cos, sin, env1, env2 state packed below
        let mut decays: Vec<(f64, f64, f64)> = Vec::new(); // (d1, d2, weight)
        for k in 1..=18 {
            let kf = k as f64;
            let f = kf * f0 * (1.0 + b * kf * kf).sqrt();
            if f > 0.45 * sr || f > 10_000.0 {
                break;
            }
            let a = amp / kf.powf(0.9) * (-(kf - 1.0) * tilt).exp() * if k == 1 && midi < 40 { 0.6 } else { 1.0 };
            let w = 2.0 * std::f64::consts::PI * f / sr;
            let scale = 1.0 + 0.18 * (kf - 1.0);
            let d1 = (-1.0 / (tau1 / scale * sr)).exp();
            let d2 = (-1.0 / (tau2 / scale * sr)).exp();
            // Random initial phase keeps chords from summing to sharp peaks.
            noise_state = noise_state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let ph = (noise_state >> 8) as f64 / (1u64 << 24) as f64 * std::f64::consts::TAU;
            partials.push([ph.cos(), ph.sin(), w.cos(), w.sin(), 0.65, 0.35]);
            decays.push((d1, d2, a));
        }
        let d_rel = (-1.0 / (release * sr)).exp();
        let mut rel_env = 1.0f64;
        let attack = (0.002 * sr) as usize;
        let mut lp = 0.0f64;
        for (n, i) in (i0..i_stop).enumerate() {
            let mut s = 0.0f64;
            for (p, &(d1, d2, a)) in partials.iter_mut().zip(&decays) {
                let (re, im) = (p[0] * p[2] - p[1] * p[3], p[0] * p[3] + p[1] * p[2]);
                p[0] = re;
                p[1] = im;
                p[4] *= d1;
                p[5] *= d2;
                s += im * a * (p[4] + p[5]);
            }
            // Renormalise the rotators now and then against drift.
            if n % 4096 == 0 {
                for p in partials.iter_mut() {
                    let m = (p[0] * p[0] + p[1] * p[1]).sqrt();
                    p[0] /= m;
                    p[1] /= m;
                }
            }
            if n < attack {
                s *= n as f64 / attack as f64;
            }
            // Hammer thump: a short burst of low-passed noise.
            if n < (0.012 * sr) as usize {
                noise_state = noise_state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let white = (noise_state >> 8) as f64 / (1u64 << 23) as f64 - 1.0;
                lp += 0.25 * (white - lp);
                s += lp * amp * 0.35 * (1.0 - n as f64 / (0.012 * sr));
            }
            if i >= i_off {
                rel_env *= d_rel;
            }
            out[i] += (s * rel_env) as f32;
        }
    }
    // Gentle limiter.
    let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let gain = if peak > 0.0 { (0.9 / peak).min(1.6) } else { 1.0 };
    for s in out.iter_mut() {
        *s = (*s * gain * 1.1).tanh() / 1.1f32.tanh();
    }
    out
}
