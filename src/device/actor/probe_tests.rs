// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of the probe against a fake receiver.

use super::tests::test_hooks::{
    CurrentAvr, HoldCommandLock, LoseProbe, RelinkSyncedNow, SkipLinkEvents,
};
use super::tests::{
    QUICK, Rig, answers_all, cfg, configs, failed_connect_rig, fake_info, local, on_port,
    probe_status, probed_cfg, rig, rig_of, rig_on, rig_on_timeout, rig_with, rig_with_telnet,
    status_count, stored_info, until_probe_idle,
};
use crate::config_store::{self, DeviceConfig};
use crate::device::discovery::{self, GatedAvr, TEST_BUILDER, TestBuilder};
use crate::device::heos::TEST_HEOS;
use crate::device::{DeviceEvent, DeviceMsg, DeviceStatus};
use crate::test_support::{
    Fake, FakeHeos, FakeTelnet, HEOS_VERSION, HeosItem, Hold, quick_http, test_builder, until,
    until_async,
};
use denon_marantz::Info;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

/// A receiver that answers every query, with the main zone on, but not the queries of the
/// vertical stretch and the reference level: it does not have them.
fn without_stretch_and_level(line: &str) -> Vec<String> {
    match line {
        "ZM?" => vec!["ZMON".into()],
        "VSVST ?" | "PSREFLEV ?" => Vec::new(),
        _ => answers_all(line),
    }
}

/// Use the fake telnet port with `answers` for all connections on this thread.
async fn probe_telnet(answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static) -> FakeTelnet {
    let telnet = FakeTelnet::start(answers).await;
    let port = telnet.port;
    let setup: TestBuilder = Rc::new(move |_, builder| test_builder(1, port, builder));
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    telnet
}

/// Receiver values without the device information: the library offers what the spec has.
fn probe_info() -> Info {
    config_store::read_with_version(cfg(), "0301")
        .info()
        .cloned()
        .expect("info")
}

#[tokio::test]
async fn the_probe_finds_the_values_that_the_receiver_does_not_have() {
    local(async {
        use denon_marantz::Query;
        let telnet = probe_telnet(without_stretch_and_level).await;
        let stored = denon_marantz::QuerySet::EMPTY.with(Query::Mute);
        let probe = discovery::probe("127.0.0.1", probe_info(), stored, "AVR")
            .await
            .expect("probe");
        assert!(probe.complete);
        assert!(probe.absent.contains(Query::VerticalStretch));
        assert!(probe.absent.contains(Query::ReferenceLevel));
        // An answered value leaves the stored set.
        assert!(!probe.absent.contains(Query::Mute));
        // Only queries that read are sent.
        assert!(telnet.received().iter().all(|line| line.ends_with('?')));
    })
    .await;
}

#[tokio::test]
async fn the_probe_does_not_run_while_the_main_zone_is_off() {
    local(async {
        let _telnet = probe_telnet(|line| match line {
            "ZM?" => vec!["ZMOFF".into()],
            "PW?" => vec!["PWSTANDBY".into()],
            _ => answers_all(line),
        })
        .await;
        let error = discovery::probe(
            "127.0.0.1",
            probe_info(),
            denon_marantz::QuerySet::EMPTY,
            "AVR",
        )
        .await
        .expect_err("main zone off");
        assert!(
            matches!(error, denon_marantz::Error::MainZoneOff),
            "{error}"
        );
    })
    .await;
}

/// A telnet connection to the fake receiver at the port of [`probe_telnet`], with a gate of its
/// own.
async fn probe_connection() -> GatedAvr {
    let avr = discovery::connect_known(
        "127.0.0.1",
        probe_info(),
        denon_marantz::MissingSources::default(),
        0,
        denon_marantz::QuerySet::EMPTY,
    )
    .await
    .expect("connect");
    avr.telnet_connect().await.expect("telnet");
    GatedAvr::from(avr)
}

#[tokio::test]
async fn the_reads_of_a_connection_leave_out_what_its_probe_found_missing() {
    local(async {
        use denon_marantz::{Ask, Query};
        let telnet = probe_telnet(without_stretch_and_level).await;
        let avr = probe_connection().await;
        let stored = denon_marantz::QuerySet::EMPTY;
        let probe = avr.probe(stored, "AVR", discovery::PROBE_LIMIT).await;
        assert!(
            probe
                .expect("probe")
                .absent
                .contains(Query::VerticalStretch)
        );
        // The connection has the absent values of the probe.
        assert!(avr.avr().info().absent.contains(Query::VerticalStretch));
        let (stretch, power) = (telnet.count("VSVST ?"), telnet.count("ZM?"));
        // The library does not filter these asks: the reads leave them out.
        let asks = [
            Ask::Query(Query::VerticalStretch),
            Ask::Raw("VSVST ?"),
            Ask::Raw("ZM?"),
        ];
        avr.ask(asks.to_vec()).await.expect("ask");
        until("the power query", || telnet.count("ZM?") > power).await;
        assert_eq!(stretch, telnet.count("VSVST ?"), "{:?}", telnet.received());
    })
    .await;
}

#[tokio::test]
async fn a_refresh_waits_for_the_end_of_a_probe_on_the_same_connection() {
    local(async {
        use denon_marantz::Query;
        use std::cell::Cell;
        let telnet = probe_telnet(without_stretch_and_level).await;
        // One connection, as on a receiver that allows only one.
        let avr = probe_connection().await;
        let done = Cell::new(false);
        let probe = async {
            let stored = denon_marantz::QuerySet::EMPTY;
            let result = avr.probe(stored, "AVR", discovery::PROBE_LIMIT).await;
            done.set(true);
            result
        };
        let refresh = async {
            // `join` starts the probe first: the refreshes come while it runs.
            for _ in 0..3 {
                let _ = avr.telnet_refresh().await;
                assert!(done.get(), "a refresh ended during the probe");
            }
        };
        let (probe, ()) = tokio::join!(probe, refresh);
        let probe = probe.expect("probe");
        assert!(probe.complete);
        assert!(probe.absent.contains(Query::VerticalStretch));
        assert_eq!(1, telnet.connections());
    })
    .await;
}

