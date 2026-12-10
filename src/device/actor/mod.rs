// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Actor for one receiver: connection, state updates and commands.

mod command;
#[cfg(test)]
mod command_tests;
mod config;
#[cfg(test)]
mod config_tests;
mod connect;
#[cfg(test)]
mod connect_tests;
mod heos_player;
#[cfg(test)]
mod heos_player_tests;
mod probe;
#[cfg(test)]
mod probe_tests;
mod state;
#[cfg(test)]
mod state_tests;
#[cfg(test)]
pub(super) mod tests;

use crate::config_store::DeviceConfig;
use crate::device::commands::Expected;
use crate::device::discovery;
use crate::device::{DeviceEvent, DeviceStatus, ProbeAnswer, heos};
use actix::WeakAddr;
use actix::prelude::*;
use connect::FailedPages;
use denon_marantz::heos::NowPlaying;
use denon_marantz::{Avr, Change, Info, Query, StartStopper, Started, State};
use log::debug;
use probe::{PROBE_LINK_WAIT, SetupAsk};
use state::{FIRST_EMIT_LIMIT, HTTP_POLL_INTERVAL, START_ANSWER_LIMIT};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, oneshot, watch};

/// A state change of the receiver. The generation tells which connection sent it.
#[derive(Message)]
#[rtype(result = "()")]
struct Changed(u64, Option<Change>);

/// The telnet probe of the actor, see [`DenonActor::on_probe`].
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag changes with other events"
)]
struct ProbeState {
    /// Why a probe is due (see `DeviceConfig::probe_due`). `None` if no probe is due.
    due: Option<&'static str>,
    running: Option<RunningProbe>,
    /// The id of the last probe that was started.
    last_id: u64,
    /// No more probe of the actor in this connection: a probe result was stored in it, or a probe
    /// of the actor failed with another error than `MainZoneOff` or `NotConnected`.
    finished: bool,
    /// The main-zone power changed while the probe ran.
    power_changed: bool,
    /// The answers of the start, or the reads after a telnet reconnect, are in. All probes wait
    /// for them, so that the entities get their values first.
    synced: bool,
    /// The probe of the setup that waits for the connection.
    asked: Option<SetupAsk>,
    /// The id of the last setup ask.
    last_ask: u64,
    /// The answers of the start of this connection are in. The reads after a telnet reconnect
    /// do not replace them.
    start_synced: bool,
    /// How often the reads after a telnet reconnect were in.
    relinks: u64,
    /// Ignore the telnet link events. For tests.
    #[cfg(test)]
    skip_links: bool,
}

/// A running probe.
struct RunningProbe {
    id: u64,
    handle: SpawnHandle,
    /// [`ProbeState::relinks`] at the start of the probe.
    relinks: u64,
    /// Where the result goes for the setup. `None` for a probe of the actor.
    reply: Option<oneshot::Sender<ProbeAnswer>>,
}

/// A running connect that a command waits for, see [`DenonActor::running_connect`].
struct Connecting {
    status: watch::Receiver<DeviceStatus>,
    /// Changes when the connection is closed or another connect starts: the wait then ends.
    attempt: watch::Receiver<u64>,
}

/// The start found other receiver values than the stored ones. It has the generation of the
/// connection and the configuration version of the connect.
#[derive(Message)]
#[rtype(result = "()")]
struct InfoChanged(u64, u64, Info);

/// The absent values of the connection changed, see `Avr::watch_absent`. The generation tells
/// which connection sent it.
#[derive(Message)]
#[rtype(result = "()")]
struct AbsentChanged(u64);

/// The last position that HEOS reported and that moved, with the time it was taken. A send uses
/// `HeosPosition::now`.
#[derive(Debug, Clone, Copy)]
struct HeosPosition {
    /// The position in milliseconds at `at`.
    position_ms: u64,
    /// The length in seconds. 0 if it is not known.
    duration: u64,
    playing: bool,
    at: tokio::time::Instant,
}

/// Result of a connect: the receiver, its changes and its address.
struct Connected {
    avr: Arc<Avr>,
    changes: broadcast::Receiver<Change>,
    /// The address, if it is not the one of the configuration.
    address: Option<String>,
    /// The start, which reads the web pages in the background. Stop it if the result is not used:
    /// dropping it does not stop the start task.
    started: Started,
    /// Time of the try of the start that worked.
    took: Duration,
}

