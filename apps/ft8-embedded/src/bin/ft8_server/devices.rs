//! Audio devices and the Hamlib rigctld default protocol.
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
#[cfg(not(windows))]
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ft8_embedded::SLOT_SAMPLES;

pub const PTT_FAULT: &str = "PTT OFF NOT CONFIRMED";
/// 13.4 s: the 0.5 s lead-in, the 12.64 s signal and room for output latency.
pub const TX_SAMPLES: usize = 107_200;
const TX_LEAD_MS: u64 = 500;
/// Keying later than this skips the slot. Up to TX_LEAD_MS the signal stays on
/// time by trimming the lead-in; the rest is a DT of at most +0.5 s.
const TX_LATE_LIMIT_MS: u64 = 1000;

/// Set while the process is exiting, so playback ends and PTT is released.
static STOPPING: AtomicBool = AtomicBool::new(false);
static KEYED: AtomicBool = AtomicBool::new(false);

/// Operations that still have to restore the dial or the RF power setting.
static ACTIVE: AtomicU32 = AtomicU32::new(0);

struct ActiveGuard;

impl ActiveGuard {
    fn new() -> Self {
        ACTIVE.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

fn halted(armed: Option<&AtomicBool>) -> bool {
    STOPPING.load(Ordering::SeqCst) || armed.is_some_and(|armed| !armed.load(Ordering::Acquire))
}

pub fn stopping() -> bool {
    STOPPING.load(Ordering::SeqCst)
}

/// Release PTT and restore the radio before Ctrl-C, a closed console or a logoff ends the process.
#[cfg(windows)]
pub fn unkey_on_exit() -> io::Result<()> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }
    unsafe extern "system" fn handler(_: u32) -> i32 {
        STOPPING.store(true, Ordering::SeqCst);
        let end = Instant::now() + Duration::from_millis(4500);
        while (KEYED.load(Ordering::SeqCst) || ACTIVE.load(Ordering::SeqCst) > 0)
            && Instant::now() < end
        {
            thread::sleep(Duration::from_millis(10));
        }
        0 // Continue with the default handler, which ends the process.
    }
    if unsafe { SetConsoleCtrlHandler(Some(handler), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn error(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

pub struct Rig {
    address: SocketAddr,
    rx_restore: AtomicU64,
}

struct RigConnection(BufReader<TcpStream>);

impl RigConnection {
    fn command(&mut self, command: &str) -> io::Result<String> {
        writeln!(self.0.get_mut(), "{command}")?;
        self.line()
    }

    fn line(&mut self) -> io::Result<String> {
        let mut line = String::new();
        (&mut self.0).take(256).read_line(&mut line)?;
        if !line.ends_with('\n') {
            return Err(error("incomplete Hamlib response"));
        }
        let line = line.trim();
        if line.starts_with("RPRT ") && line != "RPRT 0" {
            return Err(error(format!("Hamlib: {line}")));
        }
        Ok(line.into())
    }

    fn set(&mut self, command: &str) -> io::Result<()> {
        if self.command(command)? != "RPRT 0" {
            return Err(error(format!(
                "unexpected Hamlib acknowledgement for {command}"
            )));
        }
        Ok(())
    }

    fn require_rx(&mut self) -> io::Result<()> {
        if self.command("t")? == "0" {
            Ok(())
        } else {
            Err(error("Hamlib did not confirm RX (PTT off)"))
        }
    }

    fn ptt_off(&mut self) -> io::Result<()> {
        self.set("T 0")?;
        self.require_rx()?;
        KEYED.store(false, Ordering::SeqCst);
        Ok(())
    }

    /// Key the transmitter and read the state back before any audio starts.
    fn ptt_on(&mut self, mode: u8) -> io::Result<()> {
        KEYED.store(true, Ordering::SeqCst);
        if stopping() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "server exiting"));
        }
        self.set(&format!("T {mode}"))?;
        if !matches!(self.command("t")?.as_str(), "1" | "2" | "3") {
            return Err(error("Hamlib did not confirm PTT"));
        }
        Ok(())
    }
}

impl Rig {
    pub fn new(address: SocketAddr) -> Self {
        Self {
            address,
            rx_restore: AtomicU64::new(0),
        }
    }

