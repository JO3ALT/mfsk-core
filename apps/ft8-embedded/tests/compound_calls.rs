//! Contacts with compound calls, through real encoding and decoding.
use ft8_embedded::sequence::{AutoSeq, Exchange, QsoOptions, Sequencer, Settings};
use ft8_embedded::{DecodedMessage, Ft8Decoder, HeardCalls, SLOT_SAMPLES, encode};

const OWN: &str = "JO3ALT";

fn sequencer(exchange: Exchange<'static>, reply_grid: bool) -> Sequencer<'static> {
    let settings = Settings {
        call: OWN,
        grid: "PM74",
        auto_seq: AutoSeq::StrongestCaller,
        exchange,
        answer_cq: false,
        single_shot: true,
        max_repeats: 3,
        tx_frequency_hz: 1500.0,
    };
    let options = QsoOptions {
        reply_grid,
        final_repeats: Some(1),
        ..Default::default()
    };
    Sequencer::with_options(settings, options).unwrap()
}

/// One station's receiver, keeping the calls it heard from slot to slot.
struct Ear(HeardCalls, &'static str);

impl Ear {
    fn new(call: &'static str) -> Self {
        Self(HeardCalls::default(), call)
    }

    fn hear(&mut self, text: &str) -> String {
        let mut pcm = vec![0; SLOT_SAMPLES];
        encode(text, 1500.0, &mut pcm).unwrap_or_else(|e| panic!("{text}: {e:?}"));
        self.0.insert(self.1);
        let mut decoder = Ft8Decoder::with_calls(self.0.clone());
        let slot = decoder.decode(&pcm).unwrap();
        self.0 = decoder.calls().clone();
        assert_eq!(slot.messages.len(), 1, "{text}");
        slot.messages[0].text.clone()
    }
}

fn row(text: String) -> DecodedMessage {
    DecodedMessage {
        text,
        snr_db: -12.0,
        freq_hz: 1500.0,
    }
}

/// `script` alternates what the peer sends and what it must then hear from us.
fn play(qso: &mut Sequencer<'_>, peer: &'static str, script: &[(&str, &str)]) {
    let (mut ours, mut theirs) = (Ear::new(OWN), Ear::new(peer));
    for (sent, answer) in script {
        let heard = row(ours.hear(sent));
        if heard.text.starts_with("CQ") {
            assert!(qso.select_manually(&heard), "{}", heard.text);
        } else {
            qso.receive(&ft8_embedded::SlotResult {
                messages: vec![heard],
            });
        }
        let plan = qso.next_tx().expect(sent).text.clone();
        assert_eq!(theirs.hear(&plan), *answer);
        qso.transmitted();
    }
}

#[test]
fn portable_station_answers_our_party_cq() {
    let mut qso = sequencer(Exchange::NewYearParty { name: "TAROYAMA" }, false);
    qso.start_cq();
    qso.transmitted();
    play(
        &mut qso,
        "JA1ABC/1",
        &[
            ("<JO3ALT> JA1ABC/1", "<JA1ABC/1> JO3ALT -12"),
            ("JO3ALT <JA1ABC/1> R-08", "<JA1ABC/1> JO3ALT RRR"),
            ("ABC/JIRO 73", "OP TAROYAMA73"),
        ],
    );
    let contact = qso.take_contact().unwrap();
    assert_eq!(contact.call, "JA1ABC/1");
    assert_eq!((contact.sent_report, contact.received_report), (-12, -8));
    assert_eq!(contact.name.as_deref(), Some("JIRO"));
}

#[test]
fn we_answer_the_cq_of_a_portable_station() {
    for (peer, cq) in [
        ("JA1ABC/1", "CQ JA1ABC/1"),
        ("KH0/KC0W", "CQ KH0/KC0W"),
        ("8J1HAMFE", "CQ 8J1HAMFE"),
    ] {
        let mut qso = sequencer(Exchange::Standard, false);
        let hashed = |rest: &str| format!("<{peer}> {OWN} {rest}");
        play(
            &mut qso,
            peer,
            &[
                (cq, &hashed("-12")),
                (&format!("{OWN} <{peer}> R-08"), &hashed("RR73")),
            ],
        );
        assert_eq!(qso.take_contact().unwrap().call, peer);
    }
}

#[test]
fn portable_station_acknowledges_with_our_call_hashed() {
    let mut qso = sequencer(Exchange::Standard, true);
    play(
        &mut qso,
        "JA1ABC/1",
        &[
            ("CQ JA1ABC/1", "<JA1ABC/1> JO3ALT PM74"),
            ("JO3ALT <JA1ABC/1> -08", "<JA1ABC/1> JO3ALT R-12"),
            ("<JO3ALT> JA1ABC/1 RR73", "<JA1ABC/1> JO3ALT 73"),
        ],
    );
    assert_eq!(qso.take_contact().unwrap().call, "JA1ABC/1");
}

#[test]
fn a_call_that_was_never_heard_in_full_is_not_answered() {
    let mut ears = Ear::new(OWN);
    let unknown = row(ears.hear("JO3ALT <JA1ABC/1> R-08"));
    assert_eq!(unknown.text, "JO3ALT <...> R-08");
    let mut qso = sequencer(Exchange::Standard, false);
    assert!(!qso.select_manually(&unknown));
    qso.start_cq();
    let stranger = row(ears.hear("<JA5ZZZ> JA1ABC/1"));
    assert_eq!(stranger.text, "<...> JA1ABC/1");
    qso.receive(&ft8_embedded::SlotResult {
        messages: vec![unknown, stranger],
    });
    assert_eq!(qso.progress().peer_call, None);
}
