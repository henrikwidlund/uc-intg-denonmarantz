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
//! The library decides which commands change a speaker setting (`changes_speaker_setting` of
//! `denon_marantz::proto::telnet` for a text, and the method of `Command` with the same name).
//! The simple commands, the switches, the numbers and the text of `send_cmd` all ask it.

use crate::config_store::DeviceConfig;
use crate::entities::{NumberKind, SwitchKind};
use crate::errors::ServiceError;
use denon_marantz::proto::{DiracFilter, SoundSettingValue, SoundStep};
use denon_marantz::{Avr, Command, State};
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

/// The sound setting that a switch sets to `on`. `None`: the switch sets no sound setting, so it
/// changes no speaker setting.
const fn switch_setting(kind: SwitchKind, on: bool) -> Option<SoundSettingValue> {
    use SoundSettingValue as V;
    Some(match kind {
        SwitchKind::ToneControl
        | SwitchKind::DynamicEq
        | SwitchKind::Trigger1
        | SwitchKind::Trigger2
        | SwitchKind::Trigger3
        | SwitchKind::BluetoothTransmitter
        | SwitchKind::AudysseyLfc => return None,
        SwitchKind::Subwoofer => V::Subwoofer(on),
        SwitchKind::SubwooferLevelAdjust => V::SubwooferLevelAdjust(on),
        SwitchKind::CinemaEq => V::CinemaEq(on),
        SwitchKind::LoudnessManagement => V::LoudnessManagement(on),
        SwitchKind::SpeakerVirtualizer => V::SpeakerVirtualizer(on),
        SwitchKind::NeuralX => V::NeuralX(on),
        SwitchKind::CenterSpread => V::CenterSpread(on),
        SwitchKind::GraphicEq => V::GraphicEq(on),
        SwitchKind::HeadphoneEq => V::HeadphoneEq(on),
        SwitchKind::DialogLevelAdjust => V::DialogLevelAdjust(on),
        SwitchKind::FrontHeight => V::FrontHeight(on),
        SwitchKind::AutoFlagDetect => V::AutoFlagDetect(on),
        SwitchKind::TactileTransducer => V::TactileTransducer(on),
        SwitchKind::ImaxSubwooferMode => V::ImaxSubwooferMode(on),
    })
}

/// The sound setting that a number steps. `None`: the number sets no sound setting, so it
/// changes no speaker setting.
const fn number_step(kind: NumberKind) -> Option<SoundStep> {
    Some(match kind {
        NumberKind::Bass | NumberKind::Treble => return None,
        NumberKind::Subwoofer1Level => SoundStep::SubwooferLevel(1),
        NumberKind::Subwoofer2Level => SoundStep::SubwooferLevel(2),
        NumberKind::Subwoofer3Level => SoundStep::SubwooferLevel(3),
        NumberKind::Subwoofer4Level => SoundStep::SubwooferLevel(4),
        NumberKind::DialogLevel => SoundStep::DialogLevel,
        NumberKind::CenterLevel => SoundStep::CenterLevel,
        NumberKind::DialogControl => SoundStep::DialogControl,
        NumberKind::LfeLevel => SoundStep::LfeLevel,
        NumberKind::BassSync => SoundStep::BassSync,
        NumberKind::AudioDelay => SoundStep::AudioDelay,
    })
}

/// The switch is one of a speaker setting: on or off changes it.
pub fn switch_of_speakers(kind: SwitchKind) -> bool {
    switch_changes_speakers(kind, true) || switch_changes_speakers(kind, false)
}

/// A switch that goes on or off changes a speaker setting.
pub fn switch_changes_speakers(kind: SwitchKind, on: bool) -> bool {
    switch_setting(kind, on)
        .is_some_and(|value| Command::SetSoundSetting(value).changes_speaker_setting())
}

/// A change of a number changes a speaker setting. A step and a new value give the same answer.
pub fn number_changes_speakers(kind: NumberKind) -> bool {
    number_step(kind).is_some_and(|step| {
        Command::SetSoundSetting(SoundSettingValue::StepUp(step)).changes_speaker_setting()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::{number, switch};
    use denon_marantz::proto::telnet::changes_speaker_setting;
    use denon_marantz::{Brand, Query};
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
        // The text rule of the library gives the same answer for the query name of the setting
        // with a value after it.
        let text = |query: Query, value: &str| {
            query.text(Brand::Denon).is_some_and(|name| {
                changes_speaker_setting(&[name.trim_end_matches('?'), value].concat())
            })
        };
        for &kind in SwitchKind::VARIANTS {
            for (on, value) in [(true, "ON"), (false, "OFF")] {
                assert_eq!(
                    text(switch::query(kind), value),
                    switch_changes_speakers(kind, on),
                    "{kind:?} {value}"
                );
            }
        }
        for &kind in NumberKind::VARIANTS {
            for value in ["UP", "DOWN", "50"] {
                assert_eq!(
                    text(number::query(kind), value),
                    number_changes_speakers(kind),
                    "{kind:?} {value}"
                );
            }
        }
    }
}
