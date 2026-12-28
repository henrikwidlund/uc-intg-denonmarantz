// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Connect, reconnect, look up and close of the receiver connection.

use super::ctx::Ctx;
use super::probe::ProbeEvent;
use super::{CloseKind, Connected, Connecting, DenonActor, InternalMsg, OwnAddr, Timers};
use crate::config_store::DeviceConfig;
use crate::device::DeviceStatus;
use crate::device::discovery::{self, GatedAvr};
use denon_marantz::{Avr, Error as AvrError, Info, TelnetStatus, WebPages};
use log::{debug, info, warn};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_stream::wrappers::{BroadcastStream, WatchStream};
use ucr_integration::supervisor::RetryPolicy;

/// A disconnect waits at most this long for a command that is running.
pub(super) const DISCONNECT_WAIT: Duration = Duration::from_secs(2);

impl DenonActor {
    /// The status and the attempt of a running connect that starts a new count of attempts: the
    /// first connect after a connect request, a connect at once (see [`Self::reconnect_now`]), or
    /// a connect that a Remote asked for while it ran. Commands wait for it. A retry after a
    /// failure does not count: the receiver is not reachable, so a command fails at once and does
    /// not wait.
    pub(super) fn running_connect(&self) -> Option<Connecting> {
        (self.avr.is_none()
            && self.attempts == 0
            && *self.status_tx.borrow() == DeviceStatus::Connecting)
            .then(|| Connecting {
                status: self.status_tx.subscribe(),
                attempt: self.attempt.subscribe(),
            })
    }

    /// Start a connect, if the receiver is wanted and is not connected or connecting.
    pub(super) fn connect(&mut self, ctx: &mut Ctx<Self>) {
        if !self.want
            || matches!(
                self.status,
                DeviceStatus::Connecting | DeviceStatus::Connected
            )
        {
            return;
        }
        self.connect_now(ctx);
    }

    /// Start a connect. The caller has checked that there is no connection and that no connect
    /// runs.
    fn connect_now(&mut self, ctx: &mut Ctx<Self>) {
        debug_assert!(self.avr.is_none() && self.timers.connect.is_none());
        self.set_status(DeviceStatus::Connecting);
        self.retry_at_once = false;
        self.attempt.send_modify(|a| *a += 1);
        let attempt = *self.attempt.borrow();
        // Values from before the connect are not valid anymore. Commands can run before the start
        // ends, so they are cleared now.
        self.expected.clear();
        let cfg = Arc::clone(&self.cfg);
        let version = self.cfg_version;
        let start = Instant::now();
        let known = (!self.look_up && !self.cfg.address.is_empty())
            .then(|| self.cfg.info().cloned())
            .flatten();

        let addr = self.me.clone();
        let last = self.connect_times.fastest();
        let fut = connect_avr(cfg, known, last, move |avr| {
            addr.send(InternalMsg::Early(attempt, avr));
        });
        let handle = ctx.spawn(fut, move |result, act: &mut Self, ctx| {
            act.timers.connect = None;
            if *act.attempt.borrow() != attempt {
                debug!(
                    "[{}] result of an old connect attempt ignored",
                    act.cfg.name
                );
                if let Ok(connected) = result {
                    connected.started.stop();
                }
                return;
            }
            match result {
                Ok(connected) if act.want && act.status == DeviceStatus::Connecting => {
                    act.on_connected(connected, version, start, ctx);
                }
                // Not wanted anymore, or the status changed. No connect runs now, so `Connecting`
                // becomes `Disconnected`: the next request for the receiver can then connect.
                Ok(connected) => {
                    debug_assert!(false, "a connect ended while it was not wanted");
                    if act.status == DeviceStatus::Connecting {
                        act.set_status(DeviceStatus::Disconnected);
                    }
                    connected.started.stop();
                }
                Err(e) => {
                    match e {
                        Some(e) => warn!("[{}] connect failed: {e}", act.cfg.name),
                        None => info!("[{}] not found on the network", act.cfg.name),
                    }
                    act.connect_failed(start, ctx);
                }
            }
        });
        self.timers.connect = Some(handle);
    }

    /// A connect failed or did not find the receiver. While wanted, the entities become
    /// unavailable. After a [`Self::start_connect_for_remote`] while it ran, a new count of
    /// attempts starts at once, see [`Self::connect_anew`]: a Remote wants the receiver now. The
    /// close then keeps a remote run that waits for the connect and a hold whose first send
    /// still waits (for the connect or for the command before it), see
    /// [`CloseKind::ConnectRetry`]: they go on with the next connect. Else the next connect
    /// waits for the reconnect timer. `start` is the start of the connect.
    pub(super) fn connect_failed(&mut self, start: Instant, ctx: &mut Ctx<Self>) {
        if self.retry_at_once && self.want {
            self.lost_connection_for(CloseKind::ConnectRetry, ctx);
            info!(
                "[{}] connect asked during the failed connect, connecting again",
                self.cfg.name
            );
            self.connect_anew(ctx);
        } else {
            self.lost_connection(ctx);
            self.schedule_reconnect(start, ctx);
        }
    }

