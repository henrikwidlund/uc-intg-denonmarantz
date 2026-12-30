// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Shared helpers of the actor tests: a rig with a fake HTTP server and a fake telnet port, the
//! test messages of the actor, and the tests of the actor loop.
//!
//! The actor runs as a local task, so each test runs its body in [`local`]:
//!
//! ```ignore
//! #[tokio::test]
//! async fn name() {
//!     local(async {
//!         let rig = rig(answers_all, QUICK).await;
//!         rig.actor.send(DeviceMsg::Disconnect).await.expect("disconnect");
//!         let wants = rig.actor.send(Wants).await.expect("send");
//!         assert!(!wants.want);
//!     })
//!     .await;
//! }
//! ```
//!
//! - `rig.actor` is a [`DeviceAddr`]. `send` of a [`DeviceMsg`] answers when the actor has handled
//!   it. `do_send` does not wait.
//! - A test message of [`test_hooks`] (for example [`Wants`]) or [`Run`] / [`RunCtx`] answers with
//!   its result. `do_send` takes them too.
//! - `rig.events` has each [`Event`] that the actor sent, see [`collector`].
//! - `#[tokio::test(start_paused = true)]` only for tests without a fake receiver: the fakes use
//!   real sockets.

use super::ctx::Ctx;
use super::ctx::tests::ready_rx;
use super::{DenonActor, MAX_MESSAGES_IN_A_ROW, OwnAddr};
use crate::config_store::{self, DeviceConfig};
use crate::device::discovery::{TEST_BUILDER, TEST_DISCOVERY, TestBuilder};
use crate::device::{
    ActorReport, Command, ConfigChanged, DeviceAddr, DeviceEvent, DeviceMsg, DeviceStatus,
    DeviceStopped, EventSink,
};
use crate::entities::EntityKind;
use crate::entities::tests::json;
use crate::panics::{PanicReport, Part};
pub(super) use crate::test_support::local;
use crate::test_support::{
    Fake, FakeTelnet, FakeWeb, HEOS_VERSION, Hold, WAIT_LIMIT, quick_http, quick_http_with_timeout,
    test_builder, test_builder_with, test_cfg, test_telnet_config, until, until_async,
};
use denon_marantz::Info;
use denon_marantz::proto::telnet::answer_prefix;
use serde_json::{Map, Value};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use test_hooks::{CommandLockFree, GetProbeStatus, HoldCommandLock, ProbeStatus, WantState, Wants};
pub(super) use test_hooks::{Nothing, Run, RunCtx};
use tokio::sync::{mpsc, oneshot};

/// What the actor sent to the link or to the device manager, as [`collector`] keeps it.
#[derive(Debug)]
pub(super) enum Event {
    /// A [`DeviceEvent::Changes`], with the attribute names of the API, see
    /// `entities::tests::json`.
    Changes {
        changes: Changes,
        start_pending: bool,
        keep_late: bool,
    },
    /// A [`DeviceEvent::Status`].
    Status { status: DeviceStatus, wanted: bool },
    /// The configuration of a [`ConfigChanged`] for the device manager, with its version.
    Config {
        cfg: Box<DeviceConfig>,
        version: u64,
    },
    /// An [`ActorReport::RepeatShuffle`] for the device manager.
    RepeatShuffle(bool),
}

#[expect(
    clippy::fallible_impl_from,
    reason = "an actor never sends `DeviceEvent::Panic`"
)]
impl From<DeviceEvent> for Event {
    fn from(event: DeviceEvent) -> Self {
        match event {
            DeviceEvent::Changes {
                changes,
                start_pending,
                keep_late,
            } => Self::Changes {
                changes: changes
                    .iter()
                    .map(|change| (change.kind(), json(change)))
                    .collect(),
                start_pending,
                keep_late,
            },
            DeviceEvent::Status { status, wanted } => Self::Status { status, wanted },
            // Only tests send it to a link.
            DeviceEvent::Panic => panic!("an actor sent a Panic event"),
        }
    }
}

/// A sink whose events go to `events`. Changes and statuses keep their order, and so do the
/// reports for the device manager. A report can come before events that the actor sent before
/// it, but never after an event that the actor sent after it. The task that fills `events` needs a
/// [`tokio::task::LocalSet`], as the actor does. It ends when the actor drops the sink.
pub(super) fn collector(events: &Arc<Mutex<Vec<Event>>>) -> EventSink {
    let (reports_tx, mut reports) = mpsc::unbounded_channel();
    let (sink, mut others) = EventSink::channel(reports_tx);
    let events = Arc::clone(events);
    tokio::task::spawn_local(async move {
        loop {
            // A report first: it is queued before each event that was sent after it.
            let event = tokio::select! {
                biased;
                Some(report) = reports.recv() => match report {
                    ActorReport::Config(ConfigChanged { cfg, version, .. }) => {
                        Event::Config { cfg, version }
                    }
                    ActorReport::RepeatShuffle { listed, .. } => Event::RepeatShuffle(listed),
                },
                Some(event) = others.recv() => Event::from(event),
                else => break,
            };
            events.lock().expect("lock").push(event);
        }
    });
    sink
}

/// The entities of one update of the actor, with the attribute names of the API, see
/// `entities::tests::json`.
pub(super) type Changes = Vec<(EntityKind, Map<String, Value>)>;

/// The MAC address and serial number of the fake receiver.
pub(super) const FAKE_MAC: &str = "0123456789AB";
pub(super) const FAKE_SERIAL: &str = "XXX";

