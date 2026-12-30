// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of connect, reconnect, look up and close against a fake receiver.

use super::DenonActor;
use super::connect::{DISCONNECT_WAIT, TelnetWake, jitter, reconnect_wait, retry_policy};
use super::ctx::Ctx;
use super::tests::Event;
use super::tests::test_hooks::{
    CurrentAvr, FailPollRead, HoldCommandLock, LoseConnection, Refreshing, Run, RunCtx, Wants,
};
use super::tests::{
    Changes, FAKE_MAC, FAKE_SERIAL, PORT_PAGE, QUICK, Rig, TELNET_SETUP, VIDEO_PAGE, answers_all,
    assert_all_entities, attrs_of, avr_on, cfg, changes_count, changes_of_connection,
    channel_actor, closed_port, collector, configs, connect_http_only, connect_http_only_to,
    disconnect, dynamic_eq_queries_after_the_start, end_connect, entity_state, failed_connect_rig,
    fake_info, first_states, forward, held_start_rig, http_actor_with_timeout, kinds_of,
    leaves_out_the_dynamic_eq, local, lock_free, marked_changes_after,
    marked_changes_of_connection, media_state, on_port, open, probe_status, rig, rig_on_timeout,
    rig_with, setup_change_during_the_disconnect_wait, states_after, status_count, stored_info,
    until_probe_idle, until_quiet, wants,
};
use crate::config_store::{self, DeviceConfig};
use crate::device::discovery::{
    self, Known, TEST_BUILDER, TEST_DISCOVERY, TEST_SIGNAL_CHECKS, TestBuilder,
};
use crate::device::{Command, DeviceAddr, DeviceEvent, DeviceMsg, DeviceStatus};
use crate::entities::sensor::EMPTY;
use crate::entities::{EntityKind, SelectKind, SensorKind};
use crate::test_support::{
    Fake, FakeTelnet, FakeWeb, WAIT_LIMIT, plain_listener, quick_http_with_timeout, test_builder,
    test_telnet_config, until, until_async, until_with,
};
use denon_marantz::{Brand, DiscoveredReceiver, Info, ReceiverType, TypeProof};
use serde_json::Value;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;
use ucr_integration::supervisor::RetryPolicy;

#[tokio::test]
async fn a_disconnect_drops_the_receiver_at_once() {
    local(async {
        // A query has no answer: the start waits 60 s before it asks again.
        let rig = rig(leaves_out_the_dynamic_eq, Duration::from_secs(60)).await;
        dynamic_eq_queries_after_the_start(&rig).await;
        let avr = rig
            .actor
            .send(CurrentAvr)
            .await
            .expect("send")
            .expect("avr");
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        until("the receiver is dropped", || avr.upgrade().is_none()).await;
    })
    .await;
}

#[tokio::test]
async fn a_lost_telnet_connection_is_read_over_http_and_read_again_when_it_is_back() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let (reads, queries) = (rig.http.app_commands(), rig.telnet.count("SLP?"));
        rig.telnet.close();
        // While telnet is down, the state is read over HTTP.
        until("a read over HTTP", || rig.http.app_commands() > reads).await;
        // The library connects again, and the driver reads all values once more.
        until("a new connection", || rig.telnet.connections() >= 2).await;
        until("the read after the reconnect", || {
            rig.telnet.count("SLP?") > queries
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_disconnect_during_the_read_after_a_telnet_reconnect_drops_the_receiver_at_once() {
    local(async {
        let http = Fake::start(true).await;
        let rig =
            rig_on_timeout(http, |_| cfg(), answers_all, QUICK, Duration::from_secs(30)).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        // The start tasks of the library read the state too: let them end first.
        until_probe_idle(&rig).await;
        // Reads of the state get no answer for 60 s from now on.
        rig.http.set_read_delay(Duration::from_secs(60));
        rig.telnet.close();
        until("a new connection", || rig.telnet.connections() >= 2).await;
        until_async(
            "the read after the reconnect",
            || async { rig.actor.send(Refreshing).await.expect("send") },
            |refreshing| *refreshing,
        )
        .await;
        let avr = rig
            .actor
            .send(CurrentAvr)
            .await
            .expect("send")
            .expect("avr");
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        until("the receiver is dropped", || avr.upgrade().is_none()).await;
    })
    .await;
}

#[tokio::test]
async fn a_reconnect_asks_for_each_group_of_the_start_once() {
    local(async {
        let rig = rig(answers_all, Duration::from_secs(60)).await;
        let first = dynamic_eq_queries_after_the_start(&rig).await;
        assert_eq!(1, first);
        rig.telnet.close();
        until("a new connection", || rig.telnet.connections() >= 2).await;
        // The library asks for its groups again. The driver adds its own groups, not these.
        until_relinked(&rig).await;
        for query in ["PSTONE CTRL ?", "PSDYNEQ ?"] {
            until(query, || rig.telnet.count(query) >= 2).await;
        }
        // Time for a third query that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(2, rig.telnet.count("PSTONE CTRL ?"));
        assert_eq!(2, rig.telnet.count("PSDYNEQ ?"));
    })
    .await;
}

#[tokio::test]
async fn a_receiver_with_a_new_address_is_found_by_its_serial_number() {
    local(async {
        const OLD: &str = "localhost";
        const NEW: &str = "127.0.0.1";
        let (old_http, old_telnet) = (
            Fake::start(true).await,
            FakeTelnet::start(answers_all).await,
        );
        let (new_http, new_telnet) = (
            Fake::start(true).await,
            FakeTelnet::start(answers_all).await,
        );
        let old = (old_http.port(), old_telnet.port);
        let new = (new_http.port(), new_telnet.port);
        let setup: TestBuilder = Rc::new(move |host, builder| {
            let (http, telnet) = if host == NEW { new } else { old };
            test_builder(http, telnet, builder)
        });
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        let mut found = DiscoveredReceiver::new(NEW, Brand::Denon, "Denon");
        found.serial_number = Some("SERIAL0000001".into());
        found.type_proof = TypeProof::Read;
        TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(vec![found]));
        let events = Arc::new(Mutex::new(Vec::new()));
        let cfg = DeviceConfig {
            address: OLD.into(),
            ..cfg()
        };
        let actor = DenonActor::new("SERIAL0000001".into(), cfg, collector(&events))
            .with_retry_delay(QUICK)
            .with_poll_interval(QUICK)
            .start();
        actor.send(DeviceMsg::Connect).await.expect("connect");
        until("the first read", || old_telnet.count("SLP?") >= 1).await;

        old_http.leave();
        old_telnet.leave();
        // Three failed reads over HTTP, the old address again, then the search.
        let found = || {
            events
                .lock()
                .expect("lock")
                .iter()
                .any(|event| matches!(event, Event::Config { cfg, .. } if cfg.address == NEW))
        };
        let detail = || {
            let statuses: Vec<_> = events
                .lock()
                .expect("lock")
                .iter()
                .filter_map(|event| match event {
                    Event::Status { status, .. } => Some(*status),
                    _ => None,
                })
                .collect();
            format!(
                "statuses: {statuses:?}. Reads over HTTP: old {}, new {}. \
                Telnet connections: old {}, new {}",
                old_http.app_commands(),
                new_http.app_commands(),
                old_telnet.connections(),
                new_telnet.connections()
            )
        };
        until_with("the new address", found, detail).await;
        until("the new connection", || new_telnet.connections() >= 1).await;
        // The address is saved with the receiver values. They are stored without the host.
        let first = configs(&events)
            .into_iter()
            .find(|c| c.address == NEW)
            .expect("saved");
        assert!(first.info().is_some_and(|i| i.host.is_empty()));
        // The old address was a host name: it is kept.
        assert_eq!(Some(OLD), first.host.as_deref());
    })
    .await;
}

#[tokio::test]
async fn the_host_name_is_resolved_when_the_stored_address_fails() {
    local(async {
        const STORED: &str = "::1";
        const RESOLVED: &str = "127.0.0.1";
        let (http, telnet) = (
            Fake::start(true).await,
            FakeTelnet::start(answers_all).await,
        );
        let live = (http.port(), telnet.port);
        // Nothing answers at the stored address: port 1 is closed.
        let setup: TestBuilder = Rc::new(move |host, builder| {
            let (http, telnet) = if host == RESOLVED { live } else { (1, 1) };
            test_builder(http, telnet, builder)
        });
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
        let events = Arc::new(Mutex::new(Vec::new()));
        let cfg = DeviceConfig {
            address: STORED.into(),
            host: Some("localhost".into()),
            ..cfg()
        };
        let actor = DenonActor::new("SERIAL0000001".into(), cfg, collector(&events))
            .with_retry_delay(QUICK)
            .start();
        actor.send(DeviceMsg::Connect).await.expect("connect");
        until("the new address", || {
            configs(&events).iter().any(|c| c.address == RESOLVED)
        })
        .await;
        until("the connection", || telnet.connections() >= 1).await;
        let saved = configs(&events)
            .into_iter()
            .find(|c| c.address == RESOLVED)
            .expect("saved");
        assert_eq!(Some("localhost"), saved.host.as_deref());
    })
    .await;
}

/// An actor that is connected to a fake receiver whose telnet port is closed. Gives the
/// actor, the fake receiver and the socket of the telnet port. Pass the port on to a fake telnet
/// port later, with [`open`].
async fn connected_without_telnet() -> (DeviceAddr, Fake, tokio::net::TcpSocket) {
    let http = Fake::start(true).await;
    // A port where no connect succeeds until it is opened.
    let (socket, telnet_port) = closed_port();
    let http_port = http.port();
    let setup: TestBuilder =
        Rc::new(move |_, builder| test_builder(http_port, telnet_port, builder));
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    let events = Arc::new(Mutex::new(Vec::new()));
    let actor = DenonActor::new("SERIAL0000001".into(), cfg(), collector(&events))
        .with_retry_delay(Duration::from_secs(60))
        .start();
    actor.send(DeviceMsg::Connect).await.expect("connect");
    until("connected", || {
        status_count(&events, DeviceStatus::Connected) == 1
    })
    .await;
    (actor, http, socket)
}

// The library does not try again when the start cannot open telnet, for example while the network
// of the Remote is not ready after wake-up.
#[tokio::test]
async fn telnet_opens_when_the_port_answers_after_the_start() {
    local(async {
        let (_actor, _http, socket) = connected_without_telnet().await;
        // Only orders the steps: the port opens some time after the start.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let telnet = FakeTelnet::start(answers_all).await;
        open(socket, telnet.port);
        until("telnet", || telnet.connections() >= 1).await;
        until("the extra values", || telnet.count("PV?") >= 1).await;
    })
    .await;
}

#[tokio::test]
async fn standby_stops_the_telnet_tries() {
    local(async {
        let (actor, _http, socket) = connected_without_telnet().await;
        actor.send(DeviceMsg::Disconnect).await.expect("disconnect");
        let telnet = FakeTelnet::start(answers_all).await;
        open(socket, telnet.port);
        // Time for a connect that must not come: the fast tries would connect within 50 ms.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(0, telnet.connections());
    })
    .await;
}

#[tokio::test]
async fn a_connect_during_the_disconnect_wait_keeps_the_connection_like_a_new_one() {
    local(async {
        let http = Fake::start(true).await;
        let http_port = http.port();
        let setup: TestBuilder = Rc::new(move |_, builder| test_builder(http_port, 1, builder));
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        let events = Arc::new(Mutex::new(Vec::new()));
        let cfg = DeviceConfig {
            use_telnet: false,
            ..cfg()
        };
        let actor = DenonActor::new("SERIAL0000001".into(), cfg, collector(&events))
            .with_poll_interval(QUICK)
            .start();
        actor.send(DeviceMsg::Connect).await.expect("connect");
        // The connect also reads the receiver: the poll is checked after it.
        until("the connect", || {
            status_count(&events, DeviceStatus::Connected) > 0
        })
        .await;
        let connected = http.app_commands();
        until("the first poll", || http.app_commands() > connected).await;
        let command = Command::api(EntityKind::MediaPlayer, "off", None);
        let disconnects = status_count(&events, DeviceStatus::Disconnected);
        // The disconnect waits for the command, and the connect comes during that wait.
        let sent = actor.send(command);
        actor.do_send(DeviceMsg::Disconnect);
        actor.do_send(DeviceMsg::Connect);
        sent.await.expect("send").expect("off");
        // Time for a close that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            status_count(&events, DeviceStatus::Disconnected) == disconnects,
            "the connection was closed"
        );
        let before = http.app_commands();
        until("more polls", || http.app_commands() >= before + 3).await;
        // A failed read shows the entities as unavailable before the driver searches the receiver
        // again.
        http.leave();
        until("unavailable", || {
            media_state(&events) == Some(Value::from("UNAVAILABLE"))
        })
        .await;
        assert!(
            status_count(&events, DeviceStatus::Disconnected) == disconnects,
            "the entities were not unavailable before the search"
        );
    })
    .await;
}