#[tokio::test]
async fn the_tries_of_a_probe_share_one_time_limit() {
    local(async {
        // The receiver does not answer the power query of the probe: the try ends at its time limit.
        // The first try gets all the time, so no time is left for more tries. Only the probe asks
        // `VSVST ?`, once per try. On a slow test machine the first try can reach the limit before it
        // asks `VSVST ?`. The logic of the tries is tested with paused time in
        // `discovery::page_tests::the_tries_of_a_probe_share_the_time_limit`.
        let telnet = probe_telnet(without_stretch_and_level).await;
        let _held = telnet.hold_after("VSVST ?", "ZM?");
        let limit = Duration::from_secs(1);
        let start = Instant::now();
        let probe = discovery::probe_within(
            "127.0.0.1",
            probe_info(),
            denon_marantz::QuerySet::EMPTY,
            "AVR",
            limit,
        )
        .await
        .expect("probe");
        assert!(!probe.complete);
        assert!(start.elapsed() >= limit, "{:?}", start.elapsed());
        assert!(telnet.count("VSVST ?") <= 1, "{:?}", telnet.received());
    })
    .await;
}

/// Check while reads of the start (or of a telnet reconnect) wait at `hold`: the answers are not
/// in, and no probe runs. `started` probes were started. Then release the reads.
async fn release_without_probe(rig: &Rig, hold: &Hold, started: u64) {
    hold.until_waiting().await;
    let status = probe_status(rig).await;
    assert!(
        !status.synced && !status.running && status.started == started,
        "{status:?}"
    );
    hold.release();
}

/// Wait until a probe runs.
async fn until_probe_runs(rig: &Rig) {
    until_async(
        "a probe that runs",
        || probe_status(rig),
        |status| status.running,
    )
    .await;
}

/// Answers of [`without_stretch_and_level`] that hold back the answer to the power query of the
/// first probe: that probe waits until its time limit, or until the test sends `ZMON`. `held`
/// counts the held answers.
fn holding_the_first_probe(held: Arc<AtomicUsize>) -> impl Fn(&str) -> Vec<String> {
    use std::sync::atomic::AtomicBool;
    let probing = AtomicBool::new(false);
    move |line| {
        // Only the probe asks this; its power query comes after it.
        if line == "VSVST ?" {
            probing.store(true, Ordering::SeqCst);
        }
        if line == "ZM?"
            && probing.load(Ordering::SeqCst)
            && held.fetch_add(1, Ordering::SeqCst) == 0
        {
            return Vec::new();
        }
        without_stretch_and_level(line)
    }
}

/// A configuration with the values of the fake receiver at `port` and no probe.
fn unprobed_cfg(info: &Info, port: u16) -> DeviceConfig {
    cfg()
        .with_info(on_port(info.clone(), port))
        .with_probe(None)
}

/// A rig for [`unprobed_cfg`] whose first probe waits, see [`holding_the_first_probe`]. The
/// probes have the time limit `limit`.
async fn held_probe_rig(limit: Duration) -> (Rig, Arc<AtomicUsize>) {
    let info = fake_info().await;
    let held = Arc::new(AtomicUsize::new(0));
    let rig = rig_of(
        Fake::start(true).await,
        |port| unprobed_cfg(&info, port),
        holding_the_first_probe(held.clone()),
        quick_http().request_timeout,
        |actor| actor.with_retry_delay(QUICK).with_probe_limit(limit),
    )
    .await;
    until_probe_runs(&rig).await;
    (rig, held)
}

#[tokio::test]
async fn a_probe_that_loses_telnet_is_made_again_after_the_reads_of_the_reconnect() {
    local(async {
        use denon_marantz::Query;
        let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
        until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
        // The reads of the reconnect wait.
        rig.http.reads().hold();
        rig.telnet.close();
        until("a new telnet connection", || rig.telnet.connections() >= 2).await;
        // The new probe waits for the reads of the reconnect.
        assert!(probe_status(&rig).await.due);
        release_without_probe(&rig, rig.http.reads(), 1).await;
        until("the probe", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.complete && p.absent.contains(Query::VerticalStretch))
        })
        .await;
        assert_eq!(2, rig.telnet.connections());
    })
    .await;
}

#[tokio::test]
async fn a_probe_that_loses_telnet_before_the_reads_of_the_reconnect_waits_for_them() {
    local(async {
        let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
        until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
        // Telnet still counts as up: no new probe before the reads of the reconnect.
        let reads = rig.http.reads();
        reads.hold();
        rig.actor.send(LoseProbe).await.expect("send");
        let status = probe_status(&rig).await;
        assert!(!status.running && !status.synced, "{status:?}");
        assert_eq!(1, status.started);
        rig.actor.send(RelinkSyncedNow).await.expect("send");
        let status = probe_status(&rig).await;
        assert!(status.running, "{status:?}");
        assert_eq!(2, status.started);
        reads.release();
    })
    .await;
}

#[tokio::test]
async fn a_probe_that_loses_telnet_before_the_link_event_waits_for_the_reconnect() {
    local(async {
        let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
        until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
        // Telnet goes down and stays down. The actor does not see the link event yet.
        rig.actor.send(SkipLinkEvents).await.expect("send");
        rig.telnet.refuse(true);
        rig.telnet.close();
        let status = until_async(
            "the end of the probe",
            || probe_status(&rig),
            |status| !status.running,
        )
        .await;
        assert!(!status.refreshing && !status.synced, "{status:?}");
        assert_eq!(1, status.started);
    })
    .await;
}

#[tokio::test]
async fn a_probe_that_loses_telnet_without_a_link_event_starts_the_reads_of_the_reconnect() {
    local(async {
        let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
        until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
        rig.http.reads().hold();
        // Telnet still counts as up, and no link event comes.
        rig.actor.send(LoseProbe).await.expect("send");
        release_without_probe(&rig, rig.http.reads(), 1).await;
        let status = until_async(
            "a new probe",
            || probe_status(&rig),
            |status| status.started == 2,
        )
        .await;
        assert_eq!(1, status.relinks);
    })
    .await;
}

#[tokio::test]
async fn a_probe_that_loses_telnet_after_the_reads_of_the_reconnect_starts_again_at_once() {
    local(async {
        let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
        until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
        // The reads of the reconnect are in before the probe ends.
        rig.actor.send(RelinkSyncedNow).await.expect("send");
        assert_eq!(1, probe_status(&rig).await.started);
        rig.actor.send(LoseProbe).await.expect("send");
        let status = probe_status(&rig).await;
        assert!(status.running && status.synced, "{status:?}");
        assert_eq!(2, status.started);
    })
    .await;
}

