// Copyright (c) 2022 Unfolded Circle ApS, Markus Zehnder <markus.z@unfoldedcircle.com>
// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! WebSocket connection handling for one Remote.

use crate::controller::{NewR2Session, R2SessionDisconnect, SendWsMessage};
use crate::errors::ServiceError;
use crate::logging::{RemoteError, RemoteText, error_text};
use crate::server::ws::WsConn;
use actix::{Actor, ActorFutureExt, Addr, AsyncContext, Handler, WrapFuture};
use actix_ws::{AggregatedMessage, CloseCode, CloseReason, ProtocolError, Session};
use futures::{Stream, StreamExt};
use log::{Level, debug, error, info, log, warn};
use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::time::timeout;
use uc_api::ws::{WsMessage, WsResultMsgData};

/// Longest wait for a free place in the session queue. The queue is full when the Remote does not
/// read.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Messages that can wait to be sent to one Remote.
const MAILBOX_CAPACITY: usize = 1024;
/// This many messages that are not a JSON object within [`INVALID_WINDOW`] close the connection.
/// A Remote does not send them: many of them are a bug or another client.
const INVALID_LIMIT: u8 = 5;
/// Starts at the first message that is not a JSON object.
const INVALID_WINDOW: Duration = Duration::from_secs(60);
/// Longest wait for a close frame after a read error.
const BUFFERED_CLOSE_TIMEOUT: Duration = Duration::from_millis(100);

/// Sends messages from the controller to the WebSocket connection.
///
/// Messages are sent one after another. Events have no id, so the Remote must get them in the
/// order they were created. A send only puts the frame in the session queue, so this is fast.
/// Responses to requests are sent here too.
struct WsSender {
    id: Arc<str>,
    session: Session,
    msg_tracing_out: bool,
    /// The session is closed: the messages that wait are dropped.
    closed: bool,
}

impl Actor for WsSender {
    type Context = actix::Context<Self>;

    fn started(&mut self, ctx: &mut Self::Context) {
        // A subscribe sends one message per entity: N per receiver. Changes that do not fit
        // are lost, because the controller sends only what changed.
        ctx.set_mailbox_capacity(MAILBOX_CAPACITY);
    }
}

impl Handler<SendWsMessage> for WsSender {
    type Result = ();

    fn handle(&mut self, msg: SendWsMessage, ctx: &mut Self::Context) {
        if self.closed {
            return;
        }
        let id = Arc::clone(&self.id);
        let msg_tracing_out = self.msg_tracing_out;
        let mut session = self.session.clone();

        // `wait` blocks the mailbox until the message is sent: keeps the order.
        ctx.wait(
            async move {
                let send = async {
                    match msg {
                        SendWsMessage::Msg(m) => {
                            WsConn::send(&id, msg_tracing_out, &m, &mut session).await
                        }
                        SendWsMessage::Text(text) => {
                            if msg_tracing_out {
                                trace(&id, "<-", &text);
                            }
                            session.text(text).await.map_err(|_| None)
                        }
                    }
                };
                let Ok(result) = timeout(SEND_TIMEOUT, send).await else {
                    // A lost message leaves an old state on the Remote. After a new connection,
                    // the Remote gets the full state again.
                    warn!("[{id}] Remote does not read, closing the connection");
                    close(session, None).await;
                    return true;
                };
                result.is_err()
            }
            .into_actor(self)
            .map(|closed, act, _| {
                if closed && !act.closed {
                    act.closed = true;
                    debug!(
                        "[{}] WebSocket closed, waiting messages are dropped",
                        act.id
                    );
                }
            }),
        );
    }
}

/// Counts messages that are not a JSON object within [`INVALID_WINDOW`].
#[derive(Debug)]
pub(super) struct InvalidMessages {
    count: u8,
    since: Instant,
}

impl InvalidMessages {
    pub(super) fn new() -> Self {
        Self {
            count: 0,
            since: Instant::now(),
        }
    }

    /// Count one invalid message. True if the connection must be closed. The window starts at
    /// the first invalid message.
    fn add(&mut self, now: Instant) -> bool {
        if self.count == 0 || now.duration_since(self.since) > INVALID_WINDOW {
            self.since = now;
            self.count = 0;
        }
        self.count = self.count.saturating_add(1);
        self.count >= INVALID_LIMIT
    }
}

/// Returns [`WsSender::closed`].
#[cfg(test)]
#[derive(actix::Message)]
#[rtype(result = "bool")]
struct IsClosed;

#[cfg(test)]
impl Handler<IsClosed> for WsSender {
    type Result = bool;

    fn handle(&mut self, _: IsClosed, _: &mut Self::Context) -> bool {
        self.closed
    }
}

