//! The log-mel spectrogram Whisper-type models read: 30 seconds of 16 kHz sound in 10 ms steps, as
//! Whisper's own `log_mel_spectrogram` and the Hugging Face feature extractor make it (a 400-sample Hann
//! window, the power spectrum on Slaney's mel scale, log10, the top 8 decades kept, scaled to about −1…1).

use std::sync::Arc;

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

/// Samples a second.
pub const RATE: usize = 16_000;
/// Samples in one window of the model: 30 seconds.
pub const WINDOW: usize = 30 * RATE;
/// Samples between two columns of the spectrogram (10 ms).
pub const HOP: usize = 160;
/// Columns in one window.
pub const FRAMES: usize = WINDOW / HOP;
const N_FFT: usize = 400;
const BINS: usize = N_FFT / 2 + 1;

fn hz_to_mel(f: f64) -> f64 {
    let f_sp = 200.0 / 3.0;
    let (min_log_hz, min_log_mel, logstep) = (1000.0, 15.0, (6.4f64).ln() / 27.0);
    if f >= min_log_hz {
        min_log_mel + (f / min_log_hz).ln() / logstep
    } else {
        f / f_sp
    }
}

fn mel_to_hz(m: f64) -> f64 {
    let f_sp = 200.0 / 3.0;
    let (min_log_hz, min_log_mel, logstep) = (1000.0, 15.0, (6.4f64).ln() / 27.0);
    if m >= min_log_mel {
        min_log_hz * (logstep * (m - min_log_mel)).exp()
    } else {
        m * f_sp
    }
}

/// librosa's `filters.mel(sr=16000, n_fft=400, n_mels)`: triangles on the Slaney scale, area-normalised.
pub fn filters(n_mels: usize) -> Vec<Vec<f32>> {
    let fft: Vec<f64> = (0..BINS)
        .map(|i| i as f64 * (RATE as f64 / 2.0) / (BINS - 1) as f64)
        .collect();
    let (lo, hi) = (hz_to_mel(0.0), hz_to_mel(RATE as f64 / 2.0));
    let points: Vec<f64> = (0..n_mels + 2)
        .map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (n_mels + 1) as f64))
        .collect();
    (0..n_mels)
        .map(|m| {
            let (a, b, c) = (points[m], points[m + 1], points[m + 2]);
            let norm = 2.0 / (c - a);
            fft.iter()
                .map(|&f| {
                    let lower = (f - a) / (b - a);
                    let upper = (c - f) / (c - b);
                    (lower.min(upper).max(0.0) * norm) as f32
                })
                .collect()
        })
        .collect()
}

/// Makes spectrograms; keeps the window, the filters and the FFT plan.
pub struct Mel {
    pub n_mels: usize,
    filters: Vec<Vec<f32>>,
    window: Vec<f32>,
    fft: Arc<dyn Fft<f32>>,
}

impl Mel {
    pub fn new(n_mels: usize) -> Self {
        let window = (0..N_FFT)
            .map(|i| {
                let x = std::f64::consts::PI * 2.0 * i as f64 / N_FFT as f64;
                (0.5 - 0.5 * x.cos()) as f32
            })
            .collect();
        Self {
            n_mels,
            filters: filters(n_mels),
            window,
            fft: FftPlanner::new().plan_fft_forward(N_FFT),
        }
    }

    /// The spectrogram of up to 30 seconds of sound (shorter is padded with silence), `n_mels` rows of
    /// [`FRAMES`] columns, row after row.
    pub fn spectrogram(&self, samples: &[f32]) -> Vec<f32> {
        let mut audio = samples[..samples.len().min(WINDOW)].to_vec();
        audio.resize(WINDOW, 0.0);
        // centred frames: the sound reflected at both ends
        let pad = N_FFT / 2;
        let mut padded = Vec::with_capacity(WINDOW + 2 * pad);
        padded.extend((1..=pad).rev().map(|i| audio[i]));
        padded.extend_from_slice(&audio);
        padded.extend((0..pad).map(|i| audio[WINDOW - 2 - i]));
        let mut power = vec![0f32; BINS * FRAMES];
        let mut buf = vec![Complex32::new(0.0, 0.0); N_FFT];
        // the last of the 3001 frames is dropped, as Whisper does
        for t in 0..FRAMES {
            let start = t * HOP;
            for (k, b) in buf.iter_mut().enumerate() {
                *b = Complex32::new(padded[start + k] * self.window[k], 0.0);
            }
            self.fft.process(&mut buf);
            for (k, b) in buf.iter().take(BINS).enumerate() {
                power[k * FRAMES + t] = b.norm_sqr();
            }
        }
        let mut out = vec![0f32; self.n_mels * FRAMES];
        for (m, f) in self.filters.iter().enumerate() {
            let row = &mut out[m * FRAMES..(m + 1) * FRAMES];
            for (k, &w) in f.iter().enumerate() {
                if w == 0.0 {
                    continue;
                }
                let p = &power[k * FRAMES..(k + 1) * FRAMES];
                for (o, v) in row.iter_mut().zip(p) {
                    *o += w * v;
                }
            }
        }
        for v in out.iter_mut() {
            *v = v.max(1e-10).log10();
        }
        let top = out.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        for v in out.iter_mut() {
            *v = (v.max(top - 8.0) + 4.0) / 4.0;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slaney_scale_like_librosa() {
        // librosa.hz_to_mel(8000) = 45.2456…
        assert!((mel_to_hz(hz_to_mel(1000.0)) - 1000.0).abs() < 1e-9);
        assert!((hz_to_mel(8000.0) - 45.2456).abs() < 1e-3);
        let f = filters(80);
        assert_eq!((f.len(), f[0].len()), (80, 201));
        // every filter has area-normalised weights, the first one in the first bins
        assert!(f[0][1] > 0.0 && f[0][3] == 0.0);
        assert!(f.iter().all(|r| r.iter().any(|w| *w > 0.0)));
    }

    #[test]
    fn a_tone_lights_its_own_band() {
        let mel = Mel::new(80);
        let tone: Vec<f32> = (0..RATE * 2)
            .map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / RATE as f32).sin() * 0.5)
            .collect();
        let s = mel.spectrogram(&tone);
        assert_eq!(s.len(), 80 * FRAMES);
        // during the tone the loudest row is the band round 1 kHz (mel 15 of 45.2 → row ≈ 26)
        let col = 50;
        let loudest = (0..80)
            .max_by(|a, b| s[a * FRAMES + col].total_cmp(&s[b * FRAMES + col]))
            .unwrap();
        assert!((24..=28).contains(&loudest), "{loudest}");
        // after it, silence: the floor, 8 decades under the top
        let top = s.iter().copied().fold(f32::MIN, f32::max);
        assert!((s[40 * FRAMES + 2500] - (top - 2.0)).abs() < 1e-5);
    }
}