    fn connect(&self) -> io::Result<RigConnection> {
        let timeout = Duration::from_secs(3);
        let stream = TcpStream::connect_timeout(&self.address, timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        Ok(RigConnection(BufReader::new(stream)))
    }

    pub fn frequency(&self) -> io::Result<u64> {
        self.connect()?
            .command("f")?
            .parse()
            .map_err(io::Error::other)
    }

    pub fn set_frequency(&self, hz: u64) -> io::Result<()> {
        if hz == 0 || hz > 999_999_999_999 {
            return Err(error("invalid dial frequency in Hz"));
        }
        self.restore_rx()?;
        let mut link = self.connect()?;
        link.require_rx()?;
        link.set(&format!("F {hz}"))
    }

    pub fn require_rx(&self) -> io::Result<()> {
        self.connect()?.require_rx()
    }

    pub fn ptt_off(&self) -> io::Result<()> {
        self.connect()?.ptt_off()
    }

    #[cfg(windows)]
    pub fn tune(
        &self,
        device: &str,
        frequency_hz: f32,
        level: &AtomicU8,
        cancelled: &AtomicBool,
    ) -> io::Result<()> {
        use ft8_embedded::{SAMPLE_RATE, TuneTone};
        let mut pcm = vec![0; 10 * SAMPLE_RATE as usize];
        TuneTone::new(frequency_hz)
            .and_then(|mut tone| tone.render(12_000, &mut pcm))
            .map_err(|err| error(format!("tune tone: {err:?}")))?;
        let mut playback = super::waveout::Playback::open(device)?;
        let _active = ActiveGuard::new();
        self.restore_rx()?;
        let mut rig = self.connect()?;
        rig.require_rx()?;
        let mode = rig.command("m")?;
        let _passband = rig.line()?;
        if mode != "PKTUSB" {
            return Err(error(format!(
                "Tune requires USB-D (PKTUSB); current mode is {mode}"
            )));
        }
        if rig.command("s")? != "0" {
            return Err(error("turn off hardware split before tuning"));
        }
        let _tx_vfo = rig.line()?;
        let result = (|| {
            if cancelled.load(Ordering::Acquire) {
                return Ok(());
            }
            rig.ptt_on(3)?;
            if cancelled.load(Ordering::Acquire) {
                return Ok(());
            }
            playback.play(&pcm, level, || {
                cancelled.load(Ordering::Acquire) || stopping()
            })
        })();
        let off = rig
            .ptt_off()
            .or_else(|_| self.ptt_off())
            .or_else(|_| self.ptt_off());
        drop(playback);
        off.map_err(|e| error(format!("{PTT_FAULT}: {e}")))?;
        result
    }

    pub fn restore_rx(&self) -> io::Result<()> {
        if self.rx_restore.load(Ordering::Relaxed) != 0 {
            self.restore_on(&mut self.connect()?)?;
        }
        Ok(())
    }

    fn restore_on(&self, link: &mut RigConnection) -> io::Result<()> {
        let hz = self.rx_restore.load(Ordering::Relaxed);
        if hz != 0 {
            link.require_rx()?;
            link.set(&format!("F {hz}"))?;
            let confirmed = link
                .command("f")?
                .parse::<u64>()
                .map_err(io::Error::other)?;
            if confirmed != hz {
                return Err(error(format!(
                    "RX DIAL RESTORE NOT CONFIRMED: expected {hz}, got {confirmed}"
                )));
            }
            self.rx_restore.store(0, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Transmit slot PCM. `slot_guard` holds the slot start in UTC milliseconds
    /// and the flag that cancels the transmission when cleared. `level` scales
    /// the audio in percent and may change while on the air.
    pub fn transmit(
        &self,
        device: &str,
        ptt_mode: u8,
        level: &AtomicU8,
        pcm: &[i16],
        dial_offset: i32,
        slot_guard: Option<(u64, &AtomicBool)>,
    ) -> io::Result<()> {
        // Opening the endpoint first means a missing device never keys the radio.
        #[cfg(windows)]
        let mut playback = super::waveout::Playback::open(device)?;
        #[cfg(windows)]
        let player = |pcm: &[i16], stop: &mut dyn FnMut() -> bool| playback.play(pcm, level, stop);
        #[cfg(not(windows))]
        let player = |pcm: &[i16], stop: &mut dyn FnMut() -> bool| play(device, pcm, level, stop);
        self.transmit_with(ptt_mode, pcm, dial_offset, slot_guard, player)
    }

    fn transmit_with(
        &self,
        ptt_mode: u8,
        pcm: &[i16],
        dial_offset: i32,
        slot_guard: Option<(u64, &AtomicBool)>,
        player: impl FnOnce(&[i16], &mut dyn FnMut() -> bool) -> io::Result<()>,
    ) -> io::Result<()> {
        let _active = ActiveGuard::new();
        self.restore_rx()?;
        let mut link = self.connect()?;
        link.require_rx()?;
        let result = (|| {
            if dial_offset != 0 || ptt_mode == 3 {
                let mode = link.command("m")?;
                let _passband = link.line()?;
                if mode != "PKTUSB" && (ptt_mode == 3 || mode != "USB") {
                    return Err(error(format!(
                        "transmission requires USB-D (PKTUSB), or USB with ptt_mode=1; got {mode}"
                    )));
                }
                let split = link.command("s")?;
                let _tx_vfo = link.line()?;
                if split != "0" {
                    return Err(error("turn off hardware split before transmitting"));
                }
            }
            if dial_offset != 0 {
                let rx = link
                    .command("f")?
                    .parse::<u64>()
                    .map_err(io::Error::other)?;
                let tx = rx
                    .checked_add_signed(i64::from(dial_offset))
                    .filter(|hz| *hz > 0)
                    .ok_or_else(|| error("invalid temporary TX dial frequency"))?;
                // Save before sending F: an acknowledgement can be lost after the rig changes.
                self.rx_restore.store(rx, Ordering::Relaxed);
                link.set(&format!("F {tx}"))?;
                let confirmed = link
                    .command("f")?
                    .parse::<u64>()
                    .map_err(io::Error::other)?;
                if confirmed != tx {
                    return Err(error(format!(
                        "TX DIAL NOT CONFIRMED: expected {tx}, got {confirmed}"
                    )));
                }
            }
            if let Some((start_ms, armed)) = slot_guard {
                if !armed.load(Ordering::Acquire) {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "automatic TX cancelled",
                    ));
                }
                if utc_ms()? > start_ms + TX_LATE_LIMIT_MS {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "TX slot deadline missed",
                    ));
                }
            }
            link.ptt_on(ptt_mode)?;
            let skip = match slot_guard {
                Some((start_ms, _)) => {
                    let late = utc_ms()?.saturating_sub(start_ms);
                    eprintln!("TX: keyed at +{late} ms");
                    late.min(TX_LEAD_MS) as usize * 8
                }
                None => 0,
            };
            let armed = slot_guard.map(|(_, armed)| armed);
            let played = player(&pcm[skip..], &mut || halted(armed));
            if halted(armed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "TX halted"));
            }
            played
        })();
        let unkeyed = link.ptt_off();
        drop(link);
        if unkeyed.is_err() {
            self.ptt_off()
                .or_else(|_| self.ptt_off())
                .map_err(|e| error(format!("{PTT_FAULT}: {e}")))?;
        }
        self.restore_rx()
            .or_else(|_| self.restore_rx())
            .map_err(|e| error(format!("RX DIAL RESTORE FAILED: {e}")))?;
        result
    }
}

