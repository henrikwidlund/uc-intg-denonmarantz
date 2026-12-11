// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Run entity commands on a receiver.

use crate::config_store::DeviceConfig;
use crate::device::discovery::{self, GatedAvr};
use crate::device::{Command as EntityCommand, heos};
use crate::entities::media_player::{self, Action};
use crate::entities::{
    EntityKind, SelectKind, View, is_off, number, remote, select, simple_commands, switch,
};
use crate::errors::ServiceError;
use crate::logging::RemoteText;
use denon_marantz::heos::PlayState;
use denon_marantz::proto::{PlayingKind, Power};
use denon_marantz::{Avr, Command, RemoteKey, State, Toggle, Zone};
use log::warn;
use serde_json::{Map, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::time::sleep;

/// A mute value from a command is used for the next toggle for this long.
const EXPECTED_MAX_AGE: Duration = Duration::from_secs(3);

/// Values set by the last commands. Only mute uses it. The library toggles read the state of the
/// receiver, and a run of steps keeps its own values (see [`run_steps`]).
#[derive(Debug, Default)]
pub struct Expected {
    mute: Mutex<Option<(Instant, bool)>>,
}

impl Expected {
    /// The mute value of the last command, if it is not older than [`EXPECTED_MAX_AGE`].
    fn mute(&self) -> Option<bool> {
        let guard = self.mute.lock().ok()?;
        guard
            .filter(|(at, _)| at.elapsed() < EXPECTED_MAX_AGE)
            .map(|(_, muted)| muted)
    }

    /// Keep the mute value that a command has set.
    fn set_mute(&self, muted: bool) {
        if let Ok(mut guard) = self.mute.lock() {
            *guard = Some((Instant::now(), muted));
        }
    }

    /// Forget the values, for example after a new connect.
    pub fn clear(&self) {
        if let Ok(mut guard) = self.mute.lock() {
            *guard = None;
        }
    }
}

/// Run the steps of a remote command one after the other. The lock is taken for each step only,
/// so that other commands, for example the volume buttons, do not wait for a long run. The run
/// ends before the next step when `stop` gets a new value or its sender is dropped, also while it
/// waits for the delay or the lock. `Ok(Some(n))`: the run stopped after `n` steps. `Ok(None)`: all
/// steps were sent.
pub async fn run_steps(
    target: &GatedAvr,
    heos: Option<&heos::Link>,
    cfg: &DeviceConfig,
    expected: &Expected,
    run: &remote::RemoteRun,
    lock: &tokio::sync::Mutex<()>,
    mut stop: watch::Receiver<()>,
) -> Result<Option<u64>, ServiceError> {
    let avr: &Avr = target.avr();
    let mut sent: u64 = 0;
    let mut values = RunValues::default();
    for action in &run.actions {
        for _ in 0..run.repeat {
            if sent > 0 && !run.delay.is_zero() {
                tokio::select! {
                    biased;
                    _ = stop.changed() => return Ok(Some(sent)),
                    () = sleep(run.delay) => {}
                }
            }
            let _guard = tokio::select! {
                biased;
                _ = stop.changed() => return Ok(Some(sent)),
                guard = lock.lock() => guard,
            };
            if let Some(toggle) = action_toggle(action) {
                let state = values.state(avr);
                let command = send_toggle(avr, state.as_ref(), toggle).await?;
                values.note(toggle, command);
            } else if let Some(command) = power_command(action) {
                avr.send(Zone::Main, command).await?;
                values.note(MAIN_POWER, command);
            } else {
                action_run(target, heos, cfg, expected, action, None).await?;
            }
            sent += 1;
        }
    }
    Ok(None)
}

const MAIN_POWER: Toggle = Toggle::Power(Zone::Main);

/// The values that a run of steps has sent, as the last command of each toggle. The receiver can
/// answer after the next step: a toggle step reads the state with these commands applied, so that
/// it does not send the same value again. Steps without a known command, for example the typed
/// simple commands and raw text, are not kept: a later toggle step of the run reads the kept value
/// also when such a step changed the same setting.
#[derive(Default)]
struct RunValues(Vec<(Toggle, Command<'static>)>);

impl RunValues {
    /// A copy of the state of the receiver with the sent values applied. `None` while no value is
    /// kept: the state of the receiver is used without a copy.
    fn state(&self, avr: &Avr) -> Option<State> {
        if self.0.is_empty() {
            return None;
        }
        let mut state = avr.snapshot();
        let brand = avr.info().brand;
        for (toggle, command) in &self.0 {
            state.apply_command(brand, toggle.zone(), command);
        }
        Some(state)
    }

    /// Keep `command` as the last value that the run sent for `toggle`.
    fn note(&mut self, toggle: Toggle, command: Command<'static>) {
        match self.0.iter_mut().find(|(t, _)| *t == toggle) {
            Some((_, last)) => *last = command,
            None => self.0.push((toggle, command)),
        }
    }
}

/// The library toggle of an action.
const fn action_toggle(action: &Action) -> Option<Toggle> {
    match action {
        Action::Toggle => Some(MAIN_POWER),
        Action::Menu => Some(Toggle::SetupMenu),
        Action::Simple(entry) => entry.toggle(),
        _ => None,
    }
}

/// The power command of an action for the main zone. A run sends it and keeps it, see [`RunValues`].
const fn power_command(action: &Action) -> Option<Command<'static>> {
    match action {
        Action::On => Some(Command::PowerOn),
        Action::Off => Some(Command::PowerStandby),
        _ => None,
    }
}

/// Send the other value of `toggle`: of `state` if given, else of the state of the receiver. An
/// unknown value is an error, and nothing is sent. The library opens the setup menu while its
/// state is not known.
async fn send_toggle(
    avr: &Avr,
    state: Option<&State>,
    toggle: Toggle,
) -> Result<Command<'static>, ServiceError> {
    Ok(match state {
        Some(state) => avr.toggle_from(state, toggle).await,
        None => avr.toggle(toggle).await,
    }?)
}

/// What a parsed command does.
#[derive(Debug)]
enum Plan {
    /// The action of a media player command, or of a remote command with one step.
    Action(Action),
    /// A remote command without a step, or a command of another entity. A command of another
    /// entity is read when it runs.
    None,
}

/// An entity command and what it does. The command is parsed one time, see [`Job::parse`].
#[derive(Debug)]
pub struct Job {
    msg: EntityCommand,
    plan: Plan,
}

/// The result of [`Job::parse`].
#[derive(Debug)]
pub enum Parsed {
    /// A command for [`run`].
    Single(Job),
    /// A remote command with more than one step, for [`run_steps`].
    Steps(remote::RemoteRun, EntityCommand),
    /// A command that is not valid, a command for an entity without commands, or a command that
    /// is `Blocked`.
    Invalid(ServiceError, EntityCommand),
}

impl Job {
    /// Parse an entity command. It needs no receiver.
    pub fn parse(msg: EntityCommand) -> Parsed {
        let plan = match msg.kind {
            EntityKind::MediaPlayer => {
                match media_player::command(&msg.cmd_id, msg.params.as_ref()) {
                    Ok(action) => Plan::Action(action),
                    Err(e) => return Parsed::Invalid(e, msg),
                }
            }
            EntityKind::Sensor(_) => {
                let e = ServiceError::NotSupported(RemoteText(&msg.cmd_id).to_string());
                return Parsed::Invalid(e, msg);
            }
            EntityKind::Remote => match remote::command(&msg.cmd_id, msg.params.as_ref()) {
                Err(e) => return Parsed::Invalid(e, msg),
                Ok(run) if run.steps() > 1 => return Parsed::Steps(run, msg),
                Ok(run) if run.repeat > 0 => run
                    .actions
                    .into_iter()
                    .next()
                    .map_or(Plan::None, Plan::Action),
                Ok(_) => Plan::None,
            },
            _ => Plan::None,
        };
        Parsed::Single(Self { msg, plan })
    }

    /// The job of a command for [`run`]. For tests.
    #[cfg(test)]
    pub(crate) fn single(msg: EntityCommand) -> Self {
        match Self::parse(msg) {
            Parsed::Single(job) => job,
            other => panic!("not a command for `run`: {other:?}"),
        }
    }

    /// The entity command.
    pub const fn msg(&self) -> &EntityCommand {
        &self.msg
    }

    /// The action of a media player command, or of a remote command with one step.
    pub const fn action(&self) -> Option<&Action> {
        match &self.plan {
            Plan::Action(action) => Some(action),
            Plan::None => None,
        }
    }

    /// The command does not read the state, so it can run before the start has read it. Next,
    /// previous and stop read it on a receiver that can have HEOS: they go to HEOS while it plays.
    pub fn without_state(&self, cfg: &DeviceConfig) -> bool {
        match &self.plan {
            Plan::Action(action) => action_without_state(cfg, action),
            Plan::None => self.msg.kind == EntityKind::Remote,
        }
    }
}

fn action_without_state(cfg: &DeviceConfig, action: &Action) -> bool {
    match action {
        Action::On
        | Action::Off
        | Action::Volume(_)
        | Action::VolumeUp
        | Action::VolumeDown
        | Action::Mute(_)
        | Action::CursorUp
        | Action::CursorDown
        | Action::CursorLeft
        | Action::CursorRight
        | Action::CursorEnter
        | Action::Back
        | Action::ContextMenu
        | Action::Info
        | Action::Raw(_) => true,
        Action::Next | Action::Previous | Action::Stop => !cfg.may_have_heos(),
        // The typed calls check the state, and toggles send the other value. Channel up and down
        // read the source: the HD Radio tuner has its own presets.
        Action::Simple(_)
        | Action::ChannelUp
        | Action::ChannelDown
        | Action::Toggle
        | Action::PlayPause
        | Action::MuteToggle
        | Action::Menu
        | Action::SelectSource(_)
        | Action::SelectSoundMode(_)
        | Action::Repeat(_)
        | Action::Shuffle(_) => false,
    }
}

/// Run an entity command. A HEOS action ends at the deadline of the command at the latest.
pub async fn run(
    target: &GatedAvr,
    heos: Option<&heos::Link>,
    cfg: &DeviceConfig,
    expected: &Expected,
    job: &Job,
) -> Result<(), ServiceError> {
    let avr: &Avr = target.avr();
    let msg = &job.msg;
    let (cmd_id, params, deadline) = (msg.cmd_id.as_str(), msg.params.as_ref(), msg.deadline);
    match msg.kind {
        EntityKind::MediaPlayer | EntityKind::Remote => match &job.plan {
            Plan::Action(action) => {
                action_run(target, heos, cfg, expected, action, Some(deadline)).await
            }
            Plan::None => Ok(()),
        },
        EntityKind::Select(select_kind) => {
            let state = avr.snapshot();
            let view = command_view(&state, cfg);
            // The receiver ignores most settings while it is off.
            if is_off(&view) && select_kind != SelectKind::InputSource {
                return Ok(());
            }
            select_command(avr, &view, select_kind, cmd_id, params).await
        }
        // `Job::parse` gives no job for a sensor.
        EntityKind::Sensor(_) => Err(ServiceError::NotSupported(RemoteText(cmd_id).to_string())),
        EntityKind::Switch(switch_kind) => {
            // The receiver ignores most settings while it is off.
            if receiver_off(avr) {
                return Ok(());
            }
            switch::command(avr, switch_kind, cmd_id).await
        }
        EntityKind::Number(number_kind) => {
            if receiver_off(avr) {
                return Ok(());
            }
            number::command(avr, number_kind, cmd_id, params).await
        }
    }
}

/// The main zone is in standby.
fn receiver_off(avr: &Avr) -> bool {
    matches!(
        avr.with_state(|state| state.zone(Zone::Main).power),
        Some(Power::Standby | Power::Off)
    )
}

async fn select_command(
    avr: &Avr,
    view: &View<'_>,
    kind: SelectKind,
    cmd_id: &str,
    params: Option<&Map<String, Value>>,
) -> Result<(), ServiceError> {
    let choices = select::choices(view, kind);
    let option = match cmd_id {
        "select_option" => option_param(params)?,
        "select_first" => choices.options.first().cloned().ok_or_else(no_option)?,
        "select_last" => choices.options.last().cloned().ok_or_else(no_option)?,
        "select_next" | "select_previous" => {
            let cycle = params
                .and_then(|p| p.get("cycle"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let forward = cmd_id == "select_next";
            step(&choices, forward, cycle).ok_or_else(no_option)?
        }
        _ => return Err(ServiceError::NotSupported(RemoteText(cmd_id).to_string())),
    };
    select::select_option(avr, view, kind, &option).await
}

/// The error of a select command that finds no option to select: the list is empty, or a step
/// without `cycle` is at the end of the list. The answer is OK, see `ServiceError::answers_ok`.
fn no_option() -> ServiceError {
    ServiceError::Blocked("no option to select".into())
}

/// The option of a select command. The speaker preset has numbers.
fn option_param(params: Option<&Map<String, Value>>) -> Result<String, ServiceError> {
    match media_player::param(params, "option")? {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        _ => Err(media_player::invalid_param("option")),
    }
}

/// The option after or before the current one.
fn step(choices: &select::Choices, forward: bool, cycle: bool) -> Option<String> {
    let len = choices.options.len();
    if len == 0 {
        return None;
    }
    let position = choices
        .current
        .as_ref()
        .and_then(|c| choices.options.iter().position(|o| o == c));
    let next = match (position, forward) {
        (None, true) => 0,
        (None, false) => len - 1,
        (Some(i), true) if i + 1 < len => i + 1,
        (Some(_), true) => return cycle.then(|| choices.options[0].clone()),
        (Some(i), false) if i > 0 => i - 1,
        (Some(_), false) => return cycle.then(|| choices.options[len - 1].clone()),
    };
    Some(choices.options[next].clone())
}

async fn send(avr: &Avr, command: Command<'_>) -> Result<(), ServiceError> {
    // Telnet if it is connected, else HTTP.
    avr.send(Zone::Main, command).await?;
    Ok(())
}

/// What the commands read of the state. They do not read the active sound mode or HEOS. A group is
/// a valid sound mode while the receiver gave no list.
const fn command_view<'a>(state: &'a State, cfg: &'a DeviceConfig) -> View<'a> {
    View {
        state,
        cfg,
        connected: true,
        artwork_url: None,
        paused: false,
        sound_mode: None,
        sound_groups: true,
        heos: None,
        position: None,
        play_state_pending: false,
        keep_position: false,
    }
}

/// Longest wait for HEOS to answer a command. The HEOS client sends one command at a time, so a
/// command can wait behind a slow one. A command that is still waiting then is not sent. A command
/// with a deadline ends at its deadline when that comes first. The limit also covers the wait and
/// the second send of the HEOS client after a busy answer.
const HEOS_COMMAND_LIMIT: Duration = Duration::from_secs(5);

/// Play, pause, stop, next, previous, repeat and shuffle: the actions that go to HEOS while it
/// is used.
pub const fn is_heos_action(action: &Action) -> bool {
    matches!(
        action,
        Action::PlayPause
            | Action::Stop
            | Action::Next
            | Action::Previous
            | Action::Repeat(_)
            | Action::Shuffle(_)
    )
}

/// Run an action of [`is_heos_action`] on HEOS, for at most [`HEOS_COMMAND_LIMIT`] and not after
/// `deadline`. Nothing is sent when `deadline` is over.
pub async fn heos_run(
    heos: &heos::Link,
    action: &Action,
    deadline: Option<tokio::time::Instant>,
) -> Result<(), ServiceError> {
    let now = tokio::time::Instant::now();
    let limit = now + HEOS_COMMAND_LIMIT;
    let end = deadline.map_or(limit, |deadline| deadline.min(limit));
    if now >= end {
        return Err(ServiceError::Timeout);
    }
    let run = async {
        match action {
            Action::PlayPause => heos.play_pause().await,
            Action::Stop => heos.set_play_state(PlayState::Stop).await,
            Action::Next => heos.next().await,
            Action::Previous => heos.previous().await,
            Action::Repeat(repeat) => heos.set_repeat(*repeat).await,
            Action::Shuffle(shuffle) => heos.set_shuffle(*shuffle).await,
            _ => Err(ServiceError::NotSupported("not a HEOS action".into())),
        }
    };
    tokio::time::timeout_at(end, run)
        .await
        .map_err(|_| ServiceError::Timeout)?
}

/// The actions of [`is_heos_action`] go to HEOS while HEOS plays in the main zone on `heos`
/// ([`heos::Link::in_use`]). `None` for the other actions, and when HEOS is not used.
async fn heos_transport(
    heos: Option<&heos::Link>,
    avr: &Avr,
    action: &Action,
    deadline: Option<tokio::time::Instant>,
) -> Option<Result<(), ServiceError>> {
    if !is_heos_action(action) {
        return None;
    }
    let heos = heos.filter(|link| link.in_use(avr))?;
    Some(heos_run(heos, action, deadline).await)
}

/// Read a value of the state. The state is not copied, and the borrow ends before any wait. The
/// state is locked while `f` runs: keep it short and call no method of the receiver in it.
fn read<T>(avr: &Avr, f: impl FnOnce(&State) -> T) -> T {
    avr.with_state(f)
}

/// The main zone plays the HD Radio tuner.
fn on_hd_radio(avr: &Avr) -> bool {
    read(avr, |s| s.main_playing_kind() == Some(PlayingKind::HdRadio))
}

/// Run a simple command that does not toggle. The typed call of the library checks the state and
/// the range. A command without one is not supported: the text of the table is not sent.
async fn simple_run(avr: &Avr, entry: &simple_commands::Entry) -> Result<(), ServiceError> {
    // The text of a toggle has both values: it must go through `send_toggle`.
    debug_assert!(entry.toggle().is_none(), "{}", entry.name);
    let Some(run) = entry.typed() else {
        return Err(ServiceError::NotSupported(entry.name.into()));
    };
    run(avr).await?;
    Ok(())
}

/// Send the receiver steps of one volume command with `step`. An error after the first step is
/// logged and the result is `Ok`: with an error, the caller could send all steps again.
async fn volume_steps<F, E>(cfg: &DeviceConfig, mut step: impl FnMut() -> F) -> Result<(), E>
where
    F: Future<Output = Result<(), E>>,
    E: std::fmt::Display,
{
    step().await?;
    let steps = cfg.volume_step.receiver_steps();
    for sent in 1..steps {
        if let Err(e) = step().await {
            warn!(
                "[{}] volume step {} of {steps} failed: {e}",
                cfg.name,
                sent + 1
            );
            break;
        }
    }
    Ok(())
}

async fn action_run(
    target: &GatedAvr,
    heos: Option<&heos::Link>,
    cfg: &DeviceConfig,
    expected: &Expected,
    action: &Action,
    deadline: Option<tokio::time::Instant>,
) -> Result<(), ServiceError> {
    let avr: &Avr = target.avr();
    let zone = avr.zone(Zone::Main)?;
    if let Some(result) = heos_transport(heos, avr, action, deadline).await {
        return result;
    }
    if let Some(toggle) = action_toggle(action) {
        send_toggle(avr, None, toggle).await?;
        return Ok(());
    }
    match action {
        Action::On => zone.power_on().await?,
        Action::Off => zone.power_standby().await?,
        // Sent as a toggle above.
        Action::Toggle | Action::Menu => {}
        Action::PlayPause => {
            if read(avr, |s| s.device().now_playing.is_playing()) == Some(true) {
                send(avr, Command::Pause).await?;
            } else {
                send(avr, Command::Play).await?;
            }
        }
        Action::Stop => send(avr, Command::Stop).await?,
        Action::Next => zone.press(RemoteKey::NextTrack).await?,
        Action::Previous => zone.press(RemoteKey::PreviousTrack).await?,
        Action::Volume(volume) => {
            let scale = avr.info().ranges.zone(Zone::Main).volume;
            zone.set_volume(media_player::receiver_volume(*volume, scale))
                .await?;
        }
        // The receiver steps from its own volume, so the state is not needed.
        Action::VolumeUp => volume_steps(cfg, || zone.volume_up()).await?,
        Action::VolumeDown => volume_steps(cfg, || zone.volume_down()).await?,
        Action::MuteToggle => {
            let muted = expected
                .mute()
                .or_else(|| read(avr, |s| s.zone(Zone::Main).muted))
                .unwrap_or(false);
            zone.set_mute(!muted).await?;
            expected.set_mute(!muted);
        }
        Action::Mute(mute) => {
            zone.set_mute(*mute).await?;
            expected.set_mute(*mute);
        }
        Action::CursorUp => send(avr, Command::CursorUp).await?,
        Action::CursorDown => send(avr, Command::CursorDown).await?,
        Action::CursorLeft => send(avr, Command::CursorLeft).await?,
        Action::CursorRight => send(avr, Command::CursorRight).await?,
        Action::CursorEnter => send(avr, Command::CursorEnter).await?,
        Action::Back => send(avr, Command::Back).await?,
        Action::ContextMenu => send(avr, Command::Options).await?,
        Action::Info => send(avr, Command::Info).await?,
        Action::ChannelUp if on_hd_radio(avr) => avr.tuner().hd_preset_up().await?,
        Action::ChannelDown if on_hd_radio(avr) => avr.tuner().hd_preset_down().await?,
        Action::ChannelUp => avr.tuner().preset_up().await?,
        Action::ChannelDown => avr.tuner().preset_down().await?,
        Action::SelectSource(name) => {
            // The source is read from the state and used after the wait for the power on: it
            // needs a copy.
            let state = avr.snapshot();
            let view = command_view(&state, cfg);
            // A name that is not in the list sends nothing, also no power on.
            let source = select::find_source(&view, name)?;
            // The library refuses some sources, for example one with a control character in its
            // select text. The line is built here only as a check: a refused source sends
            // nothing, also no power on.
            Command::SelectSource(source)
                .write_line(avr.info().brand, Zone::Main, &mut String::with_capacity(32))
                .map_err(denon_marantz::Error::InvalidCommand)?;
            // The input switch works only if the receiver is on.
            zone.power_on().await?;
            zone.select_source(source).await?;
        }
        Action::Simple(entry) => simple_run(avr, entry).await?,
        Action::Raw(text) => {
            send(avr, Command::Raw(text)).await?;
            // The receiver does not send a new name by itself. The selects with names need telnet.
            // The read waits while a probe runs: the command does not wait for it.
            if cfg.use_telnet
                && let Some(names) =
                    discovery::Names::saved_by(discovery::ExtraReads::new(cfg), text)
            {
                let target = target.clone();
                tokio::spawn(async move { target.read_names(names).await });
            }
        }
        Action::SelectSoundMode(name) => {
            let state = avr.snapshot();
            let view = command_view(&state, cfg);
            select::select_option(avr, &view, SelectKind::SoundMode, name).await?;
        }
        Action::Repeat(_) | Action::Shuffle(_) => {
            return Err(ServiceError::Blocked(
                "repeat and shuffle work only while HEOS plays".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_store::VolumeStep;
    use select::Choices;

    /// The result of a volume command with this step, and the number of receiver steps that
    /// were tried. The receiver step number `fails` gives an error. 0: no step fails.
    async fn volume_steps_with(
        volume_step: VolumeStep,
        fails: u8,
    ) -> (Result<(), ServiceError>, u8) {
        let cfg = DeviceConfig {
            volume_step,
            ..crate::test_support::test_cfg()
        };
        let tried = std::cell::Cell::new(0);
        let result = volume_steps(&cfg, || {
            tried.set(tried.get() + 1);
            let failed = tried.get() == fails;
            async move {
                if failed {
                    Err(ServiceError::NotConnected)
                } else {
                    Ok(())
                }
            }
        })
        .await;
        (result, tried.get())
    }

    #[tokio::test]
    async fn only_an_error_of_the_first_volume_step_is_returned() {
        assert_eq!((Ok(()), 1), volume_steps_with(VolumeStep::Half, 0).await);
        assert_eq!((Ok(()), 2), volume_steps_with(VolumeStep::One, 0).await);
        // Nothing was sent: the caller can send the command again.
        assert_eq!(
            (Err(ServiceError::NotConnected), 1),
            volume_steps_with(VolumeStep::One, 1).await
        );
        // One step was sent: no error, so the command is not sent again.
        assert_eq!((Ok(()), 2), volume_steps_with(VolumeStep::One, 2).await);
    }

    fn choices(current: Option<&str>) -> Choices {
        Choices {
            options: vec!["a".into(), "b".into(), "c".into()],
            current: current.map(Into::into),
            numeric: false,
        }
    }

    #[test]
    fn the_option_of_a_select_command_is_text_or_a_number() {
        let bad = |text: &str| Err(ServiceError::BadRequest(text.into()));
        let option = |value: Value| option_param(value.as_object());
        assert_eq!(
            Ok("CD".to_owned()),
            option(serde_json::json!({ "option": "CD" }))
        );
        assert_eq!(
            Ok("2".to_owned()),
            option(serde_json::json!({ "option": 2 }))
        );
        assert_eq!(bad("Missing parameter: option"), option_param(None));
        assert_eq!(
            bad("Missing parameter: option"),
            option(serde_json::json!({}))
        );
        assert_eq!(
            bad("Invalid parameter: option"),
            option(serde_json::json!({ "option": true }))
        );
    }

    #[test]
    fn step_moves_in_the_list() {
        assert_eq!(Some("b".into()), step(&choices(Some("a")), true, false));
        assert_eq!(Some("a".into()), step(&choices(Some("b")), false, false));
        assert_eq!(Some("a".into()), step(&choices(None), true, false));
        assert_eq!(Some("c".into()), step(&choices(None), false, false));
    }

    #[test]
    fn step_stops_or_cycles_at_the_ends() {
        assert_eq!(None, step(&choices(Some("c")), true, false));
        assert_eq!(Some("a".into()), step(&choices(Some("c")), true, true));
        assert_eq!(None, step(&choices(Some("a")), false, false));
        assert_eq!(Some("c".into()), step(&choices(Some("a")), false, true));
    }

    /// The Eco mode select has On first and Off last.
    #[tokio::test]
    async fn a_step_past_the_end_without_cycle_sends_nothing() {
        use denon_marantz::proto::telnet::Message;
        let fake = crate::test_support::Fake::start(true).await;
        let avr = fake.avr().await;
        let cfg = crate::test_support::test_cfg();
        let known = fake.commands().len();
        for (line, cmd) in [("ECOOFF", "select_next"), ("ECOON", "select_previous")] {
            let mut state = State::new(true);
            for line in ["PWON", line] {
                state.apply_message(&Message::parse(line).expect("message"));
            }
            let view = command_view(&state, &cfg);
            let result = select_command(&avr, &view, SelectKind::EcoMode, cmd, None).await;
            assert_eq!(
                Err(ServiceError::Blocked("no option to select".into())),
                result,
                "{line} {cmd}"
            );
        }
        assert_eq!(known, fake.commands().len());
    }

    #[test]
    fn only_commands_that_do_not_read_the_state_run_before_the_start_ends() {
        let cfg = |heos: bool| -> DeviceConfig {
            serde_json::from_value(serde_json::json!({
                "id": "A", "name": "C", "address": "h",
                "comm_api_version": if heos { "0301" } else { "0300" }
            }))
            .expect("json")
        };
        let without_state = |cfg: &DeviceConfig, kind, cmd: &str| {
            Job::single(EntityCommand::new(kind, cmd.into(), None)).without_state(cfg)
        };
        let media = |cmd: &str, heos: bool| without_state(&cfg(heos), EntityKind::MediaPlayer, cmd);
        for cmd in ["on", "off", "volume_up", "mute", "cursor_up", "MVUP"] {
            assert!(media(cmd, true), "{cmd}");
        }
        for cmd in [
            "toggle",
            "play_pause",
            "mute_toggle",
            "menu",
            "DIMMER_BRIGHT",
            "channel_up",
            "channel_down",
        ] {
            assert!(!media(cmd, false), "{cmd}");
        }
        // Next goes to HEOS while it plays: that is in the state.
        assert!(media("next", false));
        assert!(!media("next", true));
        let select = EntityKind::Select(SelectKind::InputSource);
        assert!(!without_state(&cfg(false), select, "select_option"));
    }

    #[test]
    fn a_command_that_is_not_valid_gives_no_job() {
        let invalid = |kind, cmd: &str| match Job::parse(EntityCommand::new(kind, cmd.into(), None))
        {
            Parsed::Invalid(e, msg) => {
                assert_eq!(cmd, msg.cmd_id);
                e
            }
            other => panic!("{cmd}: {other:?}"),
        };
        // The volume and the command to send are missing.
        for (kind, cmd) in [
            (EntityKind::MediaPlayer, "volume"),
            (EntityKind::Remote, "volume"),
            (EntityKind::Remote, "send_cmd"),
        ] {
            let e = invalid(kind, cmd);
            assert!(matches!(e, ServiceError::BadRequest(_)), "{cmd}: {e:?}");
        }
        let sensor = EntityKind::Sensor(crate::entities::SensorKind::SleepTimer);
        assert_eq!(
            ServiceError::NotSupported(r#""on""#.into()),
            invalid(sensor, "on")
        );
    }

    #[test]
    fn expected_values_expire() {
        let expected = Expected::default();
        assert_eq!(None, expected.mute());
        expected.set_mute(true);
        assert_eq!(Some(true), expected.mute());
        expected.clear();
        assert_eq!(None, expected.mute());
        *expected.mute.lock().expect("lock") = Instant::now()
            .checked_sub(EXPECTED_MAX_AGE * 2)
            .map(|at| (at, true));
        assert_eq!(None, expected.mute());
    }
}
