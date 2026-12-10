// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of the HEOS link against a fake receiver and a fake HEOS port.

use super::tests::test_hooks::{FailPollRead, LoseConnection};
use super::tests::{
    QUICK, Rig, answers_all, assert_all_entities, cfg, changes_of_connection, configs,
    entity_state, first_states, kinds_of, marked_changes_of_connection, media_state, rig, rig_of,
    rig_on, states_after, status_count, until_probe_idle, until_quiet, wants,
};
use crate::config_store::DeviceConfig;
use crate::device::heos::TEST_HEOS;
use crate::device::{Command, Connect, DeviceEvent, DeviceStatus, Disconnect, UpdateConfig};
use crate::entities::EntityKind;
use crate::errors::ServiceError;
use crate::test_support::{Fake, FakeHeos, HeosItem, quick_http, until, until_async, until_with};
use serde_json::Value;
use std::time::{Duration, Instant};

#[actix::test]
async fn repeat_and_shuffle_go_to_heos_until_their_deadline() {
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
        Command::new(
            EntityKind::MediaPlayer,
            cmd_id.into(),
            params.as_object().cloned(),
        )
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
        deadline: tokio::time::Instant::now(),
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
}

#[actix::test]
async fn the_first_states_of_a_connection_have_what_heos_plays() {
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

#[actix::test]
async fn the_first_states_of_a_connection_come_at_the_time_limit_without_heos() {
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
    let kinds = states_after(&rig.events, DeviceStatus::Connected)
        .expect("event")
        .expect("states");
    assert_all_entities(&kinds);
    // HEOS has given no title.
    let first = first_states(&rig.events);
    assert_eq!(Some(&Value::from("ON")), first.get("state"));
    assert_ne!(Some(&Value::from("A Song")), first.get("media_title"));
}

#[actix::test]
async fn a_disconnect_during_the_wait_for_heos_sends_the_states_of_the_connection_at_once() {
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
    rig.actor.send(Disconnect).await.expect("disconnect");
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
}

#[actix::test]
async fn a_disconnect_without_a_link_during_the_wait_for_heos_sends_the_unavailable_states() {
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
    rig.actor.send(Disconnect).await.expect("disconnect");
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
}

#[actix::test]
async fn a_lost_connection_during_the_wait_for_heos_sends_the_unavailable_states_only() {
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
}

#[actix::test]
async fn a_start_that_ends_during_the_wait_for_heos_sends_the_first_states_once_without_the_mark() {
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
}

#[actix::test]
async fn a_change_to_network_audio_inside_the_time_limit_makes_the_sends_wait_for_heos() {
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
}

#[actix::test]
async fn a_change_to_network_audio_after_the_time_limit_does_not_make_the_sends_wait_for_heos() {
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
}

#[actix::test]
async fn a_change_after_the_time_limit_of_the_wait_for_heos_is_sent() {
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
}

#[actix::test]
async fn the_time_limit_of_the_wait_for_heos_sends_all_states_after_the_end_of_the_start() {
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
}

#[actix::test]
async fn a_failed_heos_connect_ends_the_wait_and_sends_the_first_states() {
    let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
    heos.players().hold();
    let mut config = heos.config();
    // Own limit: the answer wait of the HEOS client. The held player query fails after it. The
    // start ends before it, also on a slow machine. It is below `WAIT_LIMIT`, so that the wait
    // for the states does not end first.
    let answer_wait = Duration::from_secs(12);
    config.command_timeout = answer_wait;
    TEST_HEOS.with(|slot| slot.set(Some(config)));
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
}

#[actix::test]
async fn a_new_configuration_during_the_wait_for_heos_sends_no_states() {
    // Own limit: the wait for HEOS does not end at its limit in the test.
    let (rig, _heos) = rig_without_ready_heos(Duration::from_secs(60)).await;
    until("the connection", || {
        status_count(&rig.events, DeviceStatus::Connected) == 1
    })
    .await;
    until_probe_idle(&rig).await;
    // The configuration that the actor stored: the actor does not connect again.
    let stored = configs(&rig.events).pop().expect("configuration");
    rig.actor.send(UpdateConfig(stored)).await.expect("update");
    // Time for states that must not come.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(states_after(&rig.events, DeviceStatus::Connected).is_none());
}

#[actix::test]
async fn an_item_that_still_plays_after_a_reconnect_keeps_its_position() {
    let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
    TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
    let http = Fake::start(true).await;
    http.set_main_source("NET");
    let rig = rig_on(http, |_| cfg(), answers_all, QUICK).await;
    until("the song", || !sends_with_title(&rig, "A Song").is_empty()).await;
    let first = sends_with_title(&rig, "A Song").remove(0);
    assert_eq!(Some(&Value::from(0)), first.get("media_position"));
    rig.actor.send(Disconnect).await.expect("disconnect");
    until("the disconnect", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > 0
    })
    .await;
    let before = sends_with_title(&rig, "A Song").len();
    rig.actor.send(Connect).await.expect("connect");
    until("the song of the new connection", || {
        sends_with_title(&rig, "A Song").len() > before
    })
    .await;
    let again = sends_with_title(&rig, "A Song").remove(before);
    assert!(again.get("media_position").is_none(), "{again:?}");
    assert!(again.get("media_duration").is_none(), "{again:?}");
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

#[actix::test]
async fn a_position_that_heos_reports_is_sent_without_a_time() {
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
        assert!(moved["media_position_updated_at"].is_null(), "{moved:?}");
    }
}

