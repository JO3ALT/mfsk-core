//! Daily text log of decodes, transmissions, commands and sequencer changes,
//! for finding out afterwards why a station was or was not answered.
use super::{devices, logbook};
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::PathBuf;

pub(super) struct ExchangeLog {
    directory: PathBuf,
    state: String,
}

impl ExchangeLog {
    pub(super) fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            state: String::new(),
        }
    }

    /// Append `UTC time, event, line` for each line. Failures never stop a QSO.
    pub(super) fn write<'a>(&self, event: &str, lines: impl IntoIterator<Item = &'a str>) {
        let now = devices::utc_ms().unwrap_or(0);
        let (date, time) = logbook::date_time(now / 1000);
        let mut text = String::new();
        for line in lines {
            let line = line.replace(['\r', '\n'], " ");
            let _ = writeln!(
                text,
                "{}:{}:{}.{:03}\t{event}\t{line}",
                &time[..2],
                &time[2..4],
                &time[4..],
                now % 1000
            );
        }
        let path = self.directory.join(format!("exchange-{date}.log"));
        if let Err(error) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut file| file.write_all(text.as_bytes()))
        {
            eprintln!("exchange log: {error}");
        }
    }

    /// Record the state only when it differs from the last one written.
    pub(super) fn state(&mut self, state: String) {
        if state != self.state {
            self.write("STATE", [state.as_str()]);
            self.state = state;
        }
    }
}
