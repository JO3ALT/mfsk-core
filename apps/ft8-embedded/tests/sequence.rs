use ft8_embedded::sequence::{AutoSeq, Exchange, Sequencer, Settings};
use ft8_embedded::{DecodedMessage, SLOT_SAMPLES, SlotResult, encode};

fn settings(exchange: Exchange<'_>) -> Settings<'_> {
    Settings {
        call: "JA1ABC",
        grid: "PM95",
        exchange,
        auto_seq: AutoSeq::StrongestCaller,
        answer_cq: false,
        single_shot: true,
        max_repeats: 3,
        tx_frequency_hz: 1500.0,
    }
}

fn row(text: &str, snr_db: f32, freq_hz: f32) -> DecodedMessage {
    DecodedMessage {
        text: text.into(),
        snr_db,
        freq_hz,
    }
}

fn rx(qso: &mut Sequencer<'_>, text: &str) {
    qso.receive(&SlotResult {
        messages: vec![row(text, -12.0, 1470.0)],
    });
}

fn send(qso: &mut Sequencer<'_>, text: &str) {
    let plan = qso.next_tx().unwrap();
    assert_eq!(plan.text, text);
    encode(&plan.text, plan.frequency_hz, &mut vec![0; SLOT_SAMPLES]).unwrap();
    qso.transmitted();
}

#[test]
fn nyp_completes_only_after_both_names() {
    let mut qso = Sequencer::new(settings(Exchange::NewYearParty { name: "TARO" })).unwrap();
    qso.start_cq();
    send(&mut qso, "CQ NYP JA1ABC PM95");
    rx(&mut qso, "JA1ABC JA3XYZ PM74");
    send(&mut qso, "JA3XYZ JA1ABC -12");
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    send(&mut qso, "JA3XYZ JA1ABC RRR");
    rx(&mut qso, "OTH/HANA 73");
    assert!(qso.take_contact().is_none());
    rx(&mut qso, "XYZ/JIRO 73");
    assert!(qso.take_contact().is_none());
    send(&mut qso, "OP TARO 73");
    let contact = qso.take_contact().unwrap();
    assert_eq!(contact.name.as_deref(), Some("JIRO"));
    assert_eq!(contact.received_report, -8);
    assert!(qso.next_tx().is_none());
}

#[test]
fn standard_prefers_the_stronger_direct_caller() {
    let mut qso = Sequencer::new(settings(Exchange::Standard)).unwrap();
    qso.start_cq();
    qso.receive(&SlotResult {
        messages: vec![
            row("JA1ABC JA3XYZ PM74", -18.0, 1440.0),
            row("JA1ABC JA2XYZ PM84", -9.0, 1470.0),
        ],
    });
    send(&mut qso, "JA2XYZ JA1ABC -09");
    rx(&mut qso, "JA1ABC JA2XYZ R-08");
    send(&mut qso, "JA2XYZ JA1ABC RR73");
    assert_eq!(qso.take_contact().unwrap().call, "JA2XYZ");
    rx(&mut qso, "JA1ABC JA2XYZ 73");
    assert!(qso.next_tx().is_none());
}

fn at_rr73<'a>(mut s: Settings<'a>, single_shot: bool) -> Sequencer<'a> {
    use ft8_embedded::sequence::QsoOptions;
    s.single_shot = single_shot;
    let options = QsoOptions {
        final_repeats: Some(1),
        ..QsoOptions::default()
    };
    let mut qso = Sequencer::with_options(s, options).unwrap();
    qso.start_cq();
    rx(&mut qso, "JA1ABC JA3XYZ PM74");
    send(&mut qso, "JA3XYZ JA1ABC -12");
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    assert!(qso.take_contact().is_none());
    send(&mut qso, "JA3XYZ JA1ABC RR73");
    assert_eq!(qso.take_contact().unwrap().received_report, -8);
    qso
}

#[test]
fn rr73_is_resent_on_request_without_a_second_contact() {
    let mut qso = at_rr73(settings(Exchange::Standard), true);
    assert!(qso.next_tx().is_none());
    for _ in 0..3 {
        rx(&mut qso, "JA1ABC JA3XYZ R-08");
        send(&mut qso, "JA3XYZ JA1ABC RR73");
        assert!(qso.take_contact().is_none());
        assert!(qso.next_tx().is_none());
    }
    // max_repeats bounds the resends.
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    assert!(qso.next_tx().is_none());

    let mut qso = at_rr73(settings(Exchange::Standard), true);
    qso.stop();
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    assert!(qso.next_tx().is_none());
}

#[test]
fn rr73_resend_interrupts_and_then_resumes_continuous_cq() {
    let mut s = settings(Exchange::Standard);
    s.auto_seq = AutoSeq::StrongestCaller;
    let mut qso = at_rr73(s, false);
    send(&mut qso, "CQ JA1ABC PM95");
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    send(&mut qso, "JA3XYZ JA1ABC RR73");
    assert_eq!(qso.next_tx().unwrap().text, "CQ JA1ABC PM95");
}

