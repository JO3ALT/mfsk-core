//! Fill in contest names that arrived outside the contact.
//!
//! Reads the contact log and the exchange logs beside it, and looks for names
//! the nameless stations sent to anybody. Shows the findings; writes them only
//! with `--write`.
use ft8_embedded::sequence::name_in;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, Write};
use std::path::Path;

const SLOT_SECONDS: u64 = 15;
/// A name counts if its sender's full callsign was heard this close to it.
const NEAR_HZ: f32 = 10.0;
const NEAR_SLOTS: u64 = 40;
const USAGE: &str = "使い方: fill-names <qso.csv> [--write [コールサイン ...]]";

struct Heard {
    slot: u64,
    hz: f32,
    text: String,
}

/// A contact whose remarks start with `-18OWN -18?`.
struct Nameless {
    utc: u64,
    call: String,
    /// Where the `?` is in the log.
    at: usize,
}

/// `name -> slots and frequencies in which the station sent it`.
type Names = BTreeMap<String, BTreeMap<u64, f32>>;

fn parse_exchange(log: &str) -> Vec<Heard> {
    log.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            if fields.nth(1)? != "RX" {
                return None;
            }
            let slot = fields.nth(1)?.parse().ok()?;
            let hz = fields.nth(1)?.parse().ok()?;
            let text = fields.next()?.into();
            Some(Heard { slot, hz, text })
        })
        .collect()
}

fn nameless(csv: &str) -> Vec<Nameless> {
    let mut start = 0;
    let mut found = Vec::new();
    for line in csv.split_inclusive('\n') {
        found.extend(nameless_row(line, start));
        start += line.len();
    }
    found
}

fn nameless_row(line: &str, start: usize) -> Option<Nameless> {
    let mut fields = line.split(',');
    let utc = fields.next()?.parse().ok()?;
    let call = fields.next()?.trim_matches('"').to_string();
    let remarks = line.rfind(",\"")? + 2;
    let mut numbers = line[remarks..].trim_end().trim_end_matches('"').split(' ');
    let (sent, received) = (numbers.next()?, numbers.next()?);
    let report = |number: &str| {
        number.starts_with(['+', '-'])
            && number.len() > 3
            && number.as_bytes()[1..3].iter().all(u8::is_ascii_digit)
    };
    (report(sent) && report(received) && &received[3..] == "?").then(|| Nameless {
        utc,
        call,
        at: start + remarks + sent.len() + 1 + 3,
    })
}

fn sender(text: &str) -> Option<&str> {
    let mut words = text.split(' ');
    let is_call = |word: &&str| {
        word.split('/').any(|part| {
            part.len() >= 3
                && part.bytes().any(|b| b.is_ascii_digit())
                && part.ends_with(|c: char| c.is_ascii_uppercase())
        })
    };
    let call = if words.next()? == "CQ" {
        words.find(is_call)
    } else {
        words.next().filter(is_call)
    };
    call.map(|call| call.trim_matches(['<', '>']))
}

fn names_of(heard: &[Heard], call: &str) -> Names {
    let mut names = Names::new();
    for row in heard {
        // Only with the suffix or callsign in front: a whole day holds too many
        // names that merely share the frequency.
        let Some(name) = name_in(&row.text, call, "", false) else {
            continue;
        };
        let mut known = false;
        let mut another = false;
        for other in heard {
            let apart = other.slot.abs_diff(row.slot);
            if apart > NEAR_SLOTS || apart % 2 != 0 || (other.hz - row.hz).abs() > NEAR_HZ {
                continue;
            }
            match sender(&other.text) {
                Some(found) if found == call => known = true,
                // JA1GHI and JA4GHI would both send GHI/...
                Some(found) => another |= name_in(&row.text, found, "", false).is_some(),
                None => {}
            }
        }
        if known && !another {
            names
                .entry(name.into())
                .or_default()
                .insert(row.slot, row.hz);
        }
    }
    names
}

