// Copyright (c) 2022 Unfolded Circle ApS, Markus Zehnder <markus.z@unfoldedcircle.com>
// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Denon and Marantz receiver integration for the Unfolded Circle Remote.
//!
//! `ucr-integration` serves the Integration-API. The receivers are controlled with the
//! `denon-marantz` library.

mod config_store;
mod configuration;
mod device;
mod driver;
mod entities;
mod errors;
mod logging;
mod setup;
mod startup;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod wait_limit_tests;

use crate::driver::manager::{self, Manager};
use crate::setup::network::Receivers;
use log::{error, info};
use startup::{APP_VERSION, built_info};
use std::io;
use ucr_integration::{Integration, ShutdownSignal};

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    // The device actors and the device manager are local tasks.
    tokio::task::LocalSet::new().run_until(run()).await
}

async fn run() -> io::Result<()> {
    let config_home = ucr_integration::config::config_dir();
    let loaded = config_store::load_settings(&config_home);
    let driver_settings = loaded.as_ref().copied().unwrap_or_default();
    logging::init(driver_settings.debug_log);
    // Catches Ctrl-C and SIGTERM from here on, also while the driver starts. After the logger, so
    // that a failure to listen for a signal is logged.
    let signal = ShutdownSignal::new();
    info!("Starting {} {APP_VERSION}", built_info::PKG_NAME);
    if let Err(e) = &loaded {
        error!("{e}. Using the default settings");
    }
    if driver_settings.debug_log && !logging::rust_log_sets_filter() {
        info!("Debug log is on");
    }
    let metadata = configuration::driver_metadata()
        .inspect_err(|e| error!("Cannot read the driver metadata: {e}"))
        .map_err(io::Error::other)?;

    let store = config_store::open_devices(&config_home)
        .await
        .inspect_err(|e| error!("Cannot read the configured receivers: {e}"))
        .map_err(io::Error::other)?;

    let (host, requests) = setup::host::host();
    let flow = setup::denon_flow(host, Receivers, store.clone())
        .inspect_err(|e| error!("Cannot read the setup texts: {e}"))
        .map_err(io::Error::other)?;
    let integration = Integration::builder(metadata)
        .setup(flow)
        .bind()
        .await
        .inspect_err(|e| error!("Cannot start the driver: {e}"))
        .map_err(io::Error::other)?;
    info!("Listening on: {}", integration.local_addr());

    let manager = Manager::new(integration.handle(), store, Box::new(manager::start_denon))
        .await
        .inspect_err(|e| error!("Cannot add the receivers: {e}"))
        .map_err(io::Error::other)?;
    tokio::task::spawn_local(manager.run(requests));

    // Ctrl-C or SIGTERM stops the driver: the library closes each Remote connection with the
    // close code 1001 and waits up to 5 s for them. A second Ctrl-C or SIGTERM ends the process
    // at once. The connections to the receivers are not closed: they end with the process.
    let result = integration
        .run_until(signal)
        .await
        .inspect_err(|e| error!("Server error: {e}"))
        .map_err(io::Error::other);
    info!("Stopped");
    result
}
