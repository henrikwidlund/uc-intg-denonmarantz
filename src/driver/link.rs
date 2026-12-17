// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The link of one receiver: connects the device actor to the device in `ucr-integration`.
//!
//! - A Remote starts to use the device ([`Wanted::woken`]): the position pre-filter sends the
//!   next pair, and the actor gets [`DeviceMsg::Connect`] if the device is wanted at that
//!   moment. When connected, the actor also gets [`DeviceMsg::RefreshPosition`].
//! - The device is not wanted after a [`DeviceMsg::Connect`] of the link ([`Wanted::wait_for`]
//!   `false`): the actor gets [`DeviceMsg::Disconnect`]. The link waits for the value, not for a
//!   change, so a short wake that ends while the link handles an event is not missed.
//! - [`DeviceEvent::Changes`]: [`AttrCache::apply`] keeps the attributes and gives the update of
//!   the values that changed. Each update goes to [`EntityHandle::update`], the one of the media
//!   player through the position pre-filter, which gets each position pair of the actor. While
//!   the start of a connection runs, a value that is not known does not replace a cached one, see
//!   [`keep_known`].
//! - [`DeviceEvent::Status`]: [`DeviceHandle::set_connection`], see [`connection`]. A new
//!   connection is shown after the next changes of the device, see [`CONNECTED_HOLD`]. Each
//!   [`DeviceStatus::Connected`] also makes the pre-filter send the next pair.
//! - New entities (see `entity_set::sync`) get the cached attributes of their kind. Each time the
//!   entities change, every select, sensor, switch and number gets its cached attributes: the
//!   library sends nothing for values that an entity has already. The cache forgets the
//!   attributes of the kinds that the receiver does not have anymore, so that a kind that comes
//!   back gets no old values.
//!
//! [`EntityHandle::update`]: ucr_integration::entity::EntityHandle::update
//! [`keep_known`]: crate::entities::keep_known

