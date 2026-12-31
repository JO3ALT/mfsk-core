// SPDX-License-Identifier: GPL-3.0-only
//! Phase-preserving retries for 8 kHz slots. Only the candidate being retried
//! needs a complex baseband. The two coarse searches use byte cells and a banded FFT.
use super::cd0_fir::{Cd0, Cd0Filters, fill_from_cd0};
use super::cells_flow::{View, keep_stronger};
use super::fill_symbol_spectra::SymMask;
use super::ft8dec_sic::{SubSig, add_signals, refine_places, subtract_hann, subtract_in_turn};
use super::process_candidates::process_candidate_with_scratch_ctx;
use super::types::{PassCtx, SAMPLE_RATE_HZ, StaircaseBp};
use super::{
    ApContext, CellTables, CellsWorker, DEFAULT_Q_THRESH, Found, Ft8BpScratch, Ft8Rate,
    GatedSearch, NFFT_SPEC, RETRY_MIN_SHIFT, SicStorage, SnrBaseline, coarse_sync_gated_cells,
    grid_of, same_place,
};
use crate::engine::dsp::fir_decimate::design_lowpass_kaiser;
use crate::engine::dsp::nco::Rotor;
use crate::engine::frame::DecodeMethod;
use crate::engine::trig;
use crate::engine::tx::message_to_tones;
use crate::engine::{scalar::Cmplx, source::SliceSource, sync::SyncCandidate};
use crate::ft8::Ft8;
use crate::ft8::decode::{DecodeDepth, DecodeResult};
use crate::ft8::params::{COSTAS, COSTAS_POS, DEFAULT_BP_MAX_ITER};
use crate::ft8::refine_fine::{CD0_LEN, fine_refine_3stage};
use alloc::{boxed::Box, vec, vec::Vec};
use num_complex::Complex;
#[cfg(not(feature = "std"))]
#[allow(unused_imports)]
use num_traits::Float;

const RATE: Ft8Rate = Ft8Rate::Hz8000;
const FS: f32 = 8000.0;
const DF: f32 = SAMPLE_RATE_HZ / NFFT_SPEC as f32;
const STEP: i64 = RATE.cells_nstep() as i64;
const PASSES: usize = 5;
type Spectra = [[Cmplx<f32>; 8]; 79];

// Fold mixing into a symmetric anti-aliasing filter. Only one complex
// sample per 40 PCM samples is needed. The output is centred on tone 0.
fn downsample(pcm: &[i16], freq: f32, taps: &[f32]) -> Cd0 {
    let mid = taps.len() / 2;
    let center = freq + 3.5 * 6.25;
    let mut mixer = Rotor::new(f64::from(center), FS, 0);
    let kernel: Vec<_> = taps[mid..]
        .iter()
        .map(|&h| {
            let (c, s) = mixer.next();
            (h * c, h * s)
        })
        .collect();
    let mut phase = Rotor::new(f64::from(freq), 200.0, 0);
    let mut cd0 = vec![Complex::default(); CD0_LEN];
    for (i, out) in cd0.iter_mut().enumerate() {
        let at = i * RATE.bin();
        if at >= pcm.len() + mid {
            break;
        }
        let mut re = 0.0;
        let mut im = 0.0;
        if at >= mid && at + mid < pcm.len() {
            let x = &pcm[at - mid..=at + mid];
            re = x[mid] as f32 * kernel[0].0;
            for d in 1..=mid {
                let a = x[mid + d] as f32;
                let b = x[mid - d] as f32;
                re += (a + b) * kernel[d].0;
                im += (a - b) * kernel[d].1;
            }
        } else {
            let lo = at.saturating_sub(mid);
            for (index, &v) in pcm[lo..(at + mid + 1).min(pcm.len())].iter().enumerate() {
                let j = lo + index;
                let (c, s) = kernel[j.abs_diff(at)];
                re += v as f32 * c;
                im += v as f32 * if j >= at { s } else { -s };
            }
        }
        let (c, s) = phase.next();
        *out = Complex::new(re, im) * Complex::new(c, s);
    }
    Cd0 { freq_hz: freq, cd0 }
}

