// Copyright (c) 2026 Henrik Widlund
// Copyright (c) 2023 Unfolded Circle ApS, Markus Zehnder <markus.z@unfoldedcircle.com>
// SPDX-License-Identifier: MPL-2.0

//! The setup of the driver on the standard setup flow of `ucr-integration`: the search, the
//! options of a receiver and the probe.
//!
//! The library flow ([`DeviceSetupFlow`], built by [`denon_flow`]) shows the menu, the advanced
//! setup page, the address page, the "No receiver found" and "No new receiver found" pages, the
//! choice of the found receivers, the choice of a configured receiver and the backup and restore
//! pages, and stores the receivers in the [`DeviceStore`]. [`DenonSetup`] finds receivers through
//! a [`Network`], asks for the options of a new receiver, probes it, and runs the own actions of
//! the menu. It probes a configured receiver through a [`ManagerHost`].

pub mod host;
pub mod network;
pub mod pages;

use crate::config_store::{
    AddressField, DeviceConfig, ProbeResult, clean_serial, cleaned_serial, is_ip, merge,
};
use crate::device::discovery::{NotUsed, is_link_local};
use crate::logging;
use denon_marantz::{Error as AvrError, ReceiverIds};
use host::{HostProbe, ManagerHost};
use log::{info, warn};
use network::{Entered, Found, Network, Receivers, StoredIds};
use pages::Options;
use std::borrow::Cow;
use std::net::IpAddr;
use ucr_integration::config::DeviceStore;
use ucr_integration::i18n::{Catalog, CatalogError};
use ucr_integration::setup::{
    Candidate, DeviceSetup, DeviceSetupFlow, InputValues, MenuAction, Search, SetupError,
    SetupErrorKind, SetupUi,
};

/// The texts of the driver for the library pages, in English.
const TEXTS: &str = include_str!("../../locales/en_US.json");

/// The own actions of the menu.
const CONFIGURE_DEVICE: &str = "configure_device";

/// Texts of the setup errors, for the user.
mod error_texts {
    pub const TIMEOUT: &str = "The receiver did not answer in time. Make sure it is on.";
    pub const UNREACHABLE: &str =
        "The receiver could not be reached. Make sure it is on and on the same network.";
    pub const SEARCH_FAILED: &str = "The search for receivers failed. Try again.";
    pub const NO_ID: &str = "The receiver has no serial number or MAC address that can be used.";
    pub const NOT_PROVEN: &str =
        "The receiver did not answer as a Denon or Marantz receiver. Try again.";
}

/// The kind of setup error for an error of the receiver.
const fn error_kind(e: &AvrError) -> SetupErrorKind {
    if e.is_timeout() {
        SetupErrorKind::Timeout
    } else if e.is_network() {
        SetupErrorKind::ConnectionRefused
    } else {
        SetupErrorKind::Other
    }
}

/// The setup error for an error of the receiver, with a text for the user.
fn setup_error(e: &AvrError) -> SetupError {
    use error_texts as t;
    match error_kind(e) {
        SetupErrorKind::Timeout => SetupError::timeout(t::TIMEOUT),
        SetupErrorKind::ConnectionRefused => SetupError::connection_refused(t::UNREACHABLE),
        _ => SetupError::other(Catalog::library().text("setup.error.unexpected")),
    }
}

/// The setup error of a failed search, with a text for the user. The kind is the one of
/// [`setup_error`].
fn search_failed(e: &AvrError) -> SetupError {
    let text = error_texts::SEARCH_FAILED;
    match error_kind(e) {
        SetupErrorKind::Timeout => SetupError::timeout(text),
        SetupErrorKind::ConnectionRefused => SetupError::connection_refused(text),
        _ => SetupError::other(text),
    }
}

/// The setup error of a receiver without an id, see [`DeviceConfig::lacks_id`].
fn no_id() -> SetupError {
    SetupError::other(error_texts::NO_ID)
}

