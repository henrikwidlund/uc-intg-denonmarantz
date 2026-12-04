// Copyright (c) 2022 Unfolded Circle ApS, Markus Zehnder <markus.z@unfoldedcircle.com>
// SPDX-License-Identifier: MPL-2.0

//! Handle response messages from the Remote.

use crate::controller::{Controller, R2ResponseMsg};
use crate::errors::ServiceError;
use crate::logging::{RemoteText, cut};
use crate::server::ws::WsConn;
use actix::Addr;
use log::{debug, info, warn};
use std::str::FromStr;
use std::sync::Arc;
use uc_api::intg::ws::R2Response;
use uc_api::ws::WsMessage;

/// Longest version data of the Remote in the log, in characters.
const VERSION_CHARS: usize = 500;

impl WsConn {
    /// Forward a response message to the controller.
    pub(crate) fn on_response(
        session_id: &Arc<str>,
        response: WsMessage,
        controller_addr: &Addr<Controller>,
    ) -> Result<(), ServiceError> {
        let msg = response
            .msg
            .as_deref()
            .ok_or_else(|| ServiceError::BadRequest("Missing property: msg".into()))?;

        if let Ok(resp_msg) = R2Response::from_str(msg) {
            debug!("[{session_id}] Got response: {msg}");
            if let Some(version) = version_text(resp_msg, &response) {
                info!("[{session_id}] Remote version: {version}");
            }
            controller_addr.do_send(R2ResponseMsg {
                ws_id: session_id.clone(),
                msg: resp_msg,
            });
        } else {
            warn!("[{session_id}] Unknown response: {}", RemoteText(msg));
        }

        Ok(())
    }
}

/// The version data of the Remote for the log, as JSON on one line. This is the answer to the
/// `get_version` request of the driver. `None` for another response, or without `msg_data`. The
/// JSON text form escapes the control characters below U+0020, so a line break in a value does
/// not break the line.
fn version_text(msg: R2Response, response: &WsMessage) -> Option<String> {
    if msg != R2Response::Version {
        return None;
    }
    let mut text = response.msg_data.as_ref()?.to_string();
    text.truncate(cut(&text, VERSION_CHARS).len());
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::{VERSION_CHARS, version_text};
    use serde_json::json;
    use uc_api::intg::ws::R2Response;
    use uc_api::ws::WsMessage;

    #[test]
    fn only_a_version_response_with_data_gives_a_log_text() {
        let data = json!({ "core": "1.2.3\nx" });
        let response = WsMessage::response(1, "version", &data);
        assert_eq!(
            Some(r#"{"core":"1.2.3\nx"}"#),
            version_text(R2Response::Version, &response).as_deref()
        );
        assert_eq!(None, version_text(R2Response::RuntimeInfo, &response));
        let no_data = WsMessage {
            msg_data: None,
            ..response
        };
        assert_eq!(None, version_text(R2Response::Version, &no_data));
    }

    #[test]
    fn a_long_version_text_is_cut() {
        let response = WsMessage::response(1, "version", "x".repeat(VERSION_CHARS + 10));
        let text = version_text(R2Response::Version, &response).expect("text");
        assert_eq!(VERSION_CHARS, text.chars().count());
    }
}
