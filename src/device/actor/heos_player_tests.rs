// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of the HEOS link against a fake receiver and a fake HEOS port.

use super::tests::test_hooks::{FailPollRead, LoseConnection, ShiftHeosWallTime};
use super::tests::{
    QUICK, Rig, answers_all, assert_all_entities, attrs_of, cfg, changes_of_connection, configs,
    entity_state, first_states, held_start_rig, kinds_of, local, marked_changes_of_connection,
    media_state, rig, rig_of, rig_on, states_after, status_count, until_probe_idle, until_quiet,
    wants,
};
use crate::config_store::DeviceConfig;
use crate::device::heos::{TEST_HEOS, TEST_HEOS_WAIT, TEST_HEOS_WAITS};
use crate::device::{Command, DeviceEvent, DeviceMsg, DeviceStatus};
use crate::entities::EntityKind;
use crate::errors::ServiceError;
use crate::test_support::{
    Fake, FakeHeos, HeosItem, Hold, quick_http, until, until_async, until_with,
};
use serde_json::Value;
use std::sync::Mutex;
use std::time::Duration;
use tokio::time::Instant;

#[tokio::test]
async fn repeat_and_shuffle_go_to_heos_until_their_deadline() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let rig = rig(answers_all, QUICK).await;
        until("HEOS asked", || heos.count("player/get_players") > 0).await;
        rig.telnet.send("PWON");
        rig.telnet.send("SINET");
        let attr = |name| entity_state(&rig.events, EntityKind::MediaPlayer, name);
        until("the HEOS title", || {
            attr("media_title") == Some("A Song".into())
        })
        .await;
        assert_eq!(Some(Value::from("OFF")), attr("repeat"));
        assert_eq!(Some(Value::from(false)), attr("shuffle"));

        let send = |cmd_id: &str, params: Value| {
            Command::api(EntityKind::MediaPlayer, cmd_id, params.as_object().cloned())
        };
        let repeat = send("repeat", serde_json::json!({"repeat": "ALL"}));
        rig.actor.send(repeat).await.expect("send").expect("repeat");
        until("repeat all", || attr("repeat") == Some("ALL".into())).await;
        // Shuffle keeps the repeat mode.
        let shuffle = send("shuffle", serde_json::json!({"shuffle": true}));
        rig.actor
            .send(shuffle)
            .await
            .expect("send")
            .expect("shuffle");
        until("shuffle on", || attr("shuffle") == Some(true.into())).await;
        let modes: Vec<String> = heos
            .received()
            .into_iter()
            .filter(|l| l.starts_with("player/set_play_mode"))
            .collect();
        assert_eq!(
            vec![
                "player/set_play_mode?pid=7&repeat=on_all&shuffle=off",
                "player/set_play_mode?pid=7&repeat=on_all&shuffle=on",
            ],
            modes
        );

        // A command after its deadline is not sent.
        let late = Command {
            deadline: Instant::now(),
            ..send("repeat", serde_json::json!({"repeat": "OFF"}))
        };
        assert_eq!(
            Err(ServiceError::Timeout),
            rig.actor.send(late).await.expect("send")
        );
        let modes = |l: &String| l.starts_with("player/set_play_mode");
        assert_eq!(2, heos.received().iter().filter(|l| modes(l)).count());

        // HEOS is not in use while the main zone is off, also when it plays network audio.
        rig.telnet.send("ZMOFF");
        until("off", || media_state(&rig.events) == Some("OFF".into())).await;
        let off = send("repeat", serde_json::json!({"repeat": "OFF"}));
        let answer = rig.actor.send(off).await.expect("send");
        assert!(
            matches!(answer, Err(ServiceError::Blocked(_))),
            "{answer:?}"
        );
        assert_eq!(2, heos.count("player/set_play_mode"));
        rig.telnet.send("ZMON");
        until("on", || media_state(&rig.events) == Some("PLAYING".into())).await;

        // Without HEOS in use, the command is `Blocked` and nothing is sent. The controller answers
        // OK.
        rig.telnet.send("SIDVD");
        until("DVD", || attr("media_title") == Some("DVD".into())).await;
        let off = send("repeat", serde_json::json!({"repeat": "OFF"}));
        let answer = rig.actor.send(off).await.expect("send");
        assert!(
            matches!(answer, Err(ServiceError::Blocked(_))),
            "{answer:?}"
        );
        assert_eq!(2, heos.count("player/set_play_mode"));
    })
    .await;
}

/// A command that goes to HEOS also ends a remote run in progress.
#[tokio::test]
async fn a_heos_command_stops_the_run_in_progress() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let rig = rig(answers_all, QUICK).await;
        until("HEOS asked", || heos.count("player/get_players") > 0).await;
        rig.telnet.send("PWON");
        rig.telnet.send("SINET");
        let attr = |name| entity_state(&rig.events, EntityKind::MediaPlayer, name);
        until("the HEOS title", || {
            attr("media_title") == Some("A Song".into())
        })
        .await;
        let params = serde_json::json!({ "sequence": ["cursor_up"], "repeat": 10, "delay": 200 });
        let run = Command::api(
            EntityKind::Remote,
            "send_cmd_sequence",
            params.as_object().cloned(),
        );
        rig.actor.send(run).await.expect("send").expect("run");
        until("the first step", || rig.telnet.count("MNCUP") >= 1).await;
        let pause = Command::api(EntityKind::MediaPlayer, "play_pause", None);
        rig.actor
            .send(pause)
            .await
            .expect("send")
            .expect("play_pause");
        assert!(heos.count("player/set_play_state") >= 1);
        let stopped = rig.telnet.count("MNCUP");
        // Time for steps that must not come.
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(rig.telnet.count("MNCUP") <= stopped + 1, "the run goes on");
    })
    .await;
}

#[tokio::test]
async fn the_first_states_of_a_connection_have_what_heos_plays() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        // The first read over HTTP gives the network source.
        let http = Fake::start(true).await;
        http.set_main_source("NET");
        let timeout = quick_http().request_timeout;
        let rig = rig_of(
            http,
            |_| cfg(),
            answers_all,
            timeout,
            |actor| {
                actor
                    .with_retry_delay(QUICK)
                    // Own limit: the wait for HEOS does not end at its limit in the test.
                    .with_first_emit_limit(Duration::from_secs(60))
            },
        )
        .await;
        until("the first states", || {
            media_state(&rig.events).is_some_and(|state| state != "UNAVAILABLE")
        })
        .await;
        let first = first_states(&rig.events);
        assert_eq!(Some(&Value::from("PLAYING")), first.get("state"));
        assert_eq!(Some(&Value::from("A Song")), first.get("media_title"));
        assert_eq!(Some(&Value::from("OFF")), first.get("repeat"));
        assert_eq!(Some(&Value::from(false)), first.get("shuffle"));
    })
    .await;
}

/// A rig on a network source whose HEOS port holds the answer to the player query back: HEOS
/// does not get ready. The first send of a connection waits `limit` at most for HEOS.
async fn rig_without_ready_heos(limit: Duration) -> (Rig, FakeHeos) {
    // The first read over HTTP gives the network source.
    let http = Fake::start(true).await;
    http.set_main_source("NET");
    rig_with_held_heos(http, limit).await
}

/// A rig on this fake receiver whose HEOS port holds the answer to the player query back: HEOS
/// does not get ready. The first send of a connection waits `limit` at most for HEOS. The HEOS
/// client waits [`HELD_HEOS_ANSWER_WAIT`] for an answer: until then, HEOS connects.
async fn rig_with_held_heos(http: Fake, limit: Duration) -> (Rig, FakeHeos) {
    let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
    heos.players().hold();
    let mut config = heos.config();
    config.command_timeout = HELD_HEOS_ANSWER_WAIT;
    TEST_HEOS.with(|slot| slot.set(Some(config)));
    let timeout = quick_http().request_timeout;
    let rig = rig_of(
        http,
        |_| cfg(),
        answers_all,
        timeout,
        |actor| {
            actor
                .with_retry_delay(QUICK)
                .with_first_emit_limit(limit)
                // Own limit: the timer starts no read over HTTP in the test. Only the test ends
                // reads.
                .with_poll_interval(Duration::from_secs(3600))
        },
    )
    .await;
    (rig, heos)
}

// Own limit: the answer wait of the HEOS client in tests that release the held player query.
// The query does not fail before the release, so HEOS connects until then.
const HELD_HEOS_ANSWER_WAIT: Duration = Duration::from_secs(60);

#[tokio::test]
async fn the_first_states_of_a_connection_come_at_the_time_limit_without_heos() {
    local(async {
        // Own limit: the wait for HEOS that the test lets end.
        let limit = Duration::from_millis(500);
        let start = Instant::now();
        let (rig, _heos) = rig_without_ready_heos(limit).await;
        until("the connection", || {
            status_count(&rig.events, DeviceStatus::Connected) == 1
        })
        .await;
        let early = states_after(&rig.events, DeviceStatus::Connected).is_some();
        // The wait starts after `start`: a check that ends before `start + limit` is before the end
        // of the wait. A later check shows nothing and is not used.
        if start.elapsed() < limit {
            assert!(!early, "states before the time limit");
        }
        until("the states of the connection", || {
            states_after(&rig.events, DeviceStatus::Connected).is_some()
        })
        .await;
        assert!(start.elapsed() >= limit);
        assert_first_states_without_heos(&rig.events);
    })
    .await;
}

