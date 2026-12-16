// Copyright (c) 2022 Unfolded Circle ApS, Markus Zehnder <markus.z@unfoldedcircle.com>
// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Service error with conversions from common errors.

use crate::device::DeviceStopped;
use crate::logging::{RemoteError, error_text};
use actix::MailboxError;
use log::error;
use std::io::ErrorKind;
use ucr_integration::entity::CommandError;

/// Errors returned to the Remote as WebSocket error responses.
///
/// The `Display` text is safe for a log line: each variant writes its text through
/// [`RemoteError`], which cuts it and escapes control characters. A new variant with a text must
/// do the same. The `Debug` text and the inner text are raw.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(test, derive(strum::EnumIter))]
pub enum ServiceError {
    #[error("Internal server error: {}", RemoteError(.0))]
    InternalServerError(String),
    #[error("Serialization error: {}", RemoteError(.0))]
    SerializationError(String),
    #[error("Bad request: {}", RemoteError(.0))]
    BadRequest(String),
    #[error("Not found: {}", RemoteError(.0))]
    NotFound(String),
    /// Nothing was sent: there is no receiver, or its connection is not open. A single entity
    /// command (not a remote run with more than one step) that gets it on the first try can be sent
    /// once more, see `actor::send_again`.
    #[error("Receiver is not connected")]
    NotConnected,
    #[error("Service unavailable: {}", RemoteError(.0))]
    ServiceUnavailable(String),
    #[error("Timeout")]
    Timeout,
    #[error("Not supported: {}", RemoteError(.0))]
    NotSupported(String),
    /// The state of the receiver does not allow the command, for example a Dirac filter blocks the
    /// tone control. Also an option that is not in the list, a select with no option to step to,
    /// and a command name without a receiver command. The text says why. For the receiver, nothing
    /// was sent. HEOS can have got the command and refused it.
    #[error("Not possible now: {}", RemoteError(.0))]
    Blocked(String),
}

impl From<std::io::Error> for ServiceError {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            ErrorKind::NotFound => Self::NotFound(error.to_string()),
            ErrorKind::AlreadyExists | ErrorKind::InvalidInput | ErrorKind::InvalidData => {
                Self::BadRequest(error.to_string())
            }
            ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::NotConnected
            | ErrorKind::AddrInUse
            | ErrorKind::AddrNotAvailable => Self::ServiceUnavailable(error.to_string()),
            ErrorKind::TimedOut => Self::Timeout,
            _ => {
                error!("Internal error: {error:?}");
                Self::InternalServerError(error.to_string())
            }
        }
    }
}

/// For a message to a receiver actor, see [`DeviceStopped`].
impl From<MailboxError> for ServiceError {
    fn from(e: MailboxError) -> Self {
        match e {
            MailboxError::Closed => Self::InternalServerError("Internal message error".into()),
            MailboxError::Timeout => Self::Timeout,
        }
    }
}

impl ServiceError {
    /// True if the request or the receiver state does not allow it. This is not a fault of the
    /// driver, so it is logged at info.
    pub const fn is_refusal(&self) -> bool {
        // No `_` arm: a new variant must be added to one of the two arms.
        match self {
            Self::NotSupported(_) | Self::BadRequest(_) | Self::NotFound(_) | Self::Blocked(_) => {
                true
            }
            Self::InternalServerError(_)
            | Self::SerializationError(_)
            | Self::NotConnected
            | Self::ServiceUnavailable(_)
            | Self::Timeout => false,
        }
    }

    /// True if the command was not done and the user can send it again: it is `Blocked`
    /// (see the variant), the receiver is not connected, it is `ServiceUnavailable`, or the time
    /// was over. The Remote shows an error for each answer that is not OK, and the user must close
    /// it. So the answer to such a command is OK, and the log says why it was not done. After
    /// `Timeout` the command can still run.
    pub const fn answers_ok(&self) -> bool {
        // No `_` arm: a new variant must be added to one of the two arms.
        match self {
            Self::Blocked(_) | Self::NotConnected | Self::ServiceUnavailable(_) | Self::Timeout => {
                true
            }
            Self::NotSupported(_)
            | Self::BadRequest(_)
            | Self::NotFound(_)
            | Self::InternalServerError(_)
            | Self::SerializationError(_) => false,
        }
    }
}