/// A disconnect, a connect and a disconnect while a command runs: only the wait of the last
/// disconnect closes the connection. The close comes after [`DISCONNECT_WAIT`], while the command
/// still holds the command lock.
#[tokio::test]
async fn the_wait_of_an_earlier_disconnect_does_not_close_the_connection() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
        rig.actor
            .send(HoldCommandLock(Duration::from_secs(30)))
            .await
            .expect("hold");
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        // Part of the time check: the second wait starts 1 s after the first one.
        tokio::time::sleep(Duration::from_secs(1)).await;
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        let second = Instant::now();
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        // The first wait ends after 2 s, the second one after 3 s.
        // Part of the time check: the check comes between the two ends.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(
            disconnected,
            status_count(&rig.events, DeviceStatus::Disconnected),
            "closed by the first wait"
        );
        until("the close", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
        })
        .await;
        // The close comes at the limit of the second wait, long before the lock is free.
        let waited = second.elapsed();
        assert!(waited >= DISCONNECT_WAIT, "{waited:?}");
        assert!(!lock_free(&rig).await, "the close waited for the lock");
    })
    .await;
}

/// Wait until the command lock is free. A disconnect wait that waits for the lock gets it first,
/// so it has ended then.
async fn until_lock_free(rig: &Rig) {
    until_async("the free command lock", || lock_free(rig), |free| *free).await;
}

#[tokio::test]
async fn a_connect_after_a_setup_change_in_the_disconnect_wait_connects_again() {
    local(async {
        let (rig, connected) = setup_change_during_the_disconnect_wait().await;
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        until("connected again", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        // The end of the wait keeps the new connection. The wait ends when it got the lock.
        let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
        until_lock_free(&rig).await;
        // Time for a close that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            disconnected,
            status_count(&rig.events, DeviceStatus::Disconnected)
        );
    })
    .await;
}

/// The close at the end of the wait drops the setup change: a connect in a later wait keeps the
/// connection.
#[tokio::test]
async fn a_setup_change_in_a_disconnect_wait_that_closes_does_not_reconnect_later() {
    local(async {
        let (rig, connected) = setup_change_during_the_disconnect_wait().await;
        let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
        until("the close", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
        })
        .await;
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        until("connected again", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        let connected = status_count(&rig.events, DeviceStatus::Connected);
        let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
        rig.actor
            .send(HoldCommandLock(Duration::from_millis(500)))
            .await
            .expect("hold");
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        until_lock_free(&rig).await;
        // Time for a close that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            disconnected,
            status_count(&rig.events, DeviceStatus::Disconnected)
        );
        assert_eq!(
            connected,
            status_count(&rig.events, DeviceStatus::Connected)
        );
    })
    .await;
}

/// A port that holds the first connection without an answer and passes the others to `target`.
async fn hang_first(target: u16) -> u16 {
    hang_first_n(target, 1).await.0
}

/// A port that holds the first `n` connections without an answer and passes the others to
/// `target`. Also gives the number of connections so far.
async fn hang_first_n(target: u16, n: usize) -> (u16, Arc<AtomicUsize>) {
    let (listener, port) = plain_listener("127.0.0.1").await;
    let connections = Arc::new(AtomicUsize::new(0));
    let counted = connections.clone();
    tokio::spawn(async move {
        let mut held = Vec::with_capacity(n.min(8));
        while let Ok((socket, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::Relaxed);
            if held.len() < n {
                held.push(socket);
                continue;
            }
            tokio::spawn(forward(socket, target));
        }
    });
    (port, connections)
}

/// Builders for the HTTP port `port`. A request waits longer than [`discovery::STALL_MIN`], so that
/// the time limit of the connect ends it first.
fn stalling_builder(port: u16) {
    let setup: TestBuilder = Rc::new(move |_, builder| {
        test_builder(port, 1, builder).http_config(quick_http_with_timeout(Duration::from_secs(5)))
    });
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
}

#[tokio::test]
async fn a_stalled_connect_is_started_again() {
    local(async {
        let http = Fake::start(true).await;
        let port = hang_first(http.port()).await;
        stalling_builder(port);
        let mut stall = discovery::Stall::new(Some(Duration::from_millis(10)));
        let start = Instant::now();
        // Own limit: the deadline given to the identify; the test does not reach it.
        let deadline = start + discovery::NETWORK_RETRY_TIMEOUT;
        let avr = discovery::identify_retry("127.0.0.1", None, deadline, &mut stall)
            .await
            .expect("identify");
        assert!(start.elapsed() >= discovery::STALL_MIN);
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(ReceiverType::AvrX, avr.info().receiver_type);
    })
    .await;
}

#[tokio::test]
async fn a_stalled_start_is_started_again() {
    local(async {
        let http = Fake::start(true).await;
        let port = hang_first(http.port()).await;
        let avr = Arc::new(avr_on(&http, port, Duration::ZERO).await);
        let mut stall = discovery::Stall::new(Some(Duration::from_millis(10)));
        let start = Instant::now();
        // Own limit: the deadline given to the start; the test does not reach it.
        let deadline = start + discovery::NETWORK_RETRY_TIMEOUT;
        let (_started, took) = discovery::start_retry(&avr, false, deadline, &mut stall)
            .await
            .expect("start");
        assert!(start.elapsed() >= discovery::STALL_MIN);
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(took < discovery::STALL_MIN, "{took:?}");
    })
    .await;
}

#[tokio::test]
async fn a_connect_without_a_short_last_time_has_no_limit() {
    local(async {
        let http = Fake::start(true).await;
        for last in [None, Some(Duration::from_millis(700))] {
            let (port, connections) = hang_first_n(http.port(), usize::MAX).await;
            stalling_builder(port);
            let mut stall = discovery::Stall::new(last);
            // Own limit: the deadline given to the identify; the test does not reach it.
            let deadline = Instant::now() + discovery::NETWORK_RETRY_TIMEOUT;
            let identify = discovery::identify_retry("127.0.0.1", None, deadline, &mut stall);
            // Own limit: the first connection gets no answer. Without a limit, the identify waits.
            let waited = tokio::time::timeout(Duration::from_secs(1), identify).await;
            assert!(waited.is_err(), "{last:?}");
            // Not started again.
            assert_eq!(1, connections.load(Ordering::Relaxed), "{last:?}");
        }
    })
    .await;
}

#[test]
fn a_slow_connect_does_not_raise_the_limit_of_the_next_one() {
    let ms = Duration::from_millis;
    let mut times = discovery::ConnectTimes::default();
    assert_eq!(None, times.fastest());
    times.add(ms(20));
    // Slow wake-ups.
    times.add(ms(450));
    times.add(ms(640));
    assert_eq!(Some(ms(20)), times.fastest());
    // The fast time is replaced after 5 newer ones.
    for _ in 0..4 {
        times.add(ms(300));
    }
    assert_eq!(Some(ms(300)), times.fastest());
}

#[tokio::test]
async fn a_stalled_connect_is_started_again_four_times_at_most() {
    local(async {
        let http = Fake::start(true).await;
        let (port, connections) = hang_first_n(http.port(), 5).await;
        stalling_builder(port);
        let mut stall = discovery::Stall::new(Some(Duration::from_millis(10)));
        // Own limit: the deadline given to the identify; the test does not reach it.
        let deadline = Instant::now() + discovery::NETWORK_RETRY_TIMEOUT;
        let identify = discovery::identify_retry("127.0.0.1", None, deadline, &mut stall);
        // Own limit: four restarts after 0.2 s each, then the fifth try has no limit and waits.
        let waited = tokio::time::timeout(Duration::from_secs(2), identify).await;
        assert!(waited.is_err());
        // The first try and four restarts.
        assert_eq!(5, connections.load(Ordering::Relaxed));
    })
    .await;
}

#[tokio::test]
async fn the_stored_brand_is_used_if_the_description_names_none() {
    local(async {
        let http = Fake::start_without_brand().await;
        let http_port = http.port();
        let setup: TestBuilder = Rc::new(move |_, builder| test_builder(http_port, 1, builder));
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        let marantz = DeviceConfig {
            is_denon: false,
            ..cfg()
        };
        let avr = discovery::identify("127.0.0.1", Some(Known::of(&marantz)))
            .await
            .expect("identify");
        assert_eq!(Brand::Marantz, avr.info().brand);
        let avr = discovery::identify("127.0.0.1", None)
            .await
            .expect("identify");
        assert_eq!(Brand::Denon, avr.info().brand);
        let stored = DeviceConfig {
            receiver_type: Some(config_store::ReceiverGeneration::AvrX2016),
            ..cfg()
        };
        assert_eq!(
            Some(ReceiverType::AvrX2016),
            Known::of(&stored).receiver_type
        );
        let oldest = DeviceConfig {
            receiver_type: Some(config_store::ReceiverGeneration::Avr),
            ..cfg()
        };
        assert_eq!(None, Known::of(&oldest).receiver_type);
    })
    .await;
}

#[tokio::test]
async fn a_changed_receiver_type_is_looked_up_again() {
    local(async {
        let http = Fake::start(true).await;
        let http_port = http.port();
        let builders = Rc::new(std::cell::Cell::new(0));
        let counted = builders.clone();
        // The fake is an AVR-X receiver.
        let setup: TestBuilder = Rc::new(move |_, builder| {
            counted.set(counted.get() + 1);
            test_builder(http_port, 1, builder)
        });
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        let known = |receiver_type| Known {
            receiver_type: Some(receiver_type),
            brand: Brand::Denon,
            signal_secs: 0,
            absent: denon_marantz::QuerySet::EMPTY,
            quick_selects: None,
        };

        let avr = discovery::identify("127.0.0.1", Some(known(ReceiverType::AvrX)))
            .await
            .expect("identify");
        assert_eq!(ReceiverType::AvrX, avr.info().receiver_type);
        assert_eq!(1, builders.get());

        let avr = discovery::identify("127.0.0.1", Some(known(ReceiverType::AvrX2016)))
            .await
            .expect("identify");
        assert_eq!(ReceiverType::AvrX, avr.info().receiver_type);
        assert_eq!(3, builders.get());
    })
    .await;
}

