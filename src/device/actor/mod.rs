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
pub(crate) mod ctx;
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
#[cfg(test)]
use crate::device::DeviceAddr;
use crate::device::commands::Expected;
use crate::device::discovery;
use crate::device::state::Dirty;
use crate::device::{
    DeviceEvent, DeviceMsg, DeviceStatus, DeviceStopped, EventSink, ProbeAnswer, heos,
};
use connect::FailedPages;
use ctx::{Ctx, SpawnHandle};
use denon_marantz::heos::NowPlaying;
use denon_marantz::{Avr, Change, Info, Query, StartStopper, Started, State};
use log::debug;
use probe::{PROBE_LINK_WAIT, SetupAsk};
pub(crate) use state::FIRST_EMIT_LIMIT;
#[cfg(test)]
pub(crate) use state::send_capacity;
use state::{HTTP_POLL_INTERVAL, START_ANSWER_LIMIT};
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::{Notify, broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;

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

/// Why the connection closes, see [`DenonActor::close_for`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseKind {
    /// Each close but the one below. It ends the remote runs and the repeat of a held button
    /// (`stop_runs`).
    Plain,
    /// A connect failed, and the next one starts at once, because a Remote asked for the
    /// receiver while it ran. No connection existed. A remote run that waits for the connect
    /// and a hold whose first send still waits (for the connect or for the command before it)
    /// go on with the next connect. Only a repeat on the receiver of the failed connect ends
    /// (`stop_sends`).
    ConnectRetry,
}

/// A message of the actor to itself, from one of its futures, see [`DeviceMsg::Internal`].
pub struct Internal(InternalMsg);

enum InternalMsg {
    /// The start found other receiver values than the stored ones. It has the generation of the
    /// connection and the configuration version of the connect.
    InfoChanged(u64, u64, Box<Info>),
    /// The start could not connect to the web interface. The generation tells which connection
    /// sent it.
    WebUnreachable(u64),
    /// The answers of the start are in. The generation tells which connection sent it.
    StartSynced(u64),
    /// A running connect has a receiver that takes commands, before its start ends. It has the
    /// attempt of the connect.
    Early(u64, Arc<Avr>),
    /// Asks for what a command needs to be sent again, see `command::send_again`.
    SendAgain(command::SendAgain, oneshot::Sender<Option<command::Again>>),
    /// A command has set the mark of the Dirac Live filter and its send has ended, see
    /// `Expected::tell_marks`.
    FilterMarked,
}

/// The address of an actor for its own futures. It does not keep the actor running: a message
/// to an actor that has stopped, or that no [`DeviceAddr`] sends to anymore, is dropped. No
/// [`DeviceAddr`] sends to the actor when all are dropped, or when the device manager pointed
/// them to a new actor. A clone costs no allocation.
///
/// [`DeviceAddr`]: crate::device::DeviceAddr
#[derive(Clone)]
struct OwnAddr(mpsc::WeakUnboundedSender<DeviceMsg>);

impl OwnAddr {
    /// An address that reaches no actor.
    fn none() -> Self {
        Self(mpsc::unbounded_channel().0.downgrade())
    }

    /// Queue `msg` in the mailbox of the actor. It is dropped if the actor has stopped.
    fn send(&self, msg: InternalMsg) {
        if let Some(tx) = self.0.upgrade() {
            let _ = tx.send(DeviceMsg::Internal(Internal(msg)));
        }
    }

