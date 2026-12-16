// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Entity commands against a fake receiver: the commands that the library sends.

use super::Command;
use super::commands::{Expected, Job, run, run_steps};
use crate::config_store::DeviceConfig;
use crate::entities::command::{DeviceOp, EntityCommand};
use crate::entities::{
    EntityKind, NumberKind, SelectKind, SwitchKind, View, media_player, remote, select,
};
use crate::errors::ServiceError;
use crate::test_support::{Fake, test_cfg as cfg};
use denon_marantz::State;
use denon_marantz::proto::telnet::Message;
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::sync::watch;

type Case<'a> = (EntityKind, &'a str, Option<&'a Map<String, Value>>);

fn params(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().expect("object")
}

/// The run of a remote `send_cmd_sequence` with the parameters `p`.
fn remote_run(p: &Value) -> remote::RemoteRun {
    match Command::api(EntityKind::Remote, "send_cmd_sequence", Some(params(p))).op {
        DeviceOp::Run(run) => run,
        other => panic!("not a run: {other:?}"),
    }
}

/// Run a command on a receiver that is on or in standby. Returns the result and the commands that
/// the receiver got.
async fn send(
    power_on: bool,
    kind: EntityKind,
    cmd_id: &str,
    params: Option<&Map<String, Value>>,
) -> (Result<(), ServiceError>, Vec<String>) {
    let fake = Fake::start(power_on).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let msg = Command::api(kind, cmd_id, params.cloned());
    let result = run(&avr, None, &cfg(), &Expected::default(), &Job::single(msg)).await;
    (result, fake.commands())
}

async fn sent(kind: EntityKind, cmd_id: &str, params: Option<&Map<String, Value>>) -> Vec<String> {
    let (result, commands) = send(true, kind, cmd_id, params).await;
    result.expect("the command works");
    commands
}

/// Run a remote sequence to the end on a receiver that is on. Returns the commands of the run.
async fn sent_by_run(p: Value) -> Vec<String> {
    let fake = Fake::start(true).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let run = remote_run(&p);
    let lock = tokio::sync::Mutex::new(());
    let (_stop_tx, stop) = watch::channel(());
    let (cfg, expected) = (cfg(), Expected::default());
    let known = fake.commands().len();
    let stopped = run_steps(&avr, None, &cfg, &expected, &run, &lock, stop)
        .await
        .expect("the run works");
    assert_eq!(None, stopped);
    fake.commands().split_off(known)
}

#[tokio::test]
async fn stop_without_heos_is_sent_on_marantz() {
    let fake = Fake::start_marantz().await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let marantz = DeviceConfig {
        is_denon: false,
        ..cfg()
    };
    let stop = |kind| Command::api(kind, "stop", None);
    let simple = json!({ "command": "stop" });
    let send_cmd = Command::api(EntityKind::Remote, "send_cmd", simple.as_object().cloned());
    for msg in [stop(EntityKind::MediaPlayer), send_cmd] {
        let known = fake.commands().len();
        let result = run(
            &avr,
            None,
            &marantz,
            &Expected::default(),
            &Job::single(msg),
        )
        .await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(vec!["NS9C".to_owned()], fake.commands()[known..]);
    }
}

#[tokio::test]
async fn the_switches_send_their_commands() {
    let switch = |kind| EntityKind::Switch(kind);
    for (kind, cmd, expected) in [
        (SwitchKind::ToneControl, "on", "PSTONE%20CTRL%20ON"),
        (SwitchKind::ToneControl, "off", "PSTONE%20CTRL%20OFF"),
        (SwitchKind::DynamicEq, "on", "PSDYNEQ%20ON"),
        (SwitchKind::DynamicEq, "off", "PSDYNEQ%20OFF"),
        (SwitchKind::Trigger1, "on", "TR1%20ON"),
        (SwitchKind::Trigger2, "off", "TR2%20OFF"),
        (SwitchKind::Trigger3, "on", "TR3%20ON"),
        (SwitchKind::BluetoothTransmitter, "on", "BTTX%20ON"),
    ] {
        assert_eq!(
            vec![expected.to_owned()],
            sent(switch(kind), cmd, None).await,
            "{kind:?} {cmd}"
        );
    }
}