pub fn utc_ms() -> io::Result<u64> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    Ok(now.as_secs() * 1000 + u64::from(now.subsec_millis()))
}

/// Best-effort slot alignment from the server's clock. ALSA startup
/// and buffering add latency after this boundary.
pub fn wait_slot(parity: Option<u64>) -> io::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let slot = Duration::from_secs(15);
    let offset = Duration::new(now.as_secs() % 15, now.subsec_nanos());
    let next = (now.as_secs() / 15) + 1;
    let wait = if parity.is_some_and(|p| next % 2 != p) {
        slot + slot - offset
    } else {
        slot - offset
    };
    thread::sleep(wait);
    Ok(())
}

#[cfg(not(windows))]
fn audio_command(program: &str, device: &str) -> Command {
    let mut command = Command::new("timeout");
    command.args([
        "-k",
        "1s",
        "19s",
        program,
        "-q",
        "-D",
        device,
        "-t",
        "raw",
        "-f",
        "S16_LE",
        "-c",
        "1",
        "-r",
        "8000",
        "--buffer-time=100000",
    ]);
    command
}

pub fn capture(device: &str) -> io::Result<Vec<i16>> {
    capture_samples(device, SLOT_SAMPLES)
}

/// End automatic capture just before the slot boundary so decoding can
/// start while the nominal FT8 signal has already finished.
#[cfg(not(windows))]
pub fn capture_early(device: &str) -> io::Result<Vec<i16>> {
    capture_samples(device, 112_000)
}