impl WsConn {
    /// Runs the message processing of the WebSocket connection until it is closed.
    ///
    /// - Registers the session with the controller.
    /// - Sends ping frames and closes the connection if the client does not answer.
    /// - Forwards requests, responses and events to the controller.
    /// - Closes the connection with the close code 1001 when `stop` becomes true.
    pub(crate) async fn run(
        mut self,
        mut session: Session,
        mut stream: actix_ws::AggregatedMessageStream,
        mut stop: watch::Receiver<bool>,
    ) {
        use actix_web::rt::time;

        // The driver does not check an auth token, so the authentication message is sent right
        // away.
        // It has the driver version, so the Remote does not need to ask for it.
        let _ = session.text(self.authentication.clone()).await;

        let sender = WsSender {
            id: Arc::clone(&self.id),
            session: session.clone(),
            msg_tracing_out: self.msg_tracing_out,
            closed: false,
        }
        .start();

        if let Err(e) = self
            .controller_addr
            .send(NewR2Session {
                addr: sender.clone().recipient(),
                id: self.id.clone(),
            })
            .await
        {
            error!(
                "[{}] Error registering new WebSocket connection: {e}",
                self.id
            );
            close(
                session,
                Some(CloseReason {
                    code: CloseCode::Error,
                    description: Some("internal error".into()),
                }),
            )
            .await;
            debug!("[{}] stopped", self.id);
            return;
        }

        debug!("[{}] started", self.id);

        // `stop` is dropped when this function returns: that tells `Shutdown` that the
        // connection has ended.
        let stopping = driver_stops(&mut stop);
        tokio::pin!(stopping);
        let mut hb_interval = time::interval(self.heartbeat.interval);
        loop {
            tokio::select! {
                () = &mut stopping => {
                    info!("[{}] Closing connection: the driver stops", self.id);
                    close(session, Some(CloseReason {
                        code: CloseCode::Away,
                        description: Some("driver stops".into()),
                    })).await;
                    break;
                }
                _ = hb_interval.tick() => {
                    if Instant::now().duration_since(self.hb) > self.heartbeat.timeout {
                        info!("[{}] Closing connection due to failed heartbeat", self.id);
                        close(session, Some(CloseReason {
                            code: CloseCode::Away,
                            description: Some("heartbeat timeout".into()),
                        })).await;
                        break;
                    }
                    // Also ends the loop if the session was closed.
                    if let Some(why) = not_sent(&timeout(SEND_TIMEOUT, session.ping(b"")).await) {
                        info!("[{}] Closing connection: {why}", self.id);
                        close(session, None).await;
                        break;
                    }
                }
                msg = stream.next() => {
                    match msg {
                        Some(Ok(msg)) => {
                            if let Err(close_reason) = self.handle_stream_message(msg, &mut session, &sender).await {
                                if close_reason.is_some() {
                                    close(session, close_reason).await;
                                }
                                break;
                            }
                        }
                        Some(Err(e)) => {
                            let reply = if let Some(reason) = buffered_close(&mut stream).await {
                                Some(self.close_after_read_error(&e, reason))
                            } else {
                                info!("[{}] Closing WebSocket: {e:?}", self.id);
                                None
                            };
                            close(session, reply).await;
                            break;
                        }
                        None => {
                            debug!("[{}] Message stream ended, closing connection", self.id);
                            close(session, None).await;
                            break;
                        }
                    }
                }
            }
        }

        self.controller_addr.do_send(R2SessionDisconnect {
            id: self.id.clone(),
        });
        debug!("[{}] stopped", self.id);
    }

    /// Log the read error `e` and the close frame that [`buffered_close`] found after it.
    /// Returns the close reason to answer with.
    fn close_after_read_error(
        &self,
        e: &ProtocolError,
        reason: Option<CloseReason>,
    ) -> CloseReason {
        // An I/O error is the normal case, see `buffered_close`. Invalid UTF-8 text is also an
        // `Io` error, but is a protocol error. A too large message is an `Io` error of kind
        // `Other` and stays at debug.
        if matches!(e, ProtocolError::Io(io) if io.kind() != std::io::ErrorKind::InvalidData) {
            debug!("[{}] Read error before the close frame: {e:?}", self.id);
        } else {
            info!("[{}] Read error before the close frame: {e:?}", self.id);
        }
        info!("[{}] Remote closed connection. Reason: {reason:?}", self.id);
        // Answered like a close in `handle_stream_message`.
        reason.unwrap_or_else(|| CloseCode::Normal.into())
    }

    /// Process a received WebSocket message.
    ///
    /// Returns `Err` if the connection must be closed.
    async fn handle_stream_message(
        &mut self,
        msg: AggregatedMessage,
        session: &mut Session,
        sender: &Addr<WsSender>,
    ) -> Result<(), Option<CloseReason>> {
        self.hb = Instant::now();
        match msg {
            AggregatedMessage::Text(text) => {
                if self.msg_tracing_in {
                    trace(&self.id, "->", &text);
                }
                self.handle_text_message(&text, sender)
            }
            AggregatedMessage::Binary(_) => {
                debug!("[{}] Ignoring binary message", self.id);
                Ok(())
            }
            AggregatedMessage::Ping(bytes) => {
                // Also ends the loop if the session was closed.
                if let Some(why) = not_sent(&timeout(SEND_TIMEOUT, session.pong(&bytes)).await) {
                    info!("[{}] Closing connection: {why}", self.id);
                    return Err(None);
                }
                Ok(())
            }
            AggregatedMessage::Pong(_) => Ok(()),
            AggregatedMessage::Close(reason) => {
                info!("[{}] Remote closed connection. Reason: {reason:?}", self.id);
                // The close is answered with a close, with the same code.
                Err(Some(reason.unwrap_or_else(|| CloseCode::Normal.into())))
            }
        }
    }

    /// A message that cannot be parsed is skipped. A JSON object with a readable request id gets
    /// an error response. The connection is closed after [`INVALID_LIMIT`] messages that are not
    /// a JSON object within [`INVALID_WINDOW`]. A JSON object of an unknown form is not counted:
    /// a newer Remote can send it.
    fn handle_text_message(
        &mut self,
        text: &str,
        sender: &Addr<WsSender>,
    ) -> Result<(), Option<CloseReason>> {
        let e = match serde_json::from_str::<WsMessage>(text) {
            Ok(msg) => {
                self.process_intg_api_message(msg, sender);
                return Ok(());
            }
            Err(e) => e,
        };
        let json = text.trim_start().starts_with('{')
            && serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok();
        // The error text does not contain values from `msg_data`. It can hold other text of the
        // message.
        let e = RemoteError(&e);
        if !json && self.invalid.add(Instant::now()) {
            warn!(
                "[{}] {INVALID_LIMIT} invalid messages, closing the connection: {e}",
                self.id
            );
            return Err(Some(CloseReason {
                code: CloseCode::Policy,
                description: Some("Invalid messages".into()),
            }));
        }
        if json {
            warn!("[{}] Unknown message, skipped: {e}", self.id);
        } else {
            warn!("[{}] Invalid message, skipped: {e}", self.id);
        }
        if json && let Some(req_id) = invalid_request_id(text) {
            let error = ServiceError::BadRequest("Unknown message".into());
            send_error_response(&self.id, req_id, error, sender);
        }
        Ok(())
    }

