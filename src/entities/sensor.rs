// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Sensor entities. Names, values and units are the ones of the Python integration.

use crate::config_store::{BeforeRead, DeviceConfig, Feature};
use crate::device::state::Dirty;
use crate::entities::{
    Attributes, EntityKind, SelectKind, SensorKind, View, drop_same, entity_name, is_off, select,
    store, take_unknown,
};
use denon_marantz::proto::{InOut, SamplingRate, Sleep};
use denon_marantz::{Query, Volume, Zone};
use lib::SensorValue;
use ucr_integration::entity as lib;

/// Shown for a value that is not known, and while the receiver is off.
pub const EMPTY: &str = "--";

/// The sensor entity `kind` of a receiver. Mute is binary, the others are custom sensors.
pub fn entity(cfg: &DeviceConfig, kind: SensorKind) -> lib::Entity<lib::Sensor> {
    let class = if kind == SensorKind::Mute {
        lib::SensorDeviceClass::Binary
    } else {
        lib::SensorDeviceClass::Custom
    };
    let id = EntityKind::Sensor(kind);
    let entity = lib::Sensor::entity(id.entity_id(cfg.key()), entity_name(&cfg.name, id))
        .with_device_class(class);
    match kind {
        SensorKind::VolumeDb => entity.with_custom_unit("dB").with_decimals(1),
        SensorKind::VolumeAbsolute => entity.with_decimals(1),
        SensorKind::AudioDelay => entity.with_custom_unit("ms").with_decimals(0),
        SensorKind::AudioSamplingRate => entity.with_custom_unit("kHz"),
        SensorKind::DialogLevel
        | SensorKind::StageWidth
        | SensorKind::StageHeight
        | SensorKind::BluetoothLevel => entity.with_custom_unit("dB").with_decimals(0),
        _ => entity,
    }
}

pub const fn name(kind: SensorKind) -> &'static str {
    match kind {
        SensorKind::VolumeDb => "Volume dB",
        SensorKind::VolumeAbsolute => "Absolute Volume",
        SensorKind::SoundMode => "Audio Output",
        SensorKind::InputSource => "Input Source",
        SensorKind::Mute => "Mute Status",
        SensorKind::Dimmer => "Dimmer",
        SensorKind::EcoMode => "Eco Mode",
        SensorKind::SleepTimer => "Sleep Timer",
        SensorKind::AudioDelay => "Audio Delay",
        SensorKind::AudioSignal => "Audio Signal",
        SensorKind::AudioSamplingRate => "Audio Sampling Rate",
        SensorKind::MonitorOutput => "Video Out Port",
        SensorKind::VideoHdmiSignalIn => "Video In Format",
        SensorKind::VideoHdmiSignalOut => "Video Out Format",
        SensorKind::InputChannels => "Input Channels",
        SensorKind::OutputChannels => "Output Channels",
        SensorKind::MaxResolution => "Resolution/Bandwidth",
        SensorKind::HdrInput => "HDR Input",
        SensorKind::HdrOutput => "HDR Output",
        SensorKind::PixelDepthInput => "Pixel Depth Input",
        SensorKind::PixelDepthOutput => "Pixel Depth Output",
        SensorKind::MaxFrlInput => "Max FRL Input",
        SensorKind::MaxFrlOutput => "Max FRL Output",
        SensorKind::ColorspaceInput => "Colorspace Input",
        SensorKind::ColorspaceOutput => "Colorspace Output",
        SensorKind::PictureMode => "Picture Mode",
        SensorKind::TunerFrequency => "Tuner Frequency",
        SensorKind::AllZoneStereo => "All Zone Stereo",
        SensorKind::DigitalCodec => "Digital Codec",
        SensorKind::DiracFilter => "Active Dirac Filter",
        SensorKind::ProLogicMode => "Pro Logic Mode",
        SensorKind::SurroundBackMode => "Surround Back Mode",
        SensorKind::FrontHeight => "Front Height",
        SensorKind::DynamicCompression => "Dynamic Compression",
        SensorKind::AutoFlagDetect => "Auto Flag Detect",
        SensorKind::DialogLevelAdjust => "Dialog Level Adjust",
        SensorKind::DialogLevel => "Dialog Level",
        SensorKind::AudysseyDsx => "Audyssey DSX",
        SensorKind::StageWidth => "Stage Width",
        SensorKind::StageHeight => "Stage Height",
        SensorKind::HeightGain => "Height Gain",
        SensorKind::InstaPrevue => "InstaPrevue",
        SensorKind::BluetoothLevel => "Bluetooth Level",
        SensorKind::SoundModeCategory => "Sound Mode Category",
    }
}

