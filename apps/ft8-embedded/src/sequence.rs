//! Slot-based FT8 auto sequencing. The application schedules and transmits plans.
use crate::{DecodedMessage, SlotResult, encode_frame};
use alloc::{format, string::String};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoSeq {
    Manual,
    FirstCaller,
    LastCaller,
    StrongestCaller,
    StrongestBeforeTx,
    WeakestCaller,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exchange<'a> {
    Standard,
    NewYearParty { name: &'a str },
}

pub struct Settings<'a> {
    pub call: &'a str,
    pub grid: &'a str,
    pub auto_seq: AutoSeq,
    pub exchange: Exchange<'a>,
    pub answer_cq: bool,
    /// Stop after one contact or its timeout. Otherwise return to CQ each time
    /// and keep calling without a limit until stopped.
    pub single_shot: bool,
    /// Maximum unacknowledged transmissions of the same message. At least one.
    pub max_repeats: u8,
    pub tx_frequency_hz: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    Station,
    Name,
    Frequency,
    Repeats,
    Cq,
}

/// Options for constructing and sequencing standard FT8 exchanges.
#[derive(Clone, Copy, Debug)]
pub struct QsoOptions<'a> {
    pub cq_grid: bool,
    pub reply_grid: bool,
    pub cq_scope: &'a str,
    pub send_rrr: bool,
    pub strict_cq_scope: bool,
    pub halt_if_peer_answers_other: bool,
    pub treat_73_as_cq: bool,
    pub answer_worked: bool,
    pub cq_repeats: Option<u8>,
    pub answer_cq_repeats: Option<u8>,
    pub answer_call_repeats: Option<u8>,
    pub roger_report_repeats: Option<u8>,
    pub final_repeats: Option<u8>,
}

impl Default for QsoOptions<'_> {
    fn default() -> Self {
        Self {
            cq_grid: true,
            reply_grid: false,
            cq_scope: "",
            send_rrr: false,
            strict_cq_scope: false,
            halt_if_peer_answers_other: false,
            treat_73_as_cq: false,
            answer_worked: true,
            cq_repeats: None,
            answer_cq_repeats: None,
            answer_call_repeats: None,
            roger_report_repeats: None,
            final_repeats: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetError {
    RequiresTimedDecodes,
    UnknownMode,
}

impl Settings<'_> {
    /// Apply the selection policy of a JTDX preset to completed receive slots.
    /// Modes 2 and 6 use candidates supplied by the slot scheduler at TX start.
    pub fn set_jtdx_preset(&mut self, mode: u8) -> Result<(), PresetError> {
        let (policy, answer_cq) = match mode {
            0 => (AutoSeq::Manual, false),
            1 => (AutoSeq::FirstCaller, false),
            3 => (AutoSeq::StrongestCaller, false),
            7 => (AutoSeq::StrongestCaller, true),
            2 => (AutoSeq::StrongestBeforeTx, false),
            6 => (AutoSeq::StrongestBeforeTx, true),
            _ => return Err(PresetError::UnknownMode),
        };
        self.auto_seq = policy;
        self.answer_cq = answer_cq;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Transmission {
    pub text: String,
    pub frequency_hz: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contact {
    pub call: String,
    pub sent_report: i8,
    pub received_report: i8,
    pub name: Option<String>,
}

pub struct Progress<'a> {
    pub mode: &'static str,
    pub stage: &'static str,
    pub acknowledgement: &'static str,
    pub repeats: u8,
    pub own_call: &'a str,
    pub peer_call: Option<&'a str>,
    pub answering_cq: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Calling,
    Grid,
    Report,
    RogerReport,
    Acknowledge,
    Final,
    Name,
}

/// The last contact closed by our RR73/RRR. If the peer missed it and repeats
/// its roger report, the acknowledgement is sent again without a second log entry.
struct Acknowledged {
    call: String,
    frequency: f32,
    sent_report: i8,
    received_report: i8,
    resends_left: u8,
}

/// A call that ran out of repeats. The answer to the last transmission can only
/// arrive afterwards, so the exchange resumes if the peer still replies.
struct Lapsed {
    /// None after an unanswered CQ run: any direct caller may still be answered.
    peer: Option<String>,
    stage: Stage,
    peer_frequency: f32,
    answering_cq: bool,
    sent_report: i8,
    received_report: Option<i8>,
    /// Remaining `receive` calls, at most two per slot.
    calls_left: u8,
    /// The `receive` calls during which nobody else is answered.
    hold: u8,
}

/// A station that called while another contact was in progress.
struct Waiting {
    call: String,
    row: DecodedMessage,
    /// Remaining `receive` calls, at most two per slot.
    calls_left: u8,
}

/// Times to ask a peer whose name did not arrive.
const NAME_REQUESTS: u8 = 2;

pub struct Sequencer<'a> {
    settings: Settings<'a>,
    options: QsoOptions<'a>,
    stage: Stage,
    peer: Option<String>,
    peer_frequency: f32,
    answering_cq: bool,
    worked: alloc::collections::BTreeSet<String>,
    sent_report: i8,
    received_report: Option<i8>,
    peer_name: Option<String>,
    own_name_sent: bool,
    /// Receive calls left to catch the peer's name after our last transmission.
    name_wait: u8,
    /// The next transmission asks for the peer's name.
    asking_name: bool,
    /// Times we asked for the name in this contact.
    name_requests: u8,
    /// Messages sent again because the peer repeated its own.
    repairs: u8,
    completed: Option<Contact>,
    recorded: bool,
    acknowledged: Option<Acknowledged>,
    lapsed: Option<Lapsed>,
    waiting: alloc::vec::Vec<Waiting>,
    worked_today: alloc::collections::BTreeSet<String>,
    finished: bool,
    active: bool,
    repeats: u8,
    plan: Option<Transmission>,
}

fn report(text: &str) -> Option<i8> {
    let bytes = text.as_bytes();
    if bytes.len() != 3 || !matches!(bytes[0], b'+' | b'-') {
        return None;
    }
    text.parse::<i8>().ok().filter(|n| (-50..=49).contains(n))
}

/// The words of a message. A callsign that was sent as a hash comes in angle
/// brackets; an unresolved one stays `<...>` and matches no station.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split_ascii_whitespace().map(|word| {
        word.strip_prefix('<')
            .and_then(|word| word.strip_suffix('>'))
            .filter(|call| *call != "...")
            .unwrap_or(word)
    })
}

