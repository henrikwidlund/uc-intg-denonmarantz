// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of state reads, entity updates, HTTP poll and signal reads against a fake receiver.

use super::DenonActor;
use super::state::RELOAD_DELAY;
use super::tests::Event;
use super::tests::test_hooks::FailPollRead;
use super::tests::{
    ANSWER_QUIET, QUICK, Rig, VIDEO_PAGE, after_the_extra_values, answers_all, cfg, collector,
    dynamic_eq_queries_after_the_start, entity_state, fake_info, http_actor_with_poll,
    http_actor_with_signal, http_actor_with_timeout, http_actor_with_web,
    leaves_out_the_dynamic_eq, local, media_state, older_receiver, probe_status, rig, rig_of,
    rig_on, status_count, until_probe_idle, until_quiet, wants,
};
use super::tests::{TELNET_SETUP, changes_count, kinds_of};
use crate::config_store::DeviceConfig;
use crate::device::discovery::{TEST_BUILDER, TestBuilder};
use crate::device::{Command, DeviceAddr, DeviceMsg, DeviceStatus};
use crate::entities::sensor::EMPTY;
use crate::entities::speakers::FILTER_NOT_KNOWN;
use crate::entities::{EntityKind, SelectKind, SensorKind, SwitchKind};
use crate::errors::ServiceError;
use crate::test_support::{
    Fake, FakeTelnet, FakeWeb, Hold, quick_http, test_builder, until, until_async,
};
use denon_marantz::ReceiverType;
use serde_json::Value;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

#[tokio::test]
async fn the_actor_asks_for_the_groups_that_the_entities_need() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        // Device: the sleep timer, the monitor output. Sound: the reference level. Picture: the
        // mode.
        for query in ["SLP?", "VSMONI ?", "PSREFLEV ?", "PV?"] {
            until(query, || rig.telnet.count(query) >= 1).await;
        }
    })
    .await;
}

#[tokio::test]
async fn the_values_of_older_receivers_are_read_only_on_older_receivers() {
    local(async {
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
    })
    .await;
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

#[tokio::test]
async fn queries_of_features_that_the_receiver_does_not_list_are_not_sent() {
    local(async {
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
    })
    .await;
}

#[tokio::test]
async fn a_new_source_reads_only_the_digital_codec_again() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        after_the_extra_values(&rig).await;
        // The source of the start also reads the codec again, after a wait.
        let codec = stable_count(&rig, "DC?", RELOAD_DELAY + Duration::from_millis(300)).await;
        let monitor = rig.telnet.count("VSMONI ?");
        rig.telnet.send("SIGAME");
        // The read comes after a short wait, so that a burst of events is read once.
        until("the second read", || rig.telnet.count("DC?") > codec).await;
        assert_eq!(monitor, rig.telnet.count("VSMONI ?"));
    })
    .await;
}

#[tokio::test]
async fn a_new_speaker_preset_reads_the_dirac_slots_and_the_values_that_depend_on_it() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        after_the_extra_values(&rig).await;
        let (slots, level) = (rig.telnet.count("OPDLS ?"), rig.telnet.count("PSREFLEV ?"));
        let sleep = rig.telnet.count("SLP?");
        rig.telnet.send("SPPR 2");
        until("the slots", || rig.telnet.count("OPDLS ?") > slots).await;
        until("the level", || rig.telnet.count("PSREFLEV ?") > level).await;
        assert_eq!(sleep, rig.telnet.count("SLP?"));
    })
    .await;
}

#[tokio::test]
async fn a_filter_change_reads_the_values_that_it_blocks_but_not_the_slots() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        after_the_extra_values(&rig).await;
        let (slots, level) = (rig.telnet.count("OPDLS ?"), rig.telnet.count("PSREFLEV ?"));
        rig.telnet.send("PSDIRAC 2");
        until("the level", || rig.telnet.count("PSREFLEV ?") > level).await;
        assert_eq!(slots, rig.telnet.count("OPDLS ?"));
    })
    .await;
}

/// A receiver in standby can leave the query for the Dirac Live filter without an answer. The
/// commands of the speaker settings need the filter, so it is read again when the main zone goes
/// on. The fake receiver answers the query with a line without a filter: the state has none. The
/// power on comes after the start.
#[tokio::test]
async fn a_main_zone_power_on_reads_the_dirac_filter_again() {
    local(async {
        let dirac = Fake::start_with_dirac().await;
        let rig = rig_on(dirac, |_| cfg(), answers_all, QUICK).await;
        after_the_extra_values(&rig).await;
        until_probe_idle(&rig).await;
        for line in ["ZMOFF", "PWSTANDBY"] {
            rig.telnet.send(line);
        }
        let quiet = RELOAD_DELAY + Duration::from_millis(300);
        let asked = stable_count(&rig, "PSDIRAC ?", quiet).await;
        for line in ["PWON", "ZMON"] {
            rig.telnet.send(line);
        }
        until("the filter", || rig.telnet.count("PSDIRAC ?") > asked).await;
    })
    .await;
}

