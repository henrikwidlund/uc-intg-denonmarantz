// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of commands and remote runs against a fake receiver.

use super::DenonActor;
use super::command::{Failure, MAX_WAITING_CMDS, NotSent, Resend, send_again, send_command};
use super::ctx::Ctx;
use super::ctx::tests::ready_rx;
use super::tests::Event;
use super::tests::test_hooks::{
    CommandLockFree, CurrentAvr, HoldCommandLock, LoseChanges, LoseConnection, WaitingCommands,
    Wants,
};
use super::tests::{
    QUICK, Rig, Run, RunCtx, after_the_extra_values, answers_all, avr_on, cfg, changes_count,
    closed_port, collector, end_connect, entity_state, local, lock_free, media_state, open,
    own_addr, rig, rig_on, rig_on_timeout, rig_with, send_cmd,
    setup_change_during_the_disconnect_wait, status_count, stored_info, until_quiet,
    with_dirac_off,
};
use crate::config_store::{DeviceConfig, VolumeStep};
use crate::device::discovery::{self, GatedAvr};
use crate::device::{Command, DeviceMsg, DeviceStatus, commands};
use crate::entities::{EntityKind, SelectKind, SwitchKind};
use crate::errors::{BlockReason, ServiceError};
use crate::test_support::{Fake, WAIT_LIMIT, quick_http, until, until_async};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time::Instant;

/// A receiver with a Dirac filter selected: it ignores the tone control.
fn with_a_dirac_filter(line: &str) -> Vec<String> {
    if line == "PSDIRAC ?" {
        vec!["PSDIRAC 2".into()]
    } else {
        answers_all(line)
    }
}

#[tokio::test]
async fn a_command_sends_only_the_media_player_and_only_when_the_pause_changes() {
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
        // The new source reads the digital codec again later. Its answer sends the entities of the
        // digital codec.
        until("the codec after the source", || {
            rig.telnet.count("DC?") >= 2
        })
        .await;
        until_quiet(&rig.events).await;
        let command = |cmd_id: &str| Command::api(EntityKind::MediaPlayer, cmd_id, None);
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
        let Some(Event::Changes { changes, .. }) = events.last() else {
            panic!("no entity update");
        };
        let kinds: Vec<EntityKind> = changes.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(vec![EntityKind::MediaPlayer], kinds);
    })
    .await;
}

#[tokio::test]
async fn a_late_sequence_does_not_start() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        let remote = |cmd_id: &str, params: Option<Value>| {
            Command::api(
                EntityKind::Remote,
                cmd_id,
                params.and_then(|p| p.as_object().cloned()),
            )
        };
        let params = serde_json::json!({ "sequence": ["cursor_up"], "repeat": 10, "delay": 200 });
        // A run after its deadline does not start.
        let late = Command {
            deadline: Instant::now(),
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
    })
    .await;
}

/// A rig with a remote run of 10 `cursor_up` steps, 200 ms apart, after its first step.
async fn run_in_progress() -> Rig {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    rig.telnet.send("PWON");
    let params = serde_json::json!({ "sequence": ["cursor_up"], "repeat": 10, "delay": 200 });
    let run = Command::api(
        EntityKind::Remote,
        "send_cmd_sequence",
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
#[tokio::test]
async fn a_disconnect_stops_a_remote_run_in_progress() {
    local(async {
        let rig = run_in_progress().await;
        let avr = rig
            .actor
            .send(CurrentAvr)
            .await
            .expect("send")
            .expect("connected");
        let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
        rig.actor.do_send(DeviceMsg::Disconnect);
        until("disconnected", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
        })
        .await;
        the_run_has_ended(&rig).await;
        until("the receiver is dropped", || avr.upgrade().is_none()).await;
    })
    .await;
}

#[tokio::test]
async fn a_lost_connection_stops_a_remote_run_in_progress() {
    local(async {
        let rig = run_in_progress().await;
        rig.actor.send(LoseConnection).await.expect("send");
        the_run_has_ended(&rig).await;
    })
    .await;
}

/// The repeat count repeats the whole sequence: `[A, B]` twice is `A B A B`.
#[tokio::test]
async fn a_repeated_sequence_sends_the_whole_sequence_again() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        let params = serde_json::json!({ "sequence": ["cursor_up", "cursor_down"], "repeat": 2 });
        let run = Command::api(
            EntityKind::Remote,
            "send_cmd_sequence",
            params.as_object().cloned(),
        );
        rig.actor.send(run).await.expect("send").expect("run");
        until("all steps", || rig.telnet.count("MNCDN") == 2).await;
        let steps: Vec<String> = rig
            .telnet
            .received()
            .into_iter()
            .filter(|l| l == "MNCUP" || l == "MNCDN")
            .collect();
        assert_eq!(["MNCUP", "MNCDN", "MNCUP", "MNCDN"], steps.as_slice());
    })
    .await;
}

/// A single press before a run does not stop the run.
#[tokio::test]
async fn a_command_before_a_run_does_not_stop_it() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        let press = serde_json::json!({ "command": "cursor_down" });
        let press = Command::api(EntityKind::Remote, "send_cmd", press.as_object().cloned());
        rig.actor.do_send(press);
        rig.actor
            .send(cursor_up_sequence())
            .await
            .expect("send")
            .expect("run");
        until("the press and the 3 steps", || {
            rig.telnet.count("MNCDN") == 1 && mncup_sent(&rig) == 3
        })
        .await;
    })
    .await;
}

/// One run at a time for each receiver.
#[tokio::test]
async fn a_new_remote_run_stops_the_run_in_progress() {
    local(async {
        let rig = run_in_progress().await;
        let params = serde_json::json!({ "sequence": ["cursor_down"], "repeat": 2 });
        let run = Command::api(
            EntityKind::Remote,
            "send_cmd_sequence",
            params.as_object().cloned(),
        );
        rig.actor.send(run).await.expect("send").expect("run");
        until("the new run", || rig.telnet.count("MNCDN") == 2).await;
        the_run_has_ended(&rig).await;
    })
    .await;
}

/// Any new command ends the run, also a single press of the remote or the media player, and one
/// without an answer channel, as the handlers send it.
#[tokio::test]
async fn a_single_command_stops_the_run_in_progress() {
    local(async {
        let command = serde_json::json!({ "command": "cursor_down" });
        let presses = [
            (
                Command::api(EntityKind::Remote, "send_cmd", command.as_object().cloned()),
                "MNCDN",
            ),
            (
                Command::api(EntityKind::MediaPlayer, "volume_up", None),
                "MVUP",
            ),
        ];
        for (press, line) in presses {
            let rig = run_in_progress().await;
            rig.actor.do_send(press);
            until("the press", || rig.telnet.count(line) == 1).await;
            the_run_has_ended(&rig).await;
        }
    })
    .await;
}

/// A command whose deadline has passed does nothing, so the run goes on.
#[tokio::test]
async fn a_late_command_does_not_stop_the_run() {
    local(async {
        let rig = run_in_progress().await;
        let late = Command {
            deadline: Instant::now(),
            ..Command::api(EntityKind::MediaPlayer, "volume_up", None)
        };
        let answer = rig.actor.send(late).await.expect("send");
        assert_eq!(Err(ServiceError::Timeout), answer);
        until("all steps", || rig.telnet.count("MNCUP") == 10).await;
        assert_eq!(0, rig.telnet.count("MVUP"));
    })
    .await;
}

/// A press-and-hold command of the remote entity, as the handler sends it.
fn held(cmd: ucr_integration::entity::RemoteCommand) -> Command {
    let cmd = crate::entities::command::EntityCommand::PressAndHold(cmd);
    Command::from_entity(cmd).unwrap_or_else(|(name, e)| panic!("{name}: {e}"))
}

/// The hold of the button of `command`.
fn hold(command: &str) -> Command {
    use ucr_integration::entity::{EntityKind as _, Remote};
    held(Remote::held(command.into(), None).expect("a hold"))
}

/// The release of a hold, and a stop while nothing is held: both end the runs.
fn hold_ends() -> [Command; 2] {
    use ucr_integration::entity::{EntityKind as _, ReleaseReason, Remote};
    let release = Remote::held("volume_down".into(), Some(ReleaseReason::Released));
    let stop = Remote::parse_command("stop_send", serde_json::Map::new());
    [
        held(release.expect("a release")),
        held(stop.expect("a stop")),
    ]
}

/// A rig with the receiver on and a hold of `volume_down` that has sent its first repeats.
async fn hold_in_progress() -> Rig {
    hold_in_progress_of(hold("volume_down")).await
}

/// A press-and-hold command of `volume_down` of the media player, as the handler sends it: the
/// hold, or the release for `release`.
fn media_player_held(release: Option<ucr_integration::entity::ReleaseReason>) -> Command {
    use ucr_integration::entity::{EntityKind as _, MediaPlayer};
    let cmd = MediaPlayer::held("volume_down".into(), release).expect("a hold or a release");
    let cmd = crate::entities::command::EntityCommand::MediaPlayerPressAndHold(cmd);
    Command::from_entity(cmd).unwrap_or_else(|(name, e)| panic!("{name}: {e}"))
}

/// [`hold_in_progress`] with `hold`, a hold of `volume_down` of any entity.
async fn hold_in_progress_of(hold: Command) -> Rig {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    rig.telnet.send("PWON");
    let before = rig.telnet.count("MVDOWN");
    rig.actor.send(hold).await.expect("send").expect("hold");
    until("the first send and 3 repeats", || {
        rig.telnet.count("MVDOWN") >= before + 4
    })
    .await;
    rig
}

/// The hold of [`hold_in_progress`] sends no more steps. One send can be on its way.
async fn the_hold_has_ended(rig: &Rig) {
    let stopped = rig.telnet.count("MVDOWN");
    // Time for repeats that must not come.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        rig.telnet.count("MVDOWN") <= stopped + 1,
        "the hold goes on"
    );
}

/// A held volume button repeats until its release, and until a stop of the Remote.
#[tokio::test]
async fn a_held_button_repeats_until_the_release_or_a_stop() {
    local(async {
        for end in hold_ends() {
            let rig = hold_in_progress().await;
            let answer = rig.actor.send(end).await.expect("send");
            assert_eq!(Ok(()), answer);
            the_hold_has_ended(&rig).await;
        }
    })
    .await;
}

/// A held volume button of the media player repeats until its release.
#[tokio::test]
async fn a_held_media_player_button_repeats_until_the_release() {
    local(async {
        let rig = hold_in_progress_of(media_player_held(None)).await;
        let release = media_player_held(Some(ucr_integration::entity::ReleaseReason::Released));
        let answer = rig.actor.send(release).await.expect("send");
        assert_eq!(Ok(()), answer);
        the_hold_has_ended(&rig).await;
    })
    .await;
}

/// A new command, a `Disconnect` and a lost connection end the hold.
#[tokio::test]
async fn a_new_command_or_a_disconnect_ends_the_hold() {
    local(async {
        let rig = hold_in_progress().await;
        rig.actor.do_send(media_command("cursor_up"));
        until("the new command", || rig.telnet.count("MNCUP") == 1).await;
        the_hold_has_ended(&rig).await;

        let rig = hold_in_progress().await;
        let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
        rig.actor.do_send(DeviceMsg::Disconnect);
        until("disconnected", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
        })
        .await;
        the_hold_has_ended(&rig).await;

        let rig = hold_in_progress().await;
        rig.actor.send(LoseConnection).await.expect("send");
        the_hold_has_ended(&rig).await;

        // A connect right after the `Disconnect` keeps the connection: no close ends the hold,
        // the `Disconnect` itself does.
        let rig = hold_in_progress().await;
        let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
        rig.actor.do_send(DeviceMsg::Disconnect);
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        the_hold_has_ended(&rig).await;
        assert_eq!(
            disconnected,
            status_count(&rig.events, DeviceStatus::Disconnected),
            "the connection was kept"
        );
    })
    .await;
}

/// A hold right after a wake-up, while the start still runs, repeats on the receiver of the
/// running connect, as its first send. A close during the start ends the repeat.
#[tokio::test]
async fn a_hold_during_the_start_repeats_until_a_close() {
    local(async {
        // Longer than the hold below.
        let (rig, connected) =
            slow_start_rig_with(Duration::from_millis(600), quick_http().request_timeout).await;
        let mvup = || sent_lines(&rig, "MVUP");
        rig.actor
            .send(hold("volume_up"))
            .await
            .expect("send")
            .expect("hold");
        until("the first send and 3 repeats", || mvup() >= 4).await;
        assert_eq!(
            connected,
            status_count(&rig.events, DeviceStatus::Connected),
            "the start still runs"
        );
        rig.actor.send(LoseConnection).await.expect("send");
        let stopped = mvup();
        // Time for repeats that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(mvup() <= stopped + 1, "the hold goes on");
    })
    .await;
}

/// A hold during the start whose receiver is replaced by another one of the same connect, as
/// after a start that failed: the repeat ends, and the start goes on.
#[tokio::test]
async fn a_hold_during_the_start_ends_when_its_receiver_is_replaced() {
    local(async {
        let (rig, connected) = reads_held_start_rig().await;
        let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
        let mvup = || sent_lines(&rig, "MVUP");
        rig.actor
            .send(hold("volume_up"))
            .await
            .expect("send")
            .expect("hold");
        until("the first send and 2 repeats", || mvup() >= 3).await;
        let second = Fake::start(true).await;
        let other = Arc::new(avr_on(&second, second.port(), Duration::ZERO).await);
        rig.actor
            .send(RunCtx(move |act: &mut DenonActor, _: &mut Ctx<_>| {
                act.early(*act.attempt.borrow(), other);
            }))
            .await
            .expect("send");
        let stopped = mvup();
        // Time for repeats that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(mvup() <= stopped + 1, "the hold goes on");
        // No close and no end of the start ended the repeat.
        assert_eq!(
            (connected, disconnected),
            (
                status_count(&rig.events, DeviceStatus::Connected),
                status_count(&rig.events, DeviceStatus::Disconnected)
            ),
            "the start still runs"
        );
    })
    .await;
}

/// `early_end` gets a new value only when the early receiver is not used anymore: another one
/// replaces it, the start ends with another live receiver, or a close clears it.
#[tokio::test]
async fn the_early_end_comes_when_the_early_receiver_is_not_used_anymore() {
    local(async {
        let fake = Fake::start(true).await;
        let first = Arc::new(avr_on(&fake, fake.port(), Duration::ZERO).await);
        let other = Arc::new(avr_on(&fake, fake.port(), Duration::ZERO).await);
        let events = Arc::new(Mutex::new(Vec::new()));
        let act = DenonActor::new("SERIAL0000001".into(), cfg(), collector(&events));
        let mut end = act.early_end.subscribe();
        let mut ended = || {
            let changed = end.has_changed().expect("sender");
            end.mark_unchanged();
            changed
        };
        act.set_early(Some(first.clone()), None);
        assert!(!ended(), "the first early receiver");
        act.set_early(Some(first.clone()), None);
        assert!(!ended(), "the same early receiver again");
        act.set_early(Some(other.clone()), None);
        assert!(ended(), "another early receiver");
        act.set_early(None, Some(&other));
        assert!(!ended(), "the early receiver becomes the live one");
        act.set_early(Some(first.clone()), None);
        assert!(!ended(), "an early receiver after none");
        act.set_early(None, Some(&other));
        assert!(ended(), "another live receiver");
        act.set_early(Some(first), None);
        act.set_early(None, None);
        assert!(ended(), "a close");
        act.set_early(None, None);
        assert!(!ended(), "a close without an early receiver");
    })
    .await;
}

