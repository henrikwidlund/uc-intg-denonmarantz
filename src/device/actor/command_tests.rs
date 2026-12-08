// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of commands and remote runs against a fake receiver.

use super::DenonActor;
use super::command::{Resend, send_again, send_command};
use super::tests::test_hooks::{
    CommandLockFree, CurrentAvr, HoldCommandLock, LoseConnection, Wants,
};
use super::tests::{
    Collector, QUICK, Rig, after_the_extra_values, answers_all, avr_on, cfg, changes_count,
    closed_port, entity_state, lock_free, media_state, open, rig, rig_on, rig_on_timeout,
    setup_change_during_the_disconnect_wait, status_count, stored_info, until_quiet,
};
use crate::config_store::{DeviceConfig, VolumeStep};
use crate::device::discovery::{self, GatedAvr};
use crate::device::{
    Command, Connect, DeviceEvent, DeviceStatus, Disconnect, UpdateConfig, commands,
};
use crate::entities::{EntityKind, SelectKind, SensorKind, SwitchKind};
use crate::errors::ServiceError;
use crate::test_support::{Fake, quick_http, until, until_async};
use actix::Actor;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A receiver with a Dirac filter selected: it ignores the tone control.
fn with_a_dirac_filter(line: &str) -> Vec<String> {
    if line == "PSDIRAC ?" {
        vec!["PSDIRAC 2".into()]
    } else {
        answers_all(line)
    }
}

#[actix::test]
async fn a_command_sends_only_the_media_player_and_only_when_the_pause_changes() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    for line in ["PWON", "SINET", "NSE0Now Playing", "NSE1A Title"] {
        rig.telnet.send(line);
    }
    until("playing", || {
        media_state(&rig.events) == Some("PLAYING".into())
    })
    .await;
    // The new source reads the digital codec again later. Its answer sends all entities.
    until("the codec after the source", || {
        rig.telnet.count("DC?") >= 2
    })
    .await;
    until_quiet(&rig.events).await;
    let command = |cmd_id: &str| Command::new(EntityKind::MediaPlayer, cmd_id.into(), None);
    // The receiver does not answer the cursor: nothing changed, so nothing is sent.
    let before = changes_count(&rig.events);
    rig.actor
        .send(command("cursor_up"))
        .await
        .expect("send")
        .expect("cursor");
    // Time for an update that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(before, changes_count(&rig.events));
    // The pause is shown with the media player alone.
    rig.actor
        .send(command("play_pause"))
        .await
        .expect("send")
        .expect("pause");
    until("paused", || {
        media_state(&rig.events) == Some("PAUSED".into())
    })
    .await;
    let events = rig.events.lock().expect("lock");
    let Some(DeviceEvent::Changes { changes, .. }) = events.last() else {
        panic!("no entity update");
    };
    let kinds: Vec<EntityKind> = changes.iter().map(|(kind, _)| *kind).collect();
    assert_eq!(vec![EntityKind::MediaPlayer], kinds);
}

#[actix::test]
async fn a_late_sequence_does_not_start_and_stop_send_stops_a_running_one() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    rig.telnet.send("PWON");
    let remote = |cmd_id: &str, params: Option<Value>| {
        Command::new(
            EntityKind::Remote,
            cmd_id.into(),
            params.and_then(|p| p.as_object().cloned()),
        )
    };
    let params = serde_json::json!({ "sequence": ["cursor_up"], "repeat": 10, "delay": 200 });
    // A run after its deadline does not start.
    let late = Command {
        deadline: tokio::time::Instant::now(),
        ..remote("send_cmd_sequence", Some(params.clone()))
    };
    let result = rig.actor.send(late).await.expect("send");
    assert_eq!(Err(ServiceError::Timeout), result);
    // Time for a step that must not come.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(0, rig.telnet.count("MNCUP"));
    // The run is answered at once.
    rig.actor
        .send(remote("send_cmd_sequence", Some(params)))
        .await
        .expect("send")
        .expect("run");
    until("the first step", || rig.telnet.count("MNCUP") >= 1).await;
    rig.actor
        .send(remote("stop_send", None))
        .await
        .expect("send")
        .expect("stop");
    let stopped = rig.telnet.count("MNCUP");
    // Time for steps that must not come.
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(rig.telnet.count("MNCUP") <= stopped + 1, "the run goes on");
    assert!(rig.telnet.count("MNCUP") < 10);
}

/// A rig with a remote run of 10 `cursor_up` steps, 200 ms apart, after its first step.
async fn run_in_progress() -> Rig {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    rig.telnet.send("PWON");
    let params = serde_json::json!({ "sequence": ["cursor_up"], "repeat": 10, "delay": 200 });
    let run = Command::new(
        EntityKind::Remote,
        "send_cmd_sequence".into(),
        params.as_object().cloned(),
    );
    rig.actor.send(run).await.expect("send").expect("run");
    until("the first step", || rig.telnet.count("MNCUP") >= 1).await;
    rig
}

/// The run of [`run_in_progress`] sends no more steps.
async fn the_run_has_ended(rig: &Rig) {
    let stopped = rig.telnet.count("MNCUP");
    // Time for steps that must not come.
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(rig.telnet.count("MNCUP") <= stopped + 1, "the run goes on");
    assert!(rig.telnet.count("MNCUP") < 10);
}

