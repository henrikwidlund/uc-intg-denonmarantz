// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Groups of changed receiver state.
//!
//! Each change marks its groups in a [`Dirty`] set. A send builds only the entities that show a
//! marked group, see `entities::change`.

use denon_marantz::{Setting, Zone};
use std::ops::{BitOr, BitOrAssign};

/// Groups of changed state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Dirty(u32);

impl Dirty {
    pub const NONE: Self = Self(0);
    /// The connection, the power of the main zone or the configuration changed: every entity
    /// shows them. Never mark it alone: only [`Self::ALL`] builds every entity.
    pub const POWER: Self = Self(1);
    pub const VOLUME: Self = Self(1 << 1);
    pub const MUTE: Self = Self(1 << 2);
    /// The selected source of the main zone.
    pub const SOURCE: Self = Self(1 << 3);
    /// The names or the use of the sources.
    pub const SOURCES: Self = Self(1 << 4);
    /// The sound mode of the main zone or its category.
    pub const SOUND_MODE: Self = Self(1 << 5);
    /// The list of sound modes.
    pub const SOUND_MODES: Self = Self(1 << 6);
    /// What plays: the text of the receiver, the HEOS player, the remembered pause.
    pub const PLAYER: Self = Self(1 << 7);
    pub const SIGNAL: Self = Self(1 << 8);
    pub const TUNER: Self = Self(1 << 9);
    pub const DIMMER: Self = Self(1 << 10);
    pub const ECO: Self = Self(1 << 11);
    pub const SLEEP: Self = Self(1 << 12);
    pub const SOUND_SETTINGS: Self = Self(1 << 13);
    pub const MULTI_EQ: Self = Self(1 << 14);
    pub const DYNAMIC_EQ: Self = Self(1 << 15);
    pub const REFERENCE_LEVEL: Self = Self(1 << 16);
    pub const DYNAMIC_VOLUME: Self = Self(1 << 17);
    /// The Dirac filter or a Dirac slot.
    pub const DIRAC: Self = Self(1 << 18);
    /// The tone control, the bass or the treble.
    pub const TONE: Self = Self(1 << 19);
    pub const TRIGGERS: Self = Self(1 << 20);
    pub const BLUETOOTH: Self = Self(1 << 21);
    pub const DIGITAL_CODEC: Self = Self(1 << 22);
    pub const PICTURE: Self = Self(1 << 23);
    pub const VIDEO: Self = Self(1 << 24);
    /// The quick select of the main zone or a quick select name.
    pub const QUICK_SELECT: Self = Self(1 << 25);
    pub const SPEAKER_PRESET: Self = Self(1 << 26);
    pub const ALL_ZONE_STEREO: Self = Self(1 << 27);
    pub const INSTA_PREVUE: Self = Self(1 << 28);
    /// Audyssey LFC.
    pub const LFC: Self = Self(1 << 29);
    pub const ALL: Self = Self(u32::MAX);