/// A hold during the start goes on when the start ends with its receiver as the live one.
#[tokio::test]
async fn a_hold_during_the_start_goes_on_after_the_start() {
    local(async {
        let (rig, connected) = reads_held_start_rig().await;
        let mvup = || sent_lines(&rig, "MVUP");
        rig.actor
            .send(hold("volume_up"))
            .await
            .expect("send")
            .expect("hold");
        until("the first send and a repeat", || mvup() >= 2).await;
        assert_eq!(
            connected,
            status_count(&rig.events, DeviceStatus::Connected),
            "the start still runs"
        );
        rig.http.reads().release();
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        let promoted = mvup();
        until("3 repeats after the start", || mvup() >= promoted + 3).await;
        let [release, _] = hold_ends();
        rig.actor
            .send(release)
            .await
            .expect("send")
            .expect("release");
        let stopped = mvup();
        // Time for repeats that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(mvup() <= stopped + 1, "the hold goes on");
    })
    .await;
}

/// A hold whose release comes before its first send ends sends its command once, without a
/// repeat. A hold of a command that does not repeat is a tap.
#[tokio::test]
async fn a_hold_sends_its_command_once_before_the_release() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        for (command, line) in [("volume_down", "MVDOWN"), ("info", "MNINF")] {
            let before = rig.telnet.count(line);
            let [release, _] = hold_ends();
            rig.actor.do_send(hold(command));
            rig.actor.do_send(release);
            until("the first send", || rig.telnet.count(line) == before + 1).await;
            // Time for repeats that must not come.
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_eq!(before + 1, rig.telnet.count(line), "{command}");
        }
    })
    .await;
}

/// An operation that does not fit the entity of the command is answered without a connect.
#[tokio::test]
async fn an_operation_of_another_entity_does_not_connect() {
    local(async {
        let events = Arc::new(Mutex::new(Vec::new()));
        let actor = DenonActor::new("SERIAL0000001".into(), cfg(), collector(&events)).start();
        let switch = Command::api(EntityKind::Switch(SwitchKind::ToneControl), "on", None);
        for kind in [EntityKind::MediaPlayer, EntityKind::Remote] {
            let command = Command {
                kind,
                ..switch.clone()
            };
            let answer = actor.send(command).await.expect("send");
            assert!(
                matches!(answer, Err(ServiceError::InternalServerError(_))),
                "{kind:?}: {answer:?}"
            );
            let state = actor.send(Wants).await.expect("send");
            assert!(!state.want, "{kind:?}");
            assert_eq!(DeviceStatus::Disconnected, state.status);
        }
    })
    .await;
}

