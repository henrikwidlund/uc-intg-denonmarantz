// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Find receivers on the network and connect to them.

use crate::config_store::{self, DeviceConfig, Feature, ProbeResult};
use denon_marantz::proto::telnet::{PresetStore, preset_store, query_for_text};
use denon_marantz::proto::{NetworkAudioCommand, PlayingKind, Power};
use denon_marantz::{
    Ask, AskWait, Avr, AvrBuilder, Brand, Command, DiscoveredReceiver, Error, HeosPlayerStatus,
    HttpConfig, Info, InfoCheck, MissingId, MissingSources, PageStatus, Probe, Query, QuerySet,
    ReceiverType, SettingsAvailabilityDetails, SpecFeature, StableId, StartOptions, StartReport,
    Started, State, TelnetConfig, TelnetSync, TunerInfo, UpdateMethod, Zone,
};
use futures::FutureExt;
use log::{debug, info};
use std::borrow::Cow;
use std::net::IpAddr;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep, sleep_until, timeout};

/// Shortest time limit of one connect try, see [`Stall`].
pub(crate) const STALL_MIN: Duration = Duration::from_millis(200);
/// The time limit of a connect try is this many times the last connect.
const STALL_FACTOR: u32 = 3;
/// A longer time limit is not used: the receiver is slow, and its tries are not started again.
const STALL_MAX: Duration = Duration::from_secs(2);
/// How often a stalled try is started again in one connect.
const STALL_RESTARTS: u8 = 4;
/// How many connect times [`ConnectTimes`] keeps.
const CONNECT_TIMES: usize = 5;
/// Time allowed to open an HTTP connection to the receiver. On the local network it takes a few
/// milliseconds. After wake-up, a lost connect packet is sent again only after 1 s: a new try after
/// this time is faster.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_millis(250);
/// Time allowed to open a connection to the web interface on Windows. Windows reports a refused
/// connection only after about 2 seconds, and the driver must see the refusal to remove a stored
/// port and to mark a refused probe.
pub(crate) const WEB_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long the library tries again to open an HTTP connection that cannot be built, for example
/// while the network comes up after wake-up. Such a request was not sent, so this is safe for
/// commands too.
const CONNECT_RETRY: Duration = Duration::from_secs(3);
/// Time without telnet data after which the library sends a query. The link counts as lost when
/// there is still no data after the same time again.
const TELNET_KEEP_ALIVE: Duration = Duration::from_secs(10);
/// Time between connects while the network is not ready, for example right after wake-up. The fast
/// tries end after [`NETWORK_RETRY_TIMEOUT`].
pub(crate) const NETWORK_RETRY_INTERVAL: Duration = Duration::from_millis(50);
/// Longest time to retry fast while the network is not ready.
pub const NETWORK_RETRY_TIMEOUT: Duration = Duration::from_secs(3);

/// Discover all receivers. Takes about 3 seconds.
#[cfg(not(test))]
pub async fn discover() -> Result<Vec<DiscoveredReceiver>, Error> {
    denon_marantz::discover_all(&denon_marantz::DiscoveryConfig::default()).await
}

/// Search the network until the receiver of `cfg` answers, see [`find`]. If it does not answer,
/// the search takes its full time.
#[cfg(not(test))]
pub async fn discover_for(cfg: &DeviceConfig) -> Result<Vec<DiscoveredReceiver>, Error> {
    denon_marantz::discover_all_until(&denon_marantz::DiscoveryConfig::default(), |r| {
        is_receiver(cfg, r)
    })
    .await
}

/// Tests never search the network: they get [`TEST_DISCOVERY`], or no receivers.
#[cfg(test)]
pub async fn discover_for(_: &DeviceConfig) -> Result<Vec<DiscoveredReceiver>, Error> {
    discover().await
}

/// Tests never search the network: they get [`TEST_DISCOVERY`], or no receivers.
#[cfg(test)]
#[expect(clippy::unused_async, reason = "same signature as the search")]
pub async fn discover() -> Result<Vec<DiscoveredReceiver>, Error> {
    Ok(TEST_DISCOVERY
        .with(|slot| slot.borrow().clone())
        .unwrap_or_default())
}

/// The IP addresses of a host name, IPv4 first, without repeats. An IPv6 address has no brackets,
/// like the addresses of the setup. Link-local IPv6 addresses are left out, see [`usable`].
pub async fn resolve(host: &str) -> std::io::Result<Vec<String>> {
    let ips = tokio::net::lookup_host((host, 80)).await?;
    Ok(usable(ips.map(|a| a.ip())))
}

/// The addresses of `ips` as texts, IPv4 first, without repeats and without the link-local IPv6
/// addresses. An `IpAddr` has no scope id, and a link-local address needs one.
fn usable(ips: impl Iterator<Item = IpAddr>) -> Vec<String> {
    let mut ips: Vec<IpAddr> = ips.filter(|ip| !is_link_local(*ip)).collect();
    ips.sort_by_key(IpAddr::is_ipv6);
    ips.iter()
        .enumerate()
        .filter(|(i, ip)| !ips[..*i].contains(ip))
        .map(|(_, ip)| ip.to_string())
        .collect()
}

/// Returns `true` for a link-local IPv6 address.
pub const fn is_link_local(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local())
}

/// Find the receiver of a configuration in the discovered ones, see [`is_receiver`].
pub fn find<'a>(
    cfg: &DeviceConfig,
    found: &'a [DiscoveredReceiver],
) -> Option<&'a DiscoveredReceiver> {
    found.iter().find(|r| is_receiver(cfg, r))
}

/// Whether a discovered receiver is the receiver of a configuration, by its MAC address or serial
/// number. `false` if neither can be compared.
fn is_receiver(cfg: &DeviceConfig, r: &DiscoveredReceiver) -> bool {
    cfg.same_receiver(r.ids()) == Some(true)
}

/// What an earlier connection found out about a receiver. The type saves the type lookup. The brand
/// is used if the device description names none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    /// `None`: the type is looked up.
    pub receiver_type: Option<ReceiverType>,
    /// Used if the device description does not name a brand.
    pub brand: Brand,
    /// See `DeviceConfig::signal_secs`.
    pub signal_secs: u16,
    /// See `DeviceConfig::absent`.
    pub absent: QuerySet,
    /// See `DeviceConfig::known_quick_selects`. Set with `AvrBuilder::quick_selects`.
    pub quick_selects: Option<u8>,
}

impl Known {
    pub fn of(cfg: &DeviceConfig) -> Self {
        Self {
            // `Avr` is looked up each time: an error answer at the setup also gives `Avr`, and a
            // probe for `Avr` would keep that wrong type.
            receiver_type: cfg
                .receiver_type
                .map(config_store::ReceiverGeneration::library_type)
                .filter(|t| *t != ReceiverType::Avr),
            brand: cfg.setting_brand(),
            signal_secs: cfg.signal_secs(),
            absent: cfg.absent(),
            quick_selects: cfg.known_quick_selects(),
        }
    }
}

/// Identify a receiver and read its description: a few short HTTP requests. With a known type, only
/// the port of that type is asked.
///
/// If the receiver then reports another type, it is identified again without the known type.
///
/// If the answers do not prove the type, the library reports the oldest type (`Avr`). With a known
/// type that result is not used: it is an error, so the connect is tried again later and the wrong
/// type is not saved. A proven `Avr` is an error too: the stored type is newer.
pub async fn identify(host: &str, known: Option<Known>) -> Result<Avr, Error> {
    let avr = identify_with(host, known).await?;
    let Some(expected) = known.and_then(|k| k.receiver_type) else {
        return Ok(avr);
    };
    if avr.info().receiver_type == expected {
        return Ok(avr);
    }
    debug!(
        "[{host}] receiver type {} is not the stored {}, looking it up again",
        avr.info().receiver_type.name(),
        expected.name()
    );
    let unknown_type = known.map(|k| Known {
        receiver_type: None,
        ..k
    });
    let avr = identify_with(host, unknown_type).await?;
    let info = avr.info();
    if !info.type_proof.is_proven() || info.receiver_type == ReceiverType::Avr {
        return Err(Error::InvalidResponse {
            request: format!(
                "GET http://{host}:{}{}",
                expected.port(),
                denon_marantz::proto::DEVICE_INFO_PATH
            ),
            source: format!(
                "receiver type {} ({:?}), the stored type is {}",
                info.receiver_type.name(),
                info.type_proof,
                expected.name()
            )
            .into(),
        });
    }
    Ok(avr)
}

