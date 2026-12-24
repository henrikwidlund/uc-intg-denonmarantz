// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Select entities.

use crate::config_store::{BeforeRead, DeviceConfig, Feature};
use crate::device::Expected;
use crate::device::state::Dirty;
use crate::entities::sensor::EMPTY;
use crate::entities::{
    Attributes, EntityKind, SelectKind, View, drop_same, entity_name, is_off, store, take_unknown,
};
use crate::errors::{BlockReason, ServiceError};
use crate::logging::RemoteText;
use denon_marantz::proto::NetworkAudioCommand;
use denon_marantz::proto::SourceInfo;
use denon_marantz::proto::{
    BluetoothOutputMode, DigitalCodec, DimmerMode, DiracFilter, DiracSlot, DynamicVolume, EcoMode,
    HdmiOutput, MultiEq, PictureMode, ReferenceLevelOffset, SoundModeGroup, SpeakerPreset,
    TunerBand,
};
use denon_marantz::{
    Avr, Command, MAX_TUNER_PRESET, Query, SoundModeEntry, Source, SpecFeature, State, Zone,
};
use std::borrow::Cow;
use std::fmt::Write;
use ucr_integration::entity as lib;

/// Options of a select: the shown text, and the current one.
pub struct Choices {
    pub options: Vec<String>,
    pub current: Option<String>,
}

/// The active sound mode as an option of the sound mode select.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveSoundMode<'a> {
    /// The option that shows the mode.
    Option(&'a str),
    /// The mode is known, but no option shows it.
    NoOption,
    /// No mode is reported, the mode is not in the receiver list, or there are no options yet:
    /// keep the last option.
    Unknown,
}

#[cfg(test)]
impl<'a> ActiveSoundMode<'a> {
    /// The option, if there is one.
    #[must_use]
    pub const fn option(self) -> Option<&'a str> {
        match self {
            Self::Option(option) => Some(option),
            Self::NoOption | Self::Unknown => None,
        }
    }
}

/// The option of the active sound mode. The receiver reports its own text for it, for example
/// `MULTI CH IN` for the list entry `Multi Ch In`. A mode that is not in the list is `Unknown`.
/// Without a list, the options are the groups with a select code if `groups` is true, else the
/// mode is `Unknown`. A mode without a group, or a group without a select code, is `NoOption`.
pub fn active_sound_mode(state: &State, groups: bool) -> ActiveSoundMode<'_> {
    let Some(raw) = state.zone(Zone::Main).sound_mode.as_deref() else {
        return ActiveSoundMode::Unknown;
    };
    let modes = &state.device().sound_modes;
    if modes.as_slice().is_empty() {
        if !groups {
            return ActiveSoundMode::Unknown;
        }
        return SoundModeGroup::from_raw(raw)
            .or_else(|| SoundModeGroup::guess_from_raw(raw))
            .map_or(ActiveSoundMode::NoOption, |group| {
                group_option(group)
                    .select_code()
                    .map_or(ActiveSoundMode::NoOption, ActiveSoundMode::Option)
            });
    }
    modes
        .entry_for(raw)
        .map_or(ActiveSoundMode::Unknown, |entry| {
            ActiveSoundMode::Option(entry.name.as_str())
        })
}

/// The group option that shows a group. As in the Python integration, Multi Ch In is part of the
/// movie group: it has no option of its own.
fn group_option(group: SoundModeGroup) -> SoundModeGroup {
    if group == SoundModeGroup::MultiChIn {
        SoundModeGroup::Movie
    } else {
        group
    }
}

/// Option order of the Python integration.
const ECO_MODES: &[EcoMode] = &[EcoMode::On, EcoMode::Auto, EcoMode::Off];
const DIRAC_FILTERS: &[DiracFilter] = &[
    DiracFilter::Slot1,
    DiracFilter::Slot2,
    DiracFilter::Slot3,
    DiracFilter::Off,
];

pub const fn name(kind: SelectKind) -> &'static str {
    match kind {
        SelectKind::SoundMode => "Sound Mode",
        SelectKind::InputSource => "Input Source",
        SelectKind::ReferenceLevelOffset => "Reference Level",
        SelectKind::DynamicVolume => "Dynamic Volume",
        SelectKind::Dimmer => "Dimmer",
        SelectKind::EcoMode => "Eco Mode",
        SelectKind::MonitorOutput => "Monitor Output",
        SelectKind::SpeakerPreset => "Speaker Preset",
        SelectKind::PictureMode => "Picture Mode",
        SelectKind::DigitalCodec => "Digital Codec",
        SelectKind::DiracFilter => "Dirac Filter",
        SelectKind::MultiEq => "Audyssey MultEQ",
        SelectKind::QuickSelect => "Quick Select",
        SelectKind::TunerBand => "Tuner Band",
        SelectKind::BluetoothOutput => "Bluetooth Output",
        SelectKind::NetworkFavorite => "Network Favorite",
        SelectKind::TunerPreset => "Tuner Preset",
    }
}

/// Mode of the Audyssey `MultEQ` that can be selected. `Manual` is only reported.
const MULTI_EQ_MODES: &[MultiEq] = &[
    MultiEq::Off,
    MultiEq::Flat,
    MultiEq::LrBypass,
    MultiEq::Reference,
];
const TUNER_BANDS: &[TunerBand] = &[TunerBand::Am, TunerBand::Fm];

/// The query of the value. `None` for the selects that depend on the setup or the generation.
pub(super) const fn query(kind: SelectKind) -> Option<Query> {
    use SelectKind as S;
    Some(match kind {
        S::SoundMode => Query::SoundMode,
        S::InputSource => Query::Source,
        S::ReferenceLevelOffset => Query::ReferenceLevel,
        S::DynamicVolume => Query::DynamicVolume,
        S::Dimmer => Query::Dimmer,
        S::EcoMode => Query::Eco,
        S::MonitorOutput => Query::HdmiOutput,
        S::SpeakerPreset => Query::SpeakerPreset,
        S::PictureMode => Query::PictureMode,
        S::DigitalCodec => Query::DigitalCodec,
        S::DiracFilter => Query::DiracFilter,
        S::MultiEq => Query::MultEq,
        S::QuickSelect => Query::QuickSelect,
        S::BluetoothOutput => Query::BluetoothTransmitter,
        S::TunerBand | S::TunerPreset | S::NetworkFavorite => return None,
    })
}

/// The receiver may have the value (see `DeviceConfig::offers_query`), and the setup and the
/// connection allow it.
pub fn available(cfg: &DeviceConfig, kind: SelectKind) -> bool {
    query(kind).is_none_or(|query| cfg.offers_query(query)) && allowed(cfg, kind)
}