    /// Stop a running connect.
    fn cancel_connect(&mut self, ctx: &mut Ctx<Self>) {
        if let Some(handle) = self.timers.connect.take() {
            ctx.cancel(handle);
            debug!("[{}] connect canceled", self.cfg.name);
        }
    }

    fn on_connected(
        &mut self,
        connected: Connected,
        version: u64,
        start: Instant,
        ctx: &mut Ctx<Self>,
    ) {
        self.generation += 1;
        let generation = self.generation;
        self.preset_seen = false;
        self.power_filter_read = false;
        let Connected {
            avr,
            changes,
            address,
            started,
            took,
        } = connected;
        info!(
            "[{}] connected in {} ms",
            self.cfg.name,
            start.elapsed().as_millis()
        );
        self.connected_at = Some(Instant::now());
        // A connect that works starts a new count of failed attempts.
        self.attempts = 0;
        self.look_up = false;
        self.keep_state = false;
        self.http_ok = true;
        self.http_checked = true;
        self.telnet_up = self.cfg.use_telnet && avr.is_telnet_connected();
        self.names_asked = 0;
        // The live receiver goes to `self.avr`. An early receiver of a start that failed closes
        // when it is dropped.
        self.set_early(None, Some(&avr));
        self.paused = false;
        // The list of the receiver can be another one now. With telnet, the list can still come.
        self.sound_mode = None;
        self.sound_groups = !self.cfg.use_telnet;
        let mut changed = self.update_address(address, version);
        // After `update_address`: `took` is a time of the new address.
        self.connect_times.add(took);
        changed |= self.update_receiver_info(&avr.info(), version);
        // One save for the address and the values.
        if changed {
            self.send_config();
        }

        ctx.spawn_stream(BroadcastStream::new(changes), move |change, act, ctx| {
            act.changed(generation, change.ok(), ctx);
        });
        // The value of this connection: the configuration can change while it lives.
        let telnet = self.cfg.use_telnet;
        if let Some(old) = self.start_stopper.replace(started.stopper()) {
            old.stop();
        }
        self.timers.pages = Some(ctx.spawn(
            discovery::after_start(
                GatedAvr::new(avr.clone(), self.gate.clone()),
                started,
                telnet,
                self.cfg.name.clone(),
                self.page_retry_delay,
                start_events(self.me.clone(), generation, version),
            ),
            move |(), act: &mut Self, ctx| {
                if act.generation == generation {
                    act.note_http_reads();
                    // Without telnet, no `StartSynced` comes: the pages of the start are in.
                    if !telnet {
                        let _ = act.start_answered(ctx);
                    }
                }
            },
        ));
        if self.cfg.use_telnet {
            let status = WatchStream::from_changes(avr.telnet_status());
            ctx.spawn_stream(status, move |s, act, ctx| {
                act.link_changed(generation, s == TelnetStatus::Connected, ctx);
            });
            // The stream gives the current value first, then each change.
            let absent = WatchStream::new(avr.watch_absent());
            ctx.spawn_stream(absent, move |_, act, _| {
                act.absent_values_changed(generation);
            });
            if !self.telnet_up {
                let fast_until = start + discovery::NETWORK_RETRY_TIMEOUT;
                let wake = Rc::new(Notify::new());
                let keep = discovery::keep_telnet(
                    avr.clone(),
                    fast_until,
                    self.cfg.name.clone(),
                    Rc::clone(&wake),
                );
                // It ends when the telnet task of the library runs: that task keeps telnet from
                // then on.
                let handle = ctx.spawn(keep, |(), act: &mut Self, _| act.timers.telnet = None);
                self.timers.telnet = Some((handle, wake));
            }
        }
        // Without telnet events, the state is read over HTTP. This also covers a telnet connection
        // that is down.
        self.timers.poll = Some(ctx.run_interval(self.poll_interval, Self::poll_http));
        if let Some(every) = self.signal_every() {
            // Half a poll time after the reads of the state, so that their requests do not wait
            // for each other. `signal_every` is a multiple of the poll time.
            self.timers.signal = Some(ctx.run_later(self.poll_interval / 2, move |act, ctx| {
                if act.generation == generation {
                    act.timers.signal = Some(ctx.run_interval(every, Self::poll_signal));
                }
            }));
        }

        self.connect_web_port = avr.info().web_interface_port;
        self.failed_pages.connected();
        self.avr = Some(avr);
        // A probe can have been stored during the connect.
        self.absent_changed();
        self.set_status(DeviceStatus::Connected);
        self.watch_heos(ctx);
        self.start_first_emit(ctx);
        self.on_probe(ProbeEvent::Connected, ctx);
        // A command that selected a speaker preset or a filter slot during the start has set the
        // mark.
        self.read_old_filter(ctx);
    }

