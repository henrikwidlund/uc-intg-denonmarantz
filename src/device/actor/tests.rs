// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Shared helpers of the actor tests: a rig with a fake HTTP server and a fake telnet port, and the
//! test messages of the actor.

use super::DenonActor;
use crate::config_store::{self, DeviceConfig};
use crate::device::discovery::{TEST_BUILDER, TEST_DISCOVERY, TestBuilder};
use crate::device::{Connect, DeviceEvent, DeviceStatus, Disconnect, UpdateConfig};
use crate::entities::EntityKind;
use crate::test_support::{
    Fake, FakeTelnet, FakeWeb, HEOS_VERSION, Hold, WAIT_LIMIT, quick_http, quick_http_with_timeout,
    test_builder, test_builder_with, test_cfg, test_telnet_config, until, until_async,
};
use actix::{Actor, Addr, Context, Handler};
use denon_marantz::Info;
use denon_marantz::proto::telnet::answer_prefix;
use serde_json::{Map, Value};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use test_hooks::{CommandLockFree, GetProbeStatus, HoldCommandLock, ProbeStatus, WantState, Wants};

/// Collects what the actor sends to the controller.
pub(super) struct Collector(pub(super) Arc<Mutex<Vec<DeviceEvent>>>);

impl Actor for Collector {
    type Context = Context<Self>;
}

impl Handler<DeviceEvent> for Collector {
    type Result = ();

    fn handle(&mut self, event: DeviceEvent, _: &mut Context<Self>) {
        self.0.lock().expect("lock").push(event);
    }
}

/// The entities of one update of the actor, with their attributes.
pub(super) type Changes = Vec<(EntityKind, Map<String, Value>)>;

/// The MAC address and serial number of the fake receiver.
pub(super) const FAKE_MAC: &str = "0123456789AB";
pub(super) const FAKE_SERIAL: &str = "XXX";

pub(super) struct Rig {
    pub(super) actor: Addr<DenonActor>,
    pub(super) events: Arc<Mutex<Vec<DeviceEvent>>>,
    pub(super) http: Fake,
    pub(super) telnet: FakeTelnet,
}

pub(super) fn cfg() -> DeviceConfig {
    DeviceConfig {
        // The MAC address of the fake receiver.
        mac: Some(FAKE_MAC.into()),
        ..test_cfg()
    }
    // A complete probe with the HEOS version of the fake: no probe is due.
    .with_probe(Some(config_store::ProbeResult {
        firmware: denon_marantz::FirmwareIds {
            heos: Some(HEOS_VERSION.into()),
            description: None,
        },
        complete: true,
        ..Default::default()
    }))
}

/// An actor that is connected to a fake receiver. `answers` gives the lines of the telnet port for
/// a line of the actor.
pub(super) async fn rig(
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    retry: Duration,
) -> Rig {
    rig_with(|_| cfg(), answers, retry).await
}

/// As [`rig`], with the configuration that `cfg` gives for the HTTP port of the fake receiver.
pub(super) async fn rig_with(
    cfg: impl FnOnce(u16) -> DeviceConfig,
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    retry: Duration,
) -> Rig {
    rig_on(Fake::start(true).await, cfg, answers, retry).await
}

/// As [`rig_with`], with this fake receiver.
pub(super) async fn rig_on(
    http: Fake,
    cfg: impl FnOnce(u16) -> DeviceConfig,
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    retry: Duration,
) -> Rig {
    rig_on_timeout(http, cfg, answers, retry, quick_http().request_timeout).await
}

/// As [`rig_on`], with the request timeout `timeout` for HTTP.
pub(super) async fn rig_on_timeout(
    http: Fake,
    cfg: impl FnOnce(u16) -> DeviceConfig,
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    retry: Duration,
    timeout: Duration,
) -> Rig {
    rig_of(http, cfg, answers, timeout, |actor| {
        actor.with_retry_delay(retry)
    })
    .await
}

/// As [`rig_on_timeout`], with the actor that `actor` makes of the new one.
pub(super) async fn rig_of(
    http: Fake,
    cfg: impl FnOnce(u16) -> DeviceConfig,
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    timeout: Duration,
    actor: impl FnOnce(DenonActor) -> DenonActor,
) -> Rig {
    let telnet = FakeTelnet::start(answers).await;
    rig_with_telnet(http, telnet, cfg, timeout, actor).await
}

