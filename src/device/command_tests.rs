// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Entity commands against a fake receiver: the commands that the library sends.

use super::Command;
use super::commands::{Expected, Job, command_view, run, run_steps};
use crate::config_store::DeviceConfig;
use crate::entities::command::DeviceOp;
use crate::entities::{
    EntityKind, NumberKind, SelectKind, SwitchKind, media_player, remote, select,
};
use crate::errors::{BlockReason, ServiceError};
use crate::test_support::{Fake, test_cfg as cfg};
use denon_marantz::State;
use denon_marantz::proto::telnet::Message;
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::sync::watch;

type Case<'a> = (EntityKind, &'a str, Option<&'a Map<String, Value>>);

/// A case with its own parameters.
type OwnedCase = (EntityKind, &'static str, Option<Map<String, Value>>);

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
    send_with(&cfg(), power_on, kind, cmd_id, params).await
}

/// As [`send`], for a receiver with the configuration `cfg`.
async fn send_with(
    cfg: &DeviceConfig,
    power_on: bool,
    kind: EntityKind,
    cmd_id: &str,
    params: Option<&Map<String, Value>>,
) -> (Result<(), ServiceError>, Vec<String>) {
    let fake = Fake::start(power_on).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let msg = Command::api(kind, cmd_id, params.cloned());
    let result = run(&avr, None, cfg, &Expected::default(), &Job::single(msg)).await;
    (result, fake.commands())
}

/// The test configuration for a receiver without Dirac Live.
fn without_dirac() -> DeviceConfig {
    DeviceConfig {
        is_dirac_supported: Some(false),
        ..cfg()
    }
}

async fn sent(kind: EntityKind, cmd_id: &str, params: Option<&Map<String, Value>>) -> Vec<String> {
    let (result, commands) = send(true, kind, cmd_id, params).await;
    result.expect("the command works");
    commands
}

/// As [`sent`], for a receiver without Dirac Live: it gets the commands that change a speaker
/// setting.
async fn sent_without_dirac(
    kind: EntityKind,
    cmd_id: &str,
    params: Option<&Map<String, Value>>,
) -> Vec<String> {
    let (result, commands) = send_with(&without_dirac(), true, kind, cmd_id, params).await;
    result.expect("the command works");
    commands
}

/// Run a remote sequence to the end on a receiver that is on. Returns the commands of the run.
async fn sent_by_run(p: Value) -> Vec<String> {
    let fake = Fake::start(true).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let run = remote_run(&p);
    let lock = tokio::sync::Mutex::new(());
    let (stop_tx, stop) = watch::channel(());
    let (cfg, expected) = (cfg(), Expected::default());
    let known = fake.commands().len();
    let stopped = run_steps(&avr, None, &cfg, &expected, &run, &lock, (stop, &stop_tx))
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
        (SwitchKind::Subwoofer, "on", "PSSWR%20ON"),
        (SwitchKind::Subwoofer, "off", "PSSWR%20OFF"),
        (SwitchKind::SubwooferLevelAdjust, "on", "PSSWL%20ON"),
        (SwitchKind::SubwooferLevelAdjust, "off", "PSSWL%20OFF"),
        (SwitchKind::CinemaEq, "on", "PSCINEMA%20EQ.ON"),
        (SwitchKind::LoudnessManagement, "off", "PSLOM%20OFF"),
        (SwitchKind::SpeakerVirtualizer, "on", "PSSPV%20ON"),
        (SwitchKind::NeuralX, "off", "PSNEURAL%20OFF"),
        (SwitchKind::CenterSpread, "on", "PSCES%20ON"),
        (SwitchKind::AudysseyLfc, "on", "PSLFC%20ON"),
        (SwitchKind::GraphicEq, "off", "PSGEQ%20OFF"),
        (SwitchKind::HeadphoneEq, "on", "PSHEQ%20ON"),
        (SwitchKind::DialogLevelAdjust, "on", "PSDIL%20ON"),
        (SwitchKind::FrontHeight, "off", "PSFH:OFF"),
        (SwitchKind::AutoFlagDetect, "on", "PSAFD%20ON"),
        (SwitchKind::TactileTransducer, "on", "SSTTR%20ON"),
        (SwitchKind::ImaxSubwooferMode, "off", "PSIMAXSWM%20OFF"),
    ] {
        assert_eq!(
            vec![expected.to_owned()],
            sent_without_dirac(switch(kind), cmd, None).await,
            "{kind:?} {cmd}"
        );
    }
}