fn japan_time(utc: u64) -> String {
    let minutes = (utc / 60 + 9 * 60) % (24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn evidence(slots: &BTreeMap<u64, f32>) -> String {
    let times: Vec<_> = slots
        .iter()
        .map(|(slot, hz)| format!("{} {hz:.0} Hz", japan_time(slot * SLOT_SECONDS)))
        .collect();
    format!("{}回受信（{}）", slots.len(), times.join("、"))
}

/// Replace each `?`, last first so that the earlier positions stay valid.
fn fill(csv: &str, mut names: Vec<(usize, String)>) -> String {
    let mut csv = csv.to_string();
    names.sort();
    for (at, name) in names.into_iter().rev() {
        csv.replace_range(at..=at, &name);
    }
    csv
}

fn back_up(path: &Path) -> io::Result<String> {
    for number in 1.. {
        let copy = path.with_extension(format!("csv.names{number}"));
        match OpenOptions::new().write(true).create_new(true).open(&copy) {
            Ok(mut file) => {
                file.write_all(&fs::read(path)?)?;
                return Ok(copy.display().to_string());
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or(USAGE)?;
    let path = Path::new(&path);
    let write = match args.next().as_deref() {
        None => false,
        Some("--write") => true,
        Some(_) => return Err(USAGE.into()),
    };
    let only: BTreeSet<String> = args.collect();

    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty());
    let folder = folder.unwrap_or(Path::new("."));
    let mut heard = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("exchange-") && name.ends_with(".log") {
            heard.extend(parse_exchange(&String::from_utf8_lossy(&fs::read(
                entry.path(),
            )?)));
        }
    }
    let csv = fs::read_to_string(path)?;
    let contacts = nameless(&csv);
    if let Some(call) = only
        .iter()
        .find(|call| !contacts.iter().any(|contact| contact.call == **call))
    {
        return Err(format!("{call} は、名前のない交信の中にありません").into());
    }

    let mut chosen = Vec::new();
    let mut notes = String::new();
    println!("名前のない交信: {}件", contacts.len());
    for contact in &contacts {
        let names = names_of(&heard, &contact.call);
        let title = format!("{} {}", japan_time(contact.utc), contact.call);
        if names.is_empty() {
            println!("{title}: 見つかりません");
        }
        for (name, slots) in &names {
            println!("{title}: {name}  {}", evidence(slots));
        }
        if names.len() > 1 {
            println!("{title}: 名前が2種類以上あるので、書き込みません");
        } else if let Some((name, slots)) = names.first_key_value()
            && (only.is_empty() || only.contains(&contact.call))
        {
            chosen.push((contact.at, name.clone()));
            notes += &format!(
                "{}\t{}\t{name}\t{}\n",
                contact.utc,
                contact.call,
                evidence(slots)
            );
        }
    }
    if chosen.is_empty() {
        return Ok(());
    }
    if !write {
        println!("まだ書き込んでいません。書き込むには --write を付けてください。");
        return Ok(());
    }

    let count = chosen.len();
    let filled = fill(&csv, chosen);
    println!("控え: {}", back_up(path)?);
    // The server keeps the log open and appends to it, so write into the same file.
    let mut file: File = OpenOptions::new().read(true).write(true).open(path)?;
    if file.metadata()?.len() != csv.len() as u64 {
        return Err("交信が追記されたので中止しました。もう一度実行してください".into());
    }
    file.rewind()?;
    file.write_all(filled.as_bytes())?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join("names-filled.log"))?
        .write_all(notes.as_bytes())?;
    println!("{count}件を書き込みました。補った局は names-filled.log に残しました。");
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(rows: &[(u64, f32, &str)], call: &str) -> Vec<String> {
        let log: String = rows
            .iter()
            .map(|(slot, hz, text)| format!("02:00:00.000\tRX\tnew\t{slot}\t-10\t{hz}\t{text}\n"))
            .collect();
        names_of(&parse_exchange(&log), call).into_keys().collect()
    }

    #[test]
    fn only_the_station_itself_gives_its_name() {
        let heard = (100, 2148.0, "JA3VWX JA1DEF PM95");
        let name = (104, 2148.0, "DEF/SABURO 73");
        assert_eq!(names(&[heard, name], "JA1DEF"), ["SABURO"]);
        assert_eq!(names(&[name, (110, 2147.0, heard.2)], "JA1DEF"), ["SABURO"]);
        for rows in [
            vec![name],
            vec![heard, (104, 2148.0, "OP SABURO 73")],
            vec![heard, (104, 2200.0, "DEF/SABURO 73")],
            vec![heard, (105, 2148.0, "DEF/SABURO 73")],
            vec![heard, (300, 2148.0, "DEF/SABURO 73")],
            vec![heard, (104, 2148.0, "DEF UR NAME ?")],
            vec![heard, name, (106, 2150.0, "CQ NYP JA9DEF PM86")],
        ] {
            assert!(names(&rows, "JA1DEF").is_empty(), "{rows:?}");
        }
        let two = [heard, name, (108, 2148.0, "DEF/KEN 73")];
        assert_eq!(names(&two, "JA1DEF").len(), 2);
    }

    #[test]
    fn only_the_missing_names_change() {
        let log = "utc_unix_seconds,call,remarks\n\
            1,\"JA1ABC\",1,2,,,FT8,,1,\"ANT:垂直? RIG:X\"\n\
            2,\"JA1DEF\",-18,-18,7043666,40m,FT8,PM95,1,\"-18TARO -18? ANT:垂直 RIG:X\"\n\
            3,\"JA2ABC\",1,2,,40m,FT8,,1,\"+01TARO +02KEN ANT:垂直? RIG:X\"\n\
            4,\"JA2EFG/P\",1,2,,40m,FT8,,1,\"+01TARO +02?\"\n";
        let found = nameless(log);
        let calls: Vec<_> = found.iter().map(|contact| contact.call.as_str()).collect();
        assert_eq!(calls, ["JA1DEF", "JA2EFG/P"]);
        let names = vec![(found[0].at, "SABURO".into()), (found[1].at, "HANA".into())];
        let expected = log
            .replace("-18TARO -18? ", "-18TARO -18SABURO ")
            .replace("+01TARO +02?\"", "+01TARO +02HANA\"");
        assert_eq!(fill(log, names), expected);
    }
}
