// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Number entities: the bass and treble levels of the main zone, and levels and times of the
//! sound settings.

use crate::config_store::{BeforeRead, DeviceConfig};
use crate::device::discovery::LATE_QUERIES;
use crate::device::state::Dirty;
use crate::entities::switch::{self, SwitchOp};
use crate::entities::{
    Attributes, EntityKind, NumberKind, SwitchKind, View, drop_same, entity_name, speakers, store,
    take_unknown,
};
use crate::errors::{BlockReason, ServiceError};
use denon_marantz::{Avr, ChannelLevel, Query, State, ToneLevel, Zone};
use ucr_integration::entity as lib;

/// Range of the main zone in dB.
const MIN: i8 = ToneLevel::MAIN_MIN.db();
const MAX: i8 = ToneLevel::MAIN_MAX.db();

/// The range and the form of a number. The driver counts a value in steps of the number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Spec {
    /// Lowest value in steps.
    min: i16,
    /// Highest value in steps.
    max: i16,
    /// The step is half a unit, else one unit.
    half: bool,
    unit: Option<&'static str>,
}

impl Spec {
    /// Steps in one unit.
    const fn per_unit(self) -> f64 {
        if self.half { 2.0 } else { 1.0 }
    }

    /// A number of steps in the unit of the number.
    fn shown(self, steps: i16) -> f64 {
        f64::from(steps) / self.per_unit()
    }
}

/// The range and the form of the number `kind`.
fn spec(kind: NumberKind) -> Spec {
    use NumberKind as N;
    let whole = |min: i16, max: i16, unit| Spec {
        min,
        max,
        half: false,
        unit,
    };
    match kind {
        N::Bass | N::Treble => whole(i16::from(MIN), i16::from(MAX), Some("dB")),
        N::Subwoofer1Level
        | N::Subwoofer2Level
        | N::Subwoofer3Level
        | N::Subwoofer4Level
        | N::CenterLevel => Spec {
            min: i16::from(ChannelLevel::MIN.half_db()),
            max: i16::from(ChannelLevel::MAX.half_db()),
            half: true,
            unit: Some("dB"),
        },
        N::DialogLevel => whole(-12, 12, Some("dB")),
        N::DialogControl => whole(0, 6, Some("dB")),
        N::LfeLevel => whole(-10, 0, Some("dB")),
        N::BassSync => whole(0, 16, None),
        N::AudioDelay => whole(0, 500, Some("ms")),
    }
}

pub const fn name(kind: NumberKind) -> &'static str {
    match kind {
        NumberKind::Bass => "Bass",
        NumberKind::Treble => "Treble",
        NumberKind::Subwoofer1Level => "Subwoofer 1 Level",
        NumberKind::Subwoofer2Level => "Subwoofer 2 Level",
        NumberKind::Subwoofer3Level => "Subwoofer 3 Level",
        NumberKind::Subwoofer4Level => "Subwoofer 4 Level",
        NumberKind::DialogLevel => "Dialog Level",
        NumberKind::CenterLevel => "Center Level",
        NumberKind::DialogControl => "Dialog Control",
        NumberKind::LfeLevel => "LFE Level",
        NumberKind::BassSync => "Bass Sync",
        NumberKind::AudioDelay => "Audio Delay",
    }
}

/// The query of the value.
pub(super) const fn query(kind: NumberKind) -> Query {
    match kind {
        NumberKind::Bass => Query::Bass,
        NumberKind::Treble => Query::Treble,
        NumberKind::Subwoofer1Level
        | NumberKind::Subwoofer2Level
        | NumberKind::Subwoofer3Level
        | NumberKind::Subwoofer4Level => Query::SubwooferLevel,
        NumberKind::DialogLevel => Query::DialogLevel,
        NumberKind::CenterLevel => Query::CenterLevel,
        NumberKind::DialogControl => Query::DialogControl,
        NumberKind::LfeLevel => Query::LfeLevel,
        NumberKind::BassSync => Query::BassSync,
        NumberKind::AudioDelay => Query::AudioDelay,
    }
}

