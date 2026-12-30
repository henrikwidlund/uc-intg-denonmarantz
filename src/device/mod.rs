// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Receivers: one actor per receiver, discovery and commands.

mod actor;
#[cfg(test)]
mod command_tests;
mod commands;
pub mod discovery;
pub mod heos;
pub mod state;

pub use actor::DenonActor;
pub(crate) use actor::FIRST_EMIT_LIMIT;
#[cfg(test)]
pub(crate) use actor::send_capacity;
#[cfg(test)]
pub(crate) use actor::tests::test_hooks::TestFn;
pub(crate) use commands::Expected;

use crate::config_store::{DeviceConfig, ProbeResult};
use crate::entities::command::{DeviceOp, EntityCommand};
use crate::entities::{Change, EntityKind};
use crate::errors::ServiceError;
#[cfg(test)]
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

/// An entity command is answered at most this long after it came. The core waits 10 s for the
/// answer.
pub const COMMAND_LIMIT: Duration = Duration::from_secs(9);

/// Text of the error for a command to a device actor that has stopped. See [`crate::panics`].
pub const DEVICE_STOPPED: &str = "The receiver is not available";

/// Connection status of a receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceStatus {
    Disconnected,
    Connecting,
    Connected,
}

/// Event from a device actor for the link of the device, see [`EventSink`].
#[derive(Debug)]
pub enum DeviceEvent {
    /// Attributes that might have changed, per entity.
    Changes {
        changes: Vec<Change>,
        /// The receiver has not answered all queries of the start: a value that is not known
        /// does not replace a known one, see `entities::Attributes::keep_known`.
        start_pending: bool,
        /// The same for the numbers of `discovery::LATE_QUERIES`, also after the start and while
        /// the main zone is not on: the receiver gets these queries once after the start, and it
        /// may not answer them. Set in a send with the sound settings while the entities are
        /// available.
        keep_late: bool,
    },
    /// The connection status changed. Also sent when the status stays
    /// [`DeviceStatus::Disconnected`] and `wanted` changes: a disconnect was asked for after the
    /// connection was lost.
    Status {
        status: DeviceStatus,
        /// A connection is wanted: a connect or a command asked for it, and no disconnect was
        /// asked for since. With [`DeviceStatus::Disconnected`], `true` means that the connection
        /// was lost or could not be made.
        wanted: bool,
    },
    /// Makes the link panic.
    #[cfg(test)]
    Panic,
}

/// The receiver found new values: the configuration changed and must be saved. For the device
/// manager, see [`EventSink::send_config`].
#[derive(Debug)]
pub struct ConfigChanged {
    /// The key of the actor that sent it.
    pub key: Arc<str>,
    /// The number of `UpdateConfig` messages that the actor got before it sent this.
    pub version: u64,
    pub cfg: Box<DeviceConfig>,
}

/// A message of a device actor for the device manager, see [`EventSink`]. The manager reads the
/// messages of one actor in the order they were sent.
#[derive(Debug)]
pub enum ActorReport {
    /// See [`EventSink::send_config`].
    Config(ConfigChanged),
    /// See [`EventSink::send_repeat_shuffle`].
    RepeatShuffle {
        /// The key of the actor that sent it.
        key: Arc<str>,
        /// The media player lists the `repeat` and `shuffle` features.
        listed: bool,
    },
}

/// Where a device actor sends its events: each [`DeviceEvent`] goes to the link of the device, each
/// [`ActorReport`] to the device manager.
pub struct EventSink {
    events: mpsc::UnboundedSender<DeviceEvent>,
    reports: mpsc::UnboundedSender<ActorReport>,
}

impl EventSink {
    /// A sink that sends its reports to `reports`, and the receiver of its [`DeviceEvent`]s.
    pub fn channel(
        reports: mpsc::UnboundedSender<ActorReport>,
    ) -> (Self, mpsc::UnboundedReceiver<DeviceEvent>) {
        let (events, rx) = mpsc::unbounded_channel();
        (Self { events, reports }, rx)
    }

    /// Queue `event` for the link. It is dropped if the link is gone.
    pub fn send_event(&self, event: DeviceEvent) {
        let _ = self.events.send(event);
    }

    /// Queue `changed` for the device manager. It is dropped if the device manager is gone.
    pub fn send_config(&self, changed: ConfigChanged) {
        let _ = self.reports.send(ActorReport::Config(changed));
    }

    /// Tell the device manager that the media player of the actor with `key` must list the
    /// `repeat` and `shuffle` features (`listed`) or must not list them. The manager gives the
    /// media player its definition. The report is dropped if the device manager is gone.
    pub fn send_repeat_shuffle(&self, key: Arc<str>, listed: bool) {
        let _ = self
            .reports
            .send(ActorReport::RepeatShuffle { key, listed });
    }
}

