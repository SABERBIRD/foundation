//! Kaldi's log mel filter bank (`compute-fbank-feats`, `torchaudio.compliance.kaldi.fbank`,
//! kaldi-native-fbank), the features speaker models (WeSpeaker, 3D-Speaker) read: 25 ms frames every
//! 10 ms, the DC offset removed, pre-emphasis 0.97, Povey's window, a 512-point power spectrum, 80 bands
//! on the HTK mel scale from 20 Hz, the log; no dither, no energy.

use std::sync::Arc;

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

use crate::mel::{HOP, RATE};

const FRAME: usize = 400;
const PADDED: usize = 512;
const LOW_HZ: f64 = 20.0;

fn mel(f: f64) -> f64 {
    1127.0 * (1.0 + f / 700.0).ln()
}

/// Makes filter-bank features; keeps the window, the bands and the FFT plan.
pub struct Fbank {
    pub bins: usize,
    window: Vec<f32>,
    bands: Vec<(usize, Vec<f32>)>,
    fft: Arc<dyn Fft<f32>>,
}

impl Fbank {
    pub fn new(bins: usize) -> Self {
        let window = (0..FRAME)
            .map(|i| {
                let x = 2.0 * std::f64::consts::PI * i as f64 / (FRAME - 1) as f64;
                (0.5 - 0.5 * x.cos()).powf(0.85) as f32
            })
            .collect();
        let (lo, hi) = (mel(LOW_HZ), mel(RATE as f64 / 2.0));
        let delta = (hi - lo) / (bins + 1) as f64;
        let width = RATE as f64 / PADDED as f64;
        let bands = (0..bins)
            .map(|m| {
                let (left, centre, right) = (
                    lo + m as f64 * delta,
                    lo + (m + 1) as f64 * delta,
                    lo + (m + 2) as f64 * delta,
                );
                let weights: Vec<(usize, f32)> = (0..PADDED / 2)
                    .filter_map(|i| {
                        let f = mel(i as f64 * width);
                        if f <= left || f >= right {
                            return None;
                        }
                        let w = if f <= centre {
                            (f - left) / (centre - left)
                        } else {
                            (right - f) / (right - centre)
                        };
                        Some((i, w as f32))
                    })
                    .collect();
                let first = weights.first().map_or(0, |w| w.0);
                (first, weights.into_iter().map(|w| w.1).collect())
            })
            .collect();
        Self {
            bins,
            window,
            bands,
            fft: FftPlanner::new().plan_fft_forward(PADDED),
        }
    }

    /// Frames of `samples` (as many as fit whole, Kaldi's `snip_edges`).
    pub fn frames(samples: usize) -> usize {
        if samples < FRAME {
            0
        } else {
            1 + (samples - FRAME) / HOP
        }
    }

    /// The features, frame after frame (`bins` values each), of samples scaled by `scale` (Kaldi reads
    /// 16-bit numbers: WeSpeaker models want 32768, models that say `normalize_samples` 1 want 1); with
    /// the mean of each band over the recording taken away when `cmn`.
    pub fn compute(&self, samples: &[f32], scale: f32, cmn: bool) -> Vec<f32> {
        let n = Self::frames(samples.len());
        let mut out = Vec::with_capacity(n * self.bins);
        let mut frame = vec![0f32; FRAME];
        let mut buf = vec![Complex32::new(0.0, 0.0); PADDED];
        let mut power = vec![0f32; PADDED / 2 + 1];
        for t in 0..n {
            for (k, v) in frame.iter_mut().enumerate() {
                *v = samples[t * HOP + k] * scale;
            }
            let mean = frame.iter().sum::<f32>() / FRAME as f32;
            frame.iter_mut().for_each(|v| *v -= mean);
            for k in (1..FRAME).rev() {
                frame[k] -= 0.97 * frame[k - 1];
            }
            frame[0] -= 0.97 * frame[0];
            for (k, b) in buf.iter_mut().enumerate() {
                *b = Complex32::new(
                    if k < FRAME {
                        frame[k] * self.window[k]
                    } else {
                        0.0
                    },
                    0.0,
                );
            }
            self.fft.process(&mut buf);
            for (p, b) in power.iter_mut().zip(&buf) {
                *p = b.norm_sqr();
            }
            for (first, w) in &self.bands {
                let e: f32 = w.iter().zip(&power[*first..]).map(|(a, b)| a * b).sum();
                out.push(e.max(f32::EPSILON).ln());
            }
        }
        if cmn && n > 0 {
            for b in 0..self.bins {
                let mean = (0..n).map(|t| out[t * self.bins + b]).sum::<f32>() / n as f32;
                for t in 0..n {
                    out[t * self.bins + b] -= mean;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_bands_and_a_tone() {
        assert_eq!(Fbank::frames(399), 0);
        assert_eq!(Fbank::frames(16_000), 98);
        let fb = Fbank::new(80);
        // every band has weights, and they climb then fall
        assert!(fb.bands.iter().all(|(_, w)| !w.is_empty()));
        let tone = |hz: f32| -> Vec<f32> {
            (0..RATE)
                .map(|i| (2.0 * std::f32::consts::PI * hz * i as f32 / RATE as f32).sin() * 0.3)
                .collect()
        };
        let loudest = |f: &[f32]| {
            (0..80)
                .max_by(|a, b| f[10 * 80 + a].total_cmp(&f[10 * 80 + b]))
                .unwrap()
        };
        let low = fb.compute(&tone(300.0), 32768.0, false);
        let high = fb.compute(&tone(3000.0), 32768.0, false);
        assert_eq!(low.len(), 98 * 80);
        // bands are 34.7 mel apart from mel 31.8 (20 Hz): 300 Hz (mel 402) peaks in band ≈ 9.7,
        // 3000 Hz (mel 1877) in band ≈ 52
        assert!((8..=11).contains(&loudest(&low)), "{}", loudest(&low));
        assert!((50..=54).contains(&loudest(&high)), "{}", loudest(&high));
        // with the means taken away every band averages zero
        let c = fb.compute(&tone(300.0), 32768.0, true);
        let m: f32 = (0..98).map(|t| c[t * 80 + 10]).sum::<f32>() / 98.0;
        assert!(m.abs() < 1e-3);
    }
}
