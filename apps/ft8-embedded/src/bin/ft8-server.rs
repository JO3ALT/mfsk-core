//! Host TCP adapter for the FT8 crate.
#[cfg_attr(windows, path = "ft8_server/receive_windows.rs")]
#[cfg_attr(not(windows), path = "ft8_server/automatic.rs")]
mod automatic;
#[cfg(any(windows, test))]
#[path = "ft8_server/decimate.rs"]
mod decimate;
#[path = "ft8_server/devices.rs"]
mod devices;
#[path = "ft8_server/devlist.rs"]
mod devlist;
#[path = "ft8_server/exchange_log.rs"]
mod exchange_log;
#[path = "ft8_server/hamlib.rs"]
mod hamlib;
#[path = "ft8_server/logbook.rs"]
mod logbook;
#[path = "ft8_server/names.rs"]
mod names;
#[cfg(windows)]
#[path = "ft8_server/wavein.rs"]
mod wavein;
#[cfg(windows)]
#[path = "ft8_server/waveout.rs"]
mod waveout;
#[path = "ft8_server/worked.rs"]
mod worked;
use ft8_embedded::sequence::{
    AutoSeq, Contact, Exchange, QsoOptions, Sequencer, Settings, Transmission,
};
use ft8_embedded::slot::{SLOT_MS, SlotScheduler, TxParity};
use ft8_embedded::{
    DecodedMessage, Ft8Decoder, HeardCalls, SLOT_SAMPLES, SlotResult, TuneTone, encode,
};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_REQUEST: usize = SLOT_SAMPLES * 4 + 512;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn scale_input(sample: i16, level: u8) -> i16 {
    (i32::from(sample) * i32::from(level) / 100) as i16
}

fn parse_switch(arg: &str) -> io::Result<bool> {
    match arg {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(invalid("expected 0 or 1")),
    }
}

fn config(path: &str) -> io::Result<BTreeMap<String, String>> {
    parse_config(&fs::read_to_string(path)?)
}

fn parse_config(contents: &str) -> io::Result<BTreeMap<String, String>> {
    let mut values = BTreeMap::new();
    for (index, line) in contents.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| invalid(format!("config line {}", index + 1)))?;
        if values
            .insert(key.trim().into(), value.trim().into())
            .is_some()
        {
            return Err(invalid(format!("duplicate setting at line {}", index + 1)));
        }
    }
    Ok(values)
}

const SETUP_KEYS: &[&str] = &[
    "call",
    "grid",
    "mode",
    "name",
    "auto_seq",
    "single_shot",
    "max_repeats",
    "cq_grid",
    "reply_grid",
    "cq_scope",
    "send_rrr",
    "strict_cq_scope",
    "caller_priority",
    "search_cq",
    "answer_worked",
    "treat_73_as_cq",
    "halt_if_peer_answers_other",
    "cq_repeats",
    "answer_cq_repeats",
    "answer_call_repeats",
    "roger_report_repeats",
    "final_repeats",
    "ant",
    "rig",
    "rig_model",
    "rig_port",
    "rig_speed",
    "audio_in",
    "audio_out",
    "tune_audio_out",
];

/// The radio of the configuration. Its port is opened by the first command, so
/// that settings can be checked while another server uses it.
fn open_rig<'a>(get: &impl Fn(&str) -> Option<&'a str>) -> io::Result<Option<devices::Rig>> {
    /// Opening the port and an unanswered command with its repeats fit in here.
    const WAIT: Duration = Duration::from_secs(4);
    let value = |key| get(key).filter(|value| !value.is_empty());
    if value("rigctld").is_some() {
        return Err(invalid(
            "rigctld= is no longer used: remove it and set rig_model and rig_port",
        ));
    }
    let Some(model) = value("rig_model") else {
        return Ok(None);
    };
    let model = model
        .parse()
        .map_err(|_| invalid("rig_model must be a Hamlib model number"))?;
    let conf = [("rig_pathname", "rig_port"), ("serial_speed", "rig_speed")]
        .into_iter()
        .filter_map(|(name, key)| Some((name, value(key)?)))
        .map(Ok)
        .chain(value("rig_conf").into_iter().flat_map(|conf| {
            conf.split(',').map(|item| {
                item.trim()
                    .split_once('=')
                    .ok_or_else(|| invalid("rig_conf must be name=value,name=value"))
            })
        }))
        .map(|item| {
            let (name, value) = item?;
            Ok((CString::new(name)?, CString::new(value)?))
        })
        .collect::<io::Result<_>>()?;
    let settings = hamlib::Settings { model, conf };
    let link = hamlib::connect(value("hamlib"), settings, WAIT)?;
    Ok(Some(devices::Rig::new(link)))
}

/// Log remarks that can change without restarting the server.
const NOTE_KEYS: &[&str] = &["ant", "rig"];

fn check_note(value: &str) -> io::Result<()> {
    if value.chars().count() > 60 {
        return Err(invalid("ANT and Rig are limited to 60 characters"));
    }
    Ok(())
}

fn setup_from_hex(arg: &str) -> io::Result<BTreeMap<String, String>> {
    if arg.is_empty() || arg.len() > 16_384 || !arg.len().is_multiple_of(2) {
        return Err(invalid(
            "SETUP requires at most 8192 bytes of hex-encoded settings",
        ));
    }
    let bytes = arg
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let hex = std::str::from_utf8(pair).map_err(io::Error::other)?;
            u8::from_str_radix(hex, 16).map_err(io::Error::other)
        })
        .collect::<io::Result<Vec<_>>>()?;
    let text = String::from_utf8(bytes).map_err(io::Error::other)?;
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(invalid("unexpected control character in settings"));
    }
    let values = parse_config(&text)?;
    if values.is_empty() {
        return Err(invalid("no settings supplied"));
    }
    for key in values.keys() {
        if !SETUP_KEYS.contains(&key.as_str()) {
            return Err(invalid(format!(
                "setting cannot be changed from GUI: {key}"
            )));
        }
    }
    Ok(values)
}