/// The first send of the connection has all entities, and HEOS has given no title. The media
/// player has the state `ON`: the actor is new, so the controller has no state of a main zone
/// that is on (see `View::play_state_pending`).
fn assert_first_states_without_heos(events: &Mutex<Vec<DeviceEvent>>) {
    let (_, first) = marked_changes_of_connection(events, 1).remove(0);
    assert_all_entities(&kinds_of(&first));
    let player = attrs_of(&first, EntityKind::MediaPlayer).expect("media player");
    assert_eq!(Some(&Value::from("ON")), player.get("state"), "{player:?}");
    assert_ne!(Some(&Value::from("A Song")), player.get("media_title"));
}

#[tokio::test]
async fn a_disconnect_during_the_wait_for_heos_sends_the_states_of_the_connection_at_once() {
    local(async {
        // Own limit: the wait for HEOS does not end at its limit in the test.
        let (rig, _heos) = rig_without_ready_heos(Duration::from_secs(60)).await;
        until("the connection", || {
            status_count(&rig.events, DeviceStatus::Connected) == 1
        })
        .await;
        // The answers of the start plan sends. After the wait below, no send is planned.
        until_probe_idle(&rig).await;
        // Time for states that must not come.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(states_after(&rig.events, DeviceStatus::Connected).is_none());
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        until("the disconnect", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > 0
        })
        .await;
        // The entities keep the state of the connection.
        let kinds = states_after(&rig.events, DeviceStatus::Connected)
            .expect("event")
            .expect("states");
        assert_all_entities(&kinds);
        assert_eq!(
            Some(Value::from("ON")),
            first_states(&rig.events).get("state").cloned()
        );
    })
    .await;
}

#[tokio::test]
async fn a_disconnect_without_a_link_during_the_wait_for_heos_sends_the_unavailable_states() {
    local(async {
        // Own limit: the wait for HEOS does not end at its limit in the test.
        let (rig, _heos) = rig_without_ready_heos(Duration::from_secs(60)).await;
        until("the connection", || {
            status_count(&rig.events, DeviceStatus::Connected) == 1
        })
        .await;
        // Telnet goes down and the read over HTTP fails: no link is left.
        rig.http.reads().hold();
        rig.telnet.leave();
        until_async("the telnet link", || wants(&rig), |s| !s.telnet_up).await;
        rig.actor.send(FailPollRead).await.expect("send");
        // Time for states that must not come: the lost link plans a send, and it sends nothing
        // during the wait for HEOS.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(states_after(&rig.events, DeviceStatus::Connected).is_none());
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        until("the disconnect", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > 0
        })
        .await;
        let kinds = states_after(&rig.events, DeviceStatus::Connected)
            .expect("event")
            .expect("states");
        assert_all_entities(&kinds);
        assert_eq!(
            Some(Value::from("UNAVAILABLE")),
            first_states(&rig.events).get("state").cloned()
        );
    })
    .await;
}

#[tokio::test]
async fn a_lost_connection_during_the_wait_for_heos_sends_the_unavailable_states_only() {
    local(async {
        // Own limit: the wait for HEOS does not end at its limit in the test.
        let (rig, _heos) = rig_without_ready_heos(Duration::from_secs(60)).await;
        until("the connection", || {
            status_count(&rig.events, DeviceStatus::Connected) == 1
        })
        .await;
        // The answers of the start plan sends. After the wait below, no send is planned.
        until_probe_idle(&rig).await;
        // Time for states that must not come.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(states_after(&rig.events, DeviceStatus::Connected).is_none());
        rig.actor.send(LoseConnection).await.expect("lose");
        until("the unavailable states", || {
            states_after(&rig.events, DeviceStatus::Connected).is_some()
        })
        .await;
        // Time for more states that must not come.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let sent = marked_changes_of_connection(&rig.events, 1);
        let full: Vec<_> = sent
            .iter()
            .filter(|(_, changes)| kinds_of(changes).contains(&EntityKind::Remote))
            .collect();
        assert_eq!(1, full.len(), "{sent:?}");
        assert!(!full[0].0, "the unavailable states are marked");
        assert_all_entities(&kinds_of(&full[0].1));
        assert_eq!(
            Some(Value::from("UNAVAILABLE")),
            first_states(&rig.events).get("state").cloned()
        );
    })
    .await;
}

#[tokio::test]
async fn a_start_that_ends_during_the_wait_for_heos_sends_the_first_states_once_without_the_mark() {
    local(async {
        // Own limit: the wait for HEOS does not end at its limit in the test.
        let limit = Duration::from_secs(60);
        // The first read over HTTP gives the network source.
        let http = Fake::start(true).await;
        http.set_main_source("NET");
        let (rig, heos) = rig_with_held_heos(http, limit).await;
        until_probe_idle(&rig).await;
        // Time for states that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(states_after(&rig.events, DeviceStatus::Connected).is_none());
        heos.players().release();
        until("the states of the connection", || {
            states_after(&rig.events, DeviceStatus::Connected).is_some()
        })
        .await;
        until_quiet(&rig.events).await;
        let sends = marked_changes_of_connection(&rig.events, 1);
        let (pending, first) = &sends[0];
        assert!(!pending);
        assert_all_entities(&kinds_of(first));
        // The first states have what HEOS plays.
        let title = first_states(&rig.events).get("media_title").cloned();
        assert_eq!(Some(Value::from("A Song")), title);
        // No second send with all entities follows, and no send is marked.
        let all = kinds_of(first);
        let full = sends
            .iter()
            .filter(|(_, changes)| kinds_of(changes) == all)
            .count();
        assert_eq!(1, full, "{sends:?}");
        assert!(sends.iter().all(|(pending, _)| !pending), "{sends:?}");
    })
    .await;
}

#[tokio::test]
async fn a_change_to_network_audio_inside_the_time_limit_makes_the_sends_wait_for_heos() {
    local(async {
        // Own limit: the wait for HEOS does not end at its limit in the test.
        let limit = Duration::from_secs(60);
        // The first read over HTTP gives a source that is not network audio.
        let http = Fake::start(true).await;
        let (rig, heos) = rig_with_held_heos(http, limit).await;
        // The first states do not wait for HEOS.
        until_probe_idle(&rig).await;
        until_quiet(&rig.events).await;
        let sends = || changes_of_connection(&rig.events, 1);
        let before = sends().len();
        assert!(before > 0);
        assert_eq!(Some(Value::from("ON")), media_state(&rig.events));

        rig.telnet.send("SINET");
        // Time for states that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(before, sends().len());

        heos.players().release();
        let title = || entity_state(&rig.events, EntityKind::MediaPlayer, "media_title");
        until("the HEOS title", || title() == Some("A Song".into())).await;
        // The send at the end of the wait has all entities.
        let next = sends().remove(before);
        assert_all_entities(&kinds_of(&next));
    })
    .await;
}

