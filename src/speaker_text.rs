// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tells which texts for a receiver change a speaker setting. A receiver with an active Dirac
//! Live filter must not get them, see `entities::speakers`. The driver and `tools/remote-sim`
//! both build this file, so it uses nothing of the driver.

/// A text that changes a speaker setting starts with one of these, without spaces and in upper
/// case: the channel levels (`CV`), the subwoofer levels and their level adjust (`PSSWL`), the
/// center level (`PSCLV`), front height (`PSFH:`), the surround back mode (`PSSB:`), bass sync
/// (`PSBSC`), the dialog level and its level adjust (`PSDIL`) and the subwoofers (`PSSWR`). Of
/// the subwoofers, only off counts.
const SETTINGS: [&str; 8] = [
    CHANNELS, "PSSWL", "PSCLV", "PSFH:", "PSSB:", "PSBSC", "PSDIL", SUBWOOFER,
];

const CHANNELS: &str = "CV";
const SUBWOOFER: &str = "PSSWR";

/// The tactile channel has the form of a channel level. It is not a speaker setting of the rule.
const TACTILE_CHANNEL: &str = "CVTTR";

/// The reset of all channel levels. It has no value, so it is never a query.
const CHANNEL_RESET: &str = "CVZRL";

/// Subwoofer on in the form of the channel levels. It changes no speaker setting that the rule
/// is for, as `PSSWR ON`.
const SUBWOOFER_ON: &str = "CVSWON";

/// The text `name` followed by `value` changes a speaker setting. Spaces and the case do not
/// count, and the text can go on after the part that is checked: `cvsw off` and `PSSWR OFFX` both
/// count. A query changes nothing, see [`is_query`].
pub fn changes_speakers(name: &str, value: &str) -> bool {
    let text = || {
        name.bytes()
            .chain(value.bytes())
            .filter(|byte| !byte.is_ascii_whitespace())
            .map(|byte| byte.to_ascii_uppercase())
    };
    let starts = |start: &str| {
        let mut text = text();
        start.bytes().all(|byte| text.next() == Some(byte))
    };
    let Some(&setting) = SETTINGS.iter().find(|setting| starts(setting)) else {
        return false;
    };
    if starts(TACTILE_CHANNEL) || text().eq(SUBWOOFER_ON.bytes()) {
        return false;
    }
    let rest = || text().skip(setting.len());
    if starts(CHANNEL_RESET) {
        return true;
    }
    if is_query(setting == CHANNELS, rest()) {
        return false;
    }
    setting != SUBWOOFER || {
        let mut rest = rest();
        "OFF".bytes().all(|byte| rest.next() == Some(byte))
    }
}

/// `rest`, the text after the name of a setting, makes the text a query: at most one digit, for
/// example of a subwoofer, and then `?` at the end, as in `PSSWL ?` and `PSSWL2 ?`. A channel
/// (`channel`) can have a name of up to three letters before them, as in `CVFL ?`. A text with a
/// value before the `?`, for example `PSSWR OFF?`, is not a query.
fn is_query(channel: bool, rest: impl Iterator<Item = u8>) -> bool {
    let mut rest = rest.peekable();
    if channel {
        for _ in 0..3 {
            if rest.next_if(u8::is_ascii_uppercase).is_none() {
                break;
            }
        }
    }
    let _ = rest.next_if(u8::is_ascii_digit);
    rest.next() == Some(b'?') && rest.next().is_none()
}

/// One of the values in a text of the command table changes a speaker setting. The table has one
/// text for each brand around ` / `, and a toggle has its values around `/`: `PSSWR ON/OFF`.
pub fn table_text_changes_speakers(text: &str) -> bool {
    text.split(" / ").any(|text| {
        let Some(slash) = text.find('/') else {
            return changes_speakers(text, "");
        };
        let values = text[..slash].rfind([' ', ':']).map_or(0, |at| at + 1);
        let (name, values) = text.split_at(values);
        values.split('/').any(|value| changes_speakers(name, value))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_texts_that_change_a_speaker_setting_are_found() {
        for text in [
            "PSSWR OFF",
            "psswr off",
            " PSSWR  OFF ",
            "PSSWROFF",
            "PSSWR OFFX",
            "CVSW OFF",
            "cvswoff",
            "CVSW UP",
            "CVSW2 DOWN",
            "CVSW 50",
            "CVFL UP",
            "CVC 505",
            "CVZRL",
            "PSSWL ON",
            "PSSWL OFF",
            "PSSWL 50",
            "PSSWL2 UP",
            "PSCLV 50",
            "PSCLV UP",
            "PSFH:ON",
            "psfh:off",
            "PSSB:MTRX ON",
            "PSSB:OFF",
            "PSBSC 08",
            "PSBSC UP",
            "PSDIL ON",
            "PSDIL OFF",
            "psdil 50",
            "PSDIL UP",
            // A text with a value before the `?` is not a query.
            "PSSWR OFF?",
            "PSSWR OFF ?",
            "CVFL 50?",
            "CVFL UP?",
            "CVSW OFF?",
            "CVSW2 50?",
            "PSSWL 50?",
            "PSSWL OFF?",
            "PSFH:ON?",
            "PSDIL ON?",
            "PSBSC 08?",
            "PSCLV ??",
            "CVZRL?",
            "CVZRL ?",
            "cvzrl ?",
        ] {
            assert!(changes_speakers(text, ""), "{text}");
        }
    }

    #[test]
    fn other_texts_and_queries_change_no_speaker_setting() {
        for text in [
            "PSSWR ON",
            "CVSW ON",
            "cvsw on",
            "SPPR 1",
            "SPPR 2",
            "PSDIRAC OFF",
            "PSSPV ON",
            "PSLFE 05",
            "PSIMAXSWM OFF",
            "PSDIC 05",
            "PSDIM 3",
            "PSDEH MED",
            "PSSP:FH",
            "PSSP:OFF",
            "CVTTR ON",
            "CVTTR OFF",
            "cvttr up",
            "CVTTR 50",
            "SSTTR OFF",
            "MVUP",
            "",
            // Queries.
            "PSSWR ?",
            "CV?",
            "cv ?",
            "PSSWL ?",
            "PSCLV ?",
            "PSFH: ?",
            "PSSB: ?",
            "PSBSC ?",
            "PSDIL ?",
            "CVTTR ?",
            "CVFL?",
            "CVSW2 ?",
            "PSSWL2?",
            "PSSWR ON?",
        ] {
            assert!(!changes_speakers(text, ""), "{text}");
        }
    }

    #[test]
    fn a_name_and_a_value_are_checked_as_one_text() {
        assert!(changes_speakers("PSSWR ", "OFF"));
        assert!(!changes_speakers("PSSWR ", "ON"));
        assert!(changes_speakers("PSFH: ", "ON"));
        assert!(!changes_speakers("PSSWR", "?"));
    }

    #[test]
    fn a_table_text_counts_if_one_of_its_values_changes_a_speaker_setting() {
        for text in [
            "PSSWR ON/OFF",
            "PSSWL ON/OFF",
            "PSFH:ON/OFF",
            "PSDIL ON/OFF",
            "PSSWR OFF",
            "CVFL UP",
            "MVUP / PSSWR OFF",
        ] {
            assert!(table_text_changes_speakers(text), "{text}");
        }
        for text in [
            "SPPR 1/2",
            "PSSWR ON",
            "PSSPV ON/OFF",
            "PSIMAX AUTO/OFF",
            "CVTTR ON/OFF",
        ] {
            assert!(!table_text_changes_speakers(text), "{text}");
        }
    }
}