fn server_command(path: &Path) -> io::Result<std::process::Command> {
    let mut command = std::process::Command::new(std::env::current_exe()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command.arg(path);
    Ok(command)
}

fn validate_startup(path: &Path) -> io::Result<()> {
    let check = server_command(path)?.arg("--check-config").output()?;
    if !check.status.success() {
        return Err(invalid(format!(
            "config check failed: {}",
            String::from_utf8_lossy(&check.stderr).trim()
        )));
    }
    Ok(())
}

fn save_setup(path: &Path, changes: BTreeMap<String, String>) -> io::Result<()> {
    write_setup(path, changes, true)
}

fn write_setup(
    path: &Path,
    mut changes: BTreeMap<String, String>,
    validate: bool,
) -> io::Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;

    let path = path.canonicalize()?;
    let original = fs::read_to_string(&path)?;
    let mut updated = String::new();
    parse_config(&original)?;
    for line in original.split_inclusive('\n') {
        if let Some((key, _)) = line.split_once('=')
            && let Some(value) = changes.remove(key.trim())
        {
            if !value.is_empty() {
                use std::fmt::Write as _;
                let ending = if line.ends_with("\r\n") { "\r\n" } else { "\n" };
                write!(updated, "{key}={value}{ending}").unwrap();
            }
        } else {
            updated.push_str(line);
        }
    }
    if !changes.is_empty() && !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    for (key, value) in changes {
        if !value.is_empty() {
            use std::fmt::Write as _;
            writeln!(updated, "{key}={value}").unwrap();
        }
    }
    let permissions = fs::metadata(&path)?.permissions();
    let temp = path.with_file_name(format!(".ft8-server-{}.conf.tmp", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&temp)?;
    let result = (|| {
        file.write_all(updated.as_bytes())?;
        file.set_permissions(permissions)?;
        file.sync_all()?;
        drop(file);
        if validate {
            validate_startup(&temp)?;
        }
        fs::rename(&temp, &path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

/// The audio output level survives restarts in a small file beside the config.
fn level_path(config: &str) -> std::path::PathBuf {
    Path::new(config).with_extension("level")
}

fn load_level(config: &str) -> Option<u8> {
    let text = fs::read_to_string(level_path(config)).ok()?;
    text.trim().parse().ok().filter(|level| *level <= 100)
}

/// Starts the message shown while contacts wait to be written.
const LOG_BLOCKED: &str = "LOG BLOCKED, close the program using it";

const TX_AUDIO_CENTER_HZ: f32 = 1500.0;

fn pcm_row(out: &mut impl Write, tag: &str, pcm: &[i16]) -> io::Result<()> {
    use std::fmt::Write as _;
    let mut line = String::with_capacity(4 * pcm.len());
    for &sample in pcm {
        let [a, b] = sample.to_le_bytes();
        write!(line, "{a:02x}{b:02x}").unwrap();
    }
    writeln!(out, "{tag}\t{line}")
}

/// Encode and send one slot, keeping the audio near the center of the passband.
fn send_slot(
    rig: &devices::Rig,
    device: &str,
    ptt_mode: u8,
    level: &AtomicU8,
    slot: u64,
    plan: &Transmission,
    armed: &AtomicBool,
) -> io::Result<()> {
    let offset = (plan.frequency_hz - TX_AUDIO_CENTER_HZ).round() as i32;
    let mut pcm = vec![0; SLOT_SAMPLES];
    encode(&plan.text, plan.frequency_hz - offset as f32, &mut pcm)
        .map_err(|e| invalid(format!("{e:?}")))?;
    // The operator can ask for a slot that is already running.
    let limit = if devices::utc_ms()? > slot * SLOT_MS + devices::TX_LATE_LIMIT_MS {
        devices::TX_MID_SLOT_LIMIT_MS
    } else {
        devices::TX_LATE_LIMIT_MS
    };
    // Drop the trailing silence so PTT can release before the next RX slot.
    rig.transmit(
        device,
        ptt_mode,
        level,
        &pcm[..devices::TX_SAMPLES],
        offset,
        Some((slot * SLOT_MS, limit, armed)),
    )
}

struct Server<'a> {
    receiver: Ft8Decoder,
    heard_calls: HeardCalls,
    sequence: Sequencer<'a>,
    latest: Option<SlotResult>,
    rx_slot_id: u64,
    latest_rx_slot: Option<u64>,
    rx_history: VecDeque<(u64, Option<u64>, SlotResult)>,
    timed_caller: Option<(u64, DecodedMessage)>,
    rx_generation: u64,
    /// Ends the receive in progress, to transmit in the same slot.
    rx_abort: Arc<AtomicBool>,
    /// Slot during which the operator last chose a station.
    chosen_slot: Option<u64>,
    early_rx: Option<(u64, SlotResult)>,
    /// Where the contact that ended in this slot was heard: its last message is
    /// still to be shown.
    last_peer: Option<(Option<u64>, f32)>,
    /// The message of this slot that was taken for the peer's name.
    name_row: Option<(Option<u64>, String)>,
    /// A contact without a name, held until the final decode of its last slot.
    unnamed: Option<Contact>,
    early_revision: u64,
    #[cfg(windows)]
    live_pcm: VecDeque<(u64, u64, Vec<u8>)>,
    #[cfg(windows)]
    live_pcm_id: u64,
    own_name: Option<&'a str>,
    log: logbook::Logbook,
    worked: worked::Worked,
    /// The band of the dial when it was last read.
    band: Option<&'static str>,
    grid: &'a str,
    /// Peer and UTC start in seconds of the first completed transmission to it.
    qso_start: Option<(String, u64)>,
    audio_in: Option<&'a str>,
    audio_out: Option<&'a str>,
    rig: Option<Arc<devices::Rig>>,
    ptt_mode: u8,
    tx_test: bool,
    input_level: u8,
    tune_power: u8,
    /// Same value (audio output percent), read by the workers while a slot is on the air.
    tx_level: Arc<AtomicU8>,
    tune_until: Option<Instant>,
    tune_audio_out: Option<&'a str>,
    tune_request: Option<f32>,
    tune_active: bool,
    ptt_fault: bool,
    halt: Arc<Halt>,
    test_commands: bool,
    tx_parity: Option<u64>,
    config_path: &'a str,
    instance_id: u128,
    auto_seq: u8,
    exchange_log: exchange_log::ExchangeLog,
    restart_requested: bool,
    exit_requested: bool,
    /// The console polls while transmission is enabled.
    last_request: Instant,
    ant: String,
    rig_name: String,
    scheduler: SlotScheduler,
    activity: &'static str,
    plan_revision: u64,
    latest_pcm: Option<Vec<i16>>,
    latest_tx: Option<(u64, Transmission)>,
    /// The transmission on the air, or the last one.
    started_tx: Option<(u64, Transmission)>,
    /// The slot of the last transmission that was cut off or not sent at all.
    failed_tx: Option<u64>,
    automatic_error: String,
}

impl Server<'_> {
    fn prepare_restart(&mut self) -> io::Result<()> {
        if self.activity == "TX"
            || self.tune_active
            || self.tune_request.is_some()
            || self.ptt_fault
        {
            return Err(invalid("wait for the transmit slot to finish"));
        }
        if let Some(rig) = &self.rig {
            rig.restore_rx()?;
        }
        self.early_rx = None;
        self.log_contact()?;
        self.log.flush()
    }

    fn schedule_restart(&mut self) {
        self.disarm();
        self.scheduler.set_monitoring(false, 0);
        self.invalidate_pending_rx();
        self.restart_requested = true;
    }

    /// Leave no unattended transmitter behind if the console crashed or hung.
    fn disarm_without_console(&mut self) {
        const SILENCE: Duration = Duration::from_secs(30);
        if self.scheduler.armed() && self.last_request.elapsed() > SILENCE {
            self.scheduler.disarm();
            self.automatic_error = "TX disabled: no contact from the console for 30 s".into();
            eprintln!("{}", self.automatic_error);
            self.trace_state();
        }
    }

    fn rig(&self) -> io::Result<&devices::Rig> {
        self.rig
            .as_deref()
            .ok_or_else(|| invalid("no radio: set rig_model"))
    }

    /// Stop transmission now, including a slot that is already on the air.
    fn disarm(&mut self) {
        self.scheduler.disarm();
        self.halt.stop_tx();
    }

    fn idle(&self) -> io::Result<()> {
        if self.activity == "IDLE" && !self.tuning() {
            Ok(())
        } else {
            Err(invalid("wait for the active audio slot to finish"))
        }
    }

    fn transmitting(&self) -> bool {
        self.tuning() || matches!(self.activity, "TX" | "TX TEST")
    }

    /// Without the one-contact limit, enabled transmission always has a CQ to send.
    /// A receiver for one slot that knows the callsigns heard before it.
    fn decoder(&mut self) -> Ft8Decoder {
        self.heard_calls.insert(self.sequence.progress().own_call);
        Ft8Decoder::with_calls(self.heard_calls.clone())
    }

    fn continue_cq(&mut self) {
        if self.scheduler.armed() && !self.sequence.single_shot() && self.sequence.idle() {
            self.sequence.start_cq();
            self.timed_caller = None;
            self.plan_revision = self.plan_revision.wrapping_add(1);
        }
    }

    fn tuning(&self) -> bool {
        self.tune_active
            || self.tune_request.is_some()
            || self.ptt_fault
            || self.tune_until.is_some_and(|end| Instant::now() < end)
    }

    fn stop_tune(&mut self) -> io::Result<()> {
        self.tune_until = None;
        self.tune_request = None;
        self.halt.tune_cancel.store(true, Ordering::Release);
        if self.ptt_fault {
            self.rig()?.ptt_off()?;
            self.ptt_fault = false;
            self.automatic_error.clear();
        }
        Ok(())
    }

    fn tune_preview(&self) -> io::Result<()> {
        let peak =
            (f32::from(i16::MAX) * (f32::from(self.tune_power) / 100.0).sqrt()).round() as i16;
        TuneTone::new(self.sequence.tx_frequency_hz())
            .and_then(|mut tone| tone.render(peak, &mut [0; 800]))
            .map_err(|error| invalid(format!("tune tone: {error:?}")))
    }

    fn set_tx_parity(&mut self, parity: u64) {
        self.tx_parity = Some(parity);
        self.scheduler.set_tx_parity(if parity == 1 {
            TxParity::Odd
        } else {
            TxParity::Even
        });
    }

    fn receive_slot(&mut self, rows: &SlotResult, slot: Option<u64>) {
        if let Some(slot) = slot {
            self.scheduler.received(slot);
            self.offer_timed_caller(slot, rows);
        }
        if let Ok(now) = devices::utc_ms() {
            let calls = self.worked.today((now / 1000) as i64, self.band);
            self.sequence.set_worked_today(calls);
        }
        let new_peer = self.sequence.progress().peer_call.is_none();
        let peer_hz = self.sequence.peer_frequency_hz();
        if self
            .name_row
            .as_ref()
            .is_some_and(|(last, _)| *last != slot)
        {
            self.name_row = None;
        }
        if let Some(row) = rows
            .messages
            .iter()
            .find(|row| self.sequence.is_peer_name(row))
        {
            self.name_row = Some((slot, row.text.clone()));
        }
        self.sequence.receive(rows);
        if self.sequence.peer_frequency_hz().is_some() {
            self.last_peer = None;
        } else if let Some(hz) = peer_hz {
            self.last_peer = Some((slot, hz));
        } else if self.last_peer.is_some_and(|(last, _)| last != slot) {
            self.last_peer = None;
        }
        if new_peer
            && self.sequence.progress().answering_cq
            && let Some(slot) = slot
        {
            self.set_tx_parity(1 - slot % 2);
        }
    }

    /// Advance the QSO from the early decode: Deep always ends after the next
    /// slot has started, so waiting for it would delay every reply by a cycle.
    fn trace_rows(&self, kind: &str, slot: Option<u64>, rows: &SlotResult) {
        let slot = slot.map_or_else(|| "-".into(), |slot| slot.to_string());
        let lines: Vec<_> = rows
            .messages
            .iter()
            .map(|row| {
                format!(
                    "{kind}\t{slot}\t{:.0}\t{:.0}\t{}",
                    row.snr_db, row.freq_hz, row.text
                )
            })
            .collect();
        self.exchange_log
            .write("RX", lines.iter().map(String::as_str));
    }

    /// Record what the sequencer would do next, whenever that changes.
    fn trace_state(&mut self) {
        let progress = self.sequence.progress();
        let state = format!(
            "tx_enabled={} monitor={} stage={} peer={} repeats={} next=\"{}\" late_answer={} \
             one_qso={} auto_seq={} parity={:?} tx_hz={:.0} error=\"{}\"",
            u8::from(self.scheduler.armed()),
            u8::from(self.scheduler.monitoring()),
            progress.stage,
            progress.peer_call.unwrap_or("-"),
            progress.repeats,
            self.sequence
                .next_tx()
                .map_or("", |plan| plan.text.as_str()),
            self.sequence.late_answer_from().unwrap_or("-"),
            u8::from(self.sequence.single_shot()),
            self.auto_seq,
            self.scheduler.tx_parity(),
            self.sequence.tx_frequency_hz(),
            self.automatic_error,
        );
        self.exchange_log.state(state);
    }

    /// Commands that change something, without settings, audio or polling.
    fn trace_command(&mut self, request: &str, result: &io::Result<()>) {
        let command = request.split(' ').next().unwrap_or("");
        let shown = match command {
            "STATUS" | "LIVE" | "LIVE_SLOTS" | "GET_SETUP" | "DEVICES" | "TX" if result.is_ok() => {
                ""
            }
            "SETUP" | "SET_NOTES" | "RX" => command,
            _ => request,
        };
        if !shown.is_empty() {
            let line = match result {
                Ok(()) => shown.into(),
                Err(error) => format!("{shown}\tERR {error}"),
            };
            self.exchange_log.write("CMD", [line.as_str()]);
        }
        self.trace_state();
    }

    fn publish_early(&mut self, rows: SlotResult, slot: u64) {
        self.trace_rows("early", Some(slot), &rows);
        self.receive_slot(&rows, Some(slot));
        self.early_revision = self.plan_revision;
        self.early_rx = Some((slot, rows));
        self.trace_state();
    }

    /// Publish the final decode, merged with the early rows of the same slot.
    fn publish_rx(&mut self, mut rows: SlotResult, slot: Option<u64>) {
        let early = self
            .early_rx
            .take()
            .filter(|(early, _)| Some(*early) == slot)
            .map_or_else(Vec::new, |(_, rows)| rows.messages);
        // The sequencer has already consumed the early rows unless the operator
        // changed the QSO in between.
        let fresh = SlotResult {
            messages: rows
                .messages
                .iter()
                .filter(|row| {
                    self.early_revision != self.plan_revision
                        || !early.iter().any(|seen| seen.text == row.text)
                })
                .cloned()
                .collect(),
        };
        self.trace_rows("new", slot, &fresh);
        for seen in early {
            if !rows
                .messages
                .iter()
                .any(|row| row.text == seen.text && (row.freq_hz - seen.freq_hz).abs() < 10.0)
            {
                rows.messages.push(seen);
            }
        }
        if let Some(previous) = self.latest.take() {
            const HISTORY_SLOTS: usize = 64;
            if self.rx_history.len() == HISTORY_SLOTS {
                self.rx_history.pop_front();
            }
            self.rx_history
                .push_back((self.rx_slot_id, self.latest_rx_slot, previous));
        }
        self.rx_slot_id = self.rx_slot_id.wrapping_add(1);
        self.latest_rx_slot = slot;
        self.receive_slot(&fresh, slot);
        self.latest = Some(rows);
        self.trace_state();
    }

    /// Continue from the row the operator clicked, sending opposite its slot.
    fn select_row(
        &mut self,
        row: &DecodedMessage,
        slot: Option<u64>,
        out: &mut impl Write,
    ) -> io::Result<()> {
        self.exchange_log.write("CLICK", [row.text.as_str()]);
        if !self.sequence.select_manually(row) {
            return Err(invalid("this message cannot continue a QSO"));
        }
        self.timed_caller = None;
        if let Some(slot) = slot {
            self.set_tx_parity(1 - slot % 2);
        }
        self.plan_revision = self.plan_revision.wrapping_add(1);
        self.chosen_slot = devices::utc_ms().ok().map(|now| now / SLOT_MS);
        self.call_chosen_now()?;
        self.rows(out)
    }

    /// Call a station chosen during one of our own slots without waiting for the
    /// next. The console sends ARM_TX after SELECT, so both end up here.
    fn call_chosen_now(&mut self) -> io::Result<()> {
        let now = devices::utc_ms()?;
        if self.chosen_slot == Some(now / SLOT_MS)
            && !self.transmitting()
            && self.sequence.next_tx().is_some()
            && self.scheduler.transmit_now(now)
        {
            self.rx_abort.store(true, Ordering::Release);
        }
        Ok(())
    }

    /// Rows of the early decode can be chosen before the slot is finished.
    fn select_early(&mut self, slot: &str, index: &str, out: &mut impl Write) -> io::Result<()> {
        let slot: u64 = slot.parse().map_err(io::Error::other)?;
        // The final decode may have replaced the early rows since the click;
        // it can list them in another order, so the operator has to click again.
        let row = self
            .early_rx
            .as_ref()
            .filter(|(early, _)| *early == slot)
            .and_then(|(_, rows)| rows.messages.get(index.parse::<usize>().ok()?))
            .cloned()
            .ok_or_else(|| invalid("the list was just updated; select the row again"))?;
        self.select_row(&row, Some(slot), out)
    }

    fn timed_auto_seq(&self) -> bool {
        matches!(self.auto_seq, 2 | 6)
    }

    fn offer_timed_caller(&mut self, slot: u64, rows: &SlotResult) {
        if !self.timed_auto_seq()
            || !self.sequence.awaiting_caller()
            || !devices::utc_ms().is_ok_and(|now| now / SLOT_MS == slot)
        {
            return;
        }
        if let Some(candidate) = self.sequence.best_caller(&rows.messages).cloned() {
            let best = match self.timed_caller.take() {
                Some((previous, other)) if previous == slot => {
                    self.sequence.best_caller(&[other, candidate]).cloned()
                }
                _ => Some(candidate),
            };
            self.timed_caller = best.map(|row| (slot, row));
        }
    }

    fn apply_timed_caller(&mut self, tx_slot: u64) {
        if self.sequence.awaiting_caller()
            && let Some((rx_slot, row)) = self.timed_caller.take()
            && rx_slot + 1 == tx_slot
            && self.sequence.select(&row)
        {
            self.plan_revision = self.plan_revision.wrapping_add(1);
        }
    }

    /// Settle an attempted slot transmission. Only a complete one advances the QSO.
    fn complete_tx(
        &mut self,
        slot: u64,
        plan: Transmission,
        revision: u64,
        result: io::Result<()>,
    ) {
        self.activity = "IDLE";
        let outcome = result
            .as_ref()
            .map_or_else(ToString::to_string, |()| "sent".into());
        let line = format!("{slot}\t{:.0}\t{}\t{outcome}", plan.frequency_hz, plan.text);
        self.exchange_log.write("TX", [line.as_str()]);
        match result {
            Ok(()) => {
                if self.plan_revision == revision && self.sequence.next_tx() == Some(&plan) {
                    self.note_qso_start(slot * SLOT_MS / 1000);
                    self.sequence.transmitted();
                }
                self.latest_tx = Some((slot, plan));
                if let Err(error) = self.log_contact() {
                    self.automatic_error = error.to_string().replace(['\r', '\n', '\t'], " ");
                    self.disarm();
                }
            }
            Err(error) => {
                self.failed_tx = Some(slot);
                let message = error.to_string();
                eprintln!("TX slot {slot}: {message}");
                self.ptt_fault |= message.starts_with(devices::PTT_FAULT);
                self.automatic_error = message.replace(['\r', '\n', '\t'], " ");
                // A missed deadline only skips this slot; device faults stop transmission.
                if !matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) {
                    self.disarm();
                }
            }
        }
        self.trace_state();
    }

    fn automation(&self, out: &mut impl Write) -> io::Result<()> {
        writeln!(out, "SERVER_ID\t{}", self.instance_id)?;
        #[cfg(windows)]
        writeln!(out, "LIVE_PCM\t1\nLIVE_SLOT_IDS\t1")?;
        let progress = self.sequence.progress();
        writeln!(
            out,
            "SEQ_PROGRESS\t{}\t{}\t{}\t{}",
            progress.mode, progress.stage, progress.acknowledgement, progress.repeats
        )?;
        writeln!(
            out,
            "SEQ_CALLS\t{}\t{}\t{}",
            progress.own_call,
            progress.peer_call.unwrap_or("-"),
            u8::from(progress.answering_cq)
        )?;
        for (stage, text) in self.sequence.step_texts() {
            writeln!(out, "SEQ_STEP\t{stage}\t{text}")?;
        }
        writeln!(out, "TX_TEST\t{}", u8::from(self.tx_test))?;
        writeln!(out, "TUNE_RF\t{}", u8::from(self.tune_audio_out.is_some()))?;
        writeln!(out, "RX_HISTORY\t1")?;
        writeln!(
            out,
            "SINGLE_SHOT\t{}",
            u8::from(self.sequence.single_shot())
        )?;
        writeln!(out, "LEVELS\t{}\t{}", self.input_level, self.tune_power)?;
        if let Some(slot) = self.latest_rx_slot {
            writeln!(out, "RX_UTC_SLOT\t{slot}")?;
        }
        let parity = self
            .tx_parity
            .map_or("any", |p| if p == 1 { "odd" } else { "even" });
        writeln!(out, "TX_PARITY\t{parity}")?;
        writeln!(
            out,
            "AUTO_RUN\t{}\t{}\t{}",
            u8::from(self.scheduler.monitoring()),
            u8::from(self.scheduler.armed()),
            if self.tuning() && self.tune_audio_out.is_some() {
                "TUNE"
            } else if self.tuning() {
                "TUNE TEST"
            } else {
                self.activity
            }
        )?;
        if let Some((slot, plan)) = &self.started_tx {
            let hz = plan.frequency_hz;
            writeln!(out, "TX_START\t{slot}\t{hz:.2}\t{}", plan.text)?;
        }
        if let Some(slot) = self.failed_tx {
            writeln!(out, "TX_FAILED\t{slot}")?;
        }
        if let Some((slot, plan)) = &self.latest_tx {
            writeln!(
                out,
                "TX_DONE\t{slot}\t{:.2}\t{}",
                plan.frequency_hz, plan.text
            )?;
        }
        if !self.automatic_error.is_empty() {
            writeln!(out, "AUTO_ERROR\t{}", self.automatic_error)?;
        }
        Ok(())
    }

    fn tx_pcm(&self, dial_offset: i32) -> io::Result<Vec<i16>> {
        let plan = self
            .sequence
            .next_tx()
            .ok_or_else(|| invalid("no transmit plan"))?;
        let mut pcm = vec![0; SLOT_SAMPLES];
        encode(&plan.text, plan.frequency_hz - dial_offset as f32, &mut pcm)
            .map_err(|e| invalid(format!("{e:?}")))?;
        Ok(pcm)
    }

    fn log_contact(&mut self) -> io::Result<()> {
        if let Some(contact) = self.sequence.take_contact() {
            // The final decode of this slot may still contain the name.
            if contact.name.is_none() && self.own_name.is_some() && self.early_rx.is_some() {
                if let Some(previous) = self.unnamed.replace(contact) {
                    self.write_contact(&previous)?;
                }
            } else {
                self.write_contact(&contact)?;
            }
        }
        if self.early_rx.is_none()
            && let Some(contact) = self.unnamed.take()
        {
            self.write_contact(&contact)?;
        }
        // Another program, such as a spreadsheet, may have the log open. The
        // entries wait, and the station goes on.
        match self.log.flush() {
            Ok(()) if self.automatic_error.starts_with(LOG_BLOCKED) => {
                self.automatic_error.clear();
            }
            Ok(()) => {}
            Err(error) => {
                let error = error.to_string().replace(['\r', '\n', '\t'], " ");
                self.automatic_error = format!("{LOG_BLOCKED}: {error}");
            }
        }
        Ok(())
    }

    fn write_contact(&mut self, contact: &Contact) -> io::Result<()> {
        if !self.tx_test {
            // NP contest numbers, sent and received: report and name without a space.
            let mut notes = Vec::new();
            if let Some(own) = self.own_name {
                // To be completed by hand if the peer's name was not received.
                let found = contact.name.is_none().then(|| {
                    let history = self.rx_history.iter().map(|(_, slot, rows)| (*slot, rows));
                    let latest = self.latest.iter().map(|rows| (self.latest_rx_slot, rows));
                    let rows: Vec<_> = history
                        .chain(latest)
                        .filter_map(|(slot, rows)| Some((slot?, rows)))
                        .flat_map(|(slot, rows)| rows.messages.iter().map(move |row| (slot, row)))
                        .collect();
                    names::from_history(&rows, &contact.call, self.sequence.progress().own_call)
                });
                if let Some(Some(name)) = found {
                    let line = format!("{} {name} from an earlier message", contact.call);
                    self.exchange_log.write("NAME", [line.as_str()]);
                }
                let peer = contact.name.as_deref().or(found.flatten()).unwrap_or("?");
                notes.push(format!(
                    "{:+03}{own} {:+03}{peer}",
                    contact.sent_report, contact.received_report
                ));
            }
            for (label, value) in [("ANT", &self.ant), ("RIG", &self.rig_name)] {
                if !value.is_empty() {
                    notes.push(format!("{label}:{value}"));
                }
            }
            let notes = notes.join(" ");
            let end = devices::utc_ms()? / 1000;
            let start = self
                .qso_start
                .take()
                .filter(|(call, _)| *call == contact.call)
                .map_or(end, |(_, start)| start);
            let audio = self.latest_tx.as_ref().map_or_else(
                || self.sequence.tx_frequency_hz(),
                |(_, plan)| plan.frequency_hz,
            );
            let frequency_hz = self
                .rig
                .as_ref()
                .and_then(|rig| rig.frequency().ok())
                .map(|dial| dial + audio.round() as u64);
            if self.rig.is_some() && frequency_hz.is_none() {
                self.automatic_error = "QSO logged without a frequency: rig did not answer".into();
            }
            let grid = self
                .latest
                .iter()
                .chain(self.rx_history.iter().rev().map(|(_, _, rows)| rows))
                .flat_map(|rows| &rows.messages)
                .find_map(|row| logbook::grid_from(&row.text, &contact.call));
            let line = format!(
                "{} sent={:+03} received={:+03}",
                contact.call, contact.sent_report, contact.received_report
            );
            self.exchange_log.write("QSO", [line.as_str()]);
            self.band = frequency_hz.and_then(logbook::band).or(self.band);
            self.worked
                .add(end as i64, &contact.call, self.band.unwrap_or(""));
            self.log.add(&logbook::Entry {
                call: &contact.call,
                sent_report: contact.sent_report,
                received_report: contact.received_report,
                remarks: &notes,
                frequency_hz,
                grid,
                start,
                end,
                own_call: self.sequence.progress().own_call,
                own_grid: self.grid,
            });
        }
        Ok(())
    }

    /// Remember when the current QSO began, before the sequencer moves on.
    fn note_qso_start(&mut self, now: u64) {
        const ABANDONED_AFTER: u64 = 600;
        let Some(peer) = self.sequence.progress().peer_call else {
            self.qso_start = None;
            return;
        };
        if !self
            .qso_start
            .as_ref()
            .is_some_and(|(call, start)| call == peer && now < start + ABANDONED_AFTER)
        {
            self.qso_start = Some((peer.into(), now));
        }
    }

    fn rows(&self, out: &mut impl Write) -> io::Result<()> {
        let shown = self
            .early_rx
            .as_ref()
            .map(|(_, rows)| rows)
            .or(self.latest.as_ref());
        writeln!(out, "OK {}", if shown.is_some() { "SLOT" } else { "WAIT" })?;
        if let Some(slot) = shown {
            if let Some((slot, _)) = &self.early_rx {
                writeln!(out, "RX_SLOT\tearly:{slot}")?;
            } else {
                writeln!(out, "RX_SLOT\t{}", self.rx_slot_id)?;
            }
            for (index, row) in slot.messages.iter().enumerate() {
                writeln!(
                    out,
                    "RX\t{index}\t{:.1}\t{:.2}\t{}",
                    row.snr_db, row.freq_hz, row.text
                )?;
            }
        }
        self.plan(out)?;
        self.automation(out)
    }

    fn invalidate_pending_rx(&mut self) {
        self.rx_generation = self.rx_generation.wrapping_add(1);
        self.early_rx = None;
        self.timed_caller = None;
        #[cfg(windows)]
        self.live_pcm.clear();
    }

    #[cfg(windows)]
    fn publish_live_pcm(&mut self, slot: u64, chunk: &[u8]) {
        const HISTORY_CHUNKS: usize = 20;
        self.live_pcm_id += 1;
        if self.live_pcm.len() == HISTORY_CHUNKS {
            self.live_pcm.pop_front();
        }
        self.live_pcm
            .push_back((self.live_pcm_id, slot, chunk.to_vec()));
    }

    #[cfg(windows)]
    fn live_pcm_after(&self, cursor: u64, slot_ids: bool, out: &mut impl Write) -> io::Result<()> {
        writeln!(out, "OK LIVE")?;
        if self.transmitting() {
            return writeln!(out, "LIVE_BLOCKED");
        }
        let after = if cursor == 0 || cursor > self.live_pcm_id {
            self.live_pcm_id.saturating_sub(1)
        } else {
            cursor
        };
        let mut row = String::with_capacity(3224);
        use std::fmt::Write as _;
        for (id, slot, chunk) in self.live_pcm.iter().filter(|(id, _, _)| *id > after) {
            row.clear();
            write!(row, "PCM\t{id}\t").unwrap();
            if slot_ids {
                write!(row, "{slot}\t").unwrap();
            }
            for byte in chunk {
                write!(row, "{byte:02x}").unwrap();
            }
            writeln!(out, "{row}")?;
        }
        Ok(())
    }

    fn plan(&self, out: &mut impl Write) -> io::Result<()> {
        writeln!(out, "AUTOSEQ\t{}", self.auto_seq)?;
        writeln!(out, "TX_HZ\t{:.2}", self.sequence.tx_frequency_hz())?;
        let last_peer = self.last_peer.map(|(_, hz)| hz);
        if let Some(hz) = self.sequence.peer_frequency_hz().or(last_peer) {
            writeln!(out, "WATCH_HZ\t{hz:.2}")?;
        }
        if let Some((_, text)) = &self.name_row {
            writeln!(out, "PEER_NAME\t{text}")?;
        }
        if let Some(plan) = self.sequence.next_tx() {
            writeln!(out, "TX\t{:.2}\t{}", plan.frequency_hz, plan.text)?;
        }
        Ok(())
    }

    fn execute(&mut self, request: &str, out: &mut impl Write) -> io::Result<()> {
        let (command, arg) = request.split_once(' ').unwrap_or((request, ""));
        // These can log a contact that never went on the air.
        if !self.test_commands && matches!(command, "RX" | "TX" | "SENT" | "CAPTURE" | "PLAY") {
            return Err(invalid("test command: set test_commands=true to use it"));
        }
        match command {
            "GET_SETUP" => {
                let config = config(self.config_path)?;
                writeln!(out, "OK SETUP")?;
                for &key in SETUP_KEYS {
                    if let Some(value) = config.get(key) {
                        writeln!(out, "CFG\t{key}={value}")?;
                    }
                }
            }
            "DEVICES" => {
                let list = server_command(Path::new("--list-devices"))?
                    .arg(self.config_path)
                    .output()?;
                if !list.status.success() {
                    let error = String::from_utf8_lossy(&list.stderr).trim().to_string();
                    return Err(invalid(format!("device list: {error}")));
                }
                writeln!(out, "OK DEVICES")?;
                out.write_all(&list.stdout)?;
            }
            "SETUP" => {
                let changes = setup_from_hex(arg)?;
                self.prepare_restart()?;
                save_setup(Path::new(self.config_path), changes)?;
                self.schedule_restart();
                writeln!(out, "OK RESTART")?;
            }
            "SET_NOTES" => {
                let changes = setup_from_hex(arg)?;
                for (key, value) in &changes {
                    if !NOTE_KEYS.contains(&key.as_str()) {
                        return Err(invalid(format!("{key} requires SETUP")));
                    }
                    check_note(value)?;
                }
                write_setup(Path::new(self.config_path), changes.clone(), false)?;
                for (key, value) in changes {
                    if key == "ant" {
                        self.ant = value;
                    } else {
                        self.rig_name = value;
                    }
                }
                writeln!(out, "OK NOTES")?;
            }
            "SHUTDOWN" => {
                // Refuse while PTT cannot be confirmed off; a running slot is
                // cut off here and unkeyed by its worker before the exit.
                self.disarm();
                self.stop_tune()?;
                self.scheduler.set_monitoring(false, 0);
                self.invalidate_pending_rx();
                if let Err(error) = self.log_contact() {
                    eprintln!("log: {error}");
                }
                self.exit_requested = true;
                writeln!(out, "OK SHUTDOWN")?;
            }
            "RESTART" => {
                self.prepare_restart()?;
                validate_startup(Path::new(self.config_path))?;
                self.schedule_restart();
                writeln!(out, "OK RESTART")?;
            }
            "MONITOR" => {
                let enabled = parse_switch(arg)?;
                if enabled && self.audio_in.is_none() {
                    return Err(invalid("audio_in is not configured"));
                }
                self.automatic_error.clear();
                if !enabled {
                    self.invalidate_pending_rx();
                }
                self.scheduler.set_monitoring(enabled, devices::utc_ms()?);
                self.rows(out)?;
            }
            "ARM_TX" => {
                if parse_switch(arg)? {
                    if self.tuning() {
                        return Err(invalid("stop tune before enabling slot transmission"));
                    }
                    if !self.tx_test {
                        self.rig()?;
                        if self.audio_out.is_none() {
                            return Err(invalid("audio_out is not configured"));
                        }
                    }
                    if !self.scheduler.armed() {
                        // A slot left running by ARM_TX 0 keeps its flag, so
                        // STOP can still interrupt it after re-enabling.
                        self.halt.allow_tx();
                        self.scheduler.arm(devices::utc_ms()?);
                    }
                    self.call_chosen_now()?;
                    self.continue_cq();
                } else {
                    // Let a slot in progress finish; only STOP cuts it off.
                    self.scheduler.disarm();
                }
                self.automatic_error.clear();
                self.rows(out)?;
            }
            "SET_SINGLE_SHOT" => {
                let enabled = parse_switch(arg)?;
                // A known-good value: skip the slower validation, which would
                // hold up a slot boundary.
                write_setup(
                    Path::new(self.config_path),
                    BTreeMap::from([("single_shot".into(), enabled.to_string())]),
                    false,
                )?;
                self.sequence.set_single_shot(enabled);
                self.continue_cq();
                self.rows(out)?;
            }
            "SET_TX_PARITY" => {
                let parity = match arg {
                    "even" => 0,
                    "odd" => 1,
                    _ => return Err(invalid("transmit parity must be even or odd")),
                };
                self.set_tx_parity(parity);
                self.sequence.forget_callers();
                self.rows(out)?;
            }
            "SET_INPUT_LEVEL" | "SET_OUTPUT_LEVEL" | "SET_TUNE_POWER" => {
                let level = arg
                    .parse::<u8>()
                    .ok()
                    .filter(|value| *value <= 100)
                    .ok_or_else(|| invalid("level must be between 0 and 100"))?;
                if command == "SET_INPUT_LEVEL" {
                    self.input_level = level;
                } else {
                    self.tune_power = level;
                    self.tx_level.store(level, Ordering::Relaxed);
                    if let Err(error) = fs::write(level_path(self.config_path), level.to_string()) {
                        eprintln!("output level not saved: {error}");
                    }
                    if self.tuning() {
                        self.tune_preview()?;
                    }
                }
                self.rows(out)?;
            }
            "TUNE" => {
                if parse_switch(arg)? {
                    if !self.tx_test && self.tune_audio_out.is_none() {
                        return Err(invalid("tune output device is not configured"));
                    }
                    if !self.tuning() {
                        if self.transmitting() {
                            return Err(invalid("wait for the transmit slot to finish"));
                        }
                        if self.tune_audio_out.is_some() {
                            self.rig()?;
                            self.halt.tune_cancel.store(false, Ordering::Release);
                            self.tune_request = Some(self.sequence.tx_frequency_hz());
                        } else {
                            self.tune_preview()?;
                            self.tune_until = Some(Instant::now() + Duration::from_secs(10));
                        }
                        self.disarm();
                        self.invalidate_pending_rx();
                        self.automatic_error.clear();
                    }
                } else {
                    self.stop_tune()?;
                }
                self.rows(out)?;
            }
            "SET_AUTOSEQ" => {
                let mode = arg.parse::<u8>().map_err(io::Error::other)?;
                if !matches!(mode, 0 | 1 | 2 | 3 | 6 | 7) {
                    return Err(invalid("supported AutoSeq modes: 0, 1, 2, 3, 6, 7"));
                }
                self.prepare_restart()?;
                save_setup(
                    Path::new(self.config_path),
                    BTreeMap::from([("auto_seq".into(), mode.to_string())]),
                )?;
                self.schedule_restart();
                writeln!(out, "OK RESTART\nAUTOSEQ\t{mode}")?;
            }
            "SET_TX_HZ" => {
                if self.tuning() && self.tune_audio_out.is_some() {
                    return Err(invalid("stop Tune before changing its audio frequency"));
                }
                let hz: f32 = arg.parse().map_err(io::Error::other)?;
                if !(200.0..=3000.0).contains(&hz) {
                    return Err(invalid("TX tone must be within 200–3000 Hz"));
                }
                self.sequence
                    .set_tx_frequency_hz(hz)
                    .map_err(|e| invalid(format!("{e:?}")))?;
                if self.tuning() {
                    self.tune_preview()?;
                }
                self.rows(out)?;
                if self.activity == "IDLE"
                    && let Some(rig) = &self.rig
                    && let Ok(dial) = rig.frequency()
                {
                    writeln!(out, "DIAL\t{dial}")?;
                } else {
                    writeln!(out, "DIAL\t0")?;
                }
            }
            "RIG_FREQ" | "RIG_SET_FREQ" => {
                if self.transmitting() {
                    return Err(invalid("wait for the transmit slot to finish"));
                }
                if command == "RIG_SET_FREQ" {
                    let requested = arg.parse().map_err(io::Error::other)?;
                    self.invalidate_pending_rx();
                    // Another band may need another antenna: the operator has to
                    // enable transmission again. An unknown band counts as another.
                    if self.scheduler.armed() {
                        let band = logbook::band(self.rig()?.frequency()?);
                        if band.is_none() || band != logbook::band(requested) {
                            self.disarm();
                            self.automatic_error = "TX disabled: band changed".into();
                        }
                    }
                    let rig = self.rig()?;
                    rig.set_frequency(requested)?;
                    let hz = rig.frequency()?;
                    if hz != requested {
                        return Err(invalid(format!(
                            "dial readback was {hz} Hz, expected {requested} Hz"
                        )));
                    }
                    self.band = logbook::band(hz);
                    return writeln!(out, "OK RIG_FREQ\nFREQ\t{hz}");
                }
                let hz = self.rig()?.frequency()?;
                self.band = logbook::band(hz);
                writeln!(out, "OK RIG_FREQ\nFREQ\t{hz}")?;
            }
            "RIG_RX" | "STOP" => {
                self.disarm();
                self.stop_tune()?;
                self.sequence.stop();
                self.timed_caller = None;
                self.plan_revision = self.plan_revision.wrapping_add(1);
                if !self.tx_test
                    && self.activity == "IDLE"
                    && let Some(rig) = &self.rig
                {
                    rig.ptt_off()?;
                    rig.restore_rx()?;
                }
                self.rows(out)?;
            }
            "CAPTURE" => {
                self.idle()?;
                let device = self
                    .audio_in
                    .ok_or_else(|| invalid("audio_in is not configured"))?;
                self.invalidate_pending_rx();
                if let Some(rig) = &self.rig {
                    rig.require_rx()?;
                    rig.restore_rx()?;
                }
                devices::wait_slot(self.tx_parity.map(|p| 1 - p))?;
                let utc_slot = devices::utc_ms()? / SLOT_MS;
                let mut pcm = devices::capture(device)?;
                for sample in &mut pcm {
                    *sample = scale_input(*sample, self.input_level);
                }
                let mut decoder = self.decoder();
                let slot = decoder.decode(&pcm).expect("ALSA returned one slot");
                self.heard_calls = decoder.calls().clone();
                self.receiver = self.decoder();
                self.publish_rx(slot, Some(utc_slot));
                self.log_contact()?;
                self.rows(out)?;
                pcm_row(out, "WATERFALL", &pcm)?;
            }
            "PLAY" => {
                if cfg!(windows) {
                    // PLAY holds the server lock, so Halt could not interrupt it.
                    return Err(invalid("use ARM_TX for transmission on Windows"));
                }
                self.idle()?;
                let device = self
                    .audio_out
                    .ok_or_else(|| invalid("audio_out is not configured"))?;
                let rig = self.rig()?;
                let plan = self
                    .sequence
                    .next_tx()
                    .ok_or_else(|| invalid("no transmit plan"))?;
                if arg != plan.text {
                    return Err(invalid("transmit plan changed"));
                }
                let offset = (plan.frequency_hz - TX_AUDIO_CENTER_HZ).round() as i32;
                let pcm = self.tx_pcm(offset)?;
                devices::wait_slot(self.tx_parity)?;
                rig.transmit(device, self.ptt_mode, &self.tx_level, &pcm, offset, None)?;
                self.sequence.transmitted();
                self.log_contact()?;
                self.rows(out)?;
            }
            #[cfg(windows)]
            "LIVE" | "LIVE_SLOTS" => {
                let cursor = arg.parse().map_err(io::Error::other)?;
                self.live_pcm_after(cursor, command == "LIVE_SLOTS", out)?;
            }
            "STATUS" => {
                self.log_contact()?;
                self.rows(out)?;
                if !arg.is_empty()
                    && self.early_rx.is_none()
                    && !self.transmitting()
                    && arg.parse::<u64>().ok() != Some(self.rx_slot_id)
                    && let Some(pcm) = &self.latest_pcm
                {
                    pcm_row(out, "WATERFALL", pcm)?;
                }
            }
            "CQ" => {
                self.sequence.start_cq();
                self.timed_caller = None;
                self.plan_revision = self.plan_revision.wrapping_add(1);
                self.rows(out)?;
            }
            "RESET_RX" => {
                self.idle()?;
                self.invalidate_pending_rx();
                self.disarm();
                self.scheduler.set_monitoring(false, 0);
                self.scheduler.reset_receive();
                self.latest_rx_slot = None;
                self.rx_history.clear();
                self.receiver = self.decoder();
                self.latest = None;
                self.latest_pcm = None;
                self.latest_tx = None;
                self.started_tx = None;
                self.failed_tx = None;
                self.sequence.stop();
                writeln!(out, "OK RESET")?;
                self.automation(out)?;
            }
            "SELECT" => {
                let (slot_id, index) = if let Some((slot, index)) = arg.split_once(' ') {
                    if let Some(early) = slot.strip_prefix("early:") {
                        return self.select_early(early, index, out);
                    }
                    (slot.parse::<u64>().map_err(io::Error::other)?, index)
                } else {
                    if self.early_rx.is_some() {
                        return Err(invalid(
                            "wait for the final decode before selecting a station",
                        ));
                    }
                    (self.rx_slot_id, arg)
                };
                let (rows, utc_slot) = if slot_id == self.rx_slot_id {
                    (self.latest.as_ref(), self.latest_rx_slot)
                } else {
                    self.rx_history
                        .iter()
                        .find(|(id, _, _)| *id == slot_id)
                        .map(|(_, utc, rows)| (Some(rows), *utc))
                        .ok_or_else(|| invalid("receive slot has expired"))?
                };
                let row = index
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| rows?.messages.get(i))
                    .cloned()
                    .ok_or_else(|| invalid("unknown row"))?;
                self.select_row(&row, utc_slot, out)?;
            }
            "RX" => {
                if arg.is_empty() || arg.len() % 4 != 0 {
                    return Err(invalid("RX requires hex PCM16LE samples"));
                }
                let pcm: Vec<i16> = arg
                    .as_bytes()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|h| {
                        let h = std::str::from_utf8(h).map_err(io::Error::other)?;
                        let value = u16::from_str_radix(h, 16).map_err(io::Error::other)?;
                        Ok(i16::from_le_bytes(value.to_be_bytes()))
                    })
                    .collect::<io::Result<_>>()?;
                if let Some(slot) = self.receiver.decode(&pcm) {
                    self.invalidate_pending_rx();
                    self.publish_rx(slot, None);
                    self.log_contact()?;
                    self.rows(out)?;
                } else {
                    writeln!(out, "OK WAIT")?;
                    self.plan(out)?;
                }
            }
            "TX" => {
                let pcm = self.tx_pcm(0)?;
                writeln!(out, "OK PCM")?;
                pcm_row(out, "PCM", &pcm)?;
                self.plan(out)?;
            }
            "SENT" => {
                let plan = self
                    .sequence
                    .next_tx()
                    .ok_or_else(|| invalid("no transmit plan"))?;
                if arg != plan.text {
                    return Err(invalid("transmit plan changed"));
                }
                self.note_qso_start(devices::utc_ms()? / 1000);
                self.sequence.transmitted();
                self.log_contact()?;
                self.rows(out)?;
            }
            _ => return Err(invalid("unknown command")),
        }
        Ok(())
    }
}