/// The run holds the receiver of the closed connection: it ends, so the receiver is dropped.
#[actix::test]
async fn a_disconnect_stops_a_remote_run_in_progress() {
    let rig = run_in_progress().await;
    let avr = rig
        .actor
        .send(CurrentAvr)
        .await
        .expect("send")
        .expect("connected");
    let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
    rig.actor.do_send(Disconnect);
    until("disconnected", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
    })
    .await;
    the_run_has_ended(&rig).await;
    until("the receiver is dropped", || avr.upgrade().is_none()).await;
}

#[actix::test]
async fn a_lost_connection_stops_a_remote_run_in_progress() {
    let rig = run_in_progress().await;
    rig.actor.send(LoseConnection).await.expect("send");
    the_run_has_ended(&rig).await;
}

/// One run at a time for each receiver.
#[actix::test]
async fn a_new_remote_run_stops_the_run_in_progress() {
    let rig = run_in_progress().await;
    let params = serde_json::json!({ "sequence": ["cursor_down"], "repeat": 2 });
    let run = Command::new(
        EntityKind::Remote,
        "send_cmd_sequence".into(),
        params.as_object().cloned(),
    );
    rig.actor.send(run).await.expect("send").expect("run");
    until("the new run", || rig.telnet.count("MNCDN") == 2).await;
    the_run_has_ended(&rig).await;
}

/// A command that is not valid or is `Blocked` when it is parsed is answered without a connect,
/// also for an entity without commands.
#[actix::test]
async fn a_command_that_is_not_valid_does_not_connect() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let collector = Collector(events).start();
    let actor = DenonActor::new("SERIAL0000001".into(), cfg(), collector.recipient()).start();
    let stop_send = serde_json::json!({"command": "stop_send"});
    for (kind, cmd_id, params, blocked) in [
        (EntityKind::MediaPlayer, "volume", None, false),
        (EntityKind::Remote, "send_cmd", None, false),
        (
            EntityKind::Sensor(SensorKind::SleepTimer),
            "on",
            None,
            false,
        ),
        // `Blocked` when it is parsed.
        (EntityKind::MediaPlayer, "fast_forward", None, true),
        (EntityKind::Remote, "send_cmd", stop_send.as_object(), true),
    ] {
        let command = Command::new(kind, cmd_id.into(), params.cloned());
        let answer = actor.send(command).await.expect("send");
        let as_wanted = match &answer {
            Err(ServiceError::Blocked(_)) => blocked,
            Err(ServiceError::BadRequest(_) | ServiceError::NotSupported(_)) => !blocked,
            _ => false,
        };
        assert!(as_wanted, "{kind:?} {cmd_id}: {answer:?}");
        let state = actor.send(Wants).await.expect("send");
        assert!(!state.want, "{kind:?} {cmd_id}");
        assert_eq!(DeviceStatus::Disconnected, state.status);
    }
}

/// The remote entity passes the media player commands on: its pause is remembered too.
#[actix::test]
async fn a_pause_by_the_remote_entity_shows_paused() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    for line in ["PWON", "SINET", "NSE0Now Playing", "NSE1A Title"] {
        rig.telnet.send(line);
    }
    until("playing", || {
        media_state(&rig.events) == Some("PLAYING".into())
    })
    .await;
    let params = serde_json::json!({ "command": "play_pause" });
    let command = Command::new(
        EntityKind::Remote,
        "send_cmd".into(),
        params.as_object().cloned(),
    );
    rig.actor.send(command).await.expect("send").expect("pause");
    until("paused", || {
        media_state(&rig.events) == Some("PAUSED".into())
    })
    .await;
}

#[actix::test]
async fn a_stop_before_a_sequence_does_not_stop_it() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    rig.telnet.send("PWON");
    let stop = Command::new(EntityKind::Remote, "stop_send".into(), None);
    rig.actor.send(stop).await.expect("send").expect("stop");
    rig.actor
        .send(cursor_up_sequence())
        .await
        .expect("send")
        .expect("run");
    until("all steps", || rig.telnet.count("MNCUP") == 3).await;
}

#[actix::test]
async fn a_repeated_toggle_switches_each_time() {
    // The receiver does not answer the change: only the run knows what it sent.
    let rig = rig(answers_all, QUICK).await;
    rig.telnet.send("PWON");
    // The toggle of the library needs the current state.
    let dynamic_eq = EntityKind::Switch(SwitchKind::DynamicEq);
    until("the dynamic EQ", || {
        entity_state(&rig.events, dynamic_eq, "state") == Some(Value::from("OFF"))
    })
    .await;
    let params = serde_json::json!({ "command": "DYNAMIC_EQ_TOGGLE", "repeat": 2 });
    let command = Command::new(
        EntityKind::Remote,
        "send_cmd".into(),
        params.as_object().cloned(),
    );
    rig.actor.send(command).await.expect("send").expect("run");
    until("both steps", || {
        rig.telnet.count("PSDYNEQ ON") + rig.telnet.count("PSDYNEQ OFF") >= 2
    })
    .await;
    assert_eq!(1, rig.telnet.count("PSDYNEQ ON"));
    assert_eq!(1, rig.telnet.count("PSDYNEQ OFF"));
}

