//! Detects audio that was once MP3, AAC or Ogg Vorbis, even when no treble was cut off.
//!
//! These codecs work in fixed blocks and round many treble values to zero. Re-analysing the audio with the codec's
//! own filters shows those zeros only when the blocks line up exactly, so a fake dips at one block position.
use std::{
    f64::consts::PI,
    sync::{Arc, LazyLock},
};

use realfft::{ComplexToReal, RealFftPlanner, RealToComplex, num_complex::Complex};

/// First half of the MPEG-1 audio window (ISO 11172-3), scaled by 65536, with the standard's sign flips.
#[rustfmt::skip]
const MPEG_WINDOW: [i32; 257] = [
    0, -1, -1, -1, -1, -1, -1, -2, -2, -2, -2, -3, -3, -4, -4, -5, -5, -6, -7, -7, -8, -9, -10, -11, -13, -14, -16,
    -17, -19, -21, -24, -26, -29, -31, -35, -38, -41, -45, -49, -53, -58, -63, -68, -73, -79, -85, -91, -97, -104,
    -111, -117, -125, -132, -139, -147, -154, -161, -169, -176, -183, -190, -196, -202, -208, 213, 218, 222, 225,
    227, 228, 228, 227, 224, 221, 215, 208, 200, 189, 177, 163, 146, 127, 106, 83, 57, 29, -2, -36, -72, -111, -153,
    -197, -244, -294, -347, -401, -459, -519, -581, -645, -711, -779, -848, -919, -991, -1064, -1137, -1210, -1283,
    -1356, -1428, -1498, -1567, -1634, -1698, -1759, -1817, -1870, -1919, -1962, -2001, -2032, -2057, -2075, -2085,
    -2087, -2080, -2063, 2037, 2000, 1952, 1893, 1822, 1739, 1644, 1535, 1414, 1280, 1131, 970, 794, 605, 402, 185,
    -45, -288, -545, -814, -1095, -1388, -1692, -2006, -2330, -2663, -3004, -3351, -3705, -4063, -4425, -4788,
    -5153, -5517, -5879, -6237, -6589, -6935, -7271, -7597, -7910, -8209, -8491, -8755, -8998, -9219, -9416, -9585,
    -9727, -9838, -9916, -9959, -9966, -9935, -9863, -9750, -9592, -9389, -9139, -8840, -8492, -8092, -7640, -7134,
    6574, 5959, 5288, 4561, 3776, 2935, 2037, 1082, 70, -998, -2122, -3300, -4533, -5818, -7154, -8540, -9975,
    -11455, -12980, -14548, -16155, -17799, -19478, -21189, -22929, -24694, -26482, -28289, -30112, -31947, -33791,
    -35640, -37489, -39336, -41176, -43006, -44821, -46617, -48390, -50137, -51853, -53534, -55178, -56778, -58333,
    -59838, -61289, -62684, -64019, -65290, -66494, -67629, -68692, -69679, -70590, -71420, -72169, -72835, -73415,
    -73908, -74313, -74630, -74856, -74992, 75038,
];

const GROUPS: usize = 4;
const FRAMES: usize = 24; // in each group

struct Codec {
    name: &'static str,
    /// Samples from one block to the next, so also the number of block positions to try.
    block: usize,
    /// Blocks keep their position only up to a multiple of this: Vorbis moves by 128 samples when it mixes in short blocks.
    grid: usize,
    /// Samples one filter looks at.
    length: usize,
    size: usize,
    /// The filters' spectra one after another, conjugated: multiplying by them slides a filter over the audio.
    filters: Vec<Complex<f32>>,
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
}

/// AAC encoders choose between two window shapes. Ogg Vorbis works like AAC with a third one.
static CODECS: LazyLock<[Codec; 4]> = LazyLock::new(|| {
    let sine: Vec<f64> = (0..1024).map(|i| (PI / 2048.0 * (i as f64 + 0.5)).sin()).collect();
    let vorbis: Vec<f64> = sine.iter().map(|v| (PI / 2.0 * v * v).sin()).collect();
    let kaiser: Vec<f64> = (0..=1024)
        .map(|i| bessel_i0(4.0 * PI * (1.0 - (i as f64 / 512.0 - 1.0).powi(2)).sqrt()))
        .scan(0.0, |sum, v| {
            *sum += v;
            Some(*sum)
        })
        .collect();
    let kaiser: Vec<f64> = kaiser[..1024].iter().map(|v| (v / kaiser[1024]).sqrt()).collect();
    [
        Codec::new("MP3", 576, 576, 2304, mp3_filters()),
        Codec::new("AAC", 1024, 1024, 3072, aac_filters(&sine)),
        Codec::new("AAC", 1024, 1024, 3072, aac_filters(&kaiser)),
        Codec::new("Ogg", 1024, 128, 3072, aac_filters(&vorbis)),
    ]
});