/// The signals that cut off sound and PTT, usable without the server lock.
#[derive(Default)]
struct Halt {
    /// Each permission to send has its own flag: a slot that was halted stays
    /// halted when transmission is enabled again.
    tx_armed: Mutex<Arc<AtomicBool>>,
    tune_cancel: Arc<AtomicBool>,
}

impl Halt {
    fn tx_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.tx_armed.lock().expect("halt mutex"))
    }

    fn allow_tx(&self) {
        let mut flag = self.tx_armed.lock().expect("halt mutex");
        if !flag.load(Ordering::Acquire) {
            *flag = Arc::new(AtomicBool::new(true));
        }
    }

    fn stop_tx(&self) {
        self.tx_flag().store(false, Ordering::Release);
    }
}

fn serve(
    mut stream: TcpStream,
    token: &str,
    server: &Mutex<Server<'_>>,
    halt: &Halt,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut request = String::new();
    BufReader::new(&stream)
        .take((MAX_REQUEST + 1) as u64)
        .read_line(&mut request)?;
    if request.len() > MAX_REQUEST || !request.ends_with('\n') {
        return Err(invalid("invalid request length or missing newline"));
    }
    let mut response = Vec::new();
    let result = match request.trim_end_matches(['\r', '\n']).split_once(' ') {
        Some((provided, command)) if provided == token => {
            if matches!(command, "STOP" | "RIG_RX") {
                // Do not wait for a command that holds the lock.
                halt.stop_tx();
                halt.tune_cancel.store(true, Ordering::Release);
            }
            let mut server = server.lock().expect("server mutex");
            server.last_request = Instant::now();
            let result = server.execute(command, &mut response);
            server.trace_command(command, &result);
            result
        }
        _ => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid token",
        )),
    };
    if let Err(error) = result {
        response = format!("ERR {}\n", error.to_string().replace(['\r', '\n'], " ")).into_bytes();
    }
    response.extend_from_slice(b".\n");
    stream.write_all(&response)
}

