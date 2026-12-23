// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The rule for speaker settings on a receiver with Dirac Live: no command that changes a speaker
//! setting is sent while a Dirac Live filter is active, or while the selected filter is not known.
//! The filter is known only on telnet, and not from a speaker preset change, a filter slot that
//! the driver selects, a telnet reconnect, lost changes of the state, a main zone power on after
//! the start or a command of the driver after the start that can turn the main zone on, until
//! the receiver has reported it again, see [`FilterMark`].
//!
//! A receiver changes its speaker settings only after a warning in its own menu while a filter is
//! active, but it takes some commands without one. After subwoofer off, a Denon AVC-A10H reports
//! all Dirac Live filter slots as empty and ignores a filter selection, until the receiver is
//! powered off and on again.
//!
//! [`changes_speakers`] of `speaker_text` decides which texts change a speaker setting. The simple
//! commands, the switches, the numbers and the text of `send_cmd` all ask it.

use crate::config_store::DeviceConfig;
use crate::entities::{NumberKind, SwitchKind, number, switch};
use crate::errors::ServiceError;
use crate::speaker_text::changes_speakers;
use denon_marantz::proto::DiracFilter;
use denon_marantz::{Avr, Brand, Query, State};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::time::Instant;

/// The reason of a command that is not sent while a filter is active.
pub const FILTER_ACTIVE: &str =
    "Speaker settings are not changed while a Dirac Live filter is active";

/// The reason of a command that is not sent while the receiver has not reported its filter.
pub const FILTER_NOT_KNOWN: &str =
    "Speaker settings are not changed while the Dirac Live filter is not known yet";

/// `reason` is one of the reasons of [`check`]. The command log has it at info.
pub fn is_reason(reason: &str) -> bool {
    reason == FILTER_ACTIVE || reason == FILTER_NOT_KNOWN
}

/// Tells that the Dirac Live filter in the state can be old. Each speaker preset has its own
/// filter, and the receiver does not report the filter after a speaker preset change. The state
/// can also have missed a change while telnet was down, when changes of the state were lost or
/// while the receiver was in standby.
/// After a command of the driver that selects a filter slot, the state has the filter of before
/// until the receiver reports the slot. After a command of the driver that can turn the main
/// zone on, the state has the filter from before the standby, and the receiver reports the zone
/// only a moment later. The mark is set at these points, and it is taken away by an answer to a
/// filter query that was asked after the last of them.
#[derive(Debug)]
pub struct FilterMark {
    /// The number of times that the mark was set.
    set: AtomicU64,
    /// The value of `set` that the last answer is good for.
    answered: AtomicU64,
    /// The time of the last set, in ms since `base`.
    at: AtomicU64,
    /// When the mark was made.
    base: Instant,
}

impl Default for FilterMark {
    fn default() -> Self {
        Self {
            set: AtomicU64::new(0),
            answered: AtomicU64::new(0),
            at: AtomicU64::new(0),
            base: Instant::now(),
        }
    }
}

impl FilterMark {
    /// The time since `base` in ms.
    fn now_ms(&self) -> u64 {
        u64::try_from(self.base.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// The filter in the state can be old from this point on.
    pub fn set(&self) {
        self.at.store(self.now_ms(), Ordering::Relaxed);
        self.set.fetch_add(1, Ordering::Relaxed);
    }

    /// The time until the mark is `wait` old, or `None` if it is that old or not set. The
    /// receiver needs time after a speaker preset change or a filter slot select: a filter query
    /// that is written sooner can get the filter from before.
    pub fn settles_in(&self, wait: Duration) -> Option<Duration> {
        if !self.is_set() {
            return None;
        }
        let age = self
            .now_ms()
            .saturating_sub(self.at.load(Ordering::Relaxed));
        // One more ms: the time of the set is rounded down.
        (wait + Duration::from_millis(1))
            .checked_sub(Duration::from_millis(age))
            .filter(|left| !left.is_zero())
    }

    /// The filter in the state can be old.
    pub fn is_set(&self) -> bool {
        self.set.load(Ordering::Relaxed) != self.answered.load(Ordering::Relaxed)
    }

    /// Set the mark around a command that selects a speaker preset or a filter slot, or that can
    /// turn the main zone on: now, and once more when the returned value is dropped after the
    /// send. The first one is for a command that comes before the receiver reports the preset,
    /// the slot or the zone. The second one is for a filter query that was written before the
    /// command: its answer does not take the mark away.
    #[must_use = "the mark is set again when the value is dropped: keep it until the send ends"]
    pub fn around(&self) -> Around<'_> {
        self.set();
        Around(self)
    }

    /// The value for [`Self::answered`]. Take it before the filter query is written.
    pub fn asked(&self) -> u64 {
        self.set.load(Ordering::Relaxed)
    }

    /// The receiver answered a filter query. `asked`: the value of [`Self::asked`] from before
    /// the query. The mark stays if it was set after that point.
    pub fn answered(&self, asked: u64) {
        self.answered.fetch_max(asked, Ordering::Relaxed);
    }

    /// Take the mark away, for a connection that reads the filter at its start.
    pub fn clear(&self) {
        self.answered
            .store(self.set.load(Ordering::Relaxed), Ordering::Relaxed);
    }
}

/// Sets its [`FilterMark`] when it is dropped, see [`FilterMark::around`].
#[derive(Debug)]
pub struct Around<'a>(&'a FilterMark);

