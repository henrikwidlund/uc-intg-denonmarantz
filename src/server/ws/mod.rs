// Copyright (c) 2022 Unfolded Circle ApS, Markus Zehnder <markus.z@unfoldedcircle.com>
// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! WebSocket server for the Remote Two integration API.

use crate::configuration::{ENV_API_MSG_TRACING, HeartbeatSettings};
use crate::controller::{Controller, driver_version};
use actix::Addr;
use actix_web::{Error, HttpRequest, HttpResponse, get, web};
use bytestring::ByteString;
use log::debug;
use std::env;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::time::timeout;
use uc_api::intg::IntegrationDriverUpdate;
use uc_api::ws::WsMessage;

mod connection;
mod events;
mod requests;
mod responses;

/// WebSocket connection of one Remote.
struct WsConn {
    /// Unique connection identifier, used for logging and to route messages in the [`Controller`].
    id: Arc<str>,
    /// Time of the last client activity.
    hb: Instant,
    /// [`Controller`] address for sending events and requests.
    controller_addr: Addr<Controller>,
    heartbeat: HeartbeatSettings,
    /// Log every incoming text message. Backup data is not logged.
    msg_tracing_in: bool,
    /// Log every outgoing message. Backup data is not logged.
    msg_tracing_out: bool,
    /// The `authentication` message, sent first.
    authentication: ByteString,
    /// Messages from the Remote that are not a JSON object.
    invalid: connection::InvalidMessages,
}

/// The `authentication` message with the driver version. It is the same for each connection.
#[derive(Clone)]
pub struct Authentication(pub ByteString);

impl Authentication {
    pub fn new(metadata: &IntegrationDriverUpdate) -> Self {
        let msg = WsMessage::response(0, "authentication", driver_version(metadata));
        let text = serde_json::to_string(&msg).unwrap_or_else(|_| {
            r#"{"kind":"resp","req_id":0,"code":200,"msg":"authentication"}"#.into()
        });
        Self(text.into())
    }
}

/// Tells the WebSocket connections that the driver stops.
#[derive(Clone, Default)]
pub struct Shutdown(watch::Sender<bool>);

impl Shutdown {
    /// Close each connection with the close code 1001. Returns `false` if a connection is still
    /// open after `limit`. A connection that comes later is closed at once.
    pub async fn close_connections(&self, limit: Duration) -> bool {
        self.0.send_replace(true);
        // Each connection holds a receiver until it has ended.
        timeout(limit, self.0.closed()).await.is_ok()
    }
}

impl WsConn {
    fn new(
        client_id: String,
        controller_addr: Addr<Controller>,
        heartbeat: HeartbeatSettings,
        authentication: ByteString,
    ) -> Self {
        let msg_tracing = env::var(ENV_API_MSG_TRACING).unwrap_or_default();
        Self {
            authentication,
            invalid: connection::InvalidMessages::new(),
            id: client_id.into(),
            hb: Instant::now(),
            controller_addr,
            heartbeat,
            msg_tracing_in: msg_tracing == "all" || msg_tracing == "in",
            msg_tracing_out: msg_tracing == "all" || msg_tracing == "out",
        }
    }
}

/// Number of the next connection.
static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(1);

/// The id of a new connection: `ip:port#number`. The address is for the log. The number makes
/// the id unique: a Remote can connect again from the same address and port before the driver
/// has ended the old connection.
fn session_id(peer: Option<SocketAddr>) -> String {
    let number = NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed);
    peer.map_or_else(
        // Not a TCP connection, for example in a unit test.
        || format!("local#{number}"),
        |addr| format!("{addr}#{number}"),
    )
}

/// HTTP endpoint for the WebSocket upgrade.
#[get("/")]
pub async fn ws_index(
    request: HttpRequest,
    stream: web::Payload,
    heartbeat: web::Data<HeartbeatSettings>,
    controller: web::Data<Addr<Controller>>,
    authentication: web::Data<Authentication>,
    shutdown: web::Data<Shutdown>,
) -> Result<HttpResponse, Error> {
    let client_id = session_id(request.peer_addr());
    debug!("New WebSocket connection from: {client_id}");

    let (resp, session, msg_stream) = actix_ws::handle(&request, stream)?;

    // Remote messages are small. The default frame size of 64 KiB is enough.
    let stream = msg_stream.aggregate_continuations();

    let conn = WsConn::new(
        client_id,
        controller.get_ref().clone(),
        *heartbeat.get_ref(),
        authentication.0.clone(),
    );

    let stop = shutdown.0.subscribe();
    actix_web::rt::spawn(async move {
        conn.run(session, stream, stop).await;
    });

    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::{Authentication, Shutdown, session_id};
    use serde_json::{Value, json};
    use std::time::Duration;

    #[actix::test]
    async fn close_connections_waits_for_each_connection() {
        let shutdown = Shutdown::default();
        let connection = shutdown.0.subscribe();
        // Own limit: the connection does not end, so the wait must reach its limit.
        let limit = Duration::from_millis(10);
        assert!(!shutdown.close_connections(limit).await, "still open");
        assert!(*connection.borrow(), "told to stop");
        drop(connection);
        assert!(shutdown.close_connections(limit).await, "ended");
    }

    #[test]
    fn two_connections_from_the_same_address_have_different_ids() {
        let peer = Some(([192, 0, 2, 1], 5000).into());
        let (first, second) = (session_id(peer), session_id(peer));
        assert_ne!(first, second);
        for id in [&first, &second] {
            let number = id.strip_prefix("192.0.2.1:5000#").expect("address first");
            assert!(number.parse::<u64>().is_ok(), "{id}");
        }
        assert!(session_id(None).starts_with("local#"));
    }

    #[test]
    fn authentication_has_driver_version() {
        let metadata = serde_json::from_value(json!({ "name": { "en": "Denon/Marantz AVR" } }))
            .expect("metadata");
        let text = Authentication::new(&metadata).0;
        let msg: Value = serde_json::from_str(&text).expect("json");
        assert_eq!("resp", msg["kind"]);
        assert_eq!(0, msg["req_id"]);
        assert_eq!(200, msg["code"]);
        assert_eq!("authentication", msg["msg"]);
        assert_eq!("Denon/Marantz AVR", msg["msg_data"]["name"]);
        assert_eq!(crate::APP_VERSION, msg["msg_data"]["version"]["driver"]);
    }
}