    /// Process a received Integration-API request, response or event message.
    ///
    /// A request runs in its own task, so a slow request does not stop reading the next
    /// messages. The controller sends the response itself, so that it keeps its order with the
    /// events, and the task gets `None`. The task sends the answer to an entity command when the
    /// command is done, and each error response. These can come in a different order.
    fn process_intg_api_message(&self, mut msg: WsMessage, sender: &Addr<WsSender>) {
        match route(&msg) {
            Route::Request(req_id) => {
                let id = Arc::clone(&self.id);
                let sender = sender.clone();
                let request = Self::on_request(&id, req_id, &mut msg, &self.controller_addr);
                actix_web::rt::spawn(async move {
                    let result = match request {
                        Ok(request) => request.await.unwrap_or_else(|e| Err(e.into())),
                        Err(e) => Err(e),
                    };
                    match result {
                        Ok(Some(response)) => sender.do_send(SendWsMessage::Text(response)),
                        Ok(None) => {}
                        Err(e) => {
                            // A refusal is not a fault of the driver, so it is logged at info.
                            let level = if e.is_refusal() {
                                Level::Info
                            } else {
                                Level::Warn
                            };
                            log!(
                                level,
                                "[{id}] Error processing received message {}: {e}",
                                RemoteText(msg.msg.as_deref().unwrap_or_default())
                            );
                            send_error_response(&id, req_id, e, &sender);
                        }
                    }
                });
            }
            Route::Response => {
                if let Err(e) = Self::on_response(&self.id, msg, &self.controller_addr) {
                    warn!("[{}] Error processing response: {e}", self.id);
                }
            }
            Route::Event => {
                if let Err(e) = Self::on_event(&self.id, msg, &self.controller_addr) {
                    warn!("[{}] Error processing event: {e}", self.id);
                }
            }
            Route::RequestWithoutId => warn!("[{}] Request without id, skipped", self.id),
            Route::UnknownKind { kind, req_id } => {
                let kind = RemoteText(kind);
                warn!("[{}] Unsupported message kind: {kind}", self.id);
                if let Some(req_id) = req_id {
                    let e = ServiceError::BadRequest(format!("Unsupported message kind: {kind}"));
                    send_error_response(&self.id, req_id, e, sender);
                }
            }
            Route::MissingKind { req_id } => {
                warn!("[{}] Message without kind", self.id);
                if let Some(req_id) = req_id {
                    let e = ServiceError::BadRequest("Missing property: kind".into());
                    send_error_response(&self.id, req_id, e, sender);
                }
            }
        }
    }

    /// Send a message to the WebSocket session. Returns `Err` if the session is closed.
    async fn send(
        id: &str,
        msg_tracing_out: bool,
        msg: &WsMessage,
        session: &mut Session,
    ) -> Result<(), Option<CloseReason>> {
        match serde_json::to_string(msg) {
            Ok(text) => {
                if msg_tracing_out {
                    trace(id, "<-", &text);
                }
                // The only error is a closed session. The caller logs it once.
                session.text(text).await.map_err(|_| None)
            }
            Err(e) => {
                error!("[{id}] Error serializing outgoing message: {e}");
                Ok(())
            }
        }
    }
}

/// How to handle a parsed message. Only a message with an id can get a response.
#[derive(Debug, PartialEq, Eq)]
enum Route<'a> {
    Request(u32),
    Response,
    Event,
    RequestWithoutId,
    /// Answered with an error if `req_id` is set.
    UnknownKind {
        kind: &'a str,
        req_id: Option<u32>,
    },
    /// Answered with an error if `req_id` is set.
    MissingKind {
        req_id: Option<u32>,
    },
}

fn route(msg: &WsMessage) -> Route<'_> {
    match (msg.kind.as_deref(), msg.id) {
        (Some("req"), Some(req_id)) => Route::Request(req_id),
        (Some("req"), None) => Route::RequestWithoutId,
        (Some("resp"), _) => Route::Response,
        (Some("event"), _) => Route::Event,
        (Some(kind), req_id) => Route::UnknownKind { kind, req_id },
        (None, req_id) => Route::MissingKind { req_id },
    }
}

/// Ready when the driver stops. Never ready if it does not stop.
async fn driver_stops(stop: &mut watch::Receiver<bool>) {
    if stop.wait_for(|stop| *stop).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Why a ping or pong was not sent, for the log: the session is closed, or the send did not end
/// in time. `None` if it was sent.
const fn not_sent<E, T>(result: &Result<Result<(), E>, T>) -> Option<&'static str> {
    match result {
        Ok(Ok(())) => None,
        Ok(Err(_)) => Some("session is closed"),
        Err(_) => Some("Remote does not read"),
    }
}

/// The id of a message that `WsMessage` cannot parse, if it is a request with a readable id.
fn invalid_request_id(text: &str) -> Option<u32> {
    match serde_json::from_str(text) {
        Ok(RequestId {
            is_req: true,
            id: Some(req_id),
        }) => Some(req_id),
        _ => None,
    }
}

/// The fields of a request that an error response needs.
#[derive(serde::Deserialize)]
struct RequestId {
    /// `true` if `kind` is `"req"`. `false` for another string or a missing `kind`.
    #[serde(default, rename = "kind", deserialize_with = "is_req")]
    is_req: bool,
    id: Option<u32>,
}

/// Reads a string and compares it with `"req"`. A string without escapes is not copied. Fails on
/// a value that is not a string.
fn is_req<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    struct IsReq;

    impl serde::de::Visitor<'_> for IsReq {
        type Value = bool;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a string")
        }

        fn visit_str<E>(self, v: &str) -> Result<bool, E> {
            Ok(v == "req")
        }
    }

    deserializer.deserialize_str(IsReq)
}

/// Returns `true` for a setup message with backup data. The backup text is not logged.
fn is_backup_message(text: &str) -> bool {
    text.contains("\"backup_data\"") || text.contains("\"restore_data\"")
}