    /// [`Self::lost_connection_for`] with [`CloseKind::Plain`].
    pub(super) fn lost_connection(&mut self, ctx: &mut Ctx<Self>) {
        self.lost_connection_for(CloseKind::Plain, ctx);
    }

    /// Drop the connection, with `kind` for [`Self::close_for`], and mark the entities
    /// unavailable. Without `want`, a `Disconnect` waits for a running command: the loss is
    /// handled as that disconnect, and the entities keep their state.
    fn lost_connection_for(&mut self, kind: CloseKind, ctx: &mut Ctx<Self>) {
        self.close_for(kind, ctx);
        self.set_status(DeviceStatus::Disconnected);
        if !self.want {
            return;
        }
        self.keep_state = false;
        self.emit();
    }

    /// Close the connection, cancel the timers and reads of it and stop the start task of the
    /// library. Dropping the `Avr` closes telnet and HEOS gracefully in the background, when the
    /// last task that holds it ends. Commands, telnet asks and the other tasks of the library end
    /// on their own. A remote run is stopped: it ends before its next step. With
    /// [`CloseKind::ConnectRetry`], a remote run that waits for the connect and a hold whose
    /// first send still waits (for the connect or for the command before it) are kept.
    ///
    /// It ends the wait for HEOS. Without `want`, a first send that waits for HEOS goes out
    /// first: with a link or `keep_state` it has the state of this connection, else the
    /// entities are unavailable.
    pub(super) fn close(&mut self, ctx: &mut Ctx<Self>) {
        self.close_for(CloseKind::Plain, ctx);
    }

    /// [`Self::close`], with what `kind` keeps.
    fn close_for(&mut self, kind: CloseKind, ctx: &mut Ctx<Self>) {
        debug_assert!(kind == CloseKind::Plain || (self.want && self.avr.is_none()));
        // Names that came before the close are saved now: the next connection may not ask again.
        if let Some(handle) = self.timers.names.take() {
            ctx.cancel(handle);
            self.save_names();
        }
        // After the names: their send waits for HEOS too.
        let waited = std::mem::take(&mut self.heos_wait);
        if waited && !self.want {
            self.emit();
        }
        self.generation += 1;
        self.attempt.send_modify(|a| *a += 1);
        match kind {
            // A remote run holds the old `Avr`: it ends before its next step.
            CloseKind::Plain => self.stop_runs(),
            // No connection existed, so no remote run holds an `Avr`. A repeat on the receiver
            // of the failed connect ends.
            CloseKind::ConnectRetry => self.stop_sends(),
        }
        self.stale_config = false;
        self.connected_at = None;
        // The `Avr` owns the HEOS connection.
        self.drop_heos();
        self.telnet_up = false;
        self.http_ok = false;
        self.http_checked = false;
        self.polling = false;
        self.poll_failures = 0;
        self.signal_polling = false;
        self.refreshing = false;
        // An older connect attempt must not run on: it would read the receiver in parallel with
        // the next one.
        self.cancel_connect(ctx);
        if let Some(stopper) = self.start_stopper.take() {
            stopper.stop();
        }
        // No `..`: a new timer field must be handled here.
        let Timers {
            // Canceled by `cancel_connect` above.
            connect: _,
            // Kept: a planned reconnect is not part of the connection.
            reconnect: _,
            poll,
            poll_read,
            signal,
            signal_read,
            refresh,
            pages,
            telnet,
            // Canceled at the start of `close`.
            names: _,
            heos_limit,
            start_limit,
        } = &mut self.timers;
        for handle in [
            heos_limit.take(),
            start_limit.take(),
            poll.take(),
            poll_read.take(),
            signal.take(),
            signal_read.take(),
            refresh.take(),
            pages.take(),
            telnet.take().map(|(handle, _)| handle),
        ]
        .into_iter()
        .flatten()
        {
            ctx.cancel(handle);
        }
        self.set_early(None, None);
        if let Some(avr) = self.avr.take() {
            // Keep the last state for the entities.
            self.last = avr.snapshot();
        }
        // After the connection is gone: a waiting setup ask sees the actor without it.
        self.on_probe(ProbeEvent::Closed, ctx);
    }

