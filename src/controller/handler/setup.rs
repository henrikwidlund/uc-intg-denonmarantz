// Copyright (c) 2023 Unfolded Circle ApS, Markus Zehnder <markus.z@unfoldedcircle.com>
// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Driver setup flow: discovery, options and reconfiguration.

use crate::config_store::{
    DeviceConfig, DriverSettings, ProbeResult, SaveWait, VolumeStep, backup_json, is_ip,
    parse_backup,
};
use crate::controller::devices::{ConnectTrigger, sorted_configs};
use crate::controller::handler::AbortDriverSetup;
use crate::controller::{Controller, operation_mode};
use crate::device::{DeviceMsg, DeviceStopped, ProbeAnswer, ProbeNow, discovery};
use crate::errors::ServiceError;
use crate::logging;
use crate::setup::network::{
    ENTERED_TIMEOUT, Entered, Found, Network, Receivers, StoredIds, resolve_within,
};
use crate::setup::pages::{
    MAX_SIGNAL_POLL_SECS, Options, PROBE_AGAIN_NOTE, PROBE_NOTE, VOLUME_STEP_HALF, VOLUME_STEP_ONE,
    probe_time,
};
use crate::setup::parse_address;
use actix::{ActorFutureExt, AsyncContext, Context, Handler, Message, WrapFuture};
use denon_marantz::Error as AvrError;
use log::{debug, info, warn};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;
use uc_api::intg::{DriverSetupChange, IntegrationSetup, SetupDriver};
use uc_api::model::intg::{IntegrationSetupError, IntegrationSetupState, SetupChangeEventType};
use uc_api::ws::{EventCategory, WsMessage};
use ucr_integration::setup::InputValues;

/// Time between the acknowledgment of a setup request and the next setup event, for the web
/// configurator. The order does not depend on it: the acknowledgment goes first through the same
/// queue.
const ACK_DELAY: Duration = Duration::from_millis(100);

/// Start the setup flow.
#[derive(Debug, Message)]
#[rtype(result = "Result<(), ServiceError>")]
pub struct SetupDriverMsg {
    pub ws_id: String,
    pub data: SetupDriver,
    /// Request id and response message. The handler sends the acknowledgment. `None`: no
    /// acknowledgment.
    pub ack: Option<(u32, &'static str)>,
}

/// User input of a setup page.
#[derive(Debug, Message)]
#[rtype(result = "Result<(), ServiceError>")]
pub struct SetDriverUserDataMsg {
    pub ws_id: String,
    pub data: IntegrationSetup,
    /// Request id and response message. The handler sends the acknowledgment. `None`: no
    /// acknowledgment.
    pub ack: Option<(u32, &'static str)>,
}

/// The option fields of a page, with the labels of the Python integration. `note` is the text of
/// the last field.
fn option_fields(o: Options, note: &'static str) -> Vec<Value> {
    let mut fields = vec![
        json!({
            "id": "show_all_inputs",
            "label": { "en": "Show all sources" },
            "field": { "checkbox": { "value": o.show_all_inputs } }
        }),
        json!({
            "id": "manufacturer",
            "label": { "en": "Select manufacturer" },
            "field": { "dropdown": {
                "value": if o.is_denon { "denon" } else { "marantz" },
                "items": [
                    { "id": "denon", "label": { "en": "Denon" } },
                    { "id": "marantz", "label": { "en": "Marantz" } }
                ]
            } }
        }),
        json!({
            "id": "connection_mode",
            "label": { "en": "Connection mode" },
            "field": { "dropdown": {
                "value": if o.use_telnet { "use_telnet" } else { "use_http" },
                "items": [
                    { "id": "use_telnet", "label": { "en": "Use Telnet connection" } },
                    { "id": "use_http", "label": { "en": "Use HTTP connection" } }
                ]
            } }
        }),
        json!({
            "id": "is_dirac_supported",
            "label": { "en": "Device supports Dirac" },
            "field": { "dropdown": {
                "value": if o.is_dirac_supported { "True" } else { "False" },
                "items": [
                    { "id": "True", "label": { "en": "Yes" } },
                    { "id": "False", "label": { "en": "No" } }
                ]
            } }
        }),
        json!({
            "id": "has_tuner",
            "label": { "en": if o.tuner_unknown {
                "Receiver has an AM/FM tuner (the driver was unable to determine this capability)"
            } else {
                "Receiver has an AM/FM tuner"
            } },
            "field": { "dropdown": {
                "value": if o.has_tuner { "True" } else { "False" },
                "items": [
                    { "id": "True", "label": { "en": "Yes" } },
                    { "id": "False", "label": { "en": "No" } }
                ]
            } }
        }),
        json!({
            "id": "volume_step",
            "label": { "en": "Volume step of the volume up and down commands" },
            "field": { "dropdown": {
                "value": match o.volume_step {
                    VolumeStep::Half => VOLUME_STEP_HALF,
                    VolumeStep::One => VOLUME_STEP_ONE,
                },
                "items": [
                    { "id": VOLUME_STEP_HALF, "label": { "en": "0.5 dB" } },
                    { "id": VOLUME_STEP_ONE, "label": { "en": "1 dB" } }
                ]
            } }
        }),
        json!({
            "id": "info",
            "label": { "en": "Please note:" },
            "field": { "label": { "value": { "en": note } } }
        }),
    ];
    // Without the check of the library, the field would apply only to the reads over HTTP.
    if o.signal_check {
        let signal = json!({
            "id": "signal_poll_secs",
            "label": { "en": "Check the signal info every N seconds (0: off, else 3 or more). Over HTTP (without Telnet or while it is down): rounded up to steps of 10 s; without Telnet 0 reads only the main signal values, not the signal web pages" },
            "field": { "number": {
                "value": o.signal_poll_secs, "min": 0, "max": MAX_SIGNAL_POLL_SECS,
                "steps": 1, "decimals": 0, "unit": { "en": "s" }
            } }
        });
        // Before the note.
        fields.insert(fields.len() - 1, signal);
    }
    fields
}

/// Page the setup flow waits for.
pub enum SetupState {
    /// Optional IP address for the discovery.
    Discover,
    /// First setup: restore a backup or continue with the discovery.
    RestoreChoice,
    /// Backup text of the devices. The page is only read by the user.
    Backup,
    /// Backup text to restore.
    Restore,
    /// Reconfigure: device and action.
    ConfigMode,
    /// List of found devices. With one device, also the options for it.
    ChooseDevice { found: Vec<Found> },
    /// Options for the chosen new device, after a choice from more than one device.
    DeviceOptions { found: Found },
    /// Options of a configured device. `shown` is the configuration that the page shows: the
    /// stored one with the values that the receiver gave.
    Configure {
        key: String,
        shown: Box<DeviceConfig>,
    },
    /// The main zone was off at the probe of the receiver: turn it on, or skip the probe.
    TurnOn { probed: Probed },
}

/// A change of the setup that waits for the probe of the receiver.
pub enum Probed {
    /// See [`DeviceChange::Add`].
    Add {
        cfg: Box<DeviceConfig>,
        update: bool,
    },
    /// See [`DeviceChange::Configure`].
    Configure {
        key: String,
        address: Option<Entered>,
        options: Options,
    },
}

/// Error of the input of a setup page.
enum InputError {
    /// Invalid input. The page is shown again with the message.
    Invalid(Box<SetupState>, String),
    /// The setup flow ends with this error.
    Failed(IntegrationSetupError),
}

/// Checked action of the configuration mode page.
enum ConfigAction {
    Settings,
    Add,
    /// Remove the device with this key.
    Remove(String),
    /// Show the options of this device.
    Configure(Box<DeviceConfig>),
    /// Show this backup text.
    Backup(String),
    Restore,
    Reset,
}

/// A change of the configured devices. The setup writes it to `config.json` first, then
/// changes the memory.
enum DeviceChange {
    /// Replace all devices.
    Restore(Vec<DeviceConfig>),
    /// Remove the device with this key.
    Remove(String),
    /// Set the options of the device with this key. `None` keeps the address and the host name.
    /// A `probe` from the own connection of the setup goes to the device actor, see
    /// [`DeviceMsg::StoreProbe`].
    Configure {
        key: String,
        address: Option<Entered>,
        options: Options,
        probe: Option<ProbeResult>,
    },
    /// Add a receiver. `update`: the receiver was configured when the setup read it.
    /// `replace`: remove all other devices. A `probe` from the own connection of the setup goes to
    /// the device actor after the change, also to a new one, see [`DeviceMsg::StoreProbe`].
    Add {
        cfg: Box<DeviceConfig>,
        update: bool,
        replace: bool,
        probe: Option<ProbeResult>,
    },
}

/// Set the options of a setup page. `None` keeps the address and the host name.
fn set_options(cfg: &mut DeviceConfig, address: Option<&Entered>, options: Options) {
    cfg.show_all_inputs = options.show_all_inputs;
    cfg.is_denon = options.is_denon;
    cfg.use_telnet = options.use_telnet;
    cfg.is_dirac_supported = Some(options.is_dirac_supported);
    cfg.tuner = Some(options.has_tuner);
    cfg.signal_poll_secs = Some(options.signal_poll_secs);
    cfg.volume_step = options.volume_step;
    if let Some(entered) = address {
        entered.address.clone_into(&mut cfg.address);
        cfg.host.clone_from(&entered.host);
    }
}

/// Copy from the configured device `old` the fields that the setup does not read from the
/// receiver: the id and its kind, the names and the form of the tuner presets that the receiver
/// reported, the names of the network favorites, a newer probe result and a higher reported quick
/// select (see `DeviceConfig::keep_learned`). [`take_stored`] takes the same fields.
fn keep_stored(cfg: &mut DeviceConfig, old: &DeviceConfig) {
    keep_stored_values(cfg, old);
    cfg.keep_learned(old);
    cfg.id.clone_from(&old.id);
    cfg.tuner_preset_names.clone_from(&old.tuner_preset_names);
    cfg.network_favorite_names
        .clone_from(&old.network_favorite_names);
}

/// Store the receiver values `info` of a setup, then copy from `old` what [`keep_stored`]
/// copies. The values come first: `keep_stored` raises their reported quick selects. The probe of
/// `old` is kept: a new probe of the setup adds to its absent values. Without a new probe they
/// stay.
fn take_identified(cfg: &mut DeviceConfig, info: denon_marantz::Info, old: Option<&DeviceConfig>) {
    cfg.set_info(info);
    if let Some(old) = old {
        keep_stored(cfg, old);
    }
}

/// The same as [`keep_stored`], but moves the id and the names out of `old`.
fn take_stored(cfg: &mut DeviceConfig, old: DeviceConfig) {
    keep_stored_values(cfg, &old);
    cfg.keep_learned(&old);
    cfg.id = old.id;
    cfg.tuner_preset_names = old.tuner_preset_names;
    cfg.network_favorite_names = old.network_favorite_names;
}

/// Copy the fields that [`keep_stored`] and [`take_stored`] copy by value.
const fn keep_stored_values(cfg: &mut DeviceConfig, old: &DeviceConfig) {
    cfg.id_kind = old.id_kind;
    cfg.tuner_presets_lettered = old.tuner_presets_lettered;
}

impl Handler<SetupDriverMsg> for Controller {
    type Result = Result<(), ServiceError>;

    fn handle(&mut self, msg: SetupDriverMsg, ctx: &mut Self::Context) -> Self::Result {
        debug!(
            "[{}] {}",
            msg.ws_id,
            logging::RemoteError(&format_args!("{:?}", msg.data))
        );
        if self
            .sm_consume(&msg.ws_id, &operation_mode::Input::SetupDriverRequest, ctx)
            .is_err()
        {
            return Err(ServiceError::BadRequest(
                "Cannot start driver setup. Please abort setup first.".into(),
            ));
        }
        self.send_ack(&msg.ws_id, msg.ack);
        let reconfigure = msg.data.reconfigure == Some(true);
        self.end_setup_flow(ctx);
        self.setup_owner = Some(msg.ws_id.as_str().into());
        let flow = self.setup_flow;
        let ws_id = msg.ws_id;
        if reconfigure {
            ctx.run_later(ACK_DELAY, move |act, ctx| {
                if !act.is_setup_flow(flow, &ws_id) {
                    return;
                }
                let page = act.config_mode_page();
                act.setup = Some(SetupState::ConfigMode);
                act.request_input(&ws_id, page, ctx);
            });
        } else {
            // A first setup replaces the configuration when it ends with a receiver.
            self.setup_replace = true;
            ctx.run_later(ACK_DELAY, move |act, ctx| {
                if act.is_setup_flow(flow, &ws_id) {
                    act.setup = Some(SetupState::RestoreChoice);
                    let page = restore_choice_page(act.driver_settings, act.devices.len());
                    act.request_input(&ws_id, page, ctx);
                }
            });
        }
        Ok(())
    }
}

impl Handler<SetDriverUserDataMsg> for Controller {
    type Result = Result<(), ServiceError>;

    fn handle(&mut self, msg: SetDriverUserDataMsg, ctx: &mut Self::Context) -> Self::Result {
        debug!("[{}] setup user data", msg.ws_id);
        if self
            .setup_owner
            .as_deref()
            .is_some_and(|owner| owner != msg.ws_id)
        {
            return Err(ServiceError::BadRequest(
                "Setup was started by another Remote.".into(),
            ));
        }
        let IntegrationSetup::InputValues(values) = msg.data else {
            return Err(ServiceError::BadRequest(
                "Invalid response: require input_values".into(),
            ));
        };
        if self
            .sm_consume(&msg.ws_id, &operation_mode::Input::SetupUserData, ctx)
            .is_err()
        {
            return Err(ServiceError::BadRequest(
                "Not waiting for driver user data. Please restart setup.".into(),
            ));
        }
        let ws_id = msg.ws_id;
        self.send_ack(&ws_id, msg.ack);
        let flow = self.setup_flow;
        let Some(step) = self.setup.take() else {
            warn!("[{ws_id}] no active setup step");
            self.finish_setup_later(ws_id, Some(IntegrationSetupError::Other), ctx);
            return Ok(());
        };
        match self.setup_input(&ws_id, step, &values, ctx) {
            Ok(()) => {}
            Err(InputError::Invalid(step, message)) => {
                info!("[{ws_id}] invalid setup input: {message}");
                // Show the same page again.
                self.setup = Some(*step);
                ctx.run_later(ACK_DELAY, move |act, ctx| {
                    if act.is_setup_flow(flow, &ws_id) {
                        act.request_input_again(&ws_id, &message, ctx);
                    }
                });
            }
            Err(InputError::Failed(error)) => self.finish_setup_later(ws_id, Some(error), ctx),
        }
        Ok(())
    }
}

impl Handler<AbortDriverSetup> for Controller {
    type Result = ();

