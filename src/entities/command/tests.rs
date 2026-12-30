// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Test helpers and tests of the parse of entity commands, as the handlers do it before the
//! device actor, and tests of the entities.

use super::{DeviceOp, EntityCommand};
use crate::config_store::DeviceConfig;
use crate::entities::media_player::{self, Action};
use crate::entities::number::NumberOp;
use crate::entities::remote::{self, RemoteRun};
use crate::entities::select::SelectOp;
use crate::entities::switch::SwitchOp;
use crate::entities::tests::{cfg, definition};
use crate::entities::{EntityKind, NumberKind, SelectKind, SwitchKind};
use crate::errors::{BlockReason, ServiceError};
use crate::logging::RemoteText;
use serde_json::{Map, Value, json};
use std::borrow::Cow;
use std::time::Duration;
use ucr_integration::entity::{self as lib, EntityKind as _};

impl EntityCommand {
    /// The command `cmd_id` of the Integration API with `params` for the entity `kind`, as the
    /// library reads it. A sensor has no commands: its commands are not supported. For tests:
    /// the live path is the library.
    pub fn from_api(
        kind: EntityKind,
        cmd_id: &str,
        params: Map<String, Value>,
    ) -> Result<Self, ServiceError> {
        let command = match kind {
            EntityKind::MediaPlayer => {
                lib::MediaPlayer::parse_command(cmd_id, params).map(Self::MediaPlayer)
            }
            EntityKind::Remote => lib::Remote::parse_command(cmd_id, params).map(Self::Remote),
            EntityKind::Select(kind) => {
                lib::Select::parse_command(cmd_id, params).map(|c| Self::Select(kind, c))
            }
            EntityKind::Switch(kind) => {
                lib::Switch::parse_command(cmd_id, params).map(|c| Self::Switch(kind, c))
            }
            EntityKind::Number(kind) => {
                lib::Number::parse_command(cmd_id, params).map(|c| Self::Number(kind, c))
            }
            EntityKind::Sensor(_) => {
                let text = format!("Unknown command: {}", RemoteText(cmd_id));
                return Err(ServiceError::NotSupported(text));
            }
        };
        command.map_err(ServiceError::from)
    }
}

/// The log name and the parse of a command that the library takes. Panics when the library
/// refuses it.
fn typed(
    kind: EntityKind,
    cmd_id: &str,
    params: Value,
) -> (Cow<'static, str>, Result<DeviceOp, ServiceError>) {
    let params = params.as_object().cloned().unwrap_or_default();
    EntityCommand::from_api(kind, cmd_id, params)
        .unwrap_or_else(|e| panic!("{cmd_id}: {e}"))
        .parse()
}

/// The parse of a command, also one that the library refuses.
fn parsed(kind: EntityKind, cmd_id: &str, params: Value) -> Result<DeviceOp, ServiceError> {
    let params = params.as_object().cloned().unwrap_or_default();
    EntityCommand::from_api(kind, cmd_id, params).and_then(|cmd| cmd.parse().1)
}

/// The run of a media player or remote command.
fn run(kind: EntityKind, cmd_id: &str, params: Value) -> Result<RemoteRun, ServiceError> {
    match typed(kind, cmd_id, params).1 {
        Ok(DeviceOp::Run(run)) => Ok(run),
        Ok(other) => panic!("{cmd_id}: not a run: {other:?}"),
        Err(e) => Err(e),
    }
}

/// The action of a media player command.
fn action(cmd_id: &str, params: Value) -> Result<Action, ServiceError> {
    run(EntityKind::MediaPlayer, cmd_id, params).map(|run| {
        assert_eq!((1, 1), (run.actions.len(), run.repeat), "{cmd_id}: {run:?}");
        run.actions.into_iter().next().expect("one action")
    })
}

/// The run of `send_cmd` with these parameters.
fn send_cmd(params: Value) -> Result<RemoteRun, ServiceError> {
    run(EntityKind::Remote, "send_cmd", params)
}

/// Parameters for every media player command that reads one.
fn media_params() -> Value {
    json!({
        "volume": 40, "source": "CD", "mode": "STEREO", "repeat": "ALL", "shuffle": true,
        "media_position": 10, "media_id": "x", "group_members": ["media_player.kitchen"]
    })
}

/// A command of the Integration API that the receiver has no command for sends nothing and is
/// answered OK. Its name is the log name.
#[test]
fn a_command_of_the_api_without_a_receiver_command_is_blocked() {
    for name in [
        "fast_forward",
        "rewind",
        "seek",
        "digit_0",
        "digit_9",
        "function_red",
        "home",
        "guide",
        "play_media",
        "clear_playlist",
    ] {
        let (log_name, result) = typed(EntityKind::MediaPlayer, name, media_params());
        assert_eq!(name, log_name);
        let e = result.expect_err(name);
        assert!(matches!(e, ServiceError::Blocked(_)), "{name}: {e:?}");
        assert!(e.answers_ok(), "{name}");
    }
}

/// A simple command is a command of the table or up to 28 characters of printable ASCII text for
/// the receiver. A command name of the remote entity is blocked and answers OK. Other text is not
/// supported (501) and is not sent.
#[test]
fn a_simple_command_is_a_table_command_or_text_for_the_receiver() {
    let simple = |name: &str| typed(EntityKind::MediaPlayer, name, json!({}));
    let (name, op) = simple("OUTPUT_1");
    assert_eq!("OUTPUT_1", name);
    assert!(
        matches!(op, Ok(DeviceOp::Run(ref run)) if matches!(run.actions.as_slice(), [Action::Simple(e)] if e.name == "OUTPUT_1"))
    );
    for text in ["PWON", &"X".repeat(28)] {
        let (name, op) = simple(text);
        assert_eq!(text, name);
        assert!(
            matches!(op, Ok(DeviceOp::Run(ref run)) if matches!(run.actions.as_slice(), [Action::Raw(t)] if t == text)),
            "{text}: {op:?}"
        );
    }
    // A command name of the remote entity as a simple command is not text for the receiver: it
    // is `Blocked`, as with `send_cmd` of the remote entity.
    for text in ["send_cmd", "send_cmd_sequence"] {
        let (name, op) = simple(text);
        assert_eq!(text, name);
        assert_eq!(Err(media_player::no_command(text)), op, "{text}");
    }
    for text in ["send_cmd", "send_cmd_sequence", "stop_send"] {
        let named = media_player::named(text);
        assert_eq!(Err(media_player::no_command(text)), named, "{text}");
        // The reason has the static name, not a copy.
        assert!(
            matches!(
                named,
                Err(ServiceError::Blocked(BlockReason::NoCommand(
                    Cow::Borrowed(_)
                )))
            ),
            "{text}"
        );
    }
    // `stop_send` is a command id of the media player that the library refuses (501).
    let stop = parsed(EntityKind::MediaPlayer, "stop_send", json!({}));
    assert!(
        matches!(stop, Err(ServiceError::NotSupported(_))),
        "{stop:?}"
    );
    for text in [&"X".repeat(29), "caf\u{e9}", "PW\u{7f}"] {
        let (name, op) = simple(text);
        assert_eq!(text, name);
        assert!(
            matches!(op, Err(ServiceError::NotSupported(_))),
            "{text}: {op:?}"
        );
    }
    assert_eq!(
        Some(ServiceError::NotSupported(
            r#"Unknown command: "PW\rZMOFF""#.into()
        )),
        simple("PW\rZMOFF").1.err()
    );
}