/// A switch toggle with a state that is not known is refused, and nothing is sent.
#[tokio::test]
async fn a_switch_toggle_with_an_unknown_state_sends_nothing() {
    let kind = EntityKind::Switch(SwitchKind::DynamicEq);
    let (result, commands) = send(true, kind, "toggle", None).await;
    assert!(
        matches!(result, Err(ServiceError::Blocked(_))),
        "{result:?}"
    );
    assert!(commands.is_empty(), "{commands:?}");
}

#[tokio::test]
async fn the_bass_and_treble_numbers_send_levels() {
    let set = params(&json!({ "value": 2 }));
    let commands = sent(
        EntityKind::Number(NumberKind::Bass),
        "set_value",
        Some(&set),
    )
    .await;
    // The library turns the tone control on first.
    assert_eq!(vec!["PSTONE%20CTRL%20ON", "PSBAS%2052"], commands);
    // A step of 1 is counted by the receiver.
    let commands = sent(EntityKind::Number(NumberKind::Treble), "increment", None).await;
    assert_eq!(vec!["PSTONE%20CTRL%20ON", "PSTRE%20UP"], commands);
    let commands = sent(EntityKind::Number(NumberKind::Bass), "decrement", None).await;
    assert_eq!(vec!["PSTONE%20CTRL%20ON", "PSBAS%20DOWN"], commands);
    let high = params(&json!({ "value": 20 }));
    let commands = sent(
        EntityKind::Number(NumberKind::Bass),
        "set_value",
        Some(&high),
    )
    .await;
    assert_eq!(vec!["PSTONE%20CTRL%20ON", "PSBAS%2056"], commands);
}

/// A step above 1 is counted from the level of the state. The fake receiver reports 0 dB.
#[tokio::test]
async fn a_larger_number_step_sets_the_level() {
    let two = params(&json!({ "step": 2 }));
    let commands = sent(
        EntityKind::Number(NumberKind::Bass),
        "increment",
        Some(&two),
    )
    .await;
    assert_eq!(vec!["PSTONE%20CTRL%20ON", "PSBAS%2052"], commands);
}

#[tokio::test]
async fn the_selects_send_their_commands() {
    let option = |text: &str| params(&json!({ "option": text }));
    let select = |kind| EntityKind::Select(kind);
    for (kind, text, expected) in [
        (SelectKind::MultiEq, "Reference", "PSMULTEQ:AUDYSSEY"),
        (SelectKind::BluetoothOutput, "Bluetooth Only", "BTTX%20BT"),
        (SelectKind::QuickSelect, "Quick Select 3", "MSQUICK3"),
        // The fake has no sound mode list, so the group code is sent.
        (SelectKind::SoundMode, "MCH STEREO", "MSMCH%20STEREO"),
        (SelectKind::SoundMode, "mch stereo", "MSMCH%20STEREO"),
    ] {
        let commands = sent(select(kind), "select_option", Some(&option(text))).await;
        assert_eq!(vec![expected.to_owned()], commands, "{kind:?} {text}");
    }
}

#[tokio::test]
async fn the_media_player_selects_a_sound_mode_group() {
    let mode = params(&json!({ "mode": "MCH STEREO" }));
    let commands = sent(EntityKind::MediaPlayer, "select_sound_mode", Some(&mode)).await;
    assert_eq!(vec!["MSMCH%20STEREO"], commands);
}