#[test]
fn continuous_cq_survives_timeouts_and_one_contact_mode_stops() {
    let mut s = settings(Exchange::Standard);
    s.single_shot = false;
    let mut qso = Sequencer::new(s).unwrap();
    qso.start_cq();
    for _ in 0..300 {
        send(&mut qso, "CQ JA1ABC PM95");
    }
    rx(&mut qso, "JA1ABC JA3XYZ PM74");
    for _ in 0..3 {
        send(&mut qso, "JA3XYZ JA1ABC -12");
    }
    assert!(qso.take_contact().is_none());
    // Switching to one contact lets the current run finish, then stops.
    qso.set_single_shot(true);
    for _ in 0..3 {
        send(&mut qso, "CQ JA1ABC PM95");
    }
    assert!(qso.idle() && qso.next_tx().is_none());
}

#[test]
fn nyp_waits_for_the_peer_name_after_the_last_own_name() {
    use ft8_embedded::sequence::QsoOptions;
    for heard in [true, false] {
        let options = QsoOptions {
            final_repeats: Some(1),
            ..QsoOptions::default()
        };
        let exchange = Exchange::NewYearParty { name: "TARO" };
        let mut qso = Sequencer::with_options(settings(exchange), options).unwrap();
        assert!(qso.select(&row("CQ NP JA3XYZ PM74", -12.0, 1470.0)));
        send(&mut qso, "JA3XYZ JA1ABC -12");
        rx(&mut qso, "JA1ABC JA3XYZ R-08");
        send(&mut qso, "JA3XYZ JA1ABC RRR");
        send(&mut qso, "OP TARO 73");
        assert!(qso.next_tx().is_none() && !qso.idle());
        if heard {
            rx(&mut qso, "OP JIRO 73");
            assert_eq!(qso.take_contact().unwrap().name.as_deref(), Some("JIRO"));
        } else {
            rx(&mut qso, "CQ JA9ZZZ PM86");
            for _ in 0..2 {
                assert!(qso.take_contact().is_none());
                send(&mut qso, "XYZ UR NAME?");
                rx(&mut qso, "CQ JA9ZZZ PM86");
            }
            // The reports were confirmed, so the contact is kept without a name.
            let contact = qso.take_contact().unwrap();
            assert_eq!((contact.received_report, contact.name), (-8, None));
        }
        assert!(qso.idle());
    }
}

#[test]
fn answer_after_the_last_repeat_resumes_the_contact() {
    // On the air, BG2ABC answered right after our third and last call.
    for single_shot in [true, false] {
        let mut options = settings(Exchange::Standard);
        options.single_shot = single_shot;
        let mut qso = Sequencer::new(options).unwrap();
        assert!(qso.select(&row("CQ BG2ABC PN26", 2.0, 2188.0)));
        for _ in 0..3 {
            send(&mut qso, "BG2ABC JA1ABC +02");
        }
        assert_eq!(qso.next_tx().is_none(), single_shot);
        assert_eq!(qso.late_answer_from(), Some("BG2ABC"));
        rx(&mut qso, "CQ JA9ZZZ PM86");
        rx(&mut qso, "JA1ABC JA9ZZZ R-01");
        rx(&mut qso, "JA1ABC BG2ABC 73");
        assert_eq!(qso.progress().peer_call, None);
        rx(&mut qso, "JA1ABC BG2ABC R-15");
        send(&mut qso, "BG2ABC JA1ABC RR73");
        let contact = qso.take_contact().unwrap();
        assert_eq!((contact.sent_report, contact.received_report), (2, -15));
        assert_eq!(qso.late_answer_from(), None);
    }
}

#[test]
fn caller_after_the_last_cq_is_answered_until_stopped_or_expired() {
    let after_cqs = || {
        let mut qso = Sequencer::new(settings(Exchange::Standard)).unwrap();
        qso.start_cq();
        for _ in 0..3 {
            send(&mut qso, "CQ JA1ABC PM95");
        }
        assert!(qso.next_tx().is_none());
        qso
    };
    let mut qso = after_cqs();
    rx(&mut qso, "CQ JA9ZZZ PM86");
    assert!(qso.next_tx().is_none());
    rx(&mut qso, "JA1ABC JA3XYZ PM74");
    send(&mut qso, "JA3XYZ JA1ABC -12");

    let mut stopped = after_cqs();
    stopped.stop();
    rx(&mut stopped, "JA1ABC JA3XYZ PM74");
    assert!(stopped.next_tx().is_none());

    let mut expired = after_cqs();
    for _ in 0..40 {
        rx(&mut expired, "CQ JA9ZZZ PM86");
    }
    rx(&mut expired, "JA1ABC JA3XYZ PM74");
    assert!(expired.next_tx().is_none());
}

