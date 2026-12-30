// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The link of one receiver: connects the device actor to the device in `ucr-integration`.
//!
//! - A Remote starts to use the device ([`Wanted::woken`]): the position pre-filter sends the next
//!   pair, and the actor gets [`DeviceMsg::Connect`] if the device is wanted at that moment. When
//!   connected, the actor also gets [`DeviceMsg::RefreshPosition`].
//! - The device stops being wanted after a [`DeviceMsg::Connect`] of the link
//!   ([`Wanted::released`]): the actor gets [`DeviceMsg::Disconnect`]. A release counts also when
//!   the device is already wanted again, so a standby that ends while the link handles an event, or
//!   while the driver is suspended with the Remote, is not missed. A release with its wake, after
//!   which the device is wanted, sends only [`DeviceMsg::StandbyEnded`], and
//!   [`DeviceMsg::RefreshPosition`] when connected: the press that woke the Remote can wait in the
//!   actor, and a `Disconnect` would stop it.
//! - The command handlers of the device run on another task, and the press that woke the Remote can
//!   reach the actor before the link looks. The link and the handlers share a [`ReleaseGate`]: the
//!   first of them that finds the release with the device wanted sends `StandbyEnded`, a handler
//!   before its command. The link then sends no second one. So the actor gets `StandbyEnded` before
//!   the press, and does not end the run of the press with it.
//! - [`DeviceEvent::Changes`]: [`apply`] keeps the attributes in [`Known`] and gives the update of
//!   the values that changed. Each update goes to [`EntityHandle::update`], the one of the media
//!   player through the position pre-filter, which gets each position pair of the actor. While the
//!   start of a connection runs, a value that is not known does not replace a known one, see
//!   [`Attributes::keep_known`]. In a send with `keep_late`, the same holds for a number of
//!   [`number::late`].
//! - [`DeviceEvent::Status`]: [`DeviceHandle::set_connection`], see [`connection`]. A new
//!   connection is shown after the next changes of the device, see [`CONNECTED_HOLD`]. Each
//!   [`DeviceStatus::Connected`] also makes the pre-filter send the next pair.
//! - New entities (see `entity_set::sync`) get the known attributes of their kind. Each time the
//!   entities change, every select, sensor, switch and number gets its known attributes: the
//!   library sends nothing for values that an entity has already. [`Known`] forgets the attributes
//!   of the kinds that the receiver does not have anymore, so that a kind that comes back gets no
//!   old values. Then the link sends [`DeviceMsg::SendAll`] and the actor sends all entities: the
//!   known attributes of an entity can be missing or not complete, and the actor sends an entity
//!   only when one of its values changes.
//!
//! [`ReleaseGate`]: crate::driver::release_gate::ReleaseGate

use crate::device::{DeviceAddr, DeviceEvent, DeviceMsg, DeviceStatus, FIRST_EMIT_LIMIT};
use crate::driver::entity_set::{Entities, NUMBERS, SELECTS, SENSORS, SWITCHES};
use crate::driver::position::PositionFilter;
use crate::driver::release_gate::poll_once;
use crate::entities::media_player::PlayerAttrs;
use crate::entities::number::{self, NumberAttrs};
use crate::entities::remote::RemoteAttrs;
use crate::entities::select::SelectAttrs;
use crate::entities::sensor::SensorAttrs;
use crate::entities::switch::SwitchAttrs;
use crate::entities::{Attributes, Change};
use log::debug;
use std::pin::Pin;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, Sleep};
use ucr_integration::entity::{EntityHandle, EntityKind as LibKind};
use ucr_integration::{DeviceConnection, DeviceHandle, Error, Wanted};

/// Longest wait after [`DeviceStatus::Connected`] for the next changes of the device. The
/// changes, and all events that are queued with them, are applied first, so that the entities
/// are shown again with the new state and not with the state from before the connection.
///
/// The hold must outlast the wait of the first send ([`FIRST_EMIT_LIMIT`]), so that the Remote
/// never sees the old state as connected. It is 500 ms longer.
pub const CONNECTED_HOLD: Duration = FIRST_EMIT_LIMIT.saturating_add(Duration::from_millis(500));

/// The connection that the library shows for a status of the actor. `None`: keep the last one.
///
/// [`DeviceStatus::Connecting`] keeps the last connection. A connect at once of the actor is
/// `Connecting`, so the entities keep what they show until it ends. A connect that failed, or
/// another receiver at the address, is `Disconnected` with `wanted`, and shows the entities as
/// unavailable. A disconnect that was asked for keeps their state.
pub const fn connection(status: DeviceStatus, wanted: bool) -> Option<DeviceConnection> {
    match status {
        DeviceStatus::Connected => Some(DeviceConnection::Connected),
        DeviceStatus::Connecting => None,
        DeviceStatus::Disconnected if wanted => Some(DeviceConnection::Unreachable),
        DeviceStatus::Disconnected => Some(DeviceConnection::Disconnected),
    }
}

/// The update of the library for the new attributes `new` of an entity, and store them in
/// `known`. `None` if nothing changed. In this order:
/// 1. With `start_pending`, a value that is not known does not replace a known one, see
///    [`Attributes::keep_known`].
/// 2. A value equal to the known one is left out. The position pair of the media player is never
///    stored, so it always stays: the position pre-filter of the link decides on each pair.
/// 3. The update is built from what is left, and `known` stores it.
pub fn apply<A: Attributes>(known: &mut A, mut new: A, start_pending: bool) -> Option<A::Update> {
    if start_pending {
        new.keep_known(known);
    }
    new.drop_same(known);
    if new.is_empty() {
        return None;
    }
    let update = new.update();
    new.store(known);
    Some(update)
}

/// The last value of each attribute that the actor sent, per entity, without the position pair of
/// the media player. The arrays are indexed by `kind as usize`.
pub struct Known {
    player: PlayerAttrs,
    remote: RemoteAttrs,
    selects: [SelectAttrs; SELECTS],
    sensors: [SensorAttrs; SENSORS],
    switches: [SwitchAttrs; SWITCHES],
    numbers: [NumberAttrs; NUMBERS],
}

impl Default for Known {
    fn default() -> Self {
        Self {
            player: PlayerAttrs::default(),
            remote: RemoteAttrs::default(),
            selects: std::array::from_fn(|_| SelectAttrs::default()),
            sensors: std::array::from_fn(|_| SensorAttrs::default()),
            switches: std::array::from_fn(|_| SwitchAttrs::default()),
            numbers: std::array::from_fn(|_| NumberAttrs::default()),
        }
    }
}

/// A held [`DeviceStatus::Connected`], see [`CONNECTED_HOLD`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// Nothing is held.
    Off,
    /// No changes came yet.
    Waiting,
    /// Changes came. The connection is shown when no more events are queued.
    Changed,
}

/// The link of one receiver, see the module docs. [`Self::run`] runs it.
pub struct DeviceLink {
    device: DeviceHandle,
    /// Whether a Remote uses the device. A wake from before the start is dropped, and the start
    /// reads the value, see [`Self::new`].
    wanted: Wanted,
    /// The device manager changes the entities when the configuration changes.
    entities: watch::Receiver<Entities>,
    /// The last value of [`Self::entities`] that the link has seen.
    current: Entities,
    actor: DeviceAddr,
    /// The events of the actor, without its configurations.
    events: mpsc::UnboundedReceiver<DeviceEvent>,
    known: Known,
    position: PositionFilter,
    /// The last status of the actor is [`DeviceStatus::Connected`].
    connected: bool,
    holding: Hold,
    /// Ends a [`Hold::Waiting`].
    hold: Pin<Box<Sleep>>,
}

impl DeviceLink {
    /// A link for `device`, with `wanted` from its [`DeviceHandle::wanted`]. At its start the link
    /// drops a wake that came before, reads [`Wanted::get`] and sends [`DeviceMsg::Connect`] if
    /// the device is wanted, see [`Self::run`]. Needs a Tokio runtime with time.
    pub fn new(
        device: DeviceHandle,
        wanted: Wanted,
        mut entities: watch::Receiver<Entities>,
        actor: DeviceAddr,
        events: mpsc::UnboundedReceiver<DeviceEvent>,
    ) -> Self {
        let current = entities.borrow_and_update().clone();
        Self {
            device,
            wanted,
            entities,
            current,
            actor,
            events,
            known: Known::default(),
            position: PositionFilter::default(),
            connected: false,
            holding: Hold::Off,
            hold: Box::pin(tokio::time::sleep(Duration::ZERO)),
        }
    }

    /// Runs the link until the device is removed, the driver stops, the actor drops its sender
    /// of the events, or the device manager aborts it. At the start, the actor gets
    /// [`DeviceMsg::Connect`] if the device is wanted.
    pub async fn run(mut self) {
        // One clone for each wait: each keeps what it has seen.
        let mut woken = self.wanted.clone();
        let mut unwanted = self.wanted.clone();
        // A wake before the start is handled by the start.
        let _ = poll_once(woken.woken());
        // The link sent `Connect`, and no `Disconnect` after it. A `StandbyEnded` keeps it set.
        let mut asked = self.wake(&woken, &mut unwanted, false);
        // The device manager keeps the sender of the entities while the link runs.
        let mut watching = true;
        loop {
            let result = tokio::select! {
                biased;
                event = self.events.recv() => match event {
                    Some(event) => self.handle_queued(event).await,
                    None => break,
                },
                () = self.hold.as_mut(), if self.holding == Hold::Waiting => {
                    self.holding = Hold::Off;
                    self.device.set_connection(DeviceConnection::Connected).await
                }
                changed = self.entities.changed(), if watching => {
                    if changed.is_ok() {
                        self.current = self.entities.borrow_and_update().clone();
                        self.replay()
                            .await
                            .map(|()| self.actor.do_send(DeviceMsg::SendAll))
                    } else {
                        // The device manager has ended: the driver stops.
                        watching = false;
                        Ok(())
                    }
                }
                // Before the wake: a release and a wake that come together give
                // `StandbyEnded`, see `Self::release`.
                gone = unwanted.released(), if asked => gone.map(|()| {
                    asked = self.release(&mut woken, &mut unwanted);
                }),
                woke = woken.woken() => woke.map(|()| {
                    self.position.forget_pair();
                    asked = self.wake(&woken, &mut unwanted, asked);
                }),
            };
            // The device was removed, or the driver stopped.
            if result.is_err() {
                break;
            }
        }
    }

