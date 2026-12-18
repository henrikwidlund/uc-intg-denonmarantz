// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! What the setup asks the receivers on the network: the [`Network`] trait and its values. The
//! tests use a fake network.

use crate::config_store::{DeviceConfig, ProbeResult, is_ip};
use crate::device::discovery::{self, Identified};
use denon_marantz::{Avr, Error as AvrError, Info, QuerySet, ReceiverIds, TunerInfo};
use log::{debug, info, warn};
use std::time::Duration;
use tokio::time::Instant;
use ucr_integration::setup::SetupErrorKind;

/// Finds and reads the receivers for the setup.
pub trait Network: Send + Sync + 'static {
    /// Search the network, and ask each receiver found whether it has Dirac and a tuner.
    fn search(&self) -> impl Future<Output = Result<Vec<Found>, AvrError>> + Send;

    /// The receiver at an address that the user entered: an IP address or a host name.
    fn at_address(&self, entered: String) -> impl Future<Output = Result<Found, AvrError>> + Send;

    /// Read the ids and the receiver values of the receiver at `host`.
    fn identify(
        &self,
        host: &str,
    ) -> impl Future<Output = Result<Identified, SetupErrorKind>> + Send;

    /// Ask the receiver at `host` whether it has Dirac, and with `ask_tuner` whether it has a
    /// tuner. `None` if it does not answer.
    fn detect(&self, host: &str, ask_tuner: bool) -> impl Future<Output = Option<Detected>> + Send;

    /// Whether a receiver that is not the one with `ids` answers at the IP address `ip` within
    /// 2 s. No answer is not another receiver: the receiver can be off.
    fn other_receiver_at(&self, ip: &str, ids: &StoredIds) -> impl Future<Output = bool> + Send;

    /// The host name `host` with the first of its IP addresses where the receiver with `ids`
    /// answers, or a receiver that cannot be compared with it. If none answers, the first IP
    /// address that did not answer as another receiver. If all IP addresses answer as other
    /// receivers, or the name cannot be resolved, the name itself as the address.
    fn resolve(&self, host: String, ids: StoredIds) -> impl Future<Output = Entered> + Send;

    /// Find out which values the receiver does not have, on an own telnet connection, see
    /// `discovery::probe`.
    fn probe(
        &self,
        host: &str,
        info: Info,
        stored: QuerySet,
        name: &str,
    ) -> impl Future<Output = Result<ProbeResult, AvrError>> + Send;
}

/// A receiver found by the setup.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one value of the receiver"
)]
pub struct Found {
    /// The IP address of the receiver, or a host name that could not be resolved.
    pub(crate) address: String,
    /// The host name that the user entered.
    pub(crate) host: Option<String>,
    /// The user entered the address on the address page.
    pub(crate) entered: bool,
    pub(crate) name: String,
    pub(crate) model: String,
    pub(crate) serial: Option<String>,
    /// 12 uppercase hexadecimal digits.
    pub(crate) mac: Option<String>,
    pub(crate) is_denon: bool,
    pub(crate) is_dirac_supported: bool,
    /// `None` if the setup could not find it out.
    pub(crate) has_tuner: Option<bool>,
    /// See `DeviceConfig::has_signal_check`. True if the setup could not find it out.
    pub(crate) signal_check: bool,
}

impl Found {
    /// The name with the model and the address, as the pages show it.
    pub(crate) fn label(&self) -> String {
        let address = self.host.as_deref().unwrap_or(&self.address);
        format!("{} ({} - {address})", self.name, self.model)
    }

    fn new(receiver: &denon_marantz::DiscoveredReceiver, detected: Detected) -> Self {
        Self {
            address: receiver.host.clone(),
            host: None,
            entered: false,
            name: receiver.display_name().to_owned(),
            model: receiver.model_name.clone().unwrap_or_default(),
            serial: receiver.serial_number.clone(),
            mac: receiver
                .mac_address
                .as_deref()
                .and_then(crate::config_store::mac_text),
            is_denon: receiver.brand != denon_marantz::Brand::Marantz,
            is_dirac_supported: detected.dirac,
            has_tuner: detected.tuner,
            signal_check: detected.signal_check,
        }
    }

