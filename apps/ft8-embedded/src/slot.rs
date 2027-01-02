//! Clock-driven FT8 slot policy independent of audio and radio devices.

pub const SLOT_MS: u64 = 15_000;

/// Whether the dial/audio scheduler has a configured transmit parity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxParity {
    Even,
    Odd,
    /// Use the opposite of the last received slot, or the next slot when no
    /// reception is available. Hold that parity until transmission is disarmed.
    FollowReceive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Receive { slot: u64 },
    Transmit { slot: u64 },
}

/// Last moment to start in the middle of a slot. A signal without its first 5.5 s
/// was still decoded at -14 dB; without 6 s, weak ones were often lost.
const LATE_TX_MS: u64 = 5_500;

pub struct SlotScheduler {
    parity: TxParity,
    monitor: bool,
    armed_parity: Option<u64>,
    last_started: Option<u64>,
    last_received: Option<u64>,
    eligible_from: u64,
    tx_deferred: bool,
    late_tx: Option<u64>,
    last_transmitted: Option<u64>,
}

impl SlotScheduler {
    pub const fn new(parity: TxParity) -> Self {
        Self {
            parity,
            monitor: false,
            armed_parity: None,
            last_started: None,
            last_received: None,
            eligible_from: 0,
            tx_deferred: false,
            late_tx: None,
            last_transmitted: None,
        }
    }

    pub const fn monitoring(&self) -> bool {
        self.monitor
    }

    pub const fn armed(&self) -> bool {
        self.armed_parity.is_some()
    }

    pub const fn tx_parity(&self) -> TxParity {
        self.parity
    }

    pub fn set_tx_parity(&mut self, parity: TxParity) {
        self.parity = parity;
        if self.armed() {
            self.armed_parity = Some(self.next_tx_parity());
        }
        self.tx_deferred = false;
        self.late_tx = None;
    }

    /// An enable request during a slot takes effect at the next boundary.
    pub fn set_monitoring(&mut self, enabled: bool, utc_ms: u64) {
        if enabled && !self.monitor && !self.armed() {
            self.eligible_from = utc_ms / SLOT_MS + 1;
        }
        self.monitor = enabled;
    }

    pub fn arm(&mut self, utc_ms: u64) {
        if self.armed() {
            return;
        }
        self.eligible_from = utc_ms / SLOT_MS + 1;
        self.armed_parity = Some(self.next_tx_parity());
    }

    fn next_tx_parity(&self) -> u64 {
        match self.parity {
            TxParity::Even => 0,
            TxParity::Odd => 1,
            TxParity::FollowReceive => self
                .last_received
                .map_or(self.eligible_from % 2, |slot| 1 - slot % 2),
        }
    }

    pub fn disarm(&mut self) {
        self.armed_parity = None;
        self.tx_deferred = false;
        self.late_tx = None;
    }

    pub fn received(&mut self, slot: u64) {
        self.last_received = Some(slot);
    }

    pub fn reset_receive(&mut self) {
        self.last_received = None;
    }

    /// Transmit in the slot that is already running instead of waiting for the
    /// next one. True if this is one of our slots, still early enough, and
    /// nothing was sent in it; then a receive in progress has to be stopped.
    pub fn transmit_now(&mut self, utc_ms: u64) -> bool {
        let slot = utc_ms / SLOT_MS;
        let possible = self.armed_parity == Some(slot % 2)
            && utc_ms % SLOT_MS <= LATE_TX_MS
            && self.last_transmitted != Some(slot);
        if possible {
            self.late_tx = Some(slot);
        }
        possible
    }

    /// A receive/decode occupied the beginning of a transmit slot. Leave
    /// the rig idle before the next eligible TX boundary instead of starting
    /// another receive that could repeatedly starve transmission.
    pub fn note_missed_tx(&mut self, utc_ms: u64, have_tx_plan: bool) {
        let slot = utc_ms / SLOT_MS;
        if have_tx_plan && self.armed_parity == Some(slot % 2) && utc_ms % SLOT_MS > 100 {
            self.tx_deferred = true;
        }
    }

