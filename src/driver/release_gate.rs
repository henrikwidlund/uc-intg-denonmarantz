// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The release gate of one receiver: it decides who tells the device actor that a standby ended
//! before it was seen, the link or a command handler.
//!
//! The link and a command handler run as two tasks, and nothing orders their messages to the
//! actor. The command that woke the Remote must reach the actor after
//! [`DeviceMsg::StandbyEnded`]: that message ends the remote runs that send, so a run that
//! started before it loses its steps after the first.
//!
//! The gate has its own [`Wanted`] of the device, which counts the releases that the gate has
//! not given out. The link and the command handlers of the receiver share it. Whoever holds the
//! gate first and finds a release with the receiver wanted takes the release and sends
//! `StandbyEnded`, while it holds the gate. A handler queues its command before it lets go, so
//! the link cannot put its message between the two.
//!
//! A handler takes a release only while the receiver is wanted. While the standby goes on, the
//! release stays in the gate. If the link looks first, it sends [`DeviceMsg::Disconnect`] from
//! its own count and takes the releases of the gate as seen. If a wake comes first, the first
//! handler after it, or the link, finds the release.
//!
//! [`DeviceMsg::StandbyEnded`]: crate::device::DeviceMsg::StandbyEnded
//! [`DeviceMsg::Disconnect`]: crate::device::DeviceMsg::Disconnect

use futures::FutureExt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use ucr_integration::Wanted;

/// The release gate of one receiver, see the module docs. Clones share the gate.
#[derive(Clone)]
pub struct ReleaseGate {
    /// What the gate has seen of the device. The releases after it are not given out yet.
    seen: Arc<Mutex<Wanted>>,
}

impl ReleaseGate {
    /// A gate for the device of `wanted`, from its `DeviceHandle::wanted`. The releases before
    /// that call do not count.
    pub fn new(wanted: Wanted) -> Self {
        Self {
            seen: Arc::new(Mutex::new(wanted)),
        }
    }

    /// Hold the gate until the returned value is dropped. Do not keep it over an `.await`.
    ///
    /// A panic while the gate is held leaves its value valid: [`Wanted`] stores what it has seen
    /// in one step. So a poisoned lock is used as it is.
    #[must_use = "the gate is held only while the value lives"]
    pub fn hold(&self) -> Held<'_> {
        Held(self.seen.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The held gate, see [`ReleaseGate::hold`]. No other holder can look or send until it is
/// dropped.
pub struct Held<'a>(MutexGuard<'a, Wanted>);

impl Held<'_> {
    /// True if the receiver is wanted now and was released since the gate took the releases as
    /// seen last. The releases so far are then taken as seen, and the caller sends
    /// [`DeviceMsg::StandbyEnded`] before it drops the gate. While the receiver is not wanted,
    /// nothing is taken.
    ///
    /// [`DeviceMsg::StandbyEnded`]: crate::device::DeviceMsg::StandbyEnded
    #[must_use = "the release is taken: the caller sends `StandbyEnded`"]
    pub fn take_standby_end(&mut self) -> bool {
        self.0.get() && self.take()
    }

    /// Take the releases so far as seen: they give no [`DeviceMsg::StandbyEnded`] later. For the
    /// link, when it sends [`DeviceMsg::Disconnect`], and at a wake while it has no open
    /// [`DeviceMsg::Connect`].
    ///
    /// [`DeviceMsg::StandbyEnded`]: crate::device::DeviceMsg::StandbyEnded
    /// [`DeviceMsg::Disconnect`]: crate::device::DeviceMsg::Disconnect
    /// [`DeviceMsg::Connect`]: crate::device::DeviceMsg::Connect
    pub fn forget(&mut self) {
        let _ = self.take();
    }

    /// Take the releases so far as seen. True if there was one.
    fn take(&mut self) -> bool {
        matches!(poll_once(self.0.released()), Some(Ok(())))
    }
}

