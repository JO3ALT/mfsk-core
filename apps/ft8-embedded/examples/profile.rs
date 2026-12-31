//! Host-only measurement for one or more consecutive 12 kHz mono s16le slots.
//! Keep this single-threaded: the counters cover all allocations in the process.
use ft8_embedded::{Depth, decode_slot};
use mfsk_core::engine::dsp::resample::resample_to_8k;
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{self, Read};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
struct Meter;

// SAFETY: all operations are delegated to System with unchanged pointers
// and layouts. Updating the atomic counters does not allocate.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let size = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
            PEAK.fetch_max(size, Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static HEAP: Meter = Meter;

fn main() -> io::Result<()> {
    let mut raw = vec![0; 360_000];
    let mut input = io::stdin().lock();
    println!("slot,depth,decodes,elapsed_us,extra_heap_bytes");
    for slot in 0.. {
        if input.read(&mut raw[..1])? == 0 {
            break;
        }
        input.read_exact(&mut raw[1..])?;
        let pcm: Vec<_> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(i16::from_le_bytes)
            .collect();
        let audio = resample_to_8k(&pcm, 12000);
        for depth in [Depth::Fast, Depth::Balanced, Depth::Deep] {
            let before = LIVE.load(Relaxed);
            PEAK.store(before, Relaxed);
            let start = Instant::now();
            let rows = decode_slot(&audio, depth, None).unwrap();
            let us = start.elapsed().as_micros();
            let peak = PEAK.load(Relaxed) - before;
            println!("{slot},{depth:?},{},{us},{peak}", rows.len());
        }
    }
    Ok(())
}
