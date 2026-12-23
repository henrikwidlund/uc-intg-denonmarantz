// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Simple commands of the media player and remote entities. The names are the ones of the Python
//! integration, so activities and macros keep working, plus commands of older receivers.
//!
//! The table is `resources/commands.tsv`: name, protocol (`all` or `telnet`), brand (`all`,
//! `denon` or `marantz`), the text for telnet and, if only some receivers have the command, the
//! feature (see [`Feature::parse`]). A text with a `/` between two words toggles between them,
//! see [`Entry::toggle`]. A text of two texts with ` / ` between them (`Denon / Marantz`) has one
//! text for each brand: two key codes, or two commands as in `PICTURE_MODE_CUSTOM`.

mod typed;

pub use typed::{CallFuture, Run};

use crate::config_store::{DeviceConfig, Feature};
use crate::speaker_text::table_text_changes_speakers;
use denon_marantz::Toggle;
use std::collections::HashMap;
use std::sync::LazyLock;

const TABLE: &str = include_str!("../../resources/commands.tsv");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Brand {
    All,
    Denon,
    Marantz,
}

#[derive(Debug)]
pub struct Entry {
    pub name: &'static str,
    telnet_only: bool,
    brand: Brand,
    text: &'static str,
    /// The quick select (smart select on Marantz) slot that the command uses.
    quick_select: Option<u8>,
    /// The feature that only some receivers have.
    feature: Option<Feature>,
    /// The library toggle that the command sends.
    toggle: Option<Toggle>,
    /// The toggle of the setting, if the library knows another form of the command, see
    /// [`setting_of`].
    setting: Option<Toggle>,
    /// One of the values of the text changes a speaker setting, see [`Entry::changes_speakers`].
    speakers: bool,
}

/// Two entries with the same name are equal: the table has each name once.
impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for Entry {}

static ENTRIES: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    TABLE
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let name = parts.next()?;
            let telnet_only = parts.next()? == "telnet";
            let brand = match parts.next()? {
                "denon" => Brand::Denon,
                "marantz" => Brand::Marantz,
                _ => Brand::All,
            };
            let text = parts.next()?;
            Some(Entry {
                name,
                telnet_only,
                brand,
                text,
                quick_select: quick_select_slot(name),
                feature: parts.next().and_then(Feature::parse),
                toggle: toggle_of(name),
                setting: setting_of(name),
                speakers: table_text_changes_speakers(text),
            })
        })
        .collect()
});

static INDEX: LazyLock<HashMap<&str, &Entry>> =
    LazyLock::new(|| ENTRIES.iter().map(|e| (e.name, e)).collect());

impl Entry {
    /// The typed call of the library for this command. A command without one and without a
    /// [`Entry::toggle`] is not supported.
    pub fn typed(&self) -> Option<Run> {
        typed::lookup(self.name)
    }

    /// The command is for Denon receivers, or for both brands.
    #[cfg(test)]
    pub(crate) fn for_denon(&self) -> bool {
        self.brand != Brand::Marantz
    }

    /// The command is for Marantz receivers, or for both brands.
    #[cfg(test)]
    pub(crate) fn for_marantz(&self) -> bool {
        self.brand != Brand::Denon
    }

    /// The receiver has the command: it has the brand, the quick select slot and the feature, the
    /// library offers the text or the toggle of its setting (see [`setting_of`]), and telnet is on
    /// if the command needs it.
    fn is_supported(&self, cfg: &DeviceConfig) -> bool {
        (cfg.use_telnet || !self.telnet_only)
            && match self.brand {
                Brand::All => true,
                Brand::Denon => cfg.is_denon,
                Brand::Marantz => !cfg.is_denon,
            }
            && self
                .quick_select
                .is_none_or(|slot| cfg.has_quick_select(slot))
            && self.feature.is_none_or(|feature| cfg.offers(feature))
            && (cfg.offers_line(self.text(cfg.is_denon))
                || self.setting.is_some_and(|toggle| cfg.offers_toggle(toggle)))
    }