/// The setup and the receiver allow the select: the Dirac filter needs the Dirac setup option, the
/// quick select its first slot (see `DeviceConfig::has_quick_select`), the network favorites a
/// receiver before HEOS, and the tuner band and presets a receiver that may have a tuner. The
/// driver must get the value (see `DeviceConfig::reads_value`).
fn allowed(cfg: &DeviceConfig, kind: SelectKind) -> bool {
    let setup = match kind {
        SelectKind::DiracFilter => cfg.has_dirac(),
        SelectKind::QuickSelect => cfg.has_quick_select(1),
        SelectKind::NetworkFavorite => cfg.offers(Feature::Spec(SpecFeature::NetworkAudio)),
        SelectKind::TunerBand | SelectKind::TunerPreset => cfg.offers(Feature::Tuner),
        _ => true,
    };
    // Without a query, the value comes on telnet only.
    setup
        && query(kind).map_or(cfg.use_telnet, |query| {
            cfg.reads_value(query, before_read(kind))
        })
}

/// The six selects that the Python integration has without telnet come before the receiver is
/// read.
const fn before_read(kind: SelectKind) -> BeforeRead {
    match kind {
        SelectKind::SoundMode
        | SelectKind::InputSource
        | SelectKind::ReferenceLevelOffset
        | SelectKind::DynamicVolume
        | SelectKind::Dimmer
        | SelectKind::EcoMode => BeforeRead::Shown,
        _ => BeforeRead::Hidden,
    }
}

/// The attributes of a select. `None`: not in the send.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectAttrs {
    pub state: Option<lib::SelectState>,
    pub current_option: Option<String>,
    pub options: Option<Vec<String>>,
}

impl Attributes for SelectAttrs {
    type Update = lib::SelectUpdate;

    /// An empty option ([`EMPTY`]) and an empty list of options are taken out.
    fn keep_known(&mut self, known: &Self) {
        if self.state == Some(lib::SelectState::Unavailable) {
            return;
        }
        take_unknown(
            &mut self.current_option,
            known.current_option.as_ref(),
            |o| o == EMPTY,
        );
        take_unknown(&mut self.options, known.options.as_ref(), Vec::is_empty);
    }

    fn drop_same(&mut self, known: &Self) {
        let Self {
            state,
            current_option,
            options,
        } = self;
        drop_same(state, known.state.as_ref());
        drop_same(current_option, known.current_option.as_ref());
        drop_same(options, known.options.as_ref());
    }

    fn update(&self) -> lib::SelectUpdate {
        let Self {
            state,
            current_option,
            options,
        } = self;
        let mut update = lib::SelectUpdate::new();
        if let Some(state) = *state {
            update = update.state(state);
        }
        if let Some(option) = current_option {
            update = update.current_option(option.as_str());
        }
        if let Some(options) = options {
            update = update.options(options.iter().map(String::as_str));
        }
        update
    }

    fn store(self, known: &mut Self) {
        let Self {
            state,
            current_option,
            options,
        } = self;
        store(state, &mut known.state);
        store(current_option, &mut known.current_option);
        store(options, &mut known.options);
    }
}

/// The state of a select: `ON` when connected.
const fn state(v: &View<'_>) -> lib::SelectState {
    if v.connected {
        lib::SelectState::On
    } else {
        lib::SelectState::Unavailable
    }
}

/// The attributes of a select.
pub fn attributes(v: &View<'_>, kind: SelectKind) -> SelectAttrs {
    let off = is_off(v);
    // While the receiver is off, only the input source keeps its options.
    if off && kind != SelectKind::InputSource {
        return SelectAttrs {
            state: Some(state(v)),
            current_option: Some(EMPTY.to_owned()),
            options: Some(vec![EMPTY.to_owned()]),
        };
    }
    let choices = choices(v, kind);
    let current = choices
        .current
        .filter(|_| !off)
        .unwrap_or_else(|| EMPTY.to_owned());
    SelectAttrs {
        state: Some(state(v)),
        current_option: Some(current),
        options: Some(choices.options),
    }
}

/// The state and the current option of a select, without its options.
fn current_attributes(v: &View<'_>, kind: SelectKind) -> SelectAttrs {
    let current = if is_off(v) { None } else { current(v, kind) };
    SelectAttrs {
        state: Some(state(v)),
        current_option: Some(current.unwrap_or_else(|| EMPTY.to_owned())),
        options: None,
    }
}

/// The groups that the state and the current option of a select read.
pub const fn groups(kind: SelectKind) -> Dirty {
    match kind {
        SelectKind::SoundMode => Dirty::SOUND_MODE.or(Dirty::SOUND_MODES),
        SelectKind::InputSource => Dirty::SOURCE.or(Dirty::SOURCES),
        SelectKind::ReferenceLevelOffset => Dirty::REFERENCE_LEVEL,
        SelectKind::DynamicVolume => Dirty::DYNAMIC_VOLUME,
        SelectKind::Dimmer => Dirty::DIMMER,
        SelectKind::EcoMode => Dirty::ECO,
        SelectKind::MonitorOutput => Dirty::VIDEO,
        SelectKind::SpeakerPreset => Dirty::SPEAKER_PRESET,
        SelectKind::PictureMode => Dirty::PICTURE,
        SelectKind::DigitalCodec => Dirty::DIGITAL_CODEC,
        SelectKind::DiracFilter => Dirty::DIRAC,
        SelectKind::MultiEq => Dirty::MULTI_EQ,
        SelectKind::QuickSelect => Dirty::QUICK_SELECT,
        SelectKind::TunerBand | SelectKind::TunerPreset => Dirty::TUNER,
        SelectKind::BluetoothOutput => Dirty::BLUETOOTH,
        // It has no current option.
        SelectKind::NetworkFavorite => Dirty::POWER,
    }
}

/// The groups that the options of a select read, with [`Dirty::POWER`]: the options of the other
/// selects are fixed or come from the configuration.
const fn list_groups(kind: SelectKind) -> Dirty {
    let list = match kind {
        SelectKind::SoundMode => Dirty::SOUND_MODES,
        SelectKind::InputSource => Dirty::SOURCES,
        SelectKind::DiracFilter => Dirty::DIRAC,
        // `Manual` is an option only while it is active.
        SelectKind::MultiEq => Dirty::MULTI_EQ,
        SelectKind::QuickSelect => Dirty::QUICK_SELECT,
        _ => Dirty::NONE,
    };
    list.or(Dirty::POWER)
}

/// The groups that a select reads.
pub const fn all_groups(kind: SelectKind) -> Dirty {
    groups(kind).or(list_groups(kind))
}

