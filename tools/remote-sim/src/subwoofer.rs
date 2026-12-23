// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The rules that protect the Dirac Live filters of the receiver. A receiver changes its speaker
//! settings only after a warning in its own menu while a filter is active, but it takes some
//! commands without one. After subwoofer off, a Denon AVC-A10H reports all Dirac Live filter slots
//! as empty and ignores a filter selection, until the receiver is powered off and on again.
//!
//! - The tool sends no command that turns the subwoofers off while a Dirac Live slot of the
//!   receiver holds a filter, or while the slots are not known. This rule is stricter than the rule
//!   of the driver: the tool turns the filter off and then sends every command, which is the order
//!   after which the receiver reported its slots as empty.
//! - The tool sends no command that changes a speaker setting (`changes_speaker_setting` of the
//!   library, the list of the driver) while a filter is active, or while the selected filter is not
//!   known.
//!
//! The second connection reads the slots and the filter from the receiver right before the
//! command: the rules do not use what the driver shows.

use crate::oracle;
use denon_marantz::proto::telnet::changes_speaker_setting;
use denon_marantz::proto::{DiracFilter, DiracSlot};
use denon_marantz::{Ask, Avr, Query};

/// Reason of [`reason`]: a slot holds a filter.
pub const HAS_FILTER: &str = "a Dirac Live slot of the receiver holds a filter";

/// Reason of [`reason`]: the receiver has Dirac Live and did not report all slots.
pub const NOT_KNOWN: &str = "the Dirac Live slots of the receiver are not known";

/// The receiver reported the slot as empty: no filter is in it, and it has no kind or the kind
/// `NSA`.
fn known_empty(slot: &DiracSlot) -> bool {
    slot.imported == Some(false) && !has_kind(slot)
}

/// The slot has a kind of filter, for example `ART`. An empty slot has the kind `NSA`.
fn has_kind(slot: &DiracSlot) -> bool {
    slot.kind
        .as_deref()
        .is_some_and(|kind| !kind.eq_ignore_ascii_case("NSA"))
}

/// Why no command that turns the subwoofers off may be sent, or `None` if it may. `dirac`: the
/// receiver has Dirac Live. `read`: the receiver answered the query of the slots now, so `slots`
/// are its values. A receiver with Dirac Live gets the command only when it reported every slot
/// as empty now. A receiver without Dirac Live gets it unless a slot reports a filter.
pub fn reason(dirac: bool, read: bool, slots: &[DiracSlot; 3]) -> Option<&'static str> {
    let filter = slots
        .iter()
        .any(|slot| slot.imported == Some(true) || has_kind(slot));
    if !dirac {
        return filter.then_some(HAS_FILTER);
    }
    if !read {
        Some(NOT_KNOWN)
    } else if slots.iter().all(known_empty) {
        None
    } else if filter {
        Some(HAS_FILTER)
    } else {
        Some(NOT_KNOWN)
    }
}

/// [`reason`] for the receiver of the second connection `avr`. A receiver with Dirac Live is asked
/// for its slots now, with `OPDLS ?`. An answer that came late counts as no answer.
pub async fn keep_on(avr: &Avr) -> Option<&'static str> {
    let dirac = avr.info().dirac_live;
    let read = dirac
        && oracle::ask_wait(avr, &[Ask::Query(Query::DiracSlots)], oracle::ANSWER_LIMIT)
            .await
            .is_ok_and(|asked| asked.unanswered.is_empty() && !asked.late);
    avr.with_state(|state| reason(dirac, read, &state.device().dirac_slots))
}

/// Reason of [`filter_reason`]: a filter is active.
pub const FILTER_ACTIVE: &str = "a Dirac Live filter of the receiver is active";

/// Reason of [`filter_reason`]: the receiver has Dirac Live and did not report its filter.
pub const FILTER_NOT_KNOWN: &str = "the Dirac Live filter of the receiver is not known";

/// Why no command that changes a speaker setting may be sent, or `None` if it may. `dirac`: the
/// receiver has Dirac Live. `read`: the receiver answered the query of the filter now, so
/// `filter` is its value. A receiver with Dirac Live gets the command only when it reported now
/// that no filter is selected. A receiver without Dirac Live gets it.
pub fn filter_reason(dirac: bool, read: bool, filter: Option<DiracFilter>) -> Option<&'static str> {
    if !dirac {
        return None;
    }
    match filter {
        Some(DiracFilter::Off) if read => None,
        Some(_) if read => Some(FILTER_ACTIVE),
        _ => Some(FILTER_NOT_KNOWN),
    }
}