#[tokio::test]
async fn a_change_to_network_audio_after_the_time_limit_does_not_make_the_sends_wait_for_heos() {
    local(async {
        // Own limit: the wait for HEOS can start only in this time. It is over before the change
        // of the source below.
        let limit = Duration::from_millis(100);
        // The first read over HTTP gives a source that is not network audio.
        let http = Fake::start(true).await;
        let (rig, _heos) = rig_with_held_heos(http, limit).await;
        until_probe_idle(&rig).await;
        // The wait below is longer than the time limit, and it starts after the connect.
        until_quiet(&rig.events).await;
        let sends = || changes_of_connection(&rig.events, 1);
        let before = sends().len();
        assert!(before > 0);

        // HEOS is not ready.
        rig.telnet.send("SINET");
        until("the states of the network source", || {
            sends().len() > before
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_change_after_the_time_limit_of_the_wait_for_heos_is_sent() {
    local(async {
        // Own limit: the wait for HEOS that the test lets end.
        let (rig, _heos) = rig_without_ready_heos(Duration::from_millis(300)).await;
        until("the states of the connection", || {
            states_after(&rig.events, DeviceStatus::Connected).is_some()
        })
        .await;
        until_probe_idle(&rig).await;
        let muted = || entity_state(&rig.events, EntityKind::MediaPlayer, "muted");
        assert_ne!(Some(Value::from(true)), muted());
        // HEOS is still not ready.
        rig.telnet.send("MUON");
        until("the mute", || muted() == Some(true.into())).await;
    })
    .await;
}

#[tokio::test]
async fn the_time_limit_of_the_wait_for_heos_sends_all_states_after_the_end_of_the_start() {
    local(async {
        // Own limit: the wait for HEOS that the test lets end. The start ends before it, also on a
        // slow machine. It is below `WAIT_LIMIT`, so that the wait for the states does not end first.
        let limit = Duration::from_secs(12);
        let (rig, _heos) = rig_without_ready_heos(limit).await;
        until_probe_idle(&rig).await;
        assert!(
            states_after(&rig.events, DeviceStatus::Connected).is_none(),
            "the time limit came before the end of the start"
        );
        until("the states of the connection", || {
            states_after(&rig.events, DeviceStatus::Connected).is_some()
        })
        .await;
        let (pending, first) = marked_changes_of_connection(&rig.events, 1).remove(0);
        assert!(!pending);
        assert_all_entities(&kinds_of(&first));
    })
    .await;
}

// Own limit: HEOS is opened again only after the limit of the wait for HEOS.
const LATE_HEOS_TRY: [Duration; 1] = [Duration::from_secs(3600)];

#[tokio::test]
async fn a_failed_heos_connect_without_a_try_in_the_time_limit_ends_the_wait() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        heos.players().hold();
        let mut config = heos.config();
        // Own limit: the answer wait of the HEOS client. The held player query fails after it. The
        // start ends before it, also on a slow machine. It is below `WAIT_LIMIT`, so that the wait
        // for the states does not end first.
        let answer_wait = Duration::from_secs(12);
        config.command_timeout = answer_wait;
        TEST_HEOS.with(|slot| slot.set(Some(config)));
        TEST_HEOS_WAITS.with(|slot| slot.set(&LATE_HEOS_TRY));
        // The first read over HTTP gives the network source.
        let http = Fake::start(true).await;
        http.set_main_source("NET");
        let timeout = quick_http().request_timeout;
        let rig = rig_of(
            http,
            |_| cfg(),
            answers_all,
            timeout,
            |actor| {
                actor
                    .with_retry_delay(QUICK)
                    // Own limit: the wait for HEOS does not end at its limit in the test.
                    .with_first_emit_limit(Duration::from_secs(60))
                    // Own limit: the timer starts no read over HTTP in the test.
                    .with_poll_interval(Duration::from_secs(3600))
            },
        )
        .await;
        // The answers of the start plan sends. They send nothing during the wait for HEOS.
        until_probe_idle(&rig).await;
        assert!(
            states_after(&rig.events, DeviceStatus::Connected).is_none(),
            "the HEOS connect failed before the end of the start"
        );
        until("the states of the connection", || {
            states_after(&rig.events, DeviceStatus::Connected).is_some()
        })
        .await;
        let (pending, first) = marked_changes_of_connection(&rig.events, 1).remove(0);
        assert!(!pending);
        assert_all_entities(&kinds_of(&first));
        // HEOS has given no title.
        let first = first_states(&rig.events);
        assert_eq!(Some(&Value::from("ON")), first.get("state"));
        assert_ne!(Some(&Value::from("A Song")), first.get("media_title"));
    })
    .await;
}

/// A rig on a network source whose HEOS port is closed: each HEOS connect is refused. The first
/// send of a connection waits `limit` at most for HEOS. Returns the rig, the HEOS port and the
/// time right before the connect.
async fn rig_with_closed_heos(limit: Duration) -> (Rig, u16, Instant) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("address").port();
    // A test that runs at the same time can take the free port. That is not likely.
    drop(listener);
    let mut config = FakeHeos::start("127.0.0.1", HeosItem::song())
        .await
        .config();
    config.port = port;
    TEST_HEOS.with(|slot| slot.set(Some(config)));
    // The first read over HTTP gives the network source.
    let http = Fake::start(true).await;
    http.set_main_source("NET");
    let timeout = quick_http().request_timeout;
    let mut connect_start = None;
    let rig = rig_of(
        http,
        |_| cfg(),
        answers_all,
        timeout,
        |actor| {
            // The rig connects right after it makes the actor.
            connect_start = Some(Instant::now());
            actor
                .with_retry_delay(QUICK)
                .with_first_emit_limit(limit)
                // Own limit: the timer starts no read over HTTP in the test.
                .with_poll_interval(Duration::from_secs(3600))
        },
    )
    .await;
    (rig, port, connect_start.expect("actor made"))
}

#[tokio::test]
async fn a_failed_heos_connect_with_a_try_in_the_time_limit_keeps_the_wait() {
    local(async {
        // Own limit: the wait for HEOS does not end at its limit in the test.
        let (rig, port, _) = rig_with_closed_heos(Duration::from_secs(60)).await;
        until("the connection", || {
            status_count(&rig.events, DeviceStatus::Connected) == 1
        })
        .await;
        let connect_timeout = TEST_HEOS
            .with(|slot| slot.get())
            .expect("config")
            .connect_timeout;
        // No state shows this end: the connect of the start has failed by then, also where a refused
        // connect ends only at the connect timeout (Windows). A fixed wait: if the end comes late, the
        // test checks less.
        tokio::time::sleep(connect_timeout + Duration::from_millis(200)).await;
        assert!(
            states_after(&rig.events, DeviceStatus::Connected).is_none(),
            "states after the failed HEOS connect"
        );
        let heos = FakeHeos::start_at(port, "127.0.0.1", HeosItem::song()).await;
        until("the states of the connection", || {
            states_after(&rig.events, DeviceStatus::Connected).is_some()
        })
        .await;
        assert!(heos.count("player/get_players") >= 1);
        let kinds = states_after(&rig.events, DeviceStatus::Connected)
            .expect("event")
            .expect("states");
        assert_all_entities(&kinds);
        let first = first_states(&rig.events);
        assert_eq!(Some(&Value::from("PLAYING")), first.get("state"));
        assert_eq!(Some(&Value::from("A Song")), first.get("media_title"));
    })
    .await;
}

#[tokio::test]
async fn a_heos_connect_that_keeps_failing_sends_the_first_states_at_the_time_limit() {
    local(async {
        // Own limit: the wait for HEOS that the test lets end. HEOS is tried again in it. It is much
        // longer than the connect, so states that do not wait come before `earliest`.
        let limit = Duration::from_secs(2);
        let (rig, _port, start) = rig_with_closed_heos(limit).await;
        until("the states of the connection", || {
            states_after(&rig.events, DeviceStatus::Connected).is_some()
        })
        .await;
        // The wait starts after `start`. It ends at the limit, or at a failed connect whose next try
        // comes after the limit.
        let earliest = limit.saturating_sub(TEST_HEOS_WAIT);
        assert!(start.elapsed() >= earliest, "{:?}", start.elapsed());
        assert_first_states_without_heos(&rig.events);
    })
    .await;
}

#[tokio::test]
async fn a_new_configuration_during_the_wait_for_heos_sends_no_states() {
    local(async {
        // Own limit: the wait for HEOS does not end at its limit in the test.
        let (rig, _heos) = rig_without_ready_heos(Duration::from_secs(60)).await;
        until("the connection", || {
            status_count(&rig.events, DeviceStatus::Connected) == 1
        })
        .await;
        until_probe_idle(&rig).await;
        // The configuration that the actor stored: the actor does not connect again.
        let stored = configs(&rig.events).pop().expect("configuration");
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(stored)))
            .await
            .expect("update");
        // Time for states that must not come.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(states_after(&rig.events, DeviceStatus::Connected).is_none());
    })
    .await;
}

#[tokio::test]
async fn an_item_that_still_plays_after_a_reconnect_keeps_its_position() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let http = Fake::start(true).await;
        http.set_main_source("NET");
        let rig = rig_on(http, |_| cfg(), answers_all, QUICK).await;
        until("the song", || !sends_with_title(&rig, "A Song").is_empty()).await;
        let first = sends_with_title(&rig, "A Song").remove(0);
        assert_eq!(Some(&Value::from(0)), first.get("media_position"));
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        until("the disconnect", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > 0
        })
        .await;
        let before = sends_with_title(&rig, "A Song").len();
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        until("the song of the new connection", || {
            sends_with_title(&rig, "A Song").len() > before
        })
        .await;
        let again = sends_with_title(&rig, "A Song").remove(before);
        assert!(again.get("media_position").is_none(), "{again:?}");
        assert!(again.get("media_duration").is_none(), "{again:?}");
    })
    .await;
}

/// After a reconnect, another item plays than at the last send. Until HEOS reports its
/// position, the media player has the position 0 and the length 0: the Remote shows no progress
/// bar. Then it has the position and the length that HEOS reports.
#[tokio::test]
async fn a_new_item_after_a_reconnect_has_no_length_until_heos_reports_the_position() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let rig = rig_at_100(&heos).await;
        let closed = status_count(&rig.events, DeviceStatus::Disconnected);
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        until("the disconnect", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > closed
        })
        .await;
        heos.play(HeosItem {
            song: "Another Song",
            ..HeosItem::song()
        });
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        until("the new song", || {
            !sends_with_title(&rig, "Another Song").is_empty()
        })
        .await;
        let first = sends_with_title(&rig, "Another Song").remove(0);
        assert_eq!(
            Some(&Value::from(0)),
            first.get("media_position"),
            "{first:?}"
        );
        assert_eq!(
            Some(&Value::from(0)),
            first.get("media_duration"),
            "{first:?}"
        );
        heos.progress(39_000, 240_000);
        until("the position of the new song", || {
            sends_with_title(&rig, "Another Song").iter().any(|attrs| {
                attrs.get("media_duration") == Some(&Value::from(240))
                    && attrs
                        .get("media_position")
                        .and_then(Value::as_u64)
                        .is_some_and(|position| position >= 39)
            })
        })
        .await;
    })
    .await;
}