#[tokio::test]
async fn a_look_up_connect_takes_the_stored_quick_selects() {
    local(async {
        let http = Fake::start(true).await;
        let http_port = http.port();
        let setup: TestBuilder = Rc::new(move |_, builder| test_builder(http_port, 1, builder));
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        let known = |quick_selects| Known {
            receiver_type: Some(ReceiverType::AvrX),
            brand: Brand::Denon,
            signal_secs: 0,
            absent: denon_marantz::QuerySet::EMPTY,
            quick_selects,
        };
        let avr = discovery::identify("127.0.0.1", Some(known(Some(6))))
            .await
            .expect("identify");
        assert_eq!(6, avr.info().reported_quick_selects);
        let avr = discovery::identify("127.0.0.1", Some(known(None)))
            .await
            .expect("identify");
        assert_eq!(0, avr.info().reported_quick_selects);
        // `Known::of` takes the higher of the stored values and the probe.
        let stored = config_store::read_with_quick_selects(cfg(), Some(4)).with_probe(Some(
            config_store::ProbeResult {
                quick_selects: Some(6),
                ..Default::default()
            },
        ));
        assert_eq!(Some(6), Known::of(&stored).quick_selects);
        // A connect with known values keeps their value.
        let mut info = Info::clone(&avr.info());
        info.reported_quick_selects = 5;
        let avr = discovery::connect_known(
            "127.0.0.1",
            info,
            denon_marantz::MissingSources::default(),
            0,
            denon_marantz::QuerySet::EMPTY,
        )
        .await
        .expect("connect");
        assert_eq!(5, avr.info().reported_quick_selects);
    })
    .await;
}

#[tokio::test]
async fn an_error_answer_does_not_make_a_newer_receiver_the_oldest_type() {
    local(async {
        let http = Fake::start_busy().await;
        let http_port = http.port();
        // Both types on the port of the fake: the error answer gives the oldest type there.
        let setup: TestBuilder = Rc::new(move |_, builder| {
            test_builder(http_port, 1, builder).probes(&[
                (ReceiverType::AvrX, http_port),
                (ReceiverType::Avr, http_port),
            ])
        });
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        let known = |receiver_type| Known {
            receiver_type: Some(receiver_type),
            brand: Brand::Denon,
            signal_secs: 0,
            absent: denon_marantz::QuerySet::EMPTY,
            quick_selects: None,
        };

        let error = discovery::identify("127.0.0.1", Some(known(ReceiverType::AvrX)))
            .await
            .expect_err("a newer receiver must not be the oldest type");
        // Not a network error: the connect is not retried at once.
        assert!(!error.is_unreachable(), "{error}");

        // A stored `Avr` is looked up each time. It stays `Avr` while the receiver gives no device
        // information.
        let oldest = DeviceConfig {
            receiver_type: Some(config_store::ReceiverGeneration::Avr),
            ..cfg()
        };
        let avr = discovery::identify("127.0.0.1", Some(Known::of(&oldest)))
            .await
            .expect("identify");
        assert_eq!(ReceiverType::Avr, avr.info().receiver_type);
        let avr = discovery::identify("127.0.0.1", None)
            .await
            .expect("identify");
        assert_eq!(ReceiverType::Avr, avr.info().receiver_type);
    })
    .await;
}

#[tokio::test]
async fn a_type_that_is_not_proven_is_not_saved() {
    local(async {
        // A configuration of the Python integration: no type yet. The receiver answers the device
        // information with an error.
        let cfg = DeviceConfig {
            id: FAKE_SERIAL.into(),
            mac: None,
            ..cfg()
        };
        let http = Fake::start_busy().await;
        let http_port = http.port();
        // Both types on the port of the fake: the error answer gives the oldest type there.
        let setup: TestBuilder = Rc::new(move |_, builder| {
            test_builder(http_port, 1, builder).probes(&[
                (ReceiverType::AvrX, http_port),
                (ReceiverType::Avr, http_port),
            ])
        });
        let (_actor, events, _http) = connect_http_only_to(http, setup, cfg).await;
        until("the connect", || {
            status_count(&events, DeviceStatus::Connected) > 0
        })
        .await;
        let events = events.lock().expect("lock");
        let configs: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Config { cfg, .. } => Some(cfg),
                _ => None,
            })
            .collect();
        // The serial number is added, the type is not.
        assert_ne!(0, configs.len());
        assert!(
            configs
                .iter()
                .all(|cfg| cfg.receiver_type.is_none() && cfg.update_method.is_none())
        );
    })
    .await;
}

#[tokio::test]
async fn another_receiver_at_the_stored_address_is_not_used() {
    local(async {
        let cfg = DeviceConfig {
            mac: Some("AABBCCDDEEFF".into()),
            ..cfg()
        };
        let (_actor, events, _http) = connect_http_only(cfg).await;
        // The connect ends without a connection.
        let statuses = || -> Vec<DeviceStatus> {
            events
                .lock()
                .expect("lock")
                .iter()
                .filter_map(|event| match event {
                    Event::Status { status, .. } => Some(*status),
                    _ => None,
                })
                .collect()
        };
        until("the failed connect", || {
            statuses()
                .iter()
                .skip_while(|s| **s != DeviceStatus::Connecting)
                .any(|s| *s != DeviceStatus::Connecting)
        })
        .await;
        assert!(!statuses().contains(&DeviceStatus::Connected));
    })
    .await;
}

#[tokio::test]
async fn all_states_come_first_after_the_status_of_a_connection() {
    local(async {
        let rig = rig(answers_all, Duration::from_secs(60)).await;
        until("the states of the connection", || {
            states_after(&rig.events, DeviceStatus::Connected).is_some()
        })
        .await;
        let kinds = states_after(&rig.events, DeviceStatus::Connected)
            .expect("event")
            .expect("states");
        assert_all_entities(&kinds);
    })
    .await;
}

/// A rig whose receiver holds the answer to the menu query of the start back. The start
/// waits for the answer until the hold is released, at most `ANSWER_QUIET` (4 s) after the query.
async fn rig_with_held_start() -> (Rig, crate::test_support::Hold) {
    held_start_rig(Fake::start(true).await, answers_all, |actor| actor).await
}

/// Wait until the sound mode of the first connection of a rig with a held start is sent and
/// the actor stops sending. The hold must be released.
async fn until_first_values(rig: &Rig) {
    until("the sound mode", || {
        !sound_modes_of_connection(&rig.events, 1).is_empty()
    })
    .await;
    until_quiet(&rig.events).await;
}

/// Disconnect, and connect again once the disconnect is done. Returns when the first states of
/// the second connection are sent.
async fn connect_again_after_a_disconnect(rig: &Rig) {
    disconnect(rig).await;
    rig.actor.send(DeviceMsg::Connect).await.expect("connect");
    until("the states of the second connection", || {
        !changes_of_connection(&rig.events, 2).is_empty()
    })
    .await;
}

const SOUND_SELECT: EntityKind = EntityKind::Select(SelectKind::SoundMode);

/// The known sound modes of the media player in the changes of the connection `nth`, in order.
fn sound_modes_of_connection(events: &Mutex<Vec<Event>>, nth: usize) -> Vec<Value> {
    changes_of_connection(events, nth)
        .iter()
        .filter_map(|changes| attrs_of(changes, EntityKind::MediaPlayer))
        .filter_map(|attrs| attrs.get("sound_mode").cloned())
        .filter(|mode| mode != "")
        .collect()
}

/// The first change of the connection `nth` that has the entities `all` and no `start_pending`
/// mark.
fn unmarked_full_send(
    events: &Mutex<Vec<Event>>,
    nth: usize,
    all: &[EntityKind],
) -> Option<Changes> {
    marked_changes_of_connection(events, nth)
        .into_iter()
        .find(|(pending, changes)| !pending && kinds_of(changes) == all)
        .map(|(_, changes)| changes)
}

/// True if the change gives the media player as unavailable.
fn unavailable(changes: &Changes) -> bool {
    attrs_of(changes, EntityKind::MediaPlayer)
        .is_some_and(|attrs| attrs.get("state") == Some(&Value::from("UNAVAILABLE")))
}

/// Asserts that a change has all entities, with the main zone on and without the values of the
/// start: the sound mode is not known.
fn assert_unknown_values(changes: &Changes) {
    assert_all_entities(&kinds_of(changes));
    let player = attrs_of(changes, EntityKind::MediaPlayer).expect("the media player");
    assert_eq!(Some(&Value::from("ON")), player.get("state"));
    assert_eq!(Some(&Value::from("")), player.get("sound_mode"));
    let select = attrs_of(changes, SOUND_SELECT).expect("the sound mode select");
    assert_eq!(Some(&Value::from(EMPTY)), select.get("current_option"));
}

