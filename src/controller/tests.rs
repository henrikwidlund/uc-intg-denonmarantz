// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of the Remote sessions in the controller.

use crate::controller::test_util::{
    DeviceKey, GetDeviceAddr, LOOPBACK_CONFIG, LOOPBACK_KEY, Subscribed, SubscribesAll,
    TestController, TestRemote, available_entities, connect, controller, entity_states, request,
    settle, use_closed_port,
};
use crate::controller::{Controller, R2EventMsg, R2RequestMsg, R2SessionDisconnect};
use crate::device::{DeviceAddr, DeviceEvent, DeviceStatus, Wants};
use crate::entities::EntityKind;
use crate::errors::ServiceError;
use actix::Addr;
use serde_json::{Map, json};
use std::sync::Arc;
use uc_api::intg::ws::{R2Event, R2Request};
use uc_api::ws::WsMessage;

/// The entity states of the Remote `a`, once the receiver has sent them.
async fn first_states(controller: &Addr<Controller>, remote: &TestRemote) -> Vec<String> {
    crate::test_support::until_async(
        "entity states",
        || entity_states(controller, remote),
        |states| !states.is_empty(),
    )
    .await
}

async fn actor(controller: &Addr<Controller>) -> DeviceAddr {
    controller
        .send(GetDeviceAddr(LOOPBACK_KEY))
        .await
        .expect("send")
        .expect("actor")
}

async fn event(controller: &Addr<Controller>, event: R2Event) {
    controller
        .send(R2EventMsg {
            ws_id: "a".into(),
            event,
        })
        .await
        .expect("send");
}

#[actix::test]
async fn standby_ends_the_connection_wish_and_wake_starts_it_again() {
    use_closed_port();
    let controller = controller("session-standby", Some(LOOPBACK_CONFIG));
    let remote = connect(&controller, "a").await;
    let ids = json!({ "entity_ids": [format!("media_player.{LOOPBACK_KEY}")] });
    request(&controller, "a", R2Request::SubscribeEvents, Some(ids))
        .await
        .expect("subscribe");
    settle(&controller, &[&remote]).await;
    let actor = actor(&controller).await;
    let state = actor.send(Wants).await.expect("send");
    assert!(state.want);
    assert_ne!(DeviceStatus::Connected, state.status);

    event(&controller, R2Event::EnterStandby).await;
    settle(&controller, &[&remote]).await;
    let state = actor.send(Wants).await.expect("send");
    assert!(!state.want);
    assert!(!state.reconnect);
    assert_eq!(DeviceStatus::Disconnected, state.status);

    remote.clear();
    event(&controller, R2Event::ExitStandby).await;
    settle(&controller, &[&remote]).await;
    assert_eq!(
        vec![json!({ "state": "CONNECTED" })],
        remote.filter("device_state")
    );
    assert!(actor.send(Wants).await.expect("send").want);
}

/// `connect` in standby wakes the Remote as `exit_standby` does.
#[actix::test]
async fn connect_after_standby_wakes_the_remote() {
    use_closed_port();
    let controller = controller("session-connect-standby", Some(LOOPBACK_CONFIG));
    let remote = connect(&controller, "a").await;
    let id = format!("media_player.{LOOPBACK_KEY}");
    request(
        &controller,
        "a",
        R2Request::SubscribeEvents,
        Some(json!({ "entity_ids": [&id] })),
    )
    .await
    .expect("subscribe");
    event(&controller, R2Event::EnterStandby).await;
    controller.do_send(title_change(device_key(&controller).await, "probe"));
    settle(&controller, &[&remote]).await;
    let actor = actor(&controller).await;
    assert!(!actor.send(Wants).await.expect("send").want);
    remote.clear();

    event(&controller, R2Event::Connect).await;
    settle(&controller, &[&remote]).await;
    assert_eq!(
        vec![json!({ "state": "CONNECTED" })],
        remote.filter("device_state")
    );
    let state = remote
        .position(|m| m["msg"] == "device_state")
        .expect("device state");
    let change = remote
        .position(|m| {
            m["msg"] == "entity_change" && m["msg_data"]["attributes"]["media_title"] == "probe"
        })
        .expect("missed state");
    assert!(state < change, "device state {state}, change {change}");
    assert!(actor.send(Wants).await.expect("send").want);
}

