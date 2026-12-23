// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

use super::*;
use crate::config_store::{ProbeResult, UnknownFields, open_devices, with_unknown};
use crate::device::{DEVICE_STOPPED, DeviceEvent};
use crate::entities::{EntityKind, entity_name};
use crate::setup::host::{ManagerHost, host};
use crate::test_support::{TestDriver, WAIT_LIMIT, local, test_cfg, until, until_async};
use denon_marantz::MissingSources;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::convert::Infallible;
use std::path::PathBuf;
use std::rc::Rc;
use ucr_integration::Wanted;
use ucr_integration_testing::TestRemote;

/// The handle of a test to read the [`Manager`].
#[derive(Clone)]
pub(super) struct Reader {
    tx: mpsc::UnboundedSender<Inspect>,
}

/// The reads of a [`Reader`], for [`Manager::run_read`].
pub(super) struct Reads {
    pub(super) rx: mpsc::UnboundedReceiver<Inspect>,
}

fn reader() -> (Reader, Reads) {
    let (tx, rx) = mpsc::unbounded_channel();
    (Reader { tx }, Reads { rx })
}

impl Reader {
    /// The value of `read` for the manager between two changes. `None` when the manager has
    /// stopped.
    async fn read<T: 'static>(&self, read: impl FnOnce(&Manager) -> T + 'static) -> Option<T> {
        let (reply, answer) = oneshot::channel();
        let inspect: Inspect = Box::new(move |manager| {
            let _ = reply.send(read(manager));
        });
        self.tx.send(inspect).ok()?;
        answer.await.ok()
    }

    /// The receivers in memory, by key. Empty when the manager has stopped.
    async fn devices(&self) -> Vec<DeviceConfig> {
        let devices = self.read(|manager| {
            let mut devices: Vec<DeviceConfig> =
                manager.devices.values().map(|d| d.cfg.clone()).collect();
            devices.sort_unstable_by(|a, b| a.id.cmp(&b.id));
            devices
        });
        devices.await.unwrap_or_default()
    }

    /// The kinds of [`EntityKind::every`] that the `entities` watch of receiver `id` has and
    /// `cfg` does not have, or the other way around. `None` when the manager has stopped or has
    /// no such receiver.
    async fn wrong_entities(&self, id: &str, cfg: &DeviceConfig) -> Option<Vec<EntityKind>> {
        let id = id.to_owned();
        let cfg = cfg.clone();
        self.read(move |manager| {
            let entities = manager.devices.get(id.as_str())?.entities.borrow();
            Some(
                EntityKind::every()
                    .filter(|&kind| entities.has(kind) != kind.has(&cfg))
                    .collect(),
            )
        })
        .await
        .flatten()
    }

    /// The address of the actor of receiver `key`, as its handlers have it.
    async fn actor(&self, key: &str) -> Option<DeviceAddr> {
        let key = key.to_owned();
        let read =
            self.read(move |manager| manager.devices.get(key.as_str()).map(|d| d.actor.clone()));
        read.await.flatten()
    }
}

/// A fake actor that the manager started.
struct Started {
    key: Arc<str>,
    /// The configuration that the actor got at its start.
    cfg: DeviceConfig,
    /// The own address that the actor got at its start.
    me: mpsc::WeakUnboundedSender<DeviceMsg>,
    rx: mpsc::UnboundedReceiver<DeviceMsg>,
    sink: EventSink,
    /// Makes the task of the fake actor panic, see [`fake_panic`].
    trigger: Option<oneshot::Sender<()>>,
    /// Ends when the task of the fake actor has ended.
    ended: Option<oneshot::Receiver<Infallible>>,
}

impl Started {
    /// The configurations of the queued `UpdateConfig` messages. The other queued messages are
    /// dropped.
    fn updates(&mut self) -> Vec<DeviceConfig> {
        std::iter::from_fn(|| self.rx.try_recv().ok())
            .filter_map(|msg| match msg {
                DeviceMsg::UpdateConfig(cfg) => Some(*cfg),
                _ => None,
            })
            .collect()
    }

    /// The names of the queued messages. [`DeviceMsg::SendAll`] is left out: the link sends it
    /// when the entities change, and the fake actor sends no entities.
    fn messages(&mut self) -> Vec<String> {
        std::iter::from_fn(|| self.rx.try_recv().ok())
            .filter(|msg| !matches!(msg, DeviceMsg::SendAll))
            .map(|msg| match msg {
                DeviceMsg::Connect => "Connect".into(),
                DeviceMsg::Disconnect => "Disconnect".into(),
                DeviceMsg::Stop => "Stop".into(),
                DeviceMsg::UpdateConfig(cfg) => format!("UpdateConfig({})", cfg.name),
                DeviceMsg::Command(cmd, _) => format!("Command({})", cmd.name),
                _ => "another message".into(),
            })
            .collect()
    }

    /// Send the values that the actor found, as the actor sends them before its first
    /// `UpdateConfig`.
    fn found(&self, cfg: DeviceConfig) {
        self.found_at(0, cfg);
    }

    /// As [`Self::found`], from an actor that got `version` `UpdateConfig` messages.
    fn found_at(&self, version: u64, cfg: DeviceConfig) {
        self.sink.send_config(ConfigChanged {
            key: self.key.clone(),
            version,
            cfg: Box::new(cfg),
        });
    }

    /// The receiver of the messages. The list keeps an empty one.
    fn take_rx(&mut self) -> mpsc::UnboundedReceiver<DeviceMsg> {
        std::mem::replace(&mut self.rx, mpsc::unbounded_channel().1)
    }
}

type Actors = Rc<RefCell<Vec<Started>>>;

/// Makes fake actors and keeps them in the returned list.
fn fake_actors() -> (Actors, MakeActor) {
    let actors = Actors::default();
    let list = actors.clone();
    let make: MakeActor = Box::new(move |start: ActorStart, rx| {
        let (trigger, triggered) = oneshot::channel::<()>();
        let (done, ended) = oneshot::channel::<Infallible>();
        list.borrow_mut().push(Started {
            key: start.key,
            cfg: start.cfg,
            me: start.me,
            rx,
            sink: start.sink,
            trigger: Some(trigger),
            ended: Some(ended),
        });
        // Ends without a panic when the test drops `trigger`.
        Box::pin(async move {
            let _done = done;
            assert!(triggered.await.is_err(), "test panic of the actor");
        })
    });
    (actors, make)
}

/// Makes the task of the fake actor `index` of `actors` panic. The returned future ends after
/// the task has ended and the panic was reported.
fn fake_panic(actors: &Actors, index: usize) -> impl Future<Output = ()> + use<> {
    let mut actors = actors.borrow_mut();
    let fake = &mut actors[index];
    let trigger = fake.trigger.take().expect("the actor did not panic before");
    let ended = fake.ended.take().expect("the actor did not panic before");
    async move {
        let _ = trigger.send(());
        // The report is sent in the same poll of the task as the end.
        let _ = ended.await;
    }
}

/// Makes real device actors and counts them.
fn real_actors() -> (Rc<Cell<usize>>, MakeActor) {
    let count = Rc::new(Cell::new(0));
    let counter = count.clone();
    let make: MakeActor = Box::new(move |start: ActorStart, rx| {
        counter.set(counter.get() + 1);
        make_denon(start, rx)
    });
    (count, make)
}

/// The first receiver.
fn receiver() -> DeviceConfig {
    test_cfg()
}

/// A second receiver.
fn other() -> DeviceConfig {
    DeviceConfig {
        id: "SERIAL0000002".into(),
        name: "Den".into(),
        ..test_cfg()
    }
}

/// A driver with a running manager.
struct Running {
    driver: TestDriver,
    reader: Reader,
    /// The handle of the setup flow.
    host: ManagerHost,
    dir: PathBuf,
    /// The stored receivers.
    devices: DeviceStore<DeviceConfig>,
}

impl Running {
    /// Like [`Self::start_hooked`], without a hook.
    async fn start(name: &str, devices: &[&DeviceConfig], start: MakeActor) -> Self {
        Self::start_hooked(name, devices, start, async |_| {}).await
    }

    /// Like [`Self::start_with`], without press-and-hold.
    async fn start_hooked(
        name: &str,
        devices: &[&DeviceConfig],
        start: MakeActor,
        hook: impl AsyncFnOnce(&DeviceStore<DeviceConfig>),
    ) -> Self {
        Self::start_with(name, devices, start, false, hook).await
    }