/// Wait until the Dirac filter select shows that no filter is selected: the state has the filter.
async fn filter_off_shown(rig: &Rig) {
    let select = EntityKind::Select(SelectKind::DiracFilter);
    until("the filter", || {
        entity_state(&rig.events, select, "current_option") == Some(Value::from("Off"))
    })
    .await;
}

/// A receiver with Dirac Live that answers the filter query with `PSDIRAC OFF`.
fn answers_filter_off(line: &str) -> Vec<String> {
    if line == "PSDIRAC ?" {
        vec!["PSDIRAC OFF".to_owned()]
    } else {
        answers_all(line)
    }
}

/// As `answers`, without an answer to the sleep timer query. The start waits for this answer.
fn without_sleep_timer(
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
) -> impl Fn(&str) -> Vec<String> + Send + Sync + 'static {
    move |line| {
        if line == "SLP?" {
            Vec::new()
        } else {
            answers(line)
        }
    }
}

/// A rig of a receiver with Dirac Live whose start does not end in the test: the receiver does
/// not answer the sleep timer query, and the start waits 8 s for the answer.
async fn rig_with_a_start_that_waits(
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
) -> Rig {
    // Own limit: the answer wait of the library, below its signal check time.
    TELNET_SETUP.set(Some(|config| {
        config.answer_quiet = Duration::from_secs(8);
        config.signal_check = Some(Duration::from_secs(9));
    }));
    let http = Fake::start_with_dirac().await;
    let timeout = quick_http().request_timeout;
    let answers = without_sleep_timer(answers);
    rig_of(http, |_| cfg(), answers, timeout, |actor| actor).await
}

/// During the start, the read after a main zone power on does not ask the filter that the state
/// has: the start of a connection waits for this read. The start waits for an answer that does
/// not come, so it has not ended when the read is sent. The power on comes after the reads that
/// the start has planned. The dynamic EQ line makes the read after it ask the reference level,
/// which tells that the read was sent.
#[tokio::test]
async fn a_main_zone_power_on_does_not_read_a_dirac_filter_that_is_known() {
    local(async {
        let rig = rig_with_a_start_that_waits(answers_filter_off).await;
        filter_off_shown(&rig).await;
        // The queries of the start and its planned reads are over: the next query for the
        // level is from the read after the lines below.
        let quiet = RELOAD_DELAY + Duration::from_millis(300);
        let level = stable_count(&rig, "PSREFLEV ?", quiet).await;
        let asked = rig.telnet.count("PSDIRAC ?");
        for line in ["ZMOFF", "PWSTANDBY", "PWON", "ZMON", "PSDYNEQ ON"] {
            rig.telnet.send(line);
        }
        until("the level", || rig.telnet.count("PSREFLEV ?") > level).await;
        // Time for a line that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(asked, rig.telnet.count("PSDIRAC ?"));
        assert!(!probe_status(&rig).await.synced, "the start has ended");
    })
    .await;
}

/// After the start, the read after a main zone power on asks the filter also when the state has
/// one and its mark is not set: the filter of the state is from before the standby.
#[tokio::test]
async fn a_main_zone_power_on_after_the_start_reads_a_dirac_filter_that_is_known() {
    local(async {
        let http = Fake::start_with_dirac().await;
        let rig = rig_on(http, |_| cfg(), answers_filter_off, QUICK).await;
        after_the_extra_values(&rig).await;
        until_probe_idle(&rig).await;
        filter_off_shown(&rig).await;
        for line in ["ZMOFF", "PWSTANDBY"] {
            rig.telnet.send(line);
        }
        let quiet = RELOAD_DELAY + Duration::from_millis(300);
        let asked = stable_count(&rig, "PSDIRAC ?", quiet).await;
        for line in ["PWON", "ZMON"] {
            rig.telnet.send(line);
        }
        until("the filter", || rig.telnet.count("PSDIRAC ?") > asked).await;
    })
    .await;
}

/// A receiver with Dirac Live and speaker preset 1. It answers the filter query with
/// `PSDIRAC OFF` while `answered` is set, and not at all after that.
fn answers_filter_while(
    answered: &Arc<AtomicBool>,
) -> impl Fn(&str) -> Vec<String> + Send + Sync + 'static {
    let answered = Arc::clone(answered);
    move |line| match line {
        "PSDIRAC ?" if answered.load(Ordering::Relaxed) => vec!["PSDIRAC OFF".to_owned()],
        "PSDIRAC ?" => Vec::new(),
        "SPPR ?" => vec!["SPPR 1".to_owned()],
        _ => answers_all(line),
    }
}