#[test]
fn clicking_the_end_of_another_contact_calls_its_sender() {
    for exchange in [Exchange::Standard, Exchange::NewYearParty { name: "TARO" }] {
        let mut qso = Sequencer::new(settings(exchange)).unwrap();
        for text in ["JA3XYZ BG2ABC RR73", "<JA3XYZ/1> BG2ABC 73"] {
            // Only the operator starts a call this way.
            rx(&mut qso, text);
            assert!(qso.next_tx().is_none());
            assert!(qso.select_manually(&row(text, 5.0, 2188.0)));
            assert_eq!(qso.next_tx().unwrap().text, "BG2ABC JA1ABC +05");
            qso.stop();
        }
        for text in [
            "JA3XYZ BG2ABC -10",
            "OP JIRO 73",
            "XYZ/JIRO 73",
            "JA3XYZ <...> RR73",
        ] {
            assert!(!qso.select_manually(&row(text, 5.0, 2188.0)), "{text}");
        }
    }
}

#[test]
fn clicked_row_continues_the_contact_as_if_just_received() {
    let pick = |qso: &mut Sequencer<'_>, text: &str| qso.select_manually(&row(text, 5.0, 2188.0));

    // Nothing known about the caller: its report is acknowledged at once.
    let mut qso = Sequencer::new(settings(Exchange::Standard)).unwrap();
    assert!(!pick(&mut qso, "JA1ABC BG2ABC RR73"));
    assert!(pick(&mut qso, "JA1ABC BG2ABC R-15"));
    send(&mut qso, "BG2ABC JA1ABC RR73");
    let contact = qso.take_contact().unwrap();
    assert_eq!((contact.sent_report, contact.received_report), (5, -15));
    // Clicking the repeat sends RR73 again without a second log entry.
    assert!(pick(&mut qso, "JA1ABC BG2ABC R-15"));
    send(&mut qso, "BG2ABC JA1ABC RR73");
    assert!(qso.take_contact().is_none());

    // After a timeout the report we had sent is kept.
    let mut qso = Sequencer::new(settings(Exchange::Standard)).unwrap();
    assert!(qso.select(&row("CQ BG2ABC PN26", 2.0, 2188.0)));
    for _ in 0..3 {
        send(&mut qso, "BG2ABC JA1ABC +02");
    }
    assert!(pick(&mut qso, "JA1ABC BG2ABC -15"));
    send(&mut qso, "BG2ABC JA1ABC R+02");
    assert!(pick(&mut qso, "JA1ABC BG2ABC RR73"));
    send(&mut qso, "BG2ABC JA1ABC 73");
    let contact = qso.take_contact().unwrap();
    assert_eq!((contact.sent_report, contact.received_report), (2, -15));

    // The other messages behave as before.
    assert!(pick(&mut qso, "JA1ABC JA3XYZ PM74"));
    assert_eq!(qso.next_tx().unwrap().text, "JA3XYZ JA1ABC +05");
    assert!(pick(&mut qso, "CQ JA7DOG QM09"));
    assert_eq!(qso.next_tx().unwrap().text, "JA7DOG JA1ABC +05");
    assert!(!pick(&mut qso, "JA7DOG JA3XYZ R-10"));
}

#[test]
fn rrr_logs_once_even_when_no_73_arrives() {
    use ft8_embedded::sequence::QsoOptions;
    let options = QsoOptions {
        send_rrr: true,
        final_repeats: Some(2),
        ..QsoOptions::default()
    };
    let mut qso = Sequencer::with_options(settings(Exchange::Standard), options).unwrap();
    qso.start_cq();
    rx(&mut qso, "JA1ABC JA3XYZ PM74");
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    send(&mut qso, "JA3XYZ JA1ABC RRR");
    assert!(qso.take_contact().is_some());
    send(&mut qso, "JA3XYZ JA1ABC RRR");
    assert!(qso.take_contact().is_none());
    assert!(qso.next_tx().is_none());
}

#[test]
fn nyp_cq_search_and_retry_limit() {
    let mut s = settings(Exchange::NewYearParty { name: "TARO" });
    s.set_jtdx_preset(7).unwrap();
    s.max_repeats = 2;
    let mut qso = Sequencer::new(s).unwrap();
    qso.start_cq();
    rx(&mut qso, "CQ JA3XYZ PM74");
    assert_eq!(qso.next_tx().unwrap().text, "CQ NYP JA1ABC PM95");
    rx(&mut qso, "CQ NYP JA3XYZ PM74");
    send(&mut qso, "JA3XYZ JA1ABC -12");
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    send(&mut qso, "JA3XYZ JA1ABC RRR");
    rx(&mut qso, "JA1ABC JA3XYZ 73");
    send(&mut qso, "OP TARO 73");
    qso.receive(&SlotResult {
        messages: vec![row("OP JIRO 73", -3.0, 1900.0)],
    });
    assert!(qso.take_contact().is_none());
    send(&mut qso, "OP TARO 73");
    assert!(qso.next_tx().is_none());
    assert!(qso.take_contact().is_none());
}