#[actix::test]
async fn channel_up_and_down_use_the_presets_of_the_source() {
    let rig = rig(answers_all, QUICK).await;
    after_the_extra_values(&rig).await;
    rig.telnet.send("PWON");
    // The library asks for the values of the tuner after it applied the new source.
    let set_source = async |line: &str, query: &str| {
        let asked = rig.telnet.count(query);
        rig.telnet.send(line);
        until(query, || rig.telnet.count(query) > asked).await;
    };
    let channel = async |cmd_id: &str| {
        let command = Command::new(EntityKind::MediaPlayer, cmd_id.into(), None);
        rig.actor.send(command).await.expect("send").expect("run");
    };
    set_source("SIHDRADIO", "TPHD?").await;
    channel("channel_up").await;
    channel("channel_down").await;
    until("the HD Radio presets", || {
        rig.telnet.count("TPHDUP") == 1 && rig.telnet.count("TPHDDOWN") == 1
    })
    .await;
    assert_eq!(0, rig.telnet.count("TPANUP") + rig.telnet.count("TPANDOWN"));
    set_source("SITUNER", "TPAN?").await;
    channel("channel_up").await;
    channel("channel_down").await;
    until("the tuner presets", || {
        rig.telnet.count("TPANUP") == 1 && rig.telnet.count("TPANDOWN") == 1
    })
    .await;
    assert_eq!(1, rig.telnet.count("TPHDUP"));
    assert_eq!(1, rig.telnet.count("TPHDDOWN"));
}

#[actix::test]
async fn stop_send_is_answered_while_the_receiver_is_not_connected() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let collector = Collector(events).start();
    let actor = DenonActor::new("SERIAL0000001".into(), cfg(), collector.recipient()).start();
    let stop = Command::new(EntityKind::Remote, "stop_send".into(), None);
    actor.send(stop).await.expect("send").expect("stop");
}

#[actix::test]
async fn a_command_that_the_state_of_the_receiver_does_not_allow_is_blocked() {
    let rig = rig(with_a_dirac_filter, QUICK).await;
    let filter = EntityKind::Select(SelectKind::DiracFilter);
    until("the filter", || {
        entity_state(&rig.events, filter, "current_option") == Some(Value::from("Slot 2"))
    })
    .await;
    let command = Command::new(
        EntityKind::Switch(SwitchKind::ToneControl),
        "on".into(),
        None,
    );
    // The library refuses it and sends nothing. The controller answers OK to the Remote.
    let answer = rig.actor.send(command).await.expect("send");
    assert!(
        matches!(answer, Err(ServiceError::Blocked(_))),
        "{answer:?}"
    );
    // Time for a line that must not come.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(0, rig.telnet.count("PSTONE CTRL ON"));
}

#[actix::test]
async fn a_command_sent_before_standby_reaches_the_receiver() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    let command = Command::new(EntityKind::MediaPlayer, "off".into(), None);
    // A failed connect before can have sent this status already.
    let before = status_count(&rig.events, DeviceStatus::Disconnected);
    // The disconnect comes while the command runs.
    let sent = rig.actor.send(command);
    rig.actor.do_send(Disconnect);
    sent.await.expect("send").expect("off");
    until("the command", || rig.telnet.count("ZMOFF") == 1).await;
    until("the disconnect", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > before
    })
    .await;
}

/// With a volume step of 1 dB, each volume command sends two steps of the receiver, also in a
/// remote command that repeats. A setup that changes the step does not connect again.
#[actix::test]
async fn a_volume_step_of_1_db_sends_two_receiver_steps() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    let result = rig.actor.send(media_command("volume_up")).await;
    assert_eq!(Ok(()), result.expect("send"));
    until("volume up by 0.5 dB", || rig.telnet.count("MVUP") == 1).await;
    let connected = status_count(&rig.events, DeviceStatus::Connected);
    let setup = DeviceConfig {
        volume_step: VolumeStep::One,
        ..cfg()
    };
    rig.actor.send(UpdateConfig(setup)).await.expect("update");
    let result = rig.actor.send(media_command("volume_up")).await;
    assert_eq!(Ok(()), result.expect("send"));
    until("volume up by 1 dB", || rig.telnet.count("MVUP") == 3).await;
    let params = serde_json::Map::from_iter([
        ("command".to_owned(), "volume_down".into()),
        ("repeat".to_owned(), 2.into()),
    ]);
    let down = Command::new(EntityKind::Remote, "send_cmd".into(), Some(params));
    assert_eq!(Ok(()), rig.actor.send(down).await.expect("send"));
    until("volume down", || rig.telnet.count("MVDOWN") == 4).await;
    // Time for a command that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        (3, 4),
        (rig.telnet.count("MVUP"), rig.telnet.count("MVDOWN"))
    );
    assert_eq!(
        connected,
        status_count(&rig.events, DeviceStatus::Connected)
    );
}

/// A command in the wait of a disconnect, behind a command that runs, keeps the connection.
#[actix::test]
async fn a_command_during_the_disconnect_wait_keeps_the_connection() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
    rig.actor
        .send(HoldCommandLock(Duration::from_millis(500)))
        .await
        .expect("hold");
    rig.actor.send(Disconnect).await.expect("disconnect");
    let result = rig.actor.send(media_command("volume_up")).await;
    assert_eq!(Ok(()), result.expect("send"));
    until("the command", || rig.telnet.count("MVUP") == 1).await;
    // Time for a close that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        disconnected,
        status_count(&rig.events, DeviceStatus::Disconnected)
    );
}

