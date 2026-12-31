use ft8_embedded::{
    ApContext, ApStage, DecodeMethod, Depth, SLOT_SAMPLES, decode_slot, encode_frame, render_tx,
};

#[test]
fn transmit_slot_round_trips_through_chunks_crossing_the_slot_boundary() {
    use ft8_embedded::{Ft8Decoder, encode};

    let mut pcm = vec![1; 2 * SLOT_SAMPLES];
    encode("CQ K1ABC FN42", 1125.0, &mut pcm[..SLOT_SAMPLES]).unwrap();
    assert_eq!(pcm[0], 0);
    assert_eq!(pcm[SLOT_SAMPLES - 1], 0);
    pcm[SLOT_SAMPLES..].fill(0);

    let mut receiver = Ft8Decoder::new();
    assert!(receiver.decode(&pcm[..799]).is_none());
    assert!(receiver.decode(&pcm[799..SLOT_SAMPLES - 3]).is_none());
    let slot = receiver
        .decode(&pcm[SLOT_SAMPLES - 3..SLOT_SAMPLES + 7])
        .unwrap();
    assert!(slot.messages.iter().any(|m| {
        m.text == "CQ K1ABC FN42" && (m.freq_hz - 1125.0).abs() < 2.0 && m.snr_db.is_finite()
    }));
    assert!(
        receiver
            .decode(&pcm[SLOT_SAMPLES + 7..])
            .unwrap()
            .messages
            .is_empty()
    );
    assert!(receiver.decode(&[]).is_none());
}

#[test]
fn early_decode_keeps_buffered_samples_for_deep_decode() {
    use ft8_embedded::{EARLY_DECODE_SAMPLES, Ft8Decoder, encode};

    let mut pcm = vec![0; SLOT_SAMPLES];
    encode("CQ K1ABC FN42", 1125.0, &mut pcm).unwrap();
    let mut receiver = Ft8Decoder::new();
    for chunk in pcm[..EARLY_DECODE_SAMPLES - 800].chunks(800) {
        assert!(receiver.decode(chunk).is_none());
    }
    assert!(receiver.preview().is_none());
    assert!(
        receiver
            .decode(&pcm[EARLY_DECODE_SAMPLES - 800..EARLY_DECODE_SAMPLES])
            .is_none()
    );
    let preview = receiver.preview().unwrap();
    assert!(
        preview
            .messages
            .iter()
            .any(|row| row.text == "CQ K1ABC FN42")
    );
    let final_slot = receiver.decode(&pcm[EARLY_DECODE_SAMPLES..]).unwrap();
    assert!(
        final_slot
            .messages
            .iter()
            .any(|row| row.text == "CQ K1ABC FN42")
    );
}

#[test]
fn tune_is_a_phase_continuous_single_tone_across_chunks() {
    use ft8_embedded::TuneTone;

    let mut whole = [0; 32];
    TuneTone::default().render(12_000, &mut whole).unwrap();
    assert_eq!(&whole[..16], &whole[16..]);
    assert_eq!(whole.iter().copied().max(), Some(12_000));
    let mut chunked = [0; 32];
    let mut tone = TuneTone::default();
    tone.render(12_000, &mut chunked[..7]).unwrap();
    tone.render(12_000, &mut chunked[7..]).unwrap();
    assert_eq!(chunked, whole);

    let mut at_1000_hz = [0; 16];
    TuneTone::new(1000.0)
        .unwrap()
        .render(8000, &mut at_1000_hz)
        .unwrap();
    assert_eq!(&at_1000_hz[..8], &at_1000_hz[8..]);
    assert_eq!(at_1000_hz[2], 8000);
    assert!(TuneTone::new(4000.0).is_err());
}