/// The attributes of a select that depend on the dirty groups. `None` if none of them changed.
/// The options are built only if their groups are dirty.
pub fn change(v: &View<'_>, kind: SelectKind, dirty: Dirty) -> Option<SelectAttrs> {
    if dirty.any(list_groups(kind)) {
        Some(attributes(v, kind))
    } else if dirty.any(groups(kind)) {
        Some(current_attributes(v, kind))
    } else {
        None
    }
}

/// The current option of the select. Options that it does not need are not built.
pub fn current(v: &View<'_>, kind: SelectKind) -> Option<String> {
    build(v, kind, false).current
}

/// All options of the select and the current one.
pub fn choices(v: &View<'_>, kind: SelectKind) -> Choices {
    build(v, kind, true)
}

/// The current option of the select, and all its options if `with_options` is true. Without
/// them, `options` can be empty.
#[expect(
    clippy::too_many_lines,
    reason = "one match with an arm for each select kind"
)]
fn build(v: &View<'_>, kind: SelectKind, with_options: bool) -> Choices {
    let zone = v.state.zone(Zone::Main);
    let device = v.state.device();
    match kind {
        SelectKind::SoundMode => {
            let mut options: Vec<String> = Vec::new();
            if with_options {
                let entries: &[SoundModeEntry] = device.sound_modes.as_slice();
                let mut seen = std::collections::HashSet::with_capacity(entries.len());
                options.reserve(entries.len());
                for entry in entries {
                    if seen.insert(entry.name.as_str()) {
                        options.push(entry.name.clone());
                    }
                }
            }
            // Without telnet, or on a receiver without a list, the groups with a select code are
            // the choices.
            if with_options && options.is_empty() && v.sound_groups {
                options.extend(
                    SoundModeGroup::ALL
                        .iter()
                        .filter(|g| **g == group_option(**g))
                        .filter_map(|g| g.select_code())
                        .map(str::to_owned),
                );
            }
            // The receiver reports its own text for the active mode: `active_sound_mode` maps it to
            // an option.
            Choices {
                options,
                current: v.sound_mode.map(str::to_owned),
            }
        }
        SelectKind::InputSource => {
            let current = zone.source.as_ref().map(|source| source_label(v, source));
            Choices {
                options: if with_options {
                    source_options(v)
                        .map(|(_, label)| label.into_owned())
                        .collect()
                } else {
                    Vec::new()
                },
                current,
            }
        }
        SelectKind::DiracFilter => {
            let labels = dirac_labels(v);
            let position = device
                .dirac_filter
                .and_then(|filter| DIRAC_FILTERS.iter().position(|f| *f == filter));
            // Only slots with a filter can be selected. The active one is always shown.
            let options = labels
                .iter()
                .enumerate()
                .filter(|(i, _)| {
                    with_options
                        && (device
                            .dirac_slot(DIRAC_FILTERS[*i])
                            .is_none_or(DiracSlot::has_filter)
                            || position == Some(*i))
                })
                .map(|(_, label)| label.clone())
                .collect();
            Choices {
                options,
                current: position.map(|i| labels[i].clone()),
            }
        }
        SelectKind::SpeakerPreset => enum_choices(
            with_options,
            SpeakerPreset::ALL,
            device.speaker_preset,
            |x| match x {
                SpeakerPreset::One => "1",
                _ => "2",
            },
        ),
        SelectKind::ReferenceLevelOffset => enum_choices(
            with_options,
            ReferenceLevelOffset::ALL,
            device.reference_level_offset,
            ReferenceLevelOffset::label,
        ),
        SelectKind::DynamicVolume => enum_choices(
            with_options,
            DynamicVolume::ALL,
            device.dynamic_volume,
            DynamicVolume::label,
        ),
        SelectKind::Dimmer => enum_choices(
            with_options,
            DimmerMode::ALL,
            device.dimmer,
            DimmerMode::label,
        ),
        SelectKind::EcoMode => {
            enum_choices(with_options, ECO_MODES, device.eco_mode, EcoMode::label)
        }
        SelectKind::MonitorOutput => enum_choices(
            with_options,
            HdmiOutput::ALL,
            device.video_settings.hdmi_output,
            HdmiOutput::label,
        ),
        SelectKind::PictureMode => enum_choices(
            with_options,
            PictureMode::ALL,
            device.picture_settings.mode,
            PictureMode::label,
        ),
        SelectKind::DigitalCodec => enum_choices(
            with_options,
            DigitalCodec::ALL,
            device.digital_codec,
            DigitalCodec::label,
        ),
        SelectKind::MultiEq => {
            let mut c = enum_choices(
                with_options,
                MULTI_EQ_MODES,
                device.multi_eq,
                MultiEq::label,
            );
            // `Manual` cannot be selected, but it is shown while it is active.
            if with_options && device.multi_eq == Some(MultiEq::Manual) {
                c.options.push(MultiEq::Manual.label().to_owned());
            }
            c
        }
        SelectKind::TunerBand => enum_choices(
            with_options,
            TUNER_BANDS,
            device.tuner.band,
            TunerBand::label,
        ),
        SelectKind::BluetoothOutput => enum_choices(
            with_options,
            BluetoothOutputMode::ALL,
            device.bluetooth_output,
            BluetoothOutputMode::label,
        ),
        SelectKind::NetworkFavorite => Choices {
            options: if with_options {
                network_favorite_labels(v).map(|(_, label)| label).collect()
            } else {
                Vec::new()
            },
            current: None,
        },
        SelectKind::TunerPreset if !with_options => Choices {
            options: Vec::new(),
            current: device.tuner.preset.and_then(|n| tuner_preset_label(v, n)),
        },
        SelectKind::TunerPreset => {
            let current = device.tuner.preset;
            let mut found = None;
            let options = tuner_preset_labels(v)
                .map(|(n, label)| {
                    if Some(n) == current {
                        found = Some(label.clone());
                    }
                    label
                })
                .collect();
            Choices {
                options,
                current: found,
            }
        }
        SelectKind::QuickSelect => {
            let labels = quick_select_labels(v);
            let current = zone
                .quick_select
                .and_then(|n| labels.get(usize::from(n).checked_sub(1)?).cloned());
            Choices {
                options: labels,
                current,
            }
        }
    }
}

/// The number of the quick select with this shown name, from 1.
fn quick_select_number(labels: &[String], option: &str) -> Option<u8> {
    let index = labels.iter().position(|label| label == option)?;
    u8::try_from(index + 1).ok()
}