async fn identify_with(host: &str, known: Option<Known>) -> Result<Avr, Error> {
    let signal_secs = known.map_or(config_store::DEFAULT_SIGNAL_SECS, |k| k.signal_secs);
    let absent = known.map_or_default(|k| k.absent);
    builder(host, known, signal_secs, absent).connect().await
}

/// Connect with the values of an earlier connect. It sends no request: the start checks the
/// values, see [`Started::info_check`]. The sources in `missing` are not asked. The values in
/// `absent` are not offered, see `Info::absent`.
pub async fn connect_known(
    host: &str,
    info: Info,
    missing: MissingSources,
    signal_secs: u16,
    absent: QuerySet,
) -> Result<Avr, Error> {
    builder(host, None, signal_secs, absent)
        .known(info)
        .missing(missing)
        .connect()
        .await
}

/// Longest time of a telnet probe with all its tries. A receiver that sends many lines makes it
/// slower.
pub const PROBE_LIMIT: Duration = Duration::from_secs(300);
/// The most tries of one probe, within [`PROBE_LIMIT`].
const PROBE_TRIES: u8 = 3;

/// Holds the reads of the driver on one receiver connection off while a probe runs on it: a
/// refresh during a probe makes the probe incomplete. It also has the absent values, see
/// [`GateState::absent`]: the telnet reads leave them out, see [`GatedAvr::ask`]. The device actor
/// has one for all its connections. Use it through [`GatedAvr`]. Only the device actor makes one.
#[derive(Debug, Clone)]
pub struct ReadGate(Arc<GateState>);

#[derive(Debug)]
struct GateState {
    lock: tokio::sync::RwLock<()>,
    /// The absent values set last: by the device actor (see `DenonActor::absent_changed`) or by
    /// a probe on the connection (see [`GatedAvr::probe`]).
    absent: tokio::sync::watch::Sender<QuerySet>,
}

impl ReadGate {
    /// A gate for the connections of one device actor, without absent values.
    pub(super) fn new() -> Self {
        Self(Arc::new(GateState {
            lock: tokio::sync::RwLock::default(),
            absent: tokio::sync::watch::Sender::new(QuerySet::EMPTY),
        }))
    }

    /// Set the absent values, see [`GateState::absent`]. The reads that start later leave them
    /// out.
    pub(super) fn set_absent(&self, absent: QuerySet) {
        self.0.absent.send_replace(absent);
    }

    /// See [`GateState::absent`].
    fn absent(&self) -> QuerySet {
        *self.0.absent.borrow()
    }

    /// Run a read of the driver. It waits while a probe runs or waits to run. A read must not
    /// start another read: it would wait for a probe that waits for it.
    async fn read<T>(&self, read: impl Future<Output = T>) -> T {
        let _open = self.0.lock.read().await;
        read.await
    }

    /// Run a probe. It waits for the reads that run, and new reads wait for its end. `probe` must
    /// not call [`Self::read`]: it would wait for itself.
    async fn probe<T>(&self, probe: impl Future<Output = T>) -> T {
        let _closed = self.0.lock.write().await;
        probe.await
    }
}

/// A receiver connection whose reads wait while a probe runs on it, see [`ReadGate`]. All reads
/// of the driver on a connection go through here: clippy refuses the read methods of `Avr` in
/// other places (`clippy.toml`). Commands use [`Self::avr`] and do not wait: a read after a
/// command runs in a task of its own.
#[derive(Debug, Clone)]
pub struct GatedAvr {
    avr: Arc<Avr>,
    gate: ReadGate,
}

#[cfg(test)]
impl From<Avr> for GatedAvr {
    /// A connection with a gate of its own.
    fn from(avr: Avr) -> Self {
        Self::new(Arc::new(avr), ReadGate::new())
    }
}

impl GatedAvr {
    /// The connection `avr` with the gate of its device actor. Only the device actor makes one.
    pub(super) const fn new(avr: Arc<Avr>, gate: ReadGate) -> Self {
        Self { avr, gate }
    }

    /// Set the absent values (see [`GateState::absent`]) for the gate and for the connection
    /// (see `Avr::set_absent`). The lists and checks that the library makes later leave them
    /// out. The connection does not ask the receiver again.
    #[expect(
        clippy::disallowed_methods,
        reason = "the one place that sets the gate and the connection together"
    )]
    pub(super) fn set_absent(&self, absent: QuerySet) {
        self.gate.set_absent(absent);
        self.avr.set_absent(absent);
    }

    /// The connection, for commands and the state.
    pub const fn avr(&self) -> &Arc<Avr> {
        &self.avr
    }

    /// See `Avr::telnet_ask`. The absent values of the gate are left out, see
    /// [`ReadGate`]: the library does not filter [`Ask::Query`] and [`Ask::Raw`]. This and
    /// [`Self::ask_wait`] are the only places that filter the telnet reads of the driver.
    ///
    /// [`Ask::Group`] is not allowed: the library chooses the queries of a group by the values of
    /// the connection only. A debug build panics on it, a release build leaves it out.
    #[expect(clippy::disallowed_methods, reason = "the read waits for the gate")]
    pub async fn ask(&self, mut asks: Vec<Ask<'_>>) -> Result<(), Error> {
        debug_assert!(
            !asks.iter().any(|ask| matches!(ask, Ask::Group(_))),
            "a group in a read of the driver: {asks:?}"
        );
        let ask = async {
            // After the gate: a probe that ended before sets the absent values first.
            leave_out_absent(&mut asks, self.gate.absent());
            self.avr.telnet_ask(&asks).await
        };
        self.gate.read(ask).await
    }

    /// See `Avr::telnet_ask_wait`. As [`Self::ask`], and waits for the answers, at most `limit`.
    /// The time of `limit` starts after the gate. A probe waits for the end of the wait.
    /// A value `always` is asked also when it is absent, if `asks` has it as an [`Ask::Query`].
    #[expect(clippy::disallowed_methods, reason = "the read waits for the gate")]
    pub async fn ask_wait(
        &self,
        mut asks: Vec<Ask<'_>>,
        always: Option<Query>,
        limit: Duration,
    ) -> Result<AskWait, Error> {
        debug_assert!(
            !asks.iter().any(|ask| matches!(ask, Ask::Group(_))),
            "a group in a read of the driver: {asks:?}"
        );
        let ask = async {
            // After the gate: a probe that ended before sets the absent values first.
            let always = always
                .map(Ask::Query)
                .filter(|always| asks.contains(always));
            leave_out_absent(&mut asks, self.gate.absent());
            if let Some(always) = always
                && !asks.contains(&always)
            {
                asks.push(always);
            }
            self.avr.telnet_ask_wait(&asks, limit).await
        };
        self.gate.read(ask).await
    }

    /// See `Avr::update`.
    #[expect(clippy::disallowed_methods, reason = "the read waits for the gate")]
    pub async fn update(&self) -> Result<(), Error> {
        self.gate.read(self.avr.update()).await
    }

    /// See `Avr::update_settings_availability`.
    #[expect(clippy::disallowed_methods, reason = "the read waits for the gate")]
    pub async fn update_settings_availability(&self) -> Result<SettingsAvailabilityDetails, Error> {
        self.gate
            .read(self.avr.update_settings_availability())
            .await
    }

    /// See `Avr::refresh_signal_pages`.
    #[expect(clippy::disallowed_methods, reason = "the read waits for the gate")]
    pub async fn refresh_signal_pages(&self) -> Result<(), Error> {
        self.gate.read(self.avr.refresh_signal_pages()).await
    }

    /// See `Avr::update_signal_and_settings`.
    #[expect(clippy::disallowed_methods, reason = "the read waits for the gate")]
    pub async fn update_signal_and_settings(&self) -> Result<PageStatus, Error> {
        self.gate.read(self.avr.update_signal_and_settings()).await
    }

    /// See `Avr::telnet_refresh`.
    #[cfg(test)]
    #[expect(clippy::disallowed_methods, reason = "the read waits for the gate")]
    pub async fn telnet_refresh(&self) -> Result<(), Error> {
        self.gate.read(self.avr.telnet_refresh()).await
    }

    /// Ask the receiver for the names. It does not wait for the answers.
    #[expect(clippy::disallowed_methods, reason = "the read waits for the gate")]
    pub async fn read_names(&self, names: Names) {
        let read = async {
            match names {
                Names::TunerPresets => self.avr.tuner().request_presets().await,
                Names::NetworkFavorites => {
                    let list = Command::NetworkAudio(NetworkAudioCommand::PresetNames);
                    self.avr.send(Zone::Main, list).await
                }
            }
        };
        if let Err(e) = self.gate.read(read).await {
            debug!("[{}] {names:?} not read: {e}", self.avr.info().host);
        }
    }

    /// Probe on this connection, see [`probe`]. The reads of the driver wait for its end. The
    /// time limit `limit` starts now: the wait for the reads that run counts. The firmware of the
    /// result is the one of the connection. The device actor stores each result: its absent
    /// values go to the gate before the reads go on.
    ///
    /// # Errors
    ///
    /// See [`probe`].
    pub async fn probe(
        &self,
        stored: QuerySet,
        name: &str,
        limit: Duration,
    ) -> Result<ProbeResult, Error> {
        let end = Instant::now() + limit;
        let probe = async {
            let result = probe_on(&self.avr, stored, name, end).await;
            if let Ok(probe) = &result {
                self.set_absent(probe.absent);
            }
            result
        };
        self.gate.probe(probe).await
    }
}

