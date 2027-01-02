use super::{Server, devices, scale_input};
use ft8_embedded::SlotResult;
use ft8_embedded::sequence::Transmission;
use ft8_embedded::slot::Action;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

enum Job<'a> {
    Receive {
        slot: u64,
        generation: u64,
        input_level: u8,
        device: &'a str,
        rig: Option<Arc<devices::Rig>>,
    },
    Transmit {
        slot: u64,
        device: &'a str,
        rig: Arc<devices::Rig>,
        ptt_mode: u8,
        level: Arc<AtomicU8>,
        plan: Transmission,
        revision: u64,
        armed: Arc<AtomicBool>,
    },
}

enum Complete {
    Captured(u64, u64, Vec<i16>),
    Transmitted(u64, Transmission, u64, io::Result<()>),
}

impl Job<'_> {
    fn run(self) -> io::Result<Complete> {
        match self {
            Self::Receive {
                slot,
                generation,
                input_level,
                device,
                rig,
            } => {
                if let Some(rig) = rig {
                    rig.require_rx()?;
                    rig.restore_rx()?;
                }
                let mut pcm = devices::capture_early(device)?;
                for sample in &mut pcm {
                    *sample = scale_input(*sample, input_level);
                }
                Ok(Complete::Captured(slot, generation, pcm))
            }
            Self::Transmit {
                slot,
                device,
                rig,
                ptt_mode,
                level,
                plan,
                revision,
                armed,
            } => {
                let result = super::send_slot(&rig, device, ptt_mode, &level, slot, &plan, &armed);
                Ok(Complete::Transmitted(slot, plan, revision, result))
            }
        }
    }
}

pub(super) fn worker(state: &Mutex<Server<'_>>, shutdown: &AtomicBool) {
    thread::scope(|scope| {
        let (send, receive) = mpsc::sync_channel(1);
        scope.spawn(move || {
            while let Ok((slot, generation, pcm)) = receive.recv() {
                decode_capture(state, slot, generation, pcm);
            }
        });
        run_worker(state, shutdown, send);
    });
}

fn run_worker(
    state: &Mutex<Server<'_>>,
    shutdown: &AtomicBool,
    captured: mpsc::SyncSender<(u64, u64, Vec<i16>)>,
) {
    while !shutdown.load(Ordering::Acquire) {
        let job = {
            let mut state = state.lock().expect("server mutex");
            state.disarm_without_console();
            let now = devices::utc_ms().ok();
            let have_plan = state.sequence.next_tx().is_some();
            let action = now.and_then(|now| state.scheduler.poll(now, have_plan));
            if let Some(Action::Transmit { slot }) = action {
                state.apply_timed_caller(slot);
            }
            let plan = state.sequence.next_tx().cloned();
            let job = match action {
                Some(Action::Receive { slot }) => state.audio_in.map(|device| Job::Receive {
                    slot,
                    generation: state.rx_generation,
                    input_level: state.input_level,
                    device,
                    rig: state.rig.clone(),
                }),
                Some(Action::Transmit { slot }) => match (state.audio_out, &state.rig, plan) {
                    (Some(device), Some(rig), Some(plan)) => Some(Job::Transmit {
                        slot,
                        device,
                        rig: Arc::clone(rig),
                        ptt_mode: state.ptt_mode,
                        level: Arc::clone(&state.tx_level),
                        plan,
                        revision: state.plan_revision,
                        armed: state.halt.tx_flag(),
                    }),
                    _ => None,
                },
                _ => None,
            };
            if let Some(job) = &job {
                if let Job::Transmit { slot, plan, .. } = job {
                    state.started_tx = Some((*slot, plan.clone()));
                }
                state.activity = match job {
                    Job::Receive { .. } => "RX",
                    Job::Transmit { .. } => "TX",
                };
                state.automatic_error.clear();
            }
            job
        };
        if let Some(job) = job {
            let result = job.run();
            let mut state = state.lock().expect("server mutex");
            state.activity = "IDLE";
            match result {
                Ok(Complete::Captured(slot, generation, pcm)) => {
                    if generation == state.rx_generation
                        && captured.try_send((slot, generation, pcm)).is_err()
                    {
                        state.automatic_error = "RX decode queue is full".into();
                    }
                }
                Ok(Complete::Transmitted(slot, plan, revision, result)) => {
                    state.complete_tx(slot, plan, revision, result);
                }
                Err(err) => {
                    state.automatic_error = err.to_string().replace(['\r', '\n', '\t'], " ");
                    state.scheduler.set_monitoring(false, 0);
                }
            }
            if let Err(err) = state.log_contact() {
                state.automatic_error = err.to_string().replace(['\r', '\n', '\t'], " ");
                state.disarm();
            }
        }
        thread::sleep(Duration::from_millis(15));
    }
}

fn publish_rx(state: &mut Server<'_>, slot: u64, pcm: Vec<i16>, rows: SlotResult) {
    state.latest_pcm = Some(pcm);
    state.publish_rx(rows, Some(slot));
}

fn decode_capture(state: &Mutex<Server<'_>>, slot: u64, generation: u64, pcm: Vec<i16>) {
    let mut decoder = state.lock().expect("server mutex").decoder();
    decoder.decode(&pcm[..112_000]);
    if let Some(preview) = decoder.preview() {
        let mut state = state.lock().expect("server mutex");
        if state.rx_generation != generation {
            return;
        }
        state.publish_early(preview, slot);
    }
    let rows = decoder
        .decode(&pcm[112_000..])
        .expect("capture has one slot");
    let mut state = state.lock().expect("server mutex");
    state.heard_calls = decoder.calls().clone();
    if state.rx_generation == generation {
        publish_rx(&mut state, slot, pcm, rows);
        if let Err(error) = state.log_contact() {
            state.automatic_error = error.to_string();
            state.disarm();
        }
    }
}