/// The setup error of a receiver that answers but cannot be used, with a text for the user.
fn not_used(e: NotUsed) -> SetupError {
    match e {
        NotUsed::TypeNotProven | NotUsed::NoDescription => {
            SetupError::other(error_texts::NOT_PROVEN)
        }
        NotUsed::NoMac | NotUsed::NoSerial | NotUsed::NoId => no_id(),
    }
}

/// The setup flow of the driver.
pub type DenonFlow<N = Receivers> = DeviceSetupFlow<DenonSetup<N>>;

/// The setup flow of the driver: the library flow with [`DenonSetup`] and the texts of the
/// driver.
///
/// # Errors
///
/// The texts of the driver cannot be read.
pub fn denon_flow<N: Network>(
    host: ManagerHost,
    network: N,
    store: DeviceStore<DeviceConfig>,
) -> Result<DenonFlow<N>, CatalogError> {
    let texts = Catalog::builder().language("en_US", TEXTS).build()?;
    let setup = DenonSetup {
        host,
        network,
        store: store.clone(),
    };
    Ok(DeviceSetupFlow::new(setup, store).with_texts(&texts))
}

/// The receiver part of the setup flow. See the module documentation.
///
/// The running driver can store values that it learned from the receiver while a page is shown:
/// [`DeviceSetup::merge`] keeps the ones that the setup did not change, after the configure page
/// and after a pairing of a configured receiver.
pub struct DenonSetup<N = Receivers> {
    host: ManagerHost,
    network: N,
    store: DeviceStore<DeviceConfig>,
}

/// The number of characters of a refused address in the error message, before the escape of
/// control characters.
pub const ADDRESS_ECHO_LEN: usize = 60;

/// Address of a setup page. An empty text is no address. An IPv6 address can have square brackets
/// around it. It is stored without them, as `Info::host` gives it: a connect compares the stored
/// address with it.
///
/// Refused: a text that fails [`is_address_text`](crate::config_store::is_address_text) (white
/// space, control characters, too long), `/` (a URL or a prefix length), `:` in a text that is
/// not an IP address (a port after the address), and `[` or `]` that are not the brackets around
/// an IPv6 address. A link-local IPv6 address (`fe80::/10`) without a zone is refused too: a
/// connect to it needs the zone.
pub fn parse_address(value: Option<&str>) -> Result<Option<String>, String> {
    let v = match value.map(str::trim) {
        None | Some("") => return Ok(None),
        Some(v) => v,
    };
    if !crate::config_store::is_address_text(v) {
        return Err(format!("Invalid address: {}", echo(v)));
    }
    // An IP address with `:` is an IPv6 address.
    let bare = v
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .filter(|inner| inner.contains(':') && is_ip(inner))
        .unwrap_or(v);
    if bare.contains(['/', '[', ']']) || (bare.contains(':') && !is_ip(bare)) {
        return Err(format!(
            "Enter only an IP address or a host name, without a port or a path: {}",
            echo(v)
        ));
    }
    // An address with a zone is not an `IpAddr`.
    if bare.parse::<IpAddr>().is_ok_and(is_link_local) {
        return Err(format!(
            "A link-local IPv6 address needs a zone, for example fe80::1%eth0: {}",
            echo(v)
        ));
    }
    Ok(Some(bare.to_owned()))
}

/// The start of a refused address for the error message and the log: in quotes, on one line.
/// The text is cut to [`ADDRESS_ECHO_LEN`] characters first, so the `...` mark of `RemoteText`
/// does not show.
fn echo(address: &str) -> logging::RemoteText<'_> {
    logging::RemoteText(logging::cut(address, ADDRESS_ECHO_LEN))
}

/// The configured receiver of the receiver with `serial` and `mac`, see
/// [`DeviceConfig::same_receiver`]. A receiver with an empty id is never found: the setup
/// stores the receiver again with a new id.
fn configured_of<'a>(
    devices: &'a [DeviceConfig],
    serial: Option<&str>,
    mac: Option<&str>,
) -> Option<&'a DeviceConfig> {
    let ids = ReceiverIds {
        serial_number: serial,
        mac_address: mac,
    };
    devices
        .iter()
        .find(|cfg| cfg.same_receiver(ids) == Some(true))
}