/// The query of the value. `None` for the tuner frequency, which depends on the tuner setup.
pub(super) const fn query(kind: SensorKind) -> Option<Query> {
    use SensorKind as S;
    Some(match kind {
        S::VolumeDb | S::VolumeAbsolute => Query::Volume,
        S::SoundMode => Query::SoundMode,
        S::InputSource => Query::Source,
        S::Mute => Query::Mute,
        S::Dimmer => Query::Dimmer,
        S::EcoMode => Query::Eco,
        S::SleepTimer => Query::Sleep,
        S::AudioDelay => Query::AudioDelay,
        S::AudioSignal => Query::AudioSignal,
        S::AudioSamplingRate => Query::SamplingRate,
        S::MonitorOutput => Query::HdmiOutput,
        S::VideoHdmiSignalIn => Query::VideoInput,
        S::VideoHdmiSignalOut => Query::VideoOutput,
        S::InputChannels => Query::InputChannels,
        S::OutputChannels => Query::OutputChannels,
        S::MaxResolution => Query::HdmiMaxResolution,
        S::HdrInput | S::HdrOutput => Query::HdrFormat,
        S::PixelDepthInput | S::PixelDepthOutput => Query::PixelDepth,
        S::MaxFrlInput | S::MaxFrlOutput => Query::MaxFrl,
        S::ColorspaceInput | S::ColorspaceOutput => Query::ColorSpace,
        S::PictureMode => Query::PictureMode,
        S::TunerFrequency => return None,
        S::AllZoneStereo => Query::AllZoneStereo,
        S::DigitalCodec => Query::DigitalCodec,
        S::DiracFilter => Query::DiracFilter,
        S::ProLogicMode => Query::ProLogicMode,
        S::SurroundBackMode => Query::SurroundBackMode,
        S::FrontHeight => Query::FrontHeight,
        S::DynamicCompression => Query::DynamicCompression,
        S::AutoFlagDetect => Query::AutoFlagDetect,
        S::DialogLevelAdjust | S::DialogLevel => Query::DialogLevel,
        S::AudysseyDsx => Query::AudysseyDsx,
        S::StageWidth => Query::StageWidth,
        S::StageHeight => Query::StageHeight,
        S::HeightGain => Query::HeightGain,
        S::InstaPrevue => Query::InstaPrevue,
        S::BluetoothLevel => Query::BluetoothLevel,
        S::SoundModeCategory => Query::SoundModeCategory,
    })
}

/// The values of older receivers.
#[cfg(test)]
pub(super) const fn is_older(kind: SensorKind) -> bool {
    use SensorKind as S;
    matches!(
        kind,
        S::ProLogicMode
            | S::SurroundBackMode
            | S::FrontHeight
            | S::DynamicCompression
            | S::AutoFlagDetect
            | S::AudysseyDsx
            | S::StageWidth
            | S::StageHeight
            | S::HeightGain
            | S::InstaPrevue
    )
}

/// The receiver may have the value (see `DeviceConfig::offers_query`), and the setup and the
/// connection allow it.
pub fn available(cfg: &DeviceConfig, kind: SensorKind) -> bool {
    query(kind).is_none_or(|query| cfg.offers_query(query)) && allowed(cfg, kind)
}

/// The setup allows the sensor: the Dirac filter needs the Dirac setup option and the tuner
/// frequency a receiver that may have a tuner. The driver must get the value (see
/// `DeviceConfig::reads_value`).
fn allowed(cfg: &DeviceConfig, kind: SensorKind) -> bool {
    let setup = match kind {
        SensorKind::DiracFilter => cfg.has_dirac(),
        SensorKind::TunerFrequency => cfg.offers(Feature::Tuner),
        _ => true,
    };
    // Without a query, the value comes on telnet only.
    setup
        && query(kind).map_or(cfg.use_telnet, |query| {
            cfg.reads_value(query, before_read(kind))
        })
}

/// The seven sensors that the Python integration has without telnet come before the receiver is
/// read.
const fn before_read(kind: SensorKind) -> BeforeRead {
    match kind {
        SensorKind::VolumeDb
        | SensorKind::VolumeAbsolute
        | SensorKind::SoundMode
        | SensorKind::InputSource
        | SensorKind::Mute
        | SensorKind::Dimmer
        | SensorKind::EcoMode => BeforeRead::Shown,
        _ => BeforeRead::Hidden,
    }
}

