// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Remote entity: buttons, UI pages and commands. The commands, the pages and the button mapping
//! are the ones of the Python integration, without the commands that need a parameter. Commands use
//! the media player mapping.

use crate::config_store::DeviceConfig;
use crate::entities::media_player::{self, Action};
use crate::entities::simple_commands;
use crate::entities::{Attributes, EntityKind, View, drop_same, entity_name, store};
use crate::errors::ServiceError;
use crate::logging::RemoteText;
use denon_marantz::Zone;
use denon_marantz::proto::Power;
use serde_json::{Value, json};
use std::sync::LazyLock;
use std::time::Duration;
use ucr_integration::entity as lib;

/// Highest repeat count of a command.
pub(crate) const MAX_REPEAT: u64 = 20;
/// Longest pause between commands in milliseconds.
pub(crate) const MAX_DELAY_MS: u64 = 5_000;
/// Most commands in one sequence.
pub(crate) const MAX_SEQUENCE: usize = 100;
/// Most presses of one sequence run: the number of commands in the sequence times the repeat
/// count that is used.
pub(crate) const MAX_PRESSES: u64 = 200;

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
pub const fn state(v: &View<'_>) -> lib::RemoteState {
    use lib::RemoteState as S;
    match v.state.zone(Zone::Main).power {
        _ if !v.connected => S::Unavailable,
        Some(Power::On) => S::On,
        Some(_) => S::Off,
        None => S::Unknown,
    }
}

/// The attributes of the remote. `None`: not in the send.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteAttrs {
    pub state: Option<lib::RemoteState>,
}

impl Attributes for RemoteAttrs {
    type Update = lib::RemoteUpdate;

    /// Each value is known.
    fn keep_known(&mut self, _known: &Self) {}

    fn drop_same(&mut self, known: &Self) {
        let Self { state } = self;
        drop_same(state, known.state.as_ref());
    }

    fn update(&self) -> lib::RemoteUpdate {
        let Self { state } = *self;
        state.map_or_else(lib::RemoteUpdate::new, lib::RemoteUpdate::from)
    }

    fn store(self, known: &mut Self) {
        let Self { state } = self;
        store(state, &mut known.state);
    }
}

/// Actions of a remote or media player command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteRun {
    /// Actions to run in order.
    pub actions: Vec<Action>,
    /// How often the whole list of actions runs: `[A, B]` twice is `A B A B`.
    pub repeat: u64,
    /// Pause between commands.
    pub delay: Duration,
    /// The run of a held button that repeats, see [`hold_pace`]: after the run, its last action is
    /// sent again and again at this pace until the hold ends. `None` for every other run.
    pub hold_pace: Option<HoldPace>,
}