/// The remote entity passes the media player commands on: its pause is remembered too.
#[tokio::test]
async fn a_pause_by_the_remote_entity_shows_paused() {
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
        let params = serde_json::json!({ "command": "play_pause" });
        let command = Command::api(EntityKind::Remote, "send_cmd", params.as_object().cloned());
        rig.actor.send(command).await.expect("send").expect("pause");
        until("paused", || {
            media_state(&rig.events) == Some("PAUSED".into())
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_repeated_toggle_switches_each_time() {
    local(async {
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
        let command = Command::api(EntityKind::Remote, "send_cmd", params.as_object().cloned());
        rig.actor.send(command).await.expect("send").expect("run");
        until("both steps", || {
            rig.telnet.count("PSDYNEQ ON") + rig.telnet.count("PSDYNEQ OFF") >= 2
        })
        .await;
        assert_eq!(1, rig.telnet.count("PSDYNEQ ON"));
        assert_eq!(1, rig.telnet.count("PSDYNEQ OFF"));
    })
    .await;
}

#[tokio::test]
async fn channel_up_and_down_use_the_presets_of_the_source() {
    local(async {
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
            let command = Command::api(EntityKind::MediaPlayer, cmd_id, None);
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
    })
    .await;
}

#[tokio::test]
async fn a_command_that_the_state_of_the_receiver_does_not_allow_is_blocked() {
    local(async {
        let rig = rig(with_a_dirac_filter, QUICK).await;
        let filter = EntityKind::Select(SelectKind::DiracFilter);
        until("the filter", || {
            entity_state(&rig.events, filter, "current_option") == Some(Value::from("Slot 2"))
        })
        .await;
        for kind in [SwitchKind::ToneControl, SwitchKind::AudysseyLfc] {
            let command = Command::api(EntityKind::Switch(kind), "on", None);
            // The library refuses it and sends nothing. The command handler answers OK to the
            // Remote.
            let answer = rig.actor.send(command).await.expect("send");
            assert!(
                matches!(answer, Err(ServiceError::Blocked(_))),
                "{kind:?}: {answer:?}"
            );
        }
        // Time for a line that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(0, rig.telnet.count("PSTONE CTRL ON"));
        assert_eq!(0, rig.telnet.count("PSLFC ON"));
    })
    .await;
}

/// The receiver uses the dialog level and the subwoofer levels only while their level adjust is
/// on. The driver turns it on before the change only when the receiver reported it off: a
/// receiver without the setting never reports it.
#[tokio::test]
async fn a_level_change_turns_its_level_adjust_on_only_when_it_is_reported_off() {
    use crate::entities::NumberKind;
    local(async {
        // The subwoofer levels are sent only while no Dirac Live filter is selected.
        let rig = rig(with_dirac_off, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        dirac_filter_shown(&rig, "Off").await;
        for (adjust, number, name, up) in [
            (
                SwitchKind::DialogLevelAdjust,
                NumberKind::DialogLevel,
                "PSDIL",
                "PSDIL UP",
            ),
            (
                SwitchKind::SubwooferLevelAdjust,
                NumberKind::Subwoofer2Level,
                "PSSWL",
                "PSSWL2 UP",
            ),
        ] {
            let on = format!("{name} ON");
            let shows = async |line: &str, state: &str| {
                rig.telnet.send(line);
                until(line, || {
                    entity_state(&rig.events, EntityKind::Switch(adjust), "state")
                        == Some(Value::from(state))
                })
                .await;
            };
            let increment = async |count: usize| {
                let command = Command::api(EntityKind::Number(number), "increment", None);
                rig.actor.send(command).await.expect("send").expect("step");
                until(up, || rig.telnet.count(up) >= count).await;
            };
            // Not reported: only the change is sent.
            increment(1).await;
            assert_eq!(0, rig.telnet.count(&on), "{name}");
            shows(&format!("{name} OFF"), "OFF").await;
            increment(2).await;
            assert_eq!(1, rig.telnet.count(&on), "{name}");
            let received = rig.telnet.received();
            let at = |line: &str| received.iter().rposition(|l| l == line);
            assert!(at(&on) < at(up), "{name}: {received:?}");
            shows(&on, "ON").await;
            increment(3).await;
            assert_eq!(1, rig.telnet.count(&on), "{name}");
        }
    })
    .await;
}

/// Wait until the Dirac filter select shows `filter`: the driver knows the selected filter then.
async fn dirac_filter_shown(rig: &Rig, filter: &str) {
    let select = EntityKind::Select(SelectKind::DiracFilter);
    until("the filter", || {
        entity_state(&rig.events, select, "current_option") == Some(Value::from(filter))
    })
    .await;
}

/// A rig of a receiver that is on, after the subwoofer switch shows `state` and the Dirac filter
/// select shows `filter`.
async fn speaker_rig(
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    state: &str,
    filter: &str,
) -> Rig {
    speaker_rig_on(Fake::start(true).await, answers, state, filter).await
}

/// As [`speaker_rig`], with this fake receiver.
async fn speaker_rig_on(
    http: Fake,
    answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    state: &str,
    filter: &str,
) -> Rig {
    let rig = rig_on(http, |_| cfg(), answers, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    rig.telnet.send("PWON");
    rig.telnet.send(&format!("PSSWR {state}"));
    let subwoofer = EntityKind::Switch(SwitchKind::Subwoofer);
    until("the subwoofer", || {
        entity_state(&rig.events, subwoofer, "state") == Some(Value::from(state))
    })
    .await;
    dirac_filter_shown(&rig, filter).await;
    rig
}

/// The subwoofer commands of the switch and of the remote entity, as `(name, command)`.
fn subwoofer_commands(cmd_id: &str, simple: &str) -> [(String, Command); 2] {
    [
        (
            format!("switch {cmd_id}"),
            Command::api(EntityKind::Switch(SwitchKind::Subwoofer), cmd_id, None),
        ),
        (simple.to_owned(), send_cmd(simple)),
    ]
}

/// A receiver changes its speaker settings only after a warning in its own menu while a Dirac
/// Live filter is active. So a receiver with an active filter gets no command that changes a
/// speaker setting: the answer is `Blocked`, which the command handler answers OK. Subwoofer on,
/// a speaker preset and a query are sent.
#[tokio::test]
async fn speaker_settings_are_refused_while_a_dirac_filter_is_active() {
    use crate::entities::NumberKind;
    local(async {
        let rig = speaker_rig(with_a_dirac_filter, "ON", "Slot 2").await;
        let entity = |kind, cmd: &str| (format!("{kind:?} {cmd}"), Command::api(kind, cmd, None));
        let text = |command: &str| (command.to_owned(), send_cmd(command));
        let commands = subwoofer_commands("off", "SUBWOOFER_OFF")
            .into_iter()
            .chain(subwoofer_commands("toggle", "SUBWOOFER_TOGGLE"))
            .chain([
                entity(EntityKind::Switch(SwitchKind::SubwooferLevelAdjust), "on"),
                entity(EntityKind::Switch(SwitchKind::SubwooferLevelAdjust), "off"),
                entity(EntityKind::Number(NumberKind::Subwoofer2Level), "increment"),
                entity(EntityKind::Switch(SwitchKind::DialogLevelAdjust), "on"),
                entity(EntityKind::Number(NumberKind::DialogLevel), "increment"),
                entity(EntityKind::Number(NumberKind::BassSync), "increment"),
                text("SUBWOOFER1_LEVEL_UP"),
                text("SUBWOOFER_LEVEL_ADJUST_ON"),
                text("FRONT_LEFT_UP"),
                text("SUB1_DOWN"),
                text("CVFL 50"),
                text("PSCLV 50"),
                text("PSFH:ON"),
                text("PSSB:OFF"),
                text("PSBSC 08"),
                text("PSDIL ON"),
                text("psswr off"),
                // A text with a value before the `?` is not a query.
                text("PSSWR OFF?"),
            ]);
        for (name, command) in commands {
            let answer = rig.actor.send(command).await.expect("send");
            assert_eq!(
                Err(ServiceError::Blocked(BlockReason::FilterActive)),
                answer,
                "{name}"
            );
            assert!(answer.is_err_and(|e| e.answers_ok()), "{name}");
        }
        let known = rig.telnet.received().len();
        for (name, command) in subwoofer_commands("on", "SUBWOOFER_ON").into_iter().chain([
            text("SPPR 2"),
            text("SPEAKER_PRESET_1"),
            text("PSSWR ?"),
            text("CV?"),
            // The effect speaker selection and the tactile channel are no speaker settings of
            // the rule.
            text("PSSP:FH"),
            text("CVTTR ON"),
        ]) {
            rig.actor
                .send(command)
                .await
                .expect("send")
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        until("subwoofer on", || rig.telnet.count("PSSWR ON") >= 2).await;
        until("the speaker presets", || {
            rig.telnet.count("SPPR 2") >= 1 && rig.telnet.count("SPPR 1") >= 1
        })
        .await;
        until("the queries and the other settings", || {
            let received = rig.telnet.received();
            ["PSSWR ?", "CV?", "PSSP:FH", "CVTTR ON"]
                .iter()
                .all(|query| received[known..].iter().any(|line| line == query))
        })
        .await;
        // Time for a line that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        for line in [
            "PSSWR OFF",
            "PSSWL ON",
            "PSSWL OFF",
            "PSSWL UP",
            "PSSWL2 UP",
            "CVFL UP",
            "CVSW DOWN",
            "CVFL 50",
            "PSCLV 50",
            "PSFH:ON",
            "PSSB:OFF",
            "PSBSC 08",
            "PSBSC UP",
            "PSDIL ON",
            "PSDIL UP",
            "PSSWR OFF?",
        ] {
            assert_eq!(0, rig.telnet.count(line), "{line}");
        }
    })
    .await;
}

/// Text of the user is checked by the rule of the library. With an active filter, the text forms
/// that are easy to get wrong are refused or sent as the rule says: a value in front of the `?`
/// and the reset of the channel levels are no queries, and lower case counts. A query with a
/// channel name or a digit, subwoofer on and the tactile channel are sent.
#[tokio::test]
async fn text_of_the_user_is_checked_for_speaker_settings_in_its_edge_cases() {
    local(async {
        let rig = speaker_rig(with_a_dirac_filter, "ON", "Slot 2").await;
        let refused = ["PSSWR OFF?", "cvsw off", "CVZRL ?", "CVFL 50?", "PSBSC 8?"];
        let sent = ["CVFL ?", "PSSWL2 ?", "CVSW ON", "CVTTR UP"];
        let known = rig.telnet.received().len();
        for text in refused {
            let answer = rig.actor.send(send_cmd(text)).await.expect("send");
            assert_eq!(
                Err(ServiceError::Blocked(BlockReason::FilterActive)),
                answer,
                "{text}"
            );
        }
        for text in sent {
            rig.actor
                .send(send_cmd(text))
                .await
                .expect("send")
                .unwrap_or_else(|e| panic!("{text}: {e}"));
        }
        // The lines come in the order of the commands, so a refused text would be here by now.
        until("the texts that are sent", || {
            let received = rig.telnet.received();
            sent.iter()
                .all(|text| received[known..].iter().any(|line| line == text))
        })
        .await;
        let received = rig.telnet.received();
        for text in refused {
            assert!(!received[known..].iter().any(|line| line == text), "{text}");
        }
    })
    .await;
}

/// A toggle of a speaker setting with an unknown state could change the setting. With an active
/// filter, the switch and the simple command both answer with the reason of the filter, not with
/// the unknown state, and nothing is sent.
#[tokio::test]
async fn a_toggle_of_an_unknown_speaker_setting_gets_the_filter_reason() {
    local(async {
        let rig = speaker_rig(with_a_dirac_filter, "ON", "Slot 2").await;
        for (kind, simple) in [
            (SwitchKind::FrontHeight, "FRONT_HEIGHT_TOGGLE"),
            (SwitchKind::DialogLevelAdjust, "DIALOG_LEVEL_ADJUST_TOGGLE"),
            (
                SwitchKind::SubwooferLevelAdjust,
                "SUBWOOFER_LEVEL_ADJUST_TOGGLE",
            ),
        ] {
            let kind = EntityKind::Switch(kind);
            // The receiver has not reported the setting.
            let state = entity_state(&rig.events, kind, "state");
            assert!(
                state != Some(Value::from("ON")) && state != Some(Value::from("OFF")),
                "{kind:?}: {state:?}"
            );
            for command in [Command::api(kind, "toggle", None), send_cmd(simple)] {
                let answer = rig.actor.send(command).await.expect("send");
                assert_eq!(
                    Err(ServiceError::Blocked(BlockReason::FilterActive)),
                    answer,
                    "{kind:?} {simple}"
                );
            }
        }
        // Time for a line that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        for line in ["PSFH:", "PSDIL O", "PSSWL O"] {
            let sent = rig.telnet.received();
            assert!(
                !sent
                    .iter()
                    .any(|l| l.starts_with(line) && !l.ends_with('?')),
                "{line}: {sent:?}"
            );
        }
    })
    .await;
}

/// A toggle of a subwoofer that is off turns it on: it is sent, also with an active filter. The
/// second toggle of a sequence would turn it off again: the sequence ends there.
#[tokio::test]
async fn a_subwoofer_toggle_from_off_is_sent_while_a_dirac_filter_is_active() {
    local(async {
        let rig = speaker_rig(with_a_dirac_filter, "OFF", "Slot 2").await;
        for (count, (name, command)) in (1..).zip(subwoofer_commands("toggle", "SUBWOOFER_TOGGLE"))
        {
            rig.actor
                .send(command)
                .await
                .expect("send")
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            until("subwoofer on", || rig.telnet.count("PSSWR ON") >= count).await;
        }
        let sequence = serde_json::json!({ "sequence": ["SUBWOOFER_TOGGLE", "SUBWOOFER_TOGGLE"] });
        let command = Command::api(
            EntityKind::Remote,
            "send_cmd_sequence",
            sequence.as_object().cloned(),
        );
        // The answer of a sequence can come before its end.
        let _ = rig.actor.send(command).await.expect("send");
        until("subwoofer on", || rig.telnet.count("PSSWR ON") >= 3).await;
        // Time for a line that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(3, rig.telnet.count("PSSWR ON"));
        assert_eq!(0, rig.telnet.count("PSSWR OFF"));
    })
    .await;
}

/// A receiver with Dirac Live that reported that no filter is selected gets the commands that
/// change a speaker setting.
#[tokio::test]
async fn speaker_settings_are_sent_when_the_dirac_filter_is_off() {
    use crate::entities::NumberKind;
    local(async {
        let rig = speaker_rig(with_dirac_off, "ON", "Off").await;
        let commands = subwoofer_commands("off", "SUBWOOFER_OFF")
            .into_iter()
            .chain(subwoofer_commands("toggle", "SUBWOOFER_TOGGLE"));
        for (count, (name, command)) in (1..).zip(commands) {
            rig.actor
                .send(command)
                .await
                .expect("send")
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            until("subwoofer off", || rig.telnet.count("PSSWR OFF") >= count).await;
        }
        let level = EntityKind::Number(NumberKind::Subwoofer2Level);
        for (command, line) in [
            (Command::api(level, "increment", None), "PSSWL2 UP"),
            (send_cmd("FRONT_LEFT_UP"), "CVFL UP"),
            (send_cmd("SUBWOOFER_LEVEL_ADJUST_ON"), "PSSWL ON"),
            (send_cmd("PSFH:ON"), "PSFH:ON"),
            (send_cmd("PSSB:OFF"), "PSSB:OFF"),
            (send_cmd("PSSP:FH"), "PSSP:FH"),
            (send_cmd("PSBSC 08"), "PSBSC 08"),
            (send_cmd("PSDIL ON"), "PSDIL ON"),
        ] {
            rig.actor
                .send(command)
                .await
                .expect("send")
                .unwrap_or_else(|e| panic!("{line}: {e}"));
            until(line, || rig.telnet.count(line) >= 1).await;
        }
    })
    .await;
}

/// A filter that the receiver selects later holds the commands back from then on, and a filter
/// that it turns off lets them through again.
#[tokio::test]
async fn the_last_reported_dirac_filter_decides() {
    local(async {
        let rig = speaker_rig(with_dirac_off, "ON", "Off").await;
        rig.telnet.send("PSDIRAC 1");
        dirac_filter_shown(&rig, "Slot 1").await;
        let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
        assert_eq!(
            Err(ServiceError::Blocked(BlockReason::FilterActive)),
            answer.expect("send")
        );
        rig.telnet.send("PSDIRAC OFF");
        dirac_filter_shown(&rig, "Off").await;
        let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
        answer.expect("send").expect("sent");
        until("the level", || rig.telnet.count("CVFL UP") >= 1).await;
        assert_eq!(1, rig.telnet.count("CVFL UP"));
    })
    .await;
}

/// Send `FRONT_LEFT_UP` until it is sent: the driver has read the filter again then. `levels`
/// is the count of `CVFL UP` lines that the receiver got before.
async fn until_a_level_is_sent(rig: &Rig, levels: usize) {
    let _ = until_async(
        "a level that is sent",
        || async {
            rig.actor
                .send(send_cmd("FRONT_LEFT_UP"))
                .await
                .expect("send")
        },
        Result::is_ok,
    )
    .await;
    until("the level", || rig.telnet.count("CVFL UP") > levels).await;
}

/// Each speaker preset has its own filter, and the receiver does not report the filter after a
/// preset change. A command that changes a speaker setting right after a speaker preset command
/// is refused, also when the last reported filter is off. It is sent after the receiver has
/// answered the filter query that the driver sends after the preset command.
#[tokio::test]
async fn a_speaker_preset_command_holds_speaker_settings_back_until_the_filter_is_read_again() {
    local(async {
        for preset in ["SPEAKER_PRESET_2", "SPPR 2", "SPEAKER_PRESET_TOGGLE"] {
            let rig = speaker_rig(with_dirac_off, "ON", "Off").await;
            rig.telnet.send("SPPR 1");
            let select = EntityKind::Select(SelectKind::SpeakerPreset);
            until("the speaker preset", || {
                entity_state(&rig.events, select, "current_option") == Some(Value::from("1"))
            })
            .await;
            until_a_level_is_sent(&rig, 0).await;
            let (asked, levels) = (rig.telnet.count("PSDIRAC ?"), rig.telnet.count("CVFL UP"));
            let sent = rig.actor.send(send_cmd(preset)).await.expect("send");
            sent.unwrap_or_else(|e| panic!("{preset}: {e}"));
            let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
            assert_eq!(
                Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
                answer.expect("send"),
                "{preset}"
            );
            assert_eq!(levels, rig.telnet.count("CVFL UP"), "{preset}");
            until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
            until_a_level_is_sent(&rig, levels).await;
        }
    })
    .await;
}

/// The same for a preset change that the receiver reports, for example from its own remote.
#[tokio::test]
async fn a_reported_speaker_preset_holds_speaker_settings_back_until_the_filter_is_read_again() {
    local(async {
        let rig = speaker_rig(with_dirac_off, "ON", "Off").await;
        let select = EntityKind::Select(SelectKind::SpeakerPreset);
        let preset_shown = async |preset: &str| {
            rig.telnet.send(&format!("SPPR {preset}"));
            until("the speaker preset", || {
                entity_state(&rig.events, select, "current_option") == Some(Value::from(preset))
            })
            .await;
        };
        preset_shown("1").await;
        until_a_level_is_sent(&rig, 0).await;
        let (asked, levels) = (rig.telnet.count("PSDIRAC ?"), rig.telnet.count("CVFL UP"));
        preset_shown("2").await;
        let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
        assert_eq!(
            Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
            answer.expect("send")
        );
        assert_eq!(levels, rig.telnet.count("CVFL UP"));
        until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
        until_a_level_is_sent(&rig, levels).await;
    })
    .await;
}

/// After the start, the filter of the state is from before the standby when the main zone goes
/// on. A command that changes a speaker setting after the power on is refused, also when the
/// last reported filter is off, and also after a filter query without an answer. It is sent
/// after the receiver has answered a filter query that the driver sends after the power on.
#[tokio::test]
async fn a_power_on_after_the_start_holds_speaker_settings_back_until_the_filter_is_read_again() {
    use super::state::RELOAD_DELAY;
    use super::state_tests::stable_count;
    use super::tests::until_probe_idle;
    use std::sync::atomic::{AtomicBool, Ordering};
    local(async {
        let answered = Arc::new(AtomicBool::new(true));
        let answers = {
            let answered = Arc::clone(&answered);
            move |line: &str| {
                if line == "PSDIRAC ?" && !answered.load(Ordering::Relaxed) {
                    Vec::new()
                } else {
                    with_dirac_off(line)
                }
            }
        };
        let dirac = Fake::start_with_dirac().await;
        let rig = speaker_rig_on(dirac, answers, "ON", "Off").await;
        after_the_extra_values(&rig).await;
        until_probe_idle(&rig).await;
        let power_shown = async |lines: [&str; 2], state: &str| {
            for line in lines {
                rig.telnet.send(line);
            }
            until(state, || media_state(&rig.events) == Some(state.into())).await;
        };
        let refused = async || {
            let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
            assert_eq!(
                Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
                answer.expect("send")
            );
        };
        // The filter is known and off: the command is sent.
        until_a_level_is_sent(&rig, 0).await;
        power_shown(["ZMOFF", "PWSTANDBY"], "OFF").await;
        // The reads of before the standby are over.
        let quiet = RELOAD_DELAY + Duration::from_millis(300);
        let asked = stable_count(&rig, "PSDIRAC ?", quiet).await;
        let levels = rig.telnet.count("CVFL UP");
        answered.store(false, Ordering::Relaxed);
        power_shown(["PWON", "ZMON"], "ON").await;
        refused().await;
        // The driver asks without a command. A query without an answer changes nothing.
        until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
        refused().await;
        assert_eq!(levels, rig.telnet.count("CVFL UP"));
        answered.store(true, Ordering::Relaxed);
        until_a_level_is_sent(&rig, levels).await;
    })
    .await;
}

/// After the start, a command of the driver that can turn the main zone on holds the speaker
/// settings back at once: the receiver reports the zone only later, and the filter of the state
/// is from before the standby. The fake receiver sends no power report for the command. A
/// command that changes a speaker setting right after it is refused, and the step of a sequence
/// after its power on or power toggle is not sent. The driver asks the filter after the command,
/// before the receiver reports the zone.
#[tokio::test]
async fn a_power_on_command_after_the_start_holds_speaker_settings_back_at_once() {
    use super::state::RELOAD_DELAY;
    use super::state_tests::stable_count;
    use super::tests::until_probe_idle;
    local(async {
        let dirac = Fake::start_with_dirac().await;
        let rig = speaker_rig_on(dirac, with_dirac_off, "ON", "Off").await;
        after_the_extra_values(&rig).await;
        until_probe_idle(&rig).await;
        let power_shown = async |lines: [&str; 2], state: &str| {
            for line in lines {
                rig.telnet.send(line);
            }
            until(state, || media_state(&rig.events) == Some(state.into())).await;
        };
        let sources = entity_state(&rig.events, EntityKind::MediaPlayer, "source_list");
        let source = sources.as_ref().and_then(|list| list.get(0)).cloned();
        let source = serde_json::json!({ "source": source.expect("a source") });
        // A command has its deadline from the time when it is made.
        let select_source = || {
            Command::api(
                EntityKind::MediaPlayer,
                "select_source",
                source.as_object().cloned(),
            )
        };
        let sequence = || steps(["on", "FRONT_LEFT_UP"], 0);
        let toggle_sequence = || steps(["toggle", "FRONT_LEFT_UP"], 0);
        let commands: [(&str, &dyn Fn() -> Command, bool); 7] = [
            ("media player on", &|| media_command("on"), true),
            ("media player toggle", &|| media_command("toggle"), true),
            ("media player source", &select_source, true),
            (
                "remote on",
                &|| Command::api(EntityKind::Remote, "on", None),
                true,
            ),
            ("text", &|| send_cmd("ZMON"), true),
            ("sequence", &sequence, false),
            ("toggle sequence", &toggle_sequence, false),
        ];
        for (name, power_on, single) in commands {
            // The filter is known and off: the command is sent.
            until_a_level_is_sent(&rig, rig.telnet.count("CVFL UP")).await;
            power_shown(["ZMOFF", "PWSTANDBY"], "OFF").await;
            // The reads of before the standby are over.
            let quiet = RELOAD_DELAY + Duration::from_millis(300);
            let asked = stable_count(&rig, "PSDIRAC ?", quiet).await;
            let levels = rig.telnet.count("CVFL UP");
            let sent = rig.telnet.count("ZMON");
            // The answer of a sequence can come before its end.
            let answer = rig.actor.send(power_on()).await.expect("send");
            if single {
                answer.unwrap_or_else(|e| panic!("{name}: {e}"));
                let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
                assert_eq!(
                    Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
                    answer.expect("send"),
                    "{name}"
                );
            }
            until(name, || rig.telnet.count("ZMON") > sent).await;
            // The filter is read after the command, without a power report.
            until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
            assert_eq!(levels, rig.telnet.count("CVFL UP"), "{name}");
            power_shown(["PWON", "ZMON"], "ON").await;
        }
        until_a_level_is_sent(&rig, rig.telnet.count("CVFL UP")).await;
    })
    .await;
}

/// After the start, a source select of the select entity holds the speaker settings back at
/// once, as the source select of the media player does: the receiver can turn the main zone on
/// for it, and the filter of the state is from before the standby. The fake receiver sends no
/// power report for the command. The driver asks the filter after the command.
#[tokio::test]
async fn a_source_select_of_the_select_entity_after_the_start_holds_speaker_settings_back() {
    use super::state::RELOAD_DELAY;
    use super::state_tests::stable_count;
    use super::tests::until_probe_idle;
    local(async {
        let dirac = Fake::start_with_dirac().await;
        let rig = speaker_rig_on(dirac, with_dirac_off, "ON", "Off").await;
        after_the_extra_values(&rig).await;
        until_probe_idle(&rig).await;
        let select = EntityKind::Select(SelectKind::InputSource);
        let options = entity_state(&rig.events, select, "options");
        let option = options.as_ref().and_then(|list| list.get(0)).cloned();
        let option = serde_json::json!({ "option": option.expect("a source") });
        // The filter is known and off: the command is sent.
        until_a_level_is_sent(&rig, 0).await;
        for line in ["ZMOFF", "PWSTANDBY"] {
            rig.telnet.send(line);
        }
        until("OFF", || media_state(&rig.events) == Some("OFF".into())).await;
        // The reads of before the standby are over.
        let quiet = RELOAD_DELAY + Duration::from_millis(300);
        let asked = stable_count(&rig, "PSDIRAC ?", quiet).await;
        let levels = rig.telnet.count("CVFL UP");
        let known = rig.telnet.received().len();
        let command = Command::api(select, "select_option", option.as_object().cloned());
        let answer = rig.actor.send(command).await.expect("send");
        answer.expect("the source select");
        let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
        assert_eq!(
            Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
            answer.expect("send")
        );
        until("the source", || {
            rig.telnet.received()[known..]
                .iter()
                .any(|line| line.starts_with("SI") && !line.ends_with('?'))
        })
        .await;
        // The filter is read after the command, without a power report.
        until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
        assert_eq!(levels, rig.telnet.count("CVFL UP"));
    })
    .await;
}

/// After the start, a source select of the remote entity holds the speaker settings back at
/// once, as a simple command and as text for the receiver: the library tells which text selects
/// the source of the main zone. The main zone is on, so the receiver sends no power report. The
/// driver asks the filter after the command.
#[tokio::test]
async fn a_source_select_of_the_remote_entity_after_the_start_holds_speaker_settings_back() {
    use super::state::RELOAD_DELAY;
    use super::state_tests::stable_count;
    use super::tests::until_probe_idle;
    local(async {
        let dirac = Fake::start_with_dirac().await;
        let rig = speaker_rig_on(dirac, with_dirac_off, "ON", "Off").await;
        after_the_extra_values(&rig).await;
        until_probe_idle(&rig).await;
        for (command, line) in [("INPUT_TV", "SITV"), ("SICD", "SICD")] {
            // The filter is known and off: the command is sent.
            until_a_level_is_sent(&rig, rig.telnet.count("CVFL UP")).await;
            // The reads of before are over.
            let quiet = RELOAD_DELAY + Duration::from_millis(300);
            let asked = stable_count(&rig, "PSDIRAC ?", quiet).await;
            let levels = rig.telnet.count("CVFL UP");
            let sent = rig.telnet.count(line);
            let answer = rig.actor.send(send_cmd(command)).await.expect("send");
            answer.unwrap_or_else(|e| panic!("{command}: {e}"));
            let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
            assert_eq!(
                Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
                answer.expect("send"),
                "{command}"
            );
            until(line, || rig.telnet.count(line) > sent).await;
            // The filter is read after the command, without a power report.
            until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
            assert_eq!(levels, rig.telnet.count("CVFL UP"), "{command}");
        }
    })
    .await;
}

/// A remote sequence of two steps with `delay_ms` between them.
fn steps(sequence: [&str; 2], delay_ms: u64) -> Command {
    let params = serde_json::json!({ "sequence": sequence, "delay": delay_ms });
    Command::api(
        EntityKind::Remote,
        "send_cmd_sequence",
        params.as_object().cloned(),
    )
}

/// Inside a sequence, the driver asks the filter after a step that sets the filter mark, and
/// does not wait for the end of the sequence. With a delay that is longer than the wait for the
/// answer, the step after it that changes a speaker setting is sent in the same sequence.
/// Without a delay it is refused. The main zone is on, so the receiver sends no power report,
/// and the fake receiver does not report the slot.
#[tokio::test]
async fn a_speaker_step_is_sent_after_the_filter_read_of_a_step_before_it() {
    use super::state::RELOAD_DELAY;
    use super::state_tests::stable_count;
    use super::tests::until_probe_idle;
    local(async {
        let dirac = Fake::start_with_dirac().await;
        let rig = speaker_rig_on(dirac, with_dirac_off, "ON", "Off").await;
        after_the_extra_values(&rig).await;
        until_probe_idle(&rig).await;
        let quiet = RELOAD_DELAY + Duration::from_millis(300);
        for (first, line) in [("on", "ZMON"), ("DIRAC_LIVE_FILTER_SLOT1", "PSDIRAC 1")] {
            // The filter is known and off: the command is sent.
            until_a_level_is_sent(&rig, rig.telnet.count("CVFL UP")).await;
            // No delay: the speaker step is refused, and the filter is asked after it.
            let asked = stable_count(&rig, "PSDIRAC ?", quiet).await;
            let (levels, sent) = (rig.telnet.count("CVFL UP"), rig.telnet.count(line));
            // The answer of a sequence can come before its end.
            let _ = rig.actor.send(steps([first, "FRONT_LEFT_UP"], 0)).await;
            until(first, || rig.telnet.count(line) > sent).await;
            until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
            assert_eq!(levels, rig.telnet.count("CVFL UP"), "{first}");
            until_a_level_is_sent(&rig, rig.telnet.count("CVFL UP")).await;
            // With a delay: the filter is asked during the sequence, then the step is sent.
            let asked = stable_count(&rig, "PSDIRAC ?", quiet).await;
            let (levels, sent) = (rig.telnet.count("CVFL UP"), rig.telnet.count(line));
            let wait = RELOAD_DELAY + Duration::from_millis(1500);
            let delay_ms = u64::try_from(wait.as_millis()).expect("ms");
            let _ = rig
                .actor
                .send(steps([first, "FRONT_LEFT_UP"], delay_ms))
                .await;
            until(first, || rig.telnet.count(line) > sent).await;
            until("the level", || rig.telnet.count("CVFL UP") > levels).await;
            assert_eq!(asked + 1, rig.telnet.count("PSDIRAC ?"), "{first}");
        }
    })
    .await;
}

/// After the start, a zone 2 power on and a main zone power off that the receiver reports leave
/// the filter of the state as it is: a command that changes a speaker setting is sent, and the
/// filter is not asked again.
#[tokio::test]
async fn a_zone_2_power_on_and_a_main_zone_power_off_hold_no_speaker_setting_back() {
    use super::state::RELOAD_DELAY;
    use super::state_tests::stable_count;
    use super::tests::until_probe_idle;
    local(async {
        let dirac = Fake::start_with_dirac().await;
        let rig = speaker_rig_on(dirac, with_dirac_off, "ON", "Off").await;
        after_the_extra_values(&rig).await;
        until_probe_idle(&rig).await;
        until_a_level_is_sent(&rig, 0).await;
        let quiet = RELOAD_DELAY + Duration::from_millis(300);
        let asked = stable_count(&rig, "PSDIRAC ?", quiet).await;
        let level_sent = async |name: &str| {
            let levels = rig.telnet.count("CVFL UP");
            let answer = rig.actor.send(send_cmd("CVFL UP")).await.expect("send");
            answer.unwrap_or_else(|e| panic!("{name}: {e}"));
            until(name, || rig.telnet.count("CVFL UP") > levels).await;
        };
        // The subwoofer report comes after the zone 2 report: the driver has both then.
        rig.telnet.send("Z2ON");
        rig.telnet.send("PSSWR OFF");
        let subwoofer = EntityKind::Switch(SwitchKind::Subwoofer);
        until("the subwoofer", || {
            entity_state(&rig.events, subwoofer, "state") == Some(Value::from("OFF"))
        })
        .await;
        level_sent("zone 2 on").await;
        for line in ["ZMOFF", "PWSTANDBY"] {
            rig.telnet.send(line);
        }
        until("OFF", || media_state(&rig.events) == Some("OFF".into())).await;
        level_sent("main zone off").await;
        assert_eq!(asked, stable_count(&rig, "PSDIRAC ?", quiet).await);
    })
    .await;
}

/// An option of the Dirac filter select.
fn filter_option(option: &str) -> Command {
    let params = serde_json::json!({ "option": option });
    Command::api(
        EntityKind::Select(SelectKind::DiracFilter),
        "select_option",
        params.as_object().cloned(),
    )
}

/// After the driver selects a filter slot, the state has the filter of before until the receiver
/// reports the slot. A command that changes a speaker setting right after the select is refused,
/// also when the last reported filter is off. It is sent after the receiver has answered the
/// filter query that the driver sends after the select. The fake receiver does not report the
/// slot, and it answers the query with off.
#[tokio::test]
async fn a_filter_slot_select_holds_speaker_settings_back_until_the_filter_is_read_again() {
    local(async {
        for (name, select) in [
            (
                "DIRAC_LIVE_FILTER_SLOT1",
                send_cmd("DIRAC_LIVE_FILTER_SLOT1"),
            ),
            ("PSDIRAC 1", send_cmd("PSDIRAC 1")),
            ("select", filter_option("Slot 1")),
        ] {
            let dirac = Fake::start_with_dirac().await;
            let rig = speaker_rig_on(dirac, with_dirac_off, "ON", "Off").await;
            until_a_level_is_sent(&rig, 0).await;
            let (asked, levels) = (rig.telnet.count("PSDIRAC ?"), rig.telnet.count("CVFL UP"));
            let sent = rig.actor.send(select).await.expect("send");
            sent.unwrap_or_else(|e| panic!("{name}: {e}"));
            let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
            assert_eq!(
                Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
                answer.expect("send"),
                "{name}"
            );
            until(name, || rig.telnet.count("PSDIRAC 1") >= 1).await;
            assert_eq!(levels, rig.telnet.count("CVFL UP"), "{name}");
            until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
            until_a_level_is_sent(&rig, levels).await;
        }
    })
    .await;
}

/// A sequence that selects a filter slot ends at a command that changes a speaker setting.
#[tokio::test]
async fn a_sequence_ends_at_a_speaker_setting_after_its_filter_slot_select() {
    local(async {
        let dirac = Fake::start_with_dirac().await;
        let rig = speaker_rig_on(dirac, with_dirac_off, "ON", "Off").await;
        until_a_level_is_sent(&rig, 0).await;
        let asked = rig.telnet.count("PSDIRAC ?");
        let sequence =
            serde_json::json!({ "sequence": ["DIRAC_LIVE_FILTER_SLOT1", "SUBWOOFER_OFF"] });
        let command = Command::api(
            EntityKind::Remote,
            "send_cmd_sequence",
            sequence.as_object().cloned(),
        );
        // The answer of a sequence can come before its end.
        let _ = rig.actor.send(command).await.expect("send");
        until("the slot", || rig.telnet.count("PSDIRAC 1") >= 1).await;
        // The filter is asked after the slot select.
        until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
        assert_eq!(0, rig.telnet.count("PSSWR OFF"));
    })
    .await;
}

/// Filter off and the filter query select no slot: a command that changes a speaker setting
/// right after them is sent.
#[tokio::test]
async fn filter_off_and_a_filter_query_hold_no_speaker_setting_back() {
    local(async {
        let dirac = Fake::start_with_dirac().await;
        let rig = speaker_rig_on(dirac, with_dirac_off, "ON", "Off").await;
        until_a_level_is_sent(&rig, 0).await;
        for (name, command, line) in [
            (
                "DIRAC_LIVE_FILTER_OFF",
                send_cmd("DIRAC_LIVE_FILTER_OFF"),
                "PSDIRAC OFF",
            ),
            ("PSDIRAC OFF", send_cmd("PSDIRAC OFF"), "PSDIRAC OFF"),
            ("PSDIRAC ?", send_cmd("PSDIRAC ?"), "PSDIRAC ?"),
            ("select", filter_option("Off"), "PSDIRAC OFF"),
        ] {
            let (lines, levels) = (rig.telnet.count(line), rig.telnet.count("CVFL UP"));
            let sent = rig.actor.send(command).await.expect("send");
            sent.unwrap_or_else(|e| panic!("{name}: {e}"));
            let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
            assert_eq!(Ok(()), answer.expect("send"), "{name}");
            until(name, || rig.telnet.count(line) > lines).await;
            until("the level", || rig.telnet.count("CVFL UP") > levels).await;
        }
    })
    .await;
}

/// A read of the filter that was planned for the first speaker preset command must not count for
/// a second one shortly before it: the receiver could still answer the filter of the preset
/// before. The filter is asked a full wait after the last preset command, and a command that
/// changes a speaker setting is refused until then.
#[tokio::test]
async fn a_planned_filter_read_waits_for_the_last_speaker_preset_command() {
    use super::state::RELOAD_DELAY;
    local(async {
        let rig = speaker_rig(with_dirac_off, "ON", "Off").await;
        until_a_level_is_sent(&rig, 0).await;
        let (asked, levels) = (rig.telnet.count("PSDIRAC ?"), rig.telnet.count("CVFL UP"));
        let preset = async |text: &'static str| {
            let sent = rig.actor.send(send_cmd(text)).await.expect("send");
            sent.unwrap_or_else(|e| panic!("{text}: {e}"));
        };
        preset("SPPR 2").await;
        // Part of the time check: the second command comes shortly before the planned read.
        tokio::time::sleep(RELOAD_DELAY * 3 / 4).await;
        assert_eq!(asked, rig.telnet.count("PSDIRAC ?"));
        let second = Instant::now();
        preset("SPPR 1").await;
        let refused = || async {
            let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
            assert_eq!(
                Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
                answer.expect("send")
            );
        };
        refused().await;
        until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
        let waited = second.elapsed();
        assert!(waited >= RELOAD_DELAY, "asked after {waited:?}");
        until_a_level_is_sent(&rig, levels).await;
    })
    .await;
}

/// The setup can say that a receiver has Dirac Live while its device information does not list
/// it. The library then does not offer the filter query, but the driver asks it: after the main
/// zone goes on, and while the filter of the state can be old.
#[tokio::test]
async fn the_filter_is_asked_also_when_the_receiver_does_not_offer_it() {
    local(async {
        let http = Fake::start_with_info(
            b"<Device_Info><CommApiVers>0301</CommApiVers><ModelName>AVC-A10H</ModelName>\
            <DeviceZones>2</DeviceZones><MacAddress>0123456789AB</MacAddress>\
            <DeviceCapabilities><Setup><SurroundParameter><LFE/></SurroundParameter></Setup>\
            </DeviceCapabilities></Device_Info>",
        )
        .await;
        let rig = rig_on(http, |_| cfg(), with_dirac_off, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let avr = rig.actor.send(CurrentAvr).await.expect("send");
        let avr = avr.and_then(|avr| avr.upgrade()).expect("avr");
        assert!(!avr.info().offers(denon_marantz::Query::DiracFilter));
        drop(avr);
        rig.telnet.send("PWON");
        // The read after the power on.
        until_a_level_is_sent(&rig, 0).await;
        let (asked, levels) = (rig.telnet.count("PSDIRAC ?"), rig.telnet.count("CVFL UP"));
        assert!(asked >= 1);
        let sent = rig.actor.send(send_cmd("SPPR 2")).await.expect("send");
        sent.expect("the speaker preset");
        let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
        assert_eq!(
            Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
            answer.expect("send")
        );
        until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
        until_a_level_is_sent(&rig, levels).await;
    })
    .await;
}

/// The first speaker preset report of a connection is no change: the start reads the filter
/// itself, so a command that changes a speaker setting is sent right after the start. A later
/// report of another preset holds the commands back.
#[tokio::test]
async fn the_first_speaker_preset_report_of_a_connection_holds_no_command_back() {
    local(async {
        let answers = |line: &str| {
            if line == "SPPR ?" {
                vec!["SPPR 1".to_owned()]
            } else {
                with_dirac_off(line)
            }
        };
        let rig = speaker_rig(answers, "ON", "Off").await;
        let select = EntityKind::Select(SelectKind::SpeakerPreset);
        let preset_shown = async |preset: &str| {
            until("the speaker preset", || {
                entity_state(&rig.events, select, "current_option") == Some(Value::from(preset))
            })
            .await;
        };
        preset_shown("1").await;
        let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
        answer.expect("send").expect("sent right after the start");
        until("the level", || rig.telnet.count("CVFL UP") >= 1).await;
        let asked = rig.telnet.count("PSDIRAC ?");
        rig.telnet.send("SPPR 2");
        preset_shown("2").await;
        let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
        assert_eq!(
            Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
            answer.expect("send")
        );
        until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
    })
    .await;
}

/// A receiver that does not answer the speaker preset query of the start reports its preset for
/// the first time after the start. This report can be a change from outside, and the start has
/// not read the filter for it: a command that changes a speaker setting is refused until the
/// receiver has answered the filter query that the driver sends after the report.
#[tokio::test]
async fn the_first_speaker_preset_report_after_the_start_holds_speaker_settings_back() {
    use super::state::RELOAD_DELAY;
    use super::state_tests::stable_count;
    use super::tests::until_probe_idle;
    local(async {
        let answers = |line: &str| {
            if line == "SPPR ?" {
                Vec::new()
            } else {
                with_dirac_off(line)
            }
        };
        let rig = speaker_rig(answers, "ON", "Off").await;
        after_the_extra_values(&rig).await;
        until_probe_idle(&rig).await;
        // The filter is known and off: the command is sent.
        until_a_level_is_sent(&rig, 0).await;
        // The reads of the start and of the power on are over.
        let quiet = RELOAD_DELAY + Duration::from_millis(300);
        let asked = stable_count(&rig, "PSDIRAC ?", quiet).await;
        let levels = rig.telnet.count("CVFL UP");
        rig.telnet.send("SPPR 2");
        let select = EntityKind::Select(SelectKind::SpeakerPreset);
        until("the speaker preset", || {
            entity_state(&rig.events, select, "current_option") == Some(Value::from("2"))
        })
        .await;
        let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
        assert_eq!(
            Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
            answer.expect("send")
        );
        assert_eq!(levels, rig.telnet.count("CVFL UP"));
        until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
        until_a_level_is_sent(&rig, levels).await;
    })
    .await;
}

/// A lost change can be one of the speaker preset: the driver reads the filter again by itself,
/// and the commands are held back until the answer. The preset of the state counts as reported,
/// so the next report of another preset holds the commands back too.
#[tokio::test]
async fn lost_changes_hold_speaker_settings_back_until_the_filter_is_read_again() {
    use super::state::RELOAD_DELAY;
    use super::state_tests::stable_count;
    use std::sync::atomic::{AtomicBool, Ordering};
    local(async {
        let answered = Arc::new(AtomicBool::new(true));
        let answers = {
            let answered = Arc::clone(&answered);
            move |line: &str| {
                if line == "PSDIRAC ?" && !answered.load(Ordering::Relaxed) {
                    Vec::new()
                } else if line == "SPPR ?" {
                    vec!["SPPR 1".to_owned()]
                } else {
                    with_dirac_off(line)
                }
            }
        };
        let rig = speaker_rig(answers, "ON", "Off").await;
        let select = EntityKind::Select(SelectKind::SpeakerPreset);
        let preset_shown = async |preset: &str| {
            until("the speaker preset", || {
                entity_state(&rig.events, select, "current_option") == Some(Value::from(preset))
            })
            .await;
        };
        let refused = async || {
            let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
            assert_eq!(
                Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
                answer.expect("send")
            );
        };
        // The start has reported the preset.
        preset_shown("1").await;
        until_a_level_is_sent(&rig, 0).await;
        // The reads of the start and of the power on are over.
        let quiet = RELOAD_DELAY + Duration::from_millis(300);
        let asked = stable_count(&rig, "PSDIRAC ?", quiet).await;
        let levels = rig.telnet.count("CVFL UP");
        answered.store(false, Ordering::Relaxed);
        rig.actor.send(LoseChanges).await.expect("send");
        // The driver asks without a command.
        until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
        refused().await;
        assert_eq!(levels, rig.telnet.count("CVFL UP"));
        answered.store(true, Ordering::Relaxed);
        until_a_level_is_sent(&rig, levels).await;
        // The preset of before the lost changes counts as reported: this one is a change.
        answered.store(false, Ordering::Relaxed);
        rig.telnet.send("SPPR 2");
        preset_shown("2").await;
        refused().await;
    })
    .await;
}

/// A read of the driver leaves out a value that is absent. The filter query of a receiver with
/// Dirac Live is the exception: `GatedAvr::ask_wait` sends it when it is named as `always`.
#[tokio::test]
async fn an_absent_filter_query_is_sent_only_when_it_is_named() {
    use denon_marantz::{Ask, Query, QuerySet};
    local(async {
        // A receiver without Dirac Live: the actor asks for the filter only in the start, so
        // the counts below are exact.
        let without_dirac = |_: u16| DeviceConfig {
            is_dirac_supported: Some(false),
            ..cfg()
        };
        let rig = rig_with(without_dirac, with_dirac_off, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        until("the filter of the start", || {
            rig.telnet.count("PSDIRAC ?") >= 1
        })
        .await;
        after_the_extra_values(&rig).await;
        let avr = rig.actor.send(CurrentAvr).await.expect("send");
        let avr = avr.and_then(|avr| avr.upgrade()).expect("avr");
        let avr = GatedAvr::new(avr, discovery::ReadGate::new());
        avr.set_absent(QuerySet::EMPTY.with(Query::DiracFilter));
        let asked = rig.telnet.count("PSDIRAC ?");
        let limit = Duration::from_secs(2);
        let asks = || vec![Ask::Query(Query::DiracFilter)];
        // As for a receiver without Dirac Live: nothing is asked.
        let wait = avr.ask_wait(asks(), None, limit).await.expect("asked");
        assert!(wait.unanswered.is_empty(), "{:?}", wait.unanswered);
        // Another value as `always` does not bring the filter query back.
        let other = Some(Query::SpeakerPreset);
        let wait = avr.ask_wait(asks(), other, limit).await.expect("asked");
        assert!(wait.unanswered.is_empty(), "{:?}", wait.unanswered);
        assert_eq!(asked, rig.telnet.count("PSDIRAC ?"));
        // The filter query is not added to a read that does not have it.
        let preset = vec![Ask::Query(Query::SpeakerPreset)];
        let always = Some(Query::DiracFilter);
        let wait = avr.ask_wait(preset, always, limit).await.expect("asked");
        assert!(wait.unanswered.is_empty(), "{:?}", wait.unanswered);
        assert_eq!(asked, rig.telnet.count("PSDIRAC ?"));
        // As for a receiver with Dirac Live.
        let always = Some(Query::DiracFilter);
        let wait = avr.ask_wait(asks(), always, limit).await.expect("asked");
        assert!(wait.unanswered.is_empty(), "{:?}", wait.unanswered);
        assert_eq!(asked + 1, rig.telnet.count("PSDIRAC ?"));
    })
    .await;
}

/// The state can miss a filter change while telnet is down. After a telnet reconnect, the
/// commands are held back until the receiver has answered a filter query from after it.
#[tokio::test]
async fn a_telnet_reconnect_holds_speaker_settings_back_until_the_filter_is_read_again() {
    use std::sync::atomic::{AtomicBool, Ordering};
    local(async {
        let answered = Arc::new(AtomicBool::new(true));
        let answers = {
            let answered = Arc::clone(&answered);
            move |line: &str| {
                if line == "PSDIRAC ?" && !answered.load(Ordering::Relaxed) {
                    Vec::new()
                } else {
                    with_dirac_off(line)
                }
            }
        };
        let rig = speaker_rig(answers, "ON", "Off").await;
        let queries = rig.telnet.count("SLP?");
        answered.store(false, Ordering::Relaxed);
        rig.telnet.close();
        until("a new connection", || rig.telnet.connections() >= 2).await;
        until("the read after the reconnect", || {
            rig.telnet.count("SLP?") > queries
        })
        .await;
        // Telnet is up and the last reported filter is off, but no filter query is answered.
        let asked = rig.telnet.count("PSDIRAC ?");
        let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
        assert_eq!(
            Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
            answer.expect("send")
        );
        // The refused command makes the driver ask again.
        until("the filter query", || rig.telnet.count("PSDIRAC ?") > asked).await;
        let answer = rig.actor.send(send_cmd("FRONT_LEFT_UP")).await;
        assert_eq!(
            Err(ServiceError::Blocked(BlockReason::FilterNotKnown)),
            answer.expect("send")
        );
        assert_eq!(0, rig.telnet.count("CVFL UP"));
        answered.store(true, Ordering::Relaxed);
        until_a_level_is_sent(&rig, 0).await;
    })
    .await;
}

/// Some stereo receivers report the subwoofer with `CVSW`. The switch then sends that form.
#[tokio::test]
async fn the_subwoofer_switch_sends_the_form_that_the_receiver_reported() {
    local(async {
        let rig = rig(with_dirac_off, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        rig.telnet.send("CVSW ON");
        let subwoofer = EntityKind::Switch(SwitchKind::Subwoofer);
        until("the subwoofer", || {
            entity_state(&rig.events, subwoofer, "state") == Some(Value::from("ON"))
        })
        .await;
        dirac_filter_shown(&rig, "Off").await;
        let command = Command::api(subwoofer, "off", None);
        rig.actor.send(command).await.expect("send").expect("off");
        until("the command", || rig.telnet.count("CVSW OFF") >= 1).await;
        assert_eq!(0, rig.telnet.count("PSSWR OFF"));
    })
    .await;
}

#[tokio::test]
async fn a_command_sent_before_standby_reaches_the_receiver() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let command = Command::api(EntityKind::MediaPlayer, "off", None);
        // A failed connect before can have sent this status already.
        let before = status_count(&rig.events, DeviceStatus::Disconnected);
        // The disconnect comes while the command runs.
        let sent = rig.actor.send(command);
        rig.actor.do_send(DeviceMsg::Disconnect);
        sent.await.expect("send").expect("off");
        until("the command", || rig.telnet.count("ZMOFF") == 1).await;
        until("the disconnect", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > before
        })
        .await;
    })
    .await;
}

/// With a volume step of 1 dB, each volume command sends two steps of the receiver, also in a
/// remote command that repeats. A setup that changes the step does not connect again.
#[tokio::test]
async fn a_volume_step_of_1_db_sends_two_receiver_steps() {
    local(async {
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
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(setup)))
            .await
            .expect("update");
        let result = rig.actor.send(media_command("volume_up")).await;
        assert_eq!(Ok(()), result.expect("send"));
        until("volume up by 1 dB", || rig.telnet.count("MVUP") == 3).await;
        let params = serde_json::Map::from_iter([
            ("command".to_owned(), "volume_down".into()),
            ("repeat".to_owned(), 2.into()),
        ]);
        let down = Command::api(EntityKind::Remote, "send_cmd", Some(params));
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
    })
    .await;
}

