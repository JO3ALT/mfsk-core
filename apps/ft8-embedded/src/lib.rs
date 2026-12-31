//! FT8 for embedded targets with an allocator and mono 8 kHz PCM.
#![no_std]

extern crate alloc;
pub mod sequence;
pub mod slot;
use alloc::{boxed::Box, collections::VecDeque, string::String, vec::Vec};
use mfsk_core::engine::{fft, tx};
use mfsk_core::ft8::decode_block::{CellsOptions, Ft8Rate, decode_block_cells_with, decode_deep};
use mfsk_core::msg::{hash_table::CallsignHashTable, wsjt77::unpack77_learn};
use mfsk_core::{Ft8, Mode, encoder};

pub use mfsk_core::encoder::EncodeError;
pub use mfsk_core::engine::frame::{DecodeMethod, DecodeResult};
pub use mfsk_core::ft8::decode_block::{ApContext, ApStage};

pub const SAMPLE_RATE: u32 = 8_000;
pub const SLOT_SAMPLES: usize = 15 * SAMPLE_RATE as usize;
pub const EARLY_DECODE_SAMPLES: usize = 106_400; // 13.3 seconds at 8 kHz.

/// A phase-continuous single tone at 8 kHz PCM. In USB it produces one RF carrier.
pub struct TuneTone {
    phase: f64,
    step: f64,
}

impl Default for TuneTone {
    fn default() -> Self {
        Self::new(1500.0).expect("the default tune frequency is in band")
    }
}

impl TuneTone {
    pub fn new(frequency_hz: f32) -> Result<Self, Error> {
        if !frequency_hz.is_finite()
            || frequency_hz <= 0.0
            || frequency_hz >= SAMPLE_RATE as f32 / 2.0
        {
            return Err(Error::InvalidFrequency);
        }
        Ok(Self {
            phase: 0.0,
            step: core::f64::consts::TAU * f64::from(frequency_hz) / f64::from(SAMPLE_RATE),
        })
    }

    pub fn render(&mut self, peak: i16, pcm: &mut [i16]) -> Result<(), Error> {
        if peak < 0 {
            return Err(Error::InvalidAmplitude);
        }
        for sample in pcm {
            *sample = libm::round(f64::from(peak) * libm::sin(self.phase)) as i16;
            self.phase += self.step;
            if self.phase >= core::f64::consts::TAU {
                self.phase -= core::f64::consts::TAU;
            }
        }
        Ok(())
    }
}

pub struct Frame(encoder::Encoded);

impl Frame {
    pub fn tones(&self) -> &[u8] {
        self.0.tones()
    }

    pub fn text(&self) -> &str {
        self.0.text()
    }

    pub fn samples(&self) -> usize {
        self.0.synth_len(SAMPLE_RATE)
    }

    pub fn start_sample(&self) -> usize {
        self.0.tx_buffer_start(SAMPLE_RATE)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSlotLength,
    InvalidFrequency,
    InvalidAmplitude,
    InvalidOutputLength,
    DecodeUnavailable,
}

pub fn encode_frame(message: &str) -> Result<Frame, EncodeError> {
    encoder::encode(Mode::Ft8, message).map(Frame)
}

#[derive(Debug)]
pub enum SlotEncodeError {
    Message(EncodeError),
    InvalidFrequency,
    InvalidOutputLength,
}

/// Generate an entire transmit slot at 8 kHz, including leading and trailing silence.
/// `frequency_hz` is the absolute frequency of the lowest tone.
pub fn encode(message: &str, frequency_hz: f32, pcm: &mut [i16]) -> Result<(), SlotEncodeError> {
    if pcm.len() != SLOT_SAMPLES {
        return Err(SlotEncodeError::InvalidOutputLength);
    }
    if !frequency_hz.is_finite() || frequency_hz <= 0.0 || frequency_hz + 50.0 >= 4000.0 {
        return Err(SlotEncodeError::InvalidFrequency);
    }
    let frame = encode_frame(message).map_err(SlotEncodeError::Message)?;
    let start = frame.start_sample();
    pcm.fill(0);
    tx::synthesize_i16_into::<Ft8>(
        &mut pcm[start..start + frame.samples()],
        frame.tones(),
        SAMPLE_RATE,
        frequency_hz,
        12_000,
    );
    Ok(())
}

/// Render the frame with its lowest tone at `tone0_hz + offset_hz`.
/// Put the returned PCM at `frame.start_sample()` within the transmit slot.
pub fn render_tx(
    frame: &Frame,
    tone0_hz: f32,
    offset_hz: f32,
    amplitude: i16,
    output: &mut [i16],
) -> Result<(), Error> {
    let frequency = tone0_hz + offset_hz;
    if !frequency.is_finite() || frequency <= 0.0 || frequency + 50.0 >= SAMPLE_RATE as f32 / 2.0 {
        return Err(Error::InvalidFrequency);
    }
    if amplitude < 0 {
        return Err(Error::InvalidAmplitude);
    }
    if output.len() != frame.samples() {
        return Err(Error::InvalidOutputLength);
    }
    tx::synthesize_i16_into::<Ft8>(output, frame.tones(), SAMPLE_RATE, frequency, amplitude);
    Ok(())
}

/// Decoder budget. Deep mode keeps a residual copy of the slot, retries
/// candidates using phase information, and refits overlapping signals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Depth {
    Fast,
    #[default]
    Balanced,
    Deep,
}