thread_local! {
    /// The web interface settings of the next rig or HTTP actor on this thread, if set.
    pub(super) static WEB_CONFIG: std::cell::Cell<Option<denon_marantz::HttpConfig>> =
        const { std::cell::Cell::new(None) };
}

thread_local! {
    /// The time after which a telnet query of the next rig on this thread counts as not
    /// answered, if set. The start ends only after it.
    pub(super) static ANSWER_QUIET: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

/// As [`rig_of`], with this fake telnet port. A test can set it up before the connect.
pub(super) async fn rig_with_telnet(
    http: Fake,
    telnet: FakeTelnet,
    cfg: impl FnOnce(u16) -> DeviceConfig,
    timeout: Duration,
    actor: impl FnOnce(DenonActor) -> DenonActor,
) -> Rig {
    let (http_port, telnet_port) = (http.port(), telnet.port);
    let web_config = WEB_CONFIG.take();
    let answer_quiet = ANSWER_QUIET.take();
    let setup: TestBuilder = Rc::new(move |_, builder| {
        let mut telnet_config = test_telnet_config(telnet_port);
        if let Some(quiet) = answer_quiet {
            telnet_config.answer_quiet = quiet;
        }
        let builder = test_builder_with(http_port, telnet_config, builder)
            .http_config(quick_http_with_timeout(timeout));
        match web_config {
            Some(config) => builder.web_interface_config(config),
            None => builder,
        }
    });
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    let events = Arc::new(Mutex::new(Vec::new()));
    let collector = Collector(events.clone()).start();
    let actor = actor(DenonActor::new(
        "SERIAL0000001".into(),
        cfg(http_port),
        collector.recipient(),
    ))
    .start();
    actor.send(Connect).await.expect("connect");
    Rig {
        actor,
        events,
        http,
        telnet,
    }
}

/// A rig with this fake receiver whose telnet answers `answers` and holds the answer to the sound
/// mode query of the start back. The start waits for the answer until the hold is released, at
/// most `ANSWER_QUIET` (4 s) after the query.
/// `actor` makes the actor of the rig from the new one.
pub(super) async fn held_start_rig(
    http: Fake,
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    actor: impl FnOnce(DenonActor) -> DenonActor,
) -> (Rig, Hold) {
    // Own limit: the answer wait of the library. It is below the signal check time of the
    // library, as its settings need.
    ANSWER_QUIET.set(Some(Duration::from_secs(4)));
    let telnet = FakeTelnet::start(answers).await;
    let hold = telnet.hold_after("PW?", "MS?");
    let timeout = quick_http().request_timeout;
    let rig = rig_with_telnet(http, telnet, |_| cfg(), timeout, actor).await;
    (rig, hold)
}

/// The state of the media player that the actor sent last.
pub(super) fn media_state(events: &Mutex<Vec<DeviceEvent>>) -> Option<Value> {
    entity_state(events, EntityKind::MediaPlayer, "state")
}

/// How often the actor has sent this status.
pub(super) fn status_count(events: &Mutex<Vec<DeviceEvent>>, wanted: DeviceStatus) -> usize {
    events
        .lock()
        .expect("lock")
        .iter()
        .filter(|event| matches!(event, DeviceEvent::Status { status, .. } if *status == wanted))
        .count()
}

/// Answers for the toggles of a receiver.
fn toggles(line: &str) -> Vec<String> {
    match line {
        "PSTONE CTRL ?" => vec!["PSTONE CTRL OFF".into()],
        "PSDYNEQ ?" => vec!["PSDYNEQ OFF".into()],
        "BTTX ?" => vec!["BTTX OFF".into()],
        "TR?" => vec!["TR1 OFF".into(), "TR2 OFF".into(), "TR3 OFF".into()],
        _ => Vec::new(),
    }
}

/// A receiver that answers every query: a list with its `END` line, any other query with a line
/// that starts like its answer. The start waits for the answers: a query without one counts as not
/// answered only after `answer_quiet` of `test_builder`.
pub(super) fn answers_all(line: &str) -> Vec<String> {
    let answer = toggles(line);
    if !answer.is_empty() || !line.ends_with('?') {
        return answer;
    }
    let prefix = answer_prefix(line);
    match prefix {
        "PW" => vec!["PWON".into()],
        "MS" => vec!["MSSTEREO".into()],
        "CV" | "SSAEQLRS" => vec![format!("{prefix}END")],
        "OPSMLALL" | "OPDLS" | "SSFUN" | "SSSOD" | "SSTTR" | "SSCFR" | "SSLEV" | "SSQSNZMA" => {
            vec![format!("{prefix} END")]
        }
        _ => vec![prefix.to_owned()],
    }
}

/// A receiver that answers every query, except the one for the dynamic EQ.
pub(super) fn leaves_out_the_dynamic_eq(line: &str) -> Vec<String> {
    if line == "PSDYNEQ ?" {
        Vec::new()
    } else {
        answers_all(line)
    }
}

pub(super) const QUICK: Duration = Duration::from_millis(100);

// Tests that check that a receiver is dropped at once wait up to `WAIT_LIMIT`: it must stay below
// the 30 s request timeout and the 60 s retry of those tests.
const _: () = assert!(WAIT_LIMIT.as_secs() < 30);

/// Waits until the extra values of the start are asked: the picture mode is the last one.
pub(super) async fn after_the_extra_values(rig: &Rig) {
    until("the picture mode", || rig.telnet.count("PV?") >= 1).await;
}

/// A Denon receiver of 2015 (`CommApiVers` 0300), with network favorites before HEOS.
pub(super) async fn older_receiver() -> Fake {
    Fake::start_with_info(
        b"<Device_Info><CommApiVers>0300</CommApiVers><ModelName>AVR-X2100W</ModelName>\
        <DeviceZones>2</DeviceZones><MacAddress>0123456789AB</MacAddress></Device_Info>",
    )
    .await
}

/// The last names that the actor stored.
pub(super) fn stored(events: &Mutex<Vec<DeviceEvent>>) -> (Vec<String>, Vec<String>) {
    let events = events.lock().expect("lock");
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            DeviceEvent::Config { cfg, .. } => Some((
                cfg.tuner_preset_names.clone(),
                cfg.network_favorite_names.clone(),
            )),
            _ => None,
        })
        .unwrap_or_default()
}