fn capture_samples(device: &str, samples: usize) -> io::Result<Vec<i16>> {
    let mut raw = record(device, samples)?;
    if raw.len() != 2 * samples {
        return Err(error(format!(
            "capture returned {} bytes, expected {}",
            raw.len(),
            2 * samples,
        )));
    }
    raw.resize(2 * SLOT_SAMPLES, 0);
    Ok(raw
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
        .collect())
}

#[cfg(not(windows))]
fn record(device: &str, samples: usize) -> io::Result<Vec<u8>> {
    let mut child = audio_command("arecord", device)
        .args(["-s", &samples.to_string()])
        .stdout(Stdio::piped())
        .spawn()?;
    let mut raw = Vec::with_capacity(2 * samples);
    let read = child
        .stdout
        .take()
        .unwrap()
        .take((2 * samples + 1) as u64)
        .read_to_end(&mut raw);
    let status = child.wait()?;
    read?;
    if !status.success() {
        return Err(error(format!("arecord returned {status}")));
    }
    Ok(raw)
}

/// 14.5 s: a signal up to 1.3 s late still fits, and the device is free again
/// before the next slot.
#[cfg(windows)]
const CAPTURE_SAMPLES: usize = 116_000;

#[cfg(windows)]
fn record(device: &str, samples: usize) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_secs(19);
    record_windows(device, samples, samples, deadline, None, |_| {})
}

#[cfg(windows)]
pub fn capture_chunks(
    device: &str,
    cutoff: Instant,
    shutdown: &AtomicBool,
    on_chunk: impl FnMut(&[u8]),
) -> io::Result<Vec<u8>> {
    record_windows(
        device,
        CAPTURE_SAMPLES,
        ft8_embedded::EARLY_DECODE_SAMPLES,
        cutoff,
        Some(shutdown),
        on_chunk,
    )
}

/// Record until `samples` or the deadline; fewer than `required` is an error.
#[cfg(windows)]
fn record_windows(
    device: &str,
    samples: usize,
    required: usize,
    deadline: Instant,
    shutdown: Option<&AtomicBool>,
    mut on_chunk: impl FnMut(&[u8]),
) -> io::Result<Vec<u8>> {
    let stopped = || shutdown.is_some_and(|flag| flag.load(Ordering::Acquire));
    let mut recorder = super::wavein::Recorder::start(device)?;
    let mut raw = Vec::with_capacity(2 * samples);
    while raw.len() < 2 * samples
        && let Some(chunk) = recorder.chunk(deadline, stopped)?
    {
        let start = raw.len();
        raw.extend(chunk.iter().flat_map(|sample| sample.to_le_bytes()));
        raw.truncate(2 * samples);
        on_chunk(&raw[start..]);
    }
    if stopped() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "capture stopped for restart",
        ));
    }
    if raw.len() < 2 * required {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "USB audio capture timed out",
        ));
    }
    Ok(raw)
}

/// Samples per playback chunk: a level change is heard within a few of these.
pub const CHUNK: usize = 800;

/// Scale one chunk, ramping from the previous level so a change does not click.
pub fn scale_chunk(pcm: &[i16], previous: &mut u8, level: &AtomicU8, out: &mut [i16]) {
    let next = level.load(Ordering::Relaxed).min(100);
    let (from, to) = (i64::from(*previous), i64::from(next));
    let count = pcm.len() as i64;
    for (index, (sample, out)) in (1..).zip(pcm.iter().zip(out)) {
        let gain = from * count + (to - from) * index;
        *out = (i64::from(*sample) * gain / (100 * count)) as i16;
    }
    *previous = next;
}