/// Remove from `asks` the values in `absent`, and every [`Ask::Group`] (see [`GatedAvr::ask`]).
/// A text query counts by its value, see `query_for_text`.
fn leave_out_absent(asks: &mut Vec<Ask<'_>>, absent: QuerySet) {
    asks.retain(|&ask| match ask {
        Ask::Query(query) => !absent.contains(query),
        Ask::Raw(text) => query_for_text(text).is_none_or(|query| !absent.contains(query)),
        Ask::Group(_) => false,
        _ => true,
    });
}

/// Find out which values the receiver does not have, see `Avr::telnet_probe`. `stored` has the
/// absent values of the earlier probes and the stored signal marks, see `DeviceConfig::absent`.
///
/// The probe has its own telnet connection with the values `info`, without the signal check. Use
/// it only when the driver has no telnet connection to the receiver: some receivers allow only
/// one. A probe that is not complete, for example after its time limit, is made again, up to
/// [`PROBE_TRIES`] times in [`PROBE_LIMIT`] in all. A lost connection is an error. On a receiver
/// with HEOS, it also opens HEOS, see [`probe_within`].
///
/// # Errors
///
/// `Error::MainZoneOff` if the main zone is not on, and the errors of the telnet connect and of
/// `Avr::telnet_probe`.
pub async fn probe(
    host: &str,
    info: Info,
    stored: QuerySet,
    name: &str,
) -> Result<ProbeResult, Error> {
    probe_within(host, info, stored, name, PROBE_LIMIT).await
}

/// [`probe`] with the time limit `limit` for all tries. On a receiver with HEOS, it also opens
/// HEOS and waits up to [`HEOS_PROBE_WAIT`] after the probe, so that the result has the HEOS
/// version. At the end, and also when the probe is canceled, for example after a setup abort,
/// dropping the `Avr` closes its connections gracefully in the background while the runtime runs.
/// The result can come before the close ends.
pub(crate) async fn probe_within(
    host: &str,
    info: Info,
    stored: QuerySet,
    name: &str,
    limit: Duration,
) -> Result<ProbeResult, Error> {
    let avr = builder(host, None, 0, stored).known(info).connect().await?;
    avr.telnet_connect().await?;
    // HEOS opens while the probe runs: the result gets the HEOS version. Without it, the device
    // actor adds the version later, see `DeviceConfig::add_heos_version`.
    let heos = heos_ready(&avr);
    tokio::pin!(heos);
    let mut ready = None;
    // The own connection has no other reads: no gate.
    let probe = probe_on(&avr, stored, name, Instant::now() + limit);
    tokio::pin!(probe);
    let result = loop {
        tokio::select! {
            result = &mut probe => break result,
            heos = &mut heos, if ready.is_none() => ready = Some(heos),
        }
    };
    let mut result = result?;
    let ready = match ready {
        Some(ready) => ready,
        None => timeout(HEOS_PROBE_WAIT, heos).await.unwrap_or(false),
    };
    if ready {
        result.firmware = avr.firmware();
    } else {
        debug!("[{name}] HEOS not ready at the end of the probe: no HEOS version");
    }
    Ok(result)
}

/// Longest wait for HEOS after the probe on the own connection, see [`probe_within`].
const HEOS_PROBE_WAIT: Duration = Duration::from_secs(5);

/// Open HEOS on `avr` and wait until it finds the player of the receiver. Returns false at
/// once for a receiver without HEOS, and if HEOS does not open.
async fn heos_ready(avr: &Avr) -> bool {
    if !avr.info().has_heos() {
        return false;
    }
    // Tests open HEOS only with a fake.
    #[cfg(test)]
    if super::heos::TEST_HEOS.with(std::cell::Cell::get).is_none() {
        return false;
    }
    if let Err(e) = avr.heos_connect().await {
        debug!("[{}] HEOS for the probe: {e}", avr.info().host);
        return false;
    }
    avr.watch_heos_status()
        .wait_for(|status| matches!(status, HeosPlayerStatus::Ready(_)))
        .await
        .is_ok()
}

/// Probe on the telnet connection of `avr` until `end`, see [`GatedAvr::probe`]. A connection
/// with other reads must run it in the probe of its gate.
#[expect(
    clippy::disallowed_methods,
    reason = "runs in the probe of the gate, or on a connection without other reads"
)]
async fn probe_on(
    avr: &Avr,
    stored: QuerySet,
    name: &str,
    end: Instant,
) -> Result<ProbeResult, Error> {
    let probe = probe_tries(end, name, |rest| avr.telnet_probe(rest)).await?;
    let result = ProbeResult::new(&probe, stored);
    info!(
        "[{name}] telnet probe: complete {}, {} answered, absent {:?}, unknown {:?}",
        result.complete,
        probe.answered.len(),
        result.absent,
        result.unknown
    );
    Ok(result)
}

/// Run `try_once` until its probe is complete, up to [`PROBE_TRIES`] times. The tries end at
/// `end`: each one gets the time that is left.
async fn probe_tries<F: Future<Output = Result<Probe, Error>>>(
    end: Instant,
    name: &str,
    mut try_once: impl FnMut(Duration) -> F,
) -> Result<Probe, Error> {
    let mut tries = 1;
    loop {
        let rest = end.saturating_duration_since(Instant::now());
        let probe = try_once(rest).await?;
        if probe.complete || tries == PROBE_TRIES || Instant::now() >= end {
            return Ok(probe);
        }
        debug!("[{name}] telnet probe not complete, probing again");
        tries += 1;
    }
}

/// The builder of a connection, with the signal check every `signal_secs` and the values in
/// `absent` not offered. A test can change it, so that the library talks to a fake receiver.
fn builder(host: &str, known: Option<Known>, signal_secs: u16, absent: QuerySet) -> AvrBuilder {
    let telnet = telnet_config(signal_secs);
    #[cfg(test)]
    TEST_SIGNAL_CHECKS.with(|s| s.borrow_mut().push(telnet.signal_check));
    let mut builder = Avr::builder(host)
        .http_config(http_config())
        .web_interface_config(web_interface_config())
        .telnet_config(telnet)
        .absent(absent);
    if let Some(known) = known {
        builder = builder.brand(known.brand);
        if let Some(receiver_type) = known.receiver_type {
            builder = builder.probes(&[(receiver_type, receiver_type.port())]);
        }
        if let Some(quick_selects) = known.quick_selects {
            builder = builder.quick_selects(quick_selects);
        }
    }
    #[cfg(test)]
    if let Some(configure) = TEST_BUILDER.with(|slot| slot.borrow().clone()) {
        return configure(host, builder);
    }
    builder
}

/// The HTTP settings of a connection.
fn http_config() -> HttpConfig {
    let mut config = HttpConfig::default();
    config.connect_timeout = CONNECT_TIMEOUT;
    config.connect_retry = CONNECT_RETRY;
    config
}

/// The settings of the requests to the web interface.
const fn web_interface_config() -> HttpConfig {
    let mut config = HttpConfig::web_interface();
    if cfg!(windows) {
        config.connect_timeout = WEB_CONNECT_TIMEOUT;
    }
    config
}

/// The telnet settings with the signal check of the library every `signal_secs` (see
/// `DeviceConfig::signal_secs`). 0 turns the check off. Less than `MIN_SIGNAL_SECS` counts as
/// `MIN_SIGNAL_SECS`: the library does not accept it. A link without data is checked after
/// `TELNET_KEEP_ALIVE` and counts as lost after twice that time. `stable_after` is also
/// `TELNET_KEEP_ALIVE`: a connection that ends sooner has not shown that the link works. What the
/// library does with such a connection is the rule of `TelnetConfig::stable_after`. The reconnect
/// waits are the library defaults (`TelnetConfig::reconnect_min` and `reconnect_max`).
fn telnet_config(signal_secs: u16) -> TelnetConfig {
    let secs = signal_secs.max(config_store::MIN_SIGNAL_SECS);
    let mut config = TelnetConfig::default();
    config.keep_alive = TELNET_KEEP_ALIVE;
    config.stable_after = TELNET_KEEP_ALIVE;
    config.signal_check = (signal_secs > 0).then(|| Duration::from_secs(u64::from(secs)));
    config
}

