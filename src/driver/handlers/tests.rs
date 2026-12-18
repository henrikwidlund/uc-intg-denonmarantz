// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

use super::*;
use crate::config_store::DeviceConfig;
use crate::device::DeviceMsg;
use crate::entities::EntityKind;
use crate::entities::command::DeviceOp;
use crate::entities::media_player::Action;
use crate::entities::number::NumberOp;
use crate::entities::remote::RemoteRun;
use crate::entities::select::SelectOp;
use crate::entities::switch::SwitchOp;
use crate::entities::tests::cfg;
use crate::entities::{SensorKind, media_player, number, remote, select, sensor, switch};
use crate::test_support::{TestDriver, WAIT_LIMIT};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::mpsc;
use ucr_integration::DeviceHandle;
use ucr_integration::entity::NoCommands;
use ucr_integration_testing::RemoteSimulator;

const SELECT: SelectKind = SelectKind::SoundMode;
const SWITCH: SwitchKind = SwitchKind::ToneControl;
const NUMBER: NumberKind = NumberKind::Bass;
const SENSOR: SensorKind = SensorKind::VolumeDb;

/// Adds the entity `kind` of `cfg` to `device`, with the handlers that send to `actor`.
async fn add_entity(
    device: &DeviceHandle,
    cfg: &DeviceConfig,
    kind: EntityKind,
    actor: &DeviceAddr,
) -> Result<(), ucr_integration::Error> {
    let actor = actor.clone();
    match kind {
        EntityKind::MediaPlayer => device
            .add_entity(media_player::entity(cfg), MediaPlayerHandler { actor })
            .await
            .map(drop),
        EntityKind::Remote => device
            .add_entity(remote::entity(cfg), RemoteHandler { actor })
            .await
            .map(drop),
        EntityKind::Select(kind) => device
            .add_entity(select::entity(cfg, kind), SelectHandler { actor, kind })
            .await
            .map(drop),
        EntityKind::Switch(kind) => device
            .add_entity(switch::entity(cfg, kind), SwitchHandler { actor, kind })
            .await
            .map(drop),
        EntityKind::Number(kind) => device
            .add_entity(number::entity(cfg, kind), NumberHandler { actor, kind })
            .await
            .map(drop),
        EntityKind::Sensor(kind) => device
            .add_entity(sensor::entity(cfg, kind), NoCommands)
            .await
            .map(drop),
    }
}

/// A driver with one entity of each kind of the test receiver, with handlers that send to
/// `actor`, and a Remote.
async fn driver(actor: DeviceAddr) -> (TestDriver, RemoteSimulator) {
    let driver = TestDriver::start().await;
    let cfg = cfg(true, true);
    let device = driver
        .handle()
        .add_device(cfg.key())
        .await
        .expect("add the device");
    for kind in [
        EntityKind::MediaPlayer,
        EntityKind::Remote,
        EntityKind::Select(SELECT),
        EntityKind::Switch(SWITCH),
        EntityKind::Number(NUMBER),
        EntityKind::Sensor(SENSOR),
    ] {
        add_entity(&device, &cfg, kind, &actor)
            .await
            .unwrap_or_else(|e| panic!("{kind:?}: {e}"));
    }
    let remote = driver.remote().await;
    (driver, remote)
}

fn id(kind: EntityKind) -> String {
    kind.entity_id(cfg(true, true).key())
}

/// Sends an entity command and returns the answer.
async fn command(
    remote: &mut RemoteSimulator,
    kind: EntityKind,
    cmd_id: &str,
    params: Value,
) -> Value {
    let data = json!({ "entity_id": id(kind), "cmd_id": cmd_id, "params": params });
    remote
        .request("entity_command", Some(data))
        .await
        .expect("an answer")
}

/// The next command of the handlers to the actor. The handlers want no answer: the actor logs
/// the errors.
async fn next(actor: &mut mpsc::UnboundedReceiver<DeviceMsg>) -> Command {
    let msg = tokio::time::timeout(WAIT_LIMIT, actor.recv())
        .await
        .expect("a message in time")
        .expect("the handlers keep the address");
    match msg {
        DeviceMsg::Command(cmd, None) => cmd,
        DeviceMsg::Command(_, Some(_)) => panic!("a command with an answer channel"),
        _ => panic!("not a command"),
    }
}

async fn stop(driver: TestDriver, remote: RemoteSimulator) {
    remote.close().await;
    driver.stop().await.expect("a clean stop");
}