    /// A receiver that the user gave the address of.
    fn from_identified(entered: Entered, id: &Identified, has_tuner: Option<bool>) -> Self {
        Self {
            address: entered.address,
            host: entered.host,
            entered: true,
            name: id.name.clone(),
            model: id.model.clone(),
            serial: id.serial.clone(),
            mac: id.mac.clone(),
            is_denon: id.is_denon,
            is_dirac_supported: id.is_dirac_supported,
            has_tuner,
            signal_check: signal_check(&id.info),
        }
    }
}

/// An address of a setup page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entered {
    /// See `DeviceConfig::address`.
    pub(crate) address: String,
    /// See `DeviceConfig::host`.
    pub(crate) host: Option<String>,
}

impl Entered {
    /// An IP address, without a host name.
    pub(crate) const fn ip(address: String) -> Self {
        Self {
            address,
            host: None,
        }
    }
}

/// The serial number and the MAC address of a configured receiver, to find it at an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredIds {
    pub(crate) serial: Option<String>,
    pub(crate) mac: Option<String>,
}

impl StoredIds {
    pub(crate) fn of(cfg: &DeviceConfig) -> Self {
        Self {
            serial: cfg.serial().map(str::to_owned),
            mac: cfg.mac().map(str::to_owned),
        }
    }

    /// Whether the receiver of `info` is this one, see [`crate::config_store::same_ids`].
    fn same(&self, info: &Info) -> Option<bool> {
        let stored = ReceiverIds {
            serial_number: self.serial.as_deref(),
            mac_address: self.mac.as_deref(),
        };
        crate::config_store::same_ids(stored, info.ids())
    }
}

/// What the setup asks the receiver for its option defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Detected {
    pub(crate) dirac: bool,
    /// `None` if it could not be found out.
    pub(crate) tuner: Option<bool>,
    /// See `DeviceConfig::has_signal_check`. True if it could not be found out.
    pub(crate) signal_check: bool,
}

/// The [`Network`] of the receivers.
///
/// Each future that reads a receiver is on the heap: it holds the state of a receiver connection,
/// which is over 10 KiB in a debug build. The setup runs on the main thread, and its stack is 1 MiB
/// on Windows.
#[derive(Debug, Clone, Copy, Default)]
pub struct Receivers;

impl Network for Receivers {
    fn search(&self) -> impl Future<Output = Result<Vec<Found>, AvrError>> + Send {
        Box::pin(async {
            let receivers = discovery::discover().await?;
            // The search does not say if the receiver has Dirac or a tuner: ask each one.
            let detected =
                futures::future::join_all(receivers.iter().map(|r| detect(&r.host))).await;
            Ok(receivers
                .iter()
                .zip(detected)
                .map(|(r, d)| Found::new(r, d))
                .collect())
        })
    }

    fn at_address(&self, entered: String) -> impl Future<Output = Result<Found, AvrError>> + Send {
        Box::pin(async move {
            let EnteredAvr { avr, at } = identify_entered(entered, ENTERED_TIMEOUT).await?;
            let id = Identified::new(&avr).map_err(|reason| {
                AvrError::InvalidRequest(format!("[{}] not used: {reason}", at.address))
            })?;
            let tuner = detect_tuner(&avr).await;
            Ok(Found::from_identified(at, &id, tuner))
        })
    }

    fn identify(
        &self,
        host: &str,
    ) -> impl Future<Output = Result<Identified, SetupErrorKind>> + Send {
        Box::pin(async move {
            let avr = discovery::identify(host, None)
                .await
                .map_err(|e| setup_error(&e))?;
            Identified::new(&avr).map_err(|reason| {
                warn!("[{host}] not used: {reason}");
                SetupErrorKind::Other
            })
        })
    }

    fn detect(&self, host: &str, ask_tuner: bool) -> impl Future<Output = Option<Detected>> + Send {
        Box::pin(async move {
            let avr = tokio::time::timeout(DETECT_TIMEOUT, discovery::identify(host, None))
                .await
                .ok()?
                .ok()?;
            let tuner = if ask_tuner {
                detect_tuner(&avr).await
            } else {
                None
            };
            Some(Detected {
                dirac: avr.info().dirac_live,
                tuner,
                signal_check: signal_check(&avr.info()),
            })
        })
    }