/// A function that sets up the builder of the tests on this thread. It gets the host.
#[cfg(test)]
pub type TestBuilder = Rc<dyn Fn(&str, AvrBuilder) -> AvrBuilder>;

#[cfg(test)]
thread_local! {
    pub static TEST_BUILDER: std::cell::RefCell<Option<TestBuilder>> = const {
        std::cell::RefCell::new(None)
    };
    /// The signal check time of the library for each `builder` call on this thread.
    pub static TEST_SIGNAL_CHECKS: std::cell::RefCell<Vec<Option<Duration>>> = const {
        std::cell::RefCell::new(Vec::new())
    };
    /// The receivers that the search finds in the tests on this thread.
    pub static TEST_DISCOVERY: std::cell::RefCell<Option<Vec<DiscoveredReceiver>>> = const {
        std::cell::RefCell::new(None)
    };
}

/// The time limit of the tries of one connect.
///
/// After wake-up, the Wi-Fi link of the Remote can go down for a short time. A lost packet then
/// waits for the TCP resend (1 s or more). A new try is faster.
#[derive(Debug)]
pub struct Stall {
    /// `None`: the tries have no time limit.
    limit: Option<Duration>,
    /// How often a stalled try can still be started again.
    restarts: u8,
}

impl Stall {
    /// The limit is [`STALL_FACTOR`] times `last`, a normal connect time (see
    /// [`ConnectTimes::fastest`]), and at least [`STALL_MIN`]. Without `last`, or if the limit is
    /// over [`STALL_MAX`], there is no limit.
    pub fn new(last: Option<Duration>) -> Self {
        let limit = last
            .map(|last| last.saturating_mul(STALL_FACTOR).max(STALL_MIN))
            .filter(|limit| *limit <= STALL_MAX);
        Self {
            limit,
            restarts: STALL_RESTARTS,
        }
    }
}

/// The times of the last connects. A slow connect after wake-up must not raise the limit of
/// [`Stall`]: the next wake-up would then wait for a lost packet (1 s) instead of starting again.
#[derive(Debug, Default)]
pub struct ConnectTimes {
    times: [Option<Duration>; CONNECT_TIMES],
    next: usize,
}

impl ConnectTimes {
    /// Keep `took`. It replaces the oldest time.
    pub const fn add(&mut self, took: Duration) {
        self.times[self.next] = Some(took);
        self.next = (self.next + 1) % CONNECT_TIMES;
    }

    /// The fastest of the kept times.
    pub fn fastest(&self) -> Option<Duration> {
        self.times.iter().flatten().min().copied()
    }
}

/// Identify a receiver, see [`retry`].
pub async fn identify_retry(
    host: &str,
    known: Option<Known>,
    deadline: Instant,
    stall: &mut Stall,
) -> Result<Avr, Error> {
    let (avr, _) = retry("identify", host, deadline, stall, || identify(host, known)).await?;
    Ok(avr)
}

/// Start the receiver as [`start`] does, see [`retry`]. A connect with known values sends its
/// first request here. Also gives the time of the try that worked.
pub async fn start_retry(
    avr: &Arc<Avr>,
    telnet: bool,
    deadline: Instant,
    stall: &mut Stall,
) -> Result<(Started, Duration), Error> {
    retry("start", &avr.info().host, deadline, stall, || {
        start(avr, telnet)
    })
    .await
}

/// Run `step` until it works. A try that takes longer than the limit of `stall` is started again.
/// After a network error, `step` runs again after a short delay, until `deadline`. Also gives the
/// time of the try that worked. `step_name` names the step in the log.
async fn retry<T, F: Future<Output = Result<T, Error>>>(
    step_name: &str,
    host: &str,
    deadline: Instant,
    stall: &mut Stall,
    mut step: impl FnMut() -> F,
) -> Result<(T, Duration), Error> {
    let begin = Instant::now();
    let mut stalls = 0u8;
    let mut network_errors = 0u16;
    let tries = |ok: bool, last: Duration, stalls: u8, network_errors: u16| {
        debug!(
            "[{host}] {step_name} {} after {} ms: {stalls} stalled, {network_errors} network \
             errors, last try {} ms",
            if ok { "done" } else { "failed" },
            begin.elapsed().as_millis(),
            last.as_millis()
        );
    };
    loop {
        let started = Instant::now();
        let result = match stall.limit.filter(|_| stall.restarts > 0) {
            None => step().await,
            Some(limit) => {
                let Ok(result) = timeout(limit, step()).await else {
                    stall.restarts -= 1;
                    stalls += 1;
                    debug!(
                        "[{host}] {step_name} stalled after {} ms, starting again",
                        limit.as_millis()
                    );
                    continue;
                };
                result
            }
        };
        match result {
            Ok(value) => {
                let took = started.elapsed();
                tries(true, took, stalls, network_errors);
                return Ok((value, took));
            }
            // The library tries again while the connection cannot be built. A connection that
            // closed before the answer is tried again here.
            Err(e) if e.is_network() && Instant::now() + NETWORK_RETRY_INTERVAL < deadline => {
                // One line for the first failure only: wake-up can need many tries.
                if network_errors == 0 {
                    debug!("[{host}] network not ready: {e}");
                }
                network_errors = network_errors.saturating_add(1);
                sleep(NETWORK_RETRY_INTERVAL).await;
            }
            Err(e) => {
                tries(false, started.elapsed(), stalls, network_errors);
                return Err(e);
            }
        }
    }
}

/// Longest wait for the telnet answers of the start, with the extra values.
const TELNET_WAIT: Duration = Duration::from_secs(25);

/// Start the receiver: read the zones, then telnet and the web pages follow in the background.
/// In HTTP mode the settings that otherwise only telnet gives are not read: no entity shows them.
#[expect(
    clippy::disallowed_methods,
    reason = "new connection: no probe before its start ends"
)]
pub async fn start(avr: &Arc<Avr>, telnet: bool) -> Result<Started, Error> {
    let options = StartOptions::new()
        .telnet(telnet)
        .telnet_wait(TELNET_WAIT)
        .settings(telnet);
    // Tests open HEOS only with a fake.
    #[cfg(test)]
    let options = options.heos(super::heos::TEST_HEOS.with(std::cell::Cell::get).is_some());
    avr.start_with(options).await
}

/// First wait between telnet connects that are not fast tries. It doubles after each failure.
const TELNET_RETRY_MIN: Duration = Duration::from_millis(500);
/// Longest wait between telnet connects.
const TELNET_RETRY_MAX: Duration = Duration::from_secs(30);

/// Open telnet after it was not open at the end of the start. After a failed first connect,
/// nothing in the library tries again. After a network error, it tries again every
/// [`NETWORK_RETRY_INTERVAL`] until `fast_until`, then with a growing wait. Ends when
/// `Avr::telnet_connect` returns `Ok`: telnet is open, or the telnet task of the library runs and
/// keeps telnet from then on.
///
/// `wake` ends the wait after the last try, but not sooner than [`TELNET_RETRY_MIN`] after that
/// try. A wait that is shorter, as in the fast tries, stays as it is. A wake during a try ends the
/// wait after that try. A wake during a wait ends only that wait. A wake that is still stored when
/// a try starts is dropped: that try serves it.
pub async fn keep_telnet(avr: Arc<Avr>, fast_until: Instant, name: String, wake: Rc<Notify>) {
    let mut wait = TELNET_RETRY_MIN;
    let mut first = true;
    loop {
        // A wake that came before this try is served by this try.
        let _ = wake.notified().now_or_never();
        let Err(e) = avr.telnet_connect().await else {
            return;
        };
        if first {
            debug!("[{name}] telnet not open, trying again: {e}");
            first = false;
        }
        let pause = if e.is_network() && Instant::now() + NETWORK_RETRY_INTERVAL < fast_until {
            NETWORK_RETRY_INTERVAL
        } else {
            let pause = wait;
            wait = (wait * 2).min(TELNET_RETRY_MAX);
            pause
        };
        let earliest = Instant::now() + TELNET_RETRY_MIN;
        let woken = async {
            wake.notified().await;
            sleep_until(earliest).await;
        };
        tokio::select! {
            () = sleep(pause) => {}
            () = woken => {}
        }
    }
}