/// The commands of each kind that change a speaker setting.
fn speaker_cases() -> Vec<OwnedCase> {
    let switch = |kind| EntityKind::Switch(kind);
    let number = |kind| EntityKind::Number(kind);
    let set = || Some(params(&json!({ "value": -1.5 })));
    let mut cases = vec![
        (switch(SwitchKind::Subwoofer), "off", None),
        (switch(SwitchKind::SubwooferLevelAdjust), "on", None),
        (switch(SwitchKind::SubwooferLevelAdjust), "off", None),
        (switch(SwitchKind::FrontHeight), "on", None),
        (switch(SwitchKind::FrontHeight), "off", None),
        (switch(SwitchKind::DialogLevelAdjust), "on", None),
        (switch(SwitchKind::DialogLevelAdjust), "off", None),
        (number(NumberKind::Subwoofer1Level), "set_value", set()),
        (number(NumberKind::Subwoofer2Level), "increment", None),
        (number(NumberKind::Subwoofer3Level), "decrement", None),
        (number(NumberKind::Subwoofer4Level), "set_value", set()),
        (number(NumberKind::CenterLevel), "set_value", set()),
        (number(NumberKind::CenterLevel), "increment", None),
        (number(NumberKind::DialogLevel), "set_value", set()),
        (number(NumberKind::DialogLevel), "decrement", None),
        (number(NumberKind::BassSync), "increment", None),
        (EntityKind::MediaPlayer, "SUBWOOFER_OFF", None),
        (EntityKind::MediaPlayer, "FRONT_LEFT_UP", None),
        (EntityKind::MediaPlayer, "PSSWR OFF", None),
    ];
    for command in [
        // Simple commands.
        "SUBWOOFER_OFF",
        "SUBWOOFER_TOGGLE",
        "SUBWOOFER_LEVEL_ADJUST_ON",
        "SUBWOOFER_LEVEL_ADJUST_OFF",
        "SUBWOOFER_LEVEL_ADJUST_TOGGLE",
        "SUBWOOFER1_LEVEL_UP",
        "SUBWOOFER4_LEVEL_DOWN",
        "SUB1_UP",
        "SUB2_DOWN",
        "FRONT_LEFT_UP",
        "CENTER_DOWN",
        "SURROUND_BACK_RIGHT_UP",
        "TOP_SURROUND_DOWN",
        "CHANNEL_VOLUMES_RESET",
        "FRONT_HEIGHT_ON",
        "FRONT_HEIGHT_OFF",
        "FRONT_HEIGHT_TOGGLE",
        "SURROUND_BACK_MODE_OFF",
        "SURROUND_BACK_MODE_MATRIX_ON",
        "BASS_SYNC_UP",
        "BASS_SYNC_DOWN",
        "DIALOG_LEVEL_UP",
        "DIALOG_LEVEL_ADJUST_ON",
        "DIALOG_LEVEL_ADJUST_OFF",
        "DIALOG_LEVEL_ADJUST_TOGGLE",
        // Text for the receiver.
        "PSSWR OFF",
        "cvsw  off",
        "PSSWR OFFX",
        "CVFL 50",
        "CVSW2 UP",
        "PSSWL 50",
        "PSSWL ON",
        "PSCLV 505",
        "PSFH:ON",
        "PSSB:OFF",
        "PSBSC 08",
        "PSDIL ON",
        "psdil up",
        // A text with a value before the `?` is not a query.
        "PSSWR OFF?",
        "CVFL 50?",
    ] {
        let params = params(&json!({ "command": command }));
        cases.push((EntityKind::Remote, "send_cmd", Some(params)));
    }
    cases
}

