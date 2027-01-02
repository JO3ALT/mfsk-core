//! What the Setup dialog can choose from: radios, serial ports, audio devices.
//!
//! Printed by a separate process: Hamlib's model list must not be built while
//! another thread operates the radio.
use super::hamlib;

/// `get` reads the configuration in use. The rows are `KIND<TAB>value`.
pub fn print<'a>(get: &impl Fn(&str) -> Option<&'a str>) {
    for port in serial_ports() {
        println!("SERIAL\t{port}");
    }
    let (inputs, outputs) = audio();
    for device in inputs {
        println!("AUDIO_IN\t{device}");
    }
    for device in outputs {
        println!("AUDIO_OUT\t{device}");
    }
    #[cfg(windows)]
    if let Some(name) = get("audio_in").and_then(super::wavein::listed_name) {
        println!("AUDIO_IN_NOW\t{name}");
    }
    match hamlib::models(get("hamlib").filter(|path| !path.is_empty())) {
        Ok(models) => {
            for (number, maker, name) in models {
                println!("RIG\t{number}\t{maker}\t{name}");
            }
        }
        Err(error) => println!("NOTE\tNo radio list: {error}"),
    }
}

/// Keep the names that identify one device.
#[cfg(windows)]
fn unique(devices: Vec<(u32, String)>) -> Vec<String> {
    let names: Vec<_> = devices.into_iter().map(|(_, name)| name).collect();
    let count = |name: &String| names.iter().filter(|other| *other == name).count();
    names
        .iter()
        .filter(|name| count(name) == 1)
        .cloned()
        .collect()
}

#[cfg(windows)]
fn audio() -> (Vec<String>, Vec<String>) {
    (
        unique(super::wavein::inputs()),
        unique(super::waveout::outputs()),
    )
}

#[cfg(windows)]
fn serial_ports() -> Vec<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryDosDeviceW(name: *const u16, target: *mut u16, size: u32) -> u32;
    }
    (1..=256)
        .map(|number| format!("COM{number}"))
        .filter(|port| {
            let name: Vec<u16> = port.encode_utf16().chain([0]).collect();
            let mut target = [0; 512];
            unsafe { QueryDosDeviceW(name.as_ptr(), target.as_mut_ptr(), 512) != 0 }
        })
        .collect()
}

/// The device names that `arecord -L` and `aplay -L` start a line with.
#[cfg(not(windows))]
fn audio() -> (Vec<String>, Vec<String>) {
    let list = |program| {
        std::process::Command::new(program)
            .arg("-L")
            .output()
            .map(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .filter(|line| !line.is_empty() && !line.starts_with(char::is_whitespace))
                    .map(Into::into)
                    .collect()
            })
            .unwrap_or_default()
    };
    (list("arecord"), list("aplay"))
}

#[cfg(not(windows))]
fn serial_ports() -> Vec<String> {
    let mut ports: Vec<_> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with("ttyUSB") || name.starts_with("ttyACM"))
        .map(|name| format!("/dev/{name}"))
        .collect();
    ports.sort();
    ports
}