#[derive(Default)]
struct Timers {
    /// The running connect attempt.
    connect: Option<SpawnHandle>,
    reconnect: Option<SpawnHandle>,
    poll: Option<SpawnHandle>,
    /// The running read of `poll_http`. Cancelling it drops its copy of the old `Avr`.
    poll_read: Option<SpawnHandle>,
    signal: Option<SpawnHandle>,
    /// The running read of `poll_signal`. Cancelling it drops its copy of the old `Avr`.
    signal_read: Option<SpawnHandle>,
    /// The running read after a telnet reconnect. Cancelling it drops its copy of the old `Avr`.
    refresh: Option<SpawnHandle>,
    /// The reads after a connect: missing web pages and toggles. Cancelling it drops its copy of
    /// the old `Avr`.
    pages: Option<SpawnHandle>,
    /// The telnet connects after the start could not open telnet.
    telnet: Option<SpawnHandle>,
    /// The HEOS connects after the first one failed.
    heos: Option<SpawnHandle>,
    /// The save of the names of the tuner presets and network favorites, after their answers stop.
    names: Option<SpawnHandle>,
    /// The time limit of the wait of the first send for HEOS, see `DenonActor::start_first_emit`.
    heos_limit: Option<SpawnHandle>,
    /// The time limit of the answers of the start, see `DenonActor::start_first_emit`.
    start_limit: Option<SpawnHandle>,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag changes with other events"
)]
pub struct DenonActor {
    cfg: Arc<DeviceConfig>,
    /// Incremented on each `UpdateConfig`.
    cfg_version: u64,
    key: Arc<str>,
    controller: Recipient<DeviceEvent>,
    avr: Option<Arc<Avr>>,
    /// The web interface port of `avr` at the connect, see `forget_web_interface_port`.
    connect_web_port: Option<u16>,
    /// The web pages that answered 500 to both tries, see `note_http_reads`.
    failed_pages: FailedPages,
    /// The HEOS player, while the library has found it. The `Avr` owns the connection: each new
    /// connection to the receiver opens HEOS again.
    heos: Option<heos::Link>,
    /// Incremented when HEOS is dropped. Changes of an older connection are ignored.
    heos_generation: u64,
    /// The last position that HEOS reported and that moved, see `position_moved` in
    /// `heos_player.rs`. Each send has the position of `HeosPosition::now`, see `View::position`.
    heos_position: Option<HeosPosition>,
    /// When `keep_heos` opens HEOS again after a failed connect, while it runs.
    heos_retries: Option<heos::Retries>,
    /// The waits of `keep_heos` after a failed connect, see `heos::Retries::waits`.
    heos_waits: &'static [Duration],
    /// The HEOS item at the last send of the media player that read HEOS and found an item with
    /// text (see `media_player::has_text`). A send without HEOS or without such an item keeps
    /// it. It stays after the connection is closed. See `View::keep_position`.
    sent_item: Option<Arc<NowPlaying<'static>>>,
    /// The last media player send with a state had the state of a main zone that is on (`ON`,
    /// `PLAYING`, `PAUSED` or `BUFFERING`): the controller has such a state. It stays after the
    /// connection is closed. See `hold_play_state`.
    player_state_sent: bool,
    /// The media player sends of this connection may leave out the state, see
    /// `View::play_state_pending`. It is set at the start of a connection to `player_state_sent`.
    /// It is cleared by the first media player send with a state, by a media command that worked,
    /// and at the end of the start.
    hold_play_state: bool,
    /// Last state of the receiver. Shown while there is no connection.
    last: State,
    /// Last address of the picture of what plays.
    last_artwork: Option<String>,
    /// The option of the active sound mode. The last one is kept while the receiver reports a
    /// mode that is not in its list: after a change, it reports another mode for about 1 s. It is
    /// cleared when the mode has no option.
    sound_mode: Option<String>,
    /// The sound mode groups are the choices while the receiver gave no list. See
    /// `View::sound_groups`.
    sound_groups: bool,
    /// The connection status.
    status: DeviceStatus,
    /// Sends each status change. Commands wait on it while a connect runs.
    status_tx: watch::Sender<DeviceStatus>,
    /// The receiver of a running connect, before its start ends. Commands that do not read the
    /// state use it and wait on it.
    early_tx: watch::Sender<Option<Arc<Avr>>>,
    /// The controller or a command wants a connection. While connected, it is false only in the
    /// wait of a [`Disconnect`].
    ///
    /// [`Disconnect`]: crate::device::Disconnect
    want: bool,
    /// The receiver answers: telnet is connected, or the last HTTP read worked.
    telnet_up: bool,
    /// The last read over HTTP worked.
    http_ok: bool,
    /// A read over HTTP worked since the connect or since telnet went down. Used in telnet mode:
    /// no read starts while telnet is up, so `http_ok` can be old.
    http_checked: bool,
    /// A read over HTTP is running.
    polling: bool,
    /// Reads over HTTP in a row that failed while telnet was down.
    poll_failures: u32,
    /// A read of the signal is running.
    signal_polling: bool,
    /// A read after a telnet reconnect is running.
    refreshing: bool,
    /// The names that were asked on this telnet connection, as bits of `Names::bit`.
    names_asked: u8,
    /// The names that changed and are not saved yet, as bits of `Names::bit`.
    names_pending: u8,
    /// A [`Disconnect`] came while the receiver answered: the entities keep their state while not
    /// connected.
    ///
    /// [`Disconnect`]: crate::device::Disconnect
    keep_state: bool,
    attempts: u32,
    /// The connects look the receiver up and do not use the stored values, until one succeeds.
    look_up: bool,
    /// Incremented on each connect attempt and on close. Results of older attempts are ignored,
    /// commands sent before the start ends stop when it changes, and the waits for a connect end,
    /// see [`Connecting`] and [`stale`].
    ///
    /// [`stale`]: DenonActor::stale
    attempt: watch::Sender<u64>,
    /// The address of this actor, set when it starts. A weak address costs no allocation per
    /// command.
    me: Option<WeakAddr<Self>>,
    /// Incremented on each [`Disconnect`] and on each reconnect after a setup change. A command is
    /// not sent again after one, see also [`stale`].
    ///
    /// [`Disconnect`]: crate::device::Disconnect
    /// [`stale`]: DenonActor::stale
    disconnects: u64,
    /// Set when a setup change needs a new connection during the wait of a [`Disconnect`]. A
    /// connect or command in the wait then connects again with the new values.
    ///
    /// [`Disconnect`]: crate::device::Disconnect
    stale_config: bool,
    /// How long the last connects took. They set the time limit of the connect tries, see
    /// [`discovery::Stall`].
    connect_times: discovery::ConnectTimes,
    /// Incremented on each connect and disconnect. Results of older connections are ignored.
    generation: u64,
    connected_at: Option<Instant>,
    /// What the first values of a connection wait for, as bits of `START_PENDING` and
    /// `HEOS_PENDING`. Only `HEOS_PENDING` stops the sends. See `start_first_emit`.
    first_emit: u8,
    /// The longest wait of the first send of a connection for HEOS.
    first_emit_limit: Duration,
    /// The end of the wait of the first send of the last connection for HEOS, see
    /// `start_first_emit`.
    heos_wait_until: Option<Instant>,
    /// The longest time that the sends of a connection are marked as not complete.
    start_answer_limit: Duration,
    /// An emit is scheduled.
    emit_due: bool,
    /// All entities must be sent at the next emit.
    dirty_full: bool,
    /// The entities that show the changed settings, as bits of `part_bit`.
    dirty_part: u8,
    /// The options of the network favorite and tuner preset selects must be built at the next
    /// emit. Without it, these selects give only their current option: they have up to 56 options.
    dirty_labels: bool,
    /// A read of the values in `reload_queries` is planned.
    reload_due: bool,
    /// The values to read again, without duplicates.
    reload_queries: Vec<Query>,
    /// Network audio was paused with the pause command. See `View::paused`.
    paused: bool,
    /// Time before a page or a telnet query that failed is tried again.
    page_retry_delay: Duration,
    /// Time between reads over HTTP while telnet is down.
    poll_interval: Duration,
    /// Time between signal reads in place of the one from the configuration. For tests.
    signal_interval: Option<Duration>,
    /// Commands run one after the other.
    cmd_lock: Arc<tokio::sync::Mutex<()>>,
    /// Gets a new value on `stop_send`, on a new remote run and when the connection is closed. A
    /// remote run stops when it gets one after its command was received.
    run_stop: watch::Sender<()>,
    expected: Arc<Expected>,
    timers: Timers,
    /// Stops the start task of the library. Dropping `Started` does not stop it, and it holds
    /// the `Avr`.
    start_stopper: Option<StartStopper>,
    /// Holds the reads of the driver off while a probe runs on the connection, see
    /// [`Self::gated`].
    gate: discovery::ReadGate,
    probe: ProbeState,
    /// The time limit of a probe of the actor or of the setup.
    probe_limit: Duration,
    /// See [`PROBE_LINK_WAIT`].
    probe_link_wait: Duration,
}