#[test]
fn timed_presets_rank_calls_without_committing_before_tx() {
    let cq = row("CQ JA3XYZ PM74", 8.0, 1440.0);
    let weak = row("JA1ABC JA2XYZ PM84", -14.0, 1470.0);
    let strong = row("JA1ABC JA4XYZ PM64", -4.0, 1480.0);
    for mode in [2, 6] {
        let mut s = settings(Exchange::Standard);
        s.set_jtdx_preset(mode).unwrap();
        s.grid = "PM95AB";
        let mut qso = Sequencer::new(s).unwrap();
        qso.start_cq();
        let slot = SlotResult {
            messages: vec![cq.clone(), weak.clone(), strong.clone()],
        };
        qso.receive(&slot);
        assert_eq!(qso.next_tx().unwrap().text, "CQ JA1ABC PM95");
        assert_eq!(qso.best_caller(&slot.messages).unwrap().text, strong.text);
        assert_eq!(
            qso.best_caller(core::slice::from_ref(&cq)).is_some(),
            mode == 6
        );
    }
}

#[test]
fn nyp_eight_character_names_use_all_thirteen_characters() {
    let mut qso = Sequencer::new(settings(Exchange::NewYearParty { name: "TAROYAMA" })).unwrap();
    qso.start_cq();
    rx(&mut qso, "JA1ABC JA3XYZ -08");
    send(&mut qso, "JA3XYZ JA1ABC R-12");
    rx(&mut qso, "JA1ABC JA3XYZ RRR");
    rx(&mut qso, "OP JIROYAMA73");
    send(&mut qso, "OP TAROYAMA73");
    assert_eq!(
        qso.take_contact().unwrap().name.as_deref(),
        Some("JIROYAMA")
    );
}

#[test]
fn configured_cq_can_omit_grid_and_use_rrr() {
    use ft8_embedded::sequence::QsoOptions;
    let mut qso = Sequencer::with_options(
        settings(Exchange::Standard),
        QsoOptions {
            cq_grid: false,
            cq_scope: "DX",
            send_rrr: true,
            ..QsoOptions::default()
        },
    )
    .unwrap();
    qso.start_cq();
    send(&mut qso, "CQ DX JA1ABC");
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    // A new caller first sends their unacknowledged report.
    assert_eq!(qso.next_tx().unwrap().text, "CQ DX JA1ABC");
    rx(&mut qso, "JA1ABC JA3XYZ -08");
    send(&mut qso, "JA3XYZ JA1ABC R-12");
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    send(&mut qso, "JA3XYZ JA1ABC RRR");
}

#[test]
fn directed_cq_and_reply_grid_obey_worked_filter() {
    use ft8_embedded::sequence::QsoOptions;
    let mut s = settings(Exchange::Standard);
    s.set_jtdx_preset(7).unwrap();
    let mut qso = Sequencer::with_options(
        s,
        QsoOptions {
            cq_scope: "JA",
            reply_grid: true,
            strict_cq_scope: true,
            answer_worked: false,
            ..QsoOptions::default()
        },
    )
    .unwrap();
    qso.remember_worked("JA3XYZ");
    qso.start_cq();
    rx(&mut qso, "CQ DX JA2ABC PM74");
    rx(&mut qso, "CQ JA JA3XYZ PM74");
    assert_eq!(qso.next_tx().unwrap().text, "CQ JA JA1ABC PM95");
    rx(&mut qso, "CQ JA JA4ABC PM74");
    send(&mut qso, "JA4ABC JA1ABC PM95");
    rx(&mut qso, "JA1ABC JA4ABC -10");
    send(&mut qso, "JA4ABC JA1ABC R-12");
}

fn nyp_at_rrr(single_shot: bool) -> Sequencer<'static> {
    let mut s = settings(Exchange::NewYearParty { name: "TARO" });
    s.single_shot = single_shot;
    let options = ft8_embedded::sequence::QsoOptions {
        final_repeats: Some(1),
        ..Default::default()
    };
    let mut qso = Sequencer::with_options(s, options).unwrap();
    qso.start_cq();
    rx(&mut qso, "JA1ABC JA3XYZ PM74");
    send(&mut qso, "JA3XYZ JA1ABC -12");
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    send(&mut qso, "JA3XYZ JA1ABC RRR");
    qso
}

