// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! WebSocket client that acts as the Remote. It uses the WebSocket client of the Remote's core
//! service (`ucr-ws-client`).

use crate::Fail;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::time::timeout;
use ucr_ws_client::{
    DisconnectReason, HandlerAction, WebSocketConfig, WebSocketMessageHandler, WsClient,
};

/// Longest time to wait for the answer to a request. The driver must answer in less than 10 s.
const ANSWER_LIMIT: Duration = Duration::from_secs(15);

/// What the WebSocket client reports to [`Client`].
enum Inbound {
    Text(String),
    Closed(DisconnectReason),
}

/// Sends the callbacks of the WebSocket client to [`Client`]. The channel has no limit, so the
/// client reads the socket also during event bursts.
struct Bridge(mpsc::UnboundedSender<Inbound>);

impl WebSocketMessageHandler for Bridge {
    fn on_text(&mut self, text: String) -> Vec<HandlerAction> {
        let _ = self.0.send(Inbound::Text(text));
        Vec::new()
    }

    fn on_closed(&mut self, reason: &DisconnectReason) -> Vec<HandlerAction> {
        let _ = self.0.send(Inbound::Closed(reason.clone()));
        Vec::new()
    }
}

/// The WebSocket connection to the driver. The WebSocket client reads it all the time in its own
/// task and answers the pings of the driver.
pub struct Client {
    /// The only handle of the client: dropping it closes the connection and stops the client.
    ws: WsClient,
    inbound: mpsc::UnboundedReceiver<Inbound>,
    /// Why the connection closed. `None` while connected.
    closed: Option<DisconnectReason>,
    next_id: u32,
    /// Latest attributes of each entity, from `entity_change` events and entity states.
    attrs: HashMap<String, Map<String, Value>>,
    /// Setup events that were not read yet.
    setup: VecDeque<Value>,
    /// The values of the attributes [`WATCHED`] in the `entity_change` events, in the order they
    /// came: entity, attribute name, value.
    media_changes: Vec<(String, &'static str, String)>,
    /// The `entity_change` events with `media_position_updated_at`, in the order they came.
    position_sends: Vec<PositionSend>,
}

/// An `entity_change` event with `media_position_updated_at`. The values are those of the entity
/// after the event.
pub struct PositionSend {
    pub entity: String,
    /// When the event came.
    pub at: Instant,
    pub position: Option<f64>,
    pub updated_at: String,
    pub state: String,
    pub duration: Option<f64>,
}

/// The attributes whose values [`Client::changes_from`] gives.
const WATCHED: [&str; 14] = [
    "media_title",
    "media_position",
    "media_position_updated_at",
    "media_duration",
    "media_artist",
    "media_album",
    "media_image_url",
    "state",
    "value",
    "current_option",
    "sound_mode",
    "volume",
    "muted",
    "source",
];

/// The address of the driver on `port`.
fn driver_url(port: u16) -> String {
    format!("ws://127.0.0.1:{port}/")
}

/// Settings of the WebSocket client: pings as the Remote sends them, no reconnect of its own. A
/// closed connection fails the check.
fn settings() -> WebSocketConfig {
    WebSocketConfig::builder()
        .ping_enabled(true)
        .max_reconnect_attempts(0u32)
        .build()
        .expect("valid WebSocket settings")
}

/// How a connection ended.
fn close_text(reason: &DisconnectReason) -> String {
    match reason {
        DisconnectReason::ClosedByServer {
            code: Some(code),
            reason,
        } => format!("close frame {code} {reason:?}"),
        DisconnectReason::ClosedByServer { code: None, .. } => {
            "close frame without a code".to_owned()
        }
        DisconnectReason::Error(e) => e.to_string(),
        other => format!("{other:?}"),
    }
}

/// The `msg_data` of an `entity_command` request.
fn command_data(entity_type: &str, entity_id: &str, cmd_id: &str, params: Value) -> Value {
    json!({
        "entity_type": entity_type,
        "entity_id": entity_id,
        "cmd_id": cmd_id,
        "params": params,
    })
}

impl Client {
    pub async fn connect(port: u16) -> Result<Self, Fail> {
        let (tx, inbound) = mpsc::unbounded_channel();
        let ws = WsClient::builder("remote-sim", driver_url(port), settings())?.spawn(Bridge(tx));
        // Dropping the last handle on an error stops the client.
        ws.connect().await?;
        let mut client = Self {
            ws,
            inbound,
            closed: None,
            next_id: 0,
            attrs: HashMap::new(),
            setup: VecDeque::new(),
            media_changes: Vec::new(),
            position_sends: Vec::new(),
        };
        // The driver sends the authentication answer at once.
        client
            .pump(Instant::now() + Duration::from_millis(300))
            .await?;
        Ok(client)
    }