#[actix::test]
async fn a_subscribe_with_ids_limits_the_entity_states() {
    use_closed_port();
    let controller = controller("subscribe-ids", Some(LOOPBACK_CONFIG));
    let remote = connect(&controller, "a").await;
    // Without a subscription, all entities.
    let all = first_states(&controller, &remote).await;
    assert!(all.len() > 2, "{all:?}");

    let ids = [
        format!("media_player.{LOOPBACK_KEY}"),
        format!("remote.{LOOPBACK_KEY}"),
    ];
    request(
        &controller,
        "a",
        R2Request::SubscribeEvents,
        Some(json!({ "entity_ids": ids })),
    )
    .await
    .expect("subscribe");
    settle(&controller, &[&remote]).await;
    assert_eq!(2, controller.send(Subscribed("a")).await.expect("send"));
    let mut states = entity_states(&controller, &remote).await;
    states.sort_unstable();
    assert_eq!(ids.to_vec(), states);
}

async fn device_key(controller: &Addr<Controller>) -> Arc<str> {
    controller
        .send(DeviceKey(LOOPBACK_KEY))
        .await
        .expect("send")
        .expect("key")
}

/// A new media title of the media player.
fn title_change(key: Arc<str>, title: &str) -> DeviceEvent {
    let mut attrs = Map::new();
    attrs.insert("media_title".into(), title.into());
    DeviceEvent::Changes {
        key,
        changes: vec![(EntityKind::MediaPlayer, attrs)],
        start_pending: false,
    }
}

fn request_msg(req_id: u32, request: R2Request) -> R2RequestMsg {
    R2RequestMsg {
        ws_id: "a".into(),
        req_id,
        request,
        msg_data: None,
    }
}

#[actix::test]
async fn an_entity_states_answer_comes_before_a_later_change() {
    use_closed_port();
    let controller = controller("states-order", Some(LOOPBACK_CONFIG));
    let remote = connect(&controller, "a").await;
    let ids = json!({ "entity_ids": [format!("media_player.{LOOPBACK_KEY}")] });
    request(&controller, "a", R2Request::SubscribeEvents, Some(ids))
        .await
        .expect("subscribe");
    let key = device_key(&controller).await;
    // The first request can wait for the connect. The next one is answered at once.
    entity_states(&controller, &remote).await;

    // Both are in the mailbox of the controller before it handles the request.
    let answer = controller.send(request_msg(7, R2Request::GetEntityStates));
    controller.do_send(title_change(key, "probe"));
    let answer = answer.await.expect("send").expect("ok");
    assert!(answer.is_none(), "the controller sends the answer");
    settle(&controller, &[&remote]).await;

    let answer = remote
        .position(|m| m["kind"] == "resp" && m["req_id"] == 7)
        .expect("answer");
    let change = remote
        .position(|m| {
            m["msg"] == "entity_change" && m["msg_data"]["attributes"]["media_title"] == "probe"
        })
        .expect("change");
    assert!(answer < change, "answer {answer}, change {change}");
}

#[actix::test]
async fn a_subscribe_answer_comes_before_the_states_it_sends() {
    use_closed_port();
    let controller = controller("subscribe-order", Some(LOOPBACK_CONFIG));
    let remote = connect(&controller, "a").await;
    first_states(&controller, &remote).await;
    // A change after the states were read is sent when the entity is subscribed.
    let id = format!("media_player.{LOOPBACK_KEY}");
    controller.do_send(title_change(device_key(&controller).await, "probe"));
    settle(&controller, &[&remote]).await;
    remote.clear();

    let answer = controller.send(R2RequestMsg {
        msg_data: Some(json!({ "entity_ids": [&id] })),
        ..request_msg(9, R2Request::SubscribeEvents)
    });
    let answer = answer.await.expect("send").expect("ok");
    assert!(answer.is_none(), "the controller sends the answer");
    settle(&controller, &[&remote]).await;

    let answer = remote
        .position(|m| m["kind"] == "resp" && m["req_id"] == 9 && m["code"] == 200)
        .expect("answer");
    let change = remote
        .position(|m| m["msg"] == "entity_change" && m["msg_data"]["entity_id"] == id.as_str())
        .expect("change");
    assert!(answer < change, "answer {answer}, change {change}");
}

#[test]
fn response_text_is_the_same_as_a_ws_message_response() {
    #[derive(serde::Serialize)]
    struct Data<'a> {
        name: &'a str,
        list: [u8; 2],
        none: Option<u8>,
    }
    let data = Data {
        name: "x",
        list: [1, 2],
        none: None,
    };
    let text = crate::controller::response_text(3, "result", &data).expect("text");
    let expected = serde_json::to_value(WsMessage::response(3, "result", &data)).expect("json");
    assert_eq!(
        expected,
        serde_json::from_str::<serde_json::Value>(&text).expect("json")
    );

    let text = crate::controller::response_text(4, "result", ()).expect("text");
    let expected = serde_json::to_value(WsMessage::response(4, "result", ())).expect("json");
    assert_eq!(
        expected,
        serde_json::from_str::<serde_json::Value>(&text).expect("json")
    );
}