/// Serve each connection on its own thread, so that a stalled one cannot hold up
/// the others, until a command asks the server to restart or exit.
fn accept<'scope>(
    scope: &'scope std::thread::Scope<'scope, '_>,
    listener: &'scope TcpListener,
    token: &'scope str,
    server: &'scope Mutex<Server<'_>>,
    halt: &'scope Halt,
    closing: &'scope AtomicBool,
    active: &'scope AtomicUsize,
) {
    const MAX_CONNECTIONS: usize = 32;
    for connection in listener.incoming() {
        if closing.load(Ordering::Acquire) {
            break;
        }
        let stream = match connection {
            Ok(stream) if active.load(Ordering::Acquire) < MAX_CONNECTIONS => stream,
            Ok(_) => continue,
            Err(error) => {
                eprintln!("FT8 connection: {error}");
                continue;
            }
        };
        active.fetch_add(1, Ordering::AcqRel);
        scope.spawn(move || {
            if let Err(error) = serve(stream, token, server, halt) {
                eprintln!("FT8 connection: {error}");
            }
            active.fetch_sub(1, Ordering::AcqRel);
            let ending = {
                let server = server.lock().expect("server mutex");
                server.restart_requested || server.exit_requested
            };
            if ending && !closing.swap(true, Ordering::AcqRel) {
                // Wake the accept loop.
                if let Ok(mut address) = listener.local_addr() {
                    if address.ip().is_unspecified() {
                        address.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
                    }
                    let _ = TcpStream::connect_timeout(&address, Duration::from_secs(1));
                }
            }
        });
    }
}