/// Message to a device actor. The actor handles one message at a time, in the order they came.
pub enum DeviceMsg {
    /// Connect, and stay connected. If a connect runs and fails, the next one starts without the
    /// reconnect delay. While connected in telnet mode with telnet down, it ends the wait before
    /// the next telnet try, see `DenonActor::wake_telnet`.
    Connect,
    /// Disconnect, and stay disconnected.
    Disconnect,
    /// The Remote went to standby and left it before the link saw the standby, for example
    /// while the driver was suspended with the Remote. The release can also be another release
    /// of the last Remote, such as a disconnect or an unsubscribe. The remote runs that send and
    /// the repeat of a held button end. Commands and remote runs that wait for the connect or
    /// for the command before them are kept and sent. A hold whose first send has not ended is
    /// sent and repeats until its release. Then as `Connect`. Nothing closes.
    StandbyEnded,
    /// Send the media player with the HEOS position of now, if the main zone plays HEOS and HEOS
    /// gave a position, or if the HEOS position changed, also when HEOS cleared it. Else nothing
    /// is sent. A Remote that wakes up needs a position with a new time: it does not count on from
    /// an old time. After a step of the wall clock, the actor takes the HEOS position again. The
    /// link sends the position only if it gives the Remote something new.
    RefreshPosition,
    /// Send all entities. The link asks for them after each change of the entities.
    SendAll,
    /// Disconnect and stop the actor. The answers of the requests that wait are dropped: the
    /// callers that wait for them get [`DeviceStopped`].
    Stop,
    /// New configuration of the device.
    UpdateConfig(Box<DeviceConfig>),
    /// See [`ProbeNow`].
    ProbeNow(oneshot::Sender<ProbeAnswer>),
    /// Entity command, with the channel for the answer if the sender wants one. The actor logs
    /// each error of a command.
    Command(Command, Option<CommandReply>),
    /// A message of the actor to itself, from one of its futures.
    Internal(actor::Internal),
    /// Runs the function on the actor.
    #[cfg(test)]
    Run(TestFn),
}

/// A message with an answer, see [`DeviceAddr::send`].
pub trait Request {
    type Reply;

    /// The message, with the channel for the answer.
    fn into_msg(self, reply: oneshot::Sender<Self::Reply>) -> DeviceMsg;
}

/// The channel for the answer to an entity command.
pub type CommandReply = oneshot::Sender<Result<(), ServiceError>>;

impl Request for Command {
    type Reply = Result<(), ServiceError>;

    fn into_msg(self, reply: oneshot::Sender<Self::Reply>) -> DeviceMsg {
        DeviceMsg::Command(self, Some(reply))
    }
}

impl From<Command> for DeviceMsg {
    /// The command without a channel for the answer.
    fn from(cmd: Command) -> Self {
        Self::Command(cmd, None)
    }
}

/// Probe the receiver on the telnet connection of the actor, for the setup. The actor stores each
/// result in its configuration and sends it to the device manager, also when the caller is gone. A
/// caller that is gone before the probe starts gets no probe. While a connect runs or comes, telnet
/// is down, or the reads of the start run, the actor waits a short time, see
/// `DenonActor::setup_step`. A probe that the actor ends gives `DeviceStopped`, see
/// [`ProbeAnswer::Probed`].
pub struct ProbeNow;

impl Request for ProbeNow {
    type Reply = ProbeAnswer;

    fn into_msg(self, reply: oneshot::Sender<ProbeAnswer>) -> DeviceMsg {
        DeviceMsg::ProbeNow(reply)
    }
}

/// The answer did not come: the device actor has stopped, or it ended the request without an
/// answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceStopped;

/// Address of a device actor. Clones share the address: when the device manager restarts the
/// receiver, after a panic or for a setup of a receiver without an actor, it points the
/// address to the new actor, see [`Self::repoint`]. The channel has no limit, so a message
/// is queued at once.
#[derive(Clone)]
pub struct DeviceAddr {
    tx: Arc<Mutex<mpsc::UnboundedSender<DeviceMsg>>>,
}

impl DeviceAddr {
    pub(crate) fn new(tx: mpsc::UnboundedSender<DeviceMsg>) -> Self {
        Self {
            tx: Arc::new(Mutex::new(tx)),
        }
    }

    /// Queue a message. It is dropped if the actor has stopped.
    pub fn do_send(&self, msg: impl Into<DeviceMsg>) {
        let _ = self.try_send(msg);
    }

    /// Queue a message. Gives the message back if the actor has stopped.
    pub fn try_send(&self, msg: impl Into<DeviceMsg>) -> Result<(), DeviceMsg> {
        let msg = msg.into();
        self.sender().send(msg).map_err(|e| e.0)
    }

    /// Queue a message now and return its answer. The message is queued before the returned
    /// future runs, so it keeps its place before later messages.
    pub fn send<M: Request>(
        &self,
        msg: M,
    ) -> impl Future<Output = Result<M::Reply, DeviceStopped>> + use<M> {
        let (reply, answer) = oneshot::channel();
        let msg = msg.into_msg(reply);
        // A stopped actor drops the message, and with it the reply channel.
        let _ = self.sender().send(msg);
        async move { answer.await.map_err(|_| DeviceStopped) }
    }

    /// Send the messages of this address and of each clone to `tx`. Messages that were sent
    /// before stay in the queue of the old actor.
    pub(crate) fn repoint(&self, tx: mpsc::UnboundedSender<DeviceMsg>) {
        *self.sender() = tx;
    }

