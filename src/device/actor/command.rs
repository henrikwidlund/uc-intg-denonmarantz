// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Commands and remote runs: wait, send and send again.

use super::ctx::Ctx;
use super::state::pause_change;
use super::{Connecting, DenonActor, OwnAddr};
use crate::config_store::DeviceConfig;
use crate::device::commands::{self, Expected};
use crate::device::discovery::GatedAvr;
use crate::device::{Command, CommandReply, DeviceStatus, heos};
use crate::entities::command::DeviceOp;
use crate::entities::media_player::Action;
use crate::entities::remote;
use crate::errors::ServiceError;
use crate::logging::{RemoteError, RemoteText};
use denon_marantz::Avr;
use log::{debug, info, log, warn};
use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::{Instant, sleep_until, timeout_at};

/// The wait of a command for the connect and for the commands before it ends this long before
/// the deadline of the command, so that the send has this time. Nothing is sent when the wait
/// ends this way.
const SEND_TIME: Duration = Duration::from_secs(1);

/// The time until which a command with this deadline can still be sent: [`SEND_TIME`] before
/// the deadline. `None` when that time is over.
fn send_end(deadline: Instant) -> Option<Instant> {
    deadline
        .checked_sub(SEND_TIME)
        .filter(|end| Instant::now() < *end)
}

/// The most entity commands of one receiver that wait for the connect or for the command before
/// them. A further command is dropped, so that the receiver does not get many old key presses
/// late, for example volume steps. HEOS commands do not wait for the receiver. Remote runs with
/// more than one step and the end of the runs ([`DeviceOp::EndRuns`]) are answered at once. These
/// are not counted and never dropped.
pub(super) const MAX_WAITING_CMDS: usize = 8;

/// The repeat of a held button that waits for its first send, see
/// [`DenonActor::spawn_repeat`].
struct HeldRepeat {
    /// The name of the hold for the log.
    name: Cow<'static, str>,
    action: Action,
    pace: Duration,
    /// See [`commands::Job::without_state`]: before the start ends, the repeat goes to the
    /// receiver of the running connect, as the first send did.
    without_state: bool,
    /// Subscribed to `run_stop` after the `stop_runs` of the hold: a later end of the runs
    /// before the first send has ended starts no repeat. A `stop_sends` in that time does not
    /// count.
    stop: watch::Receiver<()>,
    /// The connect attempt when the wait for the turn of the first send ends, see
    /// [`Target::attempt`]. Set when there is no live receiver then and the action does not read
    /// the state, also while the running connect has no receiver yet. A close or a new connect
    /// attempt before the first send has ended starts no repeat.
    early: Option<watch::Receiver<u64>>,
}

impl HeldRepeat {
    /// The hold ended before its first send ended: nothing repeats.
    fn ended(&self) -> bool {
        let closed = |attempt: &watch::Receiver<u64>| attempt.has_changed().unwrap_or(true);
        self.stop.has_changed().unwrap_or(true) || self.early.as_ref().is_some_and(closed)
    }
}

/// A remote run that waits for a running connect, see [`DenonActor::wait_for_run`].
struct WaitingRun {
    run: remote::RemoteRun,
    msg: Command,
    /// When the command came.
    received: Instant,
    /// Subscribed to `run_stop` when the command came.
    stop: watch::Receiver<()>,
    /// The value of `DenonActor::disconnects` when the command came.
    disconnects: u64,
    /// The attempt of the connect that ran when the command came, see [`stale`].
    attempt: Option<watch::Receiver<u64>>,
}

/// Asks for what a command needs to be sent again, see [`send_again`]. The answer is `None` after
/// a [`Disconnect`] or a reconnect after a setup change. After a [`Stop`], no answer comes.
///
/// [`Disconnect`]: crate::device::DeviceMsg::Disconnect
/// [`Stop`]: crate::device::DeviceMsg::Stop
pub(super) struct SendAgain {
    /// See [`Resend::without_state`].
    without_state: bool,
    /// See [`Resend::disconnects`].
    disconnects: u64,
}

/// Where a command goes now.
struct Target {
    avr: Option<GatedAvr>,
    heos: Option<heos::Link>,
    /// Set when the command runs before the start ends, see [`send_command`].
    attempt: Option<watch::Receiver<u64>>,
}

/// The answer to [`SendAgain`].
pub(super) struct Again {
    target: Target,
    /// A running connect, if the command must wait for it.
    connecting: Option<Connecting>,
    /// The receiver before the start ends, for a command that does not read the state.
    early: Option<watch::Receiver<Option<Arc<Avr>>>>,
}

impl DenonActor {
    /// See [`stale`].
    fn stale(&self, attempt: Option<&watch::Receiver<u64>>, disconnects: u64) -> bool {
        stale(attempt, disconnects, self.disconnects)
    }

    /// The answer to a command whose deadline has passed: it does nothing, also no connect, and it
    /// ends no remote run. A remote command with more steps can run longer once it has started.
    fn answer_at_once(&self, msg: &Command) -> Option<Result<(), ServiceError>> {
        if Instant::now() >= msg.deadline {
            let failure = Failure::not_sent(ServiceError::Timeout, NotSent::NoTime(None));
            return Some(sent(Err(failure), &self.cfg.name, command_name(msg), false));
        }
        None
    }

    /// Start a connect for a command if there is no connection, see
    /// [`Self::connect_for_command`]. Gives the running connect that the command waits for.
    /// `NotConnected`: there is no connection, and no connect that a command waits for.
    fn command_link(&mut self, ctx: &mut Ctx<Self>) -> Result<Option<Connecting>, Failure> {
        self.connect_for_command(ctx);
        // A command can come right after the Remote wakes up, while the connect still runs.
        let connecting = self.running_connect();
        if self.avr.is_none() && connecting.is_none() {
            return Err(Failure::not_sent(ServiceError::NotConnected, NOT_CONNECTED));
        }
        Ok(connecting)
    }

