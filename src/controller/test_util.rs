// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Test helpers: a controller with a new configuration folder, and Remotes that keep the
//! messages they get.

use crate::config_store::DriverSettings;
use crate::configuration::{HeartbeatSettings, Settings};
use crate::controller::{Controller, NewR2Session, R2RequestMsg, SendWsMessage};
use crate::device::DenonActor;
use crate::errors::ServiceError;
use actix::{Actor, Addr, Context, Handler, Message};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use uc_api::intg::ws::R2Request;
use uc_api::ws::WsMessage;

/// Keeps all messages sent to a Remote, as JSON.
struct Remote(Arc<Mutex<Vec<Value>>>);

impl Actor for Remote {
    type Context = Context<Self>;
}

impl Handler<SendWsMessage> for Remote {
    type Result = ();
    fn handle(&mut self, msg: SendWsMessage, _: &mut Context<Self>) {
        let value = match msg {
            SendWsMessage::Msg(m) => serde_json::to_value(m).expect("json"),
            SendWsMessage::Text(t) => serde_json::from_str(&t).expect("json"),
        };
        self.0.lock().expect("lock").push(value);
    }
}

/// Does nothing. The answer comes after all messages that were queued before it.
#[derive(Message)]
#[rtype(result = "()")]
struct Probe;

impl Handler<Probe> for Remote {
    type Result = ();
    fn handle(&mut self, _: Probe, _: &mut Context<Self>) {}
}

impl Handler<Probe> for Controller {
    type Result = ();
    fn handle(&mut self, _: Probe, _: &mut Context<Self>) {}
}