use crate::device::{DeviceAddr, DeviceEvent, DeviceMsg, DeviceStatus, FIRST_EMIT_LIMIT};
use crate::driver::attrs::{self, AttrCache, KindUpdate};
use crate::driver::entity_set::Entities;
use crate::driver::position::PositionFilter;
use crate::entities::{EntityKind, NumberKind, SelectKind, SensorKind, SwitchKind};
use futures::FutureExt;
use log::debug;
use std::pin::Pin;
use std::time::Duration;
use strum::VariantArray;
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
/// [`DeviceStatus::Connecting`] keeps the last connection. A connection that was lost or could
/// not be made, or a reconnect for a new configuration, is `Disconnected` with `wanted`, and
/// shows the entities as unavailable. A disconnect that was asked for keeps their state.
pub const fn connection(status: DeviceStatus, wanted: bool) -> Option<DeviceConnection> {
    match status {
        DeviceStatus::Connected => Some(DeviceConnection::Connected),
        DeviceStatus::Connecting => None,
        DeviceStatus::Disconnected if wanted => Some(DeviceConnection::Unreachable),
        DeviceStatus::Disconnected => Some(DeviceConnection::Disconnected),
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
    /// Taken right after the device was added, so that no wake is missed.
    wanted: Wanted,
    /// The device manager changes the entities when the configuration changes.
    entities: watch::Receiver<Entities>,
    /// The last value of [`Self::entities`] that the link has seen.
    current: Entities,
    actor: DeviceAddr,
    /// The events of the actor, without its configurations.
    events: mpsc::UnboundedReceiver<DeviceEvent>,
    cache: AttrCache,
    position: PositionFilter,
    /// The last status of the actor is [`DeviceStatus::Connected`].
    connected: bool,
    holding: Hold,
    /// Ends a [`Hold::Waiting`].
    hold: Pin<Box<Sleep>>,
}

impl DeviceLink {
    /// A link for `device`. Take `wanted` with [`DeviceHandle::wanted`] right after the device was
    /// added, before its entities. Needs a Tokio runtime with time.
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
            cache: AttrCache::default(),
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
        let _ = woken.woken().now_or_never();
        // The link sent `Connect`, and no `Disconnect` after it.
        let mut asked = self.wake(&woken);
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
                        self.replay().await
                    } else {
                        // The device manager has ended: the driver stops.
                        watching = false;
                        Ok(())
                    }
                }
                woke = woken.woken() => woke.map(|()| {
                    self.position.forget_pair();
                    asked |= self.wake(&woken);
                }),
                gone = unwanted.wait_for(false), if asked => gone.map(|()| {
                    asked = false;
                    debug!("[{}] not used by an awake Remote, disconnecting", self.device.id());
                    self.actor.do_send(DeviceMsg::Disconnect);
                }),
            };
            // The device was removed, or the driver stopped.
            if result.is_err() {
                break;
            }
        }
    }

    /// Send [`DeviceMsg::Connect`] if the device is wanted, and [`DeviceMsg::RefreshPosition`]
    /// if the actor is connected. Returns whether `Connect` was sent.
    fn wake(&self, wanted: &Wanted) -> bool {
        let connect = wanted.get();
        if connect {
            self.actor.do_send(DeviceMsg::Connect);
        }
        if self.connected {
            self.actor.do_send(DeviceMsg::RefreshPosition);
        }
        connect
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
                ..
            } => {
                for (kind, attrs) in changes {
                    if let Some(update) = self.cache.apply(kind, attrs, start_pending) {
                        self.update(update).await?;
                    }
                }
                if self.holding == Hold::Waiting {
                    self.holding = Hold::Changed;
                }
            }
            DeviceEvent::Status { status, wanted, .. } => {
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
            // The event sink sends configurations to the device manager.
            DeviceEvent::Config { .. } => {}
        }
        Ok(())
    }

    /// Give each select, sensor, switch and number of [`Self::current`] its cached attributes.
    /// The cache forgets the attributes of the kinds that are not in [`Self::current`]. The media
    /// player and the remote are left out: they stay while the device exists.
    async fn replay(&mut self) -> Result<(), Error> {
        let kinds = SelectKind::VARIANTS
            .iter()
            .map(|&k| EntityKind::Select(k))
            .chain(SensorKind::VARIANTS.iter().map(|&k| EntityKind::Sensor(k)))
            .chain(SwitchKind::VARIANTS.iter().map(|&k| EntityKind::Switch(k)))
            .chain(NumberKind::VARIANTS.iter().map(|&k| EntityKind::Number(k)));
        for kind in kinds {
            if !self.current.has(kind) {
                self.cache.remove(kind);
            } else if let Some(cached) = self.cache.get(kind) {
                let update = attrs::update(kind, cached);
                self.update(update).await?;
            }
        }
        Ok(())
    }

    /// Report the update of one entity to the library. An update of an entity that the receiver
    /// does not have is dropped.
    async fn update(&mut self, update: KindUpdate) -> Result<(), Error> {
        let e = &self.current;
        match update {
            KindUpdate::MediaPlayer(change) => match self.position.apply(change) {
                Some(update) => e.media_player.update(update).await,
                None => Ok(()),
            },
            KindUpdate::Remote(update) => e.remote.update(update).await,
            KindUpdate::Select(k, update) => {
                update_slot(e.selects[k as usize].as_ref(), update).await
            }
            KindUpdate::Sensor(k, update) => {
                update_slot(e.sensors[k as usize].as_ref(), update).await
            }
            KindUpdate::Switch(k, update) => {
                update_slot(e.switches[k as usize].as_ref(), update).await
            }
            KindUpdate::Number(k, update) => {
                update_slot(e.numbers[k as usize].as_ref(), update).await
            }
        }
    }
}