    fn other_receiver_at(&self, ip: &str, ids: &StoredIds) -> impl Future<Output = bool> + Send {
        Box::pin(async move {
            match tokio::time::timeout(DETECT_TIMEOUT, discovery::identify(ip, None)).await {
                Ok(Ok(avr)) => ids.same(&avr.info()) == Some(false),
                Ok(Err(e)) => {
                    debug!("[{ip}] identify failed, the address is saved without a check: {e}");
                    false
                }
                Err(_) => {
                    info!(
                        "[{ip}] no answer within {DETECT_TIMEOUT:?}, the address is saved without a check"
                    );
                    false
                }
            }
        })
    }

    fn resolve(&self, host: String, ids: StoredIds) -> impl Future<Output = Entered> + Send {
        Box::pin(resolve_within(host, ids, ENTERED_TIMEOUT))
    }

    fn probe(
        &self,
        host: &str,
        info: Info,
        stored: QuerySet,
        name: &str,
    ) -> impl Future<Output = Result<ProbeResult, AvrError>> + Send {
        Box::pin(discovery::probe(host, info, stored, name))
    }
}

/// The kind of setup error for an error of the receiver.
pub const fn setup_error(e: &AvrError) -> SetupErrorKind {
    if e.is_timeout() {
        SetupErrorKind::Timeout
    } else if e.is_unreachable() || e.is_network() {
        SetupErrorKind::ConnectionRefused
    } else {
        SetupErrorKind::Other
    }
}

/// Longest time for the resolve of one entered host name and the identify of all its IP
/// addresses. The resolve takes at most 3 s, and an address that cannot be reached fails after
/// about 3 s of connect tries: this leaves time for two such addresses.
pub const ENTERED_TIMEOUT: Duration = Duration::from_secs(10);

/// Time to wait for the answer of a receiver to the Dirac question, and for the receiver at a
/// changed IP address of a configured receiver.
const DETECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Time to open telnet for the tuner check, for each write and for each of its answers. The close
/// at the end can take up to 1 s more.
const TUNER_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

/// See [`Network::resolve`]. `limit` is the time for all of it, the resolve included: an IP
/// address without a result within it counts as one that did not answer.
pub async fn resolve_within(host: String, ids: StoredIds, limit: Duration) -> Entered {
    let deadline = Instant::now() + limit;
    let mut ips = Vec::new();
    // The first IP address that failed, and the number of IP addresses with a result.
    let mut failed = None;
    let mut tried = 0;
    let answered = tokio::time::timeout_at(deadline, async {
        ips = resolve_name(&host).await;
        for (i, ip) in ips.iter().enumerate() {
            let result = discovery::identify(ip, None).await;
            tried = i + 1;
            match result {
                Ok(avr) if ids.same(&avr.info()) != Some(false) => return Some(i),
                Ok(_) => debug!("[{host}] another receiver answers at {ip}"),
                Err(e) => {
                    debug!("[{host}] address {ip} failed: {e}");
                    failed.get_or_insert(i);
                }
            }
        }
        None
    })
    .await
    .unwrap_or_else(|_| {
        info!("[{host}] no answer within {limit:?}");
        None
    });
    let untried = (tried < ips.len()).then_some(tried);
    let address = if let Some(i) = answered.or(failed).or(untried) {
        ips.swap_remove(i)
    } else {
        if !ips.is_empty() {
            info!("[{host}] other receivers answer at all addresses");
        }
        host.clone()
    };
    Entered {
        address,
        host: Some(host),
    }
}

#[cfg(test)]
thread_local! {
    /// The IP addresses of each host name in the tests on this thread. Empty: no name can be
    /// resolved. `None`: the system resolves the names.
    pub static TEST_RESOLVE: std::cell::RefCell<Option<Vec<String>>> = const {
        std::cell::RefCell::new(None)
    };
}