/// The attributes of a sensor. `None`: not in the send.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SensorAttrs {
    pub state: Option<lib::SensorState>,
    pub value: Option<SensorValue>,
    /// `None` also for a value without a unit: the library cannot send a unit of null.
    pub unit: Option<&'static str>,
}

impl Attributes for SensorAttrs {
    type Update = lib::SensorUpdate;

    /// An empty value ([`EMPTY`]) is taken out with its unit.
    fn keep_known(&mut self, known: &Self) {
        if self.state == Some(lib::SensorState::Unavailable) {
            return;
        }
        if take_unknown(&mut self.value, known.value.as_ref(), is_empty_value) {
            self.unit = None;
        }
    }

    fn drop_same(&mut self, known: &Self) {
        let Self { state, value, unit } = self;
        drop_same(state, known.state.as_ref());
        drop_same(value, known.value.as_ref());
        drop_same(unit, known.unit.as_ref());
    }

    fn update(&self) -> lib::SensorUpdate {
        let Self { state, value, unit } = self;
        let mut update = lib::SensorUpdate::new();
        if let Some(state) = *state {
            update = update.state(state);
        }
        if let Some(value) = value {
            update = update.value(value.clone());
        }
        if let Some(unit) = *unit {
            update = update.unit(unit);
        }
        update
    }

    fn store(self, known: &mut Self) {
        let Self { state, value, unit } = self;
        store(state, &mut known.state);
        store(value, &mut known.value);
        store(unit, &mut known.unit);
    }
}

/// The value is [`EMPTY`].
fn is_empty_value(value: &SensorValue) -> bool {
    matches!(value, SensorValue::Text(text) if text == EMPTY)
}

/// The groups that a sensor reads.
pub const fn groups(kind: SensorKind) -> Dirty {
    use SensorKind as S;
    match kind {
        S::VolumeDb | S::VolumeAbsolute => Dirty::VOLUME,
        // The signal gives the name of the sound, else the sound mode does, with the name of the
        // sound mode list.
        S::SoundMode => Dirty::SIGNAL.or(Dirty::SOUND_MODE).or(Dirty::SOUND_MODES),
        S::InputSource => Dirty::SOURCE.or(Dirty::SOURCES),
        S::Mute => Dirty::MUTE,
        S::Dimmer => Dirty::DIMMER,
        S::EcoMode => Dirty::ECO,
        S::SleepTimer => Dirty::SLEEP,
        S::AudioSignal
        | S::AudioSamplingRate
        | S::VideoHdmiSignalIn
        | S::VideoHdmiSignalOut
        | S::InputChannels
        | S::OutputChannels
        | S::MaxResolution
        | S::HdrInput
        | S::HdrOutput
        | S::PixelDepthInput
        | S::PixelDepthOutput
        | S::MaxFrlInput
        | S::MaxFrlOutput
        | S::ColorspaceInput
        | S::ColorspaceOutput => Dirty::SIGNAL,
        S::MonitorOutput => Dirty::VIDEO,
        S::PictureMode => Dirty::PICTURE,
        S::TunerFrequency => Dirty::TUNER,
        S::AllZoneStereo => Dirty::ALL_ZONE_STEREO,
        S::DigitalCodec => Dirty::DIGITAL_CODEC,
        S::DiracFilter => Dirty::DIRAC,
        S::AudioDelay
        | S::ProLogicMode
        | S::SurroundBackMode
        | S::FrontHeight
        | S::DynamicCompression
        | S::AutoFlagDetect
        | S::DialogLevelAdjust
        | S::DialogLevel
        | S::AudysseyDsx
        | S::StageWidth
        | S::StageHeight
        | S::HeightGain => Dirty::SOUND_SETTINGS,
        S::InstaPrevue => Dirty::INSTA_PREVUE,
        S::BluetoothLevel => Dirty::BLUETOOTH,
        S::SoundModeCategory => Dirty::SOUND_MODE,
    }
}

/// The attributes of a sensor.
pub fn attributes(v: &View<'_>, kind: SensorKind) -> SensorAttrs {
    let state = if v.connected {
        lib::SensorState::On
    } else {
        lib::SensorState::Unavailable
    };
    let (value, unit) = value(v, kind);
    SensorAttrs {
        state: Some(state),
        value: Some(value),
        unit,
    }
}