    /// Writes `devices` to `config.json` in a new directory for `name`, then starts a driver
    /// and a manager that loads the receivers. `press_and_hold` is the switch of the manager.
    /// `hook` runs after the manager loaded the receivers and before it runs. Run it on a
    /// `LocalSet`.
    async fn start_with(
        name: &str,
        devices: &[&DeviceConfig],
        start: MakeActor,
        press_and_hold: bool,
        hook: impl AsyncFnOnce(&DeviceStore<DeviceConfig>),
    ) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "uc-intg-denonmarantz-manager-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let list = serde_json::to_vec(devices).expect("json");
        std::fs::write(dir.join("config.json"), list).expect("config");
        let store = open_devices(&dir).await.expect("open");
        let driver = TestDriver::start().await;
        let manager = Manager::new(
            driver.handle().clone(),
            store.clone(),
            start,
            press_and_hold,
        )
        .await
        .expect("load the receivers");
        hook(&store).await;
        let (host, requests) = host();
        let (reader, reads) = reader();
        tokio::task::spawn_local(manager.run_read(requests, reads));
        Self {
            driver,
            reader,
            host,
            dir,
            devices: store,
        }
    }

    async fn stop(self, remotes: impl IntoIterator<Item = TestRemote>) {
        for remote in remotes {
            remote.close().await;
        }
        self.driver.stop().await.expect("a clean stop");
        let _ = std::fs::remove_dir_all(&self.dir);
    }

    /// The receiver with `key` in memory.
    async fn device(&self, key: &str) -> Option<DeviceConfig> {
        let devices = self.reader.devices().await;
        devices.into_iter().find(|d| d.id == key)
    }

    /// The stored receiver with `key`.
    fn stored(&self, key: &str) -> DeviceConfig {
        self.devices.get(key).expect("stored")
    }
}

async fn request(remote: &mut TestRemote, msg: &str, data: Option<Value>) -> Value {
    let answer = remote.request(msg, data).await.expect("an answer");
    assert_eq!(200, answer["code"], "{answer}");
    answer["msg_data"].clone()
}

/// The entity ids and English names of the available entities, sorted by id.
async fn available(remote: &mut TestRemote) -> Vec<(String, String)> {
    let data = request(remote, "get_available_entities", None).await;
    let mut entities: Vec<(String, String)> = data["available_entities"]
        .as_array()
        .expect("list")
        .iter()
        .map(|e| {
            let id = e["entity_id"].as_str().expect("id").to_owned();
            let name = e["name"]["en"].as_str().expect("name").to_owned();
            (id, name)
        })
        .collect();
    entities.sort_unstable();
    entities
}

/// The ids and English names of the entities of `cfg`, sorted by id.
fn entities_of(cfg: &DeviceConfig) -> Vec<(String, String)> {
    let mut entities: Vec<(String, String)> = EntityKind::all(cfg)
        .map(|kind| (kind.entity_id(cfg.key()), entity_name(&cfg.name, kind)))
        .collect();
    entities.sort_unstable();
    entities
}

/// Send the command `on` to the media player of `key`.
async fn command_on(remote: &mut TestRemote, key: &str) {
    let player = EntityKind::MediaPlayer.entity_id(key);
    let data = json!({ "entity_id": player, "cmd_id": "on" });
    request(remote, "entity_command", Some(data)).await;
}

/// The next message to `rx`.
async fn next(rx: &mut mpsc::UnboundedReceiver<DeviceMsg>) -> DeviceMsg {
    tokio::time::timeout(WAIT_LIMIT, rx.recv())
        .await
        .expect("a message in time")
        .expect("the manager keeps the address")
}

/// Each receiver has the entities of its configuration, and one actor. A subscription connects
/// only the receiver of the subscribed entity.
#[tokio::test]
async fn each_receiver_has_its_entities() {
    local(async {
        let (actors, start) = fake_actors();
        let (a, b) = (receiver(), other());
        let running = Running::start("entities", &[&a, &b], start).await;
        let mut remote = running.driver.remote().await;
        let mut expected = entities_of(&a);
        expected.extend(entities_of(&b));
        expected.sort_unstable();
        assert_eq!(expected, available(&mut remote).await);
        // The list is in the order of the file.
        assert_eq!(*a.id, *actors.borrow()[0].key);
        assert_eq!(2, actors.borrow().len());

        subscribe(&mut remote, &a.id).await;
        until("the connect of the subscribed receiver", || {
            actors.borrow_mut()[0].messages() == ["Connect"]
        })
        .await;
        assert_eq!(Vec::<String>::new(), actors.borrow_mut()[1].messages());
        assert_eq!(2, actors.borrow().len());
        running.stop([remote]).await;
    })
    .await;
}

/// The store counts a new receiver as applied only after its entities are there, so a setup
/// that waits for the store ends with them.
#[tokio::test]
async fn a_new_receiver_is_applied_with_its_entities() {
    local(async {
        let (_actors, start) = fake_actors();
        let (a, b) = (receiver(), other());
        let running = Running::start("settled", &[&a], start).await;
        let mut remote = running.driver.remote().await;
        running
            .devices
            .add_or_update(b.clone())
            .await
            .expect("stored");
        tokio::time::timeout(WAIT_LIMIT, running.devices.settled())
            .await
            .expect("the manager applies the change");
        let mut expected = entities_of(&a);
        expected.extend(entities_of(&b));
        expected.sort_unstable();
        assert_eq!(expected, available(&mut remote).await);
        running.stop([remote]).await;
    })
    .await;
}

/// A receiver with an empty id gets no actor and no entities, also after a change of it.
#[tokio::test]
async fn a_receiver_with_an_empty_id_is_skipped() {
    local(async {
        let (actors, start) = fake_actors();
        let empty = DeviceConfig {
            id: String::new(),
            name: "Empty".into(),
            ..other()
        };
        let a = receiver();
        let running = Running::start("empty-id", &[&empty, &a], start).await;
        assert_eq!(1, actors.borrow().len());
        assert_eq!(*a.id, *actors.borrow()[0].key);
        let mut remote = running.driver.remote().await;
        assert_eq!(entities_of(&a), available(&mut remote).await);

        let changed = running
            .devices
            .update("", |c| c.name = "Still empty".into())
            .await
            .expect("stored");
        assert!(changed);
        assert_eq!(vec![a.clone()], running.reader.devices().await);
        assert_eq!(1, actors.borrow().len());
        assert_eq!(entities_of(&a), available(&mut remote).await);
        running.stop([remote]).await;
    })
    .await;
}

/// A changed receiver keeps its actor: the actor gets the new configuration, and the commands
/// go to it.
#[tokio::test]
async fn an_update_goes_to_the_same_actor() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("update", &[&a], start).await;
        running
            .devices
            .update(&a.id, |c| c.signal_poll_secs = Some(5))
            .await
            .expect("stored");
        until("the new configuration", || {
            actors.borrow_mut()[0].messages() == ["UpdateConfig(AVR)"]
        })
        .await;
        let expected = DeviceConfig {
            signal_poll_secs: Some(5),
            ..a.clone()
        };
        assert_eq!(Some(expected), running.device(&a.id).await);

        let mut remote = running.driver.remote().await;
        command_on(&mut remote, &a.id).await;
        until("the command", || {
            let messages = actors.borrow_mut()[0].messages();
            messages.len() == 1 && messages[0].starts_with("Command(")
        })
        .await;
        assert_eq!(1, actors.borrow().len());
        running.stop([remote]).await;
    })
    .await;
}

/// A change from telnet to HTTP removes the entities that only telnet has, and the change back
/// adds them again.
#[tokio::test]
async fn a_new_connection_mode_changes_the_entities() {
    local(async {
        let (actors, start) = fake_actors();
        let telnet = receiver();
        let http = DeviceConfig {
            use_telnet: false,
            ..telnet.clone()
        };
        assert_ne!(
            entities_of(&telnet),
            entities_of(&http),
            "the test needs a change"
        );
        let running = Running::start("connection-mode", &[&telnet], start).await;
        let mut remote = running.driver.remote().await;
        for cfg in [&http, &telnet] {
            running
                .devices
                .add_or_update(cfg.clone())
                .await
                .expect("stored");
            until_async(
                "the entities of the connection mode",
                async || available(&mut remote).await,
                |entities| *entities == entities_of(cfg),
            )
            .await;
            assert_eq!(
                Some(vec![]),
                running.reader.wrong_entities(&cfg.id, cfg).await
            );
            assert_eq!(vec!["UpdateConfig(AVR)"], actors.borrow_mut()[0].messages());
        }
        running.stop([remote]).await;
    })
    .await;
}

/// A restore with the same id keeps the actor: the actor gets the new configuration. A new
/// name in the backup changes the entity names.
#[tokio::test]
async fn a_restore_keeps_the_actor_and_renames_the_entities() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("restore", &[&a], start).await;
        let mut remote = running.driver.remote().await;
        let renamed = DeviceConfig {
            name: "Bedroom".into(),
            ..a.clone()
        };
        running
            .devices
            .replace(vec![renamed.clone()])
            .await
            .expect("restored");
        until_async(
            "the new names",
            async || available(&mut remote).await,
            |entities| *entities == entities_of(&renamed),
        )
        .await;
        assert_eq!(1, actors.borrow().len());
        assert_eq!(
            vec!["UpdateConfig(Bedroom)"],
            actors.borrow_mut()[0].messages()
        );
        running.stop([remote]).await;
    })
    .await;
}

