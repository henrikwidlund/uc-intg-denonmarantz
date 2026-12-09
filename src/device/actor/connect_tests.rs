// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of connect, reconnect, look up and close against a fake receiver.

use super::DenonActor;
use super::tests::test_hooks::{CurrentAvr, HoldCommandLock, LoseConnection, Refreshing, Wants};
use super::tests::{
    ANSWER_QUIET, Collector, FAKE_MAC, FAKE_SERIAL, PORT_PAGE, QUICK, Rig, VIDEO_PAGE, answers_all,
    avr_on, cfg, changes_count, configs, connect_http_only, connect_http_only_to,
    dynamic_eq_queries_after_the_start, failed_connect_rig, fake_info, first_states, forward,
    http_actor_with_timeout, leaves_out_the_dynamic_eq, lock_free, media_state, on_port,
    probe_status, rig, rig_on_timeout, rig_with, rig_with_telnet,
    setup_change_during_the_disconnect_wait, status_count, stored_info, until_probe_idle, wants,
};
use crate::config_store::{self, DeviceConfig};
use crate::device::discovery::{
    self, Known, TEST_BUILDER, TEST_DISCOVERY, TEST_SIGNAL_CHECKS, TestBuilder,
};
use crate::device::{Command, Connect, DeviceEvent, DeviceStatus, Disconnect, UpdateConfig};
use crate::entities::EntityKind;
use crate::test_support::{
    Fake, FakeTelnet, FakeWeb, plain_listener, quick_http, quick_http_with_timeout, test_builder,
    until, until_async, until_with,
};
use actix::{Actor, Addr};
use denon_marantz::{Brand, DiscoveredReceiver, Info, ReceiverType, TypeProof};
use serde_json::Value;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[actix::test]
async fn a_disconnect_drops_the_receiver_at_once() {
    // A query has no answer: the start waits 60 s before it asks again.
    let rig = rig(leaves_out_the_dynamic_eq, Duration::from_secs(60)).await;
    dynamic_eq_queries_after_the_start(&rig).await;
    let avr = rig
        .actor
        .send(CurrentAvr)
        .await
        .expect("send")
        .expect("avr");
    rig.actor.send(Disconnect).await.expect("disconnect");
    until("the receiver is dropped", || avr.upgrade().is_none()).await;
}

#[actix::test]
async fn a_lost_telnet_connection_is_read_over_http_and_read_again_when_it_is_back() {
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
}

#[actix::test]
async fn a_disconnect_during_the_read_after_a_telnet_reconnect_drops_the_receiver_at_once() {
    let http = Fake::start(true).await;
    let rig = rig_on_timeout(http, |_| cfg(), answers_all, QUICK, Duration::from_secs(30)).await;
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
    rig.actor.send(Disconnect).await.expect("disconnect");
    until("the receiver is dropped", || avr.upgrade().is_none()).await;
}

#[actix::test]
async fn a_reconnect_asks_for_each_group_of_the_start_once() {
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
}