/// [`filter_reason`] for the receiver of the second connection `avr`. A receiver with Dirac Live
/// is asked for its filter now, with `PSDIRAC ?`. An answer that came late counts as no answer.
pub async fn keep_speakers(avr: &Avr) -> Option<&'static str> {
    let dirac = avr.info().dirac_live;
    let read = dirac
        && oracle::ask_wait(avr, &[Ask::Query(Query::DiracFilter)], oracle::ANSWER_LIMIT)
            .await
            .is_ok_and(|asked| asked.unanswered.is_empty() && !asked.late);
    avr.with_state(|state| filter_reason(dirac, read, state.device().dirac_filter))
}

/// Why the line `line` for the receiver must not be sent now, or `None` if it may: a line that
/// turns the subwoofers off must pass [`keep_on`], and a line that changes a speaker setting must
/// pass [`keep_speakers`]. The receiver is asked only for such a line.
pub async fn line_stop(avr: &Avr, line: &str) -> Option<&'static str> {
    if turns_off(line)
        && let Some(why) = keep_on(avr).await
    {
        return Some(why);
    }
    if changes_speaker_setting(line) {
        return keep_speakers(avr).await;
    }
    None
}

/// What a simple command does to the on and off setting of the subwoofers. The order is the
/// order of the risk: [`Change::Off`] is the highest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Change {
    /// It turns them on.
    On,
    /// It turns them on when they are off, else off.
    Toggle,
    /// It turns them off.
    Off,
}

/// The [`Change`] of the simple command `name` with the text `text` of the command table: of the
/// name `SUBWOOFER_ON`, `SUBWOOFER_OFF` or `SUBWOOFER_TOGGLE`, and of a text that sets `PSSWR` or
/// `CVSW` to `ON`, `OFF` or `ON/OFF`. When the two differ, the higher one counts: another command
/// file can give a name another text. `None` for a command that does not change the setting.
pub fn change(name: &str, text: &str) -> Option<Change> {
    let of_name = match name {
        "SUBWOOFER_ON" => Some(Change::On),
        "SUBWOOFER_OFF" => Some(Change::Off),
        "SUBWOOFER_TOGGLE" => Some(Change::Toggle),
        _ => None,
    };
    of_name.max(change_of_line(text))
}

/// The [`Change`] of a line for the receiver, in upper or lower case and with any spaces.
fn change_of_line(line: &str) -> Option<Change> {
    let is = |wanted: &str| {
        line.bytes()
            .filter(|byte| *byte != b' ')
            .map(|byte| byte.to_ascii_uppercase())
            .eq(wanted.bytes())
    };
    if is("PSSWROFF") || is("CVSWOFF") {
        Some(Change::Off)
    } else if is("PSSWRON/OFF") || is("CVSWON/OFF") {
        Some(Change::Toggle)
    } else if is("PSSWRON") || is("CVSWON") {
        Some(Change::On)
    } else {
        None
    }
}

/// The saved line turns the subwoofers off when it is sent.
pub fn turns_off(line: &str) -> bool {
    change_of_line(line) == Some(Change::Off)
}

/// The saved lines have the subwoofers on.
pub fn saved_on(lines: &[String]) -> bool {
    lines
        .iter()
        .any(|line| change_of_line(line) == Some(Change::On))
}