// Validate list decodes on the 58 payload symbols only. Look for phase
// coherence over groups of up to ten symbols at one common frequency
// offset. Also accept high tone contrast on channels with fast fading.
fn data_evidence(cs: &Spectra, tones: &[u8], roots: &[Complex<f32>; 32]) -> bool {
    let mut energy = 0.0;
    let mut peaks = [0.0; 17];
    let mut count = 0;
    for first in [7, 43] {
        for start in (first..first + 29).step_by(10) {
            let mut sum = [Complex::<f32>::default(); 17];
            for j in start..(start + 10).min(first + 29) {
                let symbol = &cs[j];
                let total = symbol
                    .iter()
                    .map(|z| z.re * z.re + z.im * z.im)
                    .sum::<f32>();
                if total <= 0.0 {
                    continue;
                }
                let z = symbol[tones[j] as usize];
                let v = Complex::new(z.re, z.im) / total.sqrt();
                energy += v.norm_sqr();
                count += 1;
                for (bin, s) in sum.iter_mut().enumerate() {
                    // Test offsets -8..=8 in units of 6.25 / 32 Hz.
                    *s += v * roots[((bin + 32 - 8) * (j - start)) % 32];
                }
            }
            for (peak, s) in peaks.iter_mut().zip(sum) {
                *peak += s.norm_sqr();
            }
        }
    }
    // Multiplication by 8 measures contrast relative to the average
    // power of the eight bins. These are empirical acceptance thresholds.
    count > 0
        && energy > 0.0
        && (peaks.into_iter().fold(0.0, f32::max) >= 2.8 * energy
            || 8.0 * energy >= 3.5 * count as f32)
}

// Each tone spans an integral number of cycles. Sum the seven de-rotated
// symbols coherently within each sync block, allowing a new phase between
// blocks. A 32-point phase grid gives 6.25 / 32 Hz spacing.
fn align_blocks(band: &Cd0, dt: f32, roots: &[Complex<f32>; 32]) -> (f32, f32) {
    let center = ((dt + 0.5) * 200.0).round() as i32;
    let mut best = (0.0, dt, 0.0);
    for start in center - 12..=center + 12 {
        let mut power = [0.0; 25];
        for block in COSTAS_POS {
            let mut z = [Complex::<f32>::default(); 7];
            for (k, tone) in COSTAS.iter().enumerate() {
                let offset = start + ((block + k) * 32) as i32;
                if offset < 0 {
                    continue;
                }
                let Some(symbol) = band.cd0.get(offset as usize..offset as usize + 32) else {
                    continue;
                };
                for (i, &s) in symbol.iter().enumerate() {
                    z[k] += s * roots[(tone * i) % 32];
                }
            }
            for (i, p) in power.iter_mut().enumerate() {
                let mut sum = z[0];
                for (k, &v) in z.iter().enumerate().skip(1) {
                    sum += v * roots[((i + 32 - 12) * k) % 32];
                }
                *p += sum.norm_sqr();
            }
        }
        for (i, p) in power.into_iter().enumerate() {
            if p > best.0 {
                best = (
                    p,
                    start as f32 / 200.0 - 0.5,
                    (i as f32 - 12.0) * 6.25 / 32.0,
                );
            }
        }
    }
    (best.1, best.2)
}

// Pass tones 0..7 with one tone spacing of guard on each side. Rotate
// to the middle of the signal to use a real, symmetric, zero-delay FIR.
fn isolate(band: &mut Cd0, taps: &[f32]) {
    const CENTER: f32 = 3.5 * 6.25;
    band.shift_freq(CENTER);
    let mid = taps.len() / 2;
    let samples = band.cd0.clone();
    for (i, y) in band.cd0.iter_mut().enumerate() {
        let mut sum = samples[i] * taps[mid];
        for d in 1..=mid {
            let a = samples.get(i.wrapping_sub(d)).copied().unwrap_or_default();
            let b = samples.get(i + d).copied().unwrap_or_default();
            sum += (a + b) * taps[mid + d];
        }
        *y = sum;
    }
    band.shift_freq(-CENTER);
}

struct DeepWorker {
    filters: Cd0Filters,
    anti_alias: Vec<f32>,
    passband: Vec<f32>,
    roots: [Complex<f32>; 32],
    cs: Box<Spectra>,
    bp: Box<Ft8BpScratch>,
    pass: PassCtx,
}

impl DeepWorker {
    fn new(context: Option<ApContext>) -> Self {
        Self {
            filters: Cd0Filters::new(RATE),
            anti_alias: design_lowpass_kaiser(241, 100.0 / 8000.0, 6.0),
            passband: design_lowpass_kaiser(81, 28.125 / 200.0, 5.0),
            roots: core::array::from_fn(|k| {
                let phase = -core::f32::consts::TAU * k as f32 / 32.0;
                Complex::new(trig::cosf(phase), trig::sinf(phase))
            }),
            cs: vec![[Cmplx::default(); 8]; 79].try_into().unwrap(),
            bp: Box::new(Ft8BpScratch::new()),
            pass: PassCtx::FIRST
                .with_bp(StaircaseBp::FAITHFUL)
                .with_ladder_ap(false)
                .with_blind_cq(true)
                .with_ap_context(context),
        }
    }

