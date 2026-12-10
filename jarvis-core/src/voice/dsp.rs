//! Signal processing for speech: an FFT, Butterworth filters run forward and backward
//! (scipy's `butter` + `sosfiltfilt`), a phase-vocoder pitch shift, band-limited
//! resampling, and the "jarvis" voice effect built from them.

use std::f64::consts::PI;

// -- FFT ----------------------------------------------------------------------------------

/// In-place radix-2 FFT of `re`/`im` (length a power of two); `inverse` without the 1/n.
pub fn fft(re: &mut [f64], im: &mut [f64], inverse: bool) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let sign = if inverse { 2.0 } else { -2.0 };
    let mut size = 2;
    while size <= n {
        let angle = sign * PI / size as f64;
        for start in (0..n).step_by(size) {
            for k in 0..size / 2 {
                let (sin, cos) = (angle * k as f64).sin_cos();
                let (a, b) = (start + k, start + k + size / 2);
                let (tr, ti) = (re[b] * cos - im[b] * sin, re[b] * sin + im[b] * cos);
                (re[b], im[b]) = (re[a] - tr, im[a] - ti);
                re[a] += tr;
                im[a] += ti;
            }
        }
        size *= 2;
    }
}

// -- Butterworth --------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
struct Complex {
    re: f64,
    im: f64,
}