#[tokio::test]
async fn a_setup_probe_that_loses_telnet_lets_the_next_probe_wait_for_the_reads_of_the_reconnect() {
    local(async {
        use denon_marantz::Query;
        let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
        until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
        // The setup probe ends the probe of the actor; its power query is not answered either.
        let power = rig.telnet.hold_after("VSVST ?", "ZM?");
        let probe = setup_probe(&rig);
        let lose = async {
            // Only the probes ask this: the setup probe waits for its power query.
            until("the setup probe", || rig.telnet.count("VSVST ?") >= 2).await;
            // The reads of the reconnect wait.
            rig.http.reads().hold();
            rig.telnet.close();
        };
        let (probe, ()) = tokio::join!(probe, lose);
        let probe = probed(probe);
        assert!(
            matches!(probe, Err(denon_marantz::Error::NotConnected)),
            "{probe:?}"
        );
        // The next probe gets its answers.
        power.release();
        // No probe before the reads of the reconnect, also while telnet still counts as up.
        release_without_probe(&rig, rig.http.reads(), 2).await;
        until("the probe", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.complete && p.absent.contains(Query::VerticalStretch))
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_probe_that_is_not_complete_is_not_made_again_in_the_same_connection() {
    local(async {
        let (rig, _held) = held_probe_rig(Duration::from_millis(500)).await;
        until("the probe", || stored_probe(&rig.events).is_some()).await;
        assert!(!stored_probe(&rig.events).expect("probe").complete);
        // A telnet reconnect is the same connection of the actor.
        rig.telnet.close();
        until("a new telnet connection", || rig.telnet.connections() >= 2).await;
        let status = until_probe_idle(&rig).await;
        assert!(status.due && status.finished, "{status:?}");
        assert_eq!(1, status.started);
    })
    .await;
}

#[tokio::test]
async fn a_setup_probe_ends_a_probe_of_the_actor() {
    local(async {
        use denon_marantz::Query;
        let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
        until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
        let probe = probed(setup_probe(&rig).await).expect("probe");
        assert!(probe.complete && probe.absent.contains(Query::VerticalStretch));
        // The actor stores the result and does not probe again in this connection.
        let status = until_probe_idle(&rig).await;
        assert!(status.finished && !status.due, "{status:?}");
        assert_eq!(2, status.started);
        assert_eq!(
            Some(probe.absent),
            stored_probe(&rig.events).map(|p| p.absent)
        );
    })
    .await;
}

#[tokio::test]
async fn the_probe_of_a_setup_that_is_gone_is_stored() {
    local(async {
        use denon_marantz::Query;
        let info = fake_info().await;
        // The power query of the probes waits.
        let telnet = FakeTelnet::start(without_stretch_and_level).await;
        let hold = telnet.hold_after("VSVST ?", "ZM?");
        let rig = rig_with_telnet(
            Fake::start(true).await,
            telnet,
            |port| unprobed_cfg(&info, port),
            quick_http().request_timeout,
            |actor| actor.with_retry_delay(QUICK),
        )
        .await;
        until_probe_runs(&rig).await;
        // The setup ends while its probe runs.
        let (reply, answer) = tokio::sync::oneshot::channel();
        rig.actor.do_send(DeviceMsg::ProbeNow(reply));
        until_async(
            "the start of the setup probe",
            || probe_status(&rig),
            |status| status.started >= 2,
        )
        .await;
        drop(answer);
        hold.release();
        until("the probe", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.complete && p.absent.contains(Query::VerticalStretch))
        })
        .await;
        // The actor stored the result of the setup probe: no probe of its own after it.
        let status = until_probe_idle(&rig).await;
        assert!(status.finished && !status.due, "{status:?}");
        assert_eq!(2, status.started);
    })
    .await;
}

#[tokio::test]
async fn a_configuration_without_the_probe_of_the_actor_keeps_it() {
    local(async {
        let info = fake_info().await;
        let rig = rig_with(
            |port| unprobed_cfg(&info, port),
            without_stretch_and_level,
            QUICK,
        )
        .await;
        until("the probe", || stored_probe(&rig.events).is_some()).await;
        until_probe_idle(&rig).await;
        // An option change of a controller that did not get the probe yet. The other values are the
        // ones of the actor: no reconnect.
        let current = configs(&rig.events).pop().expect("configuration");
        let changed = DeviceConfig {
            show_all_inputs: !current.show_all_inputs,
            ..current.with_probe(None)
        };
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(changed)))
            .await
            .expect("send");
        // Without the probe, one would be due.
        let status = probe_status(&rig).await;
        assert!(!status.due && !status.running, "{status:?}");
    })
    .await;
}

