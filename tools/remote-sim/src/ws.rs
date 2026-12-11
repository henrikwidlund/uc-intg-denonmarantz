// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! WebSocket client that acts as the Remote. It uses the WebSocket client of the Remote's core
//! service (`ucr-ws-client`). [`Raw`] is a plain connection for checks that send ping and close
//! frames themselves.

use crate::Fail;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::{Bytes, Message, Utf8Bytes};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};
use ucr_ws_client::{
    DisconnectReason, HandlerAction, WebSocketConfig, WebSocketMessageHandler, WsClient,
};

/// Longest time to wait for the answer to a request. The driver must answer in less than 10 s.
const ANSWER_LIMIT: Duration = Duration::from_secs(15);

/// Time between two connect tries of [`Client::reconnect`].
const RECONNECT_PAUSE: Duration = Duration::from_millis(500);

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

/// Settings of the WebSocket client: pings as the Remote sends them if `ping`, no reconnect of its
/// own. A closed connection fails the check, and [`Client::reconnect`] connects again.
pub fn settings(ping: bool) -> WebSocketConfig {
    WebSocketConfig::builder()
        .ping_enabled(ping)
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

impl Client {
    pub async fn connect(port: u16) -> Result<Self, Fail> {
        Self::connect_with(port, settings(true)).await
    }

    /// Connect with the WebSocket client settings in `config`.
    pub async fn connect_with(port: u16, config: WebSocketConfig) -> Result<Self, Fail> {
        let (tx, inbound) = mpsc::unbounded_channel();
        let ws = WsClient::builder("remote-sim", driver_url(port), config)?.spawn(Bridge(tx));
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

    /// Wait until the connection ends: with a close frame of the driver, or with an error of the
    /// connection, for example when the driver process ends. Returns how it ended, or `None`
    /// after `wait`. Text messages are recorded.
    pub async fn wait_closed(&mut self, wait: Duration) -> Option<String> {
        let deadline = Instant::now() + wait;
        while self.closed.is_none() && Instant::now() < deadline {
            // A message that is not JSON does not end the wait.
            let _ = self.pump(deadline).await;
        }
        self.closed.as_ref().map(close_text)
    }

    /// Connect this client again to the driver, like a Remote whose connection ended. A connect
    /// that fails is tried again after [`RECONNECT_PAUSE`], until `wait` is over. The request ids
    /// go on, and the entity states and setup events stay. If the client still has a connection,
    /// it is closed first. Returns the time of the connect.
    pub async fn reconnect(&mut self, wait: Duration) -> Result<Instant, Fail> {
        let deadline = Instant::now() + wait;
        // The client may not know yet that the connection ended. Then a connect would answer at
        // once without a new connection.
        if self.closed.is_none() {
            let _ = timeout(wait, self.ws.disconnect()).await;
        }
        // Messages of the old connection that were not read yet.
        while let Ok(inbound) = self.inbound.try_recv() {
            match inbound {
                Inbound::Text(text) => {
                    let _ = self.text_message(&text);
                }
                Inbound::Closed(reason) => self.closed = Some(reason),
            }
        }
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let error = match timeout(left, self.ws.connect()).await {
                Ok(Ok(())) => break,
                Ok(Err(e)) => e.to_string(),
                Err(_) => "the connect did not end".to_owned(),
            };
            if Instant::now() + RECONNECT_PAUSE >= deadline {
                return Err(Fail::new(format!(
                    "no new connection in {} ms: {error}",
                    wait.as_millis()
                )));
            }
            sleep(RECONNECT_PAUSE).await;
        }
        let connected = Instant::now();
        self.closed = None;
        // The driver sends the authentication answer at once.
        self.pump(Instant::now() + Duration::from_millis(300))
            .await?;
        Ok(connected)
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
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({ "kind": "req", "id": id, "msg": msg, "msg_data": data }))
            .await?;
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
                json!({
                    "entity_type": entity_type,
                    "entity_id": entity_id,
                    "cmd_id": cmd_id,
                    "params": params,
                }),
            )
            .await?;
        Ok((response, start.elapsed()))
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

    /// Forget the setup events that are not read yet. Returns how many there were.
    pub fn clear_setup(&mut self) -> usize {
        let count = self.setup.len();
        self.setup.clear();
        count
    }

    /// Answer the current setup page.
    pub async fn answer(&mut self, values: Value) -> Result<(), Fail> {
        self.request_ok("set_driver_user_data", json!({ "input_values": values }))
            .await
            .map(|_| ())
    }
}

/// A plain WebSocket connection to the driver, for checks that send ping and close frames
/// themselves and read the answers. It answers the pings of the driver only while it is read.
pub struct Raw {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    /// Local address of the socket. The driver logs it as the id of the session.
    local: SocketAddr,
}