#[cfg(not(windows))]
fn play(
    device: &str,
    pcm: &[i16],
    level: &AtomicU8,
    stop: &mut dyn FnMut() -> bool,
) -> io::Result<()> {
    let mut child = Command::new("aplay")
        .args([
            "-q",
            "-D",
            device,
            "-t",
            "raw",
            "-f",
            "S16_LE",
            "-c",
            "1",
            "-r",
            "8000",
            "--buffer-time=100000",
        ])
        .stdin(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    thread::scope(|scope| {
        let start = Instant::now();
        // Stay 300 ms ahead instead of filling the pipe, so level changes are prompt.
        // Killing aplay ends this thread through a write error.
        let writer = scope.spawn(move || {
            let mut previous = level.load(Ordering::Relaxed).min(100);
            let mut scaled = [0; CHUNK];
            for (index, chunk) in pcm.chunks(CHUNK).enumerate() {
                let due = Duration::from_millis(100 * index as u64);
                thread::sleep(due.saturating_sub(start.elapsed() + Duration::from_millis(300)));
                scale_chunk(chunk, &mut previous, level, &mut scaled);
                let raw: Vec<_> = scaled[..chunk.len()]
                    .iter()
                    .flat_map(|sample| sample.to_le_bytes())
                    .collect();
                stdin.write_all(&raw)?;
            }
            Ok::<_, io::Error>(())
        });
        let result = loop {
            if stop() {
                break Err(io::Error::new(io::ErrorKind::Interrupted, "TX halted"));
            }
            if start.elapsed() > Duration::from_secs(19) {
                break Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "playback timed out",
                ));
            }
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break Ok(()),
                Ok(Some(status)) => break Err(error(format!("aplay returned {status}"))),
                Ok(None) => thread::sleep(Duration::from_millis(15)),
                Err(e) => break Err(e),
            }
        };
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let written = writer
            .join()
            .map_err(|_| error("playback writer panicked"))?;
        result.and(written)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex, MutexGuard};

    // KEYED is process-wide, so these tests run one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    #[derive(Default)]
    struct Fake {
        log: Vec<String>,
        ptt: u8,
        dial: u64,
        mode: &'static str,
        /// Drop the connection instead of answering this many `T 0` commands.
        lose_unkey: u32,
    }

    fn rig(fake: Fake) -> (Rig, Arc<Mutex<Fake>>, MutexGuard<'static, ()>) {
        let serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let rig = Rig::new(listener.local_addr().unwrap());
        let fake = Arc::new(Mutex::new(fake));
        let shared = Arc::clone(&fake);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = BufReader::new(stream.unwrap());
                let mut line = String::new();
                while stream.read_line(&mut line).is_ok_and(|n| n > 0) {
                    let command = line.trim().to_owned();
                    line.clear();
                    let mut fake = shared.lock().unwrap();
                    fake.log.push(command.clone());
                    let reply = match command.split_once(' ') {
                        Some(("T", "0")) if fake.lose_unkey > 0 => {
                            fake.lose_unkey -= 1;
                            break;
                        }
                        Some(("T", ptt)) => {
                            fake.ptt = ptt.parse().unwrap();
                            "RPRT 0".into()
                        }
                        Some(("F", hz)) => {
                            fake.dial = hz.parse().unwrap();
                            "RPRT 0".into()
                        }
                        _ => match command.as_str() {
                            "t" => fake.ptt.to_string(),
                            "f" => fake.dial.to_string(),
                            "m" => format!("{}\n3000", fake.mode),
                            "s" => "0\nVFOA".into(),
                            _ => "RPRT -1".into(),
                        },
                    };
                    writeln!(stream.get_mut(), "{reply}").unwrap();
                }
            }
        });
        (rig, fake, serial)
    }

    fn radio() -> Fake {
        Fake {
            dial: 14_074_000,
            mode: "PKTUSB",
            ..Fake::default()
        }
    }

    fn assert_receiving(fake: &Mutex<Fake>) {
        let fake = fake.lock().unwrap();
        assert_eq!((fake.ptt, fake.dial), (0, 14_074_000), "{:?}", fake.log);
        assert!(!KEYED.load(Ordering::SeqCst));
    }

    #[test]
    fn transmit_shifts_keys_plays_unkeys_and_restores_in_order() {
        let (rig, fake, _serial) = rig(radio());
        let armed = AtomicBool::new(true);
        let start = utc_ms().unwrap() - 200;
        let pcm = vec![0; TX_SAMPLES];
        rig.transmit_with(3, &pcm, 350, Some((start, &armed)), |pcm, _| {
            {
                let fake = fake.lock().unwrap();
                assert_eq!((fake.ptt, fake.dial), (3, 14_074_350));
            }
            let skipped = TX_SAMPLES - pcm.len();
            assert!((1600..=4000).contains(&skipped), "{skipped}");
            Ok(())
        })
        .unwrap();
        assert_receiving(&fake);
        let fake = fake.lock().unwrap();
        let set: Vec<_> = fake
            .log
            .iter()
            .filter(|line| line.starts_with(['T', 'F']))
            .collect();
        assert_eq!(set, ["F 14074350", "T 3", "T 0", "F 14074000"]);
    }

    #[test]
    fn level_scales_audio_and_ramps_changes() {
        let level = AtomicU8::new(50);
        let (mut previous, mut out) = (50, [0; CHUNK]);
        scale_chunk(&[12_000; CHUNK], &mut previous, &level, &mut out);
        assert_eq!(out, [6000; CHUNK]);
        level.store(100, Ordering::Relaxed);
        scale_chunk(&[12_000; CHUNK], &mut previous, &level, &mut out);
        assert!(out.is_sorted() && out[0] < 6020 && out[CHUNK - 1] == 12_000);
        level.store(0, Ordering::Relaxed);
        scale_chunk(&[-12_000; CHUNK], &mut previous, &level, &mut out);
        assert_eq!((out[CHUNK - 1], previous), (0, 0));
    }

    #[test]
    fn late_disarmed_or_wrong_mode_never_keys() {
        for (late_ms, is_armed, mode, kind) in [
            (1500, true, "PKTUSB", io::ErrorKind::WouldBlock),
            (0, false, "PKTUSB", io::ErrorKind::Interrupted),
            (0, true, "USB", io::ErrorKind::Other),
        ] {
            let (rig, fake, _serial) = rig(Fake { mode, ..radio() });
            let armed = AtomicBool::new(is_armed);
            let start = utc_ms().unwrap() - late_ms;
            let result = rig.transmit_with(3, &[0; 8000], 100, Some((start, &armed)), |_, _| {
                panic!("must not play")
            });
            assert_eq!(result.unwrap_err().kind(), kind);
            assert_receiving(&fake);
            assert!(!fake.lock().unwrap().log.contains(&"T 3".to_owned()));
        }
    }

    #[test]
    fn audio_failure_and_lost_link_still_unkey() {
        let (rig, fake, _serial) = rig(Fake {
            lose_unkey: 2,
            ..radio()
        });
        let armed = AtomicBool::new(true);
        let start = utc_ms().unwrap();
        let result = rig.transmit_with(3, &[0; 8000], 100, Some((start, &armed)), |_, _| {
            Err(error("audio failed"))
        });
        assert_eq!(result.unwrap_err().to_string(), "audio failed");
        assert_receiving(&fake);
    }

    #[test]
    fn unconfirmed_unkey_is_reported_as_a_ptt_fault() {
        let (rig, fake, _serial) = rig(Fake {
            lose_unkey: 3,
            ..radio()
        });
        let armed = AtomicBool::new(true);
        let start = utc_ms().unwrap();
        let result = rig.transmit_with(3, &[0; 8000], 0, Some((start, &armed)), |_, _| Ok(()));
        assert!(result.unwrap_err().to_string().starts_with(PTT_FAULT));
        assert!(KEYED.load(Ordering::SeqCst));
        rig.ptt_off().unwrap();
        assert_receiving(&fake);
    }
}