/// The value of the number is one of [`LATE_QUERIES`]: a new connection has it only after its
/// start has ended, or never. The link keeps the known value until then, see
/// `DeviceEvent::Changes`.
pub fn late(kind: NumberKind) -> bool {
    LATE_QUERIES.contains(&query(kind))
}

/// The subwoofer of a subwoofer level number, counted from 1.
const fn subwoofer(kind: NumberKind) -> Option<u8> {
    match kind {
        NumberKind::Subwoofer1Level => Some(1),
        NumberKind::Subwoofer2Level => Some(2),
        NumberKind::Subwoofer3Level => Some(3),
        NumberKind::Subwoofer4Level => Some(4),
        _ => None,
    }
}

/// The receiver may have the value (see `DeviceConfig::offers_query`), and the driver gets it (see
/// `DeviceConfig::reads_value`). A subwoofer level also needs its subwoofer, see
/// `DeviceConfig::has_subwoofer`. A value that the receiver has not answered yet has no number,
/// see `DeviceConfig::lacks_answer`.
pub fn available(cfg: &DeviceConfig, kind: NumberKind) -> bool {
    let query = query(kind);
    cfg.offers_query(query)
        && cfg.reads_value(query, BeforeRead::Hidden)
        && !cfg.lacks_answer(query)
        && subwoofer(kind).is_none_or(|number| cfg.has_subwoofer(number))
}

/// The value in steps of the number, see [`Spec`]. `None` if the receiver did not report it.
fn value(state: &State, kind: NumberKind) -> Option<i16> {
    use NumberKind as N;
    let zone = state.zone(Zone::Main);
    let sound = &state.device().sound_settings;
    let half_db = |level: Option<ChannelLevel>| level.map(|level| i16::from(level.half_db()));
    match kind {
        N::Bass => zone.bass.map(|level| i16::from(level.db())),
        N::Treble => zone.treble.map(|level| i16::from(level.db())),
        N::Subwoofer1Level => half_db(sound.subwoofer_levels[0]),
        N::Subwoofer2Level => half_db(sound.subwoofer_levels[1]),
        N::Subwoofer3Level => half_db(sound.subwoofer_levels[2]),
        N::Subwoofer4Level => half_db(sound.subwoofer_levels[3]),
        N::DialogLevel => sound.dialog_level.map(i16::from),
        N::CenterLevel => half_db(sound.center_level),
        N::DialogControl => sound.dialog_control.map(i16::from),
        // The receiver counts the LFE level as dB below 0 dB.
        N::LfeLevel => sound.lfe_level.map(|below| -i16::from(below)),
        N::BassSync => sound.bass_sync.map(i16::from),
        N::AudioDelay => sound.audio_delay.and_then(|ms| i16::try_from(ms).ok()),
    }
}

/// The attributes of a number. `None`: not in the send.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NumberAttrs {
    pub state: Option<lib::NumberState>,
    /// `Some(None)`: the number has no value.
    #[expect(clippy::option_option, reason = "not in the send and no value differ")]
    pub value: Option<Option<f64>>,
}

impl Attributes for NumberAttrs {
    type Update = lib::NumberUpdate;

    /// A number without a value is taken out.
    fn keep_known(&mut self, known: &Self) {
        if self.state == Some(lib::NumberState::Unavailable) {
            return;
        }
        take_unknown(&mut self.value, known.value.as_ref(), Option::is_none);
    }

    fn drop_same(&mut self, known: &Self) {
        let Self { state, value } = self;
        drop_same(state, known.state.as_ref());
        drop_same(value, known.value.as_ref());
    }

    fn update(&self) -> lib::NumberUpdate {
        let Self { state, value } = *self;
        let mut update = lib::NumberUpdate::new();
        if let Some(state) = state {
            update = update.state(state);
        }
        match value {
            Some(Some(value)) => update.value(value),
            Some(None) => update.no_value(),
            None => update,
        }
    }

    fn store(self, known: &mut Self) {
        let Self { state, value } = self;
        store(state, &mut known.state);
        store(value, &mut known.value);
    }
}