#[test]
fn nyp_reads_the_name_formats_heard_on_the_air() {
    for (text, name) in [
        ("OP JIRO 73", "JIRO"),
        ("OP JIRO", "JIRO"),
        ("OP JIRO HNY73", "JIRO"),
        ("OP JIRO TU73", "JIRO"),
        ("OP JIROKICHI73", "JIROKICHI"),
        ("JIRO 73", "JIRO"),
        ("TNX JIRO 73", "JIRO"),
        ("73 OP JIRO", "JIRO"),
        ("XYZ/JIRO 73", "JIRO"),
        ("XYZ JIRO 73", "JIRO"),
        ("JA3XYZ JIRO", "JIRO"),
        ("XYZ 73", "XYZ"),
    ] {
        let mut qso = nyp_at_rrr(true);
        rx(&mut qso, text);
        send(&mut qso, "OP TARO 73");
        let contact = qso.take_contact().expect(text);
        assert_eq!(contact.name.as_deref(), Some(name), "{text}");
    }
    for text in [
        "OTH/HANA 73",
        "UR NAME ?",
        "NAME PSE",
        "TNX 73 GL",
        "CQ NP JA9ZZZ",
        "JA9ZZZ JA3XYZ -10",
        "JA9ZZZ JA8AAA 73",
        "JA1ABC JA3XYZ 73",
        "HANA JIRO 73",
    ] {
        let mut qso = nyp_at_rrr(true);
        rx(&mut qso, text);
        send(&mut qso, "OP TARO 73");
        assert!(qso.take_contact().is_none(), "{text}");
    }
}

#[test]
fn nyp_repeats_what_the_peer_missed() {
    let mut qso = nyp_at_rrr(true);
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    send(&mut qso, "JA3XYZ JA1ABC RRR");
    send(&mut qso, "OP TARO 73");
    rx(&mut qso, "UR NAME ?");
    send(&mut qso, "OP TARO 73");
    rx(&mut qso, "JA1ABC JA3XYZ RRR");
    send(&mut qso, "OP TARO 73");
    // Not for ever: the peer may never hear us.
    rx(&mut qso, "JA1ABC JA3XYZ RRR");
    assert_eq!(qso.next_tx().unwrap().text, "XYZ UR NAME?");
    rx(&mut qso, "OP JIRO 73");
    assert_eq!(qso.take_contact().unwrap().name.as_deref(), Some("JIRO"));
    assert!(qso.idle() && qso.take_contact().is_none());
}

#[test]
fn nyp_keeps_the_contact_when_the_operator_moves_on() {
    let next = row("CQ NP JA9ZZZ PM86", -5.0, 900.0);
    for action in 0..3 {
        let mut qso = nyp_at_rrr(false);
        match action {
            0 => qso.stop(),
            1 => qso.start_cq(),
            _ => assert!(qso.select_manually(&next)),
        }
        let contact = qso.take_contact().unwrap();
        assert_eq!((contact.call.as_str(), contact.name), ("JA3XYZ", None));
    }
}

#[test]
fn nyp_operator_may_pick_any_cq_and_a_name_on_another_frequency() {
    let mut qso = nyp_at_rrr(true);
    assert!(qso.select_manually(&row("JIRO 73", -5.0, 2500.0)));
    send(&mut qso, "OP TARO 73");
    assert_eq!(qso.take_contact().unwrap().name.as_deref(), Some("JIRO"));
    for cq in ["CQ JA9ZZZ PM86", "CQ DX JA9ZZZ PM86"] {
        assert!(qso.select_manually(&row(cq, -5.0, 900.0)));
        send(&mut qso, "JA9ZZZ JA1ABC -05");
    }
}

#[test]
fn party_cq_scope_and_names_heard_on_the_air() {
    use ft8_embedded::sequence::QsoOptions;
    let party = || settings(Exchange::NewYearParty { name: "TARO" });
    for (scope, cq) in [
        ("", "CQ NYP JA1ABC PM95"),
        ("DX", "CQ NYP JA1ABC PM95"),
        ("NP", "CQ NP JA1ABC PM95"),
    ] {
        let options = QsoOptions {
            cq_scope: scope,
            ..QsoOptions::default()
        };
        let mut qso = Sequencer::with_options(party(), options).unwrap();
        assert_eq!(qso.step_texts().next(), Some(("CQ", cq.into())));
        qso.start_cq();
        send(&mut qso, cq);
    }
    for (text, name) in [
        ("XYZ / MIKI 73", "MIKI"),
        ("XYZ OP SAKA73", "SAKA"),
        ("OP HIRO 73 TU", "HIRO"),
        ("XYZ NAK GL73", "NAK"),
        ("XYZ OP OTA 73", "OTA"),
        ("HNY XYZ/JIRO", "JIRO"),
        ("TU XYZ JIRO", "JIRO"),
        ("R XYZ/IWA 73", "IWA"),
        ("RR XYZ/ TAKA", "TAKA"),
        ("3XYZ/YOSHI 73", "YOSHI"),
        ("3XYZ / SAI 73", "SAI"),
    ] {
        let mut qso = Sequencer::new(party()).unwrap();
        assert!(qso.select(&row("CQ NYP JA3XYZ PM74", -12.0, 1470.0)));
        send(&mut qso, "JA3XYZ JA1ABC -12");
        rx(&mut qso, "JA1ABC JA3XYZ R-08");
        send(&mut qso, "JA3XYZ JA1ABC RRR");
        rx(&mut qso, text);
        send(&mut qso, "OP TARO 73");
        assert_eq!(
            qso.take_contact().unwrap().name.as_deref(),
            Some(name),
            "{text}"
        );
    }
}