impl Complex {
    fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
    fn mul(self, o: Self) -> Self {
        Self::new(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }
    fn scale(self, k: f64) -> Self {
        Self::new(self.re * k, self.im * k)
    }
    fn div(self, o: Self) -> Self {
        let d = o.re * o.re + o.im * o.im;
        Self::new((self.re * o.re + self.im * o.im) / d, (self.im * o.re - self.re * o.im) / d)
    }
    fn sqrt(self) -> Self {
        let r = (self.re * self.re + self.im * self.im).sqrt();
        let re = ((r + self.re) / 2.0).max(0.0).sqrt();
        let im = ((r - self.re) / 2.0).max(0.0).sqrt().copysign(self.im);
        Self::new(re, im)
    }
}

/// One biquad: `[b0, b1, b2, a0, a1, a2]` with a0 = 1.
type Section = [f64; 6];

/// The biquad with zeros `z1, z2`, poles `p, conj(p)` and gain `k`.
fn section(z1: f64, z2: f64, p: Complex, k: f64) -> Section {
    [k, -k * (z1 + z2), k * z1 * z2, 1.0, -2.0 * p.re, p.re * p.re + p.im * p.im]
}

/// Second-order Butterworth (scipy `butter(2, …, output="sos")`): a high-pass at
/// `low` Hz, or with `high`, a band-pass between them. The sections differ from scipy's
/// pairing, but the filter (and so what `filtfilt` returns) is the same.
fn butter2(low: f64, high: Option<f64>, rate: f64) -> Vec<Section> {
    let nyquist = rate / 2.0;
    // Pre-warped analog frequencies for the bilinear transform with fs = 2.
    let warp = |hz: f64| 4.0 * (PI * (hz / nyquist) / 2.0).tan();
    let prototype = [Complex::new(-(0.5f64).sqrt(), -(0.5f64).sqrt()), Complex::new(-(0.5f64).sqrt(), (0.5f64).sqrt())];
    let bilinear = |p: Complex| Complex::new(4.0, 0.0).add(p).div(Complex::new(4.0, 0.0).sub(p));
    match high {
        None => {
            let wo = warp(low);
            let analog: Vec<Complex> = prototype.iter().map(|p| Complex::new(wo, 0.0).div(*p)).collect();
            // Two zeros at s = 0 become z = 1; the gain is unchanged by lp2hp (k = 1).
            let k = 16.0 / Complex::new(4.0, 0.0).sub(analog[0]).mul(Complex::new(4.0, 0.0).sub(analog[1])).re;
            let pole = bilinear(analog[1]);
            vec![section(1.0, 1.0, pole, k)]
        }
        Some(high) => {
            let (w1, w2) = (warp(low), warp(high));
            let (bw, wo2) = (w2 - w1, w1 * w2);
            let mut analog = vec![];
            for p in prototype {
                let lp = p.scale(bw / 2.0);
                let root = lp.mul(lp).sub(Complex::new(wo2, 0.0)).sqrt();
                analog.push(lp.add(root));
                analog.push(lp.sub(root));
            }
            // Gain: bw² from lp2bp, then the bilinear factor (zeros at s = 0 give 4² · 4²).
            let mut denominator = Complex::new(1.0, 0.0);
            for p in &analog {
                denominator = denominator.mul(Complex::new(4.0, 0.0).sub(*p));
            }
            let k = bw * bw * 16.0 / denominator.re;
            let upper: Vec<Complex> = analog.iter().map(|p| bilinear(*p)).filter(|p| p.im > 0.0).collect();
            vec![section(1.0, 1.0, upper[0], k), section(-1.0, -1.0, upper[1], 1.0)]
        }
    }
}

/// The section's state after a long run of 1s (scipy `lfilter_zi`).
fn steady_state(s: &Section) -> [f64; 2] {
    let (b0, b1, b2, a1, a2) = (s[0], s[1], s[2], s[4], s[5]);
    let (r0, r1) = (b1 - a1 * b0, b2 - a2 * b0);
    // Solve [[1 + a1, -1], [a2, 1]] · zi = [r0, r1].
    let det = (1.0 + a1) + a2;
    [(r0 + r1) / det, ((1.0 + a1) * r1 - a2 * r0) / det]
}

/// Direct form II transposed through every section, from `zi` scaled by the first sample.
fn sosfilt(sections: &[Section], x: &[f64], zi: &[[f64; 2]]) -> Vec<f64> {
    let mut state: Vec<[f64; 2]> = zi.iter().map(|z| [z[0] * x[0], z[1] * x[0]]).collect();
    x.iter()
        .map(|&input| {
            let mut value = input;
            for (s, z) in sections.iter().zip(state.iter_mut()) {
                let y = s[0] * value + z[0];
                z[0] = s[1] * value - s[4] * y + z[1];
                z[1] = s[2] * value - s[5] * y;
                value = y;
            }
            value
        })
        .collect()
}

/// Zero-phase filtering, as scipy's `sosfiltfilt` (odd extension at both ends).
fn filtfilt(sections: &[Section], x: &[f64]) -> Option<Vec<f64>> {
    let pad = 3 * (2 * sections.len() + 1);
    if x.len() <= pad {
        return None;
    }
    let mut zi = vec![];
    let mut scale = 1.0;
    for s in sections {
        let z = steady_state(s);
        zi.push([z[0] * scale, z[1] * scale]);
        scale *= (s[0] + s[1] + s[2]) / (s[3] + s[4] + s[5]);
    }
    let (first, last) = (x[0], x[x.len() - 1]);
    let mut extended: Vec<f64> = (1..=pad).rev().map(|i| 2.0 * first - x[i]).collect();
    extended.extend_from_slice(x);
    extended.extend((1..=pad).map(|i| 2.0 * last - x[x.len() - 1 - i]));
    let mut forward = sosfilt(sections, &extended, &zi);
    forward.reverse();
    let mut backward = sosfilt(sections, &forward, &zi);
    backward.reverse();
    Some(backward[pad..backward.len() - pad].to_vec())
}

// -- resampling and pitch -----------------------------------------------------------------

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-12 * sum {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

/// Band-limited resampling with a Kaiser-windowed sinc (β = 5, ten zero crossings each side
/// at the lower rate), as scipy's `resample_poly` does it; `ceil(len · to / from)` samples.
pub fn resample(x: &[f64], from: u32, to: u32) -> Vec<f64> {
    if x.is_empty() || from == to || from == 0 || to == 0 {
        return x.to_vec();
    }
    let ratio = to as f64 / from as f64;
    let cutoff = ratio.min(1.0);
    let half = 10.0 / cutoff;
    let beta_norm = bessel_i0(5.0);
    let length = (x.len() as f64 * ratio).ceil() as usize;
    (0..length)
        .map(|n| {
            let t = n as f64 / ratio;
            let start = ((t - half).ceil().max(0.0)) as usize;
            let end = ((t + half).floor() as usize).min(x.len() - 1);
            (start..=end)
                .map(|k| {
                    let d = t - k as f64;
                    let arg = PI * cutoff * d;
                    let sinc = if arg.abs() < 1e-12 { 1.0 } else { arg.sin() / arg };
                    let w = 1.0 - (d / half).powi(2);
                    let kaiser = if w <= 0.0 { 0.0 } else { bessel_i0(5.0 * w.sqrt()) / beta_norm };
                    x[k] * cutoff * sinc * kaiser
                })
                .sum()
        })
        .collect()
}

/// Shift the pitch by `semitones` and keep the length: a phase-vocoder time stretch,
/// then resampling back (as Python Jarvis does with scipy's STFT).
pub fn shift_pitch(x: &[f64], rate: u32, semitones: f64) -> Vec<f64> {
    if x.len() < 512 || semitones.abs() < 0.05 || rate < 8_000 {
        return x.to_vec();
    }
    let factor = 2f64.powf(semitones / 12.0);
    let size = if rate >= 20_000 { 1024 } else { 512 };
    let hop = size / 4;
    if x.len() < size * 2 {
        return x.to_vec();
    }
    let window: Vec<f64> = (0..size).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / size as f64).cos()).collect();
    // scipy's stft: size/2 zeros at each end, then zeros up to a whole number of hops.
    let mut padded = vec![0.0; size / 2];
    padded.extend_from_slice(x);
    padded.extend(std::iter::repeat_n(0.0, size / 2));
    let extra = (hop - (padded.len() - size) % hop) % hop;
    padded.extend(std::iter::repeat_n(0.0, extra));
    let frames = 1 + (padded.len() - size) / hop;
    let bins = size / 2 + 1;
    let spectra: Vec<Vec<Complex>> = (0..frames)
        .map(|f| {
            let mut re: Vec<f64> = (0..size).map(|i| padded[f * hop + i] * window[i]).collect();
            let mut im = vec![0.0; size];
            fft(&mut re, &mut im, false);
            (0..bins).map(|k| Complex::new(re[k], im[k])).collect()
        })
        .collect();
    if frames < 3 {
        return x.to_vec();
    }
    let angle = |c: &Complex| c.im.atan2(c.re);
    let magnitude = |c: &Complex| (c.re * c.re + c.im * c.im).sqrt();
    let omega: Vec<f64> = (0..bins).map(|k| 2.0 * PI * hop as f64 * k as f64 / size as f64).collect();
    let mut phase: Vec<f64> = spectra[0].iter().map(angle).collect();
    let steps: Vec<f64> = (0..).map(|i| i as f64 / factor).take_while(|t| *t < (frames - 1) as f64).collect();
    if steps.len() < 2 {
        return x.to_vec();
    }
    // Overlap-add of the stretched frames, divided by the summed squared window.
    let out_len = (steps.len() - 1) * hop + size;
    let (mut y, mut norm) = (vec![0.0; out_len], vec![0.0; out_len]);
    for (out, t) in steps.iter().enumerate() {
        let index = *t as usize;
        let frac = t - index as f64;
        let (s0, s1) = (&spectra[index], &spectra[(index + 1).min(frames - 1)]);
        let mut re = vec![0.0; size];
        let mut im = vec![0.0; size];
        for k in 0..bins {
            let mag = (1.0 - frac) * magnitude(&s0[k]) + frac * magnitude(&s1[k]);
            re[k] = mag * phase[k].cos();
            im[k] = mag * phase[k].sin();
            if k > 0 && k < size / 2 {
                re[size - k] = re[k];
                im[size - k] = -im[k];
            }
            let delta = angle(&s1[k]) - angle(&s0[k]) - omega[k];
            let delta = delta - 2.0 * PI * (delta / (2.0 * PI)).round();
            phase[k] += omega[k] + delta;
        }
        im[0] = 0.0;
        im[size / 2] = 0.0;
        fft(&mut re, &mut im, true);
        for i in 0..size {
            y[out * hop + i] += re[i] / size as f64 * window[i];
            norm[out * hop + i] += window[i] * window[i];
        }
    }
    let mut y: Vec<f64> = y.iter().zip(&norm).map(|(v, n)| if *n > 1e-10 { v / n } else { *v }).collect();
    y.drain(..size / 2);
    y.truncate(y.len().saturating_sub(size / 2));
    let mut shifted = resample(&y, (rate as f64 * factor).round() as u32, rate);
    shifted.resize(x.len(), 0.0);
    shifted
}

