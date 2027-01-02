//! Recording through the Windows wave input API at 48 kHz.
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::ptr::null_mut;
use std::thread;
use std::time::{Duration, Instant};

use super::decimate::{Decimator, FACTOR, INPUT_RATE};
use super::devices::CHUNK;
use super::waveout::{Buffer, Format, HEADER_BYTES, Handle, Header, check};

#[repr(C)]
struct Caps {
    manufacturer: u16,
    product: u16,
    version: u32,
    name: [u16; 32],
    formats: u32,
    channels: u16,
    reserved: u16,
}

#[link(name = "winmm")]
unsafe extern "system" {
    fn waveInGetNumDevs() -> u32;
    fn waveInGetDevCapsW(id: usize, caps: *mut Caps, cb: u32) -> u32;
    fn waveInMessage(device: usize, message: u32, first: usize, second: usize) -> u32;
    fn waveInOpen(
        input: *mut Handle,
        id: u32,
        format: *const Format,
        cb: usize,
        user: usize,
        flags: u32,
    ) -> u32;
    fn waveInPrepareHeader(input: Handle, header: *mut Header, len: u32) -> u32;
    fn waveInAddBuffer(input: Handle, header: *mut Header, len: u32) -> u32;
    fn waveInStart(input: Handle) -> u32;
    fn waveInReset(input: Handle) -> u32;
    fn waveInUnprepareHeader(input: Handle, header: *mut Header, len: u32) -> u32;
    fn waveInClose(input: Handle) -> u32;
}

const DRV_QUERYFUNCTIONINSTANCEID: u32 = 0x811;
const DRV_QUERYFUNCTIONINSTANCEIDSIZE: u32 = 0x812;
const FORMAT: Format = Format {
    tag: 1,
    channels: 1,
    rate: INPUT_RATE,
    bytes_per_sec: INPUT_RATE * 2,
    alignment: 2,
    bits: 16,
    extra: 0,
};
/// 100 ms, one output chunk.
const INPUT_CHUNK: usize = CHUNK * FACTOR;
/// 1 s of buffers, so a busy computer does not lose samples.
const QUEUE: usize = 10;

fn text(units: &[u16]) -> String {
    let end = units.iter().position(|&x| x == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// Windows endpoint identifier, such as `{0.0.1.00000000}.{89af5f38-...}`.
fn endpoint(id: u32) -> Option<String> {
    let mut bytes = 0_u32;
    let size = &raw mut bytes as usize;
    if unsafe { waveInMessage(id as usize, DRV_QUERYFUNCTIONINSTANCEIDSIZE, size, 0) } != 0 {
        return None;
    }
    let mut units = vec![0_u16; bytes as usize / 2];
    let status = unsafe {
        waveInMessage(
            id as usize,
            DRV_QUERYFUNCTIONINSTANCEID,
            units.as_mut_ptr() as usize,
            bytes as usize,
        )
    };
    (status == 0).then(|| text(&units))
}

pub fn inputs() -> Vec<(u32, String)> {
    (0..unsafe { waveInGetNumDevs() })
        .filter_map(|id| {
            let mut caps = MaybeUninit::<Caps>::uninit();
            let size = size_of::<Caps>() as u32;
            if unsafe { waveInGetDevCapsW(id as usize, caps.as_mut_ptr(), size) } != 0 {
                return None;
            }
            Some((
                id,
                text(&unsafe { caps.assume_init() }.name).trim_end().into(),
            ))
        })
        .collect()
}

/// Accept a listed name, the full name Windows shows, or the alternative name
/// of older settings: `@device_cm_{...}\wave_{endpoint GUID}`.
fn find(name: &str) -> io::Result<u32> {
    let devices = inputs();
    let matches: Vec<u32> = if let Some((_, guid)) = name.rsplit_once("\\wave_") {
        let guid = guid.to_ascii_lowercase();
        devices
            .iter()
            .filter(|(id, _)| {
                endpoint(*id).is_some_and(|text| text.to_ascii_lowercase().ends_with(&guid))
            })
            .map(|(id, _)| *id)
            .collect()
    } else {
        // This API cuts names to 31 characters, perhaps after a space.
        let units: Vec<u16> = name.encode_utf16().take(31).collect();
        let listed = String::from_utf16_lossy(&units);
        devices
            .iter()
            .filter(|(_, label)| label == listed.trim_end())
            .map(|(id, _)| *id)
            .collect()
    };
    match matches[..] {
        [id] => Ok(id),
        [] => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("audio input device not found: {name}"),
        )),
        _ => Err(io::Error::other("audio input device name is ambiguous")),
    }
}

/// The listed name of a configured input that is present.
pub fn listed_name(name: &str) -> Option<String> {
    let id = find(name).ok()?;
    inputs()
        .into_iter()
        .find_map(|(other, label)| (other == id).then_some(label))
}

pub struct Recorder {
    handle: Handle,
    buffers: Vec<Buffer>,
    next: usize,
    decimator: Decimator,
}

impl Recorder {
    /// Open the device and start recording at once.
    pub fn start(name: &str) -> io::Result<Self> {
        let id = find(name)?;
        let mut handle = null_mut();
        check("input open", unsafe {
            waveInOpen(&mut handle, id, &FORMAT, 0, 0, 0)
        })?;
        let mut recorder = Self {
            handle,
            buffers: Vec::with_capacity(QUEUE),
            next: 0,
            decimator: Decimator::new(),
        };
        for _ in 0..QUEUE {
            let mut buffer = Buffer::new(INPUT_CHUNK);
            check("input prepare", unsafe {
                waveInPrepareHeader(handle, &mut *buffer.header, HEADER_BYTES)
            })?;
            recorder.buffers.push(buffer);
            recorder.queue(recorder.buffers.len() - 1)?;
        }
        check("input start", unsafe { waveInStart(handle) })?;
        Ok(recorder)
    }

    fn queue(&mut self, index: usize) -> io::Result<()> {
        let buffer = &mut self.buffers[index];
        check("input queue", unsafe {
            waveInAddBuffer(self.handle, &mut *buffer.header, HEADER_BYTES)
        })?;
        buffer.queued = true;
        Ok(())
    }

    /// The next 100 ms at 8 kHz, or None at the deadline or when cancelled.
    pub fn chunk(
        &mut self,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<Option<Vec<i16>>> {
        while !self.buffers[self.next].done() {
            if Instant::now() >= deadline || cancelled() {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(5));
        }
        if self.buffers.iter().all(Buffer::done) {
            // Every buffer is full: the device had nowhere to put new samples.
            return Err(io::Error::other("USB audio samples were lost"));
        }
        let buffer = &self.buffers[self.next];
        let samples = (buffer.recorded() / 2).min(INPUT_CHUNK);
        let mut output = Vec::with_capacity(CHUNK);
        self.decimator.process(&buffer.pcm[..samples], &mut output);
        self.queue(self.next)?;
        self.next = (self.next + 1) % QUEUE;
        Ok(Some(output))
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        unsafe {
            waveInReset(self.handle);
            for mut buffer in self.buffers.drain(..) {
                if waveInUnprepareHeader(self.handle, &mut *buffer.header, HEADER_BYTES) != 0 {
                    // A driver that still owns the buffers must not see freed memory.
                    std::mem::forget(buffer);
                }
            }
            waveInClose(self.handle);
        }
    }
}