/// Answer a party CQ and send our name without hearing the peer's.
fn without_peer_name<'a>() -> Sequencer<'a> {
    let options = ft8_embedded::sequence::QsoOptions {
        final_repeats: Some(1),
        ..Default::default()
    };
    let mut s = settings(Exchange::NewYearParty { name: "TARO" });
    s.single_shot = false;
    let mut qso = Sequencer::with_options(s, options).unwrap();
    assert!(qso.select(&row("CQ NYP JA3XYZ PM74", -12.0, 1470.0)));
    send(&mut qso, "JA3XYZ JA1ABC -12");
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    send(&mut qso, "JA3XYZ JA1ABC RRR");
    send(&mut qso, "OP TARO 73");
    assert!(qso.next_tx().is_none());
    qso
}

#[test]
fn party_asks_for_a_missing_name_without_an_empty_slot() {
    let other = "JA9ZZZ JA8AAA 73";
    let mut qso = without_peer_name();
    for _ in 0..2 {
        rx(&mut qso, other);
        // The final decode of the slot arrives while the request is on the air.
        rx(&mut qso, other);
        send(&mut qso, "XYZ UR NAME?");
        assert!(qso.take_contact().is_none());
    }
    rx(&mut qso, other);
    let contact = qso.take_contact().unwrap();
    assert_eq!((contact.call.as_str(), contact.name), ("JA3XYZ", None));
    send(&mut qso, "CQ NYP JA1ABC PM95");

    // The answer completes the contact, before or after the request went out.
    for sent in [false, true] {
        let mut qso = without_peer_name();
        rx(&mut qso, other);
        if sent {
            send(&mut qso, "XYZ UR NAME?");
        }
        rx(&mut qso, "XYZ/JIRO 73");
        assert_eq!(qso.take_contact().unwrap().name.as_deref(), Some("JIRO"));
        send(&mut qso, "CQ NYP JA1ABC PM95");
    }
}

#[test]
fn party_does_not_ask_a_peer_that_left() {
    // A station on the air sent 73 instead of a name, then the next station.
    let mut qso = without_peer_name();
    rx(&mut qso, "JA7LMN/P JA3XYZ PM74");
    assert_eq!(qso.take_contact().unwrap().name, None);
    send(&mut qso, "CQ NYP JA1ABC PM95");
    // A long suffix leaves no room in the 13 characters.
    let mut qso = Sequencer::new(settings(Exchange::NewYearParty { name: "TARO" })).unwrap();
    assert!(qso.select(&row("CQ 8J1HAMFE", -12.0, 1470.0)));
    send(&mut qso, "<8J1HAMFE> JA1ABC -12");
    rx(&mut qso, "JA1ABC <8J1HAMFE> R-08");
    send(&mut qso, "<8J1HAMFE> JA1ABC RRR");
    send(&mut qso, "<8J1HAMFE> JA1ABC RRR");
    send(&mut qso, "<8J1HAMFE> JA1ABC RRR");
    for _ in 0..3 {
        send(&mut qso, "OP TARO 73");
    }
    rx(&mut qso, "JA9ZZZ JA8AAA 73");
    send(&mut qso, "UR NAME?");
    // A peer calling CQ is still there to be asked.
    let mut qso = without_peer_name();
    rx(&mut qso, "CQ NYP JA3XYZ PM74");
    send(&mut qso, "XYZ UR NAME?");
}

#[test]
fn party_answers_requests_meant_for_us() {
    for text in [
        "ABC UR NAME ?",
        "PASS UR NAME",
        "UR NAME?",
        "JA3XYZ NAME?",
        "ABC UR NM?",
    ] {
        // Also while our own request is waiting to go out.
        for waiting in [false, true] {
            let mut qso = without_peer_name();
            if waiting {
                rx(&mut qso, "JA9ZZZ JA8AAA 73");
                assert_eq!(qso.next_tx().unwrap().text, "XYZ UR NAME?");
            }
            rx(&mut qso, text);
            send(&mut qso, "OP TARO 73");
            rx(&mut qso, "XYZ/JIRO 73");
            let contact = qso.take_contact().unwrap();
            assert_eq!(contact.name.as_deref(), Some("JIRO"), "{text}");
        }
    }
    // JA6RST asking JA1OPQ on our peer's frequency.
    let mut qso = without_peer_name();
    rx(&mut qso, "OPQ UR NAME ?");
    assert_eq!(qso.next_tx().unwrap().text, "XYZ UR NAME?");
    assert!(qso.take_contact().is_none());
}