/// The simple command `FRONT_LEFT_UP` of the remote entity: it changes a speaker setting.
fn front_left_up() -> Command {
    let params = serde_json::json!({ "command": "FRONT_LEFT_UP" });
    Command::api(EntityKind::Remote, "send_cmd", params.as_object().cloned())
}

/// After the start, the read after a main zone power on asks the filter also when the state has
/// one and its mark is set: the power report plans the query itself, the mark does not decide.
/// The receiver reports a new speaker preset, which sets the mark, and does not answer the filter
/// query after it. A command that changes a speaker setting is refused before the power on: the
/// mark is set.
#[tokio::test]
async fn a_main_zone_power_on_reads_a_dirac_filter_that_can_be_old() {
    local(async {
        let answered = Arc::new(AtomicBool::new(true));
        let answers = answers_filter_while(&answered);
        let rig = rig_on(Fake::start_with_dirac().await, |_| cfg(), answers, QUICK).await;
        after_the_extra_values(&rig).await;
        until_probe_idle(&rig).await;
        filter_off_shown(&rig).await;
        let select = EntityKind::Select(SelectKind::SpeakerPreset);
        let preset_shown = async |preset: &str| {
            until("the speaker preset", || {
                entity_state(&rig.events, select, "current_option") == Some(Value::from(preset))
            })
            .await;
        };
        preset_shown("1").await;
        answered.store(false, Ordering::Relaxed);
        rig.telnet.send("SPPR 2");
        preset_shown("2").await;
        let answer = rig.actor.send(front_left_up()).await;
        assert_eq!(
            Err(ServiceError::Blocked(FILTER_NOT_KNOWN.into())),
            answer.expect("send")
        );
        for line in ["ZMOFF", "PWSTANDBY"] {
            rig.telnet.send(line);
        }
        // The reads after the preset and after the command are over, without an answer.
        let quiet = RELOAD_DELAY + Duration::from_millis(300);
        let asked = stable_count(&rig, "PSDIRAC ?", quiet).await;
        for line in ["PWON", "ZMON"] {
            rig.telnet.send(line);
        }
        until("the filter", || rig.telnet.count("PSDIRAC ?") > asked).await;
    })
    .await;
}

/// During the start, the read after a main zone power on asks the filter that the state does not
/// have. The receiver does not answer the filter query. The start waits 4 s for this answer, so
/// it has not ended when the filter is asked again.
#[tokio::test]
async fn a_main_zone_power_on_during_the_start_reads_a_dirac_filter_that_is_not_known() {
    local(async {
        let answers = |line: &str| match line {
            "PSDIRAC ?" => Vec::new(),
            _ => answers_all(line),
        };
        // Own limit: the answer wait of the library, below its signal check time.
        ANSWER_QUIET.set(Some(Duration::from_secs(4)));
        let http = Fake::start_with_dirac().await;
        let timeout = quick_http().request_timeout;
        let rig = rig_of(http, |_| cfg(), answers, timeout, |actor| actor).await;
        until("the filter query of the start", || {
            rig.telnet.count("PSDIRAC ?") >= 1
        })
        .await;
        let asked = rig.telnet.count("PSDIRAC ?");
        for line in ["ZMOFF", "PWSTANDBY", "PWON", "ZMON", "PSDYNEQ ON"] {
            rig.telnet.send(line);
        }
        until("the filter", || rig.telnet.count("PSDIRAC ?") > asked).await;
        assert!(!probe_status(&rig).await.synced, "the start has ended");
    })
    .await;
}

