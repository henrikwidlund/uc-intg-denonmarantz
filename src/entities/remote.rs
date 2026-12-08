// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Remote entity: buttons, UI pages and commands. The commands, the pages and the button mapping
//! are the ones of the Python integration, without the commands that need a parameter. Commands use
//! the media player mapping.

use crate::config_store::DeviceConfig;
use crate::entities::View;
use crate::entities::media_player::{self, Action};
use crate::entities::simple_commands;
use crate::errors::ServiceError;
use crate::logging::RemoteText;
use denon_marantz::Zone;
use denon_marantz::proto::Power;
use serde_json::{Map, Value, json};
use std::str::FromStr;
use std::sync::LazyLock;
use std::time::Duration;
use uc_api::intg::{
    AvailableIntgEntity, IntgRemoteCommand, IntgRemoteFeature, IntgRemoteOptionField,
};

/// Highest repeat count of a command.
const MAX_REPEAT: u64 = 20;
/// Longest pause between commands in milliseconds.
const MAX_DELAY_MS: u64 = 5_000;
/// Most commands in one sequence.
const MAX_SEQUENCE: usize = 100;

/// Button mapping and UI pages, from `resources/remote_ui.json`.
struct Ui {
    denon: Value,
    marantz: Value,
    buttons: Value,
}

static UI: LazyLock<Ui> = LazyLock::new(|| {
    let mut ui: Value = serde_json::from_str(include_str!("../../resources/remote_ui.json"))
        .unwrap_or_else(|_| json!({}));
    Ui {
        denon: ui["denon"].take(),
        marantz: ui["marantz"].take(),
        buttons: ui["buttons"].take(),
    }
});

pub fn definition(mut entity: AvailableIntgEntity, cfg: &DeviceConfig) -> AvailableIntgEntity {
    entity.features = Some(
        [
            IntgRemoteFeature::SendCmd,
            IntgRemoteFeature::OnOff,
            IntgRemoteFeature::Toggle,
        ]
        .iter()
        .map(|f| f.as_ref().to_string())
        .collect(),
    );
    let simple: Vec<&str> = media_player::BASE_COMMANDS
        .iter()
        .copied()
        .chain(simple_commands::supported(cfg))
        .collect();
    let mut options = Map::new();
    options.insert(
        IntgRemoteOptionField::SimpleCommands.as_ref().into(),
        json!(simple),
    );
    options.insert(
        IntgRemoteOptionField::ButtonMapping.as_ref().into(),
        UI.buttons.clone(),
    );
    let pages = if cfg.is_denon { &UI.denon } else { &UI.marantz };
    options.insert(
        IntgRemoteOptionField::UserInterface.as_ref().into(),
        json!({ "pages": pages_for(pages, cfg) }),
    );
    entity.options = Some(options);
    entity
}

/// The UI pages without the buttons of commands that the receiver does not have. A page without
/// buttons is left out.
fn pages_for(pages: &Value, cfg: &DeviceConfig) -> Value {
    let has = |item: &Value| {
        item["command"]["cmd_id"]
            .as_str()
            .is_none_or(|cmd| simple_commands::is_supported(cmd, cfg))
    };
    let Some(pages) = pages.as_array() else {
        return Value::Null;
    };
    Value::Array(
        pages
            .iter()
            .filter_map(|page| {
                let items = page["items"].as_array()?;
                if items.iter().all(has) {
                    return Some(page.clone());
                }
                let kept: Vec<Value> = items.iter().filter(|i| has(i)).cloned().collect();
                if kept.is_empty() {
                    return None;
                }
                let mut page = page.clone();
                page["items"] = Value::Array(kept);
                Some(page)
            })
            .collect(),
    )
}