    /// The text of the table for the brand. A command with a [`Entry::toggle`] has both values in
    /// it, for example `PSGEQ ON/OFF`: send the toggle.
    pub fn text(&self, is_denon: bool) -> &'static str {
        match self.text.split_once(" / ") {
            Some((denon, _)) if is_denon => denon,
            Some((_, marantz)) => marantz,
            None => self.text,
        }
    }

    /// The library toggle of the command, for example [`Toggle::GraphicEq`] for `PSGEQ ON/OFF`. It
    /// sends the other value than the one in the state.
    pub const fn toggle(&self) -> Option<Toggle> {
        self.toggle
    }

    /// The command changes a speaker setting, or it is a toggle and one of its values does. It
    /// must pass `speakers::check`: a toggle with the value that it sends.
    pub const fn changes_speakers(&self) -> bool {
        self.speakers
    }

    /// The command steps a level of the receiver up or down: its text ends with ` UP` or ` DOWN`,
    /// for example `CVFL UP`, `PSBAS DOWN` or `PSDIL UP`. A held button repeats it, see
    /// `remote::hold_pace`. The tuner, page, network and surround mode steps have other texts.
    pub fn is_level_step(&self) -> bool {
        self.toggle.is_none() && (self.text.ends_with(" UP") || self.text.ends_with(" DOWN"))
    }
}

/// The slot of a quick select or smart select command, for example 2 for `QUICK_SELECT_MEMORY_2`.
pub fn quick_select_slot(name: &str) -> Option<u8> {
    let rest = name
        .strip_prefix("QUICK_SELECT_")
        .or_else(|| name.strip_prefix("SMART_SELECT_"))?;
    rest.strip_prefix("MEMORY_").unwrap_or(rest).parse().ok()
}

/// The names of the commands that a receiver has.
pub fn supported(cfg: &DeviceConfig) -> Vec<&'static str> {
    ENTRIES
        .iter()
        .filter(|e| e.is_supported(cfg))
        .map(|e| e.name)
        .collect()
}

/// The receiver has the command. True for a name that is not in the table.
pub fn is_supported(name: &str, cfg: &DeviceConfig) -> bool {
    get(name).is_none_or(|e| e.is_supported(cfg))
}

pub fn get(name: &str) -> Option<&'static Entry> {
    INDEX.get(name).copied()
}

/// The toggle of the setting that a command changes, for a command whose setting has another
/// form. The library sends that form once the receiver has reported it: some stereo receivers
/// turn the subwoofer on and off with `CVSW`, not with `PSSWR` (see `Toggle::command` and
/// `Info::offers_toggle`).
fn setting_of(name: &str) -> Option<Toggle> {
    matches!(name, "SUBWOOFER_ON" | "SUBWOOFER_OFF" | "SUBWOOFER_TOGGLE")
        .then_some(Toggle::Subwoofer)
}

