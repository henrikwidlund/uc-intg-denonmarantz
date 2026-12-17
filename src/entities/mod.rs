// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Entities of one receiver: ids, definitions and attributes.
//!
//! Entity ids are the ones of the Python integration: `media_player.<key>`, `remote.<key>`,
//! `sensor.<kind>.<key>` and `select.<kind>.<key>`. The key is the MAC address of the receiver, or
//! its serial number for old receivers and Python configurations. The driver has more entities
//! than the Python integration: the other selects and sensors, the switches
//! (`switch.<kind>.<key>`) and the numbers (`number.<kind>.<key>`).

pub mod command;
pub mod media_player;
pub mod number;
pub mod remote;
pub mod select;
pub mod sensor;
pub mod simple_commands;
pub mod switch;

#[cfg(test)]
mod alloc_tests;
#[cfg(test)]
mod output_tests;

use crate::config_store::DeviceConfig;
use crate::errors::ServiceError;
use denon_marantz::State;
use denon_marantz::heos::PlayerState;
use serde_json::{Map, Value};
use std::collections::HashMap;
use uc_api::EntityType;
use uc_api::intg::AvailableIntgEntity;

/// What the entities show: the receiver state and the driver configuration.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag comes from another source"
)]
pub struct View<'a> {
    pub state: &'a State,
    pub cfg: &'a DeviceConfig,
    /// The receiver is connected.
    pub connected: bool,
    /// Address of the picture of what plays.
    pub artwork_url: Option<&'a str>,
    /// Network audio was paused with the pause command. The receiver does not tell a pause from a
    /// stop: the Python integration shows `PAUSED` in the same way.
    pub paused: bool,
    /// The option of the active sound mode. See `select::active_sound_mode`.
    pub sound_mode: Option<&'a str>,
    /// The sound mode groups are the choices while the receiver gave no list. With telnet, only
    /// after the answers of the start are in: until then, the list can still come.
    pub sound_groups: bool,
    /// The HEOS player, while HEOS is connected.
    pub heos: Option<&'a PlayerState>,
    /// Position in what plays on HEOS, at the time of the send: while HEOS plays, it counts on
    /// from the last position that HEOS reported. Its time goes out in
    /// `media_position_updated_at`.
    pub position: Option<media_player::Position>,
    /// The connection is in its start and has sent no media player state yet, no media command
    /// has worked, HEOS can give the play state (the main zone is on and plays network audio),
    /// and the controller has the state of a main zone that is on: the last media player state
    /// that the actor sent is `ON`, `PLAYING`, `PAUSED` or `BUFFERING`. While [`Self::heos`] has
    /// no play state, the media player leaves out its state: the controller keeps the one that
    /// it has. A wake-up then does not show `ON` for a short time. The first state of a new
    /// actor goes out: the controller has no state of a main zone that is on.
    pub play_state_pending: bool,
    /// The item on HEOS has the text of the last item with text that a send of the media player
    /// read from HEOS (see `media_player::same_shown_item`): the picture and the ids can differ. A
    /// position and a length that are not known are then left out: the controller keeps what it
    /// has.
    pub keep_position: bool,
}

/// Select entities of a receiver. The names are the ones of the Python integration.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, strum::AsRefStr, strum::EnumString, strum::VariantArray,
)]
#[strum(serialize_all = "snake_case")]
pub enum SelectKind {
    SoundMode,
    InputSource,
    ReferenceLevelOffset,
    DynamicVolume,
    Dimmer,
    EcoMode,
    MonitorOutput,
    SpeakerPreset,
    PictureMode,
    DigitalCodec,
    DiracFilter,
    // Not in the Python integration.
    MultiEq,
    QuickSelect,
    TunerBand,
    BluetoothOutput,
    NetworkFavorite,
    TunerPreset,
}

#[cfg(test)]
impl SelectKind {
    /// The Python integration has this select.
    pub const fn python(self) -> bool {
        (self as u8) < (Self::MultiEq as u8)
    }
}

/// Switch entities of a receiver. They are not in the Python integration.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, strum::AsRefStr, strum::EnumString, strum::VariantArray,
)]
#[strum(serialize_all = "snake_case")]
pub enum SwitchKind {
    ToneControl,
    DynamicEq,
    #[strum(serialize = "trigger_1")]
    Trigger1,
    #[strum(serialize = "trigger_2")]
    Trigger2,
    #[strum(serialize = "trigger_3")]
    Trigger3,
    BluetoothTransmitter,
}

/// Number entities of a receiver. They are not in the Python integration.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, strum::AsRefStr, strum::EnumString, strum::VariantArray,
)]
#[strum(serialize_all = "snake_case")]
pub enum NumberKind {
    Bass,
    Treble,
}

/// Sensor entities of a receiver. The names are the ones of the Python integration.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, strum::AsRefStr, strum::EnumString, strum::VariantArray,
)]
#[strum(serialize_all = "snake_case")]
pub enum SensorKind {
    VolumeDb,
    VolumeAbsolute,
    SoundMode,
    InputSource,
    Mute,
    Dimmer,
    EcoMode,
    SleepTimer,
    AudioDelay,
    AudioSignal,
    AudioSamplingRate,
    MonitorOutput,
    VideoHdmiSignalIn,
    VideoHdmiSignalOut,
    InputChannels,
    OutputChannels,
    MaxResolution,
    HdrInput,
    HdrOutput,
    PixelDepthInput,
    PixelDepthOutput,
    MaxFrlInput,
    MaxFrlOutput,
    ColorspaceInput,
    ColorspaceOutput,
    PictureMode,
    TunerFrequency,
    AllZoneStereo,
    DigitalCodec,
    // Not in the Python integration.
    DiracFilter,
    ProLogicMode,
    SurroundBackMode,
    FrontHeight,
    DynamicCompression,
    AutoFlagDetect,
    DialogLevelAdjust,
    DialogLevel,
    AudysseyDsx,
    StageWidth,
    StageHeight,
    HeightGain,
    InstaPrevue,
    BluetoothLevel,
    SoundModeCategory,
}

#[cfg(test)]
impl SensorKind {
    /// The Python integration has this sensor.
    pub const fn python(self) -> bool {
        (self as u8) < (Self::DiracFilter as u8)
    }
}

/// Entity of a receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntityKind {
    MediaPlayer,
    Remote,
    Select(SelectKind),
    Sensor(SensorKind),
    Switch(SwitchKind),
    Number(NumberKind),
}