/// A command in the wait of a disconnect, behind a command that runs, keeps the connection.
#[tokio::test]
async fn a_command_during_the_disconnect_wait_keeps_the_connection() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
        rig.actor
            .send(HoldCommandLock(Duration::from_millis(500)))
            .await
            .expect("hold");
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        let result = rig.actor.send(media_command("volume_up")).await;
        assert_eq!(Ok(()), result.expect("send"));
        until("the command", || rig.telnet.count("MVUP") == 1).await;
        // Time for a close that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            disconnected,
            status_count(&rig.events, DeviceStatus::Disconnected)
        );
    })
    .await;
}

/// Wait until the command lock is held. A command that waits for the connect holds it.
async fn until_lock_held(rig: &Rig) {
    until_async("the held command lock", || lock_free(rig), |free| !*free).await;
}

#[tokio::test]
async fn a_command_after_a_setup_change_in_the_disconnect_wait_connects_again() {
    local(async {
        let (rig, connected) = setup_change_during_the_disconnect_wait().await;
        let result = rig.actor.send(media_command("volume_up")).await;
        assert_eq!(Ok(()), result.expect("send"));
        until("connected again", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        until("the command", || rig.telnet.count("MVUP") == 1).await;
    })
    .await;
}

/// The parsed form of a command with one step.
fn job(msg: &Command) -> commands::Job {
    commands::Job::single(msg.clone())
}

/// A media player command without parameters.
fn media_command(cmd_id: &str) -> Command {
    Command::api(EntityKind::MediaPlayer, cmd_id, None)
}

/// A remote sequence of 3 `cursor_up` steps. The receiver gets `MNCUP` for each step.
fn cursor_up_sequence() -> Command {
    let params = serde_json::Map::from_iter([
        ("sequence".to_owned(), serde_json::json!(["cursor_up"])),
        ("repeat".to_owned(), 3.into()),
    ]);
    Command::api(EntityKind::Remote, "send_cmd_sequence", Some(params))
}

/// How often `line` was sent, by telnet and by HTTP.
fn sent_lines(rig: &Rig, line: &str) -> usize {
    rig.telnet.count(line) + rig.http.commands().iter().filter(|c| *c == line).count()
}

/// How often `MNCUP` was sent, by telnet and by HTTP.
fn mncup_sent(rig: &Rig) -> usize {
    sent_lines(rig, "MNCUP")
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
    start_rig_after(|http| http.set_read_delay(delay), timeout).await
}

/// A rig whose start is held: the fake receiver holds back its answers to the reads of the
/// state, which the start waits for, until the test releases them. The request timeout is long
/// enough for the tests that use it. Returns the rig and the count of connected statuses before
/// the start.
async fn reads_held_start_rig() -> (Rig, usize) {
    start_rig_after(|http| http.reads().hold(), Duration::from_secs(5)).await
}

/// A rig with the request timeout `timeout` that is disconnected, then gets `prepare` and a
/// connect. Returns the rig and the count of connected statuses before the connect.
async fn start_rig_after(prepare: impl FnOnce(&Fake), timeout: Duration) -> (Rig, usize) {
    let http = Fake::start(true).await;
    let rig = rig_on_timeout(http, |_| cfg(), answers_all, QUICK, timeout).await;
    until("the stored values", || stored_info(&rig.events).is_some()).await;
    // A failed connect before can have sent this status already.
    let before = status_count(&rig.events, DeviceStatus::Disconnected);
    rig.actor
        .send(DeviceMsg::Disconnect)
        .await
        .expect("disconnect");
    until("the disconnect", || {
        status_count(&rig.events, DeviceStatus::Disconnected) > before
    })
    .await;
    prepare(&rig.http);
    let connected = status_count(&rig.events, DeviceStatus::Connected);
    rig.actor.send(DeviceMsg::Connect).await.expect("connect");
    (rig, connected)
}

#[tokio::test]
async fn a_command_that_waits_for_the_start_is_answered_before_its_deadline() {
    local(async {
        let (rig, connected) = slow_start_rig().await;
        let start = Instant::now();
        // Own limit: leaves 200 ms for the wait, less than the start takes.
        let command = Command {
            deadline: Instant::now() + Duration::from_millis(1200),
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
        assert_eq!(0, sent_lines(&rig, "MUON") + sent_lines(&rig, "MUOFF"));
    })
    .await;
}

/// Send a sequence of 3 steps while the start reads slowly, and with `again` the same sequence
/// after it. Returns how many steps the receiver got, after it first waits for 3 steps.
async fn sequence_during_the_start(again: bool) -> usize {
    let (rig, connected) = slow_start_rig().await;
    for _ in 0..=u8::from(again) {
        rig.actor
            .send(cursor_up_sequence())
            .await
            .expect("send")
            .expect("run");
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
    until("the 3 steps", || mncup_sent(&rig) >= 3).await;
    // Time for steps that must not come.
    tokio::time::sleep(Duration::from_millis(500)).await;
    mncup_sent(&rig)
}

#[tokio::test]
async fn a_sequence_that_waits_for_the_start_is_sent_after_it() {
    local(async {
        assert_eq!(3, sequence_during_the_start(false).await);
    })
    .await;
}

/// A new run ends the run that waits for the start: only the steps of the new run are sent.
#[tokio::test]
async fn a_new_sequence_ends_the_one_that_waits_for_the_start() {
    local(async {
        assert_eq!(3, sequence_during_the_start(true).await);
    })
    .await;
}

/// A single press ends the run that waits for the start: only the press is sent.
#[tokio::test]
async fn a_single_press_ends_the_run_that_waits_for_the_start() {
    local(async {
        let (rig, connected) = slow_start_rig().await;
        rig.actor
            .send(cursor_up_sequence())
            .await
            .expect("send")
            .expect("run");
        let press = serde_json::json!({ "command": "cursor_down" });
        let press = Command::api(EntityKind::Remote, "send_cmd", press.as_object().cloned());
        rig.actor.do_send(press);
        let presses = || sent_lines(&rig, "MNCDN");
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        until("the press", || presses() == 1).await;
        // Time for steps that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!((0, 1), (mncup_sent(&rig), presses()));
    })
    .await;
}

#[tokio::test]
async fn a_command_that_does_not_read_the_state_is_sent_before_the_start_ends() {
    local(async {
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
    })
    .await;
}

#[tokio::test]
async fn a_command_before_the_start_ends_is_sent_once_the_network_is_up() {
    local(async {
        let fake = Fake::start(true).await;
        let (socket, port) = closed_port();
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let msg = job(&media_command("volume_down"));
        let at_once = GatedAvr::from(avr_on(&fake, port, Duration::ZERO).await);
        let failed = send_command(&at_once, None, &cfg, &expected, &msg, None).await;
        assert!(
            matches!(failed, Err(ServiceError::ServiceUnavailable(_))),
            "{failed:?}"
        );
        let avr = GatedAvr::from(avr_on(&fake, port, Duration::from_secs(3)).await);
        let (_attempts, attempt) = tokio::sync::watch::channel(1_u64);
        let send = send_command(&avr, None, &cfg, &expected, &msg, Some(attempt));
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
    })
    .await;
}

#[tokio::test]
async fn a_command_is_not_sent_after_a_new_wakeup() {
    local(async {
        let fake = Fake::start(true).await;
        let (socket, port) = closed_port();
        let avr = GatedAvr::from(avr_on(&fake, port, Duration::from_secs(3)).await);
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let msg = job(&media_command("volume_down"));
        let (attempts, attempt) = tokio::sync::watch::channel(1_u64);
        let start = Instant::now();
        let send = send_command(&avr, None, &cfg, &expected, &msg, Some(attempt));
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
    })
    .await;
}

#[tokio::test]
async fn a_command_after_one_that_waits_for_the_state_waits_too() {
    local(async {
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
    })
    .await;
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

#[tokio::test]
async fn a_command_waits_until_a_long_connect_ends() {
    local(async {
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
    })
    .await;
}

/// A rig whose first connect has no stored receiver values and takes longer than
/// [`discovery::NETWORK_RETRY_TIMEOUT`].
async fn slow_first_connect_rig() -> Rig {
    let http = Fake::start(true).await;
    // The identify and the start each read once: about 4 s.
    http.set_read_delay(Duration::from_secs(2));
    rig_on_timeout(http, |_| cfg(), answers_all, QUICK, Duration::from_secs(8)).await
}

#[tokio::test]
async fn a_command_waits_longer_than_the_retry_time_for_the_first_connect() {
    local(async {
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
    })
    .await;
}

#[tokio::test]
async fn a_remote_run_waits_longer_than_the_retry_time_for_the_first_connect() {
    local(async {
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
    })
    .await;
}

#[tokio::test]
async fn a_command_that_waits_for_a_connect_is_not_sent_after_a_standby_and_a_wake_up() {
    local(async {
        // The start takes about 6 s.
        let (rig, _) = slow_start_rig_with(Duration::from_secs(5), Duration::from_secs(8)).await;
        let toggle = rig.actor.send(media_command("mute_toggle"));
        // The command waits for the connect.
        until_lock_held(&rig).await;
        rig.http.set_read_delay(Duration::ZERO);
        let connected = status_count(&rig.events, DeviceStatus::Connected);
        rig.actor.do_send(DeviceMsg::Disconnect);
        rig.actor.do_send(DeviceMsg::Connect);
        assert_eq!(Err(ServiceError::NotConnected), toggle.await.expect("send"));
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        // Time for a command that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(0, mute_lines(&rig));
    })
    .await;
}

/// The wait for the connect ends at once. The command is not sent: the check of the first send
/// and the one of the resend both stop it.
#[tokio::test]
async fn a_command_that_waits_for_a_connect_is_answered_at_once_after_a_setup_change() {
    local(async {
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
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(setup)))
            .await
            .expect("update");
        assert_eq!(Err(ServiceError::NotConnected), toggle.await.expect("send"));
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "{:?}",
            start.elapsed()
        );
        // Time for a command that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(0, mute_lines(&rig));
    })
    .await;
}

/// No step goes to the new connection. The end of the wait at the disconnect and the check of the
/// run both stop it.
#[tokio::test]
async fn a_sequence_that_waits_for_a_connect_is_not_sent_after_a_standby_and_a_wake_up() {
    local(async {
        // The start takes about 6 s.
        let (rig, _) = slow_start_rig_with(Duration::from_secs(5), Duration::from_secs(8)).await;
        rig.actor
            .send(cursor_up_sequence())
            .await
            .expect("send")
            .expect("run");
        // No state shows this end: the run waits for the connect (it holds no lock). A fixed wait:
        // if the end comes late, the test checks less.
        tokio::time::sleep(Duration::from_secs(1)).await;
        rig.http.set_read_delay(Duration::ZERO);
        let connected = status_count(&rig.events, DeviceStatus::Connected);
        rig.actor.do_send(DeviceMsg::Disconnect);
        rig.actor.do_send(DeviceMsg::Connect);
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        // Time for steps that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let sent = mncup_sent(&rig);
        assert_eq!(0, sent);
    })
    .await;
}

/// The disconnect ends the connect: the command is not sent, also without the checks of the
/// resend.
#[tokio::test]
async fn a_command_that_waits_for_a_connect_is_not_sent_after_a_disconnect() {
    local(async {
        let (rig, _) = slow_start_rig().await;
        let toggle = rig.actor.send(media_command("mute_toggle"));
        rig.actor.do_send(DeviceMsg::Disconnect);
        assert_eq!(Err(ServiceError::NotConnected), toggle.await.expect("send"));
        // Time for a command that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(0, mute_lines(&rig));
    })
    .await;
}

/// What a standby found with its end must not change: the count of `Disconnected` statuses, and
/// the disconnects and the `want` of the actor. While connected, the connection generation
/// stays too: each connect and each close raise it.
async fn close_counts(rig: &Rig) -> (usize, u64, bool, u64) {
    let (disconnects, want, generation) = rig
        .actor
        .send(Run(|act: &mut DenonActor| {
            (act.disconnects, act.want, act.generation)
        }))
        .await
        .expect("send");
    let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
    (disconnected, disconnects, want, generation)
}

/// A standby found with its end stops a remote run that sends. The connection stays open, and
/// the standby counts as no disconnect.
#[tokio::test]
async fn a_standby_end_stops_a_remote_run_that_sends() {
    local(async {
        let rig = run_in_progress().await;
        let before = close_counts(&rig).await;
        rig.actor
            .send(DeviceMsg::StandbyEnded)
            .await
            .expect("standby ended");
        the_run_has_ended(&rig).await;
        assert_eq!(before, close_counts(&rig).await);
        // The connection takes the next command.
        rig.actor
            .send(media_command("cursor_down"))
            .await
            .expect("send")
            .expect("cursor down");
        until("the next command", || rig.telnet.count("MNCDN") == 1).await;
    })
    .await;
}

/// A standby found with its end ends the repeat of a held button, also while the start of the
/// connection still runs. Nothing closes.
#[tokio::test]
async fn a_standby_end_ends_the_repeat_of_a_held_button() {
    local(async {
        let rig = hold_in_progress().await;
        let before = close_counts(&rig).await;
        rig.actor
            .send(DeviceMsg::StandbyEnded)
            .await
            .expect("standby ended");
        the_hold_has_ended(&rig).await;
        assert_eq!(before, close_counts(&rig).await);

        // Longer than the hold below.
        let (rig, connected) =
            slow_start_rig_with(Duration::from_millis(600), quick_http().request_timeout).await;
        let mvup = || sent_lines(&rig, "MVUP");
        rig.actor
            .send(hold("volume_up"))
            .await
            .expect("send")
            .expect("hold");
        until("the first send and 3 repeats", || mvup() >= 4).await;
        assert_eq!(
            connected,
            status_count(&rig.events, DeviceStatus::Connected),
            "the start still runs"
        );
        let before = close_counts(&rig).await;
        rig.actor
            .send(DeviceMsg::StandbyEnded)
            .await
            .expect("standby ended");
        let stopped = mvup();
        // Time for repeats that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(mvup() <= stopped + 1, "the hold goes on");
        // The start can end meanwhile, which raises the generation.
        let after = close_counts(&rig).await;
        assert_eq!((before.0, before.1, before.2), (after.0, after.1, after.2));
    })
    .await;
}

/// A hold whose first send waits at a standby found with its end is kept with its repeat: it is
/// sent and repeats until its release.
#[tokio::test]
async fn a_hold_that_waits_at_a_standby_end_repeats_until_its_release() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        let before = rig.telnet.count("MVDOWN");
        rig.actor
            .send(HoldCommandLock(Duration::from_millis(300)))
            .await
            .expect("send");
        let held = rig.actor.send(hold("volume_down"));
        rig.actor
            .send(DeviceMsg::StandbyEnded)
            .await
            .expect("standby ended");
        assert_eq!(Ok(()), held.await.expect("send"));
        until("the first send and 3 repeats", || {
            rig.telnet.count("MVDOWN") >= before + 4
        })
        .await;
        let [release, _] = hold_ends();
        rig.actor
            .send(release)
            .await
            .expect("send")
            .expect("release");
        the_hold_has_ended(&rig).await;
    })
    .await;
}