#[tokio::test]
async fn an_option_change_keeps_the_result_of_a_running_probe() {
    local(async {
        use denon_marantz::Query;
        let info = fake_info().await;
        let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
        until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
        // The configuration of the actor with another option: no reconnect.
        let current = configs(&rig.events)
            .pop()
            .unwrap_or_else(|| unprobed_cfg(&info, rig.http.port()));
        let changed = DeviceConfig {
            show_all_inputs: !current.show_all_inputs,
            ..current
        };
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(changed)))
            .await
            .expect("send");
        // The same probe runs on.
        let status = probe_status(&rig).await;
        assert!(status.running && status.started == 1, "{status:?}");
        // The answer to the power query of the probe.
        rig.telnet.send("ZMON");
        until("the probe", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.complete && p.absent.contains(Query::VerticalStretch))
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn closing_the_connection_ends_the_probe_and_frees_the_reads() {
    local(async {
        use denon_marantz::Query;
        let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
        until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        assert!(!probe_status(&rig).await.running);
        let connected = status_count(&rig.events, DeviceStatus::Connected);
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        until("the new connection", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        // The reads and the new probe do not wait for the ended one.
        until("the probe", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.complete && p.absent.contains(Query::VerticalStretch))
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_newer_probe_of_the_configuration_ends_the_wait_for_the_main_zone() {
    local(async {
        let info = fake_info().await;
        let rig = rig_on(
            Fake::start(false).await,
            |port| unprobed_cfg(&info, port),
            |line| match line {
                "ZM?" => vec!["ZMOFF".into()],
                "PW?" => vec!["PWSTANDBY".into()],
                _ => without_stretch_and_level(line),
            },
            QUICK,
        )
        .await;
        let status = until_probe_idle(&rig).await;
        assert!(status.due, "{status:?}");
        // A complete probe of the firmware of the receiver, in the configuration of the actor.
        let probe = config_store::ProbeResult {
            firmware: denon_marantz::FirmwareIds {
                heos: None,
                description: info.firmware.clone(),
            },
            complete: true,
            ..Default::default()
        };
        let stored = configs(&rig.events)
            .pop()
            .unwrap_or_else(|| unprobed_cfg(&info, rig.http.port()))
            .with_probe(Some(probe));
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(stored)))
            .await
            .expect("send");
        assert!(!probe_status(&rig).await.due);
        // The new source comes after the power change: its read shows that the actor took both.
        let codecs = rig.telnet.count("DC?");
        rig.telnet.send("ZMON");
        rig.telnet.send("SICD");
        until("the read after the new source", || {
            rig.telnet.count("DC?") > codecs
        })
        .await;
        let status = until_probe_idle(&rig).await;
        assert!(!status.due, "{status:?}");
        assert_eq!(0, rig.telnet.count("VSVST ?"));
    })
    .await;
}

#[tokio::test]
async fn a_setup_probe_waits_for_the_telnet_connection_of_the_actor() {
    local(async {
        use denon_marantz::Query;
        let rig = rig(without_stretch_and_level, QUICK).await;
        until_probe_idle(&rig).await;
        let reads = rig.http.app_commands();
        rig.telnet.refuse(true);
        rig.telnet.close();
        // While telnet is down, the state is read over HTTP.
        until("a read over HTTP", || rig.http.app_commands() > reads).await;
        let probe = setup_probe(&rig);
        let open = async {
            // The actor takes this message after the ask: the ask waits.
            assert!(probe_status(&rig).await.asked);
            rig.telnet.refuse(false);
        };
        let (probe, ()) = tokio::join!(probe, open);
        let probe = probed(probe).expect("probe");
        assert!(probe.absent.contains(Query::VerticalStretch));
    })
    .await;
}

#[tokio::test]
async fn a_probe_of_the_own_connection_of_the_setup_ends_a_running_probe_of_the_actor() {
    local(async {
        let info = fake_info().await;
        let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
        until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
        let configs_before = configs(&rig.events).len();
        // A complete probe of the firmware of the receiver.
        let probe = config_store::ProbeResult {
            firmware: denon_marantz::FirmwareIds {
                heos: None,
                description: info.firmware.clone(),
            },
            complete: true,
            ..Default::default()
        };
        rig.actor
            .send(DeviceMsg::StoreProbe(Box::new(probe)))
            .await
            .expect("send");
        let status = probe_status(&rig).await;
        assert!(!status.due && !status.running, "{status:?}");
        assert_eq!(1, status.started);
        // The actor numbers the result and sends it to the controller.
        assert!(configs(&rig.events).len() > configs_before);
        assert_eq!(Some(1), stored_probe(&rig.events).map(|p| p.number));
    })
    .await;
}

/// Send a new `MultEQ` and wait for the read of the dynamic EQ that comes after a pause.
async fn multeq(rig: &Rig, value: &str) {
    let before = rig.telnet.count("PSDYNEQ ?");
    rig.telnet.send(&format!("PSMULTEQ:{value}"));
    until("the read after the new MultEQ", || {
        rig.telnet.count("PSDYNEQ ?") > before
    })
    .await;
}

#[tokio::test]
async fn values_that_a_probe_found_missing_are_not_asked_again_in_the_connection() {
    local(async {
        use denon_marantz::Query;
        let info = fake_info().await;
        let rig = rig_with(
            |port| unprobed_cfg(&info, port),
            without_stretch_and_level,
            QUICK,
        )
        .await;
        until("the probe", || {
            stored_probe(&rig.events).is_some_and(|p| p.absent.contains(Query::ReferenceLevel))
        })
        .await;
        until_probe_idle(&rig).await;
        // A new MultEQ reads the dynamic EQ after a pause. The reads that waited for the probe are
        // done by then.
        multeq(&rig, "AUDYSSEY").await;
        let asked = rig.telnet.count("PSREFLEV ?");
        // A new speaker preset asks the reference level: not after the probe found it missing.
        rig.telnet.send("SPPR 2");
        multeq(&rig, "BYP.LR").await;
        assert_eq!(asked, rig.telnet.count("PSREFLEV ?"));
        // The reads after a telnet reconnect.
        let sleeps = rig.telnet.count("SLP?");
        rig.telnet.close();
        until("the reads after the reconnect", || {
            rig.telnet.count("SLP?") > sleeps
        })
        .await;
        until_probe_idle(&rig).await;
        assert_eq!(
            asked,
            rig.telnet.count("PSREFLEV ?"),
            "{:?}",
            rig.telnet.received()
        );
    })
    .await;
}

#[tokio::test]
async fn a_stored_probe_without_the_heos_version_gets_it_without_a_probe() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let info = fake_info().await;
        // Another connection made the stored probe.
        let rig = rig_with(
            |port| probed_cfg(&info, port, "1.0", "1.0"),
            without_stretch_and_level,
            QUICK,
        )
        .await;
        until("the HEOS version", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.firmware.heos.as_deref() == Some(HEOS_VERSION))
        })
        .await;
        let status = until_probe_idle(&rig).await;
        assert!(!status.due, "{status:?}");
        assert_eq!(0, status.started);
        assert_eq!(0, rig.telnet.count("VSVST ?"));
    })
    .await;
}

#[tokio::test]
async fn a_stored_probe_and_its_heos_version_go_out_in_one_configuration() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let info = fake_info().await;
        let rig = rig_with(
            |port| probed_cfg(&info, port, "1.0", "1.0"),
            without_stretch_and_level,
            QUICK,
        )
        .await;
        until("the HEOS version", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.firmware.heos.as_deref() == Some(HEOS_VERSION))
        })
        .await;
        until_probe_idle(&rig).await;
        let before = stored_probe(&rig.events).expect("probe").number;
        let configs_before = configs(&rig.events).len();
        // A probe of the setup, without the HEOS version.
        let probe = config_store::ProbeResult {
            firmware: denon_marantz::FirmwareIds {
                heos: None,
                description: Some("1.0".into()),
            },
            complete: true,
            ..Default::default()
        };
        rig.actor
            .send(DeviceMsg::StoreProbe(Box::new(probe)))
            .await
            .expect("send");
        // One number for the result and one for the version.
        until("the stored probe", || {
            stored_probe(&rig.events).is_some_and(|p| p.number == before + 2)
        })
        .await;
        let stored = stored_probe(&rig.events).expect("probe");
        assert_eq!(Some(HEOS_VERSION), stored.firmware.heos.as_deref());
        // No configuration has the result without the version.
        let sent = configs(&rig.events);
        let numbers = sent[configs_before..]
            .iter()
            .filter_map(|cfg| cfg.probe().map(|p| p.number));
        assert!(numbers.eq([before + 2]), "{:?}", &sent[configs_before..]);
    })
    .await;
}