    // A magnitude-only list decode can pass CRC on the wrong payload.
    // Check it on complex samples before using it to cancel a station.
    fn confirm(&mut self, pcm: &[i16], view: &View<'_>, found: &Found) -> bool {
        if matches!(found.res.method, Some(DecodeMethod::Bp)) {
            return true;
        }
        let tones: [u8; 79] = message_to_tones::<Ft8>(found.res.message77())
            .try_into()
            .expect("FT8 tones");
        let (freq, start) = view.refine(found.grid, &tones, DF, STEP);
        let band = downsample(pcm, freq, &self.anti_alias);
        [0.0, -0.015, 0.015].into_iter().any(|shift| {
            fill_from_cd0(
                &self.filters,
                &mut self.cs,
                &band,
                start as f32 / FS - 0.5 + shift,
                SymMask::DataOnly,
                None,
            );
            data_evidence(&self.cs, &tones, &self.roots)
        })
    }

    fn retry(
        &mut self,
        pcm: &[i16],
        candidate: &SyncCandidate,
    ) -> Option<(DecodeResult, SyncCandidate)> {
        let mut band = downsample(pcm, candidate.freq_hz, &self.anti_alias);
        isolate(&mut band, &self.passband);
        let fine = fine_refine_3stage(&band.cd0, candidate.dt_sec);
        let (dt, offset) = align_blocks(&band, candidate.dt_sec, &self.roots);
        // The two alignments are complementary on drifting and weak signals.
        // Retry the coherent alignment one sixteenth of a symbol either side.
        let trials = [
            (fine.dt_sec, fine.delf_hz),
            (dt, offset),
            (dt - 0.01, offset),
            (dt + 0.01, offset),
        ];
        for (trial, &(dt_sec, delta)) in trials.iter().enumerate() {
            if trials[..trial].contains(&(dt_sec, delta)) {
                continue;
            }
            let shift = candidate.freq_hz + delta - band.freq_hz;
            if shift != 0.0 {
                band.shift_freq(shift);
            }
            let refined = SyncCandidate {
                freq_hz: band.freq_hz,
                dt_sec,
                score: candidate.score,
            };
            // Metric 1 uses the same spectra as metric 0 and a stricter sync
            // threshold. If the first fill stopped early so will the second.
            let metrics = if trial < 2 { 2 } else { 1 };
            let result = (0..metrics).find_map(|metric| {
                process_candidate_with_scratch_ctx(
                    &mut self.cs,
                    &mut self.bp,
                    &refined,
                    |cs, c, mask| {
                        if metric == 0 {
                            fill_from_cd0(&self.filters, cs, &band, c.dt_sec, mask, None)
                        }
                    },
                    DecodeDepth::FULL,
                    DEFAULT_Q_THRESH,
                    DEFAULT_BP_MAX_ITER,
                    &[],
                    self.pass.round(metric),
                )
            });
            if let Some(res) = result
                && (matches!(res.method, Some(DecodeMethod::Bp))
                    || data_evidence(
                        &self.cs,
                        &message_to_tones::<Ft8>(res.message77()),
                        &self.roots,
                    ))
            {
                return Some((res, refined));
            }
        }
        None
    }
}