/// The number of dynamic EQ queries once the answers of the start are in.
pub(super) async fn dynamic_eq_queries_after_the_start(rig: &Rig) -> usize {
    until_probe_idle(rig).await;
    rig.telnet.count("PSDYNEQ ?")
}

/// The number of entity updates that the actor sent.
pub(super) fn changes_count(events: &Mutex<Vec<DeviceEvent>>) -> usize {
    events
        .lock()
        .expect("lock")
        .iter()
        .filter(|event| matches!(event, DeviceEvent::Changes { .. }))
        .count()
}

/// Wait until the actor sent no entity update for 500 ms.
pub(super) async fn until_quiet(events: &Mutex<Vec<DeviceEvent>>) {
    until_async(
        "the actor to stop sending",
        || async {
            let before = changes_count(events);
            // Part of the time check: no update in this time.
            tokio::time::sleep(Duration::from_millis(500)).await;
            (before, changes_count(events))
        },
        |(before, after)| before == after,
    )
    .await;
}

/// The attributes of the media player in the first states after the first `Connected` status.
pub(super) fn first_states(events: &Mutex<Vec<DeviceEvent>>) -> Map<String, Value> {
    let events = events.lock().expect("lock");
    let connected = |event: &DeviceEvent| {
        matches!(
            event,
            DeviceEvent::Status {
                status: DeviceStatus::Connected,
                ..
            }
        )
    };
    let at = events.iter().position(connected).expect("status");
    events[at + 1..]
        .iter()
        .find_map(|event| match event {
            DeviceEvent::Changes { changes, .. } => changes
                .iter()
                .find(|(kind, _)| *kind == EntityKind::MediaPlayer)
                .map(|(_, attrs)| attrs.clone()),
            _ => None,
        })
        .expect("states")
}