/// The group that a number reads.
pub const fn groups(kind: NumberKind) -> Dirty {
    match kind {
        NumberKind::Bass | NumberKind::Treble => Dirty::TONE,
        NumberKind::Subwoofer1Level
        | NumberKind::Subwoofer2Level
        | NumberKind::Subwoofer3Level
        | NumberKind::Subwoofer4Level
        | NumberKind::DialogLevel
        | NumberKind::CenterLevel
        | NumberKind::DialogControl
        | NumberKind::LfeLevel
        | NumberKind::BassSync
        | NumberKind::AudioDelay => Dirty::SOUND_SETTINGS,
    }
}

/// The attributes of a number.
pub fn attributes(v: &View<'_>, kind: NumberKind) -> NumberAttrs {
    let state = if v.connected {
        lib::NumberState::On
    } else {
        lib::NumberState::Unavailable
    };
    let spec = spec(kind);
    NumberAttrs {
        state: Some(state),
        value: Some(value(v.state, kind).map(|steps| spec.shown(steps))),
    }
}

/// What a number command does to the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// Set the value, in steps of the number.
    Set(i16),
    /// One step up: the receiver counts from its own value.
    Up,
    /// One step down: the receiver counts from its own value.
    Down,
}

/// Why a step of more than one step of the number is not sent while the value is not known.
const STEP_NEEDS_VALUE: &str =
    "The value is not known, so a step above one step of the number is not possible";

/// The change for an operation. A value is rounded to a step of the number, and a value outside
/// the range is moved into it. One step needs no value. A larger step is counted from `current`:
/// with an unknown value it is `Blocked`, and nothing is sent.
fn change(kind: NumberKind, op: NumberOp, current: Option<i16>) -> Result<Change, ServiceError> {
    let spec = spec(kind);
    let steps = |value: f64| (value * spec.per_unit()).round();
    let (up, step) = match op {
        NumberOp::Set(value) => {
            return Ok(Change::Set(
                steps(value).clamp(f64::from(spec.min), f64::from(spec.max)) as i16,
            ));
        }
        NumberOp::Increment(step) => (true, step),
        NumberOp::Decrement(step) => (false, step),
    };
    // The cast saturates.
    let step = step.map_or(1, |s| steps(s).max(1.0) as i16);
    if step == 1 {
        return Ok(if up { Change::Up } else { Change::Down });
    }
    let current = current.ok_or(ServiceError::Blocked(BlockReason::State(STEP_NEEDS_VALUE)))?;
    Ok(Change::Set(if up {
        current.saturating_add(step).min(spec.max)
    } else {
        current.saturating_sub(step).max(spec.min)
    }))
}

/// The switch that must be on for the number to work: the receiver uses the subwoofer levels and
/// the dialog level only while their level adjust is on.
const fn adjust(kind: NumberKind) -> Option<SwitchKind> {
    match kind {
        NumberKind::Subwoofer1Level
        | NumberKind::Subwoofer2Level
        | NumberKind::Subwoofer3Level
        | NumberKind::Subwoofer4Level => Some(SwitchKind::SubwooferLevelAdjust),
        NumberKind::DialogLevel => Some(SwitchKind::DialogLevelAdjust),
        _ => None,
    }
}

/// The switch to turn on before a change of the number: the one of [`adjust`], if the receiver
/// reported it off. A receiver without the setting never reports it, so an unknown state turns
/// nothing on.
fn adjust_first(state: &State, kind: NumberKind) -> Option<SwitchKind> {
    adjust(kind).filter(|&switch| switch::value(state, switch) == Some(false))
}

/// `steps` as the number type of a setter. The range of the number keeps it inside that type.
fn fit<T: TryFrom<i16>>(steps: i16) -> Result<T, ServiceError> {
    T::try_from(steps).map_err(|_| {
        ServiceError::InternalServerError(format!("The value {steps} does not fit the setting"))
    })
}

/// `steps` of half a dB as a channel level.
fn level(steps: i16) -> Result<ChannelLevel, ServiceError> {
    fit(steps)
        .ok()
        .and_then(ChannelLevel::from_half_db)
        .ok_or_else(|| {
            ServiceError::InternalServerError(format!("The level {steps} is not a channel level"))
        })
}

