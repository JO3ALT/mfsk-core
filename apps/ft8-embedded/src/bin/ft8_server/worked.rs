//! The stations worked today, from the contact log. A station that waited for
//! the end of another contact is answered only if it is not among them.
use std::collections::BTreeSet;
use std::path::Path;

const DAY: i64 = 86_400;

pub struct Worked {
    /// UTC seconds, callsign and band such as `40m`.
    contacts: Vec<(i64, String, String)>,
    /// Seconds by which local time is ahead of UTC.
    ahead: i64,
}

impl Worked {
    /// Read the last two days: the day before may still be today somewhere, and
    /// the log grows for years.
    pub fn load(log: &Path, now: i64) -> Self {
        let mut worked = Self {
            contacts: Vec::new(),
            ahead: local_time_ahead(),
        };
        // Without a readable log nobody counts as worked.
        for line in std::fs::read_to_string(log).unwrap_or_default().lines() {
            let mut fields = line.split(',');
            if let (Some(Ok(utc)), Some(call), Some(band)) = (
                fields.next().map(str::parse),
                fields.next(),
                // The reports and the frequency come in between.
                fields.nth(3),
            ) && utc > now - 2 * DAY
            {
                worked.add(utc, call.trim_matches('"'), band);
            }
        }
        worked
    }

    pub fn add(&mut self, utc: i64, call: &str, band: &str) {
        self.contacts.push((utc, call.into(), band.into()));
    }

    /// Worked on `band` since local midnight; on any band if it is not known.
    pub fn today(&self, now: i64, band: Option<&str>) -> BTreeSet<String> {
        let day = |utc: i64| (utc + self.ahead).div_euclid(DAY);
        self.contacts
            .iter()
            .filter(|(utc, _, worked)| {
                day(*utc) == day(now) && band.is_none_or(|band| band == worked)
            })
            .map(|(_, call, _)| call.clone())
            .collect()
    }
}

#[cfg(windows)]
fn local_time_ahead() -> i64 {
    #[repr(C)]
    struct Zone {
        bias: i32,
        standard_name: [u16; 32],
        standard_date: [u16; 8],
        standard_bias: i32,
        daylight_name: [u16; 32],
        daylight_date: [u16; 8],
        daylight_bias: i32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetTimeZoneInformation(zone: *mut Zone) -> u32;
    }
    const DAYLIGHT: u32 = 2;
    const INVALID: u32 = u32::MAX;
    let mut zone = std::mem::MaybeUninit::<Zone>::zeroed();
    // SAFETY: the structure is plain data, filled by the call; zeros are valid.
    let (kind, zone) = unsafe {
        let kind = GetTimeZoneInformation(zone.as_mut_ptr());
        (kind, zone.assume_init())
    };
    let extra = match kind {
        INVALID => return 0,
        DAYLIGHT => zone.daylight_bias,
        _ => zone.standard_bias,
    };
    -60 * i64::from(zone.bias + extra)
}

/// From `date +%z`, such as `+0900`.
#[cfg(not(windows))]
fn local_time_ahead() -> i64 {
    std::process::Command::new("date")
        .arg("+%z")
        .output()
        .ok()
        .and_then(|output| {
            let zone: i64 = std::str::from_utf8(&output.stdout)
                .ok()?
                .trim()
                .parse()
                .ok()?;
            Some((zone / 100 * 60 + zone % 100) * 60)
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_today_and_this_band_count() {
        let mut worked = Worked {
            contacts: Vec::new(),
            ahead: 9 * 3600,
        };
        // Midnight in Japan is 15:00 UTC.
        let midnight = 20_000 * DAY + 15 * 3600;
        worked.add(midnight - 1, "JA1ABC", "40m");
        worked.add(midnight, "JA2ABC", "40m");
        worked.add(midnight + 60, "JA3ABC", "20m");
        let names = |calls: BTreeSet<String>| calls.into_iter().collect::<Vec<_>>().join(" ");
        let now = midnight + 3600;
        assert_eq!(names(worked.today(now, Some("40m"))), "JA2ABC");
        assert_eq!(names(worked.today(now, None)), "JA2ABC JA3ABC");
        assert_eq!(names(worked.today(midnight - 1, Some("40m"))), "JA1ABC");
        assert_eq!(names(worked.today(now + DAY, None)), "");
    }

    #[test]
    fn the_log_is_read_by_columns() {
        let path = std::env::temp_dir().join(format!("ft8-worked-{}.csv", std::process::id()));
        let log = "utc_unix_seconds,call,sent_report,received_report,frequency_hz,band,mode,grid\n\
                   1000,\"JA1ABC/1\",-1,-5,7043486,40m,FT8,,990,\"-01TARO, -05KEN\"\n";
        std::fs::write(&path, log).unwrap();
        let worked = Worked::load(&path, 2000);
        std::fs::remove_file(path).unwrap();
        assert!(worked.today(1000, Some("40m")).contains("JA1ABC/1"));
        assert!(worked.today(1000, Some("20m")).is_empty());
        assert!(local_time_ahead().abs() <= 14 * 3600);
    }
}