/// The shown names of the quick selects: the name that the user gave it, else `Quick Select n`
/// (`Smart Select n` on a Marantz receiver). All names differ, so that each slot can be selected:
/// see [`slot_labels`].
fn quick_select_labels(v: &View<'_>) -> Vec<String> {
    let names = &v.state.device().quick_select_names;
    let kind = if v.cfg.is_denon { "Quick" } else { "Smart" };
    let reported = u8::try_from(names.len()).unwrap_or(u8::MAX);
    let count = v.cfg.quick_select_slots(reported);
    slot_labels(names, usize::from(count), kind)
}

/// The shown names of the first `count` quick selects.
///
/// A slot without a name gets `{kind} Select n`. A name that is equal to the name of another slot
/// gets its slot in parentheses, for example `Movie (Quick Select 2)`. All names differ in the
/// end, see [`make_unique`].
fn slot_labels(names: &[Option<String>], count: usize, kind: &str) -> Vec<String> {
    let mut labels: Vec<String> = (0..count)
        .map(|i| {
            names
                .get(i)
                .and_then(Option::as_deref)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map_or_else(|| format!("{kind} Select {}", i + 1), str::to_owned)
        })
        .collect();
    make_unique(&mut labels, |label, i| {
        let _ = write!(label, " ({kind} Select {})", i + 1);
    });
    labels
}

/// Make all `labels` differ. `add_own_text` appends a text to the label with this index. The text
/// is in parentheses, and no other label gets the same text. A label that is equal to another
/// label gets its text. This step runs again while two labels are equal.
fn make_unique<L: AsRef<str>>(labels: &mut [L], mut add_own_text: impl FnMut(&mut L, usize)) {
    // The labels that are equal to another label. Nothing is allocated while all labels differ.
    let mut shared = Vec::new();
    // Two labels that both end with their own text differ, and each round adds it to at least one
    // label that does not end with it. So one round for each label is enough.
    for _ in 0..labels.len() {
        shared.extend((0..labels.len()).filter(|&i| {
            let label = labels[i].as_ref();
            labels
                .iter()
                .enumerate()
                .any(|(j, other)| j != i && other.as_ref() == label)
        }));
        if shared.is_empty() {
            break;
        }
        for &i in &shared {
            add_own_text(&mut labels[i], i);
        }
        shared.clear();
    }
}

/// The network favorites with their number from 1: `n name` for the ones with a stored name.
/// While no names are known, `Favorite n` for all of them.
fn network_favorite_labels(v: &View<'_>) -> impl Iterator<Item = (u8, String)> {
    let favorites = &v.cfg.network_favorite_names;
    let named = |i: usize| {
        favorites
            .get(i)
            .map(String::as_str)
            .filter(|name| !name.is_empty())
    };
    let count = v.cfg.network_favorites().unwrap_or(0);
    let any = (0..usize::from(count)).any(|i| named(i).is_some());
    (1..=count).filter_map(move |n| match named(usize::from(n - 1)) {
        Some(name) => Some((n, format!("{n} {name}"))),
        None if !any => Some((n, format!("Favorite {n}"))),
        None => None,
    })
}

/// The tuner presets with their number from 1: `n name`, or `n frequency` for a preset without a
/// name, as stored. While no presets are known, `Preset n` for all 56.
fn tuner_preset_labels(v: &View<'_>) -> impl Iterator<Item = (u8, String)> {
    let any = v.cfg.tuner_preset_names.iter().any(|p| !p.is_empty());
    (1..=MAX_TUNER_PRESET).filter_map(move |n| preset_label(v, n, any).map(|label| (n, label)))
}

/// The label of one tuner preset. `None` if the select does not offer it.
fn tuner_preset_label(v: &View<'_>, n: u8) -> Option<String> {
    let any = v.cfg.tuner_preset_names.iter().any(|p| !p.is_empty());
    preset_label(v, n, any)
}

/// `any`: some preset has a stored text.
fn preset_label(v: &View<'_>, n: u8, any: bool) -> Option<String> {
    let text = n
        .checked_sub(1)
        .and_then(|i| v.cfg.tuner_preset_names.get(usize::from(i)))
        .filter(|p| !p.is_empty());
    match text {
        Some(text) => Some(format!("{n} {text}")),
        None if !any && (1..=MAX_TUNER_PRESET).contains(&n) => Some(format!("Preset {n}")),
        None => None,
    }
}

fn enum_choices<T: Copy>(
    with_options: bool,
    all: &[T],
    current: Option<T>,
    label: fn(T) -> &'static str,
) -> Choices {
    Choices {
        options: if with_options {
            all.iter().map(|v| label(*v).to_owned()).collect()
        } else {
            Vec::new()
        },
        current: current.map(|v| label(v).to_owned()),
    }
}

/// The options of the Dirac filter, in the order of `DIRAC_FILTERS`. A slot shows the name that the
/// filter was saved with, else `Slot 1` to `Slot 3` as the Python integration. A label that two
/// options share gets the slot label in parentheses, for example `Cinema (Slot 2)`. All labels
/// differ in the end, see [`make_unique`].
fn dirac_labels(v: &View<'_>) -> Vec<String> {
    let device = v.state.device();
    let mut labels: Vec<String> = DIRAC_FILTERS
        .iter()
        .map(|&filter| {
            device
                .dirac_slot(filter)
                .and_then(|slot| slot.name.as_deref())
                .map_or_else(|| filter.label().to_owned(), str::to_owned)
        })
        .collect();
    make_unique(&mut labels, |label, i| {
        let _ = write!(label, " ({})", DIRAC_FILTERS[i].label());
    });
    labels
}

/// The Dirac filter of `option`. `labels` are the shown names of [`dirac_labels`]. The first match
/// counts: the shown name, then the name of the Python integration (`Slot 2`), then the shown
/// name without regard to the case of ASCII letters.
fn dirac_filter(labels: &[String], option: &str) -> Option<DiracFilter> {
    let option = option.trim();
    let filters = || DIRAC_FILTERS.iter().copied();
    let shown = |same: fn(&str, &str) -> bool| {
        filters()
            .zip(labels)
            .find(|(_, label)| same(label, option))
            .map(|(filter, _)| filter)
    };
    shown(|label, option| label == option)
        .or_else(|| filters().find(|filter| filter.label() == option))
        .or_else(|| shown(|label, option| label.eq_ignore_ascii_case(option)))
}

/// Sources to show: the source and the shown name. A name that two shown sources share gets the
/// telnet name, else the display name, for example `TV (SAT/CBL)`, so that each source can be
/// selected. All names differ, see [`source_labels`].
pub fn source_options<'a>(v: &'a View<'_>) -> impl Iterator<Item = (&'a Source, Cow<'a, str>)> {
    let mut labels = source_labels(v, None).map(Vec::into_iter);
    shown_sources(v).map(move |s| {
        let label = labels
            .as_mut()
            .and_then(Iterator::next)
            .unwrap_or_else(|| Cow::Borrowed(s.shown_name()));
        (&s.source, label)
    })
}