/// Whether the remote entity and the media player of `key` both have the `press_and_hold`
/// feature.
async fn has_press_and_hold(remote: &mut TestRemote, key: &str) -> bool {
    let data = request(remote, "get_available_entities", None).await;
    let entities = data["available_entities"].as_array().expect("list");
    [EntityKind::Remote, EntityKind::MediaPlayer]
        .into_iter()
        .all(|kind| {
            let id = kind.entity_id(key);
            let entity = entities
                .iter()
                .find(|e| e["entity_id"] == id.as_str())
                .expect("the entity");
            let features = entity["features"].as_array().expect("features");
            features.iter().any(|f| f == "press_and_hold")
        })
}

/// A manager with press-and-hold gives the remote entity and the media player the
/// `press_and_hold` feature when it loads the receiver, and keeps it when a new name defines the
/// entities again.
#[tokio::test]
async fn the_manager_passes_press_and_hold_to_the_entities() {
    local(async {
        let (_actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start_with("press-and-hold", &[&a], start, true, async |_| {}).await;
        let mut remote = running.driver.remote().await;
        assert!(
            has_press_and_hold(&mut remote, &a.id).await,
            "after the load"
        );

        let renamed = DeviceConfig {
            name: "Bedroom".into(),
            ..a.clone()
        };
        running
            .devices
            .add_or_update(renamed.clone())
            .await
            .expect("stored");
        until_async(
            "the new names",
            async || available(&mut remote).await,
            |entities| *entities == entities_of(&renamed),
        )
        .await;
        assert!(
            has_press_and_hold(&mut remote, &a.id).await,
            "after the update"
        );
        running.stop([remote]).await;
    })
    .await;
}

/// A removed receiver that is added again gets a new actor, and the commands go to it. The
/// values that the old actor finds are dropped.
#[tokio::test]
async fn a_receiver_added_again_gets_a_new_actor() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("added-again", &[&a], start).await;
        let mut remote = running.driver.remote().await;
        running.devices.remove(&a.id).await.expect("removed");
        until("the stop of the actor", || {
            actors.borrow_mut()[0].messages() == ["Stop"]
        })
        .await;
        assert_eq!(Vec::<(String, String)>::new(), available(&mut remote).await);

        running
            .devices
            .add_or_update(a.clone())
            .await
            .expect("added");
        // Wait for the actor: the manager starts it after it adds the entities.
        until("the new actor", || actors.borrow().len() == 2).await;
        assert_eq!(entities_of(&a), available(&mut remote).await);
        let moved = DeviceConfig {
            address: "192.0.2.9".into(),
            ..a.clone()
        };
        actors.borrow()[0].found(moved);
        assert_eq!(Some(a.clone()), running.device(&a.id).await);
        assert_eq!(a, running.stored(&a.id));

        command_on(&mut remote, &a.id).await;
        until("the command at the new actor", || {
            let messages = actors.borrow_mut()[1].messages();
            messages.len() == 1 && messages[0].starts_with("Command(")
        })
        .await;
        assert_eq!(Vec::<String>::new(), actors.borrow_mut()[0].messages());
        running.stop([remote]).await;
    })
    .await;
}

/// A removed receiver leaves the library before its actor gets `Stop`: a command handler
/// rarely meets a stopped actor.
#[tokio::test]
async fn a_removed_receiver_leaves_the_library_before_its_actor_stops() {
    local(async {
        // At `Stop`: whether the device was removed from the library.
        let removed: Rc<RefCell<Option<bool>>> = Rc::default();
        let wanted: Rc<RefCell<Option<Wanted>>> = Rc::default();
        let (seen, slot) = (removed.clone(), wanted.clone());
        let start: MakeActor = Box::new(move |start: ActorStart, mut rx| {
            let (seen, slot) = (seen.clone(), slot.clone());
            Box::pin(async move {
                let _sink = start.sink;
                while let Some(msg) = rx.recv().await {
                    if matches!(msg, DeviceMsg::Stop) {
                        // A removed device closes the channel of `Wanted`.
                        let gone = slot.borrow_mut().as_mut().map(|w| {
                            matches!(w.changed().now_or_never(), Some(Err(Error::Stopped)))
                        });
                        *seen.borrow_mut() = gone;
                        break;
                    }
                }
            })
        });
        let a = receiver();
        let running = Running::start("remove-order", &[&a], start).await;
        let key = a.id.clone();
        let read = running
            .reader
            .read(move |m| m.devices.get(key.as_str()).map(|d| d.handle.wanted()));
        *wanted.borrow_mut() = read.await.flatten();
        assert!(wanted.borrow().is_some());

        running.devices.remove(&a.id).await.expect("removed");
        until("the stop of the actor", || removed.borrow().is_some()).await;
        assert_eq!(Some(true), *removed.borrow());
        running.stop([]).await;
    })
    .await;
}

/// The values that the actor found are stored, and change the entities. The own write of the
/// values is no new configuration for the actor.
#[tokio::test]
async fn found_values_are_stored_and_change_the_entities() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("found", &[&a], start).await;
        let mut remote = running.driver.remote().await;
        let found = DeviceConfig {
            address: "192.0.2.9".into(),
            has_tuner: Some(false),
            ..a.clone()
        };
        assert_ne!(
            entities_of(&a),
            entities_of(&found),
            "the test needs a change"
        );
        actors.borrow()[0].found(found.clone());
        until("the stored values", || running.stored(&a.id) == found).await;
        assert_eq!(Some(found.clone()), running.device(&a.id).await);
        assert_eq!(entities_of(&found), available(&mut remote).await);
        assert_eq!(
            Some(vec![]),
            running.reader.wrong_entities(&a.id, &found).await
        );
        assert_eq!(Vec::<String>::new(), actors.borrow_mut()[0].messages());
        running.stop([remote]).await;
    })
    .await;
}

/// Found values go into the stored receiver: the fields that this version does not know stay,
/// also when the found configuration does not have them.
#[tokio::test]
async fn found_values_keep_unknown_fields() {
    local(async {
        let (actors, start) = fake_actors();
        let a = with_unknown(receiver());
        let running = Running::start("found-unknown", &[&a], start).await;
        let found = DeviceConfig {
            address: "192.0.2.9".into(),
            unknown: UnknownFields::default(),
            ..a.clone()
        };
        actors.borrow()[0].found(found);
        until("the stored address", || {
            running.stored(&a.id).address == "192.0.2.9"
        })
        .await;
        assert_eq!(a.unknown, running.stored(&a.id).unknown);
        let in_memory = running.device(&a.id).await.expect("receiver");
        assert_eq!(a.unknown, in_memory.unknown);
        running.stop([]).await;
    })
    .await;
}

/// Found values that fail the check are not used.
#[tokio::test]
async fn found_values_that_fail_the_check_are_dropped() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("bad-found", &[&a], start).await;
        let bad = DeviceConfig {
            address: "a\nb".into(),
            ..a.clone()
        };
        actors.borrow()[0].found(bad);
        assert_eq!(Some(a.clone()), running.device(&a.id).await);
        assert_eq!(a, running.stored(&a.id));
        running.stop([]).await;
    })
    .await;
}

/// Found values that come one after the other are stored, the last ones stay.
#[tokio::test]
async fn the_last_found_values_are_stored() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("found-twice", &[&a], start).await;
        let moved = |address: &str| DeviceConfig {
            address: address.into(),
            ..a.clone()
        };
        actors.borrow()[0].found(moved("192.0.2.1"));
        actors.borrow()[0].found(moved("192.0.2.2"));
        tokio::task::yield_now().await;
        actors.borrow()[0].found(moved("192.0.2.3"));
        until("the last address", || {
            running.stored(&a.id) == moved("192.0.2.3")
        })
        .await;
        assert_eq!(Some(moved("192.0.2.3")), running.device(&a.id).await);
        assert_eq!(moved("192.0.2.3"), running.stored(&a.id));
        assert_eq!(Vec::<String>::new(), actors.borrow_mut()[0].messages());
        running.stop([]).await;
    })
    .await;
}

/// A receiver with a missing source.
fn with_missing() -> DeviceConfig {
    DeviceConfig {
        missing: MissingSources {
            tone_control: true,
            ..MissingSources::default()
        },
        ..receiver()
    }
}

/// A setup that stored another address and host name after the actor found values wins fully,
/// in the store and in memory: of the found values, only the names are stored, not the found
/// address and host name, the receiver values or the missing sources.
#[tokio::test]
async fn a_found_address_does_not_undo_a_setup_address() {
    local(async {
        let (actors, start) = fake_actors();
        let a = with_missing();
        let found = DeviceConfig {
            address: "192.0.2.50".into(),
            host: Some("found.local".into()),
            has_tuner: Some(false),
            tuner_preset_names: vec!["FM 1".into()],
            ..a.clone()
        };
        let setup = DeviceConfig {
            address: "192.0.2.1".into(),
            host: Some("setup.local".into()),
            missing: MissingSources::default(),
            ..a.clone()
        };
        let list = actors.clone();
        let (found_cfg, setup_cfg) = (found.clone(), setup.clone());
        // The setup write and the found values wait for the manager when it starts to run.
        let hook = async move |store: &DeviceStore<DeviceConfig>| {
            store.add_or_update(setup_cfg).await.expect("stored");
            list.borrow()[0].found(found_cfg);
        };
        let running = Running::start_hooked("setup-address", &[&a], start, hook).await;
        let expected = DeviceConfig {
            tuner_preset_names: found.tuner_preset_names.clone(),
            ..setup.clone()
        };
        until("the stored values", || running.stored(&a.id) == expected).await;
        until_async(
            "the values in memory",
            async || running.device(&a.id).await,
            |d| d.as_ref() == Some(&expected),
        )
        .await;
        let configs: Vec<String> = actors.borrow_mut()[0].messages();
        assert_eq!(
            Some("UpdateConfig(AVR)"),
            configs.last().map(String::as_str)
        );
        assert_eq!(expected, running.stored(&a.id));
        running.stop([]).await;
    })
    .await;
}