impl Drop for Around<'_> {
    fn drop(&mut self) {
        self.0.set();
    }
}

/// The text of a command selects a speaker preset, for example `SPPR 2` or the `SPPR 1/2` of
/// the command table.
pub fn selects_preset(text: &str) -> bool {
    let text = text.trim_ascii();
    text.get(..4)
        .is_some_and(|name| name.eq_ignore_ascii_case("SPPR"))
        && !text.ends_with('?')
}

/// The text of a command selects a Dirac Live filter slot, for example `PSDIRAC 2`. Spaces and
/// the case do not count. `PSDIRAC OFF` and the query `PSDIRAC ?` select no slot. Every other
/// text of the setting counts, so a value that is not known is on the safe side.
pub fn selects_filter_slot(text: &str) -> bool {
    let mut text = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .map(|byte| byte.to_ascii_uppercase());
    "PSDIRAC".bytes().all(|byte| text.next() == Some(byte))
        && !text.clone().eq("OFF".bytes())
        && !text.eq("?".bytes())
}

/// The text of a command can turn the main zone on: it starts with `PWON` or `ZMON`. Spaces and
/// the case do not count. Power off, a query and the power commands of zone 2 and zone 3 do not
/// turn it on.
pub fn turns_main_on(text: &str) -> bool {
    let text = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .map(|byte| byte.to_ascii_uppercase());
    ["PWON", "ZMON"].into_iter().any(|name| {
        let mut text = text.clone();
        name.bytes().all(|byte| text.next() == Some(byte))
    })
}

/// What [`check`] does for a receiver, see [`rule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// The receiver has no Dirac Live: every command is sent.
    Free,
    /// The receiver has Dirac Live and reports its filter on telnet: the state decides.
    Filter,
    /// The receiver has Dirac Live, and it has no open telnet connection, as in HTTP mode, or
    /// `mark` is set: the filter is not reported, or a filter in the state can be old. No command
    /// is sent.
    NoReports,
}

/// The receiver has Dirac Live: the setup stored it or the receiver lists it.
pub fn has_dirac(cfg: &DeviceConfig, avr: &Avr) -> bool {
    cfg.has_dirac() || avr.info().dirac_live
}

/// The [`Rule`] of a receiver.
pub fn rule(cfg: &DeviceConfig, avr: &Avr, mark: &FilterMark) -> Rule {
    if !has_dirac(cfg, avr) {
        Rule::Free
    } else if avr.is_telnet_connected() && !mark.is_set() {
        Rule::Filter
    } else {
        Rule::NoReports
    }
}

/// Refuse a command that changes a speaker setting, for a receiver in `state` with the rule
/// `rule`. A receiver with Dirac Live gets the command only after it reported that no filter is
/// selected.
pub fn check(rule: Rule, state: &State) -> Result<(), ServiceError> {
    match (rule, state.device().dirac_filter) {
        (Rule::Free, _) | (Rule::Filter, Some(DiracFilter::Off)) => Ok(()),
        (Rule::Filter, Some(_)) => Err(ServiceError::Blocked(FILTER_ACTIVE.into())),
        (Rule::Filter, None) | (Rule::NoReports, _) => {
            Err(ServiceError::Blocked(FILTER_NOT_KNOWN.into()))
        }
    }
}

