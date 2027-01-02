//! QSO log: a CSV for the operator and an ADIF file beside it for LoTW.
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const HEADER: &str = "utc_unix_seconds,call,sent_report,received_report,frequency_hz,band,mode,\
                      grid,start_utc_unix_seconds,remarks";
/// Earlier layouts: remarks were the fifth column.
const HEADER_V1: &str = "utc_unix_seconds,call,sent_report,received_report,remarks";
const HEADER_V2: &str = "utc_unix_seconds,call,sent_report,received_report,remarks,frequency_hz,\
                         band,mode,grid,start_utc_unix_seconds";

pub struct Entry<'a> {
    pub call: &'a str,
    pub sent_report: i8,
    pub received_report: i8,
    pub remarks: &'a str,
    /// Transmitted RF frequency: dial plus audio offset.
    pub frequency_hz: Option<u64>,
    pub grid: Option<&'a str>,
    pub start: u64,
    pub end: u64,
    pub own_call: &'a str,
    pub own_grid: &'a str,
}

pub struct Logbook {
    csv: LogFile,
    adif: LogFile,
}

fn csv(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

pub fn band(hz: u64) -> Option<&'static str> {
    Some(match hz / 1000 {
        1800..=2000 => "160m",
        3500..=4000 => "80m",
        5060..=5450 => "60m",
        7000..=7300 => "40m",
        10_100..=10_150 => "30m",
        14_000..=14_350 => "20m",
        18_068..=18_168 => "17m",
        21_000..=21_450 => "15m",
        24_890..=24_990 => "12m",
        28_000..=29_700 => "10m",
        50_000..=54_000 => "6m",
        144_000..=148_000 => "2m",
        420_000..=450_000 => "70cm",
        _ => return None,
    })
}

/// The four-character locator sent by `call`, if this message carries one.
pub fn grid_from<'a>(text: &'a str, call: &str) -> Option<&'a str> {
    let mut words = text.split_ascii_whitespace().rev();
    let grid = words.next()?;
    let bytes = grid.as_bytes();
    (words.next().map(|word| word.trim_matches(['<', '>'])) == Some(call)
        && bytes.len() == 4
        && grid != "RR73"
        && bytes[..2].iter().all(|c| (b'A'..=b'R').contains(c))
        && bytes[2..].iter().all(u8::is_ascii_digit))
    .then_some(grid)
}

/// UTC date and time as ADIF wants them: YYYYMMDD and HHMMSS.
pub(super) fn date_time(unix: u64) -> (String, String) {
    // Civil date from days, counting years from March so leap days come last.
    let days = unix / 86_400 + 719_468;
    let era = days / 146_097;
    let doe = days % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let shifted = (5 * doy + 2) / 153;
    let day = doy - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = yoe + era * 400 + u64::from(month <= 2);
    let second = unix % 86_400;
    (
        format!("{year:04}{month:02}{day:02}"),
        format!(
            "{:02}{:02}{:02}",
            second / 3600,
            second / 60 % 60,
            second % 60
        ),
    )
}

/// Remarks stay in the CSV: they may hold Japanese, and ADIF files are ASCII.
fn adif_record(entry: &Entry<'_>) -> String {
    let (date_on, time_on) = date_time(entry.start);
    let (date_off, time_off) = date_time(entry.end);
    let frequency = entry.frequency_hz.map_or_else(String::new, |hz| {
        format!("{}.{:06}", hz / 1_000_000, hz % 1_000_000)
    });
    let mut record = String::new();
    for (name, value) in [
        ("CALL", entry.call),
        ("QSO_DATE", &date_on),
        ("TIME_ON", &time_on),
        ("QSO_DATE_OFF", &date_off),
        ("TIME_OFF", &time_off),
        ("BAND", entry.frequency_hz.and_then(band).unwrap_or("")),
        ("FREQ", &frequency),
        ("MODE", "FT8"),
        ("RST_SENT", &format!("{:+03}", entry.sent_report)),
        ("RST_RCVD", &format!("{:+03}", entry.received_report)),
        ("GRIDSQUARE", entry.grid.unwrap_or("")),
        ("STATION_CALLSIGN", entry.own_call),
        ("MY_GRIDSQUARE", entry.own_grid),
    ] {
        if !value.is_empty() {
            record.push_str(&format!("<{name}:{}>{value} ", value.len()));
        }
    }
    record.push_str("<EOR>\n");
    record
}

fn csv_record(entry: &Entry<'_>) -> String {
    format!(
        "{},{},{},{},{},{},FT8,{},{},{}\n",
        entry.end,
        csv(entry.call),
        entry.sent_report,
        entry.received_report,
        entry
            .frequency_hz
            .map_or_else(String::new, |hz| hz.to_string()),
        entry.frequency_hz.and_then(band).unwrap_or(""),
        entry.grid.unwrap_or(""),
        entry.start,
        csv(entry.remarks),
    )
}