    /// Returns `true` if any group of `other` is dirty.
    pub const fn any(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// Both groups, for use in constants.
    pub const fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The groups of a change of `setting` in `zone`. `None`: a value of the whole receiver.
    ///
    /// The entities show only the main zone: a change of another zone marks nothing. While the
    /// main zone is off, most values are empty: its power marks all groups. A setting that no
    /// entity shows marks nothing. A setting that this table does not know marks all groups.
    pub const fn of(setting: Setting, zone: Option<Zone>) -> Self {
        if !matches!(zone, None | Some(Zone::Main)) {
            return Self::NONE;
        }
        match setting {
            Setting::Volume => Self::VOLUME,
            Setting::Muted => Self::MUTE,
            Setting::Source => Self::SOURCE,
            Setting::Sources => Self::SOURCES,
            Setting::SoundMode | Setting::SoundModeCategory => Self::SOUND_MODE,
            Setting::SoundModes => Self::SOUND_MODES,
            Setting::NowPlaying => Self::PLAYER,
            Setting::Signal => Self::SIGNAL,
            Setting::Tuner => Self::TUNER,
            Setting::Dimmer => Self::DIMMER,
            Setting::EcoMode => Self::ECO,
            Setting::Sleep => Self::SLEEP,
            Setting::SoundSettings => Self::SOUND_SETTINGS,
            Setting::MultiEq => Self::MULTI_EQ,
            Setting::DynamicEq => Self::DYNAMIC_EQ,
            Setting::ReferenceLevelOffset => Self::REFERENCE_LEVEL,
            Setting::DynamicVolume => Self::DYNAMIC_VOLUME,
            Setting::DiracFilter | Setting::DiracSlot(_) => Self::DIRAC,
            Setting::ToneControl | Setting::Bass | Setting::Treble => Self::TONE,
            Setting::Triggers => Self::TRIGGERS,
            Setting::Bluetooth => Self::BLUETOOTH,
            Setting::DigitalCodec => Self::DIGITAL_CODEC,
            Setting::PictureSettings => Self::PICTURE,
            Setting::VideoSettings => Self::VIDEO,
            Setting::QuickSelect | Setting::QuickSelectNames => Self::QUICK_SELECT,
            Setting::SpeakerPreset => Self::SPEAKER_PRESET,
            Setting::AllZoneStereo => Self::ALL_ZONE_STEREO,
            Setting::InstaPrevue => Self::INSTA_PREVUE,
            Setting::Lfc => Self::LFC,
            // No entity shows these.
            Setting::MaxVolume
            | Setting::HighPassFilter
            | Setting::ChannelMode
            | Setting::ZoneHdmiAudio
            | Setting::ChannelLevels
            | Setting::ChannelVolumes
            | Setting::InputMode
            | Setting::SpeakerSetup
            | Setting::SettingsAvailability
            | Setting::SystemSettings
            | Setting::VideoMenu
            | Setting::GeneralSettings
            | Setting::Playback2Ch
            | Setting::XlrAssign
            | Setting::SourceLevels
            | Setting::VolumeMode
            | Setting::PowerOnVolume
            | Setting::MuteLevel
            | Setting::VolumeDisplay
            | Setting::AutoStandby
            | Setting::SettingsMenu
            | Setting::ContainmentAmount
            | Setting::ZoneName
            | Setting::FriendlyName
            | Setting::AutoLipSync
            | Setting::RemoteLock
            | Setting::PanelLock
            | Setting::SpeakerLevels
            | Setting::Illumination
            | Setting::VideoSelect
            | Setting::RecordSource
            | Setting::NetworkPresetNames => Self::NONE,
            // The power, or a setting of a newer library.
            _ => Self::ALL,
        }
    }
}

impl BitOr for Dirty {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for Dirty {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_is_true_for_a_shared_group() {
        let dirty = Dirty::VOLUME | Dirty::MUTE;
        assert!(dirty.any(Dirty::MUTE.or(Dirty::TUNER)));
        assert!(!dirty.any(Dirty::TUNER));
        assert!(!Dirty::NONE.any(Dirty::ALL));
        assert!(Dirty::NONE.is_empty() && !dirty.is_empty());
    }

    #[test]
    fn all_has_every_group() {
        assert!(Dirty::ALL.any(Dirty::POWER) && Dirty::ALL.any(Dirty::LFC));
    }

    #[test]
    fn main_zone_power_marks_all() {
        assert_eq!(Dirty::ALL, Dirty::of(Setting::Power, Some(Zone::Main)));
    }

    #[test]
    fn a_zone_2_change_marks_nothing() {
        for setting in [Setting::Power, Setting::Volume, Setting::Source] {
            assert_eq!(Dirty::NONE, Dirty::of(setting, Some(Zone::Zone2)));
        }
    }

    #[test]
    fn a_setting_without_an_entity_marks_nothing() {
        assert_eq!(Dirty::NONE, Dirty::of(Setting::ChannelVolumes, None));
    }
}