/// The IP addresses of a host name. Empty if it cannot be resolved within
/// [`discovery::NETWORK_RETRY_TIMEOUT`].
async fn resolve_name(host: &str) -> Vec<String> {
    #[cfg(test)]
    if let Some(ips) = TEST_RESOLVE.with(|slot| slot.borrow().clone()) {
        return ips;
    }
    match tokio::time::timeout(discovery::NETWORK_RETRY_TIMEOUT, discovery::resolve(host)).await {
        Ok(Ok(ips)) => {
            info!("[{host}] host name resolved to {ips:?}");
            ips
        }
        Ok(Err(e)) => {
            info!("[{host}] host name not resolved: {e}");
            Vec::new()
        }
        Err(_) => {
            info!("[{host}] host name not resolved in time");
            Vec::new()
        }
    }
}

/// A receiver that answered at an entered address.
pub(super) struct EnteredAvr {
    pub(super) avr: Avr,
    /// The address that answered, and the entered host name.
    pub(super) at: Entered,
}

/// Identify the receiver at an entered address. A host name is resolved: the first of its IP
/// addresses that answers is used. If it cannot be resolved, the receiver is identified by the
/// name. If no address answers, the error of the last one. A host name gets `limit` for all of
/// it, the resolve included. After that, the error of the last address that failed, or a
/// timeout.
pub(super) async fn identify_entered(
    entered: String,
    limit: Duration,
) -> Result<EnteredAvr, AvrError> {
    if is_ip(&entered) {
        let avr = discovery::identify(&entered, None).await?;
        return Ok(EnteredAvr {
            avr,
            at: Entered::ip(entered),
        });
    }
    let deadline = Instant::now() + limit;
    let mut last_error = None;
    let answered = tokio::time::timeout_at(deadline, async {
        let ips = resolve_name(&entered).await;
        if ips.is_empty() {
            let result = discovery::identify(&entered, None).await;
            return Some(result.map(|avr| (avr, entered.clone())));
        }
        for ip in ips {
            match discovery::identify(&ip, None).await {
                Ok(avr) => return Some(Ok((avr, ip))),
                Err(e) => {
                    debug!("[{entered}] address {ip} failed: {e}");
                    last_error = Some(e);
                }
            }
        }
        None
    })
    .await;
    let (avr, address) = match answered {
        Ok(Some(result)) => result?,
        Ok(None) => return Err(last_error.unwrap_or_else(|| no_answer(&entered, limit))),
        Err(_) => {
            info!("[{entered}] no answer within {limit:?}");
            return Err(last_error.unwrap_or_else(|| no_answer(&entered, limit)));
        }
    };
    Ok(EnteredAvr {
        avr,
        at: Entered {
            address,
            host: Some(entered),
        },
    })
}

/// The error of an entered host name that got no answer within `limit`.
fn no_answer(entered: &str, limit: Duration) -> AvrError {
    AvrError::Timeout {
        request: format!("identify {entered}"),
        limit,
        sent: true,
    }
}

/// Ask the receiver if it supports Dirac Live and has a tuner. Without an answer: no Dirac, and
/// the tuner is not known.
async fn detect(host: &str) -> Detected {
    Receivers.detect(host, true).await.unwrap_or(Detected {
        dirac: false,
        tuner: None,
        signal_check: true,
    })
}

/// Telnet checks the signal itself (`CommApiVers` 0301 or higher), or the version is not known.
/// The same rule as `DeviceConfig::has_signal_check` for the stored version: a receiver without
/// `CommApiVers` has none, and a version that cannot be read is not known.
pub(super) fn signal_check(info: &Info) -> bool {
    discovery::receiver_kind(info).comm_api_version.is_none() || info.has_signal_check()
}

/// The default of the tuner option: from `Deviceinfo.xml`, else from the telnet check while the
/// receiver plays the tuner, else from the model name. `None` if it is not known: the user chooses.
async fn detect_tuner(avr: &Avr) -> Option<bool> {
    let info = avr.info();
    let tuner = match info.tuner {
        TunerInfo::Unknown => denon_marantz::probe_tuner(&info.host, TUNER_PROBE_TIMEOUT).await,
        known => known,
    };
    discovery::has_tuner(tuner, info.model_name.as_deref())
}