/// `peer own`, with a compound or special peer call sent as a hash.
fn address(peer: &str, own: &str) -> Option<String> {
    if peer.contains('<') {
        return None;
    }
    [format!("{peer} {own}"), format!("<{peer}> {own}")]
        .into_iter()
        .find(|calls| same_text(&format!("{calls} -10")))
}

fn snr(row: &DecodedMessage) -> i8 {
    (row.snr_db as i8).clamp(-50, 49)
}

fn same_text(text: &str) -> bool {
    encode_frame(text).is_ok_and(|frame| frame.text() == text)
}

fn valid_cq_scope(text: &str) -> bool {
    (!text.is_empty() && text.len() <= 4 && text.bytes().all(|b| b.is_ascii_uppercase()))
        || (text.len() == 3 && text.bytes().all(|b| b.is_ascii_digit()))
}

fn cq_scope(text: &str) -> Option<&str> {
    let mut words = words(text);
    if words.next()? != "CQ" {
        return None;
    }
    let word = words.next()?;
    Some(if valid_cq_scope(word) { word } else { "" })
}

fn cq_message(settings: &Settings<'_>, options: &QsoOptions<'_>) -> String {
    let scope = match settings.exchange {
        Exchange::Standard => options.cq_scope,
        Exchange::NewYearParty { .. } if options.cq_scope == "NP" => "NP",
        Exchange::NewYearParty { .. } => "NYP",
    };
    let mut message = String::from("CQ ");
    if !scope.is_empty() {
        message.push_str(scope);
        message.push(' ');
    }
    message.push_str(settings.call);
    if options.cq_grid {
        message.push(' ');
        message.push_str(&settings.grid[..4]);
    }
    message
}

