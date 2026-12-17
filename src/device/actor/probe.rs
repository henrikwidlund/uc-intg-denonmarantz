// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Probe of the values that the receiver has, for the actor and for the setup.

use super::ctx::{Ctx, SpawnHandle};
use super::{DenonActor, RunningProbe};
use crate::config_store::ProbeResult;
use crate::device::ProbeAnswer;
use crate::device::discovery::GatedAvr;
use denon_marantz::Error as AvrError;
use log::{debug, info, warn};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;

/// The result of a probe on the connection of the actor.
type ProbeReply = Result<ProbeResult, AvrError>;

/// The longest wait of a [`ProbeNow`](crate::device::ProbeNow) for the telnet connection of the
/// actor and the reads of its start.
pub(super) const PROBE_LINK_WAIT: Duration = Duration::from_secs(15);

/// A [`ProbeNow`](crate::device::ProbeNow) that waits, see [`DenonActor::setup_step`].
pub(super) struct SetupAsk {
    id: u64,
    reply: oneshot::Sender<ProbeAnswer>,
    /// Ends the wait after `probe_link_wait`.
    timer: SpawnHandle,
}

/// What happened that can start, keep or end a telnet probe, see [`DenonActor::on_probe`].
pub(super) enum ProbeEvent {
    /// A new connection is up.
    Connected,
    /// The answers of the start are in.
    Synced,
    /// The reads after a telnet reconnect are in.
    RelinkSynced,
    /// The telnet link went up (`true`) or down.
    Link(bool),
    /// HEOS is ready. It gives the HEOS version of the firmware.
    HeosReady,
    /// The main-zone power changed.
    Power,
    /// The configuration changed.
    Config,
    /// The setup asks for a probe, see [`ProbeNow`](crate::device::ProbeNow). The result is
    /// stored, and goes to the caller too.
    Asked(oneshot::Sender<ProbeAnswer>),
    /// The wait of the setup ask with this id is over.
    AskTimeout(u64),
    /// The connection is closed.
    Closed,
    /// The probe with this id ended.
    Done(u64, ProbeReply),
}

impl DenonActor {
    /// The connection of the actor, with its reads behind the gate of the probe.
    pub(super) fn gated(&self) -> Option<GatedAvr> {
        let avr = self.avr.clone()?;
        Some(GatedAvr::new(avr, self.gate.clone()))
    }

    /// Take `event` and start, keep or end the telnet probe. The only place that decides on
    /// probes. A probe runs on the telnet connection of the actor (some old receivers allow only
    /// one), and the reads of the driver wait for its end, see `discovery::ReadGate`. Commands of
    /// the user are sent. The driver never turns the receiver on.
    ///
    /// The actor probes by itself when a probe is due (see `DeviceConfig::probe_due`), the
    /// answers of the start and of the reads after a telnet reconnect are in, telnet is up, the
    /// main zone is on, and `finished` is not set: no probe result was stored in this connection,
    /// and no probe of the actor failed with another error than `MainZoneOff` or `NotConnected`.
    /// A probe of the setup ([`ProbeEvent::Asked`]) does not need the main zone check of the actor
    /// and ends a probe of the actor, see [`Self::setup_step`].
    pub(super) fn on_probe(&mut self, event: ProbeEvent, ctx: &mut Ctx<Self>) {
        // Check again if a probe is due: the configuration can have changed since the last event.
        // `Done` is skipped: `add_probe` does this check when it stores the result.
        if !matches!(event, ProbeEvent::Done(..)) && self.refresh_probe_due() {
            self.send_config();
        }
        match event {
            ProbeEvent::Connected => {
                self.probe.synced = false;
                self.probe.start_synced = false;
                self.probe.finished = false;
            }
            ProbeEvent::Synced => {
                self.probe.start_synced = true;
                // Telnet came up during the start: the reads of the reconnect still run.
                self.probe.synced = !self.refreshing;
            }
            ProbeEvent::RelinkSynced => {
                self.probe.relinks += 1;
                self.probe.synced = self.probe.start_synced;
            }
            // After a reconnect, the probe waits for the reads of the reconnect.
            ProbeEvent::Link(up) => self.probe.synced &= !up,
            // The refresh above stores the HEOS version.
            ProbeEvent::HeosReady => {}
            ProbeEvent::Power => self.probe.power_changed |= self.probe.running.is_some(),
            ProbeEvent::Config => {
                // No probe is due: a newer probe or a signal mark was stored, or telnet is off.
                if self.probe.due.is_none()
                    && self
                        .probe
                        .running
                        .as_ref()
                        .is_some_and(|p| p.reply.is_none())
                {
                    debug!("[{}] probe not due any more, stopped", self.cfg.name);
                    self.stop_probe(ctx);
                }
            }
            ProbeEvent::Asked(reply) => {
                // An older ask that still waits is from an older setup.
                self.end_ask(ProbeAnswer::Probed(Err(AvrError::NotConnected)), ctx);
                self.probe.last_ask += 1;
                let id = self.probe.last_ask;
                let timer = ctx.run_later(self.probe_link_wait, move |act, ctx| {
                    act.on_probe(ProbeEvent::AskTimeout(id), ctx);
                });
                self.probe.asked = Some(SetupAsk { id, reply, timer });
            }
            ProbeEvent::AskTimeout(id) => {
                if self.probe.asked.as_ref().is_some_and(|ask| ask.id == id) {
                    debug!(
                        "[{}] no telnet connection for the setup probe",
                        self.cfg.name
                    );
                    self.end_ask(ProbeAnswer::Probed(Err(AvrError::NotConnected)), ctx);
                }
            }
            ProbeEvent::Closed => {
                self.stop_probe(ctx);
                self.probe.synced = false;
            }
            ProbeEvent::Done(id, result) => {
                if self.probe.running.as_ref().is_none_or(|p| p.id != id) {
                    return;
                }
                let Some(running) = self.probe.running.take() else {
                    return;
                };
                // A lost connection: the next probe waits for the reads of the reconnect, unless
                // they were in since the start of this probe. Telnet can be up again before the
                // link events are handled, and the watch of the library can merge a loss and a
                // reconnect into one value: then the reads start here. Else the next link event
                // starts them.
                if matches!(result, Err(AvrError::NotConnected))
                    && running.relinks == self.probe.relinks
                {
                    self.probe.synced = false;
                    if self.telnet_connected_now() {
                        self.relink_refresh(ctx);
                    }
                }
                if !self.probe_done(result, running.reply) {
                    self.setup_step(ctx);
                    return;
                }
            }
        }
        self.setup_step(ctx);
        self.start_probe(ctx);
    }