/// Time before a web page or a telnet query that failed is tried again.
pub const PAGE_RETRY_DELAY: Duration = Duration::from_secs(4);
/// How often a web page that failed ([`PageStatus::is_failed`]) is read again. A page that the
/// receiver does not have is not retried.
const PAGE_RETRIES: usize = 3;

/// The web pages of the start that the receiver did not give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Missing {
    availability: bool,
    signal: bool,
}

impl Missing {
    fn of(report: &StartReport) -> Self {
        let signal = report.signal.is_failed();
        report.web_interface.as_ref().map_or(
            Self {
                availability: true,
                signal: true,
            },
            |pages| Self {
                availability: pages.availability.pages.iter().any(|(_, s)| s.is_failed()),
                signal: signal
                    || pages.video_signal.is_failed()
                    || pages.audio_channels.is_failed(),
            },
        )
    }

    const fn any(self) -> bool {
        self.availability || self.signal
    }
}

/// Values that the driver reads after the connect, in addition to the ones of the library. The
/// entities need them. The picture mode is last.
pub(crate) const EXTRA_QUERIES: [Query; 18] = [
    Query::Sleep,
    Query::HdmiOutput,
    Query::SpeakerPreset,
    Query::DigitalCodec,
    Query::AllZoneStereo,
    Query::AudioDelay,
    Query::ReferenceLevel,
    Query::DynamicVolume,
    Query::Bass,
    Query::Treble,
    Query::MultEq,
    Query::BluetoothLevel,
    Query::SoundModeCategory,
    // The toggles of these need the current value.
    Query::DialogLevel,
    Query::SubwooferLevel,
    Query::Imax,
    Query::TactileChannel,
    Query::PictureMode,
];

/// Values that some receivers never answer, or only in some sound modes. The start waits for
/// each value that it asks, so it asks none of these: they are asked once per connection after
/// the start, see [`read_late_values`]. The number of each value needs a stored answer of the
/// receiver, see `DeviceConfig::lacks_answer`.
pub(crate) const LATE_QUERIES: [Query; 4] = [
    Query::CenterLevel,
    Query::DialogControl,
    Query::LfeLevel,
    Query::BassSync,
];

/// The values of older receivers. The library tells which ones the receiver has.
pub(crate) const OLDER_QUERIES: [Query; 10] = [
    Query::ProLogicMode,
    Query::SurroundBackMode,
    Query::FrontHeight,
    Query::DynamicCompression,
    Query::AutoFlagDetect,
    Query::AudysseyDsx,
    Query::StageWidth,
    Query::StageHeight,
    Query::HeightGain,
    Query::InstaPrevue,
];

/// What the receiver of a configuration has of the names that are read once per connection.
#[derive(Debug, Clone, Copy)]
pub struct ExtraReads {
    /// The names of the network favorites.
    favorites: bool,
    /// The tuner presets.
    tuner_presets: bool,
}

impl ExtraReads {
    pub fn new(cfg: &DeviceConfig) -> Self {
        Self {
            favorites: cfg.offers(Feature::Spec(SpecFeature::NetworkAudio)),
            tuner_presets: cfg.offers(Feature::Tuner),
        }
    }
}

/// Queue the extra values and the values of older receivers that the receiver may have. It does
/// not wait for the answers. It waits while a probe runs, and leaves out the values that the
/// stored probe found missing, see [`GatedAvr::ask`].
pub async fn read_extra_values(avr: &GatedAvr) {
    let info = avr.avr().info();
    let asks: Vec<Ask<'_>> = EXTRA_QUERIES
        .into_iter()
        .chain(OLDER_QUERIES)
        .filter(|&query| info.offers(query))
        .map(Ask::from)
        .collect();
    if let Err(e) = avr.ask(asks).await {
        debug!("[{}] extra values not read: {e}", info.host);
    }
}

/// Queue the values of [`LATE_QUERIES`] that the receiver may have. It does not wait for the
/// answers. It waits while a probe runs, and leaves out the values that the stored probe found
/// missing, see [`GatedAvr::ask`]. Call it only after the start has ended: the start waits for
/// the queries that are queued before its end.
async fn read_late_values(avr: &GatedAvr) {
    let info = avr.avr().info();
    let asks: Vec<Ask<'_>> = LATE_QUERIES
        .into_iter()
        .filter(|&query| info.offers(query))
        .map(Ask::from)
        .collect();
    if let Err(e) = avr.ask(asks).await {
        debug!("[{}] late values not read: {e}", info.host);
    }
}

/// What [`after_start`] calls.
pub struct StartEvents<C, W, S> {
    /// Gets other receiver values than the stored ones.
    pub changed: C,
    /// The start could not connect to the web interface.
    pub web_unreachable: W,
    /// The answers of the start are in (telnet only).
    pub synced: S,
}

/// Pass other receiver values than the stored ones to `changed` as soon as the start has checked
/// them. With telnet, it then waits for the end of the start and the answers of its telnet
/// queries, and runs [`read_missing_pages`]. In HTTP mode it ends after the pages of the start
/// and does not call `synced`. Runs in the background: commands do not wait for it. The reads
/// wait while a probe runs, see [`ReadGate`]. Calls `web_unreachable` if the start could not
/// connect to the web interface.
pub async fn after_start(
    avr: GatedAvr,
    mut started: Started,
    telnet: bool,
    name: String,
    delay: Duration,
    events: StartEvents<impl FnOnce(Info), impl FnOnce(), impl FnOnce()>,
) {
    let StartEvents {
        changed,
        web_unreachable,
        synced,
    } = events;
    // The extra values are queued before the wait: it covers the queries that wait at the call.
    if telnet {
        read_extra_values(&avr).await;
    }
    match started.info_check().await {
        InfoCheck::Changed(info) => changed(Info::clone(info)),
        InfoCheck::Failed(e) => debug!("[{name}] stored receiver values not checked: {e}"),
        _ => {}
    }
    // With HTTP only, the pages are not read again here: the HTTP poll reads the signal pages.
    if !telnet {
        if web_unreached(started.basic_synced().await) {
            web_unreachable();
        }
        return;
    }
    let report = started.all_synced().await;
    if report.telnet_sync == TelnetSync::NoAnswer {
        debug!("[{name}] no answer to the telnet queries of the start");
    }
    if web_unreached(report) {
        web_unreachable();
    }
    let missing = Missing::of(report);
    let unanswered = report.telnet_not_answered.clone();
    // `Started` holds the receiver, so the reads would not stop after a reconnect.
    drop(started);
    read_missing_pages(avr, missing, unanswered, name, delay, synced).await;
}

/// Returns true if the start could not open a connection to the web interface. A timeout and a
/// connection that fails after the request was sent do not count: a busy receiver can answer
/// late or close a connection.
fn web_unreached(report: &StartReport) -> bool {
    report
        .web_interface
        .as_ref()
        .is_err_and(|e| e.is_network() && e.is_not_sent())
}

/// The receiver sometimes answers a web page with an error or not at all, and does not answer
/// every telnet query when it is busy. The library asks once more at once. A page that answers
/// 500 to both tries is not read again on this connection, and no page is read again when
/// `MissingSources::web_interface` is set. This reads the other pages again after a pause, and
/// asks the `unanswered` telnet queries once more, so that their values do not stay empty until
/// the next connect. Call it when the answers of the start are in. It calls `synced` first.
/// Then it asks the late values, see [`read_late_values`]: the start has ended, so it does not
/// wait for them, and they are not asked again on this connection.
async fn read_missing_pages(
    avr: GatedAvr,
    mut missing: Missing,
    unanswered: Vec<Cow<'static, str>>,
    name: String,
    delay: Duration,
    synced: impl FnOnce(),
) {
    synced();
    read_late_values(&avr).await;
    for attempt in 1..=PAGE_RETRIES {
        if !missing.any() {
            break;
        }
        sleep(delay).await;
        // Nobody else holds the receiver after a reconnect: stop.
        if Arc::strong_count(avr.avr()) <= 1 {
            return;
        }
        debug!("[{name}] reading web pages again, try {attempt}");
        if missing.availability {
            match avr.update_settings_availability().await {
                Ok(read) => missing.availability = read.pages.iter().any(|(_, s)| s.is_failed()),
                Err(e) => debug!("[{name}] settings pages not read: {e}"),
            }
        }
        if missing.signal {
            match avr.refresh_signal_pages().await {
                Ok(()) => missing.signal = false,
                Err(e) => debug!("[{name}] signal pages not read: {e}"),
            }
        }
    }
    // Once: the receiver can drop a query now and then, and one more try is enough.
    if unanswered.is_empty() {
        return;
    }
    sleep(delay).await;
    if Arc::strong_count(avr.avr()) <= 1 {
        return;
    }
    debug!(
        "[{name}] asking {} telnet queries again: {unanswered:?}",
        unanswered.len()
    );
    let asks: Vec<Ask<'_>> = unanswered.iter().map(|query| Ask::Raw(query)).collect();
    if let Err(e) = avr.ask(asks).await {
        debug!("[{name}] telnet queries not asked again: {e}");
    }
}

