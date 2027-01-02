//! A name the sequencer missed, looked up in the messages already received.
use ft8_embedded::DecodedMessage;
use ft8_embedded::sequence::name_in;

/// The callsign that sent a message, if it contains one.
fn sender(text: &str) -> Option<&str> {
    let mut words = text.split(' ');
    let first = words.next()?;
    // Not names run together with 73, as in OP KEN73.
    let is_call = |word: &str| {
        word.trim_matches(['<', '>']).split('/').any(|part| {
            part.len() >= 3
                && part.bytes().any(|b| b.is_ascii_digit())
                && part.ends_with(|c: char| c.is_ascii_uppercase())
        })
    };
    let call = if first == "CQ" {
        words.find(|word| is_call(word))?
    } else {
        words.next()?
    };
    let call = call.trim_matches(['<', '>']);
    is_call(call).then_some(call)
}

/// The name `peer` sent on its own frequency, perhaps to somebody else.
/// `rows` holds `(UTC slot, message)` of this band, oldest first.
///
/// A message that starts with the peer's suffix counts if the peer was ever
/// heard within 10 Hz. Any other name must follow the peer's own message on the
/// same frequency by one or two of its slots, with no other station between.
pub(super) fn from_history<'r>(
    rows: &[(u64, &'r DecodedMessage)],
    peer: &str,
    own: &str,
) -> Option<&'r str> {
    let heard: Vec<_> = rows
        .iter()
        .filter(|(_, row)| sender(&row.text) == Some(peer))
        .collect();
    rows.iter().rev().find_map(|&(slot, row)| {
        if sender(&row.text).is_some_and(|call| call != peer) {
            return None;
        }
        let tagged = name_in(&row.text, peer, own, false).filter(|_| {
            heard
                .iter()
                .any(|(_, known)| (known.freq_hz - row.freq_hz).abs() <= 10.0)
        });
        tagged.or_else(|| {
            let near = |other: &DecodedMessage| (other.freq_hz - row.freq_hz).abs() <= 5.0;
            let (last, _) = heard.iter().rev().find(|(at, known)| {
                near(known) && *at < slot && slot - at <= 4 && (slot - at) % 2 == 0
            })?;
            let others = rows.iter().any(|(at, other)| {
                (*last..=slot).contains(at)
                    && (slot - at) % 2 == 0
                    && near(other)
                    && !std::ptr::eq(*other, row)
                    && sender(&other.text) != Some(peer)
            });
            if others {
                return None;
            }
            name_in(&row.text, peer, own, true)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(rows: &[(u64, f32, &str)]) -> Option<String> {
        let rows: Vec<_> = rows
            .iter()
            .map(|&(slot, freq_hz, text)| {
                let text = text.into();
                let snr_db = -10.0;
                (
                    slot,
                    DecodedMessage {
                        text,
                        snr_db,
                        freq_hz,
                    },
                )
            })
            .collect();
        let rows: Vec<_> = rows.iter().map(|(slot, row)| (*slot, row)).collect();
        from_history(&rows, "JA4GHI", "JA1ABC").map(Into::into)
    }

    #[test]
    fn name_sent_to_another_station_is_found() {
        let heard = (10, 1501.0, "JA5PQR JA4GHI RRR");
        for text in ["GHI/KEN 73", "GHI OP KEN 73", "OP KEN73", "KEN 73"] {
            assert_eq!(find(&[heard, (12, 1500.0, text)]).as_deref(), Some("KEN"));
        }
        // The suffix is enough at any time, before or after.
        assert_eq!(
            find(&[(2, 1503.0, "GHI/KEN 73"), heard]).as_deref(),
            Some("KEN")
        );
    }

    #[test]
    fn names_of_other_stations_are_not_taken() {
        let heard = (10, 1501.0, "JA1ABC JA4GHI RRR");
        for rows in [
            // As received on the air: this is JA3MNO.
            vec![heard, (12, 1503.0, "MNO OP/SAT 73")],
            vec![heard, (12, 1503.0, "MNO/SAT 73")],
            // Another frequency, the other slots, too late, or not heard at all.
            vec![heard, (12, 1560.0, "GHI/KEN 73")],
            vec![heard, (12, 1510.0, "OP KEN 73")],
            vec![heard, (13, 1501.0, "OP KEN 73")],
            vec![heard, (16, 1501.0, "OP KEN 73")],
            vec![(12, 1501.0, "OP KEN 73")],
            // Somebody else shares the frequency.
            vec![
                heard,
                (12, 1503.0, "JA7STU JA3MNO R-09"),
                (14, 1501.0, "OP KEN 73"),
            ],
            vec![heard, (12, 1501.0, "GHI UR NAME ?")],
            vec![heard, (12, 1501.0, "JA1ABC JA4GHI 73")],
        ] {
            assert_eq!(find(&rows), None, "{rows:?}");
        }
    }
}