/// Wait until the command lock is held. A command that waits for the connect holds it.
async fn until_lock_held(rig: &Rig) {
    until_async("the held command lock", || lock_free(rig), |free| !*free).await;
}

#[actix::test]
async fn a_command_after_a_setup_change_in_the_disconnect_wait_connects_again() {
    let (rig, connected) = setup_change_during_the_disconnect_wait().await;
    let result = rig.actor.send(media_command("volume_up")).await;
    assert_eq!(Ok(()), result.expect("send"));
    until("connected again", || {
        status_count(&rig.events, DeviceStatus::Connected) > connected
    })
    .await;
    until("the command", || rig.telnet.count("MVUP") == 1).await;
}

/// The parsed form of a command with one step.
fn job(msg: &Command) -> commands::Job {
    commands::Job::single(msg.clone())
}

/// A media player command without parameters.
fn media_command(cmd_id: &str) -> Command {
    Command::new(EntityKind::MediaPlayer, cmd_id.into(), None)
}

/// A remote sequence of 3 `cursor_up` steps. The receiver gets `MNCUP` for each step.
fn cursor_up_sequence() -> Command {
    let params = serde_json::Map::from_iter([
        ("sequence".to_owned(), serde_json::json!(["cursor_up"])),
        ("repeat".to_owned(), 3.into()),
    ]);
    Command::new(EntityKind::Remote, "send_cmd_sequence".into(), Some(params))
}

/// How often `MNCUP` was sent, by telnet and by HTTP.
fn mncup_sent(rig: &Rig) -> usize {
    rig.telnet.count("MNCUP") + rig.http.commands().iter().filter(|c| *c == "MNCUP").count()
}

/// A rig whose receiver values are stored, connected again with a start that reads slowly. Also
/// gives how often it was connected before.
async fn slow_start_rig() -> (Rig, usize) {
    // Below the request timeout of the tests.
    slow_start_rig_with(Duration::from_millis(300), quick_http().request_timeout).await
}

/// As [`slow_start_rig`], with `delay` for each HTTP read of the start and the request timeout
/// `timeout`.
async fn slow_start_rig_with(delay: Duration, timeout: Duration) -> (Rig, usize) {
    let http = Fake::start(true).await;
    let rig = rig_on_timeout(http, |_| cfg(), answers_all, QUICK, timeout).await;
    until("the stored values", || stored_info(&rig.events).is_some()).await;
    // A failed connect before can have sent this status already.
    let before = status_count(&rig.events, DeviceStatus::Disconnected);
    rig.actor.send(Disconnect).await.expect("disconnect");
    until("the disconnect", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > before
    })
    .await;
    rig.http.set_read_delay(delay);
    let connected = status_count(&rig.events, DeviceStatus::Connected);
    rig.actor.send(Connect).await.expect("connect");
    (rig, connected)
}

#[actix::test]
async fn a_command_that_waits_for_the_start_is_answered_before_its_deadline() {
    let (rig, connected) = slow_start_rig().await;
    let start = Instant::now();
    // Own limit: leaves 200 ms for the wait, less than the start takes.
    let command = Command {
        deadline: tokio::time::Instant::now() + Duration::from_millis(1200),
        ..media_command("mute_toggle")
    };
    let result = rig.actor.send(command).await.expect("send");
    assert_eq!(Err(ServiceError::Timeout), result);
    let waited = start.elapsed();
    assert!(waited >= Duration::from_millis(200), "{waited:?}");
    assert!(waited < Duration::from_millis(1200), "{waited:?}");
    // Nothing is sent, also after the start.
    until("connected", || {
        status_count(&rig.events, DeviceStatus::Connected) > connected
    })
    .await;
    // Time for a command that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent = |line: &str| {
        rig.telnet.count(line) + rig.http.commands().iter().filter(|c| *c == line).count()
    };
    assert_eq!(0, sent("MUON") + sent("MUOFF"));
}

/// Send a sequence of 3 steps while the start reads slowly, and with `stop` a stop after it.
/// Returns how many steps the receiver got. Without `stop`, it first waits for the 3 steps.
async fn sequence_during_the_start(stop: bool) -> usize {
    let (rig, connected) = slow_start_rig().await;
    rig.actor
        .send(cursor_up_sequence())
        .await
        .expect("send")
        .expect("run");
    if stop {
        let stop = Command::new(EntityKind::Remote, "stop_send".into(), None);
        rig.actor.send(stop).await.expect("send").expect("stop");
    }
    // The run waits for the start.
    assert_eq!(
        connected,
        status_count(&rig.events, DeviceStatus::Connected)
    );
    until("connected", || {
        status_count(&rig.events, DeviceStatus::Connected) > connected
    })
    .await;
    if !stop {
        until("the 3 steps", || mncup_sent(&rig) >= 3).await;
    }
    // Time for steps that must not come.
    tokio::time::sleep(Duration::from_millis(500)).await;
    mncup_sent(&rig)
}

#[actix::test]
async fn a_sequence_that_waits_for_the_start_is_sent_after_it() {
    assert_eq!(3, sequence_during_the_start(false).await);
}

#[actix::test]
async fn a_stop_while_a_sequence_waits_for_the_start_sends_nothing() {
    assert_eq!(0, sequence_during_the_start(true).await);
}