impl Raw {
    pub async fn connect(port: u16) -> Result<Self, Fail> {
        let (ws, _) = connect_async(driver_url(port)).await?;
        let local = match ws.get_ref() {
            MaybeTlsStream::Plain(tcp) => tcp.local_addr()?,
            _ => return Err(Fail::new("not a plain TCP connection")),
        };
        Ok(Self { ws, local })
    }

    /// Local address of the socket, as the driver logs it.
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// The next frame. `None` at `deadline`. Fails if the connection ends.
    async fn next_frame(&mut self, deadline: Instant) -> Result<Option<Message>, Fail> {
        let wait = deadline.saturating_duration_since(Instant::now());
        match timeout(wait, self.ws.next()).await {
            Err(_) => Ok(None),
            Ok(None) => Err(Fail::new("connection closed")),
            Ok(Some(frame)) => Ok(Some(frame?)),
        }
    }

    /// Read frames until `deadline`. Fails if the connection ends.
    pub async fn read_until(&mut self, deadline: Instant) -> Result<(), Fail> {
        loop {
            match self.next_frame(deadline).await? {
                None => return Ok(()),
                Some(Message::Close(frame)) => {
                    return Err(Fail::new(format!(
                        "connection closed: {}",
                        frame_text(frame.as_ref())
                    )));
                }
                Some(_) => {}
            }
        }
    }

    /// Send a ping with `data` and wait up to `wait` for the pong with the same data. Returns the
    /// time until the pong.
    pub async fn ping(&mut self, data: &[u8], wait: Duration) -> Result<Duration, Fail> {
        let start = Instant::now();
        self.ws
            .send(Message::Ping(Bytes::copy_from_slice(data)))
            .await?;
        let deadline = start + wait;
        loop {
            match self.next_frame(deadline).await? {
                None => return Err(Fail::new(format!("no pong in {} ms", wait.as_millis()))),
                Some(frame) if is_pong(&frame, data) => return Ok(start.elapsed()),
                Some(Message::Close(frame)) => {
                    return Err(Fail::new(format!(
                        "connection closed: {}",
                        frame_text(frame.as_ref())
                    )));
                }
                Some(_) => {}
            }
        }
    }

    /// Send a close frame with `code` and `reason` and wait up to `wait` for the close frame of
    /// the driver. Returns that frame. `None`: a close frame without a code.
    pub async fn close(
        mut self,
        code: u16,
        reason: &'static str,
        wait: Duration,
    ) -> Result<Option<CloseFrame>, Fail> {
        let frame = CloseFrame {
            code: code.into(),
            reason: Utf8Bytes::from_static(reason),
        };
        self.ws.send(Message::Close(Some(frame))).await?;
        let deadline = Instant::now() + wait;
        loop {
            match self.next_frame(deadline).await? {
                None => {
                    return Err(Fail::new(format!(
                        "no close frame in {} ms",
                        wait.as_millis()
                    )));
                }
                Some(Message::Close(frame)) => return Ok(frame),
                Some(_) => {}
            }
        }
    }
}

/// The text of the close frame `frame`.
fn frame_text(frame: Option<&CloseFrame>) -> String {
    match frame {
        Some(f) => format!("close frame {} {:?}", u16::from(f.code), f.reason.as_str()),
        None => "close frame without a code".to_owned(),
    }
}

/// A pong with `data`.
fn is_pong(frame: &Message, data: &[u8]) -> bool {
    matches!(frame, Message::Pong(got) if got == data)
}