/// A hold whose release comes while its first send waits is sent once and does not repeat, also
/// when a standby found with its end comes after the release.
#[tokio::test]
async fn a_hold_released_while_it_waits_does_not_repeat_after_a_standby_end() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        let before = rig.telnet.count("MVDOWN");
        rig.actor
            .send(HoldCommandLock(Duration::from_millis(300)))
            .await
            .expect("send");
        let held = rig.actor.send(hold("volume_down"));
        let [release, _] = hold_ends();
        rig.actor
            .send(release)
            .await
            .expect("send")
            .expect("release");
        rig.actor
            .send(DeviceMsg::StandbyEnded)
            .await
            .expect("standby ended");
        assert_eq!(Ok(()), held.await.expect("send"));
        until("the first send", || rig.telnet.count("MVDOWN") > before).await;
        // Time for repeats that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(before + 1, rig.telnet.count("MVDOWN"));
    })
    .await;
}

/// A command and a `StandbyEnded` in one mailbox batch, while the receiver is connected and the
/// command lock is free: the command is sent, and so are all steps of a remote run.
#[tokio::test]
async fn a_command_in_one_batch_with_a_standby_end_is_sent() {
    local(async {
        for (command, line, count) in [
            (media_command("cursor_down"), "MNCDN", 1),
            (cursor_up_sequence(), "MNCUP", 3),
        ] {
            let rig = rig(answers_all, QUICK).await;
            until("the first read", || rig.telnet.count("SLP?") >= 1).await;
            rig.telnet.send("PWON");
            // No await between the two: the actor takes both in one batch.
            rig.actor.do_send(command);
            rig.actor.do_send(DeviceMsg::StandbyEnded);
            until("the command", || rig.telnet.count(line) >= count).await;
            // Time for steps that must not come.
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(count, rig.telnet.count(line), "{line}");
        }
    })
    .await;
}