/// The error of a setter. A value outside the range that the receiver lists is `Blocked`: the
/// range of the entity is the widest one, and the library sends nothing.
fn refused(e: denon_marantz::Error) -> ServiceError {
    if matches!(e, denon_marantz::Error::NumberOutOfRange { .. }) {
        ServiceError::Blocked(BlockReason::Text(e.to_string()))
    } else {
        e.into()
    }
}

/// Change the level of subwoofer `number`.
async fn subwoofer_level(avr: &Avr, number: u8, change: Change) -> Result<(), ServiceError> {
    let sound = avr.sound();
    match change {
        Change::Set(steps) => sound.set_subwoofer_level(number, level(steps)?).await,
        Change::Up => sound.subwoofer_level_up(number).await,
        Change::Down => sound.subwoofer_level_down(number).await,
    }
    .map_err(refused)
}

/// Run a number command: `set_value`, `increment` or `decrement`. A number of a speaker setting
/// must pass [`speakers::allowed`].
pub async fn command(
    avr: &Avr,
    cfg: &DeviceConfig,
    mark: &speakers::FilterMark,
    kind: NumberKind,
    op: NumberOp,
) -> Result<(), ServiceError> {
    use NumberKind as N;
    if speakers::number_changes_speakers(kind) {
        speakers::allowed(avr, cfg, mark)?;
    }
    let current = avr.with_state(|state| value(state, kind));
    let wanted = change(kind, op, current)?;
    if let Some(switch) = avr.with_state(|state| adjust_first(state, kind)) {
        switch::command(avr, cfg, mark, switch, SwitchOp::On).await?;
    }
    let tone = avr.tone();
    let sound = avr.sound();
    let sent = match (kind, wanted) {
        (N::Bass, Change::Set(db)) => tone.set_bass_db(fit(db)?).await,
        (N::Bass, Change::Up) => tone.bass_up().await,
        (N::Bass, Change::Down) => tone.bass_down().await,
        (N::Treble, Change::Set(db)) => tone.set_treble_db(fit(db)?).await,
        (N::Treble, Change::Up) => tone.treble_up().await,
        (N::Treble, Change::Down) => tone.treble_down().await,
        (N::Subwoofer1Level, change) => return subwoofer_level(avr, 1, change).await,
        (N::Subwoofer2Level, change) => return subwoofer_level(avr, 2, change).await,
        (N::Subwoofer3Level, change) => return subwoofer_level(avr, 3, change).await,
        (N::Subwoofer4Level, change) => return subwoofer_level(avr, 4, change).await,
        (N::DialogLevel, Change::Set(db)) => sound.set_dialog_level(fit(db)?).await,
        (N::DialogLevel, Change::Up) => sound.dialog_level_up().await,
        (N::DialogLevel, Change::Down) => sound.dialog_level_down().await,
        (N::CenterLevel, Change::Set(steps)) => sound.set_center_level(level(steps)?).await,
        (N::CenterLevel, Change::Up) => sound.center_level_up().await,
        (N::CenterLevel, Change::Down) => sound.center_level_down().await,
        (N::DialogControl, Change::Set(db)) => sound.set_dialog_control(fit(db)?).await,
        (N::DialogControl, Change::Up) => sound.dialog_control_up().await,
        (N::DialogControl, Change::Down) => sound.dialog_control_down().await,
        // The receiver counts the LFE level as dB below 0 dB.
        (N::LfeLevel, Change::Set(db)) => sound.set_lfe_level(fit(-db)?).await,
        (N::LfeLevel, Change::Up) => sound.lfe_level_up().await,
        (N::LfeLevel, Change::Down) => sound.lfe_level_down().await,
        (N::BassSync, Change::Set(value)) => sound.set_bass_sync(fit(value)?).await,
        (N::BassSync, Change::Up) => sound.bass_sync_up().await,
        (N::BassSync, Change::Down) => sound.bass_sync_down().await,
        (N::AudioDelay, Change::Set(ms)) => sound.set_audio_delay(fit(ms)?).await,
        (N::AudioDelay, Change::Up) => sound.audio_delay_up().await,
        (N::AudioDelay, Change::Down) => sound.audio_delay_down().await,
    };
    sent.map_err(refused)
}

