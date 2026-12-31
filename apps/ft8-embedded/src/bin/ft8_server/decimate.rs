//! 48 kHz to 8 kHz conversion: a Kaiser-windowed sinc low-pass, then every
//! sixth sample.
use std::f64::consts::PI;

pub const FACTOR: usize = 6;
pub const INPUT_RATE: u32 = 48_000;
/// Flat to 3.4 kHz and 80 dB down from 4.6 kHz. What lies between folds back
/// above 3.4 kHz, outside the 200–3000 Hz that is decoded.
const TAPS: usize = 201;
const CUTOFF_HZ: f64 = 4000.0;
const KAISER_BETA: f64 = 7.857;

pub struct Decimator {
    taps: [f32; TAPS],
    /// The last inputs still needed, starting with silence.
    history: Vec<f32>,
    /// Inputs to skip before the next output.
    skip: usize,
}

/// Modified Bessel function of the first kind, order zero.
fn bessel_i0(x: f64) -> f64 {
    let mut term = 1.0;
    let mut sum = 1.0;
    for k in 1..50 {
        term *= (x / (2.0 * f64::from(k))).powi(2);
        sum += term;
    }
    sum
}

impl Decimator {
    pub fn new() -> Self {
        let middle = (TAPS / 2) as f64;
        let cutoff = 2.0 * CUTOFF_HZ / f64::from(INPUT_RATE);
        let taps: Vec<f64> = (0..TAPS)
            .map(|n| {
                let t = n as f64 - middle;
                let sinc = if t == 0.0 {
                    cutoff
                } else {
                    (PI * cutoff * t).sin() / (PI * t)
                };
                sinc * bessel_i0(KAISER_BETA * (1.0 - (t / middle).powi(2)).max(0.0).sqrt())
            })
            .collect();
        let gain: f64 = taps.iter().sum();
        Self {
            taps: std::array::from_fn(|n| (taps[n] / gain) as f32),
            history: vec![0.0; TAPS - 1],
            skip: 0,
        }
    }

    /// Filter samples in chronological order; any chunk length is accepted.
    pub fn process(&mut self, input: &[i16], output: &mut Vec<i16>) {
        self.history
            .extend(input.iter().map(|&sample| f32::from(sample)));
        let mut start = self.skip;
        while start + TAPS <= self.history.len() {
            // The taps are symmetric, so no reversal is needed.
            let sum: f32 = self.history[start..start + TAPS]
                .iter()
                .zip(&self.taps)
                .map(|(sample, tap)| sample * tap)
                .sum();
            output.push(sum.round().clamp(-32768.0, 32767.0) as i16);
            start += FACTOR;
        }
        let consumed = start.min(self.history.len());
        self.history.drain(..consumed);
        self.skip = start - consumed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Output level in dB for a tone, after the filter has settled.
    fn response(hz: f64) -> f64 {
        const PEAK: f64 = 30_000.0;
        let input: Vec<i16> = (0..48_000)
            .map(|n| (PEAK * (2.0 * PI * hz * f64::from(n) / 48_000.0).sin()).round() as i16)
            .collect();
        let mut output = Vec::new();
        Decimator::new().process(&input, &mut output);
        assert_eq!(output.len(), 8_000);
        let settled = &output[100..];
        let power = settled.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
        10.0 * (2.0 * power / settled.len() as f64 / PEAK.powi(2))
            .max(1e-12)
            .log10()
    }

    #[test]
    fn keeps_the_ft8_band_and_removes_what_would_alias() {
        for hz in [200.0, 1500.0, 3000.0, 3400.0] {
            assert!(response(hz).abs() < 0.05, "{hz} Hz: {} dB", response(hz));
        }
        for hz in [4600.0, 5000.0, 6500.0, 9500.0, 14_500.0, 23_000.0] {
            assert!(response(hz) < -75.0, "{hz} Hz: {} dB", response(hz));
        }
    }

    #[test]
    fn chunk_boundaries_do_not_change_the_output() {
        let input: Vec<i16> = (0..9_600_i32).map(|n| (n * 7919 % 20_011) as i16).collect();
        let mut whole = Vec::new();
        Decimator::new().process(&input, &mut whole);
        let mut parts = Vec::new();
        let mut decimator = Decimator::new();
        for chunk in input.chunks(77) {
            decimator.process(chunk, &mut parts);
        }
        assert_eq!(whole.len(), 1_600);
        assert_eq!(whole, parts);
    }
}