/// The answer to the Remote from a command handler of `ucr-integration`. Each text goes through
/// [`error_text`], so it is short and on one line. [`ServiceError::NotSupported`] is 501, as the
/// library answers an unknown command. [`ServiceError::Blocked`] is 409: the handlers answer it
/// OK (see [`ServiceError::answers_ok`]), so it does not reach the Remote.
impl From<ServiceError> for CommandError {
    fn from(e: ServiceError) -> Self {
        // No `_` arm: a new variant must be added here.
        match e {
            ServiceError::InternalServerError(text) => Self::Failed(error_text(text)),
            ServiceError::SerializationError(text) | ServiceError::BadRequest(text) => {
                Self::BadRequest(error_text(text))
            }
            ServiceError::NotFound(text) => Self::NotFound(error_text(text)),
            ServiceError::NotConnected => Self::ServiceUnavailable(e.to_string()),
            ServiceError::ServiceUnavailable(text) => Self::ServiceUnavailable(error_text(text)),
            ServiceError::Timeout => Self::Timeout,
            ServiceError::NotSupported(text) => Self::NotImplemented(error_text(text)),
            ServiceError::Blocked(text) => Self::Conflict(error_text(text)),
        }
    }
}

/// A command that the library refused when it read it: mostly a bad parameter (400) or an unknown
/// command (501).
impl From<CommandError> for ServiceError {
    fn from(e: CommandError) -> Self {
        match e {
            CommandError::BadRequest(text) => Self::BadRequest(text),
            CommandError::NotFound(text) => Self::NotFound(text),
            CommandError::Timeout => Self::Timeout,
            CommandError::Conflict(text) => Self::Blocked(text),
            CommandError::NotImplemented(text) => Self::NotSupported(text),
            CommandError::ServiceUnavailable(text) => Self::ServiceUnavailable(text),
            CommandError::Failed(text) => Self::InternalServerError(text),
            e => Self::InternalServerError(e.to_string()),
        }
    }
}

/// Error for a message to a receiver actor that was not handled.
impl From<DeviceStopped> for ServiceError {
    fn from(_: DeviceStopped) -> Self {
        // The receiver actor was stopped, for example because the receiver was removed.
        Self::NotFound("The receiver is not configured".into())
    }
}

impl From<serde_json::Error> for ServiceError {
    fn from(e: serde_json::Error) -> Self {
        // The text can hold text from the Remote.
        Self::SerializationError(RemoteError(&e).to_string())
    }
}

impl From<denon_marantz::Error> for ServiceError {
    fn from(e: denon_marantz::Error) -> Self {
        if e.is_invalid_config() {
            // The driver built a config that the library refuses: a fault of the driver.
            Self::InternalServerError(e.to_string())
        } else if e.is_not_connected() {
            Self::NotConnected
        } else if e.is_not_sent() {
            // The connection could not be opened, also after the tries of the library.
            Self::ServiceUnavailable(e.to_string())
        } else if e.is_timeout() {
            Self::Timeout
        } else if e.is_invalid_input() {
            Self::BadRequest(e.to_string())
        } else if matches!(e, denon_marantz::Error::QueryNeedsTelnet) {
            // A query needs telnet. Telnet can be down for a short time: this is not a missing
            // feature.
            Self::ServiceUnavailable("This needs a Telnet connection".into())
        } else if e.is_blocked() || e.is_state_unknown() || e.is_not_possible() {
            Self::Blocked(e.to_string())
        } else if e.is_unsupported() {
            Self::NotSupported(e.to_string())
        } else {
            // Network errors and the rest. Also a failed HEOS command inside `Error::Heos`: the
            // library wraps only errors of the HEOS connect, so the connection is not open.
            Self::ServiceUnavailable(e.to_string())
        }
    }
}