#[actix::test]
async fn a_command_that_does_not_read_the_state_is_sent_before_the_start_ends() {
    let (rig, connected) = slow_start_rig().await;
    rig.actor
        .send(media_command("volume_up"))
        .await
        .expect("send")
        .expect("volume up");
    assert_eq!(
        connected,
        status_count(&rig.events, DeviceStatus::Connected)
    );
    assert!(
        rig.http.commands().iter().any(|c| c == "MVUP"),
        "{:?}",
        rig.http.commands()
    );
}

#[actix::test]
async fn a_command_before_the_start_ends_is_sent_once_the_network_is_up() {
    let fake = Fake::start(true).await;
    let (socket, port) = closed_port();
    let (cfg, expected) = (cfg(), commands::Expected::default());
    let msg = job(&media_command("volume_down"));
    let at_once = GatedAvr::from(avr_on(&fake, port, Duration::ZERO).await);
    let failed = send_command(&at_once, None, &cfg, &expected, &msg, None, "AVR").await;
    assert!(
        matches!(failed, Err(ServiceError::ServiceUnavailable(_))),
        "{failed:?}"
    );
    let avr = GatedAvr::from(avr_on(&fake, port, Duration::from_secs(3)).await);
    let (_attempts, attempt) = tokio::sync::watch::channel(1_u64);
    let send = send_command(&avr, None, &cfg, &expected, &msg, Some(attempt), "AVR");
    let opened = async {
        // Only orders the steps: the network comes up while the command runs.
        tokio::time::sleep(Duration::from_millis(200)).await;
        open(socket, fake.port());
    };
    let (result, ()) = tokio::join!(send, opened);
    result.expect("volume down");
    assert!(
        fake.commands().iter().any(|c| c == "MVDOWN"),
        "{:?}",
        fake.commands()
    );
}

#[actix::test]
async fn a_command_is_not_sent_after_a_new_wakeup() {
    let fake = Fake::start(true).await;
    let (socket, port) = closed_port();
    let avr = GatedAvr::from(avr_on(&fake, port, Duration::from_secs(3)).await);
    let (cfg, expected) = (cfg(), commands::Expected::default());
    let msg = job(&media_command("volume_down"));
    let (attempts, attempt) = tokio::sync::watch::channel(1_u64);
    let start = Instant::now();
    let send = send_command(&avr, None, &cfg, &expected, &msg, Some(attempt), "AVR");
    let stopped = async {
        // Only orders the steps: the standby comes while the command runs.
        tokio::time::sleep(Duration::from_millis(100)).await;
        // Standby closes the connection and the next wake-up connects again.
        attempts.send_modify(|a| *a += 1);
        attempts.send_modify(|a| *a += 1);
        // Only orders the steps: the receiver comes back after the new wake-up.
        tokio::time::sleep(Duration::from_millis(100)).await;
        // The receiver can be reached again: a command that still runs gets there.
        open(socket, fake.port());
    };
    let (result, ()) = tokio::join!(send, stopped);
    // The user cannot do anything about it: no error.
    assert_eq!(Ok(()), result);
    assert!(start.elapsed() < Duration::from_secs(1));
    // Time for a command that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(fake.commands().is_empty(), "{:?}", fake.commands());
}

#[actix::test]
async fn a_command_after_one_that_waits_for_the_state_waits_too() {
    let (rig, _) = slow_start_rig().await;
    let toggle = rig.actor.send(media_command("mute_toggle"));
    let up = rig.actor.send(media_command("volume_up"));
    toggle.await.expect("send").expect("mute toggle");
    up.await.expect("send").expect("volume up");
    let sent = || -> Vec<String> {
        rig.http
            .commands()
            .into_iter()
            .chain(rig.telnet.received())
            .filter(|line| line.starts_with("MU") || line == "MVUP")
            .collect()
    };
    // Telnet commands are queued: the receiver gets them a little later.
    until("both commands", || sent().len() >= 2).await;
    let sent = sent();
    let mute = sent.iter().position(|l| l.starts_with("MU"));
    let up = sent.iter().position(|l| l == "MVUP");
    assert!(mute.is_some() && up.is_some() && mute < up, "{sent:?}");
}

/// How often the receiver got a mute command, over telnet and HTTP.
fn mute_lines(rig: &Rig) -> usize {
    rig.http
        .commands()
        .into_iter()
        .chain(rig.telnet.received())
        .filter(|line| line == "MUON" || line == "MUOFF")
        .count()
}

#[actix::test]
async fn a_command_waits_until_a_long_connect_ends() {
    // The start takes about 5 s, within the time of the command.
    let (rig, connected) =
        slow_start_rig_with(Duration::from_secs(4), Duration::from_secs(8)).await;
    let start = Instant::now();
    rig.actor
        .send(media_command("mute_toggle"))
        .await
        .expect("send")
        .expect("mute toggle");
    assert!(
        start.elapsed() > discovery::NETWORK_RETRY_TIMEOUT,
        "{:?}",
        start.elapsed()
    );
    assert!(status_count(&rig.events, DeviceStatus::Connected) > connected);
    until("the command", || mute_lines(&rig) >= 1).await;
    // Time for a second command that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(1, mute_lines(&rig));
}