impl EntityKind {
    /// Every entity kind, also those that a receiver does not have.
    pub fn every() -> impl Iterator<Item = Self> {
        use strum::VariantArray;
        [Self::MediaPlayer, Self::Remote]
            .into_iter()
            .chain(SelectKind::VARIANTS.iter().map(|&k| Self::Select(k)))
            .chain(SensorKind::VARIANTS.iter().map(|&k| Self::Sensor(k)))
            .chain(SwitchKind::VARIANTS.iter().map(|&k| Self::Switch(k)))
            .chain(NumberKind::VARIANTS.iter().map(|&k| Self::Number(k)))
    }

    /// Every entity that a receiver with this configuration has.
    pub fn all(cfg: &DeviceConfig) -> impl Iterator<Item = Self> + '_ {
        Self::every().filter(|kind| kind.has(cfg))
    }

    /// A receiver with this configuration has this entity.
    pub fn has(self, cfg: &DeviceConfig) -> bool {
        match self {
            Self::MediaPlayer | Self::Remote => true,
            Self::Select(k) => select::available(cfg, k),
            Self::Sensor(k) => sensor::available(cfg, k),
            Self::Switch(k) => switch::available(cfg, k),
            Self::Number(k) => number::available(cfg, k),
        }
    }

    pub const fn entity_type(self) -> EntityType {
        match self {
            Self::MediaPlayer => EntityType::MediaPlayer,
            Self::Remote => EntityType::Remote,
            Self::Select(_) => EntityType::Select,
            Self::Sensor(_) => EntityType::Sensor,
            Self::Switch(_) => EntityType::Switch,
            Self::Number(_) => EntityType::Number,
        }
    }

    /// Build the entity id for a device key.
    pub fn entity_id(self, key: &str) -> String {
        let mut id = String::new();
        self.write_entity_id(key, &mut id);
        id
    }

    /// Append the entity id for a device key to `out`.
    pub fn write_entity_id(self, key: &str, out: &mut String) {
        use std::fmt::Write;
        let ty = self.entity_type();
        let _ = match self {
            Self::MediaPlayer | Self::Remote => write!(out, "{ty}.{key}"),
            Self::Select(s) => write!(out, "{ty}.{}.{key}", s.as_ref()),
            Self::Sensor(s) => write!(out, "{ty}.{}.{key}", s.as_ref()),
            Self::Switch(s) => write!(out, "{ty}.{}.{key}", s.as_ref()),
            Self::Number(n) => write!(out, "{ty}.{}.{key}", n.as_ref()),
        };
    }

    /// Parse an entity id into the device key and the entity kind.
    pub fn parse(entity_id: &str) -> Option<(&str, Self)> {
        let (ty, rest) = entity_id.split_once('.')?;
        match ty {
            "media_player" => Some((rest, Self::MediaPlayer)),
            "remote" => Some((rest, Self::Remote)),
            "select" => {
                let (kind, key) = rest.split_once('.')?;
                Some((key, Self::Select(kind.parse().ok()?)))
            }
            "sensor" => {
                let (kind, key) = rest.split_once('.')?;
                Some((key, Self::Sensor(kind.parse().ok()?)))
            }
            "switch" => {
                let (kind, key) = rest.split_once('.')?;
                Some((key, Self::Switch(kind.parse().ok()?)))
            }
            "number" => {
                let (kind, key) = rest.split_once('.')?;
                Some((key, Self::Number(kind.parse().ok()?)))
            }
            _ => None,
        }
    }
}

/// Build the definition of one entity.
pub fn definition(cfg: &DeviceConfig, kind: EntityKind) -> AvailableIntgEntity {
    let entity = AvailableIntgEntity {
        entity_id: kind.entity_id(cfg.key()),
        device_id: None,
        entity_type: kind.entity_type(),
        device_class: None,
        name: HashMap::from([("en".to_string(), entity_name(&cfg.name, kind))]),
        icon: None,
        description: None,
        features: None,
        area: None,
        options: None,
        attributes: None,
    };
    match kind {
        EntityKind::MediaPlayer => media_player::definition(entity, cfg),
        EntityKind::Remote => remote::definition(entity, cfg),
        EntityKind::Select(_) => entity,
        EntityKind::Sensor(k) => sensor::definition(entity, k),
        EntityKind::Switch(_) => switch::definition(entity),
        EntityKind::Number(k) => number::definition(entity, k),
    }
}

/// Insert all attributes of an entity.
pub fn attributes(v: &View<'_>, kind: EntityKind, out: &mut Map<String, Value>) {
    match kind {
        EntityKind::MediaPlayer => media_player::attributes(v, out),
        EntityKind::Remote => {
            out.insert("state".into(), remote::state(v).into());
        }
        EntityKind::Select(k) => select::attributes(v, k, out),
        EntityKind::Sensor(k) => sensor::attributes(v, k, out),
        EntityKind::Switch(k) => switch::attributes(v, k, out),
        EntityKind::Number(k) => number::attributes(v, k, out),
    }
}

/// The media player attributes for what plays. The receiver gives the tuner and network audio
/// values for them late in its start.
const MEDIA_TEXTS: [&str; 4] = [
    "media_title",
    "media_artist",
    "media_album",
    "media_image_url",
];

/// The media player attributes of the position. They belong to the title: they are kept when
/// the title is kept. `media_position_updated_at` stays in the send, but the controller sends a
/// time only with a position (see `keep_changes` in `src/controller/devices.rs`): the Remote then
/// counts on from the position and time that it has, unless the state becomes `PLAYING` (see
/// `restamp_position` there).
const MEDIA_POSITION_ATTRS: [&str; 2] = ["media_position", "media_duration"];

