// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Number entities: the bass and treble levels of the main zone.

use crate::config_store::{BeforeRead, DeviceConfig};
use crate::entities::{NumberKind, View, availability, media_player};
use crate::errors::ServiceError;
use crate::logging::RemoteText;
use denon_marantz::{Avr, Query, State, ToneLevel, Zone};
#[cfg(test)]
use serde_json::json;
use serde_json::{Map, Value};
use std::str::FromStr;
use uc_api::NumberCommand;
use uc_api::intg::AvailableIntgEntity;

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

/// The change for a command: `set_value`, `increment` or `decrement`. A level outside the range
/// is moved into it. A step of 1 needs no level. A larger step is counted from `current`: with
/// an unknown level it is `Blocked`, and nothing is sent.
fn change(
    cmd_id: &str,
    params: Option<&Map<String, Value>>,
    current: Option<i8>,
) -> Result<Change, ServiceError> {
    let cmd = NumberCommand::from_str(cmd_id)
        .map_err(|_| ServiceError::NotSupported(RemoteText(cmd_id).to_string()))?;
    let up = match cmd {
        NumberCommand::SetValue => {
            let value = media_player::param_f64(params, "value")?;
            return Ok(Change::Set(
                value.round().clamp(f64::from(MIN), f64::from(MAX)) as i8,
            ));
        }
        NumberCommand::Increment => true,
        NumberCommand::Decrement => false,
    };
    let step = params
        .and_then(|p| p.get("step"))
        .and_then(Value::as_f64)
        .map_or(1, |s| s.round().max(1.0) as i8);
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
pub async fn command(
    avr: &Avr,
    kind: NumberKind,
    cmd_id: &str,
    params: Option<&Map<String, Value>>,
) -> Result<(), ServiceError> {
    let current = avr.with_state(|state| value(state, kind));
    let tone = avr.tone();
    match (kind, change(cmd_id, params, current)?) {
        (NumberKind::Bass, Change::Set(db)) => tone.set_bass_db(db).await?,
        (NumberKind::Bass, Change::Up) => tone.bass_up().await?,
        (NumberKind::Bass, Change::Down) => tone.bass_down().await?,
        (NumberKind::Treble, Change::Set(db)) => tone.set_treble_db(db).await?,
        (NumberKind::Treble, Change::Up) => tone.treble_up().await?,
        (NumberKind::Treble, Change::Down) => tone.treble_down().await?,
    }
    Ok(())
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

    fn params(value: &Value) -> Map<String, Value> {
        value.as_object().cloned().expect("object")
    }

    #[test]
    fn set_value_rounds_and_stays_in_the_range() {
        let set = |v: f64| change("set_value", Some(&params(&json!({ "value": v }))), Some(0));
        assert_eq!(Change::Set(3), set(3.0).expect("3"));
        assert_eq!(Change::Set(2), set(2.4).expect("2.4"));
        assert_eq!(Change::Set(6), set(10.0).expect("10"));
        assert_eq!(Change::Set(-6), set(-9.0).expect("-9"));
        assert!(matches!(
            change("set_value", None, Some(0)),
            Err(ServiceError::BadRequest(_))
        ));
    }

    #[test]
    fn set_value_takes_a_number_or_a_number_as_text() {
        let bad = |text: &str| Err(ServiceError::BadRequest(text.into()));
        let set = |value: &Value| change("set_value", Some(&params(value)), Some(0));
        assert_eq!(
            bad("Missing parameter: value"),
            change("set_value", None, Some(0))
        );
        assert_eq!(bad("Missing parameter: value"), set(&json!({})));
        assert_eq!(Ok(Change::Set(3)), set(&json!({ "value": "3" })));
        assert_eq!(
            bad("Invalid parameter: value"),
            set(&json!({ "value": "x" }))
        );
        assert_eq!(
            bad("Invalid parameter: value"),
            set(&json!({ "value": null }))
        );
    }

    #[test]
    fn a_step_of_1_does_not_use_the_level() {
        let one = params(&json!({ "step": 1 }));
        for current in [None, Some(0), Some(6), Some(-6)] {
            assert_eq!(Ok(Change::Up), change("increment", None, current));
            assert_eq!(Ok(Change::Down), change("decrement", None, current));
            assert_eq!(Ok(Change::Up), change("increment", Some(&one), current));
        }
    }

    #[test]
    fn a_larger_step_is_counted_from_the_level() {
        let two = params(&json!({ "step": 2 }));
        let up = |current| change("increment", Some(&two), current);
        let down = |current| change("decrement", Some(&two), current);
        assert_eq!(Ok(Change::Set(5)), up(Some(3)));
        assert_eq!(Ok(Change::Set(6)), up(Some(5)));
        assert_eq!(Ok(Change::Set(1)), down(Some(3)));
        assert_eq!(Ok(Change::Set(-6)), down(Some(-5)));
    }

    #[test]
    fn a_larger_step_with_an_unknown_level_is_blocked() {
        let two = params(&json!({ "step": 2 }));
        for cmd in ["increment", "decrement"] {
            assert!(
                matches!(change(cmd, Some(&two), None), Err(ServiceError::Blocked(_))),
                "{cmd}"
            );
        }
    }

    #[test]
    fn other_commands_are_not_supported() {
        assert_eq!(
            Some(ServiceError::NotSupported(r#""toggle""#.into())),
            change("toggle", None, Some(0)).err()
        );
    }
}