    /// Handle a release that `unwanted` returned. Returns the new `asked`.
    ///
    /// With a wake that came with it, after which the device is wanted, send only
    /// [`DeviceMsg::StandbyEnded`], and [`DeviceMsg::RefreshPosition`] if the actor is connected:
    /// the actor then ends only the runs that send, keeps the commands that wait, and does what
    /// `Connect` does. The `Connect` of the link stays open, so the next standby sends
    /// `Disconnect`. The wake is taken first and the releases so far after it: a release that
    /// comes after the wake is then counted, and the next turn of the loop sends `Disconnect`
    /// for it. Otherwise send [`DeviceMsg::Disconnect`].
    ///
    /// `StandbyEnded` is sent only when the [`ReleaseGate`] still has the release, and while the
    /// gate is held. A command handler that took the release has sent `StandbyEnded` before its
    /// command. A `Disconnect` takes the releases of the gate as seen: they are handled.
    ///
    /// [`ReleaseGate`]: crate::driver::release_gate::ReleaseGate
    fn release(&mut self, woken: &mut Wanted, unwanted: &mut Wanted) -> bool {
        let woke = matches!(poll_once(woken.woken()), Some(Ok(())));
        if woke {
            let _ = poll_once(unwanted.released());
            if woken.get() {
                self.position.forget_pair();
                let mut gate = self.current.gate.hold();
                if gate.take_standby_end() {
                    debug!(
                        "[{}] standby ended before it was seen, ending the runs that send",
                        self.device.id()
                    );
                    self.actor.do_send(DeviceMsg::StandbyEnded);
                } else {
                    debug!(
                        "[{}] standby ended before it was seen, a command told the actor",
                        self.device.id()
                    );
                }
                drop(gate);
                if self.connected {
                    self.actor.do_send(DeviceMsg::RefreshPosition);
                }
                return true;
            }
        }
        debug!(
            "[{}] not used by an awake Remote, disconnecting",
            self.device.id()
        );
        self.current.gate.hold().forget();
        self.actor.do_send(DeviceMsg::Disconnect);
        // No wake, a wake that is not wanted anymore, or the device was removed: the loop ends
        // at the next wait, or the next wake sends `Connect`.
        false
    }

    /// Send [`DeviceMsg::Connect`] if the device is wanted, and [`DeviceMsg::RefreshPosition`]
    /// if the actor is connected. `asked`: the link sent `Connect`, and no `Disconnect` after
    /// it. Returns the new `asked`.
    ///
    /// Without `asked`, the releases so far are taken as seen in `unwanted` first: they came
    /// before this `Connect`, and must not disconnect it. The [`ReleaseGate`] takes them as seen
    /// too: a release from before this `Connect` gives no `StandbyEnded` later. This is also the
    /// start of the link, so a link that starts for a new actor gets a gate without a release.
    ///
    /// [`ReleaseGate`]: crate::driver::release_gate::ReleaseGate
    fn wake(&self, woken: &Wanted, unwanted: &mut Wanted, asked: bool) -> bool {
        if !asked {
            let _ = poll_once(unwanted.released());
            self.current.gate.hold().forget();
        }
        let connect = woken.get();
        if connect {
            self.actor.do_send(DeviceMsg::Connect);
        }
        if self.connected {
            self.actor.do_send(DeviceMsg::RefreshPosition);
        }
        asked || connect
    }

    /// Handle `first` and the events that are queued after it. Then show a held
    /// [`DeviceConnection::Connected`] if changes came.
    async fn handle_queued(&mut self, first: DeviceEvent) -> Result<(), Error> {
        self.event(first).await?;
        while let Ok(event) = self.events.try_recv() {
            self.event(event).await?;
        }
        if self.holding == Hold::Changed {
            self.holding = Hold::Off;
            self.device
                .set_connection(DeviceConnection::Connected)
                .await?;
        }
        Ok(())
    }

    /// Handle an event of the actor. A [`DeviceStatus::Connected`] is held until changes come,
    /// at most until [`Self::hold`] ends.
    async fn event(&mut self, event: DeviceEvent) -> Result<(), Error> {
        match event {
            DeviceEvent::Changes {
                changes,
                start_pending,
                keep_late,
            } => {
                for change in changes {
                    self.update(change, start_pending, keep_late).await?;
                }
                if self.holding == Hold::Waiting {
                    self.holding = Hold::Changed;
                }
            }
            DeviceEvent::Status { status, wanted } => {
                self.connected = status == DeviceStatus::Connected;
                self.holding = Hold::Off;
                if self.connected {
                    self.position.forget_pair();
                    self.holding = Hold::Waiting;
                    self.hold.as_mut().reset(Instant::now() + CONNECTED_HOLD);
                } else if let Some(connection) = connection(status, wanted) {
                    self.device.set_connection(connection).await?;
                }
            }
            #[cfg(test)]
            DeviceEvent::Panic => panic!("test panic of the link"),
        }
        Ok(())
    }

    /// Give each select, sensor, switch and number of [`Self::current`] its known attributes.
    /// [`Self::known`] forgets the attributes of the kinds that are not in [`Self::current`]. The
    /// media player and the remote are left out: they stay while the device exists.
    async fn replay(&mut self) -> Result<(), Error> {
        let (e, known) = (&self.current, &mut self.known);
        for (slot, known) in e.selects.iter().zip(&mut known.selects) {
            replay_slot(slot.as_ref(), known).await?;
        }
        for (slot, known) in e.sensors.iter().zip(&mut known.sensors) {
            replay_slot(slot.as_ref(), known).await?;
        }
        for (slot, known) in e.switches.iter().zip(&mut known.switches) {
            replay_slot(slot.as_ref(), known).await?;
        }
        for (slot, known) in e.numbers.iter().zip(&mut known.numbers) {
            replay_slot(slot.as_ref(), known).await?;
        }
        Ok(())
    }

    /// Report what changed in `change` to the library, see [`apply`]. The values of an entity that
    /// the receiver does not have are kept, but not reported. With `keep_late`, a number of
    /// [`number::late`] is handled as with `start_pending`.
    async fn update(
        &mut self,
        change: Change,
        start_pending: bool,
        keep_late: bool,
    ) -> Result<(), Error> {
        let (e, known) = (&self.current, &mut self.known);
        match change {
            Change::MediaPlayer(attrs) => {
                let update = apply(&mut known.player, *attrs, start_pending)
                    .and_then(|change| self.position.apply(change));
                match update {
                    Some(update) => e.media_player.update(update).await,
                    None => Ok(()),
                }
            }
            Change::Remote(attrs) => match apply(&mut known.remote, attrs, start_pending) {
                Some(update) => e.remote.update(update).await,
                None => Ok(()),
            },
            Change::Select(k, attrs) => {
                let update = apply(&mut known.selects[k as usize], attrs, start_pending);
                update_slot(e.selects[k as usize].as_ref(), update).await
            }
            Change::Sensor(k, attrs) => {
                let update = apply(&mut known.sensors[k as usize], attrs, start_pending);
                update_slot(e.sensors[k as usize].as_ref(), update).await
            }
            Change::Switch(k, attrs) => {
                let update = apply(&mut known.switches[k as usize], attrs, start_pending);
                update_slot(e.switches[k as usize].as_ref(), update).await
            }
            Change::Number(k, attrs) => {
                let keep = start_pending || (keep_late && number::late(k));
                let update = apply(&mut known.numbers[k as usize], attrs, keep);
                update_slot(e.numbers[k as usize].as_ref(), update).await
            }
        }
    }
}

/// Report `update` to the entity in `slot`, if there is one and there is an update.
async fn update_slot<K: LibKind>(
    slot: Option<&EntityHandle<K>>,
    update: Option<K::Update>,
) -> Result<(), Error> {
    match (slot, update) {
        (Some(entity), Some(update)) => entity.update(update).await,
        _ => Ok(()),
    }
}