    /// The address of the actor for its own futures: it does not keep the actor running.
    #[cfg(test)]
    pub(crate) fn downgrade(&self) -> mpsc::WeakUnboundedSender<DeviceMsg> {
        self.sender().downgrade()
    }

    /// The sender of the actor. A panic while the lock is held leaves the sender valid: it is
    /// only read or replaced as a whole. So a poisoned lock is used as it is.
    fn sender(&self) -> MutexGuard<'_, mpsc::UnboundedSender<DeviceMsg>> {
        self.tx.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `false` when the actor has stopped.
    #[cfg(test)]
    pub(crate) fn connected(&self) -> bool {
        !self.sender().is_closed()
    }
}

/// The answer to [`ProbeNow`].
#[derive(Debug)]
pub enum ProbeAnswer {
    /// The actor probed on its connection, and stored the result. `Error::NotConnected` if the
    /// telnet connection did not come in time, if a newer probe ask came before the probe
    /// started, or if telnet dropped during the probe while the actor kept its connection. A probe
    /// that has started and is ended by a closed connection or by a newer probe ask gives no
    /// answer: the caller gets `DeviceStopped`.
    Probed(Result<ProbeResult, denon_marantz::Error>),
    /// The actor has no telnet connection and none comes: the sender may open its own.
    NoLink,
}

/// Entity command with checked parameters, see [`Command::from_entity`].
#[derive(Debug, Clone)]
pub struct Command {
    pub kind: EntityKind,
    /// The name for the log, see [`EntityCommand::parse`].
    pub name: Cow<'static, str>,
    pub op: DeviceOp,
    /// The answer comes at the latest at this time.
    pub deadline: Instant,
}

impl Command {
    /// The parse of an entity command, as a command that came now: the deadline is
    /// [`COMMAND_LIMIT`] from now. A refused command gives its name for the log with the error.
    pub fn from_entity(cmd: EntityCommand) -> Result<Self, (Cow<'static, str>, ServiceError)> {
        let kind = cmd.kind();
        match cmd.parse() {
            (name, Ok(op)) => Ok(Self {
                kind,
                name,
                op,
                deadline: Instant::now() + COMMAND_LIMIT,
            }),
            (name, Err(e)) => Err((name, e)),
        }
    }

    /// The command of the Integration API `cmd_id` with `params` for the entity `kind`, parsed
    /// as the Remote sends it. Panics when the parse refuses it.
    #[cfg(test)]
    pub(crate) fn api(kind: EntityKind, cmd_id: &str, params: Option<Map<String, Value>>) -> Self {
        let cmd = EntityCommand::from_api(kind, cmd_id, params.unwrap_or_default())
            .unwrap_or_else(|e| panic!("{cmd_id}: {e}"));
        Self::from_entity(cmd).unwrap_or_else(|(_, e)| panic!("{cmd_id}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_cfg;

    /// The sink sends each configuration and each report of the `repeat` and `shuffle` features
    /// to the device manager, in the order they were sent, and each status and change to the
    /// link.
    #[test]
    fn the_sink_sends_reports_to_the_manager_and_events_to_the_link() {
        let (reports, mut reports_rx) = mpsc::unbounded_channel();
        let (sink, mut events) = EventSink::channel(reports);
        let key: Arc<str> = "A".into();
        sink.send_event(DeviceEvent::Status {
            status: DeviceStatus::Connected,
            wanted: true,
        });
        sink.send_config(ConfigChanged {
            key: key.clone(),
            version: 3,
            cfg: Box::new(test_cfg()),
        });
        sink.send_event(DeviceEvent::Changes {
            changes: Vec::new(),
            start_pending: false,
            keep_late: false,
        });
        sink.send_repeat_shuffle(key.clone(), true);

        let Ok(ActorReport::Config(changed)) = reports_rx.try_recv() else {
            panic!("a configuration comes first");
        };
        assert!(Arc::ptr_eq(&key, &changed.key));
        assert_eq!((3, test_cfg().id), (changed.version, changed.cfg.id));
        let Ok(ActorReport::RepeatShuffle { key: from, listed }) = reports_rx.try_recv() else {
            panic!("the report comes after the configuration");
        };
        assert!(Arc::ptr_eq(&key, &from));
        assert!(listed);
        assert!(reports_rx.try_recv().is_err());
        assert!(matches!(
            events.try_recv(),
            Ok(DeviceEvent::Status {
                status: DeviceStatus::Connected,
                wanted: true,
            })
        ));
        assert!(matches!(events.try_recv(), Ok(DeviceEvent::Changes { .. })));
        assert!(events.try_recv().is_err());

        // A sink whose receivers are gone drops the events.
        drop((reports_rx, events));
        sink.send_config(ConfigChanged {
            key: key.clone(),
            version: 4,
            cfg: Box::new(test_cfg()),
        });
        sink.send_repeat_shuffle(key, false);
        sink.send_event(DeviceEvent::Status {
            status: DeviceStatus::Disconnected,
            wanted: false,
        });
    }
}