/// Why the sweep of the simple commands does not send a command with the change `change`, or
/// `None` if it sends it. `keep_on` is the reason of [`keep_on`]. With a reason, off and toggle
/// are never sent. On is sent only when the saved settings have the subwoofers on (`saved_on`):
/// else the set back would have to turn them off.
pub fn left_out(change: Change, keep_on: Option<&'static str>, saved_on: bool) -> Option<String> {
    let why = keep_on?;
    match change {
        Change::Off | Change::Toggle => Some(why.to_owned()),
        Change::On if saved_on => None,
        Change::On => Some(format!(
            "the subwoofers were not saved as on, and they could not be turned off again: {why}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(imported: Option<bool>, kind: Option<&str>) -> DiracSlot {
        DiracSlot {
            name: None,
            imported,
            kind: kind.map(str::to_owned),
        }
    }

    fn empty() -> DiracSlot {
        slot(Some(false), Some("NSA"))
    }

    #[test]
    fn subwoofer_off_needs_slots_that_are_known_to_be_empty() {
        let all_empty = [empty(), empty(), empty()];
        assert_eq!(reason(true, true, &all_empty), None);
        // The kind line is not needed.
        let no_kind = [slot(Some(false), None), empty(), empty()];
        assert_eq!(reason(true, true, &no_kind), None);
        // The slots were not read now: older values do not count.
        assert_eq!(reason(true, false, &all_empty), Some(NOT_KNOWN));
        // Nothing reported, or one slot not reported.
        let unknown = <[DiracSlot; 3]>::default();
        assert_eq!(reason(true, true, &unknown), Some(NOT_KNOWN));
        let one_unknown = [empty(), DiracSlot::default(), empty()];
        assert_eq!(reason(true, true, &one_unknown), Some(NOT_KNOWN));
        // A filter in one slot.
        let filter = [empty(), slot(Some(true), Some("ART")), empty()];
        assert_eq!(reason(true, true, &filter), Some(HAS_FILTER));
        let kind_only = [empty(), slot(Some(false), Some("BC")), empty()];
        assert_eq!(reason(true, true, &kind_only), Some(HAS_FILTER));
    }

    #[test]
    fn a_receiver_without_dirac_is_stopped_only_by_a_reported_filter() {
        let unknown = <[DiracSlot; 3]>::default();
        assert_eq!(reason(false, false, &unknown), None);
        let filter = [empty(), slot(Some(true), None), empty()];
        assert_eq!(reason(false, false, &filter), Some(HAS_FILTER));
    }

    #[test]
    fn a_speaker_setting_needs_a_filter_that_is_known_to_be_off_now() {
        assert_eq!(filter_reason(true, true, Some(DiracFilter::Off)), None);
        for filter in [DiracFilter::Slot1, DiracFilter::Slot2, DiracFilter::Slot3] {
            assert_eq!(filter_reason(true, true, Some(filter)), Some(FILTER_ACTIVE));
            // Not read now: the older value does not count.
            assert_eq!(
                filter_reason(true, false, Some(filter)),
                Some(FILTER_NOT_KNOWN)
            );
        }
        assert_eq!(
            filter_reason(true, false, Some(DiracFilter::Off)),
            Some(FILTER_NOT_KNOWN)
        );
        assert_eq!(filter_reason(true, true, None), Some(FILTER_NOT_KNOWN));
        // A receiver without Dirac Live gets every command.
        assert_eq!(filter_reason(false, false, None), None);
        assert_eq!(filter_reason(false, false, Some(DiracFilter::Slot1)), None);
    }

    /// The commands of the sweep that need [`keep_speakers`] are the ones that the driver checks:
    /// both use `speaker_text` and the rule of the library. The sweep has commands of every setting
    /// of the rule. The speaker presets, subwoofer on, the effect speaker selection and the tactile
    /// channel are not among them.
    #[test]
    fn the_sweep_checks_the_commands_that_change_a_speaker_setting() {
        use crate::speaker_text::table_text_changes_speakers;
        let table = include_str!("../../../resources/commands.tsv");
        let checked: Vec<&str> = table
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('\t');
                let name = parts.next()?;
                Some((name, parts.nth(2)?))
            })
            .filter(|(_, text)| table_text_changes_speakers(text))
            .map(|(name, _)| name)
            .collect();
        for name in [
            "SUBWOOFER_OFF",
            "SUBWOOFER_TOGGLE",
            "SUBWOOFER_LEVEL_ADJUST_ON",
            "SUBWOOFER1_LEVEL_UP",
            "SUB1_UP",
            "FRONT_LEFT_UP",
            "CHANNEL_VOLUMES_RESET",
            "FRONT_HEIGHT_ON",
            "SURROUND_BACK_MODE_OFF",
            "BASS_SYNC_UP",
            "DIALOG_LEVEL_UP",
            "DIALOG_LEVEL_ADJUST_TOGGLE",
        ] {
            assert!(checked.contains(&name), "{name}");
        }
        for name in [
            "SUBWOOFER_ON",
            "SPEAKER_PRESET_1",
            "SPEAKER_PRESET_TOGGLE",
            "EFFECT_SPEAKER_SELECTION_OFF",
            "TACTILE_CHANNEL_ON",
            "TACTILE_CHANNEL_TOGGLE",
            "TACTILE_CHANNEL_LEVEL_UP",
        ] {
            assert!(!checked.contains(&name), "{name}");
        }
        assert_eq!(checked.len(), 96);
    }

    #[test]
    fn the_commands_of_the_subwoofer_setting_are_found() {
        assert_eq!(change("SUBWOOFER_OFF", "PSSWR OFF"), Some(Change::Off));
        assert_eq!(change("SUBWOOFER_ON", "PSSWR ON"), Some(Change::On));
        assert_eq!(
            change("SUBWOOFER_TOGGLE", "PSSWR ON/OFF"),
            Some(Change::Toggle)
        );
        // Another command file: the name or the text is enough, and the higher risk counts.
        assert_eq!(change("OTHER", "CVSW OFF"), Some(Change::Off));
        assert_eq!(change("OTHER", "psswr  off"), Some(Change::Off));
        assert_eq!(change("SUBWOOFER_OFF", "MNINF"), Some(Change::Off));
        assert_eq!(change("SUBWOOFER_ON", "PSSWR OFF"), Some(Change::Off));
        // The levels and the level adjust are other settings.
        for (name, text) in [
            ("SUB1_DOWN", "CVSW DOWN"),
            ("SUBWOOFER1_LEVEL_UP", "PSSWL UP"),
            ("SUBWOOFER_LEVEL_ADJUST_OFF", "PSSWL OFF"),
            ("IMAX_SUBWOOFER_OFF", "PSIMAXSWM OFF"),
        ] {
            assert_eq!(change(name, text), None, "{name}");
        }
    }

    #[test]
    fn the_sweep_leaves_out_off_and_toggle_while_the_rule_holds() {
        for why in [HAS_FILTER, NOT_KNOWN] {
            for saved_on in [true, false] {
                for change in [Change::Off, Change::Toggle] {
                    assert_eq!(left_out(change, Some(why), saved_on), Some(why.to_owned()));
                }
            }
            assert_eq!(left_out(Change::On, Some(why), true), None);
            assert!(left_out(Change::On, Some(why), false).is_some_and(|text| text.ends_with(why)));
        }
        for change in [Change::On, Change::Off, Change::Toggle] {
            assert_eq!(left_out(change, None, false), None);
        }
    }

    /// The sweep sends the commands that [`left_out`] does not name: with filters in the slots,
    /// the list has no command that can turn the subwoofers off.
    #[test]
    fn the_sweep_list_has_no_subwoofer_off_while_a_slot_holds_a_filter() {
        let table = include_str!("../../../resources/commands.tsv");
        let sent = |keep_on, saved_on| -> Vec<&str> {
            table
                .lines()
                .filter_map(|line| {
                    let mut parts = line.split('\t');
                    let name = parts.next()?;
                    Some((name, parts.nth(2)?))
                })
                .filter(|(name, _)| name.starts_with("SUBWOOFER_") && !name.contains("LEVEL"))
                .filter(|(name, text)| {
                    change(name, text).is_none_or(|c| left_out(c, keep_on, saved_on).is_none())
                })
                .map(|(name, _)| name)
                .collect()
        };
        assert_eq!(sent(Some(HAS_FILTER), true), ["SUBWOOFER_ON"]);
        assert!(sent(Some(NOT_KNOWN), false).is_empty());
        assert_eq!(
            sent(None, false),
            ["SUBWOOFER_ON", "SUBWOOFER_OFF", "SUBWOOFER_TOGGLE"]
        );
    }

    #[test]
    fn a_saved_line_that_turns_the_subwoofer_off_is_found() {
        assert!(turns_off("PSSWR OFF"));
        assert!(turns_off("CVSW OFF"));
        assert!(!turns_off("PSSWR ON"));
        assert!(!turns_off("CVSW 50"));
        assert!(!turns_off("PSSWL OFF"));
        let lines =
            |list: &[&str]| -> Vec<String> { list.iter().map(|l| (*l).to_owned()).collect() };
        assert!(saved_on(&lines(&["SITV", "PSSWR ON"])));
        assert!(saved_on(&lines(&["CVSW ON", "CVSW 50"])));
        assert!(!saved_on(&lines(&["PSSWR OFF", "CVSW 50"])));
        assert!(!saved_on(&lines(&[])));
    }
}