// -- the voice effect ---------------------------------------------------------------------

/// The "jarvis" studio polish on mono 16-bit speech, same length and rate:
/// 1. a slightly deeper pitch (−0.65 semitone, English only);
/// 2. an 85 Hz high-pass;
/// 3. more chest (120–225 Hz, English) and less boxiness (350–540 Hz);
/// 4. presence at 2.7–5.2 kHz;
/// 5. two faint reflections (7.5 and 16.5 ms) of the 1.2–4.8 kHz band, with no tail;
/// 6. soft leveling under a 0.92 peak.
pub fn jarvis_fx(samples: &[i16], rate: u32, language: &str) -> Vec<i16> {
    if samples.len() < 64 || rate < 12_000 {
        return samples.to_vec();
    }
    let audio: Vec<f64> = samples.iter().map(|&s| s as f64 / 32768.0).collect();
    let processed = polish(&audio, rate, language == "ar").unwrap_or(audio);
    level(&processed)
}

fn polish(audio: &[f64], rate: u32, arabic: bool) -> Option<Vec<f64>> {
    let sr = rate as f64;
    let nyquist = sr / 2.0;
    // The band edges are kept below Nyquist as Python Jarvis keeps them.
    let edge = |hz: f64, most: f64| (hz / nyquist).min(most) * nyquist;
    // Arabic is left at its pitch: the vocoder smears emphatic consonants, and the Arabic
    // voices already speak low.
    let pitched = if arabic { audio.to_vec() } else { shift_pitch(audio, rate, -0.65) };
    let clean = filtfilt(&butter2(85.0, None, sr), &pitched)?;
    let band = |low: f64, high: f64| filtfilt(&butter2(low, Some(high), sr), &clean);
    let body = band(120.0, edge(225.0, 0.88))?;
    let boxiness = band(350.0, edge(540.0, 0.90))?;
    let presence = band(edge(2700.0, 0.75), edge(5200.0, 0.93))?;
    let air = band(edge(1200.0, 0.65), edge(4800.0, 0.92))?;
    // Arabic voices are already full below 250 Hz, and more presence sharpens س and ش.
    let (warmth, clarity, shine) = if arabic { (0.0, 0.16, 0.0) } else { (0.22, 0.26, 0.03) };
    let mut out: Vec<f64> = (0..clean.len())
        .map(|i| {
            let sheen = (presence[i] * 2.4).tanh();
            clean[i] + warmth * body[i] - 0.21 * boxiness[i] + clarity * presence[i] + shine * sheen
        })
        .collect();
    let (d1, d2) = (((sr * 0.0075) as usize).max(1), ((sr * 0.0165) as usize).max(2));
    for i in (d1..out.len()).rev() {
        out[i] += 0.065 * air[i - d1];
    }
    for i in (d2..out.len()).rev() {
        out[i] += 0.038 * air[i - d2];
    }
    Some(out)
}