/// During the start, the read after a main zone power on asks the filter that the state has when
/// its mark is set. The receiver reports a second speaker preset, which sets the mark, and does
/// not answer the filter query after it. The start waits for an answer that does not come, so it
/// has not ended when the filter is asked again.
#[tokio::test]
async fn a_main_zone_power_on_during_the_start_reads_a_dirac_filter_that_can_be_old() {
    local(async {
        let answered = Arc::new(AtomicBool::new(true));
        let rig = rig_with_a_start_that_waits(answers_filter_while(&answered)).await;
        filter_off_shown(&rig).await;
        let select = EntityKind::Select(SelectKind::SpeakerPreset);
        let preset_shown = async |preset: &str| {
            until("the speaker preset", || {
                entity_state(&rig.events, select, "current_option") == Some(Value::from(preset))
            })
            .await;
        };
        preset_shown("1").await;
        answered.store(false, Ordering::Relaxed);
        let asked = rig.telnet.count("PSDIRAC ?");
        rig.telnet.send("SPPR 2");
        preset_shown("2").await;
        // The read after the preset asks the filter and gets no answer: the mark stays.
        until("the filter of the preset", || {
            rig.telnet.count("PSDIRAC ?") > asked
        })
        .await;
        let asked = rig.telnet.count("PSDIRAC ?");
        for line in ["ZMOFF", "PWSTANDBY", "PWON", "ZMON", "PSDYNEQ ON"] {
            rig.telnet.send(line);
        }
        until("the filter", || rig.telnet.count("PSDIRAC ?") > asked).await;
        assert!(!probe_status(&rig).await.synced, "the start has ended");
    })
    .await;
}

/// During the start, a main zone power on does not mark the filter of the state as old: a
/// command that changes a speaker setting is sent right after it. The start waits for an answer
/// that does not come, so it has not ended when the command is sent.
#[tokio::test]
async fn a_main_zone_power_on_during_the_start_does_not_hold_speaker_settings_back() {
    local(async {
        let rig = rig_with_a_start_that_waits(answers_filter_off).await;
        filter_off_shown(&rig).await;
        for (lines, state) in [(["ZMOFF", "PWSTANDBY"], "OFF"), (["PWON", "ZMON"], "ON")] {
            for line in lines {
                rig.telnet.send(line);
            }
            until(state, || media_state(&rig.events) == Some(state.into())).await;
        }
        let answer = rig.actor.send(front_left_up()).await;
        assert_eq!(Ok(()), answer.expect("send"));
        until("the level", || rig.telnet.count("CVFL UP") >= 1).await;
        assert!(!probe_status(&rig).await.synced, "the start has ended");
    })
    .await;
}

/// During the start, a power on command of the driver does not mark the filter of the state as
/// old either: a command that changes a speaker setting is sent right after it. The start waits
/// for an answer that does not come, so it has not ended when the commands are sent.
#[tokio::test]
async fn a_power_on_command_during_the_start_does_not_hold_speaker_settings_back() {
    local(async {
        let rig = rig_with_a_start_that_waits(answers_filter_off).await;
        filter_off_shown(&rig).await;
        for line in ["PWON", "ZMON"] {
            rig.telnet.send(line);
        }
        until("ON", || media_state(&rig.events) == Some("ON".into())).await;
        let sent = rig.telnet.count("ZMON");
        let on = Command::api(EntityKind::MediaPlayer, "on", None);
        assert_eq!(Ok(()), rig.actor.send(on).await.expect("send"));
        until("the power on", || rig.telnet.count("ZMON") > sent).await;
        let answer = rig.actor.send(front_left_up()).await;
        assert_eq!(Ok(()), answer.expect("send"));
        until("the level", || rig.telnet.count("CVFL UP") >= 1).await;
        assert!(!probe_status(&rig).await.synced, "the start has ended");
    })
    .await;
}

#[tokio::test]
async fn a_dynamic_eq_change_reads_only_the_reference_level() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        after_the_extra_values(&rig).await;
        let (level, volume) = (
            rig.telnet.count("PSREFLEV ?"),
            rig.telnet.count("PSDYNVOL ?"),
        );
        rig.telnet.send("PSDYNEQ ON");
        until("the level", || rig.telnet.count("PSREFLEV ?") > level).await;
        assert_eq!(volume, rig.telnet.count("PSDYNVOL ?"));
    })
    .await;
}