    /// Parse a text message and record its event.
    fn text_message(&mut self, text: &str) -> Result<Value, Fail> {
        let value: Value = serde_json::from_str(text)
            .map_err(|e| Fail::new(format!("invalid JSON from the driver: {e}")))?;
        self.record(&value);
        Ok(value)
    }

    /// Read messages until `deadline`. Returns the first text message. Fails if the connection is
    /// closed.
    async fn pump(&mut self, deadline: Instant) -> Result<Option<Value>, Fail> {
        loop {
            if let Some(reason) = &self.closed {
                return Err(Fail::new(format!(
                    "connection closed: {}",
                    close_text(reason)
                )));
            }
            let wait = deadline.saturating_duration_since(Instant::now());
            let Ok(inbound) = timeout(wait, self.inbound.recv()).await else {
                return Ok(None);
            };
            match inbound {
                // The client stopped.
                None => self.closed = Some(DisconnectReason::ClosedLocally),
                Some(Inbound::Closed(reason)) => self.closed = Some(reason),
                Some(Inbound::Text(text)) => return self.text_message(&text).map(Some),
            }
        }
    }

    fn record(&mut self, message: &Value) {
        if message["kind"] != "event" {
            return;
        }
        let data = &message["msg_data"];
        match message["msg"].as_str() {
            Some("entity_change") => {
                if let (Some(id), Some(attrs)) =
                    (data["entity_id"].as_str(), data["attributes"].as_object())
                {
                    let merged = self.attrs.entry(id.to_owned()).or_default();
                    merged.extend(attrs.clone());
                    if let Some(updated_at) = attrs.get("media_position_updated_at") {
                        let number = |name| merged.get(name).and_then(Value::as_f64);
                        self.position_sends.push(PositionSend {
                            entity: id.to_owned(),
                            at: Instant::now(),
                            position: number("media_position"),
                            updated_at: updated_at.as_str().unwrap_or_default().to_owned(),
                            state: merged
                                .get("state")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            duration: number("media_duration"),
                        });
                    }
                    for name in WATCHED {
                        if let Some(value) = attrs.get(name) {
                            let text = value
                                .as_str()
                                .map_or_else(|| value.to_string(), str::to_owned);
                            self.media_changes.push((id.to_owned(), name, text));
                        }
                    }
                }
            }
            Some("driver_setup_change") => self.setup.push_back(data.clone()),
            _ => {}
        }
    }

    pub async fn send(&mut self, value: Value) -> Result<(), Fail> {
        self.ws.send_text(value.to_string()).await?;
        Ok(())
    }

    /// Send a request and wait for the response.
    pub async fn request(&mut self, msg: &str, data: Value) -> Result<Value, Fail> {
        let id = self.send_request(msg, data).await?;
        self.response(id, msg).await
    }