/// Take the values that are not known out of the new attributes `attrs` of an entity, where
/// `cache` has a known value: an empty select option or option list, an empty sensor value
/// with its unit, the switch state `UNKNOWN`, a number without a value, and an empty sound
/// mode or sound mode list of the media player. An empty text of [`MEDIA_TEXTS`] of the media
/// player is taken out only if `attrs` and `cache` have the same `source`; when the title is
/// taken out, the attributes of [`MEDIA_POSITION_ATTRS`] are taken out too. For attributes that
/// come while the receiver has not answered all queries of its start. The other attributes
/// stay, also the `state` of an entity that is not a switch. Attributes with the state
/// `UNAVAILABLE` stay as they are.
pub fn keep_known(kind: EntityKind, cache: &Map<String, Value>, attrs: &mut Map<String, Value>) {
    let text = |map: &Map<String, Value>, name: &str, unknown: &str| {
        map.get(name).and_then(Value::as_str) == Some(unknown)
    };
    if text(attrs, "state", "UNAVAILABLE") {
        return;
    }
    // `name` of `attrs` is the text `unknown`, and `cache` has another value for it.
    let lost = |attrs: &Map<String, Value>, name: &str, unknown: &str| {
        text(attrs, name, unknown) && cache.contains_key(name) && !text(cache, name, unknown)
    };
    let empty_list = |map: &Map<String, Value>, name: &str| {
        map.get(name)
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
    };
    // `name` of `attrs` is an empty list, and `cache` has a list with entries for it.
    let lost_list = |attrs: &Map<String, Value>, name: &str| {
        empty_list(attrs, name) && cache.contains_key(name) && !empty_list(cache, name)
    };
    match kind {
        EntityKind::MediaPlayer => {
            if lost(attrs, "sound_mode", "") {
                attrs.remove("sound_mode");
            }
            if lost_list(attrs, "sound_mode_list") {
                attrs.remove("sound_mode_list");
            }
            // The texts of another source are not kept.
            if attrs.get("source") == cache.get("source") {
                // The position of a title that is not known yet would show 0 for a short time.
                if lost(attrs, "media_title", "") {
                    for name in MEDIA_POSITION_ATTRS {
                        attrs.remove(name);
                    }
                }
                for name in MEDIA_TEXTS {
                    if lost(attrs, name, "") {
                        attrs.remove(name);
                    }
                }
            }
        }
        EntityKind::Remote => {}
        EntityKind::Select(_) => {
            if lost(attrs, "current_option", sensor::EMPTY) {
                attrs.remove("current_option");
            }
            if lost_list(attrs, "options") {
                attrs.remove("options");
            }
        }
        EntityKind::Sensor(_) => {
            if lost(attrs, "value", sensor::EMPTY) {
                attrs.remove("value");
                attrs.remove("unit");
            }
        }
        EntityKind::Switch(_) => {
            let known = ["ON", "OFF"].iter().any(|on| text(cache, "state", on));
            if known && text(attrs, "state", "UNKNOWN") {
                attrs.remove("state");
            }
        }
        EntityKind::Number(_) => {
            let null = |map: &Map<String, Value>| map.get("value").is_some_and(Value::is_null);
            if null(attrs) && cache.contains_key("value") && !null(cache) {
                attrs.remove("value");
            }
        }
    }
}

/// Insert the attributes of an entity, but only the current option of a select with many
/// options. See [`select::current_attributes`].
pub fn current_attributes(v: &View<'_>, kind: EntityKind, out: &mut Map<String, Value>) {
    match kind {
        EntityKind::Select(k) => select::current_attributes(v, k, out),
        _ => attributes(v, kind, out),
    }
}

const fn entity_name_suffix(kind: EntityKind) -> &'static str {
    match kind {
        EntityKind::MediaPlayer => "",
        EntityKind::Remote => "Remote",
        EntityKind::Select(s) => select::name(s),
        EntityKind::Sensor(s) => sensor::name(s),
        EntityKind::Switch(s) => switch::name(s),
        EntityKind::Number(n) => number::name(n),
    }
}

/// The log name `name` of a command that is not supported (501), and its error with the name as
/// its text.
pub fn not_supported<N: AsRef<str>, T>(name: N) -> (N, Result<T, ServiceError>) {
    let error = ServiceError::NotSupported(name.as_ref().to_owned());
    (name, Err(error))
}

/// Name of an entity: the device name, then the name of the entity kind.
pub fn entity_name(device: &str, kind: EntityKind) -> String {
    let suffix = entity_name_suffix(kind);
    if suffix.is_empty() {
        device.to_string()
    } else {
        format!("{device} {suffix}")
    }
}

/// The receiver is switched off or in standby.
pub const fn is_off(v: &View<'_>) -> bool {
    matches!(
        v.state.zone(denon_marantz::Zone::Main).power,
        Some(denon_marantz::proto::Power::Standby | denon_marantz::proto::Power::Off)
    )
}