/// Report `update` to the entity in `slot`, if there is one.
async fn update_slot<K: LibKind>(
    slot: Option<&EntityHandle<K>>,
    update: K::Update,
) -> Result<(), Error> {
    match slot {
        Some(entity) => entity.update(update).await,
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_store::DeviceConfig;
    use crate::driver::entity_set::{self, add_entities};
    use crate::entities::media_player::position_text;
    use crate::entities::tests::cfg;
    use crate::test_support::{TestDriver, WAIT_LIMIT, local, until};
    use serde_json::{Map, Value, json};
    use std::cell::Cell;
    use std::rc::Rc;
    use ucr_integration_testing::RemoteSimulator;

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

    fn map(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            other => panic!("not a map: {other}"),
        }
    }

    /// A receiver with telnet.
    fn device() -> DeviceConfig {
        cfg(true, true)
    }

    /// The first kind of `cfg` that `pick` takes.
    fn first(cfg: &DeviceConfig, pick: impl Fn(EntityKind) -> bool) -> EntityKind {
        EntityKind::all(cfg).find(|&k| pick(k)).expect("a kind")
    }

    /// Plays the device actor: reads the messages that the link sends.
    struct FakeActor(mpsc::UnboundedReceiver<DeviceMsg>);

    impl FakeActor {
        /// The name of the next message.
        async fn next(&mut self) -> &'static str {
            let msg = tokio::time::timeout(WAIT_LIMIT, self.0.recv())
                .await
                .expect("a message for the actor in time")
                .expect("the link keeps the address");
            match msg {
                DeviceMsg::Connect => "Connect",
                DeviceMsg::Disconnect => "Disconnect",
                DeviceMsg::RefreshPosition => "RefreshPosition",
                _ => "another message",
            }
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
        let entities = add_entities(&device, cfg, &addr)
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
        run: tokio::task::JoinHandle<()>,
        /// The number of polls of the link task.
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
            let link =
                DeviceLink::new(device.clone(), wanted, entities_rx, addr.clone(), events_rx);
            let polls = Rc::new(Cell::new(0));
            let counter = Rc::clone(&polls);
            let mut running = Box::pin(link.run());
            let run = tokio::task::spawn_local(std::future::poll_fn(move |cx| {
                counter.set(counter.get() + 1);
                running.as_mut().poll(cx)
            }));
            Self {
                actor,
                device,
                addr,
                events,
                entities,
                run,
                polls,
            }
        }

        fn send(&self, event: DeviceEvent) {
            self.events.send(event).expect("the link runs");
        }

        fn status(&self, status: DeviceStatus, wanted: bool) {
            self.send(DeviceEvent::Status { status, wanted });
        }

        /// The attributes `attrs` of the entity `kind`. With `start_pending`, the start of the
        /// connection runs.
        fn changes(&self, kind: EntityKind, attrs: Value, start_pending: bool) {
            self.send(DeviceEvent::Changes {
                changes: vec![(kind, map(attrs))],
                start_pending,
            });
        }

        /// Attributes of the media player.
        fn player(&self, attrs: Value) {
            self.changes(EntityKind::MediaPlayer, attrs, false);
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

    async fn subscribe(remote: &mut RemoteSimulator, ids: &[&str]) {
        let answer = remote
            .request("subscribe_events", Some(json!({ "entity_ids": ids })))
            .await
            .expect("an answer");
        assert_eq!(200, answer["code"], "{answer}");
    }

    async fn event(remote: &mut RemoteSimulator, msg: &str) {
        remote.send_event(msg, None).await.expect("send the event");
    }

    /// The attributes of the next `entity_change` of entity `id`.
    async fn change(remote: &mut RemoteSimulator, id: &str) -> Value {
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
    async fn state(remote: &mut RemoteSimulator, id: &str) -> Value {
        loop {
            let attributes = change(remote, id).await;
            if let Some(state) = attributes.get("state") {
                return state.clone();
            }
        }
    }

    async fn stop(driver: TestDriver, remotes: impl IntoIterator<Item = RemoteSimulator>) {
        for remote in remotes {
            remote.close().await;
        }
        driver.stop().await.expect("a clean stop");
    }

    /// The text of a time `secs` seconds after `start`.
    fn after(start: jiff::Timestamp, secs: i64) -> String {
        position_text(
            start
                .checked_add(jiff::SignedDuration::from_secs(secs))
                .expect("time"),
        )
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
            link.player(json!({ "state": "PLAYING" }));
            assert_eq!("PLAYING", state(&mut remote, &player).await);
            link.status(DeviceStatus::Connecting, true);
            link.status(DeviceStatus::Disconnected, false);
            // The next change of the player is this title: no state came before it.
            link.player(json!({ "media_title": "Song" }));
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
            link.player(json!({ "state": "ON" }));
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
            link.player(json!({ "state": "PAUSED" }));
            assert_eq!("PAUSED", state(&mut remote, &player).await);
            link.status(DeviceStatus::Disconnected, true);
            assert_eq!("UNAVAILABLE", state(&mut remote, &player).await);

            link.status(DeviceStatus::Connected, true);
            link.player(json!({ "state": "PLAYING" }));
            assert_eq!("PLAYING", state(&mut remote, &player).await);
            // The next change of the player is this title: the state came once.
            link.player(json!({ "media_title": "Song" }));
            assert_eq!(
                json!({ "media_title": "Song" }),
                change(&mut remote, &player).await
            );

            // Changes that are queued together are all applied before the connection is shown.
            // The test sends them before the link runs: the link runs on the thread of the test.
            link.player(json!({ "state": "PAUSED" }));
            assert_eq!("PAUSED", state(&mut remote, &player).await);
            link.status(DeviceStatus::Disconnected, true);
            assert_eq!("UNAVAILABLE", state(&mut remote, &player).await);
            link.status(DeviceStatus::Connected, true);
            link.player(json!({ "media_artist": "Band" }));
            link.player(json!({ "state": "PLAYING" }));
            assert_eq!("PLAYING", state(&mut remote, &player).await);
            // The next change of the player is this title: the state came once.
            link.player(json!({ "media_title": "Other song" }));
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
            link.player(json!({ "media_title": "Other" }));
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
            link.player(json!({
                "state": "PLAYING",
                "media_duration": 300,
                "media_position": 10,
                "media_position_updated_at": null,
            }));
            let first = change(&mut remote, &player).await;
            assert_eq!(json!(10), first["media_position"], "{first}");
            let time: jiff::Timestamp = first["media_position_updated_at"]
                .as_str()
                .expect("a time")
                .parse()
                .expect("a valid time");
            let age = jiff::Timestamp::now().duration_since(time);
            assert!(age.as_secs_f64().abs() < 5.0, "{age:?}");
            // The Remote gets the time in milliseconds: the test sends its own start.
            let start: jiff::Timestamp = "2026-12-11T10:00:00Z".parse().expect("time");
            let pair = |seconds: i64| {
                json!({
                    "media_position": seconds,
                    "media_position_updated_at": after(start, seconds),
                })
            };
            link.player(pair(20));
            assert_eq!(
                json!(20),
                change(&mut remote, &player).await["media_position"]
            );
            link.player(pair(21));
            // The next change of the player is this title: the pair with the same start was
            // taken out.
            link.player(json!({ "media_title": "Song" }));
            assert_eq!(
                json!({ "media_title": "Song" }),
                change(&mut remote, &player).await
            );
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A wake and a new connection make the link send the next pair, also when it is the last
    /// pair that the actor sent.
    #[tokio::test]
    async fn a_wake_and_a_connection_send_the_next_pair() {
        local(async {
            let cfg = device();
            let (driver, mut link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(cfg.key());
            subscribe(&mut remote, &[&player]).await;
            assert_eq!("Connect", link.actor.next().await);
            let start: jiff::Timestamp = "2026-12-11T10:00:00Z".parse().expect("time");
            // A pair at `seconds` with the start of the first pair.
            let playing = |seconds: i64| {
                json!({
                    "state": "PLAYING",
                    "media_duration": 300,
                    "media_position": seconds,
                    "media_position_updated_at": after(start, seconds),
                })
            };
            // The pair at `seconds` is filtered: the next change of the player is the title.
            let filtered = async |link: &Link, remote: &mut RemoteSimulator, seconds| {
                link.player(playing(seconds));
                link.player(json!({ "media_title": format!("Song {seconds}") }));
                let left = change(remote, &player).await;
                assert_eq!(json!({ "media_title": format!("Song {seconds}") }), left);
            };
            link.player(playing(10));
            assert_eq!(
                json!(10),
                change(&mut remote, &player).await["media_position"]
            );
            filtered(&link, &mut remote, 11).await;

            event(&mut remote, "enter_standby").await;
            assert_eq!("Disconnect", link.actor.next().await);
            event(&mut remote, "exit_standby").await;
            assert_eq!("Connect", link.actor.next().await);
            // The same pair as the last send of the actor.
            link.player(playing(11));
            assert_eq!(
                json!(11),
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
            let sensor = first(&cfg, |k| matches!(k, EntityKind::Sensor(_)));
            let select = first(&cfg, |k| matches!(k, EntityKind::Select(_)));
            let switch = first(&cfg, |k| matches!(k, EntityKind::Switch(_)));
            let number = first(&cfg, |k| matches!(k, EntityKind::Number(_)));
            let ids = [sensor, select, switch, number, EntityKind::Remote]
                .map(|kind| kind.entity_id(cfg.key()));
            let [sensor_id, select_id, switch_id, number_id, remote_id] = &ids;
            subscribe(&mut remote, &ids.each_ref().map(String::as_str)).await;
            assert_eq!("Connect", link.actor.next().await);
            link.changes(sensor, json!({ "value": "Jazz" }), false);
            assert_eq!("Jazz", change(&mut remote, sensor_id).await["value"]);
            let options = json!({ "options": ["A", "B"], "current_option": "B" });
            link.changes(select, options, false);
            assert_eq!("B", change(&mut remote, select_id).await["current_option"]);
            link.changes(switch, json!({ "state": "ON" }), false);
            assert_eq!("ON", state(&mut remote, switch_id).await);
            link.changes(number, json!({ "value": 1 }), false);
            let value = change(&mut remote, number_id).await["value"].as_f64();
            assert_eq!(Some(1.0), value);
            link.changes(EntityKind::Remote, json!({ "state": "ON" }), false);
            assert_eq!("ON", state(&mut remote, remote_id).await);
            assert!(link.actor.idle());
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// An entity that the device manager adds later gets the attributes that the actor sent
    /// before it existed.
    #[tokio::test]
    async fn an_entity_added_later_gets_the_cached_attributes() {
        local(async {
            let http = cfg(false, true);
            let telnet = device();
            let kind = first(&telnet, |k| {
                matches!(k, EntityKind::Sensor(_)) && !EntityKind::all(&http).any(|h| h == k)
            });
            let driver = TestDriver::start().await;
            let mut link = Link::start(add_device(&driver, &http).await);
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(http.key());
            let id = kind.entity_id(telnet.key());
            // The library keeps the subscription of an entity that it does not have yet.
            subscribe(&mut remote, &[&player, &id]).await;
            assert_eq!("Connect", link.actor.next().await);
            link.changes(kind, json!({ "state": "ON", "value": "Cached" }), false);
            // The title comes after the value: the link has handled the value.
            link.player(json!({ "media_title": "Song" }));
            assert_eq!(
                json!({ "media_title": "Song" }),
                change(&mut remote, &player).await
            );

            let mut entities = link.entities.borrow().clone();
            entity_set::sync(&link.device, &mut entities, &http, &telnet, &link.addr)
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
            let (driver, mut link) = linked(&telnet).await;
            let mut remote = driver.remote().await;
            let player = EntityKind::MediaPlayer.entity_id(telnet.key());
            let id = kind.entity_id(telnet.key());
            subscribe(&mut remote, &[&player, &id]).await;
            assert_eq!("Connect", link.actor.next().await);
            link.changes(kind, json!({ "state": "ON", "value": "Old" }), false);
            assert_eq!("Old", change(&mut remote, &id).await["value"]);

            // Each sync is handled before the title of the player that follows it.
            let mut synced = async |from: &DeviceConfig, to: &DeviceConfig, title: &str| {
                let mut entities = link.entities.borrow().clone();
                entity_set::sync(&link.device, &mut entities, from, to, &link.addr)
                    .await
                    .expect("sync");
                link.entities.send(entities).expect("the link watches");
                link.player(json!({ "media_title": title }));
                assert_eq!(
                    json!({ "media_title": title }),
                    change(&mut remote, &player).await
                );
            };
            synced(&telnet, &http, "Removed").await;
            synced(&http, &telnet, "Added").await;
            link.changes(kind, json!({ "state": "ON", "value": "New" }), false);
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
    /// one, also when it comes twice: the cache keeps the known value.
    #[tokio::test]
    async fn a_marked_change_keeps_the_known_values() {
        local(async {
            let cfg = device();
            let (driver, link) = linked(&cfg).await;
            let mut remote = driver.remote().await;
            let sensor = first(&cfg, |k| matches!(k, EntityKind::Sensor(_)));
            let id = sensor.entity_id(cfg.key());
            subscribe(&mut remote, &[&id]).await;
            link.changes(sensor, json!({ "state": "ON", "value": "55" }), false);
            assert_eq!("55", change(&mut remote, &id).await["value"]);
            let unknown = || json!({ "state": "ON", "value": "--", "unit": null });
            link.changes(sensor, unknown(), true);
            link.changes(sensor, unknown(), true);
            // The next change of the sensor is this value: the unknown ones were taken out.
            link.changes(sensor, json!({ "value": "60" }), false);
            assert_eq!(json!({ "value": "60" }), change(&mut remote, &id).await);
            stop(driver, [remote]).await;
        })
        .await;
    }

    /// A wake from standby: the cache has the position 2 from 21 s ago while playing. The first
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
            link.player(json!({
                "state": "PLAYING",
                "source": "Online Music",
                "media_title": "Song",
                "media_position": 2,
                "media_duration": 300,
                "media_position_updated_at": after(jiff::Timestamp::now(), -21),
            }));
            assert_eq!(
                json!(2),
                change(&mut remote, &player).await["media_position"]
            );
            event(&mut remote, "enter_standby").await;
            assert_eq!("Disconnect", link.actor.next().await);
            event(&mut remote, "exit_standby").await;
            assert_eq!("Connect", link.actor.next().await);
            let first_send = json!({
                "source": "Online Music",
                "media_title": "",
                "media_position": 0,
                "media_duration": 0,
                "media_position_updated_at": null,
            });
            link.changes(EntityKind::MediaPlayer, first_send, true);
            // The next change of the player is this title: the first send gave nothing.
            link.player(json!({ "media_title": "Other" }));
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
            link.player(json!({ "state": "ON" }));
            assert_eq!("ON", state(&mut remote, &player).await);
            // Time for polls that must not come: a link that spins polls again and again.
            let before = link.polls.get();
            tokio::time::sleep(QUIET).await;
            let polls = link.polls.get() - before;
            assert!(polls < 10, "{polls}");
            assert!(!link.run.is_finished());
            link.player(json!({ "media_title": "Song" }));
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
}
