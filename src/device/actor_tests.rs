// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The actor of a receiver against a fake receiver: a fake HTTP server and a fake telnet port.
//! The tests check what the actor asks for and shows when the receiver answers, does not answer,
//! sends events or closes the connection.

use super::actor::test_hooks::{
    CommandLockFree, CurrentAvr, FailPollRead, GetProbeStatus, HoldCommandLock, LoseConnection,
    LoseProbe, ProbeStatus, Refreshing, RelinkSyncedNow, SkipLinkEvents, TakeReceiverInfo,
    WantState, Wants,
};
use super::actor::{FailedPages, RELOAD_DELAY, Resend, read_differently, send_again, send_command};
use super::commands;
use super::discovery::{
    self, GatedAvr, Known, TEST_BUILDER, TEST_DISCOVERY, TEST_SIGNAL_CHECKS, TestBuilder,
};
use super::heos::TEST_HEOS;
use super::{
    Command, Connect, DenonActor, DeviceEvent, DeviceStatus, Disconnect, StoreProbe, UpdateConfig,
};
use crate::config_store::{self, CommApiVersion, DEFAULT_SIGNAL_SECS, DeviceConfig, VolumeStep};
use crate::entities::sensor::EMPTY;
use crate::entities::{EntityKind, SelectKind, SensorKind, SwitchKind};
use crate::errors::ServiceError;
use crate::test_support::{
    Fake, FakeHeos, FakeTelnet, FakeWeb, HEOS_VERSION, HeosItem, Hold, WAIT_LIMIT, quick_http,
    quick_http_with_timeout, refused_web_http, test_builder, test_cfg, until, until_async,
    until_with,
};
use actix::{Actor, Addr, Context, Handler};
use denon_marantz::proto::telnet::answer_prefix;
use denon_marantz::{
    Brand, DiscoveredReceiver, Info, ReceiverType, TypeProof, UpdateMethod, WebPages,
};
use serde_json::Value;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Collects what the actor sends to the controller.
struct Collector(Arc<Mutex<Vec<DeviceEvent>>>);

impl Actor for Collector {
    type Context = Context<Self>;
}

impl Handler<DeviceEvent> for Collector {
    type Result = ();

    fn handle(&mut self, event: DeviceEvent, _: &mut Context<Self>) {
        self.0.lock().expect("lock").push(event);
    }
}

/// The MAC address and serial number of the fake receiver.
const FAKE_MAC: &str = "0123456789AB";
const FAKE_SERIAL: &str = "XXX";

struct Rig {
    actor: Addr<DenonActor>,
    events: Arc<Mutex<Vec<DeviceEvent>>>,
    http: Fake,
    telnet: FakeTelnet,
}