/// The id of a found receiver for the library: the id of the configured receiver of it (see
/// [`configured_of`]), else the MAC address, else the serial number as the stored id of a new
/// receiver (see [`new_config`]), else the address.
fn candidate_id(found: &Found, devices: &[DeviceConfig]) -> String {
    if let Some(cfg) = configured_of(devices, found.serial.as_deref(), found.mac.as_deref()) {
        return cfg.id.clone();
    }
    if let Some(mac) = &found.mac {
        return mac.clone();
    }
    found
        .serial
        .as_deref()
        .and_then(cleaned_serial)
        .map_or_else(|| found.address.clone(), Cow::into_owned)
}

/// The receiver to store for `found` with the read values `identified`. `old`, the configured
/// receiver of the same receiver, keeps its id and what the receiver showed to it, see
/// [`keep_stored`]. The address follows [`DeviceConfig::apply_address`]: an address entered on
/// the address page, else the address of the search. The serial number, and the id of a new
/// receiver with the kind [`IdKind::Serial`](crate::config_store::IdKind::Serial), are the ones
/// of [`cleaned_serial`].
fn new_config(
    found: Found,
    identified: crate::device::discovery::Identified,
    old: Option<&DeviceConfig>,
    options: Options,
) -> DeviceConfig {
    // A new receiver takes the address of `found` below.
    let (address, host) = old.map_or_else(Default::default, |old| {
        (old.address.clone(), old.host.clone())
    });
    let mut cfg = DeviceConfig {
        id: identified.id,
        id_kind: identified.id_kind,
        serial: identified.serial.and_then(clean_serial),
        mac: identified.mac,
        name: identified.name,
        address,
        host,
        support_sound_mode: identified.support_sound_mode,
        show_all_inputs: false,
        use_telnet: true,
        is_denon: true,
        is_dirac_supported: None,
        signal_poll_secs: None,
        volume_step: crate::config_store::VolumeStep::Half,
        receiver_type: identified.kind.receiver_type,
        update_method: identified.kind.update_method,
        comm_api_version: identified.kind.comm_api_version,
        has_tuner: identified.kind.has_tuner,
        tuner: None,
        tuner_presets_lettered: None,
        tuner_preset_names: Vec::new(),
        network_favorite_names: Vec::new(),
        reported_subwoofers: None,
        answered_queries: denon_marantz::QuerySet::EMPTY,
        // A new setup asks all sources again.
        missing: denon_marantz::MissingSources::default(),
        values: crate::config_store::ReceiverValues::default(),
        unknown: crate::config_store::UnknownFields::default(),
    };
    options.apply(&mut cfg);
    cfg.apply_address(if found.entered {
        AddressField::Entered {
            address: found.address,
            host: found.host,
        }
    } else {
        AddressField::Searched(found.address)
    });
    // The values come first: `keep_stored` raises their reported quick selects.
    cfg.set_info(identified.info);
    if let Some(old) = old {
        keep_stored(&mut cfg, old);
    } else {
        // The id of the kind `IdKind::Serial` is the serial number (see `Info::stable_id`).
        cfg.clean_serial_id();
    }
    cfg
}

/// Copy from the configured receiver `old` the fields that the setup does not read from the
/// receiver: the id and its kind, the names and the form of the tuner presets that the receiver
/// reported, the names of the network favorites, a newer probe result, a higher reported quick
/// select, a higher reported subwoofer and the answered queries (see
/// `DeviceConfig::keep_learned`) and the fields that this version does not know.
fn keep_stored(cfg: &mut DeviceConfig, old: &DeviceConfig) {
    cfg.id_kind = old.id_kind;
    cfg.tuner_presets_lettered = old.tuner_presets_lettered;
    cfg.keep_learned(old);
    cfg.id.clone_from(&old.id);
    cfg.tuner_preset_names.clone_from(&old.tuner_preset_names);
    cfg.network_favorite_names
        .clone_from(&old.network_favorite_names);
    cfg.unknown.clone_from(&old.unknown);
}