/// The shown source with the name `name`. A name that is not in the list gives the error of
/// [`unknown_option`].
pub fn find_source<'a>(v: &'a View<'_>, name: &str) -> Result<&'a Source, ServiceError> {
    source_options(v)
        .find(|(_, label)| label == name)
        .map(|(source, _)| source)
        .ok_or_else(|| unknown_option(name))
}

fn shown_sources<'a>(v: &'a View<'_>) -> impl Iterator<Item = &'a SourceInfo> {
    v.state
        .device()
        .sources
        .as_slice()
        .iter()
        .filter(|s| v.cfg.show_all_inputs || s.in_use != Some(false))
}

/// The names of the shown sources and then of `hidden`, the current source when it is not shown.
/// `None`: no two of them have the same name, so each source shows its name.
///
/// A name that two of the sources share gets the telnet name of the source, else its display
/// name, in parentheses. All names differ in the end, see [`make_unique`].
fn source_labels<'a>(v: &'a View<'_>, hidden: Option<&'a SourceInfo>) -> Option<Vec<Cow<'a, str>>> {
    let sources = || shown_sources(v).chain(hidden);
    let shared = sources().enumerate().any(|(i, s)| {
        sources()
            .skip(i + 1)
            .any(|other| other.shown_name() == s.shown_name())
    });
    if !shared {
        return None;
    }
    let mut labels: Vec<Cow<'a, str>> = sources().map(|s| Cow::Borrowed(s.shown_name())).collect();
    make_unique(&mut labels, |label, i| {
        if let Some(s) = sources().nth(i) {
            let text = s
                .source
                .select_text()
                .unwrap_or_else(|| s.source.display_name());
            let _ = write!(label.to_mut(), " ({text})");
        }
    });
    Some(labels)
}

/// Shown name of a source, as [`source_options`] gives it. A source that is not shown can be the
/// current one: its name differs from the names of the shown sources too.
pub fn source_label(v: &View<'_>, source: &Source) -> String {
    let Some(s) = v.state.device().sources.get(source) else {
        return source.display_name().to_owned();
    };
    let index = shown_sources(v).position(|shown| shown.source == s.source);
    let label = source_labels(v, index.is_none().then_some(s)).and_then(|mut labels| {
        let last = labels.len().checked_sub(1)?;
        Some(labels.swap_remove(index.unwrap_or(last)))
    });
    label.map_or_else(|| s.shown_name().to_owned(), Cow::into_owned)
}

enum SoundModeChoice<'a> {
    Entry(&'a SoundModeEntry),
    /// A group with a select code.
    Group(SoundModeGroup),
}

/// A name from the receiver list first, then the name of a group with a select code, then a list
/// name that the library knows, if its group has a select code. The Remote can send a name from
/// the list it got before the receiver list arrived or changed.
fn sound_mode_choice<'a>(modes: &'a [SoundModeEntry], option: &str) -> Option<SoundModeChoice<'a>> {
    modes
        .iter()
        .find(|e| e.name == option)
        .map(SoundModeChoice::Entry)
        .or_else(|| {
            SoundModeGroup::from_select_code(option)
                .or_else(|| {
                    SoundModeGroup::from_list_name(option).filter(|g| g.select_code().is_some())
                })
                .map(SoundModeChoice::Group)
        })
}

fn find<T: Copy>(all: &[T], label: fn(T) -> &'static str, option: &str) -> Option<T> {
    all.iter().copied().find(|v| label(*v) == option)
}

/// The error for an option that is not in the list.
fn unknown_option(option: &str) -> ServiceError {
    ServiceError::Blocked(BlockReason::Text(format!(
        "Unknown option: {}",
        RemoteText(option)
    )))
}

/// Select an option. Setters return when the line is written. An option that is not in the list
/// is `Blocked`, and nothing is sent, and no filter mark is set.
///
/// The filter mark of `expected` is set around the send of an option after which the Dirac Live
/// filter of the state can be old: a speaker preset and a Dirac Live filter slot
/// ([`Expected::mark_select`]), and after the start a source, which can turn the main zone on
/// ([`Expected::mark_main_on`]). The actor is told when the send has ended, see
/// [`Expected::tell_marks`].
pub async fn select_option(
    avr: &Avr,
    v: &View<'_>,
    expected: &Expected,
    kind: SelectKind,
    option: &str,
) -> Result<(), ServiceError> {
    // The Remote can send a name of an older list, for example from an activity. The answer is
    // OK, see `ServiceError::answers_ok`.
    let invalid = || unknown_option(option);
    match kind {
        SelectKind::SoundMode => {
            let main = avr.zone(Zone::Main)?;
            let modes = v.state.device().sound_modes.as_slice();
            match sound_mode_choice(modes, option).ok_or_else(invalid)? {
                SoundModeChoice::Entry(entry) => main.select_sound_mode_entry(entry).await?,
                SoundModeChoice::Group(group) => main.select_sound_mode_group(group).await?,
            }
        }
        SelectKind::InputSource => {
            let source = find_source(v, option)?;
            let _mark = expected.mark_main_on();
            avr.zone(Zone::Main)?.select_source(source).await?;
        }
        SelectKind::DiracFilter => {
            let filter = dirac_filter(&dirac_labels(v), option).ok_or_else(invalid)?;
            let _mark = (filter != DiracFilter::Off).then(|| expected.mark_select());
            avr.dirac()?.set_filter(filter).await?;
        }
        SelectKind::SpeakerPreset => {
            let x = match option.trim() {
                "1" => SpeakerPreset::One,
                "2" => SpeakerPreset::Two,
                _ => return Err(invalid()),
            };
            let _mark = expected.mark_select();
            avr.sound().set_speaker_preset(x).await?;
        }
        SelectKind::ReferenceLevelOffset => {
            let x = find(
                ReferenceLevelOffset::ALL,
                ReferenceLevelOffset::label,
                option,
            )
            .ok_or_else(invalid)?;
            avr.audyssey().set_reference_level_offset(x).await?;
        }
        SelectKind::DynamicVolume => {
            let x = find(DynamicVolume::ALL, DynamicVolume::label, option).ok_or_else(invalid)?;
            avr.audyssey().set_dynamic_volume(x).await?;
        }
        SelectKind::Dimmer => {
            let x = find(DimmerMode::ALL, DimmerMode::label, option).ok_or_else(invalid)?;
            avr.device().set_dimmer(x).await?;
        }
        SelectKind::EcoMode => {
            let x = find(ECO_MODES, EcoMode::label, option).ok_or_else(invalid)?;
            avr.device().set_eco_mode(x).await?;
        }
        SelectKind::MonitorOutput => {
            let x = find(HdmiOutput::ALL, HdmiOutput::label, option).ok_or_else(invalid)?;
            avr.video().set_hdmi_output(x).await?;
        }
        SelectKind::PictureMode => {
            let x = find(PictureMode::ALL, PictureMode::label, option).ok_or_else(invalid)?;
            avr.video().set_picture_mode(x).await?;
        }
        SelectKind::DigitalCodec => {
            let x = find(DigitalCodec::ALL, DigitalCodec::label, option).ok_or_else(invalid)?;
            avr.device().set_digital_codec(x).await?;
        }
        SelectKind::MultiEq => {
            let x = find(MULTI_EQ_MODES, MultiEq::label, option).ok_or_else(invalid)?;
            avr.audyssey().set_multi_eq(x).await?;
        }
        SelectKind::TunerBand => {
            let x = find(TUNER_BANDS, TunerBand::label, option).ok_or_else(invalid)?;
            avr.tuner().set_band(x).await?;
        }
        SelectKind::BluetoothOutput => {
            let x = find(BluetoothOutputMode::ALL, BluetoothOutputMode::label, option)
                .ok_or_else(invalid)?;
            avr.device().set_bluetooth_output(x).await?;
        }
        SelectKind::NetworkFavorite => {
            let (number, _) = network_favorite_labels(v)
                .find(|(_, label)| label == option)
                .ok_or_else(invalid)?;
            let play = NetworkAudioCommand::Preset(number);
            avr.send(Zone::Main, Command::NetworkAudio(play)).await?;
        }
        SelectKind::TunerPreset => {
            let (number, _) = tuner_preset_labels(v)
                .find(|(_, label)| label == option)
                .ok_or_else(invalid)?;
            // Older receivers use `A1` to `G8`, receivers of the current specs `01` to `56`. The
            // saved form is used until the receiver shows its form. Without a form nothing is
            // sent: a wrong form selects another preset.
            avr.tuner()
                .select_preset(number, v.cfg.tuner_preset_form())
                .await?;
        }
        SelectKind::QuickSelect => {
            let number =
                quick_select_number(&quick_select_labels(v), option).ok_or_else(invalid)?;
            avr.zone(Zone::Main)?.select_quick_select(number).await?;
        }
    }
    Ok(())
}