/// Entity state of an entity that shows values.
pub const fn availability(v: &View<'_>) -> &'static str {
    if v.connected { "ON" } else { "UNAVAILABLE" }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    /// `EntityKind::every` has each kind once.
    #[test]
    fn every_kind_is_listed_once() {
        use std::collections::HashSet;
        use strum::VariantArray;
        let kinds: Vec<_> = EntityKind::every().collect();
        let unique: HashSet<_> = kinds.iter().copied().collect();
        assert_eq!(kinds.len(), unique.len());
        let expected = 2
            + SelectKind::VARIANTS.len()
            + SensorKind::VARIANTS.len()
            + SwitchKind::VARIANTS.len()
            + NumberKind::VARIANTS.len();
        assert_eq!(expected, kinds.len());
    }

    pub(crate) fn cfg(use_telnet: bool, dirac: bool) -> DeviceConfig {
        DeviceConfig {
            id: "SERIAL0000001".into(),
            id_kind: crate::config_store::IdKind::Serial,
            serial: None,
            mac: None,
            name: "AVR".into(),
            address: "192.0.2.1".into(),
            host: None,
            support_sound_mode: true,
            show_all_inputs: false,
            use_telnet,
            is_denon: true,
            is_dirac_supported: Some(dirac),
            signal_poll_secs: None,
            volume_step: crate::config_store::VolumeStep::Half,
            receiver_type: None,
            update_method: None,
            comm_api_version: None,
            has_tuner: None,
            tuner_presets_lettered: None,
            tuner: None,
            tuner_preset_names: Vec::new(),
            network_favorite_names: Vec::new(),
            values: crate::config_store::ReceiverValues::default(),
            missing: denon_marantz::MissingSources::default(),
        }
    }

    fn count(c: &DeviceConfig) -> (usize, usize) {
        let all: Vec<_> = EntityKind::all(c).collect();
        // Only the entities of the Python integration.
        let selects = all
            .iter()
            .filter(|k| matches!(k, EntityKind::Select(s) if s.python()))
            .count();
        let sensors = all
            .iter()
            .filter(|k| matches!(k, EntityKind::Sensor(s) if s.python()))
            .count();
        (selects, sensors)
    }

    #[test]
    fn entity_counts_are_the_ones_of_the_python_integration() {
        assert_eq!((11, 29), count(&cfg(true, true)));
        assert_eq!((10, 29), count(&cfg(true, false)));
        assert_eq!((6, 7), count(&cfg(false, true)));
    }

    #[test]
    fn entities_of_features_that_the_receiver_does_not_list_are_left_out() {
        use denon_marantz::{DeviceFeature, DeviceFeatures};
        let with = |features| {
            let mut c = crate::config_store::read_with_version(cfg(true, true), "0301");
            c.edit_info(|info| {
                info.features = features;
            });
            c
        };
        let has = |c: &DeviceConfig, kind| EntityKind::all(c).any(|k| k == kind);
        let picture = EntityKind::Select(SelectKind::PictureMode);
        let lfe = DeviceFeatures::default().with(DeviceFeature::Lfe);
        assert!(has(&with(None), picture));
        assert!(!has(&with(Some(lfe)), picture));
        assert!(has(
            &with(Some(lfe.with(DeviceFeature::PictureMode))),
            picture
        ));
        // A value that needs no feature stays.
        assert!(has(
            &with(Some(lfe)),
            EntityKind::Sensor(SensorKind::SleepTimer)
        ));
    }

    #[test]
    fn sensors_of_older_receivers_follow_the_generation() {
        use crate::config_store::{CommApiVersion, read_with_version};
        let sensors = |is_denon: bool, use_telnet: bool, version: &str| {
            let c = DeviceConfig {
                is_denon,
                ..cfg(use_telnet, true)
            };
            let c = if version == "none" {
                DeviceConfig {
                    comm_api_version: CommApiVersion::parse(version),
                    ..c
                }
            } else {
                read_with_version(c, version)
            };
            EntityKind::all(&c)
                .filter_map(|k| match k {
                    EntityKind::Sensor(s) if sensor::is_older(s) => Some(s),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(Vec::<SensorKind>::new(), sensors(true, true, "0301"));
        assert_eq!(Vec::<SensorKind>::new(), sensors(false, true, "0301"));
        assert_eq!(Vec::<SensorKind>::new(), sensors(true, false, "0300"));
        let denon_2015 = sensors(true, true, "0300");
        assert!(denon_2015.contains(&SensorKind::AudysseyDsx));
        assert!(!denon_2015.contains(&SensorKind::SurroundBackMode));
        assert_eq!(10, sensors(true, true, "none").len());
    }

    #[test]
    fn the_dialog_level_sensors_are_on_both_brands_from_2014() {
        use crate::config_store::read_with_version;
        let has = |is_denon: bool, version: &str, kind: SensorKind| {
            let c = DeviceConfig {
                is_denon,
                ..cfg(true, true)
            };
            EntityKind::all(&read_with_version(c, version)).any(|k| k == EntityKind::Sensor(kind))
        };
        for kind in [SensorKind::DialogLevel, SensorKind::DialogLevelAdjust] {
            for version in ["0300", "0301"] {
                assert!(has(true, version, kind), "{kind:?} {version}");
                assert!(has(false, version, kind), "{kind:?} {version}");
            }
            assert!(!has(true, "0210", kind), "{kind:?} 0210");
            assert!(!has(false, "0210", kind), "{kind:?} 0210");
        }
    }

    /// HTTP mode, as after a read of a receiver with this update method and these listed queries.
    fn http_read(
        update_method: denon_marantz::UpdateMethod,
        queries: Option<denon_marantz::ListedQueries>,
    ) -> DeviceConfig {
        let mut c = crate::config_store::read_with_version(cfg(false, true), "0301");
        c.edit_info(|info| {
            info.update_method = update_method;
            info.queries = queries;
        });
        c
    }

    /// The entities of `c` that HTTP mode does not have before the receiver is read.
    fn extra(c: &DeviceConfig) -> Vec<EntityKind> {
        EntityKind::all(c)
            .filter(|k| !EntityKind::all(&cfg(false, true)).any(|base| base == *k))
            .collect()
    }

    #[test]
    fn http_mode_offers_what_the_receiver_reads_over_http() {
        use denon_marantz::UpdateMethod;
        let app_command = [
            EntityKind::Select(SelectKind::MultiEq),
            EntityKind::Switch(SwitchKind::ToneControl),
            EntityKind::Switch(SwitchKind::DynamicEq),
            EntityKind::Number(NumberKind::Bass),
            EntityKind::Number(NumberKind::Treble),
        ];
        let signal = [
            SensorKind::AudioSignal,
            SensorKind::AudioSamplingRate,
            SensorKind::VideoHdmiSignalIn,
            SensorKind::VideoHdmiSignalOut,
            SensorKind::InputChannels,
            SensorKind::OutputChannels,
            // From the video signal page.
            SensorKind::HdrInput,
            SensorKind::HdrOutput,
            SensorKind::PixelDepthInput,
            SensorKind::PixelDepthOutput,
            SensorKind::MaxFrlInput,
            SensorKind::MaxFrlOutput,
            SensorKind::ColorspaceInput,
            SensorKind::ColorspaceOutput,
        ]
        .map(EntityKind::Sensor);

        let read = extra(&http_read(UpdateMethod::AppCommand, None));
        assert_eq!(app_command.len() + signal.len(), read.len(), "{read:?}");
        assert!(app_command.iter().chain(&signal).all(|k| read.contains(k)));

        // The default signal time reads the signal pages, like a set time. The status pages have
        // no dimmer and no Audyssey values.
        let pages = http_read(UpdateMethod::StatusPages, None);
        let timer = DeviceConfig {
            signal_poll_secs: Some(10),
            ..pages.clone()
        };
        let read_pages = extra(&pages);
        assert_eq!(read_pages, extra(&timer));
        for kind in [
            SensorKind::VideoHdmiSignalIn,
            SensorKind::InputChannels,
            SensorKind::HdrInput,
            SensorKind::ColorspaceOutput,
        ] {
            assert!(
                read_pages.contains(&EntityKind::Sensor(kind)),
                "{kind:?} {read_pages:?}"
            );
        }
        assert!(
            read_pages
                .iter()
                .all(|k| matches!(k, EntityKind::Sensor(_))),
            "{read_pages:?}"
        );
        // A page that the receiver does not have gives no values.
        let no_video = extra(&DeviceConfig {
            missing: denon_marantz::MissingSources {
                web_pages: denon_marantz::WebPages::of(denon_marantz::proto::VIDEO_SIGNAL_PATH),
                ..denon_marantz::MissingSources::default()
            },
            ..pages.clone()
        });
        assert!(!no_video.contains(&EntityKind::Sensor(SensorKind::HdrInput)));
        assert!(!no_video.contains(&EntityKind::Sensor(SensorKind::ColorspaceOutput)));
        assert!(no_video.contains(&EntityKind::Sensor(SensorKind::InputChannels)));
        let no_channels = extra(&DeviceConfig {
            missing: denon_marantz::MissingSources {
                web_pages: denon_marantz::WebPages::of(denon_marantz::proto::AUDIO_CHANNELS_PATH),
                ..denon_marantz::MissingSources::default()
            },
            ..pages.clone()
        });
        assert!(!no_channels.contains(&EntityKind::Sensor(SensorKind::InputChannels)));
        assert!(no_channels.contains(&EntityKind::Sensor(SensorKind::HdrInput)));
        let left_out: Vec<EntityKind> = EntityKind::all(&cfg(false, true))
            .filter(|k| !EntityKind::all(&pages).any(|o| o == *k))
            .collect();
        assert_eq!(
            vec![
                EntityKind::Select(SelectKind::ReferenceLevelOffset),
                EntityKind::Select(SelectKind::DynamicVolume),
                EntityKind::Select(SelectKind::Dimmer),
                EntityKind::Sensor(SensorKind::Dimmer),
            ],
            left_out
        );
    }

    #[test]
    fn http_mode_leaves_out_the_values_of_missing_sources() {
        use denon_marantz::{MissingSources, UpdateMethod};
        let without = |missing| {
            extra(&DeviceConfig {
                missing,
                ..http_read(UpdateMethod::AppCommand, None)
            })
        };
        let tone_values = [
            EntityKind::Switch(SwitchKind::ToneControl),
            EntityKind::Number(NumberKind::Bass),
            EntityKind::Number(NumberKind::Treble),
        ];
        let audyssey = [
            EntityKind::Select(SelectKind::MultiEq),
            EntityKind::Switch(SwitchKind::DynamicEq),
        ];
        let all = without(MissingSources::default());
        assert!(tone_values.iter().chain(&audyssey).all(|k| all.contains(k)));
        let tone = without(MissingSources {
            tone_control: true,
            ..MissingSources::default()
        });
        assert!(tone_values.iter().all(|k| !tone.contains(k)), "{tone:?}");
        assert!(audyssey.iter().all(|k| tone.contains(k)), "{tone:?}");
        // Audyssey comes only from `AppCommand0300.xml`.
        let no_0300 = without(MissingSources {
            appcommand0300: true,
            ..MissingSources::default()
        });
        assert!(audyssey.iter().all(|k| !no_0300.contains(k)), "{no_0300:?}");
        assert!(
            tone_values.iter().all(|k| no_0300.contains(k)),
            "{no_0300:?}"
        );
    }

    #[test]
    fn http_mode_offers_the_monitor_output_if_the_receiver_reads_it() {
        use denon_marantz::{ListedQueries, UpdateMethod};
        let mut listed = ListedQueries::default();
        // Only the values of the signal pages come.
        let none = extra(&http_read(UpdateMethod::AppCommand, Some(listed)));
        assert!(
            none.iter().all(|k| matches!(k, EntityKind::Sensor(_))
                && *k != EntityKind::Sensor(SensorKind::MonitorOutput)),
            "{none:?}"
        );
        // Without a list, the library does not ask for the output settings.
        let unlisted = extra(&http_read(UpdateMethod::AppCommand, None));
        assert!(
            !unlisted.contains(&EntityKind::Select(SelectKind::MonitorOutput)),
            "{unlisted:?}"
        );
        // The library follows the listed output settings.
        listed.output_settings = true;
        let added: Vec<EntityKind> = extra(&http_read(UpdateMethod::AppCommand, Some(listed)))
            .into_iter()
            .filter(|k| !none.contains(k))
            .collect();
        assert_eq!(
            vec![
                EntityKind::Select(SelectKind::MonitorOutput),
                EntityKind::Sensor(SensorKind::MonitorOutput)
            ],
            added
        );
    }

    #[test]
    fn a_signal_time_of_0_leaves_out_the_sensors_of_the_video_signal_page() {
        use denon_marantz::UpdateMethod;
        let read = extra(&http_read(UpdateMethod::AppCommand, None));
        let no_pages = extra(&DeviceConfig {
            signal_poll_secs: Some(0),
            ..http_read(UpdateMethod::AppCommand, None)
        });
        let video_page = [
            SensorKind::HdrInput,
            SensorKind::HdrOutput,
            SensorKind::PixelDepthInput,
            SensorKind::PixelDepthOutput,
            SensorKind::MaxFrlInput,
            SensorKind::MaxFrlOutput,
            SensorKind::ColorspaceInput,
            SensorKind::ColorspaceOutput,
        ]
        .map(EntityKind::Sensor);
        let expected: Vec<EntityKind> = read
            .iter()
            .copied()
            .filter(|k| !video_page.contains(k))
            .collect();
        assert_eq!(read.len() - video_page.len(), expected.len());
        assert_eq!(expected, no_pages);
    }

    #[test]
    fn http_mode_leaves_out_what_the_receiver_does_not_list() {
        use denon_marantz::{ListedQueries, UpdateMethod};
        let http = |queries| http_read(UpdateMethod::AppCommand, queries);
        let all: Vec<EntityKind> = EntityKind::all(&http(None)).collect();
        let mut signal = ListedQueries::default();
        signal.tone_control = true;
        signal.audyssey = true;
        signal.video_info = true;
        signal.audio_info = true;
        signal.input_signal = true;
        signal.active_speaker = true;
        let listed: Vec<EntityKind> = EntityKind::all(&http(Some(signal))).collect();
        assert_eq!(all, listed);
        let none = http(Some(ListedQueries::default()));
        let missing: Vec<EntityKind> = all
            .iter()
            .copied()
            .filter(|k| !EntityKind::all(&none).any(|o| o == *k))
            .collect();
        assert_eq!(
            vec![
                EntityKind::Select(SelectKind::ReferenceLevelOffset),
                EntityKind::Select(SelectKind::DynamicVolume),
                EntityKind::Select(SelectKind::MultiEq),
                EntityKind::Sensor(SensorKind::AudioSignal),
                EntityKind::Sensor(SensorKind::AudioSamplingRate),
                EntityKind::Switch(SwitchKind::ToneControl),
                EntityKind::Switch(SwitchKind::DynamicEq),
                EntityKind::Number(NumberKind::Bass),
                EntityKind::Number(NumberKind::Treble),
            ],
            missing
        );
        // Telnet mode does not use the HTTP list.
        let telnet = |queries| {
            let mut c = crate::config_store::read_with_version(cfg(true, true), "0301");
            c.edit_info(|info| {
                info.queries = queries;
            });
            c
        };
        assert_eq!(
            EntityKind::all(&telnet(None)).collect::<Vec<_>>(),
            EntityKind::all(&telnet(Some(ListedQueries::default()))).collect::<Vec<_>>()
        );
    }

    #[test]
    fn entity_ids_are_the_ones_of_the_python_integration() {
        let c = cfg(true, true);
        let ids: Vec<String> = EntityKind::all(&c).map(|k| k.entity_id(c.key())).collect();
        for id in [
            "media_player.SERIAL0000001",
            "remote.SERIAL0000001",
            "sensor.video_hdmi_signal_out.SERIAL0000001",
            "select.reference_level_offset.SERIAL0000001",
            "select.dirac_filter.SERIAL0000001",
        ] {
            assert!(ids.iter().any(|i| i == id), "{id}");
        }
    }

    #[test]
    fn entity_id_round_trip() {
        let c = cfg(true, true);
        for kind in EntityKind::all(&c) {
            let id = kind.entity_id("SERIAL0000001");
            assert_eq!(
                Some(("SERIAL0000001", kind)),
                EntityKind::parse(&id),
                "{id}"
            );
        }
    }

    #[test]
    fn invalid_entity_ids() {
        assert_eq!(None, EntityKind::parse("media_player"));
        assert_eq!(None, EntityKind::parse("select.KEY"));
        assert_eq!(None, EntityKind::parse("select.unknown.KEY"));
        assert_eq!(None, EntityKind::parse("light.KEY"));
    }

    /// The object of a JSON value.
    fn map(v: Value) -> Map<String, Value> {
        v.as_object().cloned().expect("object")
    }

    /// The attributes `attrs` of an entity after [`keep_known`] with the cache `cache`.
    fn kept(kind: EntityKind, cache: Value, attrs: Value) -> Value {
        let mut attrs = map(attrs);
        keep_known(kind, &map(cache), &mut attrs);
        Value::Object(attrs)
    }

    #[test]
    fn keep_known_keeps_the_option_of_a_select() {
        let select = EntityKind::Select(SelectKind::SoundMode);
        let unknown = json!({ "state": "ON", "current_option": "--", "options": ["--"] });
        // The options stay: they are not a value of the receiver that comes later.
        assert_eq!(
            json!({ "state": "ON", "options": ["--"] }),
            kept(
                select,
                json!({ "state": "ON", "current_option": "Stereo", "options": ["Stereo"] }),
                unknown.clone()
            )
        );
        assert_eq!(
            json!({ "state": "ON", "options": ["--"] }),
            kept(select, json!({ "current_option": 1 }), unknown.clone())
        );
        // The cache has no known option.
        for cache in [json!({ "current_option": "--" }), json!({ "state": "ON" })] {
            assert_eq!(unknown, kept(select, cache, unknown.clone()));
        }
        // An empty option list does not replace a list with entries.
        assert_eq!(
            json!({ "state": "ON" }),
            kept(
                select,
                json!({ "current_option": "Stereo", "options": ["Stereo"] }),
                json!({ "state": "ON", "current_option": "--", "options": [] })
            )
        );
        let empty = json!({ "state": "ON", "options": [] });
        for cache in [json!({ "options": [] }), json!({ "state": "ON" })] {
            assert_eq!(empty, kept(select, cache, empty.clone()));
        }
        // A known option, also a number.
        for option in [json!("Movie"), json!(2)] {
            let known = json!({ "state": "ON", "current_option": option, "options": [option] });
            let cache = json!({ "current_option": "Stereo", "options": ["Stereo"] });
            assert_eq!(known, kept(select, cache, known.clone()));
        }
        // The state `UNAVAILABLE` takes all values.
        assert_eq!(
            json!({ "state": "UNAVAILABLE", "current_option": "--" }),
            kept(
                select,
                json!({ "state": "ON", "current_option": "Stereo" }),
                json!({ "state": "UNAVAILABLE", "current_option": "--" })
            )
        );
    }

    #[test]
    fn keep_known_keeps_the_value_and_the_unit_of_a_sensor() {
        let sensor = EntityKind::Sensor(SensorKind::AudioDelay);
        let unknown = json!({ "state": "ON", "value": "--", "unit": null });
        for cache in [
            json!({ "state": "ON", "value": "55", "unit": "ms" }),
            json!({ "value": 55 }),
        ] {
            assert_eq!(
                json!({ "state": "ON" }),
                kept(sensor, cache, unknown.clone())
            );
        }
        // The cache has no known value.
        for cache in [
            json!({ "value": "--", "unit": "ms" }),
            json!({ "state": "ON", "unit": "ms" }),
        ] {
            assert_eq!(unknown, kept(sensor, cache, unknown.clone()));
        }
        // A known value, also a number.
        for value in [json!("Dolby"), json!(20)] {
            let known = json!({ "state": "ON", "value": value, "unit": null });
            let cache = json!({ "value": "55", "unit": "ms" });
            assert_eq!(known, kept(sensor, cache, known.clone()));
        }
        // The state `UNAVAILABLE` takes all values.
        assert_eq!(
            json!({ "state": "UNAVAILABLE", "value": "--", "unit": null }),
            kept(
                sensor,
                json!({ "state": "ON", "value": "55", "unit": "ms" }),
                json!({ "state": "UNAVAILABLE", "value": "--", "unit": null })
            )
        );
    }

    #[test]
    fn keep_known_keeps_the_state_of_a_switch() {
        use strum::VariantArray;
        let switch = EntityKind::Switch(SwitchKind::VARIANTS[0]);
        let unknown = json!({ "state": "UNKNOWN" });
        for state in ["ON", "OFF"] {
            assert_eq!(
                json!({}),
                kept(switch, json!({ "state": state }), unknown.clone())
            );
        }
        // The cache has no known state.
        for cache in [
            json!({ "state": "UNAVAILABLE" }),
            json!({ "state": "UNKNOWN" }),
            json!({}),
        ] {
            assert_eq!(unknown, kept(switch, cache, unknown.clone()));
        }
        // A known state, and the state of a receiver that is not available.
        for state in ["ON", "OFF", "UNAVAILABLE"] {
            let known = json!({ "state": state });
            for cache in ["ON", "OFF"] {
                let cache = json!({ "state": cache });
                assert_eq!(known, kept(switch, cache, known.clone()));
            }
        }
    }

    #[test]
    fn keep_known_keeps_the_value_of_a_number() {
        use strum::VariantArray;
        let number = EntityKind::Number(NumberKind::VARIANTS[0]);
        let unknown = json!({ "state": "ON", "value": null });
        assert_eq!(
            json!({ "state": "ON" }),
            kept(
                number,
                json!({ "state": "ON", "value": 5 }),
                unknown.clone()
            )
        );
        // The cache has no known value.
        for cache in [json!({ "value": null }), json!({ "state": "ON" })] {
            assert_eq!(unknown, kept(number, cache, unknown.clone()));
        }
        let known = json!({ "state": "ON", "value": 3 });
        assert_eq!(known, kept(number, json!({ "value": 5 }), known.clone()));
        // The state `UNAVAILABLE` takes all values.
        assert_eq!(
            json!({ "state": "UNAVAILABLE", "value": null }),
            kept(
                number,
                json!({ "state": "ON", "value": 5 }),
                json!({ "state": "UNAVAILABLE", "value": null })
            )
        );
    }

    #[test]
    fn keep_known_keeps_the_sound_mode_and_its_list_of_the_media_player() {
        let player = EntityKind::MediaPlayer;
        // The other attributes stay, also an empty media type and the state.
        let unknown = json!({
            "state": "ON",
            "sound_mode": "",
            "sound_mode_list": [],
            "volume": 0,
            "media_type": "",
        });
        let cache = json!({
            "state": "PLAYING",
            "sound_mode": "Stereo",
            "sound_mode_list": ["Stereo"],
            "volume": 40,
            "media_type": "MUSIC",
        });
        assert_eq!(
            json!({ "state": "ON", "volume": 0, "media_type": "" }),
            kept(player, cache.clone(), unknown.clone())
        );
        // The cache has no known sound mode and no known list.
        for empty in [
            json!({ "sound_mode": "", "sound_mode_list": [] }),
            json!({ "state": "ON" }),
        ] {
            assert_eq!(unknown, kept(player, empty, unknown.clone()));
        }
        // Each of the two attributes is checked alone.
        assert_eq!(
            json!({ "sound_mode": "" }),
            kept(
                player,
                json!({ "sound_mode": "", "sound_mode_list": ["Stereo"] }),
                json!({ "sound_mode": "", "sound_mode_list": [] })
            )
        );
        assert_eq!(
            json!({ "sound_mode_list": [] }),
            kept(
                player,
                json!({ "sound_mode": "Stereo", "sound_mode_list": [] }),
                json!({ "sound_mode": "", "sound_mode_list": [] })
            )
        );
        let known = json!({ "sound_mode": "Movie", "sound_mode_list": ["Movie"] });
        assert_eq!(known, kept(player, cache, known.clone()));
    }

    #[test]
    fn media_attribute_names_are_the_ones_of_the_api() {
        use uc_api::MediaPlayerAttribute as Attr;
        let names = |attrs: &[Attr]| {
            attrs
                .iter()
                .map(|a| a.as_ref().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&[
                Attr::MediaTitle,
                Attr::MediaArtist,
                Attr::MediaAlbum,
                Attr::MediaImageUrl
            ]),
            MEDIA_TEXTS
        );
        assert_eq!(
            names(&[Attr::MediaPosition, Attr::MediaDuration]),
            MEDIA_POSITION_ATTRS
        );
    }

    #[test]
    fn keep_known_keeps_the_position_with_the_title() {
        let player = EntityKind::MediaPlayer;
        let cache = json!({
            "source": "Online Music",
            "media_title": "Song",
            "media_position": 75,
            "media_duration": 200,
            "media_position_updated_at": "2026-12-10T13:46:50.000000+00:00",
        });
        // A wake: the title is not known yet, and the position is 0 without a time.
        let wake = json!({
            "source": "Online Music",
            "media_title": "",
            "media_position": 0,
            "media_duration": 0,
            "media_position_updated_at": null,
        });
        assert_eq!(
            json!({ "source": "Online Music", "media_position_updated_at": null }),
            kept(player, cache.clone(), wake.clone())
        );
        // A known title: its position goes out, also 0 of a new item.
        let mut new_item = wake.clone();
        new_item["media_title"] = json!("Other song");
        assert_eq!(new_item, kept(player, cache.clone(), new_item.clone()));
        // Another source: the position goes out with the empty title.
        let mut other = wake.clone();
        other["source"] = json!("CD");
        assert_eq!(other, kept(player, cache.clone(), other.clone()));
        // The cache has no title: nothing is kept.
        let mut no_title = cache;
        no_title["media_title"] = json!("");
        assert_eq!(wake, kept(player, no_title, wake.clone()));
    }

    #[test]
    fn keep_known_keeps_the_media_texts_of_the_same_source() {
        let player = EntityKind::MediaPlayer;
        let empty = json!({
            "source": "Tuner",
            "media_title": "",
            "media_artist": "",
            "media_album": "",
            "media_image_url": "",
        });
        let cache = json!({
            "source": "Tuner",
            "media_title": "Song",
            "media_artist": "Band",
            "media_album": "Station",
            "media_image_url": "http://host/image",
        });
        assert_eq!(
            json!({ "source": "Tuner" }),
            kept(player, cache.clone(), empty.clone())
        );
        // Each text is checked alone: the other texts of the cache do not change the result.
        for name in MEDIA_TEXTS {
            let mut one = empty.clone();
            one[name] = cache[name].clone();
            assert_eq!(
                json!({ "source": "Tuner" }),
                kept(player, one, json!({ "source": "Tuner", name: "" })),
                "{name}"
            );
            let mut other = cache.clone();
            other[name] = json!("");
            assert_eq!(
                json!({ "source": "Tuner", name: "" }),
                kept(player, other, json!({ "source": "Tuner", name: "" })),
                "{name}"
            );
            // A new text goes out.
            let mut new = empty.clone();
            new[name] = json!("New");
            assert_eq!(
                json!({ "source": "Tuner", name: "New" }),
                kept(player, cache.clone(), new),
                "{name}"
            );
        }
        // Another source, or a source on one side only: the empty texts go out.
        let mut other = empty.clone();
        other["source"] = json!("CD");
        assert_eq!(other, kept(player, cache.clone(), other.clone()));
        let no_source = json!({ "media_title": "" });
        assert_eq!(no_source, kept(player, cache.clone(), no_source.clone()));
        let mut cache_only = cache.clone();
        cache_only.as_object_mut().expect("object").remove("source");
        assert_eq!(empty, kept(player, cache_only, empty.clone()));
        // No source on both sides counts as the same source.
        assert_eq!(
            json!({}),
            kept(
                player,
                json!({ "media_title": "Song" }),
                json!({ "media_title": "" })
            )
        );
        // A media player that is not available takes all values.
        let mut unavailable = empty.clone();
        unavailable["state"] = json!("UNAVAILABLE");
        assert_eq!(unavailable, kept(player, cache, unavailable.clone()));
        // The cache has no text.
        assert_eq!(
            empty,
            kept(player, json!({ "source": "Tuner" }), empty.clone())
        );
    }

    #[test]
    fn keep_known_keeps_the_attributes_of_the_remote() {
        let attrs = json!({ "state": "UNKNOWN", "value": "--" });
        assert_eq!(
            attrs,
            kept(EntityKind::Remote, json!({ "state": "ON" }), attrs.clone())
        );
    }

    /// True if `attrs` has a value that [`keep_known`] takes as not known.
    fn has_unknown(kind: EntityKind, attrs: &Map<String, Value>) -> bool {
        let is = |name: &str, unknown: &Value| attrs.get(name) == Some(unknown);
        match kind {
            EntityKind::MediaPlayer => {
                is("sound_mode", &json!(""))
                    || is("sound_mode_list", &json!([]))
                    || MEDIA_TEXTS.iter().any(|name| is(name, &json!("")))
            }
            EntityKind::Remote => false,
            EntityKind::Select(_) => {
                is("current_option", &json!(sensor::EMPTY)) || is("options", &json!([]))
            }
            EntityKind::Sensor(_) => is("value", &json!(sensor::EMPTY)),
            EntityKind::Switch(_) => is("state", &json!("UNKNOWN")),
            EntityKind::Number(_) => is("value", &Value::Null),
        }
    }

    /// `attrs` with a known value in place of each value that is not known.
    fn with_known_values(kind: EntityKind, attrs: &Map<String, Value>) -> Map<String, Value> {
        let mut cache = attrs.clone();
        let mut set = |name: &str, known: Value| {
            if let Some(value) = cache.get_mut(name) {
                *value = known;
            }
        };
        match kind {
            EntityKind::MediaPlayer => {
                set("sound_mode", json!("Stereo"));
                set("sound_mode_list", json!(["Stereo"]));
                for name in MEDIA_TEXTS {
                    set(name, json!("Known"));
                }
            }
            EntityKind::Remote => {}
            EntityKind::Select(_) => {
                set("current_option", json!("Known"));
                // Only an empty list is not known.
                if attrs.get("options") == Some(&json!([])) {
                    set("options", json!(["Known"]));
                }
            }
            EntityKind::Sensor(_) => {
                set("value", json!("55"));
                set("unit", json!("%"));
            }
            EntityKind::Switch(_) => set("state", json!("ON")),
            EntityKind::Number(_) => set("value", json!(1)),
        }
        cache
    }

    /// The names of the builders and of [`keep_known`] must be the same ones: the attributes of
    /// a receiver that gave only its power have values that are not known, and none of them is
    /// left after [`keep_known`].
    #[test]
    fn keep_known_takes_each_unknown_value_that_the_entities_build() {
        use denon_marantz::proto::telnet::Message;
        let cfg = cfg(true, true);
        let mut state = State::new(true);
        state.apply_message(&Message::parse("PWON").expect("message"));
        let view = View {
            state: &state,
            cfg: &cfg,
            connected: true,
            artwork_url: None,
            paused: false,
            sound_mode: select::active_sound_mode(&state, false).option(),
            // As after a connect with telnet: the receiver gave no list of sound modes.
            sound_groups: false,
            heos: None,
            position: None,
            play_state_pending: false,
            keep_position: false,
        };
        // These entities have a value by rule when the receiver gave only its power.
        let known = [
            EntityKind::Sensor(SensorKind::Mute),
            EntityKind::Sensor(SensorKind::SleepTimer),
        ];
        // The number of entities that lost an attribute: selects, sensors, switches, numbers.
        let mut lost = [0; 4];
        for kind in EntityKind::all(&cfg) {
            let mut attrs = Map::new();
            attributes(&view, kind, &mut attrs);
            let before = attrs.len();
            let cache = with_known_values(kind, &attrs);
            assert!(!has_unknown(kind, &cache), "{kind:?}: {cache:?}");
            keep_known(kind, &cache, &mut attrs);
            assert!(!has_unknown(kind, &attrs), "{kind:?}: {attrs:?}");
            let at = match kind {
                EntityKind::MediaPlayer => {
                    // The sound mode, its list and the media texts are not known.
                    assert_eq!(before - 2 - MEDIA_TEXTS.len(), attrs.len(), "{attrs:?}");
                    continue;
                }
                EntityKind::Remote => continue,
                EntityKind::Select(_) => 0,
                EntityKind::Sensor(_) => 1,
                EntityKind::Switch(_) => 2,
                EntityKind::Number(_) => 3,
            };
            // Each other entity has no value: `keep_known` must take an attribute of it.
            assert_eq!(
                known.contains(&kind),
                attrs.len() == before,
                "{kind:?}: {attrs:?}"
            );
            lost[at] += usize::from(attrs.len() < before);
        }
        assert!(lost.iter().all(|count| *count > 0), "{lost:?}");
    }

    /// Any JSON value, with short strings, arrays and objects.
    pub(crate) fn json_value() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::from),
            any::<i64>().prop_map(Value::from),
            any::<u64>().prop_map(Value::from),
            any::<f64>().prop_map(Value::from),
            "\\PC{0,30}".prop_map(Value::from),
        ];
        leaf.prop_recursive(3, 24, 6, |inner| {
            prop_oneof![
                proptest::collection::vec(inner.clone(), 0..6).prop_map(Value::from),
                proptest::collection::btree_map("\\PC{0,10}", inner, 0..6)
                    .prop_map(|m| Value::Object(m.into_iter().collect())),
            ]
        })
    }

    /// Command parameters: `None`, or an object with some of `keys` and other keys, each with
    /// any JSON value.
    pub(crate) fn json_params(
        keys: &'static [&'static str],
    ) -> impl Strategy<Value = Option<Map<String, Value>>> {
        let key = prop_oneof![
            3 => proptest::sample::select(keys).prop_map(str::to_owned),
            1 => "\\PC{0,10}",
        ];
        proptest::option::of(
            proptest::collection::btree_map(key, json_value(), 0..5)
                .prop_map(|m| m.into_iter().collect()),
        )
    }

    fn entity_kind() -> impl Strategy<Value = EntityKind> {
        use proptest::sample::select;
        use strum::VariantArray;
        prop_oneof![
            Just(EntityKind::MediaPlayer),
            Just(EntityKind::Remote),
            select(SelectKind::VARIANTS).prop_map(EntityKind::Select),
            select(SensorKind::VARIANTS).prop_map(EntityKind::Sensor),
            select(SwitchKind::VARIANTS).prop_map(EntityKind::Switch),
            select(NumberKind::VARIANTS).prop_map(EntityKind::Number),
        ]
    }

    proptest! {
        #[test]
        fn any_entity_id_round_trips(kind in entity_kind(), key in "\\PC{0,30}", start in "\\PC{0,10}") {
            let id = kind.entity_id(&key);
            prop_assert_eq!(Some((key.as_str(), kind)), EntityKind::parse(&id));
            // Appending keeps the text that is already there.
            let mut out = start.clone();
            kind.write_entity_id(&key, &mut out);
            prop_assert_eq!(format!("{start}{id}"), out);
        }

        #[test]
        fn parse_never_panics(id in "\\PC{0,40}") {
            if let Some((key, kind)) = EntityKind::parse(&id) {
                prop_assert_eq!(id.as_str(), kind.entity_id(key));
            }
        }

        #[test]
        fn parse_of_id_like_text_never_panics(
            ty in "(media_player|remote|select|sensor|switch|number|light)",
            rest in "[a-z_0-9.]{0,30}",
        ) {
            let id = format!("{ty}.{rest}");
            if let Some((key, kind)) = EntityKind::parse(&id) {
                prop_assert_eq!(id.as_str(), kind.entity_id(key));
            }
        }
    }
}
