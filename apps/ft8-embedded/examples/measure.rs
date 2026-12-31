//! Offline comparator for tools/compare.py. Input is little-endian 12 kHz mono PCM.
//! With a message and frequency as arguments, emit a clean 12 kHz signal.
use ft8_embedded::{Depth, decode_slot};
use mfsk_core::engine::dsp::resample::resample_to_8k;
use mfsk_core::ft8::decode_block::{CellsOptions, Ft8Rate, decode_block_cells_with};
use std::io::{self, Read, Write};

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    if let Some(message) = first.as_deref().filter(|s| *s != "--baseline") {
        let frequency = args.next().unwrap().parse().unwrap();
        let frame = ft8_embedded::encode_frame(message).unwrap();
        let signal = mfsk_core::engine::tx::synthesize_i16::<mfsk_core::Ft8>(
            frame.tones(),
            12_000,
            frequency,
            30_000,
        );
        let bytes: Vec<_> = signal.into_iter().flat_map(i16::to_le_bytes).collect();
        return io::stdout().write_all(&bytes);
    }
    let mut pcm = Vec::new();
    io::stdin().read_to_end(&mut pcm)?;
    assert_eq!(pcm.len(), 360_000);
    let samples: Vec<_> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
        .collect();
    let audio = resample_to_8k(&samples, 12000);
    let rows = if first.is_some() {
        let opts = CellsOptions::p1_late();
        decode_block_cells_with(&audio, Ft8Rate::Hz8000, &opts.search(), &opts)
            .unwrap()
            .into_iter()
            .map(|metadata| ft8_embedded::Reception { metadata })
            .collect()
    } else {
        decode_slot(&audio, Depth::Deep, None).unwrap()
    };
    for row in rows {
        let r = &row.metadata;
        println!(
            "{:.2}\t{:.3}\t{:.1}\t{:?}\t{}",
            r.freq_hz,
            r.dt_sec,
            r.snr_db,
            r.method,
            row.text().expect("validated FT8 payload")
        );
    }
    Ok(())
}