    /// Run the steps of a remote command in the background. It first waits for a running connect,
    /// until the deadline of `msg`. A new command ends the wait and the run (see
    /// [`Self::stop_runs`]). A close of the connection also stops the run. A run that still waits
    /// for the connect then logs why it is not sent, see [`sent`]. A run in progress logs the
    /// number of sent steps at debug. [`Self::stop_sends`] ends the run only after its first step
    /// has taken the command lock.
    ///
    /// The close of a failed connect that is retried at once (`CloseKind::ConnectRetry`) does not
    /// stop a run that waits for the connect: the run waits for the next connect, until the same
    /// deadline.
    fn spawn_run(
        &self,
        run: remote::RemoteRun,
        msg: Command,
        connecting: Option<Connecting>,
        ctx: &mut Ctx<Self>,
    ) {
        let waiting = WaitingRun {
            run,
            msg,
            received: Instant::now(),
            stop: self.run_stop.subscribe(),
            disconnects: self.disconnects,
            attempt: connecting.as_ref().map(|c| c.attempt.clone()),
        };
        self.wait_for_run(waiting, connecting, ctx);
    }

    /// Wait for `connecting` and then run the steps of `waiting`, see [`Self::spawn_run`].
    fn wait_for_run(
        &self,
        mut waiting: WaitingRun,
        connecting: Option<Connecting>,
        ctx: &mut Ctx<Self>,
    ) {
        let lock = self.cmd_lock.clone();
        let cfg = Arc::clone(&self.cfg);
        let expected = self.expected.clone();
        let deadline = waiting.msg.deadline;
        let wait = async move {
            // A new command or a close ends the wait for the connect.
            let stopped = tokio::select! {
                biased;
                _ = waiting.stop.changed() => true,
                _ = timeout_at(deadline, connect_ended(connecting)) => false,
            };
            (waiting, stopped)
        };
        // Two steps: the run below is polled in the next pass, so messages can come between the
        // steps. A new command and a close that ends the runs change `stop`: the run checks it
        // at its first poll and sends nothing.
        ctx.spawn(wait, move |(waiting, stopped), act: &mut Self, ctx| {
            let avr = act.gated();
            let connecting = act.running_connect();
            // The connect failed and the next one runs, see `CloseKind::ConnectRetry`: the run
            // waits for it. A stop in between ends that wait at once.
            if !stopped && avr.is_none() && connecting.is_some() && Instant::now() < deadline {
                act.wait_for_run(waiting, connecting, ctx);
                return;
            }
            let WaitingRun {
                run,
                msg,
                received,
                stop,
                disconnects,
                attempt,
            } = waiting;
            let heos = act.heos.clone();
            // The run subscribes when its first step has the command lock.
            let sends = act.send_stop.clone();
            let stale = act.stale(attempt.as_ref(), disconnects);
            // No connection, and no connect that a command waits for.
            let no_link = avr.is_none() && connecting.is_none();
            let steps = async move {
                let name = cfg.name.as_str();
                // A close of the connection also stops the run: its reason is logged first.
                if stale {
                    let failure = Failure::not_sent(ServiceError::NotConnected, NotSent::Stale);
                    let _ = sent(Err(failure), name, command_name(&msg), false);
                    return;
                }
                let stopped = stopped || stop.has_changed().unwrap_or(true);
                let Some(avr) = avr.filter(|_| !stopped) else {
                    if stopped && !no_link {
                        debug!("[{name}] {} stopped, steps sent: 0", command_name(&msg));
                    } else {
                        // With a link, the connect still ran at the deadline.
                        let failure = if no_link {
                            Failure::not_sent(ServiceError::NotConnected, NOT_CONNECTED)
                        } else {
                            let why = NotSent::NoTime(Some(received));
                            Failure::not_sent(ServiceError::Timeout, why)
                        };
                        let _ = sent(Err(failure), name, command_name(&msg), false);
                    }
                    return;
                };
                log_sending(name, &msg, received, false);
                let stops = (stop, &sends);
                let result =
                    commands::run_steps(&avr, heos.as_ref(), &cfg, &expected, &run, &lock, stops)
                        .await;
                if let Ok(Some(steps)) = result {
                    debug!(
                        "[{name}] {} stopped, steps sent: {steps}",
                        command_name(&msg)
                    );
                }
                let _ = sent(result.map(drop), name, command_name(&msg), false);
            };
            // Also after a run that was stopped or that failed. A step that set the filter mark
            // has planned the read itself, see `InternalMsg::FilterMarked`.
            ctx.spawn(steps, |(), act, ctx| act.read_old_filter(ctx));
        });
    }

    /// Where a command goes now. Before the start ends, only a command that does not read the
    /// state (`without_state`) gets the receiver.
    fn target(&self, without_state: bool) -> Target {
        let early = self.avr.is_none() && without_state;
        let avr = if early {
            self.early_tx.borrow().clone()
        } else {
            self.avr.clone()
        };
        Target {
            avr: avr.map(|avr| GatedAvr::new(avr, self.gate.clone())),
            heos: self.heos.clone(),
            // Before the start ends, the network of the Remote can still be down after wake-up.
            // The library tries the command again then, but not after standby or a new wake-up.
            attempt: early.then(|| self.attempt.subscribe()),
        }
    }
}

/// Wait until a command can be sent, until [`SEND_TIME`] before `deadline`. `None` when the time
/// is over. Nothing is sent while it waits: it can answer with a timeout and be tried again.
///
/// The commands keep their order: one that waits for the connect holds the lock, so the ones after
/// it wait too. One that does not read the state waits only for the receiver.
async fn wait_turn(
    lock: Arc<tokio::sync::Mutex<()>>,
    connecting: Option<Connecting>,
    early: watch::Receiver<Option<Arc<Avr>>>,
    without_state: bool,
    deadline: Instant,
) -> Option<tokio::sync::OwnedMutexGuard<()>> {
    let end = send_end(deadline)?;
    timeout_at(end, async {
        let guard = lock.lock_owned().await;
        if without_state {
            connect_usable(connecting, early).await;
        } else {
            connect_ended(connecting).await;
        }
        guard
    })
    .await
    .ok()
}