/// Poll `future` once, without the coop budget of the task: a tokio future can answer `Pending`
/// when the budget is used up, also when its value is there.
pub(super) fn poll_once<F: Future>(future: F) -> Option<F::Output> {
    tokio::task::unconstrained(future).now_or_never()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::DeviceAddr;
    use crate::driver::entity_set::add_entities;
    use crate::entities::EntityKind;
    use crate::entities::tests::cfg;
    use crate::test_support::alloc_count::measure;
    use crate::test_support::{TestDriver, subscribe, until};
    use tokio::sync::mpsc;
    use ucr_integration_testing::TestRemote;

    /// A driver with the entities of the test receiver, their gate, a value that reads whether
    /// the device is wanted, and a Remote that uses the device.
    async fn gated() -> (TestDriver, ReleaseGate, Wanted, TestRemote) {
        let driver = TestDriver::start().await;
        let cfg = cfg(true, true);
        let device = driver
            .handle()
            .add_device(cfg.key())
            .await
            .expect("add the device");
        let probe = device.wanted();
        // No command is sent: the handlers need no actor.
        let (tx, _) = mpsc::unbounded_channel();
        let entities = add_entities(&device, &cfg, &DeviceAddr::new(tx), false)
            .await
            .expect("add the entities");
        let mut remote = driver.remote().await;
        let player = EntityKind::MediaPlayer.entity_id(cfg.key());
        subscribe(&mut remote, &[&player]).await;
        until("the device is wanted", || probe.get()).await;
        (driver, entities.gate, probe, remote)
    }

    async fn event(remote: &mut TestRemote, msg: &str) {
        remote.send_event(msg, None).await.expect("send the event");
    }

    async fn stop(driver: TestDriver, remote: TestRemote) {
        remote.close().await;
        driver.stop().await.expect("a clean stop");
    }

    /// A release with its wake is given out once, to the first that looks, also through a clone
    /// of the gate. Without a release nothing is given out.
    #[tokio::test]
    async fn a_release_with_its_wake_is_given_out_once() {
        let (driver, gate, probe, mut remote) = gated().await;
        let other = gate.clone();
        assert!(!gate.hold().take_standby_end(), "no release yet");
        event(&mut remote, "enter_standby").await;
        until("the device is not wanted", || !probe.get()).await;
        event(&mut remote, "exit_standby").await;
        until("the device is wanted again", || probe.get()).await;
        assert!(other.hold().take_standby_end(), "the first look");
        assert!(!gate.hold().take_standby_end(), "the second look");
        assert!(!other.hold().take_standby_end(), "the third look");
        stop(driver, remote).await;
    }

    /// While the device is not wanted, a release stays in the gate: the wake that follows finds
    /// it. A release that was forgotten is not given out.
    #[tokio::test]
    async fn a_release_without_a_wake_stays_in_the_gate() {
        let (driver, gate, probe, mut remote) = gated().await;
        event(&mut remote, "enter_standby").await;
        until("the device is not wanted", || !probe.get()).await;
        assert!(!gate.hold().take_standby_end(), "not wanted");
        event(&mut remote, "exit_standby").await;
        until("the device is wanted again", || probe.get()).await;
        assert!(gate.hold().take_standby_end(), "the release was kept");

        event(&mut remote, "enter_standby").await;
        until("the device is not wanted again", || !probe.get()).await;
        gate.hold().forget();
        event(&mut remote, "exit_standby").await;
        until("the device is wanted once more", || probe.get()).await;
        assert!(!gate.hold().take_standby_end(), "the release was forgotten");
        stop(driver, remote).await;
    }

    /// A gate whose lock is poisoned works after the panic.
    #[tokio::test]
    async fn a_poisoned_gate_is_used_as_it_is() {
        let (driver, gate, probe, mut remote) = gated().await;
        let held = gate.clone();
        let panicked = std::thread::spawn(move || {
            let _held = held.hold();
            panic!("test panic while the gate is held");
        })
        .join();
        assert!(panicked.is_err());
        assert!(gate.seen.is_poisoned());
        event(&mut remote, "enter_standby").await;
        until("the device is not wanted", || !probe.get()).await;
        event(&mut remote, "exit_standby").await;
        until("the device is wanted again", || probe.get()).await;
        assert!(gate.hold().take_standby_end());
        assert!(!gate.hold().take_standby_end());
        stop(driver, remote).await;
    }

    /// A release is found also when the coop budget of the task is used up: a handler runs in a
    /// task of the library that can have used it. Many gates look in one poll of the task, more
    /// than the budget allows.
    #[tokio::test]
    async fn a_release_is_found_with_the_budget_used_up() {
        let (driver, _gate, probe, mut remote) = gated().await;
        let gates: Vec<_> = (0..1000).map(|_| ReleaseGate::new(probe.clone())).collect();
        event(&mut remote, "enter_standby").await;
        until("the device is not wanted", || !probe.get()).await;
        event(&mut remote, "exit_standby").await;
        until("the device is wanted again", || probe.get()).await;
        let found = gates
            .iter()
            .filter(|gate| gate.hold().take_standby_end())
            .count();
        assert_eq!(gates.len(), found);
        stop(driver, remote).await;
    }

    /// The look of a command without a release allocates nothing. Each command does it.
    #[tokio::test]
    async fn alloc_look_without_a_release() {
        let (driver, gate, _probe, remote) = gated().await;
        let mut taken = false;
        let ((), allocs) = measure(|| taken |= gate.hold().take_standby_end());
        assert!(!taken);
        assert_eq!(0, allocs.blocks);
        stop(driver, remote).await;
    }
}
