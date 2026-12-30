// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The entities of one receiver in `ucr-integration`.
//!
//! Which entities a receiver has depends on its configuration, see [`EntityKind::all`]. When the
//! configuration changes, [`sync`] removes the entities that the receiver does not have anymore,
//! adds the new ones, and gives each other entity its new definition, for example a new name.
//!
//! The `repeat` and `shuffle` features of the media player do not come from the configuration:
//! the media player lists them while HEOS is in use. The device manager has that value and
//! passes it to [`sync`] and [`redefine_media_player`]. A new media player does not list them.

use super::handlers::{
    MediaPlayerHandler, NumberHandler, RemoteHandler, SelectHandler, SwitchHandler,
};
use super::release_gate::ReleaseGate;
use crate::config_store::DeviceConfig;
use crate::device::DeviceAddr;
use crate::entities::{
    EntityKind, NumberKind, SelectKind, SensorKind, SwitchKind, media_player, number, remote,
    select, sensor, switch,
};
use strum::VariantArray;
use ucr_integration::entity::{
    Entity, EntityHandle, EntityKind as LibKind, MediaPlayer, NoCommands, Number, Remote, Select,
    Sensor, Switch,
};
use ucr_integration::{DeviceHandle, Error};

/// The number of select kinds.
pub const SELECTS: usize = SelectKind::VARIANTS.len();
/// The number of sensor kinds.
pub const SENSORS: usize = SensorKind::VARIANTS.len();
/// The number of switch kinds.
pub const SWITCHES: usize = SwitchKind::VARIANTS.len();
/// The number of number kinds.
pub const NUMBERS: usize = NumberKind::VARIANTS.len();

/// The entities of one receiver in `ucr-integration`, one for each kind of
/// [`EntityKind::all`]. The arrays are indexed by `kind as usize`; `None` is a kind that the
/// receiver does not have.
#[derive(Clone)]
pub struct Entities {
    /// The release gate of the receiver. Each command handler of these entities has a clone, and
    /// the link uses it too.
    pub gate: ReleaseGate,
    pub media_player: EntityHandle<MediaPlayer>,
    pub remote: EntityHandle<Remote>,
    pub selects: [Option<EntityHandle<Select>>; SELECTS],
    pub sensors: [Option<EntityHandle<Sensor>>; SENSORS],
    pub switches: [Option<EntityHandle<Switch>>; SWITCHES],
    pub numbers: [Option<EntityHandle<Number>>; NUMBERS],
}

impl Entities {
    /// True if the receiver has the entity `kind`.
    pub const fn has(&self, kind: EntityKind) -> bool {
        match kind {
            EntityKind::MediaPlayer | EntityKind::Remote => true,
            EntityKind::Select(k) => self.selects[k as usize].is_some(),
            EntityKind::Sensor(k) => self.sensors[k as usize].is_some(),
            EntityKind::Switch(k) => self.switches[k as usize].is_some(),
            EntityKind::Number(k) => self.numbers[k as usize].is_some(),
        }
    }
}

/// What [`sync`] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Synced {
    /// The kinds that were added.
    pub added: Vec<EntityKind>,
    /// The kinds that were removed.
    pub removed: Vec<EntityKind>,
}