/// The fake receiver has no telnet, so it never reports its Dirac Live filter. A receiver with
/// Dirac Live in the setup then gets no command that changes a speaker setting: the answer is OK
/// and nothing is sent.
#[tokio::test]
async fn speaker_settings_are_refused_while_the_dirac_filter_is_not_known() {
    let fake = Fake::start(true).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let known = fake.commands().len();
    for (kind, cmd, params) in speaker_cases() {
        let msg = Command::api(kind, cmd, params.clone());
        let result = run(&avr, None, &cfg(), &Expected::default(), &Job::single(msg)).await;
        assert_eq!(
            Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
            result,
            "{kind:?} {cmd} {params:?}"
        );
        assert!(result.is_err_and(|e| e.answers_ok()));
    }
    // The state of each switch is not known: a toggle gets the reason of the filter, not the one
    // of the switch state.
    for kind in [
        SwitchKind::Subwoofer,
        SwitchKind::SubwooferLevelAdjust,
        SwitchKind::FrontHeight,
        SwitchKind::DialogLevelAdjust,
    ] {
        let msg = Command::api(EntityKind::Switch(kind), "toggle", None);
        let result = run(&avr, None, &cfg(), &Expected::default(), &Job::single(msg)).await;
        assert_eq!(
            Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
            result,
            "{kind:?}"
        );
    }
    // A switch that is no speaker setting gets the reason of its unknown state.
    let msg = Command::api(EntityKind::Switch(SwitchKind::CinemaEq), "toggle", None);
    assert_eq!(
        Err(ServiceError::Blocked(BlockReason::State(
            "The state of the switch is not known"
        ))),
        run(&avr, None, &cfg(), &Expected::default(), &Job::single(msg)).await
    );
    assert_eq!(known, fake.commands().len(), "{:?}", fake.commands());
}

/// The setup of a receiver can lack the Dirac Live flag. The device information of the receiver
/// then decides.
#[tokio::test]
async fn a_receiver_that_lists_dirac_live_is_checked_without_the_flag_of_the_setup() {
    let fake = Fake::start_with_dirac().await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    assert!(avr.avr().info().dirac_live);
    let known = fake.commands().len();
    for flag in [Some(false), None] {
        let cfg = DeviceConfig {
            is_dirac_supported: flag,
            ..cfg()
        };
        for (kind, cmd, params) in speaker_cases() {
            let msg = Command::api(kind, cmd, params.clone());
            let result = run(&avr, None, &cfg, &Expected::default(), &Job::single(msg)).await;
            assert_eq!(
                Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
                result,
                "{flag:?} {kind:?} {cmd} {params:?}"
            );
        }
    }
    assert_eq!(known, fake.commands().len(), "{:?}", fake.commands());
}

/// A sequence ends at a refused command, also in a repeat.
#[tokio::test]
async fn a_sequence_ends_at_a_speaker_setting_while_the_dirac_filter_is_not_known() {
    for name in [
        "SUBWOOFER_OFF",
        "SUBWOOFER_TOGGLE",
        "FRONT_HEIGHT_TOGGLE",
        "FRONT_LEFT_UP",
        "PSSWR OFF",
        "PSSWL 50",
    ] {
        let fake = Fake::start(true).await;
        let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
        let run = remote_run(&json!({ "sequence": ["cursor_up", name], "repeat": 2 }));
        let lock = tokio::sync::Mutex::new(());
        let (stop_tx, stop) = watch::channel(());
        let known = fake.commands().len();
        let stops = (stop, &stop_tx);
        let result = run_steps(&avr, None, &cfg(), &Expected::default(), &run, &lock, stops).await;
        assert_eq!(
            Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
            result,
            "{name}"
        );
        assert_eq!(vec!["MNCUP".to_owned()], fake.commands()[known..], "{name}");
    }
}