/// Without a change of the HEOS position, `RefreshPosition` sends the media player only when HEOS
/// gave a position, and then with the position of now.
#[tokio::test]
async fn a_refresh_sends_only_a_known_position() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let http = Fake::start(true).await;
        http.set_main_source("NET");
        let rig = rig_on(http, |_| cfg(), answers_all, QUICK).await;
        let with_position = |from: usize| {
            player_sends(&rig)[from..]
                .iter()
                .filter(|attrs| attrs.contains_key("media_position"))
                .cloned()
                .collect::<Vec<_>>()
        };
        // The sound mode comes late in the start.
        until("the song and the sound mode", || {
            let sends = player_sends(&rig);
            sends
                .iter()
                .any(|a| a.get("media_title") == Some(&Value::from("A Song")))
                && sends
                    .iter()
                    .any(|a| a.get("sound_mode") == Some(&Value::from("DOLBY DIGITAL")))
        })
        .await;
        until_start_end(&rig).await;
        until_quiet(&rig.events).await;
        let before = player_sends(&rig).len();
        rig.actor
            .send(DeviceMsg::RefreshPosition)
            .await
            .expect("send");
        // Time for a send that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(before, player_sends(&rig).len());
        heos.progress(100_000, 200_000);
        until("the position", || !with_position(before).is_empty()).await;
        until_quiet(&rig.events).await;
        let known = player_sends(&rig).len();
        rig.actor
            .send(DeviceMsg::RefreshPosition)
            .await
            .expect("send");
        until("the refresh", || !with_position(known).is_empty()).await;
        let sent = &with_position(known)[0];
        let position = sent.get("media_position").and_then(Value::as_u64);
        assert!(position.is_some_and(|p| p >= 100), "{sent:?}");
        assert_eq!(Some(&Value::from(200)), sent.get("media_duration"));
    })
    .await;
}

/// While the main zone plays another source, `RefreshPosition` sends nothing, also with a known
/// HEOS position, when the HEOS position did not change.
#[tokio::test]
async fn a_refresh_on_another_source_sends_nothing() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let rig = rig_at_100(&heos).await;
        let before = player_sends(&rig).len();
        rig.telnet.send("SITV");
        until("the other source", || {
            player_sends(&rig)[before..]
                .iter()
                .any(|attrs| attrs.get("media_position") == Some(&Value::from(0)))
        })
        .await;
        until_quiet(&rig.events).await;
        let quiet = player_sends(&rig).len();
        rig.actor
            .send(DeviceMsg::RefreshPosition)
            .await
            .expect("send");
        // Time for a send that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(quiet, player_sends(&rig).len());
    })
    .await;
}

/// After a step of the wall clock, `RefreshPosition` takes the HEOS position again: the sent time
/// is in the last second before now.
#[tokio::test]
async fn a_refresh_after_a_step_of_the_wall_clock_sends_a_new_time() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let rig = rig_at_100(&heos).await;
        until_quiet(&rig.events).await;
        // The kept time is 2 s early: the wall clock moved 2 s forward.
        rig.actor
            .send(ShiftHeosWallTime(jiff::SignedDuration::from_secs(-2)))
            .await
            .expect("send");
        let before = player_sends(&rig).len();
        let refreshed = jiff::Timestamp::now();
        rig.actor
            .send(DeviceMsg::RefreshPosition)
            .await
            .expect("send");
        until("the refresh", || {
            player_sends(&rig)[before..]
                .iter()
                .any(|attrs| attrs.contains_key("media_position_updated_at"))
        })
        .await;
        let sent = player_sends(&rig)
            .into_iter()
            .skip(before)
            .find(|attrs| attrs.contains_key("media_position_updated_at"))
            .expect("a send with a time");
        assert_time_before_now(&sent);
        let time = sent["media_position_updated_at"]
            .as_str()
            .and_then(|time| time.parse::<jiff::Timestamp>().ok())
            .expect("a time");
        assert!(
            time + jiff::SignedDuration::from_secs(1) > refreshed,
            "{sent:?}"
        );
    })
    .await;
}

/// All sends of the media player.
fn player_sends(rig: &Rig) -> Vec<serde_json::Map<String, Value>> {
    let events = rig.events.lock().expect("lock");
    events
        .iter()
        .filter_map(|event| match event {
            DeviceEvent::Changes { changes, .. } => changes
                .iter()
                .find(|(kind, _)| *kind == EntityKind::MediaPlayer)
                .map(|(_, attrs)| attrs.clone()),
            _ => None,
        })
        .collect()
}

/// A rig with HEOS on network audio, at the position 100 s of the song.
async fn rig_at_100(heos: &FakeHeos) -> Rig {
    TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
    let http = Fake::start(true).await;
    http.set_main_source("NET");
    let rig = rig_on(http, |_| cfg(), answers_all, QUICK).await;
    rig.telnet.send("PWON");
    rig.telnet.send("SINET");
    until("the song", || !sends_with_title(&rig, "A Song").is_empty()).await;
    heos.progress(100_000, 200_000);
    until("the position", || {
        player_sends(&rig)
            .iter()
            .any(|attrs| attrs.get("media_position").and_then(Value::as_u64) >= Some(100))
    })
    .await;
    until_start_end(&rig).await;
    rig
}

/// Waits for the end of the start of the first connection. It sends all entities: it must not
/// come during a later check.
async fn until_start_end(rig: &Rig) {
    until("the end of the start", || {
        marked_changes_of_connection(&rig.events, 1)
            .iter()
            .any(|(start_pending, _)| !start_pending)
    })
    .await;
}

/// HEOS reports the song that plays again: with another picture, and after an item without
/// text. No send has a position, so it does not drop to 0.
#[tokio::test]
async fn the_same_heos_item_reported_again_sends_no_position() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let rig = rig_at_100(&heos).await;
        let start = player_sends(&rig).len();
        let other = "http://127.0.0.1/other.jpg";
        heos.play(HeosItem {
            image_url: other,
            ..HeosItem::song()
        });
        until("the other picture", || {
            player_sends(&rig)[start..]
                .iter()
                .any(|attrs| attrs.get("media_image_url") == Some(&Value::from(other)))
        })
        .await;
        let empty = player_sends(&rig).len();
        heos.play(HeosItem {
            song: "",
            artist: "",
            album: "",
            image_url: "",
            ..HeosItem::song()
        });
        until("the item without text", || {
            player_sends(&rig)[empty..]
                .iter()
                .any(|attrs| attrs.get("media_title").is_some_and(|t| t != "A Song"))
        })
        .await;
        let again = player_sends(&rig).len();
        heos.play(HeosItem::song());
        until("the song again", || {
            player_sends(&rig)[again..]
                .iter()
                .any(|attrs| attrs.get("media_title") == Some(&Value::from("A Song")))
        })
        .await;
        // HEOS clears the position at a new item.
        for attrs in &player_sends(&rig)[start..] {
            assert!(attrs.get("media_position").is_none(), "{attrs:?}");
            assert!(attrs.get("media_duration").is_none(), "{attrs:?}");
        }
    })
    .await;
}

/// HEOS reports an item with only a picture between two reports of the song that plays. No send
/// has a position, so it does not drop to 0, and the song stays the item to compare with.
#[tokio::test]
async fn an_item_with_only_a_picture_sends_no_position() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let rig = rig_at_100(&heos).await;
        let start = player_sends(&rig).len();
        let picture = "http://127.0.0.1/other.jpg";
        heos.play(HeosItem {
            song: "",
            artist: "",
            album: "",
            image_url: picture,
            ..HeosItem::song()
        });
        until("the item with only a picture", || {
            player_sends(&rig)[start..]
                .iter()
                .any(|attrs| attrs.get("media_image_url") == Some(&Value::from(picture)))
        })
        .await;
        let again = player_sends(&rig).len();
        heos.play(HeosItem::song());
        until("the song again", || {
            player_sends(&rig)[again..]
                .iter()
                .any(|attrs| attrs.get("media_title") == Some(&Value::from("A Song")))
        })
        .await;
        // HEOS clears the position at a new item.
        for attrs in &player_sends(&rig)[start..] {
            assert!(attrs.get("media_position").is_none(), "{attrs:?}");
            assert!(attrs.get("media_duration").is_none(), "{attrs:?}");
        }
    })
    .await;
}

/// A controller with one receiver that plays a song on HEOS, and the Remotes A and B. Both
/// subscribed the media player and read the states. A is in standby, and B keeps the receiver
/// connected. The position 150 s went out to B, and the media player does not change any more.
/// The cached time is more than 1 s old.
struct TwoRemotes {
    _heos: FakeHeos,
    _http: Fake,
    _telnet: crate::test_support::FakeTelnet,
    controller: crate::controller::test_util::TestController,
    a: crate::controller::test_util::TestRemote,
    b: crate::controller::test_util::TestRemote,
    /// The id of the media player.
    id: String,
}