/// Split a CSV line at commas outside quotes, leaving the fields as written.
fn fields(line: &str) -> Vec<&str> {
    let mut quoted = false;
    line.split(|c| {
        quoted ^= c == '"';
        c == ',' && !quoted
    })
    .collect()
}

/// Convert a log from an earlier version to the current columns, keeping a copy.
fn upgrade(path: &Path) -> io::Result<()> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut lines = text.lines();
    if !matches!(lines.next(), Some(HEADER_V1 | HEADER_V2)) {
        return Ok(());
    }
    let mut updated = format!("{HEADER}\n");
    for line in lines.filter(|line| !line.trim().is_empty()) {
        let mut row = fields(line);
        if row.len() < 5 {
            return Err(io::Error::other(format!("unreadable log line: {line}")));
        }
        let remarks = row.remove(4);
        row.resize(9, "");
        row.push(remarks);
        updated.push_str(&row.join(","));
        updated.push('\n');
    }
    let backup = (0..)
        .map(|n| match n {
            0 => path.with_extension("csv.bak"),
            n => path.with_extension(format!("csv.bak{n}")),
        })
        .find(|backup| !backup.exists())
        .expect("free backup name");
    fs::copy(path, backup)?;
    let temp = path.with_extension("csv.tmp");
    fs::write(&temp, updated)?;
    fs::rename(temp, path)
}

/// Open for appending. On Windows nobody else may have the file open, not even for
/// reading: what an editor holds would overwrite the new entry later. The console
/// and file synchronization look at it for a moment only, so try a few times.
fn open_alone(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const SHARING_VIOLATION: i32 = 32;
        options.share_mode(0);
        for _ in 0..5 {
            match options.open(path) {
                Err(error) if error.raw_os_error() == Some(SHARING_VIOLATION) => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                result => return result,
            }
        }
    }
    options.open(path)
}

/// A log that is open only while an entry is written, so that other programs can
/// use it and nothing is left half done if this one ends.
struct LogFile {
    path: PathBuf,
    header: String,
    pending: VecDeque<String>,
}

impl LogFile {
    fn new(path: PathBuf, header: String) -> io::Result<Self> {
        let mut log = Self {
            path,
            header,
            pending: VecDeque::new(),
        };
        // Report an unusable path now, not after the first contact.
        log.write("")?;
        Ok(log)
    }

    /// Append, store on the disk and close. A failed write leaves no trace.
    fn write(&mut self, text: &str) -> io::Result<()> {
        let mut file = open_alone(&self.path)?;
        let length = file.metadata()?.len();
        let header = if length == 0 { &*self.header } else { "" };
        if header.is_empty() && text.is_empty() {
            return Ok(());
        }
        let result = file
            .write_all(format!("{header}{text}").as_bytes())
            .and_then(|()| file.sync_data());
        if result.is_err() {
            file.set_len(length)?;
        }
        result
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let text: String = self.pending.iter().map(String::as_str).collect();
        self.write(&text)?;
        self.pending.clear();
        Ok(())
    }
}

impl Logbook {
    pub fn open(path: &Path) -> io::Result<Self> {
        upgrade(path)?;
        Ok(Self {
            csv: LogFile::new(path.into(), format!("{HEADER}\n"))?,
            adif: LogFile::new(
                path.with_extension("adi"),
                "FT8 log\n<ADIF_VER:5>3.1.4 <PROGRAMID:12>ft8-embedded <EOH>\n".into(),
            )?,
        })
    }

    pub fn add(&mut self, entry: &Entry<'_>) {
        self.csv.pending.push_back(csv_record(entry));
        self.adif.pending.push_back(adif_record(entry));
    }

    /// Write queued entries. A failed write stays queued for the next call.
    pub fn flush(&mut self) -> io::Result<()> {
        let csv = self.csv.flush();
        self.adif.flush().and(csv)
    }
}