/// The actor of the receiver with this device key.
#[derive(Message)]
#[rtype(result = "Option<Addr<DenonActor>>")]
pub(crate) struct DeviceAddr(pub &'static str);

impl Handler<DeviceAddr> for Controller {
    type Result = Option<Addr<DenonActor>>;
    fn handle(&mut self, msg: DeviceAddr, _: &mut Context<Self>) -> Self::Result {
        self.devices.get(msg.0).map(|d| d.addr.clone())
    }
}

/// The `Arc` key that the controller holds for this device key. Device events must use the same
/// `Arc`, or they are dropped.
#[derive(Message)]
#[rtype(result = "Option<Arc<str>>")]
pub(crate) struct DeviceKey(pub &'static str);

impl Handler<DeviceKey> for Controller {
    type Result = Option<Arc<str>>;
    fn handle(&mut self, msg: DeviceKey, _: &mut Context<Self>) -> Self::Result {
        self.devices
            .get_key_value(msg.0)
            .map(|(k, _)| Arc::clone(k))
    }
}

/// The number of entity ids in the subscription list of a Remote. `subscribe_all` is not counted.
#[derive(Message)]
#[rtype(result = "usize")]
pub(crate) struct Subscribed(pub &'static str);

impl Handler<Subscribed> for Controller {
    type Result = usize;
    fn handle(&mut self, msg: Subscribed, _: &mut Context<Self>) -> usize {
        self.sessions
            .get(msg.0)
            .map_or(0, |s| s.subscribed_entities.len())
    }
}

/// True if the Remote subscribed all entities, also the entities that come later.
#[derive(Message)]
#[rtype(result = "bool")]
pub(crate) struct SubscribesAll(pub &'static str);

impl Handler<SubscribesAll> for Controller {
    type Result = bool;
    fn handle(&mut self, msg: SubscribesAll, _: &mut Context<Self>) -> bool {
        self.sessions.get(msg.0).is_some_and(|s| s.subscribe_all)
    }
}

/// The number of Remote sessions of the controller.
#[derive(Message)]
#[rtype(result = "usize")]
pub(crate) struct SessionCount;

impl Handler<SessionCount> for Controller {
    type Result = usize;
    fn handle(&mut self, _: SessionCount, _: &mut Context<Self>) -> usize {
        self.sessions.len()
    }
}

/// The number of entities in the state cache of the controller. Has no side effect.
#[derive(Message)]
#[rtype(result = "usize")]
pub(crate) struct CachedEntities;

impl Handler<CachedEntities> for Controller {
    type Result = usize;
    fn handle(&mut self, _: CachedEntities, _: &mut Context<Self>) -> usize {
        self.entities.len()
    }
}

/// Wait until the state cache of the controller has at least `count` entities.
pub(crate) async fn until_cached(controller: &Addr<Controller>, count: usize) {
    crate::test_support::until_async(
        &format!("{count} cached entities"),
        || async { controller.send(CachedEntities).await.expect("send") },
        |cached| *cached >= count,
    )
    .await;
}

/// Answers when the store has done all queued file writes.
#[derive(Message)]
#[rtype(result = "()")]
pub(crate) struct FlushStore;

impl Handler<FlushStore> for Controller {
    type Result = ();
    fn handle(&mut self, _: FlushStore, _: &mut Context<Self>) {
        self.store.flush();
    }
}

/// Wait until the actor has stopped, then until the store has done all queued file writes.
pub(crate) async fn wait_stopped(controller: &Addr<Controller>, actor: &Addr<DenonActor>) {
    crate::test_support::until("the actor to stop", || !actor.connected()).await;
    controller.send(FlushStore).await.expect("send");
}

/// A connected test Remote. Keeps every message it gets.
pub(crate) struct TestRemote {
    id: Arc<str>,
    messages: Arc<Mutex<Vec<Value>>>,
    addr: Addr<Remote>,
}

impl TestRemote {
    /// The `msg_data` of the messages with this `msg` name, in the order they came.
    pub(crate) fn filter(&self, msg: &str) -> Vec<Value> {
        self.messages
            .lock()
            .expect("lock")
            .iter()
            .filter(|m| m["msg"] == msg)
            .map(|m| m["msg_data"].clone())
            .collect()
    }

    /// The `msg_data` of the last message with this `msg` name. `Null` if there is none.
    pub(crate) fn last(&self, msg: &str) -> Value {
        self.messages
            .lock()
            .expect("lock")
            .iter()
            .rev()
            .find(|m| m["msg"] == msg)
            .map_or(Value::Null, |m| m["msg_data"].clone())
    }

    /// The index of the first message for which `f` is true.
    pub(crate) fn position(&self, f: impl Fn(&Value) -> bool) -> Option<usize> {
        self.messages.lock().expect("lock").iter().position(f)
    }

    /// Forget the messages received so far.
    pub(crate) fn clear(&self) {
        self.messages.lock().expect("lock").clear();
    }
}

/// The configuration folder of a test.
pub(crate) fn test_dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "uc-intg-denonmarantz-{name}-{}",
        std::process::id()
    ))
}

/// The configuration folder of a test. The folder is removed when this is dropped.
pub(crate) struct TestDir(PathBuf);

impl TestDir {
    /// The folder of the test `name`, see [`test_dir`]. It is not created.
    pub(crate) fn new(name: &str) -> Self {
        Self(test_dir(name))
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The controller of a test. It removes its configuration folder when it is dropped.
pub(crate) struct TestController {
    addr: Addr<Controller>,
    _dir: TestDir,
}

impl std::ops::Deref for TestController {
    type Target = Addr<Controller>;

    fn deref(&self) -> &Self::Target {
        &self.addr
    }
}

/// A controller with a new configuration folder, see [`test_dir`]. `config` is written to
/// `config.json`.
pub(crate) fn controller(name: &str, config: Option<&str>) -> TestController {
    let dir = TestDir::new(name);
    let _ = std::fs::remove_dir_all(dir.path());
    std::fs::create_dir_all(dir.path()).expect("dir");
    if let Some(config) = config {
        std::fs::write(dir.path().join("config.json"), config).expect("config");
    }
    let settings = Settings {
        interface: "127.0.0.1".into(),
        http_port: 0,
        config_home: dir.path().to_path_buf(),
        heartbeat: HeartbeatSettings::default(),
    };
    let metadata = serde_json::from_value(json!({})).expect("metadata");
    let addr = Controller::new(settings, DriverSettings::default(), metadata).start();
    TestController { addr, _dir: dir }
}

/// Read `config.json` of the test `name`.
pub(crate) fn config_file(name: &str) -> Value {
    let text = std::fs::read_to_string(test_dir(name).join("config.json")).expect("config.json");
    serde_json::from_str(&text).expect("json")
}

/// A receiver at the loopback address, see [`use_closed_port`].
pub(crate) const LOOPBACK_CONFIG: &str = r#"[{"id": "LOOP0000001", "name": "AVR", "address": "127.0.0.1", "use_telnet": true, "is_denon": true}]"#;

/// The device key of [`LOOPBACK_CONFIG`].
pub(crate) const LOOPBACK_KEY: &str = "LOOP0000001";

/// The receivers and the setup on this thread connect to port 1 of the loopback address for HTTP
/// and telnet, whatever the configured address. Nothing listens there, so a connect fails. On
/// Linux and macOS it fails at once; on Windows a refused connect is tried again, so it fails
/// with a timeout after the connect time limit. The search finds nothing. The connect of an
/// actor tries a refused connect again until `NETWORK_RETRY_TIMEOUT`, so it ends later on Linux
/// and macOS than on Windows.
pub(crate) fn use_closed_port() {
    let setup: crate::device::discovery::TestBuilder = std::rc::Rc::new(|_, _| {
        crate::test_support::test_builder(1, 1, denon_marantz::Avr::builder("127.0.0.1"))
    });
    crate::device::discovery::TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    crate::device::discovery::TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
}

/// Connect a Remote with the session id `id`.
pub(crate) async fn connect(controller: &Addr<Controller>, id: &str) -> TestRemote {
    let messages = Arc::default();
    let addr = Remote(Arc::clone(&messages)).start();
    controller
        .send(NewR2Session {
            addr: addr.clone().recipient(),
            id: id.into(),
        })
        .await
        .expect("send");
    TestRemote {
        id: id.into(),
        messages,
        addr,
    }
}

/// Wait until the controller handled all queued messages, and then until the Remotes handled
/// all messages from the controller. Timers and spawned tasks are not waited for.
pub(crate) async fn settle(controller: &Addr<Controller>, remotes: &[&TestRemote]) {
    controller.send(Probe).await.expect("send");
    for remote in remotes {
        remote.addr.send(Probe).await.expect("send");
    }
}

/// Send a request of the Remote `ws_id` and give its response. `None` if the controller sent
/// the response to the Remote.
pub(crate) async fn request(
    controller: &Addr<Controller>,
    ws_id: &str,
    request: R2Request,
    msg_data: Option<Value>,
) -> Result<Option<WsMessage>, ServiceError> {
    let msg = R2RequestMsg {
        ws_id: ws_id.into(),
        req_id: 1,
        request,
        msg_data,
    };
    let text = controller.send(msg).await.expect("send")?;
    Ok(text.map(|text| serde_json::from_str(&text).expect("json")))
}

/// The `msg_data` of the `get_available_entities` answer that `remote` gets.
pub(crate) async fn available_entities(
    controller: &Addr<Controller>,
    remote: &TestRemote,
    filter: Option<Value>,
) -> Value {
    let ws_id = remote.id.as_ref();
    let response = request(controller, ws_id, R2Request::GetAvailableEntities, filter)
        .await
        .expect("ok");
    assert!(response.is_none(), "the controller sends the answer");
    settle(controller, &[remote]).await;
    remote.last("available_entities")
}

/// The ids of the available entities, in the order of the `get_available_entities` answer. Has
/// no side effect.
#[derive(Message)]
#[rtype(result = "Vec<String>")]
pub(crate) struct AvailableEntityIds;

impl Handler<AvailableEntityIds> for Controller {
    type Result = actix::MessageResult<AvailableEntityIds>;
    fn handle(&mut self, _: AvailableEntityIds, _: &mut Context<Self>) -> Self::Result {
        let entities = self.available_entities(None);
        actix::MessageResult(entities.into_iter().map(|e| e.entity_id).collect())
    }
}

/// The entity ids in the `get_entity_states` answer that `remote` gets. The answer can wait for
/// a connect, see `Controller::hold_states`.
pub(crate) async fn entity_states(
    controller: &Addr<Controller>,
    remote: &TestRemote,
) -> Vec<String> {
    let ws_id = remote.id.as_ref();
    let before = remote.filter("entity_states").len();
    let response = request(controller, ws_id, R2Request::GetEntityStates, None)
        .await
        .expect("ok");
    assert!(response.is_none(), "the controller sends the answer");
    crate::test_support::until("the entity states", || {
        remote.filter("entity_states").len() > before
    })
    .await;
    settle(controller, &[remote]).await;
    remote
        .last("entity_states")
        .as_array()
        .expect("list")
        .iter()
        .filter_map(|e| e["entity_id"].as_str().map(str::to_owned))
        .collect()
}
