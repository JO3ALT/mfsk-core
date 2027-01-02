use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU8, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::devices::{CHUNK, scale_chunk};

pub(super) type Handle = *mut c_void;

#[repr(C)]
struct Caps {
    manufacturer: u16,
    product: u16,
    version: u32,
    name: [u16; 32],
    formats: u32,
    channels: u16,
    reserved: u16,
    support: u32,
}

#[repr(C, packed)]
pub(super) struct Format {
    pub tag: u16,
    pub channels: u16,
    pub rate: u32,
    pub bytes_per_sec: u32,
    pub alignment: u16,
    pub bits: u16,
    pub extra: u16,
}

#[repr(C)]
pub(super) struct Header {
    data: *mut i16,
    length: u32,
    recorded: u32,
    user: usize,
    flags: u32,
    loops: u32,
    next: *mut Header,
    reserved: usize,
}

#[link(name = "winmm")]
unsafe extern "system" {
    fn waveOutGetNumDevs() -> u32;
    fn waveOutGetDevCapsW(id: usize, caps: *mut Caps, cb: u32) -> u32;
    fn waveOutOpen(
        out: *mut Handle,
        id: u32,
        format: *const Format,
        cb: usize,
        user: usize,
        flags: u32,
    ) -> u32;
    fn waveOutPrepareHeader(out: Handle, header: *mut Header, len: u32) -> u32;
    fn waveOutWrite(out: Handle, header: *mut Header, len: u32) -> u32;
    fn waveOutReset(out: Handle) -> u32;
    fn waveOutUnprepareHeader(out: Handle, header: *mut Header, len: u32) -> u32;
    fn waveOutClose(out: Handle) -> u32;
}

pub(super) const HEADER_BYTES: u32 = size_of::<Header>() as u32;
const PCM: Format = Format {
    tag: 1,
    channels: 1,
    rate: 8000,
    bytes_per_sec: 16000,
    alignment: 2,
    bits: 16,
    extra: 0,
};

pub(super) fn check(operation: &str, result: u32) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Windows audio {operation}: error {result}"
        )))
    }
}

pub fn outputs() -> Vec<(u32, String)> {
    (0..unsafe { waveOutGetNumDevs() })
        .filter_map(|id| {
            let mut caps = std::mem::MaybeUninit::<Caps>::uninit();
            if unsafe {
                waveOutGetDevCapsW(id as usize, caps.as_mut_ptr(), size_of::<Caps>() as u32)
            } != 0
            {
                return None;
            }
            let caps = unsafe { caps.assume_init() };
            let end = caps
                .name
                .iter()
                .position(|&x| x == 0)
                .unwrap_or(caps.name.len());
            // Settings are stored without spaces at the end.
            let name = String::from_utf16_lossy(&caps.name[..end]);
            Some((id, name.trim_end().into()))
        })
        .collect()
}

/// 400 ms are queued ahead: enough to ride out scheduling delays while a level
/// change is still heard promptly.
const QUEUE: usize = 4;
const WHDR_DONE: u32 = 1;

pub(super) struct Buffer {
    pub header: Box<Header>,
    pub pcm: Vec<i16>,
    pub queued: bool,
}

impl Buffer {
    pub fn new(samples: usize) -> Self {
        let mut pcm = vec![0; samples];
        let header = Box::new(Header {
            data: pcm.as_mut_ptr(),
            length: (samples * 2) as u32,
            recorded: 0,
            user: 0,
            flags: 0,
            loops: 0,
            next: null_mut(),
            reserved: 0,
        });
        Self {
            header,
            pcm,
            queued: false,
        }
    }

    /// Bytes the driver recorded; read only after `done`.
    pub fn recorded(&self) -> usize {
        unsafe { (&raw const self.header.recorded).read_volatile() as usize }
    }

    /// The driver updates the flags while it owns the header.
    pub fn done(&self) -> bool {
        !self.queued || unsafe { (&raw const self.header.flags).read_volatile() } & WHDR_DONE != 0
    }
}

pub struct Playback {
    handle: Handle,
    buffers: Vec<Buffer>,
}

impl Playback {
    pub fn open(name: &str) -> io::Result<Self> {
        let devices = outputs();
        let mut matches = devices.iter().filter(|(_, label)| label == name);
        let Some((id, _)) = matches.next() else {
            return Err(io::Error::other(format!(
                "audio output device not found: {name}"
            )));
        };
        if matches.next().is_some() {
            return Err(io::Error::other("audio output device name is ambiguous"));
        }
        let mut handle = null_mut();
        // The explicit endpoint avoids routing a transmit signal to the default audio device.
        check("open", unsafe {
            waveOutOpen(&mut handle, *id, &PCM, 0, 0, 0)
        })?;
        let mut playback = Self {
            handle,
            buffers: Vec::with_capacity(QUEUE),
        };
        for _ in 0..QUEUE {
            let mut buffer = Buffer::new(CHUNK);
            check("prepare", unsafe {
                waveOutPrepareHeader(handle, &mut *buffer.header, HEADER_BYTES)
            })?;
            playback.buffers.push(buffer);
        }
        Ok(playback)
    }

    /// Play to the end or until `cancelled`, following changes of `level` (percent).
    pub fn play(
        &mut self,
        pcm: &[i16],
        level: &AtomicU8,
        mut cancelled: impl FnMut() -> bool,
    ) -> io::Result<()> {
        let limit = Duration::from_secs_f64(pcm.len() as f64 / 8000.0 + 1.0);
        let end = Instant::now() + limit;
        let mut previous = level.load(Ordering::Relaxed).min(100);
        let mut chunks = pcm.chunks(CHUNK);
        let mut next = 0;
        let mut pending = chunks.next();
        let result = loop {
            if cancelled() {
                break Ok(());
            }
            if Instant::now() > end {
                break Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Windows audio playback stalled",
                ));
            }
            // Buffers finish in the order they were queued.
            while let Some(chunk) = pending
                && self.buffers[next].done()
            {
                let buffer = &mut self.buffers[next];
                buffer.pcm.fill(0);
                scale_chunk(chunk, &mut previous, level, &mut buffer.pcm);
                check("write", unsafe {
                    waveOutWrite(self.handle, &mut *buffer.header, HEADER_BYTES)
                })?;
                buffer.queued = true;
                next = (next + 1) % QUEUE;
                pending = chunks.next();
            }
            if pending.is_none() && self.buffers.iter().all(Buffer::done) {
                break Ok(());
            }
            thread::sleep(Duration::from_millis(10));
        };
        check("stop", unsafe { waveOutReset(self.handle) })?;
        result
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        unsafe {
            waveOutReset(self.handle);
            for mut buffer in self.buffers.drain(..) {
                if waveOutUnprepareHeader(self.handle, &mut *buffer.header, HEADER_BYTES) != 0 {
                    // A driver that still owns the buffers must not see freed memory.
                    std::mem::forget(buffer);
                }
            }
            waveOutClose(self.handle);
        }
    }
}