impl TwoRemotes {
    /// `name` is the name of the test directory.
    async fn start(name: &str) -> Self {
        use crate::controller::R2EventMsg;
        use crate::controller::test_util::{connect, controller, entity_states};
        use crate::device::discovery::{TEST_BUILDER, TestBuilder};
        use crate::test_support::{
            FakeTelnet, quick_http_with_timeout, test_builder_with, test_telnet_config,
        };
        use uc_api::intg::ws::R2Event;
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let http = Fake::start(true).await;
        http.set_main_source("NET");
        let telnet = FakeTelnet::start(answers_all).await;
        let (http_port, telnet_port) = (http.port(), telnet.port);
        let setup: TestBuilder = std::rc::Rc::new(move |_, builder| {
            test_builder_with(http_port, test_telnet_config(telnet_port), builder)
                .http_config(quick_http_with_timeout(quick_http().request_timeout))
        });
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        let config = serde_json::to_string(&[cfg()]).expect("json");
        let controller = controller(name, Some(&config));
        let id = format!("media_player.{}", cfg().id);
        let (a, b) = (
            connect(&controller, "a").await,
            connect(&controller, "b").await,
        );
        for ws_id in ["a", "b"] {
            subscribe(&controller, ws_id, &id).await;
        }
        // The sound mode comes late in the start. Its send has the position too.
        let sent = |name: &str, value: &str| {
            a.filter("entity_change")
                .iter()
                .any(|data| data["attributes"][name] == value)
        };
        until("the song and the sound mode at A", || {
            sent("media_title", "A Song") && sent("sound_mode", "DOLBY DIGITAL")
        })
        .await;
        for remote in [&a, &b] {
            entity_states(&controller, remote).await;
        }
        heos.progress(100_000, 200_000);
        until("the position at A", || {
            positions(&a, &id).iter().any(|(p, _)| *p >= 100)
        })
        .await;
        let standby = R2EventMsg {
            ws_id: "a".into(),
            event: R2Event::EnterStandby,
        };
        controller.send(standby).await.expect("send");
        heos.progress(150_000, 200_000);
        until("the position at B", || {
            positions(&b, &id).iter().any(|(p, _)| *p >= 150)
        })
        .await;
        // HEOS can send more changes after the position. They must not come after the step of
        // the test.
        until_async(
            "the media player at B to stop changing",
            || async {
                let before = b.filter("entity_change").len();
                // Part of the time check: no change in this time.
                tokio::time::sleep(Duration::from_millis(500)).await;
                (before, b.filter("entity_change").len())
            },
            |(before, after)| before == after,
        )
        .await;
        crate::controller::test_util::settle(&controller, &[&a, &b]).await;
        let rig = Self {
            _heos: heos,
            _http: http,
            _telnet: telnet,
            controller,
            a,
            b,
            id,
        };
        rig.age_cache().await;
        rig
    }

    /// Make the cached time of the position more than 1 s old: a cached time then fails the
    /// check of [`Self::until_new_time`]. A send of the cache with the position counted on passes
    /// it.
    async fn age_cache(&self) {
        // Part of the time check: the cached time is more than 1 s before the next step.
        tokio::time::sleep(Duration::from_millis(1100)).await;
    }

    /// Wait until `remote` gets the media player with a position of at least 150 s and a time
    /// less than 1 s before `since`, or later. A sent time is the moment at which HEOS was at the
    /// whole second of the position, so it can be up to 1 s before the send. Only the
    /// `entity_change` events from index `from` on are read.
    async fn until_new_time(
        &self,
        remote: &crate::controller::test_util::TestRemote,
        from: usize,
        since: jiff::Timestamp,
    ) {
        until("a position with a new time", || {
            positions(remote, &self.id)[from..]
                .iter()
                .any(|(p, at)| *p >= 150 && *at + jiff::SignedDuration::from_secs(1) > since)
        })
        .await;
    }

    /// Wait for a send of the actor that must not come, then check that `remote` has `count`
    /// `entity_change` events of the media player with a position.
    async fn assert_position_sends(
        &self,
        remote: &crate::controller::test_util::TestRemote,
        count: usize,
    ) {
        // Part of the time check: time for a send of the actor that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        crate::controller::test_util::settle(&self.controller, &[remote]).await;
        assert_eq!(count, positions(remote, &self.id).len());
    }

    /// True if the last `get_entity_states` answer at `remote` has the media player with a
    /// position and time as in [`Self::until_new_time`].
    fn answer_has_new_time(
        &self,
        remote: &crate::controller::test_util::TestRemote,
        since: jiff::Timestamp,
    ) -> bool {
        remote
            .last("entity_states")
            .as_array()
            .expect("list")
            .iter()
            .filter(|state| state["entity_id"] == self.id.as_str())
            .any(|state| {
                let attrs = &state["attributes"];
                let at = attrs["media_position_updated_at"]
                    .as_str()
                    .and_then(|text| text.parse::<jiff::Timestamp>().ok());
                attrs["media_position"].as_u64().is_some_and(|p| p >= 150)
                    && at.is_some_and(|at| at + jiff::SignedDuration::from_secs(1) > since)
            })
    }
}

/// Subscribe the Remote `ws_id` to the entity `id`.
async fn subscribe(controller: &actix::Addr<crate::controller::Controller>, ws_id: &str, id: &str) {
    use crate::controller::test_util::request;
    use uc_api::intg::ws::R2Request;
    let ids = serde_json::json!({ "entity_ids": [id] });
    request(controller, ws_id, R2Request::SubscribeEvents, Some(ids))
        .await
        .expect("subscribe");
}

/// The positions of the `entity_change` events of the media player `id` at `remote`, with
/// their times.
fn positions(
    remote: &crate::controller::test_util::TestRemote,
    id: &str,
) -> Vec<(u64, jiff::Timestamp)> {
    remote
        .filter("entity_change")
        .iter()
        .filter(|data| data["entity_id"] == id)
        .filter_map(|data| {
            let attrs = &data["attributes"];
            let position = attrs["media_position"].as_u64()?;
            let at = attrs["media_position_updated_at"].as_str()?.parse().ok()?;
            Some((position, at))
        })
        .collect()
}

/// When A wakes up with `exit_standby`, the cached position has the time of an older send, and
/// A does not count on from it. A gets the cached state with the position counted on, with a time
/// less than 1 s before the wake-up. The position of the actor after `RefreshPosition` has the
/// same start, so it is not sent again.
#[tokio::test]
async fn a_remote_that_wakes_up_gets_the_position_with_a_new_time() {
    local(async {
        use crate::controller::R2EventMsg;
        use uc_api::intg::ws::R2Event;
        let rig = TwoRemotes::start("wake-position").await;
        let from = positions(&rig.a, &rig.id).len();
        let wake = jiff::Timestamp::now();
        let exit = R2EventMsg {
            ws_id: "a".into(),
            event: R2Event::ExitStandby,
        };
        rig.controller.send(exit).await.expect("send");
        rig.until_new_time(&rig.a, from, wake).await;
        rig.assert_position_sends(&rig.a, from + 1).await;
    })
    .await;
}

/// A wakes up with a `get_entity_states` request: the answer has the position counted on, with a
/// time less than 1 s before the wake-up. The position of the actor after `RefreshPosition` has
/// the same start, so it is not sent as an event.
#[tokio::test]
async fn a_remote_that_wakes_up_with_a_request_gets_the_position_with_a_new_time() {
    local(async {
        use crate::controller::test_util::entity_states;
        let rig = TwoRemotes::start("wake-request-position").await;
        let from = positions(&rig.a, &rig.id).len();
        let wake = jiff::Timestamp::now();
        entity_states(&rig.controller, &rig.a).await;
        assert!(rig.answer_has_new_time(&rig.a, wake));
        rig.assert_position_sends(&rig.a, from).await;
    })
    .await;
}

/// A new session sends no `connect` event. The answer to its first `get_entity_states` has the
/// position counted on, with a time less than 1 s before the request. The position of the actor
/// after `RefreshPosition` has the same start, so it is not sent as an event.
#[tokio::test]
async fn a_new_session_gets_the_position_with_a_new_time() {
    local(async {
        use crate::controller::test_util::{connect, entity_states};
        let rig = TwoRemotes::start("session-position").await;
        let c = connect(&rig.controller, "c").await;
        subscribe(&rig.controller, "c", &rig.id).await;
        let read = jiff::Timestamp::now();
        entity_states(&rig.controller, &c).await;
        assert!(rig.answer_has_new_time(&c, read));
        rig.assert_position_sends(&c, 0).await;
    })
    .await;
}

/// A Remote that read the states and subscribes the media player later gets the cached state
/// with the position counted on, with a time less than 1 s before the subscribe. The position of
/// the actor after `RefreshPosition` at the first read and at the subscribe has the same start,
/// so no Remote gets it again.
#[tokio::test]
async fn a_subscribe_of_the_media_player_gets_the_position_with_a_new_time() {
    local(async {
        use crate::controller::test_util::{connect, entity_states};
        let rig = TwoRemotes::start("subscribe-position").await;
        let c = connect(&rig.controller, "c").await;
        subscribe(&rig.controller, "c", &format!("remote.{}", cfg().id)).await;
        let from_b = positions(&rig.b, &rig.id).len();
        entity_states(&rig.controller, &c).await;
        rig.age_cache().await;
        let from_c = positions(&c, &rig.id).len();
        let subscribed = jiff::Timestamp::now();
        subscribe(&rig.controller, "c", &rig.id).await;
        rig.until_new_time(&c, from_c, subscribed).await;
        rig.assert_position_sends(&c, from_c + 1).await;
        rig.assert_position_sends(&rig.b, from_b).await;
    })
    .await;
}