impl Drop for Logbook {
    /// The program ends while another one still blocks the log: keep the entries
    /// in a file of their own beside it.
    fn drop(&mut self) {
        for log in [&mut self.csv, &mut self.adif] {
            if log.flush().is_err() {
                let name = log.path.file_name().unwrap_or_default().to_string_lossy();
                log.path
                    .set_file_name(format!("unsaved-{}-{name}", std::process::id()));
                if let Err(error) = log.flush() {
                    eprintln!("contacts lost: {error}: {:?}", log.pending);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_cover_leap_days_and_year_ends() {
        for (unix, date, time) in [
            (0, "19700101", "000000"),
            (951_782_400, "20000229", "000000"),
            (1_798_705_318, "20261231", "082158"),
            (1_798_761_599, "20261231", "235959"),
            (1_798_761_600, "20270101", "000000"),
        ] {
            assert_eq!(date_time(unix), (date.into(), time.into()));
        }
    }

    #[test]
    fn grids_come_only_from_the_peer_and_never_from_rr73() {
        assert_eq!(grid_from("CQ DX BD4ABC OM92", "BD4ABC"), Some("OM92"));
        assert_eq!(grid_from("JA1ABC BD4ABC OM92", "BD4ABC"), Some("OM92"));
        for text in ["JA1ABC BD4ABC RR73", "BD4ABC JA1ABC PM95", "CQ BD4ABC"] {
            assert_eq!(grid_from(text, "BD4ABC"), None);
        }
    }

    #[test]
    fn old_log_is_upgraded_once_and_new_entries_match() {
        let dir = std::env::temp_dir().join(format!("ft8-logbook-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("qso.csv");
        let old = format!("{HEADER_V1}\n1,\"BD4ABC\",1,2,\"a,b\"\n");
        fs::write(&path, &old).unwrap();
        for _ in 0..2 {
            let mut log = Logbook::open(&path).unwrap();
            log.add(&Entry {
                call: "JA3XYZ",
                sent_report: -5,
                received_report: 2,
                remarks: "-05 TARO +02 JIRO ANT:逆V, 10m",
                frequency_hz: Some(14_076_375),
                grid: Some("PM74"),
                start: 1_798_761_570,
                end: 1_798_761_615,
                own_call: "JA1ABC",
                own_grid: "PM95AB",
            });
            log.flush().unwrap();
        }
        let csv = fs::read_to_string(&path).unwrap();
        let rows: Vec<_> = csv.lines().collect();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], HEADER);
        assert_eq!(rows[1], "1,\"BD4ABC\",1,2,,,,,,\"a,b\"");
        assert!(rows.iter().all(|row| fields(row).len() == 10));
        assert!(rows[2].ends_with(",PM74,1798761570,\"-05 TARO +02 JIRO ANT:逆V, 10m\""));
        assert_eq!(rows[2], rows[3]);
        assert_eq!(fs::read_to_string(dir.join("qso.csv.bak")).unwrap(), old);
        let adif = fs::read_to_string(dir.join("qso.adi")).unwrap();
        assert!(adif.is_ascii());
        assert_eq!(adif.matches("<EOH>").count(), 1);
        assert_eq!(adif.matches("<EOR>").count(), 2);
        assert!(adif.contains(
            "<CALL:6>JA3XYZ <QSO_DATE:8>20261231 <TIME_ON:6>235930 <QSO_DATE_OFF:8>20270101 \
             <TIME_OFF:6>000015 <BAND:3>20m <FREQ:9>14.076375 <MODE:3>FT8 <RST_SENT:3>-05 \
             <RST_RCVD:3>+02 <GRIDSQUARE:4>PM74 <STATION_CALLSIGN:6>JA1ABC \
             <MY_GRIDSQUARE:6>PM95AB <EOR>"
        ));

        let second = format!("{HEADER_V2}\n5,\"A\",1,2,\"note\",14076234,20m,FT8,OM21,3\n");
        fs::write(&path, &second).unwrap();
        drop(Logbook::open(&path).unwrap());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("{HEADER}\n5,\"A\",1,2,14076234,20m,FT8,OM21,3,\"note\"\n")
        );
        assert_eq!(fs::read_to_string(dir.join("qso.csv.bak")).unwrap(), old);
        assert_eq!(
            fs::read_to_string(dir.join("qso.csv.bak1")).unwrap(),
            second
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_blocked_log_catches_up_or_is_saved_beside() {
        let dir = std::env::temp_dir().join(format!("ft8-blocked-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("qso.csv");
        let entry = Entry {
            call: "JA3XYZ",
            sent_report: -5,
            received_report: 2,
            remarks: "",
            frequency_hz: None,
            grid: None,
            start: 1,
            end: 2,
            own_call: "JA1ABC",
            own_grid: "PM95",
        };
        let count = |path: &Path| fs::read_to_string(path).unwrap().matches("JA3XYZ").count();
        let mut log = Logbook::open(&path).unwrap();
        // A folder in its place blocks the log on every system.
        for saved in [1, 3] {
            log.add(&entry);
            log.flush().unwrap();
            assert_eq!(count(&path), saved);
            let aside = dir.join("aside.csv");
            fs::rename(&path, &aside).unwrap();
            fs::create_dir(&path).unwrap();
            log.add(&entry);
            log.flush().unwrap_err();
            log.flush().unwrap_err();
            if saved == 1 {
                fs::remove_dir(&path).unwrap();
                fs::rename(&aside, &path).unwrap();
            }
        }
        drop(log);
        let unsaved = dir.join(format!("unsaved-{}-qso.csv", std::process::id()));
        assert_eq!(count(&unsaved), 1);
        assert_eq!(count(&dir.join("qso.adi")), 4);
        fs::remove_dir_all(dir).unwrap();
    }
}