/// What the setup needs to know about a receiver.
#[derive(Debug, Clone)]
pub struct Identified {
    /// The MAC address, or the serial number on old receivers that do not give a MAC address. It
    /// is the id of the receiver.
    pub id: String,
    pub id_kind: config_store::IdKind,
    pub serial: Option<String>,
    /// 12 uppercase hexadecimal digits.
    pub mac: Option<String>,
    pub name: String,
    pub model: String,
    pub is_denon: bool,
    pub is_dirac_supported: bool,
    pub support_sound_mode: bool,
    pub kind: config_store::ReceiverKind,
    /// For the next connect, see [`DeviceConfig::info`].
    pub info: Info,
}

/// Why [`Identified::new`] cannot use a receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotUsed {
    /// The answers do not prove the receiver type.
    TypeNotProven,
    /// The receiver did not send its description.
    NoDescription,
    /// The receiver gave no MAC address.
    NoMac,
    /// The old receiver gave no serial number.
    NoSerial,
    /// The receiver gave no id for another reason.
    NoId,
}

impl NotUsed {
    /// The reason, for the log.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::TypeNotProven => "the answers do not prove the receiver type",
            Self::NoDescription => "the receiver did not send its description",
            Self::NoMac => "the receiver gave no MAC address",
            Self::NoSerial => "the receiver gave no serial number",
            Self::NoId => "the receiver gave no id",
        }
    }
}

impl Identified {
    /// Fails if the answers do not prove the receiver type, if the description was not read, or
    /// if the receiver gives no MAC address and is not an old receiver with a serial number.
    pub fn new(avr: &Avr) -> Result<Self, NotUsed> {
        let info = avr.info();
        let id = info.stable_id();
        if matches!(id, Err(MissingId::TypeNotProven)) {
            return Err(NotUsed::TypeNotProven);
        }
        // The library reads no description without a manufacturer. The name, model and brand
        // come from the description and are not read again.
        if info.manufacturer.is_none() {
            return Err(NotUsed::NoDescription);
        }
        let (id, id_kind) = match id {
            Ok(StableId::Mac(mac)) => (mac.to_string(), config_store::IdKind::Mac),
            Ok(StableId::Serial(serial)) => (serial.into_owned(), config_store::IdKind::Serial),
            Err(MissingId::MacAddress) => return Err(NotUsed::NoMac),
            Err(MissingId::SerialNumber) => return Err(NotUsed::NoSerial),
            Err(_) => return Err(NotUsed::NoId),
        };
        Ok(Self {
            id,
            id_kind,
            serial: info.serial_number.clone(),
            mac: mac_address(&info),
            name: info.display_name().to_owned(),
            model: info.model_name.clone().unwrap_or_default(),
            is_denon: info.brand != Brand::Marantz,
            is_dirac_supported: info.dirac_live,
            // Receivers that are not AVR-X have no sound mode list.
            support_sound_mode: info.receiver_type != ReceiverType::Avr,
            kind: receiver_kind(&info),
            info: (*info).clone(),
        })
    }
}

/// The MAC address as 12 uppercase hexadecimal digits. `None` if the receiver does not give a
/// valid one.
pub fn mac_address(info: &Info) -> Option<String> {
    info.mac_address.as_deref().and_then(config_store::mac_text)
}

/// The names that the selects show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Names {
    TunerPresets,
    NetworkFavorites,
}

impl Names {
    /// The bit of the names in a set of `u8`.
    pub const fn bit(self) -> u8 {
        match self {
            Self::TunerPresets => 1,
            Self::NetworkFavorites => 2,
        }
    }

    /// The names that the main zone uses now: the tuner presets while the tuner plays, the network
    /// favorites while network audio plays. None while the main zone is off: a receiver in standby
    /// may not answer.
    pub fn in_use(reads: ExtraReads, state: &State) -> Option<Self> {
        if state.zone(Zone::Main).power != Some(Power::On) {
            return None;
        }
        match state.main_playing_kind()? {
            PlayingKind::Tuner if reads.tuner_presets => Some(Self::TunerPresets),
            PlayingKind::NetAudio if reads.favorites => Some(Self::NetworkFavorites),
            _ => None,
        }
    }

    /// The names that a raw command saves (`TPANMEM01`, `TPHDMEM01`, `NSC01`).
    pub fn saved_by(reads: ExtraReads, text: &str) -> Option<Self> {
        match preset_store(text.trim_start())? {
            PresetStore::Tuner => reads.tuner_presets.then_some(Self::TunerPresets),
            PresetStore::NetworkAudio => reads.favorites.then_some(Self::NetworkFavorites),
            _ => None,
        }
    }

    /// The stored names with the ones that the receiver reported. `None` if nothing changed. It
    /// compares first, with one text buffer: while tuning, the presets do not change.
    pub fn merged(self, cfg: &DeviceConfig, state: &State) -> Option<Vec<String>> {
        let device = state.device();
        let (stored, count) = match self {
            Self::TunerPresets => (&cfg.tuner_preset_names, device.tuner.presets.len()),
            Self::NetworkFavorites => (
                &cfg.network_favorite_names,
                device.network_preset_names.len(),
            ),
        };
        // Write the reported text of entry `i` into `text`. False if it was not reported.
        let reported = |i: usize, text: &mut String| -> bool {
            text.clear();
            match self {
                // A preset that was not reported is left out. An empty preset clears the text.
                Self::TunerPresets => {
                    let Some(preset) = &device.tuner.presets[i] else {
                        return false;
                    };
                    let name = preset
                        .name
                        .as_deref()
                        .map(str::trim)
                        .filter(|n| !n.is_empty());
                    match (name, preset.frequency) {
                        (Some(name), _) => text.push_str(name),
                        (None, Some(frequency)) => {
                            use std::fmt::Write;
                            let _ = write!(text, "{frequency}");
                        }
                        (None, None) => {}
                    }
                }
                // The answers come in order: the names up to the last one are reported.
                Self::NetworkFavorites => {
                    text.push_str(
                        device.network_preset_names[i]
                            .as_deref()
                            .map_or("", str::trim),
                    );
                }
            }
            true
        };
        let mut text = String::new();
        let changed = (0..count).any(|i| {
            reported(i, &mut text) && stored.get(i).map(String::as_str) != Some(text.as_str())
        });
        if !changed {
            return None;
        }
        let mut merged = stored.clone();
        if merged.len() < count {
            merged.resize(count, String::new());
        }
        for (i, slot) in merged.iter_mut().enumerate().take(count) {
            if reported(i, &mut text) {
                slot.clone_from(&text);
            }
        }
        Some(merged)
    }
}

/// What the configuration keeps of the receiver.
pub fn receiver_kind(info: &Info) -> config_store::ReceiverKind {
    config_store::ReceiverKind {
        receiver_type: receiver_type(info),
        update_method: update_method(info),
        comm_api_version: info.comm_api_version.as_deref().map_or(
            Some(config_store::CommApiVersion::MISSING),
            config_store::CommApiVersion::parse,
        ),
        has_tuner: has_tuner(info.tuner, info.model_name.as_deref()),
    }
}

/// Whether the receiver has a tuner: from what it reports, else from the model name. A Denon
/// `AVC` model has no tuner. `None` if it is not known.
///
/// `model` is the model name with or without the brand, for example `Denon AVC-A10H` or
/// `AVC-A10H`. A `*` before the model is skipped.
pub fn has_tuner(tuner: TunerInfo, model: Option<&str>) -> Option<bool> {
    match tuner {
        TunerInfo::Present(_) => Some(true),
        TunerInfo::Absent => Some(false),
        _ => model
            .is_some_and(|model| {
                model.split_ascii_whitespace().any(|word| {
                    let word = word.trim_start_matches('*').as_bytes();
                    word.get(..4)
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"AVC-"))
                })
            })
            .then_some(false),
    }
}

/// The receiver generation for the configuration. `None` for a generation that this version does
/// not know.
const fn receiver_type(info: &Info) -> Option<config_store::ReceiverGeneration> {
    config_store::ReceiverGeneration::from_library(info.receiver_type)
}

