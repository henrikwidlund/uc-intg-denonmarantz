// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

use super::*;
use crate::device::{DEVICE_STOPPED, DeviceMsg};
use crate::driver::entity_set::add_entities;
use crate::entities::EntityKind;
use crate::entities::command::DeviceOp;
use crate::entities::media_player::Action;
use crate::entities::number::NumberOp;
use crate::entities::remote::RemoteRun;
use crate::entities::select::SelectOp;
use crate::entities::switch::SwitchOp;
use crate::entities::tests::cfg;
use crate::entities::{SensorKind, remote};
use crate::test_support::{TestDriver, WAIT_LIMIT, subscribe};
use denon_marantz::heos::RepeatMode;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::mpsc;
use ucr_integration::DeviceConnection;
use ucr_integration_testing::TestRemote;

const SELECT: SelectKind = SelectKind::SoundMode;
const SWITCH: SwitchKind = SwitchKind::ToneControl;
const NUMBER: NumberKind = NumberKind::Bass;
const SENSOR: SensorKind = SensorKind::VolumeDb;

/// A driver with the entities of the test receiver, with handlers that send to `actor`, and a
/// Remote. The remote entity and the media player have no press-and-hold feature.
async fn driver(actor: DeviceAddr) -> (TestDriver, TestRemote) {
    driver_with(actor, false).await
}

/// [`driver`], with a remote entity and a media player that have press-and-hold if
/// `press_and_hold` is set.
async fn driver_with(actor: DeviceAddr, press_and_hold: bool) -> (TestDriver, TestRemote) {
    let driver = TestDriver::start().await;
    let cfg = cfg(true, true);
    let device = driver
        .handle()
        .add_device(cfg.key())
        .await
        .expect("add the device");
    add_entities(&device, &cfg, &actor, press_and_hold)
        .await
        .expect("add the entities");
    let remote = driver.remote().await;
    (driver, remote)
}

fn id(kind: EntityKind) -> String {
    kind.entity_id(cfg(true, true).key())
}