impl RemoteRun {
    /// A run of one action, sent once.
    pub fn once(action: Action) -> Self {
        Self {
            actions: vec![action],
            repeat: 1,
            delay: Duration::ZERO,
            hold_pace: None,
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
static BUTTONS: LazyLock<Vec<lib::ui::ButtonMapping>> =
    LazyLock::new(|| serde_json::from_value(UI.buttons.clone()).unwrap_or_default());

/// Simple commands of the remote entity for every receiver, in the names of the Python
/// integration. Commands that need a parameter are left out: a simple command has none.
const BASE_COMMANDS: &[&str] = &[
    "play_pause",
    "stop",
    "next",
    "previous",
    "volume_up",
    "volume_down",
    "mute_toggle",
    "mute",
    "unmute",
    "cursor_up",
    "cursor_down",
    "cursor_left",
    "cursor_right",
    "cursor_enter",
    "back",
    "menu",
    "context_menu",
    "info",
];

/// Commands of buttons that are not in [`BASE_COMMANDS`]. The library takes only
/// simple commands and commands of the remote entity as commands of a button.
const BUTTON_COMMANDS: [&str; 2] = ["channel_up", "channel_down"];

/// The remote entity of a receiver. With `press_and_hold`, it has the press-and-hold feature of
/// the library: a held button comes as one hold and one release, see [`parse_held`].
pub fn entity(cfg: &DeviceConfig, press_and_hold: bool) -> lib::Entity<lib::Remote> {
    let kind = EntityKind::Remote;
    let simple = BASE_COMMANDS
        .iter()
        .copied()
        .chain(BUTTON_COMMANDS)
        .chain(simple_commands::supported(cfg));
    let pages = if cfg.is_denon { &UI.denon } else { &UI.marantz };
    let ui = serde_json::from_value(json!({ "pages": pages_for(pages, cfg) })).unwrap_or_default();
    let entity = lib::Remote::entity(kind.entity_id(cfg.key()), entity_name(&cfg.name, kind))
        .with_features([
            lib::RemoteFeature::SendCmd,
            lib::RemoteFeature::OnOff,
            lib::RemoteFeature::Toggle,
        ])
        .with_simple_commands(simple)
        .with_button_mapping(BUTTONS.iter().cloned())
        .with_user_interface(ui);
    // After `with_features`, which replaces the features.
    if press_and_hold {
        entity.with_press_and_hold()
    } else {
        entity
    }
}

/// Time from the start of one send to the start of the next while a volume, channel level, tone
/// or other level button is held. With 50 ms, the receiver queues the steps and goes on after the
/// release.
pub const HOLD_LEVEL_PACE: Duration = Duration::from_millis(100);
/// Time from the start of one send to the start of the next while a cursor button is held.
pub const HOLD_CURSOR_PACE: Duration = Duration::from_millis(200);

/// The pace of a held button that repeats. One byte, so that a run stays small.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldPace {
    /// A volume or other level step: [`HOLD_LEVEL_PACE`].
    Level,
    /// A cursor key: [`HOLD_CURSOR_PACE`].
    Cursor,
}

impl HoldPace {
    /// The time from the start of one send to the start of the next.
    pub const fn time(self) -> Duration {
        match self {
            Self::Level => HOLD_LEVEL_PACE,
            Self::Cursor => HOLD_CURSOR_PACE,
        }
    }
}

/// The pace of a held button whose action repeats until the release: volume up and down, the
/// level steps of the command table (see [`simple_commands::Entry::is_level_step`]) and the
/// cursor keys. `None`: the action runs once at the hold, as a tap, and the release does nothing.
pub fn hold_pace(action: &Action) -> Option<HoldPace> {
    match action {
        Action::VolumeUp | Action::VolumeDown => Some(HoldPace::Level),
        Action::Simple(entry) if entry.is_level_step() => Some(HoldPace::Level),
        Action::CursorUp | Action::CursorDown | Action::CursorLeft | Action::CursorRight => {
            Some(HoldPace::Cursor)
        }
        _ => None,
    }
}

/// A command of the remote entity or the media player that the library sends only to an entity
/// with the press-and-hold feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PressAndHold {
    /// A button is held: the run of its command, with a [`RemoteRun::hold_pace`] if it repeats.
    /// One [`Self::Release`] follows.
    Hold(RemoteRun),
    /// The hold ended, for any reason: end the repeat of the hold and the remote runs, see
    /// [`DeviceOp::EndRuns`](crate::entities::command::DeviceOp::EndRuns).
    Release,
    /// The Remote asks the remote entity to stop sending while no button is held: end the runs
    /// that run or wait.
    Stop,
}

/// Map a press-and-hold command of the library to its name for the log and its
/// [`PressAndHold`]. Another command is given back in `Err`: [`parse`] maps it.
///
/// The command of a hold is mapped as the command of `send_cmd`, with the same error for an
/// unknown name. The release and the stop do not use their command name: the device actor knows
/// what runs.
pub fn parse_held(
    cmd: lib::RemoteCommand,
) -> Result<(&'static str, Result<PressAndHold, ServiceError>), lib::RemoteCommand> {
    use lib::RemoteCommand as C;
    let name = cmd.name();
    let held = match cmd {
        C::Hold { command, .. } => send(&command, 1, None).map(|mut run| {
            run.hold_pace = run.actions.last().and_then(hold_pace);
            PressAndHold::Hold(run)
        }),
        C::Release { .. } => Ok(PressAndHold::Release),
        C::Stop { .. } => Ok(PressAndHold::Stop),
        cmd => return Err(cmd),
    };
    Ok((name, held))
}

/// Map a remote command of the library to its name for the log and its run. The library has
/// checked the parameters and limits them to its own maximums. This applies the limits of this
/// driver and the `repeat: 4` rule, see [`limit_repeat`]. The `hold` time of `send_cmd` is not
/// used: a receiver command has no long press. The name is the command id of the library, see
/// [`lib::RemoteCommand::name`], also for a command that is refused. A hold, a release and a stop
/// are not supported (501): they belong to the press-and-hold feature, see [`parse_held`]. A
/// command that this driver does not know sends nothing and is answered OK, see [`unknown`].
pub fn parse(cmd: lib::RemoteCommand) -> (&'static str, Result<RemoteRun, ServiceError>) {
    use lib::RemoteCommand as C;
    let name = cmd.name();
    let run = match cmd {
        C::On => Ok(RemoteRun::once(Action::On)),
        C::Off => Ok(RemoteRun::once(Action::Off)),
        C::Toggle => Ok(RemoteRun::once(Action::Toggle)),
        C::Send {
            command,
            repeat,
            delay,
            ..
        } => send(&command, repeat, delay),
        C::SendSequence {
            sequence,
            repeat,
            delay,
            ..
        } => send_sequence(&sequence, repeat, delay),
        C::Hold { .. } | C::Release { .. } | C::Stop { .. } => {
            return crate::entities::not_supported(name);
        }
        _ => return unknown(name),
    };
    (name, run)
}

/// The parse of a command of the library that this driver does not know.
fn unknown(name: &'static str) -> (&'static str, Result<RemoteRun, ServiceError>) {
    crate::entities::no_command(name)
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
        hold_pace: None,
    })
}