/// [`check`] with the state of the receiver.
pub fn allowed(avr: &Avr, cfg: &DeviceConfig, mark: &FilterMark) -> Result<(), ServiceError> {
    let rule = rule(cfg, avr, mark);
    avr.with_state(|state| check(rule, state))
}

/// The setting of `query` gets `value`, as a text for [`changes_speakers`]. Both brands have the
/// same query texts for the speaker settings.
fn setting_changes_speakers(query: Query, value: &str) -> bool {
    query
        .text(Brand::Denon)
        .is_some_and(|text| changes_speakers(text.trim_end_matches('?'), value))
}

/// The switch is one of a speaker setting: on or off changes it.
pub fn switch_of_speakers(kind: SwitchKind) -> bool {
    switch_changes_speakers(kind, true) || switch_changes_speakers(kind, false)
}

/// A switch that goes on or off changes a speaker setting.
pub fn switch_changes_speakers(kind: SwitchKind, on: bool) -> bool {
    setting_changes_speakers(switch::query(kind), if on { "ON" } else { "OFF" })
}

/// A change of a number changes a speaker setting.
pub fn number_changes_speakers(kind: NumberKind) -> bool {
    setting_changes_speakers(number::query(kind), "UP")
}

#[cfg(test)]
mod tests {
    use super::*;
    use strum::VariantArray;

    /// A state from telnet lines.
    fn state(lines: &[&str]) -> State {
        use denon_marantz::proto::telnet::Message;
        let mut state = State::new(true);
        for line in lines {
            let message = Message::parse(line).unwrap_or_else(|| panic!("not a message: {line}"));
            state.apply_message(&message);
        }
        state
    }

    fn refused(reason: &str) -> Result<(), ServiceError> {
        Err(ServiceError::Blocked(reason.into()))
    }

    #[test]
    fn a_receiver_with_dirac_needs_a_filter_that_is_known_to_be_off() {
        let check = |lines: &[&str]| check(Rule::Filter, &state(lines));
        assert_eq!(refused(FILTER_NOT_KNOWN), check(&[]));
        for line in ["PSDIRAC 1", "PSDIRAC 2", "PSDIRAC 3"] {
            assert_eq!(refused(FILTER_ACTIVE), check(&[line]), "{line}");
        }
        assert_eq!(Ok(()), check(&["PSDIRAC OFF"]));
        // The last report counts.
        assert_eq!(refused(FILTER_ACTIVE), check(&["PSDIRAC OFF", "PSDIRAC 3"]));
        // The filter slots do not count.
        let slots = ["OPDLSSL1IMP ON", "OPDLSSL1TYP ART", "PSDIRAC OFF"];
        assert_eq!(Ok(()), check(&slots));
    }

    #[test]
    fn a_receiver_with_dirac_that_does_not_report_its_filter_gets_no_command() {
        for lines in [&[][..], &["PSDIRAC OFF"], &["PSDIRAC 2"]] {
            assert_eq!(
                refused(FILTER_NOT_KNOWN),
                check(Rule::NoReports, &state(lines)),
                "{lines:?}"
            );
        }
    }

    #[test]
    fn a_receiver_without_dirac_gets_every_command() {
        for lines in [&[][..], &["PSDIRAC 2"], &["OPDLSSL1IMP ON"]] {
            assert_eq!(Ok(()), check(Rule::Free, &state(lines)), "{lines:?}");
        }
    }

    #[test]
    fn a_refusal_answers_ok_and_is_a_reason_of_the_rule() {
        for reason in [FILTER_ACTIVE, FILTER_NOT_KNOWN] {
            assert!(refused(reason).is_err_and(|e| e.answers_ok()));
            assert!(is_reason(reason));
        }
        assert!(!is_reason("The state of the switch is not known"));
    }