#[test]
fn step_texts_are_the_transmissions() {
    let mut qso = Sequencer::new(settings(Exchange::NewYearParty { name: "TARO" })).unwrap();
    let steps = |qso: &Sequencer<'_>| -> Vec<String> { qso.step_texts().map(|s| s.1).collect() };
    assert_eq!(steps(&qso), ["CQ NYP JA1ABC PM95", "OP TARO 73"]);
    assert!(qso.select(&row("CQ NYP JA3XYZ PM74", -12.0, 1470.0)));
    let expected = [
        "CQ NYP JA1ABC PM95",
        "JA3XYZ JA1ABC PM95",
        "JA3XYZ JA1ABC -12",
        "JA3XYZ JA1ABC R-12",
        "JA3XYZ JA1ABC RRR",
        "OP TARO 73",
        "JA3XYZ JA1ABC 73",
    ];
    assert_eq!(steps(&qso), expected);
}

#[test]
fn only_the_awaited_name_is_marked() {
    let name = row("XYZ/JIRO 73", -12.0, 1470.0);
    let mut qso = Sequencer::new(settings(Exchange::NewYearParty { name: "TARO" })).unwrap();
    assert!(!qso.is_peer_name(&name));
    assert!(qso.select(&row("CQ NYP JA3XYZ PM74", -12.0, 1470.0)));
    // Still sent to the station before us.
    assert!(!qso.is_peer_name(&name));
    send(&mut qso, "JA3XYZ JA1ABC -12");
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    send(&mut qso, "JA3XYZ JA1ABC RRR");
    assert!(qso.is_peer_name(&name));
    assert!(!qso.is_peer_name(&row("OTH/HANA 73", -12.0, 1470.0)));
}

/// A party contact up to our RRR, still to be closed with the names.
fn party_contact<'a>() -> Sequencer<'a> {
    let options = ft8_embedded::sequence::QsoOptions {
        final_repeats: Some(1),
        ..Default::default()
    };
    let mut s = settings(Exchange::NewYearParty { name: "TARO" });
    s.single_shot = false;
    let mut qso = Sequencer::with_options(s, options).unwrap();
    qso.start_cq();
    rx(&mut qso, "JA1ABC JA3XYZ PM74");
    send(&mut qso, "JA3XYZ JA1ABC -12");
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    send(&mut qso, "JA3XYZ JA1ABC RRR");
    qso
}

fn close(qso: &mut Sequencer<'_>) {
    rx(qso, "XYZ/JIRO 73");
    send(qso, "OP TARO 73");
    assert_eq!(qso.take_contact().unwrap().call, "JA3XYZ");
}

#[test]
fn a_call_during_a_contact_is_answered_after_it() {
    let mut qso = party_contact();
    rx(&mut qso, "JA1ABC JA7RST PM98");
    close(&mut qso);
    send(&mut qso, "JA7RST JA1ABC -12");
    rx(&mut qso, "JA1ABC JA7RST R-05");
    send(&mut qso, "JA7RST JA1ABC RRR");
    rx(&mut qso, "RST/KEN 73");
    send(&mut qso, "OP TARO 73");
    assert_eq!(qso.take_contact().unwrap().call, "JA7RST");
    // Answered once.
    send(&mut qso, "CQ NYP JA1ABC PM95");

    // With a report, and without the peer's name.
    let mut qso = party_contact();
    rx(&mut qso, "JA1ABC JA7RST -03");
    send(&mut qso, "OP TARO 73");
    rx(&mut qso, "JA9ZZZ JA3XYZ PM74");
    assert_eq!(qso.take_contact().unwrap().name, None);
    send(&mut qso, "JA7RST JA1ABC R-12");
}

#[test]
fn callers_that_left_or_waited_too_long_are_forgotten() {
    for gone in ["JA9ZZZ JA7RST PM98", "CQ NYP JA7RST PM98", "CQ JA7RST PM98"] {
        let mut qso = party_contact();
        rx(&mut qso, "JA1ABC JA7RST PM98");
        rx(&mut qso, gone);
        close(&mut qso);
        send(&mut qso, "CQ NYP JA1ABC PM95");
    }
    for (others, answered) in [(5, true), (8, false)] {
        let mut qso = party_contact();
        rx(&mut qso, "JA1ABC JA7RST PM98");
        for _ in 0..others {
            // Somebody else calling that station says nothing about it.
            rx(&mut qso, "JA7RST JA9ZZZ PM86");
        }
        close(&mut qso);
        let next = qso.next_tx().unwrap().text.as_str();
        assert_eq!(next == "JA7RST JA1ABC -12", answered, "{next}");
    }
    // Worked already today: a CQ comes first.
    let mut qso = party_contact();
    qso.set_worked_today(["JA7RST".into()].into());
    rx(&mut qso, "JA1ABC JA7RST PM98");
    close(&mut qso);
    send(&mut qso, "CQ NYP JA1ABC PM95");
    rx(&mut qso, "JA1ABC JA7RST PM98");
    send(&mut qso, "JA7RST JA1ABC -12");
    // Our transmit slots may have changed for a station picked from the list.
    let mut qso = party_contact();
    rx(&mut qso, "JA1ABC JA7RST PM98");
    assert!(qso.select(&row("CQ NYP JA3XYZ PM74", -12.0, 1470.0)));
    send(&mut qso, "JA3XYZ JA1ABC -12");
    rx(&mut qso, "JA1ABC JA3XYZ R-08");
    send(&mut qso, "JA3XYZ JA1ABC RRR");
    close(&mut qso);
    send(&mut qso, "CQ NYP JA1ABC PM95");
    // Stopped by hand, or one contact only.
    let mut qso = party_contact();
    rx(&mut qso, "JA1ABC JA7RST PM98");
    qso.stop();
    qso.start_cq();
    send(&mut qso, "CQ NYP JA1ABC PM95");
    let mut qso = party_contact();
    rx(&mut qso, "JA1ABC JA7RST PM98");
    qso.set_single_shot(true);
    close(&mut qso);
    assert!(qso.idle());
}