/// A rig whose first connect has no stored receiver values and takes longer than
/// [`discovery::NETWORK_RETRY_TIMEOUT`].
async fn slow_first_connect_rig() -> Rig {
    let http = Fake::start(true).await;
    // The identify and the start each read once: about 4 s.
    http.set_read_delay(Duration::from_secs(2));
    rig_on_timeout(http, |_| cfg(), answers_all, QUICK, Duration::from_secs(8)).await
}

#[actix::test]
async fn a_command_waits_longer_than_the_retry_time_for_the_first_connect() {
    let rig = slow_first_connect_rig().await;
    let start = Instant::now();
    rig.actor
        .send(media_command("mute_toggle"))
        .await
        .expect("send")
        .expect("mute toggle");
    assert!(
        start.elapsed() > discovery::NETWORK_RETRY_TIMEOUT,
        "{:?}",
        start.elapsed()
    );
    assert_eq!(1, status_count(&rig.events, DeviceStatus::Connected));
    until("the command", || mute_lines(&rig) >= 1).await;
    // Time for a second command that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(1, mute_lines(&rig));
}

#[actix::test]
async fn a_remote_run_waits_longer_than_the_retry_time_for_the_first_connect() {
    let rig = slow_first_connect_rig().await;
    let start = Instant::now();
    rig.actor
        .send(cursor_up_sequence())
        .await
        .expect("send")
        .expect("run");
    until("connected", || {
        status_count(&rig.events, DeviceStatus::Connected) >= 1
    })
    .await;
    // The steps need the connection: the run waited this long.
    assert!(
        start.elapsed() > discovery::NETWORK_RETRY_TIMEOUT,
        "{:?}",
        start.elapsed()
    );
    let sent = || mncup_sent(&rig);
    until("the steps", || sent() >= 3).await;
    // Time for steps that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(3, sent());
}

#[actix::test]
async fn a_command_that_waits_for_a_connect_is_not_sent_after_a_standby_and_a_wake_up() {
    // The start takes about 6 s.
    let (rig, _) = slow_start_rig_with(Duration::from_secs(5), Duration::from_secs(8)).await;
    let toggle = rig.actor.send(media_command("mute_toggle"));
    // The command waits for the connect.
    until_lock_held(&rig).await;
    rig.http.set_read_delay(Duration::ZERO);
    let connected = status_count(&rig.events, DeviceStatus::Connected);
    rig.actor.do_send(Disconnect);
    rig.actor.do_send(Connect);
    assert_eq!(Err(ServiceError::NotConnected), toggle.await.expect("send"));
    until("connected", || {
        status_count(&rig.events, DeviceStatus::Connected) > connected
    })
    .await;
    // Time for a command that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(0, mute_lines(&rig));
}

/// The wait for the connect ends at once. The command is not sent: the check of the first send
/// and the one of the resend both stop it.
#[actix::test]
async fn a_command_that_waits_for_a_connect_is_answered_at_once_after_a_setup_change() {
    // The start takes about 6 s, also the one after the setup change.
    let (rig, _) = slow_start_rig_with(Duration::from_secs(5), Duration::from_secs(8)).await;
    let toggle = rig.actor.send(media_command("mute_toggle"));
    // The command waits for the connect.
    until_lock_held(&rig).await;
    // A new signal time connects again.
    let setup = DeviceConfig {
        signal_poll_secs: Some(60),
        ..cfg()
    };
    let start = Instant::now();
    rig.actor.send(UpdateConfig(setup)).await.expect("update");
    assert_eq!(Err(ServiceError::NotConnected), toggle.await.expect("send"));
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
    // Time for a command that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(0, mute_lines(&rig));
}

/// No step goes to the new connection. The end of the wait at the disconnect and the check of the
/// run both stop it.
#[actix::test]
async fn a_sequence_that_waits_for_a_connect_is_not_sent_after_a_standby_and_a_wake_up() {
    // The start takes about 6 s.
    let (rig, _) = slow_start_rig_with(Duration::from_secs(5), Duration::from_secs(8)).await;
    rig.actor
        .send(cursor_up_sequence())
        .await
        .expect("send")
        .expect("run");
    // No state shows this end: the run waits for the connect (it holds no lock). A fixed wait: if
    // the end comes late, the test checks less.
    tokio::time::sleep(Duration::from_secs(1)).await;
    rig.http.set_read_delay(Duration::ZERO);
    let connected = status_count(&rig.events, DeviceStatus::Connected);
    rig.actor.do_send(Disconnect);
    rig.actor.do_send(Connect);
    until("connected", || {
        status_count(&rig.events, DeviceStatus::Connected) > connected
    })
    .await;
    // Time for steps that must not come.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let sent = mncup_sent(&rig);
    assert_eq!(0, sent);
}

/// The disconnect ends the connect: the command is not sent, also without the checks of the
/// resend.
#[actix::test]
async fn a_command_that_waits_for_a_connect_is_not_sent_after_a_disconnect() {
    let (rig, _) = slow_start_rig().await;
    let toggle = rig.actor.send(media_command("mute_toggle"));
    rig.actor.do_send(Disconnect);
    assert_eq!(Err(ServiceError::NotConnected), toggle.await.expect("send"));
    // Time for a command that must not come.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(0, mute_lines(&rig));
}

/// A command of `rig` that was not sent. `disconnects`: the disconnects of the actor before it.
fn resend(rig: &Rig, without_state: bool, disconnects: u64) -> Resend {
    Resend {
        addr: rig.actor.downgrade(),
        without_state,
        disconnects,
        received: Instant::now(),
    }
}