/// Log the text of a message for the message tracing. `direction` is `->` for a message from the
/// Remote and `<-` for a message to it. The text of a message with backup data is not logged.
/// The text is written as it came, with no limit and no escaping: the tracing shows the full
/// message.
fn trace(id: &str, direction: &str, text: &str) {
    if is_backup_message(text) {
        debug!("[{id}] {direction} <backup data hidden>");
    } else {
        debug!("[{id}] {direction} {text}");
    }
}

/// The close frame that the Remote sent just before the connection ended, if any.
///
/// When a close frame and the end of the connection arrive together, actix-ws returns the read
/// error first and the close frame on the next read. A Remote with an older WebSocket client closes
/// its socket right after its close frame, so this is the normal case for a close by such a Remote.
///
/// Other messages are skipped. Stops at an error, at the end of the stream, or after
/// [`BUFFERED_CLOSE_TIMEOUT`]. `Some(None)` is a close frame without a reason. After an error that
/// does not end the connection, it can wait for the full time.
async fn buffered_close<S>(stream: &mut S) -> Option<Option<CloseReason>>
where
    S: Stream<Item = Result<AggregatedMessage, ProtocolError>> + Unpin,
{
    let find = async {
        while let Some(Ok(msg)) = stream.next().await {
            if let AggregatedMessage::Close(reason) = msg {
                return Some(reason);
            }
        }
        None
    };
    timeout(BUFFERED_CLOSE_TIMEOUT, find).await.ok().flatten()
}

/// Close the session. Does not wait long if the Remote does not read.
async fn close(session: Session, reason: Option<CloseReason>) {
    let _ = timeout(SEND_TIMEOUT, session.close(reason)).await;
}

fn send_error_response(id: &str, req_id: u32, error: ServiceError, sender: &Addr<WsSender>) {
    sender.do_send(SendWsMessage::Msg(service_error_to_ws_message(
        id, req_id, error,
    )));
}

fn service_error_to_ws_message(id: &str, req_id: u32, error: ServiceError) -> WsMessage {
    debug!(
        "[{id}] Sending error response for: {}",
        RemoteError(&format_args!("{error:?}"))
    );

    // The code, the name and the text of the answer. `Owned` is the text of the error.
    let (code, name, text) = match error {
        ServiceError::InternalServerError(_) => {
            (500, "ERROR", Cow::Borrowed("Internal server error"))
        }
        ServiceError::SerializationError(e) | ServiceError::BadRequest(e) => {
            (400, "BAD_REQUEST", Cow::Owned(e))
        }
        ServiceError::NotConnected => (
            503,
            "SERVICE_UNAVAILABLE",
            Cow::Borrowed("Receiver is not connected"),
        ),
        ServiceError::ServiceUnavailable(e) => (503, "SERVICE_UNAVAILABLE", Cow::Owned(e)),
        ServiceError::Timeout => (408, "TIMEOUT", Cow::Borrowed("Command timed out")),
        ServiceError::NotFound(e) => (404, "NOT_FOUND", Cow::Owned(e)),
        ServiceError::NotSupported(e) => (501, "NOT_IMPLEMENTED", Cow::Owned(e)),
        ServiceError::Blocked(e) => (409, "CONFLICT", Cow::Owned(e)),
    };
    // An error text can hold text from the Remote. Each text goes through `error_text`.
    let text = error_text(text.into_owned());

    WsMessage::error(req_id, code, WsResultMsgData::new(name, text))
}

#[cfg(test)]
mod tests {
    use super::{
        INVALID_LIMIT, INVALID_WINDOW, InvalidMessages, RequestId, Route, invalid_request_id,
        is_backup_message, not_sent, route, service_error_to_ws_message,
    };
    use crate::controller::R2RequestMsg;
    use crate::errors::ServiceError;
    use crate::util::DeserializeMsgData;
    use serde_json::json;
    use std::time::{Duration, Instant};
    use uc_api::intg::EntityCommand;
    use uc_api::intg::ws::R2Request;
    use uc_api::ws::WsMessage;

    #[test]
    fn not_sent_gives_the_reason_for_the_log() {
        type Sent = Result<Result<(), ()>, ()>;
        assert_eq!(None, not_sent(&Sent::Ok(Ok(()))));
        assert_eq!(Some("session is closed"), not_sent(&Sent::Ok(Err(()))));
        assert_eq!(Some("Remote does not read"), not_sent(&Sent::Err(())));
    }