#[tokio::test]
async fn the_connection_of_a_probe_adds_the_heos_version_later() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        // HEOS is ready only after the probe.
        heos.players().hold();
        let info = fake_info().await;
        let rig = rig_with(
            |port| unprobed_cfg(&info, port),
            without_stretch_and_level,
            QUICK,
        )
        .await;
        until("the probe", || stored_probe(&rig.events).is_some()).await;
        let probe = stored_probe(&rig.events).expect("probe");
        assert_eq!(None, probe.firmware.heos);
        heos.players().release();
        until("the HEOS version", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.firmware.heos.as_deref() == Some(HEOS_VERSION))
        })
        .await;
        let added = stored_probe(&rig.events).expect("probe");
        assert_eq!(probe.number + 1, added.number);
        let status = until_probe_idle(&rig).await;
        assert!(!status.due, "{status:?}");
        assert_eq!(1, status.started);
    })
    .await;
}

#[tokio::test]
async fn a_probe_of_the_setup_gets_the_heos_version_of_the_connection() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        // HEOS is ready only after the probes.
        heos.players().hold();
        let info = fake_info().await;
        let rig = rig_with(
            |port| unprobed_cfg(&info, port),
            without_stretch_and_level,
            QUICK,
        )
        .await;
        until("the probe", || stored_probe(&rig.events).is_some()).await;
        // The setup probed on its own connection.
        let probe = config_store::ProbeResult {
            firmware: denon_marantz::FirmwareIds {
                heos: None,
                description: info.firmware.clone(),
            },
            complete: true,
            ..Default::default()
        };
        rig.actor
            .send(DeviceMsg::StoreProbe(Box::new(probe)))
            .await
            .expect("send");
        let stored = stored_probe(&rig.events).expect("probe");
        heos.players().release();
        // HEOS is ready: the version goes to the probe of the setup, as a new result.
        until("the HEOS version", || {
            stored_probe(&rig.events).is_some_and(|p| {
                p.firmware.heos.as_deref() == Some(HEOS_VERSION) && p.number == stored.number + 1
            })
        })
        .await;
        let status = until_probe_idle(&rig).await;
        assert!(!status.due, "{status:?}");
        assert_eq!(1, status.started);
    })
    .await;
}

#[tokio::test]
async fn a_probe_of_the_setup_first_in_a_connection_ends_the_probes_of_the_actor_in_it() {
    local(async {
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        heos.players().hold();
        let info = fake_info().await;
        let http = Fake::start(true).await;
        // The start waits: no probe of the actor before the probe of the setup.
        http.audyssey().hold();
        let rig = rig_on(
            http,
            |port| unprobed_cfg(&info, port),
            without_stretch_and_level,
            QUICK,
        )
        .await;
        rig.http.audyssey().until_waiting().await;
        let probe = config_store::ProbeResult {
            firmware: denon_marantz::FirmwareIds {
                heos: None,
                description: info.firmware.clone(),
            },
            complete: true,
            ..Default::default()
        };
        rig.actor
            .send(DeviceMsg::StoreProbe(Box::new(probe)))
            .await
            .expect("send");
        rig.http.audyssey().release();
        heos.players().release();
        // HEOS is ready: its version goes to the stored probe, without a probe.
        until("the HEOS version", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.firmware.heos.as_deref() == Some(HEOS_VERSION))
        })
        .await;
        let status = until_probe_idle(&rig).await;
        assert!(!status.due, "{status:?}");
        assert_eq!(0, status.started);
    })
    .await;
}

#[tokio::test]
async fn a_probe_stored_during_the_connect_goes_to_the_new_connection() {
    local(async {
        use denon_marantz::Query;
        let info = fake_info().await;
        let http = Fake::start(true).await;
        // The connect waits.
        http.reads().hold();
        let rig = rig_on(
            http,
            |port| unprobed_cfg(&info, port),
            without_stretch_and_level,
            QUICK,
        )
        .await;
        rig.http.reads().until_waiting().await;
        let probe = config_store::ProbeResult {
            firmware: denon_marantz::FirmwareIds {
                heos: None,
                description: info.firmware.clone(),
            },
            absent: denon_marantz::QuerySet::EMPTY.with(Query::VerticalStretch),
            complete: true,
            ..Default::default()
        };
        rig.actor
            .send(DeviceMsg::StoreProbe(Box::new(probe)))
            .await
            .expect("send");
        rig.http.reads().release();
        until_probe_idle(&rig).await;
        let avr = rig
            .actor
            .send(CurrentAvr)
            .await
            .expect("send")
            .and_then(|avr| avr.upgrade())
            .expect("connection");
        assert!(avr.info().absent.contains(Query::VerticalStretch));
    })
    .await;
}

#[tokio::test]
async fn a_setup_probe_during_the_wait_of_a_disconnect_gets_no_link() {
    local(async {
        let rig = rig(without_stretch_and_level, QUICK).await;
        until_probe_idle(&rig).await;
        rig.actor
            .send(HoldCommandLock(Duration::from_secs(4)))
            .await
            .expect("hold");
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        // The connection stays during the wait, but it is not wanted: the ask waits for its end.
        let answer = setup_probe(&rig).await;
        assert!(
            matches!(answer, crate::device::ProbeAnswer::NoLink),
            "{:?}",
            probed(answer)
        );
        assert_eq!(0, probe_status(&rig).await.started);
    })
    .await;
}

#[tokio::test]
async fn a_connect_during_the_wait_of_a_disconnect_starts_a_waiting_setup_probe() {
    local(async {
        let rig = rig(without_stretch_and_level, QUICK).await;
        until_probe_idle(&rig).await;
        rig.actor
            .send(HoldCommandLock(Duration::from_secs(4)))
            .await
            .expect("hold");
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        let probe = setup_probe(&rig);
        let keep = async {
            // The ask must come during the disconnect wait (`DISCONNECT_WAIT`, 2 s): the command lock
            // is held for 4 s. A later ask fails the test.
            until_async(
                "the setup probe to wait",
                || probe_status(&rig),
                |status| status.asked,
            )
            .await;
            // The connection is kept: the waiting ask starts at once.
            rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        };
        let start = Instant::now();
        let (answer, ()) = tokio::join!(probe, keep);
        probed(answer).expect("probe");
        // Well before the end of the wait of the ask.
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{:?}",
            start.elapsed()
        );
    })
    .await;
}