#[actix::test]
async fn a_command_that_was_not_sent_is_sent_again_on_the_current_receiver() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    let (cfg, expected) = (cfg(), commands::Expected::default());
    let msg = media_command("volume_up");
    let result = send_again(&resend(&rig, false, 0), &cfg, &expected, &job(&msg), "AVR").await;
    assert_eq!(Ok(()), result);
    until("the command", || rig.telnet.count("MVUP") == 1).await;
}

#[actix::test]
async fn a_command_that_does_not_read_the_state_is_sent_again_before_the_start_ends() {
    let (rig, connected) = slow_start_rig().await;
    let (cfg, expected) = (cfg(), commands::Expected::default());
    let msg = media_command("volume_up");
    // `slow_start_rig` disconnected once.
    let result = send_again(&resend(&rig, true, 1), &cfg, &expected, &job(&msg), "AVR").await;
    assert_eq!(Ok(()), result);
    assert_eq!(
        connected,
        status_count(&rig.events, DeviceStatus::Connected)
    );
    assert!(
        rig.http.commands().iter().any(|c| c == "MVUP"),
        "{:?}",
        rig.http.commands()
    );
}

#[actix::test]
async fn a_command_is_not_sent_again_after_a_disconnect() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    let (cfg, expected) = (cfg(), commands::Expected::default());
    let msg = media_command("volume_up");
    rig.actor.do_send(Disconnect);
    let result = send_again(&resend(&rig, false, 0), &cfg, &expected, &job(&msg), "AVR").await;
    assert_eq!(Err(ServiceError::NotConnected), result);
    // Time for a command that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(0, rig.telnet.count("MVUP"));
}

#[actix::test]
async fn a_command_from_before_a_disconnect_is_not_sent_on_the_next_connection() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    let connected = status_count(&rig.events, DeviceStatus::Connected);
    rig.actor.send(Disconnect).await.expect("disconnect");
    rig.actor.send(Connect).await.expect("connect");
    until("connected again", || {
        status_count(&rig.events, DeviceStatus::Connected) > connected
    })
    .await;
    let (cfg, expected) = (cfg(), commands::Expected::default());
    let msg = media_command("volume_up");
    // The command came before the disconnect.
    let result = send_again(&resend(&rig, false, 0), &cfg, &expected, &job(&msg), "AVR").await;
    assert_eq!(Err(ServiceError::NotConnected), result);
    // Time for a command that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(0, rig.telnet.count("MVUP"));
}

#[actix::test]
async fn a_resend_that_waits_for_a_connect_until_its_time_is_over_is_a_timeout() {
    let (rig, connected) =
        slow_start_rig_with(Duration::from_secs(3), Duration::from_secs(5)).await;
    let (cfg, expected) = (cfg(), commands::Expected::default());
    let msg = Command {
        // Own limit: the wait ends 1.5 s from now, before the start ends.
        deadline: tokio::time::Instant::now() + Duration::from_millis(2500),
        ..media_command("mute_toggle")
    };
    // `slow_start_rig_with` disconnected once.
    let result = send_again(&resend(&rig, false, 1), &cfg, &expected, &job(&msg), "AVR").await;
    assert_eq!(Err(ServiceError::Timeout), result);
    until("connected", || {
        status_count(&rig.events, DeviceStatus::Connected) > connected
    })
    .await;
    // Time for a command that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(0, mute_lines(&rig));
}

#[actix::test]
async fn a_resend_whose_connect_fails_during_the_wait_is_not_connected() {
    // The reads take longer than the request timeout: the start fails after about 2 s.
    let (rig, _) = slow_start_rig_with(Duration::from_secs(2), Duration::from_millis(500)).await;
    let (cfg, expected) = (cfg(), commands::Expected::default());
    let msg = media_command("mute_toggle");
    let start = Instant::now();
    // `slow_start_rig_with` disconnected once.
    let result = send_again(&resend(&rig, false, 1), &cfg, &expected, &job(&msg), "AVR").await;
    assert_eq!(Err(ServiceError::NotConnected), result);
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(0, mute_lines(&rig));
}

#[actix::test]
async fn a_command_from_before_a_setup_change_is_not_sent_on_the_new_connection() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    // A new signal time connects again.
    let setup = DeviceConfig {
        signal_poll_secs: Some(60),
        ..cfg()
    };
    rig.actor.send(UpdateConfig(setup)).await.expect("update");
    let (cfg, expected) = (cfg(), commands::Expected::default());
    let msg = media_command("volume_up");
    let result = send_again(&resend(&rig, false, 0), &cfg, &expected, &job(&msg), "AVR").await;
    assert_eq!(Err(ServiceError::NotConnected), result);
    // Time for a command that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(0, rig.telnet.count("MVUP"));
}

#[actix::test]
async fn a_command_is_not_sent_again_without_time_left() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    let (cfg, expected) = (cfg(), commands::Expected::default());
    let msg = Command {
        // Own limit: less than the time that a send needs.
        deadline: tokio::time::Instant::now() + Duration::from_millis(500),
        ..media_command("volume_up")
    };
    let result = send_again(&resend(&rig, false, 0), &cfg, &expected, &job(&msg), "AVR").await;
    assert_eq!(Err(ServiceError::Timeout), result);
    // Time for a command that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(0, rig.telnet.count("MVUP"));
}

