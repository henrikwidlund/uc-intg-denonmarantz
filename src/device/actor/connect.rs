// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Connect, reconnect, look up and close of the receiver connection.

use super::probe::ProbeEvent;
use super::state::HEOS_PENDING;
use super::{AbsentChanged, Changed, Connected, Connecting, DenonActor, InfoChanged, Timers};
use crate::config_store::DeviceConfig;
use crate::device::discovery::{self, GatedAvr};
use crate::device::{Connect, DeviceStatus, Disconnect, Stop};
use actix::prelude::*;
use denon_marantz::{Avr, Error as AvrError, Info, TelnetStatus, WebPages};
use futures::StreamExt;
use log::{debug, info, warn};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::{timeout, timeout_at};
use tokio_stream::wrappers::{BroadcastStream, WatchStream};

const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// A connection that stayed up this long resets the reconnect delay.
const STABLE_CONNECTION: Duration = Duration::from_secs(60);
/// A disconnect waits at most this long for a command that is running.
const DISCONNECT_WAIT: Duration = Duration::from_secs(2);

/// The link to the receiver went up or down.
#[derive(Message)]
#[rtype(result = "()")]
struct LinkChanged(u64, bool);

/// The answers of the start are in. The generation tells which connection sent it.
#[derive(Message)]
#[rtype(result = "()")]
struct StartSynced(u64);

/// The start could not connect to the web interface. The generation tells which connection sent it.
#[derive(Message)]
#[rtype(result = "()")]
struct WebUnreachable(u64);

/// A running connect has a receiver that takes commands, before its start ends. It has the
/// attempt of the connect.
#[derive(Message)]
#[rtype(result = "()")]
struct Early(u64, Arc<Avr>);

impl DenonActor {
    /// The status and the attempt of the first connect after a connect request, while it runs.
    /// Commands wait for it. A retry after a failure does not count: the receiver is not reachable,
    /// so a command fails at once and does not wait.
    pub(super) fn running_connect(&self) -> Option<Connecting> {
        (self.avr.is_none()
            && self.attempts == 0
            && *self.status_tx.borrow() == DeviceStatus::Connecting)
            .then(|| Connecting {
                status: self.status_tx.subscribe(),
                attempt: self.attempt.subscribe(),
            })
    }