/// The entities of the first event that the actor sent after its first status `end`, a stored
/// configuration not counted. `None` until that event came. `Err` with the event if it is not a
/// change with the state of each of its entities.
pub(super) fn states_after(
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
/// end status of a connect. This change must have all entities, see
/// `DenonActor::start_first_emit`.
pub(super) fn assert_all_entities(kinds: &[EntityKind]) {
    assert_eq!(Some(&EntityKind::MediaPlayer), kinds.first());
    assert!(kinds.contains(&EntityKind::Remote), "{kinds:?}");
    let others = |kind: &&EntityKind| !matches!(kind, EntityKind::MediaPlayer | EntityKind::Remote);
    assert!(kinds.iter().filter(others).count() > 1, "{kinds:?}");
}

/// The entity updates that the actor sent after its status `wanted` number `nth`, counted from
/// 1, in order, each with its `start_pending` mark. Empty until that status and an update after
/// it came.
pub(super) fn marked_changes_after(
    events: &Mutex<Vec<DeviceEvent>>,
    wanted: DeviceStatus,
    nth: usize,
) -> Vec<(bool, Changes)> {
    let mut seen = 0;
    let mut out = Vec::new();
    for event in events.lock().expect("lock").iter() {
        match event {
            DeviceEvent::Status { status, .. } if *status == wanted => seen += 1,
            DeviceEvent::Changes {
                changes,
                start_pending,
                ..
            } if seen >= nth => out.push((*start_pending, changes.clone())),
            _ => {}
        }
    }
    out
}

/// As [`marked_changes_after`], for the status `Connected` number `nth`.
pub(super) fn marked_changes_of_connection(
    events: &Mutex<Vec<DeviceEvent>>,
    nth: usize,
) -> Vec<(bool, Changes)> {
    marked_changes_after(events, DeviceStatus::Connected, nth)
}

/// The entity updates of [`marked_changes_of_connection`], without their marks.
pub(super) fn changes_of_connection(events: &Mutex<Vec<DeviceEvent>>, nth: usize) -> Vec<Changes> {
    marked_changes_of_connection(events, nth)
        .into_iter()
        .map(|(_, changes)| changes)
        .collect()
}

/// The entities of an entity update, in order.
pub(super) fn kinds_of(changes: &Changes) -> Vec<EntityKind> {
    changes.iter().map(|(kind, _)| *kind).collect()
}

/// The attributes of `kind` in an entity update, if the update has the entity.
pub(super) fn attrs_of(changes: &Changes, kind: EntityKind) -> Option<&Map<String, Value>> {
    changes
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, attrs)| attrs)
}

/// The last state of an entity that the actor sent.
pub(super) fn entity_state(
    events: &Mutex<Vec<DeviceEvent>>,
    kind: EntityKind,
    attr: &str,
) -> Option<Value> {
    let events = events.lock().expect("lock");
    events.iter().rev().find_map(|event| match event {
        DeviceEvent::Changes { changes, .. } => changes
            .iter()
            .find(|(k, _)| *k == kind)
            .and_then(|(_, attrs)| attrs.get(attr).cloned()),
        _ => None,
    })
}

/// Whether the command lock is free.
pub(super) async fn lock_free(rig: &Rig) -> bool {
    rig.actor.send(CommandLockFree).await.expect("send")
}

/// A setup change that needs a new connection, in the wait of a disconnect. A command holds the
/// lock for 1.5 s.
pub(super) async fn setup_change_during_the_disconnect_wait() -> (Rig, usize) {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    let connected = status_count(&rig.events, DeviceStatus::Connected);
    rig.actor
        .send(HoldCommandLock(Duration::from_millis(1500)))
        .await
        .expect("hold");
    rig.actor.send(Disconnect).await.expect("disconnect");
    let setup = DeviceConfig {
        signal_poll_secs: Some(60),
        ..cfg()
    };
    rig.actor.send(UpdateConfig(setup)).await.expect("update");
    (rig, connected)
}

/// Pass a connection on to the port `target`.
pub(super) async fn forward(mut socket: tokio::net::TcpStream, target: u16) {
    if let Ok(mut fake) = tokio::net::TcpStream::connect(("127.0.0.1", target)).await {
        let _ = tokio::io::copy_bidirectional(&mut socket, &mut fake).await;
    }
}

/// An actor for this configuration that is connected to a fake receiver whose telnet port does
/// not answer. The search finds no receiver.
pub(super) async fn connect_http_only(
    cfg: DeviceConfig,
) -> (Addr<DenonActor>, Arc<Mutex<Vec<DeviceEvent>>>, Fake) {
    let http = Fake::start(true).await;
    let http_port = http.port();
    let setup: TestBuilder = Rc::new(move |_, builder| test_builder(http_port, 1, builder));
    connect_http_only_to(http, setup, cfg).await
}

pub(super) async fn connect_http_only_to(
    http: Fake,
    setup: TestBuilder,
    cfg: DeviceConfig,
) -> (Addr<DenonActor>, Arc<Mutex<Vec<DeviceEvent>>>, Fake) {
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let collector = Collector(events.clone()).start();
    let cfg = DeviceConfig {
        use_telnet: false,
        ..cfg
    };
    let actor = DenonActor::new(cfg.id.as_str().into(), cfg, collector.recipient())
        .with_retry_delay(Duration::from_secs(60))
        .start();
    actor.send(Connect).await.expect("connect");
    (actor, events, http)
}