    /// Queue `ask` and wait for its answer. `DeviceStopped` when no [`DeviceAddr`] sends to the
    /// actor (it takes no new messages) or the actor has stopped.
    ///
    /// [`DeviceAddr`]: crate::device::DeviceAddr
    async fn send_again(
        &self,
        ask: command::SendAgain,
    ) -> Result<Option<command::Again>, DeviceStopped> {
        let (reply, answer) = oneshot::channel();
        self.send(InternalMsg::SendAgain(ask, reply));
        answer.await.map_err(|_| DeviceStopped)
    }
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
    /// The running read of `poll_http`. Canceling it drops its copy of the old `Avr`.
    poll_read: Option<SpawnHandle>,
    signal: Option<SpawnHandle>,
    /// The running read of `poll_signal`. Canceling it drops its copy of the old `Avr`.
    signal_read: Option<SpawnHandle>,
    /// The running read after a telnet reconnect. Canceling it drops its copy of the old `Avr`.
    refresh: Option<SpawnHandle>,
    /// The reads after a connect: missing web pages and toggles. Canceling it drops its copy of
    /// the old `Avr`.
    pages: Option<SpawnHandle>,
    /// The telnet connects after a start that ended without open telnet, with the wake that ends
    /// their wait, see `discovery::keep_telnet`.
    telnet: Option<(SpawnHandle, Rc<Notify>)>,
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
    /// The events go to the link and the device manager, see [`EventSink`].
    events: EventSink,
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
    /// The last HEOS position that was taken, with its wall-clock time, see `take_position` in
    /// `heos_player.rs`. Each send has the position of `position_now` there, see
    /// `View::position`.
    heos_position: Option<heos_player::HeosPosition>,
    /// The HEOS item at the last send of the media player that read HEOS and found an item with
    /// text (see `NowPlaying::has_text`). A send without HEOS or without such an item keeps
    /// it. It stays after the connection is closed. See `View::keep_position`.
    sent_item: Option<Arc<NowPlaying<'static>>>,
    /// The last media player send with a state had the state of a main zone that is on (`ON`,
    /// `PLAYING`, `PAUSED` or `BUFFERING`): the link has such a state. It stays after the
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
    /// Gets a new value when the receiver in `early_tx` stops being used: another receiver
    /// replaces it, the start ends with another live receiver, or a close. The repeat of a hold
    /// that uses it stops then. See `DenonActor::set_early`.
    early_end: watch::Sender<()>,
    /// The link or a command wants a connection. While connected, it is false only in the wait of
    /// a [`DeviceMsg::Disconnect`].
    want: bool,
    /// The `wanted` value of the last [`DeviceEvent::Status`].
    shown_want: bool,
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
    /// A [`DeviceMsg::Disconnect`] came while the receiver answered, or a connect at once runs
    /// after a connection that answered (see `connect::DenonActor::reconnect_now`): the entities
    /// keep their state while not connected.
    keep_state: bool,
    /// Number of reconnects scheduled since the count started again: at a connect request, a
    /// connect at once, a `Connect` while a connect runs, or a connect that works. Sets the
    /// reconnect delay, see `connect::DenonActor::schedule_reconnect`.
    attempts: u32,
    /// A Remote asked for the receiver while a connect ran, for example after it woke. If that
    /// connect fails, the next one starts at once with a new count, see
    /// `connect::DenonActor::connect_failed`. Cleared at the start of each connect.
    retry_at_once: bool,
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
    me: OwnAddr,
    /// Incremented on each [`DeviceMsg::Disconnect`] and on each reconnect after a setup change.
    /// A command is not sent again after one, see also [`stale`].
    ///
    /// [`stale`]: DenonActor::stale
    disconnects: u64,
    /// Set when a setup change needs a new connection during the wait of a
    /// [`DeviceMsg::Disconnect`]. A connect or command in the wait then connects again with the
    /// new values.
    stale_config: bool,
    /// How long the last connects took. They set the time limit of the connect tries, see
    /// [`discovery::Stall`].
    connect_times: discovery::ConnectTimes,
    /// Incremented on each connect and disconnect. Results of older connections are ignored.
    generation: u64,
    connected_at: Option<Instant>,
    /// The answers of the start are not in: the sends are marked, see
    /// `DenonActor::start_pending`. It stays set after the connection is closed: the last state
    /// is not complete either. See `start_first_emit`.
    start_wait: bool,
    /// The first send of a connection waits for HEOS, see `DenonActor::heos_pending`. Nothing is
    /// sent. See `start_first_emit`.
    heos_wait: bool,
    /// The longest wait of the first send of a connection for HEOS.
    first_emit_limit: Duration,
    /// The end of the wait of the first send of the last connection for HEOS, see
    /// `start_first_emit`.
    heos_wait_until: Option<Instant>,
    /// The longest time that the sends of a connection are marked as not complete.
    start_answer_limit: Duration,
    /// An emit is scheduled.
    emit_due: bool,
    /// The groups that changed since the last send. The next emit builds the entities that
    /// show them.
    dirty: Dirty,
    /// A read of the values in `reload_queries` is planned.
    reload_due: bool,
    /// A read of the Dirac Live filter is planned, see `Self::read_filter_later`.
    filter_read_due: bool,
    /// The main zone went on during the start: the planned read of `reload_queries` also asks
    /// the Dirac Live filter if it is not known or its mark is set then, see `Self::reload_now`.
    /// A power on after the start sets the mark of the filter and plans the filter query itself.
    power_filter_read: bool,
    /// The receiver has reported its speaker preset on this connection.
    preset_seen: bool,
    /// The values to read again, without duplicates.
    reload_queries: Vec<Query>,
    /// Network audio was paused with the pause command. See `View::paused`.
    paused: bool,
    /// The media player lists the `repeat` and `shuffle` features: the value that the device
    /// manager has. It changes only on a known value, see `DenonActor::check_repeat_shuffle`.
    repeat_shuffle: bool,
    /// Time before a page or a telnet query that failed is tried again.
    page_retry_delay: Duration,
    /// Time between reads over HTTP while telnet is down.
    poll_interval: Duration,
    /// Time between signal reads in place of the one from the configuration. For tests.
    signal_interval: Option<Duration>,
    /// Commands run one after the other.
    cmd_lock: Arc<tokio::sync::Mutex<()>>,
    /// Single entity commands, not for HEOS, that wait for the connect or for `cmd_lock`. A new
    /// one is dropped at `command::MAX_WAITING_CMDS`.
    waiting_cmds: usize,
    /// Gets a new value at each `stop_runs`: a new command that can be sent, the release of a
    /// hold, a stop of the Remote, a `Disconnect` and a close of the connection, but not the
    /// close of [`CloseKind::ConnectRetry`]. A remote run whose first step has not taken the
    /// command lock stops when it gets one after its command was received. A hold that gets one
    /// before its first send has ended starts no repeat.
    run_stop: watch::Sender<()>,
    /// Gets a new value at each `stop_runs` and at each `stop_sends`
    /// ([`DeviceMsg::StandbyEnded`] and the close of [`CloseKind::ConnectRetry`]). A remote run
    /// stops when it gets one after its first step took the command lock, and the repeat of a
    /// hold when it gets one after it started.
    send_stop: watch::Sender<()>,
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
    /// `key` is shared with the device manager, which uses it to tell this actor from an older one.
    /// The events go to `events`, see [`EventSink`].
    pub fn new(key: Arc<str>, cfg: DeviceConfig, events: EventSink) -> Self {
        let gate = discovery::ReadGate::new();
        gate.set_absent(cfg.absent());
        Self {
            key,
            cfg: Arc::new(cfg),
            cfg_version: 0,
            events,
            avr: None,
            connect_web_port: None,
            failed_pages: FailedPages::default(),
            heos: None,
            heos_generation: 0,
            heos_position: None,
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
            early_end: watch::Sender::new(()),
            want: false,
            shown_want: false,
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
            retry_at_once: false,
            look_up: false,
            attempt: watch::Sender::new(0),
            me: OwnAddr::none(),
            disconnects: 0,
            stale_config: false,
            connect_times: discovery::ConnectTimes::default(),
            generation: 0,
            connected_at: None,
            start_wait: false,
            heos_wait: false,
            first_emit_limit: FIRST_EMIT_LIMIT,
            heos_wait_until: None,
            start_answer_limit: START_ANSWER_LIMIT,
            emit_due: false,
            dirty: Dirty::ALL,
            reload_due: false,
            filter_read_due: false,
            power_filter_read: false,
            preset_seen: false,
            reload_queries: Vec::new(),
            paused: false,
            repeat_shuffle: false,
            page_retry_delay: discovery::PAGE_RETRY_DELAY,
            poll_interval: HTTP_POLL_INTERVAL,
            signal_interval: None,
            cmd_lock: Arc::default(),
            waiting_cmds: 0,
            run_stop: watch::Sender::new(()),
            send_stop: watch::Sender::new(()),
            expected: Arc::default(),
            timers: Timers::default(),
            start_stopper: None,
            gate,
            probe: ProbeState::default(),
            probe_limit: discovery::PROBE_LIMIT,
            probe_link_wait: PROBE_LINK_WAIT,
        }
    }

