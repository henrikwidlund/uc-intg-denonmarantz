// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Run entity commands on a receiver.

use crate::config_store::DeviceConfig;
use crate::device::discovery::{self, GatedAvr};
use crate::device::{Command as EntityCommand, heos};
use crate::entities::command::DeviceOp;
use crate::entities::media_player::{self, Action};
use crate::entities::select::SelectOp;
use crate::entities::{
    EntityKind, SelectKind, View, is_off, number, remote, select, simple_commands, speakers, switch,
};
use crate::errors::{BlockReason, ServiceError};
use denon_marantz::heos::PlayState;
use denon_marantz::proto::telnet::{
    changes_speaker_setting, selects_dirac_slot, selects_main_source, selects_speaker_preset,
    turns_main_zone_on,
};
use denon_marantz::proto::{PlayingKind, Power};
use denon_marantz::{Avr, Command, RemoteKey, State, Toggle, Zone};
use log::warn;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::{Instant, sleep, sleep_until};

/// A mute value from a command is used for the next toggle for this long.
const EXPECTED_MAX_AGE: Duration = Duration::from_secs(3);

/// What the last commands left: the mute value that they set, and the mark of the Dirac Live
/// filter. The library toggles read the state of the receiver, and a run of steps keeps its own
/// values (see [`run_steps`]).
#[derive(Debug, Default)]
pub struct Expected {
    mute: Mutex<Option<(Instant, bool)>>,
    /// Set around a command that selects a speaker preset or a Dirac Live filter slot, and
    /// after the start around a command that can turn the main zone on (see
    /// [`Self::mark_around`], [`Self::mark_select`] and [`Self::mark_main_on`]), and by the
    /// actor: for a reported speaker preset change, lost changes, a telnet link that goes down
    /// and a main zone power on after the start.
    pub filter: speakers::FilterMark,
    /// The start of the connection has ended, see [`Self::start_ended`].
    started: AtomicBool,
    /// Called after a command has set the filter mark, see [`Self::tell_marks`].
    told: Told,
}

/// The function of [`Expected::tell_marks`].
#[derive(Default)]
struct Told(OnceLock<Box<dyn Fn() + Send + Sync>>);

impl std::fmt::Debug for Told {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.get().is_some() {
            "Told(set)"
        } else {
            "Told(not set)"
        })
    }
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

    /// Forget the values, for example after a new connect. The start of the connection has not
    /// ended.
    pub fn clear(&self) {
        if let Ok(mut guard) = self.mute.lock() {
            *guard = None;
        }
        self.filter.clear();
        self.started.store(false, Ordering::Relaxed);
    }

    /// The start of the connection has ended: the filter of the state can be from before a
    /// standby. A command that can turn the main zone on sets the filter mark from here on.
    /// During the start it sets none: the start reads the filter itself.
    pub fn start_ended(&self) {
        self.started.store(true, Ordering::Relaxed);
    }

    /// Call `tell` each time a command has set the filter mark, after its send has ended. Every
    /// command sets the mark with a [`Marked`] value: an action with [`Self::mark_around`], a
    /// command of the select entity with [`Self::mark_select`] or [`Self::mark_main_on`]. The
    /// actor plans its filter read there, so the read does not wait for the end of a run of
    /// steps, and a send that ends after its command was answered with a timeout gets a read
    /// too. Only the first call of this function counts.
    pub fn tell_marks(&self, tell: impl Fn() + Send + Sync + 'static) {
        let _ = self.told.0.set(Box::new(tell));
    }

    /// Set the filter mark around the send of `action` if the filter of the state can be old
    /// after it, see [`action_marks_filter`] and [`speakers::FilterMark::around`]. Every send of
    /// an action takes this value first and keeps it until the send has ended. When the value
    /// is dropped, the mark is set again and the function of [`Self::tell_marks`] is called.
    #[must_use = "the mark is set again when the value is dropped: keep it until the send ends"]
    fn mark_around(&self, action: &Action) -> Option<Marked<'_>> {
        action_marks_filter(action, self.started.load(Ordering::Relaxed))
            .then(|| self.mark_select())
    }

    /// Set the filter mark around a send that selects a speaker preset or a Dirac Live filter
    /// slot, see [`speakers::FilterMark::around`]. Keep the value until the send has ended. When
    /// it is dropped, the mark is set again and the function of [`Self::tell_marks`] is called.
    #[must_use = "the mark is set again when the value is dropped: keep it until the send ends"]
    pub fn mark_select(&self) -> Marked<'_> {
        Marked {
            around: Some(self.filter.around()),
            told: &self.told,
        }
    }

    /// As [`Self::mark_select`], around a send that can turn the main zone on, for example a
    /// source select. `None` until the start of the connection has ended: the start reads the
    /// filter itself, see [`Self::start_ended`].
    #[must_use = "the mark is set again when the value is dropped: keep it until the send ends"]
    pub fn mark_main_on(&self) -> Option<Marked<'_>> {
        self.started
            .load(Ordering::Relaxed)
            .then(|| self.mark_select())
    }
}