/// Answer with the result of `send`, or with a timeout at `deadline`. A send that is not done then
/// is not stopped: it ends in the background, so that a telnet line is not cut. A lock that `send`
/// holds stays held until the send ends, so the next commands still come after it. `finish` gets
/// the output of the send, and `true` when the answer was a timeout. `log_timeout` writes the log
/// line for the timeout. The caller remembers a pause only after an OK answer: a pause is not
/// remembered when the send ends after the timeout answer.
async fn answer_by<T, R>(
    send: impl Future<Output = T> + 'static,
    deadline: Instant,
    log_timeout: impl FnOnce(),
    finish: impl FnOnce(T, bool) -> Result<R, ServiceError> + 'static,
) -> Result<R, ServiceError> {
    let mut send = Box::pin(send);
    tokio::select! {
        biased;
        result = &mut send => finish(result, false),
        () = sleep_until(deadline) => {
            log_timeout();
            tokio::task::spawn_local(async move {
                let _ = finish(send.await, true);
            });
            Err(ServiceError::Timeout)
        }
    }
}

/// Wait until a running connect has a receiver that takes commands or has ended, or until the
/// connection is closed or another connect starts. The caller limits the wait.
async fn connect_usable(
    connecting: Option<Connecting>,
    mut early: watch::Receiver<Option<Arc<Avr>>>,
) {
    let Some(Connecting {
        mut status,
        mut attempt,
    }) = connecting
    else {
        return;
    };
    tokio::select! {
        _ = status.wait_for(|s| *s != DeviceStatus::Connecting) => {}
        _ = attempt.changed() => {}
        _ = early.wait_for(Option::is_some) => {}
    }
}

/// Wait until a running connect has ended, or until the connection is closed or another connect
/// starts. The caller limits the wait.
async fn connect_ended(connecting: Option<Connecting>) {
    if let Some(Connecting {
        mut status,
        mut attempt,
    }) = connecting
    {
        tokio::select! {
            _ = status.wait_for(|s| *s != DeviceStatus::Connecting) => {}
            _ = attempt.changed() => {}
        }
    }
}

impl DenonActor {
    /// The answer to [`SendAgain`].
    pub(super) fn send_again_target(&self, msg: &SendAgain) -> Option<Again> {
        if !self.want || msg.disconnects != self.disconnects {
            return None;
        }
        let target = self.target(msg.without_state);
        let connecting = target
            .avr
            .is_none()
            .then(|| self.running_connect())
            .flatten();
        let early = (connecting.is_some() && msg.without_state).then(|| self.early_tx.subscribe());
        Some(Again {
            target,
            connecting,
            early,
        })
    }
}

/// The name of a command for the log, see [`Command::name`]. The name can come from the Remote,
/// so it is written as [`RemoteText`].
pub(super) fn command_name(msg: &Command) -> RemoteText<'_> {
    RemoteText(&msg.name)
}

/// Run a command. With `attempt`, the command stops once another connect attempt starts or the
/// connection is closed. The library tries again while the connection cannot be built, but it does
/// not know about standby. A stopped command answers OK: the user cannot do anything about it.
pub(super) async fn send_command(
    avr: &GatedAvr,
    heos: Option<&heos::Link>,
    cfg: &DeviceConfig,
    expected: &Expected,
    job: &commands::Job,
    attempt: Option<watch::Receiver<u64>>,
) -> Result<(), ServiceError> {
    let name = cfg.name.as_str();
    let msg = job.msg();
    let send = commands::run(avr, heos, cfg, expected, job);
    let started = Instant::now();
    let result = if let Some(mut attempt) = attempt {
        if attempt.has_changed().unwrap_or(true) {
            info!(
                "[{name}] {} not sent: standby or a new wake-up",
                command_name(msg)
            );
            return Ok(());
        }
        tokio::select! {
            result = send => result,
            // An error means that the actor is gone.
            _ = attempt.changed() => {
                info!(
                    "[{name}] {} stopped by standby or a new wake-up, it may have run",
                    command_name(msg)
                );
                return Ok(());
            }
        }
    } else {
        send.await
    };
    if result.is_ok() {
        let took = started.elapsed().as_millis();
        debug!("[{name}] {} done in {took} ms", command_name(msg));
    }
    result
}

/// What [`send_again`] needs.
pub(super) struct Resend {
    pub(super) addr: OwnAddr,
    /// See [`commands::Job::without_state`]. False when the receiver was connected.
    pub(super) without_state: bool,
    /// The value of `DenonActor::disconnects` when the command came.
    pub(super) disconnects: u64,
    /// When the command came.
    pub(super) received: Instant,
}

impl Resend {
    const fn ask(&self) -> SendAgain {
        SendAgain {
            without_state: self.without_state,
            disconnects: self.disconnects,
        }
    }
}

/// Send a command to `target`, and with [`send_again`] once more if it was surely not sent.
/// Returns the start of the send that was done. A send that [`send_command`] stopped is `Ok`
/// too, with the start of that try.
async fn send_to(
    target: Target,
    resend: &Resend,
    cfg: &DeviceConfig,
    expected: &Expected,
    job: &commands::Job,
) -> Result<Instant, Failure> {
    let started = Instant::now();
    let first = match &target.avr {
        Some(avr) => {
            let heos = target.heos.as_ref();
            send_command(avr, heos, cfg, expected, job, target.attempt).await
        }
        None => Err(ServiceError::NotConnected),
    };
    match first {
        // Boxed: the state of a resend is not kept in the future of every command.
        Err(ServiceError::NotConnected) => Box::pin(send_again(resend, cfg, expected, job)).await,
        Ok(()) => Ok(started),
        Err(e) => Err(e.into()),
    }
}

