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
    /// Stops sharply at this many kHz, in this share of the loud moments.
    StopsAt(f64, f64),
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

    /// MP3 encoders cut the treble off like a cliff; real recordings fade out.
    pub fn treble(&self) -> Treble {
        if self.rate < 44100 || self.slices() < 10 {
            return Treble::TooShort;
        }
        let slices: Vec<&[f32]> = self.db.chunks_exact(self.bins).collect();
        let loudness: Vec<f64> = slices.iter().map(|s| mean(&s[10..self.bins / 4])).collect();
        let usual = median(loudness.clone());
        let loud: Vec<&[f32]> = slices.iter().zip(&loudness).filter(|(_, l)| **l >= usual).map(|(s, _)| *s).collect();
        let mut column = vec![0.0; loud.len()];
        let spectrum: Vec<f64> = (0..self.bins)
            .map(|bin| {
                for (to, slice) in column.iter_mut().zip(&loud) {
                    *to = slice[bin];
                }
                high_level(&mut column)
            })
            .collect();

        let per_hz = 2.0 * (self.bins - 1) as f64 / f64::from(self.rate);
        let level =
            |low: u32, high: u32| median(spectrum[(f64::from(low) * per_hz) as usize..(f64::from(high) * per_hz) as usize].to_vec());
        // Many genuine masters are cut too, mostly above 20.3 kHz, so this never proves a fake
        let (drop, cutoff) = (10_000..20_900)
            .step_by(50)
            .map(|f| (level(f - 500, f - 100) - level(f + 300, f + 700), f))
            .fold((f64::MIN, 0), |best, new| if new.0 >= best.0 { new } else { best });
        let share = if drop >= 8.0 && cutoff <= 20_300 { share_cut(&loud, cutoff, per_hz) } else { 0.0 };
        if share >= 0.5 {
            Treble::StopsAt(f64::from(cutoff) / 1000.0, share)
        } else if level(15_000, 16_000) < (level(20_900, 21_400) + 6.0).min(-90.0) {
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

/// In how many of these moments the sound really ends near `cutoff`: it falls off a cliff there, or nothing is left above.
/// Encoders cut most of the time (59% or more in 118 Ogg and Opus fakes); in many real songs the treble only gets weaker there.
fn share_cut(moments: &[&[f32]], cutoff: u32, per_hz: f64) -> f64 {
    let level = |slice: &[f32], low: u32, high: u32| mean(&slice[(f64::from(low) * per_hz) as usize..(f64::from(high) * per_hz) as usize]);
    let is_cut = |slice: &&&[f32]| {
        level(slice, cutoff + 300, cutoff + 1100) < -118.0
            || (cutoff - 400..=cutoff + 400).step_by(100).any(|f| level(slice, f - 400, f) - level(slice, f + 200, f + 600) > 10.0)
    };
    moments.iter().filter(is_cut).count() as f64 / moments.len() as f64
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

/// The value that 90% of the slices stay below.
fn high_level(values: &mut [f32]) -> f64 {
    let place = 0.9 * (values.len() - 1) as f64;
    let (_, low, above) = values.select_nth_unstable_by(place as usize, f32::total_cmp);
    let low = f64::from(*low);
    let next = above.iter().copied().min_by(f32::total_cmp).map_or(low, f64::from);
    low + (next - low) * place.fract()
}
