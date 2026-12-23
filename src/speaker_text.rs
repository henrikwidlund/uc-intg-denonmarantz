// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tells which texts of the command table change a speaker setting. A receiver with an active
//! Dirac Live filter must not get them, see `entities::speakers`. The library has the rule for
//! one command (`changes_speaker_setting`); this file splits a table text into its commands. The
//! driver and `tools/remote-sim` both build this file, so it uses nothing of the driver.

use denon_marantz::proto::telnet::changes_speaker_setting;

/// A command of `name` followed by `value` fits a buffer of this size without a heap allocation.
/// The longest text of the command table has 27 bytes.
const JOIN_BUFFER: usize = 48;

/// The command `name` followed by `value` changes a speaker setting. The rule of the library
/// takes one text, so the two parts are joined: on the stack, or on the heap if they are longer
/// than [`JOIN_BUFFER`].
fn joined_changes_speakers(name: &str, value: &str) -> bool {
    let mut buffer = [0_u8; JOIN_BUFFER];
    let Some(line) = buffer.get_mut(..name.len() + value.len()) else {
        return changes_speaker_setting(&[name, value].concat());
    };
    let (start, end) = line.split_at_mut(name.len());
    start.copy_from_slice(name.as_bytes());
    end.copy_from_slice(value.as_bytes());
    // The bytes of two texts in a row are a text, so this is always `Ok`. An error counts as a
    // change: the guard holds the command back.
    str::from_utf8(line).map_or(true, changes_speaker_setting)
}

/// One of the values in a text of the command table changes a speaker setting. The table has one
/// text for each brand around ` / `, and a toggle has its values around `/`: `PSSWR ON/OFF`.
pub fn table_text_changes_speakers(text: &str) -> bool {
    text.split(" / ").any(|text| {
        let Some(slash) = text.find('/') else {
            return changes_speaker_setting(text);
        };
        let values = text[..slash].rfind([' ', ':']).map_or(0, |at| at + 1);
        let (name, values) = text.split_at(values);
        values
            .split('/')
            .any(|value| joined_changes_speakers(name, value))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_and_a_value_are_checked_as_one_text() {
        assert!(joined_changes_speakers("PSSWR ", "OFF"));
        assert!(!joined_changes_speakers("PSSWR ", "ON"));
        assert!(joined_changes_speakers("PSFH: ", "ON"));
        assert!(!joined_changes_speakers("PSSWR", "?"));
        // A text that is longer than the buffer.
        let spaces = " ".repeat(JOIN_BUFFER);
        assert!(joined_changes_speakers("PSSWR", &format!("{spaces}OFF")));
        assert!(!joined_changes_speakers("PSSWR", &format!("{spaces}ON")));
        // A text that fills the buffer.
        let spaces = " ".repeat(JOIN_BUFFER - 8);
        assert!(joined_changes_speakers("PSSWR", &format!("{spaces}OFF")));
        assert!(!joined_changes_speakers("PSSWR", &format!("{spaces}ON?")));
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