    /// Start the probe of a waiting setup ask, answer it, or let it wait. The only place that
    /// decides on probes of the setup, for all states of the actor:
    /// - the setup is gone: the ask is dropped;
    /// - HTTP mode, or no connection and none wanted: [`ProbeAnswer::NoLink`], the setup may open
    ///   its own connection;
    /// - a wanted connection with telnet up and the reads of its start done (as for a probe of
    ///   the actor): the probe starts and ends a running probe of the actor;
    /// - else (telnet down, the start reads run, a connect runs, a reconnect is planned, or a
    ///   [`Disconnect`] waits): wait for the next event, at most `probe_link_wait`.
    ///
    /// [`Disconnect`]: crate::device::DeviceMsg::Disconnect
    pub(super) fn setup_step(&mut self, ctx: &mut Ctx<Self>) {
        let Some(ask) = self.probe.asked.take() else {
            return;
        };
        if ask.reply.is_closed() {
            debug!("[{}] setup probe no longer asked", self.cfg.name);
            ctx.cancel(ask.timer);
            return;
        }
        let ready = self.telnet_up && self.probe.synced;
        let answer = if !self.cfg.use_telnet || (self.avr.is_none() && !self.want) {
            ProbeAnswer::NoLink
        } else if self.avr.is_some() && ready && self.want {
            ctx.cancel(ask.timer);
            self.stop_probe(ctx);
            self.spawn_probe(Some(ask.reply), ctx);
            return;
        } else {
            self.probe.asked = Some(ask);
            return;
        };
        ctx.cancel(ask.timer);
        let _ = ask.reply.send(answer);
    }

    /// Answer the waiting setup ask, if there is one.
    fn end_ask(&mut self, answer: ProbeAnswer, ctx: &mut Ctx<Self>) {
        if let Some(ask) = self.probe.asked.take() {
            ctx.cancel(ask.timer);
            let _ = ask.reply.send(answer);
        }
    }

    /// Set why a probe is due. Without a due probe, store the HEOS version of the connection in a
    /// stored probe without one: no telnet probe is needed for it. Returns true if the version
    /// was stored: the caller sends the configuration.
    pub(super) fn refresh_probe_due(&mut self) -> bool {
        let Some(avr) = &self.avr else {
            self.probe.due = None;
            return false;
        };
        let now = avr.firmware();
        let due = self.cfg.probe_due(&now);
        if let Some(reason) = due
            && self.probe.due != due
        {
            info!("[{}] probe due: {reason}", self.cfg.name);
        }
        self.probe.due = due;
        // The check comes first: `make_mut` clones a configuration that is shared.
        let stored = due.is_none()
            && self.cfg.lacks_heos_version(&now)
            && Arc::make_mut(&mut self.cfg).add_heos_version(&now);
        if stored {
            debug!("[{}] HEOS version stored for the probe", self.cfg.name);
        }
        stored
    }

