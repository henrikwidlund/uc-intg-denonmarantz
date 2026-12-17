// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Receivers: one actor per receiver, discovery and commands.

mod actor;
#[cfg(test)]
mod command_tests;
mod commands;
pub mod discovery;
pub mod heos;

pub use actor::DenonActor;
#[cfg(test)]
pub use actor::tests::test_hooks::GetProbeStatus;
#[cfg(test)]
pub(crate) use actor::tests::test_hooks::TestFn;
#[cfg(test)]
pub use actor::tests::test_hooks::Wants;

use crate::config_store::{DeviceConfig, ProbeResult};
use crate::entities::EntityKind;
use crate::entities::command::{DeviceOp, EntityCommand};
use crate::errors::ServiceError;
use actix::{Message, Recipient};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

/// An entity command is answered at most this long after it came. The core waits 10 s for the
/// answer.
pub const COMMAND_LIMIT: Duration = Duration::from_secs(9);

/// Connection status of a receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceStatus {
    Disconnected,
    Connecting,
    Connected,
}

/// Event from a device actor, see [`EventSink`].
#[derive(Debug, Message)]
#[rtype(result = "()")]
pub enum DeviceEvent {
    /// Attributes that might have changed, per entity.
    Changes {
        key: Arc<str>,
        changes: Vec<(EntityKind, Map<String, Value>)>,
        /// The receiver has not answered all queries of the start: a value that is not known
        /// does not replace a known one, see `entities::keep_known`.
        start_pending: bool,
    },
    /// The configuration changed and must be saved. `version` counts the `UpdateConfig`
    /// messages that the actor got before it sent this.
    Config {
        key: Arc<str>,
        version: u64,
        cfg: Box<DeviceConfig>,
    },
    /// The connection status changed. Also sent when the status stays
    /// [`DeviceStatus::Disconnected`] and `wanted` changes: a disconnect was asked for after the
    /// connection was lost.
    Status {
        key: Arc<str>,
        status: DeviceStatus,
        /// A connection is wanted: a connect or a command asked for it, and no disconnect was
        /// asked for since. With [`DeviceStatus::Disconnected`], `true` means that the connection
        /// was lost, could not be made, or is made again for a new configuration.
        #[cfg_attr(
            not(test),
            expect(
                dead_code,
                reason = "the link reads it once main.rs runs on ucr-integration"
            )
        )]
        wanted: bool,
    },
}

/// The receiver found new values: the configuration changed and must be saved. The
/// [`DeviceEvent::Config`] of an [`EventSink::Channel`], for the device manager.
#[derive(Debug)]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the device manager reads it once main.rs runs on ucr-integration"
    )
)]
pub struct ConfigChanged {
    /// The key of the actor that sent it.
    pub key: Arc<str>,
    /// The number of `UpdateConfig` messages that the actor got before it sent this.
    pub version: u64,
    pub cfg: Box<DeviceConfig>,
}

/// Where a device actor sends its events.
pub enum EventSink {
    /// All events go to the actix controller.
    Actix(Recipient<DeviceEvent>),
    /// [`DeviceEvent::Config`] goes to the device manager as [`ConfigChanged`]. The other events
    /// go to the link of the device.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the device manager makes it once main.rs runs on ucr-integration"
        )
    )]
    Channel {
        events: mpsc::UnboundedSender<DeviceEvent>,
        configs: mpsc::UnboundedSender<ConfigChanged>,
    },
}

impl EventSink {
    /// A sink that sends configurations to `configs`, and the receiver of the other events.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the device manager calls it once main.rs runs on ucr-integration"
        )
    )]
    pub fn channel(
        configs: mpsc::UnboundedSender<ConfigChanged>,
    ) -> (Self, mpsc::UnboundedReceiver<DeviceEvent>) {
        let (events, rx) = mpsc::unbounded_channel();
        (Self::Channel { events, configs }, rx)
    }

    /// Queue `event`. It is dropped if its receiver is gone.
    pub fn do_send(&self, event: DeviceEvent) {
        match self {
            Self::Actix(controller) => controller.do_send(event),
            Self::Channel { events, configs } => match event {
                DeviceEvent::Config { key, version, cfg } => {
                    let _ = configs.send(ConfigChanged { key, version, cfg });
                }
                event => {
                    let _ = events.send(event);
                }
            },
        }
    }
}

impl From<Recipient<DeviceEvent>> for EventSink {
    fn from(controller: Recipient<DeviceEvent>) -> Self {
        Self::Actix(controller)
    }
}