/// Subwoofer on, the speaker presets, the effect speaker selection and the tactile channel
/// change no speaker setting of the rule: they are sent while the Dirac Live filter is not known.
/// A query needs telnet, see
/// `speaker_settings_are_refused_while_a_dirac_filter_is_active` of the actor.
#[tokio::test]
async fn subwoofer_on_and_speaker_presets_are_sent_while_the_dirac_filter_is_not_known() {
    let simple = |command: &str| Some(params(&json!({ "command": command })));
    for (kind, cmd, params, expected) in [
        (
            EntityKind::Switch(SwitchKind::Subwoofer),
            "on",
            None,
            "PSSWR%20ON",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("SUBWOOFER_ON"),
            "PSSWR%20ON",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("PSSWR ON"),
            "PSSWR%20ON",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("CVSW ON"),
            "CVSW%20ON",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("SPEAKER_PRESET_2"),
            "SPPR%202",
        ),
        (EntityKind::Remote, "send_cmd", simple("SPPR 1"), "SPPR%201"),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("EFFECT_SPEAKER_SELECTION_FRONT_HEIGHT"),
            "PSSP:FH",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("PSSP:OFF"),
            "PSSP:OFF",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("CVTTR ON"),
            "CVTTR%20ON",
        ),
    ] {
        assert_eq!(
            vec![expected.to_owned()],
            sent(kind, cmd, params.as_ref()).await,
            "{kind:?} {cmd} {params:?}"
        );
    }
}

/// A command of the driver that selects a Dirac Live filter slot sets the filter mark: the state
/// has the filter of before until the receiver reports the slot. Filter off and the filter query
/// set no mark.
#[tokio::test]
async fn only_a_filter_slot_select_sets_the_filter_mark() {
    let simple = |command: &str| Some(params(&json!({ "command": command })));
    let option = |text: &str| Some(params(&json!({ "option": text })));
    let (remote, select) = (
        EntityKind::Remote,
        EntityKind::Select(SelectKind::DiracFilter),
    );
    for (kind, cmd, params, line, marked) in [
        (
            remote,
            "send_cmd",
            simple("DIRAC_LIVE_FILTER_SLOT1"),
            "PSDIRAC%201",
            true,
        ),
        (
            remote,
            "send_cmd",
            simple("DIRAC_LIVE_FILTER_SLOT2"),
            "PSDIRAC%202",
            true,
        ),
        (
            remote,
            "send_cmd",
            simple("DIRAC_LIVE_FILTER_SLOT3"),
            "PSDIRAC%203",
            true,
        ),
        (remote, "send_cmd", simple("PSDIRAC 2"), "PSDIRAC%202", true),
        // Text is sent as it is, without the spaces at its end. Spaces and the case do not
        // count for the mark.
        (
            remote,
            "send_cmd",
            simple(" psdirac 2 "),
            "%20psdirac%202",
            true,
        ),
        (
            select,
            "select_option",
            option("Slot 3"),
            "PSDIRAC%203",
            true,
        ),
        // Without a current option, the first option is slot 1 and the last one is off. A step
        // forward gives the first option and a step back the last one.
        (select, "select_first", None, "PSDIRAC%201", true),
        (select, "select_next", None, "PSDIRAC%201", true),
        (
            remote,
            "send_cmd",
            simple("DIRAC_LIVE_FILTER_OFF"),
            "PSDIRAC%20OFF",
            false,
        ),
        (
            remote,
            "send_cmd",
            simple("PSDIRAC OFF"),
            "PSDIRAC%20OFF",
            false,
        ),
        // A query needs telnet: nothing is sent.
        (remote, "send_cmd", simple("PSDIRAC ?"), "", false),
        (
            select,
            "select_option",
            option("Off"),
            "PSDIRAC%20OFF",
            false,
        ),
        (select, "select_last", None, "PSDIRAC%20OFF", false),
        (select, "select_previous", None, "PSDIRAC%20OFF", false),
    ] {
        let fake = Fake::start_with_dirac().await;
        let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
        let expected = Expected::default();
        let known = fake.commands().len();
        let msg = Command::api(kind, cmd, params.clone());
        let result = run(&avr, None, &cfg(), &expected, &Job::single(msg)).await;
        let commands = fake.commands().split_off(known);
        let name = format!("{kind:?} {cmd} {params:?}: {result:?} {commands:?}");
        if line.is_empty() {
            assert!(commands.is_empty(), "{name}");
        } else {
            assert!(result.is_ok(), "{name}");
            assert_eq!(vec![line.to_owned()], commands, "{name}");
        }
        assert_eq!(marked, expected.filter.is_set(), "{name}");
    }
}