/// Found values that the actor sent before it got the newest configuration do not undo the
/// address and the missing sources of a setup, in the store and in memory. Their names are
/// stored.
#[tokio::test]
async fn found_values_of_an_older_version_do_not_undo_a_setup() {
    local(async {
        let (actors, start) = fake_actors();
        let a = with_missing();
        let running = Running::start("old-version", &[&a], start).await;
        let setup = DeviceConfig {
            address: "192.0.2.1".into(),
            missing: MissingSources::default(),
            ..a.clone()
        };
        running
            .devices
            .add_or_update(setup.clone())
            .await
            .expect("stored");
        until("the new configuration", || {
            actors.borrow_mut()[0].messages() == ["UpdateConfig(AVR)"]
        })
        .await;
        // Sent by the actor before it got the setup.
        let old = DeviceConfig {
            tuner_preset_names: vec!["FM 1".into()],
            ..a.clone()
        };
        actors.borrow()[0].found_at(0, old);
        let expected = DeviceConfig {
            tuner_preset_names: vec!["FM 1".into()],
            ..setup
        };
        assert_eq!(Some(expected.clone()), running.device(&a.id).await);
        assert_eq!(expected, running.stored(&a.id));
        assert_eq!(Vec::<String>::new(), actors.borrow_mut()[0].messages());
        running.stop([]).await;
    })
    .await;
}

/// A found serial number is not stored when a setup stored other ids after the actor found it.
/// Of the other found values, only the names are stored.
#[tokio::test]
async fn a_found_id_does_not_undo_setup_ids() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let found = DeviceConfig {
            serial: Some("FOUNDSERIAL".into()),
            has_tuner: Some(false),
            tuner_preset_names: vec!["FM 1".into()],
            ..a.clone()
        };
        let setup = DeviceConfig {
            mac: Some("0005CD000002".into()),
            ..a.clone()
        };
        let list = actors.clone();
        let (found_cfg, setup_cfg) = (found, setup.clone());
        // The setup write and the found values wait for the manager when it starts to run.
        let hook = async move |store: &DeviceStore<DeviceConfig>| {
            store.add_or_update(setup_cfg).await.expect("stored");
            list.borrow()[0].found(found_cfg);
        };
        let running = Running::start_hooked("setup-ids", &[&a], start, hook).await;
        let expected = DeviceConfig {
            tuner_preset_names: vec!["FM 1".into()],
            ..setup
        };
        until("the stored values", || running.stored(&a.id) == expected).await;
        until_async(
            "the values in memory",
            async || running.device(&a.id).await,
            |d| d.as_ref() == Some(&expected),
        )
        .await;
        assert_eq!(expected, running.stored(&a.id));
        running.stop([]).await;
    })
    .await;
}

/// A setup that keeps the address and the host name but changes other values wins over found
/// values that the actor sent at its current version before the manager saw the setup: in the
/// store and then in memory. Of the found values, only the names are stored.
#[tokio::test]
async fn found_values_do_not_undo_a_setup_with_the_same_address() {
    local(async {
        let (actors, start) = fake_actors();
        let a = with_missing();
        let found = DeviceConfig {
            tuner_preset_names: vec!["FM 1".into()],
            ..a.clone()
        };
        let setup = DeviceConfig {
            use_telnet: false,
            missing: MissingSources::default(),
            ..a.clone()
        };
        let list = actors.clone();
        let (found_cfg, setup_cfg) = (found, setup.clone());
        // The setup write and the found values wait for the manager when it starts to run. The
        // manager takes the found values first.
        let hook = async move |store: &DeviceStore<DeviceConfig>| {
            store.add_or_update(setup_cfg).await.expect("stored");
            list.borrow()[0].found(found_cfg);
        };
        let running = Running::start_hooked("setup-same-address", &[&a], start, hook).await;
        let expected = DeviceConfig {
            tuner_preset_names: vec!["FM 1".into()],
            ..setup
        };
        until("the stored values", || running.stored(&a.id) == expected).await;
        until_async(
            "the values in memory",
            async || running.device(&a.id).await,
            |d| d.as_ref() == Some(&expected),
        )
        .await;
        assert_eq!(expected, running.stored(&a.id));
        running.stop([]).await;
    })
    .await;
}

/// Found values that the actor sent after it got the newest configuration are taken fully, the
/// address too, in memory and in the store.
#[tokio::test]
async fn found_values_of_the_current_version_are_taken_fully() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("current-version", &[&a], start).await;
        let setup = DeviceConfig {
            signal_poll_secs: Some(5),
            ..a.clone()
        };
        running
            .devices
            .add_or_update(setup.clone())
            .await
            .expect("stored");
        until("the new configuration", || {
            actors.borrow_mut()[0].messages() == ["UpdateConfig(AVR)"]
        })
        .await;
        let found = DeviceConfig {
            address: "192.0.2.9".into(),
            has_tuner: Some(false),
            ..setup
        };
        actors.borrow()[0].found_at(1, found.clone());
        until("the stored values", || running.stored(&a.id) == found).await;
        assert_eq!(Some(found.clone()), running.device(&a.id).await);
        assert_eq!(Vec::<String>::new(), actors.borrow_mut()[0].messages());
        running.stop([]).await;
    })
    .await;
}

/// Found values of an older version with a higher reported quick select change the entities:
/// the receiver gets the quick select entity.
#[tokio::test]
async fn an_older_higher_quick_select_changes_the_entities() {
    local(async {
        let (actors, start) = fake_actors();
        let a = crate::config_store::read_with_quick_selects(receiver(), Some(0));
        let running = Running::start("old-quick-select", &[&a], start).await;
        let a = running.stored(&a.id);
        let mut remote = running.driver.remote().await;
        assert_eq!(entities_of(&a), available(&mut remote).await);
        let setup = DeviceConfig {
            signal_poll_secs: Some(5),
            ..a.clone()
        };
        running
            .devices
            .add_or_update(setup.clone())
            .await
            .expect("stored");
        until("the new configuration", || {
            actors.borrow_mut()[0].messages() == ["UpdateConfig(AVR)"]
        })
        .await;
        // Sent by the actor before it got the setup.
        let mut old = a.clone();
        assert!(old.raise_reported_quick_selects(2));
        actors.borrow()[0].found_at(0, old);
        let mut expected = setup;
        assert!(expected.raise_reported_quick_selects(2));
        assert_ne!(
            entities_of(&a),
            entities_of(&expected),
            "the test needs a change"
        );
        until("the stored values", || running.stored(&a.id) == expected).await;
        assert_eq!(Some(expected.clone()), running.device(&a.id).await);
        assert_eq!(entities_of(&expected), available(&mut remote).await);
        running.stop([remote]).await;
    })
    .await;
}

/// The number of `Updated` changes of the store that `changes` holds, which are then taken.
fn stored_updates(changes: &mut DeviceChanges<DeviceConfig>) -> usize {
    let mut updates = 0;
    while let Some(Some(change)) = changes.next().now_or_never() {
        updates += usize::from(matches!(change, DeviceChange::Updated { .. }));
    }
    updates
}

/// A receiver in telnet mode whose learned values add entities: subwoofer 2 reported, quick
/// select 6 reported on a receiver that lists none, and an answer to the LFE level.
fn learned_receiver() -> DeviceConfig {
    let mut a = crate::config_store::read_with_quick_selects(receiver(), Some(0));
    assert!(a.raise_reported_quick_selects(6));
    assert!(a.raise_reported_subwoofers(2));
    let answered = denon_marantz::QuerySet::EMPTY.with(denon_marantz::Query::LfeLevel);
    assert!(a.add_answered_queries(answered));
    a
}