    #[test]
    fn the_mark_stays_until_an_answer_to_a_query_from_after_it() {
        let mark = FilterMark::default();
        assert!(!mark.is_set());
        mark.set();
        assert!(mark.is_set());
        // A query from before the next mark.
        let asked = mark.asked();
        mark.set();
        mark.answered(asked);
        assert!(mark.is_set());
        mark.answered(mark.asked());
        assert!(!mark.is_set());
        // An older answer that comes late does not set it again.
        mark.answered(asked);
        assert!(!mark.is_set());
        mark.set();
        mark.clear();
        assert!(!mark.is_set());
        // A mark that was just set is not old enough for a filter query.
        mark.set();
        let left = mark.settles_in(Duration::from_secs(60)).expect("young");
        assert!(left > Duration::from_secs(59), "{left:?}");
        mark.clear();
        assert_eq!(None, mark.settles_in(Duration::from_secs(60)));
        // A query from during a preset command.
        let around = mark.around();
        let asked = mark.asked();
        assert!(mark.is_set());
        drop(around);
        mark.answered(asked);
        assert!(mark.is_set());
    }

    #[test]
    fn the_texts_that_select_a_speaker_preset_are_found() {
        for text in ["SPPR 1", "SPPR 2", " sppr 2 ", "SPPR 1/2"] {
            assert!(selects_preset(text), "{text}");
        }
        for text in ["SPPR ?", "SPPR?", "SPP", "PSDIRAC 1", "", "PSSWR OFF"] {
            assert!(!selects_preset(text), "{text}");
        }
    }

    #[test]
    fn the_texts_that_select_a_filter_slot_are_found() {
        for text in [
            "PSDIRAC 1",
            "PSDIRAC 2",
            "PSDIRAC 3",
            " psdirac 2 ",
            "PSDIRAC3",
            // A value that is not known counts.
            "PSDIRAC 4",
            "PSDIRAC",
            "PSDIRAC OFF?",
            "PSDIRAC 1?",
        ] {
            assert!(selects_filter_slot(text), "{text}");
        }
        for text in [
            "PSDIRAC OFF",
            "psdirac off",
            "PSDIRACOFF",
            "PSDIRAC ?",
            "PSDIRAC?",
            " psdirac ? ",
            "PSDIRA",
            "PSDIL 1",
            "SPPR 2",
            "OPDLS ?",
            "",
        ] {
            assert!(!selects_filter_slot(text), "{text}");
        }
    }

    #[test]
    fn the_texts_that_can_turn_the_main_zone_on_are_found() {
        for text in [
            "PWON", "ZMON", " zmon ", "pw on", "ZM ON", "Zm\tOn", "ZMON1",
        ] {
            assert!(turns_main_on(text), "{text}");
        }
        for text in [
            "PWSTANDBY",
            "ZMOFF",
            "PW?",
            "ZM?",
            "PW ?",
            "Z2ON",
            "Z3ON",
            "z2 on",
            "Z2OFF",
            "PWO",
            "ZM",
            "ZMFAVORITE1",
            "ZMO FF",
            "XZMON",
            "SIZMON",
            "",
        ] {
            assert!(!turns_main_on(text), "{text}");
        }
    }

    #[test]
    fn the_switches_and_numbers_of_the_speaker_settings_are_found() {
        let switches: Vec<(SwitchKind, bool)> = SwitchKind::VARIANTS
            .iter()
            .flat_map(|&kind| [(kind, true), (kind, false)])
            .filter(|&(kind, on)| switch_changes_speakers(kind, on))
            .collect();
        assert_eq!(
            vec![
                (SwitchKind::Subwoofer, false),
                (SwitchKind::SubwooferLevelAdjust, true),
                (SwitchKind::SubwooferLevelAdjust, false),
                (SwitchKind::DialogLevelAdjust, true),
                (SwitchKind::DialogLevelAdjust, false),
                (SwitchKind::FrontHeight, true),
                (SwitchKind::FrontHeight, false),
            ],
            switches
        );
        let numbers: Vec<NumberKind> = NumberKind::VARIANTS
            .iter()
            .copied()
            .filter(|&kind| number_changes_speakers(kind))
            .collect();
        assert_eq!(
            vec![
                NumberKind::Subwoofer1Level,
                NumberKind::Subwoofer2Level,
                NumberKind::Subwoofer3Level,
                NumberKind::Subwoofer4Level,
                NumberKind::DialogLevel,
                NumberKind::CenterLevel,
                NumberKind::BassSync,
            ],
            numbers
        );
    }
}