/// The selects of the select entity that set the filter mark tell when their send has ended, as
/// the actions do: a speaker preset, a Dirac Live filter slot, and after the start a source. A
/// source select before the end of the start and filter off set no mark. An option that is not
/// valid sends nothing, sets no mark and tells nothing.
#[tokio::test]
async fn the_selects_that_set_the_filter_mark_tell_when_their_send_has_ended() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let fake = Fake::start_with_dirac().await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let cfg = cfg();
    let state = avr.avr().snapshot();
    let sources = select::choices(&command_view(&state, &cfg), SelectKind::InputSource);
    let source = sources.options.first().expect("a source").as_str();
    // The kind, the option, the start has ended, the option is sent, the mark is set.
    for (kind, text, started, sent, marked) in [
        (SelectKind::SpeakerPreset, "2", false, true, true),
        (SelectKind::SpeakerPreset, "3", false, false, false),
        (SelectKind::SpeakerPreset, "", true, false, false),
        (SelectKind::DiracFilter, "Slot 1", false, true, true),
        (SelectKind::DiracFilter, "Off", true, true, false),
        (SelectKind::DiracFilter, "Slot 9", true, false, false),
        (SelectKind::InputSource, source, false, true, false),
        (SelectKind::InputSource, source, true, true, true),
        (
            SelectKind::InputSource,
            "No such source",
            true,
            false,
            false,
        ),
    ] {
        let expected = Expected::default();
        let told = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&told);
        expected.tell_marks(move || {
            count.fetch_add(1, Ordering::Relaxed);
        });
        if started {
            expected.start_ended();
        }
        let known = fake.commands().len();
        let option = params(&json!({ "option": text }));
        let msg = Command::api(EntityKind::Select(kind), "select_option", Some(option));
        let result = run(&avr, None, &cfg, &expected, &Job::single(msg)).await;
        let commands = fake.commands().split_off(known);
        let name = format!("{kind:?} {text:?} {started}: {result:?} {commands:?}");
        if sent {
            assert!(result.is_ok(), "{name}");
            assert_eq!(1, commands.len(), "{name}");
        } else {
            let unknown = matches!(result, Err(ServiceError::Blocked(BlockReason::Text(_))));
            assert!(unknown, "{name}");
            assert!(commands.is_empty(), "{name}");
        }
        assert_eq!(marked, expected.filter.is_set(), "{name}");
        assert_eq!(usize::from(marked), told.load(Ordering::Relaxed), "{name}");
    }
}

