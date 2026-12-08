// Copyright (c) 2022 Unfolded Circle ApS, Markus Zehnder <markus.z@unfoldedcircle.com>
// SPDX-License-Identifier: MPL-2.0

//! Handle response messages from the Remote.

use crate::controller::{Controller, R2ResponseMsg};
use crate::errors::ServiceError;
use crate::logging::{RemoteError, RemoteText};
use crate::server::ws::WsConn;
use actix::Addr;
use log::{debug, info, warn};
use serde_json::Value;
use std::str::FromStr;
use std::sync::Arc;
use uc_api::intg::ws::R2Response;
use uc_api::ws::WsMessage;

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
            if let Some(version) = version_data(resp_msg, &response) {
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

/// The version data of the Remote for the log. This is the answer to the `get_version` request
/// of the driver. `None` for another response, or without `msg_data`. The JSON text does not
/// escape all control characters, so it is written through [`RemoteError`].
fn version_data(msg: R2Response, response: &WsMessage) -> Option<RemoteError<'_, Value>> {
    if msg != R2Response::Version {
        return None;
    }
    response.msg_data.as_ref().map(RemoteError)
}

#[cfg(test)]
mod tests {
    use super::version_data;
    use crate::logging::RemoteError;
    use serde_json::json;
    use uc_api::intg::ws::R2Response;
    use uc_api::ws::WsMessage;

    #[test]
    fn only_a_version_response_with_data_gives_a_log_text() {
        let text = |msg, response: &WsMessage| version_data(msg, response).map(|v| v.to_string());
        let data = json!({ "core": "1.2.3\nx\u{2028}" });
        let response = WsMessage::response(1, "version", &data);
        assert_eq!(
            Some(r#"{"core":"1.2.3\nx\u{2028}"}"#),
            text(R2Response::Version, &response).as_deref()
        );
        assert_eq!(None, text(R2Response::RuntimeInfo, &response));
        let no_data = WsMessage {
            msg_data: None,
            ..response
        };
        assert_eq!(None, text(R2Response::Version, &no_data));
    }

    #[test]
    fn the_version_data_is_written_on_one_line() {
        let data = json!({ "core": "1.2.3\nx\u{7f}\u{2028}" });
        assert_eq!(
            r#"{"core":"1.2.3\nx\u{7f}\u{2028}"}"#,
            RemoteError(&data).to_string()
        );
    }
}
