// Copyright (c) 2022 Unfolded Circle ApS, Markus Zehnder <markus.z@unfoldedcircle.com>
// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The compiled-in driver metadata and the builder of the driver.
//!
//! `ucr-integration` reads the variables of the Integration API itself: the IP address and port
//! to listen on, message tracing, mDNS and the setup timeout. The configuration directory is
//! `ucr_integration::config::config_dir`.

use crate::{APP_VERSION, built_info};
use log::warn;
use std::env::VarError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use ucr_integration::{DriverMetadata, Integration, IntegrationBuilder};

/// Environment variable that turns on press-and-hold for the remote entity: a held button comes
/// as one hold and one release. Off by default: the Remote sends a tap at the press of a physical
/// button, before the hold (remote-ui#127).
pub const ENV_PRESS_AND_HOLD: &str = "UC_PRESS_AND_HOLD";

/// The value of [`ENV_PRESS_AND_HOLD`], set once by [`read_press_and_hold`]. Tests do not set it.
static PRESS_AND_HOLD: AtomicBool = AtomicBool::new(false);

/// Read [`ENV_PRESS_AND_HOLD`] once, at the start of the driver, and return the value: `1` or
/// `true` is on. Each value that [`env_switch`] does not know is off and logs a warning.
pub fn read_press_and_hold() -> bool {
    let value = std::env::var(ENV_PRESS_AND_HOLD);
    let on = env_switch(&value).unwrap_or_else(|| {
        const OFF: &str = "press-and-hold stays off. Use 1 or true";
        match &value {
            Ok(text) => warn!("{ENV_PRESS_AND_HOLD}={text:?} is not known: {OFF}"),
            Err(e) => warn!("{ENV_PRESS_AND_HOLD}: {e}: {OFF}"),
        }
        false
    });
    PRESS_AND_HOLD.store(on, Ordering::Relaxed);
    on
}

/// The remote entities have the press-and-hold feature, see [`read_press_and_hold`].
pub fn press_and_hold() -> bool {
    PRESS_AND_HOLD.load(Ordering::Relaxed)
}

/// `true` for `1` and `true`, `false` for no value, an empty one, `0` and `false`. `None` for
/// another value, also one that is not valid Unicode.
fn env_switch(value: &Result<String, VarError>) -> Option<bool> {
    match value {
        Ok(text) => match text.as_str() {
            "1" | "true" => Some(true),
            "" | "0" | "false" => Some(false),
            _ => None,
        },
        Err(VarError::NotPresent) => Some(false),
        Err(VarError::NotUnicode(_)) => None,
    }
}

/// Compiled-in driver metadata in JSON format.
const DRIVER_METADATA: &str = include_str!("../resources/driver.json");

/// The builder of the driver with the settings that the driver and its tests share.
///
/// The connect wait of the library is off: the actor of a receiver holds a command itself while
/// its connection is made, until 1 s before the deadline of the command.
pub fn builder(metadata: DriverMetadata) -> IntegrationBuilder {
    Integration::builder(metadata).connect_wait(Duration::ZERO)
}

/// The driver metadata from the compiled-in `driver.json`, with the version of this build and the
/// release date of a release build. The library checks both when the driver starts.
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
    fn env_switch_is_on_for_1_and_true_only() {
        for (value, on) in [
            ("", Some(false)),
            ("0", Some(false)),
            ("false", Some(false)),
            ("1", Some(true)),
            ("true", Some(true)),
            // Not known: a warning, and off.
            ("TRUE", None),
            ("yes", None),
            (" 1", None),
        ] {
            assert_eq!(on, env_switch(&Ok(value.into())), "{value:?}");
        }
        assert_eq!(Some(false), env_switch(&Err(VarError::NotPresent)));
        // Not valid Unicode: a warning, and off.
        let not_unicode = VarError::NotUnicode(std::ffi::OsString::new());
        assert_eq!(None, env_switch(&Err(not_unicode)));
        // Tests do not read the variable: the switch is off.
        assert!(!press_and_hold());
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