fn level(audio: &[f64]) -> Vec<i16> {
    let mut out = audio.to_vec();
    let rms = (out.iter().map(|v| v * v).sum::<f64>() / out.len() as f64).sqrt();
    if rms > 1e-4 {
        let gain = (0.145 / rms).clamp(0.75, 1.40);
        let knee = 1.12f64.tanh();
        out.iter_mut().for_each(|v| *v = (*v * gain * 1.12).tanh() / knee);
    }
    let peak = out.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    if peak > 0.92 {
        out.iter_mut().for_each(|v| *v *= 0.92 / peak);
    }
    // Truncated toward zero, as numpy's astype(int16).
    out.iter().map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn the_inverse_fft_undoes_the_fft() {
        let original: Vec<f64> = (0..64).map(|i| (i as f64 * 0.3).sin() + (i % 5) as f64).collect();
        let (mut re, mut im) = (original.clone(), vec![0.0; 64]);
        fft(&mut re, &mut im, false);
        fft(&mut re, &mut im, true);
        for (a, b) in re.iter().zip(&original) {
            assert!((a / 64.0 - b).abs() < 1e-9);
        }
    }

    /// The coefficients of scipy's `butter(2, …, output="sos")`; the band-pass sections are
    /// paired the other way round, so their poles and total gain are compared.
    #[test]
    fn the_filters_match_scipy() {
        let close = |got: &[f64], want: &[f64]| got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-8);
        let high = butter2(85.0, None, 24_000.0)[0];
        assert!(close(&high, &[0.9843879338, -1.9687758676, 0.9843879338, 1.0, -1.9685321161, 0.969019619]), "{high:?}");
        let band = butter2(120.0, Some(225.0), 24_000.0);
        let mut poles: Vec<[f64; 2]> = band.iter().map(|s| [s[4], s[5]]).collect();
        poles.sort_by(|a, b| a[0].total_cmp(&b[0]));
        assert!(close(&poles.concat(), &[-1.9838981796, 0.98505855105, -1.9735665491, 0.97646045294]), "{poles:?}");
        assert!((band[0][0] * band[1][0] - 1.8529721930e-04).abs() < 1e-12);
    }

    /// The same test signal through Python Jarvis's numpy/scipy effect.
    #[test]
    fn the_jarvis_effect_matches_python() {
        let want: Value = serde_json::from_str(include_str!("../../tests/data/voice_fx.json")).unwrap();
        let rate = want["rate"].as_u64().unwrap() as u32;
        let sr = rate as f64;
        let input: Vec<i16> = (0..(sr * 1.2) as usize)
            .map(|n| {
                let t = n as f64 / sr;
                let v = 8000.0 * (2.0 * PI * 150.0 * t).sin()
                    + 4000.0 * (2.0 * PI * 1200.0 * t).sin() * (2.0 * PI * 3.0 * t).sin()
                    + 2000.0 * (2.0 * PI * 3500.0 * t).sin();
                v as i16
            })
            .collect();
        let step = want["step"].as_u64().unwrap() as usize;
        // Arabic is the same to the sample; English differs by a few hundredths of a percent of
        // full scale, from the resampler.
        for (language, tolerance) in [("ar", 1.0), ("en", 40.0)] {
            let got = jarvis_fx(&input, rate, language);
            let expected = &want[language];
            assert_eq!(got.len() as u64, expected["len"].as_u64().unwrap());
            let rms = (got.iter().map(|&s| (s as f64 / 32768.0).powi(2)).sum::<f64>() / got.len() as f64).sqrt();
            assert!((rms - expected["rms"].as_f64().unwrap()).abs() < 0.002, "{language} rms {rms}");
            let samples = expected["samples"].as_array().unwrap();
            let worst = samples
                .iter()
                .enumerate()
                .map(|(i, w)| (got[i * step] as f64 - w.as_f64().unwrap()).abs())
                .fold(0.0, f64::max);
            assert!(worst <= tolerance, "{language}: off by up to {worst}");
        }
    }
}
