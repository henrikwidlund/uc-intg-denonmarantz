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
pub mod speakers;
pub mod switch;

#[cfg(test)]
mod alloc_tests;
#[cfg(test)]
mod group_tests;
#[cfg(test)]
mod output_tests;

use crate::config_store::DeviceConfig;
use crate::device::state::Dirty;
use crate::errors::ServiceError;
use denon_marantz::State;
use denon_marantz::heos::PlayerState;
use uc_api::EntityType;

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
    /// from the last position that HEOS reported. Its time goes out with it.
    pub position: Option<media_player::ShownPosition>,
    /// The connection is in its start and has sent no media player state yet, no media command has
    /// worked, HEOS can give the play state (the main zone is on and plays network audio), and the
    /// link has the state of a main zone that is on: the last media player state that the actor
    /// sent is `ON`, `PLAYING`, `PAUSED` or `BUFFERING`. While [`Self::heos`] has no play state,
    /// the media player leaves out its state: the link keeps the one that it has. A wake-up then
    /// does not show `ON` for a short time. The first state of a new actor goes out: the link has
    /// no state of a main zone that is on.
    pub play_state_pending: bool,
    /// The item on HEOS has the text of the last item with text that a send of the media player
    /// read from HEOS (see `media_player::same_shown_item`): the picture and the ids can differ. A
    /// position and a length that are not known are then left out: the link keeps its length, and
    /// the Remote keeps its position pair.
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
    Subwoofer,
    SubwooferLevelAdjust,
    CinemaEq,
    LoudnessManagement,
    SpeakerVirtualizer,
    NeuralX,
    CenterSpread,
    AudysseyLfc,
    GraphicEq,
    HeadphoneEq,
    DialogLevelAdjust,
    FrontHeight,
    AutoFlagDetect,
    TactileTransducer,
    ImaxSubwooferMode,
}

/// Number entities of a receiver. They are not in the Python integration.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, strum::AsRefStr, strum::EnumString, strum::VariantArray,
)]
#[strum(serialize_all = "snake_case")]
pub enum NumberKind {
    Bass,
    Treble,
    #[strum(serialize = "subwoofer_1_level")]
    Subwoofer1Level,
    #[strum(serialize = "subwoofer_2_level")]
    Subwoofer2Level,
    #[strum(serialize = "subwoofer_3_level")]
    Subwoofer3Level,
    #[strum(serialize = "subwoofer_4_level")]
    Subwoofer4Level,
    DialogLevel,
    CenterLevel,
    DialogControl,
    LfeLevel,
    BassSync,
    AudioDelay,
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
        let ty = self.entity_type();
        match self {
            Self::MediaPlayer | Self::Remote => format!("{ty}.{key}"),
            Self::Select(s) => format!("{ty}.{}.{key}", s.as_ref()),
            Self::Sensor(s) => format!("{ty}.{}.{key}", s.as_ref()),
            Self::Switch(s) => format!("{ty}.{}.{key}", s.as_ref()),
            Self::Number(n) => format!("{ty}.{}.{key}", n.as_ref()),
        }
    }
}

/// The attributes of one entity, as the actor sends them. Each field of the attributes is `None`
/// when it is not in the send.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    MediaPlayer(Box<media_player::PlayerAttrs>),
    Remote(remote::RemoteAttrs),
    Select(SelectKind, select::SelectAttrs),
    Sensor(SensorKind, sensor::SensorAttrs),
    Switch(SwitchKind, switch::SwitchAttrs),
    Number(NumberKind, number::NumberAttrs),
}

#[cfg(test)]
impl Change {
    /// The entity of the change.
    pub const fn kind(&self) -> EntityKind {
        match self {
            Self::MediaPlayer(_) => EntityKind::MediaPlayer,
            Self::Remote(_) => EntityKind::Remote,
            Self::Select(k, _) => EntityKind::Select(*k),
            Self::Sensor(k, _) => EntityKind::Sensor(*k),
            Self::Switch(k, _) => EntityKind::Switch(*k),
            Self::Number(k, _) => EntityKind::Number(*k),
        }
    }
}

/// The attributes of one entity kind. Each field is `None` when it is not in the send. The link
/// keeps the last value of each field, see `driver::link`.
pub trait Attributes: Default + PartialEq {
    /// The update of the library.
    type Update;

    /// Take the values that are not known out, where `known` has a known value. For attributes
    /// that come while the receiver has not answered all queries of its start. The state stays,
    /// except the state `UNKNOWN` of a switch. Attributes with the state `UNAVAILABLE` stay as
    /// they are.
    fn keep_known(&mut self, known: &Self);

    /// Take each value out that is the same as in `known`.
    fn drop_same(&mut self, known: &Self);

    /// No field has a value.
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The update of the library with the values of the fields.
    fn update(&self) -> Self::Update;

    /// Store each value in `known`.
    fn store(self, known: &mut Self);
}

/// Take `new` out if `known` has the same value.
fn drop_same<T: PartialEq>(new: &mut Option<T>, known: Option<&T>) {
    if new.is_some() && new.as_ref() == known {
        *new = None;
    }
}

/// Put the value of `new` in `known`, if it has one.
fn store<T>(new: Option<T>, known: &mut Option<T>) {
    if new.is_some() {
        *known = new;
    }
}