#[tokio::test]
async fn the_first_states_of_a_connection_do_not_wait_for_the_answers_of_the_start() {
    local(async {
        let (rig, hold) = rig_with_held_start().await;
        until("the states of the connection", || {
            states_after(&rig.events, DeviceStatus::Connected).is_some()
        })
        .await;
        assert!(!probe_status(&rig).await.synced, "the start has ended");
        let kinds = states_after(&rig.events, DeviceStatus::Connected)
            .expect("event")
            .expect("states");
        assert_all_entities(&kinds);
        // The unknown values are sent, and the send is marked: the link can keep its values.
        let (pending, first) = marked_changes_of_connection(&rig.events, 1).remove(0);
        assert!(pending);
        assert_unknown_values(&first);
        hold.release();
        until("the sound mode", || {
            !sound_modes_of_connection(&rig.events, 1).is_empty()
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_connection_after_a_disconnect_marks_its_states_until_the_start_answers() {
    local(async {
        let (rig, hold) = rig_with_held_start().await;
        hold.release();
        until_first_values(&rig).await;
        hold.hold();
        // The entities keep the values of the connection.
        connect_again_after_a_disconnect(&rig).await;
        assert!(!probe_status(&rig).await.synced, "the start has ended");
        let (pending, first) = marked_changes_of_connection(&rig.events, 2).remove(0);
        assert!(pending);
        assert_unknown_values(&first);
        let all = kinds_of(&first);
        // The value follows when the receiver gives it.
        hold.release();
        until("the sound mode of the second connection", || {
            !sound_modes_of_connection(&rig.events, 2).is_empty()
        })
        .await;
        // The send at the end of the start has all entities and no mark.
        until("the states at the end of the start", || {
            unmarked_full_send(&rig.events, 2, &all).is_some()
        })
        .await;
        assert!(probe_status(&rig).await.synced);
        // The sends are marked until the end of the start, and no send after it.
        let marks: Vec<bool> = marked_changes_of_connection(&rig.events, 2)
            .iter()
            .map(|(pending, _)| *pending)
            .collect();
        assert!(
            marks
                .iter()
                .skip_while(|pending| **pending)
                .all(|pending| !pending),
            "{marks:?}"
        );
    })
    .await;
}

#[tokio::test]
async fn a_lost_connection_sends_its_unavailable_states_without_the_mark() {
    local(async {
        let (rig, hold) = rig_with_held_start().await;
        hold.release();
        until_first_values(&rig).await;
        // The entities lose the values of the connection.
        rig.actor.send(LoseConnection).await.expect("lose");
        until("the unavailable states", || {
            media_state(&rig.events) == Some(Value::from("UNAVAILABLE"))
        })
        .await;
        // Not marked: the link takes the unknown values.
        let (pending, _) = marked_changes_of_connection(&rig.events, 1)
            .into_iter()
            .rfind(|(_, changes)| unavailable(changes))
            .expect("the unavailable states");
        assert!(!pending);
        hold.hold();
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        until("the states of the second connection", || {
            !changes_of_connection(&rig.events, 2).is_empty()
        })
        .await;
        assert!(!probe_status(&rig).await.synced, "the start has ended");
        // The first states of the next connection are marked, as the ones of each connection.
        let (pending, first) = marked_changes_of_connection(&rig.events, 2).remove(0);
        assert!(pending);
        assert_unknown_values(&first);
    })
    .await;
}

#[tokio::test]
async fn a_connection_after_a_disconnect_does_not_mark_its_states_while_the_main_zone_is_off() {
    local(async {
        // The receiver reports the main zone as off over HTTP. The start asks no power over telnet.
        let (rig, hold) =
            held_start_rig(Fake::start(false).await, answers_all, |actor| actor).await;
        hold.release();
        until_probe_idle(&rig).await;
        until_quiet(&rig.events).await;
        assert_eq!(Some(Value::from("OFF")), media_state(&rig.events));
        hold.hold();
        connect_again_after_a_disconnect(&rig).await;
        assert!(!probe_status(&rig).await.synced, "the start has ended");
        let first = changes_of_connection(&rig.events, 2).remove(0);
        assert_all_entities(&kinds_of(&first));
        // Most values are empty while the main zone is off: they are sent.
        let player = attrs_of(&first, EntityKind::MediaPlayer).expect("the media player");
        assert_eq!(Some(&Value::from("OFF")), player.get("state"));
        assert_eq!(Some(&Value::from("")), player.get("sound_mode"));
        let select = attrs_of(&first, SOUND_SELECT).expect("the sound mode select");
        assert_eq!(Some(&Value::from(EMPTY)), select.get("current_option"));
        // No send of the two connections is marked: the link takes the empty values.
        let marks: Vec<bool> = marked_changes_of_connection(&rig.events, 1)
            .iter()
            .map(|(pending, _)| *pending)
            .collect();
        assert!(marks.len() > 1, "{marks:?}");
        assert!(marks.iter().all(|pending| !pending), "{marks:?}");
    })
    .await;
}

#[tokio::test]
async fn the_states_are_not_marked_while_the_main_zone_is_off_during_the_start() {
    local(async {
        let state_of = |changes: &Changes| {
            attrs_of(changes, EntityKind::MediaPlayer).and_then(|attrs| attrs.get("state").cloned())
        };
        // The place of the first send of the second connection that gives the media player state
        // `state`, at or after the place `from`.
        let send_with = |rig: &Rig, state: &str, from: usize| {
            marked_changes_of_connection(&rig.events, 2)
                .iter()
                .skip(from)
                .position(|(_, changes)| state_of(changes) == Some(Value::from(state)))
                .map(|at| at + from)
        };
        let (rig, hold) = rig_with_held_start().await;
        hold.release();
        until_first_values(&rig).await;
        hold.hold();
        connect_again_after_a_disconnect(&rig).await;
        let (pending, first) = marked_changes_of_connection(&rig.events, 2).remove(0);
        assert!(pending);
        let all = kinds_of(&first);

        // The main zone goes off: most values are empty by rule, and the link takes them.
        rig.telnet.send("PWSTANDBY");
        rig.telnet.send("ZMOFF");
        until("the off state", || send_with(&rig, "OFF", 0).is_some()).await;
        let off = send_with(&rig, "OFF", 0).expect("the off state");
        let (pending, changes) = marked_changes_of_connection(&rig.events, 2).remove(off);
        assert!(!pending);
        assert_eq!(all, kinds_of(&changes));

        // The main zone goes on again and the start still waits: the sends are marked again.
        rig.telnet.send("PWON");
        rig.telnet.send("ZMON");
        until("the on state", || send_with(&rig, "ON", off).is_some()).await;
        let on = send_with(&rig, "ON", off).expect("the on state");
        let sends = marked_changes_of_connection(&rig.events, 2);
        let marks: Vec<bool> = sends.iter().map(|(pending, _)| *pending).collect();
        assert!(marks[off..on].iter().all(|pending| !pending), "{marks:?}");
        assert!(marks[on], "{marks:?}");
        assert_eq!(all, kinds_of(&sends[on].1));
        assert!(!probe_status(&rig).await.synced, "the start has ended");
    })
    .await;
}

/// A receiver that answers every query, except the one for the audio delay.
fn leaves_out_the_audio_delay(line: &str) -> Vec<String> {
    if line == "PSDELAY ?" {
        Vec::new()
    } else {
        answers_all(line)
    }
}

#[tokio::test]
async fn the_states_at_the_end_of_the_start_are_not_marked_and_have_the_unknown_values() {
    local(async {
        let delay = EntityKind::Sensor(SensorKind::AudioDelay);
        let delay_of = |changes: &Changes| {
            attrs_of(changes, delay)
                .expect("the audio delay sensor")
                .get("value")
                .cloned()
        };
        // The start waits 4 s for the answer that does not come.
        let http = Fake::start(true).await;
        let (rig, hold) = held_start_rig(http, leaves_out_the_audio_delay, |actor| actor).await;
        hold.release();
        until_probe_idle(&rig).await;
        until_quiet(&rig.events).await;
        assert_eq!(
            Some(Value::from(EMPTY)),
            entity_state(&rig.events, delay, "value")
        );
        connect_again_after_a_disconnect(&rig).await;
        assert!(!probe_status(&rig).await.synced, "the start has ended");
        // The first states are marked: the link keeps a value that it has.
        let (pending, first) = marked_changes_of_connection(&rig.events, 2).remove(0);
        assert!(pending);
        assert_eq!(Some(Value::from(EMPTY)), delay_of(&first));
        let all = kinds_of(&first);
        // The send at the end of the start is not marked: the link takes the value that is still
        // unknown.
        until("the states at the end of the start", || {
            unmarked_full_send(&rig.events, 2, &all).is_some()
        })
        .await;
        let last = unmarked_full_send(&rig.events, 2, &all).expect("states");
        assert_eq!(Some(Value::from(EMPTY)), delay_of(&last));
    })
    .await;
}

#[tokio::test]
async fn the_states_are_not_marked_after_the_time_limit_of_the_start_answers() {
    local(async {
        let http = Fake::start(true).await;
        let (rig, hold) = held_start_rig(http, answers_all, |actor| {
            // Own limit: the time that the test checks.
            actor.with_start_answer_limit(Duration::from_millis(300))
        })
        .await;
        hold.release();
        until_first_values(&rig).await;
        hold.hold();
        connect_again_after_a_disconnect(&rig).await;
        // The first send goes out in the connect, before the limit is over.
        let (pending, first) = marked_changes_of_connection(&rig.events, 2).remove(0);
        assert!(pending);
        let all = kinds_of(&first);
        // The limit sends all entities without the mark.
        until("the states of the time limit", || {
            unmarked_full_send(&rig.events, 2, &all).is_some()
        })
        .await;
        assert!(!probe_status(&rig).await.synced, "the start has ended");
        let sent = unmarked_full_send(&rig.events, 2, &all).expect("states");
        assert_unknown_values(&sent);
    })
    .await;
}

#[tokio::test]
async fn a_link_that_is_lost_before_the_start_answers_makes_all_entities_unavailable() {
    local(async {
        let http = Fake::start(true).await;
        let (rig, hold) = held_start_rig(http, answers_all, |actor| {
            // Own limit: the timer starts no read over HTTP in the test. Only the test ends reads.
            actor.with_poll_interval(Duration::from_secs(3600))
        })
        .await;
        hold.release();
        until_first_values(&rig).await;
        let all = kinds_of(&changes_of_connection(&rig.events, 1).remove(0));
        hold.hold();
        connect_again_after_a_disconnect(&rig).await;
        let before = changes_of_connection(&rig.events, 2).len();
        // Telnet goes down and the read over HTTP fails: no link is left.
        rig.http.reads().hold();
        rig.telnet.leave();
        until_async("the telnet link", || wants(&rig), |s| !s.telnet_up).await;
        rig.actor.send(FailPollRead).await.expect("send");
        until("the unavailable states", || {
            changes_of_connection(&rig.events, 2)[before..]
                .iter()
                .any(unavailable)
        })
        .await;
        let state = wants(&rig).await;
        assert_eq!(DeviceStatus::Connected, state.status, "{state:?}");
        assert!(!probe_status(&rig).await.synced, "the start has ended");
        let (pending, sent) = marked_changes_of_connection(&rig.events, 2)
            .into_iter()
            .skip(before)
            .find(|(_, changes)| unavailable(changes))
            .expect("the unavailable states");
        // All entities, without the mark: the link must not keep a value of them.
        assert!(!pending);
        assert_eq!(all, kinds_of(&sent));
        for (kind, attrs) in &sent {
            assert_eq!(
                Some(&Value::from("UNAVAILABLE")),
                attrs.get("state"),
                "{kind:?}"
            );
        }
        let select = attrs_of(&sent, SOUND_SELECT).expect("the sound mode select");
        assert_eq!(Some(&Value::from(EMPTY)), select.get("current_option"));
        let sensor = EntityKind::Sensor(SensorKind::AudioDelay);
        let sensor = attrs_of(&sent, sensor).expect("the audio delay sensor");
        assert_eq!(Some(&Value::from(EMPTY)), sensor.get("value"));
    })
    .await;
}

#[tokio::test]
async fn the_states_without_telnet_are_marked_until_the_pages_of_the_start_are_in() {
    local(async {
        let http = Fake::start(true).await;
        let http_port = http.port();
        let setup: TestBuilder = Rc::new(move |_, builder| test_builder(http_port, 1, builder));
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
        let events = Arc::new(Mutex::new(Vec::new()));
        let cfg = DeviceConfig {
            use_telnet: false,
            ..cfg()
        };
        let actor = DenonActor::new(cfg.id.as_str().into(), cfg, collector(&events))
            // Own limit: the time limit of the start answers does not end in the test. Only the end
            // of the pages of the start takes the mark away.
            .with_start_answer_limit(Duration::from_secs(3600))
            .start();
        actor.send(DeviceMsg::Connect).await.expect("connect");
        until("the states of the connection", || {
            states_after(&events, DeviceStatus::Connected).is_some()
        })
        .await;
        let kinds = states_after(&events, DeviceStatus::Connected)
            .expect("event")
            .expect("states");
        assert_all_entities(&kinds);
        // The first send goes out in the connect, before the pages of the start are read.
        let (pending, first) = marked_changes_of_connection(&events, 1).remove(0);
        assert!(pending);
        let all = kinds_of(&first);
        until("the states at the end of the start", || {
            unmarked_full_send(&events, 1, &all).is_some()
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_lost_connection_sends_no_states_of_it_after_the_loss() {
    local(async {
        let (rig, hold) = rig_with_held_start().await;
        until("the states of the connection", || {
            states_after(&rig.events, DeviceStatus::Connected).is_some()
        })
        .await;
        rig.actor.send(LoseConnection).await.expect("lose");
        // The states of the connection are not unavailable: these are the ones of the loss.
        until("the unavailable states", || {
            changes_of_connection(&rig.events, 1)
                .iter()
                .any(unavailable)
        })
        .await;
        // The start has not ended, but the entities are not available: the send is not marked.
        let (pending, _) = marked_changes_of_connection(&rig.events, 1)
            .into_iter()
            .find(|(_, changes)| unavailable(changes))
            .expect("the unavailable states");
        assert!(!pending);
        let sent = changes_count(&rig.events);
        hold.release();
        // Time for states of the lost connection that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(sent, changes_count(&rig.events));
    })
    .await;
}

#[tokio::test]
async fn a_disconnect_right_after_a_connect_keeps_the_states_of_the_connection() {
    local(async {
        let (rig, _hold) = rig_with_held_start().await;
        until("the connection", || {
            status_count(&rig.events, DeviceStatus::Connected) == 1
        })
        .await;
        disconnect(&rig).await;
        // The entities keep the state of the connection.
        let kinds = states_after(&rig.events, DeviceStatus::Connected)
            .expect("event")
            .expect("states");
        assert_all_entities(&kinds);
        assert_eq!(
            Some(Value::from("ON")),
            first_states(&rig.events).get("state").cloned()
        );
        // Time for states that must not come.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(Some(Value::from("ON")), media_state(&rig.events));
    })
    .await;
}

#[tokio::test]
async fn a_disconnect_during_the_start_keeps_the_mark_of_the_states() {
    local(async {
        let (rig, hold) = rig_with_held_start().await;
        hold.release();
        until_first_values(&rig).await;
        hold.hold();
        connect_again_after_a_disconnect(&rig).await;
        assert!(!probe_status(&rig).await.synced, "the start has ended");
        // A change right before the disconnect: its send can come after the close.
        rig.telnet.send("MV50");
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        until("the second disconnect", || {
            status_count(&rig.events, DeviceStatus::Disconnected) == 2
        })
        .await;
        // The entities keep their state, and the actor sends them with a new name.
        let renamed = DeviceConfig {
            name: "New name".into(),
            ..cfg()
        };
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(renamed)))
            .await
            .expect("update");
        let after = || marked_changes_after(&rig.events, DeviceStatus::Disconnected, 2);
        until("the states after the disconnect", || {
            after().iter().any(|(_, changes)| {
                attrs_of(changes, EntityKind::MediaPlayer)
                    .is_some_and(|attrs| attrs.get("state") == Some(&Value::from("ON")))
            })
        })
        .await;
        // Time for states without the mark that must not come.
        tokio::time::sleep(Duration::from_millis(200)).await;
        // The answers of the start did not come: the last state is not complete.
        let marks: Vec<bool> = after().iter().map(|(pending, _)| *pending).collect();
        assert!(marks.iter().all(|pending| *pending), "{marks:?}");
    })
    .await;
}

#[tokio::test]
async fn all_states_come_right_after_the_status_of_a_failed_connect() {
    local(async {
        // Another receiver answers at the address: the connect ends without a connection.
        let cfg = DeviceConfig {
            mac: Some("AABBCCDDEEFF".into()),
            ..cfg()
        };
        let (_actor, events, _http) = connect_http_only(cfg).await;
        until("the states of the failed connect", || {
            states_after(&events, DeviceStatus::Disconnected).is_some()
        })
        .await;
        let kinds = states_after(&events, DeviceStatus::Disconnected)
            .expect("event")
            .expect("states");
        assert_all_entities(&kinds);
    })
    .await;
}

/// The device information of another receiver: its MAC address is not the one of [`cfg`].
const OTHER_INFO: &[u8] =
    b"<Device_Info><CommApiVers>0301</CommApiVers><ModelName>AVC-X3700H</ModelName>\
    <DeviceZones>2</DeviceZones><MacAddress>AABBCCDDEEFF</MacAddress></Device_Info>";

/// The stored address of [`other_at_the_stored_address`]. Another receiver answers there.
const OTHER_HOST: &str = "localhost";
/// The address of the receiver of the configuration in [`other_at_the_stored_address`].
const OWN_HOST: &str = "127.0.0.1";

/// The actor and the fakes of [`other_at_the_stored_address`].
struct OtherAtStored {
    _actor: DeviceAddr,
    events: Arc<Mutex<Vec<Event>>>,
    other: (Fake, FakeTelnet),
    own: (Fake, FakeTelnet),
}

/// An actor that connects without stored receiver values. Another receiver answers at the stored
/// address [`OTHER_HOST`], the receiver of the configuration at [`OWN_HOST`]. `host` is the stored
/// host name, `discovered` what the search finds.
async fn other_at_the_stored_address(
    host: Option<&str>,
    discovered: Vec<DiscoveredReceiver>,
) -> OtherAtStored {
    let other = (
        Fake::start_with_info(OTHER_INFO).await,
        FakeTelnet::start(answers_all).await,
    );
    let own = (
        Fake::start(true).await,
        FakeTelnet::start(answers_all).await,
    );
    let other_ports = (other.0.port(), other.1.port);
    let own_ports = (own.0.port(), own.1.port);
    let setup: TestBuilder = Rc::new(move |host, builder| {
        let (http, telnet) = if host == OTHER_HOST {
            other_ports
        } else {
            own_ports
        };
        test_builder(http, telnet, builder)
    });
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(discovered));
    let events = Arc::new(Mutex::new(Vec::new()));
    let cfg = DeviceConfig {
        address: OTHER_HOST.into(),
        host: host.map(Into::into),
        ..cfg()
    };
    let actor = DenonActor::new("SERIAL0000001".into(), cfg, collector(&events))
        .with_retry_delay(QUICK)
        .start();
    actor.send(DeviceMsg::Connect).await.expect("connect");
    OtherAtStored {
        _actor: actor,
        events,
        other,
        own,
    }
}

/// The actor connects to the receiver of the configuration at [`OWN_HOST`] and not to the other
/// one.
async fn connects_to_the_own_receiver(rig: &OtherAtStored) {
    until("the new address", || {
        configs(&rig.events).iter().any(|c| c.address == OWN_HOST)
    })
    .await;
    until("the connection", || rig.own.1.connections() >= 1).await;
    assert!(
        rig.other.0.description_reads() >= 1,
        "the stored address is tried"
    );
    assert_eq!(
        0,
        rig.other.1.connections(),
        "the other receiver is not used"
    );
}

#[tokio::test]
async fn another_receiver_at_the_stored_address_makes_the_host_name_be_tried() {
    local(async {
        let rig = other_at_the_stored_address(Some(OWN_HOST), Vec::new()).await;
        connects_to_the_own_receiver(&rig).await;
    })
    .await;
}

#[tokio::test]
async fn another_receiver_at_the_stored_address_makes_the_receiver_be_searched() {
    local(async {
        let mut found = DiscoveredReceiver::new(OWN_HOST, Brand::Denon, "Denon");
        found.mac_address = Some(FAKE_MAC.into());
        found.type_proof = TypeProof::Read;
        let rig = other_at_the_stored_address(None, vec![found]).await;
        connects_to_the_own_receiver(&rig).await;
        // The stored address was a host name: it is kept.
        let saved = configs(&rig.events)
            .into_iter()
            .find(|c| c.address == OWN_HOST)
            .expect("saved");
        assert_eq!(Some(OTHER_HOST), saved.host.as_deref());
    })
    .await;
}

#[tokio::test]
async fn a_disconnect_closes_telnet_gracefully() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        let telnet = &rig.telnet;
        until("telnet connected", || {
            telnet.open_connections() >= 1 && !telnet.received().is_empty()
        })
        .await;
        let open = telnet.connections();
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        // The actor drops the `Avr`, and the library closes telnet gracefully in the background.
        until_with(
            "telnet closed",
            || telnet.graceful_closes() + telnet.other_closes() >= open,
            || {
                format!(
                    "{open} open, {} graceful, {} other",
                    telnet.graceful_closes(),
                    telnet.other_closes()
                )
            },
        )
        .await;
        assert_eq!(0, telnet.other_closes());
    })
    .await;
}

#[tokio::test]
async fn another_receiver_at_the_stored_address_is_looked_up() {
    local(async {
        const OTHER_MAC: &str = "AABBCCDDEEFF";
        let mut info = fake_info().await;
        info.mac_address = Some(OTHER_MAC.into());
        let cfg = |port| {
            DeviceConfig {
                mac: Some(OTHER_MAC.into()),
                ..cfg()
            }
            .with_info(on_port(info, port))
        };
        TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
        let rig = rig_with(cfg, answers_all, QUICK).await;
        until("the look-up", || rig.http.description_reads() >= 1).await;
        until("the lost connection", || {
            status_count(&rig.events, DeviceStatus::Disconnected) >= 1
        })
        .await;
        // The entities show values of the other receiver: they become unavailable at once, before
        // the look-up starts.
        {
            let events = rig.events.lock().expect("lock");
            let connected = events
                .iter()
                .position(|event| {
                    matches!(
                        event,
                        Event::Status {
                            status: DeviceStatus::Connected,
                            ..
                        }
                    )
                })
                .expect("connected");
            let lost = events[connected + 1..]
                .iter()
                .position(|event| matches!(event, Event::Status { .. }))
                .map(|at| connected + 1 + at)
                .expect("lost");
            assert!(
                matches!(
                    events[lost],
                    Event::Status {
                        status: DeviceStatus::Disconnected,
                        wanted: true
                    }
                ),
                "{:?}",
                events[lost]
            );
            let look_up = events[lost + 1..]
                .iter()
                .position(|event| matches!(event, Event::Status { .. }))
                .map_or(events.len(), |at| lost + 1 + at);
            assert!(
                events[lost..look_up].iter().any(
                    |event| matches!(event, Event::Changes { changes, .. } if unavailable(changes))
                ),
                "{:?}",
                &events[connected..]
            );
        }
        assert!(
            stored_info(&rig.events).is_none_or(|i| i.mac_address.as_deref() == Some(OTHER_MAC)),
            "the values of the other receiver are not stored"
        );
    })
    .await;
}

#[tokio::test]
async fn a_failed_connect_with_the_stored_values_looks_the_receiver_up_at_once() {
    local(async {
        let mut info = fake_info().await;
        // A port where nothing answers.
        info.port = 9;
        let cfg = |_| cfg().with_info(info);
        let rig = rig_with(cfg, answers_all, Duration::from_secs(60)).await;
        until("the connection", || {
            status_count(&rig.events, DeviceStatus::Connected) == 1
        })
        .await;
        assert!(rig.http.description_reads() >= 1);
    })
    .await;
}

#[tokio::test]
async fn another_receiver_is_looked_up_on_each_try_until_it_is_found() {
    local(async {
        const OTHER_MAC: &str = "AABBCCDDEEFF";
        let mut info = fake_info().await;
        info.mac_address = Some(OTHER_MAC.into());
        let cfg = |port| {
            DeviceConfig {
                mac: Some(OTHER_MAC.into()),
                ..cfg()
            }
            .with_info(on_port(info, port))
        };
        TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
        let rig = rig_with(cfg, answers_all, QUICK).await;
        // The first connect uses the stored values. Each try after it looks the receiver up.
        until("three look-ups", || rig.http.description_reads() >= 3).await;
        assert_eq!(1, status_count(&rig.events, DeviceStatus::Connected));
    })
    .await;
}

/// Connect with `cfg` (address of the fake receiver set by the rig). Gives the signal check times
/// that `builder` set up and the reads of the description.
async fn signal_checks_of(cfg: impl FnOnce(u16) -> DeviceConfig) -> (Vec<Option<Duration>>, usize) {
    TEST_SIGNAL_CHECKS.with(|s| s.borrow_mut().clear());
    let rig = rig_with(cfg, answers_all, QUICK).await;
    until("connected", || {
        status_count(&rig.events, DeviceStatus::Connected) == 1
    })
    .await;
    rig.actor
        .send(DeviceMsg::Disconnect)
        .await
        .expect("disconnect");
    let checks = TEST_SIGNAL_CHECKS.with(|s| std::mem::take(&mut *s.borrow_mut()));
    (checks, rig.http.description_reads())
}

#[tokio::test]
async fn a_look_up_gives_the_signal_time_to_the_library() {
    local(async {
        for (secs, check) in [(7, Some(Duration::from_secs(7))), (0, None)] {
            let (checks, reads) = signal_checks_of(|_| DeviceConfig {
                signal_poll_secs: Some(secs),
                ..cfg()
            })
            .await;
            assert!(reads >= 1, "not looked up");
            assert_ne!(checks, []);
            assert!(checks.iter().all(|c| *c == check), "{secs}: {checks:?}");
        }
    })
    .await;
}

#[tokio::test]
async fn a_connect_with_stored_values_gives_the_signal_time_to_the_library() {
    local(async {
        let info = fake_info().await;
        for (secs, check) in [(7, Some(Duration::from_secs(7))), (0, None)] {
            let info = info.clone();
            let (checks, reads) = signal_checks_of(|port| {
                DeviceConfig {
                    signal_poll_secs: Some(secs),
                    ..cfg()
                }
                .with_info(on_port(info, port))
            })
            .await;
            assert_eq!(0, reads, "looked up");
            assert_ne!(checks, []);
            assert!(checks.iter().all(|c| *c == check), "{secs}: {checks:?}");
        }
    })
    .await;
}

#[tokio::test]
async fn a_disconnect_during_a_signal_read_drops_the_receiver_at_once() {
    local(async {
        // The start reads the video page twice: the library asks again after an answer that it
        // cannot read. Later reads of it are signal reads and get no answer for 60 s. The other
        // pages answer at once, so that only the signal read waits.
        let web =
            FakeWeb::start_slow_after(200, Duration::from_secs(60), Some((VIDEO_PAGE, 2))).await;
        let (actor, _events, _http) =
            http_actor_with_timeout(cfg(), &web, Duration::from_secs(30)).await;
        until("the signal read", || web.requests(VIDEO_PAGE) >= 3).await;
        let avr = actor.send(CurrentAvr).await.expect("send").expect("avr");
        actor.send(DeviceMsg::Disconnect).await.expect("disconnect");
        until("the receiver is dropped", || avr.upgrade().is_none()).await;
    })
    .await;
}

#[tokio::test]
async fn a_disconnect_during_the_start_drops_the_receiver_at_once() {
    local(async {
        // No page of the web interface answers: the start task of the library waits for the page
        // that finds the port.
        let web = FakeWeb::start_slow(200, Duration::from_secs(60)).await;
        let (actor, events, _http) =
            http_actor_with_timeout(cfg(), &web, Duration::from_secs(30)).await;
        until("connected", || {
            status_count(&events, DeviceStatus::Connected) == 1
        })
        .await;
        until("the start looks for the web interface port", || {
            web.requests(PORT_PAGE) >= 1
        })
        .await;
        let avr = actor.send(CurrentAvr).await.expect("send").expect("avr");
        actor.send(DeviceMsg::Disconnect).await.expect("disconnect");
        until("the receiver is dropped", || avr.upgrade().is_none()).await;
    })
    .await;
}

#[tokio::test]
async fn a_disconnect_during_a_read_of_the_state_drops_the_receiver_at_once() {
    local(async {
        let web = FakeWeb::start(404).await;
        let (actor, events, http) =
            http_actor_with_timeout(cfg(), &web, Duration::from_secs(30)).await;
        until("connected", || {
            status_count(&events, DeviceStatus::Connected) == 1
        })
        .await;
        // No state shows this end: in HTTP mode, the start tasks of the library read the state too,
        // so let them end first. A fixed wait: if the end comes late, the test checks less.
        tokio::time::sleep(Duration::from_secs(1)).await;
        // The next read of the state gets no answer for 60 s.
        http.set_read_delay(Duration::from_secs(60));
        let reads = http.app_commands();
        until("a read of the state", || http.app_commands() > reads).await;
        let avr = actor.send(CurrentAvr).await.expect("send").expect("avr");
        actor.send(DeviceMsg::Disconnect).await.expect("disconnect");
        until("the receiver is dropped", || avr.upgrade().is_none()).await;
    })
    .await;
}

/// Wait until the reads after a telnet reconnect are in.
async fn until_relinked(rig: &Rig) {
    until_async(
        "reads after the reconnect",
        || probe_status(rig),
        |status| status.relinks > 0,
    )
    .await;
}

/// Give the actor its configuration with another name, and wait for the entities that it sends
/// then.
async fn entities_after_a_rename(rig: &Rig) {
    let sent = changes_count(&rig.events);
    let renamed = DeviceConfig {
        name: "New name".into(),
        ..cfg()
    };
    rig.actor
        .send(DeviceMsg::UpdateConfig(Box::new(renamed)))
        .await
        .expect("update");
    until("the entities", || changes_count(&rig.events) > sent).await;
}

/// A disconnect without a link, for example a standby after a failed connect, does not make the
/// entities available.
#[tokio::test]
async fn a_disconnect_without_a_link_keeps_the_entities_unavailable() {
    local(async {
        let rig = failed_connect_rig(Duration::from_secs(15)).await;
        until("unavailable", || {
            media_state(&rig.events) == Some(Value::from("UNAVAILABLE"))
        })
        .await;
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        entities_after_a_rename(&rig).await;
        assert_eq!(Some(Value::from("UNAVAILABLE")), media_state(&rig.events));
    })
    .await;
}

/// A disconnect with a live link, for example a standby, keeps the state of the entities.
#[tokio::test]
async fn a_disconnect_with_a_live_link_keeps_the_state_of_the_entities() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("ZMOFF");
        until("off", || media_state(&rig.events) == Some("OFF".into())).await;
        disconnect(&rig).await;
        entities_after_a_rename(&rig).await;
        assert_eq!(Some("OFF".into()), media_state(&rig.events));
    })
    .await;
}

/// A connection that is lost in the wait of a disconnect is handled as that disconnect: the
/// entities keep their state.
#[tokio::test]
async fn a_lost_connection_in_the_disconnect_wait_keeps_the_state_of_the_entities() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("ZMOFF");
        until("off", || media_state(&rig.events) == Some("OFF".into())).await;
        let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
        rig.actor
            .send(HoldCommandLock(Duration::from_secs(1)))
            .await
            .expect("hold");
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        rig.actor.send(LoseConnection).await.expect("lose");
        until("the disconnect", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
        })
        .await;
        let state = rig.actor.send(Wants).await.expect("send");
        assert!(!state.want && state.keep_state, "{state:?}");
        entities_after_a_rename(&rig).await;
        assert_eq!(Some("OFF".into()), media_state(&rig.events));
    })
    .await;
}