/// Volume of the Remote: the dB value plus 80, from 0 to 98.
pub fn absolute_volume(volume: Volume) -> f64 {
    f64::from(volume.db_above_min())
}

/// A text value, or [`EMPTY`] without one. A `String` is moved, not copied.
fn text<T: Into<String>>(v: Option<T>) -> SensorValue {
    SensorValue::Text(v.map_or_else(|| EMPTY.to_owned(), Into::into))
}

/// A number, or [`EMPTY`] without one.
fn number<T: Into<f64>>(v: Option<T>) -> SensorValue {
    v.map_or_else(|| EMPTY.into(), |n| SensorValue::Number(n.into()))
}

/// The sampling rate in kHz, without a unit.
fn khz(rate: Option<SamplingRate>) -> SensorValue {
    text(rate.map(|rate| rate.khz_text().to_string()))
}

fn on_off(v: Option<bool>) -> SensorValue {
    text(v.map(|on| if on { "ON" } else { "OFF" }))
}

fn pick<T, R>(io: &InOut<T>, input: bool, f: impl FnOnce(&T) -> R) -> Option<R> {
    let value = if input { &io.input } else { &io.output };
    value.as_ref().map(f)
}

/// The sound mode of the `MS` event, with the name that `SoundModeList::name_for` gives for it: a
/// name of the sound mode list, or the name of a mode that the library knows, also before the list
/// is read. So `DOLBY ATMOS` shows `Dolby Atmos`, as the audio information of the receiver does.
/// Without a name it is the text of the receiver.
fn sound_mode_name<'a>(
    device: &'a denon_marantz::DeviceState,
    zone: &'a denon_marantz::ZoneState,
) -> Option<&'a str> {
    let raw = zone.sound_mode.as_deref()?;
    Some(device.sound_modes.name_for(raw).unwrap_or(raw))
}