/// A remote run and a hold that come after a `StandbyEnded`, while the receiver is connected: a
/// sequence and a `send_cmd` with a repeat send all their steps, and a hold repeats until its
/// release. A command handler that finds the end of a standby before the link sends the two in
/// this order.
#[tokio::test]
async fn a_sequence_a_repeat_and_a_hold_after_a_standby_end_are_sent_in_full() {
    local(async {
        let repeat = serde_json::json!({ "command": "cursor_down", "repeat": 3 });
        let repeat = Command::api(EntityKind::Remote, "send_cmd", repeat.as_object().cloned());
        for (run, line) in [(cursor_up_sequence(), "MNCUP"), (repeat, "MNCDN")] {
            let rig = rig(answers_all, QUICK).await;
            until("the first read", || rig.telnet.count("SLP?") >= 1).await;
            rig.telnet.send("PWON");
            rig.actor
                .send(DeviceMsg::StandbyEnded)
                .await
                .expect("standby ended");
            rig.actor.send(run).await.expect("send").expect("run");
            until("the steps", || rig.telnet.count(line) >= 3).await;
            // Time for steps that must not come.
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(3, rig.telnet.count(line), "{line}");
        }

        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        let before = rig.telnet.count("MVDOWN");
        rig.actor
            .send(DeviceMsg::StandbyEnded)
            .await
            .expect("standby ended");
        rig.actor
            .send(hold("volume_down"))
            .await
            .expect("send")
            .expect("hold");
        until("the first send and 3 repeats", || {
            rig.telnet.count("MVDOWN") >= before + 4
        })
        .await;
        let [release, _] = hold_ends();
        rig.actor
            .send(release)
            .await
            .expect("send")
            .expect("release");
        the_hold_has_ended(&rig).await;
    })
    .await;
}

/// End the running connect of `rig` as a connect that failed. After a `Connect` while it ran,
/// the next connect starts at once.
async fn fail_the_connect(rig: &Rig) {
    fail_the_connect_with(rig, false).await;
}

/// As [`fail_the_connect`]. With `last`, the reconnect timer is stopped in the same pass of the
/// actor, so that no later connect comes. Use `last` only when no Remote asked during the connect.
async fn fail_the_connect_with(rig: &Rig, last: bool) {
    let fail = RunCtx(move |act: &mut DenonActor, ctx: &mut Ctx<_>| {
        assert!(act.timers.connect.is_some(), "a connect runs");
        end_connect(act, ctx);
        act.connect_failed(Instant::now(), ctx);
        if last {
            let timer = act.timers.reconnect.take().expect("a reconnect timer");
            ctx.cancel(timer);
        }
    });
    rig.actor.send(fail).await.expect("send");
}

