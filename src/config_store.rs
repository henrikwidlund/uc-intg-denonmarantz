// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Configured receivers and driver settings.
//!
//! Files are written to a temporary file first and then renamed, so a crash never leaves a broken
//! file. The configuration file is only readable by the owner.
//!
//! The data is serialized on the caller thread. One background thread writes the files in order,
//! so the actor thread does not wait for the disk.
//!
//! [`open_devices`] opens the same `config.json` in a [`DeviceStore`] of `ucr-integration`, for
//! the setup flow of the library.

use crate::logging::breaks_line;
use denon_marantz::proto::PresetForm;
use denon_marantz::{
    Brand, FirmwareIds, HttpReads, MacAddress, MissingSources, Probe, Query, QuerySet, ReceiverIds,
    ReceiverType, SpecFeature, SpecGeneration, Toggle,
};
use log::{error, info, warn};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::borrow::Cow;
use std::fs;
use std::io::{self, Write};
use std::net::{IpAddr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::oneshot;
use ucr_integration::config::{ConfigError, ConfigStore as JsonFile, DeviceStore};

const CONFIG_FILE: &str = "config.json";
const SETTINGS_FILE: &str = "settings.json";

/// The `Avr` methods that the HTTP mode calls on its timers: `update`, and
/// `refresh_signal_pages` (it also does the read of `update_signal_and_settings`). With a signal
/// time of 0, `update_signal_and_settings` comes in place of `refresh_signal_pages`.
const POLL_READS: HttpReads = HttpReads::UPDATE
    .union(HttpReads::SIGNAL_AND_SETTINGS)
    .union(HttpReads::SIGNAL_PAGES);

/// `POLL_READS` with a signal time of 0.
const POLL_READS_NO_PAGES: HttpReads = HttpReads::UPDATE.union(HttpReads::SIGNAL_AND_SETTINGS);

/// Signal time without a value in the configuration.
pub const DEFAULT_SIGNAL_SECS: u16 = 5;
/// Lowest signal time above 0: the library check must be above its answer wait of 2 s.
pub const MIN_SIGNAL_SECS: u16 = 3;

/// What an entity gets in HTTP mode before the receiver is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeforeRead {
    /// The entity comes: the Python integration has it without telnet.
    Shown,
    /// The entity does not come.
    Hidden,
}

/// One configured receiver.
///
/// The field names are the ones of the Python integration, so its `config.json` loads without
/// changes. Unknown fields of the file are ignored.
///
/// A receiver is read only if its id, address and host name pass their rules, and it passes
/// [`DeviceConfig::check`] after [`DeviceConfig::clean_learned`]: in `config.json` and in a
/// restored backup. A long id, an id with a character that breaks a log line, or a bad address
/// or host name refuses it. A MAC address that is not one is dropped. The name, the serial number
/// and the other learned texts are cleaned and cut. `StoredDevice` reads the fields.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one field of `config.json`"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "StoredDevice")]
pub struct DeviceConfig {
    /// MAC address or serial number of the receiver, see `id_kind`. It is also the device key of
    /// the entity ids.
    pub id: String,
    /// What `id` is. Missing in older files: then it is the serial number. It is not written for
    /// the serial number, so a file of the Python integration stays the same.
    #[serde(skip_serializing_if = "IdKind::is_serial")]
    pub id_kind: IdKind,
    /// Serial number of the receiver, if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    /// MAC address of the receiver as 12 uppercase hexadecimal digits, if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
    pub name: String,
    /// The address that the driver connects to: an IP address, or a host name (not resolved in the
    /// setup, or from an old configuration).
    pub address: String,
    /// The host name from the setup, or an old `address` that was a host name. A connect resolves it
    /// when the receiver does not answer at `address`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub support_sound_mode: bool,
    pub show_all_inputs: bool,
    /// Telnet and HTTP, or HTTP only.
    pub use_telnet: bool,
    pub is_denon: bool,
    pub is_dirac_supported: Option<bool>,
    /// Seconds between signal checks. `None`: `DEFAULT_SIGNAL_SECS`. Use `signal_secs` to read or
    /// compare it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal_poll_secs: Option<u16>,
    /// The volume change of one volume up or down command. The file has `1.0` for 1 dB, as the
    /// Python integration writes it, and no value for 0.5 dB.
    #[serde(skip_serializing_if = "VolumeStep::is_half")]
    pub volume_step: VolumeStep,
    /// The receiver generation. It is found at the setup and checked at each connect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiver_type: Option<ReceiverGeneration>,
    /// How the receiver is read over HTTP. It is found at the setup and checked at each connect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_method: Option<HttpReadMethod>,
    /// `CommApiVers` of `Deviceinfo.xml`: the protocol generation. It decides HEOS and the commands
    /// of older receivers. It is found at the setup and checked at each connect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comm_api_version: Option<CommApiVersion>,
    /// The receiver has a tuner. `None` if `Deviceinfo.xml` and the model name do not say. It is
    /// found at the setup and checked at each connect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_tuner: Option<bool>,
    /// The setup option "Receiver has a tuner". It wins over `has_tuner`. `None` until the
    /// receiver is set up with this driver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tuner: Option<bool>,
    /// The tuner presets are `A1` to `G8` (`true`) or `01` to `56` (`false`). The receiver shows it
    /// in its preset answers. `None` until it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tuner_presets_lettered: Option<bool>,
    /// The tuner presets as the select shows them: the name, or the frequency for a preset without
    /// a name. The first is preset 1. Kept, so the select shows them before the receiver is asked.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tuner_preset_names: Vec<String>,
    /// The names of the network favorites. The first is favorite 1, empty if it has no name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub network_favorite_names: Vec<String>,
    /// The receiver values and the result of the last telnet probe (`info` and `probe` in the
    /// file).
    #[serde(flatten)]
    pub values: ReceiverValues,
    /// The HTTP sources that the receiver does not have: a web page that answered 404, or 500 to
    /// both tries on two connects, or a value that `Deviceinfo.xml` does not list or that a read
    /// dropped. The entities leave out their values, and the next connect does not ask them.
    /// Cleared when other receiver values come and at a new setup. A web interface port that
    /// replaces another one clears the missing pages. It also holds the two web interface flags,
    /// stored as the library gives them, see `note_http_reads`. A value that does not load is the
    /// default.
    #[serde(skip_serializing_if = "is_default")]
    pub missing: MissingSources,
}

/// A receiver as it is read, before [`DeviceConfig::check`]. The readers of the fields take the
/// shapes of the older versions and of the Python integration.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one field of `config.json`"
)]
#[derive(Deserialize)]
struct StoredDevice {
    id: String,
    #[serde(default, deserialize_with = "serial_if_unknown")]
    id_kind: IdKind,
    #[serde(default, deserialize_with = "none_if_blank")]
    serial: Option<String>,
    #[serde(default, deserialize_with = "mac_if_valid")]
    mac: Option<String>,
    name: String,
    address: String,
    #[serde(default, deserialize_with = "none_if_unknown")]
    host: Option<String>,
    #[serde(default = "default_true", deserialize_with = "true_if_null")]
    support_sound_mode: bool,
    #[serde(default, deserialize_with = "false_if_null")]
    show_all_inputs: bool,
    #[serde(default = "default_true", deserialize_with = "true_if_null")]
    use_telnet: bool,
    #[serde(default = "default_true", deserialize_with = "true_if_null")]
    is_denon: bool,
    #[serde(default, deserialize_with = "none_if_unknown")]
    is_dirac_supported: Option<bool>,
    #[serde(default, deserialize_with = "none_if_unknown")]
    signal_poll_secs: Option<u16>,
    #[serde(default, deserialize_with = "volume_step_of")]
    volume_step: VolumeStep,
    #[serde(default, deserialize_with = "none_if_unknown")]
    receiver_type: Option<ReceiverGeneration>,
    #[serde(default, deserialize_with = "none_if_unknown")]
    update_method: Option<HttpReadMethod>,
    #[serde(default, deserialize_with = "none_if_unknown")]
    comm_api_version: Option<CommApiVersion>,
    #[serde(default, deserialize_with = "none_if_unknown")]
    has_tuner: Option<bool>,
    #[serde(default, deserialize_with = "none_if_unknown")]
    tuner: Option<bool>,
    #[serde(default, deserialize_with = "none_if_unknown")]
    tuner_presets_lettered: Option<bool>,
    #[serde(default, deserialize_with = "default_if_unknown")]
    tuner_preset_names: Vec<String>,
    #[serde(default, deserialize_with = "default_if_unknown")]
    network_favorite_names: Vec<String>,
    #[serde(flatten)]
    values: ReceiverValues,
    #[serde(default, deserialize_with = "default_if_unknown")]
    missing: MissingSources,
}

impl TryFrom<StoredDevice> for DeviceConfig {
    type Error = &'static str;

    fn try_from(d: StoredDevice) -> Result<Self, Self::Error> {
        let mut cfg = Self {
            id: d.id,
            id_kind: d.id_kind,
            serial: d.serial,
            mac: d.mac,
            name: d.name,
            address: d.address,
            host: d.host,
            support_sound_mode: d.support_sound_mode,
            show_all_inputs: d.show_all_inputs,
            use_telnet: d.use_telnet,
            is_denon: d.is_denon,
            is_dirac_supported: d.is_dirac_supported,
            signal_poll_secs: d.signal_poll_secs,
            volume_step: d.volume_step,
            receiver_type: d.receiver_type,
            update_method: d.update_method,
            comm_api_version: d.comm_api_version,
            has_tuner: d.has_tuner,
            tuner: d.tuner,
            tuner_presets_lettered: d.tuner_presets_lettered,
            tuner_preset_names: d.tuner_preset_names,
            network_favorite_names: d.network_favorite_names,
            values: d.values,
            missing: d.missing,
        };
        // A text that the driver learned never refuses the receiver: it is cleaned and cut. The
        // id, the address and the host name refuse it. After the clean, the receiver values pass
        // the check (see `clean_learned`), so only the other texts are checked.
        cfg.check_fields()?;
        cfg.clean_learned();
        cfg.check_texts()?;
        Ok(cfg)
    }
}

/// The receiver values of the last full connect and the result of the last telnet probe. The
/// absent values of the receiver values (`Info::absent`) are always the ones of the probe, so
/// that they hide the same values in every path. The host is empty: a connect sets it from the
/// address.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "StoredValues")]
pub struct ReceiverValues {
    #[serde(skip_serializing_if = "Option::is_none")]
    info: Option<denon_marantz::Info>,
    #[serde(skip_serializing_if = "Option::is_none")]
    probe: Option<ProbeResult>,
}

/// What [`DeviceConfig::set_web_interface_port`] changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortChange {
    /// The port was already stored, or there are no receiver values.
    Unchanged,
    /// The port was stored or removed.
    Stored,
    /// The port replaced another port, and the missing web interface pages were removed.
    Replaced,
}

/// [`ReceiverValues`] as in the file.
#[derive(Deserialize)]
struct StoredValues {
    /// What the library found at the last full connect. With it, the next connect sends no
    /// request. A value from another library version that does not load is `None`.
    #[serde(default, deserialize_with = "none_if_unknown")]
    info: Option<denon_marantz::Info>,
    /// The result of the last telnet probe. `None` without a stored probe, for example a skipped
    /// or failed one. A value that does not load is `None`.
    #[serde(default, deserialize_with = "none_if_unknown")]
    probe: Option<ProbeResult>,
}

impl From<StoredValues> for ReceiverValues {
    fn from(mut stored: StoredValues) -> Self {
        if let Some(probe) = &mut stored.probe {
            // A probe never marks these values absent, see `Query::silence_can_prove_absent`.
            // A file of an older version can have them.
            for query in probe.absent.iter() {
                if !query.silence_can_prove_absent() {
                    probe.absent.remove(query);
                }
            }
        }
        let mut values = Self {
            info: None,
            probe: stored.probe,
        };
        if let Some(info) = stored.info {
            values.set_info(info);
        }
        values
    }
}

impl ReceiverValues {
    /// Store the receiver values in the stored form, see [`Self::stored_form`]. Their
    /// `Info::reported_quick_selects` is at least [`Self::known_quick_selects`].
    fn set_info(&mut self, mut info: denon_marantz::Info) {
        self.stored_form(&mut info);
        info.reported_quick_selects = info
            .reported_quick_selects
            .max(self.known_quick_selects().unwrap_or(0));
        self.info = Some(info);
    }

    /// The highest quick select that the stored receiver values or the probe report. `None` if
    /// neither has a value.
    fn known_quick_selects(&self) -> Option<u8> {
        let probed = self.probe.as_ref().and_then(|p| p.quick_selects);
        probed.max(self.info.as_ref().map(|i| i.reported_quick_selects))
    }

    /// Put `info` in the stored form: the absent values are the ones of the probe, and the host is
    /// empty. The library serializes neither of them. A connect sets the host from the address and
    /// the absent values from the probe.
    fn stored_form(&self, info: &mut denon_marantz::Info) {
        info.absent = self.absent();
        info.host.clear();
    }

    /// Store the web interface port. Nothing is stored without receiver values. Returns true if
    /// it changed.
    fn set_web_interface_port(&mut self, port: Option<u16>) -> bool {
        let Some(info) = &mut self.info else {
            return false;
        };
        let changed = info.web_interface_port != port;
        info.web_interface_port = port;
        changed
    }

    /// Store `info` if it differs from the stored values, see [`Self::kept_form`].
    fn take_info(&mut self, info: &denon_marantz::Info) -> InfoTaken {
        if let Some(stored) = &mut self.info {
            // Compare with the host, the absent values, the port and the reported quick selects
            // of `info`, so that `info` is not cloned.
            let absent = stored.absent;
            let port = stored.web_interface_port;
            let reported = stored.reported_quick_selects;
            stored.host.clone_from(&info.host);
            stored.absent = info.absent;
            stored.web_interface_port = info.web_interface_port;
            stored.reported_quick_selects = info.reported_quick_selects;
            let same = *stored == *info;
            stored.host.clear();
            stored.absent = absent;
            stored.web_interface_port = port;
            stored.reported_quick_selects = reported.max(info.reported_quick_selects);
            if same {
                return if info.reported_quick_selects > reported {
                    InfoTaken::QuickSelects
                } else {
                    InfoTaken::Same
                };
            }
        }
        self.info = Some(self.kept_form(info));
        InfoTaken::Values
    }

    /// A copy of `info` in the stored form (see [`Self::stored_form`]) with the stored web
    /// interface port, and at least [`Self::known_quick_selects`] as
    /// `Info::reported_quick_selects`. Only [`Self::set_web_interface_port`] changes the port.
    fn kept_form(&self, info: &denon_marantz::Info) -> denon_marantz::Info {
        let mut info = info.clone();
        self.stored_form(&mut info);
        info.web_interface_port = self.info.as_ref().and_then(|i| i.web_interface_port);
        info.reported_quick_selects = info
            .reported_quick_selects
            .max(self.known_quick_selects().unwrap_or(0));
        info
    }

    /// Returns true if [`Self::take_info`] would store `info`. It clones `info`.
    fn differs(&self, info: &denon_marantz::Info) -> bool {
        self.info.as_ref() != Some(&self.kept_form(info))
    }

    /// Store the result of a probe, and its absent values in the receiver values. A later probe
    /// does not lower the number of quick selects: a [`ProbeResult::quick_selects`] with a value
    /// is at least the one of the stored probe, and it raises `Info::reported_quick_selects`.
    fn set_probe(&mut self, mut probe: ProbeResult) {
        let stored = self.probe.as_ref().and_then(|p| p.quick_selects);
        // `None` stays: a probe is due for it.
        probe.quick_selects = probe
            .quick_selects
            .map(|count| count.max(stored.unwrap_or(0)));
        if let Some(info) = &mut self.info {
            info.absent = probe.absent;
            info.reported_quick_selects = info
                .reported_quick_selects
                .max(probe.quick_selects.unwrap_or(0));
        }
        self.probe = Some(probe);
    }

    /// Returns true if `probe` is newer than the stored probe: it has a higher
    /// [`ProbeResult::number`], or no probe is stored. This one rule decides which probe a
    /// configuration keeps when two come together.
    fn is_newer(&self, probe: &ProbeResult) -> bool {
        self.probe.as_ref().is_none_or(|p| probe.number > p.number)
    }

    /// Returns true if the receiver values of `self` and `other` differ in more than what a
    /// probe sets in them: the absent values and the reported quick selects. `self` changes only
    /// during the compare, so that nothing is cloned.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the setup flow on ucr-integration is not used yet"
        )
    )]
    fn differ_beyond_probe(&mut self, other: &Self) -> bool {
        match (&mut self.info, &other.info) {
            (None, None) => false,
            (Some(info), Some(other)) => {
                let absent = std::mem::replace(&mut info.absent, other.absent);
                let reported = std::mem::replace(
                    &mut info.reported_quick_selects,
                    other.reported_quick_selects,
                );
                let differs = *info != *other;
                info.absent = absent;
                info.reported_quick_selects = reported;
                differs
            }
            _ => true,
        }
    }

    /// Replace the receiver values with the ones of `other`, in the stored form for the probe of
    /// `self` (see [`Self::set_info`]). The probe stays. When `other` has receiver values, the
    /// higher reported quick select of both stays.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the setup flow on ucr-integration is not used yet"
        )
    )]
    fn set_info_of(&mut self, other: &Self) {
        let reported = self.info.take().map_or(0, |i| i.reported_quick_selects);
        if let Some(info) = &other.info {
            let mut info = info.clone();
            info.reported_quick_selects = info.reported_quick_selects.max(reported);
            self.set_info(info);
        }
    }

    /// The absent values of the stored probe: what the probes found missing, and the signal marks
    /// of the telnet connection. Empty without a probe.
    fn absent(&self) -> QuerySet {
        self.probe.as_ref().map_or_default(|probe| probe.absent)
    }
}

/// `absent` with the signal marks of `connection`: the values of `Query::is_optional_signal` are
/// taken from `connection`, the other values from `absent`. The telnet connection sets and
/// removes these marks by itself, see `Avr::watch_absent`.
pub fn with_signal_marks(mut absent: QuerySet, connection: QuerySet) -> QuerySet {
    let marks = absent
        .iter()
        .chain(connection.iter())
        .filter(|query| query.is_optional_signal());
    for query in marks {
        if connection.contains(query) {
            absent.insert(query);
        } else {
            absent.remove(query);
        }
    }
    absent
}

/// What [`DeviceConfig::take_info`] stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfoTaken {
    /// Nothing was stored.
    Same,
    /// Only a higher `Info::reported_quick_selects`.
    QuickSelects,
    /// Other values.
    Values,
}

impl InfoTaken {
    /// Returns true if something was stored.
    pub const fn stored(self) -> bool {
        !matches!(self, Self::Same)
    }
}

/// What a telnet probe found out, see `Avr::telnet_probe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProbeResult {
    /// Counts the stored results of the receiver: each new result gets the number of the stored
    /// one plus one, see `DeviceConfig::add_probe`. Adding the HEOS version also adds one, see
    /// `DeviceConfig::add_heos_version`, and so does a change of the signal marks, see
    /// `DeviceConfig::take_signal_marks`. A higher number is a newer result.
    #[serde(skip_serializing_if = "is_zero")]
    pub number: u64,
    /// The firmware at the probe. A change starts a new probe.
    pub firmware: FirmwareIds,
    /// The values that the receiver does not have, from all probes (`Probe::absent_after`) and
    /// from the telnet connection (see `DeviceConfig::take_signal_marks`). They are hidden.
    #[serde(skip_serializing_if = "is_empty_set")]
    pub absent: QuerySet,
    /// The values without an answer that may still be there, for example values of a zone that
    /// was off. Logged, and read by [`Self::has_open_signal_value`]. A signal value leaves the set
    /// when its mark is removed, see `DeviceConfig::take_signal_marks`.
    #[serde(skip_serializing_if = "is_empty_set")]
    pub unknown: QuerySet,
    /// The receiver handled all queries before the time limit.
    pub complete: bool,
    /// The highest quick select in the telnet quick select names (`Probe::quick_selects`). `Some(0)`
    /// if the receiver did not answer the names query or reported no names. A stored result
    /// with a value has at least the value of the stored result before it. `None` in a result of an older driver
    /// version: a new probe is due, see [`DeviceConfig::probe_due`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_selects: Option<u8>,
}

impl Default for ProbeResult {
    /// An empty result with the quick select count `Some(0)`: the count gives no reason for a new
    /// probe.
    fn default() -> Self {
        Self {
            number: 0,
            firmware: FirmwareIds::default(),
            absent: QuerySet::EMPTY,
            unknown: QuerySet::EMPTY,
            complete: false,
            quick_selects: Some(0),
        }
    }
}

impl ProbeResult {
    /// The result of `probe`. `stored` holds the absent values of the earlier probes and the
    /// signal marks of the connection.
    pub fn new(probe: &Probe, stored: QuerySet) -> Self {
        Self {
            number: 0,
            firmware: probe.firmware.clone(),
            absent: probe.absent_after(stored),
            unknown: probe.unknown,
            complete: probe.complete,
            quick_selects: Some(probe.quick_selects.unwrap_or(0)),
        }
    }

    /// Returns true if the receiver has other firmware than at the probe. Unknown counts as
    /// the same.
    fn firmware_changed(&self, now: &FirmwareIds) -> bool {
        self.firmware.differs_from(now) == Some(true)
    }

    /// Returns true if [`Self::unknown`] has a value of `Query::is_optional_signal` that is not in
    /// [`Self::absent`]: the value is open. A complete probe with the main zone on finds such a
    /// value absent or answered, so the result is from a driver version that could not mark it, or
    /// from a probe where the query was written again or the main zone went off.
    fn has_open_signal_value(&self) -> bool {
        self.unknown
            .iter()
            .any(|query| query.is_optional_signal() && !self.absent.contains(query))
    }

    /// Returns true if the probe has no HEOS version, `now` has one, and the other firmware id is
    /// not known to differ.
    fn lacks_heos_version(&self, now: &FirmwareIds) -> bool {
        self.firmware.heos.is_none() && now.heos.is_some() && !self.firmware_changed(now)
    }

    /// Take the HEOS version of `now` if [`Self::lacks_heos_version`]. Returns true if it was
    /// taken. HEOS is often not ready at the probe.
    fn add_heos_version(&mut self, now: &FirmwareIds) -> bool {
        if !self.lacks_heos_version(now) {
            return false;
        }
        self.firmware.heos.clone_from(&now.heos);
        true
    }
}

/// What the id of a receiver is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdKind {
    /// The serial number. Old receivers give only this.
    #[default]
    Serial,
    /// The MAC address.
    Mac,
}

impl IdKind {
    #[allow(clippy::trivially_copy_pass_by_ref)] // The signature that serde needs.
    const fn is_serial(&self) -> bool {
        matches!(self, Self::Serial)
    }
}

/// The volume change of one volume up or down command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VolumeStep {
    /// 0.5 dB: one step of the receiver.
    #[default]
    Half,
    /// 1 dB: two steps of the receiver.
    One,
}

impl VolumeStep {
    /// The number of receiver steps (0.5 dB each) of one command.
    pub const fn receiver_steps(self) -> u8 {
        match self {
            Self::Half => 1,
            Self::One => 2,
        }
    }

    #[allow(clippy::trivially_copy_pass_by_ref)] // The signature that serde needs.
    const fn is_half(&self) -> bool {
        matches!(self, Self::Half)
    }
}

impl Serialize for VolumeStep {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_f64(f64::from(self.receiver_steps()) / 2.0)
    }
}

/// What the driver found on the receiver. A change makes the controller check the entities again.
/// Which entities come follows `DeviceConfig::info`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReceiverKind {
    pub receiver_type: Option<ReceiverGeneration>,
    pub update_method: Option<HttpReadMethod>,
    pub comm_api_version: Option<CommApiVersion>,
    pub has_tuner: Option<bool>,
}

/// The receiver generation, as the library reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiverGeneration {
    Avr,
    AvrX,
    AvrX2016,
}

impl ReceiverGeneration {
    /// The receiver type of the library.
    pub const fn library_type(self) -> ReceiverType {
        match self {
            Self::Avr => ReceiverType::Avr,
            Self::AvrX => ReceiverType::AvrX,
            Self::AvrX2016 => ReceiverType::AvrX2016,
        }
    }