/// A command of each kind is answered OK at once, and reaches the actor as its operation, with
/// its name for the log and without an answer channel. Text for the receiver reaches the actor as
/// it is.
#[tokio::test]
async fn a_command_is_queued_without_an_answer_channel() {
    let (tx, mut actor) = mpsc::unbounded_channel();
    let (driver, mut remote) = driver(DeviceAddr::new(tx)).await;
    let raw = |text: &str| Action::Raw(text.into());
    let run = |actions, repeat, delay| {
        DeviceOp::Run(RemoteRun {
            actions,
            repeat,
            delay: Duration::from_millis(delay),
        })
    };
    let once = |action| DeviceOp::Run(RemoteRun::once(action));
    for (kind, cmd_id, params, name, op) in [
        (
            EntityKind::MediaPlayer,
            "volume",
            json!({ "volume": 40 }),
            "volume",
            once(Action::Volume(40)),
        ),
        (
            EntityKind::MediaPlayer,
            "PWON",
            json!({}),
            "PWON",
            once(raw("PWON")),
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            json!({ "command": "cursor_up", "repeat": 4, "delay": 9_000 }),
            "cursor_up",
            run(vec![Action::CursorUp], 1, 5_000),
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            json!({ "command": "MVUP" }),
            "MVUP",
            run(vec![raw("MVUP")], 1, 0),
        ),
        (
            EntityKind::Remote,
            "send_cmd_sequence",
            json!({ "sequence": ["MVUP", "PWON", "SIGAME"], "delay": 100 }),
            "send_cmd_sequence",
            run(vec![raw("MVUP"), raw("PWON"), raw("SIGAME")], 1, 100),
        ),
        (
            EntityKind::Select(SELECT),
            "select_next",
            json!({}),
            "select_next",
            DeviceOp::Select(SelectOp::Next { cycle: true }),
        ),
        (
            EntityKind::Switch(SWITCH),
            "toggle",
            json!({}),
            "toggle",
            DeviceOp::Switch(SwitchOp::Toggle),
        ),
        (
            EntityKind::Number(NUMBER),
            "increment",
            json!({ "step": 2 }),
            "increment",
            DeviceOp::Number(NumberOp::Increment(Some(2.0))),
        ),
    ] {
        let answer = command(&mut remote, kind, cmd_id, params).await;
        assert_eq!(200, answer["code"], "{cmd_id}: {answer}");
        let cmd = next(&mut actor).await;
        assert_eq!((kind, name), (cmd.kind, cmd.name.as_ref()), "{cmd_id}");
        assert_eq!(format!("{op:?}"), format!("{:?}", cmd.op), "{cmd_id}");
    }
    assert!(actor.try_recv().is_err());
    stop(driver, remote).await;
}

/// A command that the parse or the library refuses does not reach the actor. A refusal that the
/// user can send again is answered OK.
#[tokio::test]
async fn a_refused_command_is_not_sent() {
    let (tx, mut actor) = mpsc::unbounded_channel();
    let (driver, mut remote) = driver(DeviceAddr::new(tx)).await;
    let player = EntityKind::MediaPlayer;
    for (kind, cmd_id, params, code) in [
        // Text that the receiver cannot take, as a simple command (driver).
        (player, "caf\u{e9}", json!({}), 501),
        // A command of the API without a receiver command: `Blocked` (driver).
        (player, "fast_forward", json!({}), 200),
        // A volume above 100 (library).
        (player, "volume", json!({ "volume": 101 }), 400),
        (
            EntityKind::Remote,
            "send_cmd",
            json!({ "command": "remote.on" }),
            400,
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            json!({ "command": "send_cmd" }),
            200,
        ),
        (
            EntityKind::Remote,
            "send_cmd_sequence",
            json!({ "sequence": vec!["back"; 101] }),
            400,
        ),
        // The remote has no press-and-hold feature: the driver answers 501.
        (EntityKind::Remote, "stop_send", json!({}), 501),
        (EntityKind::Select(SELECT), "select_all", json!({}), 501),
        (EntityKind::Sensor(SENSOR), "on", json!({}), 501),
    ] {
        let answer = command(&mut remote, kind, cmd_id, params).await;
        assert_eq!(code, answer["code"], "{cmd_id}: {answer}");
    }
    assert!(actor.try_recv().is_err());
    stop(driver, remote).await;
}

/// A command for an actor that has stopped is answered with `ServiceUnavailable` (503), never
/// OK: the command is dropped with a warning in the log.
#[tokio::test]
async fn a_command_for_a_stopped_actor_is_refused() {
    let (tx, actor) = mpsc::unbounded_channel();
    let addr = DeviceAddr::new(tx);
    let cmd = || Command::api(EntityKind::MediaPlayer, "on", None);
    assert!(queue(&addr, cmd(), "media_player.a").is_ok());
    drop(actor);
    assert!(matches!(
        queue(&addr, cmd(), "media_player.a"),
        Err(CommandError::ServiceUnavailable(_))
    ));

    let (tx, actor) = mpsc::unbounded_channel();
    let (driver, mut remote) = driver(DeviceAddr::new(tx)).await;
    drop(actor);
    let answer = command(&mut remote, EntityKind::MediaPlayer, "on", json!({})).await;
    assert_eq!(503, answer["code"], "{answer}");
    stop(driver, remote).await;
}

/// The library accepts every typed entity of a receiver with telnet and of one with HTTP, of both
/// brands, and offers each one.
#[tokio::test]
async fn the_library_accepts_the_typed_entities() {
    let marantz = DeviceConfig {
        is_denon: false,
        ..cfg(true, false)
    };
    for cfg in [cfg(true, true), cfg(false, true), marantz] {
        let (tx, _actor) = mpsc::unbounded_channel();
        let actor = DeviceAddr::new(tx);
        let driver = TestDriver::start().await;
        let device = driver
            .handle()
            .add_device(cfg.key())
            .await
            .expect("add the device");
        let kinds: Vec<EntityKind> = EntityKind::all(&cfg).collect();
        for kind in &kinds {
            add_entity(&device, &cfg, *kind, &actor)
                .await
                .unwrap_or_else(|e| panic!("{kind:?} is refused: {e}"));
        }
        let mut remote = driver.remote().await;
        let answer = remote
            .request("get_available_entities", None)
            .await
            .expect("an answer");
        assert_eq!(200, answer["code"], "{answer}");
        let available = answer["msg_data"]["available_entities"]
            .as_array()
            .expect("available entities");
        assert_eq!(kinds.len(), available.len());
        for kind in kinds {
            let id = kind.entity_id(cfg.key());
            assert!(
                available.iter().any(|e| e["entity_id"] == id.as_str()),
                "{id}"
            );
        }
        stop(driver, remote).await;
    }
}