/// Search a 15-second, 8 kHz slot. Use the byte-cell search for the initial
/// decodes, then retry the remaining candidates on the complex waveform.
/// The input stays untouched. A second PCM slot is allocated for subtraction.
pub fn decode_deep(
    audio: &[i16],
    search: &GatedSearch,
    context: Option<ApContext>,
) -> Option<Vec<DecodeResult>> {
    if audio.len() != RATE.nmax() {
        return None;
    }
    let context = context.filter(|c| {
        (search.freq_min..=search.freq_max).contains(&c.freq_hz()) && c.dt_sec().is_finite()
    });
    let tables = CellTables::new();
    let mut worker = DeepWorker::new(context);
    let mut known: Vec<Found> = Vec::new();
    let mut residual = audio.to_vec();
    let mut baseline = None;
    let mut signals: Vec<SubSig> = Vec::new();
    let mut changed = 0;
    for round in 0..PASSES {
        // Run the 40 ms search in five bands before allocating the 80 ms
        // byte cells so the spectrogram and the cells never coexist.
        let alternate = super::coarse_sync_gated(&mut SliceSource(&residual), RATE, search, 5);
        let (candidates, cells) =
            coarse_sync_gated_cells(&mut SliceSource(&residual), RATE, search, 1)?;
        let base = baseline.get_or_insert_with(|| SnrBaseline::new(&cells, &tables));
        let before = known.len();
        let mut cell_worker = CellsWorker::new(&mut worker.cs, &mut worker.bp, &tables)
            .with_blind_cq(true)
            .with_ap_context(context);
        let depth = DecodeDepth {
            osd: true,
            ..DecodeDepth::EMBEDDED
        };
        cell_worker.decode_round(&cells, &candidates, 60, depth, RETRY_MIN_SHIFT, &mut known);
        cell_worker.decode_partner(&cells, depth, RETRY_MIN_SHIFT, &mut known);
        let view = View {
            claims: &[],
            cells: &cells,
            t: &tables,
        };
        for i in (before..known.len()).rev() {
            if !worker.confirm(&residual, &view, &known[i]) {
                known.remove(i);
            }
        }
        let mut attempts: Vec<&SyncCandidate> = Vec::new();
        for (candidate, _) in candidates
            .iter()
            .chain(&alternate)
            .filter(|(_, hs)| *hs >= 5)
        {
            if round > 0
                && !signals[changed..]
                    .iter()
                    .any(|s| (candidate.freq_hz - s.f0).abs() < 65.0)
            {
                continue;
            }
            if known[before..].iter().any(|f| {
                same_place(
                    f.res.freq_hz,
                    f.res.dt_sec,
                    candidate.freq_hz,
                    candidate.dt_sec,
                )
            }) {
                continue;
            }
            if attempts.iter().any(|c| {
                (c.freq_hz - candidate.freq_hz).abs() < 1.0
                    && (c.dt_sec - candidate.dt_sec).abs() < 0.06
            }) {
                continue;
            }
            attempts.push(candidate);
            if let Some((res, refined)) = worker.retry(&residual, candidate) {
                let grid = grid_of(&cells, &refined);
                keep_stronger(&cells, &tables, &mut known, before, Found { res, grid });
            }
        }
        // Always try the second fit if the original slot had any decodes.
        if known.len() == before && round != 1 {
            break;
        }
        changed = before;
        add_signals(&mut known, before, &view, base, &mut signals, DF, STEP, FS);
        if round + 1 == PASSES {
            break;
        }
        drop(cells);
        refine_places(
            &mut SliceSource(&residual),
            &known[before..],
            before,
            &mut signals,
            FS,
            0.0,
        );
        // Start from the original samples each time to avoid cancelling a
        // station twice. The first fit updates frequencies from phase steps.
        residual.copy_from_slice(audio);
        if round == 0 {
            let mut storage = SicStorage::new(RATE, signals.len());
            subtract_in_turn(&mut residual, RATE, &mut signals, &mut storage.scratch());
        } else {
            if round == 1 {
                changed = 0;
            }
            subtract_hann(&mut residual, &signals);
        }
    }
    Some(known.into_iter().map(|f| f.res).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tx::synthesize_i16;
    use crate::msg::wsjt77::pack77;

    #[test]
    fn complex_retry_finds_fractional_carrier_and_time_near_the_band_edges() {
        let worker = DeepWorker::new(None);
        let tones = message_to_tones::<Ft8>(&pack77("CQ", "K1ABC", "FN42").unwrap());
        for coarse in [206.25, 2993.75] {
            let pcm = synthesize_i16::<Ft8>(&tones, 8000, coarse + 1.2, 4000);
            let mut slot = vec![0; RATE.nmax()];
            slot[5080..5080 + pcm.len()].copy_from_slice(&pcm);
            let mut band = downsample(&slot, coarse, &worker.anti_alias);
            isolate(&mut band, &worker.passband);
            let (dt, df) = align_blocks(&band, 0.1, &worker.roots);
            assert!((dt - 0.135).abs() < 0.01, "DT {dt}");
            assert!((df - 1.2).abs() < 0.2, "offset {df}");
        }
    }

    #[test]
    fn sync_symbols_alone_do_not_validate_a_payload() {
        let mut worker = DeepWorker::new(None);
        let tones = message_to_tones::<Ft8>(&pack77("CQ", "K1ABC", "FN42").unwrap());
        for start in COSTAS_POS {
            for (i, tone) in COSTAS.iter().enumerate() {
                worker.cs[start + i][*tone].re = 100.0;
            }
        }
        assert!(!data_evidence(&worker.cs, &tones, &worker.roots));
        for (s, &tone) in worker.cs.iter_mut().zip(&tones) {
            s[tone as usize].re = 10.0;
        }
        assert!(data_evidence(&worker.cs, &tones, &worker.roots));
    }
}