/// The address field of the configure page.
enum AddressInput {
    /// A missing or unchanged field, an empty field, or an IP address: see [`AddressField`].
    Field(AddressField),
    /// A host name to resolve.
    Host(String),
}

/// Read the address field of the configure page. The address that the page showed (`shown`)
/// keeps the address and the host name.
fn read_address(value: Option<&str>, shown: &str) -> Result<AddressInput, String> {
    if value.is_none() {
        return Ok(AddressInput::Field(AddressField::Missing));
    }
    Ok(match parse_address(value)? {
        None => AddressInput::Field(AddressField::Empty),
        Some(a) if a == shown => AddressInput::Field(AddressField::Missing),
        Some(a) if is_ip(&a) => AddressInput::Field(AddressField::Entered {
            address: a,
            host: None,
        }),
        Some(host) => AddressInput::Host(host),
    })
}

/// The value that `read` gets from the answers of the shown page. While `read` gives an error
/// text, the page is shown again with it.
async fn ask_until_valid<T>(
    ui: &mut SetupUi,
    mut values: InputValues,
    read: impl Fn(&InputValues) -> Result<T, String>,
) -> Result<T, SetupError> {
    loop {
        match read(&values) {
            Ok(value) => return Ok(value),
            Err(message) => {
                info!("invalid setup input: {message}");
                values = ui.ask_again(message).await?;
            }
        }
    }
}

/// `cfg` with the texts learned from the receiver and its probe cleaned (see
/// [`DeviceConfig::clean_learned`]), if it then passes [`DeviceConfig::check`]: a receiver that
/// fails it is not read back as it is. A receiver with an empty id is refused too: the driver
/// would skip it. Each receiver that the setup returns goes through it.
fn checked(mut cfg: DeviceConfig) -> Result<DeviceConfig, SetupError> {
    if cfg.clean_learned() {
        info!("[{}] learned texts cleaned", logging::RemoteText(&cfg.name));
    }
    if cfg.lacks_id() {
        return Err(no_id());
    }
    match cfg.check() {
        Ok(()) => Ok(cfg),
        Err(e) => {
            warn!("[{}] cannot be stored: {e}", logging::RemoteText(&cfg.name));
            Err(SetupError::other(
                Catalog::library().text("setup.devices.error.not_stored"),
            ))
        }
    }
}

impl<N: Network> DenonSetup<N> {
    /// Probe the receiver once. A configured receiver is probed through its device actor first,
    /// as some old receivers allow only one telnet connection. Only when the actor wants no telnet
    /// connection (HTTP mode, or no connection and none wanted), or when the receiver has no
    /// running actor (see [`crate::panics`]), the setup opens its own, with the receiver values of
    /// `cfg`.
    /// `None`: no probe, as the own connection needs the receiver values.
    async fn probe_once(&self, cfg: &DeviceConfig) -> Option<Result<ProbeResult, AvrError>> {
        if let HostProbe::Probed(result) = self.host.probe(&cfg.id).await {
            info!("probed by the device actor");
            return Some(result);
        }
        let info = cfg.info().cloned()?;
        let result = self
            .network
            .probe(&cfg.address, info, cfg.absent(), &cfg.name)
            .await;
        Some(result)
    }

    /// Find out which values the receiver does not have, and keep the result in `cfg`. If the
    /// main zone is off, ask the user to turn the receiver on, or to skip the probe. The driver
    /// never turns it on. Another error keeps `cfg` without a new probe: the actor probes later,
    /// see `DeviceConfig::probe_due`.
    async fn probe(&self, ui: &mut SetupUi, cfg: &mut DeviceConfig) -> Result<(), SetupError> {
        loop {
            info!("probing {}", logging::RemoteText(&cfg.name));
            let error = match ui.wait_for(pages::probing(), self.probe_once(cfg)).await? {
                Some(Ok(probe)) => {
                    cfg.add_probe(probe);
                    return Ok(());
                }
                None => {
                    info!("no receiver values, no probe");
                    return Ok(());
                }
                Some(Err(e)) => e,
            };
            if !matches!(error, AvrError::MainZoneOff) {
                warn!("probe failed, saving without it: {error}");
                return Ok(());
            }
            info!("main zone off, asking to turn it on");
            let values = ui.ask(pages::turn_on(&cfg.name)).await?;
            if values.checked(pages::SKIP) {
                info!("probe skipped");
                return Ok(());
            }
        }
    }

