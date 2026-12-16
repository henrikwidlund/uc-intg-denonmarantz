// Copyright (c) 2022 Unfolded Circle ApS, Markus Zehnder <markus.z@unfoldedcircle.com>
// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Driver settings from environment variables and the compiled-in driver metadata.

use crate::{APP_VERSION, built_info};
use serde::de::value::{self, StrDeserializer};
use std::env;
use std::io;
use std::path::PathBuf;
use std::time::Duration;
use uc_api::intg::IntegrationDriverUpdate;
use ucr_integration::DriverMetadata;

/// Environment variable for the driver setup flow timeout in seconds. `0` disables the timeout.
pub const ENV_SETUP_TIMEOUT: &str = "UC_SETUP_TIMEOUT";
/// Default driver setup flow timeout in seconds.
pub const DEF_SETUP_TIMEOUT_SEC: u64 = 3600;
/// Environment variable for the configuration directory. The Remote sets it.
const ENV_CONFIG_HOME: &str = "UC_CONFIG_HOME";
/// Environment variable for the network interface to listen on.
const ENV_INTERFACE: &str = "UC_INTEGRATION_INTERFACE";
/// Environment variable for the HTTP port to listen on.
const ENV_HTTP_PORT: &str = "UC_INTEGRATION_HTTP_PORT";
/// Environment variable to disable mDNS service publishing. Not needed on the Remote.
pub const ENV_DISABLE_MDNS_PUBLISH: &str = "UC_DISABLE_MDNS_PUBLISH";
/// Environment variable for Integration-API message tracing: `all`, `in` or `out`.
///
/// **Attention:** only for debugging. Messages can contain personal data. Backup data is not
/// logged.
pub const ENV_API_MSG_TRACING: &str = "UC_API_MSG_TRACING";

const DEF_INTERFACE: &str = "0.0.0.0";
const DEF_HTTP_PORT: u16 = 9090;

/// Compiled-in driver metadata in JSON format.
const DRIVER_METADATA: &str = include_str!("../resources/driver.json");

/// Driver settings.
#[derive(Debug, Clone)]
pub struct Settings {
    /// Interface address to listen on.
    pub interface: String,
    /// HTTP port for the WebSocket server.
    pub http_port: u16,
    /// Directory for the configuration files.
    pub config_home: PathBuf,
    /// WebSocket heartbeat settings.
    pub heartbeat: HeartbeatSettings,
}

/// WebSocket heartbeat settings for sending ping frames.
#[derive(Debug, Clone, Copy)]
pub struct HeartbeatSettings {
    /// How often ping frames are sent.
    pub interval: Duration,
    /// Time without client activity before the connection is closed.
    pub timeout: Duration,
}

impl Default for HeartbeatSettings {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(20),
            timeout: Duration::from_secs(40),
        }
    }
}

impl Settings {
    /// Read the settings from the environment.
    pub fn from_env() -> Self {
        let (http_port, _) = parse_http_port(env::var(ENV_HTTP_PORT).ok());
        Self {
            interface: env::var(ENV_INTERFACE).unwrap_or_else(|_| DEF_INTERFACE.into()),
            http_port,
            config_home: env::var_os(ENV_CONFIG_HOME)
                .map_or_else(|| PathBuf::from("."), PathBuf::from),
            heartbeat: HeartbeatSettings::default(),
        }
    }
}

/// The value of `UC_INTEGRATION_HTTP_PORT` if it is not a port: the default port is used then.
/// `None` also for a value that is empty or only white space. The logger starts after the
/// settings are read, so the caller logs it.
pub fn bad_http_port() -> Option<String> {
    parse_http_port(env::var(ENV_HTTP_PORT).ok()).1
}

/// The HTTP port of `value`, or the default port with the text of a value that is not a port.
/// A value that is empty or only white space counts as not set.
fn parse_http_port(value: Option<String>) -> (u16, Option<String>) {
    let Some(text) = value else {
        return (DEF_HTTP_PORT, None);
    };
    let port = text.trim();
    if port.is_empty() {
        return (DEF_HTTP_PORT, None);
    }
    port.parse()
        .map_or((DEF_HTTP_PORT, Some(text)), |port| (port, None))
}

/// Get the driver metadata from the compiled-in `driver.json`.
pub fn get_driver_metadata() -> Result<IntegrationDriverUpdate, io::Error> {
    let mut driver: IntegrationDriverUpdate =
        serde_json::from_str(DRIVER_METADATA).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Invalid driver.json: {e}"),
            )
        })?;

    driver.token = None;
    driver.version = Some(APP_VERSION.to_string());
    // Set by the release build.
    if let Some(date) = built_info::RELEASE_DATE {
        // Parsed by the date type of `uc_api`, so the driver does not name it.
        let date = serde::Deserialize::deserialize(StrDeserializer::<value::Error>::new(date))
            .map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Invalid UC_RELEASE_DATE {date}: {e}"),
                )
            })?;
        driver.release_date = Some(date);
    }

    Ok(driver)
}

/// The driver metadata for `ucr-integration`, from the compiled-in `driver.json`, with the version
/// of this build and the release date of a release build. The library checks both when the driver
/// starts.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "only the tests use it until main.rs runs on ucr-integration"
    )
)]
pub fn driver_metadata() -> Result<DriverMetadata, ucr_integration::Error> {
    let metadata = DriverMetadata::from_json(DRIVER_METADATA)?.with_version(APP_VERSION);
    // Set by the release build.
    Ok(match built_info::RELEASE_DATE {
        Some(date) => metadata.with_release_date(date),
        None => metadata,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_that_is_no_port_gives_the_default_port_and_the_value() {
        assert_eq!((DEF_HTTP_PORT, None), parse_http_port(None));
        assert_eq!((8000, None), parse_http_port(Some(" 8000 ".into())));
        assert_eq!(
            (DEF_HTTP_PORT, Some("70000".into())),
            parse_http_port(Some("70000".into()))
        );
        assert_eq!(
            (DEF_HTTP_PORT, Some("abc".into())),
            parse_http_port(Some("abc".into()))
        );
        // Empty or only white space counts as not set.
        assert_eq!((DEF_HTTP_PORT, None), parse_http_port(Some(String::new())));
        assert_eq!((DEF_HTTP_PORT, None), parse_http_port(Some(" \t".into())));
    }

    #[test]
    fn driver_metadata_is_valid() {
        let driver = get_driver_metadata().expect("valid driver.json");
        assert_eq!(Some("denonavr_rs"), driver.driver_id.as_deref());
        assert!(driver.name.is_some_and(|name| name.contains_key("en")));
        assert!(driver.setup_data_schema.is_some());
        if let Some(date) = built_info::RELEASE_DATE {
            let set = driver.release_date.map(|d| d.to_string());
            assert_eq!(Some(date), set.as_deref());
        }
    }

    #[test]
    fn library_driver_metadata_is_valid() {
        let driver = driver_metadata().expect("valid driver.json");
        assert_eq!("denonavr_rs", driver.driver_id());
        assert_eq!(APP_VERSION, driver.version());
        // A release build sets the date of `UC_RELEASE_DATE`.
        if let Some(date) = built_info::RELEASE_DATE {
            let driver = serde_json::to_value(&driver).expect("json");
            assert_eq!(date, driver["release_date"]);
        }
    }
}