/// A receiver without Dirac Live gets the commands that change a speaker setting.
#[tokio::test]
async fn speaker_settings_are_sent_to_a_receiver_without_dirac() {
    let simple = |command: &str| Some(params(&json!({ "command": command })));
    let set = Some(params(&json!({ "value": -1.5 })));
    for (kind, cmd, params, expected) in [
        (
            EntityKind::Switch(SwitchKind::Subwoofer),
            "off",
            None,
            "PSSWR%20OFF",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("SUBWOOFER_OFF"),
            "PSSWR%20OFF",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("PSSWR OFF"),
            "PSSWR%20OFF",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("FRONT_LEFT_UP"),
            "CVFL%20UP",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("SUBWOOFER_LEVEL_ADJUST_ON"),
            "PSSWL%20ON",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("FRONT_HEIGHT_ON"),
            "PSFH:ON",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("SURROUND_BACK_MODE_OFF"),
            "PSSB:OFF",
        ),
        (
            EntityKind::Remote,
            "send_cmd",
            simple("EFFECT_SPEAKER_SELECTION_FRONT_HEIGHT"),
            "PSSP:FH",
        ),
        (
            EntityKind::Number(NumberKind::Subwoofer1Level),
            "set_value",
            set,
            "PSSWL%20485",
        ),
        (
            EntityKind::Number(NumberKind::CenterLevel),
            "increment",
            None,
            "PSCLV%20UP",
        ),
        (EntityKind::MediaPlayer, "CVFL 50", None, "CVFL%2050"),
    ] {
        let (result, commands) =
            send_with(&without_dirac(), true, kind, cmd, params.as_ref()).await;
        result.expect("the command works");
        assert_eq!(vec![expected.to_owned()], commands, "{kind:?} {cmd}");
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

/// The fake receiver reports none of these values.
#[tokio::test]
async fn the_sound_numbers_send_their_values() {
    use NumberKind as N;
    for (kind, value, expected) in [
        (N::CenterLevel, json!(0.5), "PSCLV%20505"),
        (N::CenterLevel, json!(-20), "PSCLV%2038"),
        (N::DialogControl, json!(4), "PSDIC%2004"),
        // The receiver counts the LFE level as dB below 0 dB.
        (N::LfeLevel, json!(-3), "PSLFE%2003"),
        (N::LfeLevel, json!(5), "PSLFE%2000"),
        (N::BassSync, json!(5.4), "PSBSC%2005"),
        (N::AudioDelay, json!(120), "PSDELAY%20120"),
        (N::AudioDelay, json!(900), "PSDELAY%20500"),
    ] {
        let set = params(&json!({ "value": value }));
        let commands = sent_without_dirac(EntityKind::Number(kind), "set_value", Some(&set)).await;
        assert_eq!(vec![expected.to_owned()], commands, "{kind:?} {value}");
    }
    // One step is counted by the receiver.
    for (kind, cmd, expected) in [
        (N::CenterLevel, "increment", "PSCLV%20UP"),
        (N::CenterLevel, "decrement", "PSCLV%20DOWN"),
        (N::DialogControl, "increment", "PSDIC%20UP"),
        (N::DialogControl, "decrement", "PSDIC%20DOWN"),
        (N::LfeLevel, "increment", "PSLFE%20UP"),
        (N::LfeLevel, "decrement", "PSLFE%20DOWN"),
        (N::BassSync, "increment", "PSBSC%20UP"),
        (N::BassSync, "decrement", "PSBSC%20DOWN"),
        (N::AudioDelay, "increment", "PSDELAY%20UP"),
        (N::AudioDelay, "decrement", "PSDELAY%20DOWN"),
    ] {
        let commands = sent_without_dirac(EntityKind::Number(kind), cmd, None).await;
        assert_eq!(vec![expected.to_owned()], commands, "{kind:?} {cmd}");
    }
}

/// The fake receiver does not report the level adjust of the subwoofer and dialog levels. A
/// receiver without the setting does the same, so the driver sends only the level change.
#[tokio::test]
async fn a_level_with_an_unknown_level_adjust_sends_only_the_change() {
    use NumberKind as N;
    let set = params(&json!({ "value": -1.5 }));
    for (kind, expected) in [
        (N::Subwoofer1Level, "PSSWL%20485"),
        (N::Subwoofer2Level, "PSSWL2%20485"),
        (N::Subwoofer3Level, "PSSWL3%20485"),
        (N::Subwoofer4Level, "PSSWL4%20485"),
    ] {
        let commands = sent_without_dirac(EntityKind::Number(kind), "set_value", Some(&set)).await;
        assert_eq!(vec![expected], commands, "{kind:?}");
    }
    let commands =
        sent_without_dirac(EntityKind::Number(N::Subwoofer2Level), "increment", None).await;
    assert_eq!(vec!["PSSWL2%20UP"], commands);
    let commands =
        sent_without_dirac(EntityKind::Number(N::Subwoofer1Level), "decrement", None).await;
    assert_eq!(vec!["PSSWL%20DOWN"], commands);
    let three = params(&json!({ "value": 3 }));
    let dialog = EntityKind::Number(N::DialogLevel);
    let commands = sent_without_dirac(dialog, "set_value", Some(&three)).await;
    assert_eq!(vec!["PSDIL%2053"], commands);
    let commands = sent_without_dirac(dialog, "increment", None).await;
    assert_eq!(vec!["PSDIL%20UP"], commands);
    let commands = sent_without_dirac(dialog, "decrement", None).await;
    assert_eq!(vec!["PSDIL%20DOWN"], commands);
}

/// A step above one step of the number needs the value. The fake receiver does not report it, so
/// nothing is sent.
#[tokio::test]
async fn a_larger_step_of_a_sound_number_with_an_unknown_value_sends_nothing() {
    use NumberKind as N;
    let two = params(&json!({ "step": 2 }));
    for kind in [
        N::Subwoofer1Level,
        N::DialogLevel,
        N::CenterLevel,
        N::DialogControl,
        N::LfeLevel,
        N::BassSync,
        N::AudioDelay,
    ] {
        for cmd in ["increment", "decrement"] {
            let (result, commands) = send_with(
                &without_dirac(),
                true,
                EntityKind::Number(kind),
                cmd,
                Some(&two),
            )
            .await;
            assert!(
                matches!(result, Err(ServiceError::Blocked(_))),
                "{kind:?} {cmd}: {result:?}"
            );
            assert!(commands.is_empty(), "{kind:?} {cmd}: {commands:?}");
        }
    }
}

/// A receiver can list a narrower range than the range of the number. A value outside it is
/// refused by the library: nothing is sent.
#[tokio::test]
async fn a_value_outside_the_range_that_the_receiver_lists_sends_nothing() {
    let fake = Fake::start_with_info(
        b"<Device_Info><CommApiVers>0301</CommApiVers><ModelName>AVR-X1700H</ModelName>\
        <DeviceZones>2</DeviceZones><MacAddress>0123456789AB</MacAddress>\
        <DeviceCapabilities><Setup><AudioDelay><MinValue>0</MinValue><MaxValue>200</MaxValue>\
        <StepValue>1</StepValue></AudioDelay></Setup></DeviceCapabilities></Device_Info>",
    )
    .await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let set = async |value: u16| {
        let params = params(&json!({ "value": value }));
        let kind = EntityKind::Number(NumberKind::AudioDelay);
        let msg = Command::api(kind, "set_value", Some(params));
        run(&avr, None, &cfg(), &Expected::default(), &Job::single(msg)).await
    };
    let known = fake.commands().len();
    let result = set(300).await;
    assert!(
        matches!(result, Err(ServiceError::Blocked(_))),
        "{result:?}"
    );
    assert!(result.is_err_and(|e| e.answers_ok()));
    assert_eq!(known, fake.commands().len());
    set(150).await.expect("a value in the range");
    assert_eq!(vec!["PSDELAY%20150".to_owned()], fake.commands()[known..]);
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
    let view = command_view(&state, &cfg);
    let fake = Fake::start(true).await;
    let avr = fake.avr().await;
    let marks = Expected::default();
    for (label, expected) in [("TV (KITCHEN)", "SIKITCHEN"), ("TV (GAME)", "SIGAME")] {
        let known = fake.commands().len();
        let result =
            select::select_option(&avr, &view, &marks, SelectKind::InputSource, label).await;
        assert!(result.is_ok(), "{label}: {result:?}");
        assert_eq!(
            vec![expected.to_owned()],
            fake.commands()[known..],
            "{label}"
        );
    }
    let result = select::select_option(&avr, &view, &marks, SelectKind::InputSource, "TV").await;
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
            Err(ServiceError::Blocked(BlockReason::Text(
                r#"Unknown option: "Nonsense""#.into()
            ))),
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
    let cases: [Case<'_>; 7] = [
        (EntityKind::Switch(SwitchKind::Subwoofer), "off", None),
        (EntityKind::Switch(SwitchKind::CinemaEq), "on", None),
        (
            EntityKind::Number(NumberKind::Subwoofer1Level),
            "set_value",
            Some(&set),
        ),
        (
            EntityKind::Number(NumberKind::DialogLevel),
            "increment",
            None,
        ),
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
            Err(ServiceError::Blocked(BlockReason::State(
                "No option to select"
            ))),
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
    let view = command_view(&state, &cfg);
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
    let view = command_view(&state, &cfg);
    let list = media_player::attributes(&view)
        .source_list
        .expect("source list");
    assert!(list.iter().any(|s| s == "CD"), "{list:?}");
    assert!(!list.iter().any(|s| s == "Source"), "{list:?}");
    assert!(!list.iter().any(|s| s == "SOURCE"), "{list:?}");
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
/// the lock, then the lock is free. It gets the sender of `stop` and the one of `sends`. The
/// sender that `end` returns lives until the run ends. Returns the result of the run and the
/// commands that the receiver got.
async fn steps_after_wait(
    end: impl FnOnce(watch::Sender<()>, &watch::Sender<()>) -> Option<watch::Sender<()>>,
) -> (Option<u64>, Vec<String>) {
    let fake = Fake::start(true).await;
    let avr = crate::device::discovery::GatedAvr::from(fake.avr().await);
    let run = cursor_up_run(0);
    let lock = tokio::sync::Mutex::new(());
    let (stop_tx, stop) = watch::channel(());
    let (sends, _) = watch::channel(());
    let (cfg, expected) = (cfg(), Expected::default());
    let held = lock.lock().await;
    let steps = run_steps(&avr, None, &cfg, &expected, &run, &lock, (stop, &sends));
    let release = async {
        tokio::task::yield_now().await;
        let kept = end(stop_tx, &sends);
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
    let (stopped, commands) = steps_after_wait(|stop, _| Some(stop)).await;
    assert_eq!(None, stopped);
    assert_eq!(3, commands.len(), "{commands:?}");
}

/// A new value of `sends` while the first step waits for the lock does not stop the run: the run
/// subscribes to `sends` when that step has the lock.
#[tokio::test]
async fn a_new_value_of_sends_while_the_run_waits_for_the_lock_does_not_stop_it() {
    let (stopped, commands) = steps_after_wait(|stop, sends| {
        sends.send_replace(());
        Some(stop)
    })
    .await;
    assert_eq!(None, stopped);
    assert_eq!(3, commands.len(), "{commands:?}");
}

#[tokio::test]
async fn a_stop_while_the_run_waits_for_the_lock_sends_nothing() {
    let result = steps_after_wait(|stop, _| {
        stop.send_replace(());
        Some(stop)
    })
    .await;
    assert_eq!((Some(0), Vec::new()), result);
}

#[tokio::test]
async fn a_run_ends_when_the_stop_sender_is_dropped() {
    assert_eq!((Some(0), Vec::new()), steps_after_wait(|_, _| None).await);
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
    let steps = run_steps(&avr, None, &cfg, &expected, &run, &lock, (stop, &stop_tx));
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
    let steps = run_steps(&avr, None, &cfg, &expected, &run, &lock, (stop, &stop_tx));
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
    let steps = run_steps(&avr, None, &cfg, &expected, &run, &lock, (stop, &stop_tx));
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
    let view = command_view(&state, &cfg);
    let fake = Fake::start(true).await;
    let avr = fake.avr().await;
    let known = fake.commands().len();
    let expected = Expected::default();
    let result =
        select::select_option(&avr, &view, &expected, SelectKind::TunerPreset, "Preset 1").await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(vec!["TPANA1"], fake.commands()[known..]);
}