/// Give the entity in `slot` the attributes in `known`. Without an entity, `known` forgets them.
async fn replay_slot<K, A>(slot: Option<&EntityHandle<K>>, known: &mut A) -> Result<(), Error>
where
    K: LibKind,
    A: Attributes<Update = K::Update>,
{
    match slot {
        None => {
            *known = A::default();
            Ok(())
        }
        Some(entity) if !known.is_empty() => entity.update(known.update()).await,
        Some(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_store::DeviceConfig;
    use crate::driver::entity_set::{self, add_entities};
    use crate::entities::media_player::{PlayerChange, Position};
    use crate::entities::tests::cfg;
    use crate::entities::{EntityKind, SensorKind};
    use crate::panics::{PanicReport, Part};
    use crate::test_support::alloc_count::{Allocs, RUNS, measure};
    use crate::test_support::{TestDriver, WAIT_LIMIT, local, subscribe, until};
    use futures::FutureExt;
    use jiff::Timestamp;
    use serde_json::{Value, json};
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;
    use ucr_integration::entity::{
        MediaPlayer, MediaPlayerState as S, MediaPlayerUpdate, NumberState, RemoteState,
        SensorState, SensorUpdate, SensorValue, SwitchState,
    };
    use ucr_integration_testing::TestRemote;

    /// Time for a message of the link that must not come.
    const QUIET: Duration = Duration::from_millis(300);

    /// The hold outlasts the wait of the first send, so that the Remote never sees the old state
    /// as connected.
    #[test]
    fn the_hold_outlasts_the_first_send_wait() {
        assert!(
            CONNECTED_HOLD > FIRST_EMIT_LIMIT,
            "{CONNECTED_HOLD:?} {FIRST_EMIT_LIMIT:?}"
        );
    }

    /// The media player with the state `state`.
    fn with_state(state: S) -> PlayerAttrs {
        PlayerAttrs {
            state: Some(state),
            ..PlayerAttrs::default()
        }
    }

    /// The media player with the title `title`.
    fn with_title(title: &str) -> PlayerAttrs {
        PlayerAttrs {
            title: Some(title.to_owned()),
            ..PlayerAttrs::default()
        }
    }

    /// A position pair at `seconds`, at the time `at`.
    #[expect(clippy::unnecessary_wraps, reason = "the type of the position field")]
    const fn pair(seconds: u32, at: Option<Timestamp>) -> Option<Position> {
        Some(Position { seconds, at })
    }

    /// A sensor with `state` and the text `value`.
    fn sensor_text(state: Option<SensorState>, value: &str) -> SensorAttrs {
        SensorAttrs {
            state,
            value: Some(value.into()),
            unit: None,
        }
    }

    /// A receiver with telnet.
    fn device() -> DeviceConfig {
        cfg(true, true)
    }

    /// The sensor of `kind`.
    fn sensor_kind(kind: EntityKind) -> SensorKind {
        match kind {
            EntityKind::Sensor(sensor) => sensor,
            other => panic!("not a sensor: {other:?}"),
        }
    }

    /// The first kind of `cfg` that `pick` takes.
    fn first(cfg: &DeviceConfig, pick: impl Fn(EntityKind) -> bool) -> EntityKind {
        EntityKind::all(cfg).find(|&k| pick(k)).expect("a kind")
    }

    /// What `pick` gives for the first kind of `cfg` that it gives a value for.
    fn first_of<T>(cfg: &DeviceConfig, pick: impl FnMut(EntityKind) -> Option<T>) -> T {
        EntityKind::all(cfg).find_map(pick).expect("a kind")
    }

    /// Plays the device actor: reads the messages that the link sends.
    struct FakeActor(mpsc::UnboundedReceiver<DeviceMsg>);

    impl FakeActor {
        /// The name of `msg`.
        const fn name(msg: &DeviceMsg) -> &'static str {
            match msg {
                DeviceMsg::Connect => "Connect",
                DeviceMsg::Disconnect => "Disconnect",
                DeviceMsg::StandbyEnded => "StandbyEnded",
                DeviceMsg::RefreshPosition => "RefreshPosition",
                DeviceMsg::SendAll => "SendAll",
                DeviceMsg::Command(..) => "Command",
                _ => "another message",
            }
        }

        /// The name of the next message.
        async fn next(&mut self) -> &'static str {
            let msg = tokio::time::timeout(WAIT_LIMIT, self.0.recv())
                .await
                .expect("a message for the actor in time")
                .expect("the link keeps the address");
            Self::name(&msg)
        }

        /// The names of the messages that are queued now.
        fn queued(&mut self) -> Vec<&'static str> {
            std::iter::from_fn(|| self.0.try_recv().ok())
                .map(|msg| Self::name(&msg))
                .collect()
        }

        /// No message waits.
        fn idle(&mut self) -> bool {
            self.0.try_recv().is_err()
        }
    }

    /// A device with its entities, before its link starts.
    struct Added {
        device: DeviceHandle,
        wanted: Wanted,
        entities: Entities,
        actor: FakeActor,
        addr: DeviceAddr,
    }

    /// Adds the device of `cfg` with its entities. The wanted value is taken right after the
    /// device was added. The command handlers send to the fake actor.
    async fn add_device(driver: &TestDriver, cfg: &DeviceConfig) -> Added {
        let device = driver
            .handle()
            .add_device(cfg.key())
            .await
            .expect("add the device");
        let wanted = device.wanted();
        let (tx, rx) = mpsc::unbounded_channel();
        let addr = DeviceAddr::new(tx);
        let entities = add_entities(&device, cfg, &addr, false)
            .await
            .expect("add the entities");
        Added {
            device,
            wanted,
            entities,
            actor: FakeActor(rx),
            addr,
        }
    }

    /// A running link.
    struct Link {
        actor: FakeActor,
        device: DeviceHandle,
        addr: DeviceAddr,
        events: mpsc::UnboundedSender<DeviceEvent>,
        entities: watch::Sender<Entities>,
        /// Whether the link is suspended, see [`Self::suspend`].
        paused: watch::Sender<bool>,
        /// Reads whether the device is wanted, without a wait of the link.
        wanted: Wanted,
        run: tokio::task::JoinHandle<()>,
        /// The number of polls of the link.
        polls: Rc<Cell<usize>>,
    }

    impl Link {
        fn start(added: Added) -> Self {
            let Added {
                device,
                wanted,
                entities,
                actor,
                addr,
            } = added;
            let (events, events_rx) = mpsc::unbounded_channel();
            let (entities, entities_rx) = watch::channel(entities);
            let probe = wanted.clone();
            let link =
                DeviceLink::new(device.clone(), wanted, entities_rx, addr.clone(), events_rx);
            let polls = Rc::new(Cell::new(0));
            let counter = Rc::clone(&polls);
            let mut running = Box::pin(link.run());
            let mut polled = std::future::poll_fn(move |cx| {
                counter.set(counter.get() + 1);
                running.as_mut().poll(cx)
            });
            let (paused, mut pause) = watch::channel(false);
            let run = tokio::task::spawn_local(async move {
                loop {
                    tokio::select! {
                        // First, so that the link is not polled after a suspend.
                        biased;
                        changed = pause.changed() => {
                            if changed.is_err() {
                                polled.await;
                                break;
                            }
                        }
                        () = &mut polled, if !*pause.borrow() => break,
                    }
                }
            });
            Self {
                actor,
                device,
                addr,
                events,
                entities,
                paused,
                wanted: probe,
                run,
                polls,
            }
        }

        /// Stops the link until [`Self::resume`], as a driver that is suspended with the
        /// Remote: the link then finds what happened in between at once.
        fn suspend(&self) {
            self.paused.send_replace(true);
        }

        fn resume(&self) {
            self.paused.send_replace(false);
        }

        /// A standby and its end while the link is suspended.
        async fn suspended_standby(&self, remote: &mut TestRemote) {
            self.suspend();
            event(remote, "enter_standby").await;
            until("the device is not wanted", || !self.wanted.get()).await;
            event(remote, "exit_standby").await;
            until("the device is wanted again", || self.wanted.get()).await;
            self.resume();
        }

        fn send(&self, event: DeviceEvent) {
            self.events.send(event).expect("the link runs");
        }

        fn status(&self, status: DeviceStatus, wanted: bool) {
            self.send(DeviceEvent::Status { status, wanted });
        }

        /// The change `change`. With `start_pending`, the start of the connection runs.
        fn changes(&self, change: Change, start_pending: bool) {
            self.send(DeviceEvent::Changes {
                changes: vec![change],
                start_pending,
                keep_late: false,
            });
        }

        /// Attributes of the media player.
        fn player(&self, attrs: PlayerAttrs) {
            self.changes(Change::MediaPlayer(Box::new(attrs)), false);
        }

        /// Waits until the link has ended.
        async fn ended(self) {
            tokio::time::timeout(WAIT_LIMIT, self.run)
                .await
                .expect("the link ends in time")
                .expect("the link does not panic");
        }
    }

    /// A driver with the device of `cfg` and its running link.
    async fn linked(cfg: &DeviceConfig) -> (TestDriver, Link) {
        let driver = TestDriver::start().await;
        let link = Link::start(add_device(&driver, cfg).await);
        (driver, link)
    }

    async fn event(remote: &mut TestRemote, msg: &str) {
        remote.send_event(msg, None).await.expect("send the event");
    }

    /// Sends `on` for the media player of `cfg` and waits for the answer OK: its command
    /// handler has run.
    async fn command(remote: &mut TestRemote, cfg: &DeviceConfig) {
        command_of(remote, cfg, EntityKind::MediaPlayer, "on").await;
    }

    /// Sends the command `cmd_id` for the entity `kind` of `cfg` and waits for the answer OK: its
    /// command handler has run.
    async fn command_of(
        remote: &mut TestRemote,
        cfg: &DeviceConfig,
        kind: EntityKind,
        cmd_id: &str,
    ) {
        let id = kind.entity_id(cfg.key());
        let data = json!({ "entity_id": id, "cmd_id": cmd_id });
        let answer = remote
            .request("entity_command", Some(data))
            .await
            .expect("an answer");
        assert_eq!(200, answer["code"], "{answer}");
    }

    /// The attributes of the next `entity_change` of entity `id`.
    async fn change(remote: &mut TestRemote, id: &str) -> Value {
        loop {
            let event = remote
                .expect_event("entity_change")
                .await
                .expect("an event");
            if event["msg_data"]["entity_id"] == id {
                return event["msg_data"]["attributes"].clone();
            }
        }
    }

    /// The state of the next `entity_change` of entity `id` that has a state.
    async fn state(remote: &mut TestRemote, id: &str) -> Value {
        loop {
            let attributes = change(remote, id).await;
            if let Some(state) = attributes.get("state") {
                return state.clone();
            }
        }
    }

    async fn stop(driver: TestDriver, remotes: impl IntoIterator<Item = TestRemote>) {
        for remote in remotes {
            remote.close().await;
        }
        driver.stop().await.expect("a clean stop");
    }

    /// The time `secs` seconds after `start`.
    fn after(start: Timestamp, secs: i64) -> Timestamp {
        start
            .checked_add(jiff::SignedDuration::from_secs(secs))
            .expect("time")
    }

    #[test]
    fn connection_maps_each_status() {
        use DeviceConnection as C;
        use DeviceStatus as S;
        for wanted in [true, false] {
            assert_eq!(Some(C::Connected), connection(S::Connected, wanted));
            assert_eq!(None, connection(S::Connecting, wanted));
        }
        assert_eq!(Some(C::Unreachable), connection(S::Disconnected, true));
        assert_eq!(Some(C::Disconnected), connection(S::Disconnected, false));
    }

    /// A wake connects, standby disconnects, and the wake after the standby connects again. A
    /// second Remote that starts to use a wanted device connects again. The actor is not
    /// connected, so it gets no `RefreshPosition`.
    #[tokio::test]
    async fn a_wake_connects_and_standby_disconnects() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            event(&mut remote, "enter_standby").await;
            assert_eq!("Disconnect", link.actor.next().await);
            event(&mut remote, "exit_standby").await;
            assert_eq!("Connect", link.actor.next().await);
            let mut second = driver.remote().await;
            subscribe(&mut second, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            // Time for a message that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());
            stop(driver, [remote, second]).await;
        })
        .await;
    }

    /// A wake while the actor is connected also asks for the position of now. After the
    /// connection was lost, a wake only connects.
    #[tokio::test]
    async fn a_wake_refreshes_the_position_when_connected() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            link.status(DeviceStatus::Connected, true);
            let mut second = driver.remote().await;
            subscribe(&mut second, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            assert_eq!("RefreshPosition", link.actor.next().await);

            link.status(DeviceStatus::Disconnected, true);
            event(&mut second, "enter_standby").await;
            event(&mut second, "exit_standby").await;
            assert_eq!("Connect", link.actor.next().await);
            // Time for a message that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());
            stop(driver, [remote, second]).await;
        })
        .await;
    }

    /// `Connecting` and a disconnect that was asked for keep the states. A lost connection makes
    /// the entities unavailable.
    #[tokio::test]
    async fn a_requested_disconnect_keeps_the_states() {
        local(async {
            let cfg = device();
            let (driver, link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            link.status(DeviceStatus::Connected, true);
            link.player(with_state(S::Playing));
            assert_eq!("PLAYING", state(&mut remote, &player).await);
            link.status(DeviceStatus::Connecting, true);
            link.status(DeviceStatus::Disconnected, false);
            // The next change of the player is this title: no state came before it.
            link.player(with_title("Song"));
            assert_eq!(
                json!({ "media_title": "Song" }),
                change(&mut remote, &player).await
            );
            // A connection that is lost while it is wanted.
            link.status(DeviceStatus::Disconnected, true);
            assert_eq!("UNAVAILABLE", state(&mut remote, &player).await);
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A connect that fails while the connection is wanted makes the entities unavailable.
    #[tokio::test]
    async fn a_failed_wanted_connect_makes_the_entities_unavailable() {
        local(async {
            let cfg = device();
            let (driver, link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            link.player(with_state(S::On));
            assert_eq!("ON", state(&mut remote, &player).await);
            link.status(DeviceStatus::Connecting, true);
            link.status(DeviceStatus::Disconnected, true);
            assert_eq!("UNAVAILABLE", state(&mut remote, &player).await);
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A new connection is shown after the next changes of the device, so that the Remote does
    /// not get the state from before the connection first. Without changes, it is shown after
    /// [`CONNECTED_HOLD`].
    #[tokio::test]
    async fn connected_waits_for_the_next_changes() {
        local(async {
            let cfg = device();
            let (driver, link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            link.player(with_state(S::Paused));
            assert_eq!("PAUSED", state(&mut remote, &player).await);
            link.status(DeviceStatus::Disconnected, true);
            assert_eq!("UNAVAILABLE", state(&mut remote, &player).await);

            link.status(DeviceStatus::Connected, true);
            link.player(with_state(S::Playing));
            assert_eq!("PLAYING", state(&mut remote, &player).await);
            // The next change of the player is this title: the state came once.
            link.player(with_title("Song"));
            assert_eq!(
                json!({ "media_title": "Song" }),
                change(&mut remote, &player).await
            );

            // Changes that are queued together are all applied before the connection is shown.
            // The test sends them before the link runs: the link runs on the thread of the test.
            link.player(with_state(S::Paused));
            assert_eq!("PAUSED", state(&mut remote, &player).await);
            link.status(DeviceStatus::Disconnected, true);
            assert_eq!("UNAVAILABLE", state(&mut remote, &player).await);
            link.status(DeviceStatus::Connected, true);
            link.player(PlayerAttrs {
                artist: Some("Band".into()),
                ..PlayerAttrs::default()
            });
            link.player(with_state(S::Playing));
            assert_eq!("PLAYING", state(&mut remote, &player).await);
            // The next change of the player is this title: the state came once.
            link.player(with_title("Other song"));
            assert_eq!(
                json!({ "media_title": "Other song" }),
                change(&mut remote, &player).await
            );

            // A status before the next changes ends the hold.
            link.status(DeviceStatus::Disconnected, true);
            assert_eq!("UNAVAILABLE", state(&mut remote, &player).await);
            link.status(DeviceStatus::Connected, true);
            link.status(DeviceStatus::Disconnected, true);
            // Time for a connected state that must not come after the hold.
            tokio::time::sleep(CONNECTED_HOLD + QUIET).await;
            link.player(with_title("Other"));
            assert_eq!(
                json!({ "media_title": "Other" }),
                change(&mut remote, &player).await
            );

            let start = std::time::Instant::now();
            link.status(DeviceStatus::Connected, true);
            assert_eq!("PLAYING", state(&mut remote, &player).await);
            assert!(start.elapsed() >= CONNECTED_HOLD, "{:?}", start.elapsed());
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A wake and a standby before the link looks: the device is not wanted, so no connect.
    #[tokio::test]
    async fn a_fast_wake_and_standby_does_not_connect() {
        local(async {
            let cfg = device();
            let driver = TestDriver::start().await;
            let added = add_device(&driver, &cfg).await;
            let probe = added.wanted.clone();
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            until("the device is wanted", || probe.get()).await;
            event(&mut remote, "enter_standby").await;
            until("the device is not wanted", || !probe.get()).await;
            let mut link = Link::start(added);
            // Time for a connect or disconnect that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A standby before the start of the link does not disconnect the `Connect` of the next
    /// wake.
    #[tokio::test]
    async fn a_standby_before_the_connect_does_not_disconnect() {
        local(async {
            let cfg = device();
            let driver = TestDriver::start().await;
            let added = add_device(&driver, &cfg).await;
            let probe = added.wanted.clone();
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            until("the device is wanted", || probe.get()).await;
            event(&mut remote, "enter_standby").await;
            until("the device is not wanted", || !probe.get()).await;
            let mut link = Link::start(added);
            event(&mut remote, "exit_standby").await;
            assert_eq!("Connect", link.actor.next().await);
            // Time for a disconnect that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// `enter_standby` and `exit_standby` that the link finds at once, as a driver that was
    /// suspended with the Remote does: the link sends only `StandbyEnded`, and `RefreshPosition`
    /// when the actor is connected. Its `Connect` stays open, so a later standby disconnects.
    #[tokio::test]
    async fn a_quick_standby_sends_standby_ended() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            link.suspended_standby(&mut remote).await;
            assert_eq!("StandbyEnded", link.actor.next().await);
            // Time for a message that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());

            // The link has handled the status when the change after it reaches the Remote.
            link.status(DeviceStatus::Connected, true);
            link.player(with_state(S::Playing));
            assert_eq!(json!("PLAYING"), state(&mut remote, &player).await);
            link.suspended_standby(&mut remote).await;
            assert_eq!("StandbyEnded", link.actor.next().await);
            assert_eq!("RefreshPosition", link.actor.next().await);
            // Time for a message that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());

            event(&mut remote, "enter_standby").await;
            assert_eq!("Disconnect", link.actor.next().await);
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// `enter_standby`, `exit_standby` and a command that the driver finds at once, and the
    /// command handler runs before the link: the handler sends `StandbyEnded` before the command.
    /// The link then sends no second `StandbyEnded`, only `RefreshPosition`, as the actor is
    /// connected. Its `Connect` stays open, so a later standby disconnects.
    #[tokio::test]
    async fn a_command_before_the_link_sends_standby_ended_first() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            // The link has handled the status when the change after it reaches the Remote.
            link.status(DeviceStatus::Connected, true);
            link.player(with_state(S::Playing));
            assert_eq!(json!("PLAYING"), state(&mut remote, &player).await);

            link.suspend();
            event(&mut remote, "enter_standby").await;
            until("the device is not wanted", || !link.wanted.get()).await;
            event(&mut remote, "exit_standby").await;
            until("the device is wanted again", || link.wanted.get()).await;
            command(&mut remote, &cfg).await;
            assert_eq!(vec!["StandbyEnded", "Command"], link.actor.queued());
            link.resume();
            assert_eq!("RefreshPosition", link.actor.next().await);
            // Time for a message that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());

            event(&mut remote, "enter_standby").await;
            assert_eq!("Disconnect", link.actor.next().await);
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// The link finds a standby with its end before the command handler runs: the link sends
    /// `StandbyEnded`, and the handler sends only the command.
    #[tokio::test]
    async fn a_command_after_the_link_sends_no_standby_ended() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            link.suspended_standby(&mut remote).await;
            assert_eq!("StandbyEnded", link.actor.next().await);
            command(&mut remote, &cfg).await;
            assert_eq!("Command", link.actor.next().await);
            // Time for a message that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// After a standby with its end that a command found first, the link still sends the next
    /// position pair, as after each wake.
    #[tokio::test]
    async fn a_wake_that_a_command_found_first_sends_the_next_pair() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            let start: Timestamp = "2026-12-11T10:00:00Z".parse().expect("time");
            // A pair at `seconds` with the start of the first pair.
            let playing = |seconds: u32| PlayerAttrs {
                duration: Some(300),
                position: pair(seconds, Some(after(start, seconds.into()))),
                ..with_state(S::Playing)
            };
            // The actor is connected: the link sends `RefreshPosition` when it finds the standby.
            link.status(DeviceStatus::Connected, true);
            link.player(playing(10));
            assert_eq!(
                json!(10),
                change(&mut remote, &player).await["media_position"]
            );
            // The pair at 11 is filtered: the next change of the player is the title.
            link.player(playing(11));
            link.player(with_title("Song 11"));
            assert_eq!(
                json!({ "media_title": "Song 11" }),
                change(&mut remote, &player).await
            );

            link.suspend();
            event(&mut remote, "enter_standby").await;
            until("the device is not wanted", || !link.wanted.get()).await;
            event(&mut remote, "exit_standby").await;
            until("the device is wanted again", || link.wanted.get()).await;
            command(&mut remote, &cfg).await;
            assert_eq!(vec!["StandbyEnded", "Command"], link.actor.queued());
            link.resume();
            // The link has found the standby when this message comes.
            assert_eq!("RefreshPosition", link.actor.next().await);
            link.player(playing(12));
            assert_eq!(
                json!(12),
                change(&mut remote, &player).await["media_position"]
            );
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A command while the device is not wanted, from a Remote that did not subscribe: the
    /// handler sends only the command, and the link still sends `Disconnect` for the standby.
    #[tokio::test]
    async fn a_command_in_a_standby_leaves_the_disconnect_to_the_link() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            let mut other = driver.remote().await;

            link.suspend();
            event(&mut remote, "enter_standby").await;
            until("the device is not wanted", || !link.wanted.get()).await;
            command(&mut other, &cfg).await;
            assert!(!link.wanted.get(), "the command is no wake");
            assert_eq!(vec!["Command"], link.actor.queued());
            link.resume();
            assert_eq!("Disconnect", link.actor.next().await);
            // Time for a message that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());
            stop(driver, [remote, other]).await;
        })
        .await;
    }

    /// Without a standby, the handler sends only the command.
    #[tokio::test]
    async fn a_command_without_a_release_is_sent_alone() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            command(&mut remote, &cfg).await;
            assert_eq!("Command", link.actor.next().await);
            // Time for a message that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A standby that the link saw, and then a wake with a command whose handler runs before the
    /// link: the `Disconnect` of the link took the release of the gate as seen, so the handler
    /// sends only the command, and the link sends `Connect`.
    #[tokio::test]
    async fn a_command_after_a_standby_that_the_link_saw_sends_no_standby_ended() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            event(&mut remote, "enter_standby").await;
            assert_eq!("Disconnect", link.actor.next().await);

            link.suspend();
            event(&mut remote, "exit_standby").await;
            until("the device is wanted again", || link.wanted.get()).await;
            command(&mut remote, &cfg).await;
            assert_eq!(vec!["Command"], link.actor.queued());
            link.resume();
            assert_eq!("Connect", link.actor.next().await);
            // Time for a message that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A standby and its end before the start of the link, for example of a link that starts
    /// for a new actor: the start takes the release of the gate as seen, so the handler sends
    /// only the command.
    #[tokio::test]
    async fn the_start_of_the_link_takes_the_releases_of_the_gate_as_seen() {
        local(async {
            let cfg = device();
            let driver = TestDriver::start().await;
            let added = add_device(&driver, &cfg).await;
            let probe = added.wanted.clone();
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            until("the device is wanted", || probe.get()).await;
            event(&mut remote, "enter_standby").await;
            until("the device is not wanted", || !probe.get()).await;
            event(&mut remote, "exit_standby").await;
            until("the device is wanted again", || probe.get()).await;
            let mut link = Link::start(added);
            assert_eq!("Connect", link.actor.next().await);
            command(&mut remote, &cfg).await;
            assert_eq!("Command", link.actor.next().await);
            // Time for a message that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// The handlers of all entities of a receiver share one gate, also the handler of an entity
    /// that a sync adds later: after a standby with its end, the first command sends
    /// `StandbyEnded`, and the commands of the other entities send none.
    #[tokio::test]
    async fn the_commands_of_all_entities_send_one_standby_ended() {
        local(async {
            let http = cfg(false, true);
            let telnet = device();
            let select = first(&http, |k| matches!(k, EntityKind::Select(_)));
            // A number that the HTTP configuration does not have: the sync adds it.
            let number = first(&telnet, |k| {
                matches!(k, EntityKind::Number(_)) && !k.has(&http)
            });
            let late = first(&telnet, |k| {
                matches!(k, EntityKind::Switch(_)) && !k.has(&http)
            });
            let driver = TestDriver::start().await;
            let mut link = Link::start(add_device(&driver, &http).await);
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(http.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            let mut entities = link.entities.borrow().clone();
            entity_set::sync(
                &link.device,
                &mut entities,
                &telnet,
                &link.addr,
                false,
                false,
            )
            .await
            .expect("sync to telnet");
            assert!(entities.has(late), "the sync added the switch");
            link.entities.send(entities).expect("the link watches");
            assert_eq!("SendAll", link.actor.next().await);

            link.suspend();
            event(&mut remote, "enter_standby").await;
            until("the device is not wanted", || !link.wanted.get()).await;
            event(&mut remote, "exit_standby").await;
            until("the device is wanted again", || link.wanted.get()).await;
            let commands = [
                (EntityKind::MediaPlayer, "on"),
                (EntityKind::Remote, "on"),
                (select, "select_first"),
                (number, "increment"),
                (late, "on"),
            ];
            for (kind, cmd_id) in commands {
                command_of(&mut remote, &telnet, kind, cmd_id).await;
            }
            assert_eq!(
                vec![
                    "StandbyEnded",
                    "Command",
                    "Command",
                    "Command",
                    "Command",
                    "Command"
                ],
                link.actor.queued()
            );
            link.resume();
            // Time for a message that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A command that is refused before it is sent does not take the release: the link sends
    /// `StandbyEnded`.
    #[tokio::test]
    async fn a_refused_command_leaves_the_release_to_the_link() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);

            link.suspend();
            event(&mut remote, "enter_standby").await;
            until("the device is not wanted", || !link.wanted.get()).await;
            event(&mut remote, "exit_standby").await;
            until("the device is wanted again", || link.wanted.get()).await;
            let data = json!({
                "entity_id": EntityKind::Remote.entity_id(cfg.key()),
                "cmd_id": "send_cmd",
                "params": { "command": "remote.on" }
            });
            let answer = remote
                .request("entity_command", Some(data))
                .await
                .expect("an answer");
            // A name of an entity command of the Remote.
            assert_eq!(400, answer["code"], "{answer}");
            assert!(link.actor.idle(), "nothing sent");
            link.resume();
            assert_eq!("StandbyEnded", link.actor.next().await);
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A link that does not run, for calls of its methods, with the actor that it sends to and
    /// the sender of its entities.
    fn link_for_calls(added: Added) -> (DeviceLink, FakeActor, watch::Sender<Entities>) {
        let Added {
            device,
            wanted,
            entities,
            actor,
            addr,
        } = added;
        let (_events, events_rx) = mpsc::unbounded_channel();
        let (entities, entities_rx) = watch::channel(entities);
        let link = DeviceLink::new(device, wanted, entities_rx, addr, events_rx);
        (link, actor, entities)
    }

    /// A wake of a link that has no open `Connect` takes the releases so far as seen, also after
    /// the start of the link, and so does its gate. A wake with an open `Connect` keeps them.
    #[tokio::test]
    async fn a_wake_without_a_connect_takes_the_releases_as_seen() {
        local(async {
            let cfg = device();
            let driver = TestDriver::start().await;
            let added = add_device(&driver, &cfg).await;
            let (woken, mut unwanted) = (added.wanted.clone(), added.wanted.clone());
            let (link, mut actor, _entities) = link_for_calls(added);
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            // A release, and the device is wanted again.
            let quick_standby = async |remote: &mut TestRemote| {
                until("the device is wanted", || woken.get()).await;
                event(remote, "enter_standby").await;
                until("the device is not wanted", || !woken.get()).await;
                event(remote, "exit_standby").await;
                until("the device is wanted again", || woken.get()).await;
            };
            quick_standby(&mut remote).await;
            assert!(link.wake(&woken, &mut unwanted, false), "Connect sent");
            assert_eq!(vec!["Connect"], actor.queued());
            assert!(
                unwanted.released().now_or_never().is_none(),
                "taken as seen"
            );
            let gate = link.current.gate.clone();
            assert!(!gate.hold().take_standby_end(), "taken as seen");
            quick_standby(&mut remote).await;
            assert!(link.wake(&woken, &mut unwanted, true));
            assert_eq!(vec!["Connect"], actor.queued());
            let kept = unwanted.released().now_or_never();
            assert!(matches!(kept, Some(Ok(()))), "the release is kept");
            assert!(gate.hold().take_standby_end(), "the release is kept");
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A release with its wake, after which the device is wanted, sends only `StandbyEnded`, and
    /// the `Connect` of the link stays open. A release without a wake sends `Disconnect` only.
    #[tokio::test]
    async fn a_release_with_its_wake_sends_one_message() {
        local(async {
            let cfg = device();
            let driver = TestDriver::start().await;
            let added = add_device(&driver, &cfg).await;
            let probe = added.wanted.clone();
            let (mut woken, mut unwanted) = (probe.clone(), probe.clone());
            let (mut link, mut actor, _entities) = link_for_calls(added);
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            until("the device is wanted", || probe.get()).await;
            // The wake of the subscription.
            assert!(matches!(woken.woken().now_or_never(), Some(Ok(()))));
            event(&mut remote, "enter_standby").await;
            until("the device is not wanted", || !probe.get()).await;
            event(&mut remote, "exit_standby").await;
            until("the device is wanted again", || probe.get()).await;
            assert!(matches!(unwanted.released().now_or_never(), Some(Ok(()))));
            assert!(
                link.release(&mut woken, &mut unwanted),
                "the Connect stays open"
            );
            assert_eq!(vec!["StandbyEnded"], actor.queued());
            event(&mut remote, "enter_standby").await;
            until("the device is not wanted", || !probe.get()).await;
            assert!(matches!(unwanted.released().now_or_never(), Some(Ok(()))));
            assert!(!link.release(&mut woken, &mut unwanted), "no Connect");
            assert_eq!(vec!["Disconnect"], actor.queued());
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A release with its wake takes the releases up to the wake as seen: a second standby and
    /// wake before the call count with the first, so the link does not find them again.
    #[tokio::test]
    async fn a_release_with_its_wake_takes_the_releases_as_seen() {
        local(async {
            let cfg = device();
            let driver = TestDriver::start().await;
            let added = add_device(&driver, &cfg).await;
            let probe = added.wanted.clone();
            let (mut woken, mut unwanted) = (probe.clone(), probe.clone());
            let (mut link, mut actor, _entities) = link_for_calls(added);
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            until("the device is wanted", || probe.get()).await;
            // The wake of the subscription.
            assert!(matches!(woken.woken().now_or_never(), Some(Ok(()))));
            for second in [false, true] {
                event(&mut remote, "enter_standby").await;
                until("the device is not wanted", || !probe.get()).await;
                event(&mut remote, "exit_standby").await;
                until("the device is wanted again", || probe.get()).await;
                if !second {
                    // As the loop of the link takes the release that it hands to `release`.
                    assert!(matches!(unwanted.released().now_or_never(), Some(Ok(()))));
                }
            }
            assert!(
                link.release(&mut woken, &mut unwanted),
                "the Connect stays open"
            );
            assert_eq!(vec!["StandbyEnded"], actor.queued());
            assert!(
                unwanted.released().now_or_never().is_none(),
                "no release waits"
            );
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A release with a wake and a second release before the link looks: the device is not
    /// wanted, so the link sends `Disconnect`, and its `Connect` is not open anymore.
    #[tokio::test]
    async fn a_wake_that_is_not_wanted_anymore_disconnects() {
        local(async {
            let cfg = device();
            let driver = TestDriver::start().await;
            let added = add_device(&driver, &cfg).await;
            let probe = added.wanted.clone();
            let (mut woken, mut unwanted) = (probe.clone(), probe.clone());
            let (mut link, mut actor, _entities) = link_for_calls(added);
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            until("the device is wanted", || probe.get()).await;
            // The wake of the subscription.
            assert!(matches!(woken.woken().now_or_never(), Some(Ok(()))));
            event(&mut remote, "enter_standby").await;
            until("the device is not wanted", || !probe.get()).await;
            event(&mut remote, "exit_standby").await;
            until("the device is wanted again", || probe.get()).await;
            event(&mut remote, "enter_standby").await;
            until("the device is not wanted again", || !probe.get()).await;
            assert!(matches!(unwanted.released().now_or_never(), Some(Ok(()))));
            assert!(!link.release(&mut woken, &mut unwanted), "no Connect");
            assert_eq!(vec!["Disconnect"], actor.queued());
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A device that is added while a Remote uses it, for example by the setup, gets connected
    /// at the start of its link. A standby after the start disconnects it.
    #[tokio::test]
    async fn a_device_added_while_a_remote_is_connected_gets_connected() {
        local(async {
            let cfg = device();
            let driver = TestDriver::start().await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            let added = add_device(&driver, &cfg).await;
            let probe = added.wanted.clone();
            until("the device is wanted", || probe.get()).await;
            let mut link = Link::start(added);
            assert_eq!("Connect", link.actor.next().await);
            // Time for a second connect that must not come.
            tokio::time::sleep(QUIET).await;
            assert!(link.actor.idle());
            event(&mut remote, "enter_standby").await;
            assert_eq!("Disconnect", link.actor.next().await);
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// The position of the media player goes through the pre-filter: a pair without a time gets
    /// the time of now, and a pair with the same start is not reported.
    #[tokio::test]
    async fn the_link_filters_the_position() {
        local(async {
            let cfg = device();
            let (driver, link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            link.player(PlayerAttrs {
                duration: Some(300),
                position: pair(10, None),
                ..with_state(S::Playing)
            });
            let first = change(&mut remote, &player).await;
            assert_eq!(json!(10), first["media_position"], "{first}");
            let time: Timestamp = first["media_position_updated_at"]
                .as_str()
                .expect("a time")
                .parse()
                .expect("a valid time");
            let age = Timestamp::now().duration_since(time);
            assert!(age.as_secs_f64().abs() < 5.0, "{age:?}");
            // The Remote gets the time in milliseconds: the test sends its own start.
            let start: Timestamp = "2026-12-11T10:00:00Z".parse().expect("time");
            let moved = |seconds: u32| PlayerAttrs {
                position: pair(seconds, Some(after(start, seconds.into()))),
                ..PlayerAttrs::default()
            };
            link.player(moved(20));
            assert_eq!(
                json!(20),
                change(&mut remote, &player).await["media_position"]
            );
            link.player(moved(21));
            // The next change of the player is this title: the pair with the same start was
            // taken out.
            link.player(with_title("Song"));
            assert_eq!(
                json!({ "media_title": "Song" }),
                change(&mut remote, &player).await
            );
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A wake, a standby that the link finds with its end, and a new connection make the link
    /// send the next pair, also when it is the last pair that the actor sent.
    #[tokio::test]
    async fn a_wake_and_a_connection_send_the_next_pair() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            let start: Timestamp = "2026-12-11T10:00:00Z".parse().expect("time");
            // A pair at `seconds` with the start of the first pair.
            let playing = |seconds: u32| PlayerAttrs {
                duration: Some(300),
                position: pair(seconds, Some(after(start, seconds.into()))),
                ..with_state(S::Playing)
            };
            // The pair at `seconds` is filtered: the next change of the player is the title.
            let filtered = async |link: &Link, remote: &mut TestRemote, seconds| {
                link.player(playing(seconds));
                link.player(with_title(&format!("Song {seconds}")));
                let left = change(remote, &player).await;
                assert_eq!(json!({ "media_title": format!("Song {seconds}") }), left);
            };
            link.player(playing(10));
            assert_eq!(
                json!(10),
                change(&mut remote, &player).await["media_position"]
            );
            filtered(&link, &mut remote, 11).await;

            // A standby that the link finds with its end.
            link.suspended_standby(&mut remote).await;
            assert_eq!("StandbyEnded", link.actor.next().await);
            // The same pair as the last send of the actor.
            link.player(playing(11));
            assert_eq!(
                json!(11),
                change(&mut remote, &player).await["media_position"]
            );
            filtered(&link, &mut remote, 12).await;

            event(&mut remote, "enter_standby").await;
            assert_eq!("Disconnect", link.actor.next().await);
            event(&mut remote, "exit_standby").await;
            assert_eq!("Connect", link.actor.next().await);
            // The same pair as the last send of the actor.
            link.player(playing(12));
            assert_eq!(
                json!(12),
                change(&mut remote, &player).await["media_position"]
            );
            filtered(&link, &mut remote, 21).await;

            link.status(DeviceStatus::Connected, true);
            link.player(playing(30));
            assert_eq!(
                json!(30),
                change(&mut remote, &player).await["media_position"]
            );
            filtered(&link, &mut remote, 31).await;

            // The same pair as the last send of the actor.
            link.status(DeviceStatus::Connected, true);
            link.player(playing(31));
            assert_eq!(
                json!(31),
                change(&mut remote, &player).await["media_position"]
            );
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// Changes of each entity kind reach that entity.
    #[tokio::test]
    async fn changes_reach_their_entity() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let sensor = first_of(&cfg, |k| match k {
                EntityKind::Sensor(sensor) => Some(sensor),
                _ => None,
            });
            let select = first_of(&cfg, |k| match k {
                EntityKind::Select(select) => Some(select),
                _ => None,
            });
            let switch = first_of(&cfg, |k| match k {
                EntityKind::Switch(switch) => Some(switch),
                _ => None,
            });
            let number = first_of(&cfg, |k| match k {
                EntityKind::Number(number) => Some(number),
                _ => None,
            });
            let ids = [
                EntityKind::Sensor(sensor),
                EntityKind::Select(select),
                EntityKind::Switch(switch),
                EntityKind::Number(number),
                EntityKind::Remote,
            ]
            .map(|kind| kind.entity_id(cfg.key()));
            let [sensor_id, select_id, switch_id, number_id, remote_id] = &ids;
            subscribe(&mut remote, &ids.each_ref().map(String::as_str)).await;
            assert_eq!("Connect", link.actor.next().await);
            link.changes(Change::Sensor(sensor, sensor_text(None, "Jazz")), false);
            assert_eq!("Jazz", change(&mut remote, sensor_id).await["value"]);
            let options = SelectAttrs {
                state: None,
                current_option: Some("B".into()),
                options: Some(vec!["A".into(), "B".into()]),
            };
            link.changes(Change::Select(select, options), false);
            assert_eq!("B", change(&mut remote, select_id).await["current_option"]);
            let on = SwitchAttrs {
                state: Some(SwitchState::On),
            };
            link.changes(Change::Switch(switch, on), false);
            assert_eq!("ON", state(&mut remote, switch_id).await);
            let one = NumberAttrs {
                state: Some(NumberState::On),
                value: Some(Some(1.0)),
            };
            link.changes(Change::Number(number, one), false);
            let value = change(&mut remote, number_id).await["value"].as_f64();
            assert_eq!(Some(1.0), value);
            let on = RemoteAttrs {
                state: Some(RemoteState::On),
            };
            link.changes(Change::Remote(on), false);
            assert_eq!("ON", state(&mut remote, remote_id).await);
            assert!(link.actor.idle());
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// An entity that the device manager adds later gets the attributes that the actor sent
    /// before it existed.
    #[tokio::test]
    async fn an_entity_added_later_gets_the_known_attributes() {
        local(async {
            let http = cfg(false, true);
            let telnet = device();
            let kind = first(&telnet, |k| {
                matches!(k, EntityKind::Sensor(_)) && !EntityKind::all(&http).any(|h| h == k)
            });
            let sensor = sensor_kind(kind);
            let driver = TestDriver::start().await;
            let mut link = Link::start(add_device(&driver, &http).await);
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(http.key());
            let id = kind.entity_id(telnet.key());
            // The library keeps the subscription of an entity that it does not have yet.
            subscribe(&mut remote, &[&player, &id]).await;
            assert_eq!("Connect", link.actor.next().await);
            let cached = sensor_text(Some(SensorState::On), "Cached");
            link.changes(Change::Sensor(sensor, cached), false);
            // The title comes after the value: the link has handled the value.
            link.player(with_title("Song"));
            assert_eq!(
                json!({ "media_title": "Song" }),
                change(&mut remote, &player).await
            );

            let mut entities = link.entities.borrow().clone();
            entity_set::sync(
                &link.device,
                &mut entities,
                &telnet,
                &link.addr,
                false,
                false,
            )
            .await
            .expect("sync to telnet");
            link.entities.send(entities).expect("the link watches");
            assert_eq!("Cached", change(&mut remote, &id).await["value"]);
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// An entity that the device manager removes and adds back gets no value that the actor sent
    /// before the removal.
    #[tokio::test]
    async fn an_entity_added_back_gets_no_old_value() {
        local(async {
            let http = cfg(false, true);
            let telnet = device();
            let kind = first(&telnet, |k| {
                matches!(k, EntityKind::Sensor(_)) && !EntityKind::all(&http).any(|h| h == k)
            });
            let sensor = sensor_kind(kind);
            let (driver, mut link) = linked(&telnet).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(telnet.key());
            let id = kind.entity_id(telnet.key());
            subscribe(&mut remote, &[&player, &id]).await;
            assert_eq!("Connect", link.actor.next().await);
            let old = sensor_text(Some(SensorState::On), "Old");
            link.changes(Change::Sensor(sensor, old), false);
            assert_eq!("Old", change(&mut remote, &id).await["value"]);

            // Each sync is handled before the title of the player that follows it.
            let mut synced = async |to: &DeviceConfig, title: &str| {
                let mut entities = link.entities.borrow().clone();
                entity_set::sync(&link.device, &mut entities, to, &link.addr, false, false)
                    .await
                    .expect("sync");
                link.entities.send(entities).expect("the link watches");
                link.player(with_title(title));
                assert_eq!(
                    json!({ "media_title": title }),
                    change(&mut remote, &player).await
                );
            };
            synced(&http, "Removed").await;
            synced(&telnet, "Added").await;
            // The link asked the actor for all entities after each sync.
            assert_eq!("SendAll", link.actor.next().await);
            assert_eq!("SendAll", link.actor.next().await);
            assert!(link.actor.idle());
            let new = sensor_text(Some(SensorState::On), "New");
            link.changes(Change::Sensor(sensor, new), false);
            // The first value of the entity after the sync is the new one.
            let value = loop {
                if let Some(value) = change(&mut remote, &id).await.get("value") {
                    break value.clone();
                }
            };
            assert_eq!("New", value);
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// While the start of a connection runs, a value that is not known does not replace a known
    /// one, also when it comes twice: the link keeps the known value.
    #[tokio::test]
    async fn a_marked_change_keeps_the_known_values() {
        local(async {
            let cfg = device();
            let (driver, link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let kind = first(&cfg, |k| matches!(k, EntityKind::Sensor(_)));
            let sensor = sensor_kind(kind);
            let id = kind.entity_id(cfg.key());
            subscribe(&mut remote, &[&id]).await;
            let on = Some(SensorState::On);
            link.changes(Change::Sensor(sensor, sensor_text(on, "55")), false);
            assert_eq!("55", change(&mut remote, &id).await["value"]);
            let unknown = || Change::Sensor(sensor, sensor_text(on, "--"));
            link.changes(unknown(), true);
            link.changes(unknown(), true);
            // The next change of the sensor is this value: the unknown ones were taken out.
            link.changes(Change::Sensor(sensor, sensor_text(None, "60")), false);
            assert_eq!(json!({ "value": "60" }), change(&mut remote, &id).await);
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A send with `keep_late` and without the mark of the start: a number of a late value without
    /// a value keeps its known value, and a new value goes out. Without a known value, for
    /// another number, and in a send without `keep_late`, the empty value goes out.
    #[tokio::test]
    async fn a_late_number_without_a_value_keeps_the_known_value() {
        local(async {
            use crate::entities::NumberKind;
            let cfg = crate::entities::tests::all_answered(device());
            let (driver, link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let [lfe, bass_sync, bass] =
                [NumberKind::LfeLevel, NumberKind::BassSync, NumberKind::Bass];
            let ids = [lfe, bass_sync, bass].map(|k| EntityKind::Number(k).entity_id(cfg.key()));
            let [lfe_id, bass_sync_id, bass_id] = &ids;
            subscribe(&mut remote, &ids.each_ref().map(String::as_str)).await;
            let number = |value| NumberAttrs {
                state: Some(NumberState::On),
                value: Some(value),
            };
            let late = |kind, value| {
                link.send(DeviceEvent::Changes {
                    changes: vec![Change::Number(kind, number(value))],
                    start_pending: false,
                    keep_late: true,
                });
            };
            late(lfe, Some(-5.0));
            assert_eq!(json!(-5.0), change(&mut remote, lfe_id).await["value"]);
            late(bass, Some(2.0));
            assert_eq!(json!(2.0), change(&mut remote, bass_id).await["value"]);
            // The start of a new connection has ended: no value yet.
            late(lfe, None);
            late(bass_sync, None);
            late(bass, None);
            // The next change of any entity is the one of the bass sync: the LFE level sent none.
            let next = remote
                .expect_event("entity_change")
                .await
                .expect("an event");
            let data = &next["msg_data"];
            assert_eq!(*bass_sync_id, data["entity_id"], "{next}");
            assert_eq!(Some(&Value::Null), data["attributes"].get("value"));
            assert_eq!(json!({ "value": null }), change(&mut remote, bass_id).await);
            late(lfe, Some(-3.0));
            assert_eq!(json!({ "value": -3.0 }), change(&mut remote, lfe_id).await);
            // Without the mark, the known value of the LFE level is replaced.
            link.changes(Change::Number(lfe, number(None)), false);
            assert_eq!(json!({ "value": null }), change(&mut remote, lfe_id).await);
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A wake from standby: the Remote has the position 2 from 21 s ago while playing. The first
    /// send of the new connection comes before HEOS is ready, with an empty title and the
    /// position 0 without a time: the Remote gets nothing of it.
    #[tokio::test]
    async fn the_first_send_after_a_wake_sends_no_position_and_no_time() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            link.player(PlayerAttrs {
                source: Some("Online Music".into()),
                title: Some("Song".into()),
                duration: Some(300),
                position: pair(2, Some(after(Timestamp::now(), -21))),
                ..with_state(S::Playing)
            });
            assert_eq!(
                json!(2),
                change(&mut remote, &player).await["media_position"]
            );
            event(&mut remote, "enter_standby").await;
            assert_eq!("Disconnect", link.actor.next().await);
            event(&mut remote, "exit_standby").await;
            assert_eq!("Connect", link.actor.next().await);
            let first_send = PlayerAttrs {
                source: Some("Online Music".into()),
                title: Some(String::new()),
                duration: Some(0),
                position: pair(0, None),
                ..PlayerAttrs::default()
            };
            link.changes(Change::MediaPlayer(Box::new(first_send)), true);
            // The next change of the player is this title: the first send gave nothing.
            link.player(with_title("Other"));
            assert_eq!(
                json!({ "media_title": "Other" }),
                change(&mut remote, &player).await
            );
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// The link goes on when the device manager drops the sender of the entities: a change still
    /// reaches the Remote, and the link does not poll in a loop.
    #[tokio::test]
    async fn the_link_goes_on_without_the_sender_of_the_entities() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            let (other, _) = watch::channel(link.entities.borrow().clone());
            drop(std::mem::replace(&mut link.entities, other));
            link.player(with_state(S::On));
            assert_eq!("ON", state(&mut remote, &player).await);
            // Time for polls that must not come: a link that spins polls again and again.
            let before = link.polls.get();
            tokio::time::sleep(QUIET).await;
            let polls = link.polls.get() - before;
            assert!(polls < 10, "{polls}");
            assert!(!link.run.is_finished());
            link.player(with_title("Song"));
            assert_eq!(
                json!({ "media_title": "Song" }),
                change(&mut remote, &player).await
            );
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// The link ends when the actor drops its sender of the events, when the device is removed,
    /// or when the driver stops.
    #[tokio::test]
    async fn the_link_ends_with_the_actor_or_the_driver() {
        local(async {
            let cfg = device();
            let (driver, link) = linked(&cfg).await;
            let Link { events, run, .. } = link;
            drop(events);
            tokio::time::timeout(WAIT_LIMIT, run)
                .await
                .expect("the link ends in time")
                .expect("the link does not panic");
            driver.stop().await.expect("a clean stop");

            let driver = TestDriver::start().await;
            let link = Link::start(add_device(&driver, &cfg).await);
            link.device.remove().await.expect("remove the device");
            link.ended().await;
            driver.stop().await.expect("a clean stop");

            let (driver, link) = linked(&cfg).await;
            driver.stop().await.expect("a clean stop");
            link.ended().await;
        })
        .await;
    }

    /// A panic of the link ends its task and is reported with the key of the device.
    #[tokio::test]
    async fn a_panic_of_the_link_is_reported() {
        local(async {
            let cfg = device();
            let driver = TestDriver::start().await;
            let Added {
                device,
                wanted,
                entities,
                addr,
                ..
            } = add_device(&driver, &cfg).await;
            let (events, events_rx) = mpsc::unbounded_channel();
            let (_entities, entities_rx) = watch::channel(entities);
            let link = DeviceLink::new(device, wanted, entities_rx, addr, events_rx);
            let key: Arc<str> = cfg.key().into();
            let (tx, mut panics) = mpsc::unbounded_channel();
            PanicReport::new(key.clone(), tx).spawn_local(Part::Link, link.run());
            events.send(DeviceEvent::Panic).expect("the link runs");
            let panicked = tokio::time::timeout(WAIT_LIMIT, panics.recv())
                .await
                .expect("a report in time")
                .expect("a report");
            assert!(Arc::ptr_eq(&key, &panicked.key));
            assert_eq!(Part::Link, panicked.part);
            driver.stop().await.expect("a clean stop");
        })
        .await;
    }

    /// The sensor attributes with the known value "55".
    fn known_value() -> SensorAttrs {
        SensorAttrs {
            state: Some(SensorState::On),
            value: Some("55".into()),
            unit: Some("%"),
        }
    }

    /// A sensor that is on and has no value yet.
    fn unknown_value() -> SensorAttrs {
        sensor_text(Some(SensorState::On), "--")
    }

    #[test]
    fn a_marked_change_without_a_value_keeps_the_known_value() {
        let mut known = SensorAttrs::default();
        apply(&mut known, known_value(), false);
        // Only the state is left, and it is the known one.
        assert_eq!(None, apply(&mut known, unknown_value(), true));
        assert_eq!(known_value(), known);
        // The same change without the mark replaces the value.
        let update = apply(&mut known, unknown_value(), false);
        assert_eq!(Some(SensorUpdate::new().value("--")), update);
        let expected = SensorAttrs {
            value: Some("--".into()),
            ..known_value()
        };
        assert_eq!(expected, known);
    }

    #[test]
    fn a_marked_change_of_an_entity_without_known_values_is_stored_as_it_is() {
        let mut known = SensorAttrs::default();
        let update = apply(&mut known, unknown_value(), true);
        let expected = SensorUpdate::new().state(SensorState::On).value("--");
        assert_eq!(Some(expected), update);
        assert_eq!(unknown_value(), known);
    }

    #[test]
    fn a_marked_change_to_unavailable_replaces_the_value() {
        let mut known = SensorAttrs::default();
        apply(&mut known, known_value(), false);
        let unavailable = sensor_text(Some(SensorState::Unavailable), "--");
        let update = apply(&mut known, unavailable, true);
        let expected = SensorUpdate::new()
            .state(SensorState::Unavailable)
            .value("--");
        assert_eq!(Some(expected), update);
        let stored = SensorAttrs {
            state: Some(SensorState::Unavailable),
            value: Some("--".into()),
            unit: Some("%"),
        };
        assert_eq!(stored, known);
    }

    #[test]
    fn a_marked_change_to_available_changes_the_state_and_keeps_the_value() {
        let mut known = SensorAttrs::default();
        let lost = SensorAttrs {
            state: Some(SensorState::Unavailable),
            ..known_value()
        };
        apply(&mut known, lost, false);
        let update = apply(&mut known, unknown_value(), true);
        assert_eq!(Some(SensorState::On.into()), update);
        assert_eq!(known_value(), known);
    }

    #[test]
    fn a_marked_change_keeps_a_media_text_until_a_change_without_the_mark() {
        let player = |title: &str| PlayerAttrs {
            state: Some(S::On),
            source: Some("Tuner".into()),
            ..with_title(title)
        };
        let mut known = PlayerAttrs::default();
        apply(&mut known, player("Song"), false);
        // The title is kept, and the rest is the known values.
        assert_eq!(None, apply(&mut known, player(""), true));
        assert_eq!(player("Song"), known);
        // The name of the source is no media title: the title is kept.
        assert_eq!(None, apply(&mut known, player("Tuner"), true));
        assert_eq!(player("Song"), known);

        let update = apply(&mut known, player(""), false);
        let expected = PlayerChange {
            update: Some(MediaPlayerUpdate::new().title("")),
            ..PlayerChange::default()
        };
        assert_eq!(Some(expected), update);
        assert_eq!(player(""), known);
    }

    #[test]
    fn a_value_equal_to_the_known_one_is_left_out() {
        let mut known = SensorAttrs::default();
        let update = apply(&mut known, known_value(), false);
        let expected = SensorUpdate::new()
            .state(SensorState::On)
            .value("55")
            .unit("%");
        assert_eq!(Some(expected), update);
        assert_eq!(None, apply(&mut known, known_value(), false));
        let changed = SensorAttrs {
            value: Some(SensorValue::Number(60.0)),
            ..known_value()
        };
        let update = apply(&mut known, changed.clone(), false);
        assert_eq!(Some(SensorUpdate::new().value(60.0)), update);
        assert_eq!(changed, known);
        // A value without a unit leaves the known unit as it is: the library cannot send a unit of
        // null.
        let no_unit = SensorAttrs {
            unit: None,
            ..known_value()
        };
        let update = apply(&mut known, no_unit, false);
        assert_eq!(Some(SensorUpdate::new().value("55")), update);
        assert_eq!(known_value(), known);
    }

    /// A send without volume and mute keeps the known ones.
    #[test]
    fn attributes_without_volume_keep_the_known_volume() {
        let mut known = PlayerAttrs::default();
        let levels = PlayerAttrs {
            volume: Some(40),
            muted: Some(true),
            ..PlayerAttrs::default()
        };
        apply(&mut known, levels.clone(), false);
        assert_eq!(None, apply(&mut known, PlayerAttrs::default(), false));
        assert_eq!(levels, known);
    }

    /// Each position pair goes to the position pre-filter, also one equal to the last one, and
    /// is not stored.
    #[test]
    fn a_position_pair_always_goes_out_and_is_not_stored() {
        let start: Timestamp = "2026-12-10T13:46:50.25Z".parse().expect("time");
        let playing = |position: u32, at: Option<Timestamp>| PlayerAttrs {
            position: pair(position, at),
            ..with_state(S::Playing)
        };
        let mut known = PlayerAttrs::default();
        for (position, at) in [(10, Some(start)), (10, Some(start)), (11, None), (11, None)] {
            let left = apply(&mut known, playing(position, at), false);
            assert_eq!(
                pair(position, at),
                left.and_then(|change| change.position),
                "{position} {at:?}"
            );
        }
        assert_eq!(with_state(S::Playing), known);
        // A title that is not known takes its position out.
        let mut known = PlayerAttrs::default();
        let song = PlayerAttrs {
            source: Some("Online Music".into()),
            ..with_title("Song")
        };
        apply(&mut known, song, false);
        let first_send = PlayerAttrs {
            source: Some("Online Music".into()),
            position: pair(0, None),
            ..with_title("")
        };
        assert_eq!(None, apply(&mut known, first_send, true));
    }

    /// A pause sends 75 with a time, a send while paused with a new time is filtered, and a wake
    /// forgets the pair. Then the change to `PLAYING` with 75 and the time of the pause gets the
    /// time of now: the Remote did not count on while paused.
    #[test]
    fn a_change_to_playing_with_the_sent_position_gets_a_new_time() {
        let start: Timestamp = "2026-12-10T13:46:50.25Z".parse().expect("time");
        let later = start + jiff::SignedDuration::from_secs(5);
        let send = |state: S, time: Timestamp| PlayerAttrs {
            duration: Some(300),
            position: pair(75, Some(time)),
            ..with_state(state)
        };
        let mut known = PlayerAttrs::default();
        let mut filter = PositionFilter::default();
        let mut change = |attrs| apply(&mut known, attrs, false).expect("a change");
        filter.apply(change(send(S::Paused, start)));
        let paused = filter.apply(change(send(S::Paused, later)));
        assert_eq!(None, paused);
        filter.forget_pair();
        let playing = change(send(S::Playing, later));
        assert_eq!(
            (pair(75, Some(later)), None),
            (playing.position, playing.duration)
        );
        let left = filter
            .apply(playing)
            .map_or_default(MediaPlayer::attributes);
        assert_eq!(json!(75), left["media_position"]);
        let restamped: Timestamp = left["media_position_updated_at"]
            .as_str()
            .and_then(|time| time.parse().ok())
            .expect("a time");
        assert!(restamped > later, "{restamped}");
    }

    /// After all attributes of the media player, attributes with only a new position, or with
    /// the same values and a new position, allocate nothing. Each second of play sends them.
    #[test]
    fn alloc_apply_of_a_position_change() {
        let start: Timestamp = "2026-12-10T13:46:50.25Z".parse().expect("time");
        let next = start + jiff::SignedDuration::from_secs(1);
        let full = PlayerAttrs {
            volume: Some(45),
            muted: Some(false),
            source: Some("Online Music".into()),
            source_list: Some(vec!["Online Music".into(), "CD".into()]),
            title: Some("Song".into()),
            artist: Some("Band".into()),
            duration: Some(300),
            position: pair(10, Some(start)),
            ..with_state(S::Playing)
        };
        let moved = PlayerAttrs {
            position: pair(11, Some(next)),
            ..full.clone()
        };
        let position_only = PlayerAttrs {
            position: pair(11, Some(next)),
            ..PlayerAttrs::default()
        };
        for second in [moved, position_only] {
            let mut known = PlayerAttrs::default();
            apply(&mut known, full.clone(), false);
            // The attributes are made before the count: only `apply` counts. One more for the
            // warm-up.
            let mut sends: Vec<_> = (0..=RUNS).map(|_| second.clone()).collect();
            let (left, allocs) = measure(|| apply(&mut known, sends.pop().expect("a send"), false));
            let left = left.expect("a change");
            assert_eq!(pair(11, Some(next)), left.position, "{second:?}");
            assert_eq!(None, left.update, "{second:?}");
            assert_eq!(0, allocs.blocks, "{second:?}");
        }
    }

    /// The apply of one volume step: the volume and mute of the media player and the two volume
    /// sensors, after all attributes of the media player. Each volume step sends them.
    #[test]
    fn alloc_apply_of_a_volume_step() {
        let full = PlayerAttrs {
            volume: Some(45),
            muted: Some(false),
            source: Some("Online Music".into()),
            source_list: Some(vec!["Online Music".into(), "CD".into()]),
            title: Some("Song".into()),
            ..with_state(S::Playing)
        };
        let sensor = |value: f64, unit| SensorAttrs {
            state: Some(SensorState::On),
            value: Some(SensorValue::Number(value)),
            unit,
        };
        // Steps between 45 and 46, so that each one changes the values.
        let step = |run: u64| {
            let volume = if run.is_multiple_of(2) { 46 } else { 45 };
            let player = PlayerAttrs {
                volume: Some(volume),
                muted: Some(false),
                ..PlayerAttrs::default()
            };
            let absolute = f64::from(volume);
            (
                player,
                sensor(absolute - 80.0, Some("dB")),
                sensor(absolute, None),
            )
        };
        let mut player = PlayerAttrs::default();
        let mut db = SensorAttrs::default();
        let mut absolute = SensorAttrs::default();
        apply(&mut player, full, false);
        apply(&mut db, sensor(-35.0, Some("dB")), false);
        apply(&mut absolute, sensor(45.0, None), false);
        // The attributes are made before the count: only `apply` counts. One more for the
        // warm-up.
        let mut sends: Vec<_> = (0..=RUNS).rev().map(step).collect();
        let mut changed = true;
        let (
            (),
            Allocs {
                blocks: allocs,
                bytes,
            },
        ) = measure(|| {
            let (new_player, new_db, new_absolute) = sends.pop().expect("a send");
            changed &= std::hint::black_box(apply(&mut player, new_player, false)).is_some();
            changed &= std::hint::black_box(apply(&mut db, new_db, false)).is_some();
            changed &= std::hint::black_box(apply(&mut absolute, new_absolute, false)).is_some();
        });
        println!("apply of a volume step: {allocs} allocations, {bytes} bytes");
        assert!(changed, "each step changes all three entities");
        assert!(
            allocs <= 3 && bytes <= 670,
            "{allocs} allocations, {bytes} bytes"
        );
    }
}