    /// Connect again after the [`retry_policy`] delay for the failed attempts in a row, counted
    /// with this one. The delay counts from `since`, the start of the connect that failed. The
    /// wait is at least the [`RetryPolicy::min_gap`] of that policy.
    fn schedule_reconnect(&mut self, since: Instant, ctx: &mut Ctx<Self>) {
        if !self.want {
            return;
        }
        // A connect starts only after this timer has run or was canceled.
        debug_assert!(self.timers.reconnect.is_none());
        self.attempts = self.attempts.saturating_add(1);
        let wait = reconnect_wait(self.attempts, since.elapsed(), jitter());
        debug!("[{}] reconnect in {} ms", self.cfg.name, wait.as_millis());
        self.timers.reconnect = Some(ctx.run_later(wait, |act, ctx| {
            act.timers.reconnect = None;
            act.connect(ctx);
        }));
    }

    /// Close the connection and connect again at once, with a new count of attempts, see
    /// [`Self::connect_anew`]. The status goes to `Connecting`, not `Disconnected`. If the
    /// receiver answered, the entities keep their state through this connect (`keep_state`).
    /// Only a failed connect makes them unavailable, see [`Self::connect_failed`]. Without
    /// `want`, it closes the connection: that is the disconnect.
    pub(super) fn reconnect_now(&mut self, ctx: &mut Ctx<Self>) {
        // Before `close`: it clears `http_ok` and `telnet_up`.
        self.keep_state |= self.linked();
        self.close(ctx);
        if !self.want {
            self.set_status(DeviceStatus::Disconnected);
            return;
        }
        self.connect_anew(ctx);
    }

    /// Start a new count of attempts: stop the reconnect timer, reset the count and connect. The
    /// caller has checked that there is no connection and that no connect runs.
    fn connect_anew(&mut self, ctx: &mut Ctx<Self>) {
        if let Some(handle) = self.timers.reconnect.take() {
            ctx.cancel(handle);
        }
        self.attempts = 0;
        self.connect_now(ctx);
    }

    /// Start a connect if none runs. During the wait of a `Disconnect`, see
    /// [`Self::want_again`].
    pub(super) fn start_connect(&mut self, ctx: &mut Ctx<Self>) {
        if !self.want && self.avr.is_some() {
            self.want_again(ctx);
            return;
        }
        self.want = true;
        if self.status == DeviceStatus::Disconnected {
            self.connect_anew(ctx);
        }
    }

    /// [`Self::start_connect`] for a Remote that wants the receiver now, for example after it
    /// woke. If a connect runs, the count of failed attempts starts again, and if that connect
    /// fails, the next one starts at once, see [`Self::connect_failed`]. With a live receiver it
    /// also ends the wait before the next telnet try, see [`Self::wake_telnet`].
    pub(super) fn start_connect_for_remote(&mut self, ctx: &mut Ctx<Self>) {
        if self.timers.connect.is_some() {
            self.retry_at_once = true;
            self.attempts = 0;
        }
        self.start_connect(ctx);
        self.wake_telnet(ctx);
    }

    /// Who ends the wait before the next telnet try when a Remote wants the receiver now, see
    /// [`Self::wake_telnet`]. `None` without a live receiver, while the receiver is not wanted,
    /// in HTTP mode, or while the telnet status of the library is connected. That status stays
    /// connected for a link that died until the library sees the loss.
    pub(super) fn telnet_wake(&self) -> Option<TelnetWake> {
        let avr = self.avr.as_ref()?;
        if !self.want || !self.cfg.use_telnet || avr.is_telnet_connected() {
            return None;
        }
        Some(if self.timers.telnet.is_some() {
            TelnetWake::KeepTelnet
        } else {
            TelnetWake::Library
        })
    }

    /// End the wait before the next telnet try, see [`Self::telnet_wake`], so that telnet comes
    /// back soon after a Remote wakes while the driver stayed connected. While
    /// `discovery::keep_telnet` runs, this wakes it, and its doc gives the rules. Else it calls
    /// `Avr::telnet_connect`, which asks the telnet task of the library to end its wait, as the
    /// doc of that call says.
    fn wake_telnet(&self, ctx: &mut Ctx<Self>) {
        let Some(how) = self.telnet_wake() else {
            return;
        };
        debug!("[{}] telnet down, ending the reconnect wait", self.cfg.name);
        match how {
            TelnetWake::KeepTelnet => {
                if let Some((_, wake)) = &self.timers.telnet {
                    wake.notify_one();
                }
            }
            TelnetWake::Library => {
                let Some(avr) = self.avr.clone() else { return };
                // The library returns at once while its task runs.
                ctx.spawn(
                    async move { avr.telnet_connect().await },
                    |result, act: &mut Self, _| {
                        if let Err(e) = result {
                            debug!("[{}] telnet connect failed: {e}", act.cfg.name);
                        }
                    },
                );
            }
        }
    }