impl From<denon_marantz::heos::Error> for ServiceError {
    fn from(e: denon_marantz::heos::Error) -> Self {
        use denon_marantz::heos::Error;
        match e {
            Error::Timeout { .. } => Self::Timeout,
            Error::InvalidCommand(_) => Self::BadRequest(e.to_string()),
            // The driver built a config that the library refuses: a fault of the driver.
            Error::InvalidConfig(_) => Self::InternalServerError(e.to_string()),
            // For example an item that cannot pause. The device gives the reason. A busy answer
            // is also `Failed`. `heos::Link` handles it and does not pass it on.
            Error::Failed { .. } => Self::Blocked(e.to_string()),
            // Nothing was sent: the item does not allow it, or the state is not read yet.
            _ if e.is_not_possible() || e.is_state_unknown() => Self::Blocked(e.to_string()),
            // The rest, for example network errors. Also `Disconnected`: the connection ended
            // after the command was written, so the device may have done it. `NotConnected`
            // means that nothing was sent: it gets the same answer.
            _ => Self::ServiceUnavailable(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logging::{ERROR_TEXT_CHARS, breaks_line};
    use denon_marantz::Error;
    use std::time::Duration;

    #[test]
    fn a_refused_config_is_a_driver_fault() {
        let avr = ServiceError::from(Error::InvalidConfig(
            denon_marantz::ConfigRule::TelnetZeroTime,
        ));
        assert!(
            matches!(avr, ServiceError::InternalServerError(_)),
            "{avr:?}"
        );
        assert!(!avr.is_refusal());
        // A bad HEOS config, as the receiver connect returns it.
        let heos_in_avr = ServiceError::from(Error::InvalidConfig(
            denon_marantz::ConfigRule::Heos(denon_marantz::heos::ConfigRule::ZeroTime),
        ));
        assert!(
            matches!(heos_in_avr, ServiceError::InternalServerError(_)),
            "{heos_in_avr:?}"
        );
        let heos = ServiceError::from(denon_marantz::heos::Error::InvalidConfig(
            denon_marantz::heos::ConfigRule::ZeroTime,
        ));
        assert!(
            matches!(heos, ServiceError::InternalServerError(_)),
            "{heos:?}"
        );
        assert!(!heos.is_refusal());
        // A bad HEOS config inside a receiver error.
        let wrapped = ServiceError::from(Error::Heos(denon_marantz::heos::Error::InvalidConfig(
            denon_marantz::heos::ConfigRule::ZeroTime,
        )));
        assert!(
            matches!(wrapped, ServiceError::InternalServerError(_)),
            "{wrapped:?}"
        );
        assert!(!wrapped.is_refusal());
    }

    #[test]
    fn a_query_over_http_is_not_a_missing_feature() {
        let e = ServiceError::from(Error::QueryNeedsTelnet);
        assert!(matches!(e, ServiceError::ServiceUnavailable(_)), "{e:?}");
    }

    #[test]
    fn a_value_that_is_not_known_or_not_possible_is_blocked() {
        use denon_marantz::heos::Error as HeosError;
        let errors = [
            ServiceError::from(Error::PresetFormUnknown),
            ServiceError::from(Error::ToggleStateUnknown(denon_marantz::Toggle::GraphicEq)),
            ServiceError::from(HeosError::NotPossible {
                command: "player/play_next",
            }),
            ServiceError::from(HeosError::StateUnknown {
                command: "player/set_play_mode",
            }),
        ];
        for e in errors {
            assert!(matches!(e, ServiceError::Blocked(_)), "{e:?}");
        }
    }

    #[test]
    fn a_refusal_of_the_state_is_blocked_with_the_reason() {
        let e = ServiceError::from(Error::DynamicEqOff);
        assert!(
            matches!(&e, ServiceError::Blocked(text) if text.contains("Dynamic EQ")),
            "{e:?}"
        );
    }

    #[test]
    fn refusals_are_not_driver_faults() {
        let text = || String::from("x");
        for e in [
            ServiceError::NotSupported(text()),
            ServiceError::BadRequest(text()),
            ServiceError::NotFound(text()),
            ServiceError::Blocked(text()),
        ] {
            assert!(e.is_refusal(), "{e:?}");
        }
        for e in [
            ServiceError::InternalServerError(text()),
            ServiceError::SerializationError(text()),
            ServiceError::NotConnected,
            ServiceError::ServiceUnavailable(text()),
            ServiceError::Timeout,
        ] {
            assert!(!e.is_refusal(), "{e:?}");
        }
    }

    #[test]
    fn a_stopped_receiver_is_not_found() {
        assert_eq!(
            ServiceError::NotFound("The receiver is not configured".into()),
            ServiceError::from(DeviceStopped)
        );
    }

    #[test]
    fn a_stopped_controller_is_an_internal_error() {
        assert!(matches!(
            ServiceError::from(MailboxError::Closed),
            ServiceError::InternalServerError(_)
        ));
        assert_eq!(
            ServiceError::Timeout,
            ServiceError::from(MailboxError::Timeout)
        );
    }

    fn network(kind: ErrorKind, sent: bool) -> Error {
        Error::Network {
            request: "GET http://receiver/".into(),
            source: Box::new(std::io::Error::from(kind)),
            sent,
        }
    }

    #[test]
    fn a_failed_connect_is_unavailable() {
        for kind in [ErrorKind::NetworkUnreachable, ErrorKind::ConnectionRefused] {
            let e = ServiceError::from(network(kind, false));
            assert!(matches!(e, ServiceError::ServiceUnavailable(_)), "{e:?}");
        }
        let connect = Error::Timeout {
            request: "GET http://receiver/".into(),
            limit: crate::device::discovery::CONNECT_TIMEOUT,
            sent: false,
        };
        assert!(matches!(
            ServiceError::from(connect),
            ServiceError::ServiceUnavailable(_)
        ));
    }

    #[test]
    fn a_request_that_can_have_arrived_keeps_its_class() {
        let e = ServiceError::from(network(ErrorKind::ConnectionReset, true));
        assert!(matches!(e, ServiceError::ServiceUnavailable(_)), "{e:?}");
        let answer = Error::Timeout {
            request: "GET http://receiver/".into(),
            limit: Duration::from_secs(15),
            sent: true,
        };
        assert_eq!(ServiceError::Timeout, ServiceError::from(answer));
    }

    #[test]
    fn other_errors_keep_their_class() {
        assert_eq!(
            ServiceError::NotConnected,
            ServiceError::from(Error::NotConnected)
        );
    }

    #[test]
    fn a_failed_heos_command_is_blocked_also_from_a_busy_device() {
        use denon_marantz::heos::Error as HeosError;
        use denon_marantz::heos::proto::{ErrorCode, Failure};
        let failed = |code| HeosError::Failed {
            command: "player/play_next",
            failure: Failure {
                code: Some(code),
                text: "".into(),
                system_code: None,
            },
        };
        for code in [
            ErrorCode::ProcessingPreviousCommand,
            ErrorCode::TooManyCommands,
            // The state of the device does not allow the command.
            ErrorCode::ResourceNotAvailable,
        ] {
            let e = ServiceError::from(failed(code));
            assert!(matches!(e, ServiceError::Blocked(_)), "{e:?}");
            assert!(e.is_refusal());
        }
    }

    #[test]
    fn a_closed_heos_connection_is_unavailable_and_not_sent_again() {
        let e = ServiceError::from(denon_marantz::heos::Error::NotConnected);
        assert!(matches!(e, ServiceError::ServiceUnavailable(_)), "{e:?}");
    }

    /// Each error of the library keeps its kind. `Conflict` is `Blocked`, as the other way.
    #[test]
    fn library_errors_keep_their_kind() {
        let text = || "x".to_owned();
        for (from, to) in [
            (
                CommandError::BadRequest(text()),
                ServiceError::BadRequest(text()),
            ),
            (
                CommandError::NotFound(text()),
                ServiceError::NotFound(text()),
            ),
            (CommandError::Timeout, ServiceError::Timeout),
            (
                CommandError::Conflict(text()),
                ServiceError::Blocked(text()),
            ),
            (
                CommandError::NotImplemented(text()),
                ServiceError::NotSupported(text()),
            ),
            (
                CommandError::ServiceUnavailable(text()),
                ServiceError::ServiceUnavailable(text()),
            ),
            (
                CommandError::Failed(text()),
                ServiceError::InternalServerError(text()),
            ),
        ] {
            assert_eq!(to, ServiceError::from(from));
        }
    }

    /// Each error keeps its kind and its text, short and on one line.
    #[test]
    fn command_errors_keep_their_kind_and_a_short_text() {
        use strum::IntoEnumIterator;
        let long = format!("a\nb{}", "x".repeat(400));
        let cut = error_text(long.clone());
        assert!(cut.len() < long.len() && !cut.contains('\n'), "{cut}");
        for e in ServiceError::iter() {
            // No `_` arm: a new variant must be added here.
            let (e, expected) = match e {
                ServiceError::InternalServerError(_) => (
                    ServiceError::InternalServerError(long.clone()),
                    CommandError::Failed(cut.clone()),
                ),
                ServiceError::SerializationError(_) => (
                    ServiceError::SerializationError(long.clone()),
                    CommandError::BadRequest(cut.clone()),
                ),
                ServiceError::BadRequest(_) => (
                    ServiceError::BadRequest(long.clone()),
                    CommandError::BadRequest(cut.clone()),
                ),
                ServiceError::NotFound(_) => (
                    ServiceError::NotFound(long.clone()),
                    CommandError::NotFound(cut.clone()),
                ),
                ServiceError::NotConnected => (
                    ServiceError::NotConnected,
                    CommandError::ServiceUnavailable("Receiver is not connected".into()),
                ),
                ServiceError::ServiceUnavailable(_) => (
                    ServiceError::ServiceUnavailable(long.clone()),
                    CommandError::ServiceUnavailable(cut.clone()),
                ),
                ServiceError::Timeout => (ServiceError::Timeout, CommandError::Timeout),
                ServiceError::NotSupported(_) => (
                    ServiceError::NotSupported(long.clone()),
                    CommandError::NotImplemented(cut.clone()),
                ),
                ServiceError::Blocked(_) => (
                    ServiceError::Blocked(long.clone()),
                    CommandError::Conflict(cut.clone()),
                ),
            };
            assert_eq!(expected, CommandError::from(e));
        }
    }

    #[test]
    fn the_display_text_is_short_and_on_one_line() {
        use strum::IntoEnumIterator;
        type Variant = fn(String) -> ServiceError;
        // For a variant with a text: the text before it, and the variant. No `_` arm: a new
        // variant must be added here.
        let with_text = |e: ServiceError| -> Option<(&str, Variant)> {
            match e {
                ServiceError::InternalServerError(_) => {
                    Some(("Internal server error: ", ServiceError::InternalServerError))
                }
                ServiceError::SerializationError(_) => {
                    Some(("Serialization error: ", ServiceError::SerializationError))
                }
                ServiceError::BadRequest(_) => Some(("Bad request: ", ServiceError::BadRequest)),
                ServiceError::NotFound(_) => Some(("Not found: ", ServiceError::NotFound)),
                ServiceError::ServiceUnavailable(_) => {
                    Some(("Service unavailable: ", ServiceError::ServiceUnavailable))
                }
                ServiceError::NotSupported(_) => {
                    Some(("Not supported: ", ServiceError::NotSupported))
                }
                ServiceError::Blocked(_) => Some(("Not possible now: ", ServiceError::Blocked)),
                ServiceError::NotConnected | ServiceError::Timeout => None,
            }
        };
        // `iter` gives each variant once.
        let variants: Vec<(&str, Variant)> = ServiceError::iter().filter_map(with_text).collect();
        assert_eq!(7, variants.len());
        let long = format!("a\nb\r\u{2028}{}", "x".repeat(60_000));
        // The first characters of `long` up to the limit, with three escapes, and `...`.
        let short = format!(r"a\nb\r\u{{2028}}{}...", "x".repeat(ERROR_TEXT_CHARS - 5));
        for (start, variant) in variants {
            let text = variant(long.clone()).to_string();
            assert_eq!(format!("{start}{short}"), text);
            assert!(!text.contains(breaks_line), "{text}");
            // A short text without control characters is written as it is.
            assert_eq!(format!("{start}a b"), variant("a b".into()).to_string());
        }
    }
}