/// The number of times that `line` was received, once it has not changed for `quiet`.
pub(super) async fn stable_count(rig: &Rig, line: &str, quiet: Duration) -> usize {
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

/// The queries that a [`quiet_receiver`] does not answer.
type Unanswered = Arc<Mutex<Vec<&'static str>>>;

/// A receiver that answers every query, except the ones in the returned list. The list starts
/// empty.
fn quiet_receiver() -> (
    Unanswered,
    impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
) {
    let unanswered = Unanswered::default();
    let list = Arc::clone(&unanswered);
    let answers = move |line: &str| {
        if list.lock().expect("lock").contains(&line) {
            Vec::new()
        } else {
            answers_all(line)
        }
    };
    (unanswered, answers)
}

/// A rig with the retry delay `retry`, after the reads of the start, and the list of the queries
/// that its receiver does not answer. The list is empty.
async fn quiet_rig(retry: Duration) -> (Rig, Unanswered) {
    let (unanswered, answers) = quiet_receiver();
    let rig = rig(answers, retry).await;
    after_the_extra_values(&rig).await;
    until_probe_idle(&rig).await;
    // The first answers of the start also read values again, after a wait.
    stable_count(
        &rig,
        "PSREFLEV ?",
        RELOAD_DELAY + Duration::from_millis(300),
    )
    .await;
    (rig, unanswered)
}

#[tokio::test]
async fn a_query_of_a_read_after_a_change_that_gets_no_answer_is_asked_once_more() {
    local(async {
        let (rig, unanswered) = quiet_rig(Duration::from_millis(500)).await;
        unanswered.lock().expect("lock").push("PSREFLEV ?");
        let (level, bass) = (rig.telnet.count("PSREFLEV ?"), rig.telnet.count("PSBAS ?"));
        rig.telnet.send("SPPR 2");
        until("the second ask", || {
            rig.telnet.count("PSREFLEV ?") >= level + 2
        })
        .await;
        // Time for a third ask that must not come: it would come 800 ms later.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(level + 2, rig.telnet.count("PSREFLEV ?"));
        // An answered query is asked once.
        assert_eq!(bass + 1, rig.telnet.count("PSBAS ?"));
    })
    .await;
}

#[tokio::test]
async fn a_digital_codec_query_that_gets_no_answer_is_not_asked_once_more() {
    local(async {
        let (rig, unanswered) = quiet_rig(Duration::from_millis(500)).await;
        // The source of the start also reads the codec again, after a wait.
        stable_count(&rig, "DC?", RELOAD_DELAY + Duration::from_millis(300)).await;
        unanswered
            .lock()
            .expect("lock")
            .extend(["PSREFLEV ?", "DC?"]);
        let (level, codec) = (rig.telnet.count("PSREFLEV ?"), rig.telnet.count("DC?"));
        // One read asks both queries.
        rig.telnet.send("SPPR 2");
        rig.telnet.send("SIGAME");
        until("the second ask", || {
            rig.telnet.count("PSREFLEV ?") >= level + 2
        })
        .await;
        // Time for a second `DC?` that must not come: the second ask sends its queries in one go.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(codec + 1, rig.telnet.count("DC?"));
    })
    .await;
}

#[tokio::test]
async fn a_change_before_the_second_ask_leaves_its_queries_to_the_new_read() {
    local(async {
        let (rig, unanswered) = quiet_rig(Duration::from_millis(500)).await;
        unanswered
            .lock()
            .expect("lock")
            .extend(["OPDLS ?", "PSREFLEV ?"]);
        let (slots, level) = (rig.telnet.count("OPDLS ?"), rig.telnet.count("PSREFLEV ?"));
        rig.telnet.send("SPPR 2");
        until("the first read", || rig.telnet.count("PSREFLEV ?") > level).await;
        // The second ask of the first read is due in about 800 ms, the read of this change in 1.5
        // s. It reads the level, but not the slots.
        rig.telnet.send("PSDIRAC 2");
        // The slots: the first read and its second ask. The level: the first read, the new read and
        // the second ask of the new read.
        until("the second ask of the new read", || {
            rig.telnet.count("PSREFLEV ?") >= level + 3
        })
        .await;
        // Time for more asks that must not come: they would come 800 ms later.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(level + 3, rig.telnet.count("PSREFLEV ?"));
        assert_eq!(slots + 2, rig.telnet.count("OPDLS ?"));
    })
    .await;
}

/// Change the speaker preset and wait until the read after it has asked the level and the wait
/// for the answers is over. The second ask is then due after the retry delay.
async fn read_with_a_second_ask_due(rig: &Rig) {
    let level = rig.telnet.count("PSREFLEV ?");
    rig.telnet.send("SPPR 2");
    until("the first read", || rig.telnet.count("PSREFLEV ?") > level).await;
    // No state shows this end: the wait for the answers ends 300 ms after the ask. If it ends
    // later, the test does not check the time before the second ask.
    tokio::time::sleep(Duration::from_millis(600)).await;
}

/// How often the level is asked from the start of `step` until the count has not changed for
/// the time of a read after a change and its second ask, with the retry delay `retry`.
async fn level_asks_in(rig: &Rig, retry: Duration, step: impl AsyncFnOnce()) -> usize {
    let before = rig.telnet.count("PSREFLEV ?");
    step().await;
    let quiet = RELOAD_DELAY + retry + Duration::from_millis(800);
    stable_count(rig, "PSREFLEV ?", quiet).await - before
}

#[tokio::test]
async fn a_query_is_not_asked_once_more_after_a_new_telnet_connection() {
    local(async {
        let retry = Duration::from_secs(2);
        let (rig, unanswered) = quiet_rig(retry).await;
        unanswered.lock().expect("lock").push("PSREFLEV ?");
        let reconnect = async || {
            let connections = rig.telnet.connections();
            rig.telnet.close();
            until("the new connection", || {
                rig.telnet.connections() > connections
            })
            .await;
        };
        // What a new connection asks, with no second ask that is due.
        let plain = level_asks_in(&rig, retry, reconnect).await;
        let with_change = level_asks_in(&rig, retry, async || {
            read_with_a_second_ask_due(&rig).await;
            reconnect().await;
        })
        .await;
        assert_eq!(plain + 1, with_change);
    })
    .await;
}

#[tokio::test]
async fn a_query_is_not_asked_once_more_after_a_new_connect() {
    local(async {
        let retry = Duration::from_secs(2);
        let (rig, unanswered) = quiet_rig(retry).await;
        unanswered.lock().expect("lock").push("PSREFLEV ?");
        let reconnect = async || {
            let connections = rig.telnet.connections();
            rig.actor
                .send(DeviceMsg::Disconnect)
                .await
                .expect("disconnect");
            rig.actor.send(DeviceMsg::Connect).await.expect("connect");
            until("the new connection", || {
                rig.telnet.connections() > connections
            })
            .await;
        };
        // What a new connect asks, with no second ask that is due.
        let plain = level_asks_in(&rig, retry, reconnect).await;
        let with_change = level_asks_in(&rig, retry, async || {
            read_with_a_second_ask_due(&rig).await;
            reconnect().await;
        })
        .await;
        assert_eq!(plain + 1, with_change);
    })
    .await;
}

#[tokio::test]
async fn a_disconnect_ends_the_wait_for_the_answers_of_a_read_after_a_change() {
    local(async {
        // A query without an answer keeps the read waiting for this time. Below the signal check
        // time of the library, as its settings need.
        let quiet = Duration::from_secs(4);
        ANSWER_QUIET.set(Some(quiet));
        let (rig, unanswered) = quiet_rig(QUICK).await;
        unanswered.lock().expect("lock").push("PSREFLEV ?");
        let level = rig.telnet.count("PSREFLEV ?");
        rig.telnet.send("SPPR 2");
        until("the read", || rig.telnet.count("PSREFLEV ?") > level).await;
        let start = Instant::now();
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        // The wait holds the connection: telnet closes when the wait ends.
        until("the close", || rig.telnet.open_connections() == 0).await;
        assert!(start.elapsed() < quiet / 2, "{:?}", start.elapsed());
    })
    .await;
}

#[tokio::test]
async fn queries_that_the_receiver_does_not_answer_are_asked_for_again_once() {
    local(async {
        // The retry comes one retry delay after the answers of the start are in: no page is
        // missing.
        let rig = rig(leaves_out_the_dynamic_eq, Duration::from_millis(500)).await;
        let base = dynamic_eq_queries_after_the_start(&rig).await;
        until("the retry", || rig.telnet.count("PSDYNEQ ?") > base).await;
        // Time for a second try that must not come: it would come 500 ms later.
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(base + 1, rig.telnet.count("PSDYNEQ ?"));
    })
    .await;
}

#[tokio::test]
async fn queries_that_the_receiver_answers_are_not_asked_for_again() {
    local(async {
        // A retry would come within 4 retry delays: up to 3 page retries, then the queries.
        let rig = rig(answers_all, Duration::from_millis(300)).await;
        let base = dynamic_eq_queries_after_the_start(&rig).await;
        // Time for a retry that must not come.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(base, rig.telnet.count("PSDYNEQ ?"));
    })
    .await;
}

#[tokio::test]
async fn a_pause_shows_paused_until_the_source_changes() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        for line in ["PWON", "SINET", "NSE0Now Playing", "NSE1A Title"] {
            rig.telnet.send(line);
        }
        until("playing", || {
            media_state(&rig.events) == Some("PLAYING".into())
        })
        .await;
        let command = Command::api(EntityKind::MediaPlayer, "play_pause", None);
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
            entity_state(&rig.events, sleep, "value") == Some(10.0.into())
        })
        .await;
        assert_eq!(Some("PAUSED".into()), media_state(&rig.events));
        rig.telnet.send("SIDVD");
        until("not paused", || {
            media_state(&rig.events).is_some_and(|s| s != "PAUSED")
        })
        .await;
    })
    .await;
}