    /// The generation of a library receiver type. `None` for a type that this version does not
    /// know.
    pub const fn from_library(receiver_type: ReceiverType) -> Option<Self> {
        match receiver_type {
            ReceiverType::Avr => Some(Self::Avr),
            ReceiverType::AvrX => Some(Self::AvrX),
            ReceiverType::AvrX2016 => Some(Self::AvrX2016),
            _ => None,
        }
    }
}

/// How the receiver is read over HTTP, as the library reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpReadMethod {
    AppCommand,
    StatusPages,
}

/// `CommApiVers` of `Deviceinfo.xml`, for example `0301`. It is written as these 4 digits, or as
/// `none` for a receiver that does not report it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CommApiVersion(u16);

impl CommApiVersion {
    /// The receiver does not report a version. Receivers of about 2012 and older have no
    /// `Deviceinfo.xml`.
    pub const MISSING: Self = Self(0);

    /// Reads the 4 digits, or `none`. `None` for other text.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text == "none" {
            return Some(Self::MISSING);
        }
        if text.len() != 4 || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.parse().ok().map(Self)
    }
}

/// What only some receivers have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    /// A command group that only the specs of some generations have.
    Spec(SpecFeature),
    /// The tuner: the setup option, else all but a receiver that is known to have no tuner.
    Tuner,
    /// `PSDIRAC`: Dirac Live filters, from the setup.
    Dirac,
}

impl Feature {
    /// The name in `resources/commands.tsv`. The library finds the other spec features from the
    /// command text.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "network_audio" => Self::Spec(SpecFeature::NetworkAudio),
            "tuner" => Self::Tuner,
            "dirac" => Self::Dirac,
            _ => return None,
        })
    }
}

impl Serialize for CommApiVersion {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if *self == Self::MISSING {
            return s.serialize_str("none");
        }
        s.collect_str(&format_args!("{:04}", self.0))
    }
}

impl<'de> Deserialize<'de> for CommApiVersion {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Self::parse(&text).ok_or_else(|| serde::de::Error::custom("not 4 digits"))
    }
}

impl DeviceConfig {
    /// Key for the entity ids.
    pub fn key(&self) -> &str {
        &self.id
    }

    /// The order of the receivers in lists and in the configuration file: by name, ignoring upper
    /// and lower case, then by the exact name, then by key.
    pub fn cmp_list_order(&self, other: &Self) -> std::cmp::Ordering {
        lowercase(&self.name)
            .cmp(lowercase(&other.name))
            .then_with(|| self.name.cmp(&other.name))
            .then_with(|| self.key().cmp(other.key()))
    }

    /// The serial number: the stored one, or the id if it is the serial number.
    pub fn serial(&self) -> Option<&str> {
        match self.id_kind {
            IdKind::Serial => Some(&self.id),
            IdKind::Mac => self.serial.as_deref(),
        }
    }

    /// The MAC address: the stored one, or the id if it is the MAC address.
    pub fn mac(&self) -> Option<&str> {
        match self.id_kind {
            IdKind::Mac => Some(&self.id),
            IdKind::Serial => self.mac.as_deref(),
        }
    }

    /// The serial number and the MAC address, with the id as one of them. See [`Self::serial`]
    /// and [`Self::mac`].
    pub fn ids(&self) -> ReceiverIds<'_> {
        ReceiverIds {
            serial_number: self.serial(),
            mac_address: self.mac(),
        }
    }

    /// Returns true, with a warning in the log, if the id is empty, for example after
    /// [`Self::clean_serial_id`] of a serial number of only control characters. A setup must not
    /// store such a receiver: the driver skips it.
    pub fn lacks_id(&self) -> bool {
        let empty = self.id.is_empty();
        if empty {
            warn!(
                "[{}] cannot be stored: no id",
                crate::logging::RemoteText(&self.name)
            );
        }
        empty
    }

    /// Makes an id of the kind [`IdKind::Serial`] the one of [`clean_serial`], so it stays equal
    /// to the stored serial number and the reader takes it. An id with nothing left becomes
    /// empty: the driver skips such a receiver.
    pub fn clean_serial_id(&mut self) {
        if self.id_kind == IdKind::Serial {
            self.id = clean_serial(std::mem::take(&mut self.id)).unwrap_or_default();
        }
    }

    /// Whether the receiver with `other` is this one. See [`ReceiverIds::same`]. The serial
    /// number of `other` is compared as it is stored, see [`cleaned_serial`]. `None` for a
    /// receiver with an empty id: the driver skips it, and a setup stores the receiver again with
    /// a new id.
    pub fn same_receiver(&self, other: ReceiverIds<'_>) -> Option<bool> {
        if self.id.is_empty() {
            return None;
        }
        same_ids(self.ids(), other)
    }

    /// The address for the user: the host name if there is one, else `address`.
    pub fn shown_address(&self) -> &str {
        self.host.as_deref().unwrap_or(&self.address)
    }

    /// Take a new address that a connect found. An old address that is not an IP address is
    /// kept as `host` if no host name is stored. An empty old address is not kept, and neither is
    /// an IPv6 address in brackets.
    pub fn set_address(&mut self, address: String) {
        let old = std::mem::replace(&mut self.address, address);
        let bare = old
            .strip_prefix('[')
            .and_then(|a| a.strip_suffix(']'))
            .unwrap_or(&old);
        if self.host.is_none() && !bare.is_empty() && !is_ip(bare) {
            self.host = Some(old);
        }
    }

    /// The ids of `ids` that [`Self::add_ids`] adds: the ones that are not stored yet. The serial
    /// number is the one of [`cleaned_serial`]. A blank serial number and a text that is not a
    /// MAC address are not added.
    fn ids_to_add<'a>(&self, ids: ReceiverIds<'a>) -> (Option<Cow<'a, str>>, Option<MacAddress>) {
        (
            ids.serial_number
                .filter(|_| self.serial.is_none())
                .and_then(cleaned_serial),
            ids.mac_address
                .filter(|_| self.mac.is_none())
                .and_then(MacAddress::parse),
        )
    }

    /// Returns true if [`Self::add_ids`] would add an id.
    pub fn adds_ids(&self, ids: ReceiverIds<'_>) -> bool {
        let (serial, mac) = self.ids_to_add(ids);
        serial.is_some() || mac.is_some()
    }

    /// Store the serial number and the MAC address if they are not stored yet. Returns true if one
    /// was added.
    pub fn add_ids(&mut self, ids: ReceiverIds<'_>) -> bool {
        let (serial, mac) = self.ids_to_add(ids);
        let added = serial.is_some() || mac.is_some();
        if let Some(serial) = serial {
            self.serial = Some(serial.into_owned());
        }
        if let Some(mac) = mac {
            self.mac = Some(mac.to_string());
        }
        added
    }

    pub const fn has_dirac(&self) -> bool {
        matches!(self.is_dirac_supported, Some(true))
    }

    /// The driver gets the value: telnet gives every value, and over HTTP a value comes if a
    /// repeated read gives it (see `Info::http_reads_without`, `Self::missing` and
    /// `POLL_READS`). Before the receiver is read, `before_read` decides.
    pub fn reads_value(&self, query: Query, before_read: BeforeRead) -> bool {
        self.use_telnet
            || self
                .info()
                .map_or(before_read == BeforeRead::Shown, |info| {
                    info.http_reads_without(query, self.missing)
                        .intersects(self.poll_reads())
                })
    }

    /// The reads of the HTTP mode, see `POLL_READS`.
    const fn poll_reads(&self) -> HttpReads {
        if self.signal_secs() == 0 {
            POLL_READS_NO_PAGES
        } else {
            POLL_READS
        }
    }

    /// Seconds between signal checks. 0: off. A value of 1 or 2 counts as `MIN_SIGNAL_SECS`.
    /// Telnet checks the signal itself on receivers with `CommApiVers` 0301 or higher. The
    /// reads over HTTP are in steps of 10 s; there 0 reads only `AppCommand0300`, not the
    /// signal pages.
    pub const fn signal_secs(&self) -> u16 {
        match self.signal_poll_secs {
            None => DEFAULT_SIGNAL_SECS,
            Some(0) => 0,
            Some(secs) if secs < MIN_SIGNAL_SECS => MIN_SIGNAL_SECS,
            Some(secs) => secs,
        }
    }

    /// Telnet checks the signal itself (`CommApiVers` 0301 or higher), or the version is not
    /// known yet.
    pub fn has_signal_check(&self) -> bool {
        self.comm_api_version.is_none() || self.generation().has_signal_check()
    }

    /// The saved form of the tuner presets, see `tuner_presets_lettered`.
    pub fn tuner_preset_form(&self) -> Option<PresetForm> {
        self.tuner_presets_lettered.map(PresetForm::from)
    }

    /// Save the form of the tuner presets, see `tuner_presets_lettered`.
    pub fn set_tuner_preset_form(&mut self, form: Option<PresetForm>) {
        self.tuner_presets_lettered = form.map(PresetForm::is_lettered);
    }

    /// The receiver has a HEOS player.
    pub fn has_heos(&self) -> bool {
        matches!(self.heos(), Some(true))
    }

    /// The receiver has a HEOS player, or it is not known yet. The oldest receivers came before
    /// HEOS.
    pub fn may_have_heos(&self) -> bool {
        self.heos().unwrap_or_else(|| {
            self.receiver_type
                .is_none_or(|t| t.library_type().may_have_heos())
        })
    }

    /// The receiver has HEOS, from `CommApiVers`. `None` before the version is read.
    fn heos(&self) -> Option<bool> {
        self.comm_api_version.map(|_| self.generation().has_heos())
    }

    /// The specs that the receiver follows (see `Info::spec_generation`). Before the receiver is
    /// read, from `CommApiVers` and the brand setting. `Unknown` if no spec is known for
    /// `CommApiVers`, or before it is read.
    pub fn generation(&self) -> SpecGeneration {
        if let Some(info) = self.info() {
            return info.spec_generation();
        }
        let version = self.comm_api_version.map(|CommApiVersion(v)| v);
        SpecGeneration::of_version(version, self.setting_brand())
    }

    /// The brand of the brand setting (`is_denon`).
    pub(crate) const fn setting_brand(&self) -> Brand {
        if self.is_denon {
            Brand::Denon
        } else {
            Brand::Marantz
        }
    }

    /// The receiver may have the feature: a spec of its generation has it, or no spec is known.
    /// Tuner and Dirac come from the setup.
    pub fn offers(&self, feature: Feature) -> bool {
        match feature {
            Feature::Spec(spec) => self.generation().supports(spec),
            Feature::Dirac => self.has_dirac(),
            Feature::Tuner => self.tuner.unwrap_or(!matches!(self.has_tuner, Some(false))),
        }
    }

    /// The number of network audio favorites: 36 on 2014 and 2015 receivers (0250 and 0300),
    /// `None` on receivers with HEOS, else 56.
    pub fn network_favorites(&self) -> Option<u8> {
        self.generation().network_presets()
    }

    /// The number of quick selects, see `denon_marantz::quick_select_slots`. `reported` is the
    /// number of quick select names in the state. `Info::reported_quick_selects` and the probe
    /// result also count. Before the receiver is read, the count is taken as not listed and the
    /// stored value as 0.
    pub fn quick_select_slots(&self, reported: u8) -> u8 {
        let probed = self.probe().and_then(|p| p.quick_selects).unwrap_or(0);
        let (listed, stored) = self.info().map_or((None, 0), |info| {
            (info.quick_select_count, info.reported_quick_selects)
        });
        denon_marantz::quick_select_slots(listed, reported.max(probed).max(stored))
    }

    /// The highest quick select that is known to be reported: from the stored receiver values
    /// or the probe. `None` if neither has a value.
    pub fn known_quick_selects(&self) -> Option<u8> {
        self.values.known_quick_selects()
    }

    /// Store `reported` as `Info::reported_quick_selects` if it is higher than the stored value.
    /// Returns true if it was stored. Nothing is stored without receiver values: set them first.
    pub const fn raise_reported_quick_selects(&mut self, reported: u8) -> bool {
        match &mut self.values.info {
            Some(info) if info.reported_quick_selects < reported => {
                info.reported_quick_selects = reported;
                true
            }
            _ => false,
        }
    }

    /// The receiver has this quick select slot, counted from 1: the slot is at most
    /// [`Self::quick_select_slots`] without telnet names.
    pub fn has_quick_select(&self, slot: u8) -> bool {
        slot >= 1 && slot <= self.quick_select_slots(0)
    }

    /// The receiver may accept the command text (see `Info::offers_line`). True before the
    /// receiver is read.
    pub fn offers_line(&self, line: &str) -> bool {
        self.info().is_none_or(|info| info.offers_line(line))
    }

    /// What the library found at the last full connect, with the absent values of the probe. The
    /// host is empty: a connect sets it from the address.
    pub const fn info(&self) -> Option<&denon_marantz::Info> {
        self.values.info.as_ref()
    }

    /// The result of the last telnet probe.
    pub const fn probe(&self) -> Option<&ProbeResult> {
        self.values.probe.as_ref()
    }

    /// The absent values of the stored probe: what the probes found missing, and the signal marks
    /// of the telnet connection. Empty without a probe.
    pub fn absent(&self) -> QuerySet {
        self.values.absent()
    }

    /// Store the receiver values. Their absent values (`Info::absent`) are replaced with the ones
    /// of the probe, and the host is empty. The web interface port is taken as given, see
    /// [`Self::take_info`]. Their `Info::reported_quick_selects` is at least
    /// [`Self::known_quick_selects`].
    pub fn set_info(&mut self, info: denon_marantz::Info) {
        self.values.set_info(info);
    }

    /// Store the receiver values `info` if they differ from the stored ones. The host, the absent
    /// values and the web interface port do not count, see [`Self::set_info`]. The stored port
    /// stays: only [`Self::set_web_interface_port`] changes it. A lower
    /// `Info::reported_quick_selects` does not lower the stored one.
    pub fn take_info(&mut self, info: &denon_marantz::Info) -> InfoTaken {
        self.values.take_info(info)
    }

    /// Store the web interface port, so that the next connect does not look for it. With `None`
    /// the next connect looks for it. Only a port that replaces another port removes the missing
    /// web interface pages: `None` keeps them, and so does a port that comes after `None`.
    /// Nothing is stored without receiver values.
    #[must_use]
    pub fn set_web_interface_port(&mut self, port: Option<u16>) -> PortChange {
        let old = self.info().and_then(|i| i.web_interface_port);
        if !self.values.set_web_interface_port(port) {
            return PortChange::Unchanged;
        }
        if old.is_none() || port.is_none() {
            return PortChange::Stored;
        }
        self.missing.web_pages = denon_marantz::WebPages::EMPTY;
        self.missing.web_pages_failed = denon_marantz::WebPages::EMPTY;
        PortChange::Replaced
    }

    /// Returns true if [`Self::take_info`] would store `info`. It clones `info`.
    pub fn info_differs(&self, info: &denon_marantz::Info) -> bool {
        self.values.differs(info)
    }

    /// This configuration with the receiver values `info`, see [`Self::set_info`].
    #[cfg(test)]
    #[must_use]
    pub fn with_info(mut self, info: denon_marantz::Info) -> Self {
        self.set_info(info);
        self
    }

    /// This configuration with the probe result `probe` and its absent values, or without a
    /// probe and without absent values.
    #[cfg(test)]
    #[must_use]
    pub fn with_probe(mut self, probe: Option<ProbeResult>) -> Self {
        if let Some(probe) = probe {
            self.set_probe(probe);
        } else {
            self.values.probe = None;
            if let Some(info) = &mut self.values.info {
                info.absent = QuerySet::EMPTY;
            }
        }
        self
    }

    /// Change the stored receiver values. Their absent values stay the ones of the probe.
    #[cfg(test)]
    pub fn edit_info(&mut self, edit: impl FnOnce(&mut denon_marantz::Info)) {
        if let Some(mut info) = self.values.info.take() {
            edit(&mut info);
            self.values.set_info(info);
        }
    }

    /// Returns true if [`Self::add_heos_version`] would store the HEOS version of `now`.
    pub fn lacks_heos_version(&self, now: &FirmwareIds) -> bool {
        self.values
            .probe
            .as_ref()
            .is_some_and(|probe| probe.lacks_heos_version(now))
    }

    /// Store the HEOS version of `now` in the probe, see [`ProbeResult::add_heos_version`]. The
    /// probe then counts as a new result. Returns true if it was stored. Only the device actor
    /// calls it.
    pub fn add_heos_version(&mut self, now: &FirmwareIds) -> bool {
        self.values.probe.as_mut().is_some_and(|probe| {
            let added = probe.add_heos_version(now);
            probe.number = probe.number.saturating_add(u64::from(added));
            added
        })
    }

    /// Store the signal marks of the telnet connection in the probe: `connection` is the
    /// `Info::absent` of the connection, see [`with_signal_marks`]. The probe then counts as a new
    /// result. A value whose mark is removed is also removed from [`ProbeResult::unknown`]: the
    /// receiver has it. Nothing is stored without a probe. Returns true if the absent values
    /// changed: then the receiver can have other entities. Only the device actor calls it.
    pub fn take_signal_marks(&mut self, connection: QuerySet) -> bool {
        let Some(probe) = &mut self.values.probe else {
            return false;
        };
        let absent = with_signal_marks(probe.absent, connection);
        if absent == probe.absent {
            return false;
        }
        // A removed mark shows that the receiver has the value.
        for query in probe.absent.iter().filter(|&query| !absent.contains(query)) {
            probe.unknown.remove(query);
        }
        probe.absent = absent;
        probe.number = probe.number.saturating_add(1);
        if let Some(info) = &mut self.values.info {
            info.absent = absent;
        }
        true
    }

    /// Why a new telnet probe is due, or `None` if it is not: no probe is stored, the last probe
    /// was not complete, the firmware is not the one of the last probe (`now`), or the last probe
    /// left a signal value open (see [`ProbeResult::has_open_signal_value`]), or the last probe
    /// has no quick select count (see [`ProbeResult::quick_selects`]). A missing HEOS version of
    /// the last probe is no reason: see [`Self::add_heos_version`]. Only with telnet.
    /// This one rule decides all probes that the driver starts by itself.
    pub fn probe_due(&self, now: &FirmwareIds) -> Option<&'static str> {
        if !self.use_telnet {
            return None;
        }
        match &self.values.probe {
            None => Some("no probe stored"),
            Some(probe) if !probe.complete => Some("the last probe was not complete"),
            Some(probe) if probe.firmware_changed(now) => Some("the firmware changed"),
            Some(probe) if probe.has_open_signal_value() => {
                Some("the last probe left a signal value open")
            }
            Some(probe) if probe.quick_selects.is_none() => {
                Some("the last probe has no quick select count")
            }
            Some(_) => None,
        }
    }

    /// Store the result of a probe, see `ReceiverValues::set_probe`. Returns true if the absent
    /// values or the number of quick selects changed: then the receiver can have other entities.
    /// Its number stays: use [`Self::add_probe`] or [`Self::keep_newer_probe`].
    fn set_probe(&mut self, probe: ProbeResult) -> bool {
        let slots = self.quick_select_slots(0);
        let changed = self.absent() != probe.absent;
        self.values.set_probe(probe);
        changed || self.quick_select_slots(0) != slots
    }

    /// Store a new result of a probe, with the next [`ProbeResult::number`]. See
    /// [`Self::set_probe`]. The device actor calls it, and the setup for a probe on its own
    /// connection.
    pub fn add_probe(&mut self, mut probe: ProbeResult) -> bool {
        probe.number = self.probe().map_or(0, |p| p.number).saturating_add(1);
        self.set_probe(probe)
    }

    /// Take the probe of `other` if it is newer than the stored one (a higher
    /// [`ProbeResult::number`]). Returns true if the absent values or the number of quick selects
    /// changed. [`Self::keep_learned`] uses it.
    fn keep_newer_probe(&mut self, other: &Self) -> bool {
        other
            .probe()
            .filter(|probe| self.values.is_newer(probe))
            .is_some_and(|probe| self.set_probe(probe.clone()))
    }

    /// Take what the receiver showed to `old` and this configuration can lack: a newer probe
    /// result (see [`Self::keep_newer_probe`]) and a higher `Info::reported_quick_selects`. The
    /// higher value needs receiver values: set them first. Returns true if the absent values or
    /// the number of quick selects changed.
    pub fn keep_learned(&mut self, old: &Self) -> bool {
        let slots = self.quick_select_slots(0);
        let new_absent = self.keep_newer_probe(old);
        if let Some(info) = old.info() {
            self.raise_reported_quick_selects(info.reported_quick_selects);
        }
        new_absent || self.quick_select_slots(0) != slots
    }

    /// Returns true if `old` has something that [`Self::keep_learned`] would take.
    pub fn lacks_learned(&self, old: &Self) -> bool {
        let reported = |cfg: &Self| cfg.info().map(|info| info.reported_quick_selects);
        old.probe().is_some_and(|probe| self.values.is_newer(probe))
            || (self.info().is_some() && reported(old) > reported(self))
    }

    /// The receiver may have the setting of `toggle`, see `Info::offers_toggle`. Before the
    /// receiver is read, only the brand check of [`Toggle::query`] is made, with the brand setting.
    pub fn offers_toggle(&self, toggle: Toggle) -> bool {
        self.info().map_or_else(
            || {
                toggle
                    .query()
                    .is_none_or(|query| query.text(self.setting_brand()).is_some())
            },
            |info| info.offers_toggle(toggle),
        )
    }

    /// The receiver may have the value, see `Info::offers`. That includes the check that the brand
    /// has a query for it, for example `PSMDAX ?` is Marantz only. Before the receiver is read,
    /// only this brand check is made, with the brand setting.
    pub fn offers_query(&self, query: Query) -> bool {
        self.info().map_or_else(
            || query.text(self.setting_brand()).is_some(),
            |info| info.offers(query),
        )
    }

    /// Take what a device actor found on the receiver: the address and the host name, the
    /// receiver kind, the ids, the receiver values, a newer probe result with its absent values
    /// and a higher reported quick select (see [`Self::keep_learned`]), the missing sources, the
    /// form of the tuner presets and the names of the presets and favorites. The other fields are
    /// settings and keep their values. `None` if nothing changed, else whether the receiver kind,
    /// the receiver values, the absent values, the number of quick selects or, in HTTP mode, the
    /// entities of the missing sources changed: then the receiver can have other entities. A new
    /// web interface port alone does not count. A higher reported quick select counts only if the
    /// number of quick selects changes.
    ///
    /// Without `current`, `found` was sent before the newest setup: only the names, the form of
    /// the tuner presets, a newer probe result and a higher reported quick select are taken, since
    /// a setup does not set them.
    pub fn take_found(&mut self, found: Self, current: bool) -> Option<bool> {
        let new_form = found.tuner_presets_lettered.is_some()
            && self.tuner_presets_lettered != found.tuner_presets_lettered;
        let new_presets = !found.tuner_preset_names.is_empty()
            && self.tuner_preset_names != found.tuner_preset_names;
        let new_favorites = !found.network_favorite_names.is_empty()
            && self.network_favorite_names != found.network_favorite_names;
        let new_probe = found
            .values
            .probe
            .as_ref()
            .is_some_and(|probe| self.values.is_newer(probe));
        if !current {
            let learned = self.lacks_learned(&found);
            let new_absent = learned && self.keep_learned(&found);
            if new_form {
                self.tuner_presets_lettered = found.tuner_presets_lettered;
            }
            if new_presets {
                self.tuner_preset_names = found.tuner_preset_names;
            }
            if new_favorites {
                self.network_favorite_names = found.network_favorite_names;
            }
            return (new_form || new_presets || new_favorites || learned).then_some(new_absent);
        }
        let kind = found.kind();
        let new_kind = kind != self.kind();
        let new_ids = self.add_ids(ReceiverIds {
            serial_number: found.serial.as_deref(),
            mac_address: found.mac.as_deref(),
        });
        let slots = self.quick_select_slots(0);
        let ReceiverValues { info, probe } = found.values;
        // The absent values of the receiver values are the ones of the probe that is kept.
        let absent = probe
            .as_ref()
            .filter(|_| new_probe)
            .map_or_else(|| self.absent(), |probe| probe.absent);
        let mut info = info.map(|mut info| {
            info.absent = absent;
            info
        });
        let new_info = info.is_some() && self.values.info != info;
        // Another web interface port does not change the entities. Another reported quick select
        // changes them only if the number of quick selects changes: see the end.
        let new_values = new_info
            && match (&mut info, &self.values.info) {
                (Some(new), Some(old)) => {
                    let port = new.web_interface_port;
                    let reported = new.reported_quick_selects;
                    new.web_interface_port = old.web_interface_port;
                    new.reported_quick_selects = old.reported_quick_selects;
                    let differs = *new != *old;
                    new.web_interface_port = port;
                    new.reported_quick_selects = reported;
                    differs
                }
                _ => true,
            };
        let new_missing = self.missing != found.missing;
        if self.address == found.address
            && self.host == found.host
            && !new_kind
            && !new_ids
            && !new_info
            && !new_probe
            && !new_missing
            && !new_form
            && !new_presets
            && !new_favorites
        {
            return None;
        }
        // The entities before, to see if the missing sources change them.
        let before: Option<Vec<crate::entities::EntityKind>> = (new_missing && !self.use_telnet)
            .then(|| crate::entities::EntityKind::all(self).collect());
        if new_presets {
            self.tuner_preset_names = found.tuner_preset_names;
        }
        if new_favorites {
            self.network_favorite_names = found.network_favorite_names;
        }
        let new_absent = probe
            .filter(|_| new_probe)
            .is_some_and(|probe| self.set_probe(probe));
        if let Some(info) = info.filter(|_| new_info) {
            self.set_info(info);
        }
        if new_form {
            self.tuner_presets_lettered = found.tuner_presets_lettered;
        }
        self.missing = found.missing;
        self.address = found.address;
        self.host = found.host;
        self.set_kind(kind);
        // With telnet, the missing sources do not change the entities.
        let new_entities = before.is_some_and(|before| {
            !crate::entities::EntityKind::all(self).eq(before.iter().copied())
        });
        let new_slots = self.quick_select_slots(0) != slots;
        Some(new_kind || new_values || new_absent || new_entities || new_slots)
    }

    pub const fn kind(&self) -> ReceiverKind {
        ReceiverKind {
            receiver_type: self.receiver_type,
            update_method: self.update_method,
            comm_api_version: self.comm_api_version,
            has_tuner: self.has_tuner,
        }
    }

    pub const fn set_kind(&mut self, kind: ReceiverKind) {
        self.receiver_type = kind.receiver_type;
        self.update_method = kind.update_method;
        self.comm_api_version = kind.comm_api_version;
        self.has_tuner = kind.has_tuner;
    }

    /// Checks a receiver before it is used or stored: the rules of [`DeviceConfig::check_fields`],
    /// the name and the serial number have at most [`MAX_TEXT_CHARS`] characters, and no
    /// text has a character that breaks a log line (see [`breaks_line`]), also not in the
    /// receiver values and the probe. An empty id passes. The error text does not contain the
    /// values.
    ///
    /// The reader of `config.json` and of a backup reads a receiver only if its id, address and
    /// host name pass their rules, and it passes this check after [`Self::clean_learned`].
    ///
    /// [`Self::clean_learned`] makes the texts that the driver learns from the receiver pass.
    pub fn check(&self) -> Result<(), &'static str> {
        self.check_fields()?;
        self.check_texts()?;
        self.check_values()
    }

    /// The part of [`Self::check`] for the texts outside the receiver values: the length of the
    /// name and the serial number, and no character that breaks a log line.
    fn check_texts(&self) -> Result<(), &'static str> {
        let long = |text: &str| text.chars().nth(MAX_TEXT_CHARS).is_some();
        if long(&self.name) {
            return Err("the name is too long");
        }
        if self.serial.as_deref().is_some_and(long) {
            return Err("the serial number is too long");
        }
        let breaks = |text: &str| text.contains(breaks_line);
        let mut names = (self.tuner_preset_names.iter()).chain(&self.network_favorite_names);
        if breaks(&self.id)
            || breaks(&self.name)
            || self.serial.as_deref().is_some_and(breaks)
            || self.mac.as_deref().is_some_and(breaks)
            || names.any(|name| breaks(name))
        {
            return Err(BREAKS_A_LINE);
        }
        Ok(())
    }

    /// The part of [`Self::check`] for the receiver values and the probe.
    fn check_values(&self) -> Result<(), &'static str> {
        if self.values.info.is_none() && self.values.probe.is_none() {
            return Ok(());
        }
        let values =
            serde_json::to_value(&self.values).map_err(|_| "the receiver cannot be written")?;
        if breaks_a_line(&values) {
            return Err(BREAKS_A_LINE);
        }
        Ok(())
    }

    /// Makes the texts that the driver learns from the receiver pass [`Self::check`]: the serial
    /// number becomes the one of [`cleaned_serial`], the name is cut to [`MAX_TEXT_CHARS`]
    /// characters, and the characters that break a log line are removed from it, from the names
    /// of the presets and favorites, and from the receiver values and the probe. Returns true if
    /// a text changed. Without receiver values and without such a text it does not allocate.
    ///
    /// The id, the MAC address, the address and the host name are not cleaned: a receiver with a
    /// bad one still fails the check. An id of the kind [`IdKind::Serial`] is the serial number:
    /// the setup takes it from the cleaned serial number of a new receiver, so both match.
    pub fn clean_learned(&mut self) -> bool {
        let mut changed = clean_text(&mut self.name, Some(MAX_TEXT_CHARS));
        if let Some(serial) = &self.serial {
            let cleaned = cleaned_serial(serial);
            if cleaned.as_deref() != Some(serial.as_str()) {
                self.serial = cleaned.map(Cow::into_owned);
                changed = true;
            }
        }
        let names = self.tuner_preset_names.iter_mut();
        for name in names.chain(&mut self.network_favorite_names) {
            changed |= clean_text(name, None);
        }
        if self.values.info.is_none() && self.values.probe.is_none() {
            return changed;
        }
        let Ok(mut values) = serde_json::to_value(&self.values) else {
            return changed;
        };
        if clean_value(&mut values) {
            // A value that does not load again is dropped, see `StoredValues`.
            self.values = serde_json::from_value(values).unwrap_or_default();
            changed = true;
        }
        changed
    }

    /// Checks the fields that the reader refuses and does not clean: `id` has at most
    /// [`MAX_TEXT_CHARS`] characters, and `address` and `host` pass [`is_address_text`].
    /// The name and the serial number are learned texts: [`Self::clean_learned`] cuts them. The
    /// check for a character that breaks a log line in the id is in [`Self::check_texts`].
    fn check_fields(&self) -> Result<(), &'static str> {
        if self.id.chars().nth(MAX_TEXT_CHARS).is_some() {
            Err("the id is too long")
        } else if !is_address_text(&self.address) {
            Err("the address is not valid")
        } else if !self.host.as_deref().is_none_or(is_address_text) {
            Err("the host name is not valid")
        } else {
            Ok(())
        }
    }

    /// Sets the address and the host name from a setup page or a search, see [`AddressField`].
    /// Each change of the address or the host name by a setup page or a search goes through it.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the setup flow on ucr-integration is not used yet"
        )
    )]
    pub fn apply_address(&mut self, field: AddressField) {
        match field {
            AddressField::Missing => {}
            AddressField::Empty => self.host = None,
            AddressField::Entered { address, host } => {
                self.address = address;
                self.host = host;
            }
            AddressField::Searched(address) => {
                if address != self.address {
                    self.address = address;
                    self.host = None;
                }
            }
        }
    }
}