#[actix::test]
async fn a_send_while_heos_plays_has_the_counted_position() {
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
    assert!(next["media_position_updated_at"].is_null(), "{next:?}");
}

#[actix::test]
async fn a_position_that_heos_reports_right_after_a_track_change_is_kept() {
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
}

#[actix::test]
async fn a_new_heos_item_gets_the_position_0_and_keeps_it_until_heos_reports_one() {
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
}

#[actix::test]
async fn the_media_player_shows_heos_on_network_audio() {
    let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
    TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
    let rig = rig(answers_all, QUICK).await;
    until("HEOS asked", || heos.count("player/get_players") > 0).await;
    rig.telnet.send("PWON");
    rig.telnet.send("SINET");
    let title = || entity_state(&rig.events, EntityKind::MediaPlayer, "media_title");
    until("the HEOS title", || title() == Some("A Song".into())).await;
    assert_eq!(Some("PLAYING".into()), media_state(&rig.events));

    let command = Command::new(EntityKind::MediaPlayer, "play_pause".into(), None);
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
}

#[actix::test]
async fn heos_is_not_asked_below_comm_api_version_0301() {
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
}

#[actix::test]
async fn heos_without_the_player_is_used_when_the_player_comes() {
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
}

#[actix::test]
async fn a_heos_command_without_an_answer_does_not_hold_up_the_receiver_commands() {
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
    let command = |cmd_id: &str| Command::new(EntityKind::MediaPlayer, cmd_id.into(), None);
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
}

#[actix::test]
async fn heos_is_opened_again_when_the_receiver_connects_again() {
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
    rig.actor.send(UpdateConfig(cfg)).await.expect("update");
    until("connected again", || {
        status_count(&rig.events, DeviceStatus::Connected) > connected
    })
    .await;
    // The `Avr` owns the HEOS connection: a new one opens HEOS again.
    until("HEOS connected again", || {
        heos.count("player/get_players") > reads
    })
    .await;
}

#[actix::test]
async fn a_failed_first_heos_connect_is_tried_again() {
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
}

#[actix::test]
async fn the_heos_client_is_new_after_a_disconnect() {
    let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
    TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
    let rig = rig(answers_all, QUICK).await;
    until("HEOS connected", || heos.count("player/get_players") >= 1).await;
    let reads = heos.count("player/get_players");
    rig.actor.send(Disconnect).await.expect("disconnect");
    until("disconnected", || {
        status_count(&rig.events, DeviceStatus::Disconnected) >= 1
    })
    .await;
    let connected = status_count(&rig.events, DeviceStatus::Connected);
    rig.actor.send(Connect).await.expect("connect");
    until("connected again", || {
        status_count(&rig.events, DeviceStatus::Connected) > connected
    })
    .await;
    // At standby, the HEOS connections can break without notice: new ones are opened.
    until("HEOS connected again", || {
        heos.count("player/get_players") > reads
    })
    .await;
}

#[actix::test]
async fn a_disconnect_closes_heos_gracefully() {
    let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
    TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
    let rig = rig(answers_all, QUICK).await;
    until("HEOS connected", || {
        heos.count("player/get_players") >= 1
            && heos.count("system/register_for_change_events") >= 1
    })
    .await;
    let open = heos.connections();
    rig.actor.send(Disconnect).await.expect("disconnect");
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
}