/// Add the entities of the receiver of `cfg` to `device`, with the command handlers that send to
/// `actor`. `press_and_hold`: the media player and the remote entity have the press-and-hold
/// feature. The media player does not list the `repeat` and `shuffle` features, see
/// [`redefine_media_player`]. The handlers share a new [`ReleaseGate`], which [`Entities::gate`]
/// keeps.
pub async fn add_entities(
    device: &DeviceHandle,
    cfg: &DeviceConfig,
    actor: &DeviceAddr,
    press_and_hold: bool,
) -> Result<Entities, Error> {
    // Before the first entity: a Remote can start to use the device as soon as it has one.
    let gate = ReleaseGate::new(device.wanted());
    let media_player = device
        .add_entity(
            media_player::entity(cfg, press_and_hold, false),
            MediaPlayerHandler {
                actor: actor.clone(),
                gate: gate.clone(),
                press_and_hold,
            },
        )
        .await?;
    let remote = device
        .add_entity(
            remote::entity(cfg, press_and_hold),
            RemoteHandler {
                actor: actor.clone(),
                gate: gate.clone(),
                press_and_hold,
            },
        )
        .await?;
    let mut entities = Entities {
        gate,
        media_player,
        remote,
        selects: [const { None }; SELECTS],
        sensors: [const { None }; SENSORS],
        switches: [const { None }; SWITCHES],
        numbers: [const { None }; NUMBERS],
    };
    for kind in EntityKind::all(cfg) {
        add(device, &mut entities, cfg, kind, actor).await?;
    }
    Ok(entities)
}

/// Change the entities of `device` to the configuration `new`: remove each entity whose kind
/// `new` does not have, add the new kinds with handlers that send to `actor`, and give each other
/// entity the definition of `new`. The library sends nothing for a definition that the entity has
/// already, and keeps the attributes and subscriptions of a redefined entity. An error does not
/// stop the other kinds: the first error is returned at the end, and `entities` has the entities
/// that the library has. `press_and_hold`: the media player and the remote entity have the
/// press-and-hold feature, as in [`add_entities`]. `repeat_shuffle`: the media player lists the
/// `repeat` and `shuffle` features, see [`redefine_media_player`].
pub async fn sync(
    device: &DeviceHandle,
    entities: &mut Entities,
    new: &DeviceConfig,
    actor: &DeviceAddr,
    press_and_hold: bool,
    repeat_shuffle: bool,
) -> Result<Synced, Error> {
    let mut synced = Synced::default();
    let mut first_error = None;
    // `remove` skips the kinds without an entity.
    for kind in EntityKind::every().filter(|kind| !kind.has(new)) {
        match remove(entities, kind).await {
            Ok(true) => synced.removed.push(kind),
            Ok(false) => {}
            Err(e) => keep_first(&mut first_error, e),
        }
    }
    // A kind of `new` without an entity is added.
    for kind in EntityKind::all(new) {
        if !entities.has(kind) {
            match add(device, entities, new, kind, actor).await {
                Ok(()) => synced.added.push(kind),
                Err(e) => keep_first(&mut first_error, e),
            }
            continue;
        }
        if let Err(e) = redefine_kind(entities, kind, new, press_and_hold, repeat_shuffle).await {
            keep_first(&mut first_error, e);
        }
    }
    first_error.map_or(Ok(synced), Err)
}

/// Keep `e` in `first` when `first` has no error yet.
fn keep_first(first: &mut Option<Error>, e: Error) {
    if first.is_none() {
        *first = Some(e);
    }
}

/// Add the entity `kind` of `cfg` to `device` and `entities`, with the command handler that sends
/// to `actor` and has the gate of `entities`. The media player and the remote are left out:
/// [`add_entities`] adds them, and every receiver has them.
async fn add(
    device: &DeviceHandle,
    entities: &mut Entities,
    cfg: &DeviceConfig,
    kind: EntityKind,
    actor: &DeviceAddr,
) -> Result<(), Error> {
    let actor = actor.clone();
    let gate = entities.gate.clone();
    match kind {
        EntityKind::MediaPlayer | EntityKind::Remote => {}
        EntityKind::Select(kind) => {
            let handler = SelectHandler { actor, gate, kind };
            let entity = device
                .add_entity(select::entity(cfg, kind), handler)
                .await?;
            entities.selects[kind as usize] = Some(entity);
        }
        EntityKind::Sensor(kind) => {
            let entity = device
                .add_entity(sensor::entity(cfg, kind), NoCommands)
                .await?;
            entities.sensors[kind as usize] = Some(entity);
        }
        EntityKind::Switch(kind) => {
            let handler = SwitchHandler { actor, gate, kind };
            let entity = device
                .add_entity(switch::entity(cfg, kind), handler)
                .await?;
            entities.switches[kind as usize] = Some(entity);
        }
        EntityKind::Number(kind) => {
            let handler = NumberHandler { actor, gate, kind };
            let entity = device
                .add_entity(number::entity(cfg, kind), handler)
                .await?;
            entities.numbers[kind as usize] = Some(entity);
        }
    }
    Ok(())
}