/// A filter mark that is set around a send, see [`Expected::mark_select`]. The value of
/// [`Expected::mark_around`], [`Expected::mark_select`] and [`Expected::mark_main_on`].
pub struct Marked<'a> {
    around: Option<speakers::Around<'a>>,
    told: &'a Told,
}

impl Drop for Marked<'_> {
    fn drop(&mut self) {
        // The mark is set first: the filter query that follows the call is written after it.
        self.around = None;
        if let Some(tell) = self.told.0.get() {
            tell();
        }
    }
}

/// Run the steps of a remote command one after the other: the whole list of actions, `repeat`
/// times (`[A, B]` twice is `A B A B`). The lock is taken for each step only, so that other
/// commands, for example the volume buttons, do not wait for a long run. The run ends before the
/// next step when a stop comes, also while it waits for the delay or the lock. `Ok(Some(n))`:
/// the run stopped after `n` steps. `Ok(None)`: all steps were sent.
///
/// Until the first step has the lock, a stop is a new value of `stop` or the drop of its
/// sender. From then on, a stop is a new value of `sends`, which the run subscribes to at that
/// point. A new value of `sends` while the first step waits for the lock does not stop the run.
///
/// A step that sets the filter mark tells the actor when its send has ended, see
/// [`Expected::mark_around`]. A later step that changes a speaker setting is sent only after the
/// receiver has answered the filter query that follows, so it needs a delay that is long enough.
/// Without that, it is refused, and the run ends there.
pub async fn run_steps(
    target: &GatedAvr,
    heos: Option<&heos::Link>,
    cfg: &DeviceConfig,
    expected: &Expected,
    run: &remote::RemoteRun,
    lock: &tokio::sync::Mutex<()>,
    (mut stop, sends): (watch::Receiver<()>, &watch::Sender<()>),
) -> Result<Option<u64>, ServiceError> {
    let avr: &Avr = target.avr();
    let mut sent: u64 = 0;
    let mut waits = true;
    let mut values = RunValues::default();
    for _ in 0..run.repeat {
        for action in &run.actions {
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
            if waits {
                waits = false;
                // Subscribed before the check: a stop that gives both channels a new value is
                // seen in one of them.
                let waited = std::mem::replace(&mut stop, sends.subscribe());
                if waited.has_changed().unwrap_or(true) {
                    return Ok(Some(sent));
                }
            }
            if let Some(toggle) = action_toggle(action) {
                let state = values.state(avr);
                let _mark = expected.mark_around(action);
                let command =
                    send_toggle(avr, cfg, expected, state.as_ref(), action, toggle).await?;
                values.note(toggle, command);
            } else if let Some(command) = power_command(action) {
                let _mark = expected.mark_around(action);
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

/// Send `action` again and again while its button is held: the repeat of a hold, see
/// [`remote::RemoteRun::hold_pace`], at the pace of [`repeat_pace`]. See [`repeat_hold`].
pub async fn repeat_action(
    target: &GatedAvr,
    cfg: &DeviceConfig,
    expected: &Expected,
    (action, pace): (&Action, Duration),
    last: Instant,
    lock: &tokio::sync::Mutex<()>,
    stop: impl Future<Output = ()>,
) -> Result<u64, ServiceError> {
    // The actions that repeat are volume, level and cursor steps: none of them is a HEOS
    // transport action (`is_heos_action`), so no HEOS link is needed.
    let send = || action_run(target, None, cfg, expected, action, None);
    repeat_hold(send, repeat_pace(cfg, action, pace), last, lock, stop).await
}

/// The time between the repeats of a held `action` with the `pace` of its hold. A volume step
/// sends one receiver step per 0.5 dB (see `volume_steps`): its pace is per receiver step, so
/// the receiver gets on average one receiver step per `pace`. The steps of one command go back
/// to back. Other actions send one receiver command.
pub fn repeat_pace(cfg: &DeviceConfig, action: &Action, pace: Duration) -> Duration {
    match action {
        Action::VolumeUp | Action::VolumeDown => pace * u32::from(cfg.volume_step.receiver_steps()),
        _ => pace,
    }
}

/// Call `send` again and again. `last` is the start of the send before the first call. Each call
/// starts `pace` after the start of the one before, and only after that one has ended, so at
/// most one send is in flight. The lock is taken for each call only. The repeat ends before the
/// next call when `stop` ends, also while it waits for the time or the lock, and after the first
/// call that fails. A call that runs is not cut. Returns the number of calls.
pub async fn repeat_hold<F>(
    mut send: impl FnMut() -> F,
    pace: Duration,
    mut last: Instant,
    lock: &tokio::sync::Mutex<()>,
    stop: impl Future<Output = ()>,
) -> Result<u64, ServiceError>
where
    F: Future<Output = Result<(), ServiceError>>,
{
    let mut stop = std::pin::pin!(stop);
    let mut count: u64 = 0;
    loop {
        // `stop` is not polled again after it ended: the repeat returns at once.
        tokio::select! {
            biased;
            () = &mut stop => return Ok(count),
            () = sleep_until(last + pace) => {}
        }
        let _guard = tokio::select! {
            biased;
            () = &mut stop => return Ok(count),
            guard = lock.lock() => guard,
        };
        last = Instant::now();
        send().await?;
        count += 1;
    }
}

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

/// The power command of an action for the main zone. A run sends it and keeps it, see
/// [`RunValues`].
const fn power_command(action: &Action) -> Option<Command<'static>> {
    match action {
        Action::On => Some(Command::PowerOn),
        Action::Off => Some(Command::PowerStandby),
        _ => None,
    }
}

/// Send the other value of the toggle of `action`: of `state` if given, else of the state of the
/// receiver. An unknown value is an error, and nothing is sent. The library opens the setup menu
/// while its state is not known. A toggle of a speaker setting goes through [`checked_toggle`].
async fn send_toggle(
    avr: &Avr,
    cfg: &DeviceConfig,
    expected: &Expected,
    state: Option<&State>,
    action: &Action,
    toggle: Toggle,
) -> Result<Command<'static>, ServiceError> {
    if matches!(action, Action::Simple(entry) if entry.changes_speakers()) {
        let rule = speakers::rule(cfg, avr, &expected.filter);
        let check = |state: &State| checked_toggle(rule, state, toggle);
        let command = state.map_or_else(|| avr.with_state(check), check)?;
        avr.send(toggle.zone(), command).await?;
        return Ok(command);
    }
    Ok(match state {
        Some(state) => avr.toggle_from(state, toggle).await,
        None => avr.toggle(toggle).await,
    }?)
}

/// The command that sends the other value of a toggle of a speaker setting than the one in
/// `state`. A command that changes a speaker setting, and a toggle of an unknown value, must pass
/// [`speakers::check`] with the same `state`: a value that changes between the check and the
/// command cannot get past the check. Subwoofer on passes without it. `rule`: see
/// [`speakers::rule`].
fn checked_toggle(
    rule: speakers::Rule,
    state: &State,
    toggle: Toggle,
) -> Result<Command<'static>, ServiceError> {
    let Some(command) = toggle.command(state) else {
        speakers::check(rule, state)?;
        return Err(denon_marantz::Error::ToggleStateUnknown(toggle).into());
    };
    if command.changes_speaker_setting() {
        speakers::check(rule, state)?;
    }
    Ok(command)
}

/// An entity command for [`run`].
#[derive(Debug)]
pub struct Job {
    msg: EntityCommand,
}

/// The result of [`Job::sort`].
#[derive(Debug)]
pub enum Sorted {
    /// A command for [`run`].
    Single(Job),
    /// A remote command with more than one step, for [`run_steps`]. The run is taken out of the
    /// command: the command keeps the name and the deadline.
    Steps(remote::RemoteRun, EntityCommand),
    /// An operation of another entity kind than the command.
    Mismatch(ServiceError, EntityCommand),
}

impl Job {
    /// Sort an entity command by how it runs.
    pub fn sort(mut msg: EntityCommand) -> Sorted {
        let fits = match (msg.kind, &mut msg.op) {
            (EntityKind::MediaPlayer, DeviceOp::Run(run)) => run.steps() == 1,
            (EntityKind::Remote, DeviceOp::Run(run)) => {
                if run.steps() > 1 {
                    let run = std::mem::take(run);
                    return Sorted::Steps(run, msg);
                }
                true
            }
            (EntityKind::Select(_), DeviceOp::Select(_))
            | (EntityKind::Switch(_), DeviceOp::Switch(_))
            | (EntityKind::Number(_), DeviceOp::Number(_)) => true,
            _ => false,
        };
        if !fits {
            return Sorted::Mismatch(mismatch(msg.kind), msg);
        }
        Sorted::Single(Self { msg })
    }

    /// The job of a command for [`run`]. For tests.
    #[cfg(test)]
    pub(crate) fn single(msg: EntityCommand) -> Self {
        match Self::sort(msg) {
            Sorted::Single(job) => job,
            other => panic!("not a command for `run`: {other:?}"),
        }
    }

    /// The entity command.
    pub const fn msg(&self) -> &EntityCommand {
        &self.msg
    }

    /// The action and the pace of a command that repeats while its button is held, see
    /// [`remote::RemoteRun::hold_pace`].
    pub fn hold_repeat(&self) -> Option<(&Action, Duration)> {
        match &self.msg.op {
            DeviceOp::Run(run) => Some((run.actions.last()?, run.hold_pace?.time())),
            _ => None,
        }
    }

    /// The action of a media player command, or of a remote command with one step.
    pub fn action(&self) -> Option<&Action> {
        match &self.msg.op {
            DeviceOp::Run(run) => run.actions.first(),
            _ => None,
        }
    }

    /// The command does not read the state, so it can run before the start has read it. Next,
    /// previous and stop read it on a receiver that can have HEOS: they go to HEOS while it plays.
    /// The text of `send_cmd` reads only the Dirac Live filter, and only for a speaker setting: it
    /// is not sent while the filter is not known.
    pub fn without_state(&self, cfg: &DeviceConfig) -> bool {
        self.action()
            .is_some_and(|action| action_without_state(cfg, action))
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
    match (msg.kind, &msg.op) {
        (EntityKind::MediaPlayer | EntityKind::Remote, DeviceOp::Run(_)) => match job.action() {
            Some(action) => {
                action_run(target, heos, cfg, expected, action, Some(msg.deadline)).await
            }
            None => Ok(()),
        },
        (EntityKind::Select(select_kind), DeviceOp::Select(op)) => {
            let state = avr.snapshot();
            let view = command_view(&state, cfg);
            // The receiver ignores most settings while it is off.
            if is_off(&view) && select_kind != SelectKind::InputSource {
                return Ok(());
            }
            select_command(avr, &view, expected, select_kind, op).await
        }
        (EntityKind::Switch(switch_kind), DeviceOp::Switch(op)) => {
            // The receiver ignores most settings while it is off.
            if receiver_off(avr) {
                return Ok(());
            }
            switch::command(avr, cfg, &expected.filter, switch_kind, *op).await
        }
        (EntityKind::Number(number_kind), DeviceOp::Number(op)) => {
            if receiver_off(avr) {
                return Ok(());
            }
            number::command(avr, cfg, &expected.filter, number_kind, *op).await
        }
        // `Job::sort` gives no job for an operation of another entity.
        _ => Err(mismatch(msg.kind)),
    }
}

/// The error for an operation of another entity kind than its command.
fn mismatch(kind: EntityKind) -> ServiceError {
    ServiceError::InternalServerError(format!("The operation does not fit the {kind:?} entity"))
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
    expected: &Expected,
    kind: SelectKind,
    op: &SelectOp,
) -> Result<(), ServiceError> {
    let choices = || select::choices(view, kind);
    let option = match op {
        SelectOp::Option(option) => {
            return select::select_option(avr, view, expected, kind, option).await;
        }
        SelectOp::First => choices().options.first().cloned().ok_or_else(no_option)?,
        SelectOp::Last => choices().options.last().cloned().ok_or_else(no_option)?,
        SelectOp::Next { cycle } => step(&choices(), true, *cycle).ok_or_else(no_option)?,
        SelectOp::Previous { cycle } => step(&choices(), false, *cycle).ok_or_else(no_option)?,
    };
    select::select_option(avr, view, expected, kind, &option).await
}

/// The error of a select command that finds no option to select: the list is empty, or a step
/// without `cycle` is at the end of the list. The answer is OK, see `ServiceError::answers_ok`.
const fn no_option() -> ServiceError {
    ServiceError::Blocked(BlockReason::State("No option to select"))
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
pub(crate) const fn command_view<'a>(state: &'a State, cfg: &'a DeviceConfig) -> View<'a> {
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
    deadline: Option<Instant>,
) -> Result<(), ServiceError> {
    let now = Instant::now();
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
            _ => Err(ServiceError::NotSupported("Not a HEOS action".into())),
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
    deadline: Option<Instant>,
) -> Option<Result<(), ServiceError>> {
    if !is_heos_action(action) {
        return None;
    }
    let heos = heos.filter(|link| link.in_use(avr))?;
    Some(heos_run(heos, action, deadline).await)
}

/// The main zone plays the HD Radio tuner.
fn on_hd_radio(avr: &Avr) -> bool {
    // The state is not copied, and the borrow ends before any wait. The state is locked while
    // the closure runs: keep it short and call no method of the receiver in it.
    avr.with_state(|s| s.main_playing_kind() == Some(PlayingKind::HdRadio))
}

/// Run a simple command that does not toggle. The typed call of the library checks the state and
/// the range. A command without one is not supported: the text of the table is not sent.
/// A command that changes a speaker setting must pass [`speakers::allowed`].
async fn simple_run(
    avr: &Avr,
    cfg: &DeviceConfig,
    mark: &speakers::FilterMark,
    entry: &simple_commands::Entry,
) -> Result<(), ServiceError> {
    // The text of a toggle has both values: it must go through `send_toggle`.
    debug_assert!(entry.toggle().is_none(), "{}", entry.name);
    let Some(run) = entry.typed() else {
        return Err(ServiceError::NotSupported(entry.name.into()));
    };
    if entry.changes_speakers() {
        speakers::allowed(avr, cfg, mark)?;
    }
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

/// The filter of the state can be old after the command of `action`. The command selects a
/// speaker preset or a Dirac Live filter slot: the library tells which text does
/// (`selects_speaker_preset`, `selects_dirac_slot`). Or the start of the connection has ended
/// (`started`) and the command can turn the main zone on: power on, the power toggle, a source
/// select, and text that turns the main zone on or selects its source. The library tells which
/// text does (`turns_main_zone_on`, `selects_main_source`). These count also when the zone is on.
/// A command for zone 2 or zone 3 does not count.
fn action_marks_filter(action: &Action, started: bool) -> bool {
    let selects = |text| selects_speaker_preset(text) || selects_dirac_slot(text);
    let main_on = |text| turns_main_zone_on(text) || selects_main_source(text);
    match action {
        Action::On | Action::Toggle | Action::SelectSource(_) => started,
        Action::Simple(entry) => {
            let text = entry.text(true);
            selects(text) || (started && (entry.toggle() == Some(MAIN_POWER) || main_on(text)))
        }
        Action::Raw(text) => selects(text) || (started && main_on(text)),
        _ => false,
    }
}

/// Run one action. The filter mark of `expected` is set around an action of
/// [`action_marks_filter`], see [`Expected::mark_around`]. The actor is told and reads the filter
/// after the command.
async fn action_run(
    target: &GatedAvr,
    heos: Option<&heos::Link>,
    cfg: &DeviceConfig,
    expected: &Expected,
    action: &Action,
    deadline: Option<Instant>,
) -> Result<(), ServiceError> {
    let _mark = expected.mark_around(action);
    let avr: &Avr = target.avr();
    let zone = avr.zone(Zone::Main)?;
    if let Some(result) = heos_transport(heos, avr, action, deadline).await {
        return result;
    }
    if let Some(toggle) = action_toggle(action) {
        send_toggle(avr, cfg, expected, None, action, toggle).await?;
        return Ok(());
    }
    match action {
        Action::On => zone.power_on().await?,
        Action::Off => zone.power_standby().await?,
        // Sent as a toggle above.
        Action::Toggle | Action::Menu => {}
        Action::PlayPause => {
            if avr.with_state(|s| s.device().now_playing.is_playing()) == Some(true) {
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
                .or_else(|| avr.with_state(|s| s.zone(Zone::Main).muted))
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
        Action::Simple(entry) => simple_run(avr, cfg, &expected.filter, entry).await?,
        Action::Raw(text) => {
            if changes_speaker_setting(text) {
                speakers::allowed(avr, cfg, &expected.filter)?;
            }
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
            select::select_option(avr, &view, expected, SelectKind::SoundMode, name).await?;
        }
        Action::Repeat(_) | Action::Shuffle(_) => {
            return Err(ServiceError::Blocked(BlockReason::State(
                "Repeat and shuffle work only while HEOS plays",
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_store::VolumeStep;
    use crate::entities::SwitchKind;
    use select::Choices;
    use serde_json::Map;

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

    /// The stop of a repeat: the next value of `stop`, or the drop of its sender.
    async fn changed(mut stop: watch::Receiver<()>) {
        let _ = stop.changed().await;
    }

    /// The start times of the sends of [`repeat_hold`], from `first`, the start of the send
    /// before. Each send takes `took`, and the send number `fails` fails (0: none). The repeat is
    /// stopped at the start of the send number `stop_at`. Returns the result and the times after
    /// `first`.
    async fn repeat_times(
        took: Duration,
        fails: usize,
        stop_at: usize,
    ) -> (Result<u64, ServiceError>, Vec<Duration>) {
        let (stop_tx, stop) = watch::channel(());
        let lock = tokio::sync::Mutex::new(());
        let first = Instant::now();
        let starts = std::cell::RefCell::new(Vec::new());
        let send = || {
            let mut starts = starts.borrow_mut();
            starts.push(first.elapsed());
            let n = starts.len();
            if n == stop_at {
                stop_tx.send_replace(());
            }
            async move {
                // Fake delay: the time that one send takes.
                sleep(took).await;
                if n == fails {
                    Err(ServiceError::NotConnected)
                } else {
                    Ok(())
                }
            }
        };
        let result = repeat_hold(
            send,
            Duration::from_millis(100),
            first,
            &lock,
            changed(stop),
        )
        .await;
        (result, starts.into_inner())
    }

    /// The repeat of a hold sends at its pace from the start of the send before. A send that takes
    /// longer than the pace is not overtaken: the next one starts when it ends.
    #[tokio::test(start_paused = true)]
    async fn a_hold_repeats_at_its_pace_with_one_send_at_a_time() {
        let ms = Duration::from_millis;
        let (result, starts) = repeat_times(ms(10), 0, 4).await;
        // The stop came during the fourth send: it ends, and no fifth one starts.
        assert_eq!(Ok(4), result);
        assert_eq!(vec![ms(100), ms(200), ms(300), ms(400)], starts);
        let (result, starts) = repeat_times(ms(250), 0, 3).await;
        assert_eq!(Ok(3), result);
        assert_eq!(vec![ms(100), ms(350), ms(600)], starts);
        // A failed send ends the repeat.
        let (result, starts) = repeat_times(ms(10), 2, 0).await;
        assert_eq!(Err(ServiceError::NotConnected), result);
        assert_eq!(2, starts.len());
    }

    /// A held volume button keeps the pace per receiver step: with a volume step of 1 dB each
    /// repeat sends two receiver steps, so the repeats are twice the pace apart. Other actions keep
    /// the pace of their hold.
    #[tokio::test(start_paused = true)]
    async fn a_held_volume_button_keeps_the_pace_per_receiver_step() {
        let ms = Duration::from_millis;
        let level = remote::HOLD_LEVEL_PACE;
        let bass = Action::Simple(simple_commands::get("BASS_UP").expect("entry"));
        for (volume_step, between, steps) in [
            (VolumeStep::Half, 100, vec![100, 200, 300]),
            (VolumeStep::One, 200, vec![200, 200, 400, 400, 600, 600]),
        ] {
            let cfg = DeviceConfig {
                volume_step,
                ..crate::test_support::test_cfg()
            };
            for action in [Action::VolumeUp, Action::VolumeDown] {
                assert_eq!(ms(between), repeat_pace(&cfg, &action, level), "{action:?}");
            }
            assert_eq!(level, repeat_pace(&cfg, &bass, level));
            let cursor = remote::HOLD_CURSOR_PACE;
            assert_eq!(cursor, repeat_pace(&cfg, &Action::CursorUp, cursor));
            // The receiver steps of three repeats, as a volume command sends them.
            let (stop_tx, stop) = watch::channel(());
            let lock = tokio::sync::Mutex::new(());
            let first = Instant::now();
            let times = std::cell::RefCell::new(Vec::new());
            let receiver_step = || {
                let mut times = times.borrow_mut();
                times.push(first.elapsed().as_millis());
                if times.len() == steps.len() {
                    stop_tx.send_replace(());
                }
                std::future::ready(Ok::<(), ServiceError>(()))
            };
            let command = || volume_steps(&cfg, receiver_step);
            let pace = repeat_pace(&cfg, &Action::VolumeUp, level);
            let result = repeat_hold(command, pace, first, &lock, changed(stop)).await;
            assert_eq!(Ok(3), result, "{volume_step:?}");
            assert_eq!(steps, times.into_inner(), "{volume_step:?}");
        }
    }

    /// A stop ends the repeat while it waits for its time or for the lock: nothing more is sent.
    #[tokio::test(start_paused = true)]
    async fn a_stop_ends_the_wait_of_a_hold() {
        let lock = tokio::sync::Mutex::new(());
        for hold_lock in [false, true] {
            let (stop_tx, stop) = watch::channel(());
            let _held = hold_lock.then(|| lock.try_lock().expect("free"));
            let sends = std::cell::Cell::new(0);
            let send = || {
                sends.set(sends.get() + 1);
                async { Ok(()) }
            };
            let pace = Duration::from_millis(100);
            let repeat = repeat_hold(send, pace, Instant::now(), &lock, changed(stop));
            let end = async {
                // Part of the time check: the stop comes before the time of the first send, or
                // after it while the lock is held.
                let at = if hold_lock { 150 } else { 50 };
                sleep(Duration::from_millis(at)).await;
                stop_tx.send_replace(());
            };
            // A repeat that does not see the stop waits for the lock forever.
            let both = async { tokio::join!(repeat, end) };
            let (result, ()) = tokio::time::timeout(crate::test_support::WAIT_LIMIT, both)
                .await
                .expect("the stop ends the repeat");
            assert_eq!(Ok(0), result, "lock held: {hold_lock}");
            assert_eq!(0, sends.get(), "lock held: {hold_lock}");
        }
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
        }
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
        for (line, op) in [
            ("ECOOFF", SelectOp::Next { cycle: false }),
            ("ECOON", SelectOp::Previous { cycle: false }),
        ] {
            let mut state = State::new(true);
            for line in ["PWON", line] {
                state.apply_message(&Message::parse(line).expect("message"));
            }
            let view = command_view(&state, &cfg);
            let expected = Expected::default();
            let result = select_command(&avr, &view, &expected, SelectKind::EcoMode, &op).await;
            assert_eq!(
                Err(ServiceError::Blocked(BlockReason::State(
                    "No option to select"
                ))),
                result,
                "{line} {op:?}"
            );
        }
        assert_eq!(known, fake.commands().len());
    }

    /// The actions that set the filter mark: a speaker preset and a filter slot select always,
    /// and a command that can turn the main zone on only after the start.
    #[test]
    fn the_actions_that_make_the_filter_of_the_state_old_are_found() {
        let simple = |name: &str| Action::Simple(simple_commands::get(name).expect("entry"));
        let raw = |text: &str| Action::Raw(text.into());
        for action in [
            simple("SPEAKER_PRESET_2"),
            simple("SPEAKER_PRESET_TOGGLE"),
            simple("DIRAC_LIVE_FILTER_SLOT1"),
            raw("SPPR 2"),
            raw("psdirac 3"),
            // Only the bare query of the speaker preset is a query.
            raw("SPPR 2?"),
            raw("SP PR 1"),
            raw("SPPR ??"),
            raw("SPPR"),
            raw("PSDIRAC 1?"),
        ] {
            for started in [false, true] {
                assert!(action_marks_filter(&action, started), "{action:?}");
            }
        }
        for action in [
            Action::On,
            Action::Toggle,
            Action::SelectSource("TV".into()),
            raw("ZMON"),
            raw("PWON"),
            raw(" zm on "),
            // A source select of the main zone can turn the zone on.
            simple("INPUT_TV"),
            raw("SITV"),
            raw(" si cd "),
            raw("SITV?"),
            raw("SI"),
        ] {
            assert!(action_marks_filter(&action, true), "{action:?}");
            assert!(!action_marks_filter(&action, false), "{action:?}");
        }
        for action in [
            Action::Off,
            Action::VolumeUp,
            Action::Mute(false),
            Action::Menu,
            Action::PlayPause,
            Action::SelectSoundMode("STEREO".into()),
            simple("DIRAC_LIVE_FILTER_OFF"),
            simple("SUBWOOFER_OFF"),
            simple("QUICK_SELECT_1"),
            raw("ZMOFF"),
            raw("PWSTANDBY"),
            raw("PW?"),
            raw("ZM?"),
            raw("Z2ON"),
            raw("Z3ON"),
            raw("Z2OFF"),
            raw("Z2?"),
            raw("SPPR ?"),
            raw(" sppr? "),
            raw("PSDIRAC OFF"),
            raw("PSDIRAC ?"),
            raw("SI?"),
            raw(" si ? "),
            raw("Z2TV"),
            raw("SVTV"),
        ] {
            for started in [false, true] {
                assert!(!action_marks_filter(&action, started), "{action:?}");
            }
        }
        // The value of `Expected`: no mark for a power on until the start has ended, and none
        // after `clear`.
        let expected = Expected::default();
        // The actor is told once for each command that sets the mark, after its send.
        let told = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = std::sync::Arc::clone(&told);
        expected.tell_marks(move || {
            count.fetch_add(1, Ordering::Relaxed);
        });
        let told = || told.load(Ordering::Relaxed);
        drop(expected.mark_around(&Action::On));
        assert!(!expected.filter.is_set());
        assert_eq!(0, told());
        expected.start_ended();
        let around = expected.mark_around(&Action::On);
        assert!(expected.filter.is_set());
        assert_eq!(0, told());
        // A filter query from during the send does not take the mark away.
        let asked = expected.filter.asked();
        drop(around);
        assert_eq!(1, told());
        expected.filter.answered(asked);
        assert!(expected.filter.is_set());
        expected.clear();
        assert!(!expected.filter.is_set());
        drop(expected.mark_around(&Action::On));
        assert!(!expected.filter.is_set());
        assert_eq!(1, told());
        drop(expected.mark_around(&raw("SPPR 2")));
        assert!(expected.filter.is_set());
        assert_eq!(2, told());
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
            let params = Some(Map::from_iter([("option".into(), "CD".into())]));
            Job::single(EntityCommand::api(kind, cmd, params)).without_state(cfg)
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
    fn an_operation_of_another_entity_gives_no_job() {
        let switch = EntityCommand::api(EntityKind::Switch(SwitchKind::DynamicEq), "on", None);
        for kind in [EntityKind::MediaPlayer, EntityKind::Remote] {
            let msg = EntityCommand {
                kind,
                ..switch.clone()
            };
            assert!(
                matches!(
                    Job::sort(msg),
                    Sorted::Mismatch(ServiceError::InternalServerError(_), _)
                ),
                "{kind:?}"
            );
        }
        let two = remote::RemoteRun {
            actions: vec![Action::On, Action::Off],
            repeat: 1,
            delay: Duration::ZERO,
            hold_pace: None,
        };
        let player = EntityCommand {
            kind: EntityKind::MediaPlayer,
            op: DeviceOp::Run(two.clone()),
            ..switch.clone()
        };
        assert!(matches!(Job::sort(player), Sorted::Mismatch(..)));
        let remote = EntityCommand {
            kind: EntityKind::Remote,
            op: DeviceOp::Run(two),
            ..switch
        };
        match Job::sort(remote) {
            Sorted::Steps(run, msg) => {
                assert_eq!(2, run.steps());
                assert!(matches!(&msg.op, DeviceOp::Run(run) if run.actions.is_empty()));
            }
            other => panic!("{other:?}"),
        }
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
