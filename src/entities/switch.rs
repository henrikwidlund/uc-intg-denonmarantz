// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Switch entities: settings that are on or off.

use crate::config_store::{BeforeRead, DeviceConfig};
use crate::device::state::Dirty;
use crate::entities::{
    Attributes, EntityKind, SwitchKind, View, drop_same, entity_name, speakers, store,
};
use crate::errors::ServiceError;
use denon_marantz::proto::Trigger;
use denon_marantz::{Avr, Query, State, Toggle};
use ucr_integration::entity as lib;

pub const fn name(kind: SwitchKind) -> &'static str {
    match kind {
        SwitchKind::ToneControl => "Tone Control",
        SwitchKind::DynamicEq => "Dynamic EQ",
        SwitchKind::Trigger1 => "Trigger 1",
        SwitchKind::Trigger2 => "Trigger 2",
        SwitchKind::Trigger3 => "Trigger 3",
        SwitchKind::BluetoothTransmitter => "Bluetooth Transmitter",
        SwitchKind::Subwoofer => "Subwoofer",
        SwitchKind::SubwooferLevelAdjust => "Subwoofer Level Adjust",
        SwitchKind::CinemaEq => "Cinema EQ",
        SwitchKind::LoudnessManagement => "Loudness Management",
        SwitchKind::SpeakerVirtualizer => "Speaker Virtualizer",
        SwitchKind::NeuralX => "Neural:X",
        SwitchKind::CenterSpread => "Center Spread",
        SwitchKind::AudysseyLfc => "Audyssey LFC",
        SwitchKind::GraphicEq => "Graphic EQ",
        SwitchKind::HeadphoneEq => "Headphone EQ",
        SwitchKind::DialogLevelAdjust => "Dialog Level Adjust",
        SwitchKind::FrontHeight => "Front Height",
        SwitchKind::AutoFlagDetect => "Auto Flag Detect",
        SwitchKind::TactileTransducer => "Tactile Transducer",
        SwitchKind::ImaxSubwooferMode => "IMAX Subwoofer Mode",
    }
}

/// The query of the value.
pub(super) const fn query(kind: SwitchKind) -> Query {
    match kind {
        SwitchKind::ToneControl => Query::ToneControl,
        SwitchKind::DynamicEq => Query::DynamicEq,
        SwitchKind::Trigger1 | SwitchKind::Trigger2 | SwitchKind::Trigger3 => Query::Trigger,
        SwitchKind::BluetoothTransmitter => Query::BluetoothTransmitter,
        SwitchKind::Subwoofer => Query::Subwoofer,
        SwitchKind::SubwooferLevelAdjust => Query::SubwooferLevel,
        SwitchKind::CinemaEq => Query::CinemaEq,
        SwitchKind::LoudnessManagement => Query::LoudnessManagement,
        SwitchKind::SpeakerVirtualizer => Query::SpeakerVirtualizer,
        SwitchKind::NeuralX => Query::NeuralX,
        SwitchKind::CenterSpread => Query::CenterSpread,
        SwitchKind::AudysseyLfc => Query::Lfc,
        SwitchKind::GraphicEq => Query::GraphicEq,
        SwitchKind::HeadphoneEq => Query::HeadphoneEq,
        SwitchKind::DialogLevelAdjust => Query::DialogLevel,
        SwitchKind::FrontHeight => Query::FrontHeight,
        SwitchKind::AutoFlagDetect => Query::AutoFlagDetect,
        SwitchKind::TactileTransducer => Query::TactileTransducer,
        SwitchKind::ImaxSubwooferMode => Query::ImaxSubwooferMode,
    }
}

/// The receiver may have the value (see `DeviceConfig::offers_query`), and the driver gets it (see
/// `DeviceConfig::reads_value`). The subwoofer has two forms, see [`subwoofer_available`].
pub fn available(cfg: &DeviceConfig, kind: SwitchKind) -> bool {
    if kind == SwitchKind::Subwoofer {
        return subwoofer_available(cfg);
    }
    let query = query(kind);
    cfg.offers_query(query) && cfg.reads_value(query, BeforeRead::Hidden)
}

/// The receiver may have the subwoofer setting in one of its two forms (see
/// `DeviceConfig::offers_toggle`), and the driver gets the value of one form: some stereo
/// receivers report it with `CVSW` in the `CV?` answer, not with `PSSWR`.
fn subwoofer_available(cfg: &DeviceConfig) -> bool {
    cfg.offers_toggle(Toggle::Subwoofer)
        && [Query::Subwoofer, Query::ChannelVolume]
            .into_iter()
            .any(|query| cfg.reads_value(query, BeforeRead::Hidden))
}