    /// The actor of a media player that lists the `repeat` and `shuffle` features (`listed`) or
    /// does not list them: the value that the device manager has for the receiver.
    #[must_use]
    pub const fn with_repeat_shuffle(mut self, listed: bool) -> Self {
        self.repeat_shuffle = listed;
        self
    }

    /// The receiver answers: telnet is connected, or the last read over HTTP worked.
    fn linked(&self) -> bool {
        self.http_ok || (self.cfg.use_telnet && self.telnet_up)
    }

    /// Set the status and show it, if the shown status is different. `Disconnected` is shown
    /// again when [`Self::want`] changed, so that a disconnect that is asked for after a lost
    /// connection is seen.
    fn set_status(&mut self, status: DeviceStatus) {
        self.status = status;
        let changed = *self.status_tx.borrow() != status;
        if changed {
            let old = self.status_tx.send_replace(status);
            debug!("[{}] status {old:?} -> {status:?}", self.cfg.name);
        }
        if changed || (status == DeviceStatus::Disconnected && self.shown_want != self.want) {
            self.shown_want = self.want;
            self.events.send_event(DeviceEvent::Status {
                status,
                wanted: self.want,
            });
        }
    }
}

/// Messages that the actor loop handles in a row before it polls the futures, also when more
/// messages are queued. The same limit as in actix 0.13.
const MAX_MESSAGES_IN_A_ROW: usize = 256;