/// Take `new` out if `unknown` is true for its value and false for the value of `known`. Returns
/// whether it was taken out.
fn take_unknown<T>(new: &mut Option<T>, known: Option<&T>, unknown: impl Fn(&T) -> bool) -> bool {
    let lost = new.as_ref().is_some_and(&unknown) && known.is_some_and(|k| !unknown(k));
    if lost {
        *new = None;
    }
    lost
}

/// All attributes of an entity.
#[cfg(test)]
pub fn attributes(v: &View<'_>, kind: EntityKind) -> Change {
    change(v, kind, Dirty::ALL).expect("all groups build every entity")
}

/// The entity shows a value of the dirty groups: [`change`] builds it. The check reads no
/// configuration: callers make it before [`EntityKind::has`].
pub const fn shows(kind: EntityKind, dirty: Dirty) -> bool {
    dirty.any(match kind {
        EntityKind::MediaPlayer => media_player::GROUPS,
        EntityKind::Remote => Dirty::POWER,
        EntityKind::Select(k) => select::all_groups(k),
        EntityKind::Sensor(k) => sensor::groups(k),
        EntityKind::Switch(k) => switch::groups(k),
        EntityKind::Number(k) => number::groups(k),
    })
}

/// The attributes of an entity that depend on the dirty groups. `None` if none of them changed,
/// see [`shows`]. The media player and the selects build only the parts that the dirty groups
/// can change.
pub fn change(v: &View<'_>, kind: EntityKind, dirty: Dirty) -> Option<Change> {
    if !shows(kind, dirty) {
        return None;
    }
    match kind {
        EntityKind::MediaPlayer => {
            media_player::change(v, dirty).map(|attrs| Change::MediaPlayer(Box::new(attrs)))
        }
        EntityKind::Remote => Some(Change::Remote(remote::RemoteAttrs {
            state: Some(remote::state(v)),
        })),
        EntityKind::Select(k) => select::change(v, k, dirty).map(|attrs| Change::Select(k, attrs)),
        EntityKind::Sensor(k) => Some(Change::Sensor(k, sensor::attributes(v, k))),
        EntityKind::Switch(k) => Some(Change::Switch(k, switch::attributes(v, k))),
        EntityKind::Number(k) => Some(Change::Number(k, number::attributes(v, k))),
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

/// The log name `name` of a command that is not supported (501), and its error.
pub fn not_supported<N: AsRef<str>, T>(name: N) -> (N, Result<T, ServiceError>) {
    let error = ServiceError::NotSupported(format!("Unknown command: {}", name.as_ref()));
    (name, Err(error))
}

/// The log name `name` of a command of the library that this driver does not know, and its
/// error: nothing is sent, and the answer is OK, see [`media_player::no_command`].
pub fn no_command<N: AsRef<str>, T>(name: N) -> (N, Result<T, ServiceError>) {
    let error = media_player::no_command(name.as_ref());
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::{Map, Value};
    use ucr_integration::entity as lib;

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

    /// The definition of the entity `kind` of `cfg`, as the Remote gets it.
    pub(crate) fn definition(cfg: &DeviceConfig, kind: EntityKind) -> Value {
        match kind {
            EntityKind::MediaPlayer => media_player::entity(cfg, false).definition(),
            EntityKind::Remote => remote::entity(cfg, false).definition(),
            EntityKind::Select(k) => select::entity(cfg, k).definition(),
            EntityKind::Sensor(k) => sensor::entity(cfg, k).definition(),
            EntityKind::Switch(k) => switch::entity(cfg, k).definition(),
            EntityKind::Number(k) => number::entity(cfg, k).definition(),
        }
    }

    /// The configuration that the entity tests start from: a Denon receiver with telnet and Dirac.
    pub(crate) fn base_cfg() -> DeviceConfig {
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
            use_telnet: true,
            is_denon: true,
            is_dirac_supported: Some(true),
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
            reported_subwoofers: None,
            answered_queries: denon_marantz::QuerySet::EMPTY,
            values: crate::config_store::ReceiverValues::default(),
            missing: denon_marantz::MissingSources::default(),
            unknown: crate::config_store::UnknownFields::default(),
        }
    }

    pub(crate) fn cfg(use_telnet: bool, dirac: bool) -> DeviceConfig {
        DeviceConfig {
            use_telnet,
            is_dirac_supported: Some(dirac),
            ..base_cfg()
        }
    }

    /// `c` after the receiver reported the levels of four subwoofers.
    pub(crate) fn four_subwoofers(mut c: DeviceConfig) -> DeviceConfig {
        c.raise_reported_subwoofers(4);
        c
    }

    /// `c` after the receiver answered each value of `LATE_QUERIES`.
    pub(crate) fn all_answered(mut c: DeviceConfig) -> DeviceConfig {
        use crate::device::discovery::LATE_QUERIES;
        c.add_answered_queries(LATE_QUERIES.into_iter().collect());
        c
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

    /// The switches and numbers of the sound settings.
    fn sound_kinds() -> Vec<EntityKind> {
        use strum::VariantArray;
        let switches = SwitchKind::VARIANTS
            .iter()
            .filter(|k| (**k as u8) >= (SwitchKind::Subwoofer as u8))
            .map(|&k| EntityKind::Switch(k));
        let numbers = NumberKind::VARIANTS
            .iter()
            .filter(|k| (**k as u8) >= (NumberKind::Subwoofer1Level as u8))
            .map(|&k| EntityKind::Number(k));
        switches.chain(numbers).collect()
    }

    #[test]
    fn the_sound_switches_and_numbers_have_their_ids_and_names() {
        let c = cfg(true, true);
        let expected = [
            ("switch.subwoofer", "Subwoofer"),
            ("switch.subwoofer_level_adjust", "Subwoofer Level Adjust"),
            ("switch.cinema_eq", "Cinema EQ"),
            ("switch.loudness_management", "Loudness Management"),
            ("switch.speaker_virtualizer", "Speaker Virtualizer"),
            ("switch.neural_x", "Neural:X"),
            ("switch.center_spread", "Center Spread"),
            ("switch.audyssey_lfc", "Audyssey LFC"),
            ("switch.graphic_eq", "Graphic EQ"),
            ("switch.headphone_eq", "Headphone EQ"),
            ("switch.dialog_level_adjust", "Dialog Level Adjust"),
            ("switch.front_height", "Front Height"),
            ("switch.auto_flag_detect", "Auto Flag Detect"),
            ("switch.tactile_transducer", "Tactile Transducer"),
            ("switch.imax_subwoofer_mode", "IMAX Subwoofer Mode"),
            ("number.subwoofer_1_level", "Subwoofer 1 Level"),
            ("number.subwoofer_2_level", "Subwoofer 2 Level"),
            ("number.subwoofer_3_level", "Subwoofer 3 Level"),
            ("number.subwoofer_4_level", "Subwoofer 4 Level"),
            ("number.dialog_level", "Dialog Level"),
            ("number.center_level", "Center Level"),
            ("number.dialog_control", "Dialog Control"),
            ("number.lfe_level", "LFE Level"),
            ("number.bass_sync", "Bass Sync"),
            ("number.audio_delay", "Audio Delay"),
        ];
        let kinds = sound_kinds();
        assert_eq!(expected.len(), kinds.len());
        for (kind, (id, name)) in kinds.into_iter().zip(expected) {
            assert_eq!(format!("{id}.SERIAL0000001"), kind.entity_id(c.key()));
            assert_eq!(format!("AVR {name}"), entity_name(&c.name, kind));
        }
        // The ids before them stay.
        for (kind, id) in [
            (EntityKind::Switch(SwitchKind::Trigger1), "switch.trigger_1"),
            (EntityKind::Number(NumberKind::Bass), "number.bass"),
        ] {
            assert_eq!(format!("{id}.SERIAL0000001"), kind.entity_id(c.key()));
        }
    }

    #[test]
    fn the_sound_switches_and_numbers_come_with_telnet_only() {
        use denon_marantz::UpdateMethod;
        let has = |c: &DeviceConfig, kind| EntityKind::all(c).any(|k| k == kind);
        let telnet = all_answered(four_subwoofers(cfg(true, true)));
        let read = crate::config_store::read_with_version(telnet.clone(), "0301");
        // The command list of receivers with HEOS has no front height and no auto flag detect.
        let older = [
            EntityKind::Switch(SwitchKind::FrontHeight),
            EntityKind::Switch(SwitchKind::AutoFlagDetect),
        ];
        for kind in sound_kinds() {
            assert!(has(&telnet, kind), "{kind:?}");
            assert_eq!(!older.contains(&kind), has(&read, kind), "{kind:?}");
            // The HTTP reads of the driver do not give these values.
            let http = all_answered(four_subwoofers(cfg(false, true)));
            assert!(!has(&http, kind), "{kind:?}");
            for method in [UpdateMethod::AppCommand, UpdateMethod::StatusPages] {
                let http = all_answered(four_subwoofers(http_read(method, None)));
                assert!(!has(&http, kind), "{kind:?} {method:?}");
            }
        }
        // Marantz has no query for the auto flag detect.
        let marantz = DeviceConfig {
            is_denon: false,
            ..cfg(true, true)
        };
        assert!(!has(&marantz, older[1]));
        assert!(has(&marantz, older[0]));
    }

    #[test]
    fn a_value_that_the_receiver_does_not_answer_gives_no_switch_and_no_number() {
        use crate::config_store::{ProbeResult, read_with_version};
        use denon_marantz::{Query, QuerySet};
        let without = |absent: QuerySet| -> Vec<EntityKind> {
            let c = read_with_version(all_answered(four_subwoofers(cfg(true, true))), "0301");
            let c = c.with_probe(Some(ProbeResult {
                absent,
                ..Default::default()
            }));
            EntityKind::all(&c).collect()
        };
        let subwoofer = EntityKind::Switch(SwitchKind::Subwoofer);
        let levels = [
            EntityKind::Switch(SwitchKind::SubwooferLevelAdjust),
            EntityKind::Number(NumberKind::Subwoofer1Level),
            EntityKind::Number(NumberKind::Subwoofer2Level),
            EntityKind::Number(NumberKind::Subwoofer3Level),
            EntityKind::Number(NumberKind::Subwoofer4Level),
        ];
        let all = without(QuerySet::default());
        assert!(all.contains(&subwoofer));
        assert!(levels.iter().all(|k| all.contains(k)));
        let no_levels = without(QuerySet::default().with(Query::SubwooferLevel));
        assert!(no_levels.contains(&subwoofer));
        assert!(
            levels.iter().all(|k| !no_levels.contains(k)),
            "{no_levels:?}"
        );
        // Without `PSSWR` the subwoofer can have the `CVSW` form.
        let no_switch_query = without(QuerySet::default().with(Query::Subwoofer));
        assert!(no_switch_query.contains(&subwoofer));
        assert!(levels.iter().all(|k| no_switch_query.contains(k)));
        let no_form = without(
            QuerySet::default()
                .with(Query::Subwoofer)
                .with(Query::ChannelVolume),
        );
        assert!(!no_form.contains(&subwoofer));
        // The dialog level and its level adjust have one query.
        let no_dialog = without(QuerySet::default().with(Query::DialogLevel));
        for kind in [
            EntityKind::Switch(SwitchKind::DialogLevelAdjust),
            EntityKind::Number(NumberKind::DialogLevel),
        ] {
            assert!(all.contains(&kind), "{kind:?}");
            assert!(!no_dialog.contains(&kind), "{kind:?}");
        }
        for (query, kind) in [
            (Query::CinemaEq, EntityKind::Switch(SwitchKind::CinemaEq)),
            (Query::Lfc, EntityKind::Switch(SwitchKind::AudysseyLfc)),
            (Query::LfeLevel, EntityKind::Number(NumberKind::LfeLevel)),
            (
                Query::AudioDelay,
                EntityKind::Number(NumberKind::AudioDelay),
            ),
        ] {
            assert!(all.contains(&kind), "{kind:?}");
            let absent = without(QuerySet::default().with(query));
            assert!(!absent.contains(&kind), "{kind:?}");
        }
    }

    /// The numbers of `LATE_QUERIES` need a stored answer of the receiver. A probe result alone
    /// gives none of them, also not one that has the value as absent or unknown. A value that the
    /// stored probe found absent has no number.
    #[test]
    fn a_number_of_a_late_value_needs_an_answer_of_the_receiver() {
        use crate::config_store::{ProbeResult, read_with_version};
        use denon_marantz::{Query, QuerySet};
        let numbers = [
            (Query::CenterLevel, NumberKind::CenterLevel),
            (Query::DialogControl, NumberKind::DialogControl),
            (Query::LfeLevel, NumberKind::LfeLevel),
            (Query::BassSync, NumberKind::BassSync),
        ];
        let offered = |c: &DeviceConfig| -> Vec<Query> {
            let has = |kind| EntityKind::all(c).any(|k| k == EntityKind::Number(kind));
            let offered = numbers.into_iter().filter(|&(_, kind)| has(kind));
            offered.map(|(query, _)| query).collect()
        };
        let c = read_with_version(cfg(true, true), "0301");
        assert_eq!(Vec::<Query>::new(), offered(&cfg(true, true)));
        assert_eq!(Vec::<Query>::new(), offered(&c));
        // A probe that got no answer: one value absent, one unknown.
        let silent = c.clone().with_probe(Some(ProbeResult {
            absent: QuerySet::EMPTY.with(Query::LfeLevel),
            unknown: QuerySet::EMPTY.with(Query::CenterLevel),
            complete: true,
            ..ProbeResult::default()
        }));
        assert_eq!(Vec::<Query>::new(), offered(&silent));
        // One answer gives that number and no other.
        let mut one = c;
        assert!(one.add_answered_queries(QuerySet::EMPTY.with(Query::DialogControl)));
        assert_eq!(vec![Query::DialogControl], offered(&one));
        // An answer to the unknown value gives its number. The absent value stays hidden.
        let mut marked = silent;
        let both = QuerySet::EMPTY
            .with(Query::LfeLevel)
            .with(Query::CenterLevel);
        assert!(marked.add_answered_queries(both));
        assert_eq!(vec![Query::CenterLevel], offered(&marked));
        // HTTP mode does not read the values.
        let http = all_answered(cfg(false, true));
        assert_eq!(Vec::<Query>::new(), offered(&http));
    }

    /// Subwoofer 1 has its level number with the plain rule. A higher subwoofer has one only after
    /// the receiver reported its level.
    #[test]
    fn a_subwoofer_level_number_needs_a_reported_subwoofer() {
        use NumberKind as N;
        let levels = [
            N::Subwoofer1Level,
            N::Subwoofer2Level,
            N::Subwoofer3Level,
            N::Subwoofer4Level,
        ];
        let offered = |c: &DeviceConfig| -> Vec<bool> {
            let has = |kind| EntityKind::all(c).any(|k| k == EntityKind::Number(kind));
            levels.into_iter().map(has).collect()
        };
        for read in [false, true] {
            let mut c = cfg(true, true);
            if read {
                c = crate::config_store::read_with_version(c, "0301");
            }
            assert_eq!(vec![true, false, false, false], offered(&c), "{read}");
            for (reported, expected) in [
                (1, [true, false, false, false]),
                (2, [true, true, false, false]),
                (4, [true, true, true, true]),
                // The value does not go down.
                (3, [true, true, true, true]),
            ] {
                c.raise_reported_subwoofers(reported);
                assert_eq!(expected.to_vec(), offered(&c), "{read} {reported}");
            }
        }
        // Without a read of the level, a reported subwoofer gives no number.
        assert_eq!(vec![false; 4], offered(&four_subwoofers(cfg(false, true))));
    }

    /// A switch and a number show the value of the receiver, so the driver must ask for it after
    /// the connect: in the start groups of the library, in its own extra queries or in its late
    /// queries.
    #[test]
    fn the_value_of_each_switch_and_number_is_asked_after_the_connect() {
        use crate::device::discovery::{EXTRA_QUERIES, LATE_QUERIES, OLDER_QUERIES};
        use denon_marantz::Brand;
        use denon_marantz::proto::telnet::{QueryGroup, queries};
        use strum::VariantArray;
        for brand in [Brand::Denon, Brand::Marantz] {
            let driver = EXTRA_QUERIES
                .iter()
                .chain(OLDER_QUERIES.iter())
                .chain(LATE_QUERIES.iter())
                .filter_map(|query| query.text(brand));
            let asked: Vec<&str> = queries(brand, QueryGroup::START_ORDER)
                .chain(driver)
                .collect();
            let switches = SwitchKind::VARIANTS
                .iter()
                .map(|&k| (EntityKind::Switch(k), switch::query(k)));
            let numbers = NumberKind::VARIANTS
                .iter()
                .map(|&k| (EntityKind::Number(k), number::query(k)));
            for (kind, query) in switches.chain(numbers) {
                // `None`: the brand has no query for the value, so it has no entity.
                if let Some(text) = query.text(brand) {
                    assert!(asked.contains(&text), "{brand:?} {kind:?}: {text}");
                }
            }
        }
    }

    /// The attributes of `change` with the names of the API, as the library sends them. A
    /// position goes out with or without its time.
    pub(crate) fn json(change: &Change) -> Map<String, Value> {
        use lib::EntityKind as _;
        match change {
            Change::MediaPlayer(attrs) => {
                let change = attrs.update();
                let mut update = change.update.unwrap_or_default();
                if let Some(state) = change.state {
                    update = update.state(state);
                }
                if let Some(duration) = change.duration {
                    update = update.duration(duration);
                }
                if let Some(position) = change.position {
                    update = match position.at {
                        Some(at) => update.position_at(
                            position.seconds,
                            std::time::SystemTime::try_from(at).expect("time"),
                        ),
                        None => update.position(position.seconds),
                    };
                }
                lib::MediaPlayer::attributes(update)
            }
            Change::Remote(attrs) => lib::Remote::attributes(attrs.update()),
            Change::Select(_, attrs) => lib::Select::attributes(attrs.update()),
            Change::Sensor(_, attrs) => lib::Sensor::attributes(attrs.update()),
            Change::Switch(_, attrs) => lib::Switch::attributes(attrs.update()),
            Change::Number(_, attrs) => lib::Number::attributes(attrs.update()),
        }
    }

    /// `new` after [`Attributes::keep_known`] with `known`.
    fn kept<A: Attributes>(known: &A, mut new: A) -> A {
        new.keep_known(known);
        new
    }

    fn texts(list: &[&str]) -> Vec<String> {
        list.iter().map(|&text| text.to_owned()).collect()
    }

    /// A select with `state`, the current option `current` and the options `options`.
    fn select_attrs(
        state: Option<lib::SelectState>,
        current: Option<&str>,
        options: Option<&[&str]>,
    ) -> select::SelectAttrs {
        select::SelectAttrs {
            state,
            current_option: current.map(str::to_owned),
            options: options.map(texts),
        }
    }

    #[test]
    fn keep_known_keeps_the_option_of_a_select() {
        let on = Some(lib::SelectState::On);
        let unknown = || select_attrs(on, Some("--"), Some(&["--"]));
        // The options stay: they are not a value of the receiver that comes later.
        let known = select_attrs(on, Some("Stereo"), Some(&["Stereo"]));
        assert_eq!(
            select_attrs(on, None, Some(&["--"])),
            kept(&known, unknown())
        );
        // The known option of a speaker preset is a digit.
        let numbers = select_attrs(None, Some("1"), None);
        assert_eq!(
            select_attrs(on, None, Some(&["--"])),
            kept(&numbers, unknown())
        );
        // No known option.
        for known in [
            select_attrs(None, Some("--"), None),
            select_attrs(on, None, None),
        ] {
            assert_eq!(unknown(), kept(&known, unknown()));
        }
        // An empty option list does not replace a list with entries.
        let known = select_attrs(None, Some("Stereo"), Some(&["Stereo"]));
        assert_eq!(
            select_attrs(on, None, None),
            kept(&known, select_attrs(on, Some("--"), Some(&[])))
        );
        let empty = || select_attrs(on, None, Some(&[]));
        for known in [
            select_attrs(None, None, Some(&[])),
            select_attrs(on, None, None),
        ] {
            assert_eq!(empty(), kept(&known, empty()));
        }
        // A known option.
        for option in ["Movie", "2"] {
            let new = || select_attrs(on, Some(option), Some(&[option]));
            let known = select_attrs(None, Some("Stereo"), Some(&["Stereo"]));
            assert_eq!(new(), kept(&known, new()));
        }
        // The state `UNAVAILABLE` takes all values.
        let unavailable = || select_attrs(Some(lib::SelectState::Unavailable), Some("--"), None);
        let known = select_attrs(on, Some("Stereo"), None);
        assert_eq!(unavailable(), kept(&known, unavailable()));
    }

    /// A sensor with `state`, the value `value` and `unit`.
    fn sensor_attrs(
        state: Option<lib::SensorState>,
        value: Option<lib::SensorValue>,
        unit: Option<&'static str>,
    ) -> sensor::SensorAttrs {
        sensor::SensorAttrs { state, value, unit }
    }

    #[test]
    fn keep_known_keeps_the_value_and_the_unit_of_a_sensor() {
        let on = Some(lib::SensorState::On);
        let empty = || Some(lib::SensorValue::from(sensor::EMPTY));
        let text = |text: &str| Some(lib::SensorValue::from(text));
        let number = |n: f64| Some(lib::SensorValue::Number(n));
        for unit in [None, Some(""), Some("ms")] {
            let unknown = sensor_attrs(on, empty(), unit);
            for known in [
                sensor_attrs(on, text("55"), Some("ms")),
                sensor_attrs(None, number(55.0), None),
            ] {
                assert_eq!(
                    sensor_attrs(on, None, None),
                    kept(&known, unknown.clone()),
                    "{unit:?}"
                );
            }
        }
        // No known value.
        let unknown = || sensor_attrs(on, empty(), None);
        for known in [
            sensor_attrs(None, empty(), Some("ms")),
            sensor_attrs(on, None, Some("ms")),
        ] {
            assert_eq!(unknown(), kept(&known, unknown()));
        }
        // A known value, also a number.
        for value in [text("Dolby"), number(20.0)] {
            let new = sensor_attrs(on, value, None);
            let known = sensor_attrs(None, text("55"), Some("ms"));
            assert_eq!(new, kept(&known, new.clone()));
        }
        // The state `UNAVAILABLE` takes all values.
        let unavailable = || sensor_attrs(Some(lib::SensorState::Unavailable), empty(), None);
        let known = sensor_attrs(on, text("55"), Some("ms"));
        assert_eq!(unavailable(), kept(&known, unavailable()));
    }

    #[test]
    fn keep_known_keeps_the_state_of_a_switch() {
        use lib::SwitchState as S;
        let switch = |state| switch::SwitchAttrs { state };
        for state in [S::On, S::Off] {
            assert_eq!(
                switch(None),
                kept(&switch(Some(state)), switch(Some(S::Unknown)))
            );
        }
        // No known state.
        for known in [Some(S::Unavailable), Some(S::Unknown), None] {
            let unknown = switch(Some(S::Unknown));
            assert_eq!(unknown, kept(&switch(known), unknown.clone()));
        }
        // A known state, and the state of a receiver that is not available.
        for state in [S::On, S::Off, S::Unavailable] {
            for known in [S::On, S::Off] {
                let new = switch(Some(state));
                assert_eq!(new, kept(&switch(Some(known)), new.clone()));
            }
        }
    }

    #[test]
    fn keep_known_keeps_the_value_of_a_number() {
        let number = |state, value| number::NumberAttrs { state, value };
        let on = Some(lib::NumberState::On);
        let unknown = || number(on, Some(None));
        assert_eq!(
            number(on, None),
            kept(&number(on, Some(Some(5.0))), unknown())
        );
        // No known value.
        for known in [number(None, Some(None)), number(on, None)] {
            assert_eq!(unknown(), kept(&known, unknown()));
        }
        let new = number(on, Some(Some(3.0)));
        assert_eq!(new, kept(&number(None, Some(Some(5.0))), new.clone()));
        // The state `UNAVAILABLE` takes all values.
        let unavailable = number(Some(lib::NumberState::Unavailable), Some(None));
        assert_eq!(
            unavailable,
            kept(&number(on, Some(Some(5.0))), unavailable.clone())
        );
    }

    #[test]
    fn keep_known_keeps_the_sound_mode_and_its_list_of_the_media_player() {
        use media_player::PlayerAttrs;
        // The other attributes stay, also an empty media type and the state.
        let unknown = PlayerAttrs {
            state: Some(lib::MediaPlayerState::On),
            sound_mode: Some(String::new()),
            sound_mode_list: Some(Vec::new()),
            volume: Some(0),
            media_type: Some(""),
            ..PlayerAttrs::default()
        };
        let known = PlayerAttrs {
            state: Some(lib::MediaPlayerState::Playing),
            sound_mode: Some("Stereo".into()),
            sound_mode_list: Some(texts(&["Stereo"])),
            volume: Some(40),
            media_type: Some("MUSIC"),
            ..PlayerAttrs::default()
        };
        let expected = PlayerAttrs {
            state: Some(lib::MediaPlayerState::On),
            volume: Some(0),
            media_type: Some(""),
            ..PlayerAttrs::default()
        };
        assert_eq!(expected, kept(&known, unknown.clone()));
        // No known sound mode and no known list.
        for empty in [
            PlayerAttrs {
                sound_mode: Some(String::new()),
                sound_mode_list: Some(Vec::new()),
                ..PlayerAttrs::default()
            },
            PlayerAttrs::default(),
        ] {
            assert_eq!(unknown, kept(&empty, unknown.clone()));
        }
        // Each of the two attributes is checked alone.
        let both_empty = || PlayerAttrs {
            sound_mode: Some(String::new()),
            sound_mode_list: Some(Vec::new()),
            ..PlayerAttrs::default()
        };
        let list_known = PlayerAttrs {
            sound_mode: Some(String::new()),
            sound_mode_list: Some(texts(&["Stereo"])),
            ..PlayerAttrs::default()
        };
        assert_eq!(
            PlayerAttrs {
                sound_mode: Some(String::new()),
                ..PlayerAttrs::default()
            },
            kept(&list_known, both_empty())
        );
        let mode_known = PlayerAttrs {
            sound_mode: Some("Stereo".into()),
            sound_mode_list: Some(Vec::new()),
            ..PlayerAttrs::default()
        };
        assert_eq!(
            PlayerAttrs {
                sound_mode_list: Some(Vec::new()),
                ..PlayerAttrs::default()
            },
            kept(&mode_known, both_empty())
        );
        let new = PlayerAttrs {
            sound_mode: Some("Movie".into()),
            sound_mode_list: Some(texts(&["Movie"])),
            ..PlayerAttrs::default()
        };
        assert_eq!(new, kept(&known, new.clone()));
    }

    /// A position pair at `seconds` without a time.
    #[expect(clippy::unnecessary_wraps, reason = "the type of the position field")]
    const fn pair(seconds: u32) -> Option<media_player::Position> {
        Some(media_player::Position { seconds, at: None })
    }

    #[test]
    fn keep_known_keeps_the_position_with_the_title() {
        use media_player::PlayerAttrs;
        let known = PlayerAttrs {
            source: Some("Online Music".into()),
            title: Some("Song".into()),
            duration: Some(200),
            ..PlayerAttrs::default()
        };
        // A wake: the title is not known yet, and the position is 0 without a time.
        let wake = PlayerAttrs {
            source: Some("Online Music".into()),
            title: Some(String::new()),
            duration: Some(0),
            position: pair(0),
            ..PlayerAttrs::default()
        };
        assert_eq!(
            PlayerAttrs {
                source: Some("Online Music".into()),
                ..PlayerAttrs::default()
            },
            kept(&known, wake.clone())
        );
        // A known title: its position goes out, also 0 of a new item.
        let new_item = PlayerAttrs {
            title: Some("Other song".into()),
            ..wake.clone()
        };
        assert_eq!(new_item, kept(&known, new_item.clone()));
        // Another source: the position goes out with the empty title.
        let other = PlayerAttrs {
            source: Some("CD".into()),
            ..wake.clone()
        };
        assert_eq!(other, kept(&known, other.clone()));
        // No known title: nothing is kept.
        let no_title = PlayerAttrs {
            title: Some(String::new()),
            ..known
        };
        assert_eq!(wake, kept(&no_title, wake.clone()));
    }

    /// A title equal to the source is the name of the source: it does not replace a known media
    /// title of the same source. A known title equal to the source is not a media title.
    #[test]
    fn keep_known_takes_the_source_name_as_no_title() {
        use media_player::PlayerAttrs;
        let player = |source: &str, title: &str| PlayerAttrs {
            source: Some(source.into()),
            title: Some(title.into()),
            duration: Some(0),
            position: pair(0),
            ..PlayerAttrs::default()
        };
        let source_only = PlayerAttrs {
            source: Some("Online Music".into()),
            ..PlayerAttrs::default()
        };
        let song = player("Online Music", "Song");
        assert_eq!(
            source_only,
            kept(&song, player("Online Music", "Online Music"))
        );
        let next = player("Online Music", "Next song");
        assert_eq!(next, kept(&song, next.clone()));
        // No media title is known: the name of the source goes out.
        let name = player("Online Music", "Online Music");
        assert_eq!(name, kept(&name, name.clone()));
        assert_eq!(name, kept(&source_only, name.clone()));
        // Another source: its name goes out.
        let other = player("CD", "CD");
        assert_eq!(other, kept(&song, other.clone()));
    }

    #[test]
    fn keep_known_keeps_the_media_texts_of_the_same_source() {
        use media_player::PlayerAttrs;
        type Field = fn(&mut PlayerAttrs) -> &mut Option<String>;
        let fields: [Field; 4] = [
            |a| &mut a.title,
            |a| &mut a.artist,
            |a| &mut a.album,
            |a| &mut a.image_url,
        ];
        let with = |source: Option<&str>, text: &str| {
            let mut attrs = PlayerAttrs {
                source: source.map(str::to_owned),
                ..PlayerAttrs::default()
            };
            for field in fields {
                *field(&mut attrs) = Some(text.to_owned());
            }
            attrs
        };
        let tuner = Some("Tuner");
        let tuner_only = || PlayerAttrs {
            source: tuner.map(str::to_owned),
            ..PlayerAttrs::default()
        };
        let empty = with(tuner, "");
        let known = with(tuner, "Known");
        assert_eq!(tuner_only(), kept(&known, empty.clone()));
        // Each text is checked alone: the other texts of `known` do not change the result.
        for field in fields {
            let one_empty = || {
                let mut attrs = tuner_only();
                *field(&mut attrs) = Some(String::new());
                attrs
            };
            let mut one = with(tuner, "");
            *field(&mut one) = Some("Known".into());
            assert_eq!(tuner_only(), kept(&one, one_empty()));
            let mut other = known.clone();
            *field(&mut other) = Some(String::new());
            assert_eq!(one_empty(), kept(&other, one_empty()));
            // A new text goes out, and the empty texts are taken out.
            let mut new = empty.clone();
            *field(&mut new) = Some("New".into());
            let mut expected = tuner_only();
            *field(&mut expected) = Some("New".into());
            assert_eq!(expected, kept(&known, new));
        }
        // Another source, or a source on one side only: the empty texts go out.
        let other = with(Some("CD"), "");
        assert_eq!(other, kept(&known, other.clone()));
        let no_source = PlayerAttrs {
            title: Some(String::new()),
            ..PlayerAttrs::default()
        };
        assert_eq!(no_source, kept(&known, no_source.clone()));
        assert_eq!(empty, kept(&with(None, "Known"), empty.clone()));
        // No source on both sides counts as the same source.
        let song = PlayerAttrs {
            title: Some("Song".into()),
            ..PlayerAttrs::default()
        };
        assert_eq!(PlayerAttrs::default(), kept(&song, no_source));
        // A media player that is not available takes all values.
        let unavailable = PlayerAttrs {
            state: Some(lib::MediaPlayerState::Unavailable),
            ..empty.clone()
        };
        assert_eq!(unavailable, kept(&known, unavailable.clone()));
        // No known text.
        assert_eq!(empty, kept(&tuner_only(), empty.clone()));
    }

    /// True if `change` has a value that [`Attributes::keep_known`] takes as not known.
    fn has_unknown(change: &Change) -> bool {
        let empty = |text: &Option<String>| text.as_deref() == Some("");
        match change {
            Change::MediaPlayer(a) => {
                empty(&a.sound_mode)
                    || a.sound_mode_list.as_ref().is_some_and(Vec::is_empty)
                    || [&a.title, &a.artist, &a.album, &a.image_url]
                        .into_iter()
                        .any(empty)
                    || (a.title.is_some() && a.title == a.source)
            }
            Change::Remote(_) => false,
            Change::Select(_, a) => {
                a.current_option.as_deref() == Some(sensor::EMPTY)
                    || a.options.as_ref().is_some_and(Vec::is_empty)
            }
            Change::Sensor(_, a) => a.value == Some(lib::SensorValue::from(sensor::EMPTY)),
            Change::Switch(_, a) => a.state == Some(lib::SwitchState::Unknown),
            Change::Number(_, a) => a.value == Some(None),
        }
    }

    /// `change` with a known value in place of each value that is not known.
    fn with_known_values(change: &Change) -> Change {
        let mut known = change.clone();
        let set = |text: &mut Option<String>, known: &str| {
            if text.is_some() {
                *text = Some(known.to_owned());
            }
        };
        match &mut known {
            Change::MediaPlayer(a) => {
                set(&mut a.sound_mode, "Stereo");
                if a.sound_mode_list.is_some() {
                    a.sound_mode_list = Some(texts(&["Stereo"]));
                }
                for text in [&mut a.title, &mut a.artist, &mut a.album, &mut a.image_url] {
                    set(text, "Known");
                }
            }
            Change::Remote(_) => {}
            Change::Select(_, a) => {
                set(&mut a.current_option, "Known");
                // Only an empty list is not known.
                if a.options.as_ref().is_some_and(Vec::is_empty) {
                    a.options = Some(texts(&["Known"]));
                }
            }
            Change::Sensor(_, a) => {
                a.value = Some("55".into());
                a.unit = Some("%");
            }
            Change::Switch(_, a) => a.state = Some(lib::SwitchState::On),
            Change::Number(_, a) => a.value = Some(Some(1.0)),
        }
        known
    }

    /// `change` after [`Attributes::keep_known`] with `known`, which has the same kind.
    fn kept_change(known: &Change, change: Change) -> Change {
        match (known, change) {
            (Change::MediaPlayer(k), Change::MediaPlayer(a)) => {
                Change::MediaPlayer(Box::new(kept(&**k, *a)))
            }
            (Change::Remote(k), Change::Remote(a)) => Change::Remote(kept(k, a)),
            (Change::Select(_, k), Change::Select(kind, a)) => Change::Select(kind, kept(k, a)),
            (Change::Sensor(_, k), Change::Sensor(kind, a)) => Change::Sensor(kind, kept(k, a)),
            (Change::Switch(_, k), Change::Switch(kind, a)) => Change::Switch(kind, kept(k, a)),
            (Change::Number(_, k), Change::Number(kind, a)) => Change::Number(kind, kept(k, a)),
            (known, change) => panic!("not the same kind: {known:?} {change:?}"),
        }
    }

    /// The number of values in `change`.
    fn values(change: &Change) -> usize {
        json(change).len()
    }

    /// [`Attributes::keep_known`] takes each value that is not known out of the attributes that
    /// the entities build for a receiver that gave only its power.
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
        // The number of entities that lost a value: selects, sensors, switches, numbers.
        let mut lost = [0; 4];
        for kind in EntityKind::all(&cfg) {
            let change = attributes(&view, kind);
            let before = values(&change);
            let cache = with_known_values(&change);
            assert!(!has_unknown(&cache), "{kind:?}: {cache:?}");
            let left = kept_change(&cache, change);
            assert!(!has_unknown(&left), "{kind:?}: {left:?}");
            let after = values(&left);
            let at = match kind {
                EntityKind::MediaPlayer => {
                    // The sound mode, its list and the four media texts are not known.
                    assert_eq!(before - 6, after, "{left:?}");
                    continue;
                }
                EntityKind::Remote => continue,
                EntityKind::Select(_) => 0,
                EntityKind::Sensor(_) => 1,
                EntityKind::Switch(_) => 2,
                EntityKind::Number(_) => 3,
            };
            // Each other entity has no value: `keep_known` must take a value of it.
            assert_eq!(known.contains(&kind), after == before, "{kind:?}: {left:?}");
            lost[at] += usize::from(after < before);
        }
        assert!(lost.iter().all(|count| *count > 0), "{lost:?}");
        // A media source with no title: the title is the source name, which is not known either.
        state.apply_message(&Message::parse("SINET").expect("message"));
        let view = View {
            state: &state,
            cfg: &cfg,
            connected: true,
            artwork_url: None,
            paused: false,
            sound_mode: select::active_sound_mode(&state, false).option(),
            sound_groups: false,
            heos: None,
            position: None,
            play_state_pending: false,
            keep_position: false,
        };
        let change = attributes(&view, EntityKind::MediaPlayer);
        let Change::MediaPlayer(built) = &change else {
            panic!("a media player: {change:?}");
        };
        assert_eq!(Some("NET"), built.title.as_deref());
        let left = kept_change(&with_known_values(&change), change);
        assert!(!has_unknown(&left), "{left:?}");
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
}