/// The setting is on or off. `None` if the receiver did not report it.
pub const fn value(state: &State, kind: SwitchKind) -> Option<bool> {
    let device = state.device();
    let sound = &device.sound_settings;
    match kind {
        SwitchKind::ToneControl => device.tone_control,
        SwitchKind::DynamicEq => device.dynamic_eq,
        SwitchKind::Trigger1 => device.trigger(Trigger::One),
        SwitchKind::Trigger2 => device.trigger(Trigger::Two),
        SwitchKind::Trigger3 => device.trigger(Trigger::Three),
        SwitchKind::BluetoothTransmitter => device.bluetooth_transmitter,
        SwitchKind::Subwoofer => sound.subwoofer,
        SwitchKind::SubwooferLevelAdjust => sound.subwoofer_level_adjust,
        SwitchKind::CinemaEq => sound.cinema_eq,
        SwitchKind::LoudnessManagement => sound.loudness_management,
        SwitchKind::SpeakerVirtualizer => sound.speaker_virtualizer,
        SwitchKind::NeuralX => sound.neural_x,
        SwitchKind::CenterSpread => sound.center_spread,
        SwitchKind::AudysseyLfc => device.lfc,
        SwitchKind::GraphicEq => sound.graphic_eq,
        SwitchKind::HeadphoneEq => sound.headphone_eq,
        SwitchKind::DialogLevelAdjust => sound.dialog_level_adjust,
        SwitchKind::FrontHeight => sound.front_height,
        SwitchKind::AutoFlagDetect => sound.auto_flag_detect,
        SwitchKind::TactileTransducer => sound.tactile_transducer,
        SwitchKind::ImaxSubwooferMode => sound.imax_subwoofer_mode,
    }
}

/// The attributes of a switch. `None`: not in the send.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SwitchAttrs {
    pub state: Option<lib::SwitchState>,
}

impl Attributes for SwitchAttrs {
    type Update = lib::SwitchUpdate;

    /// The state `UNKNOWN` is taken out when the known state is `ON` or `OFF`.
    fn keep_known(&mut self, known: &Self) {
        use lib::SwitchState as S;
        if self.state == Some(S::Unknown) && matches!(known.state, Some(S::On | S::Off)) {
            self.state = None;
        }
    }

    fn drop_same(&mut self, known: &Self) {
        let Self { state } = self;
        drop_same(state, known.state.as_ref());
    }

    fn update(&self) -> lib::SwitchUpdate {
        let Self { state } = *self;
        state.map_or_else(lib::SwitchUpdate::new, lib::SwitchUpdate::from)
    }

    fn store(self, known: &mut Self) {
        let Self { state } = self;
        store(state, &mut known.state);
    }
}

/// The group that a switch reads.
pub const fn groups(kind: SwitchKind) -> Dirty {
    match kind {
        SwitchKind::ToneControl => Dirty::TONE,
        SwitchKind::DynamicEq => Dirty::DYNAMIC_EQ,
        SwitchKind::Trigger1 | SwitchKind::Trigger2 | SwitchKind::Trigger3 => Dirty::TRIGGERS,
        SwitchKind::BluetoothTransmitter => Dirty::BLUETOOTH,
        SwitchKind::AudysseyLfc => Dirty::LFC,
        // `CVSW` also changes the sound settings, see `subwoofer_available`.
        SwitchKind::Subwoofer
        | SwitchKind::SubwooferLevelAdjust
        | SwitchKind::CinemaEq
        | SwitchKind::LoudnessManagement
        | SwitchKind::SpeakerVirtualizer
        | SwitchKind::NeuralX
        | SwitchKind::CenterSpread
        | SwitchKind::GraphicEq
        | SwitchKind::HeadphoneEq
        | SwitchKind::DialogLevelAdjust
        | SwitchKind::FrontHeight
        | SwitchKind::AutoFlagDetect
        | SwitchKind::TactileTransducer
        | SwitchKind::ImaxSubwooferMode => Dirty::SOUND_SETTINGS,
    }
}

/// The attributes of a switch.
pub const fn attributes(v: &View<'_>, kind: SwitchKind) -> SwitchAttrs {
    use lib::SwitchState as S;
    let state = match value(v.state, kind) {
        _ if !v.connected => S::Unavailable,
        Some(true) => S::On,
        Some(false) => S::Off,
        None => S::Unknown,
    };
    SwitchAttrs { state: Some(state) }
}

/// The new state for an operation. A toggle of an unknown state is `Blocked`: nothing is sent.
fn target(op: SwitchOp, current: Option<bool>) -> Result<bool, ServiceError> {
    match op {
        SwitchOp::On => Ok(true),
        SwitchOp::Off => Ok(false),
        SwitchOp::Toggle => current
            .map(|on| !on)
            .ok_or_else(|| ServiceError::Blocked("The state of the switch is not known".into())),
    }
}

/// Run a switch command: `on`, `off` or `toggle`. A command that changes a speaker setting must
/// pass [`speakers::check`]. The new state and the check read the state once: a value that changes
/// between them cannot get past the check.
pub async fn command(
    avr: &Avr,
    cfg: &DeviceConfig,
    mark: &speakers::FilterMark,
    kind: SwitchKind,
    op: SwitchOp,
) -> Result<(), ServiceError> {
    // Only a switch of a speaker setting needs the rule.
    let rule = speakers::switch_of_speakers(kind).then(|| speakers::rule(cfg, avr, mark));
    let on = avr.with_state(|state| {
        let on = target(op, value(state, kind))?;
        if let Some(rule) = rule
            && speakers::switch_changes_speakers(kind, on)
        {
            speakers::check(rule, state)?;
        }
        Ok::<_, ServiceError>(on)
    })?;
    set(avr, kind, on).await
}