/// The receiver values that the actor stored last.
pub(super) fn stored_info(events: &Mutex<Vec<DeviceEvent>>) -> Option<Info> {
    events
        .lock()
        .expect("lock")
        .iter()
        .rev()
        .find_map(|event| match event {
            DeviceEvent::Config { cfg, .. } => cfg.info().cloned(),
            _ => None,
        })
}

/// The receiver values of the fake receiver, from a connect that looks them up.
pub(super) async fn fake_info() -> Info {
    let rig = rig(answers_all, QUICK).await;
    until("the stored values", || stored_info(&rig.events).is_some()).await;
    stored_info(&rig.events).expect("info")
}

/// A free port. It refuses connections until `open` passes them to `target`. The socket is bound
/// but does not listen: no other test can take the port meanwhile.
pub(super) fn closed_port() -> (tokio::net::TcpSocket, u16) {
    let socket = tokio::net::TcpSocket::new_v4().expect("socket");
    socket
        .bind((std::net::Ipv4Addr::LOCALHOST, 0).into())
        .expect("bind");
    let port = socket.local_addr().expect("address").port();
    (socket, port)
}

/// Pass the connections to the port of `socket` on to `target`.
pub(super) fn open(socket: tokio::net::TcpSocket, target: u16) {
    let listener = socket.listen(16).expect("listen");
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(forward(socket, target));
        }
    });
}

/// `info` with the HTTP port `port`.
pub(super) fn on_port(mut info: Info, port: u16) -> Info {
    info.port = port;
    info
}

/// A receiver whose HTTP port is `port`. The connect sends no request. A connection that cannot
/// be built is tried again for `retry`.
pub(super) async fn avr_on(fake: &Fake, port: u16, retry: Duration) -> denon_marantz::Avr {
    let info = on_port((*fake.avr().await.info()).clone(), port);
    let mut http = denon_marantz::HttpConfig::default();
    http.connect_retry = retry;
    denon_marantz::Avr::builder("127.0.0.1")
        .http_config(http)
        .known(info)
        .connect()
        .await
        .expect("connect")
}

pub(super) const VIDEO_PAGE: &str = denon_marantz::proto::VIDEO_SIGNAL_PATH;
pub(super) const CHANNELS_PAGE: &str = denon_marantz::proto::AUDIO_CHANNELS_PATH;
/// The page that the library asks on each port to find the web interface.
pub(super) const PORT_PAGE: &str = denon_marantz::proto::SettingsGroup::General.path();

/// An actor in HTTP mode with the default signal time, connected to a fake receiver with the web
/// interface `web`. The HTTP poll and the signal timer run every 100 ms.
pub(super) async fn http_actor_with_web(
    cfg: DeviceConfig,
    web: &FakeWeb,
) -> (Addr<DenonActor>, Arc<Mutex<Vec<DeviceEvent>>>, Fake) {
    http_actor_with_timeout(cfg, web, quick_http().request_timeout).await
}

/// As [`http_actor_with_web`], with the request timeout `timeout` for HTTP and the web
/// interface.
pub(super) async fn http_actor_with_timeout(
    cfg: DeviceConfig,
    web: &FakeWeb,
    timeout: Duration,
) -> (Addr<DenonActor>, Arc<Mutex<Vec<DeviceEvent>>>, Fake) {
    http_actor_with_signal(cfg, web, timeout, None).await
}

/// As [`http_actor_with_timeout`], with the signal time `signal_poll_secs`. The signal timer
/// runs every 100 ms.
pub(super) async fn http_actor_with_signal(
    cfg: DeviceConfig,
    web: &FakeWeb,
    timeout: Duration,
    signal_poll_secs: Option<u16>,
) -> (Addr<DenonActor>, Arc<Mutex<Vec<DeviceEvent>>>, Fake) {
    http_actor_with_poll(
        cfg,
        web,
        timeout,
        signal_poll_secs,
        Duration::from_millis(100),
    )
    .await
}

