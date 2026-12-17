// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

use super::*;
use crate::config_store::{ProbeResult, open_devices};
use crate::device::DeviceEvent;
use crate::entities::{EntityKind, entity_name};
use crate::setup::host::{ManagerHost, host};
use crate::test_support::{TestDriver, WAIT_LIMIT, local, test_cfg, until, until_async};
use denon_marantz::MissingSources;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use ucr_integration::Wanted;
use ucr_integration_testing::RemoteSimulator;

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
}

/// A fake actor that the manager started.
struct Started {
    key: Arc<str>,
    rx: mpsc::UnboundedReceiver<DeviceMsg>,
    sink: EventSink,
}

impl Started {
    /// The names of the queued messages.
    fn messages(&mut self) -> Vec<String> {
        std::iter::from_fn(|| self.rx.try_recv().ok())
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
        self.sink.do_send(DeviceEvent::Config {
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

/// Starts fake actors and keeps them in the returned list.
fn fake_actors() -> (Actors, StartActor) {
    let actors = Actors::default();
    let list = actors.clone();
    let start: StartActor = Box::new(move |start: ActorStart| {
        let (tx, rx) = mpsc::unbounded_channel();
        list.borrow_mut().push(Started {
            key: start.key,
            rx,
            sink: start.sink,
        });
        DeviceAddr::new(tx)
    });
    (actors, start)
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
    async fn start(name: &str, devices: &[&DeviceConfig], start: StartActor) -> Self {
        Self::start_hooked(name, devices, start, async |_| {}).await
    }

    /// Writes `devices` to `config.json` in a new directory for `name`, then starts a driver
    /// and a manager that loads the receivers. `hook` runs after the manager loaded the
    /// receivers and before it runs. Run it on a `LocalSet`.
    async fn start_hooked(
        name: &str,
        devices: &[&DeviceConfig],
        start: StartActor,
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
        let manager = Manager::new(driver.handle().clone(), store.clone(), start)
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

    async fn stop(self, remotes: impl IntoIterator<Item = RemoteSimulator>) {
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

async fn request(remote: &mut RemoteSimulator, msg: &str, data: Option<Value>) -> Value {
    let answer = remote.request(msg, data).await.expect("an answer");
    assert_eq!(200, answer["code"], "{answer}");
    answer["msg_data"].clone()
}

/// The entity ids and English names of the available entities, sorted by id.
async fn available(remote: &mut RemoteSimulator) -> Vec<(String, String)> {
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
async fn command_on(remote: &mut RemoteSimulator, key: &str) {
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

        let player = EntityKind::MediaPlayer.entity_id(&a.id);
        let data = json!({ "entity_ids": [player] });
        request(&mut remote, "subscribe_events", Some(data)).await;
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
        // Wait for the entities: the manager starts the actor before it adds them.
        until_async(
            "the entities of the added receiver",
            async || available(&mut remote).await,
            |entities| *entities == entities_of(&a),
        )
        .await;
        assert_eq!(2, actors.borrow().len());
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
        let start: StartActor = Box::new(move |start: ActorStart| {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let (seen, slot) = (seen.clone(), slot.clone());
            tokio::task::spawn_local(async move {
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
            });
            DeviceAddr::new(tx)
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

/// Found values that cannot be read again are not used.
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

/// A probe of the setup goes through the actor of the receiver, and the manager does not wait
/// for its answer. A receiver without an actor, or an actor without a connection, is `NoLink`.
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
        let started: Rc<RefCell<Vec<DeviceAddr>>> = Rc::default();
        let list = started.clone();
        let start: StartActor = Box::new(move |start: ActorStart| {
            let addr = start_denon(start);
            list.borrow_mut().push(addr.clone());
            addr
        });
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
        let manager = Manager::new(driver.handle().clone(), store.clone(), start)
            .await
            .expect("load the receivers");
        let (_host, requests) = host();
        tokio::task::spawn_local(manager.run(requests));
        let actor = started.borrow()[0].clone();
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
