// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Number entities: the bass and treble levels of the main zone.

use crate::config_store::{BeforeRead, DeviceConfig};
use crate::entities::{EntityKind, NumberKind, View, availability, entity_name};
use crate::errors::ServiceError;
use denon_marantz::{Avr, Query, State, ToneLevel, Zone};
use serde_json::{Map, Value};
use uc_api::NumberCommand;
use uc_api::intg::AvailableIntgEntity;
use ucr_integration::entity as lib;

/// Range of the main zone in dB.
const MIN: i8 = ToneLevel::MAIN_MIN.db();
const MAX: i8 = ToneLevel::MAIN_MAX.db();

pub fn definition(mut entity: AvailableIntgEntity, _kind: NumberKind) -> AvailableIntgEntity {
    let mut options = Map::new();
    options.insert("min".into(), MIN.into());
    options.insert("max".into(), MAX.into());
    options.insert("step".into(), 1.into());
    options.insert("decimals".into(), 0.into());
    options.insert("unit".into(), "dB".into());
    entity.options = Some(options);
    entity
}

pub const fn name(kind: NumberKind) -> &'static str {
    match kind {
        NumberKind::Bass => "Bass",
        NumberKind::Treble => "Treble",
    }
}

/// The query of the value.
pub(super) const fn query(kind: NumberKind) -> Query {
    match kind {
        NumberKind::Bass => Query::Bass,
        NumberKind::Treble => Query::Treble,
    }
}

/// The receiver may have the value (see `DeviceConfig::offers_query`), and the driver gets it (see
/// `DeviceConfig::reads_value`).
pub fn available(cfg: &DeviceConfig, kind: NumberKind) -> bool {
    let query = query(kind);
    cfg.offers_query(query) && cfg.reads_value(query, BeforeRead::Hidden)
}

/// The level in dB. `None` if the receiver did not report it.
pub fn value(state: &State, kind: NumberKind) -> Option<i8> {
    let zone = state.zone(Zone::Main);
    match kind {
        NumberKind::Bass => zone.bass,
        NumberKind::Treble => zone.treble,
    }
    .map(|level| level.db())
}

pub fn attributes(v: &View<'_>, kind: NumberKind, out: &mut Map<String, Value>) {
    out.insert("state".into(), availability(v).into());
    let value = value(v.state, kind).map_or(Value::Null, Value::from);
    out.insert("value".into(), value);
}

/// What a number command does to the level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// Set the level in dB.
    Set(i8),
    /// One step up: the receiver counts from its own level.
    Up,
    /// One step down: the receiver counts from its own level.
    Down,
}

/// The change for an operation. A level outside the range is moved into it. A step of 1 needs no
/// level. A larger step is counted from `current`: with an unknown level it is `Blocked`, and
/// nothing is sent.
fn change(op: NumberOp, current: Option<i8>) -> Result<Change, ServiceError> {
    let (up, step) = match op {
        NumberOp::Set(value) => {
            return Ok(Change::Set(
                value.round().clamp(f64::from(MIN), f64::from(MAX)) as i8,
            ));
        }
        NumberOp::Increment(step) => (true, step),
        NumberOp::Decrement(step) => (false, step),
    };
    // The cast saturates.
    let step = step.map_or(1, |s| s.round().max(1.0) as i8);
    if step == 1 {
        return Ok(if up { Change::Up } else { Change::Down });
    }
    let current = current.ok_or_else(|| {
        ServiceError::Blocked("the level is not known, so a step above 1 is not possible".into())
    })?;
    Ok(Change::Set(if up {
        current.saturating_add(step).min(MAX)
    } else {
        current.saturating_sub(step).max(MIN)
    }))
}

/// Run a number command: `set_value`, `increment` or `decrement`.
pub async fn command(avr: &Avr, kind: NumberKind, op: NumberOp) -> Result<(), ServiceError> {
    let current = avr.with_state(|state| value(state, kind));
    let tone = avr.tone();
    match (kind, change(op, current)?) {
        (NumberKind::Bass, Change::Set(db)) => tone.set_bass_db(db).await?,
        (NumberKind::Bass, Change::Up) => tone.bass_up().await?,
        (NumberKind::Bass, Change::Down) => tone.bass_down().await?,
        (NumberKind::Treble, Change::Set(db)) => tone.set_treble_db(db).await?,
        (NumberKind::Treble, Change::Up) => tone.treble_up().await?,
        (NumberKind::Treble, Change::Down) => tone.treble_down().await?,
    }
    Ok(())
}