/// Send once more a command that was surely not sent: there was no receiver, or the library
/// answered `NotConnected`. The caller holds the command lock. It waits for a running connect,
/// until [`SEND_TIME`] before the deadline of the command. Nothing is sent after a
/// [`Disconnect`] or a reconnect after a setup change since the command came. When nothing is
/// sent, the answer is `Timeout` if the time was over or the connect still runs after the wait,
/// else `NotConnected`, with the reason for the log, see [`sent`]. Returns the start of the send,
/// after the wait.
/// A source command sends power on and then the source: power on can be sent twice.
///
/// [`Disconnect`]: crate::device::DeviceMsg::Disconnect
pub(super) async fn send_again(
    resend: &Resend,
    cfg: &DeviceConfig,
    expected: &Expected,
    job: &commands::Job,
) -> Result<Instant, Failure> {
    let name = cfg.name.as_str();
    let msg = job.msg();
    let cmd = command_name(msg);
    let not_sent = |reason: &'static str| {
        let why = NotSent::Reason(reason);
        Err(Failure::not_sent(ServiceError::NotConnected, why))
    };
    let no_time = || {
        let why = NotSent::NoTime(Some(resend.received));
        Err(Failure::not_sent(ServiceError::Timeout, why))
    };
    let Some(end) = send_end(msg.deadline) else {
        return no_time();
    };
    let addr = &resend.addr;
    let Ok(Some(again)) = addr.send_again(resend.ask()).await else {
        return not_sent("disconnected, setup changed or stopped");
    };
    let mut target = again.target;
    let mut still_connecting = false;
    if target.avr.is_none() {
        let Some(connecting) = again.connecting else {
            return not_sent("no connect runs");
        };
        let wait = async {
            match again.early {
                Some(early) => connect_usable(Some(connecting), early).await,
                None => connect_ended(Some(connecting)).await,
            }
        };
        let _ = timeout_at(end, wait).await;
        let Ok(Some(again)) = addr.send_again(resend.ask()).await else {
            return not_sent("disconnected, setup changed or stopped");
        };
        still_connecting = again.connecting.is_some();
        target = again.target;
    }
    let Some(avr) = target.avr else {
        return if still_connecting {
            no_time()
        } else {
            not_sent("no receiver")
        };
    };
    if Instant::now() >= end {
        return no_time();
    }
    let waited = resend.received.elapsed().as_millis();
    info!("[{name}] {cmd} not sent, sending again after {waited} ms");
    let started = Instant::now();
    send_command(
        &avr,
        target.heos.as_ref(),
        cfg,
        expected,
        job,
        target.attempt,
    )
    .await?;
    Ok(started)
}

/// Why a command was not sent, for the log line of its error, see [`sent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NotSent {
    /// Its time was over. With the time when the command came, for the wait in the log.
    NoTime(Option<Instant>),
    /// A close or a setup change during the wait for a connect, see [`stale`].
    Stale,
    /// Another reason, as text for the log.
    Reason(&'static str),
}

impl std::fmt::Display for NotSent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoTime(None) => f.write_str("no time left"),
            Self::NoTime(Some(received)) => {
                let waited = received.elapsed().as_millis();
                write!(f, "no time left after {waited} ms")
            }
            Self::Stale => f.write_str("disconnected or setup changed during the wait"),
            Self::Reason(reason) => f.write_str(reason),
        }
    }
}

/// The reason for a command when there is no connection and no connect that it can wait for.
const NOT_CONNECTED: NotSent = NotSent::Reason("the receiver is not connected");

/// The error of a command, with the reason when it was not sent. Only [`sent`] logs it.
#[derive(Debug, PartialEq)]
pub(super) struct Failure {
    pub(super) error: ServiceError,
    pub(super) not_sent: Option<NotSent>,
}

impl Failure {
    const fn not_sent(error: ServiceError, why: NotSent) -> Self {
        Self {
            error,
            not_sent: Some(why),
        }
    }
}

impl From<ServiceError> for Failure {
    fn from(error: ServiceError) -> Self {
        Self {
            error,
            not_sent: None,
        }
    }
}

/// The answer to a command, and the one log line of its error. `late`: the command was answered
/// with a timeout before the send ended. A command that was not sent is logged at info with its
/// reason. A `Blocked` command is logged at the level of its reason, see
/// [`BlockReason::level`](crate::errors::BlockReason::level).
pub(super) fn sent(
    result: Result<(), impl Into<Failure>>,
    name: &str,
    cmd_name: RemoteText<'_>,
    late: bool,
) -> Result<(), ServiceError> {
    let after = if late { " after the answer" } else { "" };
    let result = result.map_err(Into::into);
    if let Err(Failure {
        error,
        not_sent: Some(why),
    }) = result
    {
        info!("[{name}] {cmd_name} not sent{after}: {why}");
        return Err(error);
    }
    match result.map_err(|f| f.error) {
        // The command is not possible, see `ServiceError::Blocked`. The answer to the Remote is OK,
        // see `ServiceError::answers_ok`.
        Err(ServiceError::Blocked(reason)) => {
            log!(
                reason.level(),
                "[{name}] {cmd_name} ignored{after}: {}",
                RemoteError(&reason)
            );
            Err(ServiceError::Blocked(reason))
        }
        // The request or the receiver state does not allow it. This is not a fault of the driver,
        // so it is logged at info.
        Err(e) if e.is_refusal() => {
            info!("[{name}] {cmd_name} not run{after}: {e}");
            Err(e)
        }
        Err(e) => {
            warn!("[{name}] {cmd_name} failed{after}: {e}");
            Err(e)
        }
        Ok(()) => {
            if late {
                info!("[{name}] {cmd_name} done after the answer");
            }
            Ok(())
        }
    }
}

/// Send the answer to a command if its sender wants one.
pub(super) fn answer_to(reply: Option<CommandReply>, answer: Result<(), ServiceError>) {
    if let Some(reply) = reply {
        let _ = reply.send(answer);
    }
}

/// Whether a command that came during a connect must not be sent: since it came, a [`Disconnect`]
/// or a reconnect after a setup change came (`then` differs from `now`), and the connection was
/// closed or opened again. `attempt` is from [`Connecting`], `None` for a command that came while
/// connected. Such a command, and one whose connection did not change, is sent before a
/// disconnect closes the connection, if the disconnect gets the command lock in time, see
/// `DenonActor::disconnect`. The reason: a power off that waits must reach the receiver before
/// the Remote sleeps.
///
/// [`Disconnect`]: crate::device::DeviceMsg::Disconnect
fn stale(attempt: Option<&watch::Receiver<u64>>, then: u64, now: u64) -> bool {
    then != now && attempt.is_some_and(|a| a.has_changed().unwrap_or(true))
}