/// Remove the entity `kind` from the library and from `entities`. Returns whether there was one.
/// The media player and the remote are left out: every receiver has them.
async fn remove(entities: &mut Entities, kind: EntityKind) -> Result<bool, Error> {
    match kind {
        EntityKind::MediaPlayer | EntityKind::Remote => Ok(false),
        EntityKind::Select(k) => remove_one(&mut entities.selects[k as usize]).await,
        EntityKind::Sensor(k) => remove_one(&mut entities.sensors[k as usize]).await,
        EntityKind::Switch(k) => remove_one(&mut entities.switches[k as usize]).await,
        EntityKind::Number(k) => remove_one(&mut entities.numbers[k as usize]).await,
    }
}

/// Remove the entity in `slot` from the library. Returns whether there was one. The slot is empty
/// afterwards, also on an error: the library fails only when the driver stopped.
async fn remove_one<K: LibKind>(slot: &mut Option<EntityHandle<K>>) -> Result<bool, Error> {
    let Some(entity) = slot.take() else {
        return Ok(false);
    };
    entity.remove().await?;
    Ok(true)
}

/// Give the entity `kind` the definition of `new`. The library sends nothing for a definition
/// that the entity has already. `press_and_hold`: the media player and the remote entity have the
/// press-and-hold feature. `repeat_shuffle`: see [`redefine_media_player`].
async fn redefine_kind(
    entities: &Entities,
    kind: EntityKind,
    new: &DeviceConfig,
    press_and_hold: bool,
    repeat_shuffle: bool,
) -> Result<(), Error> {
    let e = entities;
    match kind {
        EntityKind::MediaPlayer => {
            redefine_media_player(e, new, press_and_hold, repeat_shuffle).await
        }
        EntityKind::Remote => redefine(Some(&e.remote), remote::entity(new, press_and_hold)).await,
        EntityKind::Select(k) => {
            let slot = e.selects[k as usize].as_ref();
            redefine(slot, select::entity(new, k)).await
        }
        EntityKind::Sensor(k) => {
            let slot = e.sensors[k as usize].as_ref();
            redefine(slot, sensor::entity(new, k)).await
        }
        EntityKind::Switch(k) => {
            let slot = e.switches[k as usize].as_ref();
            redefine(slot, switch::entity(new, k)).await
        }
        EntityKind::Number(k) => {
            let slot = e.numbers[k as usize].as_ref();
            redefine(slot, number::entity(new, k)).await
        }
    }
}

/// Give the media player the definition of `cfg`. The library sends nothing for a definition
/// that the entity has already. `press_and_hold`: it has the press-and-hold feature.
/// `repeat_shuffle`: it lists the `repeat` and `shuffle` features. The device manager has this
/// value for each receiver, from the reports of the device actor.
pub async fn redefine_media_player(
    entities: &Entities,
    cfg: &DeviceConfig,
    press_and_hold: bool,
    repeat_shuffle: bool,
) -> Result<(), Error> {
    let new = media_player::entity(cfg, press_and_hold, repeat_shuffle);
    redefine(Some(&entities.media_player), new).await
}