/// The select entity `kind` of a receiver.
pub fn entity(cfg: &DeviceConfig, kind: SelectKind) -> lib::Entity<lib::Select> {
    let kind = EntityKind::Select(kind);
    lib::Select::entity(kind.entity_id(cfg.key()), entity_name(&cfg.name, kind))
}

/// What a select command does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectOp {
    /// Select the option with this text.
    Option(String),
    /// The first option.
    First,
    /// The last option.
    Last,
    /// The option after the current one. With `cycle`, the first one after the last one.
    Next { cycle: bool },
    /// The option before the current one. With `cycle`, the last one before the first one.
    Previous { cycle: bool },
}

/// Map a select command of the library to its name for the log and its operation. The library
/// has checked the parameters. The name is the command id of the library, see
/// [`lib::SelectCommand::name`], also for a command that this driver does not know: that command
/// sends nothing and is answered OK, see [`unknown`].
pub fn parse(cmd: lib::SelectCommand) -> (&'static str, Result<SelectOp, ServiceError>) {
    use lib::SelectCommand as C;
    let name = cmd.name();
    let op = match cmd {
        C::Option(option) => SelectOp::Option(option),
        C::First => SelectOp::First,
        C::Last => SelectOp::Last,
        C::Next { cycle, .. } => SelectOp::Next { cycle },
        C::Previous { cycle, .. } => SelectOp::Previous { cycle },
        _ => return unknown(name),
    };
    (name, Ok(op))
}