/// A stored configuration with a lower learned value, for example from a restore, keeps the
/// value of the manager: no entity is removed, the actor gets the learned values, and the store
/// gets them again.
#[tokio::test]
async fn a_store_change_with_lower_learned_values_keeps_them() {
    local(async {
        let (actors, start) = fake_actors();
        let a = learned_receiver();
        let running = Running::start("lower-learned", &[&a], start).await;
        let a = running.stored(&a.id);
        let mut remote = running.driver.remote().await;
        let mut no_subwoofers = a.clone();
        no_subwoofers.reported_subwoofers = None;
        let mut no_quick_selects = a.clone();
        no_quick_selects.edit_info(|info| info.reported_quick_selects = 0);
        let mut no_answers = a.clone();
        no_answers.answered_queries = denon_marantz::QuerySet::EMPTY;
        for (seconds, lower) in (5..).zip([no_subwoofers, no_quick_selects, no_answers]) {
            assert_ne!(
                entities_of(&a),
                entities_of(&lower),
                "the test needs a change"
            );
            // Another setting, so the actor gets a message.
            let restored = DeviceConfig {
                signal_poll_secs: Some(seconds),
                ..lower
            };
            let expected = DeviceConfig {
                signal_poll_secs: Some(seconds),
                ..a.clone()
            };
            running
                .devices
                .replace(vec![restored])
                .await
                .expect("restored");
            until("the stored values", || running.stored(&a.id) == expected).await;
            assert_eq!(Some(expected.clone()), running.device(&a.id).await);
            assert_eq!(entities_of(&a), available(&mut remote).await);
            // One message: the store change of the learned values is not a new configuration.
            assert_eq!(vec![expected], actors.borrow_mut()[0].updates());
        }
        // The same configuration without a learned value changes only the store.
        let mut lower = running.stored(&a.id);
        let expected = lower.clone();
        lower.reported_subwoofers = None;
        running
            .devices
            .replace(vec![lower])
            .await
            .expect("restored");
        until("the stored values", || running.stored(&a.id) == expected).await;
        assert_eq!(Some(expected), running.device(&a.id).await);
        assert_eq!(entities_of(&a), available(&mut remote).await);
        assert_eq!(Vec::<DeviceConfig>::new(), actors.borrow_mut()[0].updates());
        assert_eq!(1, actors.borrow().len());
        running.stop([remote]).await;
    })
    .await;
}

/// A store change with a lower learned value for a receiver without an actor (past the restart
/// limit) starts the receiver with the value of the manager: the new actor and the store get the
/// learned values, and no entity is removed.
#[tokio::test]
async fn a_store_change_with_lower_learned_values_starts_a_receiver_with_them() {
    local(async {
        let (actors, start) = fake_actors();
        let a = learned_receiver();
        let running = Running::start("lower-learned-no-actor", &[&a], start).await;
        let a = running.stored(&a.id);
        let mut remote = running.driver.remote().await;
        past_the_limit(&actors, &running, 0).await;
        // Another setting, so the configurations differ.
        let restored = DeviceConfig {
            reported_subwoofers: None,
            signal_poll_secs: Some(5),
            ..a.clone()
        };
        assert_ne!(
            entities_of(&a),
            entities_of(&restored),
            "the test needs a change"
        );
        let expected = DeviceConfig {
            signal_poll_secs: Some(5),
            ..a.clone()
        };
        running
            .devices
            .replace(vec![restored])
            .await
            .expect("restored");
        until("the stored values", || running.stored(&a.id) == expected).await;
        assert_eq!(Some(expected.clone()), running.device(&a.id).await);
        assert_eq!(RESTARTS + 2, actors.borrow().len(), "one start");
        assert_eq!(expected, actors.borrow()[RESTARTS + 1].cfg);
        // The store change of the learned values is not a new configuration.
        assert_eq!(
            Vec::<DeviceConfig>::new(),
            actors.borrow_mut()[RESTARTS + 1].updates()
        );
        assert_eq!(entities_of(&a), available(&mut remote).await);
        running.stop([remote]).await;
    })
    .await;
}

/// A new configuration that lacks no learned value changes the store once: a second reader of
/// the store changes sees one `Updated`. The test does not show that the manager skips
/// `store_learned`: a store update that changes nothing sends no change.
#[tokio::test]
async fn a_store_change_that_lacks_nothing_is_not_stored_again() {
    local(async {
        let (actors, start) = fake_actors();
        let a = learned_receiver();
        let running = Running::start("lacks-nothing", &[&a], start).await;
        let a = running.stored(&a.id);
        let mut changes = running.devices.changes();
        assert_eq!(0, stored_updates(&mut changes));
        let setup = DeviceConfig {
            signal_poll_secs: Some(5),
            ..a.clone()
        };
        running
            .devices
            .add_or_update(setup.clone())
            .await
            .expect("stored");
        until("the new configuration", || {
            actors.borrow_mut()[0].updates() == [setup.clone()]
        })
        .await;
        // The manager has handled the change.
        assert_eq!(Some(setup.clone()), running.device(&a.id).await);
        assert_eq!(1, stored_updates(&mut changes));
        assert_eq!(setup, running.stored(&a.id));
        running.stop([]).await;
    })
    .await;
}

/// A stored configuration with an older probe result, for example from a restore, keeps the
/// probe result of the manager, and the store gets it again. One with a newer probe result
/// wins and changes the store once.
#[tokio::test]
async fn a_store_change_keeps_the_newer_probe_result() {
    local(async {
        let (actors, start) = fake_actors();
        let without = learned_receiver();
        let mut a = without.clone();
        a.add_probe(ProbeResult::default());
        let running = Running::start("newer-probe", &[&a], start).await;
        let a = running.stored(&a.id);
        assert_eq!(Some(1), a.probe().map(|probe| probe.number));
        // Another setting, so the actor gets a message.
        let restored = DeviceConfig {
            signal_poll_secs: Some(5),
            ..without
        };
        let expected = DeviceConfig {
            signal_poll_secs: Some(5),
            ..a.clone()
        };
        running
            .devices
            .replace(vec![restored])
            .await
            .expect("restored");
        until("the stored probe result", || {
            running.stored(&a.id) == expected
        })
        .await;
        assert_eq!(Some(expected.clone()), running.device(&a.id).await);
        assert_eq!(vec![expected.clone()], actors.borrow_mut()[0].updates());

        let mut changes = running.devices.changes();
        assert_eq!(0, stored_updates(&mut changes));
        let mut newer = expected;
        newer.add_probe(ProbeResult::default());
        assert_eq!(Some(2), newer.probe().map(|probe| probe.number));
        running
            .devices
            .replace(vec![newer.clone()])
            .await
            .expect("restored");
        until("the newer probe result", || {
            actors.borrow_mut()[0].updates() == [newer.clone()]
        })
        .await;
        // The manager has handled the change.
        assert_eq!(Some(newer.clone()), running.device(&a.id).await);
        assert_eq!(1, stored_updates(&mut changes));
        assert_eq!(newer, running.stored(&a.id));
        running.stop([]).await;
    })
    .await;
}

/// A receiver that is removed and added again starts without the learned values of before.
#[tokio::test]
async fn a_removed_receiver_that_is_added_again_has_no_old_learned_values() {
    local(async {
        let (actors, start) = fake_actors();
        let a = learned_receiver();
        let running = Running::start("learned-added-again", &[&a], start).await;
        let mut remote = running.driver.remote().await;
        running.devices.remove(&a.id).await.expect("removed");
        until_async(
            "no entities",
            async || available(&mut remote).await,
            Vec::is_empty,
        )
        .await;
        let mut fresh = receiver();
        fresh.id.clone_from(&a.id);
        assert_eq!(None, fresh.reported_subwoofers);
        running
            .devices
            .add_or_update(fresh.clone())
            .await
            .expect("stored");
        until_async(
            "the new entities",
            async || available(&mut remote).await,
            |entities| *entities == entities_of(&fresh),
        )
        .await;
        assert_ne!(entities_of(&a), entities_of(&fresh));
        assert_eq!(Some(fresh.clone()), running.device(&a.id).await);
        assert_eq!(fresh, running.stored(&a.id));
        assert_eq!(2, actors.borrow().len());
        assert_eq!(fresh, actors.borrow()[1].cfg);
        running.stop([remote]).await;
    })
    .await;
}

/// Found values with a higher reported subwoofer change the entities: the receiver gets the
/// level number of that subwoofer, and the value is stored.
#[tokio::test]
async fn a_found_higher_subwoofer_changes_the_entities() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("found-subwoofer", &[&a], start).await;
        let a = running.stored(&a.id);
        let mut remote = running.driver.remote().await;
        assert_eq!(entities_of(&a), available(&mut remote).await);
        let level =
            EntityKind::Number(crate::entities::NumberKind::Subwoofer2Level).entity_id(a.key());
        let has_level = |entities: &[(String, String)]| entities.iter().any(|(id, _)| *id == level);
        assert!(!has_level(&entities_of(&a)));
        let mut expected = a.clone();
        assert!(expected.raise_reported_subwoofers(2));
        actors.borrow()[0].found_at(0, expected.clone());
        until("the stored values", || running.stored(&a.id) == expected).await;
        assert_eq!(Some(2), running.stored(&a.id).reported_subwoofers);
        assert_eq!(Some(expected.clone()), running.device(&a.id).await);
        let entities = available(&mut remote).await;
        assert!(has_level(&entities), "{entities:?}");
        assert_eq!(entities_of(&expected), entities);
        running.stop([remote]).await;
    })
    .await;
}