#[actix::test]
async fn an_unsubscribe_answer_reaches_the_remote() {
    use_closed_port();
    let controller = controller("unsubscribe-answer", Some(LOOPBACK_CONFIG));
    let remote = connect(&controller, "a").await;
    let answer = controller.send(R2RequestMsg {
        msg_data: Some(json!({ "entity_ids": [format!("media_player.{LOOPBACK_KEY}")] })),
        ..request_msg(10, R2Request::UnsubscribeEvents)
    });
    let answer = answer.await.expect("send").expect("ok");
    assert!(answer.is_none(), "the controller sends the answer");
    settle(&controller, &[&remote]).await;
    assert!(
        remote
            .position(|m| m["kind"] == "resp" && m["req_id"] == 10 && m["code"] == 200)
            .is_some()
    );
}

/// The controller sends these answers itself, so they use the same queue as the events.
#[actix::test]
async fn answers_without_a_receiver_come_before_a_later_change() {
    use_closed_port();
    let controller = controller("sync-order", Some(LOOPBACK_CONFIG));
    let remote = connect(&controller, "a").await;
    let ids = json!({ "entity_ids": [format!("media_player.{LOOPBACK_KEY}")] });
    request(&controller, "a", R2Request::SubscribeEvents, Some(ids))
        .await
        .expect("subscribe");
    let key = device_key(&controller).await;
    let requests = [
        (21, R2Request::GetDriverVersion, "driver_version"),
        (22, R2Request::GetDriverMetadata, "driver_metadata"),
        (23, R2Request::GetAvailableEntities, "available_entities"),
    ];
    for (req_id, request, name) in requests {
        let title = format!("probe {req_id}");
        // Both are in the mailbox of the controller before it handles the request.
        let answer = controller.send(request_msg(req_id, request));
        controller.do_send(title_change(Arc::clone(&key), &title));
        let answer = answer.await.expect("send").expect("ok");
        assert!(answer.is_none(), "the controller sends the answer");
        settle(&controller, &[&remote]).await;

        let answer = remote
            .position(|m| {
                m["kind"] == "resp" && m["req_id"] == req_id && m["code"] == 200 && m["msg"] == name
            })
            .unwrap_or_else(|| panic!("answer {name}"));
        let change = remote
            .position(|m| {
                m["msg"] == "entity_change"
                    && m["msg_data"]["attributes"]["media_title"] == title.as_str()
            })
            .expect("change");
        assert!(answer < change, "{name}: answer {answer}, change {change}");
    }
    assert_eq!(
        json!(crate::APP_VERSION),
        remote.last("driver_version")["version"]["driver"]
    );
    assert!(remote.last("available_entities")["available_entities"].is_array());
}

/// The abort event is handled when it comes, so a setup request that the Remote sends right
/// after it starts a new setup flow.
#[actix::test]
async fn an_abort_event_is_handled_before_a_later_setup_request() {
    use_closed_port();
    let controller = controller("abort-order", None);
    let remote = connect(&controller, "a").await;
    let start = |req_id| R2RequestMsg {
        msg_data: Some(json!({ "reconfigure": false, "setup_data": {} })),
        ..request_msg(req_id, R2Request::SetupDriver)
    };
    controller
        .send(start(31))
        .await
        .expect("send")
        .expect("first setup");

    // Both are in the mailbox of the controller before it handles the event.
    controller.do_send(R2EventMsg {
        ws_id: "a".into(),
        event: R2Event::AbortDriverSetup,
    });
    let second = controller.send(start(32));
    second.await.expect("send").expect("setup after the abort");
    settle(&controller, &[&remote]).await;
    assert!(
        remote
            .position(|m| m["kind"] == "resp" && m["req_id"] == 32 && m["code"] == 200)
            .is_some()
    );
    // The second setup flow is active: the abort did not end it.
    let third = controller.send(start(33)).await.expect("send");
    assert!(
        matches!(third, Err(ServiceError::BadRequest(_))),
        "{third:?}"
    );
}

/// Wait until the actor plans a reconnect.
async fn until_reconnect(actor: &DeviceAddr) {
    crate::test_support::until_async(
        "a planned reconnect",
        || async { actor.send(Wants).await.expect("send") },
        |wants| wants.reconnect,
    )
    .await;
}