/// A remote run that waits for a connect that fails is sent after the next connect when that
/// one starts at once, because a Remote asked for the receiver during the failed connect.
/// Without that request the run ends: no step goes to a later connection.
#[tokio::test]
async fn a_sequence_that_waits_for_a_failed_connect_is_sent_after_a_retry_at_once() {
    local(async {
        for (asked, steps) in [(true, 3), (false, 0)] {
            let (rig, connected) = reads_held_start_rig().await;
            if asked {
                rig.actor.send(DeviceMsg::Connect).await.expect("connect");
            }
            rig.actor
                .send(cursor_up_sequence())
                .await
                .expect("send")
                .expect("run");
            fail_the_connect(&rig).await;
            rig.http.reads().release();
            until("connected", || {
                status_count(&rig.events, DeviceStatus::Connected) > connected
            })
            .await;
            if asked {
                until("the steps", || mncup_sent(&rig) >= 3).await;
            }
            // Time for steps that must not come.
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_eq!(steps, mncup_sent(&rig), "asked: {asked}");
        }
    })
    .await;
}

/// A hold whose first send waits at a connect that fails is sent and repeats until its release
/// when the next connect starts at once, because a Remote asked for the receiver during the
/// failed connect. Without that request the hold ends: nothing is sent. That case stops the
/// reconnect timer: a later connect could end before the hold has the command lock, and the hold
/// would then be sent.
#[tokio::test]
async fn a_hold_that_waits_at_a_failed_connect_repeats_after_a_retry_at_once() {
    local(async {
        for asked in [true, false] {
            let (rig, _) = reads_held_start_rig().await;
            let mvup = || sent_lines(&rig, "MVUP");
            if asked {
                rig.actor.send(DeviceMsg::Connect).await.expect("connect");
            }
            // The first send of the hold waits for the command lock.
            rig.actor
                .send(HoldCommandLock(Duration::from_millis(300)))
                .await
                .expect("send");
            let held = rig.actor.send(hold("volume_up"));
            fail_the_connect_with(&rig, !asked).await;
            rig.http.reads().release();
            let result = held.await.expect("send");
            if asked {
                assert_eq!(Ok(()), result);
                until("the first send and 3 repeats", || mvup() >= 4).await;
                let [release, _] = hold_ends();
                rig.actor
                    .send(release)
                    .await
                    .expect("send")
                    .expect("release");
            } else {
                assert_eq!(Err(ServiceError::NotConnected), result);
            }
            let stopped = mvup();
            // Time for sends that must not come.
            tokio::time::sleep(Duration::from_millis(500)).await;
            let sent = mvup();
            if asked {
                assert!(sent <= stopped + 1, "the hold goes on");
            } else {
                assert_eq!(0, sent);
            }
        }
    })
    .await;
}

/// A hold that repeats on the receiver of a connect that fails ends there, also when the next
/// connect starts at once.
#[tokio::test]
async fn a_hold_during_the_start_ends_at_a_failed_connect_that_is_retried() {
    local(async {
        let (rig, _) = reads_held_start_rig().await;
        let mvup = || sent_lines(&rig, "MVUP");
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        rig.actor
            .send(hold("volume_up"))
            .await
            .expect("send")
            .expect("hold");
        until("the first send and 3 repeats", || mvup() >= 4).await;
        fail_the_connect(&rig).await;
        let stopped = mvup();
        // Time for repeats that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(mvup() <= stopped + 1, "the hold goes on");
    })
    .await;
}

/// The deadline of a remote run that waits again, after a failed connect that is retried at
/// once, passes during the next connect: no step is sent, also when that connect works.
#[tokio::test]
async fn a_sequence_that_waits_for_a_retried_connect_is_not_sent_after_its_deadline() {
    local(async {
        let (rig, connected) = reads_held_start_rig().await;
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        let sequence = Command {
            // Own limit: the run waits this long, less than the next connect takes.
            deadline: Instant::now() + Duration::from_millis(600),
            ..cursor_up_sequence()
        };
        rig.actor.send(sequence).await.expect("send").expect("run");
        fail_the_connect(&rig).await;
        // Part of the time check: the deadline of the run passes during the next connect.
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert_eq!(
            connected,
            status_count(&rig.events, DeviceStatus::Connected),
            "the next connect still runs"
        );
        rig.http.reads().release();
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        // Time for steps that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(0, mncup_sent(&rig));
    })
    .await;
}

/// A new command during the next connect, after a failed connect that is retried at once, ends
/// the remote run that waits again: only the new command is sent.
#[tokio::test]
async fn a_new_command_ends_a_sequence_that_waits_for_a_retried_connect() {
    local(async {
        let (rig, connected) = reads_held_start_rig().await;
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        rig.actor
            .send(cursor_up_sequence())
            .await
            .expect("send")
            .expect("run");
        fail_the_connect(&rig).await;
        rig.actor
            .send(media_command("cursor_down"))
            .await
            .expect("send")
            .expect("the new command");
        rig.http.reads().release();
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        assert_eq!(1, sent_lines(&rig, "MNCDN"));
        // Time for steps that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(0, mncup_sent(&rig));
    })
    .await;
}

/// A hold at the front of the queue whose first send waits for the next connect, after a failed
/// connect that is retried at once: the first repeat comes one pace after the start of that
/// send, not right after it. The send starts after the release of the reads, so the check does
/// not fail on a slow computer.
#[tokio::test]
async fn a_hold_whose_first_send_waits_for_the_next_connect_repeats_at_its_pace() {
    local(async {
        let pace = crate::entities::remote::HOLD_LEVEL_PACE;
        let (rig, _) = reads_held_start_rig().await;
        let steps = || sent_lines(&rig, "PSBAS UP") + sent_lines(&rig, "PSBAS%20UP");
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        // A level step reads the state: its first send waits for the end of the connect.
        let held = rig.actor.send(hold("BASS_UP"));
        fail_the_connect(&rig).await;
        // Part of the time check: the first send waits longer than the pace for the next connect.
        tokio::time::sleep(3 * pace).await;
        assert_eq!(0, steps());
        // The next connect ends only after the release: the first send starts after this time.
        let released = Instant::now();
        rig.http.reads().release();
        // The answer comes when the first send has ended.
        assert_eq!(Ok(()), held.await.expect("send"));
        until("the first repeat", || steps() >= 2).await;
        assert!(
            released.elapsed() >= pace,
            "the first repeat does not wait for the pace"
        );
        let [release, _] = hold_ends();
        rig.actor
            .send(release)
            .await
            .expect("send")
            .expect("release");
    })
    .await;
}

/// A hold whose first send is in flight on the receiver of a connect that fails starts no
/// repeat on the receiver of the next connect, which starts at once.
#[tokio::test]
async fn a_hold_in_flight_at_a_failed_connect_that_is_retried_does_not_repeat() {
    local(async {
        let (rig, _) = reads_held_start_rig().await;
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        // The receiver of the running connect takes commands: the hold does not wait for it.
        rig.actor
            .send(media_command("cursor_down"))
            .await
            .expect("send")
            .expect("a command before the start ends");
        assert_eq!(vec!["MNCDN".to_owned()], rig.http.commands());
        // The receiver of the next connect.
        let next = Fake::start(true).await;
        let other = Arc::new(avr_on(&next, next.port(), Duration::ZERO).await);
        // The first send of the hold is in flight for this time.
        rig.http.set_command_delay(Duration::from_secs(1));
        let held = rig.actor.send(hold("volume_up"));
        until_async(
            "the first send",
            async || lock_free(&rig).await,
            |free| !free,
        )
        .await;
        // No state shows this end: the request of the first send is at the receiver. When it
        // comes later, the test checks a first send that was not started.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let fail = RunCtx(move |act: &mut DenonActor, ctx: &mut Ctx<_>| {
            assert!(act.timers.connect.is_some(), "a connect runs");
            end_connect(act, ctx);
            act.connect_failed(Instant::now(), ctx);
            // The next connect has a receiver that takes commands. Its start does not end.
            end_connect(act, ctx);
            act.early(*act.attempt.borrow(), other);
        });
        rig.actor.send(fail).await.expect("send");
        assert_eq!(Ok(()), held.await.expect("send"));
        // Time for repeats that must not come. The receiver records the first send in it.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(Vec::<String>::new(), next.commands());
        assert!(sent_lines(&rig, "MVUP") <= 1, "the hold repeats");
    })
    .await;
}

/// A rig with a remote run of 3 `cursor_up` steps whose first step waits for the command lock,
/// which is held for 300 ms.
async fn run_that_waits_for_the_lock() -> Rig {
    let rig = rig(answers_all, QUICK).await;
    until("the first read", || rig.telnet.count("SLP?") >= 1).await;
    rig.telnet.send("PWON");
    rig.actor
        .send(HoldCommandLock(Duration::from_millis(300)))
        .await
        .expect("send");
    rig.actor
        .send(cursor_up_sequence())
        .await
        .expect("send")
        .expect("run");
    // Time for a step of the run that must not come. No state shows that the run waits for the
    // lock: if the run comes to the lock late, the test checks less.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(0, mncup_sent(&rig), "the run waits");
    rig
}

/// A remote run whose first step waits for the command before it at a standby found with its
/// end is kept: all its steps are sent when the lock is free.
#[tokio::test]
async fn a_sequence_that_waits_for_the_lock_is_sent_after_a_standby_end() {
    local(async {
        let rig = run_that_waits_for_the_lock().await;
        rig.actor
            .send(DeviceMsg::StandbyEnded)
            .await
            .expect("standby ended");
        until("the steps", || mncup_sent(&rig) >= 3).await;
    })
    .await;
}

/// A new command stops a remote run whose first step waits for the command before it.
#[tokio::test]
async fn a_new_command_stops_a_sequence_that_waits_for_the_lock() {
    local(async {
        let rig = run_that_waits_for_the_lock().await;
        rig.actor
            .send(media_command("cursor_down"))
            .await
            .expect("send")
            .expect("cursor down");
        until("the new command", || rig.telnet.count("MNCDN") == 1).await;
        // Time for steps that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(0, mncup_sent(&rig), "the run was stopped");
    })
    .await;
}

/// A command that waits for the connect at a standby found with its end is kept and sent: the
/// press that woke the Remote is not dropped. The running connect goes on.
#[tokio::test]
async fn a_command_that_waits_for_a_connect_is_sent_after_a_standby_end() {
    local(async {
        // The start takes about 6 s.
        let (rig, connected) =
            slow_start_rig_with(Duration::from_secs(5), Duration::from_secs(8)).await;
        let toggle = rig.actor.send(media_command("mute_toggle"));
        // The command waits for the connect.
        until_lock_held(&rig).await;
        rig.http.set_read_delay(Duration::ZERO);
        let before = close_counts(&rig).await;
        rig.actor
            .send(DeviceMsg::StandbyEnded)
            .await
            .expect("standby ended");
        assert_eq!(Ok(()), toggle.await.expect("send"));
        until("the command", || mute_lines(&rig) == 1).await;
        assert_eq!(
            connected + 1,
            status_count(&rig.events, DeviceStatus::Connected)
        );
        // The connect that ran has raised the generation.
        let after = close_counts(&rig).await;
        assert_eq!((before.0, before.1, before.2), (after.0, after.1, after.2));
    })
    .await;
}

/// A remote run that waits for the connect at a standby found with its end is kept: all its
/// steps are sent after the connect.
#[tokio::test]
async fn a_sequence_that_waits_for_a_connect_is_sent_after_a_standby_end() {
    local(async {
        // The start takes about 6 s.
        let (rig, connected) =
            slow_start_rig_with(Duration::from_secs(5), Duration::from_secs(8)).await;
        rig.actor
            .send(cursor_up_sequence())
            .await
            .expect("send")
            .expect("run");
        // No state shows this end: the run waits for the connect (it holds no lock). A fixed wait:
        // if the end comes late, the test checks less.
        tokio::time::sleep(Duration::from_secs(1)).await;
        rig.http.set_read_delay(Duration::ZERO);
        rig.actor
            .send(DeviceMsg::StandbyEnded)
            .await
            .expect("standby ended");
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        until("the steps", || mncup_sent(&rig) >= 3).await;
    })
    .await;
}

/// A standby found with its end in the wait of a `Disconnect` keeps the connection, as a
/// `Connect` in that wait does.
#[tokio::test]
async fn a_standby_end_in_a_disconnect_wait_keeps_the_connection() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
        rig.actor
            .send(HoldCommandLock(Duration::from_millis(300)))
            .await
            .expect("send");
        rig.actor.do_send(DeviceMsg::Disconnect);
        rig.actor
            .send(DeviceMsg::StandbyEnded)
            .await
            .expect("standby ended");
        // Time for a close at the end of the wait that must not come.
        tokio::time::sleep(Duration::from_millis(600)).await;
        let wants = rig.actor.send(Wants).await.expect("send");
        assert_eq!((true, DeviceStatus::Connected), (wants.want, wants.status));
        assert_eq!(
            disconnected,
            status_count(&rig.events, DeviceStatus::Disconnected),
            "the connection was kept"
        );
    })
    .await;
}

/// A command of `rig` that was not sent. `disconnects`: the disconnects of the actor before it.
fn resend(rig: &Rig, without_state: bool, disconnects: u64) -> Resend {
    Resend {
        addr: own_addr(&rig.actor),
        without_state,
        disconnects,
        received: Instant::now(),
    }
}

#[tokio::test]
async fn a_command_that_was_not_sent_is_sent_again_on_the_current_receiver() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let msg = media_command("volume_up");
        let result = send_again(&resend(&rig, false, 0), &cfg, &expected, &job(&msg))
            .await
            .map(drop)
            .map_err(|f| f.error);
        assert_eq!(Ok(()), result);
        until("the command", || rig.telnet.count("MVUP") == 1).await;
    })
    .await;
}

#[tokio::test]
async fn a_command_that_does_not_read_the_state_is_sent_again_before_the_start_ends() {
    local(async {
        let (rig, connected) = slow_start_rig().await;
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let msg = media_command("volume_up");
        // `slow_start_rig` disconnected once.
        let result = send_again(&resend(&rig, true, 1), &cfg, &expected, &job(&msg))
            .await
            .map(drop)
            .map_err(|f| f.error);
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
    })
    .await;
}