/// As [`http_actor_with_signal`], with the state read every `poll`. The signal timer starts
/// `poll / 2` after the connect.
pub(super) async fn http_actor_with_poll(
    cfg: DeviceConfig,
    web: &FakeWeb,
    timeout: Duration,
    signal_poll_secs: Option<u16>,
    poll: Duration,
) -> (Addr<DenonActor>, Arc<Mutex<Vec<DeviceEvent>>>, Fake) {
    let http = Fake::start(true).await;
    let (http_port, web_port) = (http.port(), web.port());
    let web_config = WEB_CONFIG.take();
    let setup: TestBuilder = Rc::new(move |_, builder| {
        let config = quick_http_with_timeout(timeout);
        test_builder(http_port, 1, builder)
            .web_interface_probe_ports(&[web_port])
            .http_config(config)
            .web_interface_config(web_config.unwrap_or(config))
    });
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let collector = Collector(events.clone()).start();
    let cfg = DeviceConfig {
        use_telnet: false,
        signal_poll_secs,
        ..cfg
    };
    let actor = DenonActor::new(cfg.id.as_str().into(), cfg, collector.recipient())
        .with_retry_delay(Duration::from_secs(60))
        .with_poll_interval(poll)
        .with_signal_interval(Duration::from_millis(100))
        .start();
    actor.send(Connect).await.expect("connect");
    (actor, events, http)
}

/// The configurations that the actor sent to the controller.
pub(super) fn configs(events: &Mutex<Vec<DeviceEvent>>) -> Vec<DeviceConfig> {
    events
        .lock()
        .expect("lock")
        .iter()
        .filter_map(|event| match event {
            DeviceEvent::Config { cfg, .. } => Some(DeviceConfig::clone(cfg)),
            _ => None,
        })
        .collect()
}

/// The state of the probe of the actor.
pub(super) async fn probe_status(rig: &Rig) -> ProbeStatus {
    rig.actor.send(GetProbeStatus).await.expect("send")
}

/// Wait until the answers of the start (or of the reads after a telnet reconnect) are in and no
/// probe runs.
pub(super) async fn until_probe_idle(rig: &Rig) -> ProbeStatus {
    until_async(
        "the end of the probe",
        || probe_status(rig),
        |status| status.synced && !status.running,
    )
    .await
}

/// A configuration with the values of the fake receiver at `port`, firmware `now`, and a probe
/// of firmware `then`.
pub(super) fn probed_cfg(info: &Info, port: u16, now: &str, then: &str) -> DeviceConfig {
    let mut info = on_port(info.clone(), port);
    info.firmware = Some(now.into());
    cfg()
        .with_info(info)
        .with_probe(Some(config_store::ProbeResult {
            firmware: denon_marantz::FirmwareIds {
                heos: None,
                description: Some(then.into()),
            },
            complete: true,
            ..Default::default()
        }))
}

/// A rig whose connect failed: the actor waits for the next try. The reads wait at the hold of
/// the fake until the request timeout. A probe of the setup waits `wait` for the telnet
/// connection.
pub(super) async fn failed_connect_rig(wait: Duration) -> Rig {
    let rig = rig_of(
        Fake::start(true).await,
        |_| cfg(),
        answers_all,
        Duration::from_millis(500),
        |actor| actor.with_retry_delay(QUICK).with_probe_link_wait(wait),
    )
    .await;
    until("the stored values", || stored_info(&rig.events).is_some()).await;
    rig.actor.send(Disconnect).await.expect("disconnect");
    let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
    rig.http.reads().hold();
    rig.actor.send(Connect).await.expect("connect");
    until("the failed connect", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
    })
    .await;
    rig
}

/// The connection state of the actor.
pub(super) async fn wants(rig: &Rig) -> WantState {
    rig.actor.send(Wants).await.expect("send")
}

/// Messages and settings of the actor that only the tests use.
pub(in crate::device) mod test_hooks {
    use crate::device::DeviceStatus;
    use crate::device::actor::DenonActor;
    use crate::device::actor::probe::ProbeEvent;
    use actix::prelude::*;
    use denon_marantz::{Avr, Error as AvrError, Info};
    use std::sync::Arc;
    use std::time::Duration;

    /// The receiver of the current connection, for the tests.
    #[derive(Message)]
    #[rtype(result = "Option<std::sync::Weak<Avr>>")]
    pub struct CurrentAvr;

    /// True while the read after a telnet reconnect runs, for the tests.
    #[derive(Message)]
    #[rtype(result = "bool")]
    pub struct Refreshing;