/// The parse of a command of the library that this driver does not know.
fn unknown(name: &'static str) -> (&'static str, Result<SelectOp, ServiceError>) {
    crate::entities::no_command(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use denon_marantz::MAX_QUICK_SELECT;

    /// A command of the library that this driver does not know is `Blocked`: the answer is OK.
    #[test]
    fn an_unknown_command_answers_ok() {
        let (name, op) = unknown("new_command");
        assert_eq!("new_command", name);
        let e = op.expect_err("no operation");
        assert_eq!(crate::entities::media_player::no_command("new_command"), e);
        assert!(e.answers_ok());
    }

    fn labels() -> Vec<String> {
        ["Quick Select 1", "Movie night", "Quick Select 3"]
            .map(str::to_owned)
            .to_vec()
    }

    #[test]
    fn network_favorites_show_their_names_or_numbers() {
        use crate::config_store::CommApiVersion;
        let mut cfg = crate::entities::tests::cfg(true, true);
        let mut state = State::new(true);
        let labels = |cfg: &DeviceConfig, state: &State| {
            let v = View {
                state,
                cfg,
                connected: true,
                artwork_url: None,
                paused: false,
                sound_mode: None,
                sound_groups: true,
                heos: None,
                position: None,
                play_state_pending: false,
                keep_position: false,
            };
            network_favorite_labels(&v).collect::<Vec<_>>()
        };
        let all = labels(&cfg, &state);
        assert_eq!(56, all.len());
        assert_eq!((1, "Favorite 1".to_owned()), all[0]);
        cfg.comm_api_version = CommApiVersion::parse("0300");
        assert_eq!(36, labels(&cfg, &state).len());
        let other = DeviceConfig {
            is_denon: !cfg.is_denon,
            ..cfg.clone()
        };
        assert_eq!(36, labels(&other, &state).len(), "both brands");
        for line in ["NSH00Radio 1   ", "NSH02  Jazz"] {
            let message = denon_marantz::proto::telnet::Message::parse(line).expect("message");
            state.apply_message(&message);
        }
        // The select shows the stored names, not the ones of the state.
        assert_eq!(36, labels(&cfg, &state).len());
        let favorites = crate::device::discovery::Names::NetworkFavorites;
        cfg.network_favorite_names = favorites.merged(&cfg, &state).expect("new names");
        assert_eq!(None, favorites.merged(&cfg, &state));
        assert_eq!(
            vec![(1, "1 Radio 1".to_owned()), (3, "3 Jazz".to_owned())],
            labels(&cfg, &state)
        );
    }

    #[test]
    fn tuner_presets_show_their_names_or_frequencies() {
        let mut cfg = crate::entities::tests::cfg(true, true);
        let mut state = State::new(true);
        let v = |cfg: &DeviceConfig, state: &'_ State| -> Vec<(u8, String)> {
            let v = View {
                state,
                cfg,
                connected: true,
                artwork_url: None,
                paused: false,
                sound_mode: None,
                sound_groups: true,
                heos: None,
                position: None,
                play_state_pending: false,
                keep_position: false,
            };
            tuner_preset_labels(&v).collect()
        };
        let all = v(&cfg, &state);
        assert_eq!(
            (56, (1, "Preset 1".to_owned())),
            (all.len(), all[0].clone())
        );
        for line in ["OPTPN03KEXP     009250", "OPTPN05         010110", "TPAN03"] {
            let message = denon_marantz::proto::telnet::Message::parse(line).expect("message");
            state.apply_message(&message);
        }
        // A stored preset that the receiver did not report again stays.
        cfg.tuner_preset_names = vec!["Old".to_owned()];
        let presets = crate::device::discovery::Names::TunerPresets;
        cfg.tuner_preset_names = presets.merged(&cfg, &state).expect("new names");
        assert_eq!(None, presets.merged(&cfg, &state));
        assert_eq!(
            vec![
                (1, "1 Old".to_owned()),
                (3, "3 KEXP".to_owned()),
                (5, "5 101.10 MHz".to_owned())
            ],
            v(&cfg, &state)
        );
        // A preset that the receiver reported empty clears the stored text. A preset that it did
        // not report keeps its text, also after the last reported one.
        cfg.tuner_preset_names[1] = "0.00 MHz".to_owned();
        cfg.tuner_preset_names[3] = "Keep".to_owned();
        cfg.tuner_preset_names.push("Later".to_owned());
        let message = denon_marantz::proto::telnet::Message::parse("OPTPN02         000000")
            .expect("message");
        state.apply_message(&message);
        cfg.tuner_preset_names = presets.merged(&cfg, &state).expect("new names");
        assert_eq!(
            vec![
                (1, "1 Old".to_owned()),
                (3, "3 KEXP".to_owned()),
                (4, "4 Keep".to_owned()),
                (5, "5 101.10 MHz".to_owned()),
                (6, "6 Later".to_owned())
            ],
            v(&cfg, &state)
        );
        let view = View {
            state: &state,
            cfg: &cfg,
            connected: true,
            artwork_url: None,
            paused: false,
            sound_mode: None,
            sound_groups: true,
            heos: None,
            position: None,
            play_state_pending: false,
            keep_position: false,
        };
        let choices = choices(&view, SelectKind::TunerPreset);
        assert_eq!(Some("3 KEXP".to_owned()), choices.current);
    }

    #[test]
    fn a_quick_select_is_found_by_its_shown_name() {
        assert_eq!(Some(1), quick_select_number(&labels(), "Quick Select 1"));
        assert_eq!(Some(2), quick_select_number(&labels(), "Movie night"));
        assert_eq!(Some(3), quick_select_number(&labels(), "Quick Select 3"));
    }

    #[test]
    fn an_unknown_quick_select_is_refused() {
        assert_eq!(None, quick_select_number(&labels(), "Quick Select 2"));
        assert_eq!(None, quick_select_number(&labels(), ""));
    }

    #[test]
    fn quick_selects_with_the_same_name_get_their_slot() {
        let cfg = crate::entities::tests::cfg(true, true);
        let mut state = State::new(true);
        for line in [
            "PWON",
            "ZMON",
            "SSQSNZMAQS1 Movie",
            "SSQSNZMAQS2 Night",
            "SSQSNZMAQS3 Movie",
            "MSQUICK3",
        ] {
            let message = denon_marantz::proto::telnet::Message::parse(line).expect("message");
            state.apply_message(&message);
        }
        let view = View {
            state: &state,
            cfg: &cfg,
            connected: true,
            artwork_url: None,
            paused: false,
            sound_mode: None,
            sound_groups: true,
            heos: None,
            position: None,
            play_state_pending: false,
            keep_position: false,
        };
        let labels = quick_select_labels(&view);
        // The slots with their own name keep it.
        assert_eq!(
            [
                "Movie (Quick Select 1)",
                "Night",
                "Movie (Quick Select 3)",
                "Quick Select 4",
                "Quick Select 5"
            ],
            labels.as_slice()
        );
        assert_eq!(
            Some(1),
            quick_select_number(&labels, "Movie (Quick Select 1)")
        );
        assert_eq!(
            Some(3),
            quick_select_number(&labels, "Movie (Quick Select 3)")
        );
        assert_eq!(None, quick_select_number(&labels, "Movie"));
        let choices = choices(&view, SelectKind::QuickSelect);
        assert_eq!(labels, choices.options);
        assert_eq!(Some("Movie (Quick Select 3)".to_owned()), choices.current);
    }

    #[test]
    fn a_quick_select_name_with_the_slot_text_of_another_slot_stays_selectable() {
        let names = ["A", "A", "A (Quick Select 1)"].map(|name| Some(name.to_owned()));
        let labels = slot_labels(&names, 3, "Quick");
        assert_eq!(
            [
                "A (Quick Select 1) (Quick Select 1)",
                "A (Quick Select 2)",
                "A (Quick Select 1) (Quick Select 3)"
            ],
            labels.as_slice()
        );
        for (i, label) in labels.iter().enumerate() {
            assert_eq!(
                u8::try_from(i + 1).ok(),
                quick_select_number(&labels, label)
            );
        }
    }

    /// A quick select name: none, a short text, a default name, a text with slot texts at the
    /// end, or any text.
    fn quick_select_name() -> impl proptest::strategy::Strategy<Value = Option<String>> {
        use proptest::prelude::*;
        let slot_text = (
            "[AB]{0,2}",
            prop_oneof!["Quick", "Smart"],
            0_u8..8,
            1_usize..3,
        )
            .prop_map(|(text, kind, n, times)| {
                let mut name = text;
                for _ in 0..times {
                    let _ = write!(name, " ({kind} Select {n})");
                }
                name
            });
        prop_oneof![
            Just(None),
            "[AB ]{0,2}".prop_map(Some),
            "(Quick|Smart) Select [0-7]".prop_map(Some),
            slot_text.prop_map(Some),
            "\\PC{0,12}".prop_map(Some),
        ]
    }

    proptest::proptest! {
        #[test]
        fn quick_select_labels_differ_and_select_their_slot(
            names in proptest::collection::vec(quick_select_name(), 0..=usize::from(MAX_QUICK_SELECT)),
            count in 0..=usize::from(MAX_QUICK_SELECT),
            is_denon in proptest::bool::ANY,
        ) {
            use proptest::prelude::*;
            let kind = if is_denon { "Quick" } else { "Smart" };
            let labels = slot_labels(&names, count, kind);
            prop_assert_eq!(count, labels.len());
            let plain: Vec<String> = (0..count)
                .map(|i| {
                    names
                        .get(i)
                        .and_then(Option::as_deref)
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map_or_else(|| format!("{kind} Select {}", i + 1), str::to_owned)
                })
                .collect();
            for (i, label) in labels.iter().enumerate() {
                prop_assert_eq!(u8::try_from(i + 1).ok(), quick_select_number(&labels, label));
                prop_assert!(label.starts_with(plain[i].as_str()));
                // A name that does not start with the name of another slot stays as it is.
                let alone = plain
                    .iter()
                    .enumerate()
                    .all(|(j, other)| j == i || !plain[i].starts_with(other.as_str()));
                if alone {
                    prop_assert_eq!(&plain[i], label);
                }
            }
            // Names that all differ stay as they are.
            let differ = plain
                .iter()
                .enumerate()
                .all(|(i, name)| plain[..i].iter().all(|other| other != name));
            if differ {
                prop_assert_eq!(&plain, &labels);
            }
        }
    }

    /// The shown name selects its Dirac filter. The same name in another case selects it only when
    /// no shown name and no name of the Python integration is equal to the option.
    #[test]
    fn a_dirac_option_selects_the_exact_name_first() {
        let labels = ["cinema", "Cinema", "Slot 3", "Off"].map(str::to_owned);
        for (option, expected) in [
            ("cinema", Some(DiracFilter::Slot1)),
            ("Cinema", Some(DiracFilter::Slot2)),
            (" Cinema ", Some(DiracFilter::Slot2)),
            ("CINEMA", Some(DiracFilter::Slot1)),
            ("Slot 3", Some(DiracFilter::Slot3)),
            ("Slot 1", Some(DiracFilter::Slot1)),
            ("slot 3", Some(DiracFilter::Slot3)),
            ("off", Some(DiracFilter::Off)),
            ("Movie", None),
            ("", None),
        ] {
            assert_eq!(expected, dirac_filter(&labels, option), "{option:?}");
        }
        // A shown name wins over the name of the Python integration of another slot.
        let labels = ["Slot 2 (Slot 1)", "Slot 2 (Slot 2)", "slot 1", "Off"].map(str::to_owned);
        assert_eq!(Some(DiracFilter::Slot2), dirac_filter(&labels, "Slot 2"));
        assert_eq!(Some(DiracFilter::Slot3), dirac_filter(&labels, "slot 1"));
        assert_eq!(Some(DiracFilter::Slot1), dirac_filter(&labels, "Slot 1"));
        let labels = ["Cinema", "Slot 1", "Slot 3", "Off"].map(str::to_owned);
        assert_eq!(Some(DiracFilter::Slot2), dirac_filter(&labels, "Slot 1"));
    }

    /// Labels that are equal get their own text until all labels differ.
    #[test]
    fn make_unique_runs_until_all_labels_differ() {
        let unique = |names: &[&str]| {
            let mut labels: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
            make_unique(&mut labels, |label, i| {
                let _ = write!(label, " ({})", i + 1);
            });
            labels
        };
        assert_eq!(["A", "B", "C"], unique(&["A", "B", "C"]).as_slice());
        assert_eq!(
            ["A (2) (1)", "A (2) (2)", "A (3)"],
            unique(&["A (2)", "A", "A"]).as_slice()
        );
        assert_eq!(Vec::<String>::new(), unique(&[]));
    }

    #[test]
    fn the_current_option_of_the_speaker_preset_is_the_same_in_both_forms() {
        let cfg = crate::entities::tests::cfg(true, true);
        let mut state = State::new(true);
        for line in ["PWON", "ZMON", "SPPR 2"] {
            let message = denon_marantz::proto::telnet::Message::parse(line).expect("message");
            state.apply_message(&message);
        }
        let view = View {
            state: &state,
            cfg: &cfg,
            connected: true,
            artwork_url: None,
            paused: false,
            sound_mode: None,
            sound_groups: true,
            heos: None,
            position: None,
            play_state_pending: false,
            keep_position: false,
        };
        let kind = SelectKind::SpeakerPreset;
        let all = attributes(&view, kind);
        assert_eq!(Some("2"), all.current_option.as_deref());
        assert_eq!(
            all.current_option,
            current_attributes(&view, kind).current_option
        );
    }

    fn entry(name: &str) -> SoundModeEntry {
        SoundModeEntry {
            category: denon_marantz::proto::SoundModeCategory::Movie,
            index: 1,
            name: name.to_owned(),
        }
    }

    #[test]
    fn a_sound_mode_is_found_by_receiver_name_group_name_or_list_name() {
        let modes = [entry("Dolby Surround"), entry("Stereo")];
        assert!(matches!(
            sound_mode_choice(&modes, "Stereo"),
            Some(SoundModeChoice::Entry(e)) if e.name == "Stereo"
        ));
        // A group name from the list sent before the receiver list.
        assert!(matches!(
            sound_mode_choice(&modes, "MCH STEREO"),
            Some(SoundModeChoice::Group(SoundModeGroup::McHStereo))
        ));
        assert!(matches!(
            sound_mode_choice(&[], "stereo"),
            Some(SoundModeChoice::Group(SoundModeGroup::Stereo))
        ));
        assert!(sound_mode_choice(&modes, "Nonsense").is_none());
        // A list name that is not in the receiver list.
        assert!(matches!(
            sound_mode_choice(&[entry("Stereo")], "Dolby Surround"),
            Some(SoundModeChoice::Group(SoundModeGroup::DolbyDigital))
        ));
        // A group without a select code.
        assert!(sound_mode_choice(&[], "ALL ZONE STEREO").is_none());
    }

    #[test]
    fn the_audyssey_mode_options_can_be_selected() {
        for label in ["Off", "Flat", "L/R Bypass", "Reference"] {
            assert!(
                find(MULTI_EQ_MODES, MultiEq::label, label).is_some(),
                "{label}"
            );
        }
        // `Manual` is only reported by the receiver.
        assert!(find(MULTI_EQ_MODES, MultiEq::label, "Manual").is_none());
    }

    #[test]
    fn the_tuner_and_bluetooth_options_can_be_selected() {
        assert_eq!(
            Some(TunerBand::Fm),
            find(TUNER_BANDS, TunerBand::label, "FM")
        );
        assert!(find(TUNER_BANDS, TunerBand::label, "DAB").is_none());
        assert_eq!(
            Some(BluetoothOutputMode::BluetoothOnly),
            find(
                BluetoothOutputMode::ALL,
                BluetoothOutputMode::label,
                "Bluetooth Only"
            )
        );
    }
}