/// One result with timing, frequency, SNR, and decode method (including AP).
#[derive(Debug)]
pub struct Reception {
    pub metadata: DecodeResult,
}

impl Reception {
    pub fn text(&self) -> Option<String> {
        mfsk_core::msg::wsjt77::unpack77(self.metadata.message77())
    }
}

/// Decode one UTC-aligned 15-second slot in the 200–3000 Hz audio band.
/// Supply the current QSO context only while its frequency and timing remain valid.
pub fn decode_slot(
    audio: &[i16],
    depth: Depth,
    context: Option<ApContext>,
) -> Result<Vec<Reception>, Error> {
    if audio.len() != SLOT_SAMPLES {
        return Err(Error::InvalidSlotLength);
    }
    let rows = if depth == Depth::Deep {
        let search = CellsOptions::PLAIN.with_search_keep(100).search();
        decode_deep(audio, &search, context)
    } else {
        let mut options = if depth == Depth::Fast {
            CellsOptions::PLAIN
        } else {
            CellsOptions::p0_window()
        };
        options.ap_context = context;
        decode_block_cells_with(audio, Ft8Rate::Hz8000, &options.search(), &options)
    };
    rows.map(|rows| {
        rows.into_iter()
            .map(|metadata| Reception { metadata })
            .collect()
    })
    .ok_or(Error::DecodeUnavailable)
}

#[derive(Clone, Debug)]
pub struct DecodedMessage {
    pub text: String,
    pub snr_db: f32,
    pub freq_hz: f32,
}

#[derive(Debug)]
pub struct SlotResult {
    pub messages: Vec<DecodedMessage>,
}

/// Accept consecutive 8 kHz mono PCM chunks. Align the first sample of
/// a new receiver to the UTC start of an FT8 slot.
pub struct Ft8Decoder {
    audio: Vec<i16>,
    completed: VecDeque<SlotResult>,
    calls: HeardCalls,
}

/// Callsigns heard so far. FT8 sends one of two callsigns as a short hash when
/// the other is a compound or special one such as JA1ABC/1; without this memory
/// such a call reads `<...>`. Add the own call to recognise calls to it.
#[derive(Clone)]
pub struct HeardCalls(CallsignHashTable);

impl Default for HeardCalls {
    fn default() -> Self {
        Self(CallsignHashTable::new())
    }
}

impl HeardCalls {
    /// Hashes may collide, and the latest call wins: add the own call again
    /// before each slot.
    pub fn insert(&mut self, call: &str) {
        self.0.insert(call);
    }
}

impl Default for Ft8Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Ft8Decoder {
    pub fn new() -> Self {
        Self {
            audio: Vec::with_capacity(SLOT_SAMPLES),
            completed: VecDeque::new(),
            calls: HeardCalls::default(),
        }
    }

    /// Start with the callsigns heard by an earlier receiver.
    pub fn with_calls(calls: HeardCalls) -> Self {
        Self {
            calls,
            ..Self::new()
        }
    }

    /// The callsigns known after the slots decoded so far.
    pub fn calls(&self) -> &HeardCalls {
        &self.calls
    }

    /// Try a fast decode of the buffered slot after 13.3 seconds of audio.
    /// Call once per slot for an early result, then keep feeding chunks to
    /// `decode` for the complete Deep result. Neither the buffer nor the
    /// completed queue is consumed by this call.
    pub fn preview(&self) -> Option<SlotResult> {
        if self.audio.len() < EARLY_DECODE_SAMPLES {
            return None;
        }
        let mut audio = self.audio.clone();
        audio.resize(SLOT_SAMPLES, 0);
        let mut calls = self.calls.clone();
        decode_slot(&audio, Depth::Fast, None)
            .ok()
            .map(|rows| slot_result(rows, &mut calls))
    }

    /// Decode complete slots synchronously using Deep and return the oldest
    /// completed result. Pass an empty slice to drain any queued results.
    /// A completed slot with no stations has an empty message list.
    pub fn decode(&mut self, mut pcm: &[i16]) -> Option<SlotResult> {
        while !pcm.is_empty() {
            let n = pcm.len().min(SLOT_SAMPLES - self.audio.len());
            let (chunk, rest) = pcm.split_at(n);
            self.audio.extend_from_slice(chunk);
            pcm = rest;
            if self.audio.len() == SLOT_SAMPLES {
                let rows = decode_slot(&self.audio, Depth::Deep, None)
                    .expect("a complete 8 kHz slot and fixed search band are valid");
                self.audio.clear();
                self.completed.push_back(slot_result(rows, &mut self.calls));
            }
        }
        self.completed.pop_front()
    }
}

fn slot_result(rows: Vec<Reception>, calls: &mut HeardCalls) -> SlotResult {
    SlotResult {
        messages: rows
            .into_iter()
            .filter_map(|r| {
                Some(DecodedMessage {
                    text: unpack77_learn(r.metadata.message77(), &mut calls.0)?,
                    snr_db: r.metadata.snr_db,
                    freq_hz: r.metadata.freq_hz,
                })
            })
            .collect(),
    }
}

// The cells pipeline only needs the transform sizes these portable planners support.
#[unsafe(no_mangle)]
extern "Rust" fn mfsk_core_make_default_fft_planner() -> Box<dyn fft::FftPlanner> {
    Box::new(fft::BuiltinPlanner)
}

#[unsafe(no_mangle)]
extern "Rust" fn mfsk_core_make_default_fft_planner_16() -> Box<dyn fft::FftPlanner16> {
    Box::new(fft::BuiltinPlanner16)
}