#[tokio::test]
async fn another_heos_version_probes_the_receiver_again() {
    local(async {
        use denon_marantz::Query;
        let heos = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
        let info = fake_info().await;
        let rig = rig_with(
            |port| {
                let cfg = probed_cfg(&info, port, "1.0", "1.0");
                let probe = cfg.probe().cloned().map(|mut probe| {
                    probe.complete = true;
                    probe.firmware.heos = Some("0.1".into());
                    probe
                });
                cfg.with_probe(probe)
            },
            without_stretch_and_level,
            QUICK,
        )
        .await;
        until("the new probe", || {
            stored_probe(&rig.events).is_some_and(|p| {
                p.absent.contains(Query::VerticalStretch)
                    && p.firmware.heos.as_deref() == Some(HEOS_VERSION)
            })
        })
        .await;
    })
    .await;
}

/// The probe that the actor sent last to the controller.
fn stored_probe(events: &Mutex<Vec<DeviceEvent>>) -> Option<config_store::ProbeResult> {
    events
        .lock()
        .expect("lock")
        .iter()
        .rev()
        .find_map(|event| match event {
            DeviceEvent::Config { cfg, .. } => cfg.probe().cloned(),
            _ => None,
        })
}

#[tokio::test]
async fn a_firmware_change_probes_the_receiver_again() {
    local(async {
        use denon_marantz::Query;
        let info = fake_info().await;
        let rig = rig_with(
            |port| probed_cfg(&info, port, "2.0", "1.0"),
            without_stretch_and_level,
            QUICK,
        )
        .await;
        until("the new probe", || {
            stored_probe(&rig.events).is_some_and(|p| p.absent.contains(Query::VerticalStretch))
        })
        .await;
        let probe = stored_probe(&rig.events).expect("probe");
        assert_eq!(Some("2.0"), probe.firmware.description.as_deref());
        // The probe runs on the connection of the actor.
        assert_eq!(1, rig.telnet.connections());
        // The absent values go to the receiver values, which hide their entities.
        let info = stored_info(&rig.events).expect("info");
        assert!(info.absent.contains(Query::ReferenceLevel));
    })
    .await;
}

/// Answers of a receiver without the extended colorimetry.
fn without_colorimetry(line: &str) -> Vec<String> {
    match line {
        "ZM?" => vec!["ZMON".into()],
        "SSINFSIGECI ?" => Vec::new(),
        _ => answers_all(line),
    }
}

#[tokio::test]
async fn a_stored_probe_with_an_open_signal_value_probes_the_receiver_again() {
    local(async {
        use denon_marantz::Query;
        let eci = Query::ExtendedColorimetry;
        let info = fake_info().await;
        let rig = rig_with(
            |port| {
                let cfg = probed_cfg(&info, port, "1.0", "1.0");
                let mut probe = cfg.probe().cloned().expect("probe");
                probe.unknown.insert(eci);
                cfg.with_probe(Some(probe))
            },
            without_colorimetry,
            QUICK,
        )
        .await;
        until("the new probe", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.complete && p.absent.contains(eci) && !p.unknown.contains(eci))
        })
        .await;
        // The value is not open: no probe is due.
        let status = until_probe_idle(&rig).await;
        assert!(!status.due, "{status:?}");
        assert_eq!(1, status.started, "{status:?}");
    })
    .await;
}

/// Ask the extended colorimetry and then the power. The answer to the power query shows that the
/// receiver handled the first query: the library counts a miss.
#[expect(
    clippy::disallowed_methods,
    reason = "the test asks on the connection of the actor, as the library does"
)]
async fn colorimetry_round(avr: &denon_marantz::Avr, telnet: &FakeTelnet) {
    use denon_marantz::{Ask, Query};
    let before = telnet.count("ZM?");
    avr.telnet_ask(&[Query::ExtendedColorimetry.into(), Ask::Raw("ZM?")])
        .await
        .expect("ask");
    until("the power query", || telnet.count("ZM?") > before).await;
    avr.telnet_sync().await.expect("sync");
}

/// A rig with a stored probe and a receiver of [`without_colorimetry`], after the connection
/// marked the extended colorimetry as absent and the actor stored the mark.
async fn rig_with_stored_mark() -> (Rig, Arc<denon_marantz::Avr>) {
    use denon_marantz::Query;
    let info = fake_info().await;
    let rig = rig_with(
        |port| probed_cfg(&info, port, "1.0", "1.0"),
        without_colorimetry,
        QUICK,
    )
    .await;
    until_probe_idle(&rig).await;
    let avr = rig.actor.send(CurrentAvr).await.expect("send");
    let avr = avr.and_then(|avr| avr.upgrade()).expect("avr");
    for _ in 0..denon_marantz::proto::telnet::SignalMisses::LIMIT {
        colorimetry_round(&avr, &rig.telnet).await;
    }
    until("the stored mark", || {
        stored_probe(&rig.events).is_some_and(|p| p.absent.contains(Query::ExtendedColorimetry))
    })
    .await;
    (rig, avr)
}

#[tokio::test]
async fn a_signal_value_that_the_receiver_does_not_answer_is_stored_as_absent() {
    local(async {
        use denon_marantz::Query;
        let eci = Query::ExtendedColorimetry;
        let (rig, avr) = rig_with_stored_mark().await;
        // The mark counts as a new probe result, and no probe ran.
        let probe = stored_probe(&rig.events).expect("probe");
        assert_eq!(1, probe.number);
        assert_eq!(0, rig.telnet.count("VSVST ?"));
        // The absent values go to the receiver values, which hide the entities.
        assert!(stored_info(&rig.events).expect("info").absent.contains(eci));
        // The actor gives the stored set to the connection: that is not stored again.
        colorimetry_round(&avr, &rig.telnet).await;
        until_probe_idle(&rig).await;
        assert_eq!(Some(1), stored_probe(&rig.events).map(|p| p.number));
        // A line of the value shows that the receiver has it.
        rig.telnet.send("SSINFSIGECI 01");
        until("the removed mark", || {
            stored_probe(&rig.events).is_some_and(|p| !p.absent.contains(eci))
        })
        .await;
        assert_eq!(Some(2), stored_probe(&rig.events).map(|p| p.number));
        assert!(!stored_info(&rig.events).expect("info").absent.contains(eci));
        assert!(!avr.info().absent.contains(eci));
    })
    .await;
}