/// Receive a message without the coop budget of the task, as the actix mailbox does. The actor
/// loop limits the messages in a row.
fn recv(
    rx: &mut mpsc::UnboundedReceiver<DeviceMsg>,
    cx: &mut Context<'_>,
) -> Poll<Option<DeviceMsg>> {
    std::pin::pin!(tokio::task::unconstrained(rx.recv())).poll(cx)
}

impl DenonActor {
    /// The future of the actor loop, which reads the messages of `rx`. `me` is a weak sender of
    /// the channel of `rx`: the address of the actor for its own futures. Run it as a task on the
    /// current thread, see [`PanicReport::spawn_local`](crate::panics::PanicReport::spawn_local).
    pub fn into_task(
        mut self,
        me: mpsc::WeakUnboundedSender<DeviceMsg>,
        rx: mpsc::UnboundedReceiver<DeviceMsg>,
    ) -> impl Future<Output = ()> + 'static {
        self.me = OwnAddr(me);
        // A step of a remote run that sets the filter mark gets its filter read planned at
        // once, not only at the end of the run. A send that ends after its command was answered
        // with a timeout gets its read planned too.
        let me = self.me.clone();
        self.expected
            .tell_marks(move || me.send(InternalMsg::FilterMarked));
        self.run(rx)
    }

    /// Start the actor as a task on the current thread. Needs a [`tokio::task::LocalSet`].
    #[cfg(test)]
    pub fn start(self) -> DeviceAddr {
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::task::spawn_local(self.into_task(tx.downgrade(), rx));
        DeviceAddr::new(tx)
    }

    /// The actor loop. It schedules as actix 0.13 does, see the table in the `ctx` module. It
    /// handles one message or one callback at a time, with `&mut self`. No future runs while
    /// it does. It handles up to [`MAX_MESSAGES_IN_A_ROW`] queued messages, then polls each
    /// future and stream once and runs the callbacks of the ended futures and of each ready
    /// stream item. After a full batch the task yields to other tasks. The loop ends after
    /// [`DeviceMsg::Stop`], or when no [`DeviceAddr`] sends to the actor and no future is left.
    ///
    /// [`DeviceAddr`]: crate::device::DeviceAddr
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<DeviceMsg>) {
        let mut ctx = Ctx::new();
        self.started();
        let mut open = true;
        std::future::poll_fn(|cx| {
            loop {
                let mut batch = 0;
                while open && batch < MAX_MESSAGES_IN_A_ROW && !ctx.stopping() {
                    match recv(&mut rx, cx) {
                        Poll::Ready(Some(msg)) => {
                            self.dispatch(msg, &mut ctx);
                            batch += 1;
                        }
                        // No address sends to the actor.
                        Poll::Ready(None) => open = false,
                        Poll::Pending => break,
                    }
                }
                if ctx.stopping() {
                    return Poll::Ready(());
                }
                let changed = ctx.poll_pass(&mut self, cx);
                if ctx.stopping() {
                    return Poll::Ready(());
                }
                if batch == MAX_MESSAGES_IN_A_ROW {
                    // More messages can be queued. Other tasks run first.
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
                // Without a start or cancel, the wakers of the futures and of the channel run
                // the next pass.
                if !changed {
                    return if !open && ctx.is_idle() {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    };
                }
            }
        })
        .await;
        self.stopped(&mut ctx);
        // The receiver goes last, so `DeviceAddr::connected` is `false` only after the actor and
        // its futures are dropped. The answer channels in the futures and in the queued messages
        // are dropped: the callers that wait for an answer get `DeviceStopped`.
        drop(ctx);
        drop(self);
        drop(rx);
    }

    /// Handle a message. A request gets its answer here, or from a future of the actor.
    fn dispatch(&mut self, msg: DeviceMsg, ctx: &mut Ctx<Self>) {
        match msg {
            DeviceMsg::Connect => self.start_connect_for_remote(ctx),
            DeviceMsg::Disconnect => self.disconnect(ctx),
            DeviceMsg::StandbyEnded => self.standby_ended(ctx),
            DeviceMsg::RefreshPosition => self.refresh_position(ctx),
            DeviceMsg::SendAll => self.emit(),
            DeviceMsg::Stop => {
                self.want = false;
                ctx.stop();
            }
            DeviceMsg::UpdateConfig(cfg) => self.update_config(*cfg, ctx),
            DeviceMsg::ProbeNow(reply) => self.on_probe(probe::ProbeEvent::Asked(reply), ctx),
            DeviceMsg::Command(msg, reply) => self.command(msg, reply, ctx),
            DeviceMsg::Internal(Internal(msg)) => self.internal(msg, ctx),
            #[cfg(test)]
            DeviceMsg::Run(f) => f(self, ctx),
        }
    }

    /// Handle a message of the actor to itself.
    fn internal(&mut self, msg: InternalMsg, ctx: &mut Ctx<Self>) {
        match msg {
            InternalMsg::InfoChanged(generation, version, info) => {
                if generation == self.generation {
                    self.info_changed(*info, version, ctx);
                }
            }
            InternalMsg::WebUnreachable(generation) => self.web_unreachable(generation, ctx),
            InternalMsg::StartSynced(generation) => self.start_synced(generation, ctx),
            InternalMsg::Early(attempt, avr) => self.early(attempt, avr),
            InternalMsg::SendAgain(ask, reply) => {
                let _ = reply.send(self.send_again_target(&ask));
            }
            InternalMsg::FilterMarked => self.read_old_filter(ctx),
        }
    }

    fn started(&mut self) {
        self.emit();
    }

    fn stopped(&mut self, ctx: &mut Ctx<Self>) {
        self.close(ctx);
    }
}