impl Codec {
    /// `size` must hold a filter and all block positions: at least length + block - 1.
    fn new(name: &'static str, block: usize, grid: usize, size: usize, filters: Vec<Vec<f64>>) -> Codec {
        let mut planner = RealFftPlanner::new();
        let forward = planner.plan_fft_forward(size);
        let mut spectra = Vec::new();
        for filter in &filters {
            let mut input = forward.make_input_vec();
            for (to, from) in input.iter_mut().zip(filter) {
                *to = (from / size as f64) as f32;
            }
            let mut spectrum = forward.make_output_vec();
            forward.process(&mut input, &mut spectrum).expect("both buffers were made for this transform");
            spectra.extend(spectrum.iter().map(|c| c.conj()));
        }
        Codec { name, block, grid, length: filters[0].len(), size, filters: spectra, forward, inverse: planner.plan_fft_inverse(size) }
    }

    /// How far the best block position stands out, and whether all groups of frames agree on it.
    fn score(&self, left: &[f32], right: &[f32]) -> (f64, bool) {
        let (block, positions) = (self.block, GROUPS * FRAMES * 2);
        let last = ((left.len() - self.length) / block - 2) as f64;
        let mut starts: Vec<(f32, usize)> = (0..positions)
            .map(|i| (last * i as f64 / (positions - 1) as f64) as usize * block)
            .map(|s| (energy(&left[s..s + self.length]) + energy(&right[s..s + self.length]), s))
            .collect();
        starts.sort_by(|a, b| b.0.total_cmp(&a.0)); // treble is clearest in the louder half
        starts.truncate(GROUPS * FRAMES);
        starts.sort_by_key(|(_, start)| *start);

        let mono: Vec<f32> = left.iter().zip(right).map(|(l, r)| (l + r) / 2.0).collect();
        let mut profiles = vec![vec![0.0; block]; GROUPS];
        let mut buffers = Buffers::new(self);
        for channel in [&mono[..], left] {
            for (i, (_, start)) in starts.iter().enumerate() {
                self.add_profile(&channel[*start..start + self.length + block - 1], &mut buffers, &mut profiles[i / FRAMES]);
            }
        }

        let dips: Vec<Vec<f64>> = profiles.iter().map(|p| dips(p)).collect();
        let total: Vec<f64> = (0..block).map(|i| dips.iter().map(|d| d[i]).sum()).collect();
        let best = highest(&total);
        let agree = dips.iter().all(|d| {
            let apart = highest(d).abs_diff(best) % self.grid;
            apart.min(self.grid - apart) <= 1
        });
        if total[best] / ((GROUPS * FRAMES * 2) as f64) < 0.01 {
            return (0.0, false); // under 0.1 dB is rounding noise, e.g. in digital silence
        }
        let usual = median(total.iter().map(|v| v.abs()).collect());
        (total[best] / (usual * 1.4826 + 1e-9), agree)
    }

    /// For every block position, add the average log power that the filters find in `audio`.
    fn add_profile(&self, audio: &[f32], b: &mut Buffers, profile: &mut [f64]) {
        b.time[..audio.len()].copy_from_slice(audio);
        b.time[audio.len()..].fill(0.0);
        self.forward.process_with_scratch(&mut b.time, &mut b.audio, &mut b.scratch).expect("the buffers fit");
        let count = self.filters.len() / b.audio.len();
        b.power.fill(1.0);
        for (number, filter) in self.filters.chunks_exact(b.audio.len()).enumerate() {
            for ((to, a), f) in b.product.iter_mut().zip(&b.audio).zip(filter) {
                *to = a * f;
            }
            // the first and last value of a real signal's spectrum are real; rounding may say otherwise
            b.product[0].im = 0.0;
            b.product[self.size / 2].im = 0.0;
            self.inverse.process_with_scratch(&mut b.product, &mut b.time, &mut b.scratch).expect("the buffers fit");
            for (power, v) in b.power.iter_mut().zip(&b.time) {
                *power *= f64::from(v * v + 1e-13);
            }
            // the log of a product is the sum of the logs, and 16 factors still fit in an f64
            if number % 16 == 15 || number + 1 == count {
                for (sum, power) in profile.iter_mut().zip(&mut b.power) {
                    *sum += power.log10() / count as f64;
                    *power = 1.0;
                }
            }
        }
    }
}

struct Buffers {
    time: Vec<f32>,
    audio: Vec<Complex<f32>>,
    product: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    power: Vec<f64>,
}