/// The number entity `kind` of a receiver, with its range, step and unit.
pub fn entity(cfg: &DeviceConfig, kind: NumberKind) -> lib::Entity<lib::Number> {
    let spec = spec(kind);
    let kind = EntityKind::Number(kind);
    let entity = lib::Number::entity(kind.entity_id(cfg.key()), entity_name(&cfg.name, kind))
        .with_range(Some(spec.shown(spec.min)), Some(spec.shown(spec.max)))
        .with_step(spec.shown(1));
    let entity = if spec.half {
        entity.with_decimals(1)
    } else {
        entity.with_decimals(0)
    };
    match spec.unit {
        Some(unit) => entity.with_unit(unit),
        None => entity,
    }
}

/// What a number command does. The run rounds the value and keeps it in the range, see
/// `change`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NumberOp {
    /// Set the value, in the unit of the number.
    Set(f64),
    /// Step up, by the step if set, else by one step of the number.
    Increment(Option<f64>),
    /// Step down, by the step if set, else by one step of the number.
    Decrement(Option<f64>),
}

/// Map a number command of the library to its name for the log and its operation. The library
/// has checked the parameters. The name is the command id of the library, see
/// [`lib::NumberCommand::name`], also for a command that this driver does not know: that command
/// sends nothing and is answered OK, see [`unknown`].
pub fn parse(cmd: lib::NumberCommand) -> (&'static str, Result<NumberOp, ServiceError>) {
    use lib::NumberCommand as C;
    let name = cmd.name();
    let op = match cmd {
        C::SetValue { value, .. } => NumberOp::Set(value),
        C::Increment { step, .. } => NumberOp::Increment(step),
        C::Decrement { step, .. } => NumberOp::Decrement(step),
        _ => return unknown(name),
    };
    (name, Ok(op))
}