fn cfg() -> DeviceConfig {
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
async fn rig(
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    retry: Duration,
) -> Rig {
    rig_with(|_| cfg(), answers, retry).await
}

/// As [`rig`], with the configuration that `cfg` gives for the HTTP port of the fake receiver.
async fn rig_with(
    cfg: impl FnOnce(u16) -> DeviceConfig,
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    retry: Duration,
) -> Rig {
    rig_on(Fake::start(true).await, cfg, answers, retry).await
}

/// As [`rig_with`], with this fake receiver.
async fn rig_on(
    http: Fake,
    cfg: impl FnOnce(u16) -> DeviceConfig,
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    retry: Duration,
) -> Rig {
    rig_on_timeout(http, cfg, answers, retry, quick_http().request_timeout).await
}

/// As [`rig_on`], with the request timeout `timeout` for HTTP.
async fn rig_on_timeout(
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
async fn rig_of(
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
    static WEB_CONFIG: std::cell::Cell<Option<denon_marantz::HttpConfig>> =
        const { std::cell::Cell::new(None) };
}

/// As [`rig_of`], with this fake telnet port. A test can set it up before the connect.
async fn rig_with_telnet(
    http: Fake,
    telnet: FakeTelnet,
    cfg: impl FnOnce(u16) -> DeviceConfig,
    timeout: Duration,
    actor: impl FnOnce(DenonActor) -> DenonActor,
) -> Rig {
    let (http_port, telnet_port) = (http.port(), telnet.port);
    let web_config = WEB_CONFIG.take();
    let setup: TestBuilder = Rc::new(move |_, builder| {
        let builder = test_builder(http_port, telnet_port, builder)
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

/// The state of the media player that the actor sent last.
fn media_state(events: &Mutex<Vec<DeviceEvent>>) -> Option<Value> {
    entity_state(events, EntityKind::MediaPlayer, "state")
}

/// How often the actor has sent this status.
fn status_count(events: &Mutex<Vec<DeviceEvent>>, wanted: DeviceStatus) -> usize {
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
fn answers_all(line: &str) -> Vec<String> {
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
fn leaves_out_the_dynamic_eq(line: &str) -> Vec<String> {
    if line == "PSDYNEQ ?" {
        Vec::new()
    } else {
        answers_all(line)
    }
}

/// A receiver with a Dirac filter selected: it ignores the tone control.
fn with_a_dirac_filter(line: &str) -> Vec<String> {
    if line == "PSDIRAC ?" {
        vec!["PSDIRAC 2".into()]
    } else {
        answers_all(line)
    }
}

const QUICK: Duration = Duration::from_millis(100);

// Tests that check that a receiver is dropped at once wait up to `WAIT_LIMIT`: it must stay below
// the 30 s request timeout and the 60 s retry of those tests.
const _: () = assert!(WAIT_LIMIT.as_secs() < 30);

#[actix::test]
async fn the_actor_asks_for_the_groups_that_the_entities_need() {
    let rig = rig(answers_all, QUICK).await;
    // Device: the sleep timer, the monitor output. Sound: the reference level. Picture: the mode.
    for query in ["SLP?", "VSMONI ?", "PSREFLEV ?", "PV?"] {
        until(query, || rig.telnet.count(query) >= 1).await;
    }
}

/// Waits until the extra values of the start are asked: the picture mode is the last one.
async fn after_the_extra_values(rig: &Rig) {
    until("the picture mode", || rig.telnet.count("PV?") >= 1).await;
}

#[actix::test]
async fn the_values_of_older_receivers_are_read_only_on_older_receivers() {
    let rig = rig(answers_all, QUICK).await;
    after_the_extra_values(&rig).await;
    until("the dialog level", || rig.telnet.count("PSDIL ?") >= 1).await;
    // Time for queries that must not come.
    tokio::time::sleep(Duration::from_millis(200)).await;
    for line in ["PSMODE: ?", "MNPRV?"] {
        assert_eq!(0, rig.telnet.count(line), "{line}");
    }
    // The dialog level is also in the current specs of both brands.
    assert_eq!(1, rig.telnet.count("PSDIL ?"));
    let marantz = rig_on(Fake::start_marantz().await, |_| cfg(), answers_all, QUICK).await;
    after_the_extra_values(&marantz).await;
    until("the dialog level", || marantz.telnet.count("PSDIL ?") >= 1).await;
    // Time for a second query that must not come.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(1, marantz.telnet.count("PSDIL ?"));

    let old = rig_on(older_receiver().await, |_| cfg(), answers_all, QUICK).await;
    for line in ["PSDIL ?", "PSMODE: ?", "PSDSX ?"] {
        until(line, || old.telnet.count(line) >= 1).await;
    }
    // Not in the spec of 2014 and 2015.
    for line in ["PSSB: ?", "MNPRV?"] {
        assert_eq!(0, old.telnet.count(line), "{line}");
    }
}

/// A current receiver whose `Deviceinfo.xml` lists only the LFE level.
async fn receiver_with_few_features() -> Fake {
    Fake::start_with_info(
        b"<Device_Info><CommApiVers>0301</CommApiVers><ModelName>AVR-X3700H</ModelName>\
        <DeviceZones>2</DeviceZones><MacAddress>0123456789AB</MacAddress><DeviceCapabilities>\
        <Setup><SurroundParameter><LFE/></SurroundParameter></Setup></DeviceCapabilities>\
        </Device_Info>",
    )
    .await
}

#[actix::test]
async fn queries_of_features_that_the_receiver_does_not_list_are_not_sent() {
    let rig = rig_on(
        receiver_with_few_features().await,
        |_| cfg(),
        answers_all,
        QUICK,
    )
    .await;
    // The sleep timer needs no feature. The extra values are sent in one go.
    until("the sleep timer", || rig.telnet.count("SLP?") >= 1).await;
    // Time for queries that must not come.
    tokio::time::sleep(Duration::from_millis(200)).await;
    for line in ["PV?", "PSIMAX ?", "SSSMG ?"] {
        assert_eq!(0, rig.telnet.count(line), "{line}");
    }
}

/// A Denon receiver of 2015 (`CommApiVers` 0300), with network favorites before HEOS.
async fn older_receiver() -> Fake {
    Fake::start_with_info(
        b"<Device_Info><CommApiVers>0300</CommApiVers><ModelName>AVR-X2100W</ModelName>\
        <DeviceZones>2</DeviceZones><MacAddress>0123456789AB</MacAddress></Device_Info>",
    )
    .await
}

/// The last names that the actor stored.
fn stored(events: &Mutex<Vec<DeviceEvent>>) -> (Vec<String>, Vec<String>) {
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

#[actix::test]
async fn names_are_asked_only_while_they_are_used_and_then_stored() {
    let rig = rig_on(older_receiver().await, |_| cfg(), answers_all, QUICK).await;
    after_the_extra_values(&rig).await;
    // Time for queries that must not come.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(0, rig.telnet.count("OPTPN ?"));
    assert_eq!(0, rig.telnet.count("NSH"));

    // Not in standby: the receiver may not answer. Asked when it turns on.
    rig.telnet.send("ZMOFF");
    rig.telnet.send("SITUNER");
    until("off", || media_state(&rig.events) == Some("OFF".into())).await;
    // The sensor keeps the source while the receiver is off.
    let input = EntityKind::Sensor(SensorKind::InputSource);
    until("the tuner in the input sensor", || {
        entity_state(&rig.events, input, "value") == Some("TUNER".into())
    })
    .await;
    // Time for a query that must not come.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(0, rig.telnet.count("OPTPN ?"));
    rig.telnet.send("ZMON");
    until("the tuner presets", || rig.telnet.count("OPTPN ?") == 1).await;

    // Once per connection, while the tuner or network audio plays.
    rig.telnet.send("SINET");
    until("the favorites", || rig.telnet.count("NSH") == 1).await;
    rig.telnet.send("SITUNER");
    until("the tuner source", || {
        entity_state(&rig.events, EntityKind::MediaPlayer, "source") == Some("TUNER".into())
    })
    .await;
    // Time for a second query that must not come.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(1, rig.telnet.count("OPTPN ?"));

    // The names are stored when the answers stop. The select shows the stored names.
    for line in [
        "OPTPN01KEXP     009250",
        "OPTPN02         010110",
        "NSH00Radio 1",
        "NSH01",
    ] {
        rig.telnet.send(line);
    }
    until("the stored names", || {
        stored(&rig.events)
            == (
                vec!["KEXP".to_owned(), "101.10 MHz".to_owned()],
                vec!["Radio 1".to_owned(), String::new()],
            )
    })
    .await;
    let favorite = EntityKind::Select(SelectKind::NetworkFavorite);
    until("the stored name in the select", || {
        entity_state(&rig.events, favorite, "options") == Some(serde_json::json!(["1 Radio 1"]))
    })
    .await;

    // Another preset: only the current option, not the 56 options.
    let preset = EntityKind::Select(SelectKind::TunerPreset);
    let before = rig.events.lock().expect("lock").len();
    rig.telnet.send("TPAN02");
    until("the current preset", || {
        entity_state(&rig.events, preset, "current_option") == Some("2 101.10 MHz".into())
    })
    .await;
    let options_of = |from: usize| {
        let events = rig.events.lock().expect("lock");
        events[from..].iter().any(|event| {
            matches!(event, DeviceEvent::Changes { changes, .. }
                if changes.iter().any(|(k, attrs)| *k == preset && attrs.contains_key("options")))
        })
    };
    assert!(!options_of(before));
    // Zone 2 power does not build the options again.
    let before = rig.events.lock().expect("lock").len();
    for line in ["Z2ON", "Z2OFF", "SLP020"] {
        rig.telnet.send(line);
    }
    let sleep = EntityKind::Sensor(SensorKind::SleepTimer);
    until("the sleep timer", || {
        entity_state(&rig.events, sleep, "value") == Some(20.into())
    })
    .await;
    assert!(!options_of(before));
    // The options are empty while the receiver is off, and come back when it turns on.
    rig.telnet.send("ZMOFF");
    until("no options", || {
        entity_state(&rig.events, preset, "options") == Some(serde_json::json!([EMPTY]))
    })
    .await;
    rig.telnet.send("ZMON");
    until("the options again", || {
        entity_state(&rig.events, preset, "options")
            == Some(serde_json::json!(["1 KEXP", "2 101.10 MHz"]))
    })
    .await;

    // A saved favorite has a new name: the names are read again.
    let names = rig.telnet.count("NSH");
    let save = Command::new(EntityKind::MediaPlayer, "NSC01".into(), None);
    rig.actor.send(save).await.expect("send").expect("save");
    until("the names again", || rig.telnet.count("NSH") > names).await;
    let presets = rig.telnet.count("OPTPN ?");
    let save = Command::new(EntityKind::MediaPlayer, "TPANMEM03".into(), None);
    rig.actor.send(save).await.expect("send").expect("save");
    until("the presets again", || {
        rig.telnet.count("OPTPN ?") > presets
    })
    .await;
    let presets = rig.telnet.count("OPTPN ?");
    let save = Command::new(EntityKind::MediaPlayer, "TPHDMEM04".into(), None);
    rig.actor.send(save).await.expect("send").expect("save");
    until("the presets after an HD Radio save", || {
        rig.telnet.count("OPTPN ?") > presets
    })
    .await;

    // A new name is sent. Other changes do not build the options of the select again.
    rig.telnet.send("NSH01Jazz");
    until("the new name", || {
        entity_state(&rig.events, favorite, "options")
            .is_some_and(|o| o.to_string().contains("2 Jazz"))
    })
    .await;
    let before = rig.events.lock().expect("lock").len();
    rig.telnet.send("SLP010");
    until("the sleep timer", || {
        entity_state(&rig.events, sleep, "value") == Some(10.into())
    })
    .await;
    let events = rig.events.lock().expect("lock");
    let built = events[before..].iter().any(|event| {
        matches!(event, DeviceEvent::Changes { changes, .. }
            if changes.iter().any(|(k, attrs)| *k == favorite && attrs.contains_key("options")))
    });
    assert!(!built);
}

/// Wait until the start is done. The receiver must have no sound mode list and its main zone must
/// stay on: the select shows no options while the start runs and the groups when it is done.
async fn until_synced(events: &Mutex<Vec<DeviceEvent>>) {
    let select = EntityKind::Select(SelectKind::SoundMode);
    until("the end of the start", || {
        let events = events.lock().expect("lock");
        let mut empty = false;
        events
            .iter()
            .filter_map(|event| match event {
                DeviceEvent::Changes { changes, .. } => changes
                    .iter()
                    .find(|(kind, _)| *kind == select)
                    .and_then(|(_, attrs)| attrs.get("options")),
                _ => None,
            })
            .any(|options| {
                let groups = options
                    .as_array()
                    .is_some_and(|o| o.iter().any(|v| v == "MOVIE"));
                empty |= !groups;
                empty && groups
            })
    })
    .await;
}

#[actix::test]
async fn a_new_source_name_that_plays_the_tuner_asks_the_names() {
    // The main source comes only from HTTP, as a name that the user gave.
    let http = older_receiver().await;
    http.set_main_source("Radio");
    let rig = rig_on(http, |_| cfg(), answers_all, QUICK).await;
    until_synced(&rig.events).await;
    assert_eq!(0, rig.telnet.count("OPTPN ?"));

    // The tuner gets that name, so the main source plays the tuner.
    rig.telnet.send("SSFUNTUNER Radio");
    rig.telnet.send("SSFUN END");
    until("the tuner presets", || rig.telnet.count("OPTPN ?") >= 1).await;
    // Time for a second query that must not come.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(1, rig.telnet.count("OPTPN ?"));
}

#[actix::test]
async fn a_new_configuration_keeps_the_names_that_the_actor_learned() {
    let learned = vec!["Radio 1".to_owned()];
    let first = DeviceConfig {
        network_favorite_names: learned.clone(),
        tuner_presets_lettered: Some(true),
        ..cfg()
    };
    let rig = rig_with(move |_| first, answers_all, QUICK).await;
    until("the stored values", || stored_info(&rig.events).is_some()).await;
    let count = configs(&rig.events).len();
    // A setup with older names. Another poll time connects again, and the connect saves the
    // receiver values.
    let setup = DeviceConfig {
        network_favorite_names: vec!["Old".into()],
        signal_poll_secs: Some(5),
        ..cfg()
    };
    rig.actor.send(UpdateConfig(setup)).await.expect("update");
    until("saved again", || configs(&rig.events).len() > count).await;
    let saved = configs(&rig.events).pop().expect("saved");
    assert_eq!(
        (learned, Some(true)),
        (saved.network_favorite_names, saved.tuner_presets_lettered)
    );
}

#[actix::test]
async fn the_same_signal_time_in_another_form_does_not_connect_again() {
    let first = DeviceConfig {
        signal_poll_secs: None,
        ..cfg()
    };
    let rig = rig_with(move |_| first, answers_all, QUICK).await;
    until("connected", || {
        status_count(&rig.events, DeviceStatus::Connected) == 1
    })
    .await;
    // No value and 5 are the same time.
    let setup = DeviceConfig {
        signal_poll_secs: Some(DEFAULT_SIGNAL_SECS),
        ..cfg()
    };
    rig.actor.send(UpdateConfig(setup)).await.expect("update");
    // Time for a reconnect that must not come.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(0, status_count(&rig.events, DeviceStatus::Disconnected));
    assert_eq!(1, status_count(&rig.events, DeviceStatus::Connected));
}

#[actix::test]
async fn a_new_source_reads_only_the_digital_codec_again() {
    let rig = rig(answers_all, QUICK).await;
    after_the_extra_values(&rig).await;
    // The source of the start also reads the codec again, after a wait.
    let codec = stable_count(&rig, "DC?", RELOAD_DELAY + Duration::from_millis(300)).await;
    let monitor = rig.telnet.count("VSMONI ?");
    rig.telnet.send("SIGAME");
    // The read comes after a short wait, so that a burst of events is read once.
    until("the second read", || rig.telnet.count("DC?") > codec).await;
    assert_eq!(monitor, rig.telnet.count("VSMONI ?"));
}

#[actix::test]
async fn a_new_speaker_preset_reads_the_dirac_slots_and_the_values_that_depend_on_it() {
    let rig = rig(answers_all, QUICK).await;
    after_the_extra_values(&rig).await;
    let (slots, level) = (rig.telnet.count("OPDLS ?"), rig.telnet.count("PSREFLEV ?"));
    let sleep = rig.telnet.count("SLP?");
    rig.telnet.send("SPPR 2");
    until("the slots", || rig.telnet.count("OPDLS ?") > slots).await;
    until("the level", || rig.telnet.count("PSREFLEV ?") > level).await;
    assert_eq!(sleep, rig.telnet.count("SLP?"));
}

#[actix::test]
async fn a_filter_change_reads_the_values_that_it_blocks_but_not_the_slots() {
    let rig = rig(answers_all, QUICK).await;
    after_the_extra_values(&rig).await;
    let (slots, level) = (rig.telnet.count("OPDLS ?"), rig.telnet.count("PSREFLEV ?"));
    rig.telnet.send("PSDIRAC 2");
    until("the level", || rig.telnet.count("PSREFLEV ?") > level).await;
    assert_eq!(slots, rig.telnet.count("OPDLS ?"));
}

#[actix::test]
async fn a_dynamic_eq_change_reads_only_the_reference_level() {
    let rig = rig(answers_all, QUICK).await;
    after_the_extra_values(&rig).await;
    let (level, volume) = (
        rig.telnet.count("PSREFLEV ?"),
        rig.telnet.count("PSDYNVOL ?"),
    );
    rig.telnet.send("PSDYNEQ ON");
    until("the level", || rig.telnet.count("PSREFLEV ?") > level).await;
    assert_eq!(volume, rig.telnet.count("PSDYNVOL ?"));
}

/// The number of dynamic EQ queries once the answers of the start are in.
async fn dynamic_eq_queries_after_the_start(rig: &Rig) -> usize {
    until_probe_idle(rig).await;
    rig.telnet.count("PSDYNEQ ?")
}

/// The number of times that `line` was received, once it has not changed for `quiet`.
async fn stable_count(rig: &Rig, line: &str, quiet: Duration) -> usize {
    let mut last = rig.telnet.count(line);
    let mut since = Instant::now();
    until(&format!("the {line} count to settle"), || {
        let now = rig.telnet.count(line);
        if now != last {
            last = now;
            since = Instant::now();
        }
        // Own limit: the quiet time of the caller, not a wait.
        since.elapsed() >= quiet
    })
    .await;
    last
}

#[actix::test]
async fn queries_that_the_receiver_does_not_answer_are_asked_for_again_once() {
    // The retry comes one retry delay after the answers of the start are in: no page is missing.
    let rig = rig(leaves_out_the_dynamic_eq, Duration::from_millis(500)).await;
    let base = dynamic_eq_queries_after_the_start(&rig).await;
    until("the retry", || rig.telnet.count("PSDYNEQ ?") > base).await;
    // Time for a second try that must not come: it would come 500 ms later.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(base + 1, rig.telnet.count("PSDYNEQ ?"));
}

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
async fn queries_that_the_receiver_answers_are_not_asked_for_again() {
    // A retry would come within 4 retry delays: up to 3 page retries, then the queries.
    let rig = rig(answers_all, Duration::from_millis(300)).await;
    let base = dynamic_eq_queries_after_the_start(&rig).await;
    // Time for a retry that must not come.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(base, rig.telnet.count("PSDYNEQ ?"));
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
async fn a_pause_shows_paused_until_the_source_changes() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    for line in ["PWON", "SINET", "NSE0Now Playing", "NSE1A Title"] {
        rig.telnet.send(line);
    }
    until("playing", || {
        media_state(&rig.events) == Some("PLAYING".into())
    })
    .await;
    let command = Command::new(EntityKind::MediaPlayer, "play_pause".into(), None);
    rig.actor.send(command).await.expect("send").expect("pause");
    until("paused", || {
        media_state(&rig.events) == Some("PAUSED".into())
    })
    .await;
    // Zone 2 does not end the pause of the main zone. The sleep timer shows that the lines
    // before it were handled.
    for line in ["Z2ON", "Z2TUNER", "Z2OFF", "SLP010"] {
        rig.telnet.send(line);
    }
    let sleep = EntityKind::Sensor(SensorKind::SleepTimer);
    until("the sleep timer", || {
        entity_state(&rig.events, sleep, "value") == Some(10.into())
    })
    .await;
    assert_eq!(Some("PAUSED".into()), media_state(&rig.events));
    rig.telnet.send("SIDVD");
    until("not paused", || {
        media_state(&rig.events).is_some_and(|s| s != "PAUSED")
    })
    .await;
}

/// The number of entity updates that the actor sent.
fn changes_count(events: &Mutex<Vec<DeviceEvent>>) -> usize {
    events
        .lock()
        .expect("lock")
        .iter()
        .filter(|event| matches!(event, DeviceEvent::Changes { .. }))
        .count()
}

/// Wait until the actor sent no entity update for 500 ms.
async fn until_quiet(events: &Mutex<Vec<DeviceEvent>>) {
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

/// The last entity update that the actor sent.
fn last_changes(
    events: &Mutex<Vec<DeviceEvent>>,
) -> Vec<(EntityKind, serde_json::Map<String, Value>)> {
    let events = events.lock().expect("lock");
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            DeviceEvent::Changes { changes, .. } => Some(changes.clone()),
            _ => None,
        })
        .expect("an entity update")
}

#[actix::test]
async fn a_volume_or_mute_change_sends_only_these_attributes_of_the_media_player() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    for line in ["PWON", "MV45", "MUOFF"] {
        rig.telnet.send(line);
    }
    let player = EntityKind::MediaPlayer;
    until("the volume", || {
        entity_state(&rig.events, player, "volume") == Some(serde_json::json!(45.0))
    })
    .await;
    // The source of the start reads the codec again, after a wait. Its answer sends all
    // attributes.
    stable_count(&rig, "DC?", RELOAD_DELAY + Duration::from_millis(300)).await;
    until_quiet(&rig.events).await;
    for (line, attr, value) in [
        ("MV46", "volume", serde_json::json!(46.0)),
        ("MUON", "muted", Value::Bool(true)),
    ] {
        rig.telnet.send(line);
        until(attr, || {
            entity_state(&rig.events, player, attr).as_ref() == Some(&value)
        })
        .await;
        let changes = last_changes(&rig.events);
        let (kind, attrs) = changes.first().expect("an entity");
        assert_eq!(player, *kind, "{line}");
        let keys: Vec<&str> = attrs.keys().map(String::as_str).collect();
        assert_eq!(vec!["muted", "volume"], keys, "{line}");
        until_quiet(&rig.events).await;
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
async fn the_start_asks_for_each_toggle_once() {
    // A long retry delay: only the queries of the start are counted.
    let rig = rig(answers_all, Duration::from_secs(60)).await;
    let count = dynamic_eq_queries_after_the_start(&rig).await;
    assert_eq!(
        1,
        count,
        "connections: {}, lines: {:?}",
        rig.telnet.connections(),
        rig.telnet.received()
    );
    assert_eq!(1, rig.telnet.count("PSTONE CTRL ?"));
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

/// A receiver that answers every query with a line that does not change the sound mode.
fn keeps_the_sound_mode(line: &str) -> Vec<String> {
    let mut answer = answers_all(line);
    for text in &mut answer {
        if text == "MSSTEREO" {
            "MVMAX 98".clone_into(text);
        }
    }
    answer
}

#[actix::test]
async fn a_receiver_without_a_sound_mode_list_shows_the_groups_after_the_start() {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    rig.telnet.send("PWON");
    rig.telnet.send("MSSTEREO");
    let select = EntityKind::Select(SelectKind::SoundMode);
    until("the group", || {
        entity_state(&rig.events, select, "current_option") == Some("STEREO".into())
    })
    .await;
}

// All Zone Stereo has no group option: the kept group must not stay.
#[actix::test]
async fn a_group_without_an_option_drops_the_kept_group() {
    let rig = rig(keeps_the_sound_mode, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    rig.telnet.send("PWON");
    rig.telnet.send("MSSTEREO");
    let select = EntityKind::Select(SelectKind::SoundMode);
    let mode = || entity_state(&rig.events, select, "current_option");
    until("the group", || mode() == Some("STEREO".into())).await;
    rig.telnet.send("MSALL ZONE STEREO");
    until("no option", || mode() == Some(EMPTY.into())).await;
}

// After a change, the receiver reports a mode that is not in its list for about 1 s.
#[actix::test]
async fn the_sound_mode_select_keeps_the_last_mode_that_is_in_the_list() {
    let rig = rig(keeps_the_sound_mode, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    for line in [
        "PWON",
        "OPSMLALL MOV001Multi Ch In",
        "OPSMLALL MOV002Direct",
        "OPSMLALL END",
        "MSMULTI CH IN",
    ] {
        rig.telnet.send(line);
    }
    let select = EntityKind::Select(SelectKind::SoundMode);
    until("multi ch in", || {
        entity_state(&rig.events, select, "current_option") == Some("Multi Ch In".into())
    })
    .await;
    let before = rig.events.lock().expect("lock").len();
    rig.telnet.send("MSDOLBY ATMOS");
    // The first send after this one that shows the new mode in the sensor.
    let sensor = EntityKind::Sensor(SensorKind::SoundMode);
    let shown = || {
        let events = rig.events.lock().expect("lock");
        events[before..].iter().find_map(|event| match event {
            DeviceEvent::Changes { changes, .. } => {
                let attr = |kind, name| {
                    changes
                        .iter()
                        .find(|(k, _)| *k == kind)
                        .and_then(|(_, attrs)| attrs.get(name).cloned())
                };
                (attr(sensor, "value") == Some("DOLBY ATMOS".into()))
                    .then(|| attr(select, "current_option"))
            }
            _ => None,
        })
    };
    until("the new mode", || shown().is_some()).await;
    assert_eq!(Some(Some("Multi Ch In".into())), shown());
}

#[actix::test]
async fn a_new_sound_mode_list_drops_a_kept_mode_that_is_not_in_it() {
    let rig = rig(keeps_the_sound_mode, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    for line in [
        "PWON",
        "OPSMLALL MOV001Multi Ch In",
        "OPSMLALL MOV002Direct",
        "OPSMLALL END",
        "MSMULTI CH IN",
    ] {
        rig.telnet.send(line);
    }
    let select = EntityKind::Select(SelectKind::SoundMode);
    let mode = || entity_state(&rig.events, select, "current_option");
    until("multi ch in", || mode() == Some("Multi Ch In".into())).await;
    // A list without Multi Ch In: no option fits the reported mode.
    for line in [
        "OPSMLALL MOV001Stereo",
        "OPSMLALL MOV002Direct",
        "OPSMLALL END",
    ] {
        rig.telnet.send(line);
    }
    until("no option", || mode() == Some(EMPTY.into())).await;
}

/// The last state of an entity that the actor sent.
fn entity_state(events: &Mutex<Vec<DeviceEvent>>, kind: EntityKind, attr: &str) -> Option<Value> {
    let events = events.lock().expect("lock");
    events.iter().rev().find_map(|event| match event {
        DeviceEvent::Changes { changes, .. } => changes
            .iter()
            .find(|(k, _)| *k == kind)
            .and_then(|(_, attrs)| attrs.get(attr).cloned()),
        _ => None,
    })
}

// A receiver with Dirac Live and without an Audyssey calibration answers the Audyssey values
// blank over HTTP. The values that telnet gave must stay.
#[actix::test]
async fn audyssey_values_stay_known_after_a_blank_http_answer() {
    let http = Fake::start(true).await;
    let telnet = FakeTelnet::start(answers_all).await;
    let (http_port, telnet_port) = (http.port(), telnet.port);
    let setup: TestBuilder = Rc::new(move |_, builder| {
        test_builder(http_port, telnet_port, builder).probes(&[(ReceiverType::AvrX2016, http_port)])
    });
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    let events = Arc::new(Mutex::new(Vec::new()));
    let collector = Collector(events.clone()).start();
    // No second query during the test.
    let actor = DenonActor::new("SERIAL0000001".into(), cfg(), collector.recipient())
        .with_retry_delay(Duration::from_secs(60))
        .start();
    actor.send(Connect).await.expect("connect");
    until("the extra values", || telnet.count("PV?") >= 1).await;
    let kind = EntityKind::Switch(SwitchKind::DynamicEq);
    until("the dynamic EQ from telnet", || {
        entity_state(&events, kind, "state") == Some(Value::from("OFF"))
    })
    .await;
    // The fake answers over HTTP after the telnet answers.
    until("the blank HTTP answer", || http.audyssey_answers() >= 1).await;
    // Time for a change from the blank answer that must not come.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        Some(Value::from("OFF")),
        entity_state(&events, kind, "state")
    );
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
async fn the_connect_adds_the_receiver_kind_to_the_configuration() {
    let rig = rig(answers_all, QUICK).await;
    let reported = || {
        rig.events.lock().expect("lock").iter().any(|event| {
            matches!(event, DeviceEvent::Config { cfg, .. }
                if cfg.receiver_type == Some(config_store::ReceiverGeneration::AvrX)
                    && cfg.update_method == Some(config_store::HttpReadMethod::AppCommand))
        })
    };
    until("the receiver kind", reported).await;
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

/// Wait until the command lock is free. A disconnect wait that waits for the lock gets it first,
/// so it has ended then.
async fn until_lock_free(rig: &Rig) {
    until_async("the free command lock", || lock_free(rig), |free| *free).await;
}

/// Wait until the command lock is held. A command that waits for the connect holds it.
async fn until_lock_held(rig: &Rig) {
    until_async("the held command lock", || lock_free(rig), |free| !*free).await;
}

/// Whether the command lock is free.
async fn lock_free(rig: &Rig) -> bool {
    rig.actor.send(CommandLockFree).await.expect("send")
}

/// A setup change that needs a new connection, in the wait of a disconnect. A command holds the
/// lock for 1.5 s.
async fn setup_change_during_the_disconnect_wait() -> (Rig, usize) {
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

#[actix::test]
async fn http_mode_reads_audyssey_and_the_signal() {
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
    until("the first poll", || http.app_commands() >= 2).await;
    let before = http.audyssey_reads();
    until("two more reads of Audyssey", || {
        http.audyssey_reads() >= before + 2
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
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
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

/// Pass a connection on to the port `target`.
async fn forward(mut socket: tokio::net::TcpStream, target: u16) {
    if let Ok(mut fake) = tokio::net::TcpStream::connect(("127.0.0.1", target)).await {
        let _ = tokio::io::copy_bidirectional(&mut socket, &mut fake).await;
    }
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

/// An actor for this configuration that is connected to a fake receiver whose telnet port does
/// not answer. The search finds no receiver.
async fn connect_http_only(
    cfg: DeviceConfig,
) -> (Addr<DenonActor>, Arc<Mutex<Vec<DeviceEvent>>>, Fake) {
    let http = Fake::start(true).await;
    let http_port = http.port();
    let setup: TestBuilder = Rc::new(move |_, builder| test_builder(http_port, 1, builder));
    connect_http_only_to(http, setup, cfg).await
}

async fn connect_http_only_to(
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

#[actix::test]
async fn the_connect_adds_the_mac_address_to_a_configuration_with_a_serial_number() {
    // A configuration of the Python integration: the serial number is the id.
    let cfg = DeviceConfig {
        id: FAKE_SERIAL.into(),
        mac: None,
        ..cfg()
    };
    let (_actor, events, _http) = connect_http_only(cfg).await;
    let added = || {
        events.lock().expect("lock").iter().any(|event| {
            matches!(event, DeviceEvent::Config { cfg, .. }
                if cfg.id == FAKE_SERIAL
                    && cfg.id_kind == config_store::IdKind::Serial
                    && cfg.mac.as_deref() == Some(FAKE_MAC)
                    && cfg.serial.as_deref() == Some(FAKE_SERIAL))
        })
    };
    until("the MAC address", added).await;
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

/// The entities of the event that the actor sent right after its first status `end`. `None`
/// until that event came. `Err` with the event if it is not a change with the state of each of
/// its entities.
fn states_after(
    events: &Mutex<Vec<DeviceEvent>>,
    end: DeviceStatus,
) -> Option<Result<Vec<EntityKind>, String>> {
    let events = events.lock().expect("lock");
    let at = events
        .iter()
        .position(|event| matches!(event, DeviceEvent::Status { status, .. } if *status == end))?;
    Some(match events.get(at + 1)? {
        DeviceEvent::Changes { changes, .. }
            if changes.iter().all(|(_, attrs)| attrs.contains_key("state")) =>
        {
            Ok(changes.iter().map(|(kind, _)| *kind).collect())
        }
        other => Err(format!("{other:?}")),
    })
}

/// The controller answers a held `get_entity_states` request with the first change after the
/// end status of a connect. This change must have all entities.
fn assert_all_entities(kinds: &[EntityKind]) {
    assert_eq!(Some(&EntityKind::MediaPlayer), kinds.first());
    assert!(kinds.contains(&EntityKind::Remote), "{kinds:?}");
    let others = |kind: &&EntityKind| !matches!(kind, EntityKind::MediaPlayer | EntityKind::Remote);
    assert!(kinds.iter().filter(others).count() > 1, "{kinds:?}");
}

#[actix::test]
async fn all_states_come_right_after_the_status_of_a_connection() {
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
async fn the_comm_api_version_is_saved() {
    let rig = rig(answers_all, QUICK).await;
    let saved = || {
        rig.events.lock().expect("lock").iter().any(|event| {
            matches!(event, DeviceEvent::Config { cfg, .. }
                if cfg.comm_api_version == CommApiVersion::parse("0301"))
        })
    };
    until("the version saved", saved).await;
}

#[actix::test]
async fn the_form_of_the_tuner_presets_is_saved() {
    let rig = rig(answers_all, QUICK).await;
    after_the_extra_values(&rig).await;
    rig.telnet.send("TPANA1");
    let saved = || {
        rig.events.lock().expect("lock").iter().any(|event| {
            matches!(event, DeviceEvent::Config { cfg, .. } if cfg.tuner_presets_lettered == Some(true))
        })
    };
    until("the form saved", saved).await;
}

#[actix::test]
async fn a_higher_reported_quick_select_is_saved() {
    let rig = rig(answers_all, QUICK).await;
    after_the_extra_values(&rig).await;
    rig.telnet.send("SSQS6QSN Party");
    let saved = || {
        rig.events.lock().expect("lock").iter().any(|event| {
            matches!(event, DeviceEvent::Config { cfg, .. }
                if cfg.info().is_some_and(|info| info.reported_quick_selects == 6))
        })
    };
    until("the quick selects saved", saved).await;
    // A name of a lower slot does not save again: the next configuration has the form of the
    // tuner presets, which comes after the name.
    let before = configs(&rig.events).len();
    rig.telnet.send("SSQS2QSN Movie");
    rig.telnet.send("TPANA1");
    let form = || {
        rig.events.lock().expect("lock").iter().any(|event| {
            matches!(event, DeviceEvent::Config { cfg, .. } if cfg.tuner_presets_lettered == Some(true))
        })
    };
    until("the form saved", form).await;
    let events = rig.events.lock().expect("lock");
    let after = events
        .iter()
        .filter_map(|event| match event {
            DeviceEvent::Config { cfg, .. } => Some(cfg.tuner_presets_lettered),
            _ => None,
        })
        .skip(before);
    for lettered in after {
        assert_eq!(Some(true), lettered);
    }
}

#[actix::test]
async fn a_higher_reported_quick_select_keeps_the_missing_sources() {
    let info = fake_info().await;
    let missing = denon_marantz::MissingSources {
        tone_control: true,
        ..denon_marantz::MissingSources::default()
    };
    let rig = rig_with(
        |port| DeviceConfig {
            missing,
            ..probed_cfg(&info, port, "1.0", "1.0")
        },
        answers_all,
        QUICK,
    )
    .await;
    after_the_extra_values(&rig).await;
    rig.telnet.send("SSQS6QSN Party");
    until("the quick selects saved", || {
        configs(&rig.events)
            .iter()
            .any(|c| c.info().is_some_and(|i| i.reported_quick_selects == 6))
    })
    .await;
    let sent = configs(&rig.events);
    assert!(
        sent.iter().all(|c| c.missing.tone_control),
        "{:?}",
        sent.iter().map(|c| c.missing).collect::<Vec<_>>()
    );
}

#[actix::test]
async fn receiver_values_with_only_a_higher_quick_select_keep_the_missing_sources() {
    let info = fake_info().await;
    let missing = denon_marantz::MissingSources {
        tone_control: true,
        ..denon_marantz::MissingSources::default()
    };
    let rig = rig_with(
        |port| DeviceConfig {
            missing,
            ..probed_cfg(&info, port, "1.0", "1.0")
        },
        answers_all,
        QUICK,
    )
    .await;
    after_the_extra_values(&rig).await;
    until("the stored values", || stored_info(&rig.events).is_some()).await;
    let mut higher = stored_info(&rig.events).expect("info");
    assert_eq!(0, higher.reported_quick_selects);
    higher.reported_quick_selects = 6;
    rig.actor
        .send(TakeReceiverInfo(higher))
        .await
        .expect("send");
    until("the quick selects saved", || {
        configs(&rig.events)
            .iter()
            .any(|c| c.info().is_some_and(|i| i.reported_quick_selects == 6))
    })
    .await;
    let sent = configs(&rig.events);
    assert!(
        sent.iter().all(|c| c.missing.tone_control),
        "{:?}",
        sent.iter().map(|c| c.missing).collect::<Vec<_>>()
    );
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

/// The receiver values that the actor stored last.
fn stored_info(events: &Mutex<Vec<DeviceEvent>>) -> Option<Info> {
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
async fn fake_info() -> Info {
    let rig = rig(answers_all, QUICK).await;
    until("the stored values", || stored_info(&rig.events).is_some()).await;
    stored_info(&rig.events).expect("info")
}

#[actix::test]
async fn the_sound_mode_category_sensor_needs_the_receiver_to_list_it() {
    use crate::entities::sensor;
    use denon_marantz::{DeviceFeature, DeviceFeatures};
    let info = fake_info().await;
    let with = |features| {
        let mut info = info.clone();
        info.features = features;
        cfg().with_info(info)
    };
    let kind = SensorKind::SoundModeCategory;
    let listed = DeviceFeatures::default().with(DeviceFeature::SoundModeGenre);
    assert!(sensor::available(&with(Some(listed)), kind));
    assert!(!sensor::available(
        &with(Some(DeviceFeatures::default())),
        kind
    ));
    // A receiver without a feature list may have it.
    assert!(sensor::available(&with(None), kind));
    let http_only = DeviceConfig {
        use_telnet: false,
        ..with(Some(listed))
    };
    assert!(!sensor::available(&http_only, kind));
}

#[actix::test]
async fn a_connect_stores_the_receiver_values_and_the_next_one_uses_them() {
    let rig = rig(answers_all, QUICK).await;
    until("the stored values", || stored_info(&rig.events).is_some()).await;
    let reads = rig.http.description_reads();
    assert!(reads >= 1);
    let stored = rig
        .events
        .lock()
        .expect("lock")
        .iter()
        .rev()
        .find_map(|event| match event {
            DeviceEvent::Config { cfg, .. } if cfg.info().is_some() => Some(cfg.clone()),
            _ => None,
        });
    let stored = stored.expect("config");
    let text = serde_json::to_string(&stored).expect("json");
    assert_eq!(stored, serde_json::from_str(&text).expect("read"));
    // A failed connect before can have sent this status already.
    let before = status_count(&rig.events, DeviceStatus::Disconnected);
    rig.actor.send(Disconnect).await.expect("disconnect");
    until("the disconnect", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > before
    })
    .await;
    let connected = status_count(&rig.events, DeviceStatus::Connected);
    rig.actor.send(Connect).await.expect("connect");
    until("the new connection", || {
        status_count(&rig.events, DeviceStatus::Connected) > connected
    })
    .await;
    assert_eq!(reads, rig.http.description_reads());
}

#[actix::test]
async fn changed_receiver_values_are_stored_without_a_new_connect() {
    let mut info = fake_info().await;
    let name = info.friendly_name.clone();
    info.friendly_name = "Old name".into();
    let cfg = |port| cfg().with_info(on_port(info, port));
    let rig = rig_with(cfg, answers_all, QUICK).await;
    until("the new values", || {
        stored_info(&rig.events).is_some_and(|i| i.friendly_name == name)
    })
    .await;
    assert_eq!(0, rig.http.description_reads());
    assert_eq!(1, status_count(&rig.events, DeviceStatus::Connected));
}

#[actix::test]
async fn changed_receiver_values_are_stored_before_the_start_ends() {
    let mut info = fake_info().await;
    let name = info.friendly_name.clone();
    info.friendly_name = "Old name".into();
    let cfg = |port| cfg().with_info(on_port(info, port));
    let rig = rig_with(cfg, answers_all, QUICK).await;
    until("the new values", || {
        stored_info(&rig.events).is_some_and(|i| i.friendly_name == name)
    })
    .await;
    // The start reads the signal after the check. The fake answers that read late.
    assert_eq!(0, rig.http.audyssey_answers());
}

#[actix::test]
async fn changed_receiver_values_of_a_connect_before_a_new_configuration_are_not_used() {
    let mut info = fake_info().await;
    info.friendly_name = "Old name".into();
    let http = Fake::start(true).await;
    let stored = DeviceConfig {
        missing: denon_marantz::MissingSources {
            web_pages: WebPages::of(VIDEO_PAGE),
            ..denon_marantz::MissingSources::default()
        },
        ..cfg()
    }
    .with_info(on_port(info, http.port()));
    let first = stored.clone();
    let rig = rig_on(http, move |_| first, answers_all, QUICK).await;
    // A new name does not connect again. The connect that runs has the old version.
    let renamed = DeviceConfig {
        name: "New name".into(),
        ..stored
    };
    rig.actor.send(UpdateConfig(renamed)).await.expect("update");
    until("connected", || {
        status_count(&rig.events, DeviceStatus::Connected) >= 1
    })
    .await;
    // The start reads the signal after the check of the stored values.
    until("the signal read", || rig.http.audyssey_reads() >= 1).await;
    // Time for a connect that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(1, status_count(&rig.events, DeviceStatus::Connected));
    let saved = configs(&rig.events);
    assert!(
        saved
            .iter()
            .all(|c| c.missing.web_pages.contains(VIDEO_PAGE)
                && c.info().is_some_and(|i| i.friendly_name == "Old name")),
        "{saved:?}"
    );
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

/// A free port. It refuses connections until `open` passes them to `target`. The socket is bound
/// but does not listen: no other test can take the port meanwhile.
fn closed_port() -> (tokio::net::TcpSocket, u16) {
    let socket = tokio::net::TcpSocket::new_v4().expect("socket");
    socket
        .bind((std::net::Ipv4Addr::LOCALHOST, 0).into())
        .expect("bind");
    let port = socket.local_addr().expect("address").port();
    (socket, port)
}

/// Pass the connections to the port of `socket` on to `target`.
fn open(socket: tokio::net::TcpSocket, target: u16) {
    let listener = socket.listen(16).expect("listen");
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(forward(socket, target));
        }
    });
}

/// `info` with the HTTP port `port`.
fn on_port(mut info: Info, port: u16) -> Info {
    info.port = port;
    info
}

/// A receiver whose HTTP port is `port`. The connect sends no request. A connection that cannot
/// be built is tried again for `retry`.
async fn avr_on(fake: &Fake, port: u16, retry: Duration) -> denon_marantz::Avr {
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

#[actix::test]
async fn changed_values_update_the_receiver_kind_without_a_new_connect() {
    let info = fake_info().await;
    let count = info.quick_select_count;
    let cfg = |port| {
        let mut info = on_port(info, port);
        info.quick_select_count = Some(99);
        cfg().with_info(info)
    };
    let rig = rig_with(cfg, answers_all, QUICK).await;
    let updated = || {
        rig.events.lock().expect("lock").iter().any(|event| {
            matches!(event, DeviceEvent::Config { cfg, .. }
                if cfg.info().is_some_and(|i| i.quick_select_count == count))
        })
    };
    until("the new receiver kind", updated).await;
    assert_eq!(1, status_count(&rig.events, DeviceStatus::Connected));
}

#[actix::test]
async fn only_a_new_type_port_or_update_method_connects_again() {
    let info = fake_info().await;
    let mut renamed = info.clone();
    renamed.friendly_name = "Other name".into();
    assert!(!read_differently(&info, &renamed));
    let mut changed = [on_port(info.clone(), 1), info.clone(), info.clone()];
    changed[1].receiver_type = ReceiverType::AvrX2016;
    changed[2].update_method = UpdateMethod::StatusPages;
    for new in &changed {
        assert!(read_differently(&info, new), "{new:?}");
    }
}

const VIDEO_PAGE: &str = denon_marantz::proto::VIDEO_SIGNAL_PATH;
const CHANNELS_PAGE: &str = denon_marantz::proto::AUDIO_CHANNELS_PATH;
/// The page that the library asks on each port to find the web interface.
const PORT_PAGE: &str = denon_marantz::proto::SettingsGroup::General.path();

/// An actor in HTTP mode with the default signal time, connected to a fake receiver with the web
/// interface `web`. The HTTP poll and the signal timer run every 100 ms.
async fn http_actor_with_web(
    cfg: DeviceConfig,
    web: &FakeWeb,
) -> (Addr<DenonActor>, Arc<Mutex<Vec<DeviceEvent>>>, Fake) {
    http_actor_with_timeout(cfg, web, quick_http().request_timeout).await
}

/// As [`http_actor_with_web`], with the request timeout `timeout` for HTTP and the web
/// interface.
async fn http_actor_with_timeout(
    cfg: DeviceConfig,
    web: &FakeWeb,
    timeout: Duration,
) -> (Addr<DenonActor>, Arc<Mutex<Vec<DeviceEvent>>>, Fake) {
    http_actor_with_signal(cfg, web, timeout, None).await
}

/// As [`http_actor_with_timeout`], with the signal time `signal_poll_secs`. The signal timer
/// runs every 100 ms.
async fn http_actor_with_signal(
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
async fn http_actor_with_poll(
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
fn configs(events: &Mutex<Vec<DeviceEvent>>) -> Vec<DeviceConfig> {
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

fn pages_missing(cfg: &DeviceConfig) -> bool {
    cfg.missing.web_pages.contains(VIDEO_PAGE) && cfg.missing.web_pages.contains(CHANNELS_PAGE)
}

/// Connect until the actor saved the missing pages. Gives the saved configuration.
async fn learn_missing_pages(
    web: &FakeWeb,
) -> (
    Addr<DenonActor>,
    Arc<Mutex<Vec<DeviceEvent>>>,
    Fake,
    DeviceConfig,
) {
    let (actor, events, http) = http_actor_with_web(cfg(), web).await;
    until("the missing pages", || {
        configs(&events).iter().any(pages_missing)
    })
    .await;
    let saved = configs(&events)
        .into_iter()
        .find(pages_missing)
        .expect("saved");
    (actor, events, http, saved)
}

#[actix::test]
async fn the_web_interface_port_is_saved() {
    let web = FakeWeb::start(404).await;
    let port = web.port();
    let saved_port = |events: &Mutex<Vec<DeviceEvent>>| {
        configs(events)
            .into_iter()
            .find(|c| c.info().is_some_and(|i| i.web_interface_port == Some(port)))
    };
    let (actor, events, _http) = http_actor_with_web(cfg(), &web).await;
    until("the saved port", || saved_port(&events).is_some()).await;
    actor.send(Disconnect).await.expect("disconnect");
    // Stored values without the port: the start finds the same values, and the read of the web
    // interface gives the port.
    let mut info = saved_port(&events)
        .and_then(|c| c.info().cloned())
        .expect("info");
    info.web_interface_port = None;
    let (_actor, events, _http) = http_actor_with_web(cfg().with_info(info), &web).await;
    until("the saved port", || saved_port(&events).is_some()).await;
}

#[actix::test]
async fn a_stored_web_interface_port_that_does_not_answer_is_looked_up_again() {
    let web = FakeWeb::start(404).await;
    let port = web.port();
    let has_port = |c: &DeviceConfig, p| c.info().is_some_and(|i| i.web_interface_port == p);
    let (actor, events, _http) = http_actor_with_web(cfg(), &web).await;
    until("the saved port", || {
        configs(&events).iter().any(|c| has_port(c, Some(port)))
    })
    .await;
    actor.send(Disconnect).await.expect("disconnect");
    let mut info = configs(&events)
        .into_iter()
        .rev()
        .find_map(|c| c.info().cloned())
        .expect("info");
    // A port that refuses the connection.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    info.web_interface_port = Some(closed.local_addr().expect("address").port());
    drop(closed);
    WEB_CONFIG.set(Some(refused_web_http()));
    let (_actor, events, _http) = http_actor_with_web(cfg().with_info(info), &web).await;
    // The port is removed, and the next connect finds the port of the web interface.
    until("the found port after the removed one", || {
        let configs = configs(&events);
        configs
            .iter()
            .position(|c| has_port(c, None))
            .is_some_and(|at| configs[at..].iter().any(|c| has_port(c, Some(port))))
    })
    .await;
    assert_eq!(2, status_count(&events, DeviceStatus::Connected));
}

#[actix::test]
async fn a_stored_web_interface_port_that_does_not_answer_is_looked_up_again_with_telnet() {
    let mut info = fake_info().await;
    // A port that refuses the connection.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let closed_port = closed.local_addr().expect("address").port();
    drop(closed);
    info.web_interface_port = Some(closed_port);
    WEB_CONFIG.set(Some(refused_web_http()));
    let rig = rig_with(|_| cfg().with_info(info), answers_all, QUICK).await;
    let port = |c: &DeviceConfig| c.info().and_then(|i| i.web_interface_port);
    until("the found port after the removed one", || {
        let configs = configs(&rig.events);
        configs
            .iter()
            .position(|c| port(c).is_none())
            .is_some_and(|at| {
                configs[at..]
                    .iter()
                    .any(|c| port(c).is_some_and(|p| p != closed_port))
            })
    })
    .await;
}

#[actix::test]
async fn a_receiver_without_web_interface_connects_again_only_once() {
    // The stored port is also the port that the library looks at.
    let web = FakeWeb::closed();
    let mut info = fake_info().await;
    info.web_interface_port = Some(web.port());
    WEB_CONFIG.set(Some(refused_web_http()));
    let (_actor, events, _http) = http_actor_with_web(cfg().with_info(info), &web).await;
    let port = |c: &DeviceConfig| c.info().and_then(|i| i.web_interface_port);
    until("the removed port", || {
        configs(&events).iter().any(|c| port(c).is_none())
    })
    .await;
    until("the second connect", || {
        2 == status_count(&events, DeviceStatus::Connected)
    })
    .await;
    // Time for a third connect that must not come. Windows reports the refused connection late.
    let wait = if cfg!(windows) { 3000 } else { 500 };
    tokio::time::sleep(Duration::from_millis(wait)).await;
    assert_eq!(2, status_count(&events, DeviceStatus::Connected));
    // The second connect looked for the port: one more such connect marks the web interface as
    // missing.
    until("the refused mark", || {
        configs(&events)
            .last()
            .is_some_and(|c| c.missing.web_interface_refused)
    })
    .await;
    let last = configs(&events).pop().expect("saved");
    assert_eq!(None, port(&last));
    assert!(!last.missing.web_interface);
}

/// Stored values without a web interface port, and the mark of a refused probe.
async fn refused_before() -> DeviceConfig {
    let mut info = fake_info().await;
    info.web_interface_port = None;
    let mut cfg = cfg().with_info(info);
    cfg.missing.web_interface_refused = true;
    cfg
}

#[actix::test]
async fn a_web_interface_that_refuses_on_two_connects_is_stored_as_missing() {
    let web = FakeWeb::closed();
    // The stored mark stands for the first connect.
    let cfg = refused_before().await;
    WEB_CONFIG.set(Some(refused_web_http()));
    let (_actor, events, _http) = http_actor_with_web(cfg, &web).await;
    until("the missing web interface", || {
        configs(&events).iter().any(|c| c.missing.web_interface)
    })
    .await;
    let last = configs(&events).pop().expect("saved");
    assert_eq!(WebPages::ALL, last.missing.all_web_pages());
    assert_eq!(1, status_count(&events, DeviceStatus::Connected));
}

#[actix::test]
async fn a_web_interface_that_answers_clears_the_refused_mark() {
    let web = FakeWeb::start(404).await;
    let cfg = refused_before().await;
    let (_actor, events, _http) = http_actor_with_web(cfg, &web).await;
    until("the cleared mark", || {
        configs(&events)
            .iter()
            .any(|c| !c.missing.web_interface_refused)
    })
    .await;
    assert!(configs(&events).iter().all(|c| !c.missing.web_interface));
}

#[test]
fn a_failed_page_counts_from_the_second_connect_until_it_is_cleared() {
    let video = WebPages::of(VIDEO_PAGE);
    let mut failed = FailedPages::default();
    failed.connected();
    assert_eq!(WebPages::EMPTY, failed.take(video));
    // The same connection does not count twice.
    assert_eq!(WebPages::EMPTY, failed.take(video));
    failed.connected();
    assert_eq!(WebPages::EMPTY, failed.take(WebPages::of(CHANNELS_PAGE)));
    assert_eq!(video, failed.take(video));
    failed.clear();
    assert_eq!(WebPages::EMPTY, failed.take(video));
    failed.connected();
    assert_eq!(video, failed.take(video));
}

#[actix::test]
async fn a_page_that_fails_is_stored_as_missing_on_the_second_connect() {
    let web = FakeWeb::start(500).await;
    let failed = |events: &Mutex<Vec<DeviceEvent>>| {
        configs(events)
            .iter()
            .any(|c| c.missing.web_pages_failed.contains(VIDEO_PAGE))
    };
    let (actor, events, http) = http_actor_with_web(cfg(), &web).await;
    until("both tries of the video page", || {
        web.requests(VIDEO_PAGE) >= 2
    })
    .await;
    // Each HTTP poll stores what the reads found.
    let reads = http.app_commands();
    until("two more HTTP polls", || http.app_commands() >= reads + 2).await;
    assert!(!failed(&events));
    actor.send(Disconnect).await.expect("disconnect");
    actor.send(Connect).await.expect("connect");
    until("the failed page", || failed(&events)).await;
}

#[actix::test]
async fn the_signal_timer_reads_the_video_page_in_http_mode() {
    // An empty page does not mark the page as missing, so each signal read reads it again.
    let web = FakeWeb::start(200).await;
    let (_actor, _events, _http) = http_actor_with_web(cfg(), &web).await;
    until("more reads of the video page", || {
        web.requests(VIDEO_PAGE) > 3
    })
    .await;
}

#[actix::test]
async fn the_signal_timer_does_not_read_over_http_while_telnet_is_open() {
    let (_actor, http, _telnet) = telnet_actor_with_signal_timer().await;
    until_start_signal_reads_end(&http).await;
    let reads = http.audyssey_reads();
    // Time for reads that must not come.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(reads, http.audyssey_reads());
}

/// Wait until the start of a telnet-mode actor sent its 2 `AppCommand0300` requests, one after
/// the other, and got the answers.
async fn until_start_signal_reads_end(http: &Fake) {
    until("no open AppCommand0300 request", || {
        let answers = http.audyssey_answers();
        answers >= 2 && answers == http.audyssey_reads()
    })
    .await;
}

/// A telnet-mode actor with the default signal time and the signal timer every 100 ms.
async fn telnet_actor_with_signal_timer() -> (Addr<DenonActor>, Fake, FakeTelnet) {
    let http = Fake::start(true).await;
    let telnet = FakeTelnet::start(answers_all).await;
    let (http_port, telnet_port) = (http.port(), telnet.port);
    let setup: TestBuilder =
        Rc::new(move |_, builder| test_builder(http_port, telnet_port, builder));
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    let collector = Collector(Arc::new(Mutex::new(Vec::new()))).start();
    let cfg = DeviceConfig {
        signal_poll_secs: None,
        ..cfg()
    };
    let actor = DenonActor::new("SERIAL0000001".into(), cfg, collector.recipient())
        .with_poll_interval(Duration::from_millis(100))
        .with_signal_interval(Duration::from_millis(100))
        .start();
    actor.send(Connect).await.expect("connect");
    until("the picture mode", || telnet.count("PV?") >= 1).await;
    (actor, http, telnet)
}

#[actix::test]
async fn the_signal_timer_reads_over_http_while_telnet_is_down() {
    let (_actor, http, telnet) = telnet_actor_with_signal_timer().await;
    until_start_signal_reads_end(&http).await;
    let reads = http.audyssey_reads();
    telnet.leave();
    until("signal reads over HTTP", || {
        http.audyssey_reads() >= reads + 2
    })
    .await;
}

#[actix::test]
async fn the_signal_timer_waits_for_a_state_read_after_telnet_drops() {
    let (_actor, http, telnet) = telnet_actor_with_signal_timer().await;
    until_start_signal_reads_end(&http).await;
    // The state reads time out after 500 ms. `http_ok` is still true from the connect.
    http.set_read_delay(Duration::from_secs(60));
    let reads = http.audyssey_reads();
    let polls = http.app_commands();
    telnet.leave();
    // The actor reads the state at once when telnet goes down.
    until("a read of the state", || http.app_commands() > polls).await;
    // The read fails after 500 ms. Then `http_ok` is false, which also blocks the signal reads,
    // so check before that.
    // Time for signal reads that must not come.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(reads, http.audyssey_reads());
}

#[actix::test]
async fn the_signal_timer_starts_half_a_poll_time_after_the_connect() {
    // A signal time of 0: each timer read is one `AppCommand0300` request.
    let web = FakeWeb::start(404).await;
    let (_actor, events, http) = http_actor_with_poll(
        cfg(),
        &web,
        quick_http().request_timeout,
        Some(0),
        Duration::from_secs(4),
    )
    .await;
    let connected = Instant::now();
    until("connected", || {
        status_count(&events, DeviceStatus::Connected) == 1
    })
    .await;
    // The start can read `AppCommand0300` too. The fake answers it after 400 ms.
    // Part of the time check: both sleeps, no timer read before 1.6 s.
    tokio::time::sleep(Duration::from_millis(800)).await;
    let reads = http.audyssey_reads();
    tokio::time::sleep(Duration::from_millis(1600).saturating_sub(connected.elapsed())).await;
    assert_eq!(reads, http.audyssey_reads(), "a timer read before 2 s");
    // The timer reads at about 2.1 s and 2.6 s; with a delay of a full poll time, at about 4.1 s
    // and 4.6 s.
    // Own limit: the reads must come before the reads of a full poll time.
    let end = Instant::now() + Duration::from_secs(2);
    while http.audyssey_reads() < reads + 2 {
        assert!(Instant::now() < end, "no timer reads");
        // Poll step: the wait checks its condition again after this time.
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Wait until no `AppCommand0300` request is open: on 2 checks 500 ms apart, the answers equal
/// the requests and the counts do not change. Returns the number of requests.
async fn until_no_open_signal_read(http: &Fake) -> usize {
    // (reads, answers, no change in 500 ms with all answered)
    let (reads, ..) = until_async(
        "no open AppCommand0300 request",
        || async {
            let (reads, answers) = (http.audyssey_reads(), http.audyssey_answers());
            // Part of the time check: time for a request that is on its way.
            tokio::time::sleep(Duration::from_millis(500)).await;
            let settled = answers == reads
                && http.audyssey_reads() == reads
                && http.audyssey_answers() == answers;
            (reads, answers, settled)
        },
        |&(.., settled)| settled,
    )
    .await;
    reads
}

#[actix::test]
async fn no_signal_read_after_a_disconnect_during_the_start_delay() {
    let web = FakeWeb::start(404).await;
    let (actor, events, http) = http_actor_with_poll(
        cfg(),
        &web,
        quick_http().request_timeout,
        Some(0),
        Duration::from_secs(4),
    )
    .await;
    until("connected", || {
        status_count(&events, DeviceStatus::Connected) == 1
    })
    .await;
    actor.send(Disconnect).await.expect("disconnect");
    // A read of the start ends 400 ms after its request.
    let reads = until_no_open_signal_read(&http).await;
    // The timer would start 2 s after the connect.
    // Time for reads that must not come.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(reads, http.audyssey_reads());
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
async fn http_mode_reads_no_signal_while_the_state_read_fails() {
    let web = FakeWeb::start(404).await;
    let (_actor, events, http) =
        http_actor_with_signal(cfg(), &web, Duration::from_secs(2), Some(0)).await;
    until("connected", || {
        status_count(&events, DeviceStatus::Connected) == 1
    })
    .await;
    let reads = http.audyssey_reads();
    until("signal reads", || http.audyssey_reads() >= reads + 2).await;
    // The state reads time out after 2 s. After 3 failed reads the receiver is searched again.
    http.set_read_delay(Duration::from_secs(10));
    until("unavailable", || {
        media_state(&events) == Some(Value::from("UNAVAILABLE"))
    })
    .await;
    // A running signal read ends 400 ms after its request.
    let reads = until_no_open_signal_read(&http).await;
    // Time for reads that must not come.
    tokio::time::sleep(Duration::from_millis(450)).await;
    assert_eq!(reads, http.audyssey_reads());
    assert_eq!(0, status_count(&events, DeviceStatus::Disconnected));
}

#[actix::test]
async fn a_signal_time_of_0_reads_only_appcommand0300_in_http_mode() {
    let web = FakeWeb::start(500).await;
    let (_actor, events, http) =
        http_actor_with_signal(cfg(), &web, quick_http().request_timeout, Some(0)).await;
    until("connected", || {
        status_count(&events, DeviceStatus::Connected) == 1
    })
    .await;
    let audyssey = http.audyssey_reads();
    until("more reads of AppCommand0300", || {
        http.audyssey_reads() >= audyssey + 3
    })
    .await;
    // Only the start reads the video page: once, and once more by the library retry.
    assert!(
        web.requests(VIDEO_PAGE) <= 2,
        "{}",
        web.requests(VIDEO_PAGE)
    );
}

#[actix::test]
async fn a_web_interface_that_does_not_answer_does_not_delay_the_http_poll() {
    // The start reads the video page twice. Later reads of it are signal reads and get no answer
    // until the test releases them. The state is read every 100 ms.
    let hold = Hold::held();
    let web = FakeWeb::start_held_after(200, hold.clone(), VIDEO_PAGE, 2).await;
    let (_actor, _events, http) =
        http_actor_with_timeout(cfg(), &web, Duration::from_secs(30)).await;
    hold.until_waiting().await;
    let (reads, pages) = (http.app_commands(), web.requests(VIDEO_PAGE));
    // The state is read while the same page request stays open.
    until("3 reads of the state", || http.app_commands() >= reads + 3).await;
    assert_eq!(pages, web.requests(VIDEO_PAGE));
    assert_eq!(1, hold.waiting());
    hold.release();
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

#[actix::test]
async fn missing_pages_are_saved_once_and_not_asked_after_a_reconnect() {
    let web = FakeWeb::start(404).await;
    let (actor, events, _http, saved) = learn_missing_pages(&web).await;
    // More polls and signal reads save nothing new. Both run every 100 ms.
    let before = configs(&events).len();
    // Time for saves that must not come.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let later = configs(&events);
    assert!(
        later[before..].iter().all(|c| c.missing == saved.missing),
        "{:?}",
        later[before..]
            .iter()
            .map(|c| c.missing)
            .collect::<Vec<_>>()
    );
    actor.send(Disconnect).await.expect("disconnect");

    // With the stored values and missing sources, the pages are not asked again.
    let web = FakeWeb::start(404).await;
    let (_actor, events, _http) = http_actor_with_web(saved, &web).await;
    until("connected", || {
        status_count(&events, DeviceStatus::Connected) == 1
    })
    .await;
    // Time for page requests that must not come.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        (0, 0),
        (web.requests(VIDEO_PAGE), web.requests(CHANNELS_PAGE))
    );
}

#[actix::test]
async fn new_receiver_values_clear_the_missing_sources() {
    // Missing sources without receiver values: the connect reads new values.
    let web = FakeWeb::start(404).await;
    let cfg = DeviceConfig {
        missing: denon_marantz::MissingSources {
            tone_control: true,
            web_pages: WebPages::of(VIDEO_PAGE),
            ..denon_marantz::MissingSources::default()
        },
        ..cfg()
    };
    let (_actor, events, _http) = http_actor_with_web(cfg, &web).await;
    until("the receiver values", || {
        configs(&events).iter().any(|c| c.info().is_some())
    })
    .await;
    let first = configs(&events)
        .into_iter()
        .find(|c| c.info().is_some())
        .expect("saved");
    assert!(!first.missing.tone_control, "{:?}", first.missing);
}

#[actix::test]
async fn a_new_setup_asks_the_missing_pages_again() {
    let web = FakeWeb::start(404).await;
    let (actor, events, _http, saved) = learn_missing_pages(&web).await;
    let connected = status_count(&events, DeviceStatus::Connected);
    let asked = web.requests(VIDEO_PAGE);
    // A new setup gives the configuration without missing sources.
    let setup = DeviceConfig {
        missing: denon_marantz::MissingSources::default(),
        ..saved
    };
    actor.send(UpdateConfig(setup)).await.expect("update");
    until("connected again", || {
        status_count(&events, DeviceStatus::Connected) > connected
    })
    .await;
    until("the video page asked again", || {
        web.requests(VIDEO_PAGE) > asked
    })
    .await;
}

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

#[actix::test]
async fn the_probe_finds_the_values_that_the_receiver_does_not_have() {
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
}

#[actix::test]
async fn the_probe_does_not_run_while_the_main_zone_is_off() {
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

#[actix::test]
async fn the_reads_of_a_connection_leave_out_what_its_probe_found_missing() {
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
}

#[actix::test]
async fn a_refresh_waits_for_the_end_of_a_probe_on_the_same_connection() {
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
}

#[actix::test]
async fn the_tries_of_a_probe_share_one_time_limit() {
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
}

/// The state of the probe of the actor.
async fn probe_status(rig: &Rig) -> ProbeStatus {
    rig.actor.send(GetProbeStatus).await.expect("send")
}

/// Wait until the answers of the start (or of the reads after a telnet reconnect) are in and no
/// probe runs.
async fn until_probe_idle(rig: &Rig) -> ProbeStatus {
    until_async(
        "the end of the probe",
        || probe_status(rig),
        |status| status.synced && !status.running,
    )
    .await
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

#[actix::test]
async fn a_probe_that_loses_telnet_is_made_again_after_the_reads_of_the_reconnect() {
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
}

#[actix::test]
async fn a_probe_that_loses_telnet_before_the_reads_of_the_reconnect_waits_for_them() {
    let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
    until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
    // Telnet still counts as up: no new probe before the reads of the reconnect.
    let hold = rig.http.reads();
    hold.hold();
    rig.actor.send(LoseProbe).await.expect("send");
    let status = probe_status(&rig).await;
    assert!(!status.running && !status.synced, "{status:?}");
    assert_eq!(1, status.started);
    rig.actor.send(RelinkSyncedNow).await.expect("send");
    let status = probe_status(&rig).await;
    assert!(status.running, "{status:?}");
    assert_eq!(2, status.started);
    hold.release();
}

#[actix::test]
async fn a_probe_that_loses_telnet_before_the_link_event_waits_for_the_reconnect() {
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
}

#[actix::test]
async fn a_probe_that_loses_telnet_without_a_link_event_starts_the_reads_of_the_reconnect() {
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
}

#[actix::test]
async fn a_probe_that_loses_telnet_after_the_reads_of_the_reconnect_starts_again_at_once() {
    let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
    until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
    // The reads of the reconnect are in before the probe ends.
    rig.actor.send(RelinkSyncedNow).await.expect("send");
    assert_eq!(1, probe_status(&rig).await.started);
    rig.actor.send(LoseProbe).await.expect("send");
    let status = probe_status(&rig).await;
    assert!(status.running && status.synced, "{status:?}");
    assert_eq!(2, status.started);
}

#[actix::test]
async fn a_setup_probe_that_loses_telnet_lets_the_next_probe_wait_for_the_reads_of_the_reconnect() {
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
}

#[actix::test]
async fn a_probe_that_is_not_complete_is_not_made_again_in_the_same_connection() {
    let (rig, _held) = held_probe_rig(Duration::from_millis(500)).await;
    until("the probe", || stored_probe(&rig.events).is_some()).await;
    assert!(!stored_probe(&rig.events).expect("probe").complete);
    // A telnet reconnect is the same connection of the actor.
    rig.telnet.close();
    until("a new telnet connection", || rig.telnet.connections() >= 2).await;
    let status = until_probe_idle(&rig).await;
    assert!(status.due && status.finished, "{status:?}");
    assert_eq!(1, status.started);
}

#[actix::test]
async fn a_setup_probe_ends_a_probe_of_the_actor() {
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
}

#[actix::test]
async fn the_probe_of_a_setup_that_is_gone_is_stored() {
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
    rig.actor.do_send(super::ProbeNow(reply));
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
}

#[actix::test]
async fn a_configuration_without_the_probe_of_the_actor_keeps_it() {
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
    rig.actor.send(UpdateConfig(changed)).await.expect("send");
    // Without the probe, one would be due.
    let status = probe_status(&rig).await;
    assert!(!status.due && !status.running, "{status:?}");
}

#[actix::test]
async fn an_option_change_keeps_the_result_of_a_running_probe() {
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
    rig.actor.send(UpdateConfig(changed)).await.expect("send");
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
}

#[actix::test]
async fn closing_the_connection_ends_the_probe_and_frees_the_reads() {
    use denon_marantz::Query;
    let (rig, held) = held_probe_rig(discovery::PROBE_LIMIT).await;
    until("the held answer", || held.load(Ordering::SeqCst) > 0).await;
    rig.actor.send(Disconnect).await.expect("disconnect");
    assert!(!probe_status(&rig).await.running);
    let connected = status_count(&rig.events, DeviceStatus::Connected);
    rig.actor.send(Connect).await.expect("connect");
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
}

#[actix::test]
async fn a_newer_probe_of_the_configuration_ends_the_wait_for_the_main_zone() {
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
    rig.actor.send(UpdateConfig(stored)).await.expect("send");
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
}

#[actix::test]
async fn a_setup_probe_waits_for_the_telnet_connection_of_the_actor() {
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
}

#[actix::test]
async fn a_probe_of_the_own_connection_of_the_setup_ends_a_running_probe_of_the_actor() {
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
    rig.actor.send(StoreProbe(probe)).await.expect("send");
    let status = probe_status(&rig).await;
    assert!(!status.due && !status.running, "{status:?}");
    assert_eq!(1, status.started);
    // The actor numbers the result and sends it to the controller.
    assert!(configs(&rig.events).len() > configs_before);
    assert_eq!(Some(1), stored_probe(&rig.events).map(|p| p.number));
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

#[actix::test]
async fn values_that_a_probe_found_missing_are_not_asked_again_in_the_connection() {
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
}

#[actix::test]
async fn a_stored_probe_without_the_heos_version_gets_it_without_a_probe() {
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
        stored_probe(&rig.events).is_some_and(|p| p.firmware.heos.as_deref() == Some(HEOS_VERSION))
    })
    .await;
    let status = until_probe_idle(&rig).await;
    assert!(!status.due, "{status:?}");
    assert_eq!(0, status.started);
    assert_eq!(0, rig.telnet.count("VSVST ?"));
}

#[actix::test]
async fn a_stored_probe_and_its_heos_version_go_out_in_one_configuration() {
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
        stored_probe(&rig.events).is_some_and(|p| p.firmware.heos.as_deref() == Some(HEOS_VERSION))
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
    rig.actor.send(StoreProbe(probe)).await.expect("send");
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
}

#[actix::test]
async fn the_connection_of_a_probe_adds_the_heos_version_later() {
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
        stored_probe(&rig.events).is_some_and(|p| p.firmware.heos.as_deref() == Some(HEOS_VERSION))
    })
    .await;
    let added = stored_probe(&rig.events).expect("probe");
    assert_eq!(probe.number + 1, added.number);
    let status = until_probe_idle(&rig).await;
    assert!(!status.due, "{status:?}");
    assert_eq!(1, status.started);
}

#[actix::test]
async fn a_probe_of_the_setup_gets_the_heos_version_of_the_connection() {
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
    rig.actor.send(StoreProbe(probe)).await.expect("send");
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
}

#[actix::test]
async fn a_probe_of_the_setup_first_in_a_connection_ends_the_probes_of_the_actor_in_it() {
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
    rig.actor.send(StoreProbe(probe)).await.expect("send");
    rig.http.audyssey().release();
    heos.players().release();
    // HEOS is ready: its version goes to the stored probe, without a probe.
    until("the HEOS version", || {
        stored_probe(&rig.events).is_some_and(|p| p.firmware.heos.as_deref() == Some(HEOS_VERSION))
    })
    .await;
    let status = until_probe_idle(&rig).await;
    assert!(!status.due, "{status:?}");
    assert_eq!(0, status.started);
}

#[actix::test]
async fn a_probe_stored_during_the_connect_goes_to_the_new_connection() {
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
    rig.actor.send(StoreProbe(probe)).await.expect("send");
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
}

#[actix::test]
async fn a_setup_probe_during_the_wait_of_a_disconnect_gets_no_link() {
    let rig = rig(without_stretch_and_level, QUICK).await;
    until_probe_idle(&rig).await;
    rig.actor
        .send(HoldCommandLock(Duration::from_secs(4)))
        .await
        .expect("hold");
    rig.actor.send(Disconnect).await.expect("disconnect");
    // The connection stays during the wait, but it is not wanted: the ask waits for its end.
    let answer = setup_probe(&rig).await;
    assert!(
        matches!(answer, super::ProbeAnswer::NoLink),
        "{:?}",
        probed(answer)
    );
    assert_eq!(0, probe_status(&rig).await.started);
}

#[actix::test]
async fn a_connect_during_the_wait_of_a_disconnect_starts_a_waiting_setup_probe() {
    let rig = rig(without_stretch_and_level, QUICK).await;
    until_probe_idle(&rig).await;
    rig.actor
        .send(HoldCommandLock(Duration::from_secs(4)))
        .await
        .expect("hold");
    rig.actor.send(Disconnect).await.expect("disconnect");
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
        rig.actor.send(Connect).await.expect("connect");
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
}

#[actix::test]
async fn another_heos_version_probes_the_receiver_again() {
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

/// A configuration with the values of the fake receiver at `port`, firmware `now`, and a probe
/// of firmware `then`.
fn probed_cfg(info: &Info, port: u16, now: &str, then: &str) -> DeviceConfig {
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

#[actix::test]
async fn a_firmware_change_probes_the_receiver_again() {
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
}

/// Answers of a receiver without the extended colorimetry.
fn without_colorimetry(line: &str) -> Vec<String> {
    match line {
        "ZM?" => vec!["ZMON".into()],
        "SSINFSIGECI ?" => Vec::new(),
        _ => answers_all(line),
    }
}

#[actix::test]
async fn a_stored_probe_with_an_open_signal_value_probes_the_receiver_again() {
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

#[actix::test]
async fn a_signal_value_that_the_receiver_does_not_answer_is_stored_as_absent() {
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
}

#[actix::test]
async fn an_older_configuration_keeps_the_stored_mark_of_the_connection() {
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
    rig.actor.send(UpdateConfig(changed)).await.expect("send");
    until_probe_idle(&rig).await;
    // The probe of the actor is the newer one: the connection keeps its mark.
    assert!(avr.info().absent.contains(eci));
}

#[actix::test]
async fn the_same_firmware_does_not_probe_again() {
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
}

#[actix::test]
async fn a_new_probe_waits_until_the_main_zone_is_on() {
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
}

#[actix::test]
async fn a_receiver_without_a_stored_probe_is_probed_once() {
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
    rig.actor.send(Disconnect).await.expect("disconnect");
    let connected = status_count(&rig.events, DeviceStatus::Connected);
    rig.actor.send(Connect).await.expect("connect");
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
}

#[actix::test]
async fn the_reads_of_a_telnet_reconnect_during_the_start_do_not_start_a_probe() {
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
}

#[actix::test]
async fn a_probe_waits_for_the_answers_of_the_start() {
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
}

#[actix::test]
async fn a_stored_probe_that_was_not_complete_is_made_again_at_the_connect() {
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
}

#[actix::test]
async fn the_setup_probe_of_a_configured_receiver_uses_the_connection_of_the_actor() {
    use denon_marantz::Query;
    let rig = rig(without_stretch_and_level, QUICK).await;
    let probe = probed(setup_probe(&rig).await).expect("probe");
    assert!(probe.absent.contains(Query::VerticalStretch));
    assert_eq!(1, rig.telnet.connections());
}

/// Ask the actor for a probe of the setup.
async fn setup_probe(rig: &Rig) -> super::ProbeAnswer {
    let (reply, answer) = tokio::sync::oneshot::channel();
    rig.actor.do_send(super::ProbeNow(reply));
    answer.await.expect("answer")
}

/// The result of a probe on the connection of the actor. Fails for
/// [`super::ProbeAnswer::NoLink`].
fn probed(answer: super::ProbeAnswer) -> Result<config_store::ProbeResult, denon_marantz::Error> {
    match answer {
        super::ProbeAnswer::Probed(result) => result,
        super::ProbeAnswer::NoLink => panic!("no connection of the actor"),
    }
}

#[actix::test]
async fn a_setup_ask_that_is_gone_before_its_probe_starts_is_dropped() {
    let rig = rig(without_stretch_and_level, QUICK).await;
    until_probe_idle(&rig).await;
    let started = probe_status(&rig).await.started;
    // Telnet is down: the asks wait. Then the state is read over HTTP.
    let reads = rig.http.app_commands();
    rig.telnet.refuse(true);
    rig.telnet.close();
    until("a read over HTTP", || rig.http.app_commands() > reads).await;
    let (stale, gone) = tokio::sync::oneshot::channel();
    rig.actor.do_send(super::ProbeNow(stale));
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
    rig.actor.do_send(super::ProbeNow(stale));
    drop(gone);
    rig.telnet.refuse(false);
    let status = until_probe_idle(&rig).await;
    assert!(!status.asked, "{status:?}");
    assert_eq!(started + 1, status.started);
}

#[actix::test]
async fn a_setup_probe_waits_for_the_answers_of_the_start() {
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
}

#[actix::test]
async fn a_setup_probe_waits_for_a_running_connect() {
    let http = Fake::start(true).await;
    let rig = rig_on_timeout(http, |_| cfg(), answers_all, QUICK, Duration::from_secs(8)).await;
    until("the stored values", || stored_info(&rig.events).is_some()).await;
    rig.actor.send(Disconnect).await.expect("disconnect");
    // The reads of the next connect wait.
    rig.http.reads().hold();
    let connected = status_count(&rig.events, DeviceStatus::Connected);
    rig.actor.send(Connect).await.expect("connect");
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
}

/// A rig whose connect failed: the actor waits for the next try. The reads wait at the hold of
/// the fake until the request timeout. A probe of the setup waits `wait` for the telnet
/// connection.
async fn failed_connect_rig(wait: Duration) -> Rig {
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

#[actix::test]
async fn a_setup_probe_waits_for_the_next_try_of_a_failed_connect() {
    let rig = failed_connect_rig(Duration::from_secs(15)).await;
    rig.http.reads().release();
    let probe = probed(setup_probe(&rig).await);
    assert!(probe.expect("probe").complete);
}

#[actix::test]
async fn a_setup_probe_that_waits_too_long_for_the_connection_is_not_connected() {
    let wait = Duration::from_millis(300);
    let rig = failed_connect_rig(wait).await;
    let start = Instant::now();
    let probe = probed(setup_probe(&rig).await);
    assert!(
        matches!(probe, Err(denon_marantz::Error::NotConnected)),
        "{probe:?}"
    );
    assert!(start.elapsed() >= wait, "{:?}", start.elapsed());
}

#[actix::test]
async fn a_setup_probe_gets_no_link_only_without_a_telnet_connection_of_the_actor() {
    let rig = rig(without_stretch_and_level, QUICK).await;
    until_probe_idle(&rig).await;
    rig.actor.send(Disconnect).await.expect("disconnect");
    assert!(matches!(
        setup_probe(&rig).await,
        super::ProbeAnswer::NoLink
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
        super::ProbeAnswer::NoLink
    ));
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

/// The connection state of the actor.
async fn wants(rig: &Rig) -> WantState {
    rig.actor.send(Wants).await.expect("send")
}

/// End `count` reads over HTTP as failed.
async fn fail_poll_reads(rig: &Rig, count: usize) {
    for _ in 0..count {
        rig.actor.send(FailPollRead).await.expect("send");
    }
}

/// Wait until the actor has taken the telnet link `up`.
async fn until_telnet(rig: &Rig, up: bool) {
    until_async("the telnet link", || wants(rig), |s| s.telnet_up == up).await;
}

/// The reads over HTTP that failed count only in a row while telnet is down. After 3 of them the
/// actor searches the receiver again, so a telnet connection between them starts the count again.
/// A close of the connection starts it again too.
#[actix::test]
async fn a_telnet_connection_starts_the_count_of_failed_reads_again() {
    // The timer starts no read, and a read that the actor starts gets no answer: only the test
    // ends reads.
    let rig = rig_of(
        Fake::start(true).await,
        |_| cfg(),
        answers_all,
        Duration::from_secs(60),
        |actor| actor.with_poll_interval(Duration::from_secs(3600)),
    )
    .await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    until_probe_idle(&rig).await;
    rig.http.reads().hold();
    rig.telnet.leave();
    until_telnet(&rig, false).await;
    fail_poll_reads(&rig, 2).await;
    assert_eq!(2, wants(&rig).await.poll_failures);
    let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
    let telnet = FakeTelnet::start_at(rig.telnet.port, answers_all).await;
    until_telnet(&rig, true).await;
    assert_eq!(0, wants(&rig).await.poll_failures, "telnet is back");
    // A read that ends after telnet came back is not counted.
    fail_poll_reads(&rig, 1).await;
    assert_eq!(0, wants(&rig).await.poll_failures, "a late read");
    telnet.leave();
    until_telnet(&rig, false).await;
    fail_poll_reads(&rig, 2).await;
    let state = wants(&rig).await;
    assert_eq!(2, state.poll_failures);
    assert_eq!(DeviceStatus::Connected, state.status);
    assert_eq!(
        disconnected,
        status_count(&rig.events, DeviceStatus::Disconnected),
        "the receiver was searched again"
    );
    rig.actor.send(Disconnect).await.expect("disconnect");
    until("the close", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
    })
    .await;
    assert_eq!(0, wants(&rig).await.poll_failures, "closed");
}