/// The error text of a receiver with a character that breaks a log line.
const BREAKS_A_LINE: &str = "a text has a control character";

/// A serial number as the driver stores and compares it: without the characters that break a log
/// line, without white space at the start and the end, and cut to [`MAX_TEXT_CHARS`]
/// characters, so the reader takes it. `None` if nothing is left. It allocates only if the text
/// has a character that breaks a log line.
pub fn cleaned_serial(serial: &str) -> Option<Cow<'_, str>> {
    fn cut(text: &str) -> &str {
        let text = text.trim();
        let at = text.char_indices().nth(MAX_TEXT_CHARS);
        at.map_or(text, |(at, _)| text[..at].trim_end())
    }
    let text = if serial.contains(breaks_line) {
        let kept: String = serial.chars().filter(|c| !breaks_line(*c)).collect();
        if cut(&kept).len() == kept.len() {
            Cow::Owned(kept)
        } else {
            Cow::Owned(cut(&kept).to_owned())
        }
    } else {
        Cow::Borrowed(cut(serial))
    };
    (!text.is_empty()).then_some(text)
}

/// [`cleaned_serial`] for an owned text. It keeps the text if it does not change.
pub fn clean_serial(serial: String) -> Option<String> {
    match cleaned_serial(&serial)? {
        Cow::Borrowed(cleaned) if cleaned.len() == serial.len() => Some(serial),
        cleaned => Some(cleaned.into_owned()),
    }
}

/// Whether the receiver with the stored ids `stored` is the one with `other`, see
/// [`ReceiverIds::same`]. The serial number of `other` is compared as [`cleaned_serial`] gives
/// it.
pub fn same_ids(stored: ReceiverIds<'_>, other: ReceiverIds<'_>) -> Option<bool> {
    let serial = other.serial_number.and_then(cleaned_serial);
    stored.same(ReceiverIds {
        serial_number: serial.as_deref(),
        mac_address: other.mac_address,
    })
}

/// Removes the characters of `text` that break a log line, then cuts it to `max` characters.
/// Returns true if it changed.
fn clean_text(text: &mut String, max: Option<usize>) -> bool {
    let mut changed = text.contains(breaks_line);
    if changed {
        text.retain(|c| !breaks_line(c));
    }
    if let Some((at, _)) = max.and_then(|max| text.char_indices().nth(max)) {
        text.truncate(at);
        changed = true;
    }
    changed
}

/// [`clean_text`] without a limit for each text and field name in `value`. Returns true if one
/// changed.
fn clean_value(value: &mut serde_json::Value) -> bool {
    use serde_json::Value;
    match value {
        Value::String(text) => clean_text(text, None),
        Value::Array(values) => values.iter_mut().fold(false, |c, v| clean_value(v) | c),
        Value::Object(fields) => {
            let changed = fields.keys().any(|name| name.contains(breaks_line));
            if changed {
                *fields = std::mem::take(fields)
                    .into_iter()
                    .map(|(mut name, value)| {
                        clean_text(&mut name, None);
                        (name, value)
                    })
                    .collect();
            }
            fields.values_mut().fold(changed, |c, v| clean_value(v) | c)
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

impl ucr_integration::config::DeviceConfig for DeviceConfig {
    /// The key: the entity ids use it.
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    /// The key, the serial number or the MAC address. A search finds a receiver by one of them.
    /// `id` must be in the stored form: a MAC address as [`mac_text`] gives it, a serial number
    /// as [`cleaned_serial`] gives it. The serial number of this receiver is compared in that
    /// form too, as in [`Self::same_receiver`]. A receiver with an empty id matches nothing: the
    /// driver skips it, and a setup stores the receiver again with a new id.
    fn matches(&self, id: &str) -> bool {
        !self.id.is_empty()
            && (self.id == id
                || self.serial().and_then(cleaned_serial).as_deref() == Some(id)
                || self.mac() == Some(id))
    }
}

/// The address field of a setup page, or the address of a search, for
/// [`DeviceConfig::apply_address`].
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the setup flow on ucr-integration is not used yet"
    )
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressField {
    /// The page has no address field, or the field has the address that it showed: both stay.
    Missing,
    /// An empty field: the host name ends, the address stays.
    Empty,
    /// An entered address: the address and the host name of the entry.
    Entered {
        address: String,
        host: Option<String>,
    },
    /// A search found the receiver at this IP address. Another address ends the host name.
    Searched(String),
}

/// The receiver to store when the setup stores `edited` in place of the stored receiver: after
/// the configure page, or after a pairing of a configured receiver. `before` is the receiver as
/// it was stored when the setup took its copy (`None` if it was stored only after that),
/// `stored` is the receiver as it is stored now.
///
/// The running driver can store values while a page is shown, for example a new address or the
/// names of the presets. So each value is the one of `edited` if the setup changed it (it
/// differs from `before`), else the one of `stored`. Without `before`, the values of `edited`.
/// Exceptions:
///
/// - The id and its kind are always the ones of `edited`.
/// - The address and the host name: a changed address takes the host name of `edited` too,
///   so the two stay a pair. With the address unchanged, the host name has its own rule, so an
///   empty address field ends the host name and keeps an address that the driver learned.
/// - The serial number and the MAC address: if the chosen one is missing, the other one, and
///   with a new id the ones of the old id. A missing serial number or MAC address never removes
///   a stored one: the driver finds the receiver by its ids.
/// - The receiver values (`info`) compare without what a probe sets in them. The newer probe
///   result and the higher reported quick select of both are kept, see
///   [`DeviceConfig::keep_learned`].
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the setup flow on ucr-integration is not used yet"
    )
)]
pub fn merge(
    before: Option<&DeviceConfig>,
    stored: &DeviceConfig,
    edited: DeviceConfig,
) -> DeviceConfig {
    // No `..`: a new field must get a rule here.
    let DeviceConfig {
        id,
        id_kind,
        serial,
        mac,
        name,
        address,
        host,
        support_sound_mode,
        show_all_inputs,
        use_telnet,
        is_denon,
        is_dirac_supported,
        signal_poll_secs,
        volume_step,
        receiver_type,
        update_method,
        comm_api_version,
        has_tuner,
        tuner,
        tuner_presets_lettered,
        tuner_preset_names,
        network_favorite_names,
        mut values,
        missing,
    } = edited;
    macro_rules! kept {
        ($field:ident) => {
            kept(before.map(|b| &b.$field), &stored.$field, $field)
        };
    }
    let address_by_setup = before.is_none_or(|b| b.address != address);
    let host = if address_by_setup { host } else { kept!(host) };
    if before.is_some_and(|b| !values.differ_beyond_probe(&b.values)) {
        values.set_info_of(&stored.values);
    }
    let mut cfg = DeviceConfig {
        serial: kept_id(before, stored, serial, |cfg| cfg.serial.as_deref()),
        mac: kept_id(before, stored, mac, |cfg| cfg.mac.as_deref()),
        name: kept!(name),
        address: kept!(address),
        host,
        support_sound_mode: kept!(support_sound_mode),
        show_all_inputs: kept!(show_all_inputs),
        use_telnet: kept!(use_telnet),
        is_denon: kept!(is_denon),
        is_dirac_supported: kept!(is_dirac_supported),
        signal_poll_secs: kept!(signal_poll_secs),
        volume_step: kept!(volume_step),
        receiver_type: kept!(receiver_type),
        update_method: kept!(update_method),
        comm_api_version: kept!(comm_api_version),
        has_tuner: kept!(has_tuner),
        tuner: kept!(tuner),
        tuner_presets_lettered: kept!(tuner_presets_lettered),
        tuner_preset_names: kept!(tuner_preset_names),
        network_favorite_names: kept!(network_favorite_names),
        values,
        missing: kept!(missing),
        id,
        id_kind,
    };
    cfg.keep_learned(stored);
    if (&cfg.id, cfg.id_kind) != (&stored.id, stored.id_kind) {
        cfg.add_ids(stored.ids());
    }
    cfg
}

/// The value of `edited` if the setup changed it (it differs from `before`, or there is no
/// `before`), else the value of `stored`. `stored` is cloned only if its value differs.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the setup flow on ucr-integration is not used yet"
    )
)]
fn kept<T: PartialEq + Clone>(before: Option<&T>, stored: &T, edited: T) -> T {
    if before.is_none_or(|before| *before != edited) || *stored == edited {
        edited
    } else {
        stored.clone()
    }
}

/// [`kept`] for the serial number or the MAC address, which `field` reads: if the chosen one is
/// missing, the other one.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the setup flow on ucr-integration is not used yet"
    )
)]
fn kept_id(
    before: Option<&DeviceConfig>,
    stored: &DeviceConfig,
    edited: Option<String>,
    field: fn(&DeviceConfig) -> Option<&str>,
) -> Option<String> {
    let stored = field(stored);
    let by_setup = before.is_none_or(|before| field(before) != edited.as_deref());
    if (edited.is_some() && (by_setup || stored.is_none())) || stored == edited.as_deref() {
        edited
    } else {
        stored.map(str::to_owned)
    }
}

/// Opens the configured receivers in `config.json` of `dir`. A missing file gives an empty list.
///
/// A file that cannot be read, or that has a receiver that is not read, is moved to
/// `config.json.bad-<unix time>`, so the next save does not overwrite it. Then the list starts
/// empty. A receiver is read only if its id, address and host name pass their rules, and it
/// passes [`DeviceConfig::check`] after [`DeviceConfig::clean_learned`]. A receiver with an
/// empty id is read: the driver skips it. A receiver with the id of a receiver before it is left
/// out: the next save writes the file without it.
///
/// # Errors
///
/// The error of the second open.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the setup flow on ucr-integration is not used yet"
    )
)]
pub async fn open_devices(dir: &Path) -> Result<DeviceStore<DeviceConfig>, ConfigError> {
    let path = dir.join(CONFIG_FILE);
    // The text names the position of an error, not the values.
    let msg = match DeviceStore::with(JsonFile::at(&path)).await {
        Ok(store) => return Ok(store),
        Err(e) => e.to_string(),
    };
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let bad = dir.join(format!("{CONFIG_FILE}.bad-{secs}"));
    match fs::rename(&path, &bad) {
        Ok(()) => error!("{msg}. The file was moved to {}", bad.display()),
        Err(re) => error!("{msg}. Could not move the file to {}: {re}", bad.display()),
    }
    DeviceStore::with(JsonFile::at(path)).await
}

/// The Python integration reads a field that is `null` as the default. So does this driver.
fn true_if_null<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(Option::<bool>::deserialize(d)?.unwrap_or(true))
}

fn false_if_null<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(Option::<bool>::deserialize(d)?.unwrap_or(false))
}

/// A value that this version does not know reads as `None` with a warning, so the file still
/// loads. `null` gives no warning. The warning names only the type, because serde messages can
/// quote values of the file.
fn none_if_unknown<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    d: D,
) -> Result<Option<T>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(d)?;
    Ok(value.and_then(|v| {
        T::deserialize(v)
            .inspect_err(|_| {
                warn!(
                    "A configuration value of type {} does not load and is not used",
                    std::any::type_name::<T>()
                );
            })
            .ok()
    }))
}

/// A number of 1 or more reads as 1 dB: the Python integration allows larger steps. All other
/// values read as 0.5 dB.
fn volume_step_of<'de, D: Deserializer<'de>>(d: D) -> Result<VolumeStep, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(d)?;
    Ok(match value.as_ref().and_then(serde_json::Value::as_f64) {
        Some(db) if db >= 1.0 => VolumeStep::One,
        _ => VolumeStep::Half,
    })
}

/// Like `none_if_unknown`, for a value with a default.
fn default_if_unknown<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(
    d: D,
) -> Result<T, D::Error> {
    none_if_unknown(d).map(Option::unwrap_or_default)
}

/// Whether the text is an IP address: IPv4, or IPv6 with or without a zone (`fe80::1%wlan0`).
pub fn is_ip(text: &str) -> bool {
    text.parse::<IpAddr>().is_ok()
        || text
            .split_once('%')
            .is_some_and(|(ip, zone)| !zone.is_empty() && ip.parse::<Ipv6Addr>().is_ok())
}

/// A MAC address in the form of the configuration: 12 uppercase hexadecimal digits. `None` if the
/// text is not a MAC address.
pub fn mac_text(text: &str) -> Option<String> {
    MacAddress::parse(text).map(|m| m.to_string())
}

/// An unknown id kind reads as the serial number, as in files that do not have it.
fn serial_if_unknown<'de, D: Deserializer<'de>>(d: D) -> Result<IdKind, D::Error> {
    Ok(none_if_unknown(d)?.unwrap_or_default())
}

/// A serial number of only white space reads as `None`: [`ReceiverIds::same`] ignores it.
fn none_if_blank<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.filter(|s| !s.trim().is_empty()))
}

/// A value that is not a MAC address reads as `None`.
fn mac_if_valid<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.and_then(|m| mac_text(&m)))
}

const fn default_true() -> bool {
    true
}

#[allow(clippy::trivially_copy_pass_by_ref)] // The signature that serde needs.
const fn is_empty_set(set: &QuerySet) -> bool {
    set.is_empty()
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference"
)]
const fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[allow(clippy::trivially_copy_pass_by_ref)] // The signature that serde needs.
fn is_default(v: &MissingSources) -> bool {
    *v == MissingSources::default()
}

/// The characters of `text` in lower case.
fn lowercase(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().flat_map(char::to_lowercase)
}

/// Version of the backup format.
const BACKUP_VERSION: u8 = 1;

#[derive(Serialize)]
struct BackupRef<'a> {
    version: u8,
    devices: &'a [&'a DeviceConfig],
}

#[derive(Deserialize)]
struct Backup {
    version: u8,
    devices: Vec<DeviceConfig>,
}

/// Serialize the devices for a backup.
pub fn backup_json(devices: &[&DeviceConfig]) -> Option<String> {
    serde_json::to_string(&BackupRef {
        version: BACKUP_VERSION,
        devices,
    })
    .ok()
}

/// Longest address or host name in bytes: the longest host name.
pub const MAX_ADDRESS_LEN: usize = 253;

/// True if `text` has the form of an address: at most [`MAX_ADDRESS_LEN`] bytes, no white space
/// and no control character. An empty text passes: the caller decides about an empty address.
pub fn is_address_text(text: &str) -> bool {
    text.len() <= MAX_ADDRESS_LEN && !text.contains(|c: char| c.is_whitespace() || c.is_control())
}

/// Longest `name`, `id` and `serial` of a receiver, in characters: in `config.json` and in a
/// backup.
const MAX_TEXT_CHARS: usize = 100;

/// Read the devices of a backup. Returns `None` if the text is not a valid backup.
///
/// The backup comes from the Remote, and its texts go to log lines. The reader of each receiver
/// (see [`DeviceConfig`]) cleans the texts that the driver learned from the receiver, as for
/// `config.json`, and refuses a receiver with a bad field of the setup. Then the whole backup is
/// refused. A refusal is not logged.
///
/// The backup must be a JSON object with `devices`. The form of an array, which the reader of
/// `Backup` also takes, is refused. A receiver with an empty id, or with the id of a receiver
/// before it, refuses the backup.
pub fn parse_backup(text: &str) -> Option<Vec<DeviceConfig>> {
    let text = text.trim();
    // The reader of `Backup` also takes the form of an array.
    if !text.starts_with('{') {
        return None;
    }
    let backup: Backup = serde_json::from_str(text).ok()?;
    if backup.version != BACKUP_VERSION || backup.devices.is_empty() {
        return None;
    }
    let mut keys: Vec<&str> = Vec::with_capacity(backup.devices.len());
    for device in &backup.devices {
        if device.id.is_empty() || keys.contains(&device.id.as_str()) {
            return None;
        }
        keys.push(&device.id);
    }
    Some(backup.devices)
}