/// Give `entity` the definition `new`. Without an entity, nothing is done.
async fn redefine<K: LibKind>(
    entity: Option<&EntityHandle<K>>,
    new: Entity<K>,
) -> Result<(), Error> {
    match entity {
        Some(entity) => entity.redefine(new).await,
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::tests::cfg;
    use crate::test_support::TestDriver;
    use serde_json::Value;
    use tokio::sync::mpsc;
    use ucr_integration_testing::TestRemote;

    /// A receiver with telnet, one with HTTP, and a Marantz receiver.
    fn configs() -> [DeviceConfig; 3] {
        let marantz = DeviceConfig {
            is_denon: false,
            ..cfg(true, false)
        };
        [cfg(true, true), cfg(false, true), marantz]
    }

    /// The entities that the Remote is offered.
    async fn available(remote: &mut TestRemote) -> Vec<Value> {
        let mut answer = remote
            .request("get_available_entities", None)
            .await
            .expect("an answer");
        assert_eq!(200, answer["code"], "{answer}");
        match answer["msg_data"]["available_entities"].take() {
            Value::Array(entities) => entities,
            other => panic!("no available entities: {other}"),
        }
    }

    /// The ids of the entities that the Remote got an `entity_available` event for, up to now.
    /// The answer to a request marks the end: the driver sends it after the events.
    async fn announced(remote: &mut TestRemote) -> Vec<String> {
        let request = remote
            .send_request("get_available_entities", None)
            .await
            .expect("send the request");
        let mut ids = Vec::new();
        loop {
            let message = remote.next_message().await.expect("a message");
            if message["kind"] == "resp" && message["req_id"] == request {
                return ids;
            }
            if message["msg"] == "entity_available" {
                let id = message["msg_data"]["entity_id"].as_str();
                ids.push(id.expect("an entity id").to_owned());
            }
        }
    }

    /// The library offers exactly the kinds of `cfg`, and `entities` has exactly these kinds.
    async fn assert_kinds(remote: &mut TestRemote, entities: &Entities, cfg: &DeviceConfig) {
        let available = available(remote).await;
        let kinds: Vec<EntityKind> = EntityKind::all(cfg).collect();
        assert_eq!(kinds.len(), available.len());
        for &kind in &kinds {
            let id = kind.entity_id(cfg.key());
            assert!(
                available.iter().any(|e| e["entity_id"] == id.as_str()),
                "{id}"
            );
        }
        for kind in EntityKind::every() {
            assert_eq!(kinds.contains(&kind), entities.has(kind), "{kind:?}");
        }
    }

    /// A driver with the device of `cfg`, and a connected Remote.
    async fn start(cfg: &DeviceConfig) -> (TestDriver, DeviceHandle, TestRemote) {
        let driver = TestDriver::start().await;
        let device = driver
            .handle()
            .add_device(cfg.key())
            .await
            .expect("add the device");
        let mut remote = driver.remote().await;
        hears_about_entities(&mut remote).await;
        (driver, device, remote)
    }

    /// Wait until the driver knows the entity types of the Remote: it sends `entity_available`
    /// events only then. The driver asks for the types when the Remote connects, and the test
    /// Remote answers while it reads the answer to its first request. The driver reads that
    /// answer before the second request.
    async fn hears_about_entities(remote: &mut TestRemote) {
        for _ in 0..2 {
            available(remote).await;
        }
    }

    async fn stop(driver: TestDriver, remote: TestRemote) {
        remote.close().await;
        driver.stop().await.expect("a clean stop");
    }

    /// Every kind of a receiver with telnet, one with HTTP and a Marantz receiver is added.
    #[tokio::test]
    async fn every_kind_is_added() {
        for cfg in configs() {
            let (tx, _actor) = mpsc::unbounded_channel();
            let (driver, device, mut remote) = start(&cfg).await;
            let entities = add_entities(&device, &cfg, &DeviceAddr::new(tx), false)
                .await
                .expect("add the entities");
            assert_kinds(&mut remote, &entities, &cfg).await;
            stop(driver, remote).await;
        }
    }

    /// The remote entity and the media player have the press-and-hold feature only with
    /// `press_and_hold`, also after a new name redefined them.
    #[tokio::test]
    async fn the_entities_get_press_and_hold_from_the_switch() {
        let old = cfg(true, true);
        let new = DeviceConfig {
            name: "Den".into(),
            ..old.clone()
        };
        let ids = [EntityKind::Remote, EntityKind::MediaPlayer].map(|k| k.entity_id(old.key()));
        for press_and_hold in [false, true] {
            let (tx, _actor) = mpsc::unbounded_channel();
            let actor = DeviceAddr::new(tx);
            let (driver, device, mut remote) = start(&old).await;
            let mut entities = add_entities(&device, &old, &actor, press_and_hold)
                .await
                .expect("add the entities");
            let has_press_and_hold = async |remote: &mut TestRemote| {
                let available = available(remote).await;
                ids.each_ref().map(|id| {
                    let entity = available
                        .iter()
                        .find(|e| e["entity_id"] == id.as_str())
                        .expect("the entity");
                    let features = entity["features"].as_array().expect("features");
                    features.iter().any(|f| f == "press_and_hold")
                })
            };
            assert_eq!([press_and_hold; 2], has_press_and_hold(&mut remote).await);

            sync(&device, &mut entities, &new, &actor, press_and_hold, false)
                .await
                .expect("sync");
            assert_eq!([press_and_hold; 2], has_press_and_hold(&mut remote).await);
            stop(driver, remote).await;
        }
    }

    /// A change from telnet to HTTP removes the kinds that only telnet has, and the change back
    /// adds them again.
    #[tokio::test]
    async fn sync_adds_and_removes_kinds() {
        let telnet = cfg(true, true);
        let http = cfg(false, true);
        let (tx, _actor) = mpsc::unbounded_channel();
        let actor = DeviceAddr::new(tx);
        let (driver, device, mut remote) = start(&telnet).await;
        let mut entities = add_entities(&device, &telnet, &actor, false)
            .await
            .expect("add the entities");
        let telnet_only: Vec<_> = EntityKind::all(&telnet).filter(|k| !k.has(&http)).collect();
        assert!(!telnet_only.is_empty(), "the test needs a telnet kind");

        let synced = sync(&device, &mut entities, &http, &actor, false, false)
            .await
            .expect("sync to HTTP");
        assert_eq!(telnet_only, synced.removed);
        assert!(synced.added.is_empty(), "{synced:?}");
        assert_kinds(&mut remote, &entities, &http).await;

        let synced = sync(&device, &mut entities, &telnet, &actor, false, false)
            .await
            .expect("sync to telnet");
        assert_eq!(telnet_only, synced.added);
        assert!(synced.removed.is_empty(), "{synced:?}");
        assert_kinds(&mut remote, &entities, &telnet).await;
        stop(driver, remote).await;
    }

    /// An error does not stop the sync, and the first error is returned. In the removal, each
    /// entity that `new` does not have leaves `entities`. In the add and redefine loop, each kind
    /// after the error is still added or redefined.
    #[tokio::test]
    async fn sync_goes_on_after_an_error() {
        let telnet = cfg(true, true);
        let http = cfg(false, true);
        let (tx, _actor) = mpsc::unbounded_channel();
        let actor = DeviceAddr::new(tx);
        let (driver, device, remote) = start(&telnet).await;
        let mut entities = add_entities(&device, &telnet, &actor, false)
            .await
            .expect("add the entities");
        let telnet_only: Vec<_> = EntityKind::all(&telnet).filter(|k| !k.has(&http)).collect();
        assert!(telnet_only.len() > 1, "the test needs two telnet kinds");
        // Each call of the library fails after the stop.
        stop(driver, remote).await;

        let result = sync(&device, &mut entities, &http, &actor, false, false).await;
        assert!(matches!(result, Err(Error::Stopped)), "{result:?}");
        for kind in telnet_only {
            assert!(!entities.has(kind), "{kind:?}");
        }

        // The entity of the first kind after the media player and the remote is gone from the
        // library, so its redefine fails. A new name redefines the others, and the change to
        // telnet adds the telnet kinds.
        let (driver, device, mut remote) = start(&http).await;
        let mut entities = add_entities(&device, &http, &actor, false)
            .await
            .expect("add the entities");
        let gone = EntityKind::all(&http)
            .find(|k| !matches!(k, EntityKind::MediaPlayer | EntityKind::Remote))
            .expect("a kind");
        // The copy loses the entity, `entities` keeps it.
        let removed = remove(&mut entities.clone(), gone).await;
        assert!(matches!(removed, Ok(true)), "{removed:?}");
        let new = DeviceConfig {
            name: "Den".into(),
            ..telnet.clone()
        };
        let result = sync(&device, &mut entities, &new, &actor, false, false).await;
        assert!(matches!(result, Err(Error::UnknownEntity(_))), "{result:?}");
        let available = available(&mut remote).await;
        assert_eq!(EntityKind::all(&new).count() - 1, available.len());
        for entity in &available {
            assert!(entity["name"].to_string().contains("Den"), "{entity}");
        }
        stop(driver, remote).await;
    }

    /// A new name redefines every entity: the Remote gets an `entity_available` event for each,
    /// and the new names. The new definition of the media player lists the `repeat` and `shuffle`
    /// features only with `repeat_shuffle`.
    #[tokio::test]
    async fn a_new_name_redefines_every_entity() {
        for (old, repeat_shuffle) in configs()
            .into_iter()
            .flat_map(|old| [(old.clone(), false), (old, true)])
        {
            let new = DeviceConfig {
                name: "Den".into(),
                ..old.clone()
            };
            let (tx, _actor) = mpsc::unbounded_channel();
            let actor = DeviceAddr::new(tx);
            let (driver, device, mut remote) = start(&old).await;
            let mut entities = add_entities(&device, &old, &actor, false)
                .await
                .expect("add the entities");
            // The events of the added entities.
            announced(&mut remote).await;

            let synced = sync(&device, &mut entities, &new, &actor, false, repeat_shuffle)
                .await
                .expect("sync");

            assert_eq!(Synced::default(), synced);
            let ids: Vec<_> = EntityKind::all(&new)
                .map(|kind| kind.entity_id(new.key()))
                .collect();
            assert_eq!(ids, announced(&mut remote).await);
            let player = EntityKind::MediaPlayer.entity_id(new.key());
            for entity in available(&mut remote).await {
                assert!(entity["name"].to_string().contains("Den"), "{entity}");
                if entity["entity_id"] == player.as_str() {
                    let features = entity["features"].as_array().expect("features");
                    for feature in ["repeat", "shuffle"] {
                        let listed = features.iter().any(|f| f == feature);
                        assert_eq!(repeat_shuffle, listed, "{feature}: {entity}");
                    }
                }
            }
            stop(driver, remote).await;
        }
    }

    /// An equal configuration changes nothing: the Remote gets no `entity_available` event.
    #[tokio::test]
    async fn an_equal_definition_sends_no_entity_available() {
        for cfg in configs() {
            let (tx, _actor) = mpsc::unbounded_channel();
            let actor = DeviceAddr::new(tx);
            let (driver, device, mut remote) = start(&cfg).await;
            let mut entities = add_entities(&device, &cfg, &actor, false)
                .await
                .expect("add the entities");
            // The events of the added entities.
            announced(&mut remote).await;

            let synced = sync(&device, &mut entities, &cfg.clone(), &actor, false, false)
                .await
                .expect("sync");

            assert_eq!(Synced::default(), synced);
            assert_eq!(Vec::<String>::new(), announced(&mut remote).await);
            assert_kinds(&mut remote, &entities, &cfg).await;
            stop(driver, remote).await;
        }
    }
}