#[tokio::test]
async fn a_source_with_a_shared_name_is_selected_by_its_label() {
    let mut state = State::new(true);
    for line in ["PWON", "SSFUNGAME TV", "SSFUNKITCHEN TV"] {
        let message = Message::parse(line).unwrap_or_else(|| panic!("not a message: {line}"));
        state.apply_message(&message);
    }
    let cfg = cfg();
    let view = View {
        state: &state,
        cfg: &cfg,
        connected: true,
        artwork_url: None,
        paused: false,
        sound_mode: None,
        sound_groups: true,
        heos: None,
        position: None,
        play_state_pending: false,
        keep_position: false,
    };
    let fake = Fake::start(true).await;
    let avr = fake.avr().await;
    for (label, expected) in [("TV (KITCHEN)", "SIKITCHEN"), ("TV (GAME)", "SIGAME")] {
        let known = fake.commands().len();
        let result = select::select_option(&avr, &view, SelectKind::InputSource, label).await;
        assert!(result.is_ok(), "{label}: {result:?}");
        assert_eq!(
            vec![expected.to_owned()],
            fake.commands()[known..],
            "{label}"
        );
    }
    let result = select::select_option(&avr, &view, SelectKind::InputSource, "TV").await;
    assert!(
        matches!(result, Err(ServiceError::Blocked(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn an_unknown_option_is_refused_and_nothing_is_sent() {
    let bad = params(&json!({ "option": "Nonsense" }));
    for kind in [
        SelectKind::MultiEq,
        SelectKind::TunerBand,
        SelectKind::BluetoothOutput,
        SelectKind::QuickSelect,
    ] {
        let (result, commands) =
            send(true, EntityKind::Select(kind), "select_option", Some(&bad)).await;
        assert_eq!(
            Err(ServiceError::Blocked(
                r#"Unknown option: "Nonsense""#.into()
            )),
            result,
            "{kind:?}"
        );
        assert!(commands.is_empty(), "{kind:?}: {commands:?}");
    }
}

#[tokio::test]
async fn nothing_is_sent_while_the_receiver_is_off() {
    let set = params(&json!({ "value": 2 }));
    let option = params(&json!({ "option": "Reference" }));
    let cases: [Case<'_>; 3] = [
        (EntityKind::Switch(SwitchKind::ToneControl), "on", None),
        (
            EntityKind::Number(NumberKind::Bass),
            "set_value",
            Some(&set),
        ),
        (
            EntityKind::Select(SelectKind::MultiEq),
            "select_option",
            Some(&option),
        ),
    ];
    for (kind, cmd, params) in cases {
        let (result, commands) = send(false, kind, cmd, params).await;
        assert!(result.is_ok(), "{kind:?}: {result:?}");
        assert!(commands.is_empty(), "{kind:?}: {commands:?}");
    }
}

/// A toggle with a value that the state does not know is refused, and nothing is sent.
#[tokio::test]
async fn a_toggle_with_an_unknown_value_sends_nothing() {
    let simple = params(&json!({ "command": "GRAPHIC_EQ_TOGGLE" }));
    let (result, commands) = send(true, EntityKind::Remote, "send_cmd", Some(&simple)).await;
    assert!(
        matches!(result, Err(ServiceError::Blocked(_))),
        "{result:?}"
    );
    assert!(commands.is_empty(), "{commands:?}");
}

/// Text for the receiver goes to it as it is: as a simple command of the media player, with a
/// remote `send_cmd`, and in a remote sequence.
#[tokio::test]
async fn text_for_the_receiver_is_sent_as_it_is() {
    for text in ["MVUP", "SIGAME", "PWON"] {
        let command = params(&json!({ "command": text }));
        let remote = sent(EntityKind::Remote, "send_cmd", Some(&command)).await;
        assert_eq!(vec![text], remote);
        assert_eq!(vec![text], sent(EntityKind::MediaPlayer, text, None).await);
    }
    assert_eq!(
        vec!["MVUP", "SIGAME", "PWON"],
        sent_by_run(json!({ "sequence": ["MVUP", "SIGAME", "PWON"] })).await
    );
}

/// A toggle in a run reads the power that an earlier step of the run set, also before the
/// receiver reports it.
#[tokio::test]
async fn a_toggle_after_a_power_step_of_the_run_flips_that_value() {
    assert_eq!(
        vec!["ZMOFF", "ZMON", "ZMOFF"],
        sent_by_run(json!({ "sequence": ["toggle", "on", "toggle"] })).await
    );
}

/// The receiver gives the state of the setup menu on telnet only. While it is not known, the
/// menu opens.
#[tokio::test]
async fn the_menu_opens_while_its_state_is_not_known() {
    let (result, commands) = send(true, EntityKind::MediaPlayer, "menu", None).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(vec!["MNMEN%20ON"], commands);
}

/// A menu that is repeated in a run opens and then closes, also while the receiver does not
/// report the state.
#[tokio::test]
async fn a_repeated_menu_in_a_run_opens_and_closes() {
    assert_eq!(
        vec!["MNMEN%20ON", "MNMEN%20OFF"],
        sent_by_run(json!({ "sequence": ["menu"], "repeat": 2 })).await
    );
}

/// A toggle that is repeated in a run sends the other value each time, also before the receiver
/// reports the value.
#[tokio::test]
async fn a_repeated_toggle_in_a_run_flips_each_time() {
    assert_eq!(
        vec!["ZMOFF", "ZMON", "ZMOFF"],
        sent_by_run(json!({ "sequence": ["toggle"], "repeat": 3 })).await
    );
}

#[test]
fn a_sensor_has_no_commands() {
    let kind = EntityKind::Sensor(crate::entities::SensorKind::DiracFilter);
    let parsed = EntityCommand::from_api(kind, "on", Map::new());
    assert!(
        matches!(&parsed, Err(ServiceError::NotSupported(text)) if text == r#"unknown command: "on""#),
        "{parsed:?}"
    );
}

/// The quick selects have no current option on the fake receiver.
#[tokio::test]
async fn the_step_commands_of_a_select_send_an_option() {
    let quick = EntityKind::Select(SelectKind::QuickSelect);
    let cycle = params(&json!({ "cycle": true }));
    let first = sent(quick, "select_first", None).await;
    assert_eq!(vec!["MSQUICK1"], first);
    let last = sent(quick, "select_last", None).await;
    assert_eq!(1, last.len(), "{last:?}");
    assert!(last[0].starts_with("MSQUICK"), "{last:?}");
    assert_ne!(first, last);
    // Without a current option, next gives the first option and previous the last one.
    assert_eq!(first, sent(quick, "select_next", Some(&cycle)).await);
    assert_eq!(last, sent(quick, "select_previous", Some(&cycle)).await);
}

/// A receiver with HEOS has no network favorites: the select has no options.
#[tokio::test]
async fn a_step_command_of_a_select_without_options_sends_nothing() {
    let cfg: DeviceConfig = serde_json::from_value(json!({
        "id": "A", "name": "C", "address": "h", "comm_api_version": "0301"
    }))
    .expect("json");
    let fake = Fake::start(true).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let known = fake.commands().len();
    let favorite = EntityKind::Select(SelectKind::NetworkFavorite);
    for cmd in [
        "select_first",
        "select_last",
        "select_next",
        "select_previous",
    ] {
        let msg = Command::api(favorite, cmd, None);
        let result = run(&avr, None, &cfg, &Expected::default(), &Job::single(msg)).await;
        assert_eq!(
            Err(ServiceError::Blocked("no option to select".into())),
            result,
            "{cmd}"
        );
    }
    assert_eq!(known, fake.commands().len());
}

#[tokio::test]
async fn the_media_player_sets_the_volume() {
    let volume = params(&json!({ "volume": 40 }));
    let commands = sent(EntityKind::MediaPlayer, "volume", Some(&volume)).await;
    assert_eq!(vec!["MV40"], commands);
}

/// The source is sent after power on: the receiver switches the input only while it is on.
#[tokio::test]
async fn the_media_player_sends_power_on_before_the_source() {
    let fake = Fake::start(true).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let cfg = cfg();
    let state = avr.avr().snapshot();
    let view = View {
        state: &state,
        cfg: &cfg,
        connected: true,
        artwork_url: None,
        paused: false,
        sound_mode: None,
        sound_groups: true,
        heos: None,
        position: None,
        play_state_pending: false,
        keep_position: false,
    };
    let choices = select::choices(&view, SelectKind::InputSource);
    let source = choices.options.first().expect("a source");
    let source = params(&json!({ "source": source }));
    let known = fake.commands().len();
    let msg = Command::api(EntityKind::MediaPlayer, "select_source", Some(source));
    let result = run(&avr, None, &cfg, &Expected::default(), &Job::single(msg)).await;
    assert!(result.is_ok(), "{result:?}");
    let commands = fake.commands().split_off(known);
    assert_eq!(2, commands.len(), "{commands:?}");
    assert_eq!("ZMON", commands[0]);
    assert!(commands[1].starts_with("SI"), "{commands:?}");
}

/// A source name that is not in the list sends nothing, also no power on.
#[tokio::test]
async fn an_unknown_source_sends_no_power_on_and_no_source() {
    let source = params(&json!({ "source": "No such source" }));
    for power_on in [true, false] {
        let (result, commands) = send(
            power_on,
            EntityKind::MediaPlayer,
            "select_source",
            Some(&source),
        )
        .await;
        assert!(
            matches!(result, Err(ServiceError::Blocked(_))),
            "{power_on}: {result:?}"
        );
        assert!(commands.is_empty(), "{power_on}: {commands:?}");
    }
}

/// A source with a tab in its select text is in the list with all inputs shown, but the library
/// refuses to select it: nothing is sent, also no power on.
#[tokio::test]
async fn a_source_that_the_library_refuses_sends_no_power_on() {
    for power_on in [true, false] {
        let fake = Fake::start(power_on).await;
        let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
        let mut cfg = cfg();
        cfg.show_all_inputs = true;
        let source = params(&json!({ "source": "Game Box" }));
        let known = fake.commands().len();
        let msg = Command::api(EntityKind::MediaPlayer, "select_source", Some(source));
        let result = run(&avr, None, &cfg, &Expected::default(), &Job::single(msg)).await;
        assert!(
            matches!(result, Err(ServiceError::BadRequest(_))),
            "{power_on}: {result:?}"
        );
        let commands = fake.commands().split_off(known);
        assert!(commands.is_empty(), "{power_on}: {commands:?}");
    }
}

/// The receiver lists `SOURCE` in its `AppCommand` answers. It is not an input: the media player
/// does not show it, also with all inputs shown.
#[tokio::test]
async fn the_media_player_source_list_has_no_main_source() {
    let fake = Fake::start(true).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let mut cfg = cfg();
    cfg.show_all_inputs = true;
    let state = avr.avr().snapshot();
    let view = View {
        state: &state,
        cfg: &cfg,
        connected: true,
        artwork_url: None,
        paused: false,
        sound_mode: None,
        sound_groups: true,
        heos: None,
        position: None,
        play_state_pending: false,
        keep_position: false,
    };
    let mut attrs = Map::new();
    media_player::attributes(&view, &mut attrs);
    let list = attrs["source_list"].as_array().expect("source list");
    assert!(list.contains(&json!("CD")), "{list:?}");
    assert!(!list.contains(&json!("Source")), "{list:?}");
    assert!(!list.contains(&json!("SOURCE")), "{list:?}");
}

/// The fake receiver does not report the new mute: the second toggle uses the value that the
/// first one set.
#[tokio::test]
async fn a_second_mute_toggle_uses_the_value_of_the_first_one() {
    let fake = Fake::start(true).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let (cfg, expected) = (cfg(), Expected::default());
    let known = fake.commands().len();
    for _ in 0..2 {
        let msg = Command::api(EntityKind::MediaPlayer, "mute_toggle", None);
        let result = run(&avr, None, &cfg, &expected, &Job::single(msg)).await;
        assert!(result.is_ok(), "{result:?}");
    }
    let commands = fake.commands().split_off(known);
    assert_eq!(2, commands.len(), "{commands:?}");
    assert!(
        commands.iter().all(|c| c == "MUON" || c == "MUOFF"),
        "{commands:?}"
    );
    assert_ne!(commands[0], commands[1]);
}

/// A run of 3 `cursor_up` steps with `delay_ms` between them.
fn cursor_up_run(delay_ms: u64) -> remote::RemoteRun {
    let p = json!({ "sequence": ["cursor_up"], "repeat": 3, "delay": delay_ms });
    remote_run(&p)
}

/// Run three steps while the lock is held by another command. `end` runs while the run waits for
/// the lock, then the lock is free. The sender that `end` returns lives until the run ends.
/// Returns the result of the run and the commands that the receiver got.
async fn steps_after_wait(
    end: impl FnOnce(watch::Sender<()>) -> Option<watch::Sender<()>>,
) -> (Option<u64>, Vec<String>) {
    let fake = Fake::start(true).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let run = cursor_up_run(0);
    let lock = tokio::sync::Mutex::new(());
    let (stop_tx, stop) = watch::channel(());
    let (cfg, expected) = (cfg(), Expected::default());
    let held = lock.lock().await;
    let steps = run_steps(&avr, None, &cfg, &expected, &run, &lock, stop);
    let release = async {
        tokio::task::yield_now().await;
        let kept = end(stop_tx);
        drop(held);
        kept
    };
    let (result, _kept) = tokio::time::timeout(crate::test_support::WAIT_LIMIT, async {
        tokio::join!(steps, release)
    })
    .await
    .expect("the run ends");
    (result.expect("the run works"), fake.commands())
}

#[tokio::test]
async fn a_run_sends_all_steps_after_the_lock_is_free() {
    let (stopped, commands) = steps_after_wait(Some).await;
    assert_eq!(None, stopped);
    assert_eq!(3, commands.len(), "{commands:?}");
}

#[tokio::test]
async fn a_stop_while_the_run_waits_for_the_lock_sends_nothing() {
    let result = steps_after_wait(|stop| {
        stop.send_replace(());
        Some(stop)
    })
    .await;
    assert_eq!((Some(0), Vec::new()), result);
}

#[tokio::test]
async fn a_run_ends_when_the_stop_sender_is_dropped() {
    assert_eq!((Some(0), Vec::new()), steps_after_wait(|_| None).await);
}

#[tokio::test]
async fn a_stop_before_the_subscribe_does_not_stop_the_run() {
    let (stop_tx, _) = watch::channel(());
    stop_tx.send_replace(());
    let stop = stop_tx.subscribe();
    let fake = Fake::start(true).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let run = cursor_up_run(0);
    let lock = tokio::sync::Mutex::new(());
    let (cfg, expected) = (cfg(), Expected::default());
    let steps = run_steps(&avr, None, &cfg, &expected, &run, &lock, stop);
    let stopped = tokio::time::timeout(crate::test_support::WAIT_LIMIT, steps)
        .await
        .expect("the run ends")
        .expect("the run works");
    assert_eq!(None, stopped);
    assert_eq!(3, fake.commands().len());
}

#[tokio::test]
async fn a_stop_during_the_delay_ends_the_run_at_once() {
    let fake = Fake::start(true).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let run = cursor_up_run(5000);
    let lock = tokio::sync::Mutex::new(());
    let (stop_tx, stop) = watch::channel(());
    let (cfg, expected) = (cfg(), Expected::default());
    let steps = run_steps(&avr, None, &cfg, &expected, &run, &lock, stop);
    let stopper = async {
        crate::test_support::until("the first step", || !fake.commands().is_empty()).await;
        // The first step was received. A stop during the step or the delay ends the run before the
        // next step.
        let first = std::time::Instant::now();
        // Only orders the steps: the stop comes in the delay.
        tokio::time::sleep(Duration::from_millis(100)).await;
        stop_tx.send_replace(());
        first
    };
    let (result, first) = tokio::join!(steps, stopper);
    assert_eq!(Some(1), result.expect("the run works"));
    assert_eq!(1, fake.commands().len());
    // The delay after the first step is 5 s.
    assert!(first.elapsed() < Duration::from_secs(4));
}

/// A stop after the first step of a sequence ends the run before the next action, not only before
/// the next repeat of the sequence.
#[tokio::test]
async fn a_stop_ends_a_repeated_sequence_before_the_next_action() {
    let fake = Fake::start(true).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let run = remote_run(&json!({
        "sequence": ["cursor_up", "cursor_down"], "repeat": 2, "delay": 300
    }));
    let lock = tokio::sync::Mutex::new(());
    let (stop_tx, stop) = watch::channel(());
    let (cfg, expected) = (cfg(), Expected::default());
    let steps = run_steps(&avr, None, &cfg, &expected, &run, &lock, stop);
    let stopper = async {
        crate::test_support::until("the first step", || !fake.commands().is_empty()).await;
        stop_tx.send_replace(());
    };
    let (result, ()) = tokio::join!(steps, stopper);
    assert_eq!(Some(1), result.expect("the run works"));
    assert_eq!(vec!["MNCUP"], fake.commands());
}

/// The saved form of the tuner presets is used while the receiver has not shown its form.
#[tokio::test]
async fn a_tuner_preset_uses_the_saved_form() {
    let mut state = State::new(true);
    let message = Message::parse("PWON").expect("message");
    state.apply_message(&message);
    let mut cfg = cfg();
    cfg.tuner_presets_lettered = Some(true);
    let view = View {
        state: &state,
        cfg: &cfg,
        connected: true,
        artwork_url: None,
        paused: false,
        sound_mode: None,
        sound_groups: true,
        heos: None,
        position: None,
        play_state_pending: false,
        keep_position: false,
    };
    let fake = Fake::start(true).await;
    let avr = fake.avr().await;
    let known = fake.commands().len();
    let result = select::select_option(&avr, &view, SelectKind::TunerPreset, "Preset 1").await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(vec!["TPANA1"], fake.commands()[known..]);
}