/// The sends of the media player with all attributes that have this title.
fn sends_with_title(rig: &Rig, title: &str) -> Vec<serde_json::Map<String, Value>> {
    let events = rig.events.lock().expect("lock");
    events
        .iter()
        .filter_map(|event| match event {
            DeviceEvent::Changes { changes, .. } => changes
                .iter()
                .find(|(kind, attrs)| {
                    *kind == EntityKind::MediaPlayer
                        && attrs.get("media_title") == Some(&Value::from(title))
                })
                .map(|(_, attrs)| attrs.clone()),
            _ => None,
        })
        .collect()
}

/// The actor gives each position the time at which HEOS was at it: a time that is not after now.
#[tokio::test]
async fn a_position_that_heos_reports_is_sent_with_its_time() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let rig = rig(answers_all, QUICK).await;
        until("HEOS asked", || heos.count("player/get_players") > 0).await;
        rig.telnet.send("PWON");
        rig.telnet.send("SINET");
        until("the song", || !sends_with_title(&rig, "A Song").is_empty()).await;
        // The sends with this position and the length of 200 s.
        let with_position = |position: u64| {
            sends_with_title(&rig, "A Song")
                .into_iter()
                .filter(|attrs| {
                    // The song plays: a late send counts on by a second.
                    let sent = attrs.get("media_position").and_then(Value::as_u64);
                    sent.is_some_and(|p| p == position || p == position + 1)
                        && attrs.get("media_duration") == Some(&Value::from(200))
                })
                .collect::<Vec<_>>()
        };
        for position in [100, 0] {
            heos.progress(position * 1000, 200_000);
            until("the position", || !with_position(position).is_empty()).await;
            let moved = with_position(position).remove(0);
            assert_time_before_now(&moved);
        }
    })
    .await;
}

#[tokio::test]
async fn a_send_while_heos_plays_has_the_counted_position() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let rig = rig(answers_all, QUICK).await;
        until("HEOS asked", || heos.count("player/get_players") > 0).await;
        rig.telnet.send("PWON");
        rig.telnet.send("SINET");
        until("the song", || !sends_with_title(&rig, "A Song").is_empty()).await;
        let length = |attrs: &serde_json::Map<String, Value>| {
            attrs.get("media_duration") == Some(&Value::from(200))
        };
        heos.progress(100_000, 200_000);
        until("the position", || {
            sends_with_title(&rig, "A Song").iter().any(length)
        })
        .await;
        // Part of the time check: HEOS reports no new position, so the next send counts on from 100.
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let before = sends_with_title(&rig, "A Song").len();
        rig.telnet.send("PSTONE CTRL ON");
        until("the next send", || {
            sends_with_title(&rig, "A Song").len() > before
        })
        .await;
        let next = sends_with_title(&rig, "A Song").remove(before);
        let position = next["media_position"].as_u64().unwrap_or_default();
        // A slow test run can send later.
        assert!((101..=110).contains(&position), "{next:?}");
        assert!(length(&next), "{next:?}");
        assert_time_before_now(&next);
    })
    .await;
}

/// `attrs` has a `media_position_updated_at` that is not after now.
fn assert_time_before_now(attrs: &serde_json::Map<String, Value>) {
    let time = attrs["media_position_updated_at"]
        .as_str()
        .and_then(|time| time.parse::<jiff::Timestamp>().ok());
    assert!(
        time.is_some_and(|time| time <= jiff::Timestamp::now()),
        "{attrs:?}"
    );
}

#[tokio::test]
async fn a_position_that_heos_reports_right_after_a_track_change_is_kept() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let rig = rig(answers_all, QUICK).await;
        until("HEOS asked", || heos.count("player/get_players") > 0).await;
        rig.telnet.send("PWON");
        rig.telnet.send("SINET");
        until("the song", || !sends_with_title(&rig, "A Song").is_empty()).await;
        let length = |attrs: &serde_json::Map<String, Value>, secs: u64| {
            attrs.get("media_duration") == Some(&Value::from(secs))
        };
        heos.progress(100_000, 200_000);
        until("the position of the song", || {
            sends_with_title(&rig, "A Song")
                .iter()
                .any(|a| length(a, 200))
        })
        .await;
        // The position comes before the answer with the new item.
        heos.play(HeosItem {
            song: "Another Song",
            ..HeosItem::song()
        });
        heos.progress(1000, 240_000);
        // The send with the position can still have the title of the item before.
        until("the length of the new item", || {
            ["A Song", "Another Song"]
                .iter()
                .any(|title| sends_with_title(&rig, title).iter().any(|a| length(a, 240)))
        })
        .await;
        until("the new title", || {
            !sends_with_title(&rig, "Another Song").is_empty()
        })
        .await;
        let new = sends_with_title(&rig, "Another Song");
        assert!(
            new.iter().all(|a| !length(a, 0) && !length(a, 200)),
            "{new:?}"
        );
    })
    .await;
}

#[tokio::test]
async fn a_new_heos_item_gets_the_position_0_and_keeps_it_until_heos_reports_one() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let rig = rig(answers_all, QUICK).await;
        until("HEOS asked", || heos.count("player/get_players") > 0).await;
        rig.telnet.send("PWON");
        rig.telnet.send("SINET");
        until("the song", || !sends_with_title(&rig, "A Song").is_empty()).await;
        heos.play(HeosItem::station());
        until("the station", || {
            !sends_with_title(&rig, "A Stream").is_empty()
        })
        .await;
        let first = sends_with_title(&rig, "A Stream").remove(0);
        assert_eq!(Some(&Value::from(0)), first.get("media_position"));
        assert_eq!(Some(&Value::from(0)), first.get("media_duration"));
        assert!(first["media_position_updated_at"].is_null(), "{first:?}");
        // The next send of the same item has no position: the fake reports none.
        rig.telnet.send("PSTONE CTRL ON");
        until("the next send", || {
            sends_with_title(&rig, "A Stream").len() > 1
        })
        .await;
        let next = sends_with_title(&rig, "A Stream").remove(1);
        assert!(next.get("media_position").is_none(), "{next:?}");
        assert!(next.get("media_duration").is_none(), "{next:?}");
    })
    .await;
}

#[tokio::test]
async fn the_media_player_shows_heos_on_network_audio() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let rig = rig(answers_all, QUICK).await;
        until("HEOS asked", || heos.count("player/get_players") > 0).await;
        rig.telnet.send("PWON");
        rig.telnet.send("SINET");
        let title = || entity_state(&rig.events, EntityKind::MediaPlayer, "media_title");
        until("the HEOS title", || title() == Some("A Song".into())).await;
        assert_eq!(Some("PLAYING".into()), media_state(&rig.events));

        let command = Command::api(EntityKind::MediaPlayer, "play_pause", None);
        rig.actor.send(command).await.expect("send").expect("pause");
        assert!(
            heos.received()
                .iter()
                .any(|l| l == "player/set_play_state?pid=7&state=pause")
        );
        heos.play(HeosItem {
            state: "pause",
            ..HeosItem::song()
        });
        until("paused", || {
            media_state(&rig.events) == Some("PAUSED".into())
        })
        .await;

        // Another source: HEOS is not shown.
        rig.telnet.send("SIDVD");
        until("the source name", || title() == Some("DVD".into())).await;
        assert_eq!(Some("ON".into()), media_state(&rig.events));
    })
    .await;
}

#[tokio::test]
async fn heos_is_not_asked_below_comm_api_version_0301() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let http = Fake::start_with_info(
            b"<Device_Info><CommApiVers>0300</CommApiVers><ModelName>AVR-X2100W</ModelName>\
            <DeviceZones>2</DeviceZones><MacAddress>0123456789AB</MacAddress></Device_Info>",
        )
        .await;
        let rig = rig_on(http, |_| cfg(), answers_all, QUICK).await;
        until("connected", || {
            rig.events.lock().expect("lock").iter().any(|event| {
                matches!(event, DeviceEvent::Status { status, .. } if *status == DeviceStatus::Connected)
            })
        })
        .await;
        // Time for HEOS commands that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(Vec::<String>::new(), heos.received());
    })
    .await;
}