/// A receiver in standby: the library holds the next line after a power-on.
fn in_standby(line: &str) -> Vec<String> {
    match line {
        "PW?" => vec!["PWSTANDBY".into()],
        "ZM?" => vec!["ZMOFF".into()],
        "PWON" | "ZMON" => Vec::new(),
        _ => answers_all(line),
    }
}

/// The library drops a line that waits when telnet closes. The command is sent again, over HTTP
/// while telnet is down.
#[actix::test]
async fn a_command_dropped_by_a_closed_telnet_connection_is_sent_again_over_http() {
    let rig = rig_on(Fake::start(false).await, |_| cfg(), in_standby, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    let command = |cmd_id: &str| Command::new(EntityKind::MediaPlayer, cmd_id.into(), None);
    rig.actor
        .send(command("on"))
        .await
        .expect("send")
        .expect("on");
    let up = rig.actor.send(command("volume_up"));
    let closed = async {
        // Part of the time check: the close comes within the power-on hold of the library.
        tokio::time::sleep(Duration::from_millis(100)).await;
        rig.telnet.close();
    };
    let (up, ()) = tokio::join!(up, closed);
    up.expect("send").expect("volume up");
    assert_eq!(0, rig.telnet.count("MVUP"));
    assert_eq!(
        1,
        rig.http.commands().iter().filter(|c| *c == "MVUP").count(),
        "{:?}",
        rig.http.commands()
    );
}

/// The answer is a timeout at the deadline. The send is not stopped: it holds the command lock
/// until it ends.
#[actix::test]
async fn a_late_send_ends_after_its_timeout_and_holds_the_command_lock_until_then() {
    let setup = |_| DeviceConfig {
        use_telnet: false,
        ..cfg()
    };
    let http = Fake::start(true).await;
    let rig = rig_on_timeout(http, setup, answers_all, QUICK, Duration::from_secs(5)).await;
    until("connected", || {
        status_count(&rig.events, DeviceStatus::Connected) >= 1
    })
    .await;
    rig.http.set_command_delay(Duration::from_secs(2));
    let up = Command {
        // Own limit: the wait for the turn can last at most 500 ms, the deadline minus
        // SEND_TIME.
        deadline: tokio::time::Instant::now() + Duration::from_millis(1500),
        ..media_command("volume_up")
    };
    let start = Instant::now();
    assert_eq!(
        Err(ServiceError::Timeout),
        rig.actor.send(up).await.expect("send")
    );
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
    assert!(rig.http.commands().is_empty(), "{:?}", rig.http.commands());
    let lock_free = || async { rig.actor.send(CommandLockFree).await.expect("send") };
    assert!(!lock_free().await, "the late send holds the lock");
    until("the late send", || !rig.http.commands().is_empty()).await;
    // Own limit: less than the request timeout, so the lock is free when the send ends.
    let end = Instant::now() + Duration::from_secs(2);
    while !lock_free().await {
        assert!(Instant::now() < end, "the lock is not free after the send");
        // Poll step: the wait checks its condition again after this time.
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    rig.http.set_command_delay(Duration::ZERO);
    rig.actor
        .send(media_command("volume_down"))
        .await
        .expect("send")
        .expect("volume down");
    assert_eq!(vec!["MVUP", "MVDOWN"], rig.http.commands());
}

#[actix::test]
async fn a_failed_mute_toggle_does_not_change_the_next_one() {
    let fake = Fake::start(true).await;
    let (_socket, port) = closed_port();
    let (cfg, expected) = (cfg(), commands::Expected::default());
    let msg = media_command("mute_toggle");
    let unreachable = GatedAvr::from(avr_on(&fake, port, Duration::ZERO).await);
    let failed = send_command(&unreachable, None, &cfg, &expected, &job(&msg), None, "AVR").await;
    assert!(
        matches!(failed, Err(ServiceError::ServiceUnavailable(_))),
        "{failed:?}"
    );
    // The receiver has not shown its mute: the toggle mutes.
    let avr = GatedAvr::from(avr_on(&fake, fake.port(), Duration::ZERO).await);
    send_command(&avr, None, &cfg, &expected, &job(&msg), None, "AVR")
        .await
        .expect("mute toggle");
    assert_eq!(vec!["MUON".to_owned()], fake.commands());
}

#[actix::test]
async fn a_failed_mute_does_not_change_the_next_toggle() {
    let fake = Fake::start(true).await;
    let (_socket, port) = closed_port();
    let (cfg, expected) = (cfg(), commands::Expected::default());
    let unreachable = GatedAvr::from(avr_on(&fake, port, Duration::ZERO).await);
    let mute = media_command("mute");
    let failed = send_command(
        &unreachable,
        None,
        &cfg,
        &expected,
        &job(&mute),
        None,
        "AVR",
    )
    .await;
    assert!(
        matches!(failed, Err(ServiceError::ServiceUnavailable(_))),
        "{failed:?}"
    );
    // The receiver has not shown its mute: the toggle mutes.
    let avr = GatedAvr::from(avr_on(&fake, fake.port(), Duration::ZERO).await);
    let toggle = media_command("mute_toggle");
    send_command(&avr, None, &cfg, &expected, &job(&toggle), None, "AVR")
        .await
        .expect("mute toggle");
    assert_eq!(vec!["MUON".to_owned()], fake.commands());
}