/// The parameters of a media player command come from the library, and the actions keep them.
#[test]
fn media_player_parameters_reach_the_action() {
    assert_eq!(
        Ok(Action::Volume(40)),
        action("volume", json!({ "volume": 40 }))
    );
    for (mode, expected) in [
        ("OFF", denon_marantz::heos::RepeatMode::Off),
        ("ALL", denon_marantz::heos::RepeatMode::OnAll),
        ("ONE", denon_marantz::heos::RepeatMode::OnOne),
    ] {
        let repeat = action("repeat", json!({ "repeat": mode }));
        assert_eq!(Ok(Action::Repeat(expected)), repeat, "{mode}");
    }
    let shuffle = action("shuffle", json!({ "shuffle": false }));
    assert_eq!(Ok(Action::Shuffle(false)), shuffle);
    let source = action("select_source", json!({ "source": "CD" }));
    assert_eq!(Ok(Action::SelectSource("CD".into())), source);
    let mode = action("select_sound_mode", json!({ "mode": "Movie" }));
    assert_eq!(Ok(Action::SelectSoundMode("Movie".into())), mode);
    assert_eq!(Ok(Action::Mute(true)), action("mute", json!({})));
    assert_eq!(Ok(Action::Mute(false)), action("unmute", json!({})));
}

/// A media player command id of the API is never sent to the receiver as text: it has an action,
/// or it is `Blocked`, or the library refuses it (`stop_send`). Its log name is the command id,
/// without a copy.
#[test]
fn a_media_player_command_id_is_an_action_or_blocked() {
    use strum::VariantNames;
    const WITH_ACTION: &[&str] = &[
        "on",
        "off",
        "toggle",
        "play_pause",
        "stop",
        "previous",
        "next",
        "volume",
        "volume_up",
        "volume_down",
        "mute_toggle",
        "mute",
        "unmute",
        "cursor_up",
        "cursor_down",
        "cursor_left",
        "cursor_right",
        "cursor_enter",
        "back",
        "menu",
        "context_menu",
        "info",
        "channel_up",
        "channel_down",
        "select_source",
        "select_sound_mode",
        "repeat",
        "shuffle",
    ];
    let ids = uc_api::MediaPlayerCommand::VARIANTS;
    for name in WITH_ACTION {
        assert!(ids.contains(name), "{name}");
    }
    // The library refuses `stop_send` for a media player without press-and-hold.
    for name in ids.iter().filter(|name| **name != "stop_send") {
        let (log_name, _) = typed(EntityKind::MediaPlayer, name, media_params());
        assert!(
            matches!(log_name, Cow::Borrowed(n) if n == *name),
            "{name}: {log_name:?}"
        );
        let result = action(name, media_params());
        if WITH_ACTION.contains(name) {
            assert!(
                matches!(result, Ok(ref a) if !matches!(a, Action::Raw(_) | Action::Simple(_))),
                "{name}: {result:?}"
            );
        } else {
            assert!(
                matches!(result, Err(ServiceError::Blocked(_))),
                "{name}: {result:?}"
            );
        }
    }
}

/// The group and playback transfer commands of the API send nothing to the receiver, from the
/// media player and from the remote entity: they are `Blocked`. As a command of the media player
/// without a parameter that it needs, one is a bad request (400) of the library. A hold of one
/// sends nothing either.
#[test]
fn group_and_transfer_commands_send_nothing() {
    const IDS: [&str; 10] = [
        "join",
        "unjoin",
        "set_group",
        "group_volume",
        "group_volume_up",
        "group_volume_down",
        "group_mute_toggle",
        "group_mute",
        "group_unmute",
        "transfer_playback",
    ];
    const NEED_A_PARAMETER: [&str; 3] = ["join", "set_group", "group_volume"];
    for name in IDS {
        let with_parameters = parsed(EntityKind::MediaPlayer, name, media_params());
        let blocked = Err(media_player::no_command(name));
        assert_eq!(blocked, with_parameters, "{name}");
        let without_parameters = parsed(EntityKind::MediaPlayer, name, json!({}));
        if NEED_A_PARAMETER.contains(&name) {
            assert!(
                matches!(without_parameters, Err(ServiceError::BadRequest(_))),
                "{name}: {without_parameters:?}"
            );
        } else {
            assert_eq!(blocked, without_parameters, "{name}");
        }
        if let Some(hold) = lib::MediaPlayer::held(name.to_owned(), None) {
            let held = EntityCommand::MediaPlayerPressAndHold(hold).parse().1;
            assert_eq!(blocked, held, "{name}");
        }
        assert_eq!(
            Err(media_player::no_command(name)),
            media_player::named(name),
            "{name}"
        );
        let send = json!({ "command": name });
        assert_eq!(
            blocked,
            parsed(EntityKind::Remote, "send_cmd", send),
            "{name}"
        );
        assert_eq!(blocked, held_parse(hold(name), true).1, "{name}");
        let sequence = json!({ "sequence": ["back", name] });
        assert_eq!(
            blocked,
            parsed(EntityKind::Remote, "send_cmd_sequence", sequence),
            "{name}"
        );
    }
}

/// A command name of the remote entity that is a command id of the API with a parameter: a name
/// that the receiver has no command for is `Blocked` and answers OK, with its static name. A name
/// that the receiver has a command for is a bad request (400), because a name has no parameter.
/// This holds for the name alone, in `send_cmd`, in a sequence and in a hold. No other command id
/// of the API is a bad request as a name.
#[test]
fn a_command_name_that_needs_a_parameter_is_blocked_or_a_bad_request() {
    use strum::VariantNames;
    const NO_COMMAND: [&str; 5] = ["join", "set_group", "group_volume", "seek", "play_media"];
    const BAD_REQUEST: [&str; 5] = [
        "volume",
        "repeat",
        "shuffle",
        "select_source",
        "select_sound_mode",
    ];
    // The four paths of a command name.
    let paths = |name: &str| {
        let sequence = json!({ "sequence": ["back", name] });
        [
            media_player::named(name).map(|_| ()),
            parsed(EntityKind::Remote, "send_cmd", json!({ "command": name })).map(|_| ()),
            parsed(EntityKind::Remote, "send_cmd_sequence", sequence).map(|_| ()),
            held_parse(hold(name), true).1.map(|_| ()),
        ]
    };
    for name in NO_COMMAND {
        for result in paths(name) {
            assert!(
                matches!(
                    &result,
                    Err(ServiceError::Blocked(BlockReason::NoCommand(Cow::Borrowed(n)))) if *n == name
                ),
                "{name}: {result:?}"
            );
            assert!(result.is_err_and(|e| e.answers_ok()), "{name}");
        }
    }
    for name in BAD_REQUEST {
        for result in paths(name) {
            assert!(
                matches!(result, Err(ServiceError::BadRequest(_))),
                "{name}: {result:?}"
            );
        }
    }
    for name in uc_api::MediaPlayerCommand::VARIANTS {
        let result = media_player::named(name);
        assert_eq!(
            BAD_REQUEST.contains(name),
            matches!(result, Err(ServiceError::BadRequest(_))),
            "{name}: {result:?}"
        );
    }
}