/// A connection that is lost in the wait of a disconnect, and a connect in the same wait: the
/// entities keep their state until the new connection reports.
#[tokio::test]
async fn a_connect_after_a_lost_connection_in_the_disconnect_wait_keeps_the_state() {
    local(async {
        let http = Fake::start(true).await;
        let rig = rig_on_timeout(http, |_| cfg(), answers_all, QUICK, Duration::from_secs(8)).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("ZMOFF");
        until("off", || media_state(&rig.events) == Some("OFF".into())).await;
        let connected = status_count(&rig.events, DeviceStatus::Connected);
        // The reads of the next connect wait: it runs until the release.
        rig.http.reads().hold();
        rig.actor
            .send(HoldCommandLock(Duration::from_millis(500)))
            .await
            .expect("hold");
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        rig.actor.send(LoseConnection).await.expect("lose");
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        // The wait of the disconnect has ended.
        until_lock_free(&rig).await;
        let state = wants(&rig).await;
        assert!(
            state.want && state.keep_state && state.status == DeviceStatus::Connecting,
            "{state:?}"
        );
        entities_after_a_rename(&rig).await;
        assert_eq!(Some("OFF".into()), media_state(&rig.events));
        rig.http.reads().release();
        until("the new connection", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        let state = wants(&rig).await;
        assert!(state.want && !state.keep_state, "{state:?}");
    })
    .await;
}

/// A command connects a receiver that cannot be reached, and the connect fails. A `Disconnect`
/// ends the retries of a receiver that only a command connected.
#[tokio::test]
async fn a_disconnect_ends_the_retries_of_a_receiver_that_only_a_command_connected() {
    local(async {
        let (_socket, port) = closed_port();
        let setup: TestBuilder = Rc::new(move |_, builder| test_builder(port, port, builder));
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
        let events = Arc::new(Mutex::new(Vec::new()));
        let actor = DenonActor::new("SERIAL0000001".into(), cfg(), collector(&events))
            .with_retry_delay(QUICK)
            .start();
        actor.do_send(Command::api(EntityKind::MediaPlayer, "on", None));
        // Wait for a failed connect, not for the reconnect timer: the timer can run for only
        // 50 ms.
        let state = until_async(
            "a failed connect",
            || async { actor.send(Wants).await.expect("send") },
            |state| state.attempts > 0,
        )
        .await;
        assert!(state.want, "{state:?}");
        actor.send(DeviceMsg::Disconnect).await.expect("disconnect");
        let state = actor.send(Wants).await.expect("send");
        assert!(!state.want && !state.reconnect, "{state:?}");
        assert_eq!(DeviceStatus::Disconnected, state.status);
        // The link learns that the connection is not wanted.
        let last_status = || {
            events
                .lock()
                .expect("lock")
                .iter()
                .rev()
                .find_map(|event| match event {
                    Event::Status { status, wanted } => Some((*status, *wanted)),
                    _ => None,
                })
        };
        until("the last status", || {
            last_status() == Some((DeviceStatus::Disconnected, false))
        })
        .await;
    })
    .await;
}

#[test]
fn reconnect_waits_follow_the_retry_policy() {
    let ms = |failed, elapsed, sample| {
        reconnect_wait(failed, Duration::from_millis(elapsed), sample).as_millis()
    };
    let waits: Vec<_> = (1..=8).map(|failed| ms(failed, 0, 0.0)).collect();
    assert_eq!(
        vec![500, 1_000, 2_000, 4_000, 5_000, 5_000, 5_000, 5_000],
        waits
    );
    assert_eq!(5_000, ms(u32::MAX, 0, 0.0), "at most the maximum");
    let library = RetryPolicy::default();
    assert_eq!(
        library,
        retry_policy().with_backoff(library.initial(), library.max()),
        "only the maximum is the driver's"
    );
    assert_eq!(400, ms(1, 0, 1.0), "the jitter shortens by up to a fifth");
    assert_eq!(
        1_500,
        ms(3, 500, 0.0),
        "counts from the start of the connect"
    );
    assert_eq!(50, ms(1, 10_000, 0.0), "at least the minimum gap");
    let sample = jitter();
    assert!((0.0..1.0).contains(&sample), "{sample}");
}

/// An event of the actor without its data: a status with its `wanted` flag, or a change with
/// whether it shows the media player as unavailable.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Status(DeviceStatus, bool),
    Changes { unavailable: bool },
}