/// True if a text or a field name in `value` has a character that breaks a log line.
fn breaks_a_line(value: &serde_json::Value) -> bool {
    use serde_json::Value;
    match value {
        Value::String(text) => text.contains(breaks_line),
        Value::Array(values) => values.iter().any(breaks_a_line),
        Value::Object(fields) => fields
            .iter()
            .any(|(name, value)| name.contains(breaks_line) || breaks_a_line(value)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// Driver settings that are not part of a device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverSettings {
    /// Log debug messages of the driver and the library.
    #[serde(default)]
    pub debug_log: bool,
}

/// Load the driver settings. A missing file gives the defaults.
///
/// It is a free function, because the logger needs the settings before the store exists. So the
/// caller logs the error of a file that cannot be read or parsed, and uses the defaults. The next
/// save writes a new file over it, if it can.
pub fn load_settings(dir: &Path) -> io::Result<DriverSettings> {
    let path = dir.join(SETTINGS_FILE);
    let e = match read_json(&path) {
        Ok(settings) => return Ok(settings.unwrap_or_default()),
        Err(e) => e,
    };
    Err(io::Error::new(e.kind(), read_error_text(&path, &e)))
}

/// Reads and writes the configuration files.
#[derive(Debug)]
pub struct ConfigStore {
    dir: PathBuf,
    writer: Writer,
    /// See [`Self::device_writes`].
    device_writes: u64,
}

impl ConfigStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            writer: Writer::new(),
            device_writes: 0,
        }
    }

    /// The number of queued writes of `config.json`. It wraps around at the end of its range. A
    /// caller compares it to find writes that were queued after its own.
    pub const fn device_writes(&self) -> u64 {
        self.device_writes
    }

    /// Wait until all queued writes are done. For tests.
    #[cfg(test)]
    pub(crate) fn flush(&self) {
        self.writer.flush();
    }

    /// Load the configured devices. A missing file gives an empty list.
    ///
    /// A file that cannot be read or parsed, or that has a receiver that is not read, is moved to
    /// `config.json.bad-<unix time>`, so the next save does not overwrite it. A receiver is read
    /// only if its id, address and host name pass their rules, and it passes
    /// [`DeviceConfig::check`] after [`DeviceConfig::clean_learned`]. A device with an empty id,
    /// or with the id of a device before it in the file, is skipped: the next save writes the
    /// file without it.
    pub fn load_devices(&self) -> Vec<DeviceConfig> {
        self.writer.flush();
        let path = self.dir.join(CONFIG_FILE);
        let e = match read_json(&path) {
            Ok(devices) => {
                let mut devices: Vec<DeviceConfig> = devices.unwrap_or_default();
                skip_bad_ids(&mut devices, &path);
                return devices;
            }
            Err(e) => e,
        };
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let bad = self.dir.join(format!("{CONFIG_FILE}.bad-{secs}"));
        let msg = read_error_text(&path, &e);
        match fs::rename(&path, &bad) {
            Ok(()) => error!("{msg}. The file was moved to {}", bad.display()),
            Err(re) => error!("{msg}. Could not move the file to {}: {re}", bad.display()),
        }
        Vec::new()
    }

    /// Queue the save of the configured devices. The write runs on the writer thread: the caller
    /// does not wait for the disk, and gets the result from the returned [`SaveWait`]. Counts the
    /// write in [`Self::device_writes`].
    pub fn save_devices(&mut self, devices: &[&DeviceConfig]) -> io::Result<SaveWait> {
        let data = serde_json::to_vec_pretty(&devices).map_err(io::Error::other)?;
        let (tx, rx) = oneshot::channel();
        self.writer.send(Job::Write {
            path: self.dir.join(CONFIG_FILE),
            data,
            private: true,
            done: Some(tx),
        });
        self.device_writes = self.device_writes.wrapping_add(1);
        info!("Saving the configuration with {} device(s)", devices.len());
        Ok(SaveWait(rx))
    }

    /// Queue the save of the configured devices and return at once. A write error is only
    /// logged. Use it where no caller waits for the result. Counts the write in
    /// [`Self::device_writes`].
    pub fn queue_devices(&mut self, devices: &[&DeviceConfig]) -> io::Result<()> {
        self.write_json(self.dir.join(CONFIG_FILE), devices, true)?;
        self.device_writes = self.device_writes.wrapping_add(1);
        Ok(())
    }

    /// Queue the save of the driver settings. A write error is only logged.
    pub fn save_settings(&self, settings: DriverSettings) -> io::Result<()> {
        self.write_json(self.dir.join(SETTINGS_FILE), &settings, false)
    }

    /// Serialize the value and queue the write. Returns only serialization errors.
    fn write_json<T: Serialize + ?Sized>(
        &self,
        path: PathBuf,
        value: &T,
        private: bool,
    ) -> io::Result<()> {
        let data = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
        self.writer.send(Job::Write {
            path,
            data,
            private,
            done: None,
        });
        Ok(())
    }
}

/// The result of a write that the writer thread does.
#[derive(Debug)]
pub struct SaveWait(oneshot::Receiver<io::Result<()>>);

impl SaveWait {
    /// Wait for the end of the write, without blocking the thread.
    pub async fn wait(self) -> io::Result<()> {
        self.0.await.map_err(io::Error::other)?
    }

    /// Wait for the end of the write on this thread. For tests.
    #[cfg(test)]
    pub fn wait_blocking(self) -> io::Result<()> {
        self.0.blocking_recv().map_err(io::Error::other)?
    }
}

/// File changes for the background thread.
#[derive(Debug)]
enum Job {
    Write {
        path: PathBuf,
        data: Vec<u8>,
        private: bool,
        /// Gets the result. Without it, errors are only logged.
        done: Option<oneshot::Sender<io::Result<()>>>,
    },
    /// Answer when all earlier jobs are done.
    Flush(mpsc::SyncSender<()>),
}

impl Job {
    fn run(self) {
        match self {
            Self::Write {
                path,
                data,
                private,
                done,
            } => {
                let result = write_file(&path, &data, private);
                if let Err(e) = &result {
                    error!("Error writing {}: {e}", path.display());
                }
                if let Some(done) = done {
                    let _ = done.send(result);
                }
            }
            Self::Flush(done) => {
                let _ = done.send(());
            }
        }
    }
}

/// Runs the jobs in order on one thread. When the last [`ConfigStore`] is dropped, the queued
/// jobs are done before the thread ends.
#[derive(Debug)]
struct Writer {
    tx: Option<mpsc::Sender<Job>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Writer {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        match thread::Builder::new()
            .name("config-writer".into())
            .spawn(move || rx.into_iter().for_each(Job::run))
        {
            Ok(thread) => Self {
                tx: Some(tx),
                thread: Some(thread),
            },
            Err(e) => {
                error!("Could not start the config writer thread, writing directly: {e}");
                Self {
                    tx: None,
                    thread: None,
                }
            }
        }
    }

    /// Queue the job. Without the thread, the job runs on the caller thread.
    fn send(&self, job: Job) {
        let job = match &self.tx {
            Some(tx) => match tx.send(job) {
                Ok(()) => return,
                Err(mpsc::SendError(job)) => job,
            },
            None => job,
        };
        job.run();
    }

    /// Wait until all queued jobs are done.
    fn flush(&self) {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Job::Flush(tx));
        let _ = rx.recv();
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // Closing the channel ends the thread after the queued jobs.
        self.tx = None;
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            error!("The config writer thread failed");
        }
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(data) => serde_json::from_slice(&data)
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Remove each device with an empty id, or with the id of a device before it. The order of the
/// other devices stays. `path` is for the log.
fn skip_bad_ids(devices: &mut Vec<DeviceConfig>, path: &Path) {
    let mut kept = 0;
    for i in 0..devices.len() {
        let id = devices[i].id.as_str();
        if id.is_empty() {
            warn!(
                "{}: device {} skipped: its id is empty",
                path.display(),
                i + 1
            );
        } else if devices[..kept].iter().any(|d| d.id == id) {
            warn!(
                "{}: device {} skipped: the id {id} is in the file twice",
                path.display(),
                i + 1
            );
        } else {
            devices.swap(kept, i);
            kept += 1;
        }
    }
    devices.truncate(kept);
}

/// Text of a failed read. A parse error gives only its class and position, because serde
/// messages can quote values of the file.
fn read_error_text(path: &Path, e: &io::Error) -> String {
    e.get_ref()
        .and_then(<dyn std::error::Error + Send + Sync>::downcast_ref::<serde_json::Error>)
        .map_or_else(
            || format!("Error reading {}: {e}", path.display()),
            |j| {
                format!(
                    "Invalid {}: {:?} error at line {} column {}",
                    path.display(),
                    j.classify(),
                    j.line(),
                    j.column()
                )
            },
        )
}

fn write_file(
    path: &Path,
    data: &[u8],
    // Only Unix has file modes.
    #[cfg_attr(not(unix), expect(unused_variables))] private: bool,
) -> io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    // A file left from a failed write keeps its old mode, so always create a new file.
    if let Err(e) = fs::remove_file(&tmp)
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(e);
    }
    {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    // Make the rename durable. The file has the new data, so the write is good also when this
    // fails.
    #[cfg(unix)]
    {
        let dir = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if let Err(e) = fs::File::open(dir).and_then(|d| d.sync_all()) {
            warn!("Could not sync the folder {}: {e}", dir.display());
        }
    }
    Ok(())
}

/// The configuration as after a read of a current receiver that lists this many quick selects.
#[cfg(test)]
pub(crate) fn read_with_quick_selects(cfg: DeviceConfig, count: Option<u8>) -> DeviceConfig {
    let mut cfg = read_with_version(cfg, "0301");
    cfg.edit_info(|info| info.quick_select_count = count);
    cfg
}