/// Value and unit of a sensor. `None`: the value has no unit.
fn value(v: &View<'_>, kind: SensorKind) -> (SensorValue, Option<&'static str>) {
    let zone = v.state.zone(Zone::Main);
    let device = v.state.device();
    let signal = &device.signal;
    let sound = &device.sound_settings;
    if is_off(v) {
        // These keep their value while the receiver is off. All others are empty.
        match kind {
            SensorKind::Mute => return ("off".into(), None),
            SensorKind::MonitorOutput | SensorKind::InputSource => {}
            SensorKind::SleepTimer => return (EMPTY.into(), Some("")),
            _ => return (EMPTY.into(), None),
        }
    }
    let value = match kind {
        SensorKind::VolumeDb => number(zone.volume.map(|x| round1(f64::from(x.db())))),
        SensorKind::VolumeAbsolute => number(zone.volume.map(absolute_volume)),
        SensorKind::SoundMode => text(
            signal
                .audio_sound
                .as_deref()
                .or_else(|| sound_mode_name(device, zone)),
        ),
        SensorKind::InputSource => text(
            zone.source
                .as_ref()
                .map(|source| select::source_label(v, source)),
        ),
        SensorKind::Mute => if zone.muted == Some(true) {
            "on"
        } else {
            "off"
        }
        .into(),
        SensorKind::Dimmer => text(device.dimmer.map(|x| x.label())),
        SensorKind::EcoMode => text(device.eco_mode.map(|x| x.label())),
        SensorKind::SleepTimer => {
            return match zone.sleep {
                Some(Sleep::Minutes(m)) => (SensorValue::Number(m.into()), Some("min")),
                // The empty unit clears the minutes.
                _ => ("Off".into(), Some("")),
            };
        }
        SensorKind::AudioDelay => number(sound.audio_delay),
        SensorKind::AudioSignal => text(signal.audio_signal.as_deref()),
        SensorKind::AudioSamplingRate => khz(signal.sampling_rate),
        SensorKind::MonitorOutput => text(device.video_settings.hdmi_output.map(|x| x.label())),
        SensorKind::VideoHdmiSignalIn => text(pick(&signal.video, true, Clone::clone)),
        SensorKind::VideoHdmiSignalOut => text(pick(&signal.video, false, Clone::clone)),
        SensorKind::InputChannels => text(pick(&signal.channels, true, ToString::to_string)),
        SensorKind::OutputChannels => text(pick(&signal.channels, false, ToString::to_string)),
        SensorKind::MaxResolution => text(signal.max_hdmi_resolution.map(|x| x.label())),
        SensorKind::HdrInput => text(pick(&signal.hdr, true, Clone::clone)),
        SensorKind::HdrOutput => text(pick(&signal.hdr, false, Clone::clone)),
        // An input depth that the receiver reports as unknown while a signal comes in shows the
        // output depth. A side without a video signal has no depth.
        SensorKind::PixelDepthInput => {
            text(pick(&signal.effective_pixel_depth(), true, |x| x.label()))
        }
        SensorKind::PixelDepthOutput => {
            text(pick(&signal.effective_pixel_depth(), false, |x| x.label()))
        }
        SensorKind::MaxFrlInput => text(pick(&signal.max_frl, true, Clone::clone)),
        SensorKind::MaxFrlOutput => text(pick(&signal.max_frl, false, Clone::clone)),
        // The color space with BT.2020, for example `4:2:2/BT.2020`.
        SensorKind::ColorspaceInput => text(signal.video_color().input.map(|x| x.to_string())),
        SensorKind::ColorspaceOutput => text(signal.video_color().output.map(|x| x.to_string())),
        SensorKind::PictureMode => text(device.picture_settings.mode.map(|x| x.label())),
        SensorKind::TunerFrequency => text(tuner_text(device)),
        SensorKind::AllZoneStereo => on_off(device.all_zone_stereo),
        SensorKind::DigitalCodec => text(device.digital_codec.map(|x| x.label())),
        SensorKind::DiracFilter => text(select::current(v, SelectKind::DiracFilter)),
        SensorKind::ProLogicMode => text(sound.pro_logic_mode.map(|x| x.label())),
        SensorKind::SurroundBackMode => text(sound.surround_back_mode.map(|x| x.label())),
        SensorKind::FrontHeight => on_off(sound.front_height),
        SensorKind::DynamicCompression => text(sound.dynamic_compression.map(|x| x.label())),
        SensorKind::AutoFlagDetect => on_off(sound.auto_flag_detect),
        SensorKind::DialogLevelAdjust => on_off(sound.dialog_level_adjust),
        SensorKind::DialogLevel => number(sound.dialog_level),
        SensorKind::AudysseyDsx => text(sound.audyssey_dsx.map(|x| x.label())),
        SensorKind::StageWidth => number(sound.stage_width),
        SensorKind::StageHeight => number(sound.stage_height),
        SensorKind::HeightGain => text(sound.height_gain.map(|x| x.label())),
        SensorKind::InstaPrevue => on_off(device.insta_prevue),
        SensorKind::BluetoothLevel => number(device.bluetooth_level_db()),
        SensorKind::SoundModeCategory => text(zone.sound_mode_category.map(|x| x.label())),
    };
    let unit = match kind {
        SensorKind::VolumeDb
        | SensorKind::DialogLevel
        | SensorKind::StageWidth
        | SensorKind::StageHeight
        | SensorKind::BluetoothLevel => Some("dB"),
        SensorKind::AudioDelay => Some("ms"),
        _ => None,
    };
    (value, unit)
}

/// The frequency of the tuner with its unit.
pub fn tuner_text(device: &denon_marantz::DeviceState) -> Option<String> {
    device.tuner.frequency.map(|f| f.to_string())
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_rate_is_khz_without_unit() {
        for (hz, khz) in [
            (44_100, "44.1"),
            (48_000, "48"),
            (176_400, "176.4"),
            (22_050, "22.05"),
        ] {
            let rate = Some(SamplingRate::from_hz(hz));
            assert_eq!(super::khz(rate), SensorValue::from(khz));
        }
        assert_eq!(khz(None), SensorValue::from(EMPTY));
    }

    #[test]
    fn absolute_volume_is_db_plus_80() {
        let v = Volume::from_db_rounded(-40.0).expect("volume");
        assert!((absolute_volume(v) - 40.0).abs() < f64::EPSILON);
        let v = Volume::from_db_rounded(-80.0).expect("volume");
        assert!(absolute_volume(v).abs() < f64::EPSILON);
        let v = Volume::from_db_rounded(-40.5).expect("volume");
        assert!((absolute_volume(v) - 39.5).abs() < f64::EPSILON);
        let v = Volume::from_db_rounded(18.0).expect("volume");
        assert!((absolute_volume(v) - 98.0).abs() < f64::EPSILON);
    }
}