    fn handle(&mut self, msg: AbortDriverSetup, ctx: &mut Self::Context) {
        self.abort_setup(&msg.ws_id, msg.timeout, ctx);
    }
}

impl Controller {
    /// Acknowledge a setup request. It goes through the event queue, so it comes before the
    /// setup events that follow.
    fn send_ack(&self, ws_id: &str, ack: Option<(u32, &'static str)>) {
        let Some((req_id, msg)) = ack else { return };
        if let Err(e) = self.respond(ws_id, req_id, msg, ()) {
            warn!("[{ws_id}] setup acknowledgment: {e}");
        }
    }

    /// Abort the setup flow, because of a timeout, an abort event or a disconnect of the Remote.
    pub(super) fn abort_setup(&mut self, ws_id: &str, timeout: bool, ctx: &mut Context<Self>) {
        debug!("[{ws_id}] abort driver setup, timeout: {timeout}");
        if self
            .setup_owner
            .as_deref()
            .is_some_and(|owner| owner != ws_id)
        {
            warn!("[{ws_id}] setup was started by another Remote, not aborting");
            return;
        }
        if timeout {
            self.finish_setup(ws_id, Some(IntegrationSetupError::Timeout), ctx);
            return;
        }
        self.end_setup_flow(ctx);
        if self
            .sm_consume(ws_id, &operation_mode::Input::AbortSetup, ctx)
            .is_err()
        {
            return;
        }
        // An aborted setup keeps the configured devices.
        if !self.devices.is_empty() {
            let _ = self.sm_consume(ws_id, &operation_mode::Input::ConfigurationAvailable, ctx);
            self.update_connections(ConnectTrigger::Wake);
        }
    }

    /// Forget the active setup flow. Tasks of the old flow are ignored. Its probe task ends: a
    /// probe on the own connection of the setup closes it, and the actor drops a probe ask that
    /// did not start.
    fn end_setup_flow(&mut self, ctx: &mut Context<Self>) {
        if let Some(handle) = self.setup_probe.take() {
            ctx.cancel_future(handle);
        }
        self.setup = None;
        self.setup_owner = None;
        self.setup_replace = false;
        self.setup_flow = self.setup_flow.wrapping_add(1);
    }

    /// Returns `true` if `flow` is the active setup flow.
    fn is_setup_flow(&self, flow: u32, ws_id: &str) -> bool {
        let active = self.setup_flow == flow;
        if !active {
            debug!("[{ws_id}] ignoring result of an old setup flow");
        }
        active
    }

    /// Handle the input of a setup page.
    fn setup_input(
        &mut self,
        ws_id: &str,
        step: SetupState,
        values: &HashMap<String, String>,
        ctx: &mut Context<Self>,
    ) -> Result<(), InputError> {
        let flow = self.setup_flow;
        let ws_id = ws_id.to_string();
        match step {
            SetupState::Discover => {
                let address = parse_address(values.get("address").map(String::as_str))
                    .map_err(|e| InputError::Invalid(Box::new(SetupState::Discover), e))?;
                ctx.run_later(ACK_DELAY, move |act, ctx| {
                    if act.is_setup_flow(flow, &ws_id) {
                        act.discover(ws_id, address, ctx);
                    }
                });
            }
            SetupState::RestoreChoice => self.restore_choice(ws_id, values, ctx),
            SetupState::Backup => self.finish_setup_later(ws_id, None, ctx),
            SetupState::Restore => self.restore(ws_id, values, ctx)?,
            SetupState::ConfigMode => self.config_mode(ws_id, values, ctx)?,
            SetupState::ChooseDevice { mut found } => {
                let choice = values.get("choice").map_or_default(String::as_str);
                let Some(i) = found.iter().position(|f| f.address == choice) else {
                    return Err(InputError::Invalid(
                        Box::new(SetupState::ChooseDevice { found }),
                        "Unknown device".into(),
                    ));
                };
                let several = found.len() > 1;
                let found = found.swap_remove(i);
                if several {
                    ctx.run_later(ACK_DELAY, move |act, ctx| {
                        if act.is_setup_flow(flow, &ws_id) {
                            let page = device_options_page(&found);
                            act.setup = Some(SetupState::DeviceOptions { found });
                            act.request_input(&ws_id, page, ctx);
                        }
                    });
                    return Ok(());
                }
                self.read_options_and_add(ws_id, found, values, ctx, |found| {
                    SetupState::ChooseDevice { found: vec![found] }
                })?;
            }
            SetupState::DeviceOptions { found } => {
                self.read_options_and_add(ws_id, found, values, ctx, |found| {
                    SetupState::DeviceOptions { found }
                })?;
            }
            SetupState::TurnOn { probed } => {
                let skip = parse_bool(values, "skip", false);
                self.turn_on_input(ws_id, probed, skip, ctx);
            }
            SetupState::Configure { key, shown } => {
                self.configure_input(ws_id, key, shown, values, ctx)?;
            }
        }
        Ok(())
    }

    /// Handle the options page of a configured receiver. With "probe again" and telnet, the
    /// receiver is probed before the options are saved.
    fn configure_input(
        &mut self,
        ws_id: String,
        key: String,
        shown: Box<DeviceConfig>,
        values: &HashMap<String, String>,
        ctx: &mut Context<Self>,
    ) -> Result<(), InputError> {
        let flow = self.setup_flow;
        let address = match parse_address(values.get("address").map(String::as_str)) {
            Ok(a) => a,
            Err(e) => {
                return Err(InputError::Invalid(
                    Box::new(SetupState::Configure { key, shown }),
                    e,
                ));
            }
        };
        let Some(device) = self.devices.get(key.as_str()) else {
            return Err(InputError::Failed(IntegrationSetupError::NotFound));
        };
        // A field that the input does not have keeps the value that the page showed.
        let options = match Options::of(&shown).read(&input_values(values)) {
            Ok(o) => o,
            Err(e) => {
                return Err(InputError::Invalid(
                    Box::new(SetupState::Configure { key, shown }),
                    e,
                ));
            }
        };
        let probe = options.use_telnet && parse_bool(values, "probe_again", false);
        // The address that the page showed keeps the address and the host name.
        let address = address.filter(|a| a != shown.shown_address());
        match address {
            Some(host) if !is_ip(&host) => {
                let ids = StoredIds::of(&device.cfg);
                let resolve = resolve_within(host, ids, ENTERED_TIMEOUT);
                ctx.spawn(resolve.into_actor(self).map(move |entered, act, ctx| {
                    if act.is_setup_flow(flow, &ws_id) {
                        act.configure(ws_id, key, Some(entered), options, probe, ctx);
                    }
                }));
            }
            Some(ip) => {
                let ids = StoredIds::of(&device.cfg);
                let check = async move {
                    let other = Receivers.other_receiver_at(&ip, &ids).await;
                    (ip, other)
                };
                ctx.spawn(check.into_actor(self).map(move |(ip, other), act, ctx| {
                    if !act.is_setup_flow(flow, &ws_id) {
                        return;
                    }
                    if other {
                        info!("[{ws_id}] another receiver answers at {ip}");
                        // Show the same page again.
                        act.setup = Some(SetupState::Configure { key, shown });
                        let message = format!("Another receiver answers at {ip}");
                        act.request_input_again(&ws_id, &message, ctx);
                    } else {
                        act.configure(ws_id, key, Some(Entered::ip(ip)), options, probe, ctx);
                    }
                }));
            }
            None => self.configure(ws_id, key, None, options, probe, ctx),
        }
        Ok(())
    }

    /// Save the options of a configured receiver, after a probe if `probe`.
    fn configure(
        &mut self,
        ws_id: String,
        key: String,
        address: Option<Entered>,
        options: Options,
        probe: bool,
        ctx: &mut Context<Self>,
    ) {
        let probed = Probed::Configure {
            key,
            address,
            options,
        };
        if probe {
            self.probe_and_save(ws_id, probed, ctx);
        } else {
            self.save_probed(ws_id, probed, None, ctx);
        }
    }

    /// First setup: restore a backup or continue with the discovery.
    fn restore_choice(
        &mut self,
        ws_id: String,
        values: &HashMap<String, String>,
        ctx: &mut Context<Self>,
    ) {
        let debug_log = parse_bool(values, "debug_log", self.driver_settings.debug_log);
        self.set_debug_log(&ws_id, debug_log);
        let flow = self.setup_flow;
        let restore = parse_bool(values, "restore_from_backup", false);
        ctx.run_later(ACK_DELAY, move |act, ctx| {
            if !act.is_setup_flow(flow, &ws_id) {
                return;
            }
            if restore {
                act.setup = Some(SetupState::Restore);
                act.request_input(&ws_id, restore_page(), ctx);
            } else {
                act.request_discover(&ws_id, ctx);
            }
        });
    }

    /// Replace the devices with the devices of the pasted backup.
    ///
    /// Nothing of the pasted data is logged.
    fn restore(
        &mut self,
        ws_id: String,
        values: &HashMap<String, String>,
        ctx: &mut Context<Self>,
    ) -> Result<(), InputError> {
        let devices = values
            .get("restore_data")
            .and_then(|text| parse_backup(text))
            .ok_or_else(|| {
                warn!("[{ws_id}] invalid restore data");
                InputError::Invalid(Box::new(SetupState::Restore), RESTORE_FAILED.into())
            })?;
        info!("[{ws_id}] restoring {} device(s)", devices.len());
        self.apply_after_save(ws_id, DeviceChange::Restore(devices), ctx);
        Ok(())
    }

    /// Ask for an optional IP address, then discover.
    fn request_discover(&mut self, ws_id: &str, ctx: &mut Context<Self>) {
        self.setup = Some(SetupState::Discover);
        self.request_input(ws_id, discover_page(), ctx);
    }

    /// Look for receivers and show the ones that are not configured.
    fn discover(&self, ws_id: String, address: Option<String>, ctx: &mut Context<Self>) {
        info!("[{ws_id}] discovering receivers, address: {address:?}");
        let flow = self.setup_flow;
        ctx.spawn(
            async move { find_receivers(address).await }
                .into_actor(self)
                .map(move |result, act, ctx| {
                    if !act.is_setup_flow(flow, &ws_id) {
                        return;
                    }
                    let found = match result {
                        Ok(f) => f,
                        Err(e) => {
                            warn!("[{ws_id}] discovery failed: {e}");
                            act.finish_setup(&ws_id, Some(setup_error(&e)), ctx);
                            return;
                        }
                    };
                    // A setup that replaces the receivers offers the configured ones too.
                    let found: Vec<Found> = found
                        .into_iter()
                        .filter(|f| act.setup_replace || act.find_device(f.ids()).is_none())
                        .collect();
                    if found.is_empty() {
                        info!("[{ws_id}] no new receiver found");
                        act.finish_setup(&ws_id, Some(IntegrationSetupError::NotFound), ctx);
                        return;
                    }
                    let page = choose_device_page(&found);
                    act.setup = Some(SetupState::ChooseDevice { found });
                    act.request_input(&ws_id, page, ctx);
                }),
        );
    }

    /// Read the options of the chosen new receiver from `values`, then add it. Invalid options
    /// show the page of `step(found)` again.
    fn read_options_and_add(
        &self,
        ws_id: String,
        found: Found,
        values: &HashMap<String, String>,
        ctx: &mut Context<Self>,
        step: impl FnOnce(Found) -> SetupState,
    ) -> Result<(), InputError> {
        let options = match Options::for_found(&found).read(&input_values(values)) {
            Ok(o) => o,
            Err(e) => return Err(InputError::Invalid(Box::new(step(found)), e)),
        };
        let flow = self.setup_flow;
        ctx.run_later(ACK_DELAY, move |act, ctx| {
            if act.is_setup_flow(flow, &ws_id) {
                act.add_found(ws_id, found, options, ctx);
            }
        });
        Ok(())
    }

    /// Read the data of the chosen receiver and save it.
    fn add_found(&self, ws_id: String, found: Found, options: Options, ctx: &mut Context<Self>) {
        info!("[{ws_id}] adding {} ({})", found.name, found.model);
        let flow = self.setup_flow;
        let host = found.address.clone();
        ctx.spawn(
            async move { identify_host(&host).await }
                .into_actor(self)
                .map(move |result, act, ctx| {
                    if !act.is_setup_flow(flow, &ws_id) {
                        return;
                    }
                    let identified = match result {
                        Ok(i) => i,
                        Err(e) => {
                            warn!("[{ws_id}] reading the receiver failed: {e}");
                            act.finish_setup(&ws_id, Some(e), ctx);
                            return;
                        }
                    };
                    // A receiver that is configured already is updated: it keeps its id, which
                    // can be the serial number of the Python integration.
                    let old = act.find_device(identified.ids());
                    let mut cfg = DeviceConfig {
                        id: identified.id,
                        id_kind: identified.id_kind,
                        serial: identified
                            .serial
                            .and_then(crate::config_store::clean_serial),
                        mac: identified.mac,
                        name: identified.name,
                        address: found.address,
                        host: found.host,
                        support_sound_mode: identified.support_sound_mode,
                        show_all_inputs: options.show_all_inputs,
                        use_telnet: options.use_telnet,
                        is_denon: options.is_denon,
                        is_dirac_supported: Some(options.is_dirac_supported),
                        signal_poll_secs: Some(options.signal_poll_secs),
                        volume_step: options.volume_step,
                        receiver_type: identified.kind.receiver_type,
                        update_method: identified.kind.update_method,
                        comm_api_version: identified.kind.comm_api_version,
                        has_tuner: identified.kind.has_tuner,
                        tuner: Some(options.has_tuner),
                        tuner_presets_lettered: None,
                        tuner_preset_names: Vec::new(),
                        network_favorite_names: Vec::new(),
                        // A new setup asks all sources again.
                        missing: denon_marantz::MissingSources::default(),
                        values: crate::config_store::ReceiverValues::default(),
                        address_edit: crate::config_store::AddressField::Missing,
                    };
                    let update = old.is_some();
                    // The id of the kind `IdKind::Serial` is the serial number (see
                    // `Info::stable_id`). A configured receiver keeps its own id.
                    cfg.clean_serial_id();
                    if cfg.lacks_id() {
                        act.finish_setup(&ws_id, Some(IntegrationSetupError::Other), ctx);
                        return;
                    }
                    take_identified(&mut cfg, identified.info, old);
                    // The reader cuts and cleans the learned texts: store them in that form.
                    cfg.clean_learned();
                    let use_telnet = cfg.use_telnet;
                    let probed = Probed::Add {
                        cfg: Box::new(cfg),
                        update,
                    };
                    if use_telnet {
                        act.probe_and_save(ws_id, probed, ctx);
                    } else {
                        act.save_probed(ws_id, probed, None, ctx);
                    }
                }),
        );
    }

    /// Find out which values the receiver does not have, then save the change. A configured
    /// receiver is always probed through its actor first, as some old receivers allow only one
    /// telnet connection. The actor decides, stores the result itself, and answers
    /// [`ProbeAnswer::NoLink`] only when it has no telnet connection and none comes: only then the
    /// setup opens its own, with the stored receiver values, and the result goes to the actor with
    /// the change. Without receiver values the change is saved without a probe. If the main zone
    /// is off, ask the user to turn the receiver on. The driver never turns it on. Another error
    /// saves the change without a new probe: the actor probes later, see
    /// `DeviceConfig::probe_due`. The end of the setup flow ends the probe task, see
    /// [`Self::end_setup_flow`].
    fn probe_and_save(&mut self, ws_id: String, probed: Probed, ctx: &mut Context<Self>) {
        let (cfg, host) = match &probed {
            Probed::Add { cfg, .. } => (&**cfg, cfg.address.clone()),
            Probed::Configure { key, address, .. } => {
                let Some(device) = self.devices.get(key.as_str()) else {
                    self.finish_setup_later(ws_id, Some(IntegrationSetupError::NotFound), ctx);
                    return;
                };
                let host = address
                    .as_ref()
                    .map_or_else(|| device.cfg.address.clone(), |a| a.address.clone());
                (&device.cfg, host)
            }
        };
        let actor = self.devices.get(cfg.key()).map(|d| d.addr.clone());
        let info = cfg.info().cloned();
        info!("[{ws_id}] probing {}", cfg.name);
        let name = cfg.name.clone();
        let stored = cfg.absent();
        let flow = self.setup_flow;
        // `own`: the probe used the own connection of the setup. `None`: no probe, as the own
        // connection needs the receiver values.
        let probe = async move {
            if let Some(actor) = actor {
                match actor.send(ProbeNow).await {
                    Ok(ProbeAnswer::Probed(result)) => return Some((result, false)),
                    Ok(ProbeAnswer::NoLink) => {}
                    // The actor stopped, or it ended the probe: for example the connection closed.
                    Err(DeviceStopped) => return Some((Err(AvrError::NotConnected), false)),
                }
            }
            let info = info?;
            Some((discovery::probe(&host, info, stored, &name).await, true))
        };
        let handle = ctx.spawn(probe.into_actor(self).map(move |probe, act, ctx| {
            act.setup_probe = None;
            if !act.is_setup_flow(flow, &ws_id) {
                return;
            }
            let Some((result, own)) = probe else {
                info!("[{ws_id}] no receiver values, saving without a probe");
                act.save_probed(ws_id, probed, None, ctx);
                return;
            };
            match result {
                Ok(probe) => {
                    if !own {
                        info!("[{ws_id}] probe stored by the device actor");
                    }
                    act.save_probed(ws_id, probed, own.then_some(probe), ctx);
                }
                Err(AvrError::MainZoneOff) => {
                    info!("[{ws_id}] main zone off, asking to turn it on");
                    let page = act.turn_on_page(&probed);
                    act.setup = Some(SetupState::TurnOn { probed });
                    act.request_input(&ws_id, page, ctx);
                }
                Err(e) => {
                    warn!("[{ws_id}] probe failed, saving without it: {e}");
                    act.save_probed(ws_id, probed, None, ctx);
                }
            }
        }));
        self.setup_probe = Some(handle);
    }

    /// Handle the page that asks to turn the receiver on: probe again, or save without a new
    /// probe if the user chose to `skip` it.
    fn turn_on_input(&self, ws_id: String, probed: Probed, skip: bool, ctx: &mut Context<Self>) {
        let flow = self.setup_flow;
        ctx.run_later(ACK_DELAY, move |act, ctx| {
            if !act.is_setup_flow(flow, &ws_id) {
                return;
            }
            if skip {
                info!("[{ws_id}] probe skipped");
                act.save_probed(ws_id, probed, None, ctx);
            } else {
                act.probe_and_save(ws_id, probed, ctx);
            }
        });
    }

    /// Save the change of the setup, with the result of a probe on the own connection of the
    /// setup. The device actor stores the result after the change, see [`DeviceChange`].
    fn save_probed(
        &mut self,
        ws_id: String,
        probed: Probed,
        probe: Option<ProbeResult>,
        ctx: &mut Context<Self>,
    ) {
        let change = match probed {
            Probed::Add { cfg, update } => DeviceChange::Add {
                cfg,
                update,
                replace: self.setup_replace,
                probe,
            },
            Probed::Configure {
                key,
                address,
                options,
            } => DeviceChange::Configure {
                key,
                address,
                options,
                probe,
            },
        };
        self.apply_after_save(ws_id, change, ctx);
    }

    /// The page that asks to turn the receiver of `probed` on.
    fn turn_on_page(&self, probed: &Probed) -> Value {
        let name = match probed {
            Probed::Add { cfg, .. } => cfg.name.as_str(),
            Probed::Configure { key, .. } => self
                .devices
                .get(key.as_str())
                .map_or("The receiver", |d| d.cfg.name.as_str()),
        };
        turn_on_page(name)
    }

    /// Check the action of the configuration mode page and the chosen device.
    fn check_config_action(&self, action: &str, key: &str) -> Result<ConfigAction, InputError> {
        let invalid =
            |message: String| InputError::Invalid(Box::new(SetupState::ConfigMode), message);
        let unknown_device = || invalid("Unknown device".into());
        Ok(match action {
            "settings" => ConfigAction::Settings,
            "add" => ConfigAction::Add,
            "remove" if self.devices.contains_key(key) => ConfigAction::Remove(key.to_owned()),
            "remove" => return Err(unknown_device()),
            "configure" => ConfigAction::Configure(Box::new(
                self.devices
                    .get(key)
                    .ok_or_else(unknown_device)?
                    .cfg
                    .clone(),
            )),
            "backup" => ConfigAction::Backup(
                backup_json(&sorted_configs(&self.devices))
                    .filter(|_| !self.devices.is_empty())
                    .ok_or_else(|| invalid("Nothing to back up".into()))?,
            ),
            "restore" => ConfigAction::Restore,
            "reset" => ConfigAction::Reset,
            _ => {
                return Err(invalid(format!(
                    "Unknown action: {}",
                    logging::RemoteText(action)
                )));
            }
        })
    }

    /// Handle the configuration mode page. The debug log setting is saved only for valid input.
    fn config_mode(
        &mut self,
        ws_id: String,
        values: &HashMap<String, String>,
        ctx: &mut Context<Self>,
    ) -> Result<(), InputError> {
        let flow = self.setup_flow;
        let action = self.check_config_action(
            values.get("action").map_or_default(String::as_str),
            values.get("choice").map_or_default(String::as_str),
        )?;
        self.set_debug_log(
            &ws_id,
            parse_bool(values, "debug_log", self.driver_settings.debug_log),
        );
        match action {
            ConfigAction::Settings => self.finish_setup_later(ws_id, None, ctx),
            ConfigAction::Add => {
                ctx.run_later(ACK_DELAY, move |act, ctx| {
                    if act.is_setup_flow(flow, &ws_id) {
                        act.request_discover(&ws_id, ctx);
                    }
                });
            }
            ConfigAction::Remove(key) => {
                info!("[{ws_id}] removing {key}");
                self.apply_after_save(ws_id, DeviceChange::Remove(key), ctx);
            }
            ConfigAction::Configure(cfg) => {
                ctx.run_later(ACK_DELAY, move |act, ctx| {
                    if act.is_setup_flow(flow, &ws_id) {
                        act.request_configure(ws_id, *cfg, ctx);
                    }
                });
            }
            ConfigAction::Backup(text) => {
                ctx.run_later(ACK_DELAY, move |act, ctx| {
                    if act.is_setup_flow(flow, &ws_id) {
                        act.setup = Some(SetupState::Backup);
                        act.request_input(&ws_id, backup_page(&text), ctx);
                    }
                });
            }
            ConfigAction::Restore => {
                ctx.run_later(ACK_DELAY, move |act, ctx| {
                    if act.is_setup_flow(flow, &ws_id) {
                        act.setup = Some(SetupState::Restore);
                        act.request_input(&ws_id, restore_page(), ctx);
                    }
                });
            }
            ConfigAction::Reset => {
                // The receivers are replaced when the setup ends with a receiver.
                self.setup_replace = true;
                info!("[{ws_id}] configuration reset after the setup");
                ctx.run_later(ACK_DELAY, move |act, ctx| {
                    if act.is_setup_flow(flow, &ws_id) {
                        act.request_discover(&ws_id, ctx);
                    }
                });
            }
        }
        Ok(())
    }

    /// Show the options of a configured receiver. Like the Python integration, ask the receiver
    /// if it has Dirac. If it does not answer, the saved value is shown. The tuner is asked only
    /// if it was never set.
    fn request_configure(&self, ws_id: String, cfg: DeviceConfig, ctx: &mut Context<Self>) {
        let flow = self.setup_flow;
        let host = cfg.address.clone();
        let ask_tuner = cfg.tuner.is_none();
        ctx.spawn(
            async move { Receivers.detect(&host, ask_tuner).await }
                .into_actor(self)
                .map(move |detected, act, ctx| {
                    if !act.is_setup_flow(flow, &ws_id) {
                        return;
                    }
                    let mut cfg = cfg;
                    if let Some(detected) = detected {
                        cfg.is_dirac_supported = Some(detected.dirac);
                        if ask_tuner && detected.tuner.is_some() {
                            cfg.tuner = detected.tuner;
                        }
                    }
                    let page = configure_page(&cfg);
                    act.setup = Some(SetupState::Configure {
                        key: cfg.id.clone(),
                        shown: Box::new(cfg),
                    });
                    act.request_input(&ws_id, page, ctx);
                }),
        );
    }

    /// Write `config.json` with the change, then change the devices in memory and end the setup.
    /// The write runs off the actix thread. A failed write ends the setup with an error and
    /// changes nothing. A device that was removed during the write is not added again, and the
    /// file is written again from memory. If the setup flow ended during the write, the memory
    /// still follows the file, but no setup event is sent.
    fn apply_after_save(&mut self, ws_id: String, change: DeviceChange, ctx: &mut Context<Self>) {
        let flow = self.setup_flow;
        let (save, writes) = match self.save_change(&change) {
            Ok(save) => save,
            Err(e) => {
                self.finish_setup_later(ws_id, Some(e), ctx);
                return;
            }
        };
        ctx.spawn(save.wait().into_actor(self).map(move |result, act, ctx| {
            let result = match result {
                Ok(()) => act.apply_change(&ws_id, change, writes, ctx),
                Err(e) => {
                    warn!("[{ws_id}] saving the configuration failed: {e}");
                    Err(IntegrationSetupError::Other)
                }
            };
            if act.setup_flow != flow {
                debug!("[{ws_id}] setup flow ended during the write");
                // The end of the old flow did not see the changed devices.
                if !act.devices.is_empty() {
                    let _ =
                        act.sm_consume(&ws_id, &operation_mode::Input::ConfigurationAvailable, ctx);
                }
                return;
            }
            // The request got its answer first.
            act.finish_setup_later(ws_id, result.err(), ctx);
        }));
    }

    /// Queue the write of `config.json` with the change. The devices in memory are not changed.
    /// Gives the result of the write and [`ConfigStore::device_writes`] after the write was
    /// queued.
    ///
    /// [`ConfigStore::device_writes`]: crate::config_store::ConfigStore::device_writes
    fn save_change(
        &mut self,
        change: &DeviceChange,
    ) -> Result<(SaveWait, u64), IntegrationSetupError> {
        let configured;
        let merged: Option<DeviceConfig>;
        let mut devices: Vec<&DeviceConfig> = match change {
            DeviceChange::Restore(devices) => devices.iter().collect(),
            DeviceChange::Remove(key) => self
                .devices
                .iter()
                .filter(|(k, _)| ***k != **key)
                .map(|(_, d)| &d.cfg)
                .collect(),
            DeviceChange::Configure {
                key,
                address,
                options,
                ..
            } => {
                let device = self
                    .devices
                    .get(key.as_str())
                    .ok_or(IntegrationSetupError::NotFound)?;
                let mut cfg = device.cfg.clone();
                set_options(&mut cfg, address.as_ref(), *options);
                configured = cfg;
                self.devices
                    .iter()
                    .map(|(k, d)| if **k == **key { &configured } else { &d.cfg })
                    .collect()
            }
            DeviceChange::Add {
                cfg,
                replace,
                update,
                ..
            } => {
                let mut devices: Vec<&DeviceConfig> = if *replace {
                    Vec::with_capacity(1)
                } else {
                    self.devices
                        .iter()
                        .filter(|(k, _)| ***k != *cfg.key())
                        .map(|(_, d)| &d.cfg)
                        .collect()
                };
                // The actor can have stored a newer probe or a higher reported quick select since
                // the setup read the device.
                merged = self
                    .devices
                    .get(cfg.key())
                    .filter(|d| *update && cfg.lacks_learned(&d.cfg))
                    .map(|d| {
                        let mut merged = DeviceConfig::clone(cfg);
                        merged.keep_learned(&d.cfg);
                        merged
                    });
                devices.push(merged.as_ref().unwrap_or(cfg));
                devices
            }
        };
        devices.sort_unstable_by(|a, b| a.cmp_list_order(b));
        let save = self.store.save_devices(&devices).map_err(|e| {
            warn!("Saving the configuration failed: {e}");
            IntegrationSetupError::Other
        })?;
        Ok((save, self.store.device_writes()))
    }

    /// Change the devices in memory after `config.json` was written with the change. The change
    /// is applied to the configuration as it is now: device actors can change it during the
    /// write. `writes` is [`ConfigStore::device_writes`] after the write of the change was
    /// queued. If other writes were queued after it, or if the change failed, the file is written
    /// again from memory.
    ///
    /// [`ConfigStore::device_writes`]: crate::config_store::ConfigStore::device_writes
    fn apply_change(
        &mut self,
        ws_id: &str,
        change: DeviceChange,
        writes: u64,
        ctx: &Context<Self>,
    ) -> Result<(), IntegrationSetupError> {
        let result = match change {
            DeviceChange::Restore(devices) => {
                self.restore_devices(devices, ctx);
                Ok(())
            }
            DeviceChange::Remove(key) => {
                if let Some(cfg) = self.remove_device(&key) {
                    info!("[{ws_id}] removed {}", cfg.name);
                }
                Ok(())
            }
            DeviceChange::Configure {
                key,
                address,
                options,
                probe,
            } => {
                // A device that was removed during the write is not added again.
                if let Some(device) = self.devices.get_mut(key.as_str()) {
                    set_options(&mut device.cfg, address.as_ref(), options);
                    device.send_config();
                    if let Some(probe) = probe {
                        device.addr.do_send(DeviceMsg::StoreProbe(Box::new(probe)));
                    }
                    Ok(())
                } else {
                    Err(IntegrationSetupError::NotFound)
                }
            }
            DeviceChange::Add {
                cfg,
                update,
                replace,
                probe,
            } => self.apply_add(*cfg, update, replace, probe, ctx),
        };
        // Entities can come or go, for example when the connection mode changes. New devices
        // connect if a Remote uses them.
        self.purge_entities();
        if result.is_err() || self.store.device_writes() != writes {
            info!("[{ws_id}] writing the configuration again from memory");
            if let Err(e) = self.queue_devices() {
                warn!("[{ws_id}] saving the configuration failed: {e}");
            }
        }
        result
    }

    /// The [`DeviceChange::Add`] part of [`Self::apply_change`].
    fn apply_add(
        &mut self,
        cfg: DeviceConfig,
        update: bool,
        replace: bool,
        probe: Option<ProbeResult>,
        ctx: &Context<Self>,
    ) -> Result<(), IntegrationSetupError> {
        // A device that was removed during the write is not added again.
        if update && !self.devices.contains_key(cfg.key()) {
            return Err(IntegrationSetupError::NotFound);
        }
        if replace {
            self.remove_other_devices(cfg.key());
        }
        // A new device gets its actor here: the probe goes to it after its start.
        let key = probe.as_ref().map(|_| cfg.key().to_owned());
        if let Some(device) = self.devices.get_mut(cfg.key()) {
            let old = std::mem::replace(&mut device.cfg, cfg);
            if update {
                take_stored(&mut device.cfg, old);
            }
            device.send_config();
        } else {
            self.add_device(cfg, ctx);
        }
        if let (Some(probe), Some(key)) = (probe, key)
            && let Some(device) = self.devices.get(key.as_str())
        {
            device.addr.do_send(DeviceMsg::StoreProbe(Box::new(probe)));
        }
        Ok(())
    }

    /// End the setup after the request was acknowledged.
    fn finish_setup_later(
        &self,
        ws_id: String,
        error: Option<IntegrationSetupError>,
        ctx: &mut Context<Self>,
    ) {
        let flow = self.setup_flow;
        ctx.run_later(ACK_DELAY, move |act, ctx| {
            if act.is_setup_flow(flow, &ws_id) {
                act.finish_setup(&ws_id, error, ctx);
            }
        });
    }

    /// Turn the debug log on or off and save the setting.
    fn set_debug_log(&mut self, ws_id: &str, on: bool) {
        if self.driver_settings.debug_log == on {
            return;
        }
        self.driver_settings.debug_log = on;
        logging::set_debug(on);
        if logging::rust_log_sets_filter() {
            info!(
                "[{ws_id}] debug log {}, RUST_LOG is used instead",
                if on { "saved" } else { "off" }
            );
        } else {
            info!("[{ws_id}] debug log {}", if on { "on" } else { "off" });
        }
        if let Err(e) = self.store.save_settings(self.driver_settings) {
            warn!("[{ws_id}] saving the settings failed: {e}");
        }
    }

    /// Remove all devices but the one with `key`, and the cached states of their entities. Memory
    /// only: the caller writes the file.
    fn remove_other_devices(&mut self, key: &str) {
        let keys: Vec<Arc<str>> = self
            .devices
            .keys()
            .filter(|k| ***k != *key)
            .cloned()
            .collect();
        for key in &keys {
            self.remove_device(key);
        }
    }

    /// Replace all devices with the devices of a backup. Memory only: the caller writes the file.
    /// The backup wins, also for the probe results: the new actors start from it.
    fn restore_devices(&mut self, devices: Vec<DeviceConfig>, ctx: &Context<Self>) {
        let keys: Vec<Arc<str>> = self.devices.keys().cloned().collect();
        for key in &keys {
            self.remove_device(key);
        }
        for cfg in devices {
            self.add_device(cfg, ctx);
        }
    }

    /// Show a setup page.
    fn request_input(&mut self, ws_id: &str, page: Value, ctx: &mut Context<Self>) {
        self.send_input_request(ws_id, page, None, ctx);
    }

    /// Show the page of the current step again, with an error message.
    fn request_input_again(&mut self, ws_id: &str, message: &str, ctx: &mut Context<Self>) {
        let page = match &self.setup {
            Some(SetupState::Discover) => Some(discover_page()),
            Some(SetupState::RestoreChoice) => Some(restore_choice_page(
                self.driver_settings,
                self.devices.len(),
            )),
            Some(SetupState::Restore) => Some(restore_page()),
            Some(SetupState::ConfigMode) => Some(self.config_mode_page()),
            Some(SetupState::ChooseDevice { found }) => Some(choose_device_page(found)),
            Some(SetupState::DeviceOptions { found }) => Some(device_options_page(found)),
            Some(SetupState::Configure { key, shown }) => self
                .devices
                .contains_key(key.as_str())
                .then(|| configure_page(shown)),
            Some(SetupState::TurnOn { probed }) => Some(self.turn_on_page(probed)),
            // The backup page has no input that can be invalid.
            Some(SetupState::Backup) | None => None,
        };
        match page {
            Some(page) => self.send_input_request(ws_id, page, Some(message), ctx),
            None => self.finish_setup(ws_id, Some(IntegrationSetupError::Other), ctx),
        }
    }

    /// Send a setup page. With `error`, the page is shown again because of invalid input.
    fn send_input_request(
        &mut self,
        ws_id: &str,
        page: Value,
        error: Option<&str>,
        ctx: &mut Context<Self>,
    ) {
        if self
            .sm_consume(ws_id, &operation_mode::Input::RequestUserInput, ctx)
            .is_err()
        {
            return;
        }
        let mut event = json!({
            "event_type": SetupChangeEventType::Setup,
            "state": IntegrationSetupState::WaitUserAction,
            "require_user_action": { "input": page },
        });
        if let Some(message) = error {
            event["error"] = json!(IntegrationSetupError::InvalidInput);
            event["error_message"] = json!({ "en": message });
        }
        self.send_r2_msg(
            WsMessage::event("driver_setup_change", EventCategory::Device, event),
            ws_id,
        );
    }

    /// End the setup flow.
    fn finish_setup(
        &mut self,
        ws_id: &str,
        error: Option<IntegrationSetupError>,
        ctx: &mut Context<Self>,
    ) {
        self.end_setup_flow(ctx);
        let input = if error.is_none() {
            operation_mode::Input::Successful
        } else {
            operation_mode::Input::SetupError
        };
        if self.sm_consume(ws_id, &input, ctx).is_err() {
            return;
        }
        // Configured devices keep working after a failed setup.
        if error.is_some() && !self.devices.is_empty() {
            let _ = self.sm_consume(ws_id, &operation_mode::Input::ConfigurationAvailable, ctx);
        }
        if matches!(self.machine.state(), operation_mode::State::Running) {
            self.update_connections(ConnectTrigger::Wake);
        }
        let state = if error.is_none() {
            IntegrationSetupState::Ok
        } else {
            IntegrationSetupState::Error
        };
        info!("[{ws_id}] setup flow finished: {state:?}");
        match serde_json::to_value(DriverSetupChange {
            event_type: SetupChangeEventType::Stop,
            state,
            error,
            error_message: None,
            require_user_action: None,
        }) {
            Ok(event) => self.send_r2_msg(
                WsMessage::event("driver_setup_change", EventCategory::Device, event),
                ws_id,
            ),
            Err(e) => warn!("driver_setup_change serialize error: {e}"),
        }
    }

    fn config_mode_page(&self) -> Value {
        let devices = sorted_configs(&self.devices);
        let mut items: Vec<Value> = devices
            .iter()
            .map(|c| json!({ "id": c.id, "label": { "en": format!("{} ({} - {})", c.name, c.id, c.shown_address()) } }))
            .collect();
        let mut actions = vec![json!({ "id": "add", "label": { "en": "Add a new device" } })];
        if items.is_empty() {
            items.push(json!({ "id": "", "label": { "en": "---" } }));
        } else {
            actions.extend([
                json!({ "id": "remove", "label": { "en": "Delete selected device" } }),
                json!({ "id": "configure", "label": { "en": "Configure selected device" } }),
                json!({ "id": "reset", "label": { "en": "Reset configuration and reconfigure" } }),
                json!({ "id": "backup", "label": { "en": "Backup configuration" } }),
            ]);
        }
        actions.extend([
            json!({ "id": "restore", "label": { "en": "Restore configuration from backup" } }),
            json!({ "id": "settings", "label": { "en": "Save settings" } }),
        ]);
        let first = devices.first().map_or_default(|c| c.id.as_str());
        json!({
            "title": { "en": "Configuration mode" },
            "settings": [
                {
                    "id": "choice",
                    "label": { "en": "Configured devices" },
                    "field": { "dropdown": { "value": first, "items": items } }
                },
                {
                    "id": "action",
                    "label": { "en": "Action" },
                    "field": { "dropdown": { "value": "add", "items": actions } }
                },
                debug_log_field(self.driver_settings.debug_log)
            ]
        })
    }
}

/// Shown for invalid restore data. It must not contain the data.
const RESTORE_FAILED: &str = "Restore failed or invalid backup data. Please try again.";

/// The first page of a first setup. With `configured` devices, it says that the setup replaces
/// them.
fn restore_choice_page(settings: DriverSettings, configured: usize) -> Value {
    let mut text = String::from(
        "Do you have a configuration backup? Restore it now. Otherwise, continue to add a new device.",
    );
    if configured > 0 {
        let devices = if configured == 1 { "device" } else { "devices" };
        // A write to a `String` gives no error.
        let _ = write!(
            text,
            "\n\n**Attention:** this setup replaces the {configured} configured {devices} when it adds a device or restores a backup."
        );
    }
    text.push_str(
        "\n\nYou can make a backup later: run the setup again and choose _Backup configuration_.",
    );
    json!({
        "title": { "en": "Restore" },
        "settings": [
            {
                "id": "info",
                "label": { "en": "Backup" },
                "field": { "label": { "value": { "en": text } } }
            },
            {
                "id": "restore_from_backup",
                "label": { "en": "Restore from backup" },
                "field": { "checkbox": { "value": false } }
            },
            debug_log_field(settings.debug_log)
        ]
    })
}

fn restore_page() -> Value {
    json!({
        "title": { "en": "Restore configuration" },
        "settings": [
            {
                "id": "info",
                "label": { "en": "Restore configuration" },
                "field": { "label": { "value": { "en": "Paste the backup below. It replaces all configured devices." } } }
            },
            {
                "id": "restore_data",
                "label": { "en": "Backup data" },
                "field": { "password": { "value": "" } }
            }
        ]
    })
}

fn backup_page(text: &str) -> Value {
    json!({
        "title": { "en": "Backup configuration" },
        "settings": [
            {
                "id": "info",
                "label": { "en": "Backup" },
                "field": { "label": { "value": { "en": "Copy the data below and keep it in a safe place. It contains the settings of your receivers." } } }
            },
            {
                "id": "backup_data",
                "label": { "en": "Backup data" },
                "field": { "textarea": { "value": text } }
            }
        ]
    })
}

fn discover_page() -> Value {
    json!({
        "title": { "en": "Setup mode" },
        "settings": [
            {
                "id": "info",
                "label": { "en": "" },
                "field": { "label": { "value": { "en": "Leave empty to search the network and click _Next_.\n\nThe search finds receivers only on the same network as this integration (the Remote, or the computer it runs on). Enter the address of a receiver on another network." } } }
            },
            {
                "id": "address",
                "label": { "en": "IP address or hostname (optional)" },
                "field": { "text": { "value": "" } }
            }
        ]
    })
}

fn debug_log_field(value: bool) -> Value {
    json!({
        "id": "debug_log",
        "label": { "en": "Debug log (for error reports, more log lines)" },
        "field": { "checkbox": { "value": value } }
    })
}

fn device_label(f: &Found) -> String {
    let address = f.host.as_deref().unwrap_or(&f.address);
    format!("{} ({} - {address})", f.name, f.model)
}

fn choose_device_page(found: &[Found]) -> Value {
    let items: Vec<Value> = found
        .iter()
        .map(|f| json!({ "id": f.address, "label": { "en": device_label(f) } }))
        .collect();
    let first = &found[0];
    let mut settings = vec![json!({
        "id": "choice",
        "label": { "en": "Choose your Denon or Marantz AVR" },
        "field": { "dropdown": { "value": first.address, "items": items } }
    })];
    // With more than one device, the options come on the next page, with the defaults of the
    // chosen device.
    if let [only] = found {
        settings.extend(option_fields(Options::for_found(only), PROBE_NOTE));
    }
    json!({
        "title": { "en": "Please choose your Denon or Marantz AVR" },
        "settings": settings
    })
}

fn device_options_page(found: &Found) -> Value {
    json!({
        "title": { "en": format!("Options for {}", device_label(found)) },
        "settings": option_fields(Options::for_found(found), PROBE_NOTE)
    })
}

fn configure_page(cfg: &DeviceConfig) -> Value {
    let mut settings = vec![json!({
        "id": "address",
        "label": { "en": "IP address or hostname (leave unchanged to keep it)" },
        "field": { "text": { "value": cfg.shown_address() } }
    })];
    settings.extend(option_fields(Options::of(cfg), PROBE_AGAIN_NOTE));
    // Before the note at the end.
    settings.insert(
        settings.len() - 1,
        json!({
            "id": "probe_again",
            "label": { "en": "Check again which settings the receiver has (needs Telnet and the receiver on)" },
            "field": { "checkbox": { "value": false } }
        }),
    );
    json!({
        "title": { "en": "Configure your AVR" },
        "settings": settings
    })
}

fn turn_on_page(name: &str) -> Value {
    json!({
        "title": { "en": "Turn on the receiver" },
        "settings": [
            {
                "id": "info",
                "label": { "en": "" },
                "field": { "label": { "value": { "en": format!("The main zone of {name} is off. The setup asks the receiver which settings it has, and the main zone must be on for this. The integration does not turn the receiver on.\n\nTurn the receiver on, then click _Next_. The check {}. Please wait and do not close the setup.\n\nOr skip this check. If a check is due, the integration makes it later by itself when the main zone is on.", probe_time!()) } } }
            },
            {
                "id": "skip",
                "label": { "en": "Skip the check" },
                "field": { "checkbox": { "value": false } }
            }
        ]
    })
}

/// The receivers at one address, or all that answer the search.
async fn find_receivers(address: Option<String>) -> Result<Vec<Found>, AvrError> {
    match address {
        Some(entered) => Receivers.at_address(entered).await.map(|found| vec![found]),
        None => Receivers.search().await,
    }
}

/// Read the id and the name of the receiver at an address.
async fn identify_host(host: &str) -> Result<discovery::Identified, IntegrationSetupError> {
    let avr = discovery::identify(host, None)
        .await
        .map_err(|e| setup_error(&e))?;
    discovery::Identified::new(&avr).map_err(|reason| {
        warn!("[{host}] not used: {reason}");
        IntegrationSetupError::Other
    })
}

fn parse_bool(values: &HashMap<String, String>, key: &str, default: bool) -> bool {
    values.get(key).map_or(default, |v| v == "true")
}

/// The answers of a page for [`Options::read`].
fn input_values(values: &HashMap<String, String>) -> InputValues {
    values
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect()
}

const fn setup_error(e: &AvrError) -> IntegrationSetupError {
    if e.is_timeout() {
        IntegrationSetupError::Timeout
    } else if e.is_unreachable() || e.is_network() {
        IntegrationSetupError::ConnectionRefused
    } else {
        IntegrationSetupError::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::setup::pages::telnet_note;

    #[test]
    fn a_new_setup_keeps_what_the_receiver_showed() {
        use crate::config_store::{ProbeResult, read_with_quick_selects};
        use denon_marantz::QuerySet;
        use denon_marantz::proto::telnet::Query;
        let base = || read_with_quick_selects(crate::entities::tests::cfg(true, false), Some(4));
        let absent = QuerySet::EMPTY.with(Query::VerticalStretch);
        let mut old = base();
        old.add_probe(ProbeResult {
            absent,
            ..Default::default()
        });
        old.raise_reported_quick_selects(6);
        let info = base().info().cloned().expect("info");
        for take in [false, true] {
            let mut cfg = crate::entities::tests::cfg(true, false);
            if take {
                cfg.set_info(info.clone());
                take_stored(&mut cfg, old.clone());
            } else {
                take_identified(&mut cfg, info.clone(), Some(&old));
            }
            assert!(cfg.has_quick_select(6), "{take}");
            assert_eq!(Some(absent), cfg.info().map(|info| info.absent), "{take}");
        }
    }

    #[test]
    fn the_first_page_says_that_the_setup_replaces_the_configured_devices() {
        let text = |configured| {
            let page = restore_choice_page(DriverSettings::default(), configured);
            page["settings"][0]["field"]["label"]["value"]["en"]
                .as_str()
                .expect("text")
                .to_owned()
        };
        assert!(!text(0).contains("replaces"), "{}", text(0));
        assert!(
            text(1).contains("replaces the 1 configured device when"),
            "{}",
            text(1)
        );
        assert!(
            text(2).contains("replaces the 2 configured devices when"),
            "{}",
            text(2)
        );
    }

    fn options() -> Options {
        Options {
            show_all_inputs: false,
            is_denon: true,
            use_telnet: true,
            is_dirac_supported: false,
            has_tuner: true,
            tuner_unknown: false,
            signal_poll_secs: 0,
            volume_step: VolumeStep::Half,
            signal_check: true,
        }
    }

    #[test]
    fn the_volume_step_field_shows_the_step() {
        let field = |volume_step| {
            let cfg = DeviceConfig {
                volume_step,
                ..crate::test_support::test_cfg()
            };
            option_fields(Options::of(&cfg), PROBE_NOTE)
                .into_iter()
                .find(|f| f["id"] == "volume_step")
                .expect("volume step field")["field"]["dropdown"]
                .take()
        };
        let half = field(VolumeStep::Half);
        assert_eq!("0.5", half["value"]);
        assert_eq!(
            json!(["0.5", "1"]),
            json!([half["items"][0]["id"], half["items"][1]["id"]])
        );
        assert_eq!("1", field(VolumeStep::One)["value"]);
    }

    #[test]
    fn the_tuner_field_asks_when_the_setup_could_not_find_it_out() {
        let field = |has_tuner| {
            let found = Found {
                address: "h".into(),
                host: None,
                entered: false,
                name: "N".into(),
                model: "M".into(),
                serial: None,
                mac: None,
                is_denon: true,
                is_dirac_supported: false,
                has_tuner,
                signal_check: true,
            };
            option_fields(Options::for_found(&found), PROBE_NOTE)
                .into_iter()
                .find(|f| f["id"] == "has_tuner")
                .expect("tuner field")
        };
        let unknown = field(None);
        assert!(
            unknown["label"]["en"]
                .as_str()
                .is_some_and(|l| l.contains("unable to determine"))
        );
        assert_eq!("True", unknown["field"]["dropdown"]["value"]);
        let none = field(Some(false));
        assert_eq!("Receiver has an AM/FM tuner", none["label"]["en"]);
        assert_eq!("False", none["field"]["dropdown"]["value"]);
    }

    #[test]
    fn the_signal_field_shows_only_with_the_check_of_the_library() {
        let has_field = |signal_check| {
            option_fields(
                Options {
                    signal_check,
                    ..options()
                },
                PROBE_NOTE,
            )
            .iter()
            .any(|f| f["id"] == "signal_poll_secs")
        };
        assert!(has_field(true));
        assert!(!has_field(false));
        // The note stays last.
        let fields = option_fields(options(), PROBE_NOTE);
        assert_eq!(Some("info"), fields.last().and_then(|f| f["id"].as_str()));
    }

    #[test]
    fn the_pages_before_a_probe_say_how_long_it_takes() {
        for note in [PROBE_NOTE, PROBE_AGAIN_NOTE] {
            assert!(note.starts_with(telnet_note!()), "{note}");
            assert!(note.contains(probe_time!()), "{note}");
            let fields = option_fields(options(), note);
            let text = &fields.last().expect("note")["field"]["label"]["value"]["en"];
            assert_eq!(Some(note), text.as_str());
        }

        let last = |page: &Value| {
            let fields = page["settings"].as_array().expect("fields");
            let text = fields.last().expect("last")["field"]["label"]["value"]["en"].as_str();
            text.unwrap_or_default().to_owned()
        };
        let one = choose_device_page(&[found_at("a", None)]);
        assert_eq!(PROBE_NOTE, last(&one), "{one}");
        let two = choose_device_page(&[found_at("a", None), found_at("b", None)]);
        assert!(!two.to_string().contains(probe_time!()), "{two}");
        let options = device_options_page(&found_at("b", None));
        assert_eq!(PROBE_NOTE, last(&options), "{options}");

        let cfg = r#"{"id":"A","name":"N","address":"h"}"#;
        let page = configure_page(&serde_json::from_str(cfg).expect("json"));
        assert_eq!(PROBE_AGAIN_NOTE, last(&page), "{page}");

        let page = turn_on_page("N");
        let text = page["settings"][0]["field"]["label"]["value"]["en"]
            .as_str()
            .expect("text");
        assert!(text.contains(probe_time!()), "{text}");
    }

    pub(super) fn found_at(address: &str, has_tuner: Option<bool>) -> Found {
        Found {
            address: address.into(),
            host: None,
            entered: false,
            name: "N".into(),
            model: "M".into(),
            serial: None,
            mac: None,
            is_denon: true,
            is_dirac_supported: false,
            has_tuner,
            signal_check: true,
        }
    }

    #[test]
    fn the_choose_page_has_the_options_only_with_one_device() {
        let ids = |page: &Value| -> Vec<String> {
            page["settings"]
                .as_array()
                .expect("settings")
                .iter()
                .map(|f| f["id"].as_str().expect("id").to_owned())
                .collect()
        };
        let one = ids(&choose_device_page(&[found_at("a", None)]));
        assert_eq!("choice", one[0]);
        assert!(one.iter().any(|id| id == "has_tuner"), "{one:?}");
        let two = ids(&choose_device_page(&[
            found_at("a", None),
            found_at("b", None),
        ]));
        assert_eq!(vec!["choice"], two);
        let options = device_options_page(&found_at("b", Some(false)));
        let shown = ids(&options);
        assert!(!shown.iter().any(|id| id == "choice"), "{shown:?}");
        let tuner = options["settings"]
            .as_array()
            .expect("settings")
            .iter()
            .find(|f| f["id"] == "has_tuner")
            .expect("tuner field");
        assert_eq!(json!("False"), tuner["field"]["dropdown"]["value"]);
        assert_eq!(json!("Options for N (M - b)"), options["title"]["en"]);
    }

    mod flow {
        use crate::config_store::DeviceConfig;
        use crate::config_store::backup_json;
        use crate::controller::handler::setup::{
            DeviceChange, Found, InputError, Options, SetDriverUserDataMsg, SetupDriverMsg,
            SetupState,
        };
        use crate::controller::test_util::{
            AvailableEntityIds, FlushStore, GetDeviceAddr, Subscribed, SubscribesAll, TestRemote,
            available_entities, config_file, connect, controller, settle, test_dir, until_cached,
            use_closed_port, wait_stopped,
        };
        use crate::controller::{Controller, R2RequestMsg, R2SessionDisconnect};
        use crate::setup::network::{Entered, TEST_RESOLVE};
        use crate::test_support::{WAIT_LIMIT, until, until_async, until_with};
        use actix::Addr;
        use serde_json::{Value, json};
        use std::time::Duration;
        use uc_api::intg::IntegrationSetup;
        use uc_api::intg::ws::R2Request;

        fn values(ws_id: &str, values: &[(&str, &str)]) -> SetDriverUserDataMsg {
            let values = values
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect();
            SetDriverUserDataMsg {
                ws_id: ws_id.into(),
                data: IntegrationSetup::InputValues(values),
                ack: None,
            }
        }

        fn start_setup(ws_id: &str, reconfigure: bool) -> SetupDriverMsg {
            let data =
                serde_json::from_value(json!({ "reconfigure": reconfigure, "setup_data": {} }))
                    .expect("setup");
            SetupDriverMsg {
                ws_id: ws_id.into(),
                data,
                ack: None,
            }
        }

        /// The last setup event.
        fn last(events: &TestRemote) -> Value {
            events.last("driver_setup_change")
        }

        /// Sleep a fixed time. Only for checks that nothing happens, not to wait for an event.
        async fn pause() {
            // Time for events that must not come. Each call has its own label too.
            tokio::time::sleep(Duration::from_millis(300)).await;
        }

        /// Wait until `done` is true for the setup events. `what` names the condition in the
        /// message at the time limit.
        async fn wait_events(events: &TestRemote, what: &str, done: impl Fn(&[Value]) -> bool) {
            let all = || events.filter("driver_setup_change");
            until_with(
                what,
                || done(&all()),
                || {
                    let seen = all();
                    format!(
                        "{} setup events, last event: {}",
                        seen.len(),
                        seen.last().unwrap_or(&Value::Null)
                    )
                },
            )
            .await;
        }

        /// Wait until `done` is true for the last setup event.
        async fn wait_last(events: &TestRemote, what: &str, done: impl Fn(&Value) -> bool) {
            wait_events(events, what, |all| done(all.last().unwrap_or(&Value::Null))).await;
        }

        /// Wait until the last event has this setup state.
        async fn wait_state(events: &TestRemote, state: &str) {
            wait_last(events, &format!("state {state}"), |e| e["state"] == state).await;
        }

        /// Wait until the last event shows the page again with the error `INVALID_INPUT`.
        async fn wait_invalid(events: &TestRemote) {
            wait_last(events, "INVALID_INPUT", |e| e["error"] == "INVALID_INPUT").await;
        }

        /// Wait until the last setup event is a page with the field `id`.
        async fn wait_page(events: &TestRemote, id: &str) {
            wait_last(events, &format!("page with {id}"), |event| {
                event["require_user_action"]["input"]["settings"]
                    .as_array()
                    .is_some_and(|fields| fields.iter().any(|f| f["id"] == id))
            })
            .await;
        }

        /// The number of entities of the receiver of [`PYTHON_CONFIG`], which is in telnet mode.
        const PYTHON_ENTITIES: usize = 71;

        const PYTHON_CONFIG: &str = r#"[{"id": "SERIAL0000001", "name": "AVR", "address": "192.0.2.6", "support_sound_mode": true, "show_all_inputs": false, "use_telnet": true, "update_audyssey": false, "zone2": false, "zone3": false, "volume_step": 1.0, "timeout": 2000, "is_denon": true, "is_dirac_supported": true}]"#;

        /// The ids of the available entities.
        async fn entity_ids(controller: &Addr<Controller>) -> Vec<String> {
            controller.send(AvailableEntityIds).await.expect("send")
        }

        /// Send a request of the Remote `a` and give its response. `None` if the controller sent
        /// the response to the Remote.
        async fn request(
            controller: &Addr<Controller>,
            request: R2Request,
            msg_data: Option<Value>,
        ) -> Result<Option<uc_api::ws::WsMessage>, crate::errors::ServiceError> {
            crate::controller::test_util::request(controller, "a", request, msg_data).await
        }

        #[actix::test]
        async fn entity_requests_work_during_a_setup() {
            use_closed_port();
            let controller = controller("requests-in-setup", Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            let data = available_entities(&controller, &events, None).await;
            assert_eq!(
                PYTHON_ENTITIES,
                data["available_entities"].as_array().expect("list").len()
            );
        }

        #[actix::test]
        async fn the_first_page_has_the_number_of_configured_devices() {
            use_closed_port();
            let controller = controller("first-page-count", Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", false))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "restore_from_backup").await;
            let event = last(&events);
            let text = event["require_user_action"]["input"]["settings"][0]["field"]["label"]
                ["value"]["en"]
                .as_str()
                .expect("text");
            assert!(
                text.contains("replaces the 1 configured device when"),
                "{text}"
            );
        }

        #[actix::test]
        async fn an_aborted_first_setup_keeps_the_receivers() {
            use_closed_port();
            let controller = controller("abort-first-setup", Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", false))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "restore_from_backup").await;
            controller
                .send(crate::controller::handler::AbortDriverSetup {
                    ws_id: "a".into(),
                    timeout: false,
                })
                .await
                .expect("send");
            // Time for a removal that must not come.
            pause().await;
            assert_eq!(PYTHON_ENTITIES, entity_ids(&controller).await.len());
        }

        #[actix::test]
        async fn the_filter_gives_only_one_entity_type() {
            use_closed_port();
            let controller = controller("filter", Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            let filter = json!({ "filter": { "entity_type": "media_player" } });
            let data = available_entities(&controller, &events, Some(filter)).await;
            assert_eq!(json!("media_player"), data["filter"]["entity_type"]);
            assert_eq!(
                1,
                data["available_entities"].as_array().expect("list").len()
            );
        }

        #[actix::test]
        async fn subscribe_and_unsubscribe_without_ids_mean_all_entities() {
            use_closed_port();
            let controller = controller("subscribe-all", Some(PYTHON_CONFIG));
            connect(&controller, "a").await;
            let subscribes_all = async || controller.send(SubscribesAll("a")).await.expect("send");
            request(&controller, R2Request::SubscribeEvents, Some(json!({})))
                .await
                .expect("subscribe");
            assert!(subscribes_all().await);
            // An empty list unsubscribes nothing.
            let none = json!({ "entity_ids": [] });
            request(&controller, R2Request::UnsubscribeEvents, Some(none))
                .await
                .expect("unsubscribe");
            assert!(subscribes_all().await);
            request(&controller, R2Request::UnsubscribeEvents, Some(json!({})))
                .await
                .expect("unsubscribe");
            assert!(!subscribes_all().await);
            assert_eq!(0, controller.send(Subscribed("a")).await.expect("send"));
            // An empty list subscribes all entities.
            let all = json!({ "entity_ids": [] });
            request(&controller, R2Request::SubscribeEvents, Some(all))
                .await
                .expect("subscribe");
            assert!(subscribes_all().await);
        }

        #[actix::test]
        async fn a_python_configuration_gives_the_python_entities() {
            use_closed_port();
            let controller = controller("python-config", Some(PYTHON_CONFIG));
            connect(&controller, "a").await;
            let ids = entity_ids(&controller).await;
            // The 42 entities of the Python integration (media player, remote, 11 selects and 29
            // sensors), and 29 more: 6 selects, 6 switches, 2 numbers and 15 sensors. Before the
            // first connect `CommApiVers` and the tuner are not known, so the 12 sensors of older
            // receivers and the network favorite and tuner preset selects are there too.
            assert_eq!(PYTHON_ENTITIES, ids.len());
            for id in [
                "media_player.SERIAL0000001",
                "remote.SERIAL0000001",
                "select.dirac_filter.SERIAL0000001",
                "sensor.video_hdmi_signal_in.SERIAL0000001",
            ] {
                assert!(ids.iter().any(|i| i == id), "{id}");
            }
        }

        #[actix::test]
        async fn invalid_input_shows_the_page_again() {
            let controller = controller("invalid-input", None);
            let events = connect(&controller, "a").await;
            connect(&controller, "b").await;
            controller
                .send(start_setup("a", false))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "restore_from_backup").await;
            assert_eq!(json!("WAIT_USER_ACTION"), last(&events)["state"]);
            assert_eq!(
                json!("restore_from_backup"),
                last(&events)["require_user_action"]["input"]["settings"][1]["id"]
            );

            // Another Remote cannot send input.
            assert!(
                controller
                    .send(values("b", &[("address", "")]))
                    .await
                    .expect("send")
                    .is_err()
            );

            // Continue without a restore.
            controller
                .send(values("a", &[("restore_from_backup", "false")]))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "address").await;
            assert_eq!(
                json!("address"),
                last(&events)["require_user_action"]["input"]["settings"][1]["id"]
            );

            // An address with a space is not valid.
            controller
                .send(values("a", &[("address", "not an address")]))
                .await
                .expect("send")
                .expect("ok");
            wait_invalid(&events).await;
            let event = last(&events);
            assert_eq!(json!("WAIT_USER_ACTION"), event["state"]);
            assert_eq!(json!("INVALID_INPUT"), event["error"]);
            assert!(event["require_user_action"]["input"].is_object());

            // The setup still waits for input.
            controller
                .send(values("a", &[("address", "also not valid")]))
                .await
                .expect("send")
                .expect("ok");

            // A disconnect of the owner ends the setup, so another Remote can start one.
            controller
                .send(R2SessionDisconnect { id: "a".into() })
                .await
                .expect("send");
            controller
                .send(start_setup("b", false))
                .await
                .expect("send")
                .expect("setup started");
        }

        #[actix::test]
        async fn invalid_restore_data_is_rejected_without_echo() {
            let controller = controller("restore", None);
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", false))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "restore_from_backup").await;

            controller
                .send(values("a", &[("restore_from_backup", "true")]))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "restore_data").await;
            assert_eq!(
                json!("restore_data"),
                last(&events)["require_user_action"]["input"]["settings"][1]["id"]
            );

            controller
                .send(values("a", &[("restore_data", "secret-not-a-backup")]))
                .await
                .expect("send")
                .expect("ok");
            wait_invalid(&events).await;
            let event = last(&events);
            assert_eq!(json!("INVALID_INPUT"), event["error"]);
            assert!(!event.to_string().contains("secret-not-a-backup"));
            assert_eq!(
                json!("restore_data"),
                event["require_user_action"]["input"]["settings"][1]["id"]
            );
        }

        #[actix::test]
        async fn restore_replaces_the_receivers() {
            use_closed_port();
            let controller = controller("restore-valid", None);
            let events = connect(&controller, "a").await;
            let devices: Vec<DeviceConfig> = serde_json::from_str(PYTHON_CONFIG).expect("devices");
            let backup = backup_json(&devices.iter().collect::<Vec<_>>()).expect("backup");
            controller
                .send(start_setup("a", false))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "restore_from_backup").await;
            controller
                .send(values("a", &[("restore_from_backup", "true")]))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "restore_data").await;
            controller
                .send(values("a", &[("restore_data", &backup)]))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            assert_eq!(PYTHON_ENTITIES, entity_ids(&controller).await.len());
        }

        /// The states that the Remote `a` gets when it asks for them.
        async fn entity_states(controller: &Addr<Controller>, remote: &TestRemote) -> Vec<String> {
            crate::controller::test_util::entity_states(controller, remote).await
        }

        #[actix::test]
        async fn entities_that_go_away_are_forgotten() {
            use_closed_port();
            let controller = controller("purge", Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            until_cached(&controller, PYTHON_ENTITIES).await;
            assert_eq!(
                PYTHON_ENTITIES,
                entity_states(&controller, &events).await.len()
            );
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(values(
                    "a",
                    &[("choice", "SERIAL0000001"), ("action", "configure")],
                ))
                .await
                .expect("send")
                .expect("ok");
            // The page comes after the Dirac question. Nothing answers it, so the page shows the
            // saved values.
            wait_page(&events, "connection_mode").await;
            // A configuration without the receiver type, HTTP only: the media player, the remote,
            // 6 selects and 7 sensors.
            controller
                .send(values(
                    "a",
                    &[("address", "192.0.2.6"), ("connection_mode", "use_http")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            assert_eq!(15, entity_states(&controller, &events).await.len());
        }

        /// The answer `req_id` comes before the first setup event.
        fn assert_ack_first(events: &TestRemote, req_id: u32) {
            let ack = events
                .position(|m| m["kind"] == "resp" && m["req_id"] == req_id)
                .expect("ack");
            let event = events
                .position(|m| m["msg"] == "driver_setup_change")
                .expect("event");
            assert!(ack < event, "ack {ack}, event {event}");
        }

        #[actix::test]
        async fn setup_answers_come_before_the_setup_events() {
            use_closed_port();
            let controller = controller("setup-ack", None);
            let events = connect(&controller, "a").await;
            let start = R2RequestMsg {
                ws_id: "a".into(),
                req_id: 5,
                request: R2Request::SetupDriver,
                msg_data: Some(json!({ "reconfigure": false, "setup_data": {} })),
            };
            let answer = controller.send(start).await.expect("send").expect("ok");
            assert!(answer.is_none(), "the controller sends the answer");
            wait_page(&events, "restore_from_backup").await;
            assert_ack_first(&events, 5);

            events.clear();
            let input = R2RequestMsg {
                ws_id: "a".into(),
                req_id: 6,
                request: R2Request::SetDriverUserData,
                msg_data: Some(json!({ "input_values": { "restore_from_backup": "false" } })),
            };
            let answer = controller.send(input).await.expect("send").expect("ok");
            assert!(answer.is_none(), "the controller sends the answer");
            wait_page(&events, "address").await;
            assert_ack_first(&events, 6);
        }

        /// Removes the active setup step.
        #[derive(actix::Message)]
        #[rtype(result = "()")]
        struct ClearSetupStep;

        impl actix::Handler<ClearSetupStep> for Controller {
            type Result = ();
            fn handle(&mut self, _: ClearSetupStep, _: &mut actix::Context<Self>) {
                self.setup = None;
            }
        }

        fn user_data(req_id: u32) -> R2RequestMsg {
            R2RequestMsg {
                ws_id: "a".into(),
                req_id,
                request: R2Request::SetDriverUserData,
                msg_data: Some(json!({ "input_values": { "restore_from_backup": "false" } })),
            }
        }

        #[actix::test]
        async fn user_data_without_a_setup_step_is_answered_and_ends_the_setup() {
            use_closed_port();
            let controller = controller("setup-no-step", None);
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", false))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "restore_from_backup").await;
            controller.send(ClearSetupStep).await.expect("send");
            events.clear();

            let answer = controller
                .send(user_data(7))
                .await
                .expect("send")
                .expect("ok");
            assert!(answer.is_none(), "the controller sends the answer");
            wait_state(&events, "ERROR").await;
            assert_ack_first(&events, 7);
            assert_eq!(
                events.position(|m| m["kind"] == "resp" && m["req_id"] == 7),
                events.position(|m| m["kind"] == "resp" && m["req_id"] == 7 && m["code"] == 200),
                "the first answer has code 200"
            );
        }

        #[actix::test]
        async fn user_data_without_a_setup_flow_gets_no_acknowledgment() {
            use_closed_port();
            let controller = controller("setup-no-flow", None);
            let events = connect(&controller, "a").await;
            let answer = controller.send(user_data(8)).await.expect("send");
            assert!(answer.is_err(), "{answer:?}");
            settle(&controller, &[&events]).await;
            assert_eq!(None, events.position(|m| m["kind"] == "resp"));
        }

        async fn subscribe(controller: &Addr<Controller>, ws_id: &str, ids: &[String]) {
            let msg = R2RequestMsg {
                ws_id: ws_id.into(),
                req_id: 3,
                request: R2Request::SubscribeEvents,
                msg_data: Some(json!({ "entity_ids": ids })),
            };
            controller.send(msg).await.expect("send").expect("ok");
        }

        #[actix::test]
        async fn a_new_session_gets_the_states_only_with_get_entity_states() {
            use_closed_port();
            let controller = controller("subscribe", Some(PYTHON_CONFIG));
            let changes = connect(&controller, "a").await;
            until_cached(&controller, PYTHON_ENTITIES).await;
            let (rest, first): (Vec<String>, Vec<String>) = entity_ids(&controller)
                .await
                .into_iter()
                .partition(|id| id.starts_with("media_player."));
            // The start of a session: one event per entity can fill the event queue of the Remote.
            subscribe(&controller, "a", &first).await;
            assert_eq!(0, changes.filter("entity_change").len());
            assert_eq!(
                first.len(),
                entity_states(&controller, &changes).await.len()
            );
            // An entity that is added later gets its state at once.
            subscribe(&controller, "a", &rest).await;
            assert_eq!(1, changes.filter("entity_change").len());
        }

        #[actix::test]
        async fn a_receiver_can_be_removed() {
            use_closed_port();
            let controller = controller("remove", Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            let actor = controller
                .send(GetDeviceAddr("SERIAL0000001"))
                .await
                .expect("send")
                .expect("actor");
            subscribe(&controller, "a", &["media_player.SERIAL0000001".into()]).await;
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            // The page lists the receiver with its serial number.
            assert_eq!(
                json!("SERIAL0000001"),
                last(&events)["require_user_action"]["input"]["settings"][0]["field"]["dropdown"]["value"]
            );
            controller
                .send(values(
                    "a",
                    &[("choice", "SERIAL0000001"), ("action", "remove")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            assert_eq!(0, entity_ids(&controller).await.len());
            // Only the Remote changes its subscriptions.
            assert_eq!(1, controller.send(Subscribed("a")).await.expect("send"));
            wait_stopped(&controller, &actor).await;
            assert_eq!(json!([]), config_file("remove"));
        }

        /// Make each write of `config.json` of the test `name` fail: the temporary file cannot be
        /// made.
        fn block_config_writes(name: &str) {
            let tmp = test_dir(name).join("config.json.tmp");
            std::fs::create_dir_all(&tmp).expect("dir");
            std::fs::write(tmp.join("x"), b"x").expect("file");
        }

        #[actix::test]
        async fn a_failed_write_of_a_removal_keeps_the_receiver() {
            use_closed_port();
            let controller = controller("remove-write-fails", Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            block_config_writes("remove-write-fails");
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(values(
                    "a",
                    &[("choice", "SERIAL0000001"), ("action", "remove")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "ERROR").await;
            assert_eq!(json!("OTHER"), last(&events)["error"]);
            assert_eq!(PYTHON_ENTITIES, entity_ids(&controller).await.len());
            let actor = controller
                .send(GetDeviceAddr("SERIAL0000001"))
                .await
                .expect("send")
                .expect("actor");
            assert!(actor.connected());
            controller.send(FlushStore).await.expect("send");
            assert_eq!(
                json!("SERIAL0000001"),
                config_file("remove-write-fails")[0]["id"]
            );
        }

        #[actix::test]
        async fn a_failed_write_of_the_options_keeps_the_configuration() {
            use_closed_port();
            let controller = controller("configure-write-fails", Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            block_config_writes("configure-write-fails");
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(values(
                    "a",
                    &[("choice", "SERIAL0000001"), ("action", "configure")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "connection_mode").await;
            controller
                .send(values(
                    "a",
                    &[("address", "192.0.2.7"), ("connection_mode", "use_http")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "ERROR").await;
            assert_eq!(json!("OTHER"), last(&events)["error"]);
            // HTTP mode would have 15 entities.
            assert_eq!(PYTHON_ENTITIES, entity_ids(&controller).await.len());
            let cfg = controller
                .send(DeviceCfg("SERIAL0000001"))
                .await
                .expect("send")
                .expect("device");
            assert!(cfg.use_telnet);
            assert_eq!("192.0.2.6", cfg.address);
        }

        /// Open the options of the Python receiver and save them with `address`. The setup must
        /// end with OK. Gives the address that the page showed and the configuration after the
        /// save.
        async fn configure_address(
            controller: &Addr<Controller>,
            events: &TestRemote,
            address: &str,
        ) -> (Value, DeviceConfig) {
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(events, "action").await;
            controller
                .send(values(
                    "a",
                    &[("choice", "SERIAL0000001"), ("action", "configure")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_page(events, "connection_mode").await;
            let page = last(events);
            let shown =
                page["require_user_action"]["input"]["settings"][0]["field"]["text"]["value"]
                    .clone();
            controller
                .send(values("a", &[("address", address)]))
                .await
                .expect("send")
                .expect("ok");
            wait_state(events, "OK").await;
            controller.send(FlushStore).await.expect("send");
            let cfg = controller
                .send(DeviceCfg("SERIAL0000001"))
                .await
                .expect("send")
                .expect("device");
            (shown, cfg)
        }

        #[actix::test]
        async fn the_options_store_a_host_name_with_its_ip_address() {
            use_closed_port();
            let name = "configure-host-name";
            let controller = controller(name, Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            resolve_to(&["127.0.0.1"]);
            let (shown, cfg) = configure_address(&controller, &events, "localhost").await;
            assert_eq!(json!("192.0.2.6"), shown);
            assert_eq!(
                ("127.0.0.1", Some("localhost")),
                (cfg.address.as_str(), cfg.host.as_deref())
            );
            assert_eq!(json!("localhost"), config_file(name)[0]["host"]);
            assert_eq!(json!("127.0.0.1"), config_file(name)[0]["address"]);
            // The page shows the host name. Unchanged, it keeps both.
            let (shown, cfg) = configure_address(&controller, &events, "localhost").await;
            assert_eq!(json!("localhost"), shown);
            assert_eq!(
                ("127.0.0.1", Some("localhost")),
                (cfg.address.as_str(), cfg.host.as_deref())
            );
            // A host name that cannot be resolved is stored as the address too.
            resolve_to(&[]);
            let (_, cfg) = configure_address(&controller, &events, "receiver.invalid").await;
            assert_eq!(
                ("receiver.invalid", Some("receiver.invalid")),
                (cfg.address.as_str(), cfg.host.as_deref())
            );
            // An IP address removes the host name.
            let (_, cfg) = configure_address(&controller, &events, "[::1]").await;
            assert_eq!(("::1", None), (cfg.address.as_str(), cfg.host.as_deref()));
            assert_eq!(None, config_file(name)[0].get("host"));
        }

        #[actix::test]
        async fn invalid_config_mode_input_does_not_change_the_debug_log() {
            use_closed_port();
            let name = "config-mode-debug-log";
            let controller = controller(name, None);
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_state(&events, "WAIT_USER_ACTION").await;
            let settings = test_dir(name).join("settings.json");
            for action in ["unknown", "remove", "configure", "backup"] {
                events.clear();
                controller
                    .send(values(
                        "a",
                        &[
                            ("choice", "NOT_CONFIGURED"),
                            ("action", action),
                            ("debug_log", "true"),
                        ],
                    ))
                    .await
                    .expect("send")
                    .expect("ok");
                wait_state(&events, "WAIT_USER_ACTION").await;
                let event = last(&events);
                assert_eq!(json!("INVALID_INPUT"), event["error"], "{action}");
                let field = event["require_user_action"]["input"]["settings"]
                    .as_array()
                    .expect("fields")
                    .iter()
                    .find(|f| f["id"] == "debug_log")
                    .cloned()
                    .expect("debug_log field");
                assert_eq!(
                    json!(false),
                    field["field"]["checkbox"]["value"],
                    "{action}"
                );
                controller.send(FlushStore).await.expect("send");
                assert!(!settings.exists(), "{action}");
            }
            // Valid input saves it.
            controller
                .send(values(
                    "a",
                    &[("action", "settings"), ("debug_log", "true")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            controller.send(FlushStore).await.expect("send");
            let saved: Value =
                serde_json::from_str(&std::fs::read_to_string(&settings).expect("settings"))
                    .expect("json");
            assert_eq!(json!(true), saved["debug_log"]);
        }

        /// The text of the invalid input answer for an action of the configuration mode page.
        #[derive(actix::Message)]
        #[rtype(result = "Option<String>")]
        struct CheckAction(String);

        impl actix::Handler<CheckAction> for Controller {
            type Result = Option<String>;
            fn handle(&mut self, msg: CheckAction, _: &mut actix::Context<Self>) -> Self::Result {
                match self.check_config_action(&msg.0, "") {
                    Err(InputError::Invalid(_, message)) => Some(message),
                    _ => None,
                }
            }
        }

        #[actix::test]
        async fn an_unknown_action_is_cut_and_on_one_line_in_the_answer() {
            let controller = controller("unknown-action", None);
            let text = |action: String| {
                let controller = controller.clone();
                async move { controller.send(CheckAction(action)).await.expect("send") }
            };
            assert_eq!(
                Some(r#"Unknown action: "a\nb""#),
                text("a\nb".into()).await.as_deref()
            );
            assert_eq!(
                Some(format!(r#"Unknown action: "{}"..."#, "x".repeat(100))),
                text("x".repeat(60_000)).await
            );
            assert_eq!(None, text("settings".into()).await);
        }

        /// The configuration of a device in memory.
        #[derive(actix::Message)]
        #[rtype(result = "Option<DeviceConfig>")]
        struct DeviceCfg(&'static str);

        impl actix::Handler<DeviceCfg> for Controller {
            type Result = Option<DeviceConfig>;
            fn handle(&mut self, msg: DeviceCfg, _: &mut actix::Context<Self>) -> Self::Result {
                self.devices.get(msg.0).map(|d| d.cfg.clone())
            }
        }

        /// Starts the save of `change` and then runs `during` while the write runs.
        #[derive(actix::Message)]
        #[rtype(result = "()")]
        struct ChangeDuringWrite {
            change: DeviceChange,
            during: fn(&mut Controller, &mut actix::Context<Controller>),
        }

        impl actix::Handler<ChangeDuringWrite> for Controller {
            type Result = ();
            fn handle(&mut self, msg: ChangeDuringWrite, ctx: &mut actix::Context<Self>) {
                self.apply_after_save("a".into(), msg.change, ctx);
                (msg.during)(self, ctx);
            }
        }

        /// Set the options of the Python receiver to HTTP mode.
        fn to_http() -> DeviceChange {
            DeviceChange::Configure {
                key: "SERIAL0000001".into(),
                address: Some(Entered::ip("192.0.2.7".into())),
                options: Options {
                    use_telnet: false,
                    ..super::options()
                },
                probe: None,
            }
        }

        /// Wait until the device has this configuration in memory, then until the store has
        /// done all queued writes.
        async fn wait_cfg(
            controller: &Addr<Controller>,
            key: &'static str,
            done: impl Fn(Option<&DeviceConfig>) -> bool,
        ) {
            until_async(
                "the configuration change",
                || async { controller.send(DeviceCfg(key)).await.expect("send") },
                |cfg| done(cfg.as_ref()),
            )
            .await;
            controller.send(FlushStore).await.expect("send");
        }

        #[actix::test]
        async fn the_options_keep_what_changed_during_the_write() {
            use_closed_port();
            let name = "configure-keeps-changes";
            let controller = controller(name, Some(PYTHON_CONFIG));
            controller
                .send(ChangeDuringWrite {
                    change: to_http(),
                    // As a device actor reports names: the controller saves them.
                    during: |act, _| {
                        let device = act.devices.get_mut("SERIAL0000001").expect("device");
                        device.cfg.network_favorite_names = vec!["Radio".into()];
                        act.queue_devices().expect("queue");
                    },
                })
                .await
                .expect("send");
            wait_cfg(&controller, "SERIAL0000001", |cfg| {
                cfg.is_some_and(|c| !c.use_telnet)
            })
            .await;
            let cfg = controller
                .send(DeviceCfg("SERIAL0000001"))
                .await
                .expect("send")
                .expect("device");
            assert_eq!("192.0.2.7", cfg.address);
            assert_eq!(vec!["Radio".to_owned()], cfg.network_favorite_names);
            let file = &config_file(name)[0];
            assert_eq!(json!(false), file["use_telnet"]);
            assert_eq!(json!("192.0.2.7"), file["address"]);
            assert_eq!(json!(["Radio"]), file["network_favorite_names"]);
        }

        #[actix::test]
        async fn the_options_do_not_add_a_receiver_that_was_removed_during_the_write() {
            use_closed_port();
            let name = "configure-removed";
            let controller = controller(name, Some(PYTHON_CONFIG));
            controller
                .send(ChangeDuringWrite {
                    change: to_http(),
                    during: |act, _| {
                        act.remove_device("SERIAL0000001");
                    },
                })
                .await
                .expect("send");
            // The file has the receiver until the change is applied and the file is written
            // again.
            until_async(
                "the file written again",
                || async {
                    controller.send(FlushStore).await.expect("send");
                    config_file(name)
                },
                |file| *file == json!([]),
            )
            .await;
            assert!(
                controller
                    .send(DeviceCfg("SERIAL0000001"))
                    .await
                    .expect("send")
                    .is_none()
            );
        }

        #[actix::test]
        async fn an_update_does_not_add_a_receiver_that_was_removed_during_the_write() {
            use_closed_port();
            let name = "update-removed";
            let controller = controller(name, Some(PYTHON_CONFIG));
            let mut cfg = python_device();
            cfg.address = "192.0.2.7".into();
            controller
                .send(ChangeDuringWrite {
                    change: DeviceChange::Add {
                        cfg: Box::new(cfg),
                        update: true,
                        replace: false,
                        probe: None,
                    },
                    during: |act, _| {
                        act.remove_device("SERIAL0000001");
                    },
                })
                .await
                .expect("send");
            // The file has the updated receiver until the change is applied and the file is
            // written again.
            until_async(
                "the file written again",
                || async {
                    controller.send(FlushStore).await.expect("send");
                    config_file(name)
                },
                |file| *file == json!([]),
            )
            .await;
            assert!(controller_cfg(&controller, "SERIAL0000001").await.is_none());
        }

        #[actix::test]
        async fn a_change_is_applied_when_the_setup_ends_during_the_write() {
            use_closed_port();
            let name = "remove-after-abort";
            let controller = controller(name, Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(ChangeDuringWrite {
                    change: DeviceChange::Remove("SERIAL0000001".into()),
                    during: |act, ctx| act.abort_setup("a", false, ctx),
                })
                .await
                .expect("send");
            wait_cfg(&controller, "SERIAL0000001", |cfg| cfg.is_none()).await;
            assert_eq!(json!([]), config_file(name));
            assert_eq!(0, entity_ids(&controller).await.len());
            // Time for an end event that must not come: the aborted flow gets none.
            pause().await;
            assert_eq!(json!("WAIT_USER_ACTION"), last(&events)["state"]);
        }

        #[actix::test]
        async fn a_change_of_an_old_flow_does_not_end_a_new_flow() {
            use_closed_port();
            let name = "remove-then-new-setup";
            let controller = controller(name, Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(ChangeDuringWrite {
                    change: DeviceChange::Remove("SERIAL0000001".into()),
                    during: |act, ctx| {
                        act.abort_setup("a", false, ctx);
                        actix::Handler::handle(act, start_setup("a", true), ctx)
                            .expect("setup started");
                    },
                })
                .await
                .expect("send");
            wait_cfg(&controller, "SERIAL0000001", |cfg| cfg.is_none()).await;
            // The page of the new flow.
            wait_events(&events, "second page", |all| {
                all.iter()
                    .filter(|e| e["state"] == "WAIT_USER_ACTION")
                    .count()
                    >= 2
            })
            .await;
            // Time for an end event that must not come.
            pause().await;
            let states: Vec<Value> = events
                .filter("driver_setup_change")
                .iter()
                .map(|e| e["state"].clone())
                .collect();
            assert!(!states.contains(&json!("OK")), "{states:?}");
            assert_eq!(Some(&json!("WAIT_USER_ACTION")), states.last());
            // The new flow still takes input.
            controller
                .send(values("a", &[("action", "settings")]))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
        }

        /// True if the driver state is `Running`.
        #[derive(actix::Message)]
        #[rtype(result = "bool")]
        struct IsRunning;

        impl actix::Handler<IsRunning> for Controller {
            type Result = bool;
            fn handle(&mut self, _: IsRunning, _: &mut actix::Context<Self>) -> bool {
                is_running(self)
            }
        }

        /// True if the driver state is `Running`.
        fn is_running(controller: &Controller) -> bool {
            matches!(
                controller.machine.state(),
                crate::controller::operation_mode::State::Running
            )
        }

        /// The receiver of [`PYTHON_CONFIG`].
        fn python_device() -> DeviceConfig {
            let mut devices: Vec<DeviceConfig> =
                serde_json::from_str(PYTHON_CONFIG).expect("devices");
            devices.remove(0)
        }

        #[actix::test]
        async fn a_receiver_added_when_the_first_setup_ends_during_the_write_sets_the_driver_running()
         {
            use_closed_port();
            let name = "add-after-abort";
            let controller = controller(name, None);
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", false))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "restore_from_backup").await;
            controller
                .send(ChangeDuringWrite {
                    change: DeviceChange::Add {
                        cfg: Box::new(python_device()),
                        update: false,
                        replace: true,
                        probe: None,
                    },
                    during: |act, ctx| {
                        act.abort_setup("a", false, ctx);
                        assert!(!is_running(act));
                    },
                })
                .await
                .expect("send");
            wait_cfg(&controller, "SERIAL0000001", |cfg| cfg.is_some()).await;
            assert!(controller.send(IsRunning).await.expect("send"));
            assert_eq!(json!("SERIAL0000001"), config_file(name)[0]["id"]);
        }

        #[actix::test]
        async fn a_failed_write_of_a_restore_keeps_the_receivers() {
            use_closed_port();
            let name = "restore-write-fails";
            let controller = controller(name, Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            let mut other = python_device();
            other.id = "OTHER0000001".into();
            let backup = backup_json(&[&other]).expect("backup");
            block_config_writes(name);
            controller
                .send(start_setup("a", false))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "restore_from_backup").await;
            controller
                .send(values("a", &[("restore_from_backup", "true")]))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "restore_data").await;
            controller
                .send(values("a", &[("restore_data", &backup)]))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "ERROR").await;
            assert_eq!(json!("OTHER"), last(&events)["error"]);
            assert!(controller_cfg(&controller, "SERIAL0000001").await.is_some());
            assert!(controller_cfg(&controller, "OTHER0000001").await.is_none());
            controller.send(FlushStore).await.expect("send");
            assert_eq!(json!("SERIAL0000001"), config_file(name)[0]["id"]);
        }

        /// The configuration of a device in memory.
        async fn controller_cfg(
            controller: &Addr<Controller>,
            key: &'static str,
        ) -> Option<DeviceConfig> {
            controller.send(DeviceCfg(key)).await.expect("send")
        }

        #[actix::test]
        async fn an_updated_receiver_keeps_the_names_reported_during_the_write() {
            use_closed_port();
            let name = "update-keeps-names";
            let controller = controller(name, Some(PYTHON_CONFIG));
            let mut cfg = python_device();
            cfg.address = "192.0.2.7".into();
            controller
                .send(ChangeDuringWrite {
                    change: DeviceChange::Add {
                        cfg: Box::new(cfg),
                        update: true,
                        replace: false,
                        probe: None,
                    },
                    during: |act, _| {
                        let device = act.devices.get_mut("SERIAL0000001").expect("device");
                        device.cfg.network_favorite_names = vec!["Radio".into()];
                        act.queue_devices().expect("queue");
                    },
                })
                .await
                .expect("send");
            wait_cfg(&controller, "SERIAL0000001", |cfg| {
                cfg.is_some_and(|c| c.address == "192.0.2.7")
            })
            .await;
            let cfg = controller_cfg(&controller, "SERIAL0000001")
                .await
                .expect("device");
            assert_eq!(vec!["Radio".to_owned()], cfg.network_favorite_names);
            let file = &config_file(name)[0];
            assert_eq!(json!("192.0.2.7"), file["address"]);
            assert_eq!(json!(["Radio"]), file["network_favorite_names"]);
        }

        /// The address of the fake receiver in the setup.
        const FAKE_HOST: &str = "127.0.0.1";

        /// A fake receiver at [`FAKE_HOST`]. Its telnet port does not answer.
        async fn fake_receiver() -> crate::test_support::Fake {
            fake_receiver_from(crate::test_support::Fake::start(true).await)
        }

        /// All receivers on this thread use the fake receiver, also the configured ones. The search
        /// finds nothing.
        fn fake_receiver_from(http: crate::test_support::Fake) -> crate::test_support::Fake {
            let port = http.port();
            let setup: crate::device::discovery::TestBuilder = std::rc::Rc::new(move |_, _| {
                crate::test_support::test_builder(port, 1, denon_marantz::Avr::builder(FAKE_HOST))
            });
            crate::device::discovery::TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
            crate::device::discovery::TEST_DISCOVERY
                .with(|slot| *slot.borrow_mut() = Some(Vec::new()));
            http
        }

        /// Start the setup and give the address of the fake receiver. `reconfigure` keeps the
        /// configured receivers.
        async fn setup_fake(controller: &Addr<Controller>, events: &TestRemote, reconfigure: bool) {
            setup_fake_at(controller, events, reconfigure, FAKE_HOST).await;
        }

        /// As [`setup_fake`], with this address.
        async fn setup_fake_at(
            controller: &Addr<Controller>,
            events: &TestRemote,
            reconfigure: bool,
            address: &str,
        ) {
            controller
                .send(start_setup("a", reconfigure))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(
                events,
                if reconfigure {
                    "action"
                } else {
                    "restore_from_backup"
                },
            )
            .await;
            let first = if reconfigure {
                ("action", "add")
            } else {
                ("restore_from_backup", "false")
            };
            controller
                .send(values("a", &[first]))
                .await
                .expect("send")
                .expect("ok");
            wait_page(events, "address").await;
            controller
                .send(values("a", &[("address", address)]))
                .await
                .expect("send")
                .expect("ok");
            let address_page = |event: &Value| {
                event["require_user_action"]["input"]["settings"][1]["id"] == "address"
            };
            wait_last(events, "an answer to the address", |event| {
                !address_page(event)
            })
            .await;
        }

        /// A fake receiver at [`FAKE_HOST`] with a telnet port. The main zone is on while `on`
        /// is true. The receiver has no vertical stretch.
        async fn fake_receiver_with_telnet(
            on: std::sync::Arc<std::sync::atomic::AtomicBool>,
        ) -> (crate::test_support::Fake, crate::test_support::FakeTelnet) {
            use std::sync::atomic::Ordering;
            fake_receiver_answering(move |line| {
                let on = on.load(Ordering::SeqCst);
                match line {
                    "ZM?" if on => vec!["ZMON".into()],
                    "ZM?" => vec!["ZMOFF".into()],
                    "PW?" if on => vec!["PWON".into()],
                    "PW?" => vec!["PWSTANDBY".into()],
                    "VSVST ?" => Vec::new(),
                    line if line.ends_with('?') => {
                        vec![denon_marantz::proto::telnet::answer_prefix(line).to_owned()]
                    }
                    _ => Vec::new(),
                }
            })
            .await
        }

        /// A fake receiver at [`FAKE_HOST`] whose telnet port gives `answers` for a line.
        async fn fake_receiver_answering(
            answers: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
        ) -> (crate::test_support::Fake, crate::test_support::FakeTelnet) {
            let http = crate::test_support::Fake::start(true).await;
            let telnet = crate::test_support::FakeTelnet::start(answers).await;
            let (port, telnet_port) = (http.port(), telnet.port);
            let setup: crate::device::discovery::TestBuilder = std::rc::Rc::new(move |_, _| {
                crate::test_support::test_builder(
                    port,
                    telnet_port,
                    denon_marantz::Avr::builder(FAKE_HOST),
                )
            });
            crate::device::discovery::TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
            crate::device::discovery::TEST_DISCOVERY
                .with(|slot| *slot.borrow_mut() = Some(Vec::new()));
            (http, telnet)
        }

        /// Choose the fake receiver with telnet.
        async fn choose_with_telnet(controller: &Addr<Controller>) {
            controller
                .send(values(
                    "a",
                    &[("choice", FAKE_HOST), ("connection_mode", "use_telnet")],
                ))
                .await
                .expect("send")
                .expect("ok");
        }

        /// Whether the saved configuration has a probe that found the vertical stretch missing.
        /// `None` without a probe.
        fn saved_absent(name: &str) -> Option<bool> {
            config_file(name)[0].get("probe").map(|probe| {
                probe["absent"]
                    .as_array()
                    .is_some_and(|absent| absent.contains(&json!("VSVST ?")))
            })
        }

        /// Wait until the saved configuration has a probe with the number `number`. The device
        /// actor stores the probe of the own connection of the setup after the change.
        async fn until_saved_probe(controller: &Addr<Controller>, name: &str, number: u64) {
            until_async(
                &format!("saved probe number {number}"),
                || async {
                    controller.send(FlushStore).await.expect("send");
                    config_file(name)[0]["probe"]["number"].as_u64()
                },
                |saved| *saved == Some(number),
            )
            .await;
        }

        #[actix::test]
        async fn the_setup_probes_the_receiver() {
            let on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            let (_http, _telnet) = fake_receiver_with_telnet(on).await;
            let controller = controller("probe-on", None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            choose_with_telnet(&controller).await;
            wait_state(&events, "OK").await;
            // The new device actor numbers the probe of the own connection: it is the first.
            until_saved_probe(&controller, "probe-on", 1).await;
            assert_eq!(Some(true), saved_absent("probe-on"));
        }

        #[actix::test]
        async fn the_own_probe_of_the_setup_has_the_heos_version() {
            use crate::controller::test_util::GetDeviceAddr;
            use crate::test_support::{FakeHeos, HEOS_VERSION, HeosItem};
            let heos = FakeHeos::start(FAKE_HOST, HeosItem::song()).await;
            crate::device::heos::TEST_HEOS.with(|slot| slot.set(Some(heos.config())));
            let on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            let (_http, _telnet) = fake_receiver_with_telnet(on).await;
            let name = "probe-heos";
            let controller = controller(name, None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            choose_with_telnet(&controller).await;
            wait_state(&events, "OK").await;
            until_saved_probe(&controller, name, 1).await;
            assert_eq!(
                Some(HEOS_VERSION),
                config_file(name)[0]["probe"]["firmware"]["heos"].as_str()
            );
            // The probe opens one HEOS connection and closes it gracefully. The connection of the
            // device actor stays open.
            until_with(
                "the probe HEOS connection to close",
                || heos.graceful_closes() + heos.other_closes() >= 1,
                || {
                    format!(
                        "{} open, {} graceful, {} other",
                        heos.connections(),
                        heos.graceful_closes(),
                        heos.other_closes()
                    )
                },
            )
            .await;
            assert_eq!(0, heos.other_closes());
            // The device actor connects and does not probe again.
            let key: &'static str = config_file(name)[0]["id"]
                .as_str()
                .expect("id")
                .to_owned()
                .leak();
            let actor = controller
                .send(GetDeviceAddr(key))
                .await
                .expect("send")
                .expect("actor");
            subscribe(&controller, "a", &[format!("media_player.{key}")]).await;
            let status = until_async(
                "the start",
                || async {
                    actor
                        .send(crate::device::GetProbeStatus)
                        .await
                        .expect("send")
                },
                |status| status.synced,
            )
            .await;
            assert!(!status.due && status.started == 0, "{status:?}");
            assert_eq!(Some(1), config_file(name)[0]["probe"]["number"].as_u64());
        }

        #[actix::test]
        async fn the_setup_asks_the_device_actor_also_without_receiver_values() {
            use crate::controller::test_util::GetDeviceAddr;
            let on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            let (http, telnet) = fake_receiver_with_telnet(on).await;
            // The configuration of the fake receiver without receiver values and probe.
            let first = "probe-no-values-first";
            let made = controller(first, None);
            let made_events = connect(&made, "a").await;
            setup_fake(&made, &made_events, false).await;
            choose_with_telnet(&made).await;
            wait_state(&made_events, "OK").await;
            until_saved_probe(&made, first, 1).await;
            let mut devices = config_file(first);
            let device = devices[0].as_object_mut().expect("device");
            device.remove("info");
            device.remove("probe");
            let key: &'static str = device["id"].as_str().expect("id").to_owned().leak();
            // The held reads of the connect of the actor do not time out.
            let (port, telnet_port) = (http.port(), telnet.port);
            let setup: crate::device::discovery::TestBuilder = std::rc::Rc::new(move |_, _| {
                crate::test_support::test_builder(
                    port,
                    telnet_port,
                    denon_marantz::Avr::builder(FAKE_HOST),
                )
                .http_config(crate::test_support::quick_http_with_timeout(
                    Duration::from_secs(20),
                ))
            });
            crate::device::discovery::TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
            let name = "probe-no-values";
            let controller = controller(name, Some(&devices.to_string()));
            let events = connect(&controller, "a").await;
            let actor = controller
                .send(GetDeviceAddr(key))
                .await
                .expect("send")
                .expect("actor");
            // The connect of the actor waits.
            http.reads().hold();
            subscribe(&controller, "a", &[format!("media_player.{key}")]).await;
            http.reads().until_waiting().await;
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(values("a", &[("choice", key), ("action", "configure")]))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "probe_again").await;
            controller
                .send(values("a", &[("probe_again", "true")]))
                .await
                .expect("send")
                .expect("ok");
            // The setup asks the actor, which waits for its connect.
            until_async(
                "the ask of the setup",
                || async {
                    actor
                        .send(crate::device::GetProbeStatus)
                        .await
                        .expect("send")
                },
                |status| status.asked,
            )
            .await;
            http.reads().release();
            wait_state(&events, "OK").await;
            until_saved_probe(&controller, name, 1).await;
            assert_eq!(Some(true), saved_absent(name));
        }

        #[actix::test]
        async fn the_device_actor_numbers_a_probe_of_the_own_connection_of_the_setup() {
            let on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            let (_http, _telnet) = fake_receiver_with_telnet(on).await;
            let name = "probe-number";
            let controller = controller(name, None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            choose_with_telnet(&controller).await;
            wait_state(&events, "OK").await;
            until_saved_probe(&controller, name, 1).await;
            // The actor has no connection without a Remote: the setup probes on its own one.
            let key = config_file(name)[0]["id"].as_str().expect("id").to_owned();
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(values("a", &[("choice", &key), ("action", "configure")]))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "probe_again").await;
            controller
                .send(values("a", &[("probe_again", "true")]))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            until_saved_probe(&controller, name, 2).await;
            assert_eq!(Some(true), saved_absent(name));
        }

        #[actix::test]
        async fn the_setup_asks_to_turn_the_receiver_on_and_can_skip_the_probe() {
            let on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (_http, telnet) = fake_receiver_with_telnet(on).await;
            let controller = controller("probe-skip", None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            choose_with_telnet(&controller).await;
            wait_page(&events, "skip").await;
            controller
                .send(values("a", &[("skip", "true")]))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            assert_eq!(None, saved_absent("probe-skip"));
            // The driver does not turn the receiver on.
            assert!(telnet.received().iter().all(|line| line.ends_with('?')));
        }

        #[actix::test]
        async fn the_setup_probes_again_when_the_receiver_is_on() {
            use std::sync::atomic::Ordering;
            let on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (_http, _telnet) = fake_receiver_with_telnet(on.clone()).await;
            let controller = controller("probe-later", None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            choose_with_telnet(&controller).await;
            wait_page(&events, "skip").await;
            // Still off: the page comes again.
            events.clear();
            controller
                .send(values("a", &[("skip", "false")]))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "skip").await;
            on.store(true, Ordering::SeqCst);
            controller
                .send(values("a", &[("skip", "false")]))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            until_saved_probe(&controller, "probe-later", 1).await;
            assert_eq!(Some(true), saved_absent("probe-later"));
        }

        #[actix::test]
        async fn the_configure_page_can_probe_again() {
            use std::sync::atomic::Ordering;
            let on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (_http, _telnet) = fake_receiver_with_telnet(on.clone()).await;
            let name = "probe-configure";
            let controller = controller(name, None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            choose_with_telnet(&controller).await;
            wait_page(&events, "skip").await;
            controller
                .send(values("a", &[("skip", "true")]))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            assert_eq!(None, saved_absent(name));
            on.store(true, Ordering::SeqCst);
            let key = config_file(name)[0]["id"].as_str().expect("id").to_owned();
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(values("a", &[("choice", &key), ("action", "configure")]))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "probe_again").await;
            controller
                .send(values("a", &[("probe_again", "true")]))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            until_saved_probe(&controller, name, 1).await;
            assert_eq!(Some(true), saved_absent(name));
        }

        /// Sets the address of a device in memory, like an address that changes while a setup
        /// page is open.
        #[derive(actix::Message)]
        #[rtype(result = "()")]
        struct SetAddress(&'static str, &'static str);

        impl actix::Handler<SetAddress> for Controller {
            type Result = ();
            fn handle(&mut self, msg: SetAddress, _: &mut actix::Context<Self>) {
                let device = self.devices.get_mut(msg.0).expect("device");
                device.cfg.address = msg.1.into();
            }
        }

        /// The address of the options page is compared with the address that the page showed,
        /// not with the stored one: sent back unchanged, it keeps the stored address.
        #[actix::test]
        async fn the_address_that_the_options_page_showed_keeps_the_stored_address() {
            use_closed_port();
            let name = "configure-shown-address";
            let controller = controller(name, Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(values(
                    "a",
                    &[("choice", "SERIAL0000001"), ("action", "configure")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "connection_mode").await;
            // The stored address changes while the page is open.
            controller
                .send(SetAddress("SERIAL0000001", "192.0.2.7"))
                .await
                .expect("send");
            controller
                .send(values("a", &[("address", "192.0.2.6")]))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            let cfg = controller
                .send(DeviceCfg("SERIAL0000001"))
                .await
                .expect("send")
                .expect("device");
            assert_eq!("192.0.2.7", cfg.address);
        }

        /// The options page shows what the receiver gave. The page that is shown again after
        /// invalid input, and the saved options, keep these values.
        #[actix::test]
        async fn the_options_keep_the_values_of_the_receiver_after_invalid_input() {
            // A receiver with Dirac Live and without a tuner.
            const INFO: &[u8] =
                b"<Device_Info><CommApiVers>0301</CommApiVers><ModelName>AVC-X3700H</ModelName>\
                <DeviceZones>2</DeviceZones><MacAddress>0123456789AB</MacAddress><DiracLive/>\
                <TunerOperation><Control>0</Control></TunerOperation></Device_Info>";
            let _fake = fake_receiver_from(crate::test_support::Fake::start_with_info(INFO).await);
            let name = "configure-detected";
            // Stored: no Dirac, and the tuner is not known.
            let config = PYTHON_CONFIG.replace(
                r#""is_dirac_supported": true"#,
                r#""is_dirac_supported": false"#,
            );
            let controller = controller(name, Some(&config));
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(values(
                    "a",
                    &[("choice", "SERIAL0000001"), ("action", "configure")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "connection_mode").await;
            // The Dirac and the tuner values of the last page.
            let shown = || {
                let page = last(&events);
                let value = |id: &str| {
                    page["require_user_action"]["input"]["settings"]
                        .as_array()
                        .expect("settings")
                        .iter()
                        .find(|f| f["id"] == id)
                        .expect("field")["field"]["dropdown"]["value"]
                        .clone()
                };
                (value("is_dirac_supported"), value("has_tuner"))
            };
            assert_eq!((json!("True"), json!("False")), shown());
            controller
                .send(values("a", &[("address", "not an address")]))
                .await
                .expect("send")
                .expect("ok");
            wait_invalid(&events).await;
            assert_eq!((json!("True"), json!("False")), shown());
            // The input has no Dirac and no tuner field: the shown values are saved.
            controller
                .send(values(
                    "a",
                    &[("show_all_inputs", "true"), ("volume_step", "1")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            let device = &config_file(name)[0];
            assert_eq!(json!(1.0), device["volume_step"]);
            assert_eq!(json!(true), device["is_dirac_supported"]);
            assert_eq!(json!(false), device["tuner"]);
        }

        #[actix::test]
        async fn a_probe_that_cannot_connect_saves_the_receiver_without_it() {
            let on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            let (_http, telnet) = fake_receiver_with_telnet(on).await;
            // The receiver refuses the telnet connection of the probe.
            telnet.leave();
            let name = "probe-refused";
            let controller = controller(name, None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            choose_with_telnet(&controller).await;
            wait_state(&events, "OK").await;
            assert_eq!(None, saved_absent(name));
            assert_eq!(Some(1), config_file(name).as_array().map(Vec::len));
        }

        #[actix::test]
        async fn an_aborted_setup_closes_the_connection_of_its_probe() {
            let started = std::sync::Arc::new(tokio::sync::Notify::new());
            let start = started.clone();
            let (_http, telnet) = fake_receiver_answering(move |line| match line {
                "VSVST ?" => {
                    start.notify_one();
                    Vec::new()
                }
                "ZM?" => vec!["ZMON".into()],
                line if line.ends_with('?') => {
                    vec![denon_marantz::proto::telnet::answer_prefix(line).to_owned()]
                }
                _ => Vec::new(),
            })
            .await;
            // Only the probe asks `VSVST ?`, once per try. Its power query after it gets no
            // answer: the first try ends only with the probe task.
            let _power = telnet.hold_after("VSVST ?", "ZM?");
            let controller = controller("probe-abort", None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            choose_with_telnet(&controller).await;
            tokio::time::timeout(WAIT_LIMIT, started.notified())
                .await
                .expect("the probe does not run");
            controller
                .send(crate::controller::handler::AbortDriverSetup {
                    ws_id: "a".into(),
                    timeout: false,
                })
                .await
                .expect("send");
            until("the close of the probe connection", || {
                telnet.open_connections() == 0
            })
            .await;
            // The first try ended with the probe task: no more tries.
            assert_eq!(1, telnet.count("VSVST ?"));
        }

        #[actix::test]
        async fn a_skipped_probe_of_the_configure_page_keeps_the_stored_one() {
            use std::sync::atomic::Ordering;
            let on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            let (_http, _telnet) = fake_receiver_with_telnet(on.clone()).await;
            let name = "probe-configure-skip";
            let controller = controller(name, None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            choose_with_telnet(&controller).await;
            wait_state(&events, "OK").await;
            until_saved_probe(&controller, name, 1).await;
            assert_eq!(Some(true), saved_absent(name));
            on.store(false, Ordering::SeqCst);
            let key = config_file(name)[0]["id"].as_str().expect("id").to_owned();
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(values("a", &[("choice", &key), ("action", "configure")]))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "probe_again").await;
            controller
                .send(values("a", &[("probe_again", "true")]))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "skip").await;
            controller
                .send(values("a", &[("skip", "true")]))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            until_saved_probe(&controller, name, 1).await;
            assert_eq!(Some(true), saved_absent(name));
        }

        #[actix::test]
        async fn a_new_receiver_gets_its_mac_address_as_id() {
            let _fake = fake_receiver().await;
            let controller = controller("mac-id", None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            controller
                .send(values(
                    "a",
                    &[
                        ("choice", FAKE_HOST),
                        ("connection_mode", "use_http"),
                        ("volume_step", "1"),
                    ],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            let device = &config_file("mac-id")[0];
            assert_eq!(json!(1.0), device["volume_step"]);
            assert_eq!(json!("0123456789AB"), device["id"]);
            assert_eq!(json!("mac"), device["id_kind"]);
            assert_eq!(json!("0123456789AB"), device["mac"]);
            assert_eq!(json!("XXX"), device["serial"]);
            // An IP address is stored without a host name.
            assert_eq!(json!(FAKE_HOST), device["address"]);
            assert_eq!(None, device.get("host"));
            assert!(
                entity_ids(&controller)
                    .await
                    .iter()
                    .any(|id| id == "media_player.0123456789AB")
            );
        }

        /// Replace the found receivers of the choose page.
        #[derive(actix::Message)]
        #[rtype(result = "()")]
        struct SetFound(Vec<Found>);

        impl actix::Handler<SetFound> for Controller {
            type Result = ();
            fn handle(&mut self, msg: SetFound, _: &mut actix::Context<Self>) {
                assert!(matches!(self.setup, Some(SetupState::ChooseDevice { .. })));
                self.setup = Some(SetupState::ChooseDevice { found: msg.0 });
            }
        }

        #[actix::test]
        async fn a_choice_from_several_receivers_shows_the_options_of_the_chosen_one() {
            let _fake = fake_receiver().await;
            let controller = controller("choose-several", None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            let other = super::found_at("192.0.2.1", Some(true));
            let chosen = super::found_at(FAKE_HOST, Some(false));
            controller
                .send(SetFound(vec![other, chosen]))
                .await
                .expect("send");
            controller
                .send(values("a", &[("choice", FAKE_HOST)]))
                .await
                .expect("send")
                .expect("ok");
            wait_last(&events, "options page", |e| {
                e["require_user_action"]["input"]["title"]["en"]
                    == format!("Options for N (M - {FAKE_HOST})")
            })
            .await;
            let page = &last(&events)["require_user_action"]["input"];
            assert_eq!(
                json!(format!("Options for N (M - {FAKE_HOST})")),
                page["title"]["en"]
            );
            let tuner = page["settings"]
                .as_array()
                .expect("settings")
                .iter()
                .find(|f| f["id"] == "has_tuner")
                .expect("tuner field");
            // The default of the chosen receiver, not of the first one.
            assert_eq!(json!("False"), tuner["field"]["dropdown"]["value"]);
            // Invalid options show the options page again.
            controller
                .send(values("a", &[("signal_poll_secs", "1")]))
                .await
                .expect("send")
                .expect("ok");
            wait_invalid(&events).await;
            let event = last(&events);
            assert_eq!(json!("INVALID_INPUT"), event["error"]);
            assert!(
                event["error_message"]["en"]
                    .as_str()
                    .is_some_and(|m| m.contains("signal check time")),
                "{event}"
            );
            assert_eq!(
                json!(format!("Options for N (M - {FAKE_HOST})")),
                event["require_user_action"]["input"]["title"]["en"]
            );
            controller
                .send(values(
                    "a",
                    &[
                        ("connection_mode", "use_http"),
                        ("is_dirac_supported", "True"),
                    ],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            let device = &config_file("choose-several")[0];
            assert_eq!(json!(true), device["is_dirac_supported"]);
            assert_eq!(json!(false), device["tuner"]);
        }

        #[actix::test]
        async fn invalid_options_of_the_only_receiver_show_the_choose_page_again() {
            let _fake = fake_receiver().await;
            let controller = controller("choose-invalid", None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            controller
                .send(values(
                    "a",
                    &[("choice", FAKE_HOST), ("signal_poll_secs", "1")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_invalid(&events).await;
            let event = last(&events);
            assert_eq!(json!("INVALID_INPUT"), event["error"]);
            assert!(
                event["error_message"]["en"]
                    .as_str()
                    .is_some_and(|m| m.contains("signal check time")),
                "{event}"
            );
            let settings = &event["require_user_action"]["input"]["settings"];
            assert_eq!(json!("choice"), settings[0]["id"], "{settings}");
            assert!(
                settings
                    .as_array()
                    .is_some_and(|s| s.iter().any(|f| f["id"] == "has_tuner")),
                "{settings}"
            );
            controller
                .send(values(
                    "a",
                    &[("choice", FAKE_HOST), ("connection_mode", "use_http")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            assert_eq!(
                Some(1),
                config_file("choose-invalid").as_array().map(Vec::len)
            );
        }

        #[actix::test]
        async fn a_new_receiver_gets_the_chosen_dirac_option() {
            let _fake = fake_receiver().await;
            let controller = controller("add-dirac", None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            controller
                .send(values(
                    "a",
                    &[
                        ("choice", FAKE_HOST),
                        ("connection_mode", "use_http"),
                        ("is_dirac_supported", "True"),
                    ],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            assert_eq!(
                json!(true),
                config_file("add-dirac")[0]["is_dirac_supported"]
            );
        }

        #[actix::test]
        async fn a_host_name_is_stored_with_its_ip_address() {
            let _fake = fake_receiver().await;
            let controller = controller("host-name", None);
            let events = connect(&controller, "a").await;
            setup_fake_at(&controller, &events, false, "localhost").await;
            // The page names the receiver by the host name, the choice is its IP address.
            let page = last(&events);
            let choice = &page["require_user_action"]["input"]["settings"][0]["field"]["dropdown"];
            assert_eq!(json!(FAKE_HOST), choice["value"]);
            assert!(
                choice["items"][0]["label"]["en"]
                    .as_str()
                    .is_some_and(|l| l.ends_with("- localhost)")),
                "{choice}"
            );
            controller
                .send(values(
                    "a",
                    &[("choice", FAKE_HOST), ("connection_mode", "use_http")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            let device = &config_file("host-name")[0];
            assert_eq!(json!(FAKE_HOST), device["address"]);
            assert_eq!(json!("localhost"), device["host"]);
        }

        /// Identify the fake receiver like the setup does. The fake answers for the AVR-X and the
        /// oldest type.
        async fn identify_fake(
            http: crate::test_support::Fake,
        ) -> Result<crate::device::discovery::Identified, &'static str> {
            use denon_marantz::ReceiverType;
            let port = http.port();
            let setup: crate::device::discovery::TestBuilder =
                std::rc::Rc::new(move |_, builder| {
                    crate::test_support::test_builder(port, 1, builder)
                        .probes(&[(ReceiverType::AvrX, port), (ReceiverType::Avr, port)])
                });
            crate::device::discovery::TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
            let avr = crate::device::discovery::identify(FAKE_HOST, None)
                .await
                .expect("identify");
            crate::device::discovery::Identified::new(&avr)
        }

        #[actix::test]
        async fn the_reason_is_given_when_a_receiver_cannot_be_used() {
            use crate::test_support::Fake;
            let reason = |result: Result<_, &'static str>| result.map(|_| ()).unwrap_err();
            assert_eq!(
                "the answers do not prove the receiver type",
                reason(identify_fake(Fake::start_busy().await).await)
            );
            assert_eq!(
                "the receiver did not send its description",
                reason(identify_fake(Fake::start_without_description().await).await)
            );
            assert_eq!(
                "the receiver gave no MAC address",
                reason(identify_fake(Fake::start_without_mac().await).await)
            );
            assert_eq!(
                "the receiver gave no serial number",
                reason(identify_fake(Fake::start_old_with_empty_serial().await).await)
            );
        }

        #[actix::test]
        async fn an_old_receiver_gets_its_serial_number_as_id() {
            let id = identify_fake(crate::test_support::Fake::start_old().await)
                .await
                .expect("identified");
            assert_eq!("XXX", id.id);
            assert_eq!(crate::config_store::IdKind::Serial, id.id_kind);
            assert_eq!(Some("XXX"), id.serial.as_deref());
            assert_eq!(None, id.mac);
        }

        /// An old receiver with a control character in its serial number is stored with the
        /// cleaned serial number as the id and as the serial number, and the file loads again.
        #[actix::test]
        async fn a_serial_number_with_a_control_character_is_stored_cleaned() {
            let _fake = old_fake_receiver("XX\u{2028}X").await;
            let controller = controller("control-serial", None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            choose_fake(&controller, &events).await;
            let device = &config_file("control-serial")[0];
            assert_eq!(json!("XXX"), device["id"]);
            assert_eq!(json!("XXX"), device["serial"]);
            let dir = test_dir("control-serial");
            let loaded = crate::config_store::ConfigStore::new(&dir).load_devices();
            assert_eq!(1, loaded.len());
            assert_eq!("XXX", loaded[0].id);
        }

        /// An old receiver at [`FAKE_HOST`] with the serial number `serial`.
        async fn old_fake_receiver(serial: &str) -> crate::test_support::Fake {
            use denon_marantz::ReceiverType;
            let fake = crate::test_support::Fake::start_old_with_serial(serial).await;
            let port = fake.port();
            // An old receiver answers on the ports of its type, as in `identify_fake`.
            let setup: crate::device::discovery::TestBuilder =
                std::rc::Rc::new(move |_, builder| {
                    crate::test_support::test_builder(port, 1, builder)
                        .probes(&[(ReceiverType::AvrX, port), (ReceiverType::Avr, port)])
                });
            crate::device::discovery::TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
            crate::device::discovery::TEST_DISCOVERY
                .with(|slot| *slot.borrow_mut() = Some(Vec::new()));
            fake
        }

        /// An old receiver whose serial number has only a control character gets an empty id:
        /// the setup fails before a probe, and nothing is stored. DEL is used because XML does not
        /// allow most other control characters, and white space would be no serial number.
        #[actix::test]
        async fn a_receiver_without_an_id_is_not_added() {
            let _fake = old_fake_receiver("\u{7f}").await;
            let controller = controller("no-id", None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            controller
                .send(values(
                    "a",
                    &[("choice", FAKE_HOST), ("connection_mode", "use_telnet")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "ERROR").await;
            assert_eq!(json!("OTHER"), last(&events)["error"]);
            assert!(!test_dir("no-id").join("config.json").exists());
        }

        #[actix::test]
        async fn a_receiver_without_its_description_is_not_added() {
            let _fake =
                fake_receiver_from(crate::test_support::Fake::start_without_description().await);
            let controller = controller("no-description", None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            wait_state(&events, "ERROR").await;
            assert_eq!(json!("OTHER"), last(&events)["error"]);
        }

        #[actix::test]
        async fn a_receiver_without_a_serial_number_is_added_by_its_mac_address() {
            let _fake =
                fake_receiver_from(crate::test_support::Fake::start_with_empty_serial().await);
            let controller = controller("no-serial", None);
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            controller
                .send(values(
                    "a",
                    &[("choice", FAKE_HOST), ("connection_mode", "use_http")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            let device = &config_file("no-serial")[0];
            assert_eq!(json!("0123456789AB"), device["id"]);
            assert_eq!(None, device.get("serial"));
        }

        /// Choose the fake receiver in HTTP mode and wait for the end of the setup.
        async fn choose_fake(controller: &Addr<Controller>, events: &TestRemote) {
            controller
                .send(values(
                    "a",
                    &[("choice", FAKE_HOST), ("connection_mode", "use_http")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(events, "OK").await;
        }

        #[actix::test]
        async fn a_first_setup_replaces_the_receivers_when_it_adds_one() {
            let _fake = fake_receiver().await;
            let controller = controller("first-setup-replaces", Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            choose_fake(&controller, &events).await;
            let config = config_file("first-setup-replaces");
            assert_eq!(1, config.as_array().expect("list").len());
            assert_eq!(json!("0123456789AB"), config[0]["id"]);
        }

        #[actix::test]
        async fn a_first_setup_offers_a_configured_receiver_and_keeps_its_id() {
            let _fake = fake_receiver().await;
            let config = PYTHON_CONFIG.replace("SERIAL0000001", "XXX");
            let controller = controller("first-setup-keeps-id", Some(&config));
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, false).await;
            choose_fake(&controller, &events).await;
            let config = config_file("first-setup-keeps-id");
            assert_eq!(1, config.as_array().expect("list").len());
            assert_eq!(json!("XXX"), config[0]["id"]);
        }

        #[actix::test]
        async fn a_receiver_of_a_python_configuration_is_not_offered_again() {
            let _fake = fake_receiver().await;
            // The serial number of the fake receiver is the id.
            let config = PYTHON_CONFIG.replace("SERIAL0000001", "XXX");
            let controller = controller("known-serial", Some(&config));
            let events = connect(&controller, "a").await;
            setup_fake(&controller, &events, true).await;
            wait_state(&events, "ERROR").await;
            assert_eq!(json!("NOT_FOUND"), last(&events)["error"]);
        }

        #[actix::test]
        async fn a_failed_write_of_an_added_receiver_keeps_the_receivers() {
            let _fake = fake_receiver().await;
            let name = "add-write-fails";
            let controller = controller(name, Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            block_config_writes(name);
            // A first setup: the added receiver would replace the configured one.
            setup_fake(&controller, &events, false).await;
            controller
                .send(values(
                    "a",
                    &[("choice", FAKE_HOST), ("connection_mode", "use_http")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "ERROR").await;
            assert_eq!(json!("OTHER"), last(&events)["error"]);
            assert!(controller_cfg(&controller, "SERIAL0000001").await.is_some());
            assert!(controller_cfg(&controller, "0123456789AB").await.is_none());
            controller.send(FlushStore).await.expect("send");
            let config = config_file(name);
            assert_eq!(1, config.as_array().expect("list").len());
            assert_eq!(json!("SERIAL0000001"), config[0]["id"]);
        }

        /// The host name of the tests that resolve names with [`resolve_to`].
        const HOST_NAME: &str = "receiver.test";
        /// The first IP address of [`HOST_NAME`].
        const FIRST_IP: &str = "192.0.2.1";
        /// The second IP address of [`HOST_NAME`].
        const SECOND_IP: &str = "192.0.2.2";

        /// Each host name resolves to these IP addresses on this thread. Empty: no name can be
        /// resolved.
        fn resolve_to(ips: &[&str]) {
            let ips = ips.iter().map(|ip| (*ip).to_owned()).collect();
            TEST_RESOLVE.with(|slot| *slot.borrow_mut() = Some(ips));
        }

        /// The receivers and the setup on this thread connect to the HTTP port `first` for
        /// [`FIRST_IP`], and to `rest` for all other addresses. The search finds nothing.
        fn ports_by_address(first: u16, rest: u16) {
            ports_by_ip(&[(FIRST_IP, first)], rest);
        }

        /// Like [`ports_by_address`], with a port for each address in `ports` and `rest` for all
        /// other addresses.
        fn ports_by_ip(ports: &[(&'static str, u16)], rest: u16) {
            let ports = ports.to_vec();
            let setup: crate::device::discovery::TestBuilder = std::rc::Rc::new(move |host, _| {
                let port = ports
                    .iter()
                    .find(|(ip, _)| *ip == host)
                    .map_or(rest, |(_, port)| *port);
                crate::test_support::test_builder(port, 1, denon_marantz::Avr::builder(FAKE_HOST))
            });
            crate::device::discovery::TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
            crate::device::discovery::TEST_DISCOVERY
                .with(|slot| *slot.borrow_mut() = Some(Vec::new()));
        }

        /// Choose the receiver at `address` in HTTP mode, wait for the end of the setup and give
        /// the saved receiver.
        async fn choose_at(
            controller: &Addr<Controller>,
            events: &TestRemote,
            name: &str,
            address: &str,
        ) -> Value {
            controller
                .send(values(
                    "a",
                    &[("choice", address), ("connection_mode", "use_http")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_state(events, "OK").await;
            controller.send(FlushStore).await.expect("send");
            config_file(name)[0].clone()
        }

        #[actix::test]
        async fn the_options_skip_another_receiver_at_the_first_address_of_a_host_name() {
            let receiver = crate::test_support::Fake::start(true).await;
            let other = crate::test_support::Fake::start_with_info(
                b"<Device_Info><CommApiVers>0301</CommApiVers><ModelName>AVC-X3700H</ModelName>\
                <DeviceZones>2</DeviceZones><MacAddress>0123456789AC</MacAddress></Device_Info>",
            )
            .await;
            ports_by_address(other.port(), receiver.port());
            resolve_to(&[FIRST_IP, SECOND_IP]);
            // The MAC address of `receiver`.
            let config = PYTHON_CONFIG.replace(r#""name""#, r#""mac": "0123456789AB", "name""#);
            let controller = controller("configure-other-first", Some(&config));
            let events = connect(&controller, "a").await;
            let (_, cfg) = configure_address(&controller, &events, HOST_NAME).await;
            assert_eq!(
                (SECOND_IP, Some(HOST_NAME)),
                (cfg.address.as_str(), cfg.host.as_deref())
            );
        }

        #[actix::test]
        async fn the_options_refuse_an_ip_address_where_another_receiver_answers() {
            let receiver = crate::test_support::Fake::start(true).await;
            let other = crate::test_support::Fake::start_with_info(
                b"<Device_Info><CommApiVers>0301</CommApiVers><ModelName>AVC-X3700H</ModelName>\
                <DeviceZones>2</DeviceZones><MacAddress>0123456789AC</MacAddress></Device_Info>",
            )
            .await;
            ports_by_address(other.port(), receiver.port());
            // The MAC address of `receiver`.
            let config = PYTHON_CONFIG.replace(r#""name""#, r#""mac": "0123456789AB", "name""#);
            let name = "configure-other-at-ip";
            let controller = controller(name, Some(&config));
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(values(
                    "a",
                    &[("choice", "SERIAL0000001"), ("action", "configure")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "connection_mode").await;

            // Another receiver answers: the page comes again and nothing is saved.
            controller
                .send(values("a", &[("address", FIRST_IP)]))
                .await
                .expect("send")
                .expect("ok");
            wait_invalid(&events).await;
            let event = last(&events);
            assert_eq!(
                json!(format!("Another receiver answers at {FIRST_IP}")),
                event["error_message"]["en"]
            );
            let settings = &event["require_user_action"]["input"]["settings"];
            assert_eq!(json!("address"), settings[0]["id"]);
            assert_eq!(json!("192.0.2.6"), settings[0]["field"]["text"]["value"]);
            let cfg = controller
                .send(DeviceCfg("SERIAL0000001"))
                .await
                .expect("send")
                .expect("device");
            assert_eq!("192.0.2.6", cfg.address);

            // The receiver itself answers: the address is saved.
            controller
                .send(values("a", &[("address", SECOND_IP)]))
                .await
                .expect("send")
                .expect("ok");
            wait_state(&events, "OK").await;
            controller.send(FlushStore).await.expect("send");
            let cfg = controller
                .send(DeviceCfg("SERIAL0000001"))
                .await
                .expect("send")
                .expect("device");
            assert_eq!(
                (SECOND_IP, None),
                (cfg.address.as_str(), cfg.host.as_deref())
            );
            assert_eq!(json!(SECOND_IP), config_file(name)[0]["address"]);
        }

        #[actix::test]
        async fn the_options_keep_the_address_if_the_setup_ends_during_the_check() {
            let receiver = crate::test_support::Fake::start(true).await;
            let (port, connected, release, task) = held_port().await;
            ports_by_address(port, receiver.port());
            let name = "configure-abort-at-ip";
            let controller = controller(name, Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            controller
                .send(start_setup("a", true))
                .await
                .expect("send")
                .expect("setup started");
            wait_page(&events, "action").await;
            controller
                .send(values(
                    "a",
                    &[("choice", "SERIAL0000001"), ("action", "configure")],
                ))
                .await
                .expect("send")
                .expect("ok");
            wait_page(&events, "connection_mode").await;
            controller
                .send(values("a", &[("address", FIRST_IP)]))
                .await
                .expect("send")
                .expect("ok");
            tokio::time::timeout(WAIT_LIMIT, connected.notified())
                .await
                .expect("the check does not run");
            controller
                .send(crate::controller::handler::AbortDriverSetup {
                    ws_id: "a".into(),
                    timeout: false,
                })
                .await
                .expect("send");
            // The check ends without an answer, which saves the address in a running setup.
            release.notify_one();
            // Time for a save that must not come.
            pause().await;
            controller.send(FlushStore).await.expect("send");
            let cfg = controller
                .send(DeviceCfg("SERIAL0000001"))
                .await
                .expect("send")
                .expect("device");
            assert_eq!("192.0.2.6", cfg.address);
            assert_eq!(json!("192.0.2.6"), config_file(name)[0]["address"]);
            task.abort();
        }

        #[actix::test]
        async fn the_options_save_an_ip_address_of_a_receiver_that_cannot_be_compared() {
            // The fake receiver gives only a MAC address.
            let receiver = crate::test_support::Fake::start_with_empty_serial().await;
            ports_by_address(receiver.port(), receiver.port());
            let name = "configure-unknown-at-ip";
            // Only a serial number is stored.
            let controller = controller(name, Some(PYTHON_CONFIG));
            let events = connect(&controller, "a").await;
            let (_, cfg) = configure_address(&controller, &events, FIRST_IP).await;
            assert_eq!(None, cfg.mac());
            assert_eq!(
                (FIRST_IP, None),
                (cfg.address.as_str(), cfg.host.as_deref())
            );
            assert_eq!(json!(FIRST_IP), config_file(name)[0]["address"]);
        }

        #[actix::test]
        async fn a_host_name_that_cannot_be_resolved_is_added_by_the_name() {
            let _fake = fake_receiver().await;
            resolve_to(&[]);
            let name = "add-name-not-resolved";
            let controller = controller(name, None);
            let events = connect(&controller, "a").await;
            setup_fake_at(&controller, &events, false, HOST_NAME).await;
            let page = last(&events);
            let choice = &page["require_user_action"]["input"]["settings"][0]["field"]["dropdown"];
            assert_eq!(json!(HOST_NAME), choice["value"]);
            let device = choose_at(&controller, &events, name, HOST_NAME).await;
            assert_eq!(json!(HOST_NAME), device["address"]);
            assert_eq!(json!(HOST_NAME), device["host"]);
        }

        #[actix::test]
        async fn a_host_name_is_added_with_the_first_address_that_answers() {
            let receiver = crate::test_support::Fake::start(true).await;
            // Nothing answers at the first address.
            ports_by_address(1, receiver.port());
            resolve_to(&[FIRST_IP, SECOND_IP]);
            let name = "add-second-address";
            let controller = controller(name, None);
            let events = connect(&controller, "a").await;
            setup_fake_at(&controller, &events, false, HOST_NAME).await;
            let device = choose_at(&controller, &events, name, SECOND_IP).await;
            assert_eq!(json!(SECOND_IP), device["address"]);
            assert_eq!(json!(HOST_NAME), device["host"]);
        }

        /// A port of the loopback address that takes connections and does not answer. The first
        /// `Notify` tells each connection. After a call of `notify_one` on the second one the
        /// port closes each connection at once. Abort the task to close the port.
        async fn held_port() -> (
            u16,
            std::sync::Arc<tokio::sync::Notify>,
            std::sync::Arc<tokio::sync::Notify>,
            tokio::task::JoinHandle<()>,
        ) {
            let (listener, port) = crate::test_support::plain_listener(FAKE_HOST).await;
            let connected = std::sync::Arc::new(tokio::sync::Notify::new());
            let release = std::sync::Arc::new(tokio::sync::Notify::new());
            let (first, released) = (connected.clone(), release.clone());
            let task = tokio::spawn(async move {
                let mut open = Vec::new();
                let hold = async {
                    while let Ok((socket, _)) = listener.accept().await {
                        open.push(socket);
                        first.notify_one();
                    }
                };
                tokio::select! {
                    () = hold => return,
                    () = released.notified() => {}
                }
                drop(open);
                while let Ok((socket, _)) = listener.accept().await {
                    drop(socket);
                }
            });
            (port, connected, release, task)
        }
    }
}