/// A probe of the setup goes through the actor of the receiver, and the manager does not wait
/// for its answer. A receiver that is not configured, or an actor without a connection, is
/// `NoLink`.
/// A probe that the actor ends is `NotConnected`.
#[tokio::test]
async fn a_probe_goes_through_the_actor() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("probe", &[&a], start).await;
        assert!(matches!(
            running.host.probe("unknown").await,
            HostProbe::NoLink
        ));
        let mut rx = actors.borrow_mut()[0].take_rx();
        let answers: [fn() -> Option<ProbeAnswer>; 3] = [
            || Some(ProbeAnswer::Probed(Ok(ProbeResult::default()))),
            || Some(ProbeAnswer::NoLink),
            || None,
        ];
        let mut results = Vec::new();
        for answer in answers {
            let host = running.host.clone();
            let key = a.id.clone();
            let probe = tokio::task::spawn_local(async move { host.probe(&key).await });
            let DeviceMsg::ProbeNow(reply) = next(&mut rx).await else {
                panic!("the probe reaches the actor");
            };
            // The manager runs while the probe waits.
            let devices = tokio::time::timeout(WAIT_LIMIT, running.reader.devices()).await;
            assert_eq!(Ok(vec![a.clone()]), devices);
            match answer() {
                Some(answer) => {
                    let _ = reply.send(answer);
                }
                // The actor ends the probe without an answer.
                None => drop(reply),
            }
            results.push(probe.await.expect("the probe ends"));
        }
        assert!(
            matches!(
                results.as_slice(),
                [
                    HostProbe::Probed(Ok(_)),
                    HostProbe::NoLink,
                    HostProbe::Probed(Err(AvrError::NotConnected)),
                ]
            ),
            "{results:?}"
        );
        running.stop([]).await;
    })
    .await;
}

/// The manager of the driver starts real device actors. A removed receiver leaves the library
/// and its actor stops.
#[tokio::test]
async fn a_removed_receiver_stops_its_real_actor() {
    local(async {
        let (made, start) = real_actors();
        let a = receiver();
        let dir = std::env::temp_dir().join(format!(
            "uc-intg-denonmarantz-manager-real-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let store = open_devices(&dir).await.expect("open");
        store.add_or_update(a.clone()).await.expect("stored");
        let driver = TestDriver::start().await;
        let manager = Manager::new(driver.handle().clone(), store.clone(), start, false)
            .await
            .expect("load the receivers");
        let (_host, requests) = host();
        let (reader, reads) = reader();
        tokio::task::spawn_local(manager.run_read(requests, reads));
        assert_eq!(1, made.get());
        let actor = reader.actor(&a.id).await.expect("the receiver");
        assert!(actor.connected());

        store.remove(&a.id).await.expect("removed");
        until("the stop of the actor", || !actor.connected()).await;
        let mut remote = driver.remote().await;
        assert_eq!(Vec::<(String, String)>::new(), available(&mut remote).await);
        remote.close().await;
        driver.stop().await.expect("a clean stop");
        let _ = std::fs::remove_dir_all(&dir);
    })
    .await;
}

/// A library call after the stop of the driver ends the manager. The store keeps the written
/// receivers for the next start.
#[tokio::test]
async fn the_manager_ends_when_the_driver_stops() {
    local(async {
        let (_actors, start) = fake_actors();
        let (a, b) = (receiver(), other());
        let c = DeviceConfig {
            id: "SERIAL0000003".into(),
            name: "Attic".into(),
            ..test_cfg()
        };
        let Running {
            driver,
            reader,
            dir,
            devices,
            ..
        } = Running::start("stopped", &[&a, &b], start).await;
        driver.stop().await.expect("a clean stop");
        // The removal of `b` from the library fails: the manager ends.
        devices
            .replace(vec![a.clone(), c.clone()])
            .await
            .expect("written");
        until_async(
            "the end of the manager",
            async || reader.devices().await.len(),
            |n| *n == 0,
        )
        .await;
        let reopened = open_devices(&dir).await.expect("open");
        let keys: Vec<String> = reopened.all().into_iter().map(|d| d.id).collect();
        assert_eq!(vec![a.id, c.id], keys);
        let _ = std::fs::remove_dir_all(&dir);
    })
    .await;
}

/// [`Manager::run`], as `main` runs it, ends without a panic when a library call fails after
/// the stop of the driver.
#[tokio::test]
async fn the_running_manager_ends_after_the_stop_of_the_driver() {
    local(async {
        let (_actors, start) = fake_actors();
        let a = receiver();
        let dir = std::env::temp_dir().join(format!(
            "uc-intg-denonmarantz-manager-run-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let store = open_devices(&dir).await.expect("open");
        store.add_or_update(a.clone()).await.expect("stored");
        let driver = TestDriver::start().await;
        let manager = Manager::new(driver.handle().clone(), store.clone(), start, false)
            .await
            .expect("load the receivers");
        let (_host, requests) = host();
        let handle = tokio::task::spawn_local(manager.run(requests));
        driver.stop().await.expect("a clean stop");
        // The removal from the library fails: the manager ends.
        store.remove(&a.id).await.expect("removed");
        let ended = tokio::time::timeout(WAIT_LIMIT, handle).await;
        assert!(matches!(ended, Ok(Ok(()))), "{ended:?}");
        let _ = std::fs::remove_dir_all(&dir);
    })
    .await;
}

/// The state of the media player of receiver `key` in the entity states of the library.
async fn player_state(remote: &mut TestRemote, key: &str) -> Value {
    let player = EntityKind::MediaPlayer.entity_id(key);
    let data = request(remote, "get_entity_states", None).await;
    data.as_array()
        .expect("list")
        .iter()
        .find(|e| e["entity_id"] == player)
        .map_or_default(|e| e["attributes"]["state"].clone())
}

/// Subscribe the Remote to the media player of `key`: the receiver is wanted.
async fn subscribe(remote: &mut TestRemote, key: &str) {
    let player = EntityKind::MediaPlayer.entity_id(key);
    crate::test_support::subscribe(remote, &[&player]).await;
}

/// The fake actor `index` connects, and the media player is on.
fn connected_and_on(actors: &Actors, index: usize) {
    let actors = actors.borrow();
    let sink = &actors[index].sink;
    sink.send_event(DeviceEvent::Status {
        status: DeviceStatus::Connected,
        wanted: true,
    });
    let on = crate::entities::media_player::PlayerAttrs {
        state: Some(ucr_integration::entity::MediaPlayerState::On),
        ..Default::default()
    };
    sink.send_event(DeviceEvent::Changes {
        changes: vec![crate::entities::Change::MediaPlayer(Box::new(on))],
        start_pending: false,
        keep_late: false,
    });
}

/// Fake actor 0 of `actors` connects and shows the media player of `a` on to `remote`. Then
/// the Remote asks the driver to disconnect, so no Remote uses the receiver. A Remote in
/// standby does not work here: the library ends the standby at its next request, for example
/// `get_entity_states`, and the receiver is used again.
async fn on_and_unused(
    running: &Running,
    actors: &Actors,
    remote: &mut TestRemote,
    a: &DeviceConfig,
) {
    // The library sends the states of subscribed entities only.
    subscribe(remote, &a.id).await;
    connected_and_on(actors, 0);
    until_async(
        "the state on",
        async || player_state(remote, &a.id).await,
        |s| *s == "ON",
    )
    .await;
    remote
        .send_event("disconnect", None)
        .await
        .expect("send the event");
    let key = a.id.clone();
    until_async(
        "the receiver is not wanted",
        async || {
            let key = key.clone();
            let read = running.reader.read(move |manager| {
                manager
                    .devices
                    .get(key.as_str())
                    .map(|d| d.handle.wanted().get())
            });
            read.await.flatten()
        },
        |wanted| *wanted == Some(false),
    )
    .await;
}

/// A restart of a receiver that no Remote uses shows its connection as `Disconnected`,
/// not `Unreachable`. The fake actors send no state, so the shown state stays `ON`, as
/// `Disconnected` keeps it.
#[tokio::test]
async fn a_restart_of_an_unused_receiver_shows_it_disconnected() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("unused-restart", &[&a], start).await;
        let mut remote = running.driver.remote().await;
        on_and_unused(&running, &actors, &mut remote, &a).await;
        fake_panic(&actors, 0).await;
        // The manager handles the panic before this read.
        running.reader.devices().await;
        assert_eq!(2, actors.borrow().len(), "a restart");
        assert_eq!("ON", player_state(&mut remote, &a.id).await);
        running.stop([remote]).await;
    })
    .await;
}

/// After a restart of a receiver that no Remote uses, the media player is unavailable:
/// the new real actor sends its empty state at its start. The first actor is a fake one that
/// shows the media player on.
#[tokio::test]
async fn an_unused_receiver_is_unavailable_after_a_restart() {
    local(async {
        let (actors, fake) = fake_actors();
        let (made, real) = real_actors();
        let first = Cell::new(true);
        let start: MakeActor = Box::new(move |start, rx| {
            if first.replace(false) {
                fake(start, rx)
            } else {
                real(start, rx)
            }
        });
        let a = receiver();
        let running = Running::start("unused-real-restart", &[&a], start).await;
        let mut remote = running.driver.remote().await;
        on_and_unused(&running, &actors, &mut remote, &a).await;
        fake_panic(&actors, 0).await;
        until("the real actor", || made.get() == 1).await;
        until_async(
            "the unavailable state",
            async || player_state(&mut remote, &a.id).await,
            |s| *s == "UNAVAILABLE",
        )
        .await;
        running.stop([remote]).await;
    })
    .await;
}

/// A setup of a receiver without an actor starts it before its entities change. The restart
/// shows the entities again, as the Remote does not use the receiver: the shown state of an
/// entity that the setup removes comes before its removal. So a command during the change
/// waits in the queue of the new actor.
#[tokio::test]
async fn a_setup_starts_a_receiver_before_its_entities_change() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let changed = DeviceConfig {
            is_dirac_supported: Some(false),
            ..a.clone()
        };
        let removed = EntityKind::all(&a)
            .find(|kind| !kind.has(&changed))
            .expect("the test needs a removed entity");
        let removed = removed.entity_id(a.key());
        let running = Running::start("start-before-sync", &[&a], start).await;
        let mut remote = running.driver.remote().await;
        crate::test_support::subscribe(&mut remote, &[&removed]).await;
        on_and_unused(&running, &actors, &mut remote, &a).await;
        past_the_limit(&actors, &running, 0).await;
        // The receiver is unreachable: the library hides the entities.
        until_async(
            "the hidden entity",
            async || entity_change(&mut remote, &removed).await,
            |state| *state == "UNAVAILABLE",
        )
        .await;
        running
            .devices
            .add_or_update(changed.clone())
            .await
            .expect("stored");
        // The library sends the changes in the order of the calls of the manager.
        let shown = entity_change(&mut remote, &removed).await;
        assert_ne!("UNAVAILABLE", shown);
        until_async(
            "the removal",
            async || running.device(&a.id).await,
            |d| d.as_ref() == Some(&changed),
        )
        .await;
        assert_eq!(entities_of(&changed), available(&mut remote).await);
        running.stop([remote]).await;
    })
    .await;
}