#[actix::test]
async fn a_receiver_with_a_new_address_is_found_by_its_serial_number() {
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
    let collector = Collector(events.clone()).start();
    let cfg = DeviceConfig {
        address: OLD.into(),
        ..cfg()
    };
    let actor = DenonActor::new("SERIAL0000001".into(), cfg, collector.recipient())
        .with_retry_delay(QUICK)
        .with_poll_interval(QUICK)
        .start();
    actor.send(Connect).await.expect("connect");
    until("the first read", || old_telnet.count("SLP?") >= 1).await;

    old_http.leave();
    old_telnet.leave();
    // Three failed reads over HTTP, the old address again, then the search.
    let found = || {
        events
            .lock()
            .expect("lock")
            .iter()
            .any(|event| matches!(event, DeviceEvent::Config { cfg, .. } if cfg.address == NEW))
    };
    let detail = || {
        let statuses: Vec<_> = events
            .lock()
            .expect("lock")
            .iter()
            .filter_map(|event| match event {
                DeviceEvent::Status { status, .. } => Some(*status),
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
}

#[actix::test]
async fn the_host_name_is_resolved_when_the_stored_address_fails() {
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
    let collector = Collector(events.clone()).start();
    let cfg = DeviceConfig {
        address: STORED.into(),
        host: Some("localhost".into()),
        ..cfg()
    };
    let actor = DenonActor::new("SERIAL0000001".into(), cfg, collector.recipient())
        .with_retry_delay(QUICK)
        .start();
    actor.send(Connect).await.expect("connect");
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
}

/// An actor that is connected to a fake receiver whose telnet port refuses connects. Gives the
/// actor, the fake receiver and the telnet port. Start the fake telnet port on it later.
async fn connected_without_telnet() -> (Addr<DenonActor>, Fake, u16) {
    let http = Fake::start(true).await;
    // A free port that refuses connects until the fake telnet port starts on it.
    let telnet_port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("free port")
        .port();
    let http_port = http.port();
    let setup: TestBuilder =
        Rc::new(move |_, builder| test_builder(http_port, telnet_port, builder));
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    let events = Arc::new(Mutex::new(Vec::new()));
    let collector = Collector(events.clone()).start();
    let actor = DenonActor::new("SERIAL0000001".into(), cfg(), collector.recipient())
        .with_retry_delay(Duration::from_secs(60))
        .start();
    actor.send(Connect).await.expect("connect");
    until("connected", || {
        status_count(&events, DeviceStatus::Connected) == 1
    })
    .await;
    (actor, http, telnet_port)
}

// The library does not try again when the start cannot open telnet, for example while the network
// of the Remote is not ready after wake-up.
#[actix::test]
async fn telnet_opens_when_the_port_answers_after_the_start() {
    let (_actor, _http, telnet_port) = connected_without_telnet().await;
    // Only orders the steps: the port opens some time after the start.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let telnet = FakeTelnet::start_at(telnet_port, answers_all).await;
    until("telnet", || telnet.connections() >= 1).await;
    until("the extra values", || telnet.count("PV?") >= 1).await;
}

#[actix::test]
async fn standby_stops_the_telnet_tries() {
    let (actor, _http, telnet_port) = connected_without_telnet().await;
    actor.send(Disconnect).await.expect("disconnect");
    let telnet = FakeTelnet::start_at(telnet_port, answers_all).await;
    // Time for a connect that must not come: the fast tries would connect within 50 ms.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(0, telnet.connections());
}

#[actix::test]
async fn a_connect_during_the_disconnect_wait_keeps_the_connection_like_a_new_one() {
    let http = Fake::start(true).await;
    let http_port = http.port();
    let setup: TestBuilder = Rc::new(move |_, builder| test_builder(http_port, 1, builder));
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    let events = Arc::new(Mutex::new(Vec::new()));
    let collector = Collector(events.clone()).start();
    let cfg = DeviceConfig {
        use_telnet: false,
        ..cfg()
    };
    let actor = DenonActor::new("SERIAL0000001".into(), cfg, collector.recipient())
        .with_poll_interval(QUICK)
        .start();
    actor.send(Connect).await.expect("connect");
    // The connect also reads the receiver: the poll is checked after it.
    until("the connect", || {
        status_count(&events, DeviceStatus::Connected) > 0
    })
    .await;
    let connected = http.app_commands();
    until("the first poll", || http.app_commands() > connected).await;
    let command = Command::new(EntityKind::MediaPlayer, "off".into(), None);
    let disconnects = status_count(&events, DeviceStatus::Disconnected);
    // The disconnect waits for the command, and the connect comes during that wait.
    let sent = actor.send(command);
    actor.do_send(Disconnect);
    actor.do_send(Connect);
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
}

/// A disconnect, a connect and a disconnect while a command runs: only the wait of the last
/// disconnect closes the connection.
#[actix::test]
async fn the_wait_of_an_earlier_disconnect_does_not_close_the_connection() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
    rig.actor
        .send(HoldCommandLock(Duration::from_secs(4)))
        .await
        .expect("hold");
    rig.actor.send(Disconnect).await.expect("disconnect");
    // Part of the time check: the second wait starts 1 s after the first one.
    tokio::time::sleep(Duration::from_secs(1)).await;
    rig.actor.send(Connect).await.expect("connect");
    rig.actor.send(Disconnect).await.expect("disconnect");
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
}

/// Wait until the command lock is free. A disconnect wait that waits for the lock gets it first,
/// so it has ended then.
async fn until_lock_free(rig: &Rig) {
    until_async("the free command lock", || lock_free(rig), |free| *free).await;
}

#[actix::test]
async fn a_connect_after_a_setup_change_in_the_disconnect_wait_connects_again() {
    let (rig, connected) = setup_change_during_the_disconnect_wait().await;
    rig.actor.send(Connect).await.expect("connect");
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
}

/// The close at the end of the wait drops the setup change: a connect in a later wait keeps the
/// connection.
#[actix::test]
async fn a_setup_change_in_a_disconnect_wait_that_closes_does_not_reconnect_later() {
    let (rig, connected) = setup_change_during_the_disconnect_wait().await;
    let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
    until("the close", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
    })
    .await;
    rig.actor.send(Connect).await.expect("connect");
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
    rig.actor.send(Disconnect).await.expect("disconnect");
    rig.actor.send(Connect).await.expect("connect");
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

#[actix::test]
async fn a_stalled_connect_is_started_again() {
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
}

#[actix::test]
async fn a_stalled_start_is_started_again() {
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
}

#[actix::test]
async fn a_connect_without_a_short_last_time_has_no_limit() {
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

#[actix::test]
async fn a_stalled_connect_is_started_again_four_times_at_most() {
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
}

#[actix::test]
async fn the_stored_brand_is_used_if_the_description_names_none() {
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
}

#[actix::test]
async fn a_changed_receiver_type_is_looked_up_again() {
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
}

#[actix::test]
async fn a_look_up_connect_takes_the_stored_quick_selects() {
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
}

#[actix::test]
async fn an_error_answer_does_not_make_a_newer_receiver_the_oldest_type() {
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
}

#[actix::test]
async fn a_type_that_is_not_proven_is_not_saved() {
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
            DeviceEvent::Config { cfg, .. } => Some(cfg),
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
}

#[actix::test]
async fn another_receiver_at_the_stored_address_is_not_used() {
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
                DeviceEvent::Status { status, .. } => Some(*status),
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
}

/// The entities of the first event that the actor sent after its first status `end`, a stored
/// configuration not counted. `None` until that event came. `Err` with the event if it is not a
/// change with the state of each of its entities.
fn states_after(
    events: &Mutex<Vec<DeviceEvent>>,
    end: DeviceStatus,
) -> Option<Result<Vec<EntityKind>, String>> {
    let events = events.lock().expect("lock");
    let at = events
        .iter()
        .position(|event| matches!(event, DeviceEvent::Status { status, .. } if *status == end))?;
    let next = events[at + 1..]
        .iter()
        .find(|event| !matches!(event, DeviceEvent::Config { .. }))?;
    Some(match next {
        DeviceEvent::Changes { changes, .. }
            if changes.iter().all(|(_, attrs)| attrs.contains_key("state")) =>
        {
            Ok(changes.iter().map(|(kind, _)| *kind).collect())
        }
        other => Err(format!("{other:?}")),
    })
}

/// The controller answers a held `get_entity_states` request with the first change after the
/// end status of a connect. This change must have all entities. With a connection, it comes
/// when the first values are known, see `DenonActor::hold_first_emit`.
fn assert_all_entities(kinds: &[EntityKind]) {
    assert_eq!(Some(&EntityKind::MediaPlayer), kinds.first());
    assert!(kinds.contains(&EntityKind::Remote), "{kinds:?}");
    let others = |kind: &&EntityKind| !matches!(kind, EntityKind::MediaPlayer | EntityKind::Remote);
    assert!(kinds.iter().filter(others).count() > 1, "{kinds:?}");
}

#[actix::test]
async fn all_states_come_first_after_the_status_of_a_connection() {
    let rig = rig(answers_all, Duration::from_secs(60)).await;
    until("the states of the connection", || {
        states_after(&rig.events, DeviceStatus::Connected).is_some()
    })
    .await;
    let kinds = states_after(&rig.events, DeviceStatus::Connected)
        .expect("event")
        .expect("states");
    assert_all_entities(&kinds);
}

/// A rig whose receiver holds the answer to the sound mode query of the start back. The start
/// waits for the answer during the test. The first send of a connection waits `limit` at most.
async fn rig_with_held_start(limit: Duration) -> (Rig, crate::test_support::Hold) {
    // Below the signal check time of the library, as its settings need.
    ANSWER_QUIET.set(Some(Duration::from_secs(4)));
    let telnet = FakeTelnet::start(answers_all).await;
    let hold = telnet.hold_after("PW?", "MS?");
    let http = Fake::start(true).await;
    let timeout = quick_http().request_timeout;
    let rig = rig_with_telnet(
        http,
        telnet,
        |_| cfg(),
        timeout,
        |actor| actor.with_first_emit_limit(limit),
    )
    .await;
    (rig, hold)
}

#[actix::test]
async fn the_first_states_of_a_connection_wait_for_the_answers_of_the_start() {
    let (rig, hold) = rig_with_held_start(Duration::from_secs(60)).await;
    until("the connection", || {
        status_count(&rig.events, DeviceStatus::Connected) == 1
    })
    .await;
    // Time for states that must not come.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(states_after(&rig.events, DeviceStatus::Connected).is_none());
    hold.release();
    until("the states of the connection", || {
        states_after(&rig.events, DeviceStatus::Connected).is_some()
    })
    .await;
    let kinds = states_after(&rig.events, DeviceStatus::Connected)
        .expect("event")
        .expect("states");
    assert_all_entities(&kinds);
    // The first states have the values of the start.
    let first = first_states(&rig.events);
    assert!(
        first.get("sound_mode").is_some_and(|mode| mode != ""),
        "{first:?}"
    );
}

#[actix::test]
async fn the_first_states_of_a_connection_come_after_the_limit_without_the_answers() {
    let (rig, _hold) = rig_with_held_start(Duration::from_millis(200)).await;
    until("the states of the connection", || {
        states_after(&rig.events, DeviceStatus::Connected).is_some()
    })
    .await;
    let kinds = states_after(&rig.events, DeviceStatus::Connected)
        .expect("event")
        .expect("states");
    assert_all_entities(&kinds);
    assert_eq!(
        Some(&Value::from("")),
        first_states(&rig.events).get("sound_mode")
    );
}

#[actix::test]
async fn the_first_states_without_telnet_come_when_the_pages_of_the_start_are_in() {
    let http = Fake::start(true).await;
    let http_port = http.port();
    let setup: TestBuilder = Rc::new(move |_, builder| test_builder(http_port, 1, builder));
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let collector = Collector(events.clone()).start();
    let cfg = DeviceConfig {
        use_telnet: false,
        ..cfg()
    };
    // The limit does not end the hold in the time of the test.
    let actor = DenonActor::new(cfg.id.as_str().into(), cfg, collector.recipient())
        .with_first_emit_limit(Duration::from_secs(60))
        .start();
    actor.send(Connect).await.expect("connect");
    until("the states of the connection", || {
        states_after(&events, DeviceStatus::Connected).is_some()
    })
    .await;
    let kinds = states_after(&events, DeviceStatus::Connected)
        .expect("event")
        .expect("states");
    assert_all_entities(&kinds);
}

#[actix::test]
async fn a_connection_that_is_lost_before_the_first_states_sends_unavailable_only() {
    let (rig, hold) = rig_with_held_start(Duration::from_secs(60)).await;
    until("the connection", || {
        status_count(&rig.events, DeviceStatus::Connected) == 1
    })
    .await;
    rig.actor.send(LoseConnection).await.expect("lose");
    until("the states", || changes_count(&rig.events) > 1).await;
    assert_eq!(
        Some(Value::from("UNAVAILABLE")),
        first_states(&rig.events).get("state").cloned()
    );
    let sent = changes_count(&rig.events);
    hold.release();
    // Time for states of the lost connection that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(sent, changes_count(&rig.events));
}

#[actix::test]
async fn a_disconnect_before_the_first_states_sends_them_at_once() {
    let (rig, _hold) = rig_with_held_start(Duration::from_secs(60)).await;
    until("the connection", || {
        status_count(&rig.events, DeviceStatus::Connected) == 1
    })
    .await;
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
async fn all_states_come_right_after_the_status_of_a_failed_connect() {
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
    _actor: Addr<DenonActor>,
    events: Arc<Mutex<Vec<DeviceEvent>>>,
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
    let collector = Collector(events.clone()).start();
    let cfg = DeviceConfig {
        address: OTHER_HOST.into(),
        host: host.map(Into::into),
        ..cfg()
    };
    let actor = DenonActor::new("SERIAL0000001".into(), cfg, collector.recipient())
        .with_retry_delay(QUICK)
        .start();
    actor.send(Connect).await.expect("connect");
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

#[actix::test]
async fn another_receiver_at_the_stored_address_makes_the_host_name_be_tried() {
    let rig = other_at_the_stored_address(Some(OWN_HOST), Vec::new()).await;
    connects_to_the_own_receiver(&rig).await;
}

#[actix::test]
async fn another_receiver_at_the_stored_address_makes_the_receiver_be_searched() {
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
}

#[actix::test]
async fn a_disconnect_closes_telnet_gracefully() {
    let rig = rig(answers_all, QUICK).await;
    let telnet = &rig.telnet;
    until("telnet connected", || {
        telnet.open_connections() >= 1 && !telnet.received().is_empty()
    })
    .await;
    let open = telnet.connections();
    rig.actor.send(Disconnect).await.expect("disconnect");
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
}

#[actix::test]
async fn another_receiver_at_the_stored_address_is_looked_up() {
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
    assert!(
        stored_info(&rig.events).is_none_or(|i| i.mac_address.as_deref() == Some(OTHER_MAC)),
        "the values of the other receiver are not stored"
    );
}

#[actix::test]
async fn a_failed_connect_with_the_stored_values_looks_the_receiver_up_at_once() {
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
}

#[actix::test]
async fn another_receiver_is_looked_up_on_each_try_until_it_is_found() {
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
    rig.actor.send(Disconnect).await.expect("disconnect");
    let checks = TEST_SIGNAL_CHECKS.with(|s| std::mem::take(&mut *s.borrow_mut()));
    (checks, rig.http.description_reads())
}

#[actix::test]
async fn a_look_up_gives_the_signal_time_to_the_library() {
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
}

#[actix::test]
async fn a_connect_with_stored_values_gives_the_signal_time_to_the_library() {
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
}

#[actix::test]
async fn a_disconnect_during_a_signal_read_drops_the_receiver_at_once() {
    // The start reads the video page twice: the library asks again after an answer that it
    // cannot read. Later reads of it are signal reads and get no answer for 60 s. The other pages
    // answer at once, so that only the signal read waits.
    let web = FakeWeb::start_slow_after(200, Duration::from_secs(60), Some((VIDEO_PAGE, 2))).await;
    let (actor, _events, _http) =
        http_actor_with_timeout(cfg(), &web, Duration::from_secs(30)).await;
    until("the signal read", || web.requests(VIDEO_PAGE) >= 3).await;
    let avr = actor.send(CurrentAvr).await.expect("send").expect("avr");
    actor.send(Disconnect).await.expect("disconnect");
    until("the receiver is dropped", || avr.upgrade().is_none()).await;
}

#[actix::test]
async fn a_disconnect_during_the_start_drops_the_receiver_at_once() {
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
    actor.send(Disconnect).await.expect("disconnect");
    until("the receiver is dropped", || avr.upgrade().is_none()).await;
}

#[actix::test]
async fn a_disconnect_during_a_read_of_the_state_drops_the_receiver_at_once() {
    let web = FakeWeb::start(404).await;
    let (actor, events, http) = http_actor_with_timeout(cfg(), &web, Duration::from_secs(30)).await;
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
    actor.send(Disconnect).await.expect("disconnect");
    until("the receiver is dropped", || avr.upgrade().is_none()).await;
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
    rig.actor.send(UpdateConfig(renamed)).await.expect("update");
    until("the entities", || changes_count(&rig.events) > sent).await;
}

/// A disconnect without a link, for example a standby after a failed connect, does not make the
/// entities available.
#[actix::test]
async fn a_disconnect_without_a_link_keeps_the_entities_unavailable() {
    let rig = failed_connect_rig(Duration::from_secs(15)).await;
    until("unavailable", || {
        media_state(&rig.events) == Some(Value::from("UNAVAILABLE"))
    })
    .await;
    rig.actor.send(Disconnect).await.expect("disconnect");
    entities_after_a_rename(&rig).await;
    assert_eq!(Some(Value::from("UNAVAILABLE")), media_state(&rig.events));
}

/// A disconnect with a live link, for example a standby, keeps the state of the entities.
#[actix::test]
async fn a_disconnect_with_a_live_link_keeps_the_state_of_the_entities() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    rig.telnet.send("ZMOFF");
    until("off", || media_state(&rig.events) == Some("OFF".into())).await;
    let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
    rig.actor.send(Disconnect).await.expect("disconnect");
    until("the disconnect", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
    })
    .await;
    entities_after_a_rename(&rig).await;
    assert_eq!(Some("OFF".into()), media_state(&rig.events));
}

/// A connection that is lost in the wait of a disconnect is handled as that disconnect: the
/// entities keep their state.
#[actix::test]
async fn a_lost_connection_in_the_disconnect_wait_keeps_the_state_of_the_entities() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    rig.telnet.send("ZMOFF");
    until("off", || media_state(&rig.events) == Some("OFF".into())).await;
    let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
    rig.actor
        .send(HoldCommandLock(Duration::from_secs(1)))
        .await
        .expect("hold");
    rig.actor.send(Disconnect).await.expect("disconnect");
    rig.actor.send(LoseConnection).await.expect("lose");
    until("the disconnect", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
    })
    .await;
    let state = rig.actor.send(Wants).await.expect("send");
    assert!(!state.want && state.keep_state, "{state:?}");
    entities_after_a_rename(&rig).await;
    assert_eq!(Some("OFF".into()), media_state(&rig.events));
}

/// A connection that is lost in the wait of a disconnect, and a connect in the same wait: the
/// entities keep their state until the new connection reports.
#[actix::test]
async fn a_connect_after_a_lost_connection_in_the_disconnect_wait_keeps_the_state() {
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
    rig.actor.send(Disconnect).await.expect("disconnect");
    rig.actor.send(LoseConnection).await.expect("lose");
    rig.actor.send(Connect).await.expect("connect");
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
}