pub(super) struct Rig {
    pub(super) actor: DeviceAddr,
    pub(super) events: Arc<Mutex<Vec<Event>>>,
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

thread_local! {
    /// Changes the telnet settings of the next rig on this thread, if set.
    pub(super) static TELNET_SETUP: std::cell::Cell<Option<fn(&mut denon_marantz::TelnetConfig)>> =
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
    let telnet_setup = TELNET_SETUP.take();
    let setup: TestBuilder = Rc::new(move |_, builder| {
        let mut telnet_config = test_telnet_config(telnet_port);
        if let Some(quiet) = answer_quiet {
            telnet_config.answer_quiet = quiet;
        }
        if let Some(change) = telnet_setup {
            change(&mut telnet_config);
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
    let actor = actor(DenonActor::new(
        "SERIAL0000001".into(),
        cfg(http_port),
        collector(&events),
    ))
    .start();
    actor.send(DeviceMsg::Connect).await.expect("connect");
    Rig {
        actor,
        events,
        http,
        telnet,
    }
}

/// A rig with this fake receiver whose telnet answers `answers` and holds the answer to the menu
/// query of the start back. The start waits for the answer until the hold is released, at most
/// `ANSWER_QUIET` (4 s) after the query. Returns once the answer waits at the hold.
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
    // The start sends `MSQUICK ?` and then `MNMEN?`.
    let hold = telnet.hold_after("MSQUICK ?", "MNMEN?");
    let timeout = quick_http().request_timeout;
    let rig = rig_with_telnet(http, telnet, |_| cfg(), timeout, actor).await;
    // Fails if the start does not send the held query: the hold would hold nothing.
    hold.until_waiting().await;
    (rig, hold)
}

/// The state of the media player that the actor sent last.
pub(super) fn media_state(events: &Mutex<Vec<Event>>) -> Option<Value> {
    entity_state(events, EntityKind::MediaPlayer, "state")
}

/// How often the actor has sent this status.
pub(super) fn status_count(events: &Mutex<Vec<Event>>, wanted: DeviceStatus) -> usize {
    events
        .lock()
        .expect("lock")
        .iter()
        .filter(|event| matches!(event, Event::Status { status, .. } if *status == wanted))
        .count()
}

/// Disconnect the receiver of `rig` and wait for the `Disconnected` status of this disconnect.
/// A failed connect before can have sent that status already.
pub(super) async fn disconnect(rig: &Rig) {
    let before = status_count(&rig.events, DeviceStatus::Disconnected);
    rig.actor
        .send(DeviceMsg::Disconnect)
        .await
        .expect("disconnect");
    until("the disconnect", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > before
    })
    .await;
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

/// A receiver with Dirac Live and no filter selected: it answers the filter query with
/// `PSDIRAC OFF`.
pub(super) fn with_dirac_off(line: &str) -> Vec<String> {
    if line == "PSDIRAC ?" {
        vec!["PSDIRAC OFF".into()]
    } else {
        answers_all(line)
    }
}

/// A `send_cmd` of the remote entity with a simple command or a text for the receiver.
pub(super) fn send_cmd(command: &str) -> Command {
    let params = serde_json::json!({ "command": command });
    Command::api(EntityKind::Remote, "send_cmd", params.as_object().cloned())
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
pub(super) fn stored(events: &Mutex<Vec<Event>>) -> (Vec<String>, Vec<String>) {
    let events = events.lock().expect("lock");
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            Event::Config { cfg, .. } => Some((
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
pub(super) fn changes_count(events: &Mutex<Vec<Event>>) -> usize {
    events
        .lock()
        .expect("lock")
        .iter()
        .filter(|event| matches!(event, Event::Changes { .. }))
        .count()
}

/// Wait until the actor sent no entity update for 500 ms.
pub(super) async fn until_quiet(events: &Mutex<Vec<Event>>) {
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
pub(super) fn first_states(events: &Mutex<Vec<Event>>) -> Map<String, Value> {
    let events = events.lock().expect("lock");
    let connected = |event: &Event| {
        matches!(
            event,
            Event::Status {
                status: DeviceStatus::Connected,
                ..
            }
        )
    };
    let at = events.iter().position(connected).expect("status");
    events[at + 1..]
        .iter()
        .find_map(|event| match event {
            Event::Changes { changes, .. } => changes
                .iter()
                .find(|(kind, _)| *kind == EntityKind::MediaPlayer)
                .map(|(_, attrs)| attrs.clone()),
            _ => None,
        })
        .expect("states")
}

/// The entities of the first event that the actor sent after its first status `end`, a report for
/// the device manager not counted. `None` until that event came. `Err` with the event if it is
/// not a change with the state of each of its entities.
pub(super) fn states_after(
    events: &Mutex<Vec<Event>>,
    end: DeviceStatus,
) -> Option<Result<Vec<EntityKind>, String>> {
    let events = events.lock().expect("lock");
    let at = events
        .iter()
        .position(|event| matches!(event, Event::Status { status, .. } if *status == end))?;
    let next = events[at + 1..]
        .iter()
        .find(|event| !matches!(event, Event::Config { .. } | Event::RepeatShuffle(_)))?;
    Some(match next {
        Event::Changes { changes, .. }
            if changes.iter().all(|(_, attrs)| attrs.contains_key("state")) =>
        {
            Ok(changes.iter().map(|(kind, _)| *kind).collect())
        }
        other => Err(format!("{other:?}")),
    })
}

/// The link shows a new connection after the first change that follows the status `Connected`,
/// see `driver::link::CONNECTED_HOLD`. This change must have all entities, see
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
    events: &Mutex<Vec<Event>>,
    wanted: DeviceStatus,
    nth: usize,
) -> Vec<(bool, Changes)> {
    let mut seen = 0;
    let mut out = Vec::new();
    for event in events.lock().expect("lock").iter() {
        match event {
            Event::Status { status, .. } if *status == wanted => seen += 1,
            Event::Changes {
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
    events: &Mutex<Vec<Event>>,
    nth: usize,
) -> Vec<(bool, Changes)> {
    marked_changes_after(events, DeviceStatus::Connected, nth)
}

/// The entity updates of [`marked_changes_of_connection`], without their marks.
pub(super) fn changes_of_connection(events: &Mutex<Vec<Event>>, nth: usize) -> Vec<Changes> {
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
    events: &Mutex<Vec<Event>>,
    kind: EntityKind,
    attr: &str,
) -> Option<Value> {
    let events = events.lock().expect("lock");
    events.iter().rev().find_map(|event| match event {
        Event::Changes { changes, .. } => changes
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
    rig.actor
        .send(DeviceMsg::Disconnect)
        .await
        .expect("disconnect");
    let setup = DeviceConfig {
        signal_poll_secs: Some(60),
        ..cfg()
    };
    rig.actor
        .send(DeviceMsg::UpdateConfig(Box::new(setup)))
        .await
        .expect("update");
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
) -> (DeviceAddr, Arc<Mutex<Vec<Event>>>, Fake) {
    let http = Fake::start(true).await;
    let http_port = http.port();
    let setup: TestBuilder = Rc::new(move |_, builder| test_builder(http_port, 1, builder));
    connect_http_only_to(http, setup, cfg).await
}

pub(super) async fn connect_http_only_to(
    http: Fake,
    setup: TestBuilder,
    cfg: DeviceConfig,
) -> (DeviceAddr, Arc<Mutex<Vec<Event>>>, Fake) {
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    TEST_DISCOVERY.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let cfg = DeviceConfig {
        use_telnet: false,
        ..cfg
    };
    let actor = DenonActor::new(cfg.id.as_str().into(), cfg, collector(&events))
        .with_retry_delay(Duration::from_secs(60))
        .start();
    actor.send(DeviceMsg::Connect).await.expect("connect");
    (actor, events, http)
}

/// The receiver values that the actor stored last.
pub(super) fn stored_info(events: &Mutex<Vec<Event>>) -> Option<Info> {
    events
        .lock()
        .expect("lock")
        .iter()
        .rev()
        .find_map(|event| match event {
            Event::Config { cfg, .. } => cfg.info().cloned(),
            _ => None,
        })
}

/// The receiver values of the fake receiver, from a connect that looks them up.
pub(super) async fn fake_info() -> Info {
    let rig = rig(answers_all, QUICK).await;
    until("the stored values", || stored_info(&rig.events).is_some()).await;
    stored_info(&rig.events).expect("info")
}

/// A free port where no connect succeeds until [`open`] passes the connects to a target.
pub(super) use crate::test_support::closed_port;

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
) -> (DeviceAddr, Arc<Mutex<Vec<Event>>>, Fake) {
    http_actor_with_timeout(cfg, web, quick_http().request_timeout).await
}

/// As [`http_actor_with_web`], with the request timeout `timeout` for HTTP and the web
/// interface.
pub(super) async fn http_actor_with_timeout(
    cfg: DeviceConfig,
    web: &FakeWeb,
    timeout: Duration,
) -> (DeviceAddr, Arc<Mutex<Vec<Event>>>, Fake) {
    http_actor_with_signal(cfg, web, timeout, None).await
}

/// As [`http_actor_with_timeout`], with the signal time `signal_poll_secs`. The signal timer
/// runs every 100 ms.
pub(super) async fn http_actor_with_signal(
    cfg: DeviceConfig,
    web: &FakeWeb,
    timeout: Duration,
    signal_poll_secs: Option<u16>,
) -> (DeviceAddr, Arc<Mutex<Vec<Event>>>, Fake) {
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
) -> (DeviceAddr, Arc<Mutex<Vec<Event>>>, Fake) {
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
    let cfg = DeviceConfig {
        use_telnet: false,
        signal_poll_secs,
        ..cfg
    };
    let actor = DenonActor::new(cfg.id.as_str().into(), cfg, collector(&events))
        .with_retry_delay(Duration::from_secs(60))
        .with_poll_interval(poll)
        .with_signal_interval(Duration::from_millis(100))
        .start();
    actor.send(DeviceMsg::Connect).await.expect("connect");
    (actor, events, http)
}

/// The configurations that the actor sent to the device manager.
pub(super) fn configs(events: &Mutex<Vec<Event>>) -> Vec<DeviceConfig> {
    events
        .lock()
        .expect("lock")
        .iter()
        .filter_map(|event| match event {
            Event::Config { cfg, .. } => Some(DeviceConfig::clone(cfg)),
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
    rig.actor
        .send(DeviceMsg::Disconnect)
        .await
        .expect("disconnect");
    let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
    rig.http.reads().hold();
    rig.actor.send(DeviceMsg::Connect).await.expect("connect");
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

/// End the running connect as its future would: its slot is free.
pub(super) fn end_connect(act: &mut DenonActor, ctx: &mut Ctx<DenonActor>) {
    if let Some(handle) = act.timers.connect.take() {
        ctx.cancel(handle);
    }
}

/// The address that the futures of `actor` use to send to it. It does not keep the actor alive.
pub(super) fn own_addr(actor: &DeviceAddr) -> OwnAddr {
    OwnAddr(actor.downgrade())
}

/// An actor that is not started. Its events go to a [`collector`] that no test reads.
fn new_actor() -> DenonActor {
    DenonActor::new("SERIAL0000001".into(), cfg(), collector(&Arc::default()))
}

/// An actor that is not connected. It does not connect until it gets `Connect`.
pub(super) fn idle_actor() -> DeviceAddr {
    new_actor().start()
}

/// An actor that is not connected, with a channel sink. Returns its address and the receiver of
/// its events.
pub(super) fn channel_actor() -> (DeviceAddr, mpsc::UnboundedReceiver<DeviceEvent>) {
    let (sink, events) = EventSink::channel(mpsc::unbounded_channel().0);
    let actor = DenonActor::new("SERIAL0000001".into(), cfg(), sink).start();
    (actor, events)
}

/// The last configuration that the actor sent is followed by a send of all its entities.
pub(super) fn all_entities_sent_after_the_last_config(events: &Mutex<Vec<Event>>) -> bool {
    let events = events.lock().expect("lock");
    let last = events
        .iter()
        .rposition(|event| matches!(event, Event::Config { .. }));
    let Some((Event::Config { cfg, .. }, later)) = last.and_then(|at| events[at..].split_first())
    else {
        return false;
    };
    let all = EntityKind::all(cfg).count();
    later
        .iter()
        .any(|event| matches!(event, Event::Changes { changes, .. } if changes.len() == all))
}

/// The statuses in `events`, with their `wanted` flag.
fn statuses(events: &mut mpsc::UnboundedReceiver<DeviceEvent>) -> Vec<(DeviceStatus, bool)> {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match event {
            DeviceEvent::Status { status, wanted } => Some((status, wanted)),
            DeviceEvent::Changes { .. } | DeviceEvent::Panic => None,
        })
        .collect()
}

/// The status tells whether the connection is wanted. A disconnect that is asked for after a
/// lost connection sends `Disconnected` again, not wanted.
#[tokio::test]
async fn status_tells_whether_the_connection_is_wanted() {
    local(async {
        use DeviceStatus::{Connected, Disconnected};
        let (actor, mut events) = channel_actor();
        let connected = Run(|act: &mut DenonActor| {
            act.want = true;
            act.set_status(Connected);
        });
        actor.send(connected).await.expect("send");
        let lost = RunCtx(|act: &mut DenonActor, ctx: &mut Ctx<DenonActor>| {
            act.lost_connection(ctx);
        });
        actor.send(lost).await.expect("send");
        actor.send(DeviceMsg::Disconnect).await.expect("send");
        actor.send(DeviceMsg::Disconnect).await.expect("send");
        assert_eq!(
            vec![
                (Connected, true),
                (Disconnected, true),
                (Disconnected, false)
            ],
            statuses(&mut events)
        );
    })
    .await;
}

/// A disconnect that is asked for while the status is `Connected`, without a connection, sends
/// `Disconnected`, not wanted.
#[tokio::test]
async fn a_requested_disconnect_is_not_wanted() {
    local(async {
        use DeviceStatus::{Connected, Disconnected};
        let (actor, mut events) = channel_actor();
        let connected = Run(|act: &mut DenonActor| {
            act.want = true;
            act.set_status(Connected);
        });
        actor.send(connected).await.expect("send");
        actor.send(DeviceMsg::Disconnect).await.expect("send");
        assert_eq!(
            vec![(Connected, true), (Disconnected, false)],
            statuses(&mut events)
        );
    })
    .await;
}

/// A disconnect that is asked for with a connection to a fake receiver sends `Disconnected`, not
/// wanted, after the wait for a running command.
#[tokio::test]
async fn a_requested_disconnect_of_a_connection_is_not_wanted() {
    local(async {
        use DeviceStatus::{Connected, Disconnected};
        let rig = rig(answers_all, QUICK).await;
        until("connected", || status_count(&rig.events, Connected) == 1).await;
        rig.actor.send(DeviceMsg::Disconnect).await.expect("send");
        until("disconnected", || {
            status_count(&rig.events, Disconnected) == 1
        })
        .await;
        let statuses: Vec<(DeviceStatus, bool)> = rig
            .events
            .lock()
            .expect("lock")
            .iter()
            .filter_map(|event| match event {
                Event::Status { status, wanted } => Some((*status, *wanted)),
                _ => None,
            })
            .collect();
        // The statuses of the connect come before.
        let last = &statuses[statuses.len().saturating_sub(2)..];
        assert_eq!([(Connected, true), (Disconnected, false)], last);
    })
    .await;
}

/// The order in which test messages and callbacks ran.
type Order = Arc<Mutex<Vec<&'static str>>>;

/// A message that adds `what` to `order`.
fn log_msg(order: &Order, what: &'static str) -> Run<impl FnOnce(&mut DenonActor) + Send + use<>> {
    let order = Arc::clone(order);
    Run(move |_: &mut DenonActor| order.lock().expect("lock").push(what))
}

/// A polled entry becomes ready and a message comes, both before the next poll of the actor.
#[tokio::test]
async fn loop_runs_a_queued_message_before_a_ready_callback() {
    local(async {
        let actor = idle_actor();
        let order = Order::default();
        let (done, ran) = oneshot::channel();
        let (ready, wait) = oneshot::channel::<()>();
        let log = Arc::clone(&order);
        actor
            .send(RunCtx(move |_: &mut DenonActor, ctx: &mut Ctx<_>| {
                ctx.spawn(wait, move |_, _, _| {
                    log.lock().expect("lock").push("callback");
                    let _ = done.send(());
                });
            }))
            .await
            .expect("send");
        // A pass after this message polls the entry.
        actor.send(Nothing).await.expect("send");
        ready.send(()).expect("send");
        actor.do_send(log_msg(&order, "message"));
        tokio::time::timeout(WAIT_LIMIT, ran)
            .await
            .expect("callback in time")
            .expect("callback");
        assert_eq!(vec!["message", "callback"], *order.lock().expect("lock"));
    })
    .await;
}

/// A callback sends a message to its own actor. The other futures of the pass run first.
#[tokio::test]
async fn loop_polls_all_entries_before_a_new_message() {
    local(async {
        let actor = idle_actor();
        let order = Order::default();
        let (log, own) = (Arc::clone(&order), actor.clone());
        let message = log_msg(&order, "message");
        actor.do_send(RunCtx(move |_: &mut DenonActor, ctx: &mut Ctx<_>| {
            let first = Arc::clone(&log);
            ctx.spawn(ready_rx(), move |_, _, _| {
                first.lock().expect("lock").push("first");
                own.do_send(message);
            });
            ctx.spawn(ready_rx(), move |_, _, _| {
                log.lock().expect("lock").push("second");
            });
        }));
        until("the message", || order.lock().expect("lock").len() == 3).await;
        assert_eq!(
            vec!["first", "second", "message"],
            *order.lock().expect("lock")
        );
    })
    .await;
}

/// A callback starts a future and sends a message to its own actor. The message comes first.
#[tokio::test]
async fn loop_polls_a_new_entry_after_the_mailbox() {
    local(async {
        let actor = idle_actor();
        let order = Order::default();
        let (log, own) = (Arc::clone(&order), actor.clone());
        let message = log_msg(&order, "message");
        actor.do_send(RunCtx(move |_: &mut DenonActor, ctx: &mut Ctx<_>| {
            ctx.spawn(ready_rx(), move |_, _, ctx| {
                log.lock().expect("lock").push("outer");
                let inner = Arc::clone(&log);
                ctx.spawn(ready_rx(), move |_, _, _| {
                    inner.lock().expect("lock").push("inner");
                });
                own.do_send(message);
            });
        }));
        until("the inner callback", || {
            order.lock().expect("lock").len() == 3
        })
        .await;
        assert_eq!(
            vec!["outer", "message", "inner"],
            *order.lock().expect("lock")
        );
    })
    .await;
}

/// A callback wakes a future that the pass has already polled, and another task. Without a
/// start or cancel the actor yields, so the other task runs first.
#[tokio::test]
async fn loop_yields_after_a_pass_without_start_or_cancel() {
    local(async {
        let actor = idle_actor();
        let order = Order::default();
        let (wake_task, task_woken) = oneshot::channel::<()>();
        let log = Arc::clone(&order);
        let task = tokio::task::spawn_local(async move {
            let _ = task_woken.await;
            log.lock().expect("lock").push("task");
        });
        // Only orders the steps: the task waits on its channel.
        tokio::task::yield_now().await;
        let (wake_earlier, earlier) = oneshot::channel::<()>();
        let log = Arc::clone(&order);
        actor.do_send(RunCtx(move |_: &mut DenonActor, ctx: &mut Ctx<_>| {
            let first = Arc::clone(&log);
            ctx.spawn(earlier, move |_, _, _| {
                first.lock().expect("lock").push("earlier");
            });
            ctx.spawn(ready_rx(), move |_, _, _| {
                log.lock().expect("lock").push("waker");
                let _ = wake_task.send(());
                let _ = wake_earlier.send(());
            });
        }));
        until("the callbacks", || order.lock().expect("lock").len() == 3).await;
        tokio::time::timeout(WAIT_LIMIT, task)
            .await
            .expect("task in time")
            .expect("task");
        assert_eq!(
            vec!["waker", "task", "earlier"],
            *order.lock().expect("lock")
        );
    })
    .await;
}

#[tokio::test]
async fn loop_runs_nothing_after_stop() {
    local(async {
        // `Stop` as a message, with a polled entry that gets ready in the same task poll, an
        // entry that never ends, and messages after it.
        let actor = idle_actor();
        let order = Order::default();
        let log = Arc::clone(&order);
        let (ready, wait) = oneshot::channel::<()>();
        let (held, held_answer) = oneshot::channel::<()>();
        actor
            .send(RunCtx(move |_: &mut DenonActor, ctx: &mut Ctx<_>| {
                ctx.spawn(wait, move |_, _, _| {
                    log.lock().expect("lock").push("callback");
                });
                let pending = async move {
                    let _held = held;
                    std::future::pending::<()>().await;
                };
                ctx.spawn(pending, |(), _, _| {});
            }))
            .await
            .expect("send");
        // A pass after this message polls the entries.
        actor.send(Nothing).await.expect("send");
        ready.send(()).expect("send");
        actor.do_send(DeviceMsg::Stop);
        actor.do_send(log_msg(&order, "message"));
        assert_eq!(Err(DeviceStopped), actor.send(Nothing).await);
        // The entry is dropped with the actor: its answer channel is closed.
        let held = tokio::time::timeout(WAIT_LIMIT, held_answer)
            .await
            .expect("closed in time");
        assert!(held.is_err(), "no answer");
        until("the actor to stop", || !actor.connected()).await;
        assert!(order.lock().expect("lock").is_empty());

        // `stop` in a callback, with a second ready callback.
        let actor = idle_actor();
        let log = Arc::clone(&order);
        actor.do_send(RunCtx(move |_: &mut DenonActor, ctx: &mut Ctx<_>| {
            ctx.spawn(ready_rx(), |_, _, ctx| ctx.stop());
            ctx.spawn(ready_rx(), move |_, _, _| {
                log.lock().expect("lock").push("second");
            });
        }));
        until("the actor to stop", || !actor.connected()).await;
        assert!(order.lock().expect("lock").is_empty());
    })
    .await;
}

/// The own address of a started actor does not keep it running: when the last `DeviceAddr` is
/// dropped, the actor ends after its last entry. The actor holds the only sink of its events,
/// so the sink is dropped with it.
#[tokio::test]
async fn a_started_actor_ends_after_its_entries_when_the_addresses_are_dropped() {
    local(async {
        let events = Arc::new(Mutex::new(Vec::new()));
        let actor = DenonActor::new("SERIAL0000001".into(), cfg(), collector(&events)).start();
        let order = Order::default();
        let log = Arc::clone(&order);
        actor
            .send(RunCtx(move |_: &mut DenonActor, ctx: &mut Ctx<_>| {
                ctx.run_later(Duration::from_millis(100), move |_, _| {
                    log.lock().expect("lock").push("later");
                });
            }))
            .await
            .expect("send");
        drop(actor);
        until("the end of the actor", || Arc::strong_count(&events) == 1).await;
        assert_eq!(vec!["later"], *order.lock().expect("lock"));
    })
    .await;
}

/// Makes the actor panic, see [`Run`].
fn panic_now(_: &mut DenonActor) {
    panic!("test panic of the actor");
}

/// A panic of the actor ends its task and is reported with its key. Its address then sends
/// nothing, and a message that waits for an answer gets an error.
#[tokio::test]
async fn a_panic_of_the_actor_is_reported() {
    local(async {
        let key: Arc<str> = "SERIAL0000001".into();
        let actor = DenonActor::new(key.clone(), cfg(), collector(&Arc::default()));
        let (tx, mut panics) = mpsc::unbounded_channel();
        let (addr_tx, rx) = mpsc::unbounded_channel();
        let addr = DeviceAddr::new(addr_tx);
        let task = actor.into_task(addr.downgrade(), rx);
        PanicReport::new(key.clone(), tx).spawn_local(Part::Actor, task);
        let answer = addr.send(Run(panic_now));
        assert_eq!(
            Err(DeviceStopped),
            answer.await,
            "no answer after the panic"
        );
        let panicked = tokio::time::timeout(WAIT_LIMIT, panics.recv())
            .await
            .expect("a report in time")
            .expect("a report");
        assert!(Arc::ptr_eq(&key, &panicked.key));
        assert_eq!(Part::Actor, panicked.part);
        assert!(!addr.connected(), "the actor has ended");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn loop_ends_when_the_addresses_are_dropped_and_it_is_idle() {
    local(async {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut task = tokio::task::spawn_local(new_actor().run(rx));
        let order = Order::default();
        let log = Arc::clone(&order);
        let later = move |_: &mut DenonActor, ctx: &mut Ctx<DenonActor>| {
            ctx.run_later(Duration::from_secs(1), move |_, _| {
                log.lock().expect("lock").push("later");
            });
        };
        tx.send(DeviceMsg::Run(Box::new(later))).expect("send");
        drop(tx);
        let start = tokio::time::Instant::now();
        // Own limit: paused time, before the timer ends at 1 s.
        let waiting = tokio::time::timeout(Duration::from_millis(500), &mut task).await;
        assert!(waiting.is_err(), "a timer is left");
        tokio::time::timeout(WAIT_LIMIT, task)
            .await
            .expect("loop ends")
            .expect("loop");
        assert_eq!(1, start.elapsed().as_secs());
        assert_eq!(vec!["later"], *order.lock().expect("lock"));
    })
    .await;
}

/// The messages use no coop budget, as in actix: after a full batch of messages, a ready
/// tokio future runs its callback.
#[tokio::test]
async fn loop_polls_the_futures_after_a_burst_of_messages() {
    local(async {
        let actor = idle_actor();
        let handled = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(AtomicUsize::new(usize::MAX));
        let (count, at) = (Arc::clone(&handled), Arc::clone(&seen));
        let (ready, wait) = oneshot::channel::<()>();
        actor
            .send(RunCtx(move |_: &mut DenonActor, ctx: &mut Ctx<_>| {
                ctx.spawn(wait, move |_, _, _| {
                    at.store(count.load(Ordering::Relaxed), Ordering::Relaxed);
                });
            }))
            .await
            .expect("send");
        ready.send(()).expect("send");
        for _ in 0..2 * MAX_MESSAGES_IN_A_ROW {
            let count = Arc::clone(&handled);
            actor.do_send(Run(move |_: &mut DenonActor| {
                count.fetch_add(1, Ordering::Relaxed);
            }));
        }
        actor.send(Nothing).await.expect("send");
        assert_eq!(MAX_MESSAGES_IN_A_ROW, seen.load(Ordering::Relaxed));
    })
    .await;
}

/// After a full batch of messages the task yields: another task runs before the next batch.
#[tokio::test]
async fn loop_yields_after_a_burst_of_messages() {
    local(async {
        let actor = idle_actor();
        actor.send(Nothing).await.expect("send");
        let handled = Arc::new(AtomicUsize::new(0));
        let (wake, woken) = oneshot::channel::<()>();
        let count = Arc::clone(&handled);
        // Woken by the first message, so it runs after the first poll of the actor.
        let task = tokio::task::spawn_local(async move {
            let _ = woken.await;
            count.load(Ordering::Relaxed)
        });
        let mut wake = Some(wake);
        for _ in 0..2 * MAX_MESSAGES_IN_A_ROW {
            let count = Arc::clone(&handled);
            let wake = wake.take();
            actor.do_send(Run(move |_: &mut DenonActor| {
                count.fetch_add(1, Ordering::Relaxed);
                if let Some(wake) = wake {
                    let _ = wake.send(());
                }
            }));
        }
        let seen = tokio::time::timeout(WAIT_LIMIT, task)
            .await
            .expect("task in time")
            .expect("task");
        assert_eq!(MAX_MESSAGES_IN_A_ROW, seen);
    })
    .await;
}

/// Messages and settings of the actor that only the tests use.
pub(in crate::device) mod test_hooks {
    use crate::device::actor::DenonActor;
    use crate::device::actor::ctx::Ctx;
    use crate::device::actor::probe::ProbeEvent;
    use crate::device::{DeviceMsg, DeviceStatus, Request};
    use denon_marantz::{Avr, Error as AvrError, Info};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::oneshot;

    /// A function that a test runs on the actor, see [`DeviceMsg::Run`].
    pub(crate) type TestFn = Box<dyn FnOnce(&mut DenonActor, &mut Ctx<DenonActor>) + Send>;

    /// For any message but `Command`: the answer `()` comes when the actor has handled it. A
    /// reply channel in the message gets its own answer.
    impl Request for DeviceMsg {
        type Reply = ();

        fn into_msg(self, reply: oneshot::Sender<()>) -> DeviceMsg {
            // The answer of a command comes later, on its own channel: send the `Command` itself.
            debug_assert!(
                !matches!(self, Self::Command(..)),
                "send a Command, not DeviceMsg::Command"
            );
            Self::Run(Box::new(move |act, ctx| {
                act.dispatch(self, ctx);
                let _ = reply.send(());
            }))
        }
    }

    /// Runs the function on the actor and returns its result.
    pub(crate) struct Run<F>(pub(crate) F);

    impl<F, R> Request for Run<F>
    where
        F: FnOnce(&mut DenonActor) -> R + Send + 'static,
        R: Send + 'static,
    {
        type Reply = R;

        fn into_msg(self, reply: oneshot::Sender<R>) -> DeviceMsg {
            DeviceMsg::Run(Box::new(move |act, _| {
                let _ = reply.send(self.0(act));
            }))
        }
    }

    /// [`Run`] without an answer.
    impl<F, R> From<Run<F>> for DeviceMsg
    where
        F: FnOnce(&mut DenonActor) -> R + Send + 'static,
    {
        fn from(run: Run<F>) -> Self {
            Self::Run(Box::new(move |act, _| {
                let _ = run.0(act);
            }))
        }
    }

    /// Runs the function on the actor, with its context, and returns its result.
    pub(crate) struct RunCtx<F>(pub(crate) F);

    impl<F, R> Request for RunCtx<F>
    where
        F: FnOnce(&mut DenonActor, &mut Ctx<DenonActor>) -> R + Send + 'static,
        R: Send + 'static,
    {
        type Reply = R;

        fn into_msg(self, reply: oneshot::Sender<R>) -> DeviceMsg {
            DeviceMsg::Run(Box::new(move |act, ctx| {
                let _ = reply.send(self.0(act, ctx));
            }))
        }
    }

    /// [`RunCtx`] without an answer.
    impl<F, R> From<RunCtx<F>> for DeviceMsg
    where
        F: FnOnce(&mut DenonActor, &mut Ctx<DenonActor>) -> R + Send + 'static,
    {
        fn from(run: RunCtx<F>) -> Self {
            Self::Run(Box::new(move |act, ctx| {
                let _ = run.0(act, ctx);
            }))
        }
    }

    /// A test message that runs `$run` on the actor. `$run` takes the message, the actor and its
    /// context, and gives the answer. It can be sent with an answer (`send`) or without
    /// (`do_send`).
    macro_rules! hook {
        ($msg:ty => $reply:ty, $run:expr) => {
            impl Request for $msg {
                type Reply = $reply;

                fn into_msg(self, reply: oneshot::Sender<$reply>) -> DeviceMsg {
                    DeviceMsg::Run(Box::new(move |act, ctx| {
                        let run: fn($msg, &mut DenonActor, &mut Ctx<DenonActor>) -> $reply = $run;
                        let _ = reply.send(run(self, act, ctx));
                    }))
                }
            }

            impl From<$msg> for DeviceMsg {
                fn from(msg: $msg) -> Self {
                    Self::Run(Box::new(move |act, ctx| {
                        let run: fn($msg, &mut DenonActor, &mut Ctx<DenonActor>) -> $reply = $run;
                        let _ = run(msg, act, ctx);
                    }))
                }
            }
        };
    }

    /// Does nothing. The answer comes after the actor handled the messages before it. For tests.
    pub struct Nothing;

    hook!(Nothing => (), |_, _, _| {});

    /// The receiver of the current connection, for the tests.
    pub struct CurrentAvr;

    hook!(CurrentAvr => Option<std::sync::Weak<Avr>>, |_, act, _| {
        act.avr.as_ref().map(Arc::downgrade)
    });

    /// True while the read after a telnet reconnect runs, for the tests.
    pub struct Refreshing;

    hook!(Refreshing => bool, |_, act, _| act.timers.refresh.is_some());

    /// Holds the command lock for this time, like a command that runs, for the tests. The lock
    /// must be free.
    pub struct HoldCommandLock(pub Duration);

    hook!(HoldCommandLock => (), |msg, act, _| {
        let guard = act
            .cmd_lock
            .clone()
            .try_lock_owned()
            .expect("free command lock");
        tokio::task::spawn_local(async move {
            // Part of the time check: the test holds the command lock this long.
            tokio::time::sleep(msg.0).await;
            drop(guard);
        });
    });

    /// Asks if the command lock is free, for the tests.
    pub struct CommandLockFree;

    hook!(CommandLockFree => bool, |_, act, _| act.cmd_lock.try_lock().is_ok());

    /// Asks how many entity commands wait for the connect or for the command lock, for the tests.
    pub struct WaitingCommands;

    hook!(WaitingCommands => usize, |_, act, _| act.waiting_cmds);

    /// Asks for [`WantState`], for the tests.
    pub struct Wants;

    hook!(Wants => WantState, |_, act, _| WantState {
        want: act.want,
        reconnect: act.timers.reconnect.is_some(),
        status: act.status,
        keep_state: act.keep_state,
        poll_failures: act.poll_failures,
        telnet_up: act.telnet_up,
        attempts: act.attempts,
    });

    /// The connection state of the actor, for the tests.
    #[derive(Debug, Clone, Copy)]
    #[expect(clippy::struct_excessive_bools, reason = "test status flags")]
    pub struct WantState {
        /// The link or a command wants a connection.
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
        /// Reconnects scheduled since the count started again, see `DenonActor::attempts`.
        pub attempts: u32,
    }

    /// End the read over HTTP as failed, like a receiver that does not answer. A running read is
    /// stopped. For tests.
    pub struct FailPollRead;

    hook!(FailPollRead => (), |_, act, ctx| {
        if let Some(handle) = act.timers.poll_read.take() {
            ctx.cancel(handle);
        }
        act.poll_read_done(false, ctx);
    });

    /// Take `info` as the receiver values that a connect gave, and send the configuration if it
    /// changed. For tests.
    pub struct TakeReceiverInfo(pub Info);

    hook!(TakeReceiverInfo => (), |msg, act, _| {
        if act.update_receiver_info(&msg.0, act.cfg_version) {
            act.send_config();
        }
    });

    /// Move the wall-clock time of the kept HEOS position by this much, like a step of the wall
    /// clock in the other direction. For tests.
    pub struct ShiftHeosWallTime(pub jiff::SignedDuration);

    hook!(ShiftHeosWallTime => (), |msg, act, _| {
        if let Some(heos) = act.heos_position.as_mut() {
            heos.wall_at += msg.0;
        }
    });

    /// Handle the connection as lost, with no reconnect: while wanted, the entities become
    /// unavailable. For tests.
    pub struct LoseConnection;

    hook!(LoseConnection => (), |_, act, ctx| act.lost_connection(ctx));

    /// Handle the changes of the receiver as lost, as after a change stream that lagged. For
    /// tests.
    pub struct LoseChanges;

    hook!(LoseChanges => (), |_, act, ctx| act.changed(act.generation, None, ctx));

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
    pub struct GetProbeStatus;

    hook!(GetProbeStatus => ProbeStatus, |_, act, _| {
        let p = &act.probe;
        ProbeStatus {
            relinks: p.relinks,
            started: p.last_id,
            due: p.due.is_some(),
            running: p.running.is_some(),
            finished: p.finished,
            synced: p.synced,
            asked: p.asked.is_some(),
            refreshing: act.refreshing,
        }
    });

    /// End the running probe as if its telnet connection was lost. For tests.
    pub struct LoseProbe;

    hook!(LoseProbe => (), |_, act, ctx| {
        let Some(running) = &act.probe.running else {
            return;
        };
        ctx.cancel(running.handle);
        let id = running.id;
        act.on_probe(ProbeEvent::Done(id, Err(AvrError::NotConnected)), ctx);
    });

    /// Ignore the telnet link events from now on, as if they were not handled yet. For tests.
    pub struct SkipLinkEvents;

    hook!(SkipLinkEvents => (), |_, act, _| act.probe.skip_links = true);

    /// Take the event that the reads after a telnet reconnect are in. For tests.
    pub struct RelinkSyncedNow;

    hook!(RelinkSyncedNow => (), |_, act, ctx| {
        act.on_probe(ProbeEvent::RelinkSynced, ctx);
    });
}
