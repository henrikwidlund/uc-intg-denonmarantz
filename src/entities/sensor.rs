// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Sensor entities. Names, values and units are the ones of the Python integration.

use crate::config_store::{BeforeRead, DeviceConfig, Feature};
use crate::entities::{
    EntityKind, SelectKind, SensorKind, View, availability, entity_name, is_off, select,
};
use denon_marantz::proto::{InOut, SamplingRate, Sleep};
use denon_marantz::{Query, Volume, Zone};
use serde_json::{Map, Value, json};
use uc_api::SensorDeviceClass;
use uc_api::intg::AvailableIntgEntity;
use ucr_integration::entity as lib;

/// Shown for a value that is not known, and while the receiver is off.
pub const EMPTY: &str = "--";

pub fn definition(mut entity: AvailableIntgEntity, kind: SensorKind) -> AvailableIntgEntity {
    let class = if kind == SensorKind::Mute {
        SensorDeviceClass::Binary
    } else {
        SensorDeviceClass::Custom
    };
    entity.device_class = Some(class.as_ref().into());
    let mut options = Map::new();
    match kind {
        SensorKind::VolumeDb => {
            options.insert("custom_unit".into(), "dB".into());
            options.insert("decimals".into(), 1.into());
        }
        SensorKind::VolumeAbsolute => {
            options.insert("decimals".into(), 1.into());
        }
        SensorKind::AudioDelay => {
            options.insert("custom_unit".into(), "ms".into());
            options.insert("decimals".into(), 0.into());
        }
        SensorKind::AudioSamplingRate => {
            options.insert("custom_unit".into(), "kHz".into());
        }
        SensorKind::DialogLevel
        | SensorKind::StageWidth
        | SensorKind::StageHeight
        | SensorKind::BluetoothLevel => {
            options.insert("custom_unit".into(), "dB".into());
            options.insert("decimals".into(), 0.into());
        }
        _ => {}
    }
    entity.options = Some(options);
    entity
}

/// The sensor entity `kind` of a receiver. Mute is binary, the others are custom sensors.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the typed entities are used once main.rs runs on ucr-integration"
    )
)]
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

/// Insert the attributes of a sensor.
pub fn attributes(v: &View<'_>, kind: SensorKind, out: &mut Map<String, Value>) {
    out.insert("state".into(), availability(v).into());
    let (value, unit) = value(v, kind);
    out.insert("value".into(), value);
    // Null when the value has no unit, so the Remote does not keep an old one.
    out.insert("unit".into(), unit.into());
}

/// Volume of the Remote: the dB value plus 80, from 0 to 98.
pub fn absolute_volume(volume: Volume) -> f64 {
    f64::from(volume.db_above_min())
}

/// A text value, or [`EMPTY`] without one. A `String` is moved, not copied.
fn text<T: Into<String>>(v: Option<T>) -> Value {
    Value::String(v.map_or_else(|| EMPTY.to_owned(), Into::into))
}

/// The sampling rate in kHz, without a unit.
fn khz(rate: Option<SamplingRate>) -> Value {
    text(rate.map(|rate| rate.khz_text().to_string()))
}

fn on_off(v: Option<bool>) -> Value {
    text(v.map(|on| if on { "ON" } else { "OFF" }))
}

fn decibels(v: Option<i8>) -> Value {
    v.map_or_else(|| EMPTY.into(), |db| json!(db))
}

fn pick<T, R>(io: &InOut<T>, input: bool, f: impl FnOnce(&T) -> R) -> Option<R> {
    let value = if input { &io.input } else { &io.output };
    value.as_ref().map(f)
}

/// Value and unit of a sensor. A unit of `None` is sent as null.
fn value(v: &View<'_>, kind: SensorKind) -> (Value, Option<&'static str>) {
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
        SensorKind::VolumeDb => zone
            .volume
            .map_or_else(|| EMPTY.into(), |x| json!(round1(f64::from(x.db())))),
        SensorKind::VolumeAbsolute => zone
            .volume
            .map_or_else(|| EMPTY.into(), |x| json!(absolute_volume(x))),
        SensorKind::SoundMode => text(signal.audio_sound.as_deref().or(zone.sound_mode.as_deref())),
        SensorKind::InputSource => text(
            zone.source
                .as_ref()
                .map(|source| select::source_label(v, source)),
        ),
        SensorKind::Mute => json!(if zone.muted == Some(true) {
            "on"
        } else {
            "off"
        }),
        SensorKind::Dimmer => text(device.dimmer.map(|x| x.label())),
        SensorKind::EcoMode => text(device.eco_mode.map(|x| x.label())),
        SensorKind::SleepTimer => {
            return match zone.sleep {
                Some(Sleep::Minutes(m)) => (json!(m), Some("min")),
                // The empty unit clears the minutes.
                _ => ("Off".into(), Some("")),
            };
        }
        SensorKind::AudioDelay => sound
            .audio_delay
            .map_or_else(|| EMPTY.into(), |ms| json!(ms)),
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
        SensorKind::DiracFilter => text(select::choices(v, SelectKind::DiracFilter).current),
        SensorKind::ProLogicMode => text(sound.pro_logic_mode.map(|x| x.label())),
        SensorKind::SurroundBackMode => text(sound.surround_back_mode.map(|x| x.label())),
        SensorKind::FrontHeight => on_off(sound.front_height),
        SensorKind::DynamicCompression => text(sound.dynamic_compression.map(|x| x.label())),
        SensorKind::AutoFlagDetect => on_off(sound.auto_flag_detect),
        SensorKind::DialogLevelAdjust => on_off(sound.dialog_level_adjust),
        SensorKind::DialogLevel => decibels(sound.dialog_level),
        SensorKind::AudysseyDsx => text(sound.audyssey_dsx.map(|x| x.label())),
        SensorKind::StageWidth => decibels(sound.stage_width),
        SensorKind::StageHeight => decibels(sound.stage_height),
        SensorKind::HeightGain => text(sound.height_gain.map(|x| x.label())),
        SensorKind::InstaPrevue => on_off(device.insta_prevue),
        SensorKind::BluetoothLevel => decibels(device.bluetooth_level_db()),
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
            assert_eq!(super::khz(rate), json!(khz));
        }
        assert_eq!(khz(None), json!(EMPTY));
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