/// The library toggle of a command name.
fn toggle_of(name: &str) -> Option<Toggle> {
    Some(match name {
        "SPEAKER_PRESET_TOGGLE" => Toggle::SpeakerPreset,
        "BT_TRANSMITTER_TOGGLE" => Toggle::BluetoothTransmitter,
        "BT_OUTPUT_MODE_TOGGLE" => Toggle::BluetoothOutput,
        "TACTILE_TRANSDUCER_TOGGLE" => Toggle::TactileTransducer,
        "TACTILE_CHANNEL_TOGGLE" => Toggle::TactileChannel,
        "GRAPHIC_EQ_TOGGLE" => Toggle::GraphicEq,
        "HEADPHONE_EQ_TOGGLE" => Toggle::HeadphoneEq,
        "SOUND_MODE_NEURAL_X_TOGGLE" => Toggle::NeuralX,
        "SOUND_MODE_IMAX_TOGGLE" => Toggle::Imax,
        "IMAX_AUDIO_SETTINGS_TOGGLE" => Toggle::ImaxAudio,
        "CINEMA_EQ_TOGGLE" => Toggle::CinemaEq,
        "CENTER_SPREAD_TOGGLE" => Toggle::CenterSpread,
        "LOUDNESS_MANAGEMENT_TOGGLE" => Toggle::LoudnessManagement,
        "SPEAKER_VIRTUALIZER_TOGGLE" => Toggle::SpeakerVirtualizer,
        "DYNAMIC_EQ_TOGGLE" => Toggle::DynamicEq,
        "AUDYSSEY_LFC_TOGGLE" => Toggle::Lfc,
        "SUBWOOFER_TOGGLE" => Toggle::Subwoofer,
        "SUBWOOFER_LEVEL_ADJUST_TOGGLE" => Toggle::SubwooferLevelAdjust,
        "FRONT_HEIGHT_TOGGLE" => Toggle::FrontHeight,
        "AUTO_FLAG_DETECT_TOGGLE" => Toggle::AutoFlagDetect,
        "DIALOG_LEVEL_ADJUST_TOGGLE" => Toggle::DialogLevelAdjust,
        "INSTA_PREVUE_TOGGLE" => Toggle::InstaPrevue,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use denon_marantz::proto::spec_feature_of_line;

    fn cfg(use_telnet: bool, is_denon: bool) -> DeviceConfig {
        DeviceConfig {
            use_telnet,
            is_denon,
            is_dirac_supported: None,
            signal_poll_secs: Some(0),
            ..crate::entities::tests::base_cfg()
        }
    }

    /// The commands of the table that change a speaker setting, found here by the first word of
    /// their text, are the ones that the driver checks before it sends them, see
    /// [`Entry::changes_speakers`]. A new row of one of these settings changes a count.
    #[test]
    fn every_command_that_changes_a_speaker_setting_is_checked() {
        // The setting of a text: its first word, without the number of a channel.
        let setting = |text: &'static str| {
            let word = text.split([' ', ':']).next().unwrap_or(text);
            if word.starts_with("CV") {
                "CV"
            } else {
                word.trim_end_matches(|c: char| c.is_ascii_digit())
            }
        };
        let settings = [
            "CV", "PSSWL", "PSCLV", "PSFH", "PSSB", "PSBSC", "PSDIL", "PSSWR",
        ];
        let mut counts = [0_usize; 8];
        let (mut toggles, mut free) = (Vec::new(), Vec::new());
        for entry in ENTRIES.iter() {
            let found = entry
                .text
                .split(" / ")
                .find_map(|text| settings.iter().position(|s| *s == setting(text)));
            let Some(found) = found else {
                assert!(!entry.changes_speakers(), "{}", entry.name);
                continue;
            };
            if !entry.changes_speakers() {
                free.push(entry.name);
                continue;
            }
            counts[found] += 1;
            if entry.toggle.is_some() {
                toggles.push(entry.name);
            } else {
                // The typed call is checked before it runs, see `simple_run`.
                assert!(entry.typed().is_some(), "{}", entry.name);
            }
        }
        // The tactile channel and subwoofer on are the only commands of these settings that are
        // not checked.
        free.sort_unstable();
        assert_eq!(
            vec![
                "SUBWOOFER_ON",
                "TACTILE_CHANNEL_LEVEL_DOWN",
                "TACTILE_CHANNEL_LEVEL_UP",
                "TACTILE_CHANNEL_OFF",
                "TACTILE_CHANNEL_ON",
                "TACTILE_CHANNEL_TOGGLE",
            ],
            free
        );
        assert_eq!([67, 11, 0, 3, 6, 2, 5, 2], counts);
        assert_eq!(
            vec![
                "SUBWOOFER_TOGGLE",
                "SUBWOOFER_LEVEL_ADJUST_TOGGLE",
                "FRONT_HEIGHT_TOGGLE",
                "DIALOG_LEVEL_ADJUST_TOGGLE",
            ],
            toggles
        );
        for name in [
            "SPEAKER_PRESET_1",
            "SPEAKER_PRESET_2",
            "SPEAKER_PRESET_TOGGLE",
            "EFFECT_SPEAKER_SELECTION_FRONT_HEIGHT",
            "EFFECT_SPEAKER_SELECTION_OFF",
            "DIALOG_ENHANCER_OFF",
            "LFE_UP",
        ] {
            assert!(!get(name).expect("in the table").changes_speakers());
        }
    }

    #[test]
    fn a_command_of_a_feature_that_the_receiver_does_not_list_is_not_offered() {
        use denon_marantz::{DeviceFeature, DeviceFeatures};
        let with = |features| {
            let mut c = crate::config_store::read_with_version(cfg(true, true), "0301");
            c.edit_info(|info| {
                info.features = features;
            });
            c
        };
        let lfe = DeviceFeatures::default().with(DeviceFeature::Lfe);
        assert!(supported(&with(None)).contains(&"PICTURE_MODE_MOVIE"));
        assert!(!supported(&with(Some(lfe))).contains(&"PICTURE_MODE_MOVIE"));
        // A command that needs no feature stays.
        assert!(supported(&with(Some(lfe))).contains(&"INFO_MENU"));
    }

    #[test]
    fn a_subwoofer_command_is_offered_if_the_receiver_may_accept_either_form() {
        use denon_marantz::QuerySet;
        use denon_marantz::proto::telnet::Query;
        let without = |query| {
            let c = crate::config_store::read_with_version(cfg(true, true), "0301").with_probe(
                Some(crate::config_store::ProbeResult {
                    absent: QuerySet::default().with(query),
                    ..Default::default()
                }),
            );
            supported(&c)
        };
        // Without `PSSWR` the library sends `CVSW` once the receiver has reported it.
        let no_switch_query = without(Query::Subwoofer);
        for name in ["SUBWOOFER_ON", "SUBWOOFER_OFF", "SUBWOOFER_TOGGLE"] {
            assert!(no_switch_query.contains(&name), "{name}");
        }
        // The level adjust has one form only.
        let no_level_query = without(Query::SubwooferLevel);
        for name in [
            "SUBWOOFER_LEVEL_ADJUST_ON",
            "SUBWOOFER_LEVEL_ADJUST_OFF",
            "SUBWOOFER_LEVEL_ADJUST_TOGGLE",
            "SUBWOOFER1_LEVEL_UP",
        ] {
            assert!(!no_level_query.contains(&name), "{name}");
            assert!(no_switch_query.contains(&name), "{name}");
        }
        let no_form = {
            let c = crate::config_store::read_with_version(cfg(true, true), "0301").with_probe(
                Some(crate::config_store::ProbeResult {
                    absent: QuerySet::default()
                        .with(Query::Subwoofer)
                        .with(Query::ChannelVolume),
                    ..Default::default()
                }),
            );
            supported(&c)
        };
        for name in ["SUBWOOFER_ON", "SUBWOOFER_OFF", "SUBWOOFER_TOGGLE"] {
            assert!(!no_form.contains(&name), "{name}");
        }
        assert_eq!(
            Some(Toggle::Subwoofer),
            get("SUBWOOFER_TOGGLE").and_then(|e| e.setting)
        );
    }

    #[test]
    fn a_command_of_a_missing_quick_select_slot_is_not_offered() {
        assert_eq!(Some(2), quick_select_slot("QUICK_SELECT_MEMORY_2"));
        assert_eq!(Some(6), quick_select_slot("SMART_SELECT_6"));
        assert_eq!(None, quick_select_slot("ZONE_FAVORITE_1"));
        // A listed count below 5 counts as 5.
        let c = crate::config_store::read_with_quick_selects(cfg(true, true), Some(3));
        let names = supported(&c);
        assert!(names.contains(&"QUICK_SELECT_5"));
        assert!(!names.contains(&"QUICK_SELECT_6"));
        assert!(!names.contains(&"QUICK_SELECT_MEMORY_6"));
        // A quick select that the probe found counts too.
        let c = c.with_probe(Some(crate::config_store::ProbeResult {
            quick_selects: Some(6),
            ..Default::default()
        }));
        let names = supported(&c);
        assert!(names.contains(&"QUICK_SELECT_6"));
        assert!(names.contains(&"QUICK_SELECT_MEMORY_6"));
        let none = crate::config_store::read_with_quick_selects(cfg(true, true), Some(0));
        assert!(!supported(&none).contains(&"QUICK_SELECT_1"));
    }

    #[test]
    fn the_counts_are_the_ones_of_the_python_integration_plus_older_receivers() {
        // Commands without a feature that the Python integration does not have.
        const NOT_PYTHON: [&str; 10] = [
            "BT_LEVEL_UP",
            "BT_LEVEL_DOWN",
            "TACTILE_CHANNEL_ON",
            "TACTILE_CHANNEL_OFF",
            "TACTILE_CHANNEL_TOGGLE",
            "TACTILE_CHANNEL_LEVEL_UP",
            "TACTILE_CHANNEL_LEVEL_DOWN",
            "SUBWOOFER_LEVEL_ADJUST_ON",
            "SUBWOOFER_LEVEL_ADJUST_OFF",
            "SUBWOOFER_LEVEL_ADJUST_TOGGLE",
        ];
        // The Python integration offers the Dirac commands on all receivers.
        let dirac = |is_denon| DeviceConfig {
            is_dirac_supported: Some(true),
            ..cfg(true, is_denon)
        };
        let python = |c: &DeviceConfig| {
            supported(c)
                .into_iter()
                .filter(|n| !NOT_PYTHON.contains(n))
                .filter(|n| {
                    get(n).is_some_and(|e| {
                        e.feature
                            .is_none_or(|f| matches!(f, Feature::Tuner | Feature::Dirac))
                            && spec_feature_of_line(e.text(c.is_denon)).is_none()
                    })
                })
                .count()
        };
        // The Python integration also offers quick select 6 and its memory on all receivers.
        assert_eq!(368, 2 + python(&dirac(true)));
        assert_eq!(380, 2 + python(&dirac(false)));
        for (is_denon, names) in [
            (true, ["QUICK_SELECT_6", "QUICK_SELECT_MEMORY_6"]),
            (false, ["SMART_SELECT_6", "SMART_SELECT_MEMORY_6"]),
        ] {
            let offered = supported(&dirac(is_denon));
            assert!(
                names.iter().all(|name| !offered.contains(name)),
                "{names:?}"
            );
        }
        assert_eq!(
            4 + supported(&cfg(true, true)).len(),
            supported(&dirac(true)).len()
        );
        // Before the receiver is read, and without `CommApiVers`, the commands of older receivers
        // are offered too.
        assert_eq!(431, supported(&cfg(true, true)).len());
        let missing = |is_denon| DeviceConfig {
            comm_api_version: Some(crate::config_store::CommApiVersion::MISSING),
            ..cfg(true, is_denon)
        };
        assert_eq!(431, supported(&missing(true)).len());
        assert_eq!(443, supported(&missing(false)).len());
        assert_eq!(ENTRIES.len(), 462);
        assert!(supported(&cfg(false, true)).len() < 431);
    }

    /// The reader takes an unknown protocol or brand as `all`, so the table must have only the
    /// known words.
    #[test]
    fn each_line_of_the_table_has_known_columns() {
        for line in TABLE.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            assert!(matches!(fields.len(), 4 | 5), "{line}");
            assert!(matches!(fields[1], "all" | "telnet"), "{line}");
            assert!(matches!(fields[2], "all" | "denon" | "marantz"), "{line}");
        }
    }

    /// A toggle sends the opposite of the current value, so the driver must ask for that value
    /// after the connect: in the start groups of the library or in its own extra queries.
    #[test]
    fn the_value_of_each_toggle_is_asked_after_the_connect() {
        use crate::device::discovery::{EXTRA_QUERIES, OLDER_QUERIES};
        use denon_marantz::Brand;
        use denon_marantz::proto::telnet::{Query, QueryGroup, answer_prefix, queries};
        let known_of = |brand| -> Vec<&str> {
            Query::ALL
                .iter()
                .filter_map(|query| query.text(brand))
                .map(answer_prefix)
                .collect()
        };
        for (brand, other, other_brand) in [
            (Brand::Denon, "marantz", Brand::Marantz),
            (Brand::Marantz, "denon", Brand::Denon),
        ] {
            let driver = EXTRA_QUERIES
                .iter()
                .chain(OLDER_QUERIES.iter())
                .filter_map(|query| query.text(brand));
            let asked: Vec<&str> = queries(brand, QueryGroup::START_ORDER)
                .chain(driver)
                .map(answer_prefix)
                .collect();
            let known = known_of(brand);
            let other_known = known_of(other_brand);
            for line in TABLE.lines() {
                let fields: Vec<&str> = line.split('\t').collect();
                let (name, text) = (fields[0], fields[3]);
                // A text with " / " has a Denon and a Marantz key code: it sends no value.
                if !name.ends_with("_TOGGLE")
                    || !text.contains('/')
                    || text.contains(" / ")
                    || fields[2] == other
                {
                    continue;
                }
                // The command part ends at the last space or `:` before the values, for example
                // `PSFH:` of `PSFH:ON/OFF`. A query must cover it: `MS?` does not cover `MSXYZ`.
                let values = text.find('/').unwrap_or(text.len());
                let head = text[..values]
                    .rfind([' ', ':'])
                    .map_or(&text[..values], |i| text[..=i].trim_end());
                let covers = |query: &str| text.starts_with(query) && query.len() >= head.len();
                // The query of the toggle is the longest one that covers it. The library has no
                // query for some toggles of the other brand.
                let Some(query) = known
                    .iter()
                    .filter(|query| covers(query))
                    .max_by_key(|query| query.len())
                else {
                    assert!(
                        other_known.iter().any(|query| covers(query)),
                        "{brand:?} {name}: the library has no query"
                    );
                    continue;
                };
                assert!(
                    asked.contains(query),
                    "{brand:?} {name}: {query} is not asked"
                );
            }
        }
    }

    #[test]
    fn every_feature_name_of_the_table_is_known() {
        for line in TABLE.lines() {
            if let Some(name) = line.split('\t').nth(4) {
                assert!(Feature::parse(name).is_some(), "{line}");
            }
        }
    }

    #[test]
    fn the_commands_of_older_receivers_follow_the_generation() {
        let with = |is_denon: bool, version: &str| {
            crate::config_store::read_with_version(cfg(true, is_denon), version)
        };
        let has = |c: &DeviceConfig, name: &str| supported(c).contains(&name);
        let denon_2013 = with(true, "0210");
        assert!(has(&denon_2013, "SURROUND_BACK_MODE_ON"));
        assert!(has(&denon_2013, "NETWORK_NEXT"));
        assert!(!has(&denon_2013, "DIALOG_LEVEL_UP"));
        assert!(!has(&denon_2013, "INPUT_MODE_7_1_IN"));
        assert!(!has(&denon_2013, "DYNAMIC_COMPRESSION_LOW"));
        let denon_2015 = with(true, "0300");
        assert!(has(&denon_2015, "DIALOG_LEVEL_UP"));
        assert!(!has(&denon_2015, "INSTA_PREVUE_ON"));
        assert!(!has(&denon_2015, "SURROUND_BACK_MODE_ON"));
        let marantz_2013 = with(false, "0210");
        assert!(has(&marantz_2013, "DYNAMIC_COMPRESSION_LOW"));
        assert!(has(&marantz_2013, "SOURCE_MENU_ON"));
        assert!(!has(&marantz_2013, "DIALOG_LEVEL_UP"));
        // Marantz receivers of 2014 and 2015 follow the Denon specs of these years.
        let marantz_2015 = with(false, "0300");
        assert!(has(&marantz_2015, "DIALOG_LEVEL_UP"));
        assert!(!has(&marantz_2015, "INSTA_PREVUE_ON"));
        assert!(!has(&marantz_2015, "SURROUND_BACK_MODE_ON"));
        let denon_now = with(true, "0301");
        assert!(!has(&denon_now, "PRO_LOGIC_MODE_CINEMA"));
        assert!(!has(&denon_now, "FRONT_HEIGHT_ON"));
        assert!(!has(&denon_now, "NETWORK_NEXT"));
        assert!(has(&denon_now, "INPUT_MODE_7_1_IN"));
        assert!(has(&denon_now, "INPUT_MODE_SELECT"));
        // The dialog level is also in the current specs of both brands.
        assert!(has(&denon_now, "DIALOG_LEVEL_UP"));
        assert!(has(&with(false, "0301"), "DIALOG_LEVEL_UP"));
        assert!(!has(&with(false, "0301"), "FRONT_HEIGHT_ON"));
        assert!(!has(&with(false, "0301"), "AUTO_FLAG_DETECT_ON"));
    }

    #[test]
    fn every_text_fits_the_receiver() {
        for e in ENTRIES.iter() {
            assert!(!e.text.is_empty(), "{}", e.name);
            assert!(e.text.is_ascii(), "{}", e.name);
            for part in e.text.split(" / ") {
                assert!(part.len() <= 28, "{}", e.name);
            }
        }
    }

    #[test]
    fn plain_and_key_code_texts() {
        assert_eq!("VSMONI1", get("OUTPUT_1").expect("cmd").text(true));
        let cec = get("HDMI_CEC_ON").expect("cmd");
        assert_eq!("RCKSK0410826", cec.text(true));
        assert_eq!("RCRC51608408", cec.text(false));
        // Denon and Marantz have their own text for the custom picture mode.
        let custom = get("PICTURE_MODE_CUSTOM").expect("cmd");
        assert_eq!("PVCTM", custom.text(true));
        assert_eq!("PVCSTM", custom.text(false));
    }

    /// Texts that are checked against what the Python
    /// integration sends.
    #[test]
    fn corrected_texts() {
        for (name, text) in [
            ("VIDEO_PROCESSING_MODE_MOVIE", "VSVPMMOVI"),
            ("MULTIEQ_BYPASS_LR", "PSMULTEQ:BYP.LR"),
            ("IMAX_HPF_40HZ", "PSIMAXHPF 040"),
            ("IMAX_LPF_90HZ", "PSIMAXLPF 090"),
            ("TRIGGER3_ON", "TR3 ON"),
            ("TRIGGER3_OFF", "TR3 OFF"),
            ("BASS_DOWN", "PSBAS DOWN"),
        ] {
            assert_eq!(text, get(name).expect("cmd").text(true), "{name}");
        }
    }

    /// Each toggle of the table has a library toggle. For both brands, it sends the other value of
    /// the text, for example `PSGEQ OFF` after `PSGEQ ON`, and nothing while the value is not
    /// known.
    #[test]
    fn each_toggle_of_the_table_sends_the_other_value_of_its_text() {
        use denon_marantz::proto::telnet::Message;
        use denon_marantz::{Brand, State};
        let mut tested = 0;
        for e in ENTRIES.iter() {
            let two_values =
                e.name.ends_with("_TOGGLE") && e.text.contains('/') && !e.text.contains(" / ");
            assert_eq!(two_values, e.toggle.is_some(), "{}", e.name);
            let Some(toggle) = e.toggle else { continue };
            assert!(e.typed().is_none(), "{}: a typed call and a toggle", e.name);
            assert_eq!(None, toggle.command(&State::new(true)), "{}", e.name);
            // The values follow the last space or colon, for example `PSFH:ON/OFF`.
            let at = e.text.rfind([' ', ':']).expect("values") + 1;
            let (head, values) = e.text.split_at(at);
            let (first, second) = values.split_once('/').expect("two values");
            for brand in [Brand::Denon, Brand::Marantz] {
                for (now, other) in [(first, second), (second, first)] {
                    let mut state = State::new(true);
                    let line = format!("{head}{now}");
                    state.apply_message(&Message::parse(&line).expect("line"));
                    let mut sent = String::new();
                    toggle
                        .command(&state)
                        .expect("known value")
                        .write_line(brand, toggle.zone(), &mut sent)
                        .expect("line");
                    let expected = format!("{head}{other}");
                    assert_eq!(
                        expected,
                        sent.trim_end(),
                        "{brand:?} {} after {line}",
                        e.name
                    );
                    tested += 1;
                }
            }
        }
        assert_eq!(88, tested);
    }

    #[test]
    fn imax_on_counts_as_auto() {
        use denon_marantz::State;
        use denon_marantz::proto::telnet::Message;
        let mut state = State::new(true);
        state.apply_message(&Message::parse("PSIMAX ON").expect("line"));
        let toggle = get("SOUND_MODE_IMAX_TOGGLE")
            .and_then(Entry::toggle)
            .expect("toggle");
        let mut sent = String::new();
        toggle
            .command(&state)
            .expect("known value")
            .write_line(denon_marantz::Brand::Denon, toggle.zone(), &mut sent)
            .expect("line");
        assert_eq!("PSIMAX OFF", sent.trim_end());
    }

    /// The commands of the table that a held button repeats: the up and down steps of the channel
    /// levels, the tone, the dialog, subwoofer and LFE levels, the delays and the other levels.
    const LEVEL_STEPS: [&str; 108] = [
        "AUROMATIC_3D_STRENGTH_DOWN",
        "AUROMATIC_3D_STRENGTH_UP",
        "BACK_DOLBY_LEFT_DOWN",
        "BACK_DOLBY_LEFT_UP",
        "BACK_DOLBY_RIGHT_DOWN",
        "BACK_DOLBY_RIGHT_UP",
        "BASS_DOWN",
        "BASS_SYNC_DOWN",
        "BASS_SYNC_UP",
        "BASS_UP",
        "BT_LEVEL_DOWN",
        "BT_LEVEL_UP",
        "CENTER_DOWN",
        "CENTER_HEIGHT_DOWN",
        "CENTER_HEIGHT_UP",
        "CENTER_UP",
        "CENTER_WIDTH_DOWN",
        "CENTER_WIDTH_UP",
        "CONTAINMENT_AMOUNT_DOWN",
        "CONTAINMENT_AMOUNT_UP",
        "DELAY_DOWN",
        "DELAY_TIME_DOWN",
        "DELAY_TIME_UP",
        "DELAY_UP",
        "DIALOG_CONTROL_DOWN",
        "DIALOG_CONTROL_UP",
        "DIALOG_LEVEL_DOWN",
        "DIALOG_LEVEL_UP",
        "DIMENSION_DOWN",
        "DIMENSION_UP",
        "FRONT_DOLBY_LEFT_DOWN",
        "FRONT_DOLBY_LEFT_UP",
        "FRONT_DOLBY_RIGHT_DOWN",
        "FRONT_DOLBY_RIGHT_UP",
        "FRONT_HEIGHT_LEFT_DOWN",
        "FRONT_HEIGHT_LEFT_UP",
        "FRONT_HEIGHT_RIGHT_DOWN",
        "FRONT_HEIGHT_RIGHT_UP",
        "FRONT_LEFT_DOWN",
        "FRONT_LEFT_UP",
        "FRONT_RIGHT_DOWN",
        "FRONT_RIGHT_UP",
        "FRONT_WIDE_LEFT_DOWN",
        "FRONT_WIDE_LEFT_UP",
        "FRONT_WIDE_RIGHT_DOWN",
        "FRONT_WIDE_RIGHT_UP",
        "LFE_DOWN",
        "LFE_UP",
        "REAR_HEIGHT_LEFT_DOWN",
        "REAR_HEIGHT_LEFT_UP",
        "REAR_HEIGHT_RIGHT_DOWN",
        "REAR_HEIGHT_RIGHT_UP",
        "STAGE_HEIGHT_DOWN",
        "STAGE_HEIGHT_UP",
        "STAGE_WIDTH_DOWN",
        "STAGE_WIDTH_UP",
        "SUB1_DOWN",
        "SUB1_UP",
        "SUB2_DOWN",
        "SUB2_UP",
        "SUB3_DOWN",
        "SUB3_UP",
        "SUB4_DOWN",
        "SUB4_UP",
        "SUBWOOFER1_LEVEL_DOWN",
        "SUBWOOFER1_LEVEL_UP",
        "SUBWOOFER2_LEVEL_DOWN",
        "SUBWOOFER2_LEVEL_UP",
        "SUBWOOFER3_LEVEL_DOWN",
        "SUBWOOFER3_LEVEL_UP",
        "SUBWOOFER4_LEVEL_DOWN",
        "SUBWOOFER4_LEVEL_UP",
        "SURROUND_BACK_LEFT_DOWN",
        "SURROUND_BACK_LEFT_UP",
        "SURROUND_BACK_RIGHT_DOWN",
        "SURROUND_BACK_RIGHT_UP",
        "SURROUND_DOLBY_LEFT_DOWN",
        "SURROUND_DOLBY_LEFT_UP",
        "SURROUND_DOLBY_RIGHT_DOWN",
        "SURROUND_DOLBY_RIGHT_UP",
        "SURROUND_HEIGHT_LEFT_DOWN",
        "SURROUND_HEIGHT_LEFT_UP",
        "SURROUND_HEIGHT_RIGHT_DOWN",
        "SURROUND_HEIGHT_RIGHT_UP",
        "SURROUND_LEFT_DOWN",
        "SURROUND_LEFT_UP",
        "SURROUND_RIGHT_DOWN",
        "SURROUND_RIGHT_UP",
        "TACTILE_CHANNEL_LEVEL_DOWN",
        "TACTILE_CHANNEL_LEVEL_UP",
        "TACTILE_TRANSDUCER_LEVEL_DOWN",
        "TACTILE_TRANSDUCER_LEVEL_UP",
        "TOP_FRONT_LEFT_DOWN",
        "TOP_FRONT_LEFT_UP",
        "TOP_FRONT_RIGHT_DOWN",
        "TOP_FRONT_RIGHT_UP",
        "TOP_MIDDLE_LEFT_DOWN",
        "TOP_MIDDLE_LEFT_UP",
        "TOP_MIDDLE_RIGHT_DOWN",
        "TOP_MIDDLE_RIGHT_UP",
        "TOP_REAR_LEFT_DOWN",
        "TOP_REAR_LEFT_UP",
        "TOP_REAR_RIGHT_DOWN",
        "TOP_REAR_RIGHT_UP",
        "TOP_SURROUND_DOWN",
        "TOP_SURROUND_UP",
        "TREBLE_DOWN",
        "TREBLE_UP",
    ];

    #[test]
    fn a_held_button_repeats_only_the_level_steps() {
        let mut steps: Vec<&str> = ENTRIES
            .iter()
            .filter(|e| e.is_level_step())
            .map(|e| e.name)
            .collect();
        steps.sort_unstable();
        assert_eq!(LEVEL_STEPS.as_slice(), steps.as_slice());
        // Steps of other kinds are taps at a hold.
        for name in [
            "TUNER_FREQUENCY_UP",
            "TUNER_FREQUENCY_DOWN",
            "TUNER_PRESET_UP",
            "TUNER_PRESET_DOWN",
            "PAGE_UP",
            "PAGE_DOWN",
            "NETWORK_NEXT",
            "NETWORK_PREVIOUS",
            "NETWORK_PAGE_NEXT",
            "NETWORK_PAGE_PREVIOUS",
            "SURROUND_MODE_NEXT",
            "SURROUND_MODE_PREVIOUS",
            "DIALOG_LEVEL_ADJUST_TOGGLE",
        ] {
            let entry = get(name).unwrap_or_else(|| panic!("{name}"));
            assert!(!entry.is_level_step(), "{name}");
        }
    }
}