    /// Start a connect for a command if there is no connection. While a `Disconnect` waits for
    /// a running command, the connection is kept.
    ///
    /// While a retry after a failed connect is pending, a command starts no connect and fails at
    /// once. A receiver that is off is the normal case, so a key press must not start connect
    /// tries. The retry timer or a `Connect` of the Remote brings the connection back.
    pub(super) fn connect_for_command(&mut self, ctx: &mut Ctx<Self>) {
        // The core can send a command before `exit_standby`.
        let backoff = self.want && self.timers.reconnect.is_some();
        if self.avr.is_none() && self.status == DeviceStatus::Disconnected && !backoff {
            debug!("[{}] command while disconnected, connecting", self.cfg.name);
            self.start_connect(ctx);
        } else if !self.want && self.avr.is_some() {
            debug!(
                "[{}] command during disconnect, connection kept",
                self.cfg.name
            );
            self.want_again(ctx);
        }
    }

    /// Whether the telnet connection is up now, as the library sees it. `telnet_up` follows the
    /// link events, which can come later.
    pub(super) fn telnet_connected_now(&self) -> bool {
        self.avr
            .as_ref()
            .is_some_and(|avr| avr.is_telnet_connected())
    }

    /// Read what only HTTP gives and the extra values after a telnet reconnect, if no such read
    /// runs. Its end is [`ProbeEvent::RelinkSynced`].
    pub(super) fn relink_refresh(&mut self, ctx: &mut Ctx<Self>) {
        if self.refreshing {
            return;
        }
        let Some(avr) = self.gated() else { return };
        self.refreshing = true;
        let generation = self.generation;
        let read = async move {
            if let Err(e) = avr.update().await {
                debug!("read after reconnect failed: {e}");
            }
            discovery::read_extra_values(&avr).await;
        };
        let handle = ctx.spawn(read, move |(), act: &mut Self, ctx| {
            if act.generation == generation {
                act.refreshing = false;
                act.timers.refresh = None;
                act.on_probe(ProbeEvent::RelinkSynced, ctx);
            }
        });
        self.timers.refresh = Some(handle);
    }

    /// Keep the connection during the wait of a `Disconnect`. After a setup change in the wait,
    /// connects again with the new values.
    fn want_again(&mut self, ctx: &mut Ctx<Self>) {
        self.want = true;
        if self.stale_config {
            self.reconnect_for_config(ctx);
        }
        // A setup ask that waits for the end of the disconnect can start now.
        self.setup_step(ctx);
    }

    /// Connect again at once after a setup change, see [`Self::reconnect_now`].
    pub(super) fn reconnect_for_config(&mut self, ctx: &mut Ctx<Self>) {
        info!("[{}] configuration changed, reconnecting", self.cfg.name);
        // A command from before the change is not sent again on the new connection.
        self.disconnects += 1;
        self.reconnect_now(ctx);
    }
}

/// Who ends the wait before the next telnet connect, see [`DenonActor::telnet_wake`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TelnetWake {
    /// `discovery::keep_telnet` runs: telnet was not open at the end of the start.
    KeepTelnet,
    /// The telnet task of the library, through `Avr::telnet_connect`.
    Library,
}

/// Longest wait between two connects after failed tries in a row. Shorter than the library's
/// default, so that a receiver that is back is found again within a few seconds.
const RECONNECT_MAX_DELAY: Duration = Duration::from_secs(5);

/// The retry policy of a receiver: the library's default with [`RECONNECT_MAX_DELAY`] as the
/// longest delay.
pub(super) fn retry_policy() -> RetryPolicy {
    let policy = RetryPolicy::default();
    policy.with_backoff(policy.initial(), RECONNECT_MAX_DELAY)
}

/// The wait before the next connect after `failed` attempts in a row. `elapsed` is the time since
/// the start of the connect that failed. `sample` is a random number in `0.0..1.0` for the jitter,
/// see [`RetryPolicy::delay`].
pub(super) fn reconnect_wait(failed: u32, elapsed: Duration, sample: f64) -> Duration {
    let policy = retry_policy();
    policy
        .delay(failed, sample)
        .saturating_sub(elapsed)
        .max(policy.min_gap())
}

/// A random number in `0.0..1.0` for the delay of [`retry_policy`]. The standard library seeds each
/// `RandomState` anew.
pub(super) fn jitter() -> f64 {
    let random = RandomState::new().build_hasher().finish();
    // The upper 53 bits: what a float holds exactly.
    (random >> 11) as f64 / (1_u64 << 53) as f64
}

/// The events of `discovery::after_start` for the connection `generation`, as messages of the
/// actor to itself. `version` is the configuration version of the connect.
fn start_events(
    addr: OwnAddr,
    generation: u64,
    version: u64,
) -> discovery::StartEvents<impl FnOnce(Info), impl FnOnce(), impl FnOnce()> {
    let (changed, web_unreachable, synced) = (addr.clone(), addr.clone(), addr);
    discovery::StartEvents {
        changed: move |info| {
            let info = Box::new(info);
            changed.send(InternalMsg::InfoChanged(generation, version, info));
        },
        web_unreachable: move || web_unreachable.send(InternalMsg::WebUnreachable(generation)),
        synced: move || synced.send(InternalMsg::StartSynced(generation)),
    }
}