#[tokio::test]
async fn heos_without_the_player_is_used_when_the_player_comes() {
    local(async {
        let heos = FakeHeos::start("192.0.2.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let rig = rig(answers_all, QUICK).await;
        until("HEOS asked", || heos.count("player/get_players") > 0).await;
        rig.telnet.send("PWON");
        rig.telnet.send("SINET");
        // The fake tells the client that the players changed.
        heos.move_player("127.0.0.1");
        let title = || entity_state(&rig.events, EntityKind::MediaPlayer, "media_title");
        until("the HEOS title", || title() == Some("A Song".into())).await;
    })
    .await;
}

#[tokio::test]
async fn a_heos_command_without_an_answer_does_not_hold_up_the_receiver_commands() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        // The HEOS client waits longer than the driver.
        let mut patient = heos.config();
        patient.command_timeout = Duration::from_secs(20);
        patient.slow_command_limit = Duration::from_secs(20);
        TEST_HEOS.with(|slot| slot.set(Some(patient)));
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        rig.telnet.send("SINET");
        let title = || entity_state(&rig.events, EntityKind::MediaPlayer, "media_title");
        until("the HEOS title", || title() == Some("A Song".into())).await;
        heos.hang();
        let command = |cmd_id: &str| Command::api(EntityKind::MediaPlayer, cmd_id, None);
        let start = Instant::now();
        let pause = async {
            let result = rig.actor.send(command("play_pause")).await;
            (result, start.elapsed())
        };
        let mute = async {
            let result = rig.actor.send(command("mute_toggle")).await;
            (result, start.elapsed())
        };
        let ((pause, paused_after), (mute, muted_after)) = tokio::join!(pause, mute);
        mute.expect("send").expect("mute");
        assert!(muted_after < Duration::from_secs(2), "{muted_after:?}");
        // The driver gives up after 5 s.
        assert_eq!(Err(ServiceError::Timeout), pause.expect("send"));
        assert!(
            (Duration::from_secs(5)..Duration::from_secs(7)).contains(&paused_after),
            "{paused_after:?}"
        );
        until("mute sent", || rig.telnet.count("MUON") >= 1).await;
    })
    .await;
}

#[tokio::test]
async fn heos_is_opened_again_when_the_receiver_connects_again() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let rig = rig(answers_all, QUICK).await;
        until("HEOS connected", || heos.count("player/get_players") >= 1).await;
        let reads = heos.count("player/get_players");
        let connected = status_count(&rig.events, DeviceStatus::Connected);
        // A new poll setting connects to the receiver again, as after a lost connection.
        let cfg = DeviceConfig {
            signal_poll_secs: Some(5),
            ..cfg()
        };
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(cfg)))
            .await
            .expect("update");
        until("connected again", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        // The `Avr` owns the HEOS connection: a new one opens HEOS again.
        until("HEOS connected again", || {
            heos.count("player/get_players") > reads
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_failed_first_heos_connect_is_tried_again() {
    local(async {
        // A closed port: HEOS refuses the first connects, then the fake opens on that port.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("address").port();
        drop(listener);
        let mut config = FakeHeos::start("127.0.0.1", HeosItem::song())
            .await
            .config();
        config.port = port;
        TEST_HEOS.with(|slot| slot.set(Some(config)));
        let rig = rig(answers_all, QUICK).await;
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) >= 1
        })
        .await;
        rig.telnet.send("PWON");
        rig.telnet.send("SINET");
        // No state shows this end: the connect of the start has failed by then, also where a refused
        // connect ends only at the connect timeout (Windows). A fixed wait: if the end comes late, the
        // test checks less.
        tokio::time::sleep(config.connect_timeout + Duration::from_millis(200)).await;
        let heos = FakeHeos::start_at(port, "127.0.0.1", HeosItem::song()).await;
        let title = || entity_state(&rig.events, EntityKind::MediaPlayer, "media_title");
        until("the HEOS title", || title() == Some("A Song".into())).await;
        assert!(heos.count("player/get_players") >= 1);
    })
    .await;
}

#[tokio::test]
async fn the_heos_client_is_new_after_a_disconnect() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let rig = rig(answers_all, QUICK).await;
        until("HEOS connected", || heos.count("player/get_players") >= 1).await;
        let reads = heos.count("player/get_players");
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        until("disconnected", || {
            status_count(&rig.events, DeviceStatus::Disconnected) >= 1
        })
        .await;
        let connected = status_count(&rig.events, DeviceStatus::Connected);
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        until("connected again", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        // At standby, the HEOS connections can break without notice: new ones are opened.
        until("HEOS connected again", || {
            heos.count("player/get_players") > reads
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_disconnect_closes_heos_gracefully() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let rig = rig(answers_all, QUICK).await;
        until("HEOS connected", || {
            heos.count("player/get_players") >= 1
                && heos.count("system/register_for_change_events") >= 1
        })
        .await;
        let open = heos.connections();
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        // The actor drops the `Avr`, and the library closes HEOS gracefully in the background.
        until_with(
            "HEOS closed",
            || heos.graceful_closes() + heos.other_closes() >= open,
            || {
                format!(
                    "{open} open, {} graceful, {} other",
                    heos.graceful_closes(),
                    heos.other_closes()
                )
            },
        )
        .await;
        assert_eq!(0, heos.other_closes());
    })
    .await;
}

/// A rig whose receiver holds the answer to the sound mode query of the start back: the start
/// waits for it until the hold is released, at most about 4 s after the connect. The main zone is on if `power_on`. The first read over HTTP
/// gives the network source if `net`. HEOS plays `item`. With `held_heos`, HEOS holds the answer
/// to the player query back and does not get ready. The first send of the connection waits
/// `limit` at most for HEOS.
async fn heos_rig_with_held_start(
    power_on: bool,
    net: bool,
    item: HeosItem,
    held_heos: bool,
    limit: Duration,
) -> (Rig, FakeHeos, Hold) {
    let heos = FakeHeos::start("127.0.0.1", item).await;
    let mut config = heos.config();
    if held_heos {
        heos.players().hold();
        config.command_timeout = HELD_HEOS_ANSWER_WAIT;
    }
    TEST_HEOS.with(|slot| slot.set(Some(config)));
    let http = Fake::start(power_on).await;
    if net {
        http.set_main_source("NET");
    }
    let answers = move |line: &str| {
        if !power_on && line == "PW?" {
            vec!["PWSTANDBY".into()]
        } else {
            answers_all(line)
        }
    };
    let (rig, hold) = held_start_rig(http, answers, |actor| {
        actor
            .with_retry_delay(QUICK)
            .with_first_emit_limit(limit)
            // Own limit: the timer starts no read over HTTP in the test.
            .with_poll_interval(Duration::from_secs(3600))
    })
    .await;
    (rig, heos, hold)
}

/// The media player of the first send of the connection `nth`, once it came, with its mark.
async fn first_player(rig: &Rig, nth: usize) -> (bool, serde_json::Map<String, Value>) {
    until("the first states", || {
        !marked_changes_of_connection(&rig.events, nth).is_empty()
    })
    .await;
    let (pending, first) = marked_changes_of_connection(&rig.events, nth).remove(0);
    let player = attrs_of(&first, EntityKind::MediaPlayer).expect("media player");
    (pending, player.clone())
}

/// Close the connection with a [`DeviceMsg::Disconnect`], so the entities keep their state, and
/// connect again: a wake-up from standby.
async fn wake_up(rig: &Rig) {
    let closed = status_count(&rig.events, DeviceStatus::Disconnected);
    rig.actor
        .send(DeviceMsg::Disconnect)
        .await
        .expect("disconnect");
    until("the disconnect", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > closed
    })
    .await;
    rig.actor.send(DeviceMsg::Connect).await.expect("connect");
}

#[tokio::test]
async fn the_state_during_the_start_goes_out_unless_the_controller_has_an_on_state() {
    local(async {
        // Own limit: the wait for HEOS that the test lets end. The start waits much longer.
        let (rig, _heos, _hold) = heos_rig_with_held_start(
            true,
            true,
            HeosItem::song(),
            true,
            Duration::from_millis(200),
        )
        .await;
        // The controller has no state of a main zone that is on: the first state goes out.
        let (pending, player) = first_player(&rig, 1).await;
        assert!(pending);
        assert_eq!(Some(&Value::from("ON")), player.get("state"), "{player:?}");
        wake_up(&rig).await;
        let (pending, player) = first_player(&rig, 2).await;
        assert!(pending);
        assert_eq!(None, player.get("state"), "{player:?}");
        // The controller gets `UNAVAILABLE`: the state of the next connection goes out.
        rig.actor.send(LoseConnection).await.expect("lose");
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        let (pending, player) = first_player(&rig, 3).await;
        assert!(pending);
        assert_eq!(Some(&Value::from("ON")), player.get("state"), "{player:?}");
    })
    .await;
}

#[tokio::test]
async fn a_wake_up_on_a_network_source_sends_no_state_until_heos_or_the_end_of_the_start() {
    local(async {
        // Own limit: the wait for HEOS that the test lets end. The start waits much longer.
        let (rig, heos, hold) = heos_rig_with_held_start(
            true,
            true,
            HeosItem::song(),
            true,
            Duration::from_millis(200),
        )
        .await;
        first_player(&rig, 1).await;
        wake_up(&rig).await;
        let (pending, player) = first_player(&rig, 2).await;
        assert!(pending);
        assert_eq!(None, player.get("state"), "{player:?}");
        assert!(player.contains_key("source"), "{player:?}");
        hold.release();
        until("the end of the start", || {
            marked_changes_of_connection(&rig.events, 2)
                .iter()
                .any(|(pending, _)| !pending)
        })
        .await;
        let sends = marked_changes_of_connection(&rig.events, 2);
        for (pending, changes) in &sends {
            let state = attrs_of(changes, EntityKind::MediaPlayer).and_then(|a| a.get("state"));
            if *pending {
                assert_eq!(None, state, "{changes:?}");
            }
        }
        // The send at the end of the start has the state of the receiver.
        let (_, end) = sends.iter().find(|(pending, _)| !pending).expect("end");
        let state = attrs_of(end, EntityKind::MediaPlayer).and_then(|a| a.get("state"));
        assert_eq!(Some(&Value::from("ON")), state);

        // The next wake-up: the play state of HEOS goes out before the end of the start.
        hold.hold();
        wake_up(&rig).await;
        let (pending, player) = first_player(&rig, 3).await;
        assert!(pending);
        assert_eq!(None, player.get("state"), "{player:?}");
        heos.players().release();
        until("the play state of HEOS", || {
            player_states(&rig, 3).contains(&(true, Some(Value::from("PLAYING"))))
        })
        .await;
    })
    .await;
}