impl<'a> Sequencer<'a> {
    /// What this station sends at each step of the contact, as `(stage, text)`.
    /// While it asks for the peer's name, that step shows the request and its
    /// number, as in `XYZ UR NAME? (1/2)`.
    /// Steps addressed to a station are left out while there is none.
    pub fn step_texts(&self) -> impl Iterator<Item = (&'static str, String)> + '_ {
        [
            ("CQ", Stage::Calling),
            ("GRID", Stage::Grid),
            ("REPORT", Stage::Report),
            ("ROGER", Stage::RogerReport),
            ("ACK", Stage::Acknowledge),
            ("NAME", Stage::Name),
            ("FINAL", Stage::Final),
        ]
        .into_iter()
        .filter_map(|(code, stage)| {
            let asking = self.asking_name || self.plan.is_none() && self.name_requests > 0;
            if stage == Stage::Name && self.stage == stage && asking {
                let number = self.name_requests;
                let text = self.name_request()?;
                return Some((code, format!("{text} ({number}/{NAME_REQUESTS})")));
            }
            Some((code, self.text_for(stage)?))
        })
    }

    pub fn tx_frequency_hz(&self) -> f32 {
        self.settings.tx_frequency_hz
    }

    pub fn peer_frequency_hz(&self) -> Option<f32> {
        self.peer.as_ref().map(|_| self.peer_frequency)
    }

    pub fn set_tx_frequency_hz(&mut self, hz: f32) -> Result<(), ConfigError> {
        if !(0.0..3950.0).contains(&hz) || hz == 0.0 {
            return Err(ConfigError::Frequency);
        }
        self.settings.tx_frequency_hz = hz;
        if let Some(plan) = &mut self.plan {
            plan.frequency_hz = hz;
        }
        Ok(())
    }

    pub fn new(settings: Settings<'a>) -> Result<Self, ConfigError> {
        Self::with_options(settings, QsoOptions::default())
    }

    pub fn with_options(
        settings: Settings<'a>,
        options: QsoOptions<'a>,
    ) -> Result<Self, ConfigError> {
        let grid = settings.grid.as_bytes();
        if !matches!(grid.len(), 4 | 6)
            || !grid[..2].iter().all(|c| (b'A'..=b'R').contains(c))
            || !grid[2..4].iter().all(u8::is_ascii_digit)
            || !grid[4..].iter().all(|c| (b'A'..=b'X').contains(c))
        {
            return Err(ConfigError::Station);
        }
        let cq = cq_message(&settings, &options);
        if !same_text(&cq)
            || !same_text(&format!("JA1ZZZ {} -10", settings.call))
            || settings.call.split_ascii_whitespace().count() != 1
        {
            return Err(ConfigError::Station);
        }
        if let Exchange::NewYearParty { name } = settings.exchange
            && (name.is_empty()
                || name.len() > 8
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
        {
            return Err(ConfigError::Name);
        }
        if !(0.0..3950.0).contains(&settings.tx_frequency_hz) || settings.tx_frequency_hz == 0.0 {
            return Err(ConfigError::Frequency);
        }
        if settings.max_repeats == 0
            || [
                options.cq_repeats,
                options.answer_cq_repeats,
                options.answer_call_repeats,
                options.roger_report_repeats,
                options.final_repeats,
            ]
            .into_iter()
            .flatten()
            .any(|limit| limit == 0)
        {
            return Err(ConfigError::Repeats);
        }
        if !options.cq_scope.is_empty() && !valid_cq_scope(options.cq_scope) {
            return Err(ConfigError::Cq);
        }
        Ok(Self {
            settings,
            options,
            stage: Stage::Calling,
            peer: None,
            peer_frequency: 0.0,
            answering_cq: false,
            worked: Default::default(),
            sent_report: 0,
            received_report: None,
            peer_name: None,
            own_name_sent: false,
            name_wait: 0,
            asking_name: false,
            name_requests: 0,
            repairs: 0,
            completed: None,
            recorded: false,
            acknowledged: None,
            lapsed: None,
            waiting: alloc::vec::Vec::new(),
            worked_today: alloc::collections::BTreeSet::new(),
            finished: false,
            active: false,
            repeats: 0,
            plan: None,
        })
    }

    pub fn start_cq(&mut self) {
        self.record_nameless();
        self.reset();
        self.lapsed = None;
        self.active = true;
        self.refresh_plan();
    }

    fn give_up(&mut self) {
        // Five minutes when both decodes of every slot are delivered.
        const CALLS: u8 = 40;
        // A station we chose to call may be busy with others: 90 seconds.
        const HOLD: u8 = 6;
        let called_by_us = self.answering_cq;
        let lapsed = matches!(
            self.stage,
            Stage::Calling | Stage::Grid | Stage::Report | Stage::RogerReport
        )
        .then(|| Lapsed {
            peer: self.peer.take(),
            stage: self.stage,
            peer_frequency: self.peer_frequency,
            answering_cq: self.answering_cq,
            sent_report: self.sent_report,
            received_report: self.received_report,
            calls_left: CALLS,
            hold: if called_by_us { HOLD } else { 0 },
        });
        if self.settings.single_shot {
            self.stop();
        } else {
            self.start_cq();
        }
        self.lapsed = lapsed;
        self.answer_waiting();
    }

    /// Stations that are not answered after a contact: they may call again, but a
    /// CQ comes first.
    pub fn set_worked_today(&mut self, calls: alloc::collections::BTreeSet<String>) {
        self.worked_today = calls;
    }

    /// Forget who called during this contact, as when the transmit slots change.
    pub fn forget_callers(&mut self) {
        self.waiting.clear();
    }

    /// Keep the calls that cannot be answered now, and forget stations that went
    /// on to somebody else.
    fn note_callers(&mut self, slot: &SlotResult) {
        // Two minutes when both decodes of every slot are delivered.
        const CALLS: u8 = 8;
        for waiting in &mut self.waiting {
            waiting.calls_left -= 1;
        }
        self.waiting.retain(|waiting| waiting.calls_left > 0);
        for row in &slot.messages {
            let direct = words(&row.text).next() == Some(self.settings.call);
            if direct && let Some((call, _, _)) = self.candidate(row, false) {
                self.waiting.retain(|waiting| waiting.call != call);
                if self.peer.as_deref() != Some(call) {
                    self.waiting.push(Waiting {
                        call: call.into(),
                        row: row.clone(),
                        calls_left: CALLS,
                    });
                }
            } else if !direct {
                // `CQ NYP JA1ABC PM95` or `JA3XYZ JA1ABC -10`.
                let skip = usize::from(words(&row.text).next() != Some("CQ"));
                self.waiting.retain(|waiting| {
                    words(&row.text)
                        .skip(1)
                        .take(2 - skip)
                        .all(|word| word != waiting.call)
                });
            }
        }
    }

    /// Answer a station that called during the last contact instead of calling CQ.
    fn answer_waiting(&mut self) {
        if !self.awaiting_caller()
            || matches!(
                self.settings.auto_seq,
                AutoSeq::Manual | AutoSeq::StrongestBeforeTx
            )
        {
            return;
        }
        let rows: alloc::vec::Vec<_> = self
            .waiting
            .iter()
            .filter(|waiting| !self.worked_today.contains(&waiting.call))
            .map(|waiting| waiting.row.clone())
            .collect();
        if let Some(row) = self.best_caller(&rows) {
            // The last station may still need them once this contact is over.
            let (lapsed, acknowledged) = (self.lapsed.take(), self.acknowledged.take());
            self.select(row);
            self.lapsed = lapsed;
            self.acknowledged = acknowledged;
        }
    }

    /// The station whose late answer would resume an exchange that timed out;
    /// `*` stands for any caller after an unanswered CQ run.
    pub fn late_answer_from(&self) -> Option<&str> {
        self.lapsed
            .as_ref()
            .map(|last| last.peer.as_deref().unwrap_or("*"))
    }

    fn resume_lapsed(&mut self, slot: &SlotResult) {
        let Some(mut last) = self.lapsed.take() else {
            return;
        };
        let direct: alloc::vec::Vec<_> = slot
            .messages
            .iter()
            .filter(|row| {
                let mut words = words(&row.text);
                words.next() == Some(self.settings.call)
                    && words.next().is_some_and(|sender| {
                        last.peer.as_deref().is_none_or(|call| call == sender)
                    })
                    // A bare 73 without reports is a farewell, not an answer.
                    && (last.received_report.is_some()
                        || !matches!(words.next(), Some("73" | "RR73" | "RRR")))
            })
            .cloned()
            .collect();
        if last.peer.is_none() {
            if let Some(row) = self.best_caller(&direct).cloned() {
                self.select(&row);
                return;
            }
        } else if !direct.is_empty() {
            self.reset();
            self.acknowledged = None;
            self.active = true;
            self.peer = last.peer;
            self.stage = last.stage;
            self.peer_frequency = last.peer_frequency;
            self.answering_cq = last.answering_cq;
            self.sent_report = last.sent_report;
            self.received_report = last.received_report;
            self.refresh_plan();
            return;
        }
        last.calls_left -= 1;
        if last.calls_left > 0 {
            self.lapsed = Some(last);
        }
    }

    /// Whether neither a CQ nor a contact is in progress.
    pub fn idle(&self) -> bool {
        !self.active
    }

    pub fn single_shot(&self) -> bool {
        self.settings.single_shot
    }

    /// Takes effect when the current contact or CQ run ends.
    pub fn set_single_shot(&mut self, enabled: bool) {
        self.settings.single_shot = enabled;
    }

    pub fn stop(&mut self) {
        self.record_nameless();
        self.reset();
        self.acknowledged = None;
        self.lapsed = None;
        self.forget_callers();
        self.active = false;
    }

    /// Respond to a decoded CQ or call. In the party any CQ may be picked;
    /// only the automatic search is limited to party CQs.
    pub fn select(&mut self, row: &DecodedMessage) -> bool {
        let Some((call, stage, received)) = self.candidate(row, true) else {
            return false;
        };
        if self.peer.as_deref() != Some(call) {
            self.record_nameless();
        }
        self.reset();
        self.acknowledged = None;
        self.lapsed = None;
        self.active = true;
        self.waiting.retain(|waiting| waiting.call != call);
        self.peer = Some(call.into());
        self.answering_cq = words(&row.text).next() != Some(self.settings.call);
        if self.answering_cq {
            // This may change our transmit slots to those of the earlier callers.
            self.forget_callers();
        }
        self.peer_frequency = row.freq_hz;
        self.sent_report = snr(row);
        self.received_report = received;
        self.stage = stage;
        self.refresh_plan();
        self.plan.is_some()
    }

    /// The operator picked a row: treat it as just received and go on with the
    /// contact from there, even if the exchange had ended or never started.
    pub fn select_manually(&mut self, row: &DecodedMessage) -> bool {
        // A name picked by hand belongs to the peer wherever it was heard.
        let mut named = row.clone();
        named.freq_hz = self.peer_frequency;
        if self.name_from(&named).is_some() {
            self.receive(&SlotResult {
                messages: alloc::vec![named],
            });
            return true;
        }
        let mut words = words(&row.text);
        let (Some(head), Some(call), body, None) =
            (words.next(), words.next(), words.next(), words.next())
        else {
            return self.select(row);
        };
        if head != self.settings.call {
            return self.select(row);
        }
        // What was already exchanged with this station: sent, received, logged.
        let known = if self.peer.as_deref() == Some(call) {
            Some((self.sent_report, self.received_report, self.recorded))
        } else if let Some(last) = self
            .lapsed
            .as_ref()
            .filter(|last| last.peer.as_deref() == Some(call))
        {
            Some((last.sent_report, last.received_report, false))
        } else {
            self.acknowledged
                .as_ref()
                .filter(|last| last.call == call)
                .map(|last| (last.sent_report, Some(last.received_report), true))
        };
        let (sent, previous, recorded) = known.unwrap_or((snr(row), None, false));
        let body = body.unwrap_or("");
        let (stage, received) = if let Some(value) = body.strip_prefix('R').and_then(report) {
            (Stage::Acknowledge, Some(value))
        } else if matches!(body, "RR73" | "RRR" | "73") && previous.is_some() {
            let stage = if matches!(self.settings.exchange, Exchange::Standard) {
                Stage::Final
            } else {
                Stage::Name
            };
            (stage, previous)
        } else {
            if !self.select(row) {
                return false;
            }
            if known.is_some() {
                self.sent_report = sent;
                self.refresh_plan();
            }
            return true;
        };
        if address(call, self.settings.call).is_none() {
            return false;
        }
        if self.peer.as_deref() != Some(call) {
            self.record_nameless();
        }
        self.reset();
        self.acknowledged = None;
        self.lapsed = None;
        self.active = true;
        self.peer = Some(call.into());
        self.peer_frequency = row.freq_hz;
        self.sent_report = sent;
        self.received_report = received;
        self.recorded = recorded;
        self.stage = stage;
        self.refresh_plan();
        self.plan.is_some()
    }

    pub fn remember_worked(&mut self, call: &str) {
        self.worked.insert(call.into());
    }

    /// Whether a caller would be answered now.
    pub fn awaiting_caller(&self) -> bool {
        self.active && self.peer.is_none() && !self.holding()
    }

    /// Whether we still wait for a late answer of the station we called.
    fn holding(&self) -> bool {
        self.lapsed.as_ref().is_some_and(|last| last.hold > 0)
    }

    /// Rank eligible calls available to the caller at the transmit deadline.
    pub fn best_caller<'r>(&self, rows: &'r [DecodedMessage]) -> Option<&'r DecodedMessage> {
        let eligible = rows.iter().filter_map(|row| {
            let (call, _, _) = self.candidate(row, false)?;
            if !self.options.answer_worked && self.worked.contains(call) {
                return None;
            }
            let direct = words(&row.text).next() == Some(self.settings.call);
            if !direct
                && self.options.strict_cq_scope
                && matches!(self.settings.exchange, Exchange::Standard)
                && cq_scope(&row.text) != Some(self.options.cq_scope)
            {
                return None;
            }
            (direct || self.settings.answer_cq).then_some((direct, row))
        });
        match self.settings.auto_seq {
            AutoSeq::Manual => None,
            AutoSeq::FirstCaller => {
                let mut rows = eligible;
                let first = rows.next();
                first
                    .filter(|(direct, _)| *direct)
                    .or_else(|| rows.find(|(direct, _)| *direct))
                    .or(first)
            }
            AutoSeq::StrongestCaller | AutoSeq::StrongestBeforeTx => eligible.max_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| a.1.snr_db.total_cmp(&b.1.snr_db))
            }),
            AutoSeq::LastCaller => eligible.max_by_key(|(direct, _)| *direct),
            AutoSeq::WeakestCaller => eligible.max_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| b.1.snr_db.total_cmp(&a.1.snr_db))
            }),
        }
        .map(|(_, row)| row)
    }

    /// Consume one receive slot in chronological order. A slot may be delivered
    /// in parts (early decode, then newly found rows), but do not repeat rows.
    pub fn receive(&mut self, slot: &SlotResult) {
        if self.active {
            self.note_callers(slot);
        }
        if self.peer.is_none() && self.resend_acknowledgement(slot) {
            return;
        }
        if self.peer.is_none() {
            self.resume_lapsed(slot);
        }
        if !self.active {
            return;
        }
        if self.peer.is_none() && self.holding() {
            // Others who call now were noted above.
            if let Some(last) = &mut self.lapsed {
                last.hold -= 1;
            }
            self.answer_waiting();
            return;
        }
        if self.peer.is_none() {
            if self.settings.auto_seq != AutoSeq::StrongestBeforeTx
                && let Some(row) = self.best_caller(&slot.messages)
            {
                self.select(row);
            }
            return;
        }

        for row in &slot.messages {
            if let Some(name) = self.name_from(row) {
                let name = String::from(name);
                if self.stage != Stage::Name {
                    self.advance(Stage::Name);
                }
                if self.peer_name.is_none() {
                    self.peer_name = Some(name);
                    self.repeats = 0;
                }
                if self.own_name_sent {
                    self.finish();
                    return;
                }
                continue;
            }
            if self.asks_for_name(row) {
                self.repair(Stage::Name);
                continue;
            }
            if self.peer_left(&row.text) {
                self.finish();
                return;
            }
            let mut words = words(&row.text);
            if words.next() != Some(self.settings.call) || words.next() != self.peer.as_deref() {
                continue;
            }
            self.peer_frequency = row.freq_hz;
            let Some(body) = words.next() else { continue };
            if words.next().is_some() {
                continue;
            }
            if let Some(value) =
                report(body).filter(|_| matches!(self.stage, Stage::Grid | Stage::Report))
            {
                self.received_report = Some(value);
                self.advance(Stage::RogerReport);
            } else if let Some(value) = body
                .strip_prefix('R')
                .and_then(report)
                .filter(|_| matches!(self.stage, Stage::Report | Stage::RogerReport))
            {
                self.received_report = Some(value);
                self.advance(Stage::Acknowledge);
            } else if self.stage == Stage::Name && body.strip_prefix('R').and_then(report).is_some()
            {
                // Our RRR was not heard.
                self.repair(Stage::Acknowledge);
            } else if matches!(body, "RRR" | "RR73" | "73") {
                match self.stage {
                    // Our name was not heard.
                    Stage::Name if body != "73" => self.repair(Stage::Name),
                    Stage::RogerReport | Stage::Acknowledge if self.received_report.is_some() => {
                        self.advance(if matches!(self.settings.exchange, Exchange::Standard) {
                            Stage::Final
                        } else {
                            Stage::Name
                        });
                    }
                    _ => {}
                }
            }
        }
        if self.name_wait > 0 {
            self.name_wait -= 1;
            if self.name_wait == 0 {
                if self.name_requests < NAME_REQUESTS {
                    self.name_requests += 1;
                    self.asking_name = true;
                    self.refresh_plan();
                    return;
                }
                // The reports were confirmed: keep the contact without a name.
                self.finish();
                return;
            }
        }
        if self.options.halt_if_peer_answers_other
            && matches!(self.stage, Stage::Grid | Stage::Report)
            && self.received_report.is_none()
            && slot.messages.iter().any(|row| {
                let mut words = words(&row.text);
                let target = words.next();
                let sender = words.next();
                target.is_some_and(|call| call != "CQ" && call != self.settings.call)
                    && sender == self.peer.as_deref()
                    && words.next().is_some_and(|body| report(body).is_some())
                    && words.next().is_none()
            })
        {
            self.give_up();
        }
    }

    fn resend_acknowledgement(&mut self, slot: &SlotResult) -> bool {
        let Some(last) = &self.acknowledged else {
            return false;
        };
        let mut repeated = false;
        for row in &slot.messages {
            let mut words = words(&row.text);
            if words.next() != Some(self.settings.call) || words.next() != Some(&last.call) {
                continue;
            }
            match (words.next(), words.next()) {
                (Some("73" | "RR73" | "RRR"), None) => {
                    self.acknowledged = None;
                    return false;
                }
                (Some(body), None) if body.strip_prefix('R').and_then(report).is_some() => {
                    repeated = true;
                }
                _ => {}
            }
        }
        if !repeated {
            return false;
        }
        let Some(mut last) = self
            .acknowledged
            .take()
            .filter(|last| last.resends_left > 0)
        else {
            return false;
        };
        last.resends_left -= 1;
        self.reset();
        self.active = true;
        self.peer = Some(last.call.clone());
        self.peer_frequency = last.frequency;
        self.sent_report = last.sent_report;
        self.received_report = Some(last.received_report);
        self.recorded = true;
        self.stage = Stage::Acknowledge;
        self.acknowledged = Some(last);
        self.refresh_plan();
        true
    }

    /// Proposed message for the next transmit slot.
    pub fn next_tx(&self) -> Option<&Transmission> {
        self.plan.as_ref()
    }

    pub fn progress(&self) -> Progress<'_> {
        let np = matches!(self.settings.exchange, Exchange::NewYearParty { .. });
        Progress {
            mode: if np { "NP" } else { "FT8" },
            stage: if !self.active {
                if self.finished { "DONE" } else { "IDLE" }
            } else {
                match self.stage {
                    Stage::Calling => "CQ",
                    Stage::Grid => "GRID",
                    Stage::Report => "REPORT",
                    Stage::RogerReport => "ROGER",
                    Stage::Acknowledge => "ACK",
                    Stage::Final => "FINAL",
                    Stage::Name => "NAME",
                }
            },
            acknowledgement: if np || self.options.send_rrr {
                "RRR"
            } else {
                "RR73"
            },
            repeats: self.repeats,
            own_call: self.settings.call,
            peer_call: self.peer.as_deref(),
            answering_cq: self.answering_cq,
        }
    }

    /// Call once after actually transmitting the current plan.
    pub fn transmitted(&mut self) {
        if self.plan.is_none() {
            return;
        }
        if self.stage == Stage::Final {
            self.finish();
            return;
        }
        if self.stage == Stage::Acknowledge && matches!(self.settings.exchange, Exchange::Standard)
        {
            // Both reports are confirmed once our acknowledgement is on the air.
            self.record();
            if !self.options.send_rrr {
                self.finish();
                return;
            }
        }
        if self.asking_name {
            self.asking_name = false;
            self.wait_for_name();
            return;
        }
        if self.stage == Stage::Name {
            self.own_name_sent = true;
            if self.peer_name.is_some() {
                self.finish();
                return;
            }
        }
        self.repeats += 1;
        let repeat_limit = match self.stage {
            Stage::Calling => self.options.cq_repeats,
            Stage::Grid => self.options.answer_cq_repeats,
            Stage::Report if self.answering_cq => self.options.answer_cq_repeats,
            Stage::Report => self.options.answer_call_repeats,
            Stage::RogerReport => self.options.roger_report_repeats,
            Stage::Acknowledge | Stage::Final | Stage::Name => self.options.final_repeats,
        }
        .unwrap_or(self.settings.max_repeats);
        if self.repeats >= repeat_limit {
            if self.stage == Stage::Acknowledge
                && matches!(self.settings.exchange, Exchange::NewYearParty { .. })
            {
                self.advance(Stage::Name);
            } else if self.stage == Stage::Name {
                self.wait_for_name();
            } else if self.recorded {
                self.finish();
            } else {
                self.give_up();
            }
        }
    }

    pub fn take_contact(&mut self) -> Option<Contact> {
        self.completed.take()
    }

    /// `any_cq` also accepts CQs outside the party in party mode.
    /// With `any_cq` the operator chose the row: a CQ outside the contest or the
    /// end of a contact with another station will do.
    fn candidate<'r>(
        &self,
        row: &'r DecodedMessage,
        any_cq: bool,
    ) -> Option<(&'r str, Stage, Option<i8>)> {
        let mut words = words(&row.text);
        let head = words.next()?;
        let second = words.next()?;
        let (peer, stage, received) = if head == "CQ" {
            let peer = match self.settings.exchange {
                Exchange::NewYearParty { .. } if !any_cq && !matches!(second, "NP" | "NYP") => {
                    return None;
                }
                _ if valid_cq_scope(second) => words.next()?,
                _ => second,
            };
            (
                peer,
                if self.options.reply_grid {
                    Stage::Grid
                } else {
                    Stage::Report
                },
                None,
            )
        } else if head == self.settings.call {
            // A compound call leaves no room for a grid: `<JO3ALT> JA1ABC/1`.
            let body = words.next().unwrap_or("");
            if words.next().is_some() {
                return None;
            }
            if body.is_empty() {
                (second, Stage::Report, None)
            } else if let Some(value) = report(body) {
                (second, Stage::RogerReport, Some(value))
            } else if body.len() == 4
                && body != "RR73"
                && body.as_bytes()[..2]
                    .iter()
                    .all(|b| matches!(b, b'A'..=b'R'))
                && body.as_bytes()[2..].iter().all(u8::is_ascii_digit)
            {
                (second, Stage::Report, None)
            } else {
                return None;
            }
        } else if (any_cq
            || self.options.treat_73_as_cq
                && matches!(self.settings.exchange, Exchange::Standard))
            // Not `OP JIRO 73`: a callsign has a digit. A hashed one is unknown.
            && (head.starts_with('<') || head.bytes().any(|b| b.is_ascii_digit()))
            && second.bytes().any(|b| b.is_ascii_digit())
            && matches!(words.next(), Some("73" | "RR73"))
            && words.next().is_none()
        {
            (
                second,
                if self.options.reply_grid {
                    Stage::Grid
                } else {
                    Stage::Report
                },
                None,
            )
        } else {
            return None;
        };
        if peer == self.settings.call || address(peer, self.settings.call).is_none() {
            return None;
        }
        // A directly addressed grid is a call, even though its reply is a report.
        Some((peer, stage, received))
    }

    /// Whether `receive` would take this message for the peer's name.
    pub fn is_peer_name(&self, row: &DecodedMessage) -> bool {
        self.name_from(row).is_some()
    }

    /// The peer's name, if this step of the contact waits for one.
    fn name_from<'r>(&self, row: &'r DecodedMessage) -> Option<&'r str> {
        if !matches!(self.settings.exchange, Exchange::NewYearParty { .. })
            || !(matches!(self.stage, Stage::Name | Stage::Acknowledge)
                || self.stage == Stage::RogerReport && self.received_report.is_some())
        {
            return None;
        }
        let near = (row.freq_hz - self.peer_frequency).abs() <= 10.0;
        name_in(&row.text, self.peer.as_deref()?, self.settings.call, near)
    }

    /// The peer wants our name again: UR NAME ?, NAME PSE, ...
    fn asks_for_name(&self, row: &DecodedMessage) -> bool {
        matches!(self.settings.exchange, Exchange::NewYearParty { .. })
            && self.stage == Stage::Name
            && (row.freq_hz - self.peer_frequency).abs() <= 10.0
            && requests_name(&row.text)
            && !self.for_someone_else(&row.text)
    }

    /// `OPQ UR NAME ?` starts with the suffix of the station being asked.
    fn for_someone_else(&self, text: &str) -> bool {
        let Some(first) = words(text).next() else {
            return false;
        };
        let peer = self.peer.as_deref().unwrap_or_default();
        ![
            "UR", "PSE", "PASS", "NAME", "NAME?", "NM", "NM?", "AGN", "QRA?",
        ]
        .contains(&first)
            && [self.settings.call, peer]
                .iter()
                .all(|call| first != base_call(call) && Some(first) != suffix(call))
    }

    /// The peer answers in the slot after ours. Decide on its first rows: the
    /// final decode comes after our next slot has begun and would leave it empty.
    fn wait_for_name(&mut self) {
        self.plan = None;
        self.name_wait = 1;
    }

    /// The peer went on to another station instead of sending its name.
    fn peer_left(&self, text: &str) -> bool {
        let mut words = words(text);
        self.stage == Stage::Name
            && self.own_name_sent
            && words
                .next()
                .is_some_and(|to| to != "CQ" && to != self.settings.call)
            && words.next() == self.peer.as_deref()
            && words.next().is_some()
    }

    /// Send a message again if it already went out and the peer missed it.
    fn repair(&mut self, stage: Stage) {
        let pending = self.stage == stage && self.plan.is_some() && !self.asking_name;
        if !pending && self.repairs < self.settings.max_repeats {
            self.repairs += 1;
            self.name_wait = 0;
            self.advance(stage);
        }
    }

    /// Both reports are confirmed once the name exchange starts, so leaving it
    /// early must not lose the contact.
    fn record_nameless(&mut self) {
        if self.stage == Stage::Name
            && matches!(self.settings.exchange, Exchange::NewYearParty { .. })
        {
            self.record();
        }
    }

    fn advance(&mut self, stage: Stage) {
        self.stage = stage;
        self.asking_name = false;
        self.repeats = 0;
        self.refresh_plan();
    }

    fn reset(&mut self) {
        self.finished = false;
        self.stage = Stage::Calling;
        self.peer = None;
        self.answering_cq = false;
        self.received_report = None;
        self.peer_name = None;
        self.own_name_sent = false;
        self.name_wait = 0;
        self.asking_name = false;
        self.name_requests = 0;
        self.repairs = 0;
        self.recorded = false;
        self.repeats = 0;
        self.plan = None;
    }

    fn record(&mut self) {
        if self.recorded {
            return;
        }
        if let (Some(call), Some(received_report)) = (self.peer.clone(), self.received_report) {
            if !self.options.answer_worked {
                self.remember_worked(&call);
            }
            self.completed = Some(Contact {
                call,
                sent_report: self.sent_report,
                received_report,
                name: self.peer_name.take(),
            });
            self.recorded = true;
        }
    }

    fn finish(&mut self) {
        self.record();
        let finished = self.recorded;
        if self.stage == Stage::Acknowledge
            && self.acknowledged.is_none()
            && let (Some(call), Some(received_report)) = (self.peer.clone(), self.received_report)
        {
            self.acknowledged = Some(Acknowledged {
                call,
                frequency: self.peer_frequency,
                sent_report: self.sent_report,
                received_report,
                resends_left: self.settings.max_repeats,
            });
        }
        self.reset();
        self.finished = finished;
        self.active = !self.settings.single_shot;
        self.refresh_plan();
        self.answer_waiting();
    }

    fn refresh_plan(&mut self) {
        let text = if !self.active {
            None
        } else if self.asking_name {
            self.name_request()
        } else {
            self.text_for(self.stage)
        };
        self.plan = text
            .filter(|text| same_text(text))
            .map(|text| Transmission {
                text,
                frequency_hz: self.settings.tx_frequency_hz,
            });
    }

    fn name_request(&self) -> Option<String> {
        let suffix = suffix(self.peer.as_deref()?)?;
        Some(format!("{suffix} UR NAME?"))
            .filter(|text| same_text(text))
            .or_else(|| Some("UR NAME?".into()))
    }

    fn text_for(&self, stage: Stage) -> Option<String> {
        let s = &self.settings;
        let calls = || address(self.peer.as_deref()?, s.call);
        Some(match stage {
            Stage::Calling => cq_message(s, &self.options),
            Stage::Grid => format!("{} {}", calls()?, &s.grid[..4]),
            Stage::Report => format!("{} {:+03}", calls()?, self.sent_report),
            Stage::RogerReport => format!("{} R{:+03}", calls()?, self.sent_report),
            Stage::Acknowledge => {
                let ack = if self.options.send_rrr || !matches!(s.exchange, Exchange::Standard) {
                    "RRR"
                } else {
                    "RR73"
                };
                format!("{} {ack}", calls()?)
            }
            Stage::Final => format!("{} 73", calls()?),
            Stage::Name => match s.exchange {
                Exchange::NewYearParty { name } => {
                    let separator = if name.len() == 8 { "" } else { " " };
                    format!("OP {name}{separator}73")
                }
                Exchange::Standard => return None,
            },
        })
    }
}

