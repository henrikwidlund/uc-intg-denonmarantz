// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Remote entity: buttons, UI pages and commands. The commands, the pages and the button mapping
//! are the ones of the Python integration, without the commands that need a parameter. Commands use
//! the media player mapping.

use crate::config_store::DeviceConfig;
use crate::entities::media_player::{self, Action};
use crate::entities::simple_commands;
use crate::entities::{EntityKind, View, entity_name};
use crate::errors::ServiceError;
use crate::logging::RemoteText;
use denon_marantz::Zone;
use denon_marantz::proto::Power;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;
use std::time::Duration;
use uc_api::intg::{
    AvailableIntgEntity, IntgRemoteCommand, IntgRemoteFeature, IntgRemoteOptionField,
};
use ucr_integration::entity as lib;

/// Highest repeat count of a command.
pub(crate) const MAX_REPEAT: u64 = 20;
/// Longest pause between commands in milliseconds.
pub(crate) const MAX_DELAY_MS: u64 = 5_000;
/// Most commands in one sequence.
pub(crate) const MAX_SEQUENCE: usize = 100;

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

/// Actions of a remote or media player command.
#[derive(Debug, Clone, Default)]
pub struct RemoteRun {
    /// Actions to run in order.
    pub actions: Vec<Action>,
    /// How often the whole list of actions runs: `[A, B]` twice is `A B A B`.
    pub repeat: u64,
    /// Pause between commands.
    pub delay: Duration,
}

impl RemoteRun {
    /// A run of one action, sent once.
    pub fn once(action: Action) -> Self {
        Self {
            actions: vec![action],
            repeat: 1,
            delay: Duration::ZERO,
        }
    }

    /// How many commands the run sends.
    pub fn steps(&self) -> u64 {
        u64::try_from(self.actions.len())
            .unwrap_or(u64::MAX)
            .saturating_mul(self.repeat)
    }
}

/// The button mapping of `resources/remote_ui.json`.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the typed entities are used once main.rs runs on ucr-integration"
    )
)]
static BUTTONS: LazyLock<Vec<lib::ui::ButtonMapping>> =
    LazyLock::new(|| serde_json::from_value(UI.buttons.clone()).unwrap_or_default());

/// Commands of buttons that are not in [`media_player::BASE_COMMANDS`]. The library takes only
/// simple commands and commands of the remote entity as commands of a button.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the typed entities are used once main.rs runs on ucr-integration"
    )
)]
const BUTTON_COMMANDS: [&str; 2] = ["channel_up", "channel_down"];

/// The remote entity of a receiver.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the typed entities are used once main.rs runs on ucr-integration"
    )
)]
pub fn entity(cfg: &DeviceConfig) -> lib::Entity<lib::Remote> {
    let kind = EntityKind::Remote;
    let simple = media_player::BASE_COMMANDS
        .iter()
        .copied()
        .chain(BUTTON_COMMANDS)
        .chain(simple_commands::supported(cfg));
    let pages = if cfg.is_denon { &UI.denon } else { &UI.marantz };
    let ui = serde_json::from_value(json!({ "pages": pages_for(pages, cfg) })).unwrap_or_default();
    lib::Remote::entity(kind.entity_id(cfg.key()), entity_name(&cfg.name, kind))
        .with_features([
            lib::RemoteFeature::SendCmd,
            lib::RemoteFeature::OnOff,
            lib::RemoteFeature::Toggle,
        ])
        .with_simple_commands(simple)
        .with_button_mapping(BUTTONS.iter().cloned())
        .with_user_interface(ui)
}

/// Map a remote command of the library to its name for the log and its run. The library has
/// checked the parameters and limits them to its own maximums. This applies the limits of this
/// driver and the `repeat: 4` rule, see [`limit_repeat`]. The hold time is not used: a receiver
/// command has no hold. The name is the command id, or `"unknown"` for a command that this driver
/// does not know.
pub fn parse(cmd: lib::RemoteCommand) -> (&'static str, Result<RemoteRun, ServiceError>) {
    use IntgRemoteCommand as W;
    use lib::RemoteCommand as C;
    let (wire, run): (&'static W, _) = match cmd {
        C::On => (&W::On, Ok(RemoteRun::once(Action::On))),
        C::Off => (&W::Off, Ok(RemoteRun::once(Action::Off))),
        C::Toggle => (&W::Toggle, Ok(RemoteRun::once(Action::Toggle))),
        C::Send {
            command,
            repeat,
            delay,
            ..
        } => (&W::SendCmd, send(&command, repeat, delay)),
        C::SendSequence {
            sequence,
            repeat,
            delay,
            ..
        } => (&W::SendCmdSequence, send_sequence(&sequence, repeat, delay)),
        _ => return crate::entities::not_supported("unknown"),
    };
    (wire.as_ref(), run)
}

/// The run of `send_cmd`.
fn send(command: &str, repeat: u32, delay: Option<Duration>) -> Result<RemoteRun, ServiceError> {
    if command.is_empty() {
        return Err(media_player::invalid_param("command"));
    }
    Ok(RemoteRun {
        actions: vec![named_command(command)?],
        repeat: limit_repeat(repeat),
        delay: limit_delay(delay),
    })
}

/// The run of `send_cmd_sequence`, with at most [`MAX_SEQUENCE`] commands. The library gives a
/// sequence with at least one command.
fn send_sequence(
    sequence: &[String],
    repeat: u32,
    delay: Option<Duration>,
) -> Result<RemoteRun, ServiceError> {
    if sequence.is_empty() || sequence.len() > MAX_SEQUENCE {
        return Err(ServiceError::BadRequest(format!(
            "a sequence must have 1 to {MAX_SEQUENCE} commands"
        )));
    }
    let actions = sequence
        .iter()
        .map(|c| {
            if c.is_empty() {
                Err(ServiceError::BadRequest(
                    "invalid command in sequence".into(),
                ))
            } else {
                named_command(c)
            }
        })
        .collect::<Result<_, _>>()?;
    Ok(RemoteRun {
        actions,
        repeat: limit_repeat(repeat),
        delay: limit_delay(delay),
    })
}

/// Map a command name, see [`media_player::named`]. A name of an entity command of the Remote
/// (`remote.on`) is not supported.
fn named_command(command: &str) -> Result<Action, ServiceError> {
    if command.starts_with("remote.") {
        return Err(ServiceError::BadRequest(format!(
            "unsupported command: {}",
            RemoteText(command)
        )));
    }
    media_player::named(command)
}

/// The repeat count that is used: at most [`MAX_REPEAT`]. The library gives at least 1. The
/// Remote sends 4 for a held button: this is changed to 1 until the Remote is fixed.
fn limit_repeat(repeat: u32) -> u64 {
    match u64::from(repeat) {
        0 | 4 => 1,
        r => r.min(MAX_REPEAT),
    }
}

/// The pause between commands: at most [`MAX_DELAY_MS`]. `delay` is `None` when the Remote did
/// not set it.
fn limit_delay(delay: Option<Duration>) -> Duration {
    delay
        .unwrap_or_default()
        .min(Duration::from_millis(MAX_DELAY_MS))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn stop_is_a_simple_command_on_every_receiver() {
        use crate::config_store::{CommApiVersion, ReceiverGeneration};
        let has_stop = |is_denon: bool, version: &str, generation: Option<ReceiverGeneration>| {
            let mut cfg = crate::entities::tests::cfg(true, true);
            cfg.is_denon = is_denon;
            cfg.comm_api_version = CommApiVersion::parse(version);
            cfg.receiver_type = generation;
            let entity = crate::entities::definition(&cfg, EntityKind::Remote);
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
}