/// The media player states of the sends of the connection `nth`, with their marks.
fn player_states(rig: &Rig, nth: usize) -> Vec<(bool, Option<Value>)> {
    marked_changes_of_connection(&rig.events, nth)
        .iter()
        .map(|(pending, changes)| {
            let attrs = attrs_of(changes, EntityKind::MediaPlayer);
            (*pending, attrs.and_then(|a| a.get("state")).cloned())
        })
        .collect()
}

#[tokio::test]
async fn a_heos_stop_during_the_start_sends_the_state_on() {
    local(async {
        let stopped = HeosItem {
            state: "stop",
            ..HeosItem::song()
        };
        // Own limit: the wait for HEOS does not end at its limit in the test.
        let (rig, _heos, _hold) =
            heos_rig_with_held_start(true, true, stopped, false, Duration::from_secs(60)).await;
        first_player(&rig, 1).await;
        // After a wake-up, the controller has a state that it could keep.
        wake_up(&rig).await;
        let (pending, player) = first_player(&rig, 2).await;
        assert!(pending);
        assert_eq!(Some(&Value::from("ON")), player.get("state"), "{player:?}");
    })
    .await;
}

#[tokio::test]
async fn a_source_that_is_not_network_audio_sends_its_state_during_the_start() {
    local(async {
        // Own limit: the wait for HEOS does not end at its limit in the test.
        let (rig, _heos, _hold) =
            heos_rig_with_held_start(true, false, HeosItem::song(), true, Duration::from_secs(60))
                .await;
        first_player(&rig, 1).await;
        // After a wake-up, the controller has a state that it could keep.
        wake_up(&rig).await;
        let (pending, player) = first_player(&rig, 2).await;
        assert!(pending);
        assert_eq!(Some(&Value::from("ON")), player.get("state"), "{player:?}");
    })
    .await;
}

#[tokio::test]
async fn a_power_off_during_the_start_after_a_wake_up_sends_the_state_off() {
    local(async {
        // Own limit: the wait for HEOS that the test lets end. The start waits much longer.
        let (rig, _heos, _hold) = heos_rig_with_held_start(
            true,
            true,
            HeosItem::song(),
            true,
            Duration::from_millis(200),
        )
        .await;
        first_player(&rig, 1).await;
        wake_up(&rig).await;
        let (_, player) = first_player(&rig, 2).await;
        assert_eq!(None, player.get("state"), "{player:?}");
        rig.telnet.send("ZMOFF");
        until("the send of the power off", || {
            player_states(&rig, 2).len() > 1
        })
        .await;
        // The send is not marked while the main zone is off.
        assert_eq!(
            (false, Some(Value::from("OFF"))),
            player_states(&rig, 2).swap_remove(1)
        );
    })
    .await;
}

#[tokio::test]
async fn a_power_on_during_the_start_after_a_wake_up_with_the_receiver_off_sends_the_state() {
    local(async {
        // Own limit: the wait for HEOS that the test lets end. The start waits much longer.
        let (rig, _heos, _hold) = heos_rig_with_held_start(
            false,
            true,
            HeosItem::song(),
            true,
            Duration::from_millis(200),
        )
        .await;
        let (_, player) = first_player(&rig, 1).await;
        assert_eq!(Some(&Value::from("OFF")), player.get("state"), "{player:?}");
        // The controller has the state off: a power on must not be kept back.
        wake_up(&rig).await;
        let (_, player) = first_player(&rig, 2).await;
        assert_eq!(Some(&Value::from("OFF")), player.get("state"), "{player:?}");
        rig.telnet.send("PWON");
        rig.telnet.send("ZMON");
        until("the state on", || {
            player_states(&rig, 2).contains(&(true, Some(Value::from("ON"))))
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_pause_during_the_start_after_a_wake_up_sends_the_state_paused() {
    local(async {
        // Own limit: the wait for HEOS that the test lets end. The start waits much longer.
        let (rig, _heos, _hold) = heos_rig_with_held_start(
            true,
            true,
            HeosItem::song(),
            true,
            Duration::from_millis(200),
        )
        .await;
        first_player(&rig, 1).await;
        wake_up(&rig).await;
        let (_, player) = first_player(&rig, 2).await;
        assert_eq!(None, player.get("state"), "{player:?}");
        // Network audio plays: a pause command pauses it.
        for line in ["NSE0Now Playing", "NSE1A Title"] {
            rig.telnet.send(line);
        }
        until("the title", || {
            entity_state(&rig.events, EntityKind::MediaPlayer, "media_title")
                == Some("A Title".into())
        })
        .await;
        let command = Command::api(EntityKind::MediaPlayer, "play_pause", None);
        rig.actor.send(command).await.expect("send").expect("pause");
        until("the state paused", || {
            player_states(&rig, 2).contains(&(true, Some(Value::from("PAUSED"))))
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_resume_during_the_start_after_a_wake_up_sends_the_state_playing() {
    local(async {
        // Own limit: the wait for HEOS that the test lets end. The start waits much longer.
        let (rig, _heos, _hold) = heos_rig_with_held_start(
            true,
            true,
            HeosItem::song(),
            true,
            Duration::from_millis(200),
        )
        .await;
        first_player(&rig, 1).await;
        wake_up(&rig).await;
        let (_, player) = first_player(&rig, 2).await;
        assert_eq!(None, player.get("state"), "{player:?}");
        // Network audio plays: the first command pauses it, the second one plays it again.
        for line in ["NSE0Now Playing", "NSE1A Title"] {
            rig.telnet.send(line);
        }
        until("the title", || {
            entity_state(&rig.events, EntityKind::MediaPlayer, "media_title")
                == Some("A Title".into())
        })
        .await;
        let command = || Command::api(EntityKind::MediaPlayer, "play_pause", None);
        rig.actor
            .send(command())
            .await
            .expect("send")
            .expect("pause");
        until("the state paused", || {
            player_states(&rig, 2).contains(&(true, Some(Value::from("PAUSED"))))
        })
        .await;
        rig.actor
            .send(command())
            .await
            .expect("send")
            .expect("play");
        until("the state playing", || {
            player_states(&rig, 2).contains(&(true, Some(Value::from("PLAYING"))))
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_stop_during_the_start_after_a_wake_up_sends_the_state() {
    local(async {
        // Own limit: the wait for HEOS that the test lets end. The start waits much longer.
        let (rig, _heos, _hold) = heos_rig_with_held_start(
            true,
            true,
            HeosItem::song(),
            true,
            Duration::from_millis(200),
        )
        .await;
        first_player(&rig, 1).await;
        wake_up(&rig).await;
        let (_, player) = first_player(&rig, 2).await;
        assert_eq!(None, player.get("state"), "{player:?}");
        // HEOS is not ready: the command goes to the receiver.
        let command = Command::api(EntityKind::MediaPlayer, "stop", None);
        rig.actor.send(command).await.expect("send").expect("stop");
        until("the state on", || {
            player_states(&rig, 2).contains(&(true, Some(Value::from("ON"))))
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn after_the_first_state_of_a_connection_each_send_during_the_start_has_the_state() {
    local(async {
        // Own limit: the wait for HEOS that the test lets end. The start waits much longer.
        let (rig, _heos, _hold) = heos_rig_with_held_start(
            true,
            true,
            HeosItem::song(),
            true,
            Duration::from_millis(200),
        )
        .await;
        first_player(&rig, 1).await;
        wake_up(&rig).await;
        let (_, player) = first_player(&rig, 2).await;
        assert_eq!(None, player.get("state"), "{player:?}");
        // A power cycle: the states off and on go out.
        rig.telnet.send("ZMOFF");
        until("the state off", || {
            player_states(&rig, 2).contains(&(false, Some(Value::from("OFF"))))
        })
        .await;
        rig.telnet.send("ZMON");
        until("the state on", || {
            player_states(&rig, 2).contains(&(true, Some(Value::from("ON"))))
        })
        .await;
        // The controller has the state on again, and HEOS still has no play state.
        let sends = player_states(&rig, 2).len();
        rig.telnet.send("NSE1A Title");
        until("the title", || player_states(&rig, 2).len() > sends).await;
        let (pending, state) = player_states(&rig, 2).pop().expect("send");
        assert!(pending);
        assert!(state.is_some(), "{state:?}");
    })
    .await;
}