#[actix::test]
async fn standby_ends_the_retries_of_a_receiver_that_only_a_command_connected() {
    retries_of_an_unused_receiver_end("command-unused", false).await;
}

#[actix::test]
async fn the_end_of_a_session_ends_the_retries_of_a_receiver_that_only_a_command_connected() {
    retries_of_an_unused_receiver_end("command-unused-end", true).await;
}

/// A command connects a receiver that the Remote does not use. Standby, or the end of the
/// session, stops the connect tries.
async fn retries_of_an_unused_receiver_end(name: &str, end_session: bool) {
    use_closed_port();
    let controller = controller(name, Some(LOOPBACK_CONFIG));
    let remote = connect(&controller, "a").await;
    let command = json!({
        "entity_type": "media_player",
        "entity_id": format!("media_player.{LOOPBACK_KEY}"),
        "cmd_id": "on",
    });
    // The connect fails, so the command is not done. The answer is OK.
    let answer = request(&controller, "a", R2Request::EntityCommand, Some(command))
        .await
        .expect("an OK answer")
        .expect("an answer text");
    assert_eq!(Some(200), answer.code);
    assert_eq!(Some(1), answer.req_id);
    let actor = actor(&controller).await;
    until_reconnect(&actor).await;
    let state = actor.send(Wants).await.expect("send");
    assert!(state.want);
    assert_eq!(DeviceStatus::Disconnected, state.status);

    if end_session {
        controller
            .send(R2SessionDisconnect { id: "a".into() })
            .await
            .expect("send");
    } else {
        event(&controller, R2Event::EnterStandby).await;
    }
    settle(&controller, &[&remote]).await;
    let state = actor.send(Wants).await.expect("send");
    assert!(!state.want);
    assert!(!state.reconnect);
}

#[actix::test]
async fn standby_does_not_change_a_receiver_that_was_not_asked_to_connect() {
    use_closed_port();
    let controller = controller("standby-unused", Some(LOOPBACK_CONFIG));
    let remote = connect(&controller, "a").await;
    event(&controller, R2Event::EnterStandby).await;
    settle(&controller, &[&remote]).await;
    let state = actor(&controller).await.send(Wants).await.expect("send");
    assert!(!state.want);
    assert!(!state.keep_state);
}

/// A Remote in standby that subscribed the media player and missed the title "probe". Returns the
/// controller, the Remote and the entity id.
async fn standby_with_a_missed_title(name: &str) -> (TestController, TestRemote, String) {
    use_closed_port();
    let controller = controller(name, Some(LOOPBACK_CONFIG));
    let remote = connect(&controller, "a").await;
    let id = format!("media_player.{LOOPBACK_KEY}");
    request(
        &controller,
        "a",
        R2Request::SubscribeEvents,
        Some(json!({ "entity_ids": [&id] })),
    )
    .await
    .expect("subscribe");
    event(&controller, R2Event::EnterStandby).await;
    controller.do_send(title_change(device_key(&controller).await, "probe"));
    settle(&controller, &[&remote]).await;
    remote.clear();
    (controller, remote, id)
}

/// The index of the first `entity_change` with the title "probe".
fn probe_change(remote: &TestRemote) -> Option<usize> {
    remote.position(|m| {
        m["msg"] == "entity_change" && m["msg_data"]["attributes"]["media_title"] == "probe"
    })
}

#[actix::test]
async fn a_device_state_request_that_ends_standby_comes_before_the_missed_states() {
    let (controller, remote, _) = standby_with_a_missed_title("request-wake").await;
    let answer = controller
        .send(request_msg(11, R2Request::GetDeviceState))
        .await
        .expect("send")
        .expect("ok");
    assert!(answer.is_none(), "the controller sends the answer");
    settle(&controller, &[&remote]).await;
    let change = probe_change(&remote).expect("change");
    let answer = remote
        .position(|m| m["msg"] == "device_state")
        .expect("answer");
    assert!(answer < change, "answer {answer}, change {change}");
}