/// The last entity update that the actor sent.
fn last_changes(events: &Mutex<Vec<Event>>) -> Vec<(EntityKind, serde_json::Map<String, Value>)> {
    let events = events.lock().expect("lock");
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            Event::Changes { changes, .. } => Some(changes.clone()),
            _ => None,
        })
        .expect("an entity update")
}

#[tokio::test]
async fn a_volume_or_mute_change_sends_only_these_attributes_of_the_media_player() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        for line in ["PWON", "MV45", "MUOFF"] {
            rig.telnet.send(line);
        }
        let player = EntityKind::MediaPlayer;
        until("the volume", || {
            entity_state(&rig.events, player, "volume") == Some(serde_json::json!(45))
        })
        .await;
        // The source of the start reads the codec again, after a wait. Its answer sends the
        // entities of the digital codec.
        stable_count(&rig, "DC?", RELOAD_DELAY + Duration::from_millis(300)).await;
        until_quiet(&rig.events).await;
        for (line, attr, value) in [
            ("MV46", "volume", serde_json::json!(46)),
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
    })
    .await;
}

/// A send has only the entities that show the changed setting, the media player first. A
/// setting that no entity shows sends nothing.
#[tokio::test]
async fn a_change_sends_only_the_entities_that_show_it() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        for line in ["PWON", "MV45", "MUOFF", "DIM BRI"] {
            rig.telnet.send(line);
        }
        let player = EntityKind::MediaPlayer;
        until("the volume", || {
            entity_state(&rig.events, player, "volume") == Some(serde_json::json!(45))
        })
        .await;
        // The source of the start reads the codec again, after a wait. Its answer sends the
        // entities of the digital codec.
        stable_count(&rig, "DC?", RELOAD_DELAY + Duration::from_millis(300)).await;
        until_quiet(&rig.events).await;
        let dimmer = vec![
            EntityKind::Select(SelectKind::Dimmer),
            EntityKind::Sensor(SensorKind::Dimmer),
        ];
        let volume = vec![
            player,
            EntityKind::Sensor(SensorKind::VolumeDb),
            EntityKind::Sensor(SensorKind::VolumeAbsolute),
        ];
        let sends = changes_count(&rig.events);
        // No entity shows the channel level.
        let lines = [
            ("CVFL 50", None),
            ("DIM DAR", Some(dimmer)),
            ("MV46", Some(volume)),
        ];
        for (line, kinds) in lines {
            rig.telnet.send(line);
            let Some(kinds) = kinds else { continue };
            until(line, || kinds_of(&last_changes(&rig.events)) == kinds).await;
            until_quiet(&rig.events).await;
        }
        assert_eq!(sends + 2, changes_count(&rig.events));
    })
    .await;
}