/// Find the receiver and start it. Retries network errors fast, which covers the short Wi-Fi
/// drop of the Remote after wake-up. `Err(None)` means the receiver is not on the network.
///
/// With `known`, the stored values and address are used and nothing is looked up. The start
/// checks them, also that it is the same receiver. If that start fails, the receiver is looked up
/// at once.
///
/// The tries of the identify and the start have a time limit from `last`, the fastest of the last
/// starts, see [`discovery::Stall`]. The search on the network has none.
///
/// `early` gets the receiver before its start: commands that do not read the state can use it.
async fn connect_avr(
    cfg: Arc<DeviceConfig>,
    known: Option<Info>,
    last: Option<Duration>,
    early: impl Fn(Arc<Avr>),
) -> Result<Connected, Option<AvrError>> {
    let deadline = Instant::now() + discovery::NETWORK_RETRY_TIMEOUT;
    let mut stall = discovery::Stall::new(last);
    if let Some(info) = known {
        let avr = discovery::connect_known(
            &cfg.address,
            info,
            cfg.missing,
            cfg.signal_secs(),
            cfg.absent(),
        )
        .await
        .map_err(Some)?;
        match start_avr(avr, None, cfg.use_telnet, deadline, &mut stall, &early).await {
            Ok(connected) => return Ok(connected),
            // The address or the values can be old.
            Err(e) => debug!("[{}] connect with the stored values failed: {e}", cfg.name),
        }
    }
    let (avr, address) = look_up(&cfg, deadline, &mut stall).await?;
    start_avr(avr, address, cfg.use_telnet, deadline, &mut stall, &early)
        .await
        .map_err(Some)
}

/// Start the receiver and subscribe to its changes. `early` gets the receiver before the start.
async fn start_avr(
    avr: Avr,
    address: Option<String>,
    telnet: bool,
    deadline: Instant,
    stall: &mut discovery::Stall,
    early: impl Fn(Arc<Avr>),
) -> Result<Connected, AvrError> {
    let avr = Arc::new(avr);
    // Subscribe before the start, so that no change is missed.
    let changes = avr.changes();
    early(avr.clone());
    let (started, took) = discovery::start_retry(&avr, telnet, deadline, stall).await?;
    Ok(Connected {
        avr,
        changes,
        address,
        started,
        took,
    })
}

/// Identify the receiver at the stored address, else at the addresses of the host name, else search
/// for it. Also gives the address if it is not the one of the configuration.
///
/// Another receiver at the stored address is not used: the receiver is then searched by its MAC
/// address or serial number.
async fn look_up(
    cfg: &DeviceConfig,
    deadline: Instant,
    stall: &mut discovery::Stall,
) -> Result<(Avr, Option<String>), Option<AvrError>> {
    let mut address = None;
    let mut found = None;
    let mut last_error = None;
    let known = Some(discovery::Known::of(cfg));
    // The last good address first.
    if !cfg.address.is_empty() {
        match discovery::identify_retry(&cfg.address, known, deadline, stall).await {
            Ok(avr) => match other_receiver(cfg, &avr.info()) {
                Some(e) => {
                    info!("[{}] {e}", cfg.name);
                    last_error = Some(e);
                }
                None => found = Some(avr),
            },
            Err(e) => {
                debug!("[{}] last address failed: {e}", cfg.name);
                last_error = Some(e);
            }
        }
    }
    // The host name can point to a new address.
    if found.is_none()
        && let Some(host) = cfg.host.as_deref().filter(|h| *h != cfg.address)
        && let Some((avr, ip)) =
            identify_by_name(cfg, host, known, deadline, stall, &mut last_error).await
    {
        address = Some(ip);
        found = Some(avr);
    }
    // The address can have changed: search for the MAC address or serial number.
    if found.is_none() {
        let receivers = discovery::discover_for(cfg).await.map_err(Some)?;
        let Some(receiver) = discovery::find(cfg, &receivers) else {
            return Err(last_error);
        };
        let avr = discovery::identify_retry(&receiver.host, known, deadline, stall)
            .await
            .map_err(Some)?;
        if let Some(e) = other_receiver(cfg, &avr.info()) {
            return Err(Some(e));
        }
        address = Some(receiver.host.clone());
        found = Some(avr);
    }
    Ok((found.ok_or(last_error)?, address))
}