/// The events that are queued, without their data.
fn take_seen(events: &mut mpsc::UnboundedReceiver<DeviceEvent>) -> Vec<Seen> {
    std::iter::from_fn(|| events.try_recv().ok())
        .map(|event| match Event::from(event) {
            Event::Status { status, wanted } => Seen::Status(status, wanted),
            Event::Changes { changes, .. } => Seen::Changes {
                unavailable: unavailable(&changes),
            },
            other @ (Event::Config { .. } | Event::RepeatShuffle(_)) => {
                panic!("not a link event: {other:?}")
            }
        })
        .collect()
}

/// What the tests of a connect at once read after the end.
#[derive(Debug, PartialEq, Eq)]
struct AfterEnd {
    status: DeviceStatus,
    shown: DeviceStatus,
    keep_state: bool,
    attempts: u32,
    /// A connect runs.
    connecting: bool,
    /// The reconnect timer runs.
    timer: bool,
    /// The events that the link got, with a send of all entities after `end`.
    seen: Vec<Seen>,
}

impl AfterEnd {
    /// The state while a connect at once runs after a connection that answered: the link gets
    /// only `Connecting`, which it does not show, and the entities keep their state.
    fn at_once() -> Self {
        let connecting = DeviceStatus::Connecting;
        Self {
            status: connecting,
            shown: connecting,
            keep_state: true,
            attempts: 0,
            connecting: true,
            timer: false,
            seen: vec![
                Seen::Status(connecting, true),
                Seen::Changes { unavailable: false },
            ],
        }
    }
}