    /// `cfg` as [`checked`] gives it, for the library to store. Then ask the device manager to
    /// start the receiver again if it has no actor, see [`ManagerHost::start_again`]. Call it
    /// after the probe: a receiver without an actor is probed on an own connection of the setup,
    /// with the values of this setup. A new actor would take the probe, with the values that the
    /// manager has in memory.
    fn to_store(&self, cfg: DeviceConfig) -> Result<DeviceConfig, SetupError> {
        let cfg = checked(cfg)?;
        self.host.start_again(&cfg.id);
        Ok(cfg)
    }

    /// Ask the receiver for its defaults, then show the options of a configured receiver. A new
    /// address of another receiver shows the page again. A receiver without an actor starts
    /// again, see [`ManagerHost::start_again`].
    async fn configure_device(
        &self,
        ui: &mut SetupUi,
        mut cfg: DeviceConfig,
    ) -> Result<DeviceConfig, SetupError> {
        if cfg.lacks_id() {
            return Err(no_id());
        }
        // The tuner is asked only if it was never set. Without an answer, the stored values.
        let ask_tuner = cfg.tuner.is_none();
        let detect = self.network.detect(&cfg.address, ask_tuner);
        if let Some(detected) = ui.wait_for(pages::asking(), detect).await? {
            cfg.is_dirac_supported = Some(detected.dirac);
            if ask_tuner && detected.tuner.is_some() {
                cfg.tuner = detected.tuner;
            }
        }
        let shown = Options::of(&cfg);
        let mut values = ui.ask(pages::configure(&cfg, shown, ui.expert())).await?;
        let (options, field) = loop {
            let read = shown.read(&values).and_then(|options| {
                read_address(values.get(pages::ADDRESS), cfg.shown_address())
                    .map(|address| (options, address))
            });
            let (options, address) = match read {
                Ok(read) => read,
                Err(message) => {
                    info!("invalid setup input: {message}");
                    values = ui.ask_again(message).await?;
                    continue;
                }
            };
            match address {
                AddressInput::Host(host) => {
                    let resolve = self.network.resolve(host, StoredIds::of(&cfg));
                    let Entered { address, host } = ui.wait_for(pages::asking(), resolve).await?;
                    break (options, AddressField::Entered { address, host });
                }
                AddressInput::Field(AddressField::Entered { address, host }) => {
                    // A plain wait, see `Network::other_receiver_at` for its limit: a page in
                    // between would make `ask_again` show the page without the entries of the
                    // user.
                    let ids = StoredIds::of(&cfg);
                    if self.network.other_receiver_at(&address, &ids).await {
                        info!("another receiver answers at {address}");
                        values = ui
                            .ask_again(format!("Another receiver answers at {address}"))
                            .await?;
                        continue;
                    }
                    break (options, AddressField::Entered { address, host });
                }
                AddressInput::Field(field) => break (options, field),
            }
        };
        let probe = options.use_telnet && values.checked(pages::PROBE_AGAIN);
        options.apply(&mut cfg);
        cfg.apply_address(field);
        if probe {
            self.probe(ui, &mut cfg).await?;
        }
        self.to_store(cfg)
    }

    /// The receiver at the address that the user entered. An empty list if no receiver answers.
    /// An invalid address is an `InvalidInput` error with the reason.
    async fn at_address(&self, text: &str) -> Result<Vec<Found>, SetupError> {
        let entered = parse_address(Some(text)).map_err(|message| {
            info!("invalid setup input: {message}");
            SetupError::invalid_input(message)
        })?;
        let Some(entered) = entered else {
            return Ok(Vec::new());
        };
        info!("asking the receiver at {entered}");
        Ok(match self.network.at_address(entered).await {
            Ok(found) => vec![found],
            Err(e) => {
                warn!("no receiver at the address: {e}");
                Vec::new()
            }
        })
    }
}