/// The log line of [`answer_by`] for a command that is answered with a timeout. The send takes
/// the command, so the line gets a copy of its name. Only a name from the Remote is not static,
/// and it is short.
fn timeout_line(cfg: &Arc<DeviceConfig>, msg: &Command) -> impl FnOnce() + use<> {
    let cfg = Arc::clone(cfg);
    let cmd = msg.name.clone();
    move || {
        debug!(
            "[{}] {} answered with a timeout, the send goes on",
            cfg.name,
            RemoteText(&cmd)
        );
    }
}

/// Log how long a command waited before it goes to the receiver.
fn log_sending(name: &str, msg: &Command, received: Instant, early: bool) {
    let waited = received.elapsed().as_millis();
    let when = if early { " before the start ended" } else { "" };
    debug!(
        "[{name}] sending {} after {waited} ms{when}",
        command_name(msg)
    );
}

impl DenonActor {
    /// The end of the remote runs that run or wait, and of the repeat of a held button. Each run
    /// stops before its next step, so the next command does not wait for the rest of the run.
    /// Called for a new command that can be sent, the release of a hold and a stop of the Remote
    /// ([`DeviceOp::EndRuns`]), a `Disconnect` (also at standby) and a close of the connection,
    /// but not the close of `CloseKind::ConnectRetry`.
    /// A run or a repeat also ends by itself when a send fails, and a repeat before the end of the
    /// start ends when its receiver is not used anymore (see [`Self::spawn_repeat`]).
    pub(super) fn stop_runs(&self) {
        self.run_stop.send_replace(());
        self.send_stop.send_replace(());
    }

    /// The end of the remote runs that send and of the repeat of a held button, for
    /// [`DeviceMsg::StandbyEnded`] and the close of `CloseKind::ConnectRetry`. A remote run whose
    /// first step has not taken the command lock goes on: it waits for the connect or for the
    /// command before it. A hold whose first send has not ended keeps its repeat, which then runs
    /// until the release. At the close of `CloseKind::ConnectRetry`, this is a hold whose first
    /// send still waits (for the connect or for the command before it): a first send that went
    /// to the receiver of the failed connect starts no repeat, see [`HeldRepeat::ended`].
    ///
    /// [`DeviceMsg::StandbyEnded`]: crate::device::DeviceMsg::StandbyEnded
    pub(super) fn stop_sends(&self) {
        self.send_stop.send_replace(());
    }

    /// The repeat of the hold in `job`, if its button repeats, for [`Self::spawn_repeat`]. Called
    /// after [`Self::stop_runs`] of the hold: a later end of the runs before the first send has
    /// ended starts no repeat. A [`Self::stop_sends`] in that time does not count.
    fn held_repeat(&self, job: &commands::Job) -> Option<HeldRepeat> {
        let (action, pace) = job.hold_repeat()?;
        Some(HeldRepeat {
            // Static for each action that repeats: the copy does not allocate.
            name: job.msg().name.clone(),
            // The actions that repeat hold no text: the copy does not allocate.
            action: action.clone(),
            pace,
            without_state: job.without_state(&self.cfg),
            stop: self.run_stop.subscribe(),
            early: None,
        })
    }

    /// Start the repeat of a held button after its first send, see
    /// [`commands::repeat_action`]. `started` is the start of the first send, after its wait for
    /// a connect (see [`send_to`]). Nothing repeats when the hold ended before, see
    /// [`HeldRepeat::ended`]: `stop` has a new value, for example from the release, or the
    /// connect whose receiver got the first send was closed. A [`Self::stop_sends`] before this
    /// call does not end the hold.
    ///
    /// The repeat goes to the receiver that [`Self::target`] gives when the first send ends:
    /// before the start ends, an action that does not read the state goes to the receiver of the
    /// running connect. That receiver becomes the live one when the start works, and the repeat
    /// goes on. The repeat ends at each later [`Self::stop_runs`] and at each later
    /// [`Self::stop_sends`]: each close calls one of them. Before the start ends, it also ends
    /// when that receiver is not used anymore, see `early_end`.
    fn spawn_repeat(&self, hold: HeldRepeat, started: Instant, ctx: &mut Ctx<Self>) {
        if hold.ended() {
            return;
        }
        let HeldRepeat {
            name,
            action,
            pace,
            without_state,
            ..
        } = hold;
        // Subscribed in the same pass of the actor as the check: each later `stop_runs` and
        // `stop_sends` is seen.
        let mut stop = self.send_stop.subscribe();
        let early = self.avr.is_none();
        let Some(avr) = self.target(without_state).avr else {
            debug!(
                "[{}] {} not repeated: no receiver takes commands now",
                self.cfg.name,
                RemoteText(&name)
            );
            return;
        };
        // Subscribed in this pass of the actor: each later change of the early receiver is seen.
        let mut early_end = early.then(|| self.early_end.subscribe());
        let ended = async move {
            match early_end.as_mut() {
                Some(early_end) => {
                    tokio::select! {
                        _ = stop.changed() => {}
                        _ = early_end.changed() => {}
                    }
                }
                None => {
                    let _ = stop.changed().await;
                }
            }
        };
        let lock = self.cmd_lock.clone();
        let cfg = Arc::clone(&self.cfg);
        let expected = self.expected.clone();
        let repeat = async move {
            let hold = (&action, pace);
            let result =
                commands::repeat_action(&avr, &cfg, &expected, hold, started, &lock, ended).await;
            let cmd = RemoteText(&name);
            match result {
                Ok(count) => debug!("[{}] {cmd} hold ended, repeats sent: {count}", cfg.name),
                Err(e) => {
                    let _ = sent(Err(e), &cfg.name, cmd, false);
                }
            }
        };
        ctx.spawn(repeat, |(), _, _| {});
    }

