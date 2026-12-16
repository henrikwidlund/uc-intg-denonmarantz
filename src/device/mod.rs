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
use crate::errors::ServiceError;
use actix::Message;
use serde_json::{Map, Value};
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

/// Event from a device actor to the controller.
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
    Status {
        key: Arc<str>,
        status: DeviceStatus,
    },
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
    /// controller sends the position only if it gives the Remote something new.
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
    /// the configuration to the controller. The actor is the only place that numbers probe
    /// results.
    StoreProbe(Box<ProbeResult>),
    /// Entity command, with the channel for the answer.
    Command(Command, oneshot::Sender<Result<(), ServiceError>>),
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

impl Request for Command {
    type Reply = Result<(), ServiceError>;

    fn into_msg(self, reply: oneshot::Sender<Self::Reply>) -> DeviceMsg {
        DeviceMsg::Command(self, reply)
    }
}

/// Probe the receiver on the telnet connection of the actor, for the setup. The actor stores
/// each result in its configuration and sends it to the controller, also when the caller is
/// gone. A caller that is gone before the probe starts gets no probe. While a connect runs or
/// comes, telnet is down, or the reads of the start run, the actor waits a short time, see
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
        let _ = self.tx.send(msg.into());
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

/// Entity command.
#[derive(Debug, Clone)]
pub struct Command {
    pub kind: EntityKind,
    pub cmd_id: String,
    pub params: Option<Map<String, Value>>,
    /// The answer comes at the latest at this time.
    pub deadline: Instant,
}

impl Command {
    /// A command that came now: the deadline is [`COMMAND_LIMIT`] from now.
    pub fn new(kind: EntityKind, cmd_id: String, params: Option<Map<String, Value>>) -> Self {
        Self {
            kind,
            cmd_id,
            params,
            deadline: Instant::now() + COMMAND_LIMIT,
        }
    }
}