    pub(super) fn connect(&mut self, ctx: &mut Context<Self>) {
        if !self.want
            || matches!(
                self.status,
                DeviceStatus::Connecting | DeviceStatus::Connected
            )
        {
            return;
        }
        self.set_status(DeviceStatus::Connecting);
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

        let addr = ctx.address();
        let last = self.connect_times.fastest();
        let fut = connect_avr(cfg, known, last, move |avr| {
            addr.do_send(Early(attempt, avr));
        });
        let handle = ctx.spawn(fut.into_actor(self).map(move |result, act, ctx| {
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
                Ok(connected) => connected.started.stop(),
                Err(e) => {
                    match e {
                        Some(e) => warn!("[{}] connect failed: {e}", act.cfg.name),
                        None => info!("[{}] not found on the network", act.cfg.name),
                    }
                    act.lost_connection(ctx);
                    act.schedule_reconnect(ctx);
                }
            }
        }));
        self.timers.connect = Some(handle);
    }

    /// Stop a running connect.
    fn cancel_connect(&mut self, ctx: &mut Context<Self>) {
        if let Some(handle) = self.timers.connect.take() {
            ctx.cancel_future(handle);
            debug!("[{}] connect canceled", self.cfg.name);
        }
    }

    fn on_connected(
        &mut self,
        connected: Connected,
        version: u64,
        start: Instant,
        ctx: &mut Context<Self>,
    ) {
        self.generation += 1;
        let generation = self.generation;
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
        self.look_up = false;
        self.keep_state = false;
        self.http_ok = true;
        self.http_checked = true;
        self.telnet_up = self.cfg.use_telnet && avr.is_telnet_connected();
        self.names_asked = 0;
        // The live receiver goes to `self.avr`. An early receiver of a start that failed closes
        // when it is dropped.
        self.early_tx.send_replace(None);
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

        ctx.add_message_stream(
            BroadcastStream::new(changes).map(move |change| Changed(generation, change.ok())),
        );
        let addr = ctx.address();
        // The value of this connection: the configuration can change while it lives.
        let telnet = self.cfg.use_telnet;
        if let Some(old) = self.start_stopper.replace(started.stopper()) {
            old.stop();
        }
        self.timers.pages = Some(
            ctx.spawn(
                discovery::after_start(
                    GatedAvr::new(avr.clone(), self.gate.clone()),
                    started,
                    telnet,
                    self.cfg.name.clone(),
                    self.page_retry_delay,
                    discovery::StartEvents {
                        changed: {
                            let addr = addr.clone();
                            move |info| addr.do_send(InfoChanged(generation, version, info))
                        },
                        web_unreachable: {
                            let addr = addr.clone();
                            move || addr.do_send(WebUnreachable(generation))
                        },
                        synced: move || addr.do_send(StartSynced(generation)),
                    },
                )
                .into_actor(self)
                .map(move |(), act, ctx| {
                    if act.generation == generation {
                        act.note_http_reads();
                        // Without telnet, no `StartSynced` comes: the pages of the start are in.
                        if !telnet {
                            let _ = act.start_answered(ctx);
                        }
                    }
                }),
            ),
        );
        if self.cfg.use_telnet {
            let status = WatchStream::from_changes(avr.telnet_status())
                .map(move |s| LinkChanged(generation, s == TelnetStatus::Connected));
            ctx.add_message_stream(status);
            // The stream gives the current value first, then each change.
            let absent =
                WatchStream::new(avr.watch_absent()).map(move |_| AbsentChanged(generation));
            ctx.add_message_stream(absent);
            if !self.telnet_up {
                let fast_until = start + discovery::NETWORK_RETRY_TIMEOUT;
                let keep = discovery::keep_telnet(avr.clone(), fast_until, self.cfg.name.clone());
                self.timers.telnet = Some(ctx.spawn(keep.into_actor(self)));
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
        // Before the first send: the wait for HEOS uses the retry times of `watch_heos`.
        self.watch_heos(ctx);
        self.start_first_emit(ctx);
        self.on_probe(ProbeEvent::Connected, ctx);
    }

    /// Drop the connection and mark the entities unavailable. Without `want`, a [`Disconnect`]
    /// waits for a running command: the loss is handled as that disconnect, and the entities
    /// keep their state.
    pub(super) fn lost_connection(&mut self, ctx: &mut Context<Self>) {
        self.close(ctx);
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
    /// on their own. A remote run is stopped: it ends before its next step.
    ///
    /// It ends the wait for HEOS. Without `want`, a first send that waits for HEOS goes out
    /// first: with a link or `keep_state` it has the state of this connection, else the
    /// entities are unavailable.
    pub(super) fn close(&mut self, ctx: &mut Context<Self>) {
        // Names that came before the close are saved now: the next connection may not ask again.
        if let Some(handle) = self.timers.names.take() {
            ctx.cancel_future(handle);
            self.save_names();
        }
        // After the names: their send waits for HEOS too.
        let waited = self.first_emit & HEOS_PENDING != 0;
        self.first_emit &= !HEOS_PENDING;
        if waited && !self.want {
            self.emit();
        }
        self.generation += 1;
        self.attempt.send_modify(|a| *a += 1);
        // A remote run holds the old `Avr`: it ends before its next step.
        self.run_stop.send_replace(());
        self.stale_config = false;
        // A connection that drops at once keeps the reconnect delay growing.
        if self
            .connected_at
            .take()
            .is_some_and(|t| t.elapsed() >= STABLE_CONNECTION)
        {
            self.attempts = 0;
        }
        // The `Avr` owns the HEOS connection.
        self.drop_heos(ctx);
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
            // Cancelled by `cancel_connect` above.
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
            // Cancelled by `drop_heos` above.
            heos: _,
            // Cancelled at the start of `close`.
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
            telnet.take(),
        ]
        .into_iter()
        .flatten()
        {
            ctx.cancel_future(handle);
        }
        self.early_tx.send_replace(None);
        if let Some(avr) = self.avr.take() {
            // Keep the last state for the entities.
            self.last = avr.snapshot();
        }
        // After the connection is gone: a waiting setup ask sees the actor without it.
        self.on_probe(ProbeEvent::Closed, ctx);
    }

    /// Cancel the timers and reads of the receiver connection. It does not reset the flags of the
    /// reads: call `close` first. It ends the wait for HEOS and sends nothing.
    fn cancel_timers(&mut self, ctx: &mut Context<Self>) {
        // No `..`: a new timer field must be handled here.
        let Timers {
            connect,
            reconnect,
            poll,
            poll_read,
            signal,
            signal_read,
            refresh,
            pages,
            telnet,
            heos,
            names,
            heos_limit,
            start_limit,
        } = std::mem::take(&mut self.timers);
        // The time limit of the wait for HEOS is cancelled below: the wait ends here, so that
        // it cannot stop the sends.
        self.first_emit &= !HEOS_PENDING;
        for handle in [
            connect,
            reconnect,
            poll,
            poll_read,
            signal,
            signal_read,
            refresh,
            pages,
            telnet,
            heos,
            names,
            heos_limit,
            start_limit,
        ]
        .into_iter()
        .flatten()
        {
            ctx.cancel_future(handle);
        }
    }

    fn schedule_reconnect(&mut self, ctx: &mut Context<Self>) {
        if !self.want {
            return;
        }
        self.cancel_timers(ctx);
        self.attempts = self.attempts.saturating_add(1);
        let delay = Duration::from_secs(u64::from(self.attempts) * 2).min(MAX_BACKOFF);
        debug!("[{}] reconnect in {}s", self.cfg.name, delay.as_secs());
        self.timers.reconnect = Some(ctx.run_later(delay, |act, ctx| {
            act.timers.reconnect = None;
            act.connect(ctx);
        }));
    }

    /// Start a connect if none runs. During the wait of a [`Disconnect`], see
    /// [`Self::want_again`].
    fn start_connect(&mut self, ctx: &mut Context<Self>) {
        if !self.want && self.avr.is_some() {
            self.want_again(ctx);
            return;
        }
        self.want = true;
        if self.status == DeviceStatus::Disconnected {
            if let Some(handle) = self.timers.reconnect.take() {
                ctx.cancel_future(handle);
            }
            self.attempts = 0;
            self.connect(ctx);
        }
    }

    /// Start a connect for a command if there is no connection. While a [`Disconnect`] waits for
    /// a running command, the connection is kept.
    pub(super) fn connect_for_command(&mut self, ctx: &mut Context<Self>) {
        // The core can send a command before `exit_standby`. While a retry after a failed connect
        // is pending, the receiver is not reachable: the command fails at once.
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
    pub(super) fn relink_refresh(&mut self, ctx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        let Some(avr) = self.gated() else { return };
        self.refreshing = true;
        let generation = self.generation;
        let handle = ctx.spawn(
            async move {
                if let Err(e) = avr.update().await {
                    debug!("read after reconnect failed: {e}");
                }
                discovery::read_extra_values(&avr).await;
            }
            .into_actor(self)
            .map(move |(), act, ctx| {
                if act.generation == generation {
                    act.refreshing = false;
                    act.timers.refresh = None;
                    act.on_probe(ProbeEvent::RelinkSynced, ctx);
                }
            }),
        );
        self.timers.refresh = Some(handle);
    }

    /// Keep the connection during the wait of a [`Disconnect`]. After a setup change in the wait,
    /// connects again with the new values.
    fn want_again(&mut self, ctx: &mut Context<Self>) {
        self.want = true;
        if self.stale_config {
            self.reconnect_for_config(ctx);
        }
        // A setup ask that waits for the end of the disconnect can start now.
        self.setup_step(ctx);
    }

    /// Connect again after a setup change.
    pub(super) fn reconnect_for_config(&mut self, ctx: &mut Context<Self>) {
        info!("[{}] configuration changed, reconnecting", self.cfg.name);
        // A command from before the change is not sent again on the new connection.
        self.disconnects += 1;
        self.lost_connection(ctx);
        self.attempts = 0;
        self.connect(ctx);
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
    let ips = match timeout_at(deadline.into(), discovery::resolve(host)).await {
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
        both(failed, self.before)
    }
}

/// The pages that are in both sets.
fn both(a: WebPages, b: WebPages) -> WebPages {
    if !a.intersects(b) {
        return WebPages::EMPTY;
    }
    a.paths()
        .filter(|&path| b.contains(path))
        .fold(WebPages::EMPTY, |set, path| set | WebPages::of(path))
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

impl Handler<WebUnreachable> for DenonActor {
    type Result = ();

    /// The connection cannot read the web interface: connect again, so that the library looks for
    /// the port.
    fn handle(&mut self, msg: WebUnreachable, ctx: &mut Self::Context) {
        if msg.0 == self.generation && self.forget_web_interface_port() {
            self.lost_connection(ctx);
            self.connect(ctx);
        }
    }
}

impl Handler<StartSynced> for DenonActor {
    type Result = ();

    fn handle(&mut self, msg: StartSynced, ctx: &mut Self::Context) {
        if msg.0 != self.generation {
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
}

impl Handler<Early> for DenonActor {
    type Result = ();

    fn handle(&mut self, msg: Early, _: &mut Self::Context) {
        // A receiver of an attempt that `close` has ended, or one that comes after the connect
        // result, is dropped. It closes unless it is the live receiver in `self.avr`. A newer
        // receiver of the same attempt replaces the one of a start that failed.
        if msg.0 == *self.attempt.borrow() && self.want && self.status == DeviceStatus::Connecting {
            self.early_tx.send_replace(Some(msg.1));
        }
    }
}

impl Handler<LinkChanged> for DenonActor {
    type Result = ();

    fn handle(&mut self, msg: LinkChanged, ctx: &mut Self::Context) {
        #[cfg(test)]
        if self.probe.skip_links {
            return;
        }
        if msg.0 != self.generation || self.telnet_up == msg.1 {
            return;
        }
        info!(
            "[{}] telnet {}",
            self.cfg.name,
            if msg.1 { "connected" } else { "disconnected" }
        );
        self.telnet_up = msg.1;
        self.on_probe(ProbeEvent::Link(msg.1), ctx);
        if msg.1 {
            // The failed reads over HTTP count only while telnet is down.
            self.poll_failures = 0;
            self.names_asked = 0;
            self.ask_names();
        }
        // After a reconnect, the library asks for its own groups again. The driver reads what only
        // HTTP gives and its extra values: asking for all groups again would repeat the queries.
        if msg.1 {
            self.relink_refresh(ctx);
        }
        // While telnet is down, the state is read over HTTP. The signal waits for a read that
        // works: `http_ok` can be old.
        if !msg.1 {
            self.http_checked = false;
            self.poll_http(ctx);
        }
        self.schedule_emit(ctx);
    }
}

impl Handler<Connect> for DenonActor {
    type Result = ();

    fn handle(&mut self, _: Connect, ctx: &mut Self::Context) {
        self.start_connect(ctx);
    }
}

impl Handler<Disconnect> for DenonActor {
    type Result = ();

    fn handle(&mut self, _: Disconnect, ctx: &mut Self::Context) {
        self.disconnects += 1;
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
            ctx.cancel_future(handle);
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
        ctx.spawn(
            async move { timeout(DISCONNECT_WAIT, lock.lock_owned()).await.ok() }
                .into_actor(self)
                .map(move |guard, act, ctx| {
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
                }),
        );
    }
}

impl Handler<Stop> for DenonActor {
    type Result = ();

    fn handle(&mut self, _: Stop, ctx: &mut Self::Context) {
        self.want = false;
        ctx.stop();
    }
}
