// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Commands and remote runs: wait, send and send again.

use super::ctx::Ctx;
use super::state::pause_change;
use super::{Connecting, DenonActor, OwnAddr};
use crate::config_store::DeviceConfig;
use crate::device::commands::{self, Expected};
use crate::device::discovery::GatedAvr;
use crate::device::{Command, DeviceStatus, heos};
use crate::entities::{EntityKind, remote};
use crate::errors::ServiceError;
use crate::logging::{RemoteError, RemoteText};
use denon_marantz::Avr;
use log::{debug, info, warn};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{oneshot, watch};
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

    /// The answer to a command that needs no receiver. A stop ends the remote runs that were
    /// received before it. A command that waited in the mailbox until its time is over does
    /// nothing, also no connect. A remote command with more steps can run longer once it has
    /// started.
    fn answer_at_once(&self, msg: &Command) -> Option<Result<(), ServiceError>> {
        if msg.kind == EntityKind::Remote && remote::is_stop(&msg.cmd_id) {
            self.run_stop.send_replace(());
            return Some(Ok(()));
        }
        if Instant::now() >= msg.deadline {
            let name = &self.cfg.name;
            info!("[{name}] {} not sent: no time left", command_name(msg));
            return Some(Err(ServiceError::Timeout));
        }
        None
    }

    /// Start a connect for a command if there is no connection, see
    /// [`Self::connect_for_command`]. Gives the running connect that the command waits for.
    /// `NotConnected`: there is no connection, and no connect that a command waits for.
    fn command_link(&mut self, ctx: &mut Ctx<Self>) -> Result<Option<Connecting>, ServiceError> {
        self.connect_for_command(ctx);
        // A command can come right after the Remote wakes up, while the connect still runs.
        let connecting = self.running_connect();
        if self.avr.is_none() && connecting.is_none() {
            return Err(ServiceError::NotConnected);
        }
        Ok(connecting)
    }

    /// Run the steps of a remote command in the background. It first waits for a running connect,
    /// until the deadline of `msg`. A stop ends the wait and the run. A close of the connection
    /// also stops the run. A run that still waits for the connect then logs that the command is
    /// not sent, or that the receiver is not connected. A run in progress logs the number of sent
    /// steps at debug.
    fn spawn_run(
        &self,
        run: remote::RemoteRun,
        msg: Command,
        connecting: Option<Connecting>,
        ctx: &mut Ctx<Self>,
    ) {
        let lock = self.cmd_lock.clone();
        let cfg = Arc::clone(&self.cfg);
        let expected = self.expected.clone();
        let received = Instant::now();
        // One run at a time: a run that is in progress or waits ends.
        self.run_stop.send_replace(());
        let mut stop = self.run_stop.subscribe();
        let disconnects = self.disconnects;
        let attempt = connecting.as_ref().map(|c| c.attempt.clone());
        let deadline = msg.deadline;
        let wait = async move {
            // A stop ends the wait for the connect.
            let stopped = tokio::select! {
                biased;
                _ = stop.changed() => true,
                _ = timeout_at(deadline, connect_ended(connecting)) => false,
            };
            (stop, stopped)
        };
        // Two steps: the run below is polled in the next pass, so messages can come between the
        // steps. A stop of the run, a new run and a close of the connection change `stop`: the
        // run checks it at its first poll and sends nothing.
        ctx.spawn(wait, move |(stop, stopped), act: &mut Self, ctx| {
            let avr = act.gated();
            let heos = act.heos.clone();
            let stale = act.stale(attempt.as_ref(), disconnects);
            // No connection, and no connect that a command waits for.
            let no_link = avr.is_none() && act.running_connect().is_none();
            let steps = async move {
                let name = cfg.name.as_str();
                // A close of the connection also stops the run: its reason is logged first.
                if stale {
                    log_stale(name, &msg);
                    return;
                }
                let stopped = stopped || stop.has_changed().unwrap_or(true);
                let Some(avr) = avr.filter(|_| !stopped) else {
                    if stopped && !no_link {
                        debug!("[{name}] {} stopped, steps sent: 0", command_name(&msg));
                    } else {
                        warn!(
                            "[{name}] {}: the receiver is not connected",
                            command_name(&msg)
                        );
                    }
                    return;
                };
                log_sending(name, &msg, received, false);
                let result =
                    commands::run_steps(&avr, heos.as_ref(), &cfg, &expected, &run, &lock, stop)
                        .await;
                if let Ok(Some(steps)) = result {
                    debug!(
                        "[{name}] {} stopped, steps sent: {steps}",
                        command_name(&msg)
                    );
                }
                let _ = sent(result.map(drop), name, command_name(&msg), false);
            };
            ctx.spawn(steps, |(), _, _| {});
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

/// Wait until a command can be sent, until [`SEND_TIME`] before `deadline`. Nothing is sent while
/// it waits: it can answer with a timeout and be tried again.
///
/// The commands keep their order: one that waits for the connect holds the lock, so the ones after
/// it wait too. One that does not read the state waits only for the receiver.
async fn wait_turn(
    lock: Arc<tokio::sync::Mutex<()>>,
    connecting: Option<Connecting>,
    early: watch::Receiver<Option<Arc<Avr>>>,
    without_state: bool,
    deadline: Instant,
) -> Result<tokio::sync::OwnedMutexGuard<()>, ServiceError> {
    let Some(end) = send_end(deadline) else {
        return Err(ServiceError::Timeout);
    };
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
    .map_err(|_| ServiceError::Timeout)
}

/// Answer with the result of `send`, or with a timeout at `deadline`. A send that is not done then
/// is not stopped: it ends in the background, so that a telnet line is not cut. A lock that `send`
/// holds stays held until the send ends, so the next commands still come after it. `finish` gets
/// the output of the send, and `true` when the answer was a timeout.
async fn answer_by<T>(
    send: impl Future<Output = T> + 'static,
    deadline: Instant,
    finish: impl FnOnce(T, bool) -> Result<(), ServiceError> + 'static,
) -> Result<(), ServiceError> {
    let mut send = Box::pin(send);
    tokio::select! {
        biased;
        result = &mut send => finish(result, false),
        () = sleep_until(deadline) => {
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

/// The name of a command for the log: the command of a remote entity, else the command id. The
/// name comes from the Remote, so it is written as [`RemoteText`].
pub(super) fn command_name(msg: &Command) -> RemoteText<'_> {
    RemoteText(
        msg.params
            .as_ref()
            .filter(|_| msg.kind == EntityKind::Remote)
            .and_then(|p| p.get("command"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&msg.cmd_id),
    )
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
    name: &str,
) -> Result<(), ServiceError> {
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
async fn send_to(
    target: Target,
    resend: &Resend,
    cfg: &DeviceConfig,
    expected: &Expected,
    job: &commands::Job,
    name: &str,
) -> Result<(), ServiceError> {
    let first = match &target.avr {
        Some(avr) => {
            let heos = target.heos.as_ref();
            send_command(avr, heos, cfg, expected, job, target.attempt, name).await
        }
        None => Err(ServiceError::NotConnected),
    };
    match first {
        // Boxed: the state of a resend is not kept in the future of every command.
        Err(ServiceError::NotConnected) => {
            Box::pin(send_again(resend, cfg, expected, job, name)).await
        }
        other => other,
    }
}

/// Send once more a command that was surely not sent: there was no receiver, or the library
/// answered `NotConnected`. The caller holds the command lock. It waits for a running connect,
/// until [`SEND_TIME`] before the deadline of the command. Nothing is sent after a
/// [`Disconnect`] or a reconnect after a setup change since the command came. When nothing is
/// sent, the answer is `Timeout` if the time was over or the connect still runs after the wait,
/// else `NotConnected`.
/// A source command sends power on and then the source: power on can be sent twice.
///
/// [`Disconnect`]: crate::device::DeviceMsg::Disconnect
pub(super) async fn send_again(
    resend: &Resend,
    cfg: &DeviceConfig,
    expected: &Expected,
    job: &commands::Job,
    name: &str,
) -> Result<(), ServiceError> {
    let msg = job.msg();
    let cmd = command_name(msg);
    let not_sent = |reason: &str| {
        info!("[{name}] {cmd} not sent: {reason}");
        Err(ServiceError::NotConnected)
    };
    let no_time = || {
        log_no_time(name, msg, resend.received);
        Err(ServiceError::Timeout)
    };
    let Some(end) = send_end(msg.deadline) else {
        return no_time();
    };
    let addr = &resend.addr;
    if !addr.alive() {
        return not_sent("stopped");
    }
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
    send_command(
        &avr,
        target.heos.as_ref(),
        cfg,
        expected,
        job,
        target.attempt,
        name,
    )
    .await
}

/// The answer to a sent command, and its log. `late`: the command was answered with a timeout
/// before the send ended.
pub(super) fn sent(
    result: Result<(), ServiceError>,
    name: &str,
    cmd_name: RemoteText<'_>,
    late: bool,
) -> Result<(), ServiceError> {
    let after = if late { " after the answer" } else { "" };
    match result {
        // The command is not possible, see `ServiceError::Blocked`. The answer to the Remote is OK,
        // see `ServiceError::answers_ok`.
        Err(ServiceError::Blocked(reason)) => {
            info!(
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

/// Log a command that is not sent because its time is over.
fn log_no_time(name: &str, msg: &Command, received: Instant) {
    let waited = received.elapsed().as_millis();
    info!(
        "[{name}] {} not sent: no time left after {waited} ms",
        command_name(msg)
    );
}

/// Whether a command that came during a connect must not be sent: since it came, a [`Disconnect`]
/// or a reconnect after a setup change came (`then` differs from `now`), and the connection was
/// closed or opened again. `attempt` is from [`Connecting`], `None` for a command that came while
/// connected. Such a command, and one whose connection did not change, is sent before a
/// disconnect closes the connection, if the disconnect gets the command lock in time, see
/// `DenonActor::disconnect`.
///
/// [`Disconnect`]: crate::device::DeviceMsg::Disconnect
fn stale(attempt: Option<&watch::Receiver<u64>>, then: u64, now: u64) -> bool {
    then != now && attempt.is_some_and(|a| a.has_changed().unwrap_or(true))
}

/// Log a command that waited for a connect and is not sent, see [`stale`].
fn log_stale(name: &str, msg: &Command) {
    info!(
        "[{name}] {} not sent: disconnected or setup changed during the wait",
        command_name(msg)
    );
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
    /// Run an entity command. The answer goes to `reply`, at once or from a future of the actor.
    pub(super) fn command(
        &mut self,
        msg: Command,
        reply: oneshot::Sender<Result<(), ServiceError>>,
        ctx: &mut Ctx<Self>,
    ) {
        if let Some(answer) = self.answer_at_once(&msg) {
            let _ = reply.send(answer);
            return;
        }
        // The command is parsed before the connect: a command that is not valid or is `Blocked`
        // starts none.
        let (job, connecting) = match commands::Job::parse(msg) {
            commands::Parsed::Single(job) => match self.command_link(ctx) {
                Ok(connecting) => (job, connecting),
                Err(e) => {
                    let _ = reply.send(Err(e));
                    return;
                }
            },
            // A remote command with more than one step is answered at once, as the Python
            // integration does: the Remote waits at most 10 s for an answer. The steps do not
            // hold up the other commands.
            commands::Parsed::Steps(run, msg) => {
                let answer = self
                    .command_link(ctx)
                    .map(|connecting| self.spawn_run(run, msg, connecting, ctx));
                let _ = reply.send(answer);
                return;
            }
            commands::Parsed::Invalid(e, msg) => {
                let _ = reply.send(sent(Err(e), &self.cfg.name, command_name(&msg), false));
                return;
            }
        };
        if let Some((link, action)) = self.heos_target(&job) {
            self.heos_command(link, action, job, reply, ctx);
            return;
        }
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
        // Two steps: the send below is polled in the next pass, so messages can come between the
        // steps. The send holds the command lock from the end of the wait, so a `Disconnect`
        // waits for it. At its first poll it checks that `SEND_TIME` is left before the
        // deadline, and a send before the end of the start checks the connect attempt there (see
        // `send_command`). A close that does not wait for the lock (a lost connection or a setup
        // change) between the steps changes `link`: the send then drops the receiver of `target`
        // and asks the actor again (see `send_again`), so it never sends on a closed connection.
        ctx.spawn(wait, move |guard, act: &mut Self, ctx| {
            let mut target = act.target(without_state);
            let link = act.attempt.subscribe();
            let addr = act.me.clone();
            let stale = act.stale(attempt.as_ref(), disconnects);
            let send = async move {
                // The name of the configuration that the command came with.
                let name = cfg.name.as_str();
                let guard = match guard {
                    Ok(guard) => guard,
                    Err(ServiceError::Timeout) => {
                        log_no_time(name, job.msg(), received);
                        return Err(ServiceError::Timeout);
                    }
                    Err(e) => return Err(e),
                };
                if stale {
                    log_stale(name, job.msg());
                    return Err(ServiceError::NotConnected);
                }
                // The wait can end late when the actor is busy. The send needs `SEND_TIME` before
                // the deadline, as in `wait_turn`.
                if send_end(deadline).is_none() {
                    log_no_time(name, job.msg(), received);
                    return Err(ServiceError::Timeout);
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
                let send = async move {
                    let _guard = guard;
                    let result = send_to(target, &resend, &cfg, &expected, &job, &cfg.name).await;
                    (result, cfg, job)
                };
                let finish = |(result, cfg, job): (_, Arc<DeviceConfig>, commands::Job), late| {
                    sent(result, &cfg.name, command_name(job.msg()), late)
                };
                answer_by(send, deadline, finish).await
            };
            ctx.spawn(send, move |result, act: &mut Self, ctx| {
                // The receiver does not tell a pause from a stop: the pause is remembered here, as
                // the Python integration does.
                if result.is_ok()
                    && let Some(change) = pause
                {
                    act.track_pause(change, was_playing, ctx);
                }
                let _ = reply.send(result);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::local;
    use super::*;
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
            assert!(matches!(result, Err(ServiceError::Timeout)));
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
                assert!(matches!(result, Err(ServiceError::Timeout)));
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
            assert!(matches!(result, Err(ServiceError::Timeout)));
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
                answer_by(send, deadline, finish).await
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
            let failed = async { Err(ServiceError::NotConnected) };
            assert_eq!(
                Err(ServiceError::NotConnected),
                answer_by(failed, deadline, |result, late| {
                    assert!(!late);
                    result
                })
                .await
            );
        })
        .await;
    }

    #[test]
    fn the_log_names_the_remote_command_else_the_command_id() {
        let cmd = |kind, cmd_id: &str, command: Option<&str>| {
            Command::new(
                kind,
                cmd_id.to_owned(),
                command.map(|c| Map::from_iter([("command".to_owned(), c.into())])),
            )
        };
        let remote = cmd(EntityKind::Remote, "send_cmd", Some("MUTE_TOGGLE"));
        assert_eq!(r#""MUTE_TOGGLE""#, command_name(&remote).to_string());
        let sequence = cmd(EntityKind::Remote, "send_cmd_sequence", None);
        assert_eq!(
            r#""send_cmd_sequence""#,
            command_name(&sequence).to_string()
        );
        let media = cmd(EntityKind::MediaPlayer, "volume", Some("x"));
        assert_eq!(r#""volume""#, command_name(&media).to_string());
        // A name from the Remote is cut and stays on one line.
        let long = format!("a\n{}", "x".repeat(60_000));
        let name = command_name(&cmd(EntityKind::Remote, "send_cmd", Some(&long))).to_string();
        assert!(name.starts_with(r#""a\nxxx"#), "{name}");
        assert!(name.ends_with(r#"x"..."#), "{name}");
        // 100 characters, one of them escaped, the quotes and `...`. All are ASCII, so the
        // length in bytes is the count of characters.
        assert_eq!(100 + 1 + 2 + 3, name.len(), "{name}");
        let name = command_name(&cmd(EntityKind::MediaPlayer, &long, None)).to_string();
        assert_eq!(100 + 1 + 2 + 3, name.len(), "{name}");
    }

    #[test]
    fn sent_passes_each_error_on() {
        for late in [false, true] {
            assert_eq!(Ok(()), sent(Ok(()), "A", RemoteText("c"), late));
            let errors: [fn() -> ServiceError; 4] = [
                || ServiceError::Blocked("x".into()),
                || ServiceError::NotSupported("x".into()),
                || ServiceError::Timeout,
                || ServiceError::ServiceUnavailable("x".into()),
            ];
            for e in errors {
                assert_eq!(Err(e()), sent(Err(e()), "A", RemoteText("c"), late));
            }
        }
    }
}