/// The state in the next `entity_change` of entity `id` that has a state.
async fn entity_change(remote: &mut TestRemote, id: &str) -> Value {
    loop {
        let event = remote
            .expect_event("entity_change")
            .await
            .expect("an event");
        let data = &event["msg_data"];
        if data["entity_id"] == id
            && let Some(state) = data["attributes"].get("state")
        {
            return state.clone();
        }
    }
}

/// A panic of the actor restarts the receiver: the old actor gets `Stop`, a new actor starts
/// with a new key instance, and a new link connects it. The entities show the lost connection,
/// and the commands of the Remote reach the new actor. Values that the old actor found are not
/// used.
#[tokio::test]
async fn a_panic_of_the_actor_restarts_the_receiver() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("actor-panic", &[&a], start).await;
        let mut remote = running.driver.remote().await;
        subscribe(&mut remote, &a.id).await;
        until("the connect", || {
            actors.borrow_mut()[0].messages() == ["Connect"]
        })
        .await;
        connected_and_on(&actors, 0);
        until_async(
            "the state on",
            async || player_state(&mut remote, &a.id).await,
            |s| *s == "ON",
        )
        .await;

        fake_panic(&actors, 0).await;
        until("the new actor", || actors.borrow().len() == 2).await;
        assert_eq!(vec!["Stop"], actors.borrow_mut()[0].messages());
        assert!(!Arc::ptr_eq(
            &actors.borrow()[0].key,
            &actors.borrow()[1].key
        ));
        until("the connect of the new actor", || {
            actors.borrow_mut()[1].messages() == ["Connect"]
        })
        .await;
        until_async(
            "the unavailable state",
            async || player_state(&mut remote, &a.id).await,
            |s| *s == "UNAVAILABLE",
        )
        .await;
        command_on(&mut remote, &a.id).await;
        until("the command at the new actor", || {
            let messages = actors.borrow_mut()[1].messages();
            messages.len() == 1 && messages[0].starts_with("Command(")
        })
        .await;

        // The values of the old actor are dropped, the ones of the new actor are taken.
        let found = |address: &str| DeviceConfig {
            address: address.into(),
            ..a.clone()
        };
        actors.borrow()[1].found(found("192.0.2.9"));
        until("the stored address", || {
            running.stored(&a.id).address == "192.0.2.9"
        })
        .await;
        actors.borrow()[0].found(found("192.0.2.8"));
        // The manager handles the values before this read.
        let memory = running.device(&a.id).await.expect("the receiver");
        assert_eq!("192.0.2.9", memory.address);
        running.stop([remote]).await;
    })
    .await;
}

/// A panic of a real actor restarts the receiver. The address that the manager and the
/// handlers hold sends to the new actor.
#[tokio::test]
async fn a_panic_of_a_real_actor_restarts_the_receiver() {
    local(async {
        let (made, start) = real_actors();
        let a = receiver();
        let running = Running::start("real-panic", &[&a], start).await;
        let shared = running.reader.actor(&a.id).await.expect("the receiver");
        shared.do_send(DeviceMsg::Run(Box::new(|_, _| {
            panic!("test panic of the actor")
        })));
        until("the new actor", || made.get() == 2).await;
        shared
            .send(DeviceMsg::Run(Box::new(|_, _| {})))
            .await
            .expect("the new actor answers");
        assert!(shared.connected());
        running.stop([]).await;
    })
    .await;
}

/// A real actor that panics past the restart limit leaves the receiver unreachable: no new
/// actor, a command answers 503 with [`DEVICE_STOPPED`], and a probe is `NoLink`.
#[tokio::test]
async fn a_real_actor_past_the_limit_leaves_the_receiver_unreachable() {
    local(async {
        let (made, start) = real_actors();
        let a = receiver();
        let running = Running::start("real-limit", &[&a], start).await;
        let shared = running.reader.actor(&a.id).await.expect("the receiver");
        let panic = || DeviceMsg::Run(Box::new(|_, _| panic!("test panic of the actor")));
        for count in 1..=RESTARTS {
            shared.do_send(panic());
            until("the new actor", || made.get() == count + 1).await;
        }
        shared.do_send(panic());
        // The queue closes when the task of the actor ends, and the report follows in the same
        // poll: the manager handles the panic before this read.
        until("the end of the actor", || !shared.connected()).await;
        running.reader.devices().await;
        assert_eq!(RESTARTS + 1, made.get(), "no restart");
        let mut remote = running.driver.remote().await;
        let player = EntityKind::MediaPlayer.entity_id(&a.id);
        let data = json!({ "entity_id": player, "cmd_id": "on" });
        let answer = remote.request("entity_command", Some(data)).await;
        let answer = answer.expect("an answer");
        assert_eq!(503, answer["code"], "{answer}");
        assert!(answer.to_string().contains(DEVICE_STOPPED), "{answer}");
        let probe = tokio::time::timeout(WAIT_LIMIT, running.host.probe(&a.id)).await;
        assert!(matches!(probe, Ok(HostProbe::NoLink)), "{probe:?}");
        running.stop([remote]).await;
    })
    .await;
}

/// A panic of the actor is handled before the values that the same actor found: they are
/// neither stored nor kept in memory.
#[tokio::test]
async fn a_panic_comes_before_the_found_values_of_the_actor() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("panic-first", &[&a], start).await;
        let found = DeviceConfig {
            address: "192.0.2.9".into(),
            has_tuner: Some(false),
            ..a.clone()
        };
        let list = actors.clone();
        // Both messages are queued while the manager runs this read, so its next select sees
        // both at once.
        running
            .reader
            .read(move |manager| {
                let fake = &list.borrow()[0];
                fake.found(found);
                let panicked = Panicked {
                    key: fake.key.clone(),
                    part: Part::Actor,
                };
                manager.panics.send(panicked).expect("the manager runs");
            })
            .await
            .expect("the manager runs");
        // The manager handles both before this read.
        assert_eq!(vec![a.clone()], running.reader.devices().await);
        assert_eq!(2, actors.borrow().len(), "a restart");
        assert_eq!(a, running.stored(&a.id));
        running.stop([]).await;
    })
    .await;
}

/// The own address of each actor, also after a restart, sends to the queue that the actor
/// reads, as the shared address does.
#[tokio::test]
async fn the_own_address_of_an_actor_sends_to_its_queue() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("own-address", &[&a], start).await;
        let shared = running.reader.actor(&a.id).await.expect("the receiver");
        for index in 0..2 {
            if index > 0 {
                fake_panic(&actors, index - 1).await;
                until("the new actor", || actors.borrow().len() == index + 1).await;
            }
            let me = actors.borrow()[index]
                .me
                .upgrade()
                .expect("the address is kept");
            me.send(DeviceMsg::Connect).expect("the queue is open");
            shared.do_send(DeviceMsg::Disconnect);
            assert_eq!(
                vec!["Connect", "Disconnect"],
                actors.borrow_mut()[index].messages()
            );
        }
        running.stop([]).await;
    })
    .await;
}