    /// Holds the command lock for this time, like a command that runs, for the tests. The lock
    /// must be free.
    #[derive(Message)]
    #[rtype(result = "()")]
    pub struct HoldCommandLock(pub Duration);

    /// Asks if the command lock is free, for the tests.
    #[derive(Message)]
    #[rtype(result = "bool")]
    pub struct CommandLockFree;

    /// Asks for [`WantState`], for the tests.
    #[derive(Message)]
    #[rtype(result = "WantState")]
    pub struct Wants;

    /// The connection state of the actor, for the tests.
    #[derive(Debug, Clone, Copy)]
    #[expect(clippy::struct_excessive_bools, reason = "test status flags")]
    pub struct WantState {
        /// The controller wants a connection.
        pub want: bool,
        /// A reconnect is planned.
        pub reconnect: bool,
        /// The status of the actor.
        pub status: DeviceStatus,
        /// The entities keep their state while not connected.
        pub keep_state: bool,
        /// Reads over HTTP in a row that failed while telnet was down.
        pub poll_failures: u32,
        /// Telnet is connected.
        pub telnet_up: bool,
    }

    /// End the read over HTTP as failed, like a receiver that does not answer. A running read is
    /// stopped. For tests.
    #[derive(Message)]
    #[rtype(result = "()")]
    pub struct FailPollRead;

    impl Handler<FailPollRead> for DenonActor {
        type Result = ();

        fn handle(&mut self, _: FailPollRead, ctx: &mut Self::Context) {
            if let Some(handle) = self.timers.poll_read.take() {
                ctx.cancel_future(handle);
            }
            self.poll_read_done(false, ctx);
        }
    }

    /// Take `info` as the receiver values that a connect gave, and send the configuration if it
    /// changed. For tests.
    #[derive(Message)]
    #[rtype(result = "()")]
    pub struct TakeReceiverInfo(pub Info);

    impl Handler<TakeReceiverInfo> for DenonActor {
        type Result = ();

        fn handle(&mut self, msg: TakeReceiverInfo, _: &mut Self::Context) {
            if self.update_receiver_info(&msg.0, self.cfg_version) {
                self.send_config();
            }
        }
    }

    /// Move the wall-clock time of the kept HEOS position by this much, like a step of the wall
    /// clock in the other direction. For tests.
    #[derive(Message)]
    #[rtype(result = "()")]
    pub struct ShiftHeosWallTime(pub jiff::SignedDuration);

    impl Handler<ShiftHeosWallTime> for DenonActor {
        type Result = ();

        fn handle(&mut self, msg: ShiftHeosWallTime, _: &mut Self::Context) {
            if let Some(heos) = self.heos_position.as_mut() {
                heos.wall_at += msg.0;
            }
        }
    }

    /// Handle the connection as lost, like a check that finds another receiver. For tests.
    #[derive(Message)]
    #[rtype(result = "()")]
    pub struct LoseConnection;

    impl Handler<LoseConnection> for DenonActor {
        type Result = ();

        fn handle(&mut self, _: LoseConnection, ctx: &mut Self::Context) {
            self.lost_connection(ctx);
        }
    }

    impl DenonActor {
        /// Set the time before a page or a telnet query that failed is tried again. For tests.
        pub const fn with_retry_delay(mut self, delay: Duration) -> Self {
            self.page_retry_delay = delay;
            self
        }

        /// Set the longest wait of a probe of the setup for the telnet connection. For tests.
        pub const fn with_probe_link_wait(mut self, wait: Duration) -> Self {
            self.probe_link_wait = wait;
            self
        }

        /// Set the time limit of a probe. For tests.
        pub const fn with_probe_limit(mut self, limit: Duration) -> Self {
            self.probe_limit = limit;
            self
        }

        /// Set the longest wait of the first send of a connection for HEOS. For tests.
        pub const fn with_first_emit_limit(mut self, limit: Duration) -> Self {
            self.first_emit_limit = limit;
            self
        }

        /// Set the longest time that the sends of a connection are marked as not complete. For
        /// tests.
        pub const fn with_start_answer_limit(mut self, limit: Duration) -> Self {
            self.start_answer_limit = limit;
            self
        }

        /// Set the time between reads over HTTP. For tests.
        pub const fn with_poll_interval(mut self, interval: Duration) -> Self {
            self.poll_interval = interval;
            self
        }

        /// Set the time between signal reads. For tests.
        pub const fn with_signal_interval(mut self, interval: Duration) -> Self {
            self.signal_interval = Some(interval);
            self
        }
    }