/// The volume is an integer from 0 to 100. The library refuses a missing or wrong parameter
/// (400).
#[test]
fn media_player_parameters_are_checked() {
    let refused = |cmd_id: &str, params: Value| {
        let map = params.as_object().cloned().unwrap_or_default();
        let e = lib::MediaPlayer::parse_command(cmd_id, map).expect_err("refused");
        assert_eq!(400, e.status(), "{cmd_id} {params}: {e:?}");
    };
    for value in [json!(101), json!(-1), json!(40.5), json!("40"), Value::Null] {
        refused("volume", json!({ "volume": value }));
    }
    for (value, volume) in [(json!(0), 0), (json!(100), 100), (json!(100.0), 100)] {
        let result = action("volume", json!({ "volume": value }));
        assert!(
            matches!(result, Ok(Action::Volume(v)) if v == volume),
            "{value}: {result:?}"
        );
    }
    for (cmd_id, params) in [
        ("volume", json!({})),
        ("repeat", json!({})),
        ("shuffle", json!({ "shuffle": "true" })),
    ] {
        refused(cmd_id, params);
    }
}

/// Text for the receiver is sent as it is, with `send_cmd` and in a sequence.
#[test]
fn remote_text_for_the_receiver_is_sent_as_it_is() {
    for text in ["MVUP", "PWON", "SIGAME", "Z2ON", "MV 50"] {
        let run = send_cmd(json!({ "command": text })).expect(text);
        assert!(
            matches!(run.actions.as_slice(), [Action::Raw(t)] if t == text),
            "{text}: {run:?}"
        );
    }
    let sequence = json!({ "sequence": ["MVUP", "PWON", "SIGAME"] });
    let run = run(EntityKind::Remote, "send_cmd_sequence", sequence).expect("sequence");
    let texts: Vec<&str> = run
        .actions
        .iter()
        .map(|action| match action {
            Action::Raw(text) => text.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(["MVUP", "PWON", "SIGAME"], texts.as_slice());
}

/// The log name is the command id of the API.
#[test]
fn the_log_name_is_the_command_id() {
    for (kind, cmd_id, params) in [
        (EntityKind::MediaPlayer, "on", json!({})),
        (EntityKind::MediaPlayer, "volume", json!({ "volume": 1 })),
        (
            EntityKind::Remote,
            "send_cmd_sequence",
            json!({ "sequence": ["back"] }),
        ),
        (EntityKind::Remote, "toggle", json!({})),
        (
            EntityKind::Select(SelectKind::Dimmer),
            "select_next",
            json!({}),
        ),
        (
            EntityKind::Switch(SwitchKind::DynamicEq),
            "toggle",
            json!({}),
        ),
        (
            EntityKind::Number(NumberKind::Bass),
            "set_value",
            json!({ "value": 1 }),
        ),
    ] {
        assert_eq!(cmd_id, typed(kind, cmd_id, params).0, "{kind:?}");
    }
}

/// A digit above 9, which no Remote sends, is `Blocked` as each command that the receiver has no
/// command for: nothing is sent, and the answer is OK. Its name is the name that the library
/// gives it.
#[test]
fn a_digit_above_9_is_blocked() {
    let (name, result) = media_player::parse(lib::MediaPlayerCommand::Digit(10));
    assert!(matches!(name, Cow::Borrowed("digit_9")), "{name:?}");
    let e = result.expect_err("no action");
    assert_eq!(
        ServiceError::Blocked(BlockReason::NoCommand(Cow::Borrowed("digit_9"))),
        e
    );
    assert!(e.answers_ok());
}

/// A command of the table and a command id of the API give a static log name. Only other text is
/// copied.
#[test]
fn the_log_name_is_static_for_known_names() {
    for text in [
        "OUTPUT_1",
        "cursor_up",
        "fast_forward",
        "send_cmd",
        "stop_send",
    ] {
        let name = super::text_name(text);
        assert!(
            matches!(name, Cow::Borrowed(t) if t == text),
            "{text}: {name:?}"
        );
    }
    for text in ["PWON", "MV 50", "caf\u{e9}"] {
        let name = super::text_name(text);
        assert!(
            matches!(name, Cow::Owned(ref t) if t == text),
            "{text}: {name:?}"
        );
    }
    let (name, _) = typed(EntityKind::Remote, "send_cmd", json!({ "command": "back" }));
    assert!(matches!(name, Cow::Borrowed("back")), "{name:?}");
    let (name, _) = typed(EntityKind::MediaPlayer, "OUTPUT_1", json!({}));
    assert!(matches!(name, Cow::Borrowed("OUTPUT_1")), "{name:?}");
    let (name, _) = typed(EntityKind::Remote, "send_cmd", json!({ "command": "MVUP" }));
    assert!(matches!(name, Cow::Owned(ref t) if t == "MVUP"), "{name:?}");
}

/// The log name of a long text keeps only what the log writes of it.
#[test]
fn the_log_name_of_a_long_text_is_short() {
    let long = "X".repeat(100_000);
    let name = super::text_name(&long);
    assert!(name.len() <= 101, "{}", name.len());
    assert_eq!(RemoteText(&long).to_string(), RemoteText(&name).to_string());
}

#[test]
fn remote_commands_map_to_runs() {
    let send = send_cmd(json!({ "command": "cursor_up", "repeat": 3, "delay": 100 })).expect("ok");
    assert!(matches!(send.actions.as_slice(), [Action::CursorUp]));
    assert_eq!((3, Duration::from_millis(100)), (send.repeat, send.delay));
    let sequence = json!({ "sequence": ["back", "cursor_down", "OUTPUT_1", "PWON"] });
    let run = run(EntityKind::Remote, "send_cmd_sequence", sequence).expect("ok");
    assert!(matches!(
        run.actions.as_slice(),
        [
            Action::Back,
            Action::CursorDown,
            Action::Simple(_),
            Action::Raw(_)
        ]
    ));
    assert_eq!((1, Duration::ZERO), (run.repeat, run.delay));
    for (cmd_id, expected) in [
        ("on", Action::On),
        ("off", Action::Off),
        ("toggle", Action::Toggle),
    ] {
        let run = self::run(EntityKind::Remote, cmd_id, json!({}));
        assert_eq!(Ok(RemoteRun::once(expected)), run, "{cmd_id}");
    }
}

/// A sequence of the API names `on`, `off` and `toggle` maps to their actions.
#[test]
fn a_sequence_of_power_commands_maps_to_their_actions() {
    let sequence = json!({ "sequence": ["on", "off", "toggle"] });
    let run = run(EntityKind::Remote, "send_cmd_sequence", sequence).expect("ok");
    assert!(
        matches!(
            run.actions.as_slice(),
            [Action::On, Action::Off, Action::Toggle]
        ),
        "{run:?}"
    );
}

/// The repeat count is at most 20, and the `repeat: 4` of a held button is 1. The delay is at
/// most 5 s, and 0 when it is not set.
#[test]
fn the_remote_limits_repeat_and_delay() {
    for (value, expected) in [(0, 1), (1, 1), (4, 1), (5, 5), (20, 20), (50, 20)] {
        let send = send_cmd(json!({ "command": "back", "repeat": value })).expect("ok");
        assert_eq!(expected, send.repeat, "repeat {value}");
    }
    let sequence = json!({ "sequence": ["back"], "repeat": 4, "delay": 60_000 });
    let run = run(EntityKind::Remote, "send_cmd_sequence", sequence).expect("ok");
    assert_eq!((1, Duration::from_secs(5)), (run.repeat, run.delay));
    let send = send_cmd(json!({ "command": "back", "delay": 5_000 })).expect("ok");
    assert_eq!(Duration::from_secs(5), send.delay);
}

#[test]
fn the_remote_refuses_bad_commands() {
    let bad = |text: &str| Some(ServiceError::BadRequest(text.into()));
    assert_eq!(
        bad("Invalid parameter: command"),
        send_cmd(json!({ "command": "" })).err()
    );
    assert_eq!(
        bad(r#"Unsupported command: "remote.on\n""#),
        send_cmd(json!({ "command": "remote.on\n" })).err()
    );
    // A media player command without its parameter, that the receiver has a command for.
    for name in ["volume", "select_source", "select_sound_mode"] {
        let result = send_cmd(json!({ "command": name }));
        assert!(
            matches!(result, Err(ServiceError::BadRequest(_))),
            "{name}: {result:?}"
        );
    }
    // A media player command id is not a command of the remote entity: the library answers 501.
    let e = lib::Remote::parse_command("cursor_up", Map::new()).expect_err("cursor_up");
    assert_eq!(501, e.status());
    let sequence = |names: Vec<&str>| {
        run(
            EntityKind::Remote,
            "send_cmd_sequence",
            json!({ "sequence": names }),
        )
    };
    assert!(sequence(vec!["back"; 100]).is_ok());
    assert_eq!(
        bad("A sequence must have 1 to 100 commands"),
        sequence(vec!["back"; 101]).err()
    );
    // A name without a receiver command does not hide a bad name after it or before it.
    let no_command = media_player::no_command("stop_send");
    assert!(no_command.answers_ok());
    assert_eq!(
        Some(no_command),
        sequence(vec!["back", "stop_send", "send_cmd"]).err()
    );
    for names in [["stop_send", "remote.on"], ["remote.on", "stop_send"]] {
        assert_eq!(
            bad(r#"Unsupported command: "remote.on""#),
            sequence(names.to_vec()).err(),
            "{names:?}"
        );
    }
    assert_eq!(
        bad("Invalid command in sequence"),
        sequence(vec!["stop_send", ""]).err()
    );
    let result = sequence(vec!["stop_send", "bad\n"]);
    assert!(
        matches!(result, Err(ServiceError::NotSupported(_))),
        "{result:?}"
    );
    // The number of commands times the repeat count that is used is at most 200.
    let repeated = |count: usize, repeat: u32| {
        run(
            EntityKind::Remote,
            "send_cmd_sequence",
            json!({ "sequence": vec!["back"; count], "repeat": repeat }),
        )
    };
    for (count, repeat) in [(100, 2), (10, 20), (10, 50), (100, 4)] {
        let run = repeated(count, repeat).expect("at most 200 presses");
        assert!(run.steps() <= 200, "{count} x {repeat}");
    }
    assert_eq!(
        bad("Sequence too long: 300 presses, the limit is 200"),
        repeated(100, 3).err()
    );
    assert_eq!(
        bad("Sequence too long: 220 presses, the limit is 200"),
        repeated(11, 50).err()
    );
    assert_eq!(
        bad("Invalid command in sequence"),
        sequence(vec!["back", ""]).err()
    );
}

/// The library refuses a sequence or a command of the wrong type, and a missing command.
#[test]
fn the_library_refuses_bad_remote_parameters() {
    for (cmd_id, params) in [
        ("send_cmd_sequence", json!({ "sequence": "back" })),
        ("send_cmd_sequence", json!({ "sequence": [] })),
        ("send_cmd", json!({ "command": 1 })),
        ("send_cmd", json!({})),
    ] {
        let map = params.as_object().cloned().unwrap_or_default();
        let e = lib::Remote::parse_command(cmd_id, map).expect_err("refused");
        assert_eq!(400, e.status(), "{cmd_id} {params}: {e:?}");
    }
}

/// A command name of the remote entity, and a command of the API without a receiver command, is
/// `Blocked`, also in a sequence. The upper-case form of a remote command name is text for the
/// receiver.
#[test]
fn a_remote_command_without_a_receiver_command_is_blocked() {
    for name in ["send_cmd", "send_cmd_sequence", "stop_send", "fast_forward"] {
        let one = send_cmd(json!({ "command": name }));
        assert!(
            matches!(one, Err(ServiceError::Blocked(_))),
            "{name}: {one:?}"
        );
        let params = json!({ "sequence": ["cursor_up", name] });
        let sequence = run(EntityKind::Remote, "send_cmd_sequence", params);
        assert!(
            matches!(sequence, Err(ServiceError::Blocked(_))),
            "{name}: {sequence:?}"
        );
    }
    let upper = send_cmd(json!({ "command": "STOP_SEND" })).expect("text");
    assert!(matches!(upper.actions.as_slice(), [Action::Raw(_)]));
}

/// Without the press-and-hold feature, `stop_send` is not supported: the Remote does not send
/// it. If it comes anyway, the answer is 501.
#[test]
fn stop_send_is_not_supported() {
    for params in [json!({}), json!({ "command": "VOLUME_UP" })] {
        let stop = run(EntityKind::Remote, "stop_send", params);
        assert!(
            matches!(stop, Err(ServiceError::NotSupported(ref t)) if t == "Unknown command: stop_send"),
            "{stop:?}"
        );
    }
}

/// The hold of `command`, as the library gives it to an entity with press-and-hold.
fn hold(command: &str) -> lib::RemoteCommand {
    lib::Remote::held(command.into(), None).expect("a hold")
}

/// The release of the hold of `command`.
fn release(command: &str, reason: lib::ReleaseReason) -> lib::RemoteCommand {
    lib::Remote::held(command.into(), Some(reason)).expect("a release")
}

/// `stop_send` while nothing is held.
fn stop_send() -> lib::RemoteCommand {
    lib::Remote::parse_command("stop_send", Map::new()).expect("a stop")
}

/// The parse of a remote command, with the press-and-hold switch on or off.
fn held_parse(
    cmd: lib::RemoteCommand,
    press_and_hold: bool,
) -> (Cow<'static, str>, Result<DeviceOp, ServiceError>) {
    if press_and_hold {
        EntityCommand::PressAndHold(cmd).parse()
    } else {
        EntityCommand::Remote(cmd).parse()
    }
}

/// With press-and-hold, a hold is the run of its command, once, with the pace of a button that
/// repeats. A release, for any reason, and a stop end the runs. Other commands parse as without
/// press-and-hold.
#[test]
fn press_and_hold_parses_the_hold_the_release_and_the_stop() {
    use lib::ReleaseReason as R;
    for (command, action, pace) in [
        ("volume_up", Action::VolumeUp, Some(remote::HoldPace::Level)),
        (
            "cursor_down",
            Action::CursorDown,
            Some(remote::HoldPace::Cursor),
        ),
        ("mute_toggle", Action::MuteToggle, None),
        (
            "TUNER_PRESET_UP",
            Action::Simple(
                crate::entities::simple_commands::get("TUNER_PRESET_UP").expect("entry"),
            ),
            None,
        ),
    ] {
        let (name, op) = held_parse(hold(command), true);
        assert_eq!(command, name);
        let expected = RemoteRun {
            hold_pace: pace,
            ..RemoteRun::once(action)
        };
        assert_eq!(Ok(DeviceOp::Run(expected)), op, "{command}");
    }
    for reason in [
        R::Released,
        R::KeepAliveTimeout,
        R::RemoteGone,
        R::Replaced,
        R::Removed,
        R::Shutdown,
    ] {
        let (name, op) = held_parse(release("volume_up", reason), true);
        assert_eq!("stop_send", name);
        assert!(matches!(op, Ok(DeviceOp::EndRuns)), "{reason:?}: {op:?}");
    }
    let (name, op) = held_parse(stop_send(), true);
    assert_eq!("stop_send", name);
    assert!(matches!(op, Ok(DeviceOp::EndRuns)), "{op:?}");
    // A tap and the other commands keep their parse.
    let send = lib::Remote::parse_command(
        "send_cmd",
        json!({ "command": "volume_up", "repeat": 4 })
            .as_object()
            .cloned()
            .expect("params"),
    )
    .expect("send");
    let (name, op) = held_parse(send, true);
    assert_eq!("volume_up", name);
    assert_eq!(Ok(DeviceOp::Run(RemoteRun::once(Action::VolumeUp))), op);
    let (name, op) = held_parse(lib::RemoteCommand::On, true);
    assert_eq!("on", name);
    assert!(matches!(op, Ok(DeviceOp::Run(_))), "{op:?}");
}

/// A hold of a command that `send_cmd` refuses gets the same error: it does not reach the actor.
#[test]
fn a_hold_is_refused_as_its_tap() {
    for command in ["remote.on", "caf\u{e9}", "send_cmd", "fast_forward"] {
        let tap = send_cmd(json!({ "command": command })).map(drop);
        let (_, held) = held_parse(hold(command), true);
        assert_eq!(tap.err(), held.err(), "{command}");
    }
}

/// Without press-and-hold, a hold, a release and a stop are not supported (501): the library does
/// not send them to an entity without the feature.
#[test]
fn without_press_and_hold_the_hold_commands_are_not_supported() {
    for cmd in [
        hold("volume_up"),
        release("volume_up", lib::ReleaseReason::Released),
        stop_send(),
    ] {
        let (name, op) = held_parse(cmd, false);
        assert_eq!(
            Err(ServiceError::NotSupported(format!(
                "Unknown command: {name}"
            ))),
            op,
            "{name}"
        );
    }
}

/// The hold of the media player command `cmd_id`, as the library gives it to an entity with
/// press-and-hold.
fn media_hold(cmd_id: &str) -> lib::MediaPlayerCommand {
    lib::MediaPlayer::held(cmd_id.into(), None).expect("a hold")
}

/// The release of the hold of the media player command `cmd_id`.
fn media_release(cmd_id: &str, reason: lib::ReleaseReason) -> lib::MediaPlayerCommand {
    lib::MediaPlayer::held(cmd_id.into(), Some(reason)).expect("a release")
}

/// The media player command `cmd_id` without parameters: a tap.
fn media_tap(cmd_id: &str) -> lib::MediaPlayerCommand {
    lib::MediaPlayer::parse_command(cmd_id, Map::new()).expect("a tap")
}

/// With press-and-hold, a hold of the media player is the run of its command, once, with the
/// pace of a button that repeats, and with the log name of its tap. A release, for any reason,
/// ends the runs. Other commands parse as without press-and-hold.
#[test]
fn media_player_press_and_hold_parses_the_hold_and_the_release() {
    use lib::ReleaseReason as R;
    let entry = |name| Action::Simple(crate::entities::simple_commands::get(name).expect("entry"));
    for (cmd_id, action, pace) in [
        ("volume_up", Action::VolumeUp, Some(remote::HoldPace::Level)),
        (
            "volume_down",
            Action::VolumeDown,
            Some(remote::HoldPace::Level),
        ),
        (
            "cursor_down",
            Action::CursorDown,
            Some(remote::HoldPace::Cursor),
        ),
        (
            "FRONT_LEFT_UP",
            entry("FRONT_LEFT_UP"),
            Some(remote::HoldPace::Level),
        ),
        ("mute_toggle", Action::MuteToggle, None),
        ("play_pause", Action::PlayPause, None),
        ("TUNER_PRESET_UP", entry("TUNER_PRESET_UP"), None),
        ("PWON", Action::Raw("PWON".into()), None),
    ] {
        let (name, op) = EntityCommand::MediaPlayerPressAndHold(media_hold(cmd_id)).parse();
        assert_eq!(cmd_id, name);
        let (tap_name, _) = EntityCommand::MediaPlayer(media_tap(cmd_id)).parse();
        assert_eq!(
            matches!(tap_name, Cow::Borrowed(_)),
            matches!(name, Cow::Borrowed(_)),
            "{cmd_id}"
        );
        let expected = RemoteRun {
            hold_pace: pace,
            ..RemoteRun::once(action)
        };
        assert_eq!(Ok(DeviceOp::Run(expected)), op, "{cmd_id}");
    }
    for reason in [
        R::Released,
        R::KeepAliveTimeout,
        R::RemoteGone,
        R::Replaced,
        R::Removed,
        R::Shutdown,
    ] {
        let release = media_release("volume_up", reason);
        let (name, op) = EntityCommand::MediaPlayerPressAndHold(release).parse();
        assert!(matches!(name, Cow::Borrowed("stop_send")), "{name:?}");
        assert_eq!(Ok(DeviceOp::EndRuns), op, "{reason:?}");
    }
    // A tap and the other commands keep their parse.
    for cmd in [
        media_tap("volume_up"),
        media_tap("PWON"),
        lib::MediaPlayerCommand::On,
        lib::MediaPlayerCommand::Volume(40),
    ] {
        let tap = EntityCommand::MediaPlayer(cmd.clone()).parse();
        assert!(matches!(tap.1, Ok(DeviceOp::Run(_))), "{tap:?}");
        assert_eq!(tap, EntityCommand::MediaPlayerPressAndHold(cmd).parse());
    }
    let cmd = EntityCommand::MediaPlayerPressAndHold(media_hold("volume_up"));
    assert_eq!(EntityKind::MediaPlayer, cmd.kind());
}

/// A hold of a media player command that the driver refuses as a tap gets the same name and the
/// same error: it does not reach the actor.
#[test]
fn a_media_player_hold_is_refused_as_its_tap() {
    for cmd_id in ["fast_forward", "send_cmd", "caf\u{e9}", "digit_3"] {
        let tap = EntityCommand::MediaPlayer(media_tap(cmd_id)).parse();
        assert!(tap.1.is_err(), "{cmd_id}: {tap:?}");
        let held = EntityCommand::MediaPlayerPressAndHold(media_hold(cmd_id)).parse();
        assert_eq!(tap, held, "{cmd_id}");
    }
}

/// Without press-and-hold, the parse of the media player does not support a hold and a release
/// (501). The library does not send them to an entity without the feature.
#[test]
fn without_press_and_hold_the_media_player_parse_does_not_support_a_hold_and_a_release() {
    for (cmd, name) in [
        (media_hold("volume_up"), "volume_up"),
        (
            media_release("volume_up", lib::ReleaseReason::Released),
            "stop_send",
        ),
    ] {
        let error = ServiceError::NotSupported(format!("Unknown command: {name}"));
        assert!(!error.answers_ok());
        assert_eq!(
            (Cow::Borrowed(name), Err(error.clone())),
            media_player::parse(cmd.clone())
        );
        let (parsed_name, op) = EntityCommand::MediaPlayer(cmd).parse();
        assert_eq!((name, Err(error)), (&*parsed_name, op));
    }
}

/// Text that is not a simple command and not valid text for the receiver is not supported, also
/// in a sequence: too long, not ASCII, or a control character.
#[test]
fn the_remote_does_not_send_bad_text() {
    let long = "X".repeat(29);
    for text in [long.as_str(), "caf\u{e9}", "PW\rZMOFF"] {
        let one = send_cmd(json!({ "command": text }));
        assert!(
            matches!(one, Err(ServiceError::NotSupported(_))),
            "{text:?}: {one:?}"
        );
        let more = run(
            EntityKind::Remote,
            "send_cmd_sequence",
            json!({ "sequence": ["back", text] }),
        );
        assert!(
            matches!(more, Err(ServiceError::NotSupported(_))),
            "{text:?}: {more:?}"
        );
    }
}

#[test]
fn select_commands_map_to_operations() {
    let kind = EntityKind::Select(SelectKind::SoundMode);
    let op = |cmd_id: &str, params: Value| match typed(kind, cmd_id, params).1 {
        Ok(DeviceOp::Select(op)) => op,
        other => panic!("{cmd_id}: {other:?}"),
    };
    assert_eq!(
        SelectOp::Option("Movie".into()),
        op("select_option", json!({ "option": "Movie" }))
    );
    assert_eq!(SelectOp::First, op("select_first", json!({})));
    assert_eq!(SelectOp::Last, op("select_last", json!({})));
    // The library cycles unless the Remote says otherwise.
    assert_eq!(SelectOp::Next { cycle: true }, op("select_next", json!({})));
    assert_eq!(
        SelectOp::Previous { cycle: false },
        op("select_previous", json!({ "cycle": false }))
    );
}

#[test]
fn switch_and_number_commands_map_to_operations() {
    let switch = EntityKind::Switch(SwitchKind::ToneControl);
    for (cmd_id, expected) in [
        ("on", SwitchOp::On),
        ("off", SwitchOp::Off),
        ("toggle", SwitchOp::Toggle),
    ] {
        match typed(switch, cmd_id, json!({})).1 {
            Ok(DeviceOp::Switch(op)) => assert_eq!(expected, op, "{cmd_id}"),
            other => panic!("{cmd_id}: {other:?}"),
        }
    }
    let number = EntityKind::Number(NumberKind::Treble);
    for (cmd_id, params, expected) in [
        ("set_value", json!({ "value": 3.5 }), NumberOp::Set(3.5)),
        ("increment", json!({}), NumberOp::Increment(None)),
        (
            "increment",
            json!({ "step": 2 }),
            NumberOp::Increment(Some(2.0)),
        ),
        (
            "decrement",
            json!({ "step": 3 }),
            NumberOp::Decrement(Some(3.0)),
        ),
    ] {
        match typed(number, cmd_id, params).1 {
            Ok(DeviceOp::Number(op)) => assert_eq!(expected, op, "{cmd_id}"),
            other => panic!("{cmd_id}: {other:?}"),
        }
    }
}

/// The command ids of the remote entity of `cfg`: its simple commands, the buttons and the items
/// of the pages.
fn remote_command_ids(cfg: &DeviceConfig) -> Vec<String> {
    let def = remote::entity(cfg, false).definition();
    let options = &def["options"];
    let simple = options["simple_commands"]
        .as_array()
        .expect("simple commands");
    let buttons = options["button_mapping"].as_array().expect("buttons");
    let pages = options["user_interface"]["pages"]
        .as_array()
        .expect("pages");
    let items = pages
        .iter()
        .flat_map(|page| page["items"].as_array().expect("items"))
        .map(|item| &item["command"]["cmd_id"]);
    let pressed = buttons
        .iter()
        .map(|button| &button["short_press"]["cmd_id"]);
    simple
        .iter()
        .chain(pressed)
        .chain(items)
        .map(|id| id.as_str().expect("a command id").to_owned())
        .collect()
}

/// Every simple command, button and page item of the remote maps to an action: none of them
/// is text for the receiver.
#[test]
fn all_commands_of_the_remote_are_known() {
    let known = |cmd: &str| media_player::named(cmd).is_ok_and(|a| !matches!(a, Action::Raw(_)));
    assert!(!known("OUTPUT_1X"), "a typo is not known");
    for is_denon in [true, false] {
        let cfg = DeviceConfig {
            is_denon,
            ..cfg(true, true)
        };
        let ids = remote_command_ids(&cfg);
        assert!(ids.len() > 50, "{}", ids.len());
        for cmd in &ids {
            assert!(known(cmd), "{cmd}");
        }
        let def = remote::entity(&cfg, false).definition();
        let mut simple: Vec<&str> = def["options"]["simple_commands"]
            .as_array()
            .expect("simple commands")
            .iter()
            .map(|c| c.as_str().expect("name"))
            .collect();
        simple.sort_unstable();
        let count = simple.len();
        simple.dedup();
        assert_eq!(count, simple.len(), "repeated simple command");
    }
}

/// The configurations for the entity tests: telnet and HTTP, with and without Dirac, both brands,
/// with and without HEOS, the sound mode and the tuner.
fn entity_cfgs() -> Vec<DeviceConfig> {
    use crate::config_store::read_with_version;
    let marantz = DeviceConfig {
        is_denon: false,
        ..cfg(true, false)
    };
    let no_extras = DeviceConfig {
        support_sound_mode: false,
        has_tuner: Some(false),
        ..cfg(true, true)
    };
    vec![
        crate::entities::tests::all_answered(crate::entities::tests::four_subwoofers(cfg(
            true, true,
        ))),
        cfg(false, true),
        read_with_version(cfg(true, true), "0301"),
        read_with_version(cfg(false, false), "0301"),
        read_with_version(marantz.clone(), "0300"),
        marantz,
        no_extras,
    ]
}

/// [`entity_cfgs`] has each select, sensor, switch and number kind in at least one configuration.
fn assert_all_kinds_covered() {
    use crate::entities::SensorKind;
    use strum::VariantArray;
    let kinds: std::collections::HashSet<EntityKind> = entity_cfgs()
        .iter()
        .flat_map(|cfg| EntityKind::all(cfg).collect::<Vec<_>>())
        .collect();
    let all = SelectKind::VARIANTS
        .iter()
        .map(|k| EntityKind::Select(*k))
        .chain(SensorKind::VARIANTS.iter().map(|k| EntityKind::Sensor(*k)))
        .chain(SwitchKind::VARIANTS.iter().map(|k| EntityKind::Switch(*k)))
        .chain(NumberKind::VARIANTS.iter().map(|k| EntityKind::Number(*k)));
    for kind in all {
        assert!(kinds.contains(&kind), "no configuration has {kind:?}");
    }
}

/// The library checks of the definition (simple command names, buttons, pages, ranges, options)
/// pass for each entity of each configuration.
#[test]
fn the_library_checks_pass_for_the_entities() {
    assert_all_kinds_covered();
    for cfg in entity_cfgs() {
        for kind in EntityKind::all(&cfg) {
            let def = definition(&cfg, kind);
            let features: Vec<String> = def["features"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| f.as_str().map(str::to_owned))
                .collect();
            let options = def["options"].as_object().cloned().unwrap_or_default();
            let checked = match kind {
                EntityKind::MediaPlayer => lib::MediaPlayer::validate(&features, &options),
                EntityKind::Remote => lib::Remote::validate(&features, &options),
                EntityKind::Select(_) => lib::Select::validate(&features, &options),
                EntityKind::Sensor(_) => lib::Sensor::validate(&features, &options),
                EntityKind::Switch(_) => lib::Switch::validate(&features, &options),
                EntityKind::Number(_) => lib::Number::validate(&features, &options),
            };
            checked.unwrap_or_else(|e| panic!("{kind:?}: {e}"));
        }
    }
}

/// The operation keeps the limits of the driver: the repeat count, the delay and the length of a
/// run, text for the receiver of printable ASCII, a volume up to 100 and a finite number step.
fn in_bounds(op: &DeviceOp) -> bool {
    let action_in_bounds = |action: &Action| match action {
        Action::Raw(text) => {
            text.len() <= media_player::MAX_RAW_LEN
                && text.bytes().all(|b| (0x20..=0x7e).contains(&b))
        }
        Action::Volume(volume) => *volume <= 100,
        _ => true,
    };
    match op {
        DeviceOp::Run(run) => {
            (1..=remote::MAX_REPEAT).contains(&run.repeat)
                && !run.actions.is_empty()
                && run.delay <= Duration::from_millis(remote::MAX_DELAY_MS)
                && run.actions.len() <= remote::MAX_SEQUENCE
                && run.steps() <= remote::MAX_PRESSES
                && run.actions.iter().all(action_in_bounds)
                && (run.hold_pace.is_none() || (run.actions.len() == 1 && run.repeat == 1))
                && (run.hold_pace.is_none()
                    || run.actions.last().and_then(remote::hold_pace) == run.hold_pace)
        }
        DeviceOp::Number(NumberOp::Set(value)) => value.is_finite(),
        DeviceOp::Number(NumberOp::Increment(step) | NumberOp::Decrement(step)) => {
            step.is_none_or(f64::is_finite)
        }
        DeviceOp::Select(_) | DeviceOp::Switch(_) | DeviceOp::EndRuns => true,
    }
}

#[allow(
    unused_qualifications,
    reason = "the `#[proptest]` macro writes full paths"
)]
mod props {
    use super::{DeviceOp, EntityCommand, in_bounds, parsed};
    use crate::entities::EntityKind;
    use crate::entities::media_player::{self, Action};
    use crate::entities::remote;
    use crate::entities::{NumberKind, SelectKind, SwitchKind};
    use crate::errors::ServiceError;
    use proptest::prelude::*;
    use serde_json::{Map, Value};
    use std::time::Duration;
    use test_strategy::proptest;
    use ucr_integration::entity::{self as lib, EntityKind as _};

    /// Command ids of the entities, with all ids that read parameters.
    const CMD_IDS: &[&str] = &[
        "on",
        "off",
        "toggle",
        "play_pause",
        "stop",
        "next",
        "previous",
        "seek",
        "volume",
        "volume_up",
        "cursor_up",
        "BASS_UP",
        "TUNER_PRESET_UP",
        "mute_toggle",
        "select_source",
        "select_sound_mode",
        "shuffle",
        "repeat",
        "play_media",
        "join",
        "set_group",
        "group_volume",
        "digit_3",
        "send_cmd",
        "send_cmd_sequence",
        "stop_send",
        "select_option",
        "select_first",
        "select_last",
        "select_next",
        "select_previous",
        "set_value",
        "increment",
        "decrement",
        "OUTPUT_1",
        "PWON",
    ];

    /// Parameter names of the commands.
    const PARAMS: &[&str] = &[
        "media_position",
        "volume",
        "source",
        "mode",
        "repeat",
        "shuffle",
        "command",
        "sequence",
        "hold",
        "delay",
        "option",
        "cycle",
        "media_id",
        "group_members",
        "value",
        "step",
    ];

    /// Words that some parameters take.
    const WORDS: &[&str] = &[
        "OFF",
        "ALL",
        "ONE",
        "CURSOR_UP",
        "cursor_up",
        "send_cmd",
        "",
    ];

    /// Mostly a known command id, or any text.
    fn cmd_id() -> impl Strategy<Value = String> {
        prop_oneof![
            4 => prop::sample::select(CMD_IDS).prop_map(str::to_owned),
            1 => any::<String>(),
        ]
    }

    /// Null, a bool, a number, text or a list of text. Mostly values in the valid ranges and
    /// words that the parameters take.
    fn value() -> impl Strategy<Value = Value> {
        prop_oneof![
            1 => Just(Value::Null),
            3 => any::<bool>().prop_map(Value::from),
            3 => (-10i64..120).prop_map(Value::from),
            3 => (-10.0f64..120.0).prop_map(Value::from),
            1 => any::<u64>().prop_map(Value::from),
            1 => any::<f64>().prop_map(Value::from),
            3 => prop::sample::select(WORDS).prop_map(Value::from),
            1 => any::<String>().prop_map(Value::from),
            2 => prop::collection::vec(prop::sample::select(WORDS), 0..4).prop_map(Value::from),
            1 => prop::collection::vec(any::<String>(), 0..4).prop_map(Value::from),
        ]
    }

    /// Each known parameter with a chance of one half, and one unknown parameter.
    fn params() -> impl Strategy<Value = Map<String, Value>> {
        (
            prop::collection::vec(prop::option::of(value()), PARAMS.len()),
            "[a-z_]{1,12}",
            value(),
        )
            .prop_map(|(values, other, other_value)| {
                let mut map: Map<String, Value> = PARAMS
                    .iter()
                    .zip(values)
                    .filter_map(|(name, v)| Some(((*name).to_owned(), v?)))
                    .collect();
                map.entry(other).or_insert(other_value);
                map
            })
    }

    /// The hold of a button (`None`) or the release of the hold for each reason.
    const RELEASES: [Option<lib::ReleaseReason>; 7] = [
        None,
        Some(lib::ReleaseReason::Released),
        Some(lib::ReleaseReason::KeepAliveTimeout),
        Some(lib::ReleaseReason::RemoteGone),
        Some(lib::ReleaseReason::Replaced),
        Some(lib::ReleaseReason::Removed),
        Some(lib::ReleaseReason::Shutdown),
    ];

    /// Known and unknown command ids with known and unknown parameters, for each entity kind
    /// with commands, also for a remote and a media player with press-and-hold, and a hold or
    /// release of the id: no panic for the commands that the library takes.
    #[proptest]
    fn parse_never_panics(
        #[strategy(cmd_id())] cmd_id: String,
        #[strategy(params())] map: Map<String, Value>,
        #[strategy(prop::sample::select(RELEASES.to_vec()))] release: Option<lib::ReleaseReason>,
    ) {
        let held = lib::Remote::held(cmd_id.clone(), release).ok_or(());
        let media_held = lib::MediaPlayer::held(cmd_id.clone(), release).ok_or(());
        let commands = [
            held.map(EntityCommand::PressAndHold).map_err(drop),
            media_held
                .map(EntityCommand::MediaPlayerPressAndHold)
                .map_err(drop),
            lib::MediaPlayer::parse_command(&cmd_id, map.clone())
                .map(EntityCommand::MediaPlayerPressAndHold)
                .map_err(drop),
            lib::MediaPlayer::parse_command(&cmd_id, map.clone())
                .map(EntityCommand::MediaPlayer)
                .map_err(drop),
            lib::Remote::parse_command(&cmd_id, map.clone())
                .map(EntityCommand::PressAndHold)
                .map_err(drop),
            lib::Remote::parse_command(&cmd_id, map.clone())
                .map(EntityCommand::Remote)
                .map_err(drop),
            lib::Select::parse_command(&cmd_id, map.clone())
                .map(|c| EntityCommand::Select(SelectKind::InputSource, c))
                .map_err(drop),
            lib::Switch::parse_command(&cmd_id, map.clone())
                .map(|c| EntityCommand::Switch(SwitchKind::Trigger1, c))
                .map_err(drop),
            lib::Number::parse_command(&cmd_id, map)
                .map(|c| EntityCommand::Number(NumberKind::Bass, c))
                .map_err(drop),
        ];
        for cmd in commands.into_iter().flatten() {
            if let (_, Ok(op)) = cmd.parse() {
                prop_assert!(in_bounds(&op), "{:?}", op);
            }
        }
    }

    /// A media player command name, printable ASCII, any ASCII, or any text.
    fn media_cmd_id() -> impl Strategy<Value = String> {
        use strum::VariantNames;
        prop_oneof![
            prop::sample::select(uc_api::MediaPlayerCommand::VARIANTS).prop_map(str::to_owned),
            "[ -~]{0,40}",
            "[\\x00-\\x7f]{0,40}",
            "\\PC{0,40}",
        ]
    }

    /// The hold of any media player command that the library holds equals its tap: the same
    /// name, the same error, or the same run with the pace of its action. A tap for an entity
    /// with press-and-hold parses as for one without.
    #[proptest]
    fn a_media_player_hold_equals_its_tap(#[strategy(media_cmd_id())] cmd_id: String) {
        let tap = lib::MediaPlayer::parse_command(&cmd_id, Map::new());
        let Some(hold) = lib::MediaPlayer::held(cmd_id, None) else {
            return Ok(());
        };
        let tap = tap.expect("the library holds only a command that it takes");
        let (tap_name, tap_op) = EntityCommand::MediaPlayer(tap.clone()).parse();
        let with_switch = EntityCommand::MediaPlayerPressAndHold(tap).parse();
        prop_assert_eq!((&tap_name, &tap_op), (&with_switch.0, &with_switch.1));
        let (name, op) = EntityCommand::MediaPlayerPressAndHold(hold).parse();
        prop_assert_eq!(tap_name, name);
        let expected = tap_op.map(|op| match op {
            DeviceOp::Run(mut run) => {
                run.hold_pace = run.actions.last().and_then(remote::hold_pace);
                DeviceOp::Run(run)
            }
            other => other,
        });
        prop_assert_eq!(expected, op);
    }

    /// Text that a media player command or `send_cmd` sends to the receiver as it is: printable
    /// ASCII, not empty, and short.
    #[proptest]
    fn text_for_the_receiver_is_printable_ascii(
        #[strategy(media_cmd_id())] cmd_id: String,
        from_remote: bool,
    ) {
        let result = if from_remote {
            let params = serde_json::json!({ "command": cmd_id });
            parsed(EntityKind::Remote, "send_cmd", params)
        } else {
            parsed(EntityKind::MediaPlayer, &cmd_id, serde_json::json!({}))
        };
        if let Ok(DeviceOp::Run(run)) = result {
            prop_assert_eq!(1, run.actions.len());
            if let Action::Raw(text) = &run.actions[0] {
                prop_assert_eq!(&cmd_id, text);
                prop_assert!(!text.is_empty() && text.len() <= media_player::MAX_RAW_LEN);
                prop_assert!(text.bytes().all(|b| (0x20..=0x7e).contains(&b)));
            }
        }
    }

    /// A sequence of text sends each text, with the limits of the repeat count and the delay. A
    /// sequence with more than [`remote::MAX_PRESSES`] presses is a bad request.
    #[proptest]
    fn sequence_keeps_its_commands(
        #[strategy(prop::collection::vec("[A-Z0-9]{1,20}", 1..=remote::MAX_SEQUENCE))]
        sequence: Vec<String>,
        #[strategy(0..=100u64)] repeat: u64,
        #[strategy(0..=10_000u64)] delay: u64,
    ) {
        let params = serde_json::json!({ "sequence": sequence, "repeat": repeat, "delay": delay });
        // The library changes 0 to 1.
        let expected = match repeat {
            0 | 4 => 1,
            r => r.min(remote::MAX_REPEAT),
        };
        let result = parsed(EntityKind::Remote, "send_cmd_sequence", params);
        if sequence.len() as u64 * expected > remote::MAX_PRESSES {
            prop_assert!(
                matches!(result, Err(ServiceError::BadRequest(_))),
                "{:?}",
                result
            );
            return Ok(());
        }
        let Ok(DeviceOp::Run(run)) = result else {
            panic!("a valid sequence");
        };
        prop_assert_eq!(sequence.len(), run.actions.len());
        for (text, action) in sequence.iter().zip(&run.actions) {
            let sent = match action {
                Action::Raw(raw) => raw.as_str(),
                Action::Simple(entry) => entry.name,
                other => panic!("{other:?}"),
            };
            prop_assert_eq!(text.as_str(), sent);
        }
        prop_assert_eq!(expected, run.repeat);
        let max = Duration::from_millis(remote::MAX_DELAY_MS);
        prop_assert_eq!(Duration::from_millis(delay).min(max), run.delay);
    }

    /// Remote commands with a command or a sequence and any repeat count and delay that the
    /// library takes: the run keeps the limits of the driver.
    #[proptest]
    fn remote_runs_keep_the_limits(
        sequence: bool,
        #[strategy(prop::sample::select(WORDS))] command: &'static str,
        #[strategy(-10i64..20_000)] repeat: i64,
        #[strategy(-10i64..20_000)] delay: i64,
    ) {
        let (cmd_id, params) = if sequence {
            (
                "send_cmd_sequence",
                serde_json::json!({ "sequence": [command, command] }),
            )
        } else {
            ("send_cmd", serde_json::json!({ "command": command }))
        };
        let mut map = params.as_object().cloned().unwrap_or_default();
        map.insert("repeat".into(), repeat.into());
        map.insert("delay".into(), delay.into());
        if let Ok(cmd) = lib::Remote::parse_command(cmd_id, map)
            && let (_, Ok(op)) = EntityCommand::Remote(cmd).parse()
        {
            prop_assert!(in_bounds(&op), "{:?}", op);
        }
    }
}