#[test]
fn shifted_transmit_round_trips() {
    let frame = encode_frame("CQ K1ABC FN42").unwrap();
    let mut slot = vec![0; SLOT_SAMPLES];
    let start = frame.start_sample();
    render_tx(
        &frame,
        1000.0,
        125.0,
        12_000,
        &mut slot[start..start + frame.samples()],
    )
    .unwrap();
    let results = decode_slot(&slot, Depth::Balanced, None).unwrap();
    assert!(results.iter().any(|r| {
        r.text().as_deref() == Some(frame.text()) && (r.metadata.freq_hz - 1125.0).abs() < 2.0
    }));
}

fn noise_slot(mut seed: u64, sigma: f32) -> Vec<i16> {
    (0..SLOT_SAMPLES)
        .map(|_| {
            let mut sum = 0.0;
            for _ in 0..12 {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                sum += (seed >> 40) as f32 / 16_777_216.0;
            }
            ((sum - 6.0) * sigma) as i16
        })
        .collect()
}

#[test]
fn qso_context_recovers_a_weak_report() {
    let frame = encode_frame("K1ABC W9XYZ RR73").unwrap();
    let context = ApContext::new("K1ABC", "W9XYZ", ApStage::Rogers, 1500.0, 0.0).unwrap();
    let start = frame.start_sample();
    let noise = noise_slot(27, 3000.0);
    let mut slot = noise.clone();
    let mut signal = vec![0; frame.samples()];
    render_tx(&frame, 1500.0, 0.0, 300, &mut signal).unwrap();
    for (n, s) in slot[start..].iter_mut().zip(signal) {
        *n = n.saturating_add(s);
    }

    let blind = decode_slot(&slot, Depth::Fast, None).unwrap();
    assert!(
        !blind
            .iter()
            .any(|r| r.text().as_deref() == Some(frame.text()))
    );
    let assisted = decode_slot(&slot, Depth::Fast, Some(context)).unwrap();
    assert!(assisted.iter().any(|r| {
        r.text().as_deref() == Some(frame.text())
            && matches!(r.metadata.method, Some(DecodeMethod::Ap { .. }))
    }));
    let noise_only = decode_slot(&noise, Depth::Fast, Some(context)).unwrap();
    assert!(noise_only.is_empty());
    let deep = decode_slot(&slot, Depth::Deep, Some(context)).unwrap();
    assert!(
        deep.iter()
            .any(|r| r.text().as_deref() == Some(frame.text()))
    );
    assert!(
        decode_slot(&noise, Depth::Deep, Some(context))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn deep_recovers_overlapping_stations_without_context() {
    let mut slot = noise_slot(19, 1000.0);
    let stations = [
        ("CQ K1ABC FN42", 1170.5, 3600, -0.12),
        ("JA1ABC JH3XYZ R-12", 1183.75, 200, 0.17),
        ("CQ DL1ABC JO31", 2976.3, 180, 0.05),
    ];
    for (text, frequency, amplitude, dt) in stations {
        let frame = encode_frame(text).unwrap();
        let mut signal = vec![0; frame.samples()];
        render_tx(&frame, frequency, 0.0, amplitude, &mut signal).unwrap();
        let start = (frame.start_sample() as f32 + 8000.0 * dt) as usize;
        for (n, s) in slot[start..].iter_mut().zip(signal) {
            *n = n.saturating_add(s);
        }
    }
    let rows = decode_slot(&slot, Depth::Deep, None).unwrap();
    assert_eq!(rows.len(), stations.len(), "{rows:?}");
    for (text, frequency, _, dt) in stations {
        assert!(
            rows.iter().any(|r| r.text().as_deref() == Some(text)
                && (r.metadata.freq_hz - frequency).abs() <= 3.125
                && (r.metadata.dt_sec - dt).abs() <= 0.16),
            "{text} missing from {rows:?}"
        );
    }
}

#[test]
fn deep_handles_empty_and_incomplete_slots() {
    assert!(matches!(
        decode_slot(&[], Depth::Deep, None),
        Err(ft8_embedded::Error::InvalidSlotLength)
    ));
    let silent = vec![0; SLOT_SAMPLES];
    assert!(decode_slot(&silent, Depth::Deep, None).unwrap().is_empty());
}
