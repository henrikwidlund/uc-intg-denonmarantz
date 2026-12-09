// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of the HEOS link against a fake receiver and a fake HEOS port.

use super::tests::{
    QUICK, answers_all, cfg, entity_state, first_states, media_state, rig, rig_of, rig_on,
    status_count,
};
use crate::config_store::DeviceConfig;
use crate::device::heos::TEST_HEOS;
use crate::device::{Command, Connect, DeviceEvent, DeviceStatus, Disconnect, UpdateConfig};
use crate::entities::EntityKind;
use crate::errors::ServiceError;
use crate::test_support::{Fake, FakeHeos, HeosItem, quick_http, until, until_with};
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
    // The limit does not end the hold in the time of the test.
    let timeout = quick_http().request_timeout;
    let rig = rig_of(
        http,
        |_| cfg(),
        answers_all,
        timeout,
        |actor| {
            actor
                .with_retry_delay(QUICK)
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
fn sends_with_title(rig: &super::tests::Rig, title: &str) -> Vec<serde_json::Map<String, Value>> {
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