#[test]
fn the_other_of_two_callers_is_next() {
    let mut s = settings(Exchange::Standard);
    s.single_shot = false;
    let mut qso = Sequencer::new(s).unwrap();
    qso.start_cq();
    qso.receive(&SlotResult {
        messages: vec![
            row("JA1ABC JA3XYZ PM74", -18.0, 1440.0),
            row("JA1ABC JA2XYZ PM84", -9.0, 1470.0),
        ],
    });
    send(&mut qso, "JA2XYZ JA1ABC -09");
    rx(&mut qso, "JA1ABC JA2XYZ R-08");
    send(&mut qso, "JA2XYZ JA1ABC RR73");
    assert_eq!(qso.take_contact().unwrap().call, "JA2XYZ");
    send(&mut qso, "JA3XYZ JA1ABC -18");
}

#[test]
fn a_station_we_call_is_not_left_for_other_callers() {
    let party = || {
        let mut s = settings(Exchange::NewYearParty { name: "TARO" });
        s.single_shot = false;
        Sequencer::new(s).unwrap()
    };
    let caller = "JA1ABC JA7RST -08";
    let give_up = || {
        let mut qso = party();
        assert!(qso.select(&row("CQ JA3XYZ/1", -14.0, 1470.0)));
        for _ in 0..3 {
            send(&mut qso, "<JA3XYZ/1> JA1ABC -14");
            rx(&mut qso, caller);
            rx(&mut qso, "JA9ZZZ <JA3XYZ/1> +15");
        }
        qso
    };
    // On the air: a busy station answered a minute after our last call, while
    // another one kept calling.
    let mut qso = party();
    assert!(qso.select(&row("CQ JA3XYZ/1", -14.0, 1470.0)));
    for _ in 0..2 {
        send(&mut qso, "<JA3XYZ/1> JA1ABC -14");
        rx(&mut qso, caller);
    }
    send(&mut qso, "<JA3XYZ/1> JA1ABC -14");
    for _ in 0..3 {
        rx(&mut qso, caller);
        assert!(!qso.awaiting_caller());
    }
    send(&mut qso, "CQ NYP JA1ABC PM95");
    rx(&mut qso, "JA1ABC <JA3XYZ/1> R+09");
    send(&mut qso, "<JA3XYZ/1> JA1ABC RRR");
    // The other caller has its turn after that contact.
    rx(&mut qso, "XYZ/JIRO 73");
    send(&mut qso, "OP TARO 73");
    assert_eq!(qso.take_contact().unwrap().call, "JA3XYZ/1");
    send(&mut qso, "JA7RST JA1ABC R-12");

    // Without an answer it has its turn as well, when the wait is over.
    let mut qso = give_up();
    for _ in 0..3 {
        assert_eq!(qso.next_tx().unwrap().text, "CQ NYP JA1ABC PM95");
        rx(&mut qso, caller);
    }
    rx(&mut qso, caller);
    send(&mut qso, "JA7RST JA1ABC R-12");

    // A station that called us and fell silent may be left.
    let mut qso = party();
    qso.start_cq();
    rx(&mut qso, "JA1ABC JA3XYZ PM74");
    for _ in 0..2 {
        send(&mut qso, "JA3XYZ JA1ABC -12");
        rx(&mut qso, "JA1ABC JA7RST PM98");
    }
    send(&mut qso, "JA3XYZ JA1ABC -12");
    send(&mut qso, "JA7RST JA1ABC -12");
}

#[test]
fn requests_for_the_name_are_numbered() {
    let step = |qso: &Sequencer<'_>| {
        qso.step_texts()
            .find(|(code, _)| *code == "NAME")
            .unwrap()
            .1
    };
    let mut qso = without_peer_name();
    assert_eq!(step(&qso), "OP TARO 73");
    for expected in ["XYZ UR NAME? (1/2)", "XYZ UR NAME? (2/2)"] {
        rx(&mut qso, "JA9ZZZ JA8AAA 73");
        assert_eq!(step(&qso), expected);
        send(&mut qso, "XYZ UR NAME?");
        assert_eq!(step(&qso), expected);
    }
    // Our name again, because the peer missed it.
    rx(&mut qso, "JA1ABC JA3XYZ RRR");
    assert_eq!(step(&qso), "OP TARO 73");
}
