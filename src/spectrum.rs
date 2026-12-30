//! How loud every pitch is over time: for the treble test and for the picture.
use std::{f64::consts::PI, path::Path};

use anyhow::Result;
use realfft::RealFftPlanner;

use crate::{codec::median, ffmpeg, flac::Flac};

const QUIET: f32 = -118.0;
const LOUD: f32 = -42.0;

pub struct Spectrum {
    /// Loudness in dB, one slice of `bins` values after another.
    db: Vec<f32>,
    bins: usize,
    rate: u32,
}

pub enum Treble {
    TooShort,
    /// Falls off a cliff at this many kHz.
    StopsAt(f64),
    Quiet,
    Fades,
}

impl Spectrum {
    /// More `threads` help when a person is waiting; a scan already works on several songs at once.
    pub fn read(path: &Path, flac: &Flac, threads: u8) -> Result<Spectrum> {
        let size = 8192 * (f64::from(flac.rate) / 44100.0).round().max(1.0) as usize;
        let step = (flac.samples as usize / size / 1500).max(1); // about 1500 slices describe a song of any length
        let window: Vec<f32> = (0..size).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / (size - 1) as f64).cos()) as f32).collect();
        let transform = RealFftPlanner::<f32>::new().plan_fft_forward(size);
        let (mut input, mut output, mut scratch) = (transform.make_input_vec(), transform.make_output_vec(), transform.make_scratch_vec());
        let (mut db, mut number) = (Vec::new(), 0);
        ffmpeg::decode(path, threads, 1, None, size, |block| {
            if number % step == 0 {
                for ((to, sample), w) in input.iter_mut().zip(block).zip(&window) {
                    *to = sample * w;
                }
                transform.process_with_scratch(&mut input, &mut output, &mut scratch).expect("the buffers were made for this transform");
                let scale = 1.0 / (size * size) as f32;
                db.extend(output.iter().map(|c| 10.0 * (c.norm_sqr() * scale + 1e-16).log10()));
            }
            number += 1;
        })?;
        Ok(Spectrum { db, bins: size / 2 + 1, rate: flac.rate })
    }

    fn slices(&self) -> usize {
        self.db.len() / self.bins
    }

    /// Encoders cut the treble off like a cliff. Real recordings fade out, and studio filters sit just above 20 kHz.
    pub fn treble(&self) -> Treble {
        if self.rate < 44100 || self.slices() < 10 {
            return Treble::TooShort;
        }
        let slices: Vec<&[f32]> = self.db.chunks_exact(self.bins).collect();
        let loudness: Vec<f64> = slices.iter().map(|s| mean(&s[10..self.bins / 4])).collect();
        let usual = median(loudness.clone());
        let loud: Vec<&[f32]> = slices.iter().zip(&loudness).filter(|(_, l)| **l >= usual).map(|(s, _)| *s).collect();
        let mut column = vec![0.0; loud.len()];
        // for every pitch, its level in the middle and at the top of the loud moments
        let (middle, high): (Vec<f32>, Vec<f32>) = (0..self.bins)
            .map(|bin| {
                for (to, slice) in column.iter_mut().zip(&loud) {
                    *to = slice[bin];
                }
                (level_below(&mut column, 0.5), level_below(&mut column, 0.9))
            })
            .unzip();

        let per_hz = 2.0 * (self.bins - 1) as f64 / f64::from(self.rate);
        let level = |of: &[f32], low: u32, high: u32| mean(&of[(f64::from(low) * per_hz) as usize..(f64::from(high) * per_hz) as usize]);
        // Measured on 241 genuine songs: at most 11.2 dB, and 7.8 dB at 20.0 kHz, where Opus always stops
        let cliff = (10_000..=20_000)
            .step_by(50)
            .map(|f| (level(&middle, f - 150, f) - level(&middle, f + 100, f + 250), f))
            .filter(|(drop, f)| *drop >= if *f >= 19_950 { 8.5 } else { 15.0 })
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, f)) = cliff {
            Treble::StopsAt((f64::from(f) / 100.0).round() / 10.0)
        } else if level(&high, 15_000, 16_000) < (level(&high, 20_900, 21_400) + 6.0).min(-90.0) {
            Treble::Quiet // and flat: only background noise
        } else {
            Treble::Fades
        }
    }

    /// The highest pitch in the picture, in kHz.
    pub fn top(&self) -> f64 {
        (f64::from(self.rate) / 2000.0).min(24.0)
    }

    /// A picture with time across and pitch up, one byte per pixel from quiet to loud. None when there is too little to draw.
    pub fn picture(&self, width: usize, height: usize) -> Option<Vec<u8>> {
        if self.slices() < 2 {
            return None;
        }
        let top = self.top() * 2000.0 * (self.bins - 1) as f64 / f64::from(self.rate);
        let mut picture = vec![0; width * height];
        let mut column = vec![0.0; self.bins];
        for x in 0..width {
            // average everything that lands on one pixel
            let (from, to) = span(x, width, self.slices() as f64, self.slices());
            column.fill(0.0);
            for slice in self.db[from * self.bins..to * self.bins].chunks_exact(self.bins) {
                for (sum, v) in column.iter_mut().zip(slice) {
                    *sum += v / (to - from) as f32;
                }
            }
            for y in 0..height {
                let (from, to) = span(y, height, top, self.bins);
                let heat = (mean(&column[from..to]) as f32 - QUIET) / (LOUD - QUIET);
                picture[(height - 1 - y) * width + x] = (heat * 255.0).round() as u8; // `as` keeps it within 0 to 255
            }
        }
        Some(picture)
    }
}

/// Which of `count` values land on this pixel, when `reach` of them are spread over `pixels`. At least one.
fn span(pixel: usize, pixels: usize, reach: f64, count: usize) -> (usize, usize) {
    let edge = |p: usize| reach * p as f64 / pixels as f64;
    let from = (edge(pixel) as usize).min(count - 1);
    (from, (edge(pixel + 1).ceil() as usize).clamp(from + 1, count))
}

fn mean(values: &[f32]) -> f64 {
    values.iter().map(|v| f64::from(*v)).sum::<f64>() / values.len() as f64
}

/// The value that this share of the slices stays below.
fn level_below(values: &mut [f32], share: f64) -> f32 {
    let place = (share * (values.len() - 1) as f64) as usize;
    *values.select_nth_unstable_by(place, f32::total_cmp).1
}