/// The run of `send_cmd_sequence`, with at most [`MAX_SEQUENCE`] commands and at most
/// [`MAX_PRESSES`] presses. The library gives a sequence with at least one command.
/// A sequence with a name that has no receiver command is not run.
fn send_sequence(
    sequence: &[String],
    repeat: u32,
    delay: Option<Duration>,
) -> Result<RemoteRun, ServiceError> {
    if sequence.is_empty() || sequence.len() > MAX_SEQUENCE {
        return Err(ServiceError::BadRequest(format!(
            "A sequence must have 1 to {MAX_SEQUENCE} commands"
        )));
    }
    let repeat = limit_repeat(repeat);
    let presses = u64::try_from(sequence.len())
        .unwrap_or(u64::MAX)
        .saturating_mul(repeat);
    if presses > MAX_PRESSES {
        return Err(ServiceError::BadRequest(format!(
            "Sequence too long: {presses} presses, the limit is {MAX_PRESSES}"
        )));
    }
    let mut actions = Vec::with_capacity(sequence.len());
    // The first error that the Remote gets is returned. Without one, the first error that is
    // answered with OK is returned.
    let mut answered_ok = None;
    for command in sequence {
        if command.is_empty() {
            return Err(ServiceError::BadRequest(
                "Invalid command in sequence".into(),
            ));
        }
        match named_command(command) {
            Ok(action) => actions.push(action),
            Err(e) if e.answers_ok() => answered_ok = answered_ok.or(Some(e)),
            Err(e) => return Err(e),
        }
    }
    if let Some(e) = answered_ok {
        return Err(e);
    }
    Ok(RemoteRun {
        actions,
        repeat,
        delay: limit_delay(delay),
        hold_pace: None,
    })
}

/// Map a command name, see [`media_player::named`]. A name of an entity command of the Remote
/// (`remote.on`) is a bad request (400).
fn named_command(command: &str) -> Result<Action, ServiceError> {
    if command.starts_with("remote.") {
        return Err(ServiceError::BadRequest(format!(
            "Unsupported command: {}",
            RemoteText(command)
        )));
    }
    media_player::named(command)
}

/// The repeat count that is used: at most [`MAX_REPEAT`]. The library gives at least 1. The
/// Remote sends 4 for a held button: this is changed to 1 until the Remote is fixed.
fn limit_repeat(repeat: u32) -> u64 {
    match u64::from(repeat) {
        4 => 1,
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

    /// A command of the library that this driver does not know is `Blocked`: the answer is OK.
    #[test]
    fn an_unknown_command_answers_ok() {
        let (name, op) = unknown("new_command");
        assert_eq!("new_command", name);
        let e = op.expect_err("no operation");
        assert_eq!(media_player::no_command("new_command"), e);
        assert!(e.answers_ok());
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

    #[test]
    fn stop_is_a_simple_command_on_every_receiver() {
        use crate::config_store::{CommApiVersion, ReceiverGeneration};
        let has_stop = |is_denon: bool, version: &str, generation: Option<ReceiverGeneration>| {
            let mut cfg = crate::entities::tests::cfg(true, true);
            cfg.is_denon = is_denon;
            cfg.comm_api_version = CommApiVersion::parse(version);
            cfg.receiver_type = generation;
            entity(&cfg, false).definition()["options"]["simple_commands"]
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

    /// The entity has the press-and-hold feature only when it is asked for. The rest of the
    /// definition is the same.
    #[test]
    fn press_and_hold_feature_follows_the_switch() {
        let cfg = crate::entities::tests::cfg(true, true);
        let mut off = entity(&cfg, false).definition();
        let mut on = entity(&cfg, true).definition();
        assert_eq!(json!(["send_cmd", "on_off", "toggle"]), off["features"]);
        assert_eq!(
            json!(["send_cmd", "on_off", "toggle", "press_and_hold"]),
            on["features"]
        );
        off["features"].take();
        on["features"].take();
        assert_eq!(off, on);
    }
}
