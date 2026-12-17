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
    // The log level page of the setup also offers debug and trace for these targets only. A name
    // matches each target that starts with it, so `denon_marantz` also covers the other crates of
    // the receiver library.
    let log = ucr_integration::logging::init().with_driver_targets([
        env!("CARGO_CRATE_NAME"),
        "denon_marantz",
        "ucr_integration",
    ]);
    // `init` sets the max level of `log` to the start level, before it applies a kept choice of
    // the setup. The driver logs with `log`, so a debug level from the setup would not reach its
    // records. With the max level at trace, the filter of the library decides for each record.
    log::set_max_level(log::LevelFilter::Trace);
    // Catches Ctrl-C and SIGTERM from here on, also while the driver starts. After the logger, so
    // that a failure to listen for a signal is logged.
    let signal = ShutdownSignal::new();
    info!("Starting {} {APP_VERSION}", built_info::PKG_NAME);
    let config_home = ucr_integration::config::config_dir();
    let metadata = configuration::driver_metadata()
        .inspect_err(|e| error!("Cannot read the driver metadata: {e}"))
        .map_err(io::Error::other)?;

    let store = config_store::open_devices(&config_home)
        .await
        .inspect_err(|e| error!("Cannot read the configured receivers: {e}"))
        .map_err(io::Error::other)?;

    let (host, requests) = setup::host::host();
    // The menu of the advanced setup offers the log level.
    let flow = setup::denon_flow(host, Receivers, store.clone())
        .inspect_err(|e| error!("Cannot read the setup texts: {e}"))
        .map_err(io::Error::other)?
        .with_log_level(log);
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