#[tokio::test]
async fn the_start_asks_for_each_toggle_once() {
    local(async {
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
    })
    .await;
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

#[tokio::test]
async fn a_receiver_without_a_sound_mode_list_shows_the_groups_after_the_start() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        rig.telnet.send("MSSTEREO");
        let select = EntityKind::Select(SelectKind::SoundMode);
        until("the group", || {
            entity_state(&rig.events, select, "current_option") == Some("STEREO".into())
        })
        .await;
    })
    .await;
}

// All Zone Stereo has no group option: the kept group must not stay.
#[tokio::test]
async fn a_group_without_an_option_drops_the_kept_group() {
    local(async {
        let rig = rig(keeps_the_sound_mode, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        rig.telnet.send("MSSTEREO");
        let select = EntityKind::Select(SelectKind::SoundMode);
        let mode = || entity_state(&rig.events, select, "current_option");
        until("the group", || mode() == Some("STEREO".into())).await;
        rig.telnet.send("MSALL ZONE STEREO");
        until("no option", || mode() == Some(EMPTY.into())).await;
    })
    .await;
}

// After a change, the receiver reports a mode that is not in its list for about 1 s.
#[tokio::test]
async fn the_sound_mode_select_keeps_the_last_mode_that_is_in_the_list() {
    local(async {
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
                Event::Changes { changes, .. } => {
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
    })
    .await;
}

#[tokio::test]
async fn a_new_sound_mode_list_drops_a_kept_mode_that_is_not_in_it() {
    local(async {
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
    })
    .await;
}

// A receiver with Dirac Live and without an Audyssey calibration answers the Audyssey values
// blank over HTTP. The values that telnet gave must stay.
#[tokio::test]
async fn audyssey_values_stay_known_after_a_blank_http_answer() {
    local(async {
        let http = Fake::start(true).await;
        let telnet = FakeTelnet::start(answers_all).await;
        let (http_port, telnet_port) = (http.port(), telnet.port);
        let setup: TestBuilder = Rc::new(move |_, builder| {
            test_builder(http_port, telnet_port, builder)
                .probes(&[(ReceiverType::AvrX2016, http_port)])
        });
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        let events = Arc::new(Mutex::new(Vec::new()));
        // No second query during the test.
        let actor = DenonActor::new("SERIAL0000001".into(), cfg(), collector(&events))
            .with_retry_delay(Duration::from_secs(60))
            .start();
        actor.send(DeviceMsg::Connect).await.expect("connect");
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
    })
    .await;
}

#[tokio::test]
async fn http_mode_reads_audyssey_and_the_signal() {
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
        until("the first poll", || http.app_commands() >= 2).await;
        let before = http.audyssey_reads();
        until("two more reads of Audyssey", || {
            http.audyssey_reads() >= before + 2
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn the_sound_mode_category_sensor_needs_the_receiver_to_list_it() {
    local(async {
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
    })
    .await;
}

#[tokio::test]
async fn the_signal_timer_reads_the_video_page_in_http_mode() {
    local(async {
        // An empty page does not mark the page as missing, so each signal read reads it again.
        let web = FakeWeb::start(200).await;
        let (_actor, _events, _http) = http_actor_with_web(cfg(), &web).await;
        until("more reads of the video page", || {
            web.requests(VIDEO_PAGE) > 3
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn the_signal_timer_does_not_read_over_http_while_telnet_is_open() {
    local(async {
        let (_actor, http, _telnet) = telnet_actor_with_signal_timer().await;
        until_start_signal_reads_end(&http).await;
        let reads = http.audyssey_reads();
        // Time for reads that must not come.
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(reads, http.audyssey_reads());
    })
    .await;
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
async fn telnet_actor_with_signal_timer() -> (DeviceAddr, Fake, FakeTelnet) {
    let http = Fake::start(true).await;
    let telnet = FakeTelnet::start(answers_all).await;
    let (http_port, telnet_port) = (http.port(), telnet.port);
    let setup: TestBuilder =
        Rc::new(move |_, builder| test_builder(http_port, telnet_port, builder));
    TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
    let cfg = DeviceConfig {
        signal_poll_secs: None,
        ..cfg()
    };
    let actor = DenonActor::new("SERIAL0000001".into(), cfg, collector(&Arc::default()))
        .with_poll_interval(Duration::from_millis(100))
        .with_signal_interval(Duration::from_millis(100))
        .start();
    actor.send(DeviceMsg::Connect).await.expect("connect");
    until("the picture mode", || telnet.count("PV?") >= 1).await;
    (actor, http, telnet)
}

#[tokio::test]
async fn the_signal_timer_reads_over_http_while_telnet_is_down() {
    local(async {
        let (_actor, http, telnet) = telnet_actor_with_signal_timer().await;
        until_start_signal_reads_end(&http).await;
        let reads = http.audyssey_reads();
        telnet.leave();
        until("signal reads over HTTP", || {
            http.audyssey_reads() >= reads + 2
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn the_signal_timer_waits_for_a_state_read_after_telnet_drops() {
    local(async {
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
    })
    .await;
}

#[tokio::test]
async fn the_signal_timer_starts_half_a_poll_time_after_the_connect() {
    local(async {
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
        // The timer reads at about 2.1 s and 2.6 s; with a delay of a full poll time, at about 4.1
        // s and 4.6 s.
        // Own limit: the reads must come before the reads of a full poll time.
        let end = Instant::now() + Duration::from_secs(2);
        while http.audyssey_reads() < reads + 2 {
            assert!(Instant::now() < end, "no timer reads");
            // Poll step: the wait checks its condition again after this time.
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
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

#[tokio::test]
async fn no_signal_read_after_a_disconnect_during_the_start_delay() {
    local(async {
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
        actor.send(DeviceMsg::Disconnect).await.expect("disconnect");
        // A read of the start ends 400 ms after its request.
        let reads = until_no_open_signal_read(&http).await;
        // The timer would start 2 s after the connect.
        // Time for reads that must not come.
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(reads, http.audyssey_reads());
    })
    .await;
}

#[tokio::test]
async fn http_mode_reads_no_signal_while_the_state_read_fails() {
    local(async {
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
    })
    .await;
}

#[tokio::test]
async fn a_signal_time_of_0_reads_only_appcommand0300_in_http_mode() {
    local(async {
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
    })
    .await;
}

#[tokio::test]
async fn a_web_interface_that_does_not_answer_does_not_delay_the_http_poll() {
    local(async {
        // The start reads the video page twice. Later reads of it are signal reads and get no
        // answer until the test releases them. The state is read every 100 ms.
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
    })
    .await;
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
#[tokio::test]
async fn a_telnet_connection_starts_the_count_of_failed_reads_again() {
    local(async {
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
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        until("the close", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
        })
        .await;
        assert_eq!(0, wants(&rig).await.poll_failures, "closed");
    })
    .await;
}