/// The name of `peer` in a free-text message. Operators type these by hand:
/// OP JIRO 73, XYZ/JIRO 73, XYZ JIRO 73, JIRO TU 73, OP JIRO HNY73, ...
/// Without the peer's suffix or callsign in front, the message counts only if
/// it is `near` the peer's frequency.
pub fn name_in<'r>(text: &'r str, peer: &str, own: &str, near: bool) -> Option<&'r str> {
    const GREETINGS: [&str; 13] = [
        "HNY", "HPY", "NEW", "YEAR", "TU", "TNX", "TKS", "THX", "GL", "73", "R", "RR", "RRR",
    ];
    const FILLERS: [&str; 34] = [
        "OP", "NAME", "MY", "IS", "DE", "UR", "TU", "TNX", "TKS", "THX", "FB", "GL", "HNY", "ES",
        "GM", "GA", "GE", "GN", "BK", "SK", "PSE", "AGN", "CU", "CUL", "NEW", "YEAR", "NP", "NYP",
        "QSO", "FER", "RR", "RRR", "VY", "HPY",
    ];
    if text.contains('?') || requests_name(text) {
        return None;
    }
    // HNY XYZ/JIRO: a greeting may come first.
    let mut text = text.trim_start();
    while let Some((word, rest)) = text.split_once(' ')
        && GREETINGS.contains(&word)
    {
        text = rest.trim_start();
    }
    let peer = base_call(peer);
    let suffix = suffix(peer)?;
    // JKL, 5JKL or JA5JKL.
    let is_tag = |word: &str| word.ends_with(suffix) && peer.ends_with(word);
    let first = words(text).next()?;
    let tagged = if let Some((sender, _)) = first.split_once('/') {
        if sender != "OP" && !is_tag(sender) {
            return None;
        }
        sender != "OP"
    } else {
        is_tag(first)
    };
    if !tagged && !near {
        return None;
    }
    let mut names = text
        .split([' ', '/', '.', '-', '+'])
        .enumerate()
        .filter(|&(index, word)| word != peer && word != own && !(index == 0 && is_tag(word)))
        .map(|(_, word)| {
            word.strip_suffix("73")
                .or_else(|| word.strip_suffix("88"))
                .unwrap_or(word)
        })
        .filter(|word| {
            word.len() > 1 && !FILLERS.contains(word) && !word.bytes().all(|b| b.is_ascii_digit())
        });
    let Some(name) = names.next() else {
        // JA1KEN may well send KEN 73.
        return (near && first == suffix).then_some(first);
    };
    // CQs, other callsigns and grids are not names; two words are ambiguous
    // unless OP introduces them.
    let is_name = |word: &str| word != "CQ" && word.bytes().all(|b| b.is_ascii_uppercase());
    let next = names.next();
    (is_name(name) && next.is_none_or(|word| first == "OP" && is_name(word))).then_some(name)
}

/// UR NAME ?, PASS UR NAME, NM?, NAME PSE, QRA?, ...
fn requests_name(text: &str) -> bool {
    let has = |wanted: &[&str]| {
        text.split([' ', '?', '/', '.'])
            .any(|word| wanted.contains(&word))
    };
    has(&["QRA"]) && text.contains('?')
        || has(&["NAME", "NM"]) && (text.contains('?') || has(&["PSE", "AGN", "UR"]))
}

/// The callsign without the parts added for portable or foreign operation.
fn base_call(call: &str) -> &str {
    let mut base = "";
    for part in call.split('/') {
        if part.len() > base.len() {
            base = part;
        }
    }
    base
}

fn suffix(call: &str) -> Option<&str> {
    let base = base_call(call);
    let pos = base.rfind(|c: char| c.is_ascii_digit())?;
    base.get(pos + 1..).filter(|s| !s.is_empty())
}