/// How the receiver is read over HTTP, for the configuration. `None` for a method that this
/// version does not know.
const fn update_method(info: &Info) -> Option<config_store::HttpReadMethod> {
    match info.update_method {
        UpdateMethod::AppCommand => Some(config_store::HttpReadMethod::AppCommand),
        UpdateMethod::StatusPages => Some(config_store::HttpReadMethod::StatusPages),
        _ => None,
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;
    use denon_marantz::proto::SettingsGroup;
    use denon_marantz::{HeosStart, PageResults, StartPages, TelnetStart};

    fn report(availability: PageStatus, video: PageStatus, channels: PageStatus) -> StartReport {
        StartReport {
            telnet: TelnetStart::Unknown,
            signal: PageStatus::Read,
            telnet_sync: TelnetSync::NotWaited,
            heos: HeosStart::Disabled,
            telnet_not_answered: Vec::new(),
            web_interface: Ok(StartPages {
                availability: PageResults {
                    pages: vec![
                        (SettingsGroup::Audio, PageStatus::Read),
                        (SettingsGroup::Option, availability),
                    ],
                },
                video_signal: video,
                audio_channels: channels,
            }),
        }
    }

    #[test]
    fn a_refused_page_is_read_again() {
        let ok = PageStatus::Read;
        let all = Missing::of(&report(ok, ok, ok));
        assert!(!all.any());
        let option = Missing::of(&report(PageStatus::Refused(500), ok, ok));
        assert!(option.availability && !option.signal);
        let video = Missing::of(&report(ok, PageStatus::NoAnswer, ok));
        assert!(!video.availability && video.signal);
    }

    #[test]
    fn a_signal_read_that_failed_is_read_again() {
        let ok = PageStatus::Read;
        let mut report = report(ok, ok, ok);
        report.signal = PageStatus::Unreadable;
        let missing = Missing::of(&report);
        assert!(missing.signal && !missing.availability);
    }

    #[test]
    fn a_missing_page_is_not_read_again() {
        let ok = PageStatus::Read;
        let missing = Missing::of(&report(PageStatus::NotFound, ok, PageStatus::NotFound));
        assert!(!missing.any());
    }

    #[test]
    fn only_a_connection_that_does_not_open_counts_as_unreached() {
        let report = |web_interface| StartReport {
            telnet: TelnetStart::Unknown,
            signal: PageStatus::NoAnswer,
            telnet_sync: TelnetSync::NotWaited,
            heos: HeosStart::Disabled,
            telnet_not_answered: Vec::new(),
            web_interface,
        };
        let refused = Error::Network {
            request: "GET /".into(),
            source: "refused".into(),
            sent: false,
        };
        let closed = Error::Network {
            request: "GET /".into(),
            source: "closed".into(),
            sent: true,
        };
        let timeout = Error::Timeout {
            request: "GET /".into(),
            limit: Duration::from_secs(1),
            sent: true,
        };
        let connect_timeout = Error::Timeout {
            request: "GET /".into(),
            limit: Duration::from_secs(1),
            sent: false,
        };
        assert!(web_unreached(&report(Err(refused))));
        assert!(!web_unreached(&report(Err(closed))));
        assert!(!web_unreached(&report(Err(connect_timeout))));
        assert!(!web_unreached(&report(Err(timeout))));
        assert!(!web_unreached(&report(Err(Error::Stopped))));
    }

    #[test]
    fn all_pages_are_read_again_if_the_web_interface_failed() {
        let report = StartReport {
            telnet: TelnetStart::Unknown,
            signal: PageStatus::NoAnswer,
            telnet_sync: TelnetSync::NotWaited,
            heos: HeosStart::Disabled,
            telnet_not_answered: Vec::new(),
            web_interface: Err(Error::Stopped),
        };
        assert_eq!(
            Missing {
                availability: true,
                signal: true
            },
            Missing::of(&report)
        );
    }

    use crate::test_support::{Fake, FakeWeb};

    /// The page of the settings availability that the library asks for first.
    const AUDIO_PAGE: &str = "/ajax/audio/get_config?type=1";

    async fn started_with_web_status(status: u16) -> (FakeWeb, Arc<Avr>, Started) {
        let fake = Fake::start(true).await;
        let web = FakeWeb::start(status).await;
        let avr = Arc::new(fake.avr_with_web(&web).await);
        let started = start(&avr, false).await.expect("start");
        // The fake receiver must stay up: it is dropped with the server task at the end.
        std::mem::forget(fake);
        (web, avr, started)
    }

    // Paused time: the sleeps end in order, at their exact time.
    #[tokio::test(start_paused = true)]
    async fn the_tries_of_a_probe_share_the_time_limit() {
        let limit = Duration::from_millis(600);
        // Own limit: the time limit of the probe that the test checks.
        let end = || Instant::now() + limit;
        let step = Duration::from_millis(200);
        let mut rests = Vec::new();
        let probe = probe_tries(end(), "AVR", |rest| {
            rests.push(rest);
            async move {
                // Part of the time check: each try that is not complete takes a third of the limit.
                sleep(step).await;
                Ok(Probe::default())
            }
        })
        .await
        .expect("probe");
        assert!(!probe.complete);
        assert_eq!(3, rests.len());
        for (n, rest) in (0_u32..).zip(&rests) {
            let most = limit.saturating_sub(step * n);
            assert_eq!(most, *rest, "{rests:?}");
        }
        // A try that takes all the time is the last one.
        let mut tries = 0;
        let probe = probe_tries(end(), "AVR", |rest| {
            tries += 1;
            async move {
                // Part of the time check: the try takes all the time that is left.
                sleep(rest).await;
                Ok(Probe::default())
            }
        })
        .await
        .expect("probe");
        assert!(!probe.complete);
        assert_eq!(1, tries);
        // A complete try ends the probe.
        let mut tries = 0;
        let probe = probe_tries(end(), "AVR", |_| {
            tries += 1;
            let complete = tries == 2;
            async move {
                Ok(Probe {
                    complete,
                    ..Probe::default()
                })
            }
        })
        .await
        .expect("probe");
        assert!(probe.complete);
        assert_eq!(2, tries);
    }

    #[test]
    fn the_asks_leave_out_the_absent_values() {
        let all = vec![
            Ask::Query(Query::VerticalStretch),
            Ask::Raw("VSVST ?"),
            Ask::Query(Query::Zone2Power),
            Ask::Raw("ZZZ ?"),
            Ask::Raw("PSREFLEV ?"),
            Ask::Raw("PW?"),
            Ask::Group(denon_marantz::proto::telnet::QueryGroup::Core),
        ];
        let mut asks = all.clone();
        leave_out_absent(&mut asks, QuerySet::EMPTY);
        // A group is always left out.
        assert_eq!(all[..all.len() - 1], asks);
        let absent = QuerySet::EMPTY
            .with(Query::VerticalStretch)
            .with(Query::ReferenceLevel);
        let mut asks = all;
        leave_out_absent(&mut asks, absent);
        assert_eq!(
            vec![
                Ask::Query(Query::Zone2Power),
                Ask::Raw("ZZZ ?"),
                Ask::Raw("PW?"),
            ],
            asks
        );
    }

    #[tokio::test]
    async fn a_refused_page_is_asked_for_again_three_times() {
        // A 500 to both tries marks the page as missing, a 503 does not.
        let (web, avr, mut started) = started_with_web_status(503).await;
        // The actor holds the receiver while it runs: the reads stop if nobody else holds it.
        let held = avr.clone();
        let missing = Missing::of(started.basic_synced().await);
        drop(started);
        read_missing_pages(
            GatedAvr::new(avr, ReadGate::new()),
            missing,
            Vec::new(),
            "AVR".into(),
            Duration::from_millis(10),
            || (),
        )
        .await;
        drop(held);
        // Two requests at the start and two for each of the three tries: the library asks twice.
        assert_eq!(2 + 3 * 2, web.requests(AUDIO_PAGE));
    }

    #[tokio::test]
    async fn the_reads_stop_when_nobody_holds_the_receiver() {
        let (web, avr, mut started) = started_with_web_status(500).await;
        let missing = Missing::of(started.basic_synced().await);
        drop(started);
        read_missing_pages(
            GatedAvr::new(avr, ReadGate::new()),
            missing,
            Vec::new(),
            "AVR".into(),
            Duration::from_millis(10),
            || (),
        )
        .await;
        assert_eq!(2, web.requests(AUDIO_PAGE));
    }

    #[tokio::test]
    async fn a_missing_page_is_not_asked_for_again() {
        let (web, avr, mut started) = started_with_web_status(404).await;
        let held = avr.clone();
        let missing = Missing::of(started.basic_synced().await);
        drop(started);
        read_missing_pages(
            GatedAvr::new(avr, ReadGate::new()),
            missing,
            Vec::new(),
            "AVR".into(),
            Duration::from_millis(10),
            || (),
        )
        .await;
        drop(held);
        assert_eq!(1, web.requests(AUDIO_PAGE));
    }
}

#[cfg(test)]
mod resolve_tests {
    use super::*;

    #[tokio::test]
    async fn a_host_name_gives_ipv4_first_without_repeats() {
        let ips = resolve("localhost").await.expect("resolved");
        assert_eq!(
            Some("127.0.0.1"),
            ips.first().map(String::as_str),
            "{ips:?}"
        );
        let mut unique = ips.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(ips.len(), unique.len(), "{ips:?}");
        assert!(ips.iter().all(|ip| !ip.contains('[')), "{ips:?}");
    }

    /// A link-local IPv6 address is left out, also when it is the only address. Other IPv6
    /// addresses stay, after the IPv4 addresses.
    #[test]
    fn link_local_ipv6_addresses_are_left_out() {
        let ips = |texts: &[&str]| usable(texts.iter().map(|t| t.parse().expect("an IP address")));
        assert_eq!(
            ["192.0.2.1", "169.254.1.1", "2001:db8::1"],
            *ips(&[
                "fe80::1",
                "2001:db8::1",
                "192.0.2.1",
                "febf::1",
                "169.254.1.1",
                "2001:db8::1",
            ])
        );
        assert_eq!(Vec::<String>::new(), ips(&["fe80::1"]));
        // `fec0::/10` is not link-local.
        assert_eq!(["fec0::1"], *ips(&["fec0::1"]));
    }
}

#[cfg(test)]
mod is_receiver_tests {
    use super::*;
    use denon_marantz::TypeProof;

    /// A configuration with the serial number `SERIAL1` and the MAC address `0123456789AB`.
    fn cfg() -> DeviceConfig {
        serde_json::from_value(serde_json::json!({
            "id": "SERIAL1",
            "mac": "0123456789AB",
            "name": "AVR",
            "address": "192.0.2.1",
        }))
        .expect("config")
    }

    fn found(serial: Option<&str>, mac: Option<&str>) -> DiscoveredReceiver {
        let mut found = DiscoveredReceiver::new("192.0.2.1", Brand::Denon, "Denon");
        found.serial_number = serial.map(str::to_owned);
        found.mac_address = mac.map(str::to_owned);
        found.type_proof = TypeProof::Read;
        found
    }

    #[test]
    fn the_mac_address_finds_the_receiver() {
        assert!(is_receiver(
            &cfg(),
            &found(Some("OTHER"), Some("01:23:45:67:89:ab"))
        ));
    }

    #[test]
    fn the_serial_number_finds_the_receiver_without_a_mac_address() {
        assert!(is_receiver(&cfg(), &found(Some("SERIAL1"), None)));
    }

    #[test]
    fn another_receiver_is_not_the_receiver() {
        assert!(!is_receiver(
            &cfg(),
            &found(Some("SERIAL1"), Some("0123456789AC"))
        ));
        assert!(!is_receiver(&cfg(), &found(Some("OTHER"), None)));
    }

    #[test]
    fn a_receiver_without_ids_is_not_the_receiver() {
        assert!(!is_receiver(&cfg(), &found(None, None)));
    }
}

#[cfg(test)]
mod telnet_config_tests {
    use super::*;
    use crate::config_store::MIN_SIGNAL_SECS;

    #[test]
    fn the_signal_time_goes_to_the_library() {
        assert_eq!(None, telnet_config(0).signal_check);
        assert_eq!(Some(Duration::from_secs(7)), telnet_config(7).signal_check);
        // The lowest time must be above the answer wait of the library.
        for secs in [1, MIN_SIGNAL_SECS] {
            let lowest = telnet_config(secs);
            assert!(lowest.signal_check.is_some_and(|c| c > lowest.answer_quiet));
        }
    }

    #[test]
    fn the_keep_alive_time_is_set() {
        let config = telnet_config(0);
        assert_eq!(TELNET_KEEP_ALIVE, config.keep_alive);
        // The library does not accept a power-on hold above the keep-alive time.
        assert!(config.power_on_hold <= config.keep_alive);
    }

    #[test]
    fn a_connection_counts_as_stable_after_the_keep_alive_time() {
        assert_eq!(TELNET_KEEP_ALIVE, telnet_config(0).stable_after);
    }

    #[test]
    fn the_settings_pass_the_check_of_the_library() {
        for secs in [0, 1, MIN_SIGNAL_SECS, 7, u16::MAX] {
            let config = telnet_config(secs);
            assert!(config.check().is_ok(), "{secs}: {:?}", config.check());
        }
        assert!(http_config().check().is_ok());
        let web = web_interface_config();
        assert!(web.check().is_ok());
        assert!(WEB_CONNECT_TIMEOUT < web.request_timeout);
    }
}

#[cfg(test)]
mod saved_by_tests {
    use super::*;

    #[test]
    fn only_a_preset_save_of_a_feature_that_the_receiver_has_reads_names() {
        let both = ExtraReads {
            favorites: true,
            tuner_presets: true,
        };
        let none = ExtraReads {
            favorites: false,
            tuner_presets: false,
        };
        assert_eq!(
            Names::saved_by(both, "TPANMEM01"),
            Some(Names::TunerPresets)
        );
        assert_eq!(
            Names::saved_by(both, "TPHDMEM56"),
            Some(Names::TunerPresets)
        );
        assert_eq!(
            Names::saved_by(both, " NSC00"),
            Some(Names::NetworkFavorites)
        );
        assert_eq!(Names::saved_by(none, "TPHDMEM01"), None);
        assert_eq!(Names::saved_by(none, "NSC00"), None);
        // Play and tune commands save nothing.
        assert_eq!(Names::saved_by(both, "NSB00"), None);
        assert_eq!(Names::saved_by(both, "TPAN01"), None);
        assert_eq!(Names::saved_by(both, "TFAN010110"), None);
    }
}

#[cfg(test)]
mod has_tuner_tests {
    use super::*;

    #[test]
    fn has_tuner_follows_the_tuner_info() {
        let bands = denon_marantz::TunerBands::default();
        assert_eq!(Some(true), has_tuner(TunerInfo::Present(bands), None));
        assert_eq!(Some(false), has_tuner(TunerInfo::Absent, None));
        assert_eq!(None, has_tuner(TunerInfo::Unknown, None));
    }

    #[test]
    fn the_model_name_decides_when_the_receiver_does_not_say() {
        assert_eq!(Some(false), has_tuner(TunerInfo::Unknown, Some("AVC-A10H")));
        assert_eq!(
            Some(false),
            has_tuner(TunerInfo::Unknown, Some(" avc-x3800h"))
        );
        assert_eq!(None, has_tuner(TunerInfo::Unknown, Some("AVR-X3800H")));
        assert_eq!(None, has_tuner(TunerInfo::Unknown, Some("SR8015")));
        assert_eq!(
            Some(false),
            has_tuner(TunerInfo::Unknown, Some("Denon AVC-A10H"))
        );
        assert_eq!(
            Some(false),
            has_tuner(TunerInfo::Unknown, Some("*AVC-X3700H"))
        );
        assert_eq!(Some(false), has_tuner(TunerInfo::Unknown, Some("AVC-")));
        assert_eq!(
            None,
            has_tuner(TunerInfo::Unknown, Some("Denon AVR-X1600H"))
        );
        assert_eq!(
            None,
            has_tuner(TunerInfo::Unknown, Some("Marantz Cinema 60"))
        );
        assert_eq!(None, has_tuner(TunerInfo::Unknown, Some("AV\u{e9}")));
        assert_eq!(None, has_tuner(TunerInfo::Unknown, Some("AVC")));
        assert_eq!(None, has_tuner(TunerInfo::Unknown, Some("")));
    }

    #[test]
    fn receiver_kind_uses_the_model_name() {
        let mut info = Info::new("192.0.2.1", ReceiverType::AvrX2016, 8080);
        assert_eq!(None, receiver_kind(&info).has_tuner);
        info.model_name = Some("Denon AVC-A10H".into());
        assert_eq!(Some(false), receiver_kind(&info).has_tuner);
    }

    #[test]
    fn what_the_receiver_reports_wins_over_the_model_name() {
        let bands = denon_marantz::TunerBands::default();
        assert_eq!(
            Some(true),
            has_tuner(TunerInfo::Present(bands), Some("AVC-A10H"))
        );
        assert_eq!(
            Some(false),
            has_tuner(TunerInfo::Absent, Some("AVR-X3800H"))
        );
    }
}