/// Runs `end` on a wanted actor with the status `Connected` whose receiver answered, and with
/// an attempt count of 3, so that a reset of the count shows. Then sends all entities, as a
/// change of the receiver would, and returns the state. A connect that `end` started is
/// stopped in the same turn of the actor, so the test does no IO.
async fn after_end(
    end: impl FnOnce(&mut DenonActor, &mut Ctx<DenonActor>) + Send + 'static,
) -> AfterEnd {
    let (actor, mut events) = channel_actor();
    actor
        .send(Run(|act: &mut DenonActor| {
            act.want = true;
            act.http_ok = true;
            act.attempts = 3;
            act.set_status(DeviceStatus::Connected);
        }))
        .await
        .expect("send");
    take_seen(&mut events);
    let mut state = actor
        .send(RunCtx(move |act: &mut DenonActor, ctx: &mut Ctx<_>| {
            end(act, ctx);
            act.emit();
            let state = AfterEnd {
                status: act.status,
                shown: *act.status_tx.borrow(),
                keep_state: act.keep_state,
                attempts: act.attempts,
                connecting: act.timers.connect.is_some(),
                timer: act.timers.reconnect.is_some(),
                seen: Vec::new(),
            };
            act.close(ctx);
            if let Some(handle) = act.timers.reconnect.take() {
                ctx.cancel(handle);
            }
            state
        }))
        .await
        .expect("send");
    state.seen = take_seen(&mut events);
    state
}

/// Makes a message that asks for the receiver.
type Ask = fn() -> DeviceMsg;

/// A setup change, new receiver values and a web interface port that does not answer connect
/// again at once, with the status `Connecting`. The entities keep their state through that
/// connect, also when the receiver sends them, and the count of attempts starts again.
#[tokio::test]
async fn a_connect_at_once_keeps_the_entity_state() {
    const WEB_PORT: u16 = 10443;
    local(async {
        assert_eq!(
            AfterEnd::at_once(),
            after_end(|act, ctx| act.reconnect_for_config(ctx)).await,
            "setup change"
        );
        let mut info = fake_info().await;
        // Values with a proven type clear the stored missing sources: that connects again.
        assert!(info.type_proof.is_proven());
        let missing = denon_marantz::MissingSources {
            tone_control: true,
            ..denon_marantz::MissingSources::default()
        };
        let values = info.clone();
        assert_eq!(
            AfterEnd::at_once(),
            after_end(move |act, ctx| {
                act.cfg = Arc::new(DeviceConfig { missing, ..cfg() }.with_info(values.clone()));
                act.info_changed(values, act.cfg_version, ctx);
            })
            .await,
            "new receiver values"
        );
        info.web_interface_port = Some(WEB_PORT);
        assert_eq!(
            AfterEnd::at_once(),
            after_end(move |act, ctx| {
                act.cfg = Arc::new(cfg().with_info(info));
                act.connect_web_port = Some(WEB_PORT);
                act.web_unreachable(act.generation, ctx);
            })
            .await,
            "web interface port"
        );
    })
    .await;
}

/// After failed reads, the connect at once also has the status `Connecting`. The entities are
/// unavailable already: the receiver did not answer, so they do not keep a state.
#[tokio::test]
async fn failed_reads_connect_again_at_once() {
    local(async {
        let state = after_end(|act, ctx| {
            for _ in 0..3 {
                act.poll_read_done(false, ctx);
            }
        })
        .await;
        let expected = AfterEnd {
            keep_state: false,
            seen: vec![
                Seen::Status(DeviceStatus::Connecting, true),
                Seen::Changes { unavailable: true },
            ],
            ..AfterEnd::at_once()
        };
        assert_eq!(expected, state);
    })
    .await;
}

/// A connect at once that fails makes the entities unavailable and starts the reconnect timer.
/// A `Disconnect` during it ends it, and the entities keep their state.
#[tokio::test]
async fn the_end_of_a_connect_at_once_decides_what_the_entities_show() {
    local(async {
        use DeviceStatus::{Connecting, Disconnected};
        let failed = after_end(|act, ctx| {
            act.reconnect_for_config(ctx);
            end_connect(act, ctx);
            act.connect_failed(Instant::now(), ctx);
        })
        .await;
        let expected = AfterEnd {
            status: Disconnected,
            shown: Disconnected,
            keep_state: false,
            attempts: 1,
            connecting: false,
            timer: true,
            seen: vec![
                Seen::Status(Connecting, true),
                Seen::Status(Disconnected, true),
                Seen::Changes { unavailable: true },
                Seen::Changes { unavailable: true },
            ],
        };
        assert_eq!(expected, failed, "connect failed");
        let disconnect = after_end(|act, ctx| {
            act.reconnect_for_config(ctx);
            act.dispatch(DeviceMsg::Disconnect, ctx);
        })
        .await;
        let expected = AfterEnd {
            status: Disconnected,
            shown: Disconnected,
            connecting: false,
            seen: vec![
                Seen::Status(Connecting, true),
                Seen::Status(Disconnected, false),
                Seen::Changes { unavailable: false },
            ],
            ..AfterEnd::at_once()
        };
        assert_eq!(expected, disconnect, "disconnect");
        // A `Disconnect` while the reconnect timer runs stops the timer.
        let retry = after_end(|act, ctx| {
            act.reconnect_for_config(ctx);
            end_connect(act, ctx);
            act.connect_failed(Instant::now(), ctx);
            act.dispatch(DeviceMsg::Disconnect, ctx);
        })
        .await;
        assert_eq!(
            (Disconnected, Disconnected, false, false),
            (retry.status, retry.shown, retry.connecting, retry.timer),
            "disconnect in the reconnect wait: {retry:?}"
        );
        assert_eq!(
            Some(&Seen::Status(Disconnected, false)),
            retry
                .seen
                .iter()
                .rfind(|seen| matches!(seen, Seen::Status(..))),
            "{retry:?}"
        );
        // In the disconnect wait, a connect at once only closes the connection: no connect
        // starts, the count stays and the entities keep their state.
        let unwanted = after_end(|act, ctx| {
            act.want = false;
            act.reconnect_now(ctx);
        })
        .await;
        let expected = AfterEnd {
            status: Disconnected,
            shown: Disconnected,
            keep_state: true,
            attempts: 3,
            connecting: false,
            timer: false,
            seen: vec![
                Seen::Status(Disconnected, false),
                Seen::Changes { unavailable: false },
            ],
        };
        assert_eq!(expected, unwanted, "not wanted");
    })
    .await;
}

/// A setup change on a connection to a fake receiver connects again without the status
/// `Disconnected` and without unavailable entities.
#[tokio::test]
async fn a_setup_change_connects_again_without_unavailable_entities() {
    local(async {
        use DeviceStatus::{Connected, Connecting};
        let rig = rig(answers_all, QUICK).await;
        until("connected", || status_count(&rig.events, Connected) == 1).await;
        until_quiet(&rig.events).await;
        let from = rig.events.lock().expect("lock").len();
        let setup = DeviceConfig {
            signal_poll_secs: Some(60),
            ..cfg()
        };
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(setup)))
            .await
            .expect("update");
        until("the new connection", || {
            status_count(&rig.events, Connected) == 2
        })
        .await;
        let events = rig.events.lock().expect("lock");
        let statuses: Vec<_> = events[from..]
            .iter()
            .filter_map(|event| match event {
                Event::Status { status, wanted } => Some((*status, *wanted)),
                _ => None,
            })
            .collect();
        assert_eq!(vec![(Connecting, true), (Connected, true)], statuses);
        let shown_unavailable = events[from..]
            .iter()
            .any(|event| matches!(event, Event::Changes { changes, .. } if unavailable(changes)));
        assert!(!shown_unavailable, "{:?}", &events[from..]);
    })
    .await;
}

/// After a `Connect` or a `StandbyEnded` while a connect runs, a failed connect starts the next
/// one at once with a new count, and its close does not stop the remote runs. Without that
/// request, the next connect waits and the close stops them.
#[tokio::test]
async fn a_connect_asked_during_a_connect_retries_at_once() {
    local(async {
        use DeviceStatus::{Connecting, Disconnected};
        let asks: [(&str, Option<Ask>); 3] = [
            ("no request", None),
            ("Connect", Some(|| DeviceMsg::Connect)),
            ("StandbyEnded", Some(|| DeviceMsg::StandbyEnded)),
        ];
        for (asked, ask) in asks {
            // Status, attempts, reconnect timer, flag, a connect runs, the remote runs are stopped.
            let expected = match ask {
                None => (Disconnected, 4, true, false, false, true),
                Some(_) => (Connecting, 0, false, false, true, false),
            };
            let (actor, _events) = channel_actor();
            // One turn of the actor: the connect is stopped before its first poll, so the test
            // does no IO.
            let state = actor.send(RunCtx(move |act: &mut DenonActor, ctx: &mut Ctx<_>| {
                act.dispatch(DeviceMsg::Connect, ctx);
                if let Some(ask) = ask {
                    act.dispatch(ask(), ctx);
                }
                act.attempts = 3;
                end_connect(act, ctx);
                let stop = act.run_stop.subscribe();
                act.connect_failed(Instant::now(), ctx);
                let state = (
                    act.status,
                    act.attempts,
                    act.timers.reconnect.is_some(),
                    act.retry_at_once,
                    act.timers.connect.is_some(),
                    matches!(stop.has_changed(), Ok(true)),
                );
                act.close(ctx);
                if let Some(handle) = act.timers.reconnect.take() {
                    ctx.cancel(handle);
                }
                state
            }));
            assert_eq!(expected, state.await.expect("send"), "asked: {asked}");
        }
    })
    .await;
}

/// A `StandbyEnded` while the reconnect timer waits ends the wait, as a `Connect` does: the
/// connect starts at once with a new count of attempts.
#[tokio::test]
async fn a_standby_end_ends_a_reconnect_wait() {
    local(async {
        use DeviceStatus::{Connecting, Disconnected};
        let asks: [(&str, Ask); 2] = [
            ("Connect", || DeviceMsg::Connect),
            ("StandbyEnded", || DeviceMsg::StandbyEnded),
        ];
        for (asked, ask) in asks {
            let (actor, _events) = channel_actor();
            // One turn of the actor: the connect is stopped before its first poll, so the test
            // does no IO.
            let state = actor.send(RunCtx(move |act: &mut DenonActor, ctx: &mut Ctx<_>| {
                act.dispatch(DeviceMsg::Connect, ctx);
                end_connect(act, ctx);
                act.connect_failed(Instant::now(), ctx);
                // Status, attempts, reconnect timer, a connect runs.
                let read = |act: &DenonActor| {
                    (
                        act.status,
                        act.attempts,
                        act.timers.reconnect.is_some(),
                        act.timers.connect.is_some(),
                    )
                };
                let waits = read(act);
                act.dispatch(ask(), ctx);
                let connects = read(act);
                act.close(ctx);
                (waits, connects)
            }));
            assert_eq!(
                ((Disconnected, 1, true, false), (Connecting, 0, false, true)),
                state.await.expect("send"),
                "asked: {asked}"
            );
        }
    })
    .await;
}

/// While a retry after a failed connect runs, a `Connect` starts the count of failed attempts
/// again, so commands wait for this connect. A command changes neither.
#[tokio::test]
async fn a_connect_asked_during_a_retry_lets_commands_wait() {
    local(async {
        let (actor, _events) = channel_actor();
        // One turn of the actor: the connect is stopped before its first poll, so the test does
        // no IO.
        let state = actor.send(RunCtx(|act: &mut DenonActor, ctx: &mut Ctx<_>| {
            act.dispatch(DeviceMsg::Connect, ctx);
            act.attempts = 3;
            let read = |act: &DenonActor| {
                (
                    act.retry_at_once,
                    act.attempts,
                    act.running_connect().is_some(),
                )
            };
            act.connect_for_command(ctx);
            let command = read(act);
            act.dispatch(DeviceMsg::Connect, ctx);
            let remote = read(act);
            act.close(ctx);
            (command, remote)
        }));
        assert_eq!(
            ((false, 3, false), (true, 0, true)),
            state.await.expect("send")
        );
    })
    .await;
}