/// Fails if `frame` does not have `code` and `reason`.
pub fn close_echo(frame: Option<&CloseFrame>, code: u16, reason: &str) -> Result<(), String> {
    match frame {
        None => Err("close frame without a code".to_owned()),
        Some(f) if u16::from(f.code) != code || f.reason != reason => Err(format!(
            "close frame {} {:?}, expected {code} {reason:?}",
            u16::from(f.code),
            f.reason.as_str()
        )),
        Some(_) => Ok(()),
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

    #[tokio::test]
    async fn a_ping_is_answered_while_the_client_does_other_work() {
        let _serial = crate::driver::TEST_SERIAL.lock().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("address").port();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.map_err(|e| e.to_string())?;
            let mut ws = tokio_tungstenite::accept_async(tcp)
                .await
                .map_err(|e| e.to_string())?;
            // After the first read of `Client::connect`.
            tokio::time::sleep(Duration::from_millis(500)).await;
            ws.send(Message::Ping(Bytes::from_static(b"hb")))
                .await
                .map_err(|e| e.to_string())?;
            while let Some(frame) = ws.next().await {
                if let Message::Pong(data) = frame.map_err(|e| e.to_string())? {
                    return Ok((data, ws));
                }
            }
            Err("closed without a pong".to_owned())
        });
        let client = Client::connect(port)
            .await
            .map_err(|e| e.msg)
            .expect("connect");
        // The client is not read here: only the task of the WebSocket client can answer the ping.
        let (pong, ws) = timeout(Duration::from_secs(2), server)
            .await
            .expect("a pong in 2 s")
            .expect("server task")
            .expect("pong");
        assert_eq!(pong.as_ref(), b"hb");
        drop(client);
        drop(ws);
    }

    #[tokio::test]
    async fn a_client_sees_the_end_and_connects_again() {
        let _serial = crate::driver::TEST_SERIAL.lock().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("address").port();
        let (end, ended) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            // The first connection ends without a close frame, like a driver that is stopped.
            let (tcp, first_peer) = listener.accept().await.map_err(|e| e.to_string())?;
            let first = tokio_tungstenite::accept_async(tcp)
                .await
                .map_err(|e| e.to_string())?;
            let _ = ended.await;
            drop(first);
            let (tcp, peer) = listener.accept().await.map_err(|e| e.to_string())?;
            let mut ws = tokio_tungstenite::accept_async(tcp)
                .await
                .map_err(|e| e.to_string())?;
            while let Some(frame) = ws.next().await {
                if let Message::Text(text) = frame.map_err(|e| e.to_string())? {
                    return Ok((first_peer != peer, text.as_str().to_owned()));
                }
            }
            Err("closed without a message".to_owned())
        });
        let mut client = Client::connect(port)
            .await
            .map_err(|e| e.msg)
            .expect("connect");
        end.send(()).expect("server task");
        client.next_id = 7;
        client.record(&json!({
            "kind": "event",
            "msg": "entity_change",
            "msg_data": { "entity_id": "e", "attributes": { "state": "ON" } },
        }));
        let ended = client.wait_closed(Duration::from_secs(2)).await;
        assert!(ended.is_some(), "the end of the first connection is seen");
        client
            .reconnect(Duration::from_secs(5))
            .await
            .map_err(|e| e.msg)
            .expect("reconnect");
        assert_eq!("ON", client.text("e", "state"), "the states stay");
        client
            .send(json!({ "id": 1 }))
            .await
            .map_err(|e| e.msg)
            .expect("send");
        let (new_socket, got) = timeout(Duration::from_secs(2), server)
            .await
            .expect("a message in 2 s")
            .expect("server task")
            .expect("message");
        assert!(new_socket, "a new socket");
        assert_eq!(r#"{"id":1}"#, got);
        assert_eq!(7, client.next_id, "the request ids go on");
    }

    #[tokio::test]
    async fn a_reconnect_without_a_driver_fails_at_the_limit() {
        let _serial = crate::driver::TEST_SERIAL.lock().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("address").port();
        let (end, ended) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.expect("accept");
            let first = tokio_tungstenite::accept_async(tcp)
                .await
                .expect("WebSocket");
            let _ = ended.await;
            drop(first);
            // The listener ends here: the port is closed.
        });
        let mut client = Client::connect(port)
            .await
            .map_err(|e| e.msg)
            .expect("connect");
        end.send(()).expect("server task");
        server.await.expect("server task");
        let Err(e) = client.reconnect(Duration::from_millis(100)).await else {
            panic!("a connect to a closed port worked");
        };
        assert!(
            e.msg.starts_with("no new connection in 100 ms: "),
            "{}",
            e.msg
        );
    }

    #[test]
    fn close_texts_name_the_code_and_reason() {
        let closed = |code| DisconnectReason::ClosedByServer {
            code,
            reason: "away".to_owned(),
        };
        assert_eq!("close frame 1001 \"away\"", close_text(&closed(Some(1001))));
        assert_eq!("close frame without a code", close_text(&closed(None)));
        assert_eq!("StreamEnded", close_text(&DisconnectReason::StreamEnded));
        let frame = CloseFrame {
            code: 1001.into(),
            reason: Utf8Bytes::from_static("away"),
        };
        assert_eq!("close frame 1001 \"away\"", frame_text(Some(&frame)));
        assert_eq!("close frame without a code", frame_text(None));
    }

    #[test]
    fn only_a_pong_with_the_same_data_matches() {
        assert!(is_pong(&Message::Pong(Bytes::from_static(&[3])), &[3]));
        assert!(!is_pong(&Message::Pong(Bytes::from_static(&[4])), &[3]));
        assert!(!is_pong(&Message::Pong(Bytes::new()), &[3]));
        assert!(!is_pong(&Message::Ping(Bytes::from_static(&[3])), &[3]));
    }

    #[test]
    fn close_echo_needs_the_same_code_and_reason() {
        let frame = |code: u16, reason: &'static str| CloseFrame {
            code: code.into(),
            reason: Utf8Bytes::from_static(reason),
        };
        assert_eq!(Ok(()), close_echo(Some(&frame(4001, "bye")), 4001, "bye"));
        assert_eq!(
            Err("close frame 1000 \"bye\", expected 4001 \"bye\"".to_owned()),
            close_echo(Some(&frame(1000, "bye")), 4001, "bye")
        );
        assert!(close_echo(Some(&frame(4001, "")), 4001, "bye").is_err());
        assert!(close_echo(None, 4001, "bye").is_err());
    }
}