/// Resolve the host name and identify the receiver at its addresses, but not at the stored one.
/// Gives the receiver and its address. The checks are the ones of the stored address. A failed
/// identify goes to `last_error`.
///
/// The stored address can take all the time until `deadline`: the name then gets
/// [`discovery::NETWORK_RETRY_TIMEOUT`] from now for the resolve and the identify.
async fn identify_by_name(
    cfg: &DeviceConfig,
    host: &str,
    known: Option<discovery::Known>,
    deadline: Instant,
    stall: &mut discovery::Stall,
    last_error: &mut Option<AvrError>,
) -> Option<(Avr, String)> {
    let deadline = deadline.max(Instant::now() + discovery::NETWORK_RETRY_TIMEOUT);
    let ips = match timeout_at(deadline, discovery::resolve(host)).await {
        Ok(Ok(ips)) => ips,
        Ok(Err(e)) => {
            info!("[{}] host name {host} not resolved: {e}", cfg.name);
            return None;
        }
        Err(_) => {
            info!("[{}] host name {host} not resolved in time", cfg.name);
            return None;
        }
    };
    info!("[{}] host name {host} resolved to {ips:?}", cfg.name);
    for ip in ips.into_iter().filter(|ip| *ip != cfg.address) {
        match discovery::identify_retry(&ip, known, deadline, stall).await {
            Ok(avr) => match other_receiver(cfg, &avr.info()) {
                Some(e) => {
                    info!("[{}] {e}", cfg.name);
                    *last_error = Some(e);
                }
                None => return Some((avr, ip)),
            },
            Err(e) => {
                debug!("[{}] address {ip} of {host} failed: {e}", cfg.name);
                *last_error = Some(e);
            }
        }
    }
    None
}

/// The web pages that answered 500 to both tries on the connects of the actor. A busy receiver
/// sometimes answers 500, so a page counts as missing only if it failed on an earlier connect
/// too.
#[derive(Debug, Default)]
pub(super) struct FailedPages {
    /// The pages that failed on a connect.
    seen: WebPages,
    /// `seen` at the connect of the current connection.
    before: WebPages,
}

impl FailedPages {
    /// A new connection starts.
    pub(super) const fn connected(&mut self) {
        self.before = self.seen;
    }

    /// Forget all failed pages.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Take the pages that failed on the current connection. Gives the ones that failed on an
    /// earlier connect too.
    pub(super) fn take(&mut self, failed: WebPages) -> WebPages {
        self.seen |= failed;
        failed & self.before
    }
}

/// An error if the receiver is not the one of the configuration. A receiver that gives neither id
/// is used.
pub(super) fn other_receiver(cfg: &DeviceConfig, info: &Info) -> Option<AvrError> {
    let same = cfg.same_receiver(info.ids());
    (same == Some(false)).then(|| {
        AvrError::InvalidRequest(format!(
            "another receiver answers at {}: serial {:?}, MAC {:?}",
            info.host, info.serial_number, info.mac_address
        ))
    })
}

impl DenonActor {
    /// The connection cannot read the web interface: connect again at once, so that the library
    /// looks for the port, see [`Self::reconnect_now`]. The generation tells which connection
    /// sent it.
    pub(super) fn web_unreachable(&mut self, generation: u64, ctx: &mut Ctx<Self>) {
        if generation == self.generation && self.forget_web_interface_port() {
            self.reconnect_now(ctx);
        }
    }

    /// The answers of the start are in. The generation tells which connection sent it.
    pub(super) fn start_synced(&mut self, generation: u64, ctx: &mut Ctx<Self>) {
        if generation != self.generation {
            return;
        }
        // A receiver without a list has sent none until now: the groups are the choices.
        self.sound_groups = true;
        self.note_http_reads();
        self.ask_names();
        // The send at the end of the start has all entities.
        if !self.start_answered(ctx) {
            self.schedule_emit(ctx);
        }
        self.on_probe(ProbeEvent::Synced, ctx);
    }

    /// A running connect has a receiver that takes commands, before its start ends. It has the
    /// attempt of the connect.
    pub(super) fn early(&self, attempt: u64, avr: Arc<Avr>) {
        // A receiver of an attempt that `close` has ended, or one that comes after the connect
        // result, is dropped. It closes unless it is the live receiver in `self.avr`. A newer
        // receiver of the same attempt replaces the one of a start that failed.
        if attempt == *self.attempt.borrow() && self.want && self.status == DeviceStatus::Connecting
        {
            self.set_early(Some(avr), None);
        }
    }