/// A message of a future to its actor is dropped when no `DeviceAddr` sends to the actor, also
/// while the actor still runs: the command is not sent again.
#[tokio::test]
async fn a_command_is_not_sent_again_when_the_addresses_of_the_actor_are_dropped() {
    local(async {
        let events = Arc::new(Mutex::new(Vec::new()));
        let actor = DenonActor::new("SERIAL0000001".into(), cfg(), collector(&events)).start();
        // An entry that keeps the actor running after its addresses are dropped. With a wanted
        // connection, a handled message would give another reason.
        actor
            .send(RunCtx(|act: &mut DenonActor, ctx: &mut Ctx<_>| {
                act.want = true;
                ctx.run_later(Duration::from_millis(500), |_, _| {});
            }))
            .await
            .expect("send");
        let resend = Resend {
            addr: own_addr(&actor),
            without_state: false,
            disconnects: 0,
            received: Instant::now(),
        };
        drop(actor);
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let msg = media_command("volume_up");
        let Err(failure) = send_again(&resend, &cfg, &expected, &job(&msg)).await else {
            panic!("the command was sent again");
        };
        let expected = Failure {
            error: ServiceError::NotConnected,
            not_sent: Some(NotSent::Reason("disconnected, setup changed or stopped")),
        };
        assert_eq!(expected, failure);
        assert!(Arc::strong_count(&events) > 1, "the actor has ended");
    })
    .await;
}

#[tokio::test]
async fn a_command_is_not_sent_again_after_a_disconnect() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let msg = media_command("volume_up");
        rig.actor.do_send(DeviceMsg::Disconnect);
        let result = send_again(&resend(&rig, false, 0), &cfg, &expected, &job(&msg))
            .await
            .map_err(|f| f.error);
        assert_eq!(Err(ServiceError::NotConnected), result);
        // Time for a command that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(0, rig.telnet.count("MVUP"));
    })
    .await;
}

#[tokio::test]
async fn a_command_from_before_a_disconnect_is_not_sent_on_the_next_connection() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let connected = status_count(&rig.events, DeviceStatus::Connected);
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        until("connected again", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let msg = media_command("volume_up");
        // The command came before the disconnect.
        let result = send_again(&resend(&rig, false, 0), &cfg, &expected, &job(&msg))
            .await
            .map_err(|f| f.error);
        assert_eq!(Err(ServiceError::NotConnected), result);
        // Time for a command that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(0, rig.telnet.count("MVUP"));
    })
    .await;
}

#[tokio::test]
async fn a_resend_that_waits_for_a_connect_until_its_time_is_over_is_a_timeout() {
    local(async {
        let (rig, connected) =
            slow_start_rig_with(Duration::from_secs(3), Duration::from_secs(5)).await;
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let msg = Command {
            // Own limit: the wait ends 1.5 s from now, before the start ends.
            deadline: Instant::now() + Duration::from_millis(2500),
            ..media_command("mute_toggle")
        };
        // `slow_start_rig_with` disconnected once.
        let result = send_again(&resend(&rig, false, 1), &cfg, &expected, &job(&msg))
            .await
            .map_err(|f| f.error);
        assert_eq!(Err(ServiceError::Timeout), result);
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        // Time for a command that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(0, mute_lines(&rig));
    })
    .await;
}

#[tokio::test]
async fn a_resend_whose_connect_fails_during_the_wait_is_not_connected() {
    local(async {
        // The reads take longer than the request timeout: the start fails after about 2 s.
        let (rig, _) =
            slow_start_rig_with(Duration::from_secs(2), Duration::from_millis(500)).await;
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let msg = media_command("mute_toggle");
        let start = Instant::now();
        // `slow_start_rig_with` disconnected once.
        let result = send_again(&resend(&rig, false, 1), &cfg, &expected, &job(&msg))
            .await
            .map_err(|f| f.error);
        assert_eq!(Err(ServiceError::NotConnected), result);
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
        assert_eq!(0, mute_lines(&rig));
    })
    .await;
}

#[tokio::test]
async fn a_command_from_before_a_setup_change_is_not_sent_on_the_new_connection() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        // A new signal time connects again.
        let setup = DeviceConfig {
            signal_poll_secs: Some(60),
            ..cfg()
        };
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(setup)))
            .await
            .expect("update");
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let msg = media_command("volume_up");
        let result = send_again(&resend(&rig, false, 0), &cfg, &expected, &job(&msg))
            .await
            .map_err(|f| f.error);
        assert_eq!(Err(ServiceError::NotConnected), result);
        // Time for a command that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(0, rig.telnet.count("MVUP"));
    })
    .await;
}

#[tokio::test]
async fn a_command_is_not_sent_again_without_time_left() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let msg = Command {
            // Own limit: less than the time that a send needs.
            deadline: Instant::now() + Duration::from_millis(500),
            ..media_command("volume_up")
        };
        let result = send_again(&resend(&rig, false, 0), &cfg, &expected, &job(&msg))
            .await
            .map_err(|f| f.error);
        assert_eq!(Err(ServiceError::Timeout), result);
        // Time for a command that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(0, rig.telnet.count("MVUP"));
    })
    .await;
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
#[tokio::test]
async fn a_command_dropped_by_a_closed_telnet_connection_is_sent_again_over_http() {
    local(async {
        let rig = rig_on(Fake::start(false).await, |_| cfg(), in_standby, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let command = |cmd_id: &str| Command::api(EntityKind::MediaPlayer, cmd_id, None);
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
    })
    .await;
}

/// The answer is a timeout at the deadline. The send is not stopped: it holds the command lock
/// until it ends.
#[tokio::test]
async fn a_late_send_ends_after_its_timeout_and_holds_the_command_lock_until_then() {
    local(async {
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
            deadline: Instant::now() + Duration::from_millis(1500),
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
    })
    .await;
}

#[tokio::test]
async fn a_failed_mute_toggle_does_not_change_the_next_one() {
    local(async {
        let fake = Fake::start(true).await;
        let (_socket, port) = closed_port();
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let msg = media_command("mute_toggle");
        let unreachable = GatedAvr::from(avr_on(&fake, port, Duration::ZERO).await);
        let failed = send_command(&unreachable, None, &cfg, &expected, &job(&msg), None).await;
        assert!(
            matches!(failed, Err(ServiceError::ServiceUnavailable(_))),
            "{failed:?}"
        );
        // The receiver has not shown its mute: the toggle mutes.
        let avr = GatedAvr::from(avr_on(&fake, fake.port(), Duration::ZERO).await);
        send_command(&avr, None, &cfg, &expected, &job(&msg), None)
            .await
            .expect("mute toggle");
        assert_eq!(vec!["MUON".to_owned()], fake.commands());
    })
    .await;
}

#[tokio::test]
async fn a_failed_mute_does_not_change_the_next_toggle() {
    local(async {
        let fake = Fake::start(true).await;
        let (_socket, port) = closed_port();
        let (cfg, expected) = (cfg(), commands::Expected::default());
        let unreachable = GatedAvr::from(avr_on(&fake, port, Duration::ZERO).await);
        let mute = media_command("mute");
        let failed = send_command(&unreachable, None, &cfg, &expected, &job(&mute), None).await;
        assert!(
            matches!(failed, Err(ServiceError::ServiceUnavailable(_))),
            "{failed:?}"
        );
        // The receiver has not shown its mute: the toggle mutes.
        let avr = GatedAvr::from(avr_on(&fake, fake.port(), Duration::ZERO).await);
        let toggle = media_command("mute_toggle");
        send_command(&avr, None, &cfg, &expected, &job(&toggle), None)
            .await
            .expect("mute toggle");
        assert_eq!(vec!["MUON".to_owned()], fake.commands());
    })
    .await;
}

/// Start `msg` in a handler and, after its first step, run `between` in a ready entry. Both
/// entries start in the same handler, so the pass that ends the first step runs `between`
/// before the second step is polled. Gives the answer channel of the command.
async fn command_with_a_step_between(
    rig: &Rig,
    msg: Command,
    between: impl FnOnce(&mut DenonActor, &mut Ctx<DenonActor>) + Send + 'static,
) -> oneshot::Receiver<Result<(), ServiceError>> {
    let (reply, answer) = oneshot::channel();
    rig.actor
        .send(RunCtx(move |act: &mut DenonActor, ctx: &mut Ctx<_>| {
            act.command(msg, Some(reply), ctx);
            ctx.spawn(ready_rx(), move |_, act, ctx| between(act, ctx));
        }))
        .await
        .expect("send");
    answer
}

/// The answer of a command, within [`WAIT_LIMIT`].
async fn answer_of(
    answer: oneshot::Receiver<Result<(), ServiceError>>,
) -> Result<(), ServiceError> {
    tokio::time::timeout(WAIT_LIMIT, answer)
        .await
        .expect("answer in time")
        .expect("answer")
}

#[tokio::test]
async fn a_close_between_the_steps_of_a_command_sends_nothing_on_the_old_connection() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let answer = command_with_a_step_between(&rig, media_command("volume_up"), |act, ctx| {
            assert_first_step_ended(act);
            act.lost_connection(ctx);
        })
        .await;
        // No connect runs after the loss: the command is not sent again.
        assert_eq!(Err(ServiceError::NotConnected), answer_of(answer).await);
        // Time for a command that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(0, rig.telnet.count("MVUP"));
    })
    .await;
}

#[tokio::test]
async fn a_disconnect_between_the_steps_of_a_command_waits_for_the_send() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let disconnected = status_count(&rig.events, DeviceStatus::Disconnected);
        let answer = command_with_a_step_between(&rig, media_command("volume_up"), |act, ctx| {
            assert_first_step_ended(act);
            act.disconnect(ctx);
        })
        .await;
        // The disconnect waits for the command lock, so the send goes out first.
        assert_eq!(Ok(()), answer_of(answer).await);
        until("the send", || rig.telnet.count("MVUP") == 1).await;
        until("disconnected", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > disconnected
        })
        .await;
    })
    .await;
}

/// The first step of a command holds the command lock until the second step runs.
fn assert_first_step_ended(act: &DenonActor) {
    assert!(act.cmd_lock.try_lock().is_err(), "first step ended");
}

#[tokio::test]
async fn a_close_and_a_connect_between_the_steps_of_an_early_command_send_nothing() {
    local(async {
        let (rig, connected) = slow_start_rig().await;
        // The command does not read the state: it goes to the receiver before the start ends.
        let answer = command_with_a_step_between(&rig, media_command("volume_up"), |act, ctx| {
            assert_first_step_ended(act);
            assert!(
                act.early_tx.borrow().is_some(),
                "early receiver before the close"
            );
            act.lost_connection(ctx);
            act.start_connect(ctx);
        })
        .await;
        // A send before the end of the start stops at a new connect attempt, see `send_command`.
        assert_eq!(Ok(()), answer_of(answer).await);
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        // Time for a command that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(0, sent_lines(&rig, "MVUP"));
    })
    .await;
}

#[tokio::test]
async fn a_close_and_a_connect_between_the_steps_of_a_command_send_it_on_the_new_connection() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let answer = command_with_a_step_between(&rig, media_command("volume_up"), |act, ctx| {
            assert_first_step_ended(act);
            act.lost_connection(ctx);
            act.start_connect(ctx);
        })
        .await;
        // The command asks the actor again and waits for the new connection.
        assert_eq!(Ok(()), answer_of(answer).await);
        assert_eq!(2, rig.telnet.connections());
        // Time for a second send that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        // The fake does not tell the connections apart. That nothing goes to the old one is
        // checked by `a_close_between_the_steps_of_a_command_sends_nothing_on_the_old_connection`.
        assert_eq!(1, rig.telnet.count("MVUP"));
    })
    .await;
}

#[tokio::test]
async fn a_setup_change_between_the_steps_of_a_command_sends_nothing() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let connected = status_count(&rig.events, DeviceStatus::Connected);
        let answer = command_with_a_step_between(&rig, media_command("volume_up"), |act, ctx| {
            assert_first_step_ended(act);
            act.reconnect_for_config(ctx);
        })
        .await;
        // A command from before the change is not sent on the new connection.
        assert_eq!(Err(ServiceError::NotConnected), answer_of(answer).await);
        until("connected again", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        // Time for a command that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(0, rig.telnet.count("MVUP"));
    })
    .await;
}

#[tokio::test]
async fn a_command_whose_send_time_ends_between_its_steps_is_not_sent() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        // Own limit: the first step ends 500 ms before the send time of 1 s before the deadline.
        let deadline = Instant::now() + Duration::from_millis(1500);
        // Own limit: inside the send time, 400 ms before the deadline.
        let late = deadline - Duration::from_millis(400);
        let msg = Command {
            deadline,
            ..media_command("volume_up")
        };
        let answer = command_with_a_step_between(&rig, msg, move |act, _| {
            assert_first_step_ended(act);
            // Fake delay: the actor is busy until less than the send time is left.
            std::thread::sleep(late.saturating_duration_since(Instant::now())); // NOSONAR
        })
        .await;
        assert_eq!(Err(ServiceError::Timeout), answer_of(answer).await);
        // Time for a command that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(0, rig.telnet.count("MVUP"));
    })
    .await;
}

#[tokio::test]
async fn a_close_between_the_steps_of_a_remote_run_sends_no_step() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        let answer = command_with_a_step_between(&rig, cursor_up_sequence(), |act, ctx| {
            act.lost_connection(ctx);
        })
        .await;
        // A run is answered at once.
        assert_eq!(Ok(()), answer_of(answer).await);
        // Time for steps that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(0, mncup_sent(&rig));
    })
    .await;
}

/// When [`MAX_WAITING_CMDS`] commands wait, a tap and the hold of a button are dropped, and the
/// answer to the Remote is OK. The dropped command does not end a remote run. The end of the runs
/// still answers OK. The waiting commands are sent, and a later command passes again.
#[tokio::test]
async fn a_full_queue_drops_a_command_until_the_waiting_ones_are_sent() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the first read", || rig.telnet.count("SLP?") >= 1).await;
        rig.telnet.send("PWON");
        // Own limit: the taps wait this long, less than their 9 s limit.
        rig.actor
            .send(HoldCommandLock(Duration::from_millis(1500)))
            .await
            .expect("hold");
        for _ in 0..MAX_WAITING_CMDS {
            rig.actor.do_send(media_command("volume_up"));
        }
        let waiting = || rig.actor.send(WaitingCommands);
        assert_eq!(MAX_WAITING_CMDS, waiting().await.expect("send"));
        for end in hold_ends() {
            assert_eq!(Ok(()), rig.actor.send(end).await.expect("send"));
        }
        // Answered at once. Its steps wait for the lock behind the taps.
        let run = rig.actor.send(cursor_up_sequence()).await.expect("send");
        assert_eq!(Ok(()), run);
        assert!(ServiceError::TooManyWaiting.answers_ok());
        for command in [media_command("volume_down"), hold("volume_down")] {
            let answer = rig.actor.send(command).await.expect("send");
            assert_eq!(Err(ServiceError::TooManyWaiting), answer);
        }
        assert_eq!(MAX_WAITING_CMDS, waiting().await.expect("send"));
        until("the waiting taps", || {
            rig.telnet.count("MVUP") == MAX_WAITING_CMDS
        })
        .await;
        until("all steps of the run", || mncup_sent(&rig) == 3).await;
        assert_eq!(0, waiting().await.expect("send"));
        assert_eq!(0, rig.telnet.count("MVDOWN"), "a dropped command was sent");
        let answer = rig.actor.send(media_command("volume_down")).await;
        assert_eq!(Ok(()), answer.expect("send"));
        until("the later command", || rig.telnet.count("MVDOWN") == 1).await;
    })
    .await;
}