    /// Send a request without a wait, for example while the driver is stopped. Returns the id for
    /// [`Self::response`]. Call [`Self::response`] before any other wait of the client: other
    /// waits drop the response.
    pub async fn send_request(&mut self, msg: &str, data: Value) -> Result<u32, Fail> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({ "kind": "req", "id": id, "msg": msg, "msg_data": data }))
            .await?;
        Ok(id)
    }

    /// Wait for the response to the request `id` of `msg`.
    pub async fn response(&mut self, id: u32, msg: &str) -> Result<Value, Fail> {
        let deadline = Instant::now() + ANSWER_LIMIT;
        loop {
            match self.pump(deadline).await? {
                None => {
                    return Err(Fail::new(format!(
                        "no answer to {msg} in {} s",
                        ANSWER_LIMIT.as_secs()
                    )));
                }
                Some(v) if v["kind"] == "resp" && v["req_id"] == id => return Ok(v),
                Some(_) => {}
            }
        }
    }

    /// A request that must answer with code 200. Returns `msg_data`.
    pub async fn request_ok(&mut self, msg: &str, data: Value) -> Result<Value, Fail> {
        let response = self.request(msg, data).await?;
        if response["code"] == 200 {
            Ok(response["msg_data"].clone())
        } else {
            Err(Fail::new(format!(
                "{msg}: code {}, {}",
                response["code"], response["msg_data"]
            )))
        }
    }

    pub async fn send_event(&mut self, msg: &str) -> Result<(), Fail> {
        self.send(json!({ "kind": "event", "msg": msg, "cat": "DEVICE" }))
            .await
    }

    /// Send an entity command. Returns the response and the time that the driver took.
    pub async fn command(
        &mut self,
        entity_type: &str,
        entity_id: &str,
        cmd_id: &str,
        params: Value,
    ) -> Result<(Value, Duration), Fail> {
        let start = Instant::now();
        let response = self
            .request(
                "entity_command",
                command_data(entity_type, entity_id, cmd_id, params),
            )
            .await?;
        Ok((response, start.elapsed()))
    }

    /// Send an entity command without a wait, see [`Self::send_request`].
    pub async fn send_command(
        &mut self,
        entity_type: &str,
        entity_id: &str,
        cmd_id: &str,
        params: Value,
    ) -> Result<u32, Fail> {
        self.send_request(
            "entity_command",
            command_data(entity_type, entity_id, cmd_id, params),
        )
        .await
    }

    /// A command that must work and be answered in less than 10 s.
    pub async fn command_ok(
        &mut self,
        entity_type: &str,
        entity_id: &str,
        cmd_id: &str,
        params: Value,
    ) -> Result<(), Fail> {
        let (response, took) = self.command(entity_type, entity_id, cmd_id, params).await?;
        if response["code"] != 200 {
            return Err(Fail::new(format!(
                "{cmd_id} on {entity_id}: code {}, {}",
                response["code"], response["msg_data"]
            )));
        }
        if took > Duration::from_secs(10) {
            return Err(Fail::new(format!("{cmd_id} took {} ms", took.as_millis())));
        }
        Ok(())
    }

    /// Read the states of all entities into the cache.
    pub async fn refresh_states(&mut self) -> Result<(), Fail> {
        let states = self.request_ok("get_entity_states", Value::Null).await?;
        for state in states.as_array().into_iter().flatten() {
            if let (Some(id), Some(attrs)) =
                (state["entity_id"].as_str(), state["attributes"].as_object())
            {
                self.attrs
                    .entry(id.to_owned())
                    .or_default()
                    .extend(attrs.clone());
            }
        }
        Ok(())
    }

    /// Forget the cached states, for example after a mode change.
    pub fn forget_states(&mut self) {
        self.attrs.clear();
    }

    /// The events with `media_position_updated_at` of `entity` so far, see [`PositionSend`].
    pub fn position_sends(&self, entity: &str) -> impl Iterator<Item = &PositionSend> {
        self.position_sends
            .iter()
            .filter(move |s| s.entity == entity)
    }

    /// Number of values of the watched attributes in `entity_change` events so far.
    pub fn change_count(&self) -> usize {
        self.media_changes.len()
    }

    /// The values of the watched attributes in `entity_change` events after the first `from`
    /// values, see [`Self::change_count`]: entity, attribute name and value.
    pub fn changes_from(&self, from: usize) -> impl Iterator<Item = (&str, &'static str, &str)> {
        self.media_changes
            .iter()
            .skip(from)
            .map(|(id, name, value)| (id.as_str(), *name, value.as_str()))
    }

    pub fn attr(&self, entity: &str, attr: &str) -> Option<&Value> {
        self.attrs.get(entity)?.get(attr)
    }

    pub fn text(&self, entity: &str, attr: &str) -> String {
        match self.attr(entity, attr) {
            Some(Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => String::new(),
        }
    }

    /// Wait until the attribute of an entity has a value that `accept` takes.
    pub async fn wait_attr(
        &mut self,
        entity: &str,
        attr: &str,
        secs: u64,
        accept: impl Fn(&Value) -> bool,
    ) -> Result<Value, Fail> {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(v) = self.attr(entity, attr).filter(|v| accept(v)) {
                return Ok(v.clone());
            }
            if Instant::now() >= deadline {
                return Err(Fail::new(format!(
                    "{entity} {attr}: no expected value in {secs} s, last: {}",
                    self.attr(entity, attr)
                        .map_or("none".into(), Value::to_string)
                )));
            }
            self.pump(deadline.min(Instant::now() + Duration::from_millis(200)))
                .await?;
        }
    }

    pub async fn wait_text(
        &mut self,
        entity: &str,
        attr: &str,
        secs: u64,
        expected: &str,
    ) -> Result<(), Fail> {
        self.wait_attr(entity, attr, secs, |v| v.as_str() == Some(expected))
            .await
            .map(|_| ())
    }

    /// Read events for `secs`.
    pub async fn listen(&mut self, secs: u64) -> Result<(), Fail> {
        self.listen_ms(secs * 1000).await
    }

    pub async fn listen_ms(&mut self, ms: u64) -> Result<(), Fail> {
        self.listen_until(Instant::now() + Duration::from_millis(ms))
            .await
    }

    /// Read events until `deadline`.
    pub async fn listen_until(&mut self, deadline: Instant) -> Result<(), Fail> {
        while Instant::now() < deadline {
            self.pump(deadline).await?;
        }
        Ok(())
    }

    /// The next `driver_setup_change` event.
    pub async fn next_setup(&mut self, secs: u64) -> Result<Value, Fail> {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(event) = self.setup.pop_front() {
                return Ok(event);
            }
            if Instant::now() >= deadline {
                return Err(Fail::new(format!("no setup event in {secs} s")));
            }
            self.pump(deadline).await?;
        }
    }

    /// The next setup page. Fails if the setup ends.
    pub async fn next_page(&mut self, secs: u64) -> Result<Value, Fail> {
        loop {
            let event = self.next_setup(secs).await?;
            if let Some(input) = event["require_user_action"]["input"].as_object() {
                return Ok(Value::Object(input.clone()));
            }
            if is_stop(&event) {
                return Err(Fail::new(format!("setup ended: {event}")));
            }
        }
    }

    /// The next setup page, or `None` at the end of the setup. Fails if the setup ends with a
    /// state that is not `OK`.
    pub async fn next_page_or_done(&mut self, secs: u64) -> Result<Option<Value>, Fail> {
        loop {
            let event = self.next_setup(secs).await?;
            if let Some(input) = event["require_user_action"]["input"].as_object() {
                return Ok(Some(Value::Object(input.clone())));
            }
            if is_stop(&event) {
                return if event["state"] == "OK" {
                    Ok(None)
                } else {
                    Err(Fail::new(format!("setup failed: {event}")))
                };
            }
        }
    }

    /// The end of the setup. Fails if the state is not `OK`.
    pub async fn setup_done(&mut self, secs: u64) -> Result<(), Fail> {
        loop {
            let event = self.next_setup(secs).await?;
            if is_stop(&event) {
                return if event["state"] == "OK" {
                    Ok(())
                } else {
                    Err(Fail::new(format!("setup failed: {event}")))
                };
            }
        }
    }

    /// Forget the setup events that are not read yet.
    pub fn clear_setup(&mut self) {
        self.setup.clear();
    }

    /// Answer the current setup page.
    pub async fn answer(&mut self, values: Value) -> Result<(), Fail> {
        self.request_ok("set_driver_user_data", json!({ "input_values": values }))
            .await
            .map(|_| ())
    }
}

fn is_stop(event: &Value) -> bool {
    event["event_type"]
        .as_str()
        .is_some_and(|t| t.eq_ignore_ascii_case("stop"))
}

/// The ids of the fields of a setup page.
pub fn field_ids(page: &Value) -> Vec<String> {
    page["settings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["id"].as_str().map(str::to_owned))
        .collect()
}

/// The value of a field of a setup page.
pub fn field_value(page: &Value, id: &str) -> Option<String> {
    let setting = page["settings"]
        .as_array()?
        .iter()
        .find(|s| s["id"] == id)?;
    let field = setting["field"].as_object()?.values().next()?;
    match &field["value"] {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        other => Some(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_texts_name_the_code_and_reason() {
        let closed = |code| DisconnectReason::ClosedByServer {
            code,
            reason: "away".to_owned(),
        };
        assert_eq!("close frame 1001 \"away\"", close_text(&closed(Some(1001))));
        assert_eq!("close frame without a code", close_text(&closed(None)));
        assert_eq!("StreamEnded", close_text(&DisconnectReason::StreamEnded));
    }
}