/// The parse of a command of the library that this driver does not know.
fn unknown(name: &'static str) -> (&'static str, Result<NumberOp, ServiceError>) {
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
    fn definition_has_the_range_of_the_main_zone() {
        let cfg = crate::entities::tests::cfg(true, true);
        let options = entity(&cfg, NumberKind::Bass).definition()["options"].take();
        assert_eq!(
            serde_json::json!({ "min": -6.0, "max": 6.0, "step": 1.0, "decimals": 0, "unit": "dB" }),
            options
        );
    }

    #[test]
    fn set_value_rounds_and_stays_in_the_range() {
        let set = |v: f64| change(NumberKind::Bass, NumberOp::Set(v), Some(0));
        assert_eq!(Change::Set(3), set(3.0).expect("3"));
        assert_eq!(Change::Set(2), set(2.4).expect("2.4"));
        assert_eq!(Change::Set(6), set(10.0).expect("10"));
        assert_eq!(Change::Set(-6), set(-9.0).expect("-9"));
    }

    #[test]
    fn a_step_of_1_does_not_use_the_level() {
        for current in [None, Some(0), Some(6), Some(-6)] {
            let change = |op| change(NumberKind::Bass, op, current);
            assert_eq!(Ok(Change::Up), change(NumberOp::Increment(None)));
            assert_eq!(Ok(Change::Down), change(NumberOp::Decrement(None)));
            assert_eq!(Ok(Change::Up), change(NumberOp::Increment(Some(1.0))));
            assert_eq!(Ok(Change::Up), change(NumberOp::Increment(Some(0.2))));
        }
    }

    #[test]
    fn a_larger_step_is_counted_from_the_level() {
        let bass = NumberKind::Bass;
        let up = |current| change(bass, NumberOp::Increment(Some(2.0)), current);
        let down = |current| change(bass, NumberOp::Decrement(Some(2.0)), current);
        assert_eq!(Ok(Change::Set(5)), up(Some(3)));
        assert_eq!(Ok(Change::Set(6)), up(Some(5)));
        assert_eq!(Ok(Change::Set(1)), down(Some(3)));
        assert_eq!(Ok(Change::Set(-6)), down(Some(-5)));
        let far = change(bass, NumberOp::Increment(Some(1e9)), Some(-6));
        assert_eq!(Ok(Change::Set(6)), far);
    }

    #[test]
    fn a_larger_step_with_an_unknown_level_is_blocked() {
        for op in [
            NumberOp::Increment(Some(2.0)),
            NumberOp::Decrement(Some(2.0)),
        ] {
            assert_eq!(
                Some(ServiceError::Blocked(BlockReason::State(STEP_NEEDS_VALUE))),
                change(NumberKind::Bass, op, None).err(),
                "{op:?}"
            );
        }
    }

    /// A state from telnet lines.
    fn state(lines: &[&str]) -> State {
        use denon_marantz::proto::telnet::Message;
        let mut state = State::new(true);
        for line in lines {
            let message = Message::parse(line).unwrap_or_else(|| panic!("not a message: {line}"));
            state.apply_message(&message);
        }
        state
    }

    const SUBWOOFERS: [NumberKind; 4] = [
        NumberKind::Subwoofer1Level,
        NumberKind::Subwoofer2Level,
        NumberKind::Subwoofer3Level,
        NumberKind::Subwoofer4Level,
    ];

    #[test]
    fn each_definition_has_its_range_step_and_unit() {
        use NumberKind as N;
        use serde_json::json;
        let cfg = crate::entities::tests::cfg(true, true);
        let options = |kind| entity(&cfg, kind).definition()["options"].take();
        let half_db =
            json!({ "min": -12.0, "max": 12.0, "step": 0.5, "decimals": 1, "unit": "dB" });
        for kind in SUBWOOFERS.into_iter().chain([N::CenterLevel]) {
            assert_eq!(half_db, options(kind), "{kind:?}");
        }
        let whole = |min: f64, max: f64, unit: &str| {
            let (step, decimals) = (1.0, 0);
            json!({ "min": min, "max": max, "step": step, "decimals": decimals, "unit": unit })
        };
        assert_eq!(whole(-12.0, 12.0, "dB"), options(N::DialogLevel));
        assert_eq!(whole(0.0, 6.0, "dB"), options(N::DialogControl));
        assert_eq!(whole(-10.0, 0.0, "dB"), options(N::LfeLevel));
        assert_eq!(whole(0.0, 500.0, "ms"), options(N::AudioDelay));
        assert_eq!(
            json!({ "min": 0.0, "max": 16.0, "step": 1.0, "decimals": 0 }),
            options(N::BassSync)
        );
    }

    #[test]
    fn each_number_reads_its_value_of_the_receiver() {
        use NumberKind as N;
        let state = state(&[
            "PSSWL 495",
            "PSSWL2 51",
            "PSSWL4 62",
            "PSDIL 53",
            "PSCLV 505",
            "PSDIC 04",
            "PSLFE 03",
            "PSBSC 10",
            "PSDELAY 120",
        ]);
        let shown = |kind| value(&state, kind).map(|steps| spec(kind).shown(steps));
        assert_eq!(Some(-0.5), shown(N::Subwoofer1Level));
        assert_eq!(Some(1.0), shown(N::Subwoofer2Level));
        assert_eq!(None, shown(N::Subwoofer3Level));
        assert_eq!(Some(12.0), shown(N::Subwoofer4Level));
        assert_eq!(Some(3.0), shown(N::DialogLevel));
        assert_eq!(Some(0.5), shown(N::CenterLevel));
        assert_eq!(Some(4.0), shown(N::DialogControl));
        // 3 dB below 0 dB.
        assert_eq!(Some(-3.0), shown(N::LfeLevel));
        assert_eq!(Some(10.0), shown(N::BassSync));
        assert_eq!(Some(120.0), shown(N::AudioDelay));
    }

    #[test]
    fn a_half_db_number_rounds_to_half_a_db_and_stays_in_the_range() {
        let set = |v: f64| change(NumberKind::Subwoofer1Level, NumberOp::Set(v), None);
        // The change counts in steps of 0.5 dB.
        assert_eq!(Ok(Change::Set(3)), set(1.5));
        assert_eq!(Ok(Change::Set(3)), set(1.4));
        assert_eq!(Ok(Change::Set(-1)), set(-0.3));
        assert_eq!(Ok(Change::Set(24)), set(30.0));
        assert_eq!(Ok(Change::Set(-24)), set(-12.5));
        assert_eq!(Some(ChannelLevel::MAX), level(24).ok());
        assert!(level(25).is_err());
    }

    #[test]
    fn a_whole_number_rounds_and_stays_in_its_own_range() {
        use NumberKind as N;
        let set = |kind, v: f64| change(kind, NumberOp::Set(v), None);
        assert_eq!(Ok(Change::Set(12)), set(N::DialogLevel, 20.0));
        assert_eq!(Ok(Change::Set(-12)), set(N::DialogLevel, -20.0));
        assert_eq!(Ok(Change::Set(6)), set(N::DialogControl, 7.0));
        assert_eq!(Ok(Change::Set(0)), set(N::DialogControl, -1.0));
        assert_eq!(Ok(Change::Set(-3)), set(N::LfeLevel, -3.2));
        assert_eq!(Ok(Change::Set(0)), set(N::LfeLevel, 4.0));
        assert_eq!(Ok(Change::Set(-10)), set(N::LfeLevel, -11.0));
        assert_eq!(Ok(Change::Set(16)), set(N::BassSync, 17.0));
        assert_eq!(Ok(Change::Set(500)), set(N::AudioDelay, 900.0));
        assert_eq!(Ok(Change::Set(120)), set(N::AudioDelay, 120.4));
    }

    #[test]
    fn one_step_of_a_half_db_number_does_not_use_the_level() {
        let kind = NumberKind::CenterLevel;
        for current in [None, Some(0), Some(24)] {
            let change = |op| change(kind, op, current);
            assert_eq!(Ok(Change::Up), change(NumberOp::Increment(None)));
            assert_eq!(Ok(Change::Up), change(NumberOp::Increment(Some(0.5))));
            assert_eq!(Ok(Change::Down), change(NumberOp::Decrement(Some(0.1))));
        }
        // A step of 1 dB is two steps of the number.
        let one_db = NumberOp::Increment(Some(1.0));
        assert_eq!(Ok(Change::Set(3)), change(kind, one_db, Some(1)));
        assert_eq!(Ok(Change::Set(24)), change(kind, one_db, Some(23)));
        assert_eq!(
            Ok(Change::Set(-24)),
            change(kind, NumberOp::Decrement(Some(3.0)), Some(-20))
        );
        assert!(matches!(
            change(kind, one_db, None),
            Err(ServiceError::Blocked(_))
        ));
    }

    #[test]
    fn a_level_turns_its_level_adjust_on_only_when_it_is_reported_off() {
        use NumberKind as N;
        let unknown = state(&["PWON"]);
        let off = state(&["PSSWL OFF", "PSDIL OFF"]);
        let on = state(&["PSSWL ON", "PSDIL ON"]);
        for kind in SUBWOOFERS {
            let adjust = Some(SwitchKind::SubwooferLevelAdjust);
            assert_eq!(None, adjust_first(&unknown, kind), "{kind:?}");
            assert_eq!(adjust, adjust_first(&off, kind), "{kind:?}");
            assert_eq!(None, adjust_first(&on, kind), "{kind:?}");
        }
        let adjust = Some(SwitchKind::DialogLevelAdjust);
        assert_eq!(None, adjust_first(&unknown, N::DialogLevel));
        assert_eq!(adjust, adjust_first(&off, N::DialogLevel));
        assert_eq!(None, adjust_first(&on, N::DialogLevel));
        // The other numbers need no switch.
        for kind in [
            N::Bass,
            N::Treble,
            N::CenterLevel,
            N::DialogControl,
            N::LfeLevel,
            N::BassSync,
            N::AudioDelay,
        ] {
            assert_eq!(None, adjust_first(&off, kind), "{kind:?}");
        }
    }

    #[test]
    fn a_value_outside_the_range_of_the_receiver_is_blocked() {
        use denon_marantz::{Argument, Error};
        let range = refused(Error::NumberOutOfRange {
            what: Argument::AudioDelay,
        });
        assert!(matches!(range, ServiceError::Blocked(_)), "{range:?}");
        assert!(range.answers_ok());
        assert_eq!(ServiceError::NotConnected, refused(Error::NotConnected));
    }
}