/// Entity state of the remote. `UNKNOWN` while the power of the main zone is not known.
pub const fn state(v: &View<'_>) -> &'static str {
    match v.state.zone(Zone::Main).power {
        _ if !v.connected => "UNAVAILABLE",
        Some(Power::On) => "ON",
        Some(_) => "OFF",
        None => "UNKNOWN",
    }
}

/// Commands of the remote entity.
#[derive(Debug, Clone)]
pub struct RemoteRun {
    /// Actions to run in order. Empty for `stop_send`: the actor stops the running commands.
    pub actions: Vec<Action>,
    /// How often each action runs, before the next one starts.
    pub repeat: u64,
    /// Pause between commands.
    pub delay: Duration,
}

impl RemoteRun {
    /// How many commands the run sends.
    pub fn steps(&self) -> u64 {
        u64::try_from(self.actions.len())
            .unwrap_or(u64::MAX)
            .saturating_mul(self.repeat)
    }
}

/// The command stops the running commands.
pub fn is_stop(cmd_id: &str) -> bool {
    matches!(
        IntgRemoteCommand::from_str(cmd_id),
        Ok(IntgRemoteCommand::StopSend)
    )
}

/// Map a remote entity command.
pub fn command(
    cmd_id: &str,
    params: Option<&Map<String, Value>>,
) -> Result<RemoteRun, ServiceError> {
    let single = |action| RemoteRun {
        actions: vec![action],
        repeat: 1,
        delay: Duration::ZERO,
    };
    let Ok(cmd) = IntgRemoteCommand::from_str(cmd_id) else {
        // Other names use the mapping of the media player commands.
        return media_player::command(cmd_id, params).map(single);
    };
    match cmd {
        IntgRemoteCommand::On => Ok(single(Action::On)),
        IntgRemoteCommand::Off => Ok(single(Action::Off)),
        IntgRemoteCommand::Toggle => Ok(single(Action::Toggle)),
        IntgRemoteCommand::SendCmd => {
            let command = media_player::param_str(params, "command")?;
            if command.is_empty() {
                return Err(media_player::invalid_param("command"));
            }
            Ok(RemoteRun {
                actions: vec![map_command(command)?],
                repeat: repeat(params),
                delay: delay(params),
            })
        }
        IntgRemoteCommand::SendCmdSequence => {
            let sequence = media_player::param(params, "sequence")?
                .as_array()
                .ok_or_else(|| media_player::invalid_param("sequence"))?;
            if sequence.is_empty() || sequence.len() > MAX_SEQUENCE {
                return Err(ServiceError::BadRequest(format!(
                    "A sequence must have 1 to {MAX_SEQUENCE} commands"
                )));
            }
            let actions = sequence
                .iter()
                .map(|c| {
                    c.as_str()
                        .filter(|c| !c.is_empty())
                        .ok_or_else(|| {
                            ServiceError::BadRequest("Invalid command in sequence".into())
                        })
                        .and_then(map_command)
                })
                .collect::<Result<_, _>>()?;
            Ok(RemoteRun {
                actions,
                repeat: repeat(params),
                delay: delay(params),
            })
        }
        IntgRemoteCommand::StopSend => Ok(RemoteRun {
            actions: Vec::new(),
            repeat: 0,
            delay: Duration::ZERO,
        }),
    }
}

/// Map a command name. The names of the media player commands are in lower case. A command name
/// of the remote entity that the media player mapping does not have is `Blocked`.
fn map_command(command: &str) -> Result<Action, ServiceError> {
    if command.starts_with("remote.") {
        return Err(ServiceError::BadRequest(format!(
            "Unsupported command: {}",
            RemoteText(command)
        )));
    }
    match IntgRemoteCommand::from_str(command) {
        // Nothing is sent, and the answer is OK, see `ServiceError::answers_ok`.
        Ok(
            IntgRemoteCommand::SendCmd
            | IntgRemoteCommand::SendCmdSequence
            | IntgRemoteCommand::StopSend,
        ) => Err(media_player::no_command(command)),
        Ok(IntgRemoteCommand::On | IntgRemoteCommand::Off | IntgRemoteCommand::Toggle) | Err(_) => {
            media_player::command(command, None)
        }
    }
}

/// Repeat count. The Remote sends 4 for a held button: this is changed to 1 until the
/// Remote is fixed.
fn repeat(params: Option<&Map<String, Value>>) -> u64 {
    match param_u64(params, "repeat") {
        0 | 4 => 1,
        r => r.min(MAX_REPEAT),
    }
}

fn delay(params: Option<&Map<String, Value>>) -> Duration {
    Duration::from_millis(param_u64(params, "delay").min(MAX_DELAY_MS))
}

fn param_u64(params: Option<&Map<String, Value>>, name: &str) -> u64 {
    params
        .and_then(|p| p.get(name))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::tests::json_params;
    use proptest::prelude::*;
    use uc_api::MediaPlayerCommand;

    fn params(v: Value) -> Map<String, Value> {
        v.as_object().cloned().expect("object")
    }

    #[test]
    fn the_ui_matches_the_python_integration() {
        assert_eq!(15, UI.denon.as_array().map_or(0, Vec::len));
        assert_eq!(15, UI.marantz.as_array().map_or(0, Vec::len));
        assert!(UI.buttons.as_array().is_some_and(|b| b.len() >= 15));
    }

    #[test]
    fn the_quick_select_page_has_the_slots_of_the_receiver() {
        let quick = |pages: &Value| -> Vec<String> {
            pages
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|p| p["items"].as_array().into_iter().flatten())
                .filter_map(|i| i["command"]["cmd_id"].as_str())
                .filter(|c| c.starts_with("QUICK_SELECT"))
                .map(str::to_owned)
                .collect()
        };
        let pages = |count| {
            let cfg = crate::entities::tests::cfg(true, true);
            let mut cfg = crate::config_store::read_with_quick_selects(cfg, count);
            cfg.is_dirac_supported = Some(true);
            pages_for(&UI.denon, &cfg)
        };
        assert_eq!(5, quick(&pages(None)).len());
        // A listed count below 5 counts as 5.
        assert_eq!(5, quick(&pages(Some(2))).len());
        // A quick select that the probe found counts too.
        let cfg = crate::config_store::read_with_quick_selects(
            crate::entities::tests::cfg(true, true),
            Some(4),
        )
        .with_probe(Some(crate::config_store::ProbeResult {
            quick_selects: Some(6),
            ..Default::default()
        }));
        assert_eq!(6, quick(&pages_for(&UI.denon, &cfg)).len());
        let all = UI.denon.as_array().map_or(0, Vec::len);
        assert_eq!(all, pages(Some(2)).as_array().map_or(0, Vec::len));
        // A page without buttons is left out.
        assert_eq!(all - 1, pages(Some(0)).as_array().map_or(0, Vec::len));
    }

    #[test]
    fn the_dirac_page_needs_a_receiver_with_dirac() {
        let has_dirac_page = |dirac| {
            let mut cfg = crate::entities::tests::cfg(true, true);
            cfg.is_dirac_supported = dirac;
            pages_for(&UI.denon, &cfg).as_array().is_some_and(|pages| {
                pages
                    .iter()
                    .any(|p| p["page_id"] == "denon_avr_commands_dirac")
            })
        };
        assert!(has_dirac_page(Some(true)));
        assert!(!has_dirac_page(Some(false)));
        assert!(!has_dirac_page(None));
    }

    #[test]
    fn no_page_has_two_buttons_with_the_same_command() {
        for pages in [&UI.denon, &UI.marantz] {
            for page in pages.as_array().into_iter().flatten() {
                let mut seen = std::collections::HashSet::new();
                for item in page["items"].as_array().into_iter().flatten() {
                    if let Some(cmd) = item["command"]["cmd_id"].as_str() {
                        assert!(seen.insert(cmd), "{}: {cmd}", page["page_id"]);
                    }
                }
            }
        }
    }

    /// Every UI page item, button and advertised simple command maps to an action in `send_cmd`.
    /// An unknown name is not an error: it goes to the receiver as text (`Action::Raw`).
    #[test]
    fn all_commands_are_known() {
        let known = |cmd: &str| map_command(cmd).is_ok_and(|a| !matches!(a, Action::Raw(_)));
        assert!(!known("OUTPUT_1X"), "a typo is not known");
        let items = UI
            .denon
            .as_array()
            .into_iter()
            .chain(UI.marantz.as_array())
            .flatten()
            .flat_map(|page| page["items"].as_array().into_iter().flatten());
        for item in items {
            let cmd = item["command"]["cmd_id"].as_str().expect("cmd_id");
            assert!(known(cmd), "page item {cmd}");
        }
        for button in UI.buttons.as_array().expect("buttons") {
            let cmd = button["short_press"]["cmd_id"].as_str().expect("cmd_id");
            assert!(known(cmd), "button {cmd}");
        }
        for is_denon in [true, false] {
            let mut cfg = crate::entities::tests::cfg(true, true);
            cfg.is_denon = is_denon;
            let entity = crate::entities::definition(&cfg, crate::entities::EntityKind::Remote);
            let options = entity.options.expect("options");
            let mut names: Vec<&str> = options["simple_commands"]
                .as_array()
                .expect("simple_commands")
                .iter()
                .map(|c| c.as_str().expect("name"))
                .collect();
            for cmd in &names {
                assert!(known(cmd), "simple command {cmd}");
            }
            names.sort_unstable();
            let count = names.len();
            names.dedup();
            assert_eq!(count, names.len(), "repeated simple command");
        }
    }

    #[test]
    fn stop_is_a_simple_command_on_every_receiver() {
        use crate::config_store::{CommApiVersion, ReceiverGeneration};
        let has_stop = |is_denon: bool, version: &str, generation: Option<ReceiverGeneration>| {
            let mut cfg = crate::entities::tests::cfg(true, true);
            cfg.is_denon = is_denon;
            cfg.comm_api_version = CommApiVersion::parse(version);
            cfg.receiver_type = generation;
            let entity = crate::entities::definition(&cfg, crate::entities::EntityKind::Remote);
            entity.options.expect("options")["simple_commands"]
                .as_array()
                .expect("simple_commands")
                .contains(&json!("stop"))
        };
        assert!(has_stop(true, "0300", None));
        assert!(has_stop(false, "0301", None));
        assert!(has_stop(false, "0300", None));
        assert!(has_stop(false, "0210", None));
        assert!(has_stop(false, "", None));
        assert!(has_stop(false, "", Some(ReceiverGeneration::Avr)));
    }

    #[test]
    fn send_cmd() {
        let p = params(json!({ "command": "cursor_up", "repeat": 3, "delay": 100 }));
        let run = command("send_cmd", Some(&p)).expect("ok");
        assert!(matches!(run.actions.as_slice(), [Action::CursorUp]));
        assert_eq!(3, run.repeat);
        assert_eq!(Duration::from_millis(100), run.delay);
    }

    /// A command name of the Remote that the receiver has no command for.
    #[test]
    fn send_cmd_without_a_receiver_command_is_blocked() {
        let p = params(json!({ "command": "fast_forward" }));
        let result = command("send_cmd", Some(&p));
        assert!(
            matches!(result, Err(ServiceError::Blocked(_))),
            "{result:?}"
        );
    }

    /// One name without a receiver command: no command of the sequence runs.
    #[test]
    fn a_sequence_with_a_name_without_a_receiver_command_is_blocked() {
        let p = params(json!({ "sequence": ["cursor_up", "fast_forward", "cursor_down"] }));
        let result = command("send_cmd_sequence", Some(&p));
        assert!(
            matches!(result, Err(ServiceError::Blocked(_))),
            "{result:?}"
        );
    }

    /// A command name of the remote entity is not text for the receiver. The upper-case form is.
    #[test]
    fn a_remote_entity_command_name_as_a_command_is_blocked() {
        for name in ["send_cmd", "send_cmd_sequence", "stop_send"] {
            let p = params(json!({ "command": name }));
            let result = command("send_cmd", Some(&p));
            assert!(
                matches!(result, Err(ServiceError::Blocked(_))),
                "{name}: {result:?}"
            );
            let p = params(json!({ "sequence": ["cursor_up", name] }));
            let result = command("send_cmd_sequence", Some(&p));
            assert!(
                matches!(result, Err(ServiceError::Blocked(_))),
                "{name}: {result:?}"
            );
        }
        let p = params(json!({ "sequence": ["on", "off", "toggle"] }));
        let run = command("send_cmd_sequence", Some(&p)).expect("ok");
        assert!(matches!(
            run.actions.as_slice(),
            [Action::On, Action::Off, Action::Toggle]
        ));
        let p = params(json!({ "command": "STOP_SEND" }));
        let run = command("send_cmd", Some(&p)).expect("ok");
        assert!(matches!(run.actions.as_slice(), [Action::Raw(_)]));
    }

    #[test]
    fn simple_and_raw_commands() {
        let p = params(json!({ "command": "OUTPUT_1" }));
        let run = command("send_cmd", Some(&p)).expect("ok");
        assert!(matches!(run.actions.as_slice(), [Action::Simple(_)]));
        let p = params(json!({ "command": "PWON" }));
        let run = command("send_cmd", Some(&p)).expect("ok");
        assert!(matches!(run.actions.as_slice(), [Action::Raw(_)]));
    }

    #[test]
    fn repeat_quirk() {
        for (value, expected) in [(0, 1), (1, 1), (4, 1), (5, 5), (50, MAX_REPEAT)] {
            let p = params(json!({ "command": "back", "repeat": value }));
            assert_eq!(
                expected,
                command("send_cmd", Some(&p)).expect("ok").repeat,
                "repeat {value}"
            );
        }
    }

    #[test]
    fn delay_is_limited() {
        let p = params(json!({ "sequence": ["back"], "delay": 60_000 }));
        let run = command("send_cmd_sequence", Some(&p)).expect("ok");
        assert_eq!(Duration::from_millis(MAX_DELAY_MS), run.delay);
    }

    #[test]
    fn sequence() {
        let p = params(json!({ "sequence": ["back", "cursor_down"] }));
        let run = command("send_cmd_sequence", Some(&p)).expect("ok");
        assert!(matches!(
            run.actions.as_slice(),
            [Action::Back, Action::CursorDown]
        ));
    }

    #[test]
    fn a_sequence_or_command_of_a_wrong_type_is_missing_or_invalid() {
        let bad = |text: &str| Some(ServiceError::BadRequest(text.into()));
        let run = |p: Value| command("send_cmd_sequence", Some(&params(p))).err();
        assert_eq!(
            bad("Missing parameter: sequence"),
            command("send_cmd_sequence", None).err()
        );
        assert_eq!(bad("Missing parameter: sequence"), run(json!({})));
        assert_eq!(
            bad("Invalid parameter: sequence"),
            run(json!({ "sequence": "back" }))
        );
        assert_eq!(
            bad("Missing parameter: command"),
            command("send_cmd", None).err()
        );
        assert_eq!(bad("Invalid parameter: command"), {
            let p = params(json!({ "command": 1 }));
            command("send_cmd", Some(&p)).err()
        });
        assert_eq!(bad("Invalid parameter: command"), {
            let p = params(json!({ "command": "" }));
            command("send_cmd", Some(&p)).err()
        });
        assert_eq!(
            bad("Invalid command in sequence"),
            run(json!({ "sequence": ["back", ""] }))
        );
    }

    #[test]
    fn a_sequence_has_1_to_100_commands() {
        let sequence = |n: usize| params(json!({ "sequence": vec!["back"; n] }));
        assert!(command("send_cmd_sequence", Some(&sequence(0))).is_err());
        assert!(command("send_cmd_sequence", Some(&sequence(MAX_SEQUENCE))).is_ok());
        assert!(command("send_cmd_sequence", Some(&sequence(MAX_SEQUENCE + 1))).is_err());
    }

    #[test]
    fn stop_send_stops_and_sends_nothing() {
        assert!(is_stop("stop_send"));
        assert!(!is_stop("send_cmd"));
        assert_eq!(0, command("stop_send", None).expect("ok").steps());
    }

    #[test]
    fn rejects_remote_prefix_and_empty_commands() {
        let p = params(json!({ "command": "remote.on\n" }));
        assert_eq!(
            Some(ServiceError::BadRequest(
                r#"Unsupported command: "remote.on\n""#.into()
            )),
            command("send_cmd", Some(&p)).err()
        );
        let p = params(json!({ "command": "" }));
        assert!(command("send_cmd", Some(&p)).is_err());
    }

    /// A remote command name, a media player command name, or any text.
    fn cmd_id() -> impl Strategy<Value = String> {
        use strum::VariantNames;
        prop_oneof![
            proptest::sample::select(IntgRemoteCommand::VARIANTS).prop_map(str::to_owned),
            proptest::sample::select(MediaPlayerCommand::VARIANTS).prop_map(str::to_owned),
            "\\PC{0,30}",
        ]
    }

    /// A count as a number or as text.
    fn count() -> impl Strategy<Value = (u64, Value)> {
        prop_oneof![
            any::<u64>().prop_map(|n| (n, Value::from(n))),
            (0..30u64).prop_map(|n| (n, Value::from(n))),
            (0..30u64).prop_map(|n| (n, Value::from(format!(" {n} ")))),
        ]
    }

    proptest! {
        #[test]
        fn command_never_panics(
            cmd_id in cmd_id(),
            params in json_params(&["command", "sequence", "repeat", "delay"]),
        ) {
            if let Ok(run) = command(&cmd_id, params.as_ref()) {
                prop_assert!(run.repeat <= MAX_REPEAT);
                prop_assert!(run.delay <= Duration::from_millis(MAX_DELAY_MS));
                prop_assert!(run.actions.len() <= MAX_SEQUENCE);
                prop_assert_eq!(is_stop(&cmd_id), run.actions.is_empty());
                prop_assert_eq!(is_stop(&cmd_id), run.repeat == 0);
            }
        }

        #[test]
        fn send_cmd_with_any_command_never_panics(command_text in "\\PC{0,40}") {
            let p = params(json!({ "command": command_text }));
            if command("send_cmd", Some(&p)).is_ok() {
                prop_assert!(!command_text.is_empty());
                prop_assert!(!command_text.starts_with("remote."));
            }
        }

        #[test]
        fn sequence_keeps_its_commands(
            sequence in proptest::collection::vec("[A-Z0-9]{1,20}", 1..=MAX_SEQUENCE),
            (repeat_n, repeat_value) in count(),
            (delay_n, delay_value) in count(),
        ) {
            let p = params(json!({
                "sequence": sequence,
                "repeat": repeat_value,
                "delay": delay_value,
            }));
            let run = command("send_cmd_sequence", Some(&p)).expect("valid sequence");
            prop_assert_eq!(sequence.len(), run.actions.len());
            let repeat = match repeat_n {
                0 | 4 => 1,
                r => r.min(MAX_REPEAT),
            };
            prop_assert_eq!(repeat, run.repeat);
            prop_assert_eq!(Duration::from_millis(delay_n.min(MAX_DELAY_MS)), run.delay);
        }
    }
}