    /// Start a remote command with more than one step. It is answered at once, as the Python
    /// integration does: the Remote waits at most 10 s for an answer. The steps do not hold up the
    /// other commands.
    fn start_steps(
        &mut self,
        run: remote::RemoteRun,
        msg: Command,
        reply: Option<CommandReply>,
        ctx: &mut Ctx<Self>,
    ) {
        match self.command_link(ctx) {
            Ok(connecting) => {
                self.stop_runs();
                self.spawn_run(run, msg, connecting, ctx);
                answer_to(reply, Ok(()));
            }
            Err(e) => self.answer_error(&msg, e, reply),
        }
    }

    /// Whether `job` must be dropped because [`MAX_WAITING_CMDS`] commands wait. A command for
    /// HEOS does not wait, so it is never dropped. The answer to the Remote is OK, see
    /// [`ServiceError::answers_ok`], and [`sent`] logs it as a warning.
    fn queue_full(&self, job: &commands::Job) -> bool {
        self.waiting_cmds >= MAX_WAITING_CMDS && self.heos_target(job).is_none()
    }

    /// Log the error of a command that does not run and answer it, see [`sent`].
    fn answer_error(&self, msg: &Command, e: impl Into<Failure>, reply: Option<CommandReply>) {
        answer_to(
            reply,
            sent(Err(e), &self.cfg.name, command_name(msg), false),
        );
    }