#[tokio::test]
async fn an_older_configuration_keeps_the_stored_mark_of_the_connection() {
    local(async {
        use denon_marantz::Query;
        let eci = Query::ExtendedColorimetry;
        let (rig, avr) = rig_with_stored_mark().await;
        // An option change of a controller that did not get the mark yet.
        let current = configs(&rig.events).pop().expect("configuration");
        let mut probe = current.probe().cloned().expect("probe");
        probe.number = 0;
        probe.absent = denon_marantz::QuerySet::EMPTY;
        let changed = DeviceConfig {
            show_all_inputs: !current.show_all_inputs,
            ..current.with_probe(Some(probe))
        };
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(changed)))
            .await
            .expect("send");
        until_probe_idle(&rig).await;
        // The probe of the actor is the newer one: the connection keeps its mark.
        assert!(avr.info().absent.contains(eci));
    })
    .await;
}

#[tokio::test]
async fn the_same_firmware_does_not_probe_again() {
    local(async {
        let info = fake_info().await;
        let rig = rig_with(
            |port| probed_cfg(&info, port, "1.0", "1.0"),
            without_stretch_and_level,
            QUICK,
        )
        .await;
        let status = until_probe_idle(&rig).await;
        assert!(!status.due, "{status:?}");
        // A probe would store the values that the receiver does not answer.
        assert!(stored_probe(&rig.events).is_none_or(|p| p.absent.is_empty()));
        assert_eq!(0, rig.telnet.count("VSVST ?"));
    })
    .await;
}