/// Turn a switch on or off, without the check of [`command`].
async fn set(avr: &Avr, kind: SwitchKind, on: bool) -> Result<(), ServiceError> {
    let sound = avr.sound();
    match kind {
        SwitchKind::ToneControl => avr.tone().set_enabled(on).await?,
        SwitchKind::DynamicEq => avr.audyssey().set_dynamic_eq(on).await?,
        SwitchKind::Trigger1 => avr.device().set_trigger(Trigger::One, on).await?,
        SwitchKind::Trigger2 => avr.device().set_trigger(Trigger::Two, on).await?,
        SwitchKind::Trigger3 => avr.device().set_trigger(Trigger::Three, on).await?,
        SwitchKind::BluetoothTransmitter => avr.device().set_bluetooth_transmitter(on).await?,
        SwitchKind::Subwoofer => sound.set_subwoofer(on).await?,
        SwitchKind::SubwooferLevelAdjust => sound.set_subwoofer_level_adjust(on).await?,
        SwitchKind::CinemaEq => sound.set_cinema_eq(on).await?,
        SwitchKind::LoudnessManagement => sound.set_loudness_management(on).await?,
        SwitchKind::SpeakerVirtualizer => sound.set_speaker_virtualizer(on).await?,
        SwitchKind::NeuralX => sound.set_neural_x(on).await?,
        SwitchKind::CenterSpread => sound.set_center_spread(on).await?,
        SwitchKind::AudysseyLfc => avr.audyssey().set_lfc(on).await?,
        SwitchKind::GraphicEq => sound.set_graphic_eq(on).await?,
        SwitchKind::HeadphoneEq => sound.set_headphone_eq(on).await?,
        SwitchKind::DialogLevelAdjust => sound.set_dialog_level_adjust(on).await?,
        SwitchKind::FrontHeight => sound.set_front_height(on).await?,
        SwitchKind::AutoFlagDetect => sound.set_auto_flag_detect(on).await?,
        SwitchKind::TactileTransducer => sound.set_tactile_transducer(on).await?,
        SwitchKind::ImaxSubwooferMode => sound.set_imax_subwoofer_mode(on).await?,
    }
    Ok(())
}

/// The switch entity `kind` of a receiver.
pub fn entity(cfg: &DeviceConfig, kind: SwitchKind) -> lib::Entity<lib::Switch> {
    let kind = EntityKind::Switch(kind);
    lib::Switch::entity(kind.entity_id(cfg.key()), entity_name(&cfg.name, kind))
        .with_device_class(lib::SwitchDeviceClass::Switch)
        .with_features([lib::SwitchFeature::OnOff, lib::SwitchFeature::Toggle])
}

/// What a switch command does. A toggle reads the state when it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchOp {
    /// Turn the switch on.
    On,
    /// Turn the switch off.
    Off,
    /// Turn the switch on when it is off, else off.
    Toggle,
}

/// Map a switch command of the library to its name for the log and its operation. The name is the
/// command id of the library, see [`lib::SwitchCommand::name`], also for a command that this
/// driver does not know: that command sends nothing and is answered OK, see [`unknown`].
pub fn parse(cmd: lib::SwitchCommand) -> (&'static str, Result<SwitchOp, ServiceError>) {
    use lib::SwitchCommand as C;
    let name = cmd.name();
    let op = match cmd {
        C::On => SwitchOp::On,
        C::Off => SwitchOp::Off,
        C::Toggle => SwitchOp::Toggle,
        _ => return unknown(name),
    };
    (name, Ok(op))
}

/// The parse of a command of the library that this driver does not know.
fn unknown(name: &'static str) -> (&'static str, Result<SwitchOp, ServiceError>) {
    crate::entities::no_command(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command of the library that this driver does not know is `Blocked`: the answer is OK.
    #[test]
    fn an_unknown_command_answers_ok() {
        let (name, op) = unknown("new_command");
        assert_eq!("new_command", name);
        let e = op.expect_err("no operation");
        assert_eq!(crate::entities::media_player::no_command("new_command"), e);
        assert!(e.answers_ok());
    }

    #[test]
    fn on_and_off_ignore_the_current_state() {
        for current in [None, Some(true), Some(false)] {
            assert!(target(SwitchOp::On, current).expect("on"));
            assert!(!target(SwitchOp::Off, current).expect("off"));
        }
    }

    #[test]
    fn toggle_turns_the_state_around() {
        assert!(!target(SwitchOp::Toggle, Some(true)).expect("toggle"));
        assert!(target(SwitchOp::Toggle, Some(false)).expect("toggle"));
    }

    #[test]
    fn toggle_of_an_unknown_state_is_blocked() {
        assert_eq!(
            Err(ServiceError::Blocked(
                "The state of the switch is not known".into()
            )),
            target(SwitchOp::Toggle, None)
        );
    }
}
