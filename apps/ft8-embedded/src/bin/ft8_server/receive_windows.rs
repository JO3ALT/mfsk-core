use super::{Server, devices, scale_input};
use ft8_embedded::sequence::Transmission;
use ft8_embedded::slot::{Action, SLOT_MS};
use ft8_embedded::{SLOT_SAMPLES, encode};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// 13.9 s: recording starts with the slot, so this covers a signal up to 0.7 s
/// late and leaves about a second to decode before transmitting.
const PREVIEW_SAMPLES: usize = 111_200;

enum Audio {
    Chunk(Vec<u8>),
    Complete,
}

struct Slot {
    number: u64,
    generation: u64,
    audio: mpsc::Receiver<Audio>,
}

pub(super) fn worker(state: &Mutex<Server<'_>>, shutdown: &AtomicBool) {
    thread::scope(|scope| {
        let (slots_tx, slots_rx) = mpsc::sync_channel(1);
        scope.spawn(move || {
            for slot in slots_rx {
                decode(state, slot);
            }
        });
        while !shutdown.load(Ordering::Acquire) {
            let (capture, tx, abort) = {
                let mut state = state.lock().expect("server mutex");
                let abort = Arc::clone(&state.rx_abort);
                abort.store(false, Ordering::Release);
                state.disarm_without_console();
                let live = match (state.audio_out, &state.rig) {
                    (Some(device), Some(rig)) if !state.tx_test => Some((
                        device,
                        Arc::clone(rig),
                        state.ptt_mode,
                        Arc::clone(&state.tx_level),
                    )),
                    _ => None,
                };
                let plan = (state.tx_test || live.is_some())
                    .then(|| state.sequence.next_tx().cloned())
                    .flatten();
                let action = if state.tuning() {
                    None
                } else {
                    devices::utc_ms()
                        .ok()
                        .and_then(|now| state.scheduler.poll(now, plan.is_some()))
                };
                let (capture, tx) = match (action, state.audio_in, plan) {
                    (Some(Action::Receive { slot }), Some(device), _) => {
                        state.activity = "RX";
                        state.automatic_error.clear();
                        (
                            Some((slot, state.rx_generation, device, state.rig.clone())),
                            None,
                        )
                    }
                    (Some(Action::Transmit { slot }), _, Some(previous_plan)) => {
                        state.apply_timed_caller(slot);
                        let plan = state.sequence.next_tx().cloned().unwrap_or(previous_plan);
                        state.activity = if live.is_some() { "TX" } else { "TX TEST" };
                        state.started_tx = Some((slot, plan.clone()));
                        state.live_pcm.clear();
                        state.automatic_error.clear();
                        (
                            None,
                            Some((slot, plan, state.plan_revision, state.halt.tx_flag(), live)),
                        )
                    }
                    _ => (None, None),
                };
                (capture, tx, abort)
            };
            if let Some((slot, plan, revision, armed, live)) = tx {
                if let Some((device, rig, ptt_mode, level)) = live {
                    let result =
                        super::send_slot(&rig, device, ptt_mode, &level, slot, &plan, &armed);
                    state
                        .lock()
                        .expect("server mutex")
                        .complete_tx(slot, plan, revision, result);
                } else {
                    simulate_tx(state, shutdown, slot, plan, revision, &armed);
                }
            }
            if let Some((number, generation, device, rig)) = capture {
                let started = Instant::now();
                let start_delay = devices::utc_ms()
                    .unwrap_or(number * SLOT_MS)
                    .saturating_sub(number * SLOT_MS);
                let cutoff =
                    started + Duration::from_millis(14_750_u64.saturating_sub(start_delay));
                let (tx, audio) = mpsc::channel();
                if slots_tx
                    .try_send(Slot {
                        number,
                        generation,
                        audio,
                    })
                    .is_err()
                {
                    let mut state = state.lock().expect("server mutex");
                    state.activity = "IDLE";
                    state.automatic_error = "RX decode queue is full".into();
                    eprintln!("RX slot {number}: decode queue is full");
                    continue;
                }
                let stopped = || shutdown.load(Ordering::Acquire) || abort.load(Ordering::Acquire);
                let result = (|| {
                    if let Some(rig) = rig {
                        rig.require_rx()?;
                        rig.restore_rx()?;
                    }
                    let mut first_chunk = true;
                    devices::capture_chunks(device, cutoff, &stopped, |chunk| {
                        if first_chunk {
                            first_chunk = false;
                            eprintln!(
                                "RX slot {number}: dispatch +{start_delay} ms, first 100 ms of PCM at +{} ms",
                                start_delay as u128 + started.elapsed().as_millis()
                            );
                        }
                        let mut state = state.lock().expect("server mutex");
                        if state.rx_generation == generation {
                            let adjusted: Vec<u8> = chunk
                                .as_chunks::<2>()
                                .0
                                .iter()
                                .flat_map(|&bytes| {
                                    scale_input(i16::from_le_bytes(bytes), state.input_level)
                                        .to_le_bytes()
                                })
                                .collect();
                            state.publish_live_pcm(number, &adjusted);
                            let _ = tx.send(Audio::Chunk(adjusted));
                        }
                    })
                })();
                let mut state = state.lock().expect("server mutex");
                state.activity = "IDLE";
                match result {
                    Ok(raw) => {
                        eprintln!(
                            "RX slot {number}: capture {} ms, {} samples",
                            started.elapsed().as_millis(),
                            raw.len() / 2
                        );
                        let _ = tx.send(Audio::Complete);
                    }
                    // The operator chose a station to call in this slot.
                    Err(error)
                        if error.kind() == io::ErrorKind::Interrupted
                            && abort.load(Ordering::Acquire) => {}
                    Err(error) => {
                        eprintln!("RX slot {number}: {error}");
                        if state.rx_generation == generation {
                            state.invalidate_pending_rx();
                            state.automatic_error =
                                error.to_string().replace(['\r', '\n', '\t'], " ");
                            if error.kind() != std::io::ErrorKind::TimedOut {
                                state.scheduler.set_monitoring(false, 0);
                            }
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        drop(slots_tx);
    });
}

fn simulate_tx(
    state: &Mutex<Server<'_>>,
    shutdown: &AtomicBool,
    slot: u64,
    plan: Transmission,
    revision: u64,
    armed: &AtomicBool,
) {
    let end_ms = slot * SLOT_MS + 14_000;
    let left = end_ms.saturating_sub(devices::utc_ms().unwrap_or(end_ms));
    let deadline = Instant::now() + Duration::from_millis(left);
    let mut pcm = vec![0; SLOT_SAMPLES];
    let waveform = encode(&plan.text, super::TX_AUDIO_CENTER_HZ, &mut pcm);
    if waveform.is_ok() {
        while Instant::now() < deadline
            && armed.load(Ordering::Acquire)
            && !shutdown.load(Ordering::Acquire)
        {
            thread::sleep(Duration::from_millis(10));
        }
    }
    let mut state = state.lock().expect("server mutex");
    state.activity = "IDLE";
    if let Err(error) = waveform {
        state.automatic_error = format!("TX test encode: {error:?}");
        state.disarm();
    } else if armed.load(Ordering::Acquire) && !shutdown.load(Ordering::Acquire) {
        if state.plan_revision == revision && state.sequence.next_tx() == Some(&plan) {
            state.sequence.transmitted();
        }
        state.latest_tx = Some((slot, plan));
    } else {
        state.failed_tx = Some(slot);
    }
}

fn decode(state: &Mutex<Server<'_>>, slot: Slot) {
    let mut decoder = state.lock().expect("server mutex").decoder();
    let mut pcm = Vec::with_capacity(SLOT_SAMPLES);
    let mut preview_attempted = false;
    for audio in slot.audio {
        match audio {
            Audio::Chunk(raw) => {
                let start = pcm.len();
                pcm.extend(
                    raw.as_chunks::<2>()
                        .0
                        .iter()
                        .copied()
                        .map(i16::from_le_bytes),
                );
                decoder.decode(&pcm[start..]);
                if !preview_attempted && pcm.len() >= PREVIEW_SAMPLES {
                    preview_attempted = true;
                    let started = Instant::now();
                    if let Some(preview) =
                        decoder.preview().filter(|rows| !rows.messages.is_empty())
                    {
                        eprintln!(
                            "RX slot {}: preview {} ms, {} stations",
                            slot.number,
                            started.elapsed().as_millis(),
                            preview.messages.len()
                        );
                        let mut state = state.lock().expect("server mutex");
                        if state.rx_generation == slot.generation {
                            state.publish_early(preview, slot.number);
                        }
                    }
                }
            }
            Audio::Complete => {
                if state.lock().expect("server mutex").rx_generation != slot.generation {
                    return;
                }
                let started = Instant::now();
                let samples = pcm.len();
                pcm.resize(SLOT_SAMPLES, 0);
                let rows = decoder
                    .decode(&pcm[samples..])
                    .expect("capture has one slot");
                eprintln!(
                    "RX slot {}: Deep {} ms, {} stations",
                    slot.number,
                    started.elapsed().as_millis(),
                    rows.messages.len()
                );
                let mut state = state.lock().expect("server mutex");
                state.heard_calls = decoder.calls().clone();
                if state.rx_generation != slot.generation {
                    return;
                }
                state.publish_rx(rows, Some(slot.number));
                state.latest_pcm = Some(pcm);
                if let Err(error) = state.log_contact() {
                    state.automatic_error = error.to_string();
                }
                return;
            }
        }
    }
}