#[tokio::test]
async fn a_new_probe_waits_until_the_main_zone_is_on() {
    local(async {
        use denon_marantz::Query;
        use std::sync::atomic::AtomicBool;
        let info = fake_info().await;
        let on = Arc::new(AtomicBool::new(false));
        let power = on.clone();
        let rig = rig_on(
            Fake::start(false).await,
            |port| probed_cfg(&info, port, "2.0", "1.0"),
            move |line| match line {
                "ZM?" if power.load(Ordering::SeqCst) => vec!["ZMON".into()],
                "ZM?" => vec!["ZMOFF".into()],
                "PW?" if !power.load(Ordering::SeqCst) => vec!["PWSTANDBY".into()],
                _ => without_stretch_and_level(line),
            },
            QUICK,
        )
        .await;
        let status = until_probe_idle(&rig).await;
        assert!(status.due && !status.finished, "{status:?}");
        assert_eq!(0, status.started);
        assert!(stored_probe(&rig.events).is_none_or(|p| p.absent.is_empty()));
        assert_eq!(0, rig.telnet.count("VSVST ?"));
        // Only the connection of the actor: the driver does not turn the receiver on.
        assert_eq!(1, rig.telnet.connections());
        assert!(
            !rig.telnet
                .received()
                .iter()
                .any(|l| l == "ZMON" || l == "PWON")
        );
        on.store(true, Ordering::SeqCst);
        rig.telnet.send("ZMON");
        until("the new probe", || {
            stored_probe(&rig.events).is_some_and(|p| p.absent.contains(Query::VerticalStretch))
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_receiver_without_a_stored_probe_is_probed_once() {
    local(async {
        use denon_marantz::Query;
        let info = fake_info().await;
        let rig = rig_with(
            |port| cfg().with_info(on_port(info, port)).with_probe(None),
            without_stretch_and_level,
            QUICK,
        )
        .await;
        until("the probe", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.complete && p.absent.contains(Query::ReferenceLevel))
        })
        .await;
        until_probe_idle(&rig).await;
        // The reads that waited for the probe are done before the read after a new MultEQ.
        multeq(&rig, "AUDYSSEY").await;
        let asked = rig.telnet.count("PSREFLEV ?");
        assert!(asked > 0);
        // The next connect uses the stored probe: no new probe, and the start does not ask the
        // absent value.
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        let connected = status_count(&rig.events, DeviceStatus::Connected);
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        until("the new connection", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        let status = until_probe_idle(&rig).await;
        assert!(!status.due, "{status:?}");
        // The reads of the start are done before the read after a new MultEQ.
        multeq(&rig, "BYP.LR").await;
        assert_eq!(asked, rig.telnet.count("PSREFLEV ?"));
        assert_eq!(1, rig.telnet.count("VSVST ?"));
    })
    .await;
}

#[tokio::test]
async fn the_reads_of_a_telnet_reconnect_during_the_start_do_not_start_a_probe() {
    local(async {
        use denon_marantz::Query;
        let info = fake_info().await;
        let http = Fake::start(true).await;
        // The start waits for these answers; the reads of a telnet reconnect do not.
        http.audyssey().hold();
        let rig = rig_on_timeout(
            http,
            |port| unprobed_cfg(&info, port),
            without_stretch_and_level,
            QUICK,
            Duration::from_secs(8),
        )
        .await;
        rig.http.audyssey().until_waiting().await;
        rig.telnet.close();
        let status = until_async(
            "reads after the reconnect",
            || probe_status(&rig),
            |status| status.relinks > 0,
        )
        .await;
        assert!(
            !status.synced && !status.running && status.started == 0,
            "{status:?}"
        );
        rig.http.audyssey().release();
        until("the probe", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.complete && p.absent.contains(Query::VerticalStretch))
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_probe_waits_for_the_answers_of_the_start() {
    local(async {
        use denon_marantz::Query;
        let info = fake_info().await;
        let http = Fake::start(true).await;
        // The start waits for these answers after the connect.
        http.audyssey().hold();
        let rig = rig_on_timeout(
            http,
            |port| cfg().with_info(on_port(info, port)).with_probe(None),
            without_stretch_and_level,
            QUICK,
            Duration::from_secs(8),
        )
        .await;
        until("the connection", || {
            status_count(&rig.events, DeviceStatus::Connected) > 0
        })
        .await;
        release_without_probe(&rig, rig.http.audyssey(), 0).await;
        until("the probe", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.complete && p.absent.contains(Query::VerticalStretch))
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_stored_probe_that_was_not_complete_is_made_again_at_the_connect() {
    local(async {
        use denon_marantz::Query;
        let info = fake_info().await;
        let rig = rig_with(
            |port| {
                let cfg = probed_cfg(&info, port, "1.0", "1.0");
                let probe = cfg.probe().cloned().map(|probe| config_store::ProbeResult {
                    complete: false,
                    ..probe
                });
                cfg.with_probe(probe)
            },
            without_stretch_and_level,
            QUICK,
        )
        .await;
        until("the new probe", || {
            stored_probe(&rig.events)
                .is_some_and(|p| p.complete && p.absent.contains(Query::VerticalStretch))
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn the_setup_probe_of_a_configured_receiver_uses_the_connection_of_the_actor() {
    local(async {
        use denon_marantz::Query;
        let rig = rig(without_stretch_and_level, QUICK).await;
        let probe = probed(setup_probe(&rig).await).expect("probe");
        assert!(probe.absent.contains(Query::VerticalStretch));
        assert_eq!(1, rig.telnet.connections());
    })
    .await;
}

/// Ask the actor for a probe of the setup.
async fn setup_probe(rig: &Rig) -> crate::device::ProbeAnswer {
    let (reply, answer) = tokio::sync::oneshot::channel();
    rig.actor.do_send(DeviceMsg::ProbeNow(reply));
    answer.await.expect("answer")
}

/// The result of a probe on the connection of the actor. Fails for
/// [`crate::device::ProbeAnswer::NoLink`].
fn probed(
    answer: crate::device::ProbeAnswer,
) -> Result<config_store::ProbeResult, denon_marantz::Error> {
    match answer {
        crate::device::ProbeAnswer::Probed(result) => result,
        crate::device::ProbeAnswer::NoLink => panic!("no connection of the actor"),
    }
}

#[tokio::test]
async fn a_setup_ask_that_is_gone_before_its_probe_starts_is_dropped() {
    local(async {
        let rig = rig(without_stretch_and_level, QUICK).await;
        until_probe_idle(&rig).await;
        let started = probe_status(&rig).await.started;
        // Telnet is down: the asks wait. Then the state is read over HTTP.
        let reads = rig.http.app_commands();
        rig.telnet.refuse(true);
        rig.telnet.close();
        until("a read over HTTP", || rig.http.app_commands() > reads).await;
        let (stale, gone) = tokio::sync::oneshot::channel();
        rig.actor.do_send(DeviceMsg::ProbeNow(stale));
        assert!(probe_status(&rig).await.asked);
        drop(gone);
        // A newer setup asks too: the stale ask does not end its probe.
        let newer = setup_probe(&rig);
        let open = async {
            // The actor takes this message after the newer ask: it waits.
            assert!(probe_status(&rig).await.asked);
            rig.telnet.refuse(false);
        };
        let (newer, ()) = tokio::join!(newer, open);
        assert!(probed(newer).expect("probe").complete);
        assert_eq!(started + 1, probe_status(&rig).await.started);
        // A stale ask alone starts nothing.
        rig.telnet.refuse(true);
        rig.telnet.close();
        let (stale, gone) = tokio::sync::oneshot::channel();
        rig.actor.do_send(DeviceMsg::ProbeNow(stale));
        drop(gone);
        rig.telnet.refuse(false);
        let status = until_probe_idle(&rig).await;
        assert!(!status.asked, "{status:?}");
        assert_eq!(started + 1, status.started);
    })
    .await;
}

#[tokio::test]
async fn a_setup_probe_waits_for_the_answers_of_the_start() {
    local(async {
        let info = fake_info().await;
        let http = Fake::start(true).await;
        // The start waits for these answers after the connect.
        http.audyssey().hold();
        let rig = rig_on_timeout(
            http,
            |port| cfg().with_info(on_port(info, port)),
            without_stretch_and_level,
            QUICK,
            Duration::from_secs(8),
        )
        .await;
        until("the connection", || {
            status_count(&rig.events, DeviceStatus::Connected) > 0
        })
        .await;
        let probe = setup_probe(&rig);
        let check = async {
            // The actor takes this message after the ask.
            assert!(probe_status(&rig).await.asked);
            release_without_probe(&rig, rig.http.audyssey(), 0).await;
        };
        let (probe, ()) = tokio::join!(probe, check);
        assert!(probed(probe).expect("probe").complete);
    })
    .await;
}

#[tokio::test]
async fn a_setup_probe_waits_for_a_running_connect() {
    local(async {
        let http = Fake::start(true).await;
        let rig = rig_on_timeout(http, |_| cfg(), answers_all, QUICK, Duration::from_secs(8)).await;
        until("the stored values", || stored_info(&rig.events).is_some()).await;
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        // The reads of the next connect wait.
        rig.http.reads().hold();
        let connected = status_count(&rig.events, DeviceStatus::Connected);
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        rig.http.reads().until_waiting().await;
        let probe = setup_probe(&rig);
        let check = async {
            // The actor takes this message after the ask: the connect runs and the ask waits.
            let status = probe_status(&rig).await;
            assert!(status.asked && status.started == 0, "{status:?}");
            assert_eq!(
                connected,
                status_count(&rig.events, DeviceStatus::Connected)
            );
            rig.http.reads().release();
        };
        let (probe, ()) = tokio::join!(probe, check);
        assert!(probed(probe).expect("probe").complete);
    })
    .await;
}

#[tokio::test]
async fn a_setup_probe_waits_for_the_next_try_of_a_failed_connect() {
    local(async {
        let rig = failed_connect_rig(Duration::from_secs(15)).await;
        rig.http.reads().release();
        let probe = probed(setup_probe(&rig).await);
        assert!(probe.expect("probe").complete);
    })
    .await;
}

#[tokio::test]
async fn a_setup_probe_that_waits_too_long_for_the_connection_is_not_connected() {
    local(async {
        let wait = Duration::from_millis(300);
        let rig = failed_connect_rig(wait).await;
        let start = Instant::now();
        let probe = probed(setup_probe(&rig).await);
        assert!(
            matches!(probe, Err(denon_marantz::Error::NotConnected)),
            "{probe:?}"
        );
        assert!(start.elapsed() >= wait, "{:?}", start.elapsed());
    })
    .await;
}

#[tokio::test]
async fn a_setup_probe_gets_no_link_only_without_a_telnet_connection_of_the_actor() {
    local(async {
        let rig = rig(without_stretch_and_level, QUICK).await;
        until_probe_idle(&rig).await;
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        assert!(matches!(
            setup_probe(&rig).await,
            crate::device::ProbeAnswer::NoLink
        ));
        // In HTTP mode the actor has no telnet connection.
        let http = rig_with(
            |_| DeviceConfig {
                use_telnet: false,
                ..cfg()
            },
            without_stretch_and_level,
            QUICK,
        )
        .await;
        until("the connection", || {
            status_count(&http.events, DeviceStatus::Connected) > 0
        })
        .await;
        assert!(matches!(
            setup_probe(&http).await,
            crate::device::ProbeAnswer::NoLink
        ));
    })
    .await;
}