    /// Claim at most one action per slot. Call only when the hardware is idle.
    /// A delayed call skips that whole slot. These limits control when an
    /// action is dispatched and do not account for device startup latency.
    pub fn poll(&mut self, utc_ms: u64, have_tx_plan: bool) -> Option<Action> {
        let slot = utc_ms / SLOT_MS;
        let elapsed = utc_ms % SLOT_MS;
        // Stopping the receive takes a moment after the request.
        if self.late_tx.take() == Some(slot) && have_tx_plan && elapsed <= LATE_TX_MS + 300 {
            self.last_started = Some(slot);
            self.last_transmitted = Some(slot);
            self.tx_deferred = false;
            return Some(Action::Transmit { slot });
        }
        if slot < self.eligible_from || self.last_started.is_some_and(|last| slot <= last) {
            return None;
        }
        let action = if have_tx_plan && self.armed_parity == Some(slot % 2) {
            (elapsed <= 100).then_some(Action::Transmit { slot })
        } else if self.monitor && !(have_tx_plan && self.tx_deferred) {
            (elapsed <= 100).then_some(Action::Receive { slot })
        } else {
            None
        };
        if action.is_some() {
            self.last_started = Some(slot);
        }
        if matches!(action, Some(Action::Transmit { .. })) {
            self.last_transmitted = Some(slot);
            self.tx_deferred = false;
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, SLOT_MS, SlotScheduler, TxParity};

    #[test]
    fn receive_and_transmit_alternate_and_disarm_leaves_receive_running() {
        let mut s = SlotScheduler::new(TxParity::Even);
        s.set_monitoring(true, 1);
        s.arm(1);
        assert_eq!(s.poll(1, true), None);
        assert_eq!(s.poll(SLOT_MS, true), Some(Action::Receive { slot: 1 }));
        assert_eq!(s.poll(SLOT_MS + 20, true), None);
        assert_eq!(
            s.poll(2 * SLOT_MS, true),
            Some(Action::Transmit { slot: 2 })
        );
        s.disarm();
        assert_eq!(s.poll(3 * SLOT_MS, true), Some(Action::Receive { slot: 3 }));
        assert_eq!(s.poll(4 * SLOT_MS, true), Some(Action::Receive { slot: 4 }));
    }

    #[test]
    fn parity_change_preserves_the_current_slot_and_updates_armed_tx() {
        let mut s = SlotScheduler::new(TxParity::Even);
        s.set_monitoring(true, 1);
        s.arm(1);
        assert_eq!(s.poll(SLOT_MS, true), Some(Action::Receive { slot: 1 }));
        s.set_tx_parity(TxParity::Odd);
        assert_eq!(s.poll(SLOT_MS + 10, true), None);
        assert_eq!(s.poll(2 * SLOT_MS, true), Some(Action::Receive { slot: 2 }));
        assert_eq!(
            s.poll(3 * SLOT_MS, true),
            Some(Action::Transmit { slot: 3 })
        );
    }

    #[test]
    fn last_rx_sets_parity_and_missed_slot_is_skipped() {
        let mut s = SlotScheduler::new(TxParity::FollowReceive);
        s.received(2);
        s.arm(2 * SLOT_MS + 200);
        assert_eq!(s.poll(3 * SLOT_MS + 150, true), None);
        assert_eq!(s.poll(4 * SLOT_MS, true), None);
        assert_eq!(
            s.poll(5 * SLOT_MS, true),
            Some(Action::Transmit { slot: 5 })
        );
    }

    #[test]
    fn a_chosen_station_is_called_in_the_running_slot_once() {
        let mut s = SlotScheduler::new(TxParity::Even);
        s.set_monitoring(true, 1);
        assert_eq!(
            s.poll(2 * SLOT_MS, false),
            Some(Action::Receive { slot: 2 })
        );
        let now = 2 * SLOT_MS + 4_000;
        assert!(!s.transmit_now(now));
        s.arm(now);
        assert_eq!(s.poll(now, true), None);
        assert!(s.transmit_now(now));
        assert_eq!(s.poll(now + 120, true), Some(Action::Transmit { slot: 2 }));
        assert!(!s.transmit_now(now + 500));
        assert_eq!(s.poll(3 * SLOT_MS, true), Some(Action::Receive { slot: 3 }));
        // The other station's slot, and too late in our own one.
        assert!(!s.transmit_now(3 * SLOT_MS + 2_000));
        s.set_tx_parity(TxParity::Odd);
        assert!(!s.transmit_now(3 * SLOT_MS + 6_000));
        // A request that is not carried out in time is dropped.
        assert!(s.transmit_now(3 * SLOT_MS + 5_000));
        assert_eq!(s.poll(3 * SLOT_MS + 9_000, true), None);
        assert_eq!(s.poll(3 * SLOT_MS + 9_010, true), None);
    }

    #[test]
    fn a_late_decode_cannot_repeatedly_starve_the_next_tx() {
        let mut s = SlotScheduler::new(TxParity::Odd);
        s.set_monitoring(true, SLOT_MS);
        s.arm(SLOT_MS);
        assert_eq!(
            s.poll(2 * SLOT_MS, false),
            Some(Action::Receive { slot: 2 })
        );
        s.note_missed_tx(3 * SLOT_MS + 400, true);
        assert_eq!(s.poll(4 * SLOT_MS, true), None);
        assert_eq!(
            s.poll(5 * SLOT_MS, true),
            Some(Action::Transmit { slot: 5 })
        );
        assert_eq!(s.poll(6 * SLOT_MS, true), Some(Action::Receive { slot: 6 }));
    }
}