/// A panic of the link also restarts the receiver, and a later panic of the old actor is
/// ignored. After [`RESTARTS`] restarts in [`RESTART_WINDOW`], the next panic leaves the
/// receiver unreachable: no new actor, a command answers 503, and a panic of the stopped actor
/// is ignored. A setup that changes the receiver starts it again, with new restarts.
#[tokio::test]
async fn the_fourth_panic_in_the_window_leaves_the_receiver_unreachable() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("panic-limit", &[&a], start).await;
        let mut remote = running.driver.remote().await;
        subscribe(&mut remote, &a.id).await;
        for index in 0..RESTARTS {
            until("the connect", || {
                actors.borrow_mut()[index].messages() == ["Connect"]
            })
            .await;
            if index == 1 {
                let actors = actors.borrow();
                actors[index].sink.send_event(DeviceEvent::Panic);
            } else {
                fake_panic(&actors, index).await;
            }
            until("the new actor", || actors.borrow().len() == index + 2).await;
            assert_eq!(vec!["Stop"], actors.borrow_mut()[index].messages());
        }
        let last = RESTARTS;
        until("the connect", || {
            actors.borrow_mut()[last].messages() == ["Connect"]
        })
        .await;
        // A late panic of the old actor after the restart for its link is ignored.
        fake_panic(&actors, 1).await;
        // The manager handles the panic before this read.
        running.reader.devices().await;
        assert_eq!(RESTARTS + 1, actors.borrow().len(), "no restart");
        assert_eq!(Vec::<String>::new(), actors.borrow_mut()[last].messages());

        // The last actor connects: the panic after the limit makes the entities unavailable.
        connected_and_on(&actors, last);
        until_async(
            "the state on",
            async || player_state(&mut remote, &a.id).await,
            |s| *s == "ON",
        )
        .await;
        actors.borrow()[last].sink.send_event(DeviceEvent::Panic);
        until("the stop of the last actor", || {
            actors.borrow_mut()[last].messages() == ["Stop"]
        })
        .await;
        assert_eq!(RESTARTS + 1, actors.borrow().len(), "no restart");
        // A panic of the actor at its stop is ignored: no second stop.
        fake_panic(&actors, last).await;
        running.reader.devices().await;
        assert_eq!(Vec::<String>::new(), actors.borrow_mut()[last].messages());
        until_async(
            "the unavailable state",
            async || player_state(&mut remote, &a.id).await,
            |s| *s == "UNAVAILABLE",
        )
        .await;
        // A real actor has ended after the stop.
        actors.borrow_mut()[last].rx.close();
        let player = EntityKind::MediaPlayer.entity_id(&a.id);
        let data = json!({ "entity_id": player, "cmd_id": "on" });
        let answer = remote.request("entity_command", Some(data)).await;
        let answer = answer.expect("an answer");
        assert_eq!(503, answer["code"], "{answer}");
        assert!(answer.to_string().contains(DEVICE_STOPPED), "{answer}");

        let renamed = DeviceConfig {
            name: "Kitchen".into(),
            ..a.clone()
        };
        running
            .devices
            .add_or_update(renamed)
            .await
            .expect("stored");
        until("the started receiver", || {
            actors.borrow().len() == RESTARTS + 2
        })
        .await;
        until("the connect of the started receiver", || {
            actors.borrow_mut()[RESTARTS + 1].messages() == ["Connect"]
        })
        .await;
        command_on(&mut remote, &a.id).await;
        until("the command at the started receiver", || {
            let messages = actors.borrow_mut()[RESTARTS + 1].messages();
            messages.len() == 1 && messages[0].starts_with("Command(")
        })
        .await;
        // The restarts start again.
        fake_panic(&actors, RESTARTS + 1).await;
        until("a restart", || actors.borrow().len() == RESTARTS + 3).await;
        running.stop([remote]).await;
    })
    .await;
}

/// A probe of an unreachable receiver is `NoLink`: the setup opens its own connection. The
/// stopped actor gets no message.
#[tokio::test]
async fn a_probe_of_an_unreachable_receiver_is_no_link() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("unreachable-probe", &[&a], start).await;
        past_the_limit(&actors, &running, 0).await;
        assert_eq!(vec!["Stop"], actors.borrow_mut()[RESTARTS].messages());
        let probe = tokio::time::timeout(WAIT_LIMIT, running.host.probe(&a.id)).await;
        assert!(matches!(probe, Ok(HostProbe::NoLink)), "{probe:?}");
        assert_eq!(
            Vec::<String>::new(),
            actors.borrow_mut()[RESTARTS].messages()
        );
        running.stop([]).await;
    })
    .await;
}

/// Makes the fake actors from `first` on panic until the receiver is past the restart limit.
async fn past_the_limit(actors: &Actors, running: &Running, first: usize) {
    for index in first..=first + RESTARTS {
        fake_panic(actors, index).await;
        running.reader.devices().await;
    }
    assert_eq!(first + RESTARTS + 1, actors.borrow().len(), "no restart");
}

/// A saved setup with the same values starts an unreachable receiver again, with new restarts.
/// A start request for a key that is not configured changes nothing.
#[tokio::test]
async fn an_unchanged_setup_starts_an_unreachable_receiver_again() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("unchanged-setup", &[&a], start).await;
        past_the_limit(&actors, &running, 0).await;
        running.host.start_again("unknown");
        running.host.start_again(&a.id);
        until("the started receiver", || {
            actors.borrow().len() == RESTARTS + 2
        })
        .await;
        assert_eq!(vec![a.clone()], running.reader.devices().await);
        // The restarts start again.
        fake_panic(&actors, RESTARTS + 1).await;
        until("a restart", || actors.borrow().len() == RESTARTS + 3).await;
        running.stop([]).await;
    })
    .await;
}

/// A start request for a receiver with a running actor changes nothing.
#[tokio::test]
async fn a_start_request_for_a_running_receiver_does_nothing() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("running-start-again", &[&a], start).await;
        running.host.start_again(&a.id);
        // The manager handles the request before this read, and still runs.
        assert_eq!(vec![a.clone()], running.reader.devices().await);
        assert_eq!(1, actors.borrow().len(), "no restart");
        assert_eq!(Vec::<String>::new(), actors.borrow_mut()[0].messages());
        running.stop([]).await;
    })
    .await;
}

/// A setup that comes as a start request and as a store change starts an unreachable
/// receiver once, in either order.
#[tokio::test]
async fn a_start_request_and_a_store_change_start_the_receiver_once() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("start-again-once", &[&a], start).await;
        let renamed = DeviceConfig {
            name: "Kitchen".into(),
            ..a.clone()
        };
        // The request first, as the setup sends it. The select takes a request before a read, so
        // the manager handles the request before this read. The test writes the store only
        // after the read: else the select could take the store change first.
        past_the_limit(&actors, &running, 0).await;
        running.host.start_again(&a.id);
        assert_eq!(vec![a.clone()], running.reader.devices().await);
        assert_eq!(RESTARTS + 2, actors.borrow().len(), "the start");
        running
            .devices
            .add_or_update(renamed.clone())
            .await
            .expect("stored");
        until_async(
            "the new name",
            async || running.device(&a.id).await,
            |d| d.as_ref() == Some(&renamed),
        )
        .await;
        assert_eq!(RESTARTS + 2, actors.borrow().len(), "one start");
        let started = RESTARTS + 1;
        assert_eq!(a, actors.borrow()[started].cfg);
        assert_eq!(
            vec!["UpdateConfig(Kitchen)"],
            actors.borrow_mut()[started].messages()
        );

        // The store change first: the manager handled it before the request is sent.
        let first = RESTARTS + 1;
        past_the_limit(&actors, &running, first).await;
        running
            .devices
            .add_or_update(a.clone())
            .await
            .expect("stored");
        until_async(
            "the old name",
            async || running.device(&a.id).await,
            |d| d.as_ref() == Some(&a),
        )
        .await;
        assert_eq!(
            first + RESTARTS + 2,
            actors.borrow().len(),
            "the start by the store change"
        );
        running.host.start_again(&a.id);
        // The manager handles the request before this read, and still runs.
        assert_eq!(vec![a.clone()], running.reader.devices().await);
        assert_eq!(first + RESTARTS + 2, actors.borrow().len(), "one start");
        let started = first + RESTARTS + 1;
        assert_eq!(a, actors.borrow()[started].cfg);
        assert_eq!(
            Vec::<String>::new(),
            actors.borrow_mut()[started].messages()
        );
        running.stop([]).await;
    })
    .await;
}

/// An unreachable receiver can be removed: its entities leave the library.
#[tokio::test]
async fn an_unreachable_receiver_can_be_removed() {
    local(async {
        let (actors, start) = fake_actors();
        let a = receiver();
        let running = Running::start("unreachable-remove", &[&a], start).await;
        past_the_limit(&actors, &running, 0).await;
        assert_eq!(vec!["Stop"], actors.borrow_mut()[RESTARTS].messages());
        running.devices.remove(&a.id).await.expect("removed");
        until_async(
            "the removal",
            async || running.reader.devices().await.len(),
            |n| *n == 0,
        )
        .await;
        let mut remote = running.driver.remote().await;
        assert_eq!(Vec::<(String, String)>::new(), available(&mut remote).await);
        running.stop([remote]).await;
    })
    .await;
}