/// Message to a device actor. The actor handles one message at a time, in the order they came.
pub enum DeviceMsg {
    /// Connect, and stay connected.
    Connect,
    /// Disconnect, and stay disconnected.
    Disconnect,
    /// Send the media player with the HEOS position of now, if the main zone plays HEOS and HEOS
    /// gave a position, or if the HEOS position changed, also when HEOS cleared it. Else nothing
    /// is sent. A Remote that wakes up needs a position with a new time: it does not count on from
    /// an old time. After a step of the wall clock, the actor takes the HEOS position again. The
    /// controller or the link sends the position only if it gives the Remote something new.
    RefreshPosition,
    /// Disconnect and stop the actor. The answers of the requests that wait are dropped: the
    /// callers that wait for them get [`DeviceStopped`].
    Stop,
    /// New configuration of the device.
    UpdateConfig(Box<DeviceConfig>),
    /// See [`ProbeNow`].
    ProbeNow(oneshot::Sender<ProbeAnswer>),
    /// Store the result of a probe that the setup made on its own connection. The actor gives it
    /// the next number as for its own probes (see `DeviceConfig::add_probe`), stores it, and sends
    /// the configuration to the controller or the device manager. The actor is the only place
    /// that numbers probe results.
    StoreProbe(Box<ProbeResult>),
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

/// Probe the receiver on the telnet connection of the actor, for the setup. The actor stores
/// each result in its configuration and sends it to the controller or the device manager, also
/// when the caller is gone. A caller that is gone before the probe starts gets no probe. While a
/// connect runs or comes, telnet is down, or the reads of the start run, the actor waits a short
/// time, see `DenonActor::setup_step`. A probe that the actor ends gives `DeviceStopped`, see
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

/// Address of a device actor. Clones send to the same actor. The channel has no limit, so a
/// message is queued at once.
#[derive(Clone)]
pub struct DeviceAddr {
    tx: mpsc::UnboundedSender<DeviceMsg>,
}

impl DeviceAddr {
    pub(crate) const fn new(tx: mpsc::UnboundedSender<DeviceMsg>) -> Self {
        Self { tx }
    }

    /// Queue a message. It is dropped if the actor has stopped.
    pub fn do_send(&self, msg: impl Into<DeviceMsg>) {
        let _ = self.try_send(msg);
    }

    /// Queue a message. Gives the message back if the actor has stopped.
    pub fn try_send(&self, msg: impl Into<DeviceMsg>) -> Result<(), DeviceMsg> {
        self.tx.send(msg.into()).map_err(|e| e.0)
    }

    /// Queue a message now and return its answer. The message is queued before the returned
    /// future runs, so it keeps its place before later messages.
    pub fn send<M: Request>(
        &self,
        msg: M,
    ) -> impl Future<Output = Result<M::Reply, DeviceStopped>> + use<M> {
        let (reply, answer) = oneshot::channel();
        // A stopped actor drops the message, and with it the reply channel.
        let _ = self.tx.send(msg.into_msg(reply));
        async move { answer.await.map_err(|_| DeviceStopped) }
    }

    /// `false` when the actor has stopped.
    #[cfg(test)]
    pub(crate) fn connected(&self) -> bool {
        !self.tx.is_closed()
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

    /// A channel sink sends each configuration to the device manager, and each status and change
    /// to the link.
    #[test]
    fn the_sink_sends_configs_to_the_manager_and_the_rest_to_the_link() {
        let (configs, mut configs_rx) = mpsc::unbounded_channel();
        let (sink, mut events) = EventSink::channel(configs);
        let key: Arc<str> = "A".into();
        sink.do_send(DeviceEvent::Status {
            key: key.clone(),
            status: DeviceStatus::Connected,
            wanted: true,
        });
        sink.do_send(DeviceEvent::Config {
            key: key.clone(),
            version: 3,
            cfg: Box::new(test_cfg()),
        });
        sink.do_send(DeviceEvent::Changes {
            key: key.clone(),
            changes: vec![(EntityKind::MediaPlayer, Map::new())],
            start_pending: false,
        });

        let changed = configs_rx.try_recv().expect("a configuration");
        assert!(Arc::ptr_eq(&key, &changed.key));
        assert_eq!((3, test_cfg().id), (changed.version, changed.cfg.id));
        assert!(configs_rx.try_recv().is_err());
        assert!(matches!(
            events.try_recv(),
            Ok(DeviceEvent::Status {
                status: DeviceStatus::Connected,
                wanted: true,
                ..
            })
        ));
        assert!(matches!(events.try_recv(), Ok(DeviceEvent::Changes { .. })));
        assert!(events.try_recv().is_err());

        // A sink whose receivers are gone drops the events.
        drop((configs_rx, events));
        sink.do_send(DeviceEvent::Config {
            key: key.clone(),
            version: 4,
            cfg: Box::new(test_cfg()),
        });
        sink.do_send(DeviceEvent::Status {
            key,
            status: DeviceStatus::Disconnected,
            wanted: false,
        });
    }
}