impl<N: Network> DeviceSetup for DenonSetup<N> {
    type Device = DeviceConfig;
    type Found = Found;
    /// A new receiver has its options on the page of [`DeviceSetup::pair`], before the probe.
    /// A configured receiver has them on the page of the own action [`CONFIGURE_DEVICE`].
    const SETTINGS_PAGES: &[&str] = &[];

    /// Search the network, or ask the receiver at the address of the address page. A receiver
    /// that does not answer at the address shows the address page again.
    async fn discover(&self, search: &Search) -> Result<Vec<Candidate<Found>>, SetupError> {
        let found = if let Some(text) = search.address() {
            self.at_address(text).await?
        } else {
            info!("discovering receivers");
            self.network.search().await.map_err(|e| {
                warn!("discovery failed: {e}");
                search_failed(&e)
            })?
        };
        let devices = self.store.all();
        Ok(found
            .into_iter()
            .map(|found| {
                let id = candidate_id(&found, &devices);
                Candidate::new(id, found.label(), found)
            })
            .collect())
    }

    /// Ask for the options of the chosen receiver, read it, and probe it with telnet. A
    /// configured receiver of the same receiver keeps its id and what the receiver showed to it.
    /// A configured receiver without an actor starts again, see [`ManagerHost::start_again`].
    async fn pair(&self, ui: &mut SetupUi, found: Found) -> Result<DeviceConfig, SetupError> {
        let defaults = Options::for_found(&found);
        let values = ui.ask(pages::options(&found, defaults)).await?;
        let options = ask_until_valid(ui, values, |v| defaults.read(v)).await?;
        info!(
            "adding {} ({})",
            logging::RemoteText(&found.name),
            logging::RemoteText(&found.model)
        );
        let identify = self.network.identify(&found.address);
        let identified = ui.wait_for(pages::asking(), identify).await??;
        // The receiver can have been changed while the options page was shown.
        let devices = self.store.all();
        let old = configured_of(
            &devices,
            identified.serial.as_deref(),
            identified.mac.as_deref(),
        );
        let mut cfg = new_config(found, identified, old, options);
        // Before the probe: a receiver without an id is not stored.
        if cfg.lacks_id() {
            return Err(no_id());
        }
        if cfg.use_telnet {
            self.probe(ui, &mut cfg).await?;
            // The device actor can have stored new names or learned values (see `keep_stored`)
            // while the probe and the turn-on page were shown.
            let devices = self.store.all();
            if let Some(fresh) = configured_of(&devices, cfg.serial(), cfg.mac()) {
                keep_stored(&mut cfg, fresh);
            }
        }
        self.to_store(cfg)
    }

    fn menu_actions(&self) -> Vec<MenuAction> {
        vec![MenuAction::for_device(
            CONFIGURE_DEVICE,
            "Configure a receiver",
        )]
    }

    async fn action(
        &self,
        ui: &mut SetupUi,
        action: &str,
        device: Option<DeviceConfig>,
    ) -> Result<Option<DeviceConfig>, SetupError> {
        match (action, device) {
            (CONFIGURE_DEVICE, Some(cfg)) => self.configure_device(ui, cfg).await.map(Some),
            _ => Err(SetupError::not_supported()),
        }
    }

    /// Checks nothing and always accepts the backup: the library calls it only after its own
    /// checks, and only for a backup that differs from the configured receivers. A restored
    /// receiver without an actor starts again, see [`ManagerHost::start_again`].
    fn check_restore(
        &self,
        devices: &[DeviceConfig],
    ) -> impl Future<Output = Result<(), SetupError>> + Send {
        for cfg in devices {
            self.host.start_again(&cfg.id);
        }
        std::future::ready(Ok(()))
    }

    /// See [`merge`].
    fn merge(
        &self,
        before: Option<&DeviceConfig>,
        stored: &DeviceConfig,
        edited: DeviceConfig,
    ) -> DeviceConfig {
        merge(before, stored, edited)
    }
}

#[cfg(test)]
mod tests;