    /// Start a probe of the actor if one is due and can run now, see [`Self::on_probe`].
    fn start_probe(&mut self, ctx: &mut Ctx<Self>) {
        let p = &self.probe;
        if p.due.is_none() || p.running.is_some() || p.finished || !p.synced || !self.telnet_up {
            return;
        }
        let Some(avr) = &self.avr else { return };
        let main = denon_marantz::Zone::Main;
        if avr.with_state(|state| state.zone(main).power) != Some(denon_marantz::proto::Power::On) {
            debug!("[{}] probe waits for the main zone", self.cfg.name);
            return;
        }
        self.spawn_probe(None, ctx);
    }

    /// Run a probe on the connection of the actor, with the absent values of the connection: the
    /// ones of the stored probe and the signal marks. The result comes as [`ProbeEvent::Done`].
    fn spawn_probe(&mut self, reply: Option<oneshot::Sender<ProbeAnswer>>, ctx: &mut Ctx<Self>) {
        let Some(avr) = self.gated() else { return };
        let stored = avr.avr().info().absent;
        self.probe.last_id += 1;
        let id = self.probe.last_id;
        self.probe.power_changed = false;
        let (name, limit) = (self.cfg.name.clone(), self.probe_limit);
        let probe = async move { avr.probe(stored, &name, limit).await };
        let handle = ctx.spawn(probe, move |result, act: &mut Self, ctx| {
            act.on_probe(ProbeEvent::Done(id, result), ctx);
        });
        self.probe.running = Some(RunningProbe {
            id,
            handle,
            relinks: self.probe.relinks,
            reply,
        });
    }

    /// End the running probe. Its end frees the reads of the driver. The setup gets an error.
    fn stop_probe(&mut self, ctx: &mut Ctx<Self>) {
        if let Some(running) = self.probe.running.take() {
            ctx.cancel(running.handle);
        }
    }

    /// Take the result of a probe. The actor stores each result: it is the only owner of a probe
    /// on its connection. The result of a probe of the setup also goes to `reply`. Returns false
    /// if no new probe may start now.
    fn probe_done(
        &mut self,
        result: ProbeReply,
        reply: Option<oneshot::Sender<ProbeAnswer>>,
    ) -> bool {
        if let Some(reply) = reply {
            if let Ok(probe) = &result {
                self.store_probe(probe.clone());
            }
            // An error means that the setup is gone.
            let _ = reply.send(ProbeAnswer::Probed(result));
            return true;
        }
        match result {
            Ok(probe) => self.store_probe(probe),
            // The probe starts again after the reads of the reconnect, see `ProbeEvent::Done`.
            Err(AvrError::NotConnected) => {
                debug!("[{}] telnet lost during the probe", self.cfg.name);
            }
            Err(AvrError::MainZoneOff) => {
                debug!("[{}] main zone off at the probe", self.cfg.name);
                // Without a power change during the probe, it waits for the next one.
                return self.probe.power_changed;
            }
            Err(e) => {
                self.probe.finished = true;
                warn!("[{}] probe failed: {e}", self.cfg.name);
            }
        }
        true
    }

    /// Store the result of a probe and send it to the controller or the device manager. If a probe
    /// is still due after it (see `DeviceConfig::probe_due`), the actor probes again at the next
    /// connect.
    fn store_probe(&mut self, probe: ProbeResult) {
        self.probe.finished = true;
        self.add_probe(probe);
    }

    /// Store `probe` as a new result (see `DeviceConfig::add_probe`), set why a probe is due, and
    /// send the result to the controller or the device manager, with a new HEOS version (see
    /// [`Self::refresh_probe_due`]). The only place that numbers probe results.
    fn add_probe(&mut self, probe: ProbeResult) {
        Arc::make_mut(&mut self.cfg).add_probe(probe);
        self.refresh_probe_due();
        self.absent_changed();
        self.send_config();
    }
}

impl DenonActor {
    /// Store the result of a probe that the setup made on its own connection, see
    /// [`DeviceMsg::StoreProbe`].
    ///
    /// [`DeviceMsg::StoreProbe`]: crate::device::DeviceMsg::StoreProbe
    pub(super) fn store_setup_probe(&mut self, probe: ProbeResult, ctx: &mut Ctx<Self>) {
        info!("[{}] storing the probe of the setup", self.cfg.name);
        // A stored result ends the probes of the actor in this connection.
        self.probe.finished = true;
        self.add_probe(probe);
        self.on_probe(ProbeEvent::Config, ctx);
    }
}