    /// Set the receiver of the running connect to `early`. When the one before is another
    /// receiver and not `live` either, it is not used anymore: `early_end` gets a new value.
    pub(super) fn set_early(&self, early: Option<Arc<Avr>>, live: Option<&Arc<Avr>>) {
        let kept = |old: &Arc<Avr>| {
            early.as_ref().is_some_and(|e| Arc::ptr_eq(e, old))
                || live.is_some_and(|l| Arc::ptr_eq(l, old))
        };
        let ends = self
            .early_tx
            .borrow()
            .as_ref()
            .is_some_and(|old| !kept(old));
        self.early_tx.send_replace(early);
        if ends {
            self.early_end.send_replace(());
        }
    }

    /// The link to the receiver went up (`up`) or down. The generation tells which connection
    /// sent it.
    fn link_changed(&mut self, generation: u64, up: bool, ctx: &mut Ctx<Self>) {
        #[cfg(test)]
        if self.probe.skip_links {
            return;
        }
        if generation != self.generation || self.telnet_up == up {
            return;
        }
        info!(
            "[{}] telnet {}",
            self.cfg.name,
            if up { "connected" } else { "disconnected" }
        );
        self.telnet_up = up;
        // The state can miss a change of the Dirac Live filter while telnet is down. The filter
        // is read again when telnet is back.
        if up {
            self.read_old_filter(ctx);
        } else {
            self.expected.filter.set();
        }
        self.on_probe(ProbeEvent::Link(up), ctx);
        if up {
            // The failed reads over HTTP count only while telnet is down.
            self.poll_failures = 0;
            self.names_asked = 0;
            self.ask_names();
        }
        // After a reconnect, the library asks for its own groups again. The driver reads what only
        // HTTP gives and its extra values: asking for all groups again would repeat the queries.
        if up {
            self.relink_refresh(ctx);
        }
        // While telnet is down, the state is read over HTTP. The signal waits for a read that
        // works: `http_ok` can be old.
        if !up {
            self.http_checked = false;
            self.poll_http(ctx);
        }
        self.schedule_emit(ctx);
    }

    /// See [`DeviceMsg::StandbyEnded`]. The command that woke the Remote can wait in the same
    /// mailbox batch, so only what sends from before ends, see [`Self::stop_sends`]. It does
    /// not raise `disconnects`, does not clear `want`, and closes nothing. Then as
    /// [`DeviceMsg::Connect`]: the connect for a Remote ends a reconnect wait and keeps a running
    /// connect.
    ///
    /// [`DeviceMsg::StandbyEnded`]: crate::device::DeviceMsg::StandbyEnded
    /// [`DeviceMsg::Connect`]: crate::device::DeviceMsg::Connect
    pub(super) fn standby_ended(&mut self, ctx: &mut Ctx<Self>) {
        debug!(
            "[{}] standby ended before it was seen, the runs that send end",
            self.cfg.name
        );
        self.stop_sends();
        self.start_connect_for_remote(ctx);
    }

    /// Disconnect, and stay disconnected, see [`DeviceMsg::Disconnect`].
    ///
    /// [`DeviceMsg::Disconnect`]: crate::device::DeviceMsg::Disconnect
    pub(super) fn disconnect(&mut self, ctx: &mut Ctx<Self>) {
        self.disconnects += 1;
        // The repeat of a held button and the remote runs end at once, also when a connect or
        // command that comes during the wait below keeps the connection.
        self.stop_runs();
        // Not connected and not asked to connect: nothing to end. The entities keep their shown
        // state.
        if !self.want && self.avr.is_none() && self.status == DeviceStatus::Disconnected {
            return;
        }
        self.want = false;
        // The other timers stop in `close`: a connect that is asked for during the wait below
        // keeps the connection and needs them.
        self.cancel_connect(ctx);
        if let Some(handle) = self.timers.reconnect.take() {
            ctx.cancel(handle);
        }
        // Asked for, for example at standby: with a live link, the entities keep their state.
        // Only a lost connection makes them unavailable.
        self.keep_state |= self.linked();
        if self.avr.is_none() {
            self.close(ctx);
            self.set_status(DeviceStatus::Disconnected);
            return;
        }
        // A command that is running, for example power off before standby, is sent first.
        let lock = self.cmd_lock.clone();
        let disconnects = self.disconnects;
        let wait = async move { timeout(DISCONNECT_WAIT, lock.lock_owned()).await.ok() };
        ctx.spawn(wait, move |guard, act: &mut Self, ctx| {
            drop(guard);
            // A connect or command that came meanwhile keeps the connection. A later
            // `Disconnect` closes the connection itself.
            if act.want {
                // The connection was kept. Like after a connect: a lost link makes the
                // entities unavailable. Without a connection, a connect runs or has
                // failed: `on_connected` and `lost_connection` set the state.
                if act.avr.is_some() {
                    act.keep_state = false;
                    if !act.linked() {
                        act.schedule_emit(ctx);
                    }
                }
            } else if act.disconnects == disconnects {
                act.close(ctx);
                act.set_status(DeviceStatus::Disconnected);
            }
        });
    }
}