/// The number entity `kind` of a receiver: a level in dB in the range of the main zone.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the typed entities are used once main.rs runs on ucr-integration"
    )
)]
pub fn entity(cfg: &DeviceConfig, kind: NumberKind) -> lib::Entity<lib::Number> {
    let kind = EntityKind::Number(kind);
    lib::Number::entity(kind.entity_id(cfg.key()), entity_name(&cfg.name, kind))
        .with_range(Some(f64::from(MIN)), Some(f64::from(MAX)))
        .with_step(1.0)
        .with_decimals(0)
        .with_unit("dB")
}

/// What a number command does. The run rounds the value and keeps it in the range, see
/// `change`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NumberOp {
    /// Set the level in dB.
    Set(f64),
    /// Step up, by the step if set, else by 1.
    Increment(Option<f64>),
    /// Step down, by the step if set, else by 1.
    Decrement(Option<f64>),
}

/// Map a number command of the library to its name for the log and its operation. The library
/// has checked the parameters. The name is the command id, or `"unknown"` for a command that this
/// driver does not know.
pub fn parse(cmd: lib::NumberCommand) -> (&'static str, Result<NumberOp, ServiceError>) {
    use lib::NumberCommand as C;
    let (wire, op): (&'static NumberCommand, _) = match cmd {
        C::SetValue { value, .. } => (&NumberCommand::SetValue, NumberOp::Set(value)),
        C::Increment { step, .. } => (&NumberCommand::Increment, NumberOp::Increment(step)),
        C::Decrement { step, .. } => (&NumberCommand::Decrement, NumberOp::Decrement(step)),
        _ => return crate::entities::not_supported("unknown"),
    };
    (wire.as_ref(), Ok(op))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definition_has_the_range_of_the_main_zone() {
        let entity = AvailableIntgEntity {
            entity_id: String::new(),
            device_id: None,
            entity_type: uc_api::EntityType::Number,
            device_class: None,
            name: std::collections::HashMap::default(),
            icon: None,
            description: None,
            features: None,
            area: None,
            options: None,
            attributes: None,
        };
        let options = definition(entity, NumberKind::Bass)
            .options
            .expect("options");
        assert_eq!(serde_json::json!(-6), options["min"]);
        assert_eq!(serde_json::json!(6), options["max"]);
    }

    #[test]
    fn set_value_rounds_and_stays_in_the_range() {
        let set = |v: f64| change(NumberOp::Set(v), Some(0));
        assert_eq!(Change::Set(3), set(3.0).expect("3"));
        assert_eq!(Change::Set(2), set(2.4).expect("2.4"));
        assert_eq!(Change::Set(6), set(10.0).expect("10"));
        assert_eq!(Change::Set(-6), set(-9.0).expect("-9"));
    }

    #[test]
    fn a_step_of_1_does_not_use_the_level() {
        for current in [None, Some(0), Some(6), Some(-6)] {
            assert_eq!(Ok(Change::Up), change(NumberOp::Increment(None), current));
            assert_eq!(Ok(Change::Down), change(NumberOp::Decrement(None), current));
            assert_eq!(
                Ok(Change::Up),
                change(NumberOp::Increment(Some(1.0)), current)
            );
            assert_eq!(
                Ok(Change::Up),
                change(NumberOp::Increment(Some(0.2)), current)
            );
        }
    }

    #[test]
    fn a_larger_step_is_counted_from_the_level() {
        let up = |current| change(NumberOp::Increment(Some(2.0)), current);
        let down = |current| change(NumberOp::Decrement(Some(2.0)), current);
        assert_eq!(Ok(Change::Set(5)), up(Some(3)));
        assert_eq!(Ok(Change::Set(6)), up(Some(5)));
        assert_eq!(Ok(Change::Set(1)), down(Some(3)));
        assert_eq!(Ok(Change::Set(-6)), down(Some(-5)));
        let far = change(NumberOp::Increment(Some(1e9)), Some(-6));
        assert_eq!(Ok(Change::Set(6)), far);
    }

    #[test]
    fn a_larger_step_with_an_unknown_level_is_blocked() {
        for op in [
            NumberOp::Increment(Some(2.0)),
            NumberOp::Decrement(Some(2.0)),
        ] {
            assert!(
                matches!(change(op, None), Err(ServiceError::Blocked(_))),
                "{op:?}"
            );
        }
    }
}