    /// The state of the probe of an actor. For tests.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[expect(clippy::struct_excessive_bools, reason = "test status flags")]
    pub struct ProbeStatus {
        /// How often the reads after a telnet reconnect were in.
        pub relinks: u64,
        /// The number of probes that were started.
        pub started: u64,
        pub due: bool,
        pub running: bool,
        pub finished: bool,
        pub synced: bool,
        /// A probe of the setup waits.
        pub asked: bool,
        /// The reads after a telnet reconnect run.
        pub refreshing: bool,
    }

    /// Ask for the [`ProbeStatus`]. For tests.
    #[derive(Message)]
    #[rtype(result = "ProbeStatus")]
    pub struct GetProbeStatus;

    impl Handler<GetProbeStatus> for DenonActor {
        type Result = MessageResult<GetProbeStatus>;

        fn handle(&mut self, _: GetProbeStatus, _: &mut Self::Context) -> Self::Result {
            let p = &self.probe;
            MessageResult(ProbeStatus {
                relinks: p.relinks,
                started: p.last_id,
                due: p.due.is_some(),
                running: p.running.is_some(),
                finished: p.finished,
                synced: p.synced,
                asked: p.asked.is_some(),
                refreshing: self.refreshing,
            })
        }
    }

    /// End the running probe as if its telnet connection was lost. For tests.
    #[derive(Message)]
    #[rtype(result = "()")]
    pub struct LoseProbe;

    impl Handler<LoseProbe> for DenonActor {
        type Result = ();

        fn handle(&mut self, _: LoseProbe, ctx: &mut Self::Context) {
            let Some(running) = &self.probe.running else {
                return;
            };
            ctx.cancel_future(running.handle);
            let id = running.id;
            self.on_probe(ProbeEvent::Done(id, Err(AvrError::NotConnected)), ctx);
        }
    }

    /// Ignore the telnet link events from now on, as if they were not handled yet. For tests.
    #[derive(Message)]
    #[rtype(result = "()")]
    pub struct SkipLinkEvents;

    impl Handler<SkipLinkEvents> for DenonActor {
        type Result = ();

        fn handle(&mut self, _: SkipLinkEvents, _: &mut Self::Context) {
            self.probe.skip_links = true;
        }
    }

    /// Take the event that the reads after a telnet reconnect are in. For tests.
    #[derive(Message)]
    #[rtype(result = "()")]
    pub struct RelinkSyncedNow;

    impl Handler<RelinkSyncedNow> for DenonActor {
        type Result = ();

        fn handle(&mut self, _: RelinkSyncedNow, ctx: &mut Self::Context) {
            self.on_probe(ProbeEvent::RelinkSynced, ctx);
        }
    }

    impl Handler<CurrentAvr> for DenonActor {
        type Result = Option<std::sync::Weak<Avr>>;

        fn handle(&mut self, _: CurrentAvr, _: &mut Self::Context) -> Self::Result {
            self.avr.as_ref().map(Arc::downgrade)
        }
    }

    impl Handler<CommandLockFree> for DenonActor {
        type Result = bool;

        fn handle(&mut self, _: CommandLockFree, _: &mut Self::Context) -> bool {
            self.cmd_lock.try_lock().is_ok()
        }
    }

    impl Handler<HoldCommandLock> for DenonActor {
        type Result = ();

        fn handle(&mut self, msg: HoldCommandLock, _: &mut Self::Context) {
            let guard = self
                .cmd_lock
                .clone()
                .try_lock_owned()
                .expect("free command lock");
            actix::spawn(async move {
                // Part of the time check: the test holds the command lock this long.
                tokio::time::sleep(msg.0).await;
                drop(guard);
            });
        }
    }

    impl Handler<Refreshing> for DenonActor {
        type Result = bool;

        fn handle(&mut self, _: Refreshing, _: &mut Self::Context) -> Self::Result {
            self.timers.refresh.is_some()
        }
    }

    impl Handler<Wants> for DenonActor {
        type Result = MessageResult<Wants>;

        fn handle(&mut self, _: Wants, _: &mut Self::Context) -> Self::Result {
            MessageResult(WantState {
                want: self.want,
                reconnect: self.timers.reconnect.is_some(),
                status: self.status,
                keep_state: self.keep_state,
                poll_failures: self.poll_failures,
                telnet_up: self.telnet_up,
            })
        }
    }
}