    #[test]
    fn only_a_message_with_an_id_gets_a_response() {
        let msg = |text: &str| serde_json::from_str::<WsMessage>(text).expect("json");
        let req = msg(r#"{"kind":"req","id":5,"msg":"get_version"}"#);
        assert_eq!(Route::Request(5), route(&req));
        let req = msg(r#"{"kind":"req","msg":"get_version"}"#);
        assert_eq!(Route::RequestWithoutId, route(&req));
        assert_eq!(
            Route::Response,
            route(&msg(r#"{"kind":"resp","req_id":1}"#))
        );
        assert_eq!(Route::Event, route(&msg(r#"{"kind":"event","msg":"x"}"#)));
        assert_eq!(
            Route::UnknownKind {
                kind: "foo",
                req_id: Some(3)
            },
            route(&msg(r#"{"kind":"foo","id":3}"#))
        );
        assert_eq!(
            Route::UnknownKind {
                kind: "foo",
                req_id: None
            },
            route(&msg(r#"{"kind":"foo"}"#))
        );
        assert_eq!(
            Route::MissingKind { req_id: Some(4) },
            route(&msg(r#"{"id":4,"msg":"x"}"#))
        );
        assert_eq!(
            Route::MissingKind { req_id: None },
            route(&msg(r#"{"msg":"x"}"#))
        );
    }

    #[test]
    fn an_invalid_message_gets_a_response_only_as_a_request_with_an_id() {
        // `code` is not a number, so `WsMessage` cannot read it.
        let text = r#"{"kind":"req","id":5,"msg":"get_version","code":"x"}"#;
        assert!(serde_json::from_str::<WsMessage>(text).is_err());
        let id: RequestId = serde_json::from_str(text).expect("id");
        assert_eq!((true, Some(5)), (id.is_req, id.id));
        // An escaped kind is read too.
        assert_eq!(
            Some(6),
            invalid_request_id(r#"{"kind":"r\u0065q","id":6,"code":"x"}"#)
        );
        let id: RequestId = serde_json::from_str(r#"{"kind":"r\u0065q"}"#).expect("id");
        assert_eq!((true, None), (id.is_req, id.id));
        let id: RequestId = serde_json::from_str(r#"{"kind":"\u0065vent","id":5}"#).expect("id");
        assert_eq!((false, Some(5)), (id.is_req, id.id));
        // A missing kind is not a request.
        let id: RequestId = serde_json::from_str(r#"{"id":5}"#).expect("id");
        assert_eq!((false, Some(5)), (id.is_req, id.id));
        // A kind that is not a string is an error.
        assert!(serde_json::from_str::<RequestId>(r#"{"kind":5,"id":5}"#).is_err());
        assert!(serde_json::from_str::<RequestId>(r#"{"kind":null,"id":5}"#).is_err());
        assert_eq!(None, invalid_request_id(r#"{"kind":5,"id":5,"code":"x"}"#));
        assert_eq!(
            None,
            invalid_request_id(r#"{"kind":null,"id":5,"code":"x"}"#)
        );
        assert_eq!(Some(5), invalid_request_id(text));
        // An array can match: the caller checks for a JSON object first.
        assert_eq!(Some(9), invalid_request_id(r#"["req",9]"#));
        assert_eq!(
            None,
            invalid_request_id(r#"{"kind":"event","id":5,"code":"x"}"#)
        );
        assert_eq!(None, invalid_request_id(r#"{"kind":"req","code":"x"}"#));
        assert_eq!(None, invalid_request_id(r#"{"id":5,"code":"x"}"#));
        assert_eq!(None, invalid_request_id("{not json"));
    }

    #[test]
    fn a_serde_error_with_text_of_the_remote_is_short_and_on_one_line() {
        let entity_type = format!("a\nb\r{}", "x".repeat(60_000));
        let msg = R2RequestMsg {
            ws_id: "a".into(),
            req_id: 5,
            request: R2Request::EntityCommand,
            msg_data: Some(json!({
                "entity_type": entity_type,
                "entity_id": "media_player.a",
                "cmd_id": "on",
            })),
        };
        let e = msg
            .deserialize::<EntityCommand>()
            .expect_err("unknown entity type");
        let error = ServiceError::from(e);
        let ServiceError::SerializationError(text) = &error else {
            panic!("{error:?}");
        };
        assert!(text.starts_with(r"unknown variant `a\nb\rxxx"), "{text}");
        assert!(text.ends_with("x..."), "{text}");
        // 300 characters, two of them escaped, and `...`.
        assert_eq!(300 + 2 + 3, text.chars().count(), "{text}");
        assert!(!text.contains(char::is_control), "{text}");

        // The answer cuts the text at 300 characters.
        let answer = service_error_to_ws_message("a", 5, error);
        assert_eq!(Some(400), answer.code);
        let message = answer.msg_data.map(|data| data["message"].clone());
        let text = format!(r"unknown variant `a\nb\r{}...", "x".repeat(300 - 23));
        assert_eq!(Some(json!(text)), message);
    }

    #[test]
    fn each_error_has_its_answer_code_name_and_text() {
        use strum::IntoEnumIterator;
        type Variant = fn(String) -> ServiceError;
        // The variant for an error with a text, and the code, the name and the text of the
        // answer. `None`: the text of the error. No `_` arm: a new variant must be added here.
        let expected = |e: &ServiceError| -> (Option<Variant>, u16, &str, Option<&str>) {
            match e {
                ServiceError::InternalServerError(_) => (
                    Some(ServiceError::InternalServerError),
                    500,
                    "ERROR",
                    Some("Internal server error"),
                ),
                ServiceError::SerializationError(_) => (
                    Some(ServiceError::SerializationError),
                    400,
                    "BAD_REQUEST",
                    None,
                ),
                ServiceError::BadRequest(_) => {
                    (Some(ServiceError::BadRequest), 400, "BAD_REQUEST", None)
                }
                ServiceError::NotFound(_) => (Some(ServiceError::NotFound), 404, "NOT_FOUND", None),
                ServiceError::NotConnected => (
                    None,
                    503,
                    "SERVICE_UNAVAILABLE",
                    Some("Receiver is not connected"),
                ),
                ServiceError::ServiceUnavailable(_) => (
                    Some(ServiceError::ServiceUnavailable),
                    503,
                    "SERVICE_UNAVAILABLE",
                    None,
                ),
                ServiceError::Timeout => (None, 408, "TIMEOUT", Some("Command timed out")),
                ServiceError::NotSupported(_) => (
                    Some(ServiceError::NotSupported),
                    501,
                    "NOT_IMPLEMENTED",
                    None,
                ),
                ServiceError::Blocked(_) => (Some(ServiceError::Blocked), 409, "CONFLICT", None),
            }
        };
        let inner = "the inner text";
        let mut count = 0;
        for variant in ServiceError::iter() {
            count += 1;
            let (with_text, code, name, fixed) = expected(&variant);
            let error = with_text.map_or(variant, |v| v(inner.into()));
            let answer = service_error_to_ws_message("a", 5, error.clone());
            assert_eq!(Some(code), answer.code, "{error:?}");
            let data = answer.msg_data.expect("data");
            assert_eq!(json!(name), data["code"], "{error:?}");
            assert_eq!(json!(fixed.unwrap_or(inner)), data["message"], "{error:?}");
            // The text of an internal error stays in the driver.
            if matches!(error, ServiceError::InternalServerError(_)) {
                assert!(!data.to_string().contains(inner), "{data}");
            }
        }
        assert_eq!(9, count);
    }

    #[test]
    fn an_error_answer_with_text_of_the_remote_is_short_and_on_one_line() {
        let cmd_id = format!("a\nb\r\u{2028}{}", "x".repeat(60_000));
        let text = format!("Unknown command: {cmd_id}");
        let errors = [
            (400, ServiceError::BadRequest(text.clone())),
            (400, ServiceError::SerializationError(text.clone())),
            (503, ServiceError::ServiceUnavailable(text.clone())),
            (404, ServiceError::NotFound(text.clone())),
            (501, ServiceError::NotSupported(text.clone())),
            (409, ServiceError::Blocked(text)),
        ];
        // 300 characters, three of them escaped, and `...`.
        let short = format!(
            r"Unknown command: a\nb\r\u{{2028}}{}...",
            "x".repeat(300 - 22)
        );
        for (code, error) in errors {
            let answer = service_error_to_ws_message("a", 5, error);
            assert_eq!(Some(code), answer.code);
            let message = answer.msg_data.map(|data| data["message"].clone());
            assert_eq!(Some(json!(short)), message);
        }
    }

    #[test]
    fn the_connection_closes_after_too_many_invalid_messages() {
        let mut invalid = InvalidMessages::new();
        let start = Instant::now();
        for _ in 1..INVALID_LIMIT {
            assert!(!invalid.add(start));
        }
        assert!(invalid.add(start));
    }

    #[test]
    fn invalid_messages_are_counted_again_after_the_window() {
        let mut invalid = InvalidMessages::new();
        let start = Instant::now();
        for _ in 1..INVALID_LIMIT {
            assert!(!invalid.add(start));
        }
        let later = start + INVALID_WINDOW + Duration::from_secs(1);
        for _ in 1..INVALID_LIMIT {
            assert!(!invalid.add(later));
        }
        assert!(invalid.add(later), "new window full");
    }

    #[test]
    fn invalid_window_starts_at_the_first_invalid_message() {
        let mut invalid = InvalidMessages::new();
        // Own limit: a time in the window, not a wait.
        let first = Instant::now() + Duration::from_secs(50);
        assert!(!invalid.add(first));
        let later = first + Duration::from_secs(15);
        for _ in 2..INVALID_LIMIT {
            assert!(!invalid.add(later));
        }
        assert!(invalid.add(later), "within the window of the first message");
    }

    #[test]
    fn backup_messages_are_found() {
        assert!(is_backup_message(
            r#"{"input_values":{"restore_data":"x"}}"#
        ));
        assert!(is_backup_message(r#"{"settings":[{"id":"backup_data"}]}"#));
        assert!(!is_backup_message(r#"{"input_values":{"pin":"1234"}}"#));
    }

    /// A WebSocket client over a plain TCP stream.
    mod raw {
        use std::io::{Read, Write};
        use std::net::{Shutdown, SocketAddr, TcpStream};

        const UPGRADE: &[u8] = b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\n\
            Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
            Sec-WebSocket-Version: 13\r\n\r\n";

        pub fn connect(addr: SocketAddr) -> TcpStream {
            connect_with(addr, None)
        }

        /// Connect. With `Some(frames)`, send the frames in the same write as the upgrade
        /// request, then end the write side before the response is read.
        pub fn connect_with(addr: SocketAddr, frames: Option<&[u8]>) -> TcpStream {
            let mut s = TcpStream::connect(addr).expect("connect");
            s.set_read_timeout(Some(crate::test_support::WAIT_LIMIT))
                .expect("timeout");
            if let Some(frames) = frames {
                s.write_all(&[UPGRADE, frames].concat()).expect("write");
                s.shutdown(Shutdown::Write).expect("shutdown");
            } else {
                s.write_all(UPGRADE).expect("write");
            }
            let mut head = Vec::new();
            let mut b = [0u8];
            while !head.ends_with(b"\r\n\r\n") {
                s.read_exact(&mut b).expect("read");
                head.push(b[0]);
            }
            assert!(head.starts_with(b"HTTP/1.1 101"), "upgrade");
            s
        }

        /// Read one frame from the server. Returns the opcode and the payload.
        pub fn read(s: &mut TcpStream) -> (u8, Vec<u8>) {
            let mut h = [0u8; 2];
            s.read_exact(&mut h).expect("read");
            let len = match h[1] & 0x7f {
                126 => {
                    let mut l = [0u8; 2];
                    s.read_exact(&mut l).expect("read");
                    usize::from(u16::from_be_bytes(l))
                }
                127 => panic!("frame too long"),
                n => usize::from(n),
            };
            let mut payload = vec![0; len];
            s.read_exact(&mut payload).expect("read");
            (h[0] & 0x0f, payload)
        }

        /// The payload of the next close frame from the server. Other frames are skipped.
        pub fn read_close(s: &mut TcpStream) -> Vec<u8> {
            loop {
                let (opcode, payload) = read(s);
                if opcode == 0x8 {
                    return payload;
                }
            }
        }

        /// A masked frame, as the protocol requires for a client.
        pub fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
            let mask = [1u8, 2, 3, 4];
            let len = u8::try_from(payload.len()).expect("short");
            assert!(len < 126);
            let mut frame = vec![0x80 | opcode, 0x80 | len];
            frame.extend_from_slice(&mask);
            frame.extend(payload.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
            frame
        }

        /// Send a masked frame.
        pub fn send(s: &mut TcpStream, opcode: u8, payload: &[u8]) {
            s.write_all(&frame(opcode, payload)).expect("write");
        }

        /// Send a masked text frame.
        pub fn send_text(s: &mut TcpStream, text: &str) {
            send(s, 0x1, text.as_bytes());
        }

        /// The payload of a close frame with `code` and `reason`.
        pub fn close_payload(code: u16, reason: &[u8]) -> Vec<u8> {
            [&code.to_be_bytes()[..], reason].concat()
        }
    }

    /// Start a WebSocket server on a free local port, with a test controller. The controller
    /// removes its configuration folder when it is dropped.
    fn server(
        name: &str,
    ) -> (
        std::net::SocketAddr,
        actix_web::dev::ServerHandle,
        crate::controller::test_util::TestController,
    ) {
        server_with(name, crate::server::Shutdown::default())
    }

    /// [`server`] with the `shutdown` that closes its connections.
    fn server_with(
        name: &str,
        shutdown: crate::server::Shutdown,
    ) -> (
        std::net::SocketAddr,
        actix_web::dev::ServerHandle,
        crate::controller::test_util::TestController,
    ) {
        use crate::configuration::HeartbeatSettings;
        use crate::controller::test_util::controller;
        use crate::server::{Authentication, ws_index};
        use actix_web::{App, HttpServer, web};

        let made = controller(name, None);
        let controller = web::Data::new(actix::Addr::clone(&made));
        let shutdown = web::Data::new(shutdown);
        let heartbeat = web::Data::new(HeartbeatSettings::default());
        let metadata = serde_json::from_value(serde_json::json!({})).expect("metadata");
        let auth = web::Data::new(Authentication::new(&metadata));
        let server = HttpServer::new(move || {
            App::new()
                .app_data(heartbeat.clone())
                .app_data(auth.clone())
                .app_data(controller.clone())
                .app_data(shutdown.clone())
                .service(ws_index)
        })
        .workers(1)
        .disable_signals()
        .bind(("127.0.0.1", 0))
        .expect("bind");
        let addr = server.addrs()[0];
        let server = server.run();
        let handle = server.handle();
        actix_web::rt::spawn(server);
        (addr, handle, made)
    }

    /// Responses that the server sends until it closes, and the close code.
    type Answers = (Vec<serde_json::Value>, Option<u16>);

    #[actix::test]
    async fn errors_go_only_to_requests_with_an_id_and_non_objects_close() {
        let (addr, handle, _controller) = server("ws-invalid");

        let (answers, close): Answers = tokio::task::spawn_blocking(move || {
            let mut s = raw::connect(addr);
            // The authentication message.
            assert_eq!(1, raw::read(&mut s).0);
            for text in [
                // No id: no response.
                r#"{"kind":"req","msg":"get_driver_version"}"#,
                r#"{"kind":"foo"}"#,
                r#"{"msg":"get_driver_version"}"#,
                // Not a JSON object: counted, no response.
                "{not json",
                "[1,",
                "[]",
                // A JSON object that `WsMessage` cannot read: not counted. With an id: an error
                // response.
                r#"{"kind":"event","code":"x"}"#,
                r#" {"kind":"event","code":"x"}"#,
                r#"{"kind":"req","code":"x"}"#,
                r#"{"kind":"req","id":8,"msg":"x","code":"x"}"#,
                // Valid with an id: a response.
                r#"{"kind":"req","id":7,"msg":"get_driver_version"}"#,
                // The 4th message that is not a JSON object.
                "{",
            ] {
                raw::send_text(&mut s, text);
            }
            // The responses. The driver also sends events and its own requests.
            let keep = |answers: &mut Vec<serde_json::Value>, payload: &[u8]| {
                let value: serde_json::Value = serde_json::from_slice(payload).expect("json");
                if value["kind"] == "resp" {
                    answers.push(value);
                }
            };
            let mut answers = Vec::new();
            while answers.len() < 2 {
                let (opcode, payload) = raw::read(&mut s);
                if opcode == 1 {
                    keep(&mut answers, &payload);
                }
            }
            // The 5th message that is not a JSON object closes the connection.
            raw::send_text(&mut s, "]");
            loop {
                let (opcode, payload) = raw::read(&mut s);
                match opcode {
                    1 => keep(&mut answers, &payload),
                    8 => {
                        let code = payload
                            .first_chunk::<2>()
                            .map(|code| u16::from_be_bytes(*code));
                        return (answers, code);
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("client");
        handle.stop(false).await;

        assert_eq!(Some(1008), close, "policy close code");
        assert_eq!(2, answers.len(), "{answers:?}");
        let mut ids: Vec<_> = answers.iter().map(|a| a["req_id"].clone()).collect();
        ids.sort_by_key(|id| id.as_u64());
        assert_eq!(
            vec![serde_json::json!(7), serde_json::json!(8)],
            ids,
            "{answers:?}"
        );
        let error = answers.iter().find(|a| a["req_id"] == 8).expect("error");
        assert_eq!(400, error["code"]);
        assert_eq!("Unknown message", error["msg_data"]["message"]);
    }

    #[actix::test]
    async fn text_of_the_remote_in_an_error_answer_stays_on_one_line() {
        let (addr, handle, _controller) = server("ws-escape");

        let answers = tokio::task::spawn_blocking(move || {
            let mut s = raw::connect(addr);
            // The JSON texts have a line break in `msg` and in `kind`.
            raw::send_text(&mut s, r#"{"kind":"req","id":3,"msg":"a\nb"}"#);
            raw::send_text(&mut s, r#"{"kind":"k\nk","id":4}"#);
            let mut answers = Vec::new();
            while answers.len() < 2 {
                let (opcode, payload) = raw::read(&mut s);
                if opcode != 1 {
                    continue;
                }
                let value: serde_json::Value = serde_json::from_slice(&payload).expect("json");
                if value["kind"] == "resp" && value["code"] == 400 {
                    answers.push(value);
                }
            }
            answers
        })
        .await
        .expect("client");
        handle.stop(false).await;

        let message = |id: u64| {
            let answer = answers.iter().find(|a| a["req_id"] == id).expect("answer");
            answer["msg_data"]["message"].clone()
        };
        assert_eq!(r#"Unknown message: "a\nb""#, message(3));
        assert_eq!(r#"Unsupported message kind: "k\nk""#, message(4));
    }

    #[actix::test]
    async fn buffered_close_finds_close_or_stops() {
        use super::buffered_close;
        use actix_ws::{AggregatedMessage, CloseCode, ProtocolError};
        use futures::stream;

        let close = AggregatedMessage::Close(Some(CloseCode::Normal.into()));
        let ping = AggregatedMessage::Ping(actix_web::web::Bytes::new());
        let mut s = stream::iter([Ok(ping), Ok(close)]);
        assert_eq!(
            Some(Some(CloseCode::Normal.into())),
            buffered_close(&mut s).await
        );
        let mut s = stream::iter([Ok(AggregatedMessage::Close(None))]);
        assert_eq!(Some(None), buffered_close(&mut s).await);
        let mut s = stream::iter(Vec::<Result<AggregatedMessage, ProtocolError>>::new());
        assert_eq!(None, buffered_close(&mut s).await);
        let mut s = stream::iter([
            Err(ProtocolError::Overflow),
            Ok(AggregatedMessage::Close(None)),
        ]);
        assert_eq!(None, buffered_close(&mut s).await);
        // `buffered_close` stops at the time limit for a stream that does not end.
        let mut s = stream::pending::<Result<AggregatedMessage, ProtocolError>>();
        assert_eq!(None, buffered_close(&mut s).await);
    }

    #[actix::test]
    async fn close_is_answered_with_the_same_code_and_reason() {
        let (addr, handle, _controller) = server("ws-close");

        let answer = tokio::task::spawn_blocking(move || {
            let mut s = raw::connect(addr);
            raw::send(&mut s, 0x8, &raw::close_payload(4000, b"bye"));
            raw::read_close(&mut s)
        })
        .await
        .expect("client");
        handle.stop(false).await;

        assert_eq!(raw::close_payload(4000, b"bye"), answer);
    }

    #[actix::test]
    async fn ping_is_answered_with_a_pong_with_the_same_payload() {
        let (addr, handle, _controller) = server("ws-ping");

        // Empty, short and the longest payload of a control frame (125 bytes).
        let payloads: [&[u8]; 3] = [b"", b"first", &[0x5a; 125]];
        let pongs = tokio::task::spawn_blocking(move || {
            let mut s = raw::connect(addr);
            let mut pongs = Vec::new();
            for payload in payloads {
                raw::send(&mut s, 0x9, payload);
                // Skip other frames: the authentication message and the pings of the driver.
                loop {
                    let (opcode, answer) = raw::read(&mut s);
                    assert_ne!(0x8, opcode, "closed");
                    if opcode == 0xA {
                        pongs.push(answer);
                        break;
                    }
                }
            }
            pongs
        })
        .await
        .expect("client");
        handle.stop(false).await;

        assert_eq!(payloads.map(<[u8]>::to_vec).to_vec(), pongs);
    }

    /// A Remote that ends its side of the connection right after its close frame: the driver
    /// reads the close frame and answers with the same code and reason. If it misses the close
    /// frame, the answer is an empty close frame. The close frame and the end of the connection
    /// are sent before the server reads, so it almost always reads them together. Otherwise the
    /// normal close path gives the same answer.
    #[actix::test]
    async fn close_frame_before_end_of_connection_is_read() {
        let (addr, handle, _controller) = server("ws-close-end");

        let answer = tokio::task::spawn_blocking(move || {
            let close = raw::frame(0x8, &raw::close_payload(4001, b"bye"));
            // The read side stays open for the answer.
            let mut s = raw::connect_with(addr, Some(&close));
            raw::read_close(&mut s)
        })
        .await
        .expect("client");
        handle.stop(false).await;

        assert_eq!(raw::close_payload(4001, b"bye"), answer);
    }

    /// A driver stop closes each connection with the close code 1001. The wait for the
    /// connections ends after each one has told the controller that it left. A connection that
    /// comes after the stop is closed at once.
    #[actix::test]
    async fn driver_stop_closes_connections_with_going_away() {
        use crate::controller::test_util::{SessionCount, settle};
        use crate::server::Shutdown;
        use crate::test_support::{WAIT_LIMIT, until_async};

        assert!(
            Shutdown::default().close_connections(WAIT_LIMIT).await,
            "no connection"
        );

        let shutdown = Shutdown::default();
        let (addr, handle, controller) = server_with("ws-driver-stop", shutdown.clone());
        let mut clients = tokio::task::spawn_blocking(move || {
            let mut clients = [raw::connect(addr), raw::connect(addr)];
            for s in &mut clients {
                // The authentication message.
                assert_eq!(1, raw::read(s).0);
            }
            clients
        })
        .await
        .expect("clients");
        until_async(
            "both sessions",
            async || controller.send(SessionCount).await.expect("send"),
            |count| *count == 2,
        )
        .await;
        assert!(shutdown.close_connections(WAIT_LIMIT).await, "all closed");
        // Each connection sent its disconnect before the wait ended.
        settle(&controller, &[]).await;
        assert_eq!(0, controller.send(SessionCount).await.expect("send"));
        let expected = raw::close_payload(1001, b"driver stops");
        let closes = tokio::task::spawn_blocking(move || {
            let closes = clients.each_mut().map(raw::read_close);
            // After the stop.
            let late = raw::read_close(&mut raw::connect(addr));
            (closes, late)
        })
        .await
        .expect("clients");
        assert_eq!([expected.clone(), expected.clone()], closes.0);
        assert_eq!(expected, closes.1);
        handle.stop(false).await;
    }

    /// After a failed send, the sender is marked closed.
    #[actix::test]
    async fn sender_stops_after_a_failed_send() {
        use super::{IsClosed, WsSender};
        use crate::controller::SendWsMessage;
        use actix::Actor;
        use actix_web::{FromRequest, test::TestRequest, web};

        let (req, mut payload) = TestRequest::default()
            .insert_header(("upgrade", "websocket"))
            .insert_header(("connection", "upgrade"))
            .insert_header(("sec-websocket-version", "13"))
            .insert_header(("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="))
            .to_http_parts();
        let body = web::Payload::from_request(&req, &mut payload)
            .await
            .expect("payload");
        let (response, session, _stream) = actix_ws::handle(&req, body).expect("upgrade");
        // The response holds the receiving end: without it each send fails.
        drop(response);
        let sender = WsSender {
            id: "test".into(),
            session,
            msg_tracing_out: false,
            closed: false,
        }
        .start();
        assert!(!sender.send(IsClosed).await.expect("send"));
        sender
            .send(SendWsMessage::Text("{}".into()))
            .await
            .expect("send");
        assert!(
            sender.send(IsClosed).await.expect("send"),
            "closed after the error"
        );
    }
}