/// A connect that works starts a new count of failed attempts. So when another receiver answers
/// at the address later, commands wait for the look-up that follows.
#[tokio::test]
async fn a_connect_that_works_starts_a_new_count_of_attempts() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) == 1
        })
        .await;
        until("the stored values", || stored_info(&rig.events).is_some()).await;
        let mut other = stored_info(&rig.events).expect("info");
        other.mac_address = Some("AABBCCDDEEFF".into());
        other.serial_number = Some("OTHER".into());
        disconnect(&rig).await;
        // A connect of the reconnect timer after many failed attempts.
        rig.actor
            .send(RunCtx(|act: &mut DenonActor, ctx: &mut Ctx<_>| {
                act.want = true;
                act.attempts = 5;
                act.connect(ctx);
            }))
            .await
            .expect("send");
        until("connected again", || {
            status_count(&rig.events, DeviceStatus::Connected) == 2
        })
        .await;
        let look_up = rig
            .actor
            .send(RunCtx(move |act: &mut DenonActor, ctx: &mut Ctx<_>| {
                let attempts = act.attempts;
                act.info_changed(other, act.cfg_version, ctx);
                (attempts, act.status, act.running_connect().is_some())
            }))
            .await
            .expect("send");
        assert_eq!((0, DeviceStatus::Connecting, true), look_up);
    })
    .await;
}

/// The status, whether the reconnect timer runs and the count of attempts, after the actor
/// handled what is due.
async fn status_and_timer(actor: &DeviceAddr) -> (DeviceStatus, bool, u32) {
    // The actor runs a queued message before a ready timer: let it take the timer first.
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    actor
        .send(Run(|act: &mut DenonActor| {
            (act.status, act.timers.reconnect.is_some(), act.attempts)
        }))
        .await
        .expect("send")
}

/// The reconnect wait counts from the start of the connect that failed: after a connect that took
/// longer than the first wait (0.5 s), the next one starts after the shortest gap of 50 ms.
#[tokio::test(start_paused = true)]
async fn the_reconnect_wait_counts_from_the_start_of_the_failed_connect() {
    local(async {
        use DeviceStatus::{Connecting, Disconnected};
        use tokio::time::advance;
        // Nothing answers: the connect tries again until its network window ends.
        let (_socket, port) = closed_port();
        let setup: TestBuilder = Rc::new(move |_, builder| test_builder(port, port, builder));
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
        let (actor, mut events) = channel_actor();
        let start = Instant::now();
        actor.send(DeviceMsg::Connect).await.expect("connect");
        tokio::time::timeout(WAIT_LIMIT, async {
            while !matches!(
                events.recv().await.expect("the actor runs"),
                DeviceEvent::Status {
                    status: Disconnected,
                    ..
                }
            ) {}
        })
        .await
        .expect("the failed connect");
        let took = start.elapsed();
        assert!(
            took >= Duration::from_millis(500),
            "the connect took {took:?}"
        );
        advance(Duration::from_millis(49)).await;
        assert_eq!((Disconnected, true, 1), status_and_timer(&actor).await);
        advance(Duration::from_millis(1)).await;
        assert_eq!((Connecting, false, 1), status_and_timer(&actor).await);
        actor.send(DeviceMsg::Disconnect).await.expect("disconnect");
    })
    .await;
}

/// After a connect that failed at once, the next one waits 0.5 s, shortened at random by up to a
/// fifth.
#[tokio::test(start_paused = true)]
async fn the_first_reconnect_wait_is_half_a_second() {
    local(async {
        use DeviceStatus::{Connecting, Disconnected};
        use tokio::time::advance;
        // The next connect does not reach a receiver.
        let (_socket, port) = closed_port();
        let setup: TestBuilder = Rc::new(move |_, builder| test_builder(port, port, builder));
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        let (actor, _events) = channel_actor();
        actor
            .send(RunCtx(|act: &mut DenonActor, ctx: &mut Ctx<_>| {
                act.want = true;
                act.set_status(Connecting);
                act.connect_failed(Instant::now(), ctx);
            }))
            .await
            .expect("send");
        advance(Duration::from_millis(399)).await;
        assert_eq!((Disconnected, true, 1), status_and_timer(&actor).await);
        advance(Duration::from_millis(101)).await;
        assert_eq!((Connecting, false, 1), status_and_timer(&actor).await);
        actor.send(DeviceMsg::Disconnect).await.expect("disconnect");
    })
    .await;
}

/// What a wake of a Remote does for telnet, see `DenonActor::telnet_wake`.
async fn telnet_wake(actor: &DeviceAddr) -> Option<TelnetWake> {
    actor
        .send(Run(|act: &mut DenonActor| act.telnet_wake()))
        .await
        .expect("send")
}

#[tokio::test]
async fn a_wake_ends_the_telnet_reconnect_wait_of_the_library() {
    local(async {
        // Short connections make the wait double from 20 ms, so it grows large fast.
        TELNET_SETUP.set(Some(|config| {
            config.reconnect_min = Duration::from_millis(20);
            config.reconnect_max = Duration::from_secs(60);
            config.stable_after = Duration::from_secs(60);
        }));
        let rig = rig(answers_all, Duration::from_secs(60)).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        // Telnet is up: the wake does nothing.
        assert_eq!(None, telnet_wake(&rig.actor).await);
        rig.telnet.refuse(true);
        rig.telnet.close();
        // After 7 short connections, the next wait is 2.56 s.
        until("7 closed connections", || rig.telnet.refused() >= 7).await;
        until_async(
            "telnet down",
            || telnet_wake(&rig.actor),
            |w| *w == Some(TelnetWake::Library),
        )
        .await;
        rig.telnet.refuse(false);
        let connections = rig.telnet.connections();
        let woken = Instant::now();
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        until("a new connection", || {
            rig.telnet.connections() > connections
        })
        .await;
        assert!(
            woken.elapsed() < Duration::from_secs(1),
            "{:?}",
            woken.elapsed()
        );
    })
    .await;
}

/// After a start without telnet, a wake goes to `keep_telnet` and ends its wait, so telnet opens
/// at once. A later loss goes to the telnet task of the library. The time check needs that
/// `keep_telnet` makes no try of its own from 7.5 s to 8.5 s after the start.
#[tokio::test]
async fn a_wake_ends_the_wait_of_keep_telnet_in_the_actor() {
    local(async {
        let (socket, port) = closed_port();
        let http = Fake::start(true).await;
        let telnet = FakeTelnet::start(answers_all).await;
        let http_port = http.port();
        let setup: TestBuilder = Rc::new(move |_, builder| test_builder(http_port, port, builder));
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
        let events = Arc::new(Mutex::new(Vec::new()));
        let actor = DenonActor::new("SERIAL0000001".into(), cfg(), collector(&events))
            .with_retry_delay(Duration::from_secs(60))
            .start();
        let started = Instant::now();
        actor.send(DeviceMsg::Connect).await.expect("connect");
        until_async(
            "the connect",
            || async { actor.send(Wants).await.expect("send").status },
            |status| *status == DeviceStatus::Connected,
        )
        .await;
        assert_eq!(Some(TelnetWake::KeepTelnet), telnet_wake(&actor).await);
        // Part of the time check, see the doc of this test.
        tokio::time::sleep_until(started + Duration::from_millis(7500)).await;
        open(socket, telnet.port);
        let woken = Instant::now();
        actor.send(DeviceMsg::Connect).await.expect("wake");
        let connected = || async {
            actor
                .send(Run(|act: &mut DenonActor| {
                    act.avr
                        .as_ref()
                        .is_some_and(|avr| avr.is_telnet_connected())
                }))
                .await
                .expect("send")
        };
        until_async("telnet open", connected, |up| *up).await;
        assert!(
            woken.elapsed() < Duration::from_secs(1),
            "{:?}",
            woken.elapsed()
        );
        // `keep_telnet` ended: a later loss goes to the telnet task of the library.
        telnet.refuse(true);
        telnet.close();
        // One read for both: the library can open a short connection between two reads.
        let wake = until_async("telnet down", || telnet_wake(&actor), Option::is_some).await;
        assert_eq!(Some(TelnetWake::Library), wake);
    })
    .await;
}

#[tokio::test]
async fn a_wake_does_nothing_for_telnet_in_http_mode() {
    local(async {
        let (actor, _events, _http) = connect_http_only(cfg()).await;
        until_async(
            "the connect",
            || async { actor.send(Wants).await.expect("send").status },
            |status| *status == DeviceStatus::Connected,
        )
        .await;
        assert_eq!(None, telnet_wake(&actor).await);
    })
    .await;
}

#[tokio::test]
async fn a_wake_ends_the_wait_of_keep_telnet() {
    local(async {
        let (socket, port) = closed_port();
        let http = Fake::start(true).await;
        let telnet = FakeTelnet::start(answers_all).await;
        let info = (*http.avr().await.info()).clone();
        let mut telnet_config = test_telnet_config(port);
        // Own limit: a try to the closed port ends fast, also if the system drops the packet.
        telnet_config.connect_timeout = Duration::from_millis(50);
        let avr = Arc::new(
            denon_marantz::Avr::builder("127.0.0.1")
                .known(info)
                .telnet_config(telnet_config)
                .connect()
                .await
                .expect("connect"),
        );
        let wake = Rc::new(Notify::new());
        let keep = tokio::task::spawn_local(discovery::keep_telnet(
            Arc::clone(&avr),
            Instant::now(),
            "AVR".into(),
            Rc::clone(&wake),
        ));
        // Part of the time check: the tries at about 0, 0.5 and 1.5 s fail, and the next try is
        // at about 3.5 s.
        tokio::time::sleep(Duration::from_millis(1800)).await;
        open(socket, telnet.port);
        let woken = Instant::now();
        wake.notify_one();
        tokio::time::timeout(WAIT_LIMIT, keep)
            .await
            .expect("telnet open")
            .expect("task");
        assert!(
            woken.elapsed() < Duration::from_secs(1),
            "{:?}",
            woken.elapsed()
        );
        assert!(avr.is_telnet_connected());
    })
    .await;
}

/// A wake right after a failed try does not make the next try come sooner than 0.5 s after it.
#[tokio::test]
async fn a_wake_after_a_try_of_keep_telnet_waits_half_a_second() {
    local(async {
        let (socket, port) = closed_port();
        let http = Fake::start(true).await;
        let telnet = FakeTelnet::start(answers_all).await;
        let info = (*http.avr().await.info()).clone();
        let mut telnet_config = test_telnet_config(port);
        // Own limit: a try to the closed port ends fast, also if the system drops the packet.
        telnet_config.connect_timeout = Duration::from_millis(50);
        let avr = Arc::new(
            denon_marantz::Avr::builder("127.0.0.1")
                .known(info)
                .telnet_config(telnet_config)
                .connect()
                .await
                .expect("connect"),
        );
        let wake = Rc::new(Notify::new());
        let started = Instant::now();
        let keep = tokio::task::spawn_local(discovery::keep_telnet(
            Arc::clone(&avr),
            Instant::now(),
            "AVR".into(),
            Rc::clone(&wake),
        ));
        // Only orders the steps: the first try fails at about 0 s. A wake before it or during it
        // also gives a try 0.5 s after it.
        tokio::time::sleep(Duration::from_millis(100)).await;
        open(socket, telnet.port);
        wake.notify_one();
        tokio::time::timeout(WAIT_LIMIT, keep)
            .await
            .expect("telnet open")
            .expect("task");
        assert!(
            started.elapsed() >= Duration::from_millis(500),
            "{:?}",
            started.elapsed()
        );
        assert!(avr.is_telnet_connected());
    })
    .await;
}