/// Sends an entity command and returns the answer.
async fn command(remote: &mut TestRemote, kind: EntityKind, cmd_id: &str, params: Value) -> Value {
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

async fn stop(driver: TestDriver, remote: TestRemote) {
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
            hold_pace: None,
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
        // A command id that the library refuses for a media player (library).
        (player, "stop_send", json!({}), 501),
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

/// A `repeat` or `shuffle` command for a media player that does not list the feature is answered
/// OK and reaches the actor: the library does not refuse it, and the actor decides what it does.
#[tokio::test]
async fn a_repeat_command_while_not_listed_is_answered_ok() {
    let (tx, mut actor) = mpsc::unbounded_channel();
    let (driver, mut remote) = driver(DeviceAddr::new(tx)).await;
    let player = EntityKind::MediaPlayer;
    let answer = remote
        .request("get_available_entities", None)
        .await
        .expect("an answer");
    assert_eq!(200, answer["code"], "{answer}");
    let entities = &answer["msg_data"]["available_entities"];
    let entity = entities
        .as_array()
        .expect("list")
        .iter()
        .find(|e| e["entity_id"] == id(player).as_str())
        .expect("the media player");
    let features = entity["features"].as_array().expect("features");
    for feature in ["repeat", "shuffle"] {
        assert!(!features.iter().any(|f| f == feature), "{entity}");
    }

    for (cmd_id, params, action) in [
        (
            "repeat",
            json!({ "repeat": "ALL" }),
            Action::Repeat(RepeatMode::OnAll),
        ),
        ("shuffle", json!({ "shuffle": true }), Action::Shuffle(true)),
    ] {
        let answer = command(&mut remote, player, cmd_id, params).await;
        assert_eq!(200, answer["code"], "{cmd_id}: {answer}");
        let cmd = next(&mut actor).await;
        assert_eq!((player, cmd_id), (cmd.kind, cmd.name.as_ref()));
        let op = DeviceOp::Run(RemoteRun::once(action));
        assert_eq!(format!("{op:?}"), format!("{:?}", cmd.op), "{cmd_id}");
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
    // A gate without a release, of a device that no Remote uses.
    let idle = TestDriver::start().await;
    let device = idle
        .handle()
        .add_device("gate")
        .await
        .expect("add the device");
    let gate = ReleaseGate::new(device.wanted());
    let cmd = || Command::api(EntityKind::MediaPlayer, "on", None);
    assert!(queue(&addr, &gate, cmd(), "media_player.a").is_ok());
    drop(actor);
    assert!(matches!(
        queue(&addr, &gate, cmd(), "media_player.a"),
        Err(CommandError::ServiceUnavailable(_))
    ));
    idle.stop().await.expect("a clean stop");

    let (tx, actor) = mpsc::unbounded_channel();
    let (driver, mut remote) = driver(DeviceAddr::new(tx)).await;
    drop(actor);
    let answer = command(&mut remote, EntityKind::MediaPlayer, "on", json!({})).await;
    assert_eq!(503, answer["code"], "{answer}");
    assert!(answer.to_string().contains(DEVICE_STOPPED), "{answer}");
    stop(driver, remote).await;
}

/// A command that wakes a Remote while its receiver is not connected reaches the actor at once:
/// the library does not hold it, the actor waits for the connection itself. No link runs here,
/// so the handler is the first to find the standby with its end: it sends `StandbyEnded` before
/// the command.
#[tokio::test]
async fn a_command_that_wakes_the_remote_is_not_held_by_the_library() {
    let (tx, mut actor) = mpsc::unbounded_channel();
    let driver = TestDriver::start().await;
    let cfg = cfg(true, true);
    let device = driver
        .handle()
        .add_device(cfg.key())
        .await
        .expect("add the device");
    add_entities(&device, &cfg, &DeviceAddr::new(tx), false)
        .await
        .expect("add the entities");
    let mut remote = driver.remote().await;
    subscribe(&mut remote, &[&id(EntityKind::MediaPlayer)]).await;
    let set = |connection| device.set_connection(connection);
    set(DeviceConnection::Connected).await.expect("connected");
    remote
        .send_event("enter_standby", None)
        .await
        .expect("send the event");
    set(DeviceConnection::Disconnected)
        .await
        .expect("disconnected");

    let start = std::time::Instant::now();
    let data = json!({ "entity_id": id(EntityKind::MediaPlayer), "cmd_id": "on" });
    let request = remote
        .send_request("entity_command", Some(data))
        .await
        .expect("send the command");
    let first = tokio::time::timeout(WAIT_LIMIT, actor.recv())
        .await
        .expect("a message in time");
    assert!(matches!(first, Some(DeviceMsg::StandbyEnded)));
    assert_eq!("on", next(&mut actor).await.name);
    let answer = remote.expect_response(request).await.expect("an answer");
    assert_eq!(200, answer["code"], "{answer}");
    // The default wait of the library is 1.5 s.
    assert!(
        start.elapsed() < Duration::from_millis(1000),
        "{:?}",
        start.elapsed()
    );
    stop(driver, remote).await;
}

/// The request of a held button, as the Remote sends it.
fn held(command: &str) -> Value {
    json!({ "command": command, "repeat": 4, "press": true })
}

/// The commands that reach the actor until it is quiet for a short time.
async fn drain(actor: &mut mpsc::UnboundedReceiver<DeviceMsg>) -> Vec<Command> {
    let mut got = Vec::new();
    // Own limit: the quiet time that ends the list. Longer than the 500 ms after which the
    // library ends a hold itself (its default hold timeout).
    while let Ok(Some(msg)) = tokio::time::timeout(Duration::from_millis(700), actor.recv()).await {
        match msg {
            DeviceMsg::Command(cmd, None) => got.push(cmd),
            _ => panic!("not a command without an answer channel"),
        }
    }
    got
}

/// Without press-and-hold, the request of a held button is a tap, and `stop_send` is not
/// supported and does not reach the actor.
#[tokio::test]
async fn without_press_and_hold_a_held_button_is_a_tap() {
    let (tx, mut actor) = mpsc::unbounded_channel();
    let (driver, mut remote) = driver(DeviceAddr::new(tx)).await;
    for _ in 0..2 {
        let answer = command(
            &mut remote,
            EntityKind::Remote,
            "send_cmd",
            held("volume_up"),
        )
        .await;
        assert_eq!(200, answer["code"], "{answer}");
        let cmd = next(&mut actor).await;
        assert_eq!("volume_up", cmd.name);
        let once = DeviceOp::Run(RemoteRun::once(Action::VolumeUp));
        assert_eq!(format!("{once:?}"), format!("{:?}", cmd.op));
    }
    let answer = command(&mut remote, EntityKind::Remote, "stop_send", json!({})).await;
    assert_eq!(501, answer["code"], "{answer}");
    assert!(drain(&mut actor).await.is_empty());
    // The media player.
    let player = EntityKind::MediaPlayer;
    for _ in 0..2 {
        let answer = command(&mut remote, player, "volume_up", json!({ "press": true })).await;
        assert_eq!(200, answer["code"], "{answer}");
        let cmd = next(&mut actor).await;
        assert_eq!((player, "volume_up"), (cmd.kind, cmd.name.as_ref()));
        let once = DeviceOp::Run(RemoteRun::once(Action::VolumeUp));
        assert_eq!(format!("{once:?}"), format!("{:?}", cmd.op));
    }
    let answer = command(&mut remote, player, "stop_send", json!({})).await;
    assert_eq!(501, answer["code"], "{answer}");
    assert!(drain(&mut actor).await.is_empty());
    stop(driver, remote).await;
}

/// With press-and-hold, a held button reaches the actor as one run with its pace, and the end of
/// the hold as an end of the runs. A `stop_send` while nothing is held ends the runs too. A
/// button that does not repeat is a tap at the hold. A tap is a command.
///
/// The library ends a hold itself 500 ms after the last request of the button: the `stop_send`
/// is then a stop, which also ends the runs.
#[tokio::test]
async fn press_and_hold_commands_go_to_the_actor() {
    let (tx, mut actor) = mpsc::unbounded_channel();
    let (driver, mut remote) = driver_with(DeviceAddr::new(tx), true).await;
    let kind = EntityKind::Remote;
    let run = |action, hold_pace| {
        let run = RemoteRun {
            hold_pace,
            ..RemoteRun::once(action)
        };
        format!("{:?}", DeviceOp::Run(run))
    };
    let end = format!("{:?}", DeviceOp::EndRuns);
    for (cmd_id, action, pace) in [
        (
            "volume_down",
            Action::VolumeDown,
            Some(remote::HoldPace::Level),
        ),
        (
            "cursor_left",
            Action::CursorLeft,
            Some(remote::HoldPace::Cursor),
        ),
        ("mute_toggle", Action::MuteToggle, None),
    ] {
        for _ in 0..3 {
            let answer = command(&mut remote, kind, "send_cmd", held(cmd_id)).await;
            assert_eq!(200, answer["code"], "{answer}");
        }
        let answer = command(&mut remote, kind, "stop_send", json!({})).await;
        assert_eq!(200, answer["code"], "{answer}");
        let got = drain(&mut actor).await;
        assert!(got.len() >= 2, "{cmd_id}: {got:?}");
        // On a busy machine the gap between two requests can pass the 500 ms of the library: the
        // hold then ends, and the next request is a new hold. Each hold is the run of the button
        // and has one end of the runs after it.
        let run = run(action, pace);
        let mut holds = 0;
        let mut held = false;
        for cmd in &got {
            let op = format!("{:?}", cmd.op);
            if op == end {
                held = false;
            } else {
                assert!(
                    !held,
                    "{cmd_id}: a hold before the end of the one before: {got:?}"
                );
                assert_eq!((cmd_id, run.as_str()), (cmd.name.as_ref(), op.as_str()));
                holds += 1;
                held = true;
            }
        }
        assert!(!held, "{cmd_id}: a hold without an end: {got:?}");
        // At most one hold for each request.
        assert!((1..=3).contains(&holds), "{cmd_id}: {got:?}");
        assert_eq!(run, format!("{:?}", got[0].op), "{cmd_id}");
    }
    // Nothing is held now: a stop.
    let answer = command(&mut remote, kind, "stop_send", json!({})).await;
    assert_eq!(200, answer["code"], "{answer}");
    let cmd = next(&mut actor).await;
    assert_eq!(end, format!("{:?}", cmd.op));
    // A tap.
    let tap = json!({ "command": "volume_down" });
    let answer = command(&mut remote, kind, "send_cmd", tap).await;
    assert_eq!(200, answer["code"], "{answer}");
    let cmd = next(&mut actor).await;
    assert_eq!(run(Action::VolumeDown, None), format!("{:?}", cmd.op));
    assert!(drain(&mut actor).await.is_empty());
    stop(driver, remote).await;
}

/// A hold of a command that the driver refuses gets the answer of its tap and does not reach the
/// actor. The release that the library sends for it is answered OK and ends the runs.
#[tokio::test]
async fn a_refused_hold_is_not_sent_and_its_release_ends_the_runs() {
    let (tx, mut actor) = mpsc::unbounded_channel();
    let (driver, mut remote) = driver_with(DeviceAddr::new(tx), true).await;
    let kind = EntityKind::Remote;
    let end = format!("{:?}", DeviceOp::EndRuns);
    for (name, code) in [("remote.on", 400), ("caf\u{e9}", 501), ("send_cmd", 200)] {
        let tap = command(&mut remote, kind, "send_cmd", json!({ "command": name })).await;
        assert_eq!(code, tap["code"], "{name}: {tap}");
        let hold = command(&mut remote, kind, "send_cmd", held(name)).await;
        assert_eq!(
            (&tap["code"], &tap["msg_data"]),
            (&hold["code"], &hold["msg_data"]),
            "{name}"
        );
        let answer = command(&mut remote, kind, "stop_send", json!({})).await;
        assert_eq!(200, answer["code"], "{answer}");
        let got = drain(&mut actor).await;
        assert!(!got.is_empty(), "{name}: the release");
        for cmd in got {
            assert_eq!(end, format!("{:?}", cmd.op), "{name}");
        }
    }
    stop(driver, remote).await;
}

/// The kind, the log name and the operation of a command that reached the actor.
fn seen(cmd: &Command) -> (EntityKind, &str, String) {
    (cmd.kind, cmd.name.as_ref(), format!("{:?}", cmd.op))
}

/// The operation of a hold of `action` with `hold_pace`, as [`seen`] gives it.
fn hold_run(action: Action, hold_pace: Option<remote::HoldPace>) -> String {
    let run = RemoteRun {
        hold_pace,
        ..RemoteRun::once(action)
    };
    format!("{:?}", DeviceOp::Run(run))
}

/// With press-and-hold, a held media player button reaches the actor as one run with its pace,
/// and the end of the hold as an end of the runs. A command that does not repeat is a tap at the
/// hold. A `stop_send` while nothing is held is answered OK and does not reach the actor. `on`
/// with `press`, a command with `press` and one more parameter, and a tap are commands.
///
/// Each hold has one request: the library ends a hold itself 500 ms after the last request, so
/// the release can come before the `stop_send`.
#[tokio::test]
async fn media_player_press_and_hold_commands_go_to_the_actor() {
    let (tx, mut actor) = mpsc::unbounded_channel();
    let (driver, mut remote) = driver_with(DeviceAddr::new(tx), true).await;
    let kind = EntityKind::MediaPlayer;
    let press = || json!({ "press": true });
    let end = format!("{:?}", DeviceOp::EndRuns);
    let level_step = crate::entities::simple_commands::get("FRONT_LEFT_UP").expect("entry");
    for (cmd_id, action, pace) in [
        (
            "volume_down",
            Action::VolumeDown,
            Some(remote::HoldPace::Level),
        ),
        (
            "cursor_left",
            Action::CursorLeft,
            Some(remote::HoldPace::Cursor),
        ),
        (
            "FRONT_LEFT_UP",
            Action::Simple(level_step),
            Some(remote::HoldPace::Level),
        ),
        ("mute_toggle", Action::MuteToggle, None),
    ] {
        let answer = command(&mut remote, kind, cmd_id, press()).await;
        assert_eq!(200, answer["code"], "{answer}");
        let answer = command(&mut remote, kind, "stop_send", json!({})).await;
        assert_eq!(200, answer["code"], "{answer}");
        let got = drain(&mut actor).await;
        let got: Vec<_> = got.iter().map(seen).collect();
        let expected = [
            (kind, cmd_id, hold_run(action, pace)),
            (kind, "stop_send", end.clone()),
        ];
        assert_eq!(expected.as_slice(), got, "{cmd_id}");
    }
    // Nothing is held now: the library answers the stop.
    let answer = command(&mut remote, kind, "stop_send", json!({})).await;
    assert_eq!(200, answer["code"], "{answer}");
    assert!(drain(&mut actor).await.is_empty());
    // Commands that the library does not hold, and a tap.
    for (cmd_id, params, action) in [
        ("on", press(), Action::On),
        (
            "volume",
            json!({ "press": true, "volume": 40 }),
            Action::Volume(40),
        ),
        ("volume_down", json!({}), Action::VolumeDown),
    ] {
        let answer = command(&mut remote, kind, cmd_id, params).await;
        assert_eq!(200, answer["code"], "{answer}");
        let got = drain(&mut actor).await;
        let got: Vec<_> = got.iter().map(seen).collect();
        assert_eq!([(kind, cmd_id, hold_run(action, None))].as_slice(), got);
    }
    stop(driver, remote).await;
}

/// A hold of a media player command that the driver refuses gets the answer of its tap and does
/// not reach the actor. The release that the library sends for it ends the runs.
#[tokio::test]
async fn a_refused_media_player_hold_is_not_sent_and_its_release_ends_the_runs() {
    let (tx, mut actor) = mpsc::unbounded_channel();
    let (driver, mut remote) = driver_with(DeviceAddr::new(tx), true).await;
    let kind = EntityKind::MediaPlayer;
    let end = format!("{:?}", DeviceOp::EndRuns);
    for (cmd_id, code) in [("fast_forward", 200), ("caf\u{e9}", 501), ("send_cmd", 200)] {
        let tap = command(&mut remote, kind, cmd_id, json!({})).await;
        assert_eq!(code, tap["code"], "{cmd_id}: {tap}");
        let hold = command(&mut remote, kind, cmd_id, json!({ "press": true })).await;
        assert_eq!(
            (&tap["code"], &tap["msg_data"]),
            (&hold["code"], &hold["msg_data"]),
            "{cmd_id}"
        );
        let answer = command(&mut remote, kind, "stop_send", json!({})).await;
        assert_eq!(200, answer["code"], "{answer}");
        let got = drain(&mut actor).await;
        let got: Vec<_> = got.iter().map(seen).collect();
        assert_eq!(
            [(kind, "stop_send", end.clone())].as_slice(),
            got,
            "{cmd_id}"
        );
    }
    stop(driver, remote).await;
}

/// A hold of the media player while a button of the remote entity is held: the release of the
/// first hold reaches the actor before the second hold.
#[tokio::test]
async fn a_media_player_hold_ends_the_hold_of_the_remote_entity() {
    let (tx, mut actor) = mpsc::unbounded_channel();
    let (driver, mut remote) = driver_with(DeviceAddr::new(tx), true).await;
    let (player, entity) = (EntityKind::MediaPlayer, EntityKind::Remote);
    let end = format!("{:?}", DeviceOp::EndRuns);
    let answer = command(&mut remote, entity, "send_cmd", held("volume_up")).await;
    assert_eq!(200, answer["code"], "{answer}");
    let answer = command(&mut remote, player, "cursor_down", json!({ "press": true })).await;
    assert_eq!(200, answer["code"], "{answer}");
    let answer = command(&mut remote, player, "stop_send", json!({})).await;
    assert_eq!(200, answer["code"], "{answer}");
    let got = drain(&mut actor).await;
    let got: Vec<_> = got.iter().map(seen).collect();
    let level = Some(remote::HoldPace::Level);
    let cursor = Some(remote::HoldPace::Cursor);
    let expected = [
        (entity, "volume_up", hold_run(Action::VolumeUp, level)),
        (entity, "stop_send", end.clone()),
        (player, "cursor_down", hold_run(Action::CursorDown, cursor)),
        (player, "stop_send", end),
    ];
    assert_eq!(expected.as_slice(), got);
    stop(driver, remote).await;
}
