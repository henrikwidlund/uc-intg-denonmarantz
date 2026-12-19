// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The way from the setup flow to the device manager: a probe through the device actor of a
//! configured receiver, and the start of a receiver without an actor after a setup.

use crate::config_store::ProbeResult;
use denon_marantz::Error as AvrError;
use tokio::sync::{mpsc, oneshot};

/// The answer to [`ManagerHost::probe`].
#[derive(Debug)]
pub enum HostProbe {
    /// The device actor made the probe on its telnet connection and stored a successful result
    /// itself.
    /// The setup adds the result to the receiver that it returns, see
    /// `DeviceConfig::add_probe`.
    Probed(Result<ProbeResult, AvrError>),
    /// The device actor wants no telnet connection (HTTP mode, or no connection and none wanted),
    /// or the receiver has no running actor: the setup can open its own connection.
    NoLink,
}

/// A request of the setup flow, see [`ManagerHost`].
#[derive(Debug)]
pub enum HostRequest {
    /// Probe the receiver with this key through its device actor.
    Probe(String, oneshot::Sender<HostProbe>),
    /// Start the receiver with this key again if it has no actor, see [`ManagerHost::start_again`].
    StartAgain(String),
}

/// The handle of the setup flow to the device manager.
#[derive(Debug, Clone)]
pub struct ManagerHost {
    requests: mpsc::UnboundedSender<HostRequest>,
}

/// The requests of a [`ManagerHost`], for the device manager.
#[derive(Debug)]
pub struct HostRequests {
    rx: mpsc::UnboundedReceiver<HostRequest>,
}

impl HostRequests {
    /// The next request. `None` when all hosts are gone.
    pub async fn next(&mut self) -> Option<HostRequest> {
        self.rx.recv().await
    }
}

/// A [`ManagerHost`] and the receiver of its requests.
pub fn host() -> (ManagerHost, HostRequests) {
    let (requests, rx) = mpsc::unbounded_channel();
    (ManagerHost { requests }, HostRequests { rx })
}

impl ManagerHost {
    /// Send a request and wait for its answer. `None` if the manager has stopped.
    async fn ask<T>(&self, request: impl FnOnce(oneshot::Sender<T>) -> HostRequest) -> Option<T> {
        let (reply, answer) = oneshot::channel();
        self.requests.send(request(reply)).ok()?;
        answer.await.ok()
    }

    /// Probe the receiver with `key` through its device actor. Some old receivers allow only one
    /// telnet connection, so the actor probes first. [`HostProbe::NoLink`] also when the manager
    /// has stopped.
    pub async fn probe(&self, key: &str) -> HostProbe {
        let key = key.to_owned();
        self.ask(|reply| HostRequest::Probe(key, reply))
            .await
            .unwrap_or(HostProbe::NoLink)
    }

    /// Ask the device manager to start the receiver with `key` again if it has no actor, see
    /// [`crate::panics`]. The setup sends it before the library stores the receiver: a running
    /// receiver ignores it, and a changed configuration comes later from the store. The receiver
    /// also starts when nothing is stored after it, for example when the library refuses a paired
    /// receiver as configured already. Does not wait. Nothing happens if the manager has stopped.
    pub fn start_again(&self, key: &str) {
        let _ = self.requests.send(HostRequest::StartAgain(key.to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A probe after the device manager stopped is `NoLink`: the setup can open its own
    /// connection.
    #[tokio::test]
    async fn a_probe_without_the_manager_is_no_link() {
        let (host, requests) = host();
        drop(requests);
        assert!(matches!(host.probe("A").await, HostProbe::NoLink));
    }
}