    /// Run an entity command. The answer goes to `reply` if there is one, at once or from a future
    /// of the actor. Each error is logged, see [`sent`]. A command that can be sent first ends the
    /// remote runs before it, see [`Self::stop_runs`]. The hold of a button that repeats runs as
    /// one command, and its repeat starts after the send, see [`Self::spawn_repeat`].
    #[expect(
        clippy::too_many_lines,
        reason = "the two steps of a command share their values"
    )]
    pub(super) fn command(
        &mut self,
        msg: Command,
        reply: Option<CommandReply>,
        ctx: &mut Ctx<Self>,
    ) {
        if matches!(msg.op, DeviceOp::EndRuns) {
            debug!("[{}] {} ends the runs", self.cfg.name, command_name(&msg));
            self.stop_runs();
            answer_to(reply, Ok(()));
            return;
        }
        if let Some(answer) = self.answer_at_once(&msg) {
            answer_to(reply, answer);
            return;
        }
        // An operation that does not fit the entity starts no connect.
        let (job, connecting) = match commands::Job::sort(msg) {
            commands::Sorted::Single(job) => {
                // Before the connect and the end of the runs: a dropped command changes nothing.
                if self.queue_full(&job) {
                    return self.answer_error(job.msg(), ServiceError::TooManyWaiting, reply);
                }
                match self.command_link(ctx) {
                    Ok(connecting) => {
                        self.stop_runs();
                        (job, connecting)
                    }
                    Err(e) => return self.answer_error(job.msg(), e, reply),
                }
            }
            commands::Sorted::Steps(run, msg) => {
                self.start_steps(run, msg, reply, ctx);
                return;
            }
            commands::Sorted::Mismatch(e, msg) => return self.answer_error(&msg, e, reply),
        };
        if let Some((link, action)) = self.heos_target(&job) {
            self.heos_command(link, action, job, reply, ctx);
            return;
        }
        let hold = self.held_repeat(&job);
        let msg = job.msg();
        let lock = self.cmd_lock.clone();
        let cfg = Arc::clone(&self.cfg);
        let expected = self.expected.clone();
        let received = Instant::now();
        let disconnects = self.disconnects;
        let attempt = connecting.as_ref().map(|c| c.attempt.clone());
        // Only a command during a connect can run before the start ends.
        let without_state = self.avr.is_none() && job.without_state(&cfg);
        let early = self.early_tx.subscribe();
        // Network audio plays now: a pause command pauses it.
        let was_playing = self.net_audio_playing();
        // The remote entity passes the media player commands on, as in the Python integration:
        // the action of both entities sets the pause.
        let pause = job.action().and_then(pause_change);
        let deadline = msg.deadline;
        let wait = wait_turn(lock, connecting, early, without_state, deadline);
        self.waiting_cmds += 1;
        // Two steps: the send below is polled in the next pass, so messages can come between the
        // steps. The send holds the command lock from the end of the wait, so a `Disconnect`
        // waits for it. At its first poll it checks that `SEND_TIME` is left before the
        // deadline, and a send before the end of the start checks the connect attempt there (see
        // `send_command`). A close that does not wait for the lock (a lost connection or a setup
        // change) between the steps changes `link`: the send then drops the receiver of `target`
        // and asks the actor again (see `send_again`), so it never sends on a closed connection.
        ctx.spawn(wait, move |guard, act: &mut Self, ctx| {
            // The wait has ended: the command has the lock, or its time is over.
            act.waiting_cmds -= 1;
            let mut target = act.target(without_state);
            // The first send of a hold can go to the receiver of the running connect.
            let hold = hold.map(|hold| HeldRepeat {
                early: target.attempt.clone(),
                ..hold
            });
            let link = act.attempt.subscribe();
            let addr = act.me.clone();
            let stale = act.stale(attempt.as_ref(), disconnects);
            let send = async move {
                // The name of the configuration that the command came with.
                let name = cfg.name.as_str();
                let not_sent = |error, why| {
                    let failure = Failure::not_sent(error, why);
                    sent(Err(failure), name, command_name(job.msg()), false)
                };
                let no_time = NotSent::NoTime(Some(received));
                let Some(guard) = guard else {
                    return (not_sent(ServiceError::Timeout, no_time), None);
                };
                if stale {
                    return (not_sent(ServiceError::NotConnected, NotSent::Stale), None);
                }
                // The wait can end late when the actor is busy. The send needs `SEND_TIME` before
                // the deadline, as in `wait_turn`.
                if send_end(deadline).is_none() {
                    return (not_sent(ServiceError::Timeout, no_time), None);
                }
                // The connection was closed or replaced after the first step.
                if target.attempt.is_none() && link.has_changed().unwrap_or(true) {
                    target.avr = None;
                }
                if target.avr.is_some() {
                    log_sending(name, job.msg(), received, target.attempt.is_some());
                }
                let resend = Resend {
                    addr,
                    without_state,
                    disconnects,
                    received,
                };
                let log_timeout = timeout_line(&cfg, job.msg());
                let send = async move {
                    let _guard = guard;
                    let result = send_to(target, &resend, &cfg, &expected, &job).await;
                    (result, cfg, job)
                };
                // Gives the start of the send that was done, see `send_to`.
                let finish = |(result, cfg, job): (
                    Result<Instant, Failure>,
                    Arc<DeviceConfig>,
                    commands::Job,
                ),
                              late| {
                    let started = result.as_ref().ok().copied();
                    sent(result.map(drop), &cfg.name, command_name(job.msg()), late)
                        .map(|()| started)
                };
                match answer_by(send, deadline, log_timeout, finish).await {
                    Ok(started) => (Ok(()), started),
                    Err(e) => (Err(e), None),
                }
            };
            ctx.spawn(send, move |(result, started), act: &mut Self, ctx| {
                // The receiver does not tell a pause from a stop: the pause is remembered here, as
                // the Python integration does.
                if result.is_ok()
                    && let Some(change) = pause
                {
                    act.track_pause(change, was_playing, ctx);
                }
                if result.is_ok()
                    && let (Some(hold), Some(started)) = (hold, started)
                {
                    act.spawn_repeat(hold, started, ctx);
                }
                act.read_old_filter(ctx);
                answer_to(reply, result);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::local;
    use super::*;
    use crate::entities::EntityKind;
    use crate::errors::BlockReason;
    use log::Level;
    use serde_json::Map;
    use std::sync::atomic::Ordering;
    use tokio::sync::oneshot;
    use tokio::time::timeout;

    /// A deadline that leaves `wait` for the wait before the send.
    fn deadline_after(wait: Duration) -> Instant {
        // Own limit: the deadline of the send that the test checks.
        Instant::now() + SEND_TIME + wait
    }

    fn no_receiver() -> watch::Receiver<Option<Arc<Avr>>> {
        watch::channel(None).1
    }

    #[tokio::test]
    async fn the_wait_for_the_lock_ends_before_the_deadline() {
        local(async {
            let lock = Arc::new(tokio::sync::Mutex::new(()));
            let _held = lock.clone().lock_owned().await;
            let start = Instant::now();
            let deadline = deadline_after(Duration::from_millis(200));
            let result = wait_turn(lock, None, no_receiver(), false, deadline).await;
            assert!(result.is_none());
            let waited = start.elapsed();
            assert!(waited >= Duration::from_millis(200), "{waited:?}");
            assert!(waited < Duration::from_secs(1), "{waited:?}");
        })
        .await;
    }

    #[test]
    fn a_command_from_a_connect_is_stale_only_after_a_disconnect_that_closed() {
        let (attempt_tx, attempt) = watch::channel(0);
        // A disconnect that waits for the lock has not closed the connection yet.
        assert!(!stale(Some(&attempt), 0, 1));
        // A command that came while connected.
        assert!(!stale(None, 0, 1));
        attempt_tx.send_modify(|a| *a += 1);
        assert!(stale(Some(&attempt), 0, 1));
        // A reconnect that is not a disconnect or a setup change.
        assert!(!stale(Some(&attempt), 1, 1));
    }

    /// A hold starts no repeat when the runs ended before its first send ended, or when the
    /// connect whose receiver got the first send was closed.
    #[test]
    fn a_hold_that_ended_before_its_first_send_ended_does_not_repeat() {
        let (run_stop, _) = watch::channel(());
        let (attempt, _) = watch::channel(0_u64);
        let hold = |early: bool| HeldRepeat {
            name: "x".into(),
            action: Action::VolumeUp,
            pace: Duration::ZERO,
            without_state: true,
            stop: run_stop.subscribe(),
            early: early.then(|| attempt.subscribe()),
        };
        let (waits, early) = (hold(false), hold(true));
        assert!(!waits.ended() && !early.ended());
        // A close, also one that keeps the holds that wait.
        attempt.send_modify(|a| *a += 1);
        assert!(!waits.ended());
        assert!(early.ended());
        run_stop.send_replace(());
        assert!(waits.ended());
    }

    #[tokio::test]
    async fn the_wait_for_a_connect_ends_when_another_connect_starts() {
        local(async {
            let (_status, status) = watch::channel(DeviceStatus::Connecting);
            let (attempt_tx, attempt) = watch::channel(0);
            let (_early_tx, early) = watch::channel(None);
            let connecting = || {
                Some(Connecting {
                    status: status.clone(),
                    attempt: attempt.clone(),
                })
            };
            let (usable, ended) = (
                connect_usable(connecting(), early),
                connect_ended(connecting()),
            );
            attempt_tx.send_modify(|a| *a += 1);
            let both = async { tokio::join!(usable, ended) };
            timeout(crate::test_support::WAIT_LIMIT, both)
                .await
                .expect("the waits end");
        })
        .await;
    }

    #[tokio::test]
    async fn the_wait_for_a_connect_ends_before_the_deadline() {
        local(async {
            let (_status, status) = watch::channel(DeviceStatus::Connecting);
            let (_attempt, attempt) = watch::channel(0);
            for without_state in [false, true] {
                let start = Instant::now();
                let deadline = deadline_after(Duration::from_millis(200));
                let lock = Arc::default();
                let connecting = Some(Connecting {
                    status: status.clone(),
                    attempt: attempt.clone(),
                });
                // The actor keeps the sender while it runs.
                let (_early_tx, early) = watch::channel(None);
                let result = wait_turn(lock, connecting, early, without_state, deadline).await;
                assert!(result.is_none());
                // After the wait. The connect does not end.
                let waited = start.elapsed();
                assert!(waited >= Duration::from_millis(200), "{waited:?}");
                assert!(waited < Duration::from_secs(1), "{waited:?}");
            }
        })
        .await;
    }

    #[tokio::test]
    async fn a_command_without_time_left_for_the_send_does_not_wait() {
        local(async {
            let lock = Arc::new(tokio::sync::Mutex::new(()));
            let _held = lock.clone().lock_owned().await;
            let start = Instant::now();
            // Own limit: the deadline of the wait that the test checks.
            let deadline = Instant::now() + SEND_TIME / 2;
            let result = wait_turn(lock, None, no_receiver(), false, deadline).await;
            assert!(result.is_none());
            let waited = start.elapsed();
            assert!(waited < SEND_TIME / 4, "{waited:?}");
        })
        .await;
    }

    #[tokio::test]
    async fn a_long_send_is_answered_at_the_deadline_and_ends_later() {
        local(async {
            let lock = Arc::new(tokio::sync::Mutex::new(()));
            let guard = lock.clone().lock_owned().await;
            let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let send_done = done.clone();
            let send = async move {
                let _guard = guard;
                // Part of the time check: the send takes longer than its deadline.
                tokio::time::sleep(Duration::from_millis(500)).await;
                send_done.store(true, Ordering::SeqCst);
                Ok(())
            };
            let start = Instant::now();
            // Own limit: the deadline of the send that the test checks.
            let deadline = Instant::now() + Duration::from_millis(100);
            let (late_tx, late_rx) = oneshot::channel();
            let finish = move |result, late| {
                let _ = late_tx.send(late);
                result
            };
            assert_eq!(
                Err(ServiceError::Timeout),
                answer_by(send, deadline, || {}, finish).await
            );
            let waited = start.elapsed();
            assert!(waited >= Duration::from_millis(100), "{waited:?}");
            assert!(waited < Duration::from_millis(400), "{waited:?}");
            // The send goes on and keeps the lock: the next command waits for it.
            assert!(lock.try_lock().is_err());
            let _next = timeout(crate::test_support::WAIT_LIMIT, lock.lock())
                .await
                .expect("the send ends");
            assert!(done.load(Ordering::SeqCst));
            assert_eq!(Ok(true), late_rx.await);
        })
        .await;
    }

    #[tokio::test]
    async fn a_send_before_the_deadline_gives_its_result() {
        local(async {
            // Own limit: the deadline of the send that the test checks.
            let deadline = Instant::now() + Duration::from_secs(1);
            let failed = async { Err::<(), _>(ServiceError::NotConnected) };
            assert_eq!(
                Err(ServiceError::NotConnected),
                answer_by(
                    failed,
                    deadline,
                    || {},
                    |result, late| {
                        assert!(!late);
                        result
                    }
                )
                .await
            );
        })
        .await;
    }

    #[test]
    fn the_log_names_the_remote_command_else_the_command_id() {
        let cmd = |kind, cmd_id: &str, command: Option<&str>| {
            Command::api(
                kind,
                cmd_id,
                command.map(|c| Map::from_iter([("command".to_owned(), c.into())])),
            )
        };
        let remote = cmd(EntityKind::Remote, "send_cmd", Some("MUTE_TOGGLE"));
        assert_eq!(r#""MUTE_TOGGLE""#, command_name(&remote).to_string());
        let sequence = Command::api(
            EntityKind::Remote,
            "send_cmd_sequence",
            Some(Map::from_iter([(
                "sequence".to_owned(),
                vec!["back"].into(),
            )])),
        );
        assert_eq!(
            r#""send_cmd_sequence""#,
            command_name(&sequence).to_string()
        );
        let media = cmd(EntityKind::MediaPlayer, "volume_up", Some("x"));
        assert_eq!(r#""volume_up""#, command_name(&media).to_string());
        let raw = cmd(EntityKind::MediaPlayer, "MVUP", None);
        assert_eq!(r#""MVUP""#, command_name(&raw).to_string());
        // A name from the Remote is cut and stays on one line.
        let long = format!("a\n{}", "x".repeat(60_000));
        let mut msg = remote;
        msg.name = long.into();
        let name = command_name(&msg).to_string();
        assert!(name.starts_with(r#""a\nxxx"#), "{name}");
        assert!(name.ends_with(r#"x"..."#), "{name}");
        // 100 characters, one of them escaped, the quotes and `...`. All are ASCII, so the
        // length in bytes is the count of characters.
        assert_eq!(100 + 1 + 2 + 3, name.len(), "{name}");
    }

    #[test]
    fn a_command_held_back_for_a_dirac_filter_is_logged_at_info() {
        for reason in [BlockReason::FilterActive, BlockReason::FilterNotKnown] {
            assert_eq!(Level::Info, reason.level());
            let e = ServiceError::Blocked(reason);
            assert_eq!(Err(e.clone()), sent(Err(e), "A", RemoteText("c"), false));
        }
        assert_eq!(
            Level::Debug,
            BlockReason::State("The state of the switch is not known").level()
        );
    }

    #[test]
    fn sent_passes_each_error_on() {
        for late in [false, true] {
            assert_eq!(
                Ok(()),
                sent(Ok::<(), ServiceError>(()), "A", RemoteText("c"), late)
            );
            let errors: [fn() -> ServiceError; 5] = [
                || ServiceError::TooManyWaiting,
                || ServiceError::Blocked(BlockReason::State("x")),
                || ServiceError::NotSupported("x".into()),
                || ServiceError::Timeout,
                || ServiceError::ServiceUnavailable("x".into()),
            ];
            for e in errors {
                assert_eq!(Err(e()), sent(Err(e()), "A", RemoteText("c"), late));
                // A command that was not sent keeps its error.
                let failure = Failure::not_sent(e(), NotSent::Reason("x"));
                assert_eq!(Err(e()), sent(Err(failure), "A", RemoteText("c"), late));
            }
        }
    }

    #[test]
    fn the_reason_of_a_command_that_was_not_sent_is_text() {
        assert_eq!("no time left", NotSent::NoTime(None).to_string());
        let text = NotSent::NoTime(Some(Instant::now())).to_string();
        assert!(
            text.starts_with("no time left after ") && text.ends_with(" ms"),
            "{text}"
        );
        assert_eq!(
            "disconnected or setup changed during the wait",
            NotSent::Stale.to_string()
        );
        assert_eq!("x", NotSent::Reason("x").to_string());
    }
}