fn main() -> io::Result<()> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "server.conf".into());
    #[cfg(windows)]
    if path == "--list-audio-in" {
        for (_, device) in wavein::inputs() {
            println!("{device}");
        }
        return Ok(());
    }
    #[cfg(windows)]
    if path == "--list-tune-audio" {
        for (_, device) in waveout::outputs() {
            println!("{device}");
        }
        return Ok(());
    }
    if path == "--list-devices" {
        let path = std::env::args()
            .nth(2)
            .ok_or_else(|| invalid("--list-devices CONFIG"))?;
        let values = config(&path)?;
        devlist::print(&|key: &str| values.get(key).map(String::as_str));
        return Ok(());
    }
    let check_only = std::env::args().nth(2).as_deref() == Some("--check-config");
    let values = config(&path)?;
    let get = |key: &str| values.get(key).map(String::as_str);
    let required = |key: &str| get(key).ok_or_else(|| invalid(format!("missing {key}")));
    let token = required("token")?;
    if token.is_empty() || token.contains(char::is_whitespace) {
        return Err(invalid("token must be nonempty without whitespace"));
    }
    let own_name = match get("mode").unwrap_or("standard") {
        "standard" => None,
        "np" => Some(required("name")?),
        other => return Err(invalid(format!("unknown mode {other}"))),
    };
    let mut settings = Settings {
        call: required("call")?,
        grid: required("grid")?,
        auto_seq: AutoSeq::Manual,
        exchange: own_name.map_or(Exchange::Standard, |name| Exchange::NewYearParty { name }),
        answer_cq: false,
        single_shot: match get("single_shot").unwrap_or("true") {
            "true" => true,
            "false" => false,
            _ => return Err(invalid("single_shot must be true or false")),
        },
        max_repeats: get("max_repeats")
            .unwrap_or("3")
            .parse()
            .map_err(io::Error::other)?,
        tx_frequency_hz: get("frequency_hz")
            .unwrap_or("1500")
            .parse()
            .map_err(io::Error::other)?,
    };
    let auto_seq = get("auto_seq")
        .unwrap_or("0")
        .parse()
        .map_err(io::Error::other)?;
    settings
        .set_jtdx_preset(auto_seq)
        .map_err(|e| invalid(format!("auto_seq {e:?}")))?;
    let boolean = |key: &str, default: bool| -> io::Result<bool> {
        match get(key) {
            Some("true") => Ok(true),
            Some("false") => Ok(false),
            None => Ok(default),
            _ => Err(invalid(format!("{key} must be true or false"))),
        }
    };
    let tx_test = boolean("tx_test", false)?;
    let test_commands = boolean("test_commands", false)?;
    if tx_test && (!cfg!(windows) || get("audio_out").is_some_and(|value| !value.is_empty())) {
        return Err(invalid("tx_test requires Windows and a blank audio_out"));
    }
    let limit = |key: &str| -> io::Result<Option<u8>> {
        get(key)
            .map(|v| v.parse::<u8>().map_err(io::Error::other))
            .transpose()
    };
    if settings.auto_seq != AutoSeq::Manual {
        settings.auto_seq = match get("caller_priority").unwrap_or("preset") {
            "preset" => settings.auto_seq,
            "first" => AutoSeq::FirstCaller,
            "last" => AutoSeq::LastCaller,
            "strongest" => AutoSeq::StrongestCaller,
            "weakest" => AutoSeq::WeakestCaller,
            _ => return Err(invalid("unknown caller_priority")),
        };
        settings.answer_cq = boolean("search_cq", settings.answer_cq)?;
    }
    let options = QsoOptions {
        cq_grid: boolean("cq_grid", true)?,
        reply_grid: boolean("reply_grid", false)?,
        cq_scope: get("cq_scope").unwrap_or(""),
        send_rrr: boolean("send_rrr", false)?,
        strict_cq_scope: boolean("strict_cq_scope", false)?,
        halt_if_peer_answers_other: boolean("halt_if_peer_answers_other", false)?,
        treat_73_as_cq: boolean("treat_73_as_cq", false)?,
        answer_worked: boolean("answer_worked", true)?,
        cq_repeats: limit("cq_repeats")?,
        answer_cq_repeats: limit("answer_cq_repeats")?,
        answer_call_repeats: limit("answer_call_repeats")?,
        roger_report_repeats: limit("roger_report_repeats")?,
        final_repeats: limit("final_repeats")?,
    };
    let mut sequence = Sequencer::with_options(settings, options)
        .map_err(|e| invalid(format!("station or sequencing settings {e:?}")))?;
    let rig = open_rig(&get)?.map(Arc::new);
    let ptt_mode = match get("ptt_mode").unwrap_or("1") {
        "1" => 1,
        "3" => 3,
        _ => return Err(invalid("ptt_mode must be 1 or 3")),
    };
    for key in NOTE_KEYS {
        check_note(get(key).unwrap_or(""))?;
    }
    let tx_parity = match get("tx_parity").unwrap_or("any") {
        "any" => None,
        "even" => Some(0),
        "odd" => Some(1),
        _ => return Err(invalid("tx_parity must be any, even or odd")),
    };
    let bind = get("bind").unwrap_or("127.0.0.1:4738");
    use std::net::ToSocketAddrs;
    if bind.to_socket_addrs()?.next().is_none() {
        return Err(invalid("bind address did not resolve"));
    }
    // Another device can be chosen in Setup, so a missing one is no reason not to
    // start. Each transmission opens it before keying the radio.
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut startup_error = String::new();
    #[cfg(windows)]
    let mut need_output = |device: &str| match waveout::Playback::open(device) {
        Err(error) if !check_only => {
            startup_error = format!("audio output: {error}");
            Ok(())
        }
        result => result.map(drop),
    };
    #[cfg(windows)]
    if let Some(device) = get("audio_out").filter(|value| !value.is_empty()) {
        if rig.is_none() || ptt_mode != 3 {
            return Err(invalid(
                "Windows audio_out requires rig_model and ptt_mode=3 (USB-D data PTT)",
            ));
        }
        need_output(device)?;
    }
    let tune_audio_out = get("tune_audio_out").filter(|value| !value.is_empty());
    if let Some(device) = tune_audio_out {
        if rig.is_none() || !cfg!(windows) {
            return Err(invalid("tune_audio_out requires Windows and rig_model"));
        }
        #[cfg(windows)]
        need_output(device)?;
        #[cfg(not(windows))]
        let _ = device;
    }
    if check_only {
        return Ok(());
    }
    if !options.answer_worked {
        match fs::read_to_string(get("log").unwrap_or("qso.csv")) {
            Ok(records) => {
                for line in records.lines().skip(1) {
                    if let Some((_, rest)) = line.split_once(',')
                        && let Some((call, _)) =
                            rest.strip_prefix('"').and_then(|s| s.split_once('"'))
                    {
                        sequence.remember_worked(call);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let log = logbook::Logbook::open(Path::new(get("log").unwrap_or("qso.csv")))?;
    let output_level = load_level(&path).unwrap_or(10);
    let halt = Arc::new(Halt::default());
    let server = Mutex::new(Server {
        receiver: Ft8Decoder::new(),
        heard_calls: HeardCalls::default(),
        sequence,
        latest: None,
        rx_slot_id: 0,
        latest_rx_slot: None,
        rx_history: VecDeque::new(),
        timed_caller: None,
        rx_generation: 0,
        rx_abort: Arc::default(),
        chosen_slot: None,
        early_rx: None,
        last_peer: None,
        name_row: None,
        unnamed: None,
        early_revision: 0,
        #[cfg(windows)]
        live_pcm: VecDeque::new(),
        #[cfg(windows)]
        live_pcm_id: 0,
        own_name,
        log,
        grid: required("grid")?,
        qso_start: None,
        audio_in: get("audio_in").filter(|s| !s.is_empty()),
        audio_out: get("audio_out").filter(|s| !s.is_empty()),
        rig,
        ptt_mode,
        tx_test,
        input_level: 50,
        tune_power: output_level,
        tx_level: Arc::new(AtomicU8::new(output_level)),
        tune_until: None,
        tune_audio_out,
        tune_request: None,
        tune_active: false,
        ptt_fault: false,
        halt: Arc::clone(&halt),
        test_commands,
        tx_parity,
        config_path: &path,
        instance_id: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos(),
        auto_seq,
        worked: worked::Worked::load(
            Path::new(get("log").unwrap_or("qso.csv")),
            (devices::utc_ms()? / 1000) as i64,
        ),
        band: None,
        exchange_log: exchange_log::ExchangeLog::new(
            Path::new(get("log").unwrap_or("qso.csv"))
                .parent()
                .map_or_else(std::path::PathBuf::new, Path::to_path_buf),
        ),
        restart_requested: false,
        exit_requested: false,
        last_request: Instant::now(),
        ant: get("ant").unwrap_or("").into(),
        rig_name: get("rig").unwrap_or("").into(),
        scheduler: SlotScheduler::new(match tx_parity {
            Some(0) => TxParity::Even,
            Some(_) => TxParity::Odd,
            None => TxParity::FollowReceive,
        }),
        activity: "IDLE",
        plan_revision: 0,
        latest_pcm: None,
        latest_tx: None,
        started_tx: None,
        failed_tx: None,
        automatic_error: startup_error,
    });
    #[cfg(windows)]
    devices::unkey_on_exit()?;
    let listener = TcpListener::bind(bind)?;
    eprintln!("FT8 server listening on {}", listener.local_addr()?);
    let shutdown = AtomicBool::new(false);
    let closing = AtomicBool::new(false);
    let active = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        scope.spawn(|| automatic::worker(&server, &shutdown));
        #[cfg(windows)]
        if tune_audio_out.is_some() {
            scope.spawn(|| tune_worker(&server, &shutdown));
        }
        accept(scope, &listener, token, &server, &halt, &closing, &active);
        shutdown.store(true, Ordering::Release);
    });
    let server = server.into_inner().expect("server mutex");
    if server.ptt_fault
        && let Some(rig) = &server.rig
    {
        for _ in 0..5 {
            if rig.ptt_off().and_then(|()| rig.restore_rx()).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    if server.restart_requested {
        drop(listener);
        drop(server);
        let mut command = server_command(Path::new(&path))?;
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            return Err(command.exec());
        }
        #[cfg(not(unix))]
        command.spawn()?;
    }
    Ok(())
}

#[cfg(windows)]
fn tune_worker(state: &Mutex<Server<'_>>, shutdown: &AtomicBool) {
    while !shutdown.load(Ordering::Acquire) {
        let job = {
            let mut state = state.lock().expect("server mutex");
            if let Some(hz) = state.tune_request.take() {
                state.tune_active = true;
                Some((
                    state.rig.clone().expect("validated Tune rig"),
                    state.tune_audio_out.expect("validated Tune endpoint"),
                    hz,
                    Arc::clone(&state.tx_level),
                    Arc::clone(&state.halt.tune_cancel),
                ))
            } else {
                None
            }
        };
        if let Some((rig, device, hz, level, cancel)) = job {
            let result = rig.tune(device, hz, &level, &cancel);
            let mut state = state.lock().expect("server mutex");
            state.tune_active = false;
            if let Err(error) = result {
                let message = error.to_string();
                state.ptt_fault = message.starts_with(devices::PTT_FAULT);
                state.automatic_error = message.replace(['\r', '\n', '\t'], " ");
                eprintln!("Tune: {}", state.automatic_error);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