#[actix::test]
async fn an_entity_states_request_that_ends_standby_sends_no_missed_states() {
    let (controller, remote, id) = standby_with_a_missed_title("request-wake-states").await;
    let answer = controller
        .send(request_msg(12, R2Request::GetEntityStates))
        .await
        .expect("send")
        .expect("ok");
    assert!(answer.is_none(), "the controller sends the answer");
    // The request asks the receiver to connect, and the answer waits for the end of the connect.
    crate::test_support::until("the entity states", || {
        remote.position(|m| m["req_id"] == 12).is_some()
    })
    .await;
    assert_eq!(None, probe_change(&remote), "the answer holds the state");
    let states = remote.last("entity_states");
    let state = states
        .as_array()
        .expect("list")
        .iter()
        .find(|s| s["entity_id"] == id.as_str())
        .expect("media player");
    // The wait ends with its timer: the answer has the title "probe". Or it ends with the failed
    // connect: the actor then sent its states, and the title is empty.
    let title = &state["attributes"]["media_title"];
    assert!(title == "probe" || title == "", "{title}");

    // Another request does not send it either.
    request(&controller, "a", R2Request::GetDriverVersion, None)
        .await
        .expect("version");
    settle(&controller, &[&remote]).await;
    assert_eq!(None, probe_change(&remote));
}

#[actix::test]
async fn another_request_that_ends_standby_sends_the_missed_states() {
    let (controller, remote, _) = standby_with_a_missed_title("request-wake-other").await;
    request(&controller, "a", R2Request::GetDriverVersion, None)
        .await
        .expect("version");
    settle(&controller, &[&remote]).await;
    assert!(probe_change(&remote).is_some());
}

#[actix::test]
async fn subscribe_and_unsubscribe_without_msg_data_mean_all_entities() {
    use_closed_port();
    let controller = controller("subscribe-no-data", Some(LOOPBACK_CONFIG));
    let remote = connect(&controller, "a").await;
    request(&controller, "a", R2Request::SubscribeEvents, None)
        .await
        .expect("subscribe");
    assert!(controller.send(SubscribesAll("a")).await.expect("send"));
    assert!(
        actor(&controller)
            .await
            .send(Wants)
            .await
            .expect("send")
            .want
    );
    request(&controller, "a", R2Request::UnsubscribeEvents, None)
        .await
        .expect("unsubscribe");
    settle(&controller, &[&remote]).await;
    assert!(!controller.send(SubscribesAll("a")).await.expect("send"));
    assert!(
        !actor(&controller)
            .await
            .send(Wants)
            .await
            .expect("send")
            .want
    );
}

/// The controller checks a command before it goes to the receiver: a refused command gets its own
/// answer and starts no connect. A command without a receiver command is answered OK.
#[actix::test]
async fn commands_are_checked_before_the_receiver() {
    use_closed_port();
    let controller = controller("command-check", Some(LOOPBACK_CONFIG));
    let _remote = connect(&controller, "a").await;
    for (entity_type, cmd_id, params, code) in [
        ("remote", "stop_send", json!({}), 501),
        ("media_player", "volume", json!({}), 400),
        ("media_player", "volume", json!({ "volume": 101 }), 400),
        ("media_player", "caf\u{e9}", json!({}), 501),
        ("remote", "send_cmd", json!({ "command": "remote.on" }), 400),
        ("media_player", "fast_forward", json!({}), 200),
        ("remote", "send_cmd", json!({ "command": "send_cmd" }), 200),
    ] {
        let command = json!({
            "entity_type": entity_type,
            "entity_id": format!("{entity_type}.{LOOPBACK_KEY}"),
            "cmd_id": cmd_id,
            "params": params,
        });
        let answer = request(&controller, "a", R2Request::EntityCommand, Some(command)).await;
        let got = match &answer {
            Ok(Some(answer)) => answer.code,
            Err(ServiceError::BadRequest(_)) => Some(400),
            Err(ServiceError::NotSupported(_)) => Some(501),
            _ => None,
        };
        assert_eq!(Some(code), got, "{cmd_id}: {answer:?}");
    }
    let state = actor(&controller).await.send(Wants).await.expect("send");
    assert!(!state.want, "a refused command starts no connect");
}

#[actix::test]
async fn requests_without_a_configuration_get_normal_answers() {
    use_closed_port();
    let controller = controller("no-config", None);
    let remote = connect(&controller, "a").await;
    let data = available_entities(&controller, &remote, None).await;
    assert_eq!(json!([]), data["available_entities"]);
    assert_eq!(
        Vec::<String>::new(),
        entity_states(&controller, &remote).await
    );
    request(&controller, "a", R2Request::SubscribeEvents, None)
        .await
        .expect("subscribe");
    request(&controller, "a", R2Request::UnsubscribeEvents, None)
        .await
        .expect("unsubscribe");
    let command = json!({
        "entity_type": "media_player",
        "entity_id": format!("media_player.{LOOPBACK_KEY}"),
        "cmd_id": "on",
    });
    let answer = request(&controller, "a", R2Request::EntityCommand, Some(command)).await;
    assert!(
        matches!(answer, Err(ServiceError::NotFound(_))),
        "{answer:?}"
    );
}