impl DenonActor {
    /// `key` is shared with the controller, which uses it to tell this actor from an older one.
    pub fn new(key: Arc<str>, cfg: DeviceConfig, controller: Recipient<DeviceEvent>) -> Self {
        let gate = discovery::ReadGate::new();
        gate.set_absent(cfg.absent());
        Self {
            key,
            cfg: Arc::new(cfg),
            cfg_version: 0,
            controller,
            avr: None,
            connect_web_port: None,
            failed_pages: FailedPages::default(),
            heos: None,
            heos_generation: 0,
            heos_position: None,
            heos_retries: None,
            heos_waits: &heos::HEOS_WAITS,
            sent_item: None,
            player_state_sent: false,
            hold_play_state: false,
            last: State::new(true),
            last_artwork: None,
            sound_mode: None,
            sound_groups: true,
            status: DeviceStatus::Disconnected,
            status_tx: watch::Sender::new(DeviceStatus::Disconnected),
            early_tx: watch::Sender::new(None),
            want: false,
            telnet_up: false,
            http_ok: false,
            http_checked: false,
            polling: false,
            poll_failures: 0,
            signal_polling: false,
            refreshing: false,
            names_asked: 0,
            names_pending: 0,
            keep_state: false,
            attempts: 0,
            look_up: false,
            attempt: watch::Sender::new(0),
            me: None,
            disconnects: 0,
            stale_config: false,
            connect_times: discovery::ConnectTimes::default(),
            generation: 0,
            connected_at: None,
            first_emit: 0,
            first_emit_limit: FIRST_EMIT_LIMIT,
            heos_wait_until: None,
            start_answer_limit: START_ANSWER_LIMIT,
            emit_due: false,
            dirty_full: true,
            dirty_part: 0,
            dirty_labels: true,
            reload_due: false,
            reload_queries: Vec::new(),
            paused: false,
            page_retry_delay: discovery::PAGE_RETRY_DELAY,
            poll_interval: HTTP_POLL_INTERVAL,
            signal_interval: None,
            cmd_lock: Arc::default(),
            run_stop: watch::Sender::new(()),
            expected: Arc::default(),
            timers: Timers::default(),
            start_stopper: None,
            gate,
            probe: ProbeState::default(),
            probe_limit: discovery::PROBE_LIMIT,
            probe_link_wait: PROBE_LINK_WAIT,
        }
    }

    /// The receiver answers: telnet is connected, or the last read over HTTP worked.
    fn linked(&self) -> bool {
        self.http_ok || (self.cfg.use_telnet && self.telnet_up)
    }

    /// Set the status and show it, if the shown status is different.
    fn set_status(&mut self, status: DeviceStatus) {
        self.status = status;
        if *self.status_tx.borrow() != status {
            let old = self.status_tx.send_replace(status);
            debug!("[{}] status {old:?} -> {status:?}", self.cfg.name);
            self.controller.do_send(DeviceEvent::Status {
                key: self.key.clone(),
                status,
            });
        }
    }
}

impl Actor for DenonActor {
    type Context = Context<Self>;

    fn started(&mut self, ctx: &mut Self::Context) {
        self.me = Some(ctx.address().downgrade());
        self.keep_state = false;
        self.emit();
    }

    fn stopped(&mut self, ctx: &mut Self::Context) {
        self.close(ctx);
    }
}