impl Buffers {
    fn new(codec: &Codec) -> Buffers {
        let scratch = codec.forward.get_scratch_len().max(codec.inverse.get_scratch_len());
        Buffers {
            time: codec.forward.make_input_vec(),
            audio: codec.forward.make_output_vec(),
            product: codec.forward.make_output_vec(),
            scratch: vec![Complex::default(); scratch],
            power: vec![1.0; codec.block],
        }
    }
}

fn energy(samples: &[f32]) -> f32 {
    samples.iter().map(|v| v * v).sum()
}

/// How far each value lies below the median of its 25 neighbours. The profile is a circle.
fn dips(profile: &[f64]) -> Vec<f64> {
    let n = profile.len();
    (0..n).map(|i| median((0..25).map(|k| profile[(i + n + k - 12) % n]).collect()) - profile[i]).collect()
}

fn highest(values: &[f64]) -> usize {
    (0..values.len()).fold(0, |best, i| if values[i] > values[best] { i } else { best })
}

pub fn median(mut values: Vec<f64>) -> f64 {
    values.sort_unstable_by(f64::total_cmp);
    let half = values.len() / 2;
    if values.len() % 2 == 1 { values[half] } else { (values[half - 1] + values[half]) / 2.0 }
}

/// The long-block filters of 11 of MP3's 32 subbands: 11 to 18.6 kHz at 44.1 kHz.
fn mp3_filters() -> Vec<Vec<f64>> {
    let mut half = vec![0.0, f64::from(MPEG_WINDOW[1])];
    for v in MPEG_WINDOW[2..].iter().map(|v| f64::from(*v)) {
        // undo the sign flips: the real curve is smooth
        let expected = 2.0 * half[half.len() - 1] - half[half.len() - 2];
        half.push(if (v - expected).abs() <= (v + expected).abs() { v } else { -v });
    }
    let lowpass: Vec<f64> = half.iter().chain(half[1..256].iter().rev()).copied().collect();

    let raw = |band: usize, k: usize| {
        let mut column = vec![0.0; 512 + 35 * 32];
        for i in 0..36 {
            let flip = if i % 2 == 1 && band % 2 == 1 { -1.0 } else { 1.0 };
            let window = (PI / 36.0 * (i as f64 + 0.5)).sin();
            let gain = flip * window * (PI / 72.0 * ((2 * i + 19) * (2 * k + 1)) as f64).cos();
            for (n, to) in column[i * 32..i * 32 + 512].iter_mut().enumerate() {
                let n = 511 - n;
                *to += gain * lowpass[n] * ((2 * band + 1) as f64 * PI / 64.0 * (n as f64 - 16.0)).cos();
            }
        }
        column
    };
    // alias reduction: MP3 mixes the 8 coefficients on each side of a subband edge
    const MIX: [f64; 8] = [-0.6, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037];
    let mut filters = Vec::new();
    for band in 16..27 {
        for k in 0..18 {
            let mut column = raw(band, k);
            let neighbour = match k {
                0..8 => Some((MIX[k], raw(band - 1, 17 - k), -1.0)),
                10.. => Some((MIX[17 - k], raw(band + 1, 17 - k), 1.0)),
                _ => None,
            };
            if let Some((c, other, sign)) = neighbour {
                let scale = 1.0 / (1.0 + c * c).sqrt();
                for (v, o) in column.iter_mut().zip(other) {
                    *v = scale * (*v + sign * c * o);
                }
            }
            let norm = column.iter().map(|v| v * v).sum::<f64>().sqrt();
            filters.push(column.iter().map(|v| v / norm).collect());
        }
    }
    filters
}

/// Every third long-block filter of AAC from 10 to 19 kHz, for a window with this rising half.
fn aac_filters(rising: &[f64]) -> Vec<Vec<f64>> {
    let window: Vec<f64> = rising.iter().chain(rising.iter().rev()).copied().collect();
    let wave = |n: usize, k: usize| (PI / 1024.0 * (n as f64 + 512.5) * (k as f64 + 0.5)).cos() / 512f64.sqrt();
    (480..900).step_by(3).map(|k| window.iter().enumerate().map(|(n, w)| w * wave(n, k)).collect()).collect()
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..60 {
        term *= (x / 2.0 / f64::from(k)).powi(2);
        sum += term;
    }
    sum
}

/// "MP3", "AAC", "Ogg" or None. Measured: genuine audio scores up to 6.4, and nearly every fake above 10.
pub fn find(left: &[f32], right: &[f32]) -> Option<&'static str> {
    scores(left, right).find(|(_, score, agree)| *score >= 10.0 && *agree).map(|(name, ..)| name)
}

pub fn scores(left: &[f32], right: &[f32]) -> impl Iterator<Item = (&'static str, f64, bool)> {
    let enough = left.len() >= 44100 * 8;
    CODECS.iter().filter(move |_| enough).map(move |codec| {
        let (score, agree) = codec.score(left, right);
        (codec.name, score, agree)
    })
}