/// The configuration as after a read of a receiver with this `CommApiVers`. The receiver lists no
/// features, so the library offers what the spec generation has.
#[cfg(test)]
pub(crate) fn read_with_version(cfg: DeviceConfig, version: &str) -> DeviceConfig {
    use denon_marantz::{Info, ReceiverType, TypeProof};
    let mut info = Info::new(cfg.address.clone(), ReceiverType::AvrX2016, 8080);
    info.type_proof = TypeProof::Read;
    info.brand = cfg.setting_brand();
    info.comm_api_version = Some(version.to_owned());
    DeviceConfig {
        comm_api_version: CommApiVersion::parse(version),
        ..cfg
    }
    .with_info(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use denon_marantz::WebPages;
    use denon_marantz::proto::{
        AUDIO_CHANNELS_PATH as CHANNELS_PAGE, VIDEO_SIGNAL_PATH as VIDEO_PAGE,
    };
    use proptest::prelude::*;

    fn device() -> DeviceConfig {
        DeviceConfig {
            id: "SERIAL-1".into(),
            id_kind: IdKind::Serial,
            serial: None,
            mac: None,
            name: "Living Room".into(),
            address: "192.0.2.10".into(),
            host: None,
            support_sound_mode: true,
            show_all_inputs: true,
            use_telnet: false,
            is_denon: false,
            is_dirac_supported: Some(true),
            signal_poll_secs: Some(10),
            volume_step: VolumeStep::Half,
            receiver_type: None,
            update_method: None,
            comm_api_version: None,
            has_tuner: None,
            tuner_presets_lettered: None,
            tuner: None,
            tuner_preset_names: Vec::new(),
            network_favorite_names: Vec::new(),
            missing: MissingSources::default(),
            values: ReceiverValues::default(),
        }
    }

    /// The fields of the Python integration that the driver does not read or write.
    const UNUSED_PYTHON_FIELDS: [&str; 4] = ["update_audyssey", "zone2", "zone3", "timeout"];

    /// A file written by the Python integration.
    const PYTHON_CONFIG: &str = r#"[{"id": "SERIAL0000001", "name": "Denon AVC-A10H", "address": "192.0.2.6", "support_sound_mode": true, "show_all_inputs": false, "use_telnet": true, "update_audyssey": false, "zone2": false, "zone3": false, "volume_step": 1.0, "timeout": 2000, "is_denon": true, "is_dirac_supported": true}]"#;

    #[test]
    fn a_config_that_is_not_read_offers_only_the_queries_of_its_brand() {
        let marantz = device();
        assert!(marantz.info().is_none() && !marantz.is_denon);
        assert!(
            !marantz.offers_query(Query::RoomSize),
            "PSRSZ ? is Denon only"
        );
        assert!(
            marantz.offers_query(Query::Mdax),
            "PSMDAX ? is Marantz only"
        );
        assert!(marantz.offers_query(Query::DialogLevel));
        let denon = DeviceConfig {
            is_denon: true,
            ..device()
        };
        assert!(denon.offers_query(Query::RoomSize));
        assert!(!denon.offers_query(Query::Mdax));
        assert!(denon.offers_query(Query::DialogLevel));
        assert!(denon.offers_toggle(Toggle::Subwoofer));
        assert!(marantz.offers_toggle(Toggle::Subwoofer));
    }

    #[test]
    fn quick_select_slots_use_the_info_and_the_probe() {
        let unread = crate::entities::tests::cfg(true, false);
        assert_eq!(5, unread.quick_select_slots(0));
        assert_eq!(6, unread.quick_select_slots(6));
        assert!(unread.has_quick_select(5));
        assert!(!unread.has_quick_select(6));
        assert!(!unread.has_quick_select(0));
        let six = ProbeResult {
            quick_selects: Some(6),
            ..Default::default()
        };
        let mut unread = unread.with_probe(Some(six));
        assert_eq!(6, unread.quick_select_slots(0));
        assert!(unread.has_quick_select(6));
        // Without receiver values, a later probe without quick selects does not lower the number.
        assert!(!unread.add_probe(ProbeResult::default()));
        assert_eq!(Some(6), unread.probe().and_then(|p| p.quick_selects));
        assert!(unread.has_quick_select(6));
        // Receiver values that come after the probe take its number: a later probe without
        // quick selects does not lower it.
        unread.set_info(
            read_with_quick_selects(device(), None)
                .info()
                .cloned()
                .expect("info"),
        );
        assert_eq!(Some(6), unread.info().map(|i| i.reported_quick_selects));
        assert!(!unread.add_probe(ProbeResult::default()));
        assert!(unread.has_quick_select(6));
        let unlisted = read_with_quick_selects(crate::entities::tests::cfg(true, false), None);
        assert_eq!(5, unlisted.quick_select_slots(0));
        let cfg = read_with_quick_selects(crate::entities::tests::cfg(true, false), Some(4));
        assert_eq!(5, cfg.quick_select_slots(0));
        assert_eq!(6, cfg.quick_select_slots(6));
        assert!(cfg.has_quick_select(5));
        assert!(!cfg.has_quick_select(6));
        assert!(!cfg.has_quick_select(0));
        let probed = |quick_selects| {
            read_with_quick_selects(crate::entities::tests::cfg(true, false), Some(0)).with_probe(
                Some(ProbeResult {
                    quick_selects,
                    ..Default::default()
                }),
            )
        };
        assert_eq!(0, probed(None).quick_select_slots(0));
        assert!(!probed(None).has_quick_select(1));
        assert_eq!(3, probed(Some(3)).quick_select_slots(0));
        assert_eq!(4, probed(Some(3)).quick_select_slots(4));
        assert!(probed(Some(3)).has_quick_select(3));
        assert!(!probed(Some(3)).has_quick_select(4));
    }

    /// A probe that found the vertical stretch missing, with the firmware `firmware`.
    fn stretch_probe(firmware: &str) -> ProbeResult {
        ProbeResult {
            number: 0,
            firmware: FirmwareIds {
                heos: None,
                description: Some(firmware.into()),
            },
            absent: QuerySet::EMPTY.with(Query::VerticalStretch),
            unknown: QuerySet::EMPTY.with(Query::ChannelVolume),
            complete: true,
            quick_selects: Some(0),
        }
    }

    #[test]
    fn a_configuration_without_a_probe_loads_and_is_saved_without_it() {
        let d: DeviceConfig =
            serde_json::from_str(PYTHON_CONFIG.trim_matches(['[', ']'])).expect("json");
        assert_eq!(None, d.probe());
        assert!(d.absent().is_empty());
        let text = serde_json::to_string(&d).expect("json");
        assert!(!text.contains("probe"), "{text}");
    }

    #[test]
    fn the_probe_is_saved_and_loaded() {
        let mut cfg = read_with_version(device(), "0301");
        cfg.set_probe(stretch_probe("1.0"));
        let text = serde_json::to_string(&cfg).expect("json");
        assert!(text.contains(r#""absent":["VSVST ?"]"#), "{text}");
        let loaded: DeviceConfig = serde_json::from_str(&text).expect("json");
        assert_eq!(cfg, loaded);
        // A probe that does not load is dropped, the rest of the configuration loads.
        let broken = text.replace(r#""complete":true"#, r#""complete":"yes""#);
        let loaded: DeviceConfig = serde_json::from_str(&broken).expect("json");
        assert_eq!(None, loaded.probe());
    }

    #[test]
    fn the_signal_marks_of_the_connection_are_stored_in_the_probe() {
        let eci = Query::ExtendedColorimetry;
        let stretch = QuerySet::EMPTY.with(Query::VerticalStretch);
        let mut cfg = read_with_version(device(), "0301");
        // Nothing is stored without a probe.
        assert!(!cfg.take_signal_marks(QuerySet::EMPTY.with(eci)));
        assert!(cfg.absent().is_empty());
        cfg.add_probe(stretch_probe("1.0"));
        assert_eq!(stretch, cfg.absent());
        // Only the signal marks are taken from the connection: its other values do not count,
        // and the other values of the probe stay.
        let connection = QuerySet::EMPTY.with(eci).with(Query::DigitalCodec);
        assert!(cfg.take_signal_marks(connection));
        assert_eq!(stretch.with(eci), cfg.absent());
        assert_eq!(Some(cfg.absent()), cfg.info().map(|info| info.absent));
        assert_eq!(Some(2), cfg.probe().map(|probe| probe.number));
        assert!(!cfg.offers_query(eci));
        // The same marks again are not a new result.
        assert!(!cfg.take_signal_marks(connection));
        assert_eq!(Some(2), cfg.probe().map(|probe| probe.number));
        // A mark that the connection removed is removed.
        assert!(cfg.take_signal_marks(QuerySet::EMPTY));
        assert_eq!(stretch, cfg.absent());
        assert_eq!(Some(3), cfg.probe().map(|probe| probe.number));
    }

    #[test]
    fn absent_values_that_a_probe_never_marks_are_dropped_at_load() {
        let mut cfg = read_with_version(device(), "0301");
        cfg.set_probe(stretch_probe("1.0"));
        let mut device = serde_json::to_value(&cfg).expect("json");
        device["probe"]["absent"] = serde_json::json!(["VSVST ?", "DC?", "SSINFSIGHDR ?"]);
        let loaded: DeviceConfig = serde_json::from_value(device).expect("json");
        let kept = QuerySet::EMPTY
            .with(Query::VerticalStretch)
            .with(Query::HdrFormat);
        assert_eq!(kept, loaded.absent());
        assert_eq!(Some(kept), loaded.info().map(|info| info.absent));
        assert!(loaded.offers_query(Query::DigitalCodec));
    }

    #[test]
    fn absent_values_are_not_offered() {
        let mut cfg = read_with_version(device(), "0301");
        assert!(cfg.offers_query(Query::VerticalStretch));
        assert!(cfg.offers_line("VSVST ON"));
        assert!(cfg.set_probe(stretch_probe("1.0")));
        assert!(!cfg.offers_query(Query::VerticalStretch));
        assert!(!cfg.offers_line("VSVST ON"));
        // The same absent values again: no change of the entities.
        assert!(!cfg.set_probe(stretch_probe("2.0")));
        // New receiver values keep the absent values of the probe.
        let info = read_with_version(device(), "0301")
            .info()
            .cloned()
            .expect("info");
        cfg.set_info(info);
        assert!(!cfg.offers_query(Query::VerticalStretch));
    }

    #[test]
    fn the_absent_values_of_the_probe_win_over_the_stored_receiver_values() {
        let mut cfg = read_with_version(device(), "0301");
        cfg.set_probe(stretch_probe("1.0"));
        // An old file: the receiver values have other absent values than the probe.
        let mut device = serde_json::to_value(&cfg).expect("json");
        device["info"]["absent"] = serde_json::json!([]);
        assert_ne!(device["info"]["absent"], device["probe"]["absent"]);
        let dir = std::env::temp_dir().join(format!("probe-sync-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("dir");
        let text = serde_json::json!([device]).to_string();
        fs::write(dir.join(CONFIG_FILE), &text).expect("write");
        let loaded = ConfigStore::new(&dir).load_devices();
        fs::remove_dir_all(&dir).expect("remove");
        assert!(!loaded[0].offers_query(Query::VerticalStretch));
        let backup = serde_json::json!({ "version": BACKUP_VERSION, "devices": [device] });
        let restored = parse_backup(&backup.to_string()).expect("restore");
        assert!(!restored[0].offers_query(Query::VerticalStretch));
    }

    #[test]
    fn a_new_probe_of_a_connect_is_taken() {
        let mut cfg = read_with_version(device(), "0301");
        let mut found = cfg.clone();
        assert!(found.add_probe(stretch_probe("1.0")));
        // New absent values can hide entities.
        assert_eq!(Some(true), cfg.take_found(found.clone(), true));
        assert_eq!(found, cfg);
        assert_eq!(None, cfg.take_found(found.clone(), true));
        // A new firmware with the same absent values changes no entity.
        found.add_probe(stretch_probe("2.0"));
        assert_eq!(Some(false), cfg.take_found(found.clone(), true));
        assert_eq!(found.probe(), cfg.probe());
        // Without a probe in the found values, the stored one stays.
        let without = found.clone().with_probe(None);
        assert_eq!(None, cfg.take_found(without, true));
        assert!(cfg.probe().is_some());
        // An older probe does not replace a newer one.
        let older = found.clone();
        found.add_probe(stretch_probe("3.0"));
        assert_eq!(Some(false), cfg.take_found(found.clone(), true));
        assert_eq!(None, cfg.take_found(older, true));
        assert_eq!(found.probe(), cfg.probe());
    }

    #[test]
    fn a_newer_probe_is_taken_from_before_the_newest_setup() {
        let mut cfg = read_with_version(device(), "0301");
        let before = cfg.clone();
        let mut found = cfg.clone();
        found.address = "h3".into();
        assert!(found.add_probe(stretch_probe("1.0")));
        // The new absent values can hide entities. The address stays.
        assert_eq!(Some(true), cfg.take_found(found.clone(), false));
        assert_eq!(found.probe(), cfg.probe());
        assert_eq!(before.address, cfg.address);
        assert_eq!(None, cfg.take_found(found, false));
    }

    #[test]
    fn a_configuration_keeps_its_newer_probe() {
        let mut probed = read_with_version(device(), "0301");
        probed.add_probe(stretch_probe("1.0"));
        // A setup or option change without a probe, or with an older one.
        let mut cfg = read_with_version(device(), "0301");
        assert!(cfg.keep_newer_probe(&probed));
        assert_eq!(probed.probe(), cfg.probe());
        let mut older = probed.clone();
        probed.add_probe(stretch_probe("2.0"));
        assert!(!older.keep_newer_probe(&older.clone()));
        assert!(!probed.keep_newer_probe(&older));
        assert_eq!(Some(2), probed.probe().map(|p| p.number));
        assert!(!older.keep_newer_probe(&probed));
        assert_eq!(probed.probe(), older.probe());
    }

    #[test]
    fn a_probe_without_the_heos_version_is_not_due() {
        let now = FirmwareIds {
            heos: Some("3.1".into()),
            description: Some("1.0".into()),
        };
        // Without a probe, no version is stored.
        let mut without = device();
        assert!(!without.lacks_heos_version(&now));
        assert!(!without.add_heos_version(&now));
        let mut cfg = DeviceConfig {
            use_telnet: true,
            ..device()
        };
        cfg.add_probe(stretch_probe("1.0"));
        // The version is added without a probe.
        assert_eq!(None, cfg.probe_due(&now));
        assert!(cfg.lacks_heos_version(&now));
        assert!(cfg.add_heos_version(&now));
        assert!(!cfg.lacks_heos_version(&now));
        assert_eq!(Some(2), cfg.probe().map(|p| p.number));
        assert_eq!(None, cfg.probe_due(&now));
        // Another HEOS version is a firmware change.
        let newer = FirmwareIds {
            heos: Some("3.2".into()),
            ..now.clone()
        };
        assert_eq!(Some("the firmware changed"), cfg.probe_due(&newer));
    }

    #[test]
    fn a_probe_is_due_while_a_signal_value_is_open() {
        let now = FirmwareIds {
            heos: None,
            description: Some("1.0".into()),
        };
        let due = Some("the last probe left a signal value open");
        let mut cfg = DeviceConfig {
            use_telnet: true,
            ..device()
        };
        // An unknown value that is no signal value is no reason.
        cfg.add_probe(stretch_probe("1.0"));
        assert_eq!(None, cfg.probe_due(&now));
        for query in [Query::HdrFormat, Query::MaxFrl, Query::ExtendedColorimetry] {
            let mut probe = stretch_probe("1.0");
            probe.unknown.insert(query);
            cfg.add_probe(probe);
            assert_eq!(due, cfg.probe_due(&now), "{query:?}");
            // A mark of the connection closes it.
            assert!(cfg.take_signal_marks(QuerySet::EMPTY.with(query)));
            assert_eq!(None, cfg.probe_due(&now), "{query:?}");
            // A line of the value removes the mark: the receiver has the value.
            assert!(cfg.take_signal_marks(QuerySet::EMPTY));
            assert_eq!(None, cfg.probe_due(&now), "{query:?}");
            let probe = cfg.probe().expect("probe");
            assert!(!probe.unknown.contains(query), "{query:?}");
            assert!(probe.unknown.contains(Query::ChannelVolume));
        }
        let mut probe = stretch_probe("1.0");
        probe.unknown.insert(Query::HdrFormat);
        cfg.add_probe(probe);
        assert_eq!(due, cfg.probe_due(&now));
        // Not without telnet.
        cfg.use_telnet = false;
        assert_eq!(None, cfg.probe_due(&now));
    }

    #[test]
    fn a_probe_is_due_without_a_quick_select_count() {
        let now = FirmwareIds {
            heos: None,
            description: Some("1.0".into()),
        };
        let mut cfg = DeviceConfig {
            use_telnet: true,
            ..device()
        };
        // A stored result of an older driver version has no count.
        let old: ProbeResult =
            serde_json::from_str(r#"{"firmware":{"description":"1.0"},"complete":true}"#)
                .expect("probe");
        assert_eq!(None, old.quick_selects);
        cfg.add_probe(old);
        assert_eq!(
            Some("the last probe has no quick select count"),
            cfg.probe_due(&now)
        );
        // A receiver that does not answer the names query gets 0: no new probe.
        let silent = Probe {
            firmware: now.clone(),
            complete: true,
            ..Probe::default()
        };
        let result = ProbeResult::new(&silent, QuerySet::EMPTY);
        assert_eq!(Some(0), result.quick_selects);
        cfg.add_probe(result.clone());
        assert_eq!(None, cfg.probe_due(&now));
        let json = serde_json::to_string(&result).expect("json");
        let back: ProbeResult = serde_json::from_str(&json).expect("probe");
        assert_eq!(Some(0), back.quick_selects);
    }

    #[test]
    fn reported_quick_selects_come_from_the_info_and_the_probe() {
        let unread = crate::entities::tests::cfg(true, false);
        assert_eq!(None, unread.known_quick_selects());
        let mut cfg = read_with_quick_selects(crate::entities::tests::cfg(true, false), Some(4));
        assert_eq!(Some(0), cfg.known_quick_selects());
        assert!(!cfg.raise_reported_quick_selects(0));
        assert!(cfg.raise_reported_quick_selects(6));
        assert!(!cfg.raise_reported_quick_selects(5));
        assert_eq!(Some(6), cfg.known_quick_selects());
        assert_eq!(6, cfg.quick_select_slots(0));
        assert!(cfg.has_quick_select(6));
        let mut probed = read_with_quick_selects(crate::entities::tests::cfg(true, false), Some(4))
            .with_probe(Some(ProbeResult {
                quick_selects: Some(6),
                ..Default::default()
            }));
        assert_eq!(Some(6), probed.known_quick_selects());
        // The probe raised the stored value.
        assert!(!probed.raise_reported_quick_selects(6));
        // A later probe without quick selects does not lower the number.
        assert!(!probed.add_probe(ProbeResult::default()));
        assert_eq!(Some(6), probed.known_quick_selects());
        assert!(probed.has_quick_select(6));
        // Receiver values with a lower value are the same as the stored ones.
        let mut lower = probed.info().cloned().expect("info");
        lower.reported_quick_selects = 0;
        assert!(!probed.info_differs(&lower));
        assert_eq!(InfoTaken::Same, probed.take_info(&lower));
        // A file with a lower value in the receiver values than in the probe.
        probed.add_probe(ProbeResult {
            quick_selects: Some(6),
            ..Default::default()
        });
        let mut device = serde_json::to_value(&probed).expect("json");
        assert_eq!(6, device["info"]["reported_quick_selects"]);
        device["info"]["reported_quick_selects"] = serde_json::json!(0);
        let loaded: DeviceConfig = serde_json::from_value(device).expect("json");
        assert_eq!(Some(6), loaded.info().map(|i| i.reported_quick_selects));
    }

    #[test]
    fn a_reported_quick_select_changes_the_entities_only_with_the_count() {
        let mut cfg = read_with_quick_selects(device(), Some(4));
        let raised = |cfg: &DeviceConfig, reported| {
            let mut found = cfg.clone();
            found.raise_reported_quick_selects(reported);
            found
        };
        // 5 is the lowest count: the receiver values are saved, the entities stay.
        let five = raised(&cfg, 5);
        assert_eq!(Some(false), cfg.take_found(five, true));
        let six = raised(&cfg, 6);
        assert_eq!(Some(true), cfg.take_found(six.clone(), true));
        assert!(cfg.has_quick_select(6));
        // Receiver values with a lower one do not lower it.
        let lower = read_with_quick_selects(device(), Some(4));
        cfg.take_found(lower.clone(), true);
        assert!(cfg.has_quick_select(6));
        // A configuration from before the newest setup gives a higher one too.
        let mut stale = lower;
        assert_eq!(Some(true), stale.take_found(six, false));
        assert!(stale.has_quick_select(6));
    }

    #[test]
    fn learned_values_are_kept() {
        let mut old = read_with_quick_selects(device(), Some(4));
        old.add_probe(stretch_probe("1.0"));
        old.raise_reported_quick_selects(6);
        let mut cfg = read_with_quick_selects(device(), Some(4));
        assert!(cfg.lacks_learned(&old));
        assert!(cfg.keep_learned(&old));
        assert!(!cfg.lacks_learned(&old));
        assert!(cfg.has_quick_select(6));
        assert_eq!(old.probe(), cfg.probe());
        // A lower value does not lower it.
        let lower = read_with_quick_selects(device(), Some(4));
        assert!(!cfg.lacks_learned(&lower));
        assert!(!cfg.keep_learned(&lower));
        assert!(cfg.has_quick_select(6));
    }

    #[test]
    fn a_new_quick_select_count_is_a_change_of_the_entities() {
        let mut cfg = read_with_quick_selects(device(), Some(4));
        let probe = |quick_selects| ProbeResult {
            quick_selects,
            ..stretch_probe("1.0")
        };
        cfg.add_probe(probe(Some(0)));
        // 5 is the lowest count, so a probe that finds 5 changes nothing.
        assert!(!cfg.add_probe(probe(Some(5))));
        assert!(cfg.add_probe(probe(Some(6))));
        assert!(!cfg.add_probe(probe(Some(6))));
        let mut older = read_with_quick_selects(device(), Some(4));
        older.add_probe(probe(Some(0)));
        assert!(older.keep_newer_probe(&cfg));
        assert!(older.has_quick_select(6));
    }

    #[test]
    fn the_heos_version_is_added_to_a_probe_without_it() {
        let ids = |heos: Option<&str>, description: Option<&str>| FirmwareIds {
            heos: heos.map(str::to_owned),
            description: description.map(str::to_owned),
        };
        let mut probe = stretch_probe("1.0");
        assert!(!probe.firmware_changed(&ids(None, Some("1.0"))));
        assert!(probe.firmware_changed(&ids(None, Some("2.0"))));
        // Another description: not taken.
        assert!(!probe.add_heos_version(&ids(Some("3.1"), Some("2.0"))));
        assert!(probe.add_heos_version(&ids(Some("3.1"), Some("1.0"))));
        assert_eq!(Some("3.1"), probe.firmware.heos.as_deref());
        // Once stored, the version is compared.
        assert!(!probe.add_heos_version(&ids(Some("3.2"), Some("1.0"))));
        assert!(probe.firmware_changed(&ids(Some("3.2"), Some("1.0"))));
    }

    #[test]
    fn receiver_generation_maps_to_the_library_type_and_back() {
        for generation in [
            ReceiverGeneration::Avr,
            ReceiverGeneration::AvrX,
            ReceiverGeneration::AvrX2016,
        ] {
            assert_eq!(
                ReceiverGeneration::from_library(generation.library_type()),
                Some(generation)
            );
        }
    }

    #[test]
    fn python_config_loads_and_keeps_the_used_fields() {
        let devices: Vec<DeviceConfig> = serde_json::from_str(PYTHON_CONFIG).expect("json");
        assert_eq!(1, devices.len());
        let d = &devices[0];
        assert_eq!("SERIAL0000001", d.key());
        assert_eq!("192.0.2.6", d.address);
        assert!(d.use_telnet && d.is_denon && d.has_dirac());
        assert_eq!(
            (None, DEFAULT_SIGNAL_SECS),
            (d.signal_poll_secs, d.signal_secs())
        );
        // The driver writes the fields of the Python integration that it uses. The Python
        // integration reads a missing field as its default.
        let text = serde_json::to_string(&devices).expect("json");
        let mut python: serde_json::Value = serde_json::from_str(PYTHON_CONFIG).expect("json");
        for field in UNUSED_PYTHON_FIELDS {
            python[0].as_object_mut().expect("object").remove(field);
        }
        let ours: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(python, ours);
    }

    #[test]
    fn the_ids_are_read_and_written() {
        let python: Vec<DeviceConfig> = serde_json::from_str(PYTHON_CONFIG).expect("json");
        let d = &python[0];
        assert_eq!(IdKind::Serial, d.id_kind);
        assert_eq!((Some("SERIAL0000001"), None), (d.serial(), d.mac()));

        let text = r#"{"id": "0123456789AB", "id_kind": "mac", "serial": "S1", "mac": "01:23:45:67:89:ab", "name": "N", "address": "a"}"#;
        let d: DeviceConfig = serde_json::from_str(text).expect("json");
        assert_eq!(IdKind::Mac, d.id_kind);
        assert_eq!((Some("S1"), Some("0123456789AB")), (d.serial(), d.mac()));
        let again: DeviceConfig =
            serde_json::from_str(&serde_json::to_string(&d).expect("json")).expect("json");
        assert_eq!(d, again);

        // A kind that this version does not know is the serial number. Empty ids are none.
        let text = r#"{"id": "S1", "id_kind": "other", "serial": "", "mac": null, "name": "N", "address": "a"}"#;
        let d: DeviceConfig = serde_json::from_str(text).expect("json");
        assert_eq!((IdKind::Serial, None, None), (d.id_kind, d.serial, d.mac));
    }

    #[test]
    fn mac_addresses_are_stored_as_12_uppercase_digits() {
        assert_eq!(
            Some("0123456789AB".to_owned()),
            mac_text("01:23:45:67:89:ab")
        );
        assert_eq!(None, mac_text("0123456789A"));
    }

    /// A serial number that a receiver reports is stored as the reader takes it: cleaned, trimmed
    /// and cut. The receiver loads again unchanged.
    #[test]
    fn add_ids_stores_a_serial_number_that_loads_again() {
        let long = "S".repeat(MAX_TEXT_CHARS + 1);
        // The cut leaves white space at the end, which goes too.
        let spaced = format!("{} x", "S".repeat(MAX_TEXT_CHARS - 1));
        for (reported, stored) in [
            (long.as_str(), &long[..MAX_TEXT_CHARS]),
            (spaced.as_str(), &spaced[..MAX_TEXT_CHARS - 1]),
            ("S\n1", "S1"),
            (" S1 ", "S1"),
        ] {
            let mut cfg = DeviceConfig {
                id: "0005CD000001".into(),
                id_kind: IdKind::Mac,
                ..device()
            };
            assert!(cfg.add_ids(ReceiverIds {
                serial_number: Some(reported),
                mac_address: None,
            }));
            assert_eq!(Some(stored), cfg.serial.as_deref(), "{reported:?}");
            assert_eq!(
                Some(true),
                cfg.same_receiver(ReceiverIds {
                    serial_number: Some(reported),
                    mac_address: None,
                })
            );
            let json = serde_json::to_string(&cfg).expect("json");
            let read: DeviceConfig = serde_json::from_str(&json).expect("read");
            assert_eq!(cfg, read, "{reported:?}");
        }
        let mut blank = device();
        assert!(!blank.add_ids(ReceiverIds {
            serial_number: Some(" \n"),
            mac_address: None,
        }));
    }

    #[test]
    fn blank_and_padded_serial_numbers_are_handled() {
        let mut d = device();
        d.id = "0123456789AB".into();
        d.id_kind = IdKind::Mac;
        d.serial = Some(" S1 ".into());
        let serial = |s| ReceiverIds {
            serial_number: Some(s),
            mac_address: None,
        };
        assert_eq!(Some(true), d.same_receiver(serial("S1")));
        let blank: DeviceConfig = serde_json::from_str(
            r#"{"id":"0123456789AB","id_kind":"mac","name":"N","address":"h","serial":" "}"#,
        )
        .expect("json");
        assert_eq!(None, blank.serial);
        let mut new = device();
        new.id_kind = IdKind::Mac;
        assert!(!new.add_ids(serial(" ")));
        assert_eq!(None, new.serial);
    }

    #[test]
    fn adds_ids_tells_what_add_ids_does() {
        let texts = [
            None,
            Some(" "),
            Some("S1"),
            Some("0123456789ab"),
            Some("01:23:45:67:89:AB"),
            Some("01-23-45-67-89-ab"),
            Some("not a MAC"),
        ];
        let stored = [
            (None, None),
            (Some("S0"), None),
            (None, Some("AABBCCDDEEFF")),
            (Some("S0"), Some("AABBCCDDEEFF")),
        ];
        for (serial, mac) in stored {
            for serial_number in texts {
                for mac_address in texts {
                    let mut d = device();
                    d.serial = serial.map(str::to_owned);
                    d.mac = mac.map(str::to_owned);
                    let ids = ReceiverIds {
                        serial_number,
                        mac_address,
                    };
                    let adds = d.adds_ids(ids);
                    assert_eq!(adds, d.add_ids(ids), "{serial:?} {mac:?} {ids:?}");
                    // A stored id is kept. A blank serial number and a text that is not a MAC
                    // address are not added.
                    let serial_after = serial
                        .or_else(|| serial_number.filter(|s| !s.trim().is_empty()))
                        .map(str::to_owned);
                    let mac_after = mac
                        .map(str::to_owned)
                        .or_else(|| mac_address.and_then(mac_text));
                    assert_eq!(
                        (serial_after, mac_after),
                        (d.serial, d.mac),
                        "{serial:?} {mac:?} {ids:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_same_receiver_is_found_by_the_mac_address_first() {
        let mut d = device();
        // The id is the serial number, no MAC address is stored.
        assert_eq!(
            Some(true),
            d.same_receiver(ReceiverIds {
                serial_number: Some("SERIAL-1"),
                mac_address: None,
            })
        );
        assert_eq!(
            Some(false),
            d.same_receiver(ReceiverIds {
                serial_number: Some("OTHER"),
                mac_address: Some("0123456789AB"),
            })
        );
        assert_eq!(
            None,
            d.same_receiver(ReceiverIds {
                serial_number: None,
                mac_address: Some("0123456789AB"),
            })
        );

        assert!(d.add_ids(ReceiverIds {
            serial_number: Some("SERIAL-1"),
            mac_address: Some("0123456789ab"),
        }));
        assert!(!d.add_ids(ReceiverIds {
            serial_number: Some("OTHER"),
            mac_address: Some("AABBCCDDEEFF"),
        }));
        assert_eq!(Some("0123456789AB"), d.mac());
        // Both MAC addresses are known: the serial number is not compared.
        assert_eq!(
            Some(true),
            d.same_receiver(ReceiverIds {
                serial_number: None,
                mac_address: Some("0123456789ab"),
            })
        );
        assert_eq!(
            Some(false),
            d.same_receiver(ReceiverIds {
                serial_number: Some("SERIAL-1"),
                mac_address: Some("AABBCCDDEEFF"),
            })
        );
        assert_eq!(
            Some(true),
            d.same_receiver(ReceiverIds {
                serial_number: Some("SERIAL-1"),
                mac_address: None,
            })
        );
        assert_eq!(
            None,
            d.same_receiver(ReceiverIds {
                serial_number: None,
                mac_address: None,
            })
        );
    }

    #[test]
    fn the_receiver_kind_is_kept_and_a_python_config_has_none() {
        let python: Vec<DeviceConfig> = serde_json::from_str(PYTHON_CONFIG).expect("json");
        assert_eq!(
            (None, None),
            (python[0].receiver_type, python[0].update_method)
        );
        // A file without the values stays without them.
        let text = serde_json::to_string(&python[0]).expect("json");
        assert!(
            !text.contains("receiver_type")
                && !text.contains("update_method")
                && !text.contains("comm_api_version"),
            "{text}"
        );

        let d = DeviceConfig {
            receiver_type: Some(ReceiverGeneration::AvrX2016),
            update_method: Some(HttpReadMethod::AppCommand),
            comm_api_version: CommApiVersion::parse("0301"),
            ..device()
        };
        let text = serde_json::to_string(&d).expect("json");
        assert!(
            text.contains(r#""receiver_type":"avr_x2016""#)
                && text.contains(r#""update_method":"app_command""#)
                && text.contains(r#""comm_api_version":"0301""#),
            "{text}"
        );
        assert_eq!(d, serde_json::from_str(&text).expect("json"));
    }

    #[test]
    fn the_tuner_option_wins_over_deviceinfo() {
        let with = |tuner, has_tuner| {
            DeviceConfig {
                has_tuner,
                tuner,
                ..device()
            }
            .offers(Feature::Tuner)
        };
        assert!(with(None, None) && with(None, Some(true)));
        assert!(!with(None, Some(false)));
        assert!(!with(Some(false), Some(true)) && with(Some(true), Some(false)));
    }

    #[test]
    fn the_comm_api_version_is_four_digits_or_none() {
        let v = |text| CommApiVersion::parse(text);
        assert_eq!(Some(CommApiVersion(301)), v("0301"));
        assert_eq!(Some(CommApiVersion::MISSING), v("none"));
        for text in ["301", "03010", "03.1", "", "x301"] {
            assert_eq!(None, v(text), "{text}");
        }
        for (version, text) in [
            (CommApiVersion(210), r#""0210""#),
            (CommApiVersion::MISSING, r#""none""#),
        ] {
            assert_eq!(text, serde_json::to_string(&version).expect("json"));
            assert_eq!(
                version,
                serde_json::from_str::<CommApiVersion>(text).expect("json")
            );
        }
    }

    #[test]
    fn only_a_receiver_that_was_not_read_yet_may_have_heos() {
        let may = |comm_api_version, receiver_type| {
            DeviceConfig {
                receiver_type,
                comm_api_version,
                ..device()
            }
            .may_have_heos()
        };
        assert!(may(None, None));
        assert!(may(None, Some(ReceiverGeneration::AvrX)));
        assert!(!may(None, Some(ReceiverGeneration::Avr)));
        assert!(!may(
            Some(CommApiVersion::MISSING),
            Some(ReceiverGeneration::AvrX)
        ));
        assert!(!may(CommApiVersion::parse("0300"), None));
        assert!(may(CommApiVersion::parse("0301"), None));
        assert!(may(CommApiVersion::parse("0400"), None));
    }

    #[test]
    fn an_unknown_receiver_kind_reads_as_none() {
        // `quick_select_count`, `hdmi_output_over_http` and `listed_queries` are old fields: a file
        // with them still loads.
        let d: DeviceConfig = serde_json::from_str(
            r#"{"id":"A","name":"C","address":"h","receiver_type":"avr_z","update_method":7,"hdmi_output_over_http":"yes","quick_select_count":4,"listed_queries":[1],"comm_api_version":"301"}"#,
        )
        .expect("json");
        assert_eq!(ReceiverKind::default(), d.kind());
    }

    #[test]
    fn a_wrong_value_of_an_optional_field_reads_as_not_set() {
        let d: DeviceConfig = serde_json::from_str(
            r#"{"id":"A","name":"C","address":"h","host":7,"is_dirac_supported":"yes","signal_poll_secs":70000,"tuner_preset_names":"P1","network_favorite_names":[1,2]}"#,
        )
        .expect("json");
        assert_eq!(None, d.host);
        assert_eq!(None, d.is_dirac_supported);
        assert_eq!(None, d.signal_poll_secs);
        assert_eq!(Vec::<String>::new(), d.tuner_preset_names);
        assert_eq!(Vec::<String>::new(), d.network_favorite_names);

        let d: DeviceConfig = serde_json::from_str(
            r#"{"id":"A","name":"C","address":"h","host":"avr.test","is_dirac_supported":true,"signal_poll_secs":10,"tuner_preset_names":["P1"],"network_favorite_names":["F1",""]}"#,
        )
        .expect("json");
        assert_eq!(Some("avr.test"), d.host.as_deref());
        assert_eq!(Some(true), d.is_dirac_supported);
        assert_eq!(Some(10), d.signal_poll_secs);
        assert_eq!(vec!["P1".to_owned()], d.tuner_preset_names);
        assert_eq!(
            vec!["F1".to_owned(), String::new()],
            d.network_favorite_names
        );
    }

    #[test]
    fn old_http_fields_load_and_are_not_saved() {
        let d: DeviceConfig = serde_json::from_str(
            r#"{"id":"A","name":"C","address":"h","receiver_type":"avr_x2016","hdmi_output_over_http":true,"listed_queries":{"audyssey":true}}"#,
        )
        .expect("json");
        assert_eq!(Some(ReceiverGeneration::AvrX2016), d.receiver_type);
        let text = serde_json::to_string(&d).expect("json");
        assert!(
            !text.contains("hdmi_output_over_http") && !text.contains("listed_queries"),
            "{text}"
        );
    }

    #[test]
    fn a_configuration_without_a_host_name_is_saved_without_it() {
        let d: DeviceConfig =
            serde_json::from_str(r#"{"id":"A","name":"C","address":"192.0.2.6"}"#).expect("json");
        assert_eq!(None, d.host);
        assert_eq!("192.0.2.6", d.shown_address());
        let text = serde_json::to_string(&d).expect("json");
        assert!(!text.contains(r#""host""#), "{text}");
    }

    #[test]
    fn a_host_name_is_saved_and_loaded() {
        let d = DeviceConfig {
            host: Some("avr.local".into()),
            ..device()
        };
        let text = serde_json::to_string(&d).expect("json");
        assert!(text.contains(r#""host":"avr.local""#), "{text}");
        let loaded: DeviceConfig = serde_json::from_str(&text).expect("json");
        assert_eq!(d, loaded);
        assert_eq!("avr.local", loaded.shown_address());
        assert_eq!("192.0.2.10", loaded.address);
    }

    #[test]
    fn is_ip_accepts_only_ip_addresses() {
        for ip in [
            "192.0.2.6",
            "fe80::1",
            "fe80::1%en0",
            "fe80::1%wlan0",
            "::1",
        ] {
            assert!(is_ip(ip), "{ip}");
        }
        for name in [
            "avr.local",
            "localhost",
            "avr",
            "192.0.2",
            "foo:bar",
            "1:2:3",
            "fe80::1%",
            "192.0.2.6.example",
        ] {
            assert!(!is_ip(name), "{name}");
        }
    }

    #[test]
    fn a_new_address_keeps_the_host_name() {
        let with = |address: &str, host: Option<&str>| DeviceConfig {
            address: address.into(),
            host: host.map(Into::into),
            ..device()
        };
        let set = |mut cfg: DeviceConfig| {
            cfg.set_address("192.0.2.20".into());
            (cfg.address, cfg.host)
        };
        let moved = |host: Option<&str>| ("192.0.2.20".to_owned(), host.map(str::to_owned));
        // A stored host name stays.
        assert_eq!(moved(Some("avr")), set(with("192.0.2.10", Some("avr"))));
        assert_eq!(moved(Some("avr")), set(with("old.local", Some("avr"))));
        // An old address that is a host name becomes the host name.
        assert_eq!(moved(Some("old.local")), set(with("old.local", None)));
        // An old IP address is not kept.
        assert_eq!(moved(None), set(with("192.0.2.10", None)));
        assert_eq!(moved(None), set(with("fe80::1", None)));
        // An empty old address is not kept.
        assert_eq!(moved(None), set(with("", None)));
        // An IPv6 address in brackets is not kept.
        assert_eq!(moved(None), set(with("[::1]", None)));
    }

    #[test]
    fn the_host_name_of_a_connect_is_taken() {
        let mut cfg = device();
        let found = DeviceConfig {
            address: "192.0.2.20".into(),
            host: Some("avr.local".into()),
            ..device()
        };
        assert_eq!(Some(false), cfg.take_found(found.clone(), true));
        assert_eq!(found, cfg);
        assert_eq!(None, cfg.take_found(found, true));
        let host_only = DeviceConfig {
            host: Some("other.local".into()),
            ..cfg.clone()
        };
        assert_eq!(Some(false), cfg.take_found(host_only, true));
        assert_eq!(Some("other.local"), cfg.host.as_deref());
    }

    #[test]
    fn found_values_are_taken_and_settings_are_kept() {
        let old: DeviceConfig =
            serde_json::from_str(r#"{"id":"A","name":"C","address":"h","use_telnet":false}"#)
                .expect("json");
        let mut cfg = old.clone();
        assert_eq!(None, cfg.take_found(old.clone(), true));
        let mut found = old;
        found.use_telnet = true;
        found.address = "h2".into();
        found.receiver_type = Some(ReceiverGeneration::AvrX);
        assert_eq!(Some(true), cfg.take_found(found, true));
        assert_eq!(("h2", false), (cfg.address.as_str(), cfg.use_telnet));
        let info =
            r#"{"id":"A","name":"C","address":"h2","receiver_type":"avr_x","info":{"host":"h2"}}"#;
        // A value that does not load is not taken: `None` keeps the stored one.
        let found: DeviceConfig = serde_json::from_str(info).expect("json");
        assert_eq!(None, cfg.take_found(found.clone(), true));
        // The form of the tuner presets is taken, and `None` keeps it.
        let lettered = DeviceConfig {
            tuner_presets_lettered: Some(true),
            ..found.clone()
        };
        assert_eq!(Some(false), cfg.take_found(lettered, true));
        assert_eq!(None, cfg.take_found(found.clone(), true));
        assert_eq!(Some(true), cfg.tuner_presets_lettered);
        // New receiver values can change the entities.
        let read = read_with_version(found, "0301");
        assert_eq!(Some(true), cfg.take_found(read.clone(), true));
        // Missing sources are taken, also when they are cleared, and can change the entities.
        let missing = DeviceConfig {
            missing: MissingSources {
                web_pages: WebPages::of(VIDEO_PAGE),
                ..MissingSources::default()
            },
            ..read.clone()
        };
        assert_eq!(Some(true), cfg.take_found(missing.clone(), true));
        assert_eq!(missing.missing, cfg.missing);
        assert_eq!(Some(true), cfg.take_found(read, true));
        assert_eq!(MissingSources::default(), cfg.missing);
        // With telnet they are taken, but the entities stay the same.
        cfg.use_telnet = true;
        assert_eq!(Some(false), cfg.take_found(missing.clone(), true));
        assert_eq!(missing.missing, cfg.missing);
        // From before the newest setup, only the names and the preset form are taken.
        let before = cfg.clone();
        let old = DeviceConfig {
            address: "h3".into(),
            missing: MissingSources::default(),
            tuner_presets_lettered: Some(false),
            network_favorite_names: vec!["Radio".into()],
            ..missing
        };
        assert_eq!(Some(false), cfg.take_found(old.clone(), false));
        assert_eq!(None, cfg.take_found(old, false));
        let expected = DeviceConfig {
            tuner_presets_lettered: Some(false),
            network_favorite_names: vec!["Radio".into()],
            ..before
        };
        assert_eq!(expected, cfg);
    }

    #[test]
    fn missing_sources_are_saved_only_when_set() {
        let d: DeviceConfig =
            serde_json::from_str(r#"{"id":"A","name":"C","address":"h"}"#).expect("json");
        assert_eq!(MissingSources::default(), d.missing);
        assert!(!serde_json::to_string(&d).expect("json").contains("missing"));
        let d: DeviceConfig = serde_json::from_str(
            r#"{"id":"A","name":"C","address":"h","missing":{"web_pages":["/ajax/info/get_config?type=2","/unknown"],"later":1}}"#,
        )
        .expect("json");
        assert!(d.missing.web_pages.contains(CHANNELS_PAGE));
        assert!(!d.missing.web_pages.contains(VIDEO_PAGE));
        // A value that does not load does not stop the receiver from loading.
        for bad in ["null", "true", r#"{"web_pages":"yes"}"#] {
            let text = format!(r#"{{"id":"A","name":"C","address":"h","missing":{bad}}}"#);
            let d: DeviceConfig = serde_json::from_str(&text).expect("json");
            assert_eq!(MissingSources::default(), d.missing, "{bad}");
        }
        let text = serde_json::to_string(&d).expect("json");
        assert!(
            text.contains(r#""web_pages":["/ajax/info/get_config?type=2"]"#),
            "{text}"
        );
    }

    #[test]
    fn missing_sources_add_up() {
        let video = MissingSources {
            web_pages: WebPages::of(VIDEO_PAGE),
            ..MissingSources::default()
        };
        let tone = MissingSources {
            tone_control: true,
            ..MissingSources::default()
        };
        let both = video | tone;
        assert!(both.web_pages.contains(VIDEO_PAGE) && both.tone_control);
        assert!(!both.appcommand0300 && !both.web_pages.contains(CHANNELS_PAGE));
        assert_eq!(video, video | MissingSources::default());
    }

    #[test]
    fn receiver_values_of_another_library_version_read_as_none() {
        let d: DeviceConfig =
            serde_json::from_str(r#"{"id":"A","name":"C","address":"h","info":{"host":"h"}}"#)
                .expect("json");
        assert_eq!(None, d.info());
    }

    #[test]
    fn old_python_config_gets_defaults() {
        let d: DeviceConfig =
            serde_json::from_str(r#"{"id":"A","name":"C","address":"h"}"#).expect("json");
        assert!(d.support_sound_mode && d.use_telnet && d.is_denon);
        assert!(!d.show_all_inputs && !d.has_dirac());
    }

    #[test]
    fn the_signal_time_has_a_default_and_a_lowest_value() {
        let secs = |value| {
            DeviceConfig {
                signal_poll_secs: value,
                ..device()
            }
            .signal_secs()
        };
        assert_eq!(DEFAULT_SIGNAL_SECS, secs(None));
        assert_eq!(0, secs(Some(0)));
        assert_eq!(MIN_SIGNAL_SECS, secs(Some(1)));
        assert_eq!(MIN_SIGNAL_SECS, secs(Some(2)));
        assert_eq!(MIN_SIGNAL_SECS, secs(Some(MIN_SIGNAL_SECS)));
        assert_eq!(60, secs(Some(60)));
        // 0 is written: it differs from the default.
        let text = serde_json::to_string(&DeviceConfig {
            signal_poll_secs: Some(0),
            ..device()
        })
        .expect("json");
        assert!(text.contains(r#""signal_poll_secs":0"#));
    }

    #[test]
    fn only_receivers_from_0301_have_the_signal_check() {
        let check = |version: Option<&str>| {
            DeviceConfig {
                comm_api_version: version.and_then(CommApiVersion::parse),
                ..device()
            }
            .has_signal_check()
        };
        assert!(check(None));
        assert!(check(Some("0301")));
        assert!(!check(Some("0300")));
        assert!(!read_with_version(device(), "0300").has_signal_check());
        assert!(read_with_version(device(), "0301").has_signal_check());
    }

    #[test]
    fn null_fields_get_the_defaults_like_in_the_python_integration() {
        let text = r#"{"id":"A","name":"C","address":"h","support_sound_mode":null,
            "show_all_inputs":null,"use_telnet":null,"update_audyssey":null,"zone2":null,
            "zone3":null,"volume_step":null,"timeout":null,"is_denon":null,
            "is_dirac_supported":null,"signal_poll_secs":null}"#;
        let d: DeviceConfig = serde_json::from_str(text).expect("json");
        assert!(d.support_sound_mode && d.use_telnet && d.is_denon);
        assert!(!d.show_all_inputs && d.signal_poll_secs.is_none());
        assert!(!d.has_dirac());
    }

    #[test]
    fn the_old_telnet_for_events_field_is_ignored() {
        let text = r#"{"id":"A","name":"C","address":"h","use_telnet":false,
            "use_telnet_for_events":true}"#;
        let d: DeviceConfig = serde_json::from_str(text).expect("json");
        assert!(!d.use_telnet);
    }

    #[test]
    fn unused_python_fields_of_any_type_are_ignored() {
        let text = r#"{"id":"A","name":"C","address":"h","update_audyssey":"x","zone2":"yes",
            "zone3":[1],"volume_step":"x","timeout":-1}"#;
        let d: DeviceConfig = serde_json::from_str(text).expect("json");
        let written: serde_json::Value = serde_json::to_value(&d).expect("json");
        assert!(
            UNUSED_PYTHON_FIELDS
                .iter()
                .all(|f| written.get(f).is_none())
        );
    }

    #[test]
    fn the_volume_step_is_half_or_one_db() {
        let step = |value: &str| {
            let text = format!(r#"{{"id":"A","name":"C","address":"h","volume_step":{value}}}"#);
            serde_json::from_str::<DeviceConfig>(&text)
                .expect("json")
                .volume_step
        };
        for value in ["1", "1.0", "1.5", "10"] {
            assert_eq!(VolumeStep::One, step(value), "{value}");
        }
        for value in ["0.5", "0.9", "0", "-1", "null", r#""1""#, "[1]", "true"] {
            assert_eq!(VolumeStep::Half, step(value), "{value}");
        }
        let missing: DeviceConfig =
            serde_json::from_str(r#"{"id":"A","name":"C","address":"h"}"#).expect("json");
        assert_eq!(VolumeStep::Half, missing.volume_step);
        assert_eq!(
            (1, 2),
            (
                VolumeStep::Half.receiver_steps(),
                VolumeStep::One.receiver_steps()
            )
        );
        // 0.5 dB is not written: the Python integration reads a missing value as 0.5.
        let written = |volume_step| {
            serde_json::to_value(DeviceConfig {
                volume_step,
                ..device()
            })
            .expect("json")
        };
        assert!(written(VolumeStep::Half).get("volume_step").is_none());
        assert_eq!(1.0, written(VolumeStep::One)["volume_step"]);
    }

    #[test]
    fn the_web_interface_port_is_stored_and_removed() {
        use denon_marantz::{Info, ReceiverType};
        let mut cfg = device();
        // Without receiver values nothing is stored.
        assert_eq!(
            PortChange::Unchanged,
            cfg.set_web_interface_port(Some(10443))
        );
        let info = Info::new("192.0.2.10".to_owned(), ReceiverType::AvrX2016, 8080);
        cfg.set_info(info.clone());
        assert_eq!(PortChange::Stored, cfg.set_web_interface_port(Some(10443)));
        assert_eq!(
            PortChange::Unchanged,
            cfg.set_web_interface_port(Some(10443))
        );
        assert_eq!(Some(10443), cfg.info().expect("info").web_interface_port);
        // Another port removes the missing pages of the old one.
        cfg.missing.web_pages = WebPages::of(VIDEO_PAGE);
        cfg.missing.web_pages_failed = WebPages::of(CHANNELS_PAGE);
        cfg.missing.tone_control = true;
        assert_eq!(
            PortChange::Replaced,
            cfg.set_web_interface_port(Some(11080))
        );
        assert!(cfg.missing.all_web_pages().is_empty() && cfg.missing.tone_control);
        let text = serde_json::to_string(&cfg).expect("json");
        let read: DeviceConfig = serde_json::from_str(&text).expect("json");
        assert_eq!(Some(11080), read.info().expect("info").web_interface_port);
        // Without a port the next connect looks for it. The missing pages stay.
        cfg.missing.web_pages = WebPages::of(VIDEO_PAGE);
        assert_eq!(PortChange::Stored, cfg.set_web_interface_port(None));
        assert!(cfg.missing.web_pages.contains(VIDEO_PAGE));
        assert_eq!(None, cfg.info().expect("info").web_interface_port);
        assert_eq!(PortChange::Unchanged, cfg.set_web_interface_port(None));
        // Receiver values keep the stored port, with or without one of their own.
        assert_eq!(PortChange::Stored, cfg.set_web_interface_port(Some(11080)));
        assert!(!cfg.info_differs(&info) && !cfg.take_info(&info).stored());
        let mut other_port = info.clone();
        other_port.web_interface_port = Some(10443);
        assert!(!cfg.info_differs(&other_port) && !cfg.take_info(&other_port).stored());
        let mut renamed = info.clone();
        renamed.friendly_name = "New".into();
        assert!(cfg.info_differs(&renamed) && cfg.take_info(&renamed).stored());
        let stored = cfg.info().expect("info");
        assert_eq!(
            ("New", Some(11080)),
            (stored.friendly_name.as_str(), stored.web_interface_port)
        );
    }

    #[test]
    fn missing_pages_change_the_entities_only_if_entities_need_them() {
        use denon_marantz::proto::SettingsGroup;
        use denon_marantz::{Info, ReceiverType};
        let info = Info::new("192.0.2.10".to_owned(), ReceiverType::AvrX2016, 8080);
        let mut cfg = DeviceConfig {
            use_telnet: false,
            ..device().with_info(info)
        };
        let mut found = cfg.clone();
        found.missing.web_pages = WebPages::of(SettingsGroup::Network.path());
        assert!(!found.missing.web_pages.is_empty());
        assert_eq!(Some(false), cfg.take_found(found.clone(), true));
        assert_eq!(found.missing, cfg.missing);
    }

    #[test]
    fn a_new_web_interface_port_is_saved_but_does_not_change_the_entities() {
        use denon_marantz::{Info, ReceiverType};
        let info = Info::new("192.0.2.10".to_owned(), ReceiverType::AvrX2016, 8080);
        let mut cfg = device().with_info(info);
        let mut found = cfg.clone();
        assert_eq!(
            PortChange::Stored,
            found.set_web_interface_port(Some(10443))
        );
        assert_eq!(Some(false), cfg.take_found(found.clone(), true));
        assert_eq!(Some(10443), cfg.info().expect("info").web_interface_port);
        let mut renamed = found.info().cloned().expect("info");
        renamed.friendly_name = "New".into();
        found.set_info(renamed);
        assert_eq!(Some(true), cfg.take_found(found.clone(), true));
        // A removed port is saved too.
        assert_eq!(PortChange::Stored, found.set_web_interface_port(None));
        assert_eq!(Some(false), cfg.take_found(found, true));
        assert_eq!(None, cfg.info().expect("info").web_interface_port);
    }

    #[test]
    fn the_host_and_the_absent_values_of_the_receiver_values_do_not_count() {
        use denon_marantz::{Info, ReceiverType};
        let probe = ProbeResult {
            absent: QuerySet::EMPTY.with(Query::VerticalStretch),
            ..ProbeResult::default()
        };
        let mut cfg = device().with_probe(Some(probe.clone()));
        let info = Info::new("192.0.2.10".to_owned(), ReceiverType::AvrX2016, 8080);
        assert!(cfg.info_differs(&info));
        assert!(cfg.take_info(&info).stored());
        let stored = cfg.info().expect("info");
        assert_eq!("", stored.host);
        assert_eq!(probe.absent, stored.absent);
        // The same values from another address, with and without the absent values of the probe.
        let mut again = Info::new("192.0.2.11".to_owned(), ReceiverType::AvrX2016, 8080);
        assert!(!cfg.info_differs(&again));
        assert!(!cfg.take_info(&again).stored());
        again.absent = probe.absent;
        assert!(!cfg.info_differs(&again));
        assert!(!cfg.take_info(&again).stored());
        assert_eq!("", cfg.info().expect("info").host);
        // The file gives the same stored values.
        let read: DeviceConfig =
            serde_json::from_str(&serde_json::to_string(&cfg).expect("json")).expect("json");
        assert_eq!(cfg.info(), read.info());
        let mut other = again;
        other.port = 80;
        assert!(cfg.info_differs(&other));
        assert!(cfg.take_info(&other).stored());
        // A higher reported quick select alone is stored on its own; a lower one changes nothing.
        let mut raised = other.clone();
        raised.reported_quick_selects = 6;
        assert_eq!(InfoTaken::QuickSelects, cfg.take_info(&raised));
        assert_eq!(InfoTaken::Same, cfg.take_info(&other));
        assert!(!cfg.info_differs(&other));
        assert_eq!(6, cfg.info().expect("info").reported_quick_selects);
        // Other absent values do not change that.
        let mut marked = raised;
        marked.reported_quick_selects = 7;
        marked.absent = QuerySet::EMPTY.with(Query::HdrFormat);
        assert_eq!(InfoTaken::QuickSelects, cfg.take_info(&marked));
    }

    #[test]
    fn settings_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "uc-intg-denonmarantz-test-settings-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let _ = fs::remove_file(dir.join(SETTINGS_FILE));
        // A missing file gives the defaults without an error.
        assert_eq!(
            DriverSettings::default(),
            load_settings(&dir).expect("missing")
        );

        let store = ConfigStore::new(&dir);
        let settings = DriverSettings { debug_log: true };
        store.save_settings(settings).expect("save");
        store.writer.flush();
        assert_eq!(settings, load_settings(&dir).expect("load"));

        // A broken file gives an error with the file name.
        fs::write(dir.join(SETTINGS_FILE), b"{").expect("write");
        let e = load_settings(&dir).expect_err("broken");
        assert_eq!(io::ErrorKind::InvalidData, e.kind());
        assert!(e.to_string().contains(SETTINGS_FILE), "{e}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_round_trip() {
        let dir =
            std::env::temp_dir().join(format!("uc-intg-denonmarantz-test-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("dir");
        let mut store = ConfigStore::new(&dir);
        assert_eq!(Vec::<DeviceConfig>::new(), store.load_devices());

        // A file left from a failed write must not keep its mode.
        fs::write(dir.join("config.json.tmp"), b"x").expect("tmp");
        let devices = vec![device()];
        store
            .save_devices(&[&devices[0]])
            .expect("save")
            .wait_blocking()
            .expect("written");
        assert_eq!(devices, store.load_devices());

        store.queue_devices(&[]).expect("queue");
        store.writer.flush();
        assert_eq!(Vec::<DeviceConfig>::new(), store.load_devices());
        store.queue_devices(&[&devices[0]]).expect("queue");
        store.writer.flush();
        assert_eq!(devices, store.load_devices());
        assert_eq!(3, store.device_writes());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join(CONFIG_FILE))
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(0o600, mode & 0o777);
        }

        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn backup_round_trip() {
        let devices = vec![device()];
        let text = backup_json(&[&devices[0]]).expect("backup");
        assert_eq!(Some(devices), parse_backup(&format!("  {text}\n")));
    }

    #[test]
    fn the_list_order_ignores_the_case_of_the_name() {
        let named = |name: &str, id: &str| DeviceConfig {
            name: name.into(),
            id: id.into(),
            ..device()
        };
        let mut devices = [
            named("living room", "B"),
            named("ärm", "A"),
            named("Kitchen", "A"),
            named("Living Room", "C"),
            named("living room", "A"),
            named("Äpple", "A"),
        ];
        devices.sort_unstable_by(DeviceConfig::cmp_list_order);
        let order: Vec<(&str, &str)> = devices.iter().map(|d| (d.name.as_str(), d.key())).collect();
        assert_eq!(
            vec![
                ("Kitchen", "A"),
                // The same name without case: the exact name, then the key.
                ("Living Room", "C"),
                ("living room", "A"),
                ("living room", "B"),
                ("Äpple", "A"),
                ("ärm", "A"),
            ],
            order
        );
    }

    #[test]
    fn invalid_backups_are_rejected() {
        let valid = backup_json(&[&device()]).expect("backup");
        assert_eq!(None, parse_backup(""));
        assert_eq!(None, parse_backup("{broken"));
        assert_eq!(None, parse_backup(&valid[..valid.len() - 2]));
        assert_eq!(
            None,
            parse_backup(&valid.replace("\"version\":1", "\"version\":2"))
        );
        assert_eq!(None, parse_backup(r#"{"version":1,"devices":[]}"#));

        // Two devices with the same key.
        let one = serde_json::to_string(&device()).expect("device");
        let twice = format!(r#"{{"version":1,"devices":[{one},{one}]}}"#);
        assert_eq!(None, parse_backup(&twice));

        // The form of an array is refused, with and without a control character.
        assert_eq!(None, parse_backup(&format!("[1,[{one}]]")));
        let hostile = r#"[1,[{"id":"a","name":"A\nB","address":"192.0.2.1"}]]"#;
        assert_eq!(None, parse_backup(hostile));
        let object = r#"{"version":1,"devices":[{"id":"a","name":"AB","address":"192.0.2.1"}]}"#;
        assert!(parse_backup(object).is_some());
    }

    /// The backup of `device()` with the JSON fields of `change` set.
    fn changed_backup(change: &serde_json::Value) -> String {
        let mut device = serde_json::to_value(device()).expect("device");
        for (field, value) in change.as_object().expect("object") {
            device[field] = value.clone();
        }
        serde_json::json!({ "version": BACKUP_VERSION, "devices": [device] }).to_string()
    }

    /// A bad field of the setup refuses a backup. A learned text with a character that breaks a
    /// log line is cleaned, as on the load of `config.json`.
    #[test]
    fn a_backup_with_a_bad_setup_field_is_rejected_and_learned_texts_are_cleaned() {
        use serde_json::json;
        let read = |change| parse_backup(&changed_backup(&change));
        // Other letters than ASCII and a text at the limit are valid.
        let name = "Wohnzimmer \u{e5}";
        assert_eq!(
            Some(name),
            read(json!({ "name": name }))
                .map(|d| d[0].name.clone())
                .as_deref()
        );
        let limit = "\u{e5}".repeat(MAX_TEXT_CHARS);
        assert!(read(json!({ "name": limit, "id": limit, "serial": limit })).is_some());
        assert!(read(json!({ "address": "a".repeat(MAX_ADDRESS_LEN) })).is_some());
        assert!(read(json!({ "address": "fe80::1%eth0", "host": "avr.local" })).is_some());

        let long = "x".repeat(MAX_TEXT_CHARS + 1);
        for change in [
            json!({ "id": "A\rB" }),
            json!({ "id": long }),
            json!({ "address": "192.0.2.1 x" }),
            json!({ "address": "192.0.2.1\n" }),
            json!({ "address": "a".repeat(MAX_ADDRESS_LEN + 1) }),
            json!({ "host": "avr local" }),
            json!({ "host": "a".repeat(MAX_ADDRESS_LEN + 1) }),
        ] {
            assert_eq!(None, read(change.clone()), "{change}");
        }

        let cleaned = |change: serde_json::Value| {
            let devices = read(change.clone()).unwrap_or_else(|| panic!("refused: {change}"));
            assert_eq!(Ok(()), devices[0].check(), "{change}");
            devices.into_iter().next().expect("one")
        };
        assert_eq!("AB", cleaned(json!({ "name": "A\nB" })).name);
        // A long name or serial number is cut.
        let cut = &long[..MAX_TEXT_CHARS];
        assert_eq!(cut, cleaned(json!({ "name": long })).name);
        assert_eq!(
            Some(cut),
            cleaned(json!({ "serial": long })).serial.as_deref()
        );
        assert_eq!("AB", cleaned(json!({ "name": "A\u{2028}B" })).name);
        assert_eq!(
            Some("AB"),
            cleaned(json!({ "serial": "A\u{7f}B" })).serial.as_deref()
        );
        let presets = cleaned(json!({ "tuner_preset_names": ["P1", "P\n2"] }));
        assert_eq!(vec!["P1", "P2"], presets.tuner_preset_names);
        let favorites = cleaned(json!({ "network_favorite_names": ["Radio\u{1b}"] }));
        assert_eq!(vec!["Radio"], favorites.network_favorite_names);
        // A text inside the receiver values, and a field that is not read.
        let mut info =
            denon_marantz::Info::new("192.0.2.10".to_owned(), ReceiverType::AvrX2016, 8080);
        info.friendly_name = "A\nB".into();
        let with_info = serde_json::to_value(device().with_info(info)).expect("json");
        let values = cleaned(json!({ "info": with_info["info"] }));
        assert_eq!("AB", values.info().expect("info").friendly_name);
        let mut probed = device();
        probed.add_probe(ProbeResult {
            firmware: FirmwareIds {
                description: Some("1.0\n2".into()),
                ..FirmwareIds::default()
            },
            ..ProbeResult::default()
        });
        let probe = serde_json::to_value(probed).expect("json")["probe"].clone();
        let probed = cleaned(json!({ "probe": probe }));
        let firmware = &probed.probe().expect("probe").firmware;
        assert_eq!(Some("1.02"), firmware.description.as_deref());
        cleaned(json!({ "other\n": 1 }));
    }

    /// A later receiver refuses the backup for a bad field of the setup, and its learned texts are
    /// cleaned.
    #[test]
    fn a_backup_is_rejected_for_a_setup_field_of_a_later_receiver() {
        use serde_json::json;
        // A valid first receiver, and a second one with the fields of `change`.
        let read = |change: serde_json::Value| {
            let first = serde_json::to_value(device()).expect("device");
            let mut second = first.clone();
            second["id"] = json!("OTHER0000002");
            for (field, value) in change.as_object().expect("object") {
                second[field] = value.clone();
            }
            let backup = json!({ "version": BACKUP_VERSION, "devices": [first, second] });
            parse_backup(&backup.to_string())
        };
        assert_eq!(Some(2), read(json!({})).map(|d| d.len()));
        assert_eq!(
            Some(2),
            read(json!({ "name": "Wohnzimmer \u{e5}" })).map(|d| d.len())
        );
        let long = "x".repeat(MAX_TEXT_CHARS + 1);
        for change in [json!({ "id": long }), json!({ "address": "192.0.2.1 x" })] {
            assert_eq!(None, read(change.clone()), "{change}");
        }
        // A long name is cut.
        let devices = read(json!({ "name": long })).expect("cut");
        assert_eq!(&long[..MAX_TEXT_CHARS], devices[1].name);
        // A learned text is cleaned.
        let devices = read(json!({ "name": "A\nB", "network_favorite_names": ["Radio\u{2028}"] }))
            .expect("cleaned");
        assert_eq!("AB", devices[1].name);
        assert_eq!(vec!["Radio"], devices[1].network_favorite_names);
    }

    #[test]
    fn the_load_skips_an_empty_id_and_an_id_that_is_there_twice() {
        let dir = std::env::temp_dir().join(format!(
            "uc-intg-denonmarantz-test-ids-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let device_with = |id: &str, name: &str| DeviceConfig {
            id: id.into(),
            name: name.into(),
            ..device()
        };
        let devices = [
            device_with("", "empty"),
            device_with("A", "first A"),
            device_with("B", "first B"),
            device_with("A", "second A"),
            device_with("", "empty too"),
            device_with("C", "first C"),
            device_with("B", "second B"),
        ];
        let text = serde_json::to_vec(&devices).expect("json");
        fs::write(dir.join(CONFIG_FILE), text).expect("write");
        let loaded = ConfigStore::new(&dir).load_devices();
        let names: Vec<&str> = loaded.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(vec!["first A", "first B", "first C"], names);
        // The file is not moved.
        assert!(dir.join(CONFIG_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_config_is_moved() {
        let dir = std::env::temp_dir().join(format!(
            "uc-intg-denonmarantz-test-bad-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("dir");
        fs::write(dir.join(CONFIG_FILE), b"{broken").expect("write");
        let store = ConfigStore::new(&dir);
        assert_eq!(Vec::<DeviceConfig>::new(), store.load_devices());
        assert!(!dir.join(CONFIG_FILE).exists());

        let bad: Vec<_> = fs::read_dir(&dir)
            .expect("read dir")
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.json.bad-")
            })
            .collect();
        assert_eq!(1, bad.len());
        assert_eq!(
            b"{broken".as_slice(),
            fs::read(bad[0].path()).expect("read")
        );

        fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// A new empty directory for a test of [`open_devices`].
    fn open_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "uc-intg-denonmarantz-test-open-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        dir
    }

    /// The names of the files in `dir` that start with `config.json.bad-`.
    fn bad_files(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .expect("read dir")
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.json.bad-")
            })
            .map(|e| e.path())
            .collect()
    }

    /// A receiver with an empty id is read: the driver skips it. The other receivers load and
    /// the file stays.
    #[tokio::test]
    async fn open_devices_reads_a_receiver_with_an_empty_id() {
        use ucr_integration::config::DeviceConfig as _;
        let dir = open_dir("empty-id");
        let devices = [
            DeviceConfig {
                id: String::new(),
                name: "empty".into(),
                ..device()
            },
            DeviceConfig {
                id: "A".into(),
                name: "first A".into(),
                ..device()
            },
            DeviceConfig {
                id: "A".into(),
                name: "second A".into(),
                ..device()
            },
        ];
        fs::write(
            dir.join(CONFIG_FILE),
            serde_json::to_vec(&devices).expect("json"),
        )
        .expect("write");
        let store = open_devices(&dir).await.expect("open");
        let names: Vec<String> = store.all().iter().map(|d| d.name().to_owned()).collect();
        assert_eq!(vec!["empty", "first A"], names);
        assert!(dir.join(CONFIG_FILE).exists());
        assert_eq!(Vec::<PathBuf>::new(), bad_files(&dir));
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// A file with a receiver that fails the check is moved aside, and the list starts empty. A
    /// missing file is an empty list and is not created.
    #[tokio::test]
    async fn open_devices_moves_a_bad_file_aside() {
        let dir = open_dir("bad");
        assert!(open_devices(&dir).await.expect("open").is_empty());
        assert!(!dir.join(CONFIG_FILE).exists());

        let mut device = serde_json::to_value(device()).expect("json");
        device["address"] = serde_json::json!("192.0.2.1 x");
        let text = serde_json::json!([device]).to_string();
        fs::write(dir.join(CONFIG_FILE), &text).expect("write");
        let store = open_devices(&dir).await.expect("open");
        assert!(store.is_empty());
        assert!(!dir.join(CONFIG_FILE).exists());
        let bad = bad_files(&dir);
        assert_eq!(1, bad.len());
        assert_eq!(text.as_bytes(), fs::read(&bad[0]).expect("read"));
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// The reader of `ConfigStore::load_devices` also moves a file with a receiver that fails the
    /// check aside.
    #[test]
    fn load_devices_moves_a_file_with_a_bad_address_aside() {
        let dir = open_dir("bad-old");
        let mut device = serde_json::to_value(device()).expect("json");
        device["address"] = serde_json::json!("192.0.2.1 x");
        let text = serde_json::json!([device]).to_string();
        fs::write(dir.join(CONFIG_FILE), &text).expect("write");
        assert_eq!(
            Vec::<DeviceConfig>::new(),
            ConfigStore::new(&dir).load_devices()
        );
        assert!(!dir.join(CONFIG_FILE).exists());
        let bad = bad_files(&dir);
        assert_eq!(1, bad.len());
        assert_eq!(text.as_bytes(), fs::read(&bad[0]).expect("read"));
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// A learned text with a control character does not refuse a file: both readers load the
    /// receiver with the text cleaned, and the file stays. A name and a serial number over the
    /// longest length are cut.
    #[tokio::test]
    async fn a_learned_text_with_a_control_character_is_cleaned_on_load() {
        let mut info =
            denon_marantz::Info::new("192.0.2.10".to_owned(), ReceiverType::AvrX2016, 8080);
        info.friendly_name = "Den\u{2028}AVR".into();
        let longest = "N".repeat(MAX_TEXT_CHARS);
        let written = DeviceConfig {
            name: format!("{longest}N\n"),
            serial: Some(format!("\u{1b}{longest}N")),
            tuner_preset_names: vec!["FM\u{1b} 1".into()],
            network_favorite_names: vec!["Radio\n".into()],
            ..device()
        }
        .with_info(info);
        let mut expected = written.clone();
        assert!(expected.clean_learned());
        assert_eq!(vec!["FM 1".to_owned()], expected.tuner_preset_names);
        assert_eq!(vec!["Radio".to_owned()], expected.network_favorite_names);
        assert_eq!("DenAVR", expected.info().expect("info").friendly_name);
        assert_eq!(
            (longest.as_str(), Some(longest.as_str())),
            (expected.name.as_str(), expected.serial.as_deref())
        );
        let dir = open_dir("cleaned");
        let text = serde_json::to_vec(&[&written]).expect("json");
        fs::write(dir.join(CONFIG_FILE), &text).expect("write");
        let store = open_devices(&dir).await.expect("open");
        assert_eq!(vec![expected.clone()], store.all());
        assert_eq!(vec![expected], ConfigStore::new(&dir).load_devices());
        assert!(dir.join(CONFIG_FILE).exists());
        assert_eq!(Vec::<PathBuf>::new(), bad_files(&dir));
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// The file of the Python integration and the shapes of the older driver versions load
    /// through [`open_devices`], and each receiver passes the check.
    #[tokio::test]
    async fn open_devices_reads_the_files_of_older_versions() {
        let dir = open_dir("shapes");
        let mut written = vec![device(), read_with_version(device(), "0301")];
        written[1].id = "SERIAL-2".into();
        let older = serde_json::to_string(&written).expect("json");
        for text in [PYTHON_CONFIG, older.as_str()] {
            fs::write(dir.join(CONFIG_FILE), text).expect("write");
            let store = open_devices(&dir).await.expect("open");
            let devices = store.all();
            let in_file = serde_json::from_str::<Vec<serde_json::Value>>(text).expect("list");
            assert_eq!(in_file.len(), devices.len(), "{text}");
            for cfg in &devices {
                assert_eq!(Ok(()), cfg.check(), "{text}");
            }
            assert_eq!(ConfigStore::new(&dir).load_devices(), devices, "{text}");
            assert!(bad_files(&dir).is_empty(), "{text}");
        }
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// The check refuses long texts, bad addresses and characters that break a log line, and
    /// allows an empty id.
    #[test]
    fn check_refuses_long_texts_addresses_and_line_breaks() {
        assert_eq!(Ok(()), device().check());
        let empty_id = DeviceConfig {
            id: String::new(),
            ..device()
        };
        assert_eq!(Ok(()), empty_id.check());
        let long = "x".repeat(MAX_TEXT_CHARS + 1);
        let refused = [
            DeviceConfig {
                name: long.clone(),
                ..device()
            },
            DeviceConfig {
                id: long.clone(),
                ..device()
            },
            DeviceConfig {
                serial: Some(long),
                ..device()
            },
            DeviceConfig {
                address: "192.0.2.1 x".into(),
                ..device()
            },
            DeviceConfig {
                host: Some("avr local".into()),
                ..device()
            },
            DeviceConfig {
                mac: Some("A\nB".into()),
                ..device()
            },
            DeviceConfig {
                tuner_preset_names: vec!["P\u{2028}1".into()],
                ..device()
            },
        ];
        for cfg in refused {
            assert!(cfg.check().is_err(), "{cfg:?}");
            // The reader never gives it: it refuses it, cleans a learned text, or drops a MAC
            // address that is not one.
            let json = serde_json::to_string(&cfg).expect("json");
            let read = serde_json::from_str::<DeviceConfig>(&json);
            assert!(!read.is_ok_and(|read| read == cfg), "{json}");
        }
        // A text of the receiver values with a line break.
        let mut info =
            denon_marantz::Info::new("192.0.2.10".to_owned(), ReceiverType::AvrX2016, 8080);
        info.friendly_name = "A\nB".into();
        let cfg = device().with_info(info);
        assert!(cfg.check().is_err());
    }

    /// A receiver matches its id, its serial number and its MAC address.
    #[test]
    fn a_receiver_matches_its_ids() {
        use ucr_integration::config::DeviceConfig as _;
        let cfg = DeviceConfig {
            id: "0005CD000001".into(),
            id_kind: IdKind::Mac,
            serial: Some("SERIAL-9".into()),
            ..device()
        };
        for id in ["0005CD000001", "SERIAL-9"] {
            assert!(cfg.matches(id), "{id}");
        }
        assert!(!cfg.matches("SERIAL-1") && !cfg.matches(""));
        let by_serial = DeviceConfig {
            mac: Some("0005CD000002".into()),
            ..device()
        };
        for id in ["SERIAL-1", "0005CD000002"] {
            assert!(by_serial.matches(id), "{id}");
        }
        assert!(!by_serial.matches("0005CD000001"));
        assert_eq!("SERIAL-1", by_serial.id());
        assert_eq!("Living Room", by_serial.name());
    }

    /// Receiver values with the friendly name `name` and `reported` quick selects.
    fn info_named(name: &str, reported: u8) -> denon_marantz::Info {
        let mut info =
            denon_marantz::Info::new("192.0.2.10".to_owned(), ReceiverType::AvrX2016, 8080);
        info.friendly_name = name.into();
        info.reported_quick_selects = reported;
        info
    }

    /// A probe result with the number `number` and the absent values `absent`.
    fn probe_of(number: u64, absent: &[Query]) -> ProbeResult {
        let mut probe = ProbeResult {
            number,
            ..ProbeResult::default()
        };
        for query in absent {
            probe.absent.insert(*query);
        }
        probe
    }

    /// After the configure page, the merge takes what the page changed and keeps what the
    /// driver stored meanwhile: a learned address, the names of the presets, an id and new
    /// receiver values.
    #[test]
    fn merge_after_the_configure_page() {
        let before = DeviceConfig {
            host: Some("avr.local".into()),
            ..device()
        }
        .with_info(info_named("Old", 0))
        .with_probe(Some(probe_of(3, &[])));
        let mut stored = before.clone();
        stored.set_address("192.0.2.98".into());
        stored.tuner_preset_names = vec!["FM 1".into()];
        stored.mac = Some("0005CD000009".into());
        stored.receiver_type = Some(ReceiverGeneration::AvrX);
        stored.update_method = Some(HttpReadMethod::StatusPages);
        stored.comm_api_version = CommApiVersion::parse("0301");
        stored.has_tuner = Some(true);
        stored.missing.web_pages = WebPages::of(VIDEO_PAGE);
        assert!(stored.take_info(&info_named("New", 6)).stored());
        let options = |cfg: DeviceConfig| DeviceConfig {
            show_all_inputs: false,
            use_telnet: true,
            is_denon: true,
            is_dirac_supported: Some(false),
            tuner: Some(true),
            signal_poll_secs: Some(0),
            volume_step: VolumeStep::One,
            ..cfg
        };
        // The page changes the options and probes again: other absent values and more quick
        // selects, which are no change of the receiver values by the page.
        let mut edited = options(before.clone());
        edited.add_probe(ProbeResult {
            quick_selects: Some(8),
            ..probe_of(0, &[Query::HdrFormat])
        });
        // The receiver values of `stored` with the newer probe of the page.
        let expected = options(stored.clone()).with_probe(edited.probe().cloned());
        assert_eq!(Some(4), expected.probe().map(|p| p.number));
        assert!(expected.absent().contains(Query::HdrFormat));
        assert_eq!(
            Some(("New", 8)),
            expected
                .info()
                .map(|i| (i.friendly_name.as_str(), i.reported_quick_selects))
        );
        let merged = merge(Some(&before), &stored, edited.clone());
        assert_eq!(expected, merged);
        assert_eq!(
            ("192.0.2.98", Some("avr.local")),
            (merged.address.as_str(), merged.host.as_deref())
        );
        // A newer probe of the driver wins over the one of the page.
        let probed = stored.clone().with_probe(Some(probe_of(7, &[])));
        let merged = merge(Some(&before), &probed, edited.clone());
        assert_eq!(Some(7), merged.probe().map(|p| p.number));
        assert!(!merged.absent().contains(Query::HdrFormat));
        // The merged receiver loads again as it is.
        let json = serde_json::to_string(&merged).expect("json");
        assert_eq!(
            merged,
            serde_json::from_str::<DeviceConfig>(&json).expect("read")
        );
        // The page changed the address, the driver did not: the address of the page.
        let mut moved = edited.clone();
        moved.apply_address(AddressField::Entered {
            address: "192.0.2.31".into(),
            host: None,
        });
        let merged = merge(Some(&before), &before, moved.clone());
        assert_eq!(("192.0.2.31", None), (merged.address.as_str(), merged.host));
        // Both changed it: the address of the page, with its host name, also when only the
        // driver changed the host name.
        let merged = merge(Some(&before), &stored, moved);
        assert_eq!(("192.0.2.31", None), (merged.address.as_str(), merged.host));
        assert_eq!(vec!["FM 1".to_owned()], merged.tuner_preset_names);
        let mut renamed = stored.clone();
        renamed.host = Some("den.local".into());
        let mut moved = edited.clone();
        moved.apply_address(AddressField::Entered {
            address: "192.0.2.31".into(),
            host: Some("avr.local".into()),
        });
        let merged = merge(Some(&before), &renamed, moved);
        assert_eq!(
            ("192.0.2.31", Some("avr.local")),
            (merged.address.as_str(), merged.host.as_deref())
        );
        // An empty field ends the host name and keeps the learned address.
        let mut emptied = edited;
        emptied.apply_address(AddressField::Empty);
        let merged = merge(Some(&before), &stored, emptied);
        assert_eq!(("192.0.2.98", None), (merged.address.as_str(), merged.host));
    }

    /// After a pairing of a configured receiver, the merge takes what the pairing read and
    /// keeps what the driver stored meanwhile: the names of the presets and the favorites, a
    /// newer probe and a higher reported quick select.
    #[test]
    fn merge_after_a_pairing() {
        let before = DeviceConfig {
            host: Some("avr.local".into()),
            mac: Some("0005CD000009".into()),
            ..device()
        }
        .with_info(info_named("Old", 0))
        .with_probe(Some(probe_of(3, &[])));
        let mut stored = DeviceConfig {
            tuner_presets_lettered: Some(true),
            tuner_preset_names: vec!["FM 1".into()],
            network_favorite_names: vec!["Radio".into()],
            ..before.clone()
        }
        .with_probe(Some(probe_of(5, &[Query::HdrFormat])));
        assert!(stored.raise_reported_quick_selects(8));
        // The pairing read the receiver again, but not its MAC address.
        let edited = DeviceConfig {
            name: "Den".into(),
            address: "192.0.2.40".into(),
            host: None,
            mac: None,
            serial: Some("SERIAL-1".into()),
            support_sound_mode: false,
            receiver_type: Some(ReceiverGeneration::AvrX2016),
            update_method: Some(HttpReadMethod::AppCommand),
            has_tuner: Some(true),
            ..before.clone()
        }
        .with_info(info_named("New", 2))
        .with_probe(Some(probe_of(4, &[])));
        let merged = merge(Some(&before), &stored, edited.clone());
        let mut expected = DeviceConfig {
            tuner_presets_lettered: Some(true),
            tuner_preset_names: vec!["FM 1".into()],
            network_favorite_names: vec!["Radio".into()],
            mac: Some("0005CD000009".into()),
            ..edited
        }
        .with_probe(Some(probe_of(5, &[Query::HdrFormat])));
        assert!(expected.raise_reported_quick_selects(8));
        assert_eq!(expected, merged);
        assert_eq!(Some("New"), merged.info().map(|i| i.friendly_name.as_str()));
        // The pairing read the same receiver values with more quick selects: the values of
        // `stored` with the higher number of the pairing.
        let edited = before.clone().with_info(info_named("Old", 9));
        let merged = merge(Some(&before), &stored, edited);
        assert_eq!(
            Some(("Old", 9)),
            merged
                .info()
                .map(|i| (i.friendly_name.as_str(), i.reported_quick_selects))
        );
    }

    /// Without the receiver as it was stored before, the merge takes the receiver of the setup,
    /// with the newer probe, the higher reported quick select and the ids of the stored one.
    #[test]
    fn merge_without_before_takes_the_setup_receiver() {
        let mut stored = DeviceConfig {
            mac: Some("0005CD000009".into()),
            tuner_preset_names: vec!["FM 1".into()],
            ..device()
        }
        .with_info(info_named("Old", 0))
        .with_probe(Some(probe_of(5, &[Query::HdrFormat])));
        assert!(stored.raise_reported_quick_selects(8));
        let edited = DeviceConfig {
            name: "Den".into(),
            address: "192.0.2.40".into(),
            ..device()
        }
        .with_info(info_named("New", 2))
        .with_probe(Some(probe_of(4, &[])));
        let mut expected = DeviceConfig {
            mac: Some("0005CD000009".into()),
            ..edited.clone()
        }
        .with_probe(Some(probe_of(5, &[Query::HdrFormat])));
        assert!(expected.raise_reported_quick_selects(8));
        assert_eq!(expected, merge(None, &stored, edited.clone()));
        // A newer probe of the setup stays.
        let newer = edited.with_probe(Some(probe_of(6, &[])));
        let merged = merge(None, &stored, newer);
        assert_eq!(Some(6), merged.probe().map(|p| p.number));
        assert_eq!(Vec::<String>::new(), merged.tuner_preset_names);
    }

    /// A merge takes the id and its kind of the edited receiver, and keeps the serial number and
    /// the MAC address of both: the old id, one that the driver learned while the page was
    /// shown, and one that a pairing could not read.
    #[test]
    fn merge_keeps_the_ids_of_both() {
        let stored = device();
        let renamed = DeviceConfig {
            id: "0005CD000003".into(),
            id_kind: IdKind::Mac,
            ..stored.clone()
        };
        let merged = merge(Some(&stored), &stored, renamed);
        // The serial number that was the id stays.
        assert_eq!(Some("SERIAL-1"), merged.serial());
        assert_eq!(
            ("0005CD000003", IdKind::Mac),
            (merged.id.as_str(), merged.id_kind)
        );
        // The MAC address that was the id stays.
        let by_serial = DeviceConfig {
            id: "SERIAL-3".into(),
            id_kind: IdKind::Serial,
            ..merged.clone()
        };
        let merged = merge(Some(&merged), &merged, by_serial);
        assert_eq!(Some("0005CD000003"), merged.mac());
        assert_eq!(
            ("SERIAL-3", IdKind::Serial),
            (merged.id.as_str(), merged.id_kind)
        );
        // A new id of the same kind: the serial number of the edited receiver is kept.
        let by_mac = DeviceConfig {
            id: "0005CD000004".into(),
            id_kind: IdKind::Mac,
            serial: None,
            ..device()
        };
        let edited = DeviceConfig {
            id: "0005CD000005".into(),
            serial: Some("SERIAL-5".into()),
            ..by_mac.clone()
        };
        let merged = merge(Some(&by_mac), &by_mac, edited);
        assert_eq!(Some("SERIAL-5"), merged.serial.as_deref());
        assert_eq!(Some("0005CD000004"), merged.mac.as_deref());
        // The driver learned a MAC address while the page was shown.
        let before = device();
        let learned = DeviceConfig {
            mac: Some("0005CD000006".into()),
            ..before.clone()
        };
        assert_eq!(learned, merge(Some(&before), &learned, before.clone()));
        // A pairing that could not read the MAC address keeps the stored one.
        assert_eq!(learned, merge(Some(&learned), &learned, before.clone()));
        // A pairing that read a new MAC address takes it over the learned one.
        let paired = DeviceConfig {
            mac: Some("0005CD000007".into()),
            ..before.clone()
        };
        assert_eq!(paired, merge(Some(&before), &learned, paired.clone()));
        // Also for a receiver that was stored only after the setup took its copy.
        assert_eq!(paired.mac, merge(None, &learned, paired.clone()).mac);
        // The driver dropped the MAC address that the setup did not change: the one of the
        // setup stays.
        assert_eq!(learned, merge(Some(&learned), &before, learned.clone()));
        // Without `before`, the ids of both.
        let with_serial = DeviceConfig {
            serial: Some("SERIAL-1".into()),
            ..before
        };
        let merged = merge(None, &learned, with_serial);
        assert_eq!(
            (Some("SERIAL-1"), Some("0005CD000006")),
            (merged.serial.as_deref(), merged.mac.as_deref())
        );
    }

    /// The receiver that the merge tests start from: all ids, a host name, receiver values and
    /// a probe.
    fn merge_base() -> DeviceConfig {
        DeviceConfig {
            serial: Some("SERIAL-1".into()),
            mac: Some("0005CD000001".into()),
            host: Some("avr.local".into()),
            ..device()
        }
        .with_info(info_named("Old", 2))
        .with_probe(Some(probe_of(3, &[])))
    }

    /// `cfg` with another value in every field, the id and its kind included.
    fn every_field_changed(cfg: &DeviceConfig) -> DeviceConfig {
        // No `..`: a new field needs a value here.
        let DeviceConfig {
            id,
            id_kind,
            serial,
            mac,
            name,
            address,
            host,
            support_sound_mode,
            show_all_inputs,
            use_telnet,
            is_denon,
            is_dirac_supported,
            signal_poll_secs,
            volume_step,
            receiver_type,
            update_method,
            comm_api_version,
            has_tuner,
            tuner,
            tuner_presets_lettered,
            tuner_preset_names,
            network_favorite_names,
            values,
            missing,
        } = cfg;
        let flip = |flag: &Option<bool>| Some(!flag.unwrap_or(false));
        let probe = values.probe.as_ref().map_or(0, |p| p.number);
        let reported = values.info.as_ref().map_or(0, |i| i.reported_quick_selects);
        let changed = DeviceConfig {
            id: "0005CD0000AA".into(),
            id_kind: IdKind::Mac,
            serial: Some("SERIAL-AA".into()),
            mac: Some("0005CD0000AA".into()),
            name: format!("{name} 2"),
            address: "192.0.2.77".into(),
            host: Some("den.local".into()),
            support_sound_mode: !support_sound_mode,
            show_all_inputs: !show_all_inputs,
            use_telnet: !use_telnet,
            is_denon: !is_denon,
            is_dirac_supported: flip(is_dirac_supported),
            signal_poll_secs: Some(signal_poll_secs.map_or(1, |secs| secs + 1)),
            volume_step: match volume_step {
                VolumeStep::Half => VolumeStep::One,
                VolumeStep::One => VolumeStep::Half,
            },
            receiver_type: Some(ReceiverGeneration::Avr),
            update_method: Some(HttpReadMethod::StatusPages),
            comm_api_version: CommApiVersion::parse("0220"),
            has_tuner: flip(has_tuner),
            tuner: flip(tuner),
            tuner_presets_lettered: flip(tuner_presets_lettered),
            tuner_preset_names: [tuner_preset_names.as_slice(), &["FM 9".into()]].concat(),
            network_favorite_names: [network_favorite_names.as_slice(), &["Radio".into()]]
                .concat(),
            values: ReceiverValues::default(),
            missing: MissingSources {
                tone_control: !missing.tone_control,
                ..*missing
            },
        }
        .with_probe(Some(probe_of(probe + 1, &[Query::HdrFormat])))
        .with_info(info_named("Changed", reported + 1));
        // The fixed values must differ from the ones of `cfg`.
        assert_ne!(id, &changed.id);
        assert_ne!(id_kind, &changed.id_kind);
        assert_ne!(serial, &changed.serial);
        assert_ne!(mac, &changed.mac);
        assert_ne!(address, &changed.address);
        assert_ne!(host, &changed.host);
        assert_ne!(receiver_type, &changed.receiver_type);
        assert_ne!(update_method, &changed.update_method);
        assert_ne!(comm_api_version, &changed.comm_api_version);
        assert_ne!(values, &changed.values);
        changed
    }

    /// The driver changed every field while the page was shown, the page changed none: the
    /// merge keeps every value of the driver, with the id and its kind of the page.
    #[test]
    fn merge_keeps_every_field_that_the_driver_changed() {
        let before = merge_base();
        let stored = every_field_changed(&before);
        let expected = DeviceConfig {
            id: before.id.clone(),
            id_kind: before.id_kind,
            ..stored.clone()
        };
        assert_eq!(expected, merge(Some(&before), &stored, before.clone()));
    }

    /// The page changed every field, the driver changed none: the merge takes every value of
    /// the page.
    #[test]
    fn merge_takes_every_field_that_the_setup_changed() {
        let before = merge_base();
        let edited = every_field_changed(&before);
        assert_eq!(edited, merge(Some(&before), &before, edited.clone()));
    }

    /// Receiver values that only one side has: the ones of the side that changed them. When both
    /// sides changed them: the ones of the setup.
    #[test]
    fn merge_takes_the_receiver_values_of_the_side_that_set_them() {
        let before = device();
        let read = device().with_info(info_named("New", 2));
        // The driver read the receiver, the page did not.
        let merged = merge(Some(&before), &read, before.clone());
        assert_eq!(read.info(), merged.info());
        // The page read the receiver, the driver did not.
        let merged = merge(Some(&before), &before, read.clone());
        assert_eq!(read.info(), merged.info());
        // Both read other values.
        let before = device().with_info(info_named("Old", 0));
        let driver = device().with_info(info_named("Driver", 0));
        let page = device().with_info(info_named("Page", 0));
        let merged = merge(Some(&before), &driver, page.clone());
        assert_eq!(page.info(), merged.info());
    }

    /// The serial number rule: a clean text is borrowed, a text with a character that breaks a
    /// log line is copied, an owned text that does not change is kept, and a blank one is none.
    #[test]
    fn cleaned_serial_allocates_only_for_a_change() {
        assert!(matches!(cleaned_serial("S1"), Some(Cow::Borrowed("S1"))));
        assert!(matches!(cleaned_serial(" S1 "), Some(Cow::Borrowed("S1"))));
        assert!(matches!(cleaned_serial("S\n1"), Some(Cow::Owned(s)) if s == "S1"));
        assert_eq!(None, cleaned_serial(" \u{1b} "));
        let text = String::from("S1");
        let at = text.as_ptr();
        let kept = clean_serial(text).expect("kept");
        assert_eq!(at, kept.as_ptr());
        assert_eq!(Some("S1".to_owned()), clean_serial("S\r1".to_owned()));
        assert_eq!(None, clean_serial("\u{1b}".to_owned()));
        // An id of the kind of a serial number with nothing left becomes empty; a MAC address
        // stays.
        let mut serial = DeviceConfig {
            id: "\u{1b}".into(),
            id_kind: IdKind::Serial,
            ..device()
        };
        serial.clean_serial_id();
        assert_eq!("", serial.id);
        let mut mac = DeviceConfig {
            id: "\u{1b}".into(),
            id_kind: IdKind::Mac,
            ..device()
        };
        mac.clean_serial_id();
        assert_eq!("\u{1b}", mac.id);
    }

    /// A receiver with an empty id matches nothing, also by its MAC address, and is no receiver
    /// that a search finds. A serial number is compared in its cleaned form.
    #[test]
    fn a_receiver_with_an_empty_id_matches_nothing() {
        use ucr_integration::config::DeviceConfig as _;
        let cfg = DeviceConfig {
            id: "0005CD000001".into(),
            id_kind: IdKind::Serial,
            mac: Some("0005CD000002".into()),
            ..device()
        };
        assert!(cfg.matches("0005CD000002"));
        let both = ReceiverIds {
            serial_number: Some("0005CD000001"),
            mac_address: Some("0005CD000002"),
        };
        assert_eq!(Some(true), cfg.same_receiver(both));
        let empty = DeviceConfig {
            id: String::new(),
            serial: Some("0005CD000001".into()),
            ..cfg
        };
        assert!(!empty.matches("0005CD000002"));
        assert_eq!(None, empty.same_receiver(both));
        assert!(!empty.matches(""));
        // A serial number as the id with white space around it, as in a file written by hand.
        let padded = DeviceConfig {
            id: " S1 ".into(),
            id_kind: IdKind::Serial,
            mac: None,
            ..device()
        };
        assert!(padded.matches("S1"));
    }

    /// Each field of a receiver goes through the writer and the reader: a field that
    /// `StoredDevice` does not read would come back as its default. The list of fields has no
    /// `..`, so a new field must be added here.
    #[test]
    fn every_field_survives_a_round_trip() {
        let mut info =
            denon_marantz::Info::new("192.0.2.10".to_owned(), ReceiverType::AvrX2016, 8080);
        info.friendly_name = "Den".into();
        let values = ReceiverValues::default();
        let all = DeviceConfig {
            id: "0005CD000001".into(),
            id_kind: IdKind::Mac,
            serial: Some("SERIAL-1".into()),
            mac: Some("0005CD000002".into()),
            name: "Den".into(),
            address: "192.0.2.10".into(),
            host: Some("den.local".into()),
            support_sound_mode: false,
            show_all_inputs: true,
            use_telnet: false,
            is_denon: false,
            is_dirac_supported: Some(true),
            signal_poll_secs: Some(30),
            volume_step: VolumeStep::One,
            receiver_type: Some(ReceiverGeneration::AvrX),
            update_method: Some(HttpReadMethod::StatusPages),
            comm_api_version: CommApiVersion::parse("0301"),
            has_tuner: Some(false),
            tuner: Some(true),
            tuner_presets_lettered: Some(true),
            tuner_preset_names: vec!["FM 1".into()],
            network_favorite_names: vec!["Radio".into()],
            values,
            missing: MissingSources {
                web_pages: WebPages::of(VIDEO_PAGE),
                ..MissingSources::default()
            },
        }
        .with_info(info)
        .with_probe(Some(ProbeResult {
            number: 2,
            complete: true,
            ..ProbeResult::default()
        }));
        assert!(all.info().is_some() && all.comm_api_version.is_some());
        let json = serde_json::to_string(&all).expect("json");
        let read: DeviceConfig = serde_json::from_str(&json).expect("read");
        assert_eq!(all, read);
    }

    /// The learned texts are cleaned so that the receiver passes the check: the characters that
    /// break a log line go, and the name and the serial number are cut on a character boundary.
    #[test]
    fn clean_learned_makes_the_learned_texts_pass_the_check() {
        let mut clean = device();
        assert!(!clean.clean_learned());
        assert_eq!(device(), clean);

        let mut info =
            denon_marantz::Info::new("192.0.2.10".to_owned(), ReceiverType::AvrX2016, 8080);
        info.friendly_name = "Den\u{2028}AVR".into();
        let mut cfg = DeviceConfig {
            name: format!("A\nB{}", "\u{e5}".repeat(MAX_TEXT_CHARS)),
            serial: Some(format!("S\r{}", "1".repeat(MAX_TEXT_CHARS))),
            tuner_preset_names: vec!["FM\u{1b} 1".into()],
            network_favorite_names: vec!["Radio\n".into()],
            ..device()
        }
        .with_info(info)
        .with_probe(Some(ProbeResult {
            number: 2,
            firmware: FirmwareIds {
                heos: None,
                description: Some("1.0\n2".into()),
            },
            ..ProbeResult::default()
        }));
        assert!(cfg.check().is_err());
        assert!(cfg.clean_learned());
        assert_eq!(Ok(()), cfg.check());
        let name = format!("AB{}", "\u{e5}".repeat(MAX_TEXT_CHARS - 2));
        assert_eq!(name, cfg.name);
        assert_eq!(
            Some(format!("S{}", "1".repeat(MAX_TEXT_CHARS - 1))),
            cfg.serial
        );
        assert_eq!(vec!["FM 1".to_owned()], cfg.tuner_preset_names);
        assert_eq!(vec!["Radio".to_owned()], cfg.network_favorite_names);
        assert_eq!("DenAVR", cfg.info().expect("info").friendly_name);
        let probe = cfg.probe().expect("probe");
        assert_eq!(Some("1.02"), probe.firmware.description.as_deref());
        assert_eq!(2, probe.number);
        assert!(!cfg.clean_learned());

        // A serial number with only such characters is none, as the reader takes it.
        let mut blank = DeviceConfig {
            serial: Some("\u{1b}".into()),
            ..device()
        };
        assert!(blank.clean_learned());
        assert_eq!(None, blank.serial);
        // Also a blank one that the clean does not change.
        let mut spaces = DeviceConfig {
            serial: Some("  ".into()),
            ..device()
        };
        assert!(spaces.clean_learned());
        assert_eq!(None, spaces.serial);
        let json = serde_json::to_string(&blank).expect("json");
        assert_eq!(blank, serde_json::from_str(&json).expect("read"));
    }

    /// A read error other than a missing file also moves the file, here a directory.
    #[test]
    fn unreadable_config_is_moved() {
        let dir = std::env::temp_dir().join(format!(
            "uc-intg-denonmarantz-test-unreadable-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(CONFIG_FILE)).expect("dir");
        let store = ConfigStore::new(&dir);
        assert_eq!(Vec::<DeviceConfig>::new(), store.load_devices());
        assert!(!dir.join(CONFIG_FILE).exists());

        let bad: Vec<_> = fs::read_dir(&dir)
            .expect("read dir")
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.json.bad-")
            })
            .collect();
        assert_eq!(1, bad.len());
        assert!(bad[0].path().is_dir());

        fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// A parse error of the configuration does not quote the values of the file.
    #[test]
    fn config_error_text_has_no_values() {
        let dir = std::env::temp_dir().join(format!(
            "uc-intg-denonmarantz-test-quoted-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        let path = dir.join(CONFIG_FILE);
        let text = br#"[{"id":"x","name":"x","address":"x","use_telnet":"secret-marker"}]"#;
        fs::write(&path, text).expect("write");

        let e = read_json::<Vec<DeviceConfig>>(&path).expect_err("wrong type");
        assert!(e.to_string().contains("secret-marker"), "serde quotes it");
        let msg = read_error_text(&path, &e);
        assert!(!msg.contains("secret-marker"), "{msg}");
        assert!(msg.contains(CONFIG_FILE) && msg.contains("line 1"), "{msg}");

        let store = ConfigStore::new(&dir);
        assert_eq!(Vec::<DeviceConfig>::new(), store.load_devices());
        assert!(!path.exists());

        fs::remove_dir_all(&dir).expect("cleanup");
    }

    fn probe_result() -> impl Strategy<Value = ProbeResult> {
        (any::<u64>(), any::<bool>(), any::<Option<u8>>()).prop_map(
            |(number, complete, quick_selects)| ProbeResult {
                number,
                complete,
                quick_selects,
                ..ProbeResult::default()
            },
        )
    }

    /// A valid device configuration with the id `id`.
    fn device_config(id: String) -> impl Strategy<Value = DeviceConfig> {
        use proptest::option::of;
        use proptest::sample::select;
        // No character that breaks a log line: the reader refuses one in the id and removes it
        // from the other texts, so a round trip would change the receiver.
        let text = || "[^\\p{C}\\u{2028}\\u{2029}]{0,20}";
        // An address has no white space.
        let address = || "[^\\p{C}\\p{White_Space}]{0,20}";
        let ids = (
            select(&[IdKind::Serial, IdKind::Mac][..]),
            // A serial number as the reader stores it, see `cleaned_serial`.
            of(text()).prop_map(|s| s.as_deref().and_then(cleaned_serial).map(Cow::into_owned)),
            of("[0-9A-F]{12}"),
            text(),
            address(),
            of(address()),
        );
        let flags = proptest::array::uniform4(any::<bool>());
        let numbers = (
            of(any::<bool>()),
            of(any::<u16>()),
            select(&[VolumeStep::Half, VolumeStep::One][..]),
        );
        let kind = (
            of(select(
                &[
                    ReceiverGeneration::Avr,
                    ReceiverGeneration::AvrX,
                    ReceiverGeneration::AvrX2016,
                ][..],
            )),
            of(select(
                &[HttpReadMethod::AppCommand, HttpReadMethod::StatusPages][..],
            )),
            of((0..=9999u16).prop_map(CommApiVersion)),
            of(any::<bool>()),
            of(any::<bool>()),
            of(any::<bool>()),
        );
        let lists = (
            proptest::collection::vec(text(), 0..4),
            proptest::collection::vec(text(), 0..4),
            of(probe_result()),
        );
        (ids, flags, numbers, kind, lists).prop_map(
            move |(
                (id_kind, serial, mac, name, address, host),
                [support_sound_mode, show_all_inputs, use_telnet, is_denon],
                (is_dirac_supported, signal_poll_secs, volume_step),
                (
                    receiver_type,
                    update_method,
                    comm_api_version,
                    has_tuner,
                    tuner,
                    tuner_presets_lettered,
                ),
                (tuner_preset_names, network_favorite_names, probe),
            )| DeviceConfig {
                id: id.clone(),
                id_kind,
                serial,
                mac,
                name,
                address,
                host,
                support_sound_mode,
                show_all_inputs,
                use_telnet,
                is_denon,
                is_dirac_supported,
                signal_poll_secs,
                volume_step,
                receiver_type,
                update_method,
                comm_api_version,
                has_tuner,
                tuner_presets_lettered,
                tuner,
                tuner_preset_names,
                network_favorite_names,
                values: ReceiverValues { info: None, probe },
                missing: MissingSources::default(),
            },
        )
    }

    /// The fields that `a_backup_with_one_hostile_text_is_refused_by_the_rule` changes. `info`
    /// gets a `friendly_name`, `unknown` is a field with the text in its name.
    const HOSTILE_FIELDS: &[&str] = &[
        "name",
        "id",
        "serial",
        "address",
        "host",
        "tuner_preset_names",
        "network_favorite_names",
        "info",
        "unknown",
    ];

    /// A text that a backup must not have in some or all fields, or a valid text.
    fn hostile_text() -> impl Strategy<Value = String> {
        let breaks = proptest::sample::select(
            &[
                '\n', '\r', '\0', '\u{1b}', '\u{7f}', '\u{85}', '\u{2028}', '\u{2029}',
            ][..],
        );
        prop_oneof![
            ("[a-z]{0,5}", breaks, "[a-z]{0,5}").prop_map(|(a, c, b)| format!("{a}{c}{b}")),
            // At the limits and over them.
            (MAX_TEXT_CHARS..=MAX_TEXT_CHARS + 1).prop_map(|n| "\u{e5}".repeat(n)),
            // At the limit with a character that the clean removes.
            Just(format!("{}\n", "\u{e5}".repeat(MAX_TEXT_CHARS))),
            // White space at the place of the cut.
            Just(format!("{} x", "a".repeat(MAX_TEXT_CHARS - 1))),
            (MAX_ADDRESS_LEN..=MAX_ADDRESS_LEN + 1).prop_map(|n| "a".repeat(n)),
            "[a-z]{1,5}[ \t\u{a0}][a-z]{1,5}",
            "[a-z0-9.]{1,20}",
        ]
    }

    /// 1 to 3 valid device configurations with different ids.
    fn device_configs() -> impl Strategy<Value = Vec<DeviceConfig>> {
        proptest::collection::btree_set("[^\\p{C}\\u{2028}\\u{2029}]{1,12}", 1..4)
            .prop_flat_map(|ids| ids.into_iter().map(device_config).collect::<Vec<_>>())
    }

    /// The JSON names of the device fields, to reach the readers of the field values.
    const DEVICE_FIELDS: &[&str] = &[
        "id",
        "id_kind",
        "serial",
        "mac",
        "name",
        "address",
        "host",
        "support_sound_mode",
        "show_all_inputs",
        "use_telnet",
        "is_denon",
        "is_dirac_supported",
        "signal_poll_secs",
        "volume_step",
        "receiver_type",
        "update_method",
        "comm_api_version",
        "has_tuner",
        "tuner",
        "tuner_presets_lettered",
        "tuner_preset_names",
        "network_favorite_names",
        "info",
        "probe",
        "missing",
    ];

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn any_valid_backup_round_trips(devices in device_configs()) {
            let refs: Vec<&DeviceConfig> = devices.iter().collect();
            let text = backup_json(&refs).expect("backup");
            prop_assert_eq!(Some(devices), parse_backup(&text));
        }

        #[test]
        fn parse_backup_of_any_device_fields_never_panics(
            devices in proptest::collection::vec(
                crate::entities::tests::json_params(DEVICE_FIELDS),
                0..3,
            ),
        ) {
            let devices: Vec<serde_json::Value> = devices
                .into_iter()
                .map(|d| serde_json::Value::Object(d.unwrap_or_default()))
                .collect();
            let text = serde_json::json!({ "version": BACKUP_VERSION, "devices": devices });
            if let Some(read) = parse_backup(&text.to_string()) {
                prop_assert_eq!(devices.len(), read.len());
            }
        }
    }

    proptest! {
        #[test]
        fn parse_backup_never_panics(text in "\\PC{0,80}") {
            let _ = parse_backup(&text);
        }

        #[test]
        fn parse_backup_of_any_json_never_panics(value in crate::entities::tests::json_value()) {
            if let Some(devices) = parse_backup(&value.to_string()) {
                prop_assert!(!devices.is_empty());
                prop_assert!(devices.iter().all(|d| !d.id.is_empty()));
                prop_assert!(devices.iter().all(|d| d.check().is_ok()));
            }
        }

        #[test]
        fn a_backup_with_one_hostile_text_is_refused_by_the_rule(
            device in device_config("ID".into()),
            field in proptest::sample::select(HOSTILE_FIELDS),
            text in hostile_text(),
        ) {
            let mut json = serde_json::to_value(&device).expect("device");
            match field {
                "tuner_preset_names" | "network_favorite_names" => {
                    json[field] = serde_json::json!(["A", text]);
                }
                "info" => {
                    // A full `Info`, so that it loads and its clean runs.
                    let mut info = denon_marantz::Info::new(
                        "192.0.2.10".to_owned(),
                        ReceiverType::AvrX2016,
                        8080,
                    );
                    info.friendly_name.clone_from(&text);
                    json[field] = serde_json::to_value(&info).expect("info");
                }
                "unknown" => json[format!("x_{text}")] = serde_json::json!(1),
                _ => json[field] = serde_json::json!(text),
            }
            // Only a field of the setup refuses: a learned text is cleaned.
            let has_break = text.contains(breaks_line);
            let long = text.chars().count() > MAX_TEXT_CHARS;
            // The name and the serial number are learned texts: the clean cuts them.
            let refused = match field {
                "id" => has_break || long,
                "address" | "host" => {
                    has_break
                        || text.len() > MAX_ADDRESS_LEN
                        || text.contains(char::is_whitespace)
                }
                _ => false,
            };
            let object = serde_json::json!({ "version": BACKUP_VERSION, "devices": [json] });
            let read = parse_backup(&object.to_string());
            prop_assert_eq!(refused, read.is_none(), "{} {:?}", field, text);
            for cfg in read.iter().flatten() {
                prop_assert_eq!(Ok(()), cfg.check());
            }
            // The form of an array is always refused.
            let array = serde_json::json!([BACKUP_VERSION, [json]]);
            prop_assert_eq!(None, parse_backup(&array.to_string()));
        }

        /// Hostile learned texts with valid setup fields: after the clean the receiver passes the
        /// check, a second clean changes nothing, and the reader gives the same receiver.
        #[test]
        fn clean_learned_makes_any_learned_text_pass(
            device in device_config("ID".into()),
            texts in proptest::collection::vec(hostile_text(), 5),
        ) {
            let mut info =
                denon_marantz::Info::new("192.0.2.10".to_owned(), ReceiverType::AvrX2016, 8080);
            info.friendly_name.clone_from(&texts[0]);
            let mut cfg = DeviceConfig {
                name: texts[1].clone(),
                serial: Some(texts[2].clone()),
                tuner_preset_names: vec![texts[3].clone()],
                network_favorite_names: vec![texts[4].clone()],
                ..device
            }
            .with_info(info);
            cfg.clean_learned();
            prop_assert_eq!(Ok(()), cfg.check());
            prop_assert!(!cfg.clean_learned());
            let json = serde_json::to_string(&cfg).expect("json");
            let read: DeviceConfig = serde_json::from_str(&json).expect("read");
            prop_assert_eq!(cfg, read);
        }

        #[test]
        fn comm_api_version_parse_never_panics(text in "\\PC{0,10}") {
            if let Some(version) = CommApiVersion::parse(&text) {
                let text = text.trim();
                prop_assert!(
                    text == "none" || (text.len() == 4 && text.bytes().all(|b| b.is_ascii_digit()))
                );
                prop_assert!(version.0 <= 9999);
            }
        }

        #[test]
        fn comm_api_version_round_trips(n in 0..=9999u16) {
            let text = format!("{n:04}");
            let version = CommApiVersion::parse(&format!(" {text} ")).expect("4 digits");
            prop_assert_eq!(n, version.0);
            let json = serde_json::to_string(&version).expect("json");
            let expected = if n == 0 { "\"none\"".to_owned() } else { format!("\"{text}\"") };
            prop_assert_eq!(&expected, &json);
            prop_assert_eq!(version, serde_json::from_str::<CommApiVersion>(&json).expect("read"));
        }
    }
}
