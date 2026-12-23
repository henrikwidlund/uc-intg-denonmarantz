// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Values of the receiver that are saved in the configuration.

use super::DenonActor;
use super::connect::{FailedPages, other_receiver};
use super::ctx::Ctx;
use super::probe::ProbeEvent;
use crate::config_store::{DeviceConfig, InfoTaken, PortChange, with_signal_marks};
use crate::device::ConfigChanged;
use crate::device::discovery;
use denon_marantz::{Info, MissingSources, Query, QuerySet};
use log::{debug, info};
use std::sync::Arc;
use std::time::Duration;

/// The wait after the last answer with a name before the names are saved.
const NAMES_SAVE_DELAY: Duration = Duration::from_secs(1);

impl DenonActor {
    /// Use a new configuration.
    fn set_config(&mut self, cfg: DeviceConfig) {
        self.cfg = Arc::new(cfg);
        self.absent_changed();
        self.emit();
    }

    /// Give the absent values of the stored probe to the reads of the driver (see
    /// `discovery::ReadGate`) and to the connection, see `GatedAvr::set_absent`. Call it after
    /// each change of the stored probe. The connection does not ask the receiver again: a refresh
    /// during a later probe makes that probe incomplete. Without a stored probe, the connection
    /// keeps its signal marks: they cannot be stored, see [`Self::signal_marks_changed`].
    pub(super) fn absent_changed(&self) {
        let absent = self.cfg.absent();
        match self.gated() {
            Some(avr) if self.cfg.probe().is_none() => {
                let marks = avr.avr().info().absent;
                avr.set_absent(with_signal_marks(absent, marks));
            }
            Some(avr) => avr.set_absent(absent),
            None => self.gate.set_absent(absent),
        }
    }

    /// Store the signal marks of the connection (see `DeviceConfig::take_signal_marks`), send them
    /// to the device manager and send the state, if they are not the stored ones. Only with telnet:
    /// the telnet connection sets the marks. Nothing is stored without a probe.
    fn signal_marks_changed(&mut self) {
        let Some(avr) = self.avr.as_ref().filter(|_| self.cfg.use_telnet) else {
            return;
        };
        let connection = avr.info().absent;
        let stored = self.cfg.absent();
        // The check comes first: `make_mut` clones a configuration that is shared.
        if self.cfg.probe().is_none() || with_signal_marks(stored, connection) == stored {
            return;
        }
        Arc::make_mut(&mut self.cfg).take_signal_marks(connection);
        info!(
            "[{}] absent values of the connection stored: {:?}",
            self.cfg.name,
            self.cfg.absent()
        );
        // A mark can close the last open signal value. Then the refresh can store the HEOS
        // version: it goes out in the send below.
        self.refresh_probe_due();
        self.absent_changed();
        // A sensor that is shown again gets its state.
        self.config_changed();
    }

    /// Send the configuration to the device manager, which saves it. The version lets the device
    /// manager see a configuration that was sent before the actor got its newest `UpdateConfig`.
    pub(super) fn send_config(&self) {
        self.events.send_config(ConfigChanged {
            key: self.key.clone(),
            version: self.cfg_version,
            cfg: Box::new(DeviceConfig::clone(&self.cfg)),
        });
    }

    /// Send a configuration that the actor changed to the device manager, and send all entities.
    /// For a change of a value that decides which entities the receiver has or what they show.
    pub(super) fn config_changed(&mut self) {
        self.send_config();
        self.emit();
    }

    /// Store the highest quick select that the receiver reported, if it is higher than the stored
    /// one. The device manager saves it. A higher value can add quick select commands.
    pub(super) fn save_reported_quick_selects(&mut self) {
        let Some(avr) = &self.avr else { return };
        let reported = avr.info().reported_quick_selects;
        if self
            .cfg
            .info()
            .is_none_or(|info| info.reported_quick_selects >= reported)
        {
            return;
        }
        if Arc::make_mut(&mut self.cfg).raise_reported_quick_selects(reported) {
            debug!("[{}] quick selects reported: {reported}", self.cfg.name);
            self.send_config();
        }
    }

    /// Store what the sound settings of the receiver show, see
    /// [`Self::save_reported_subwoofers`] and [`Self::save_answered_queries`]. One read of the
    /// state gives both.
    pub(super) fn save_sound_values(&mut self) {
        let Some(avr) = &self.avr else { return };
        let (subwoofers, answered) = avr.with_state(|state| {
            let sound = &state.device().sound_settings;
            let subwoofers = sound
                .subwoofer_levels
                .iter()
                .rposition(Option::is_some)
                .map_or(0, |i| i + 1);
            let answered = [
                (Query::CenterLevel, sound.center_level.is_some()),
                (Query::DialogControl, sound.dialog_control.is_some()),
                (Query::LfeLevel, sound.lfe_level.is_some()),
                (Query::BassSync, sound.bass_sync.is_some()),
            ]
            .into_iter()
            .filter_map(|(query, reported)| reported.then_some(query))
            .collect::<QuerySet>();
            (subwoofers, answered)
        });
        self.save_reported_subwoofers(u8::try_from(subwoofers).unwrap_or(u8::MAX));
        self.save_answered_queries(answered);
    }

    /// Store `reported`, the highest subwoofer whose level the receiver reported, if it is higher
    /// than the stored one. The device manager saves it. A higher value can add subwoofer level
    /// numbers.
    fn save_reported_subwoofers(&mut self, reported: u8) {
        // The check comes first: `make_mut` clones a configuration that is shared.
        if reported <= self.cfg.reported_subwoofers() {
            return;
        }
        if Arc::make_mut(&mut self.cfg).raise_reported_subwoofers(reported) {
            debug!("[{}] subwoofers reported: {reported}", self.cfg.name);
            self.send_config();
        }
    }

    /// Store `answered`, the values of `LATE_QUERIES` that the receiver reported on this
    /// connection, if one is not stored yet, see `DeviceConfig::add_answered_queries`. The device
    /// manager saves them. A new value can add a number entity.
    fn save_answered_queries(&mut self, answered: QuerySet) {
        // The check comes first: `make_mut` clones a configuration that is shared.
        if !self.cfg.has_new_answer(answered) {
            return;
        }
        if Arc::make_mut(&mut self.cfg).add_answered_queries(answered) {
            debug!("[{}] answered: {answered:?}", self.cfg.name);
            self.send_config();
        }
    }

    /// Store the form of the tuner presets when the receiver shows a new one. The device manager
    /// saves it. A new connection does not know the form until the receiver reports a preset.
    pub(super) fn save_preset_form(&mut self) {
        let Some(avr) = &self.avr else { return };
        let form = avr.with_state(|state| state.device().tuner.preset_form());
        if form.is_none() || form == self.cfg.tuner_preset_form() {
            return;
        }
        Arc::make_mut(&mut self.cfg).set_tuner_preset_form(form);
        self.send_config();
    }

    /// Ask the names of the tuner presets or network favorites once per telnet connection, when the
    /// main zone is on and plays the tuner or network audio. The names are not asked while they are
    /// not used.
    pub(super) fn ask_names(&mut self) {
        let Some(avr) = self.gated().filter(|_| self.telnet_up) else {
            return;
        };
        let reads = discovery::ExtraReads::new(&self.cfg);
        let Some(names) = avr
            .avr()
            .with_state(|state| discovery::Names::in_use(reads, state))
        else {
            return;
        };
        if self.names_asked & names.bit() != 0 {
            return;
        }
        self.names_asked |= names.bit();
        tokio::task::spawn_local(async move { avr.read_names(names).await });
    }

    /// Save the names when no answer came for `NAMES_SAVE_DELAY`. The answers of all 56 presets
    /// take about 6 seconds.
    pub(super) fn schedule_names_save(&mut self, names: discovery::Names, ctx: &mut Ctx<Self>) {
        self.names_pending |= names.bit();
        if let Some(handle) = self.timers.names.take() {
            ctx.cancel(handle);
        }
        self.timers.names = Some(ctx.run_later(NAMES_SAVE_DELAY, |act, _| {
            act.timers.names = None;
            act.save_names();
        }));
    }

    /// Store the new names that are pending. The device manager saves them. The select shows the
    /// stored names.
    pub(super) fn save_names(&mut self) {
        let pending = std::mem::take(&mut self.names_pending);
        let Some(avr) = &self.avr else { return };
        let mut changed = false;
        for names in [
            discovery::Names::TunerPresets,
            discovery::Names::NetworkFavorites,
        ] {
            if pending & names.bit() == 0 {
                continue;
            }
            let Some(merged) = avr.with_state(|state| names.merged(&self.cfg, state)) else {
                continue;
            };
            let cfg = Arc::make_mut(&mut self.cfg);
            match names {
                discovery::Names::TunerPresets => cfg.tuner_preset_names = merged,
                discovery::Names::NetworkFavorites => cfg.network_favorite_names = merged,
            }
            changed = true;
        }
        if !changed {
            return;
        }
        self.emit();
        self.send_config();
    }

    /// Take what the configuration keeps of the receiver: the generation, the HTTP read method,
    /// `CommApiVers`, the tuner, the receiver values for the next connect, and the serial number
    /// and MAC address if they are not stored yet. A configuration of the Python integration does
    /// not have them.
    ///
    /// The receiver kind is not taken if the answers do not prove the type: it can be wrong, and
    /// a new kind removes entities. Returns true if the configuration changed: the caller sends it
    /// to the device manager, which saves it.
    pub(super) fn update_receiver_info(&mut self, info: &Info, version: u64) -> bool {
        if self.cfg_version != version {
            return false;
        }
        let proven = info.type_proof.is_proven();
        let kind = discovery::receiver_kind(info);
        let new_kind = proven && kind != self.cfg.kind();
        if !proven {
            debug!(
                "[{}] receiver type not proven, kind not saved",
                self.cfg.name
            );
        }
        // A configuration that is shared, for example with a running command, is cloned only
        // when it changes.
        let unique = Arc::get_mut(&mut self.cfg).is_some();
        let changes =
            || new_kind || self.cfg.adds_ids(info.ids()) || (proven && self.cfg.info_differs(info));
        if !(unique || changes()) {
            return false;
        }
        let cfg = Arc::make_mut(&mut self.cfg);
        let new_ids = cfg.add_ids(info.ids());
        // Values with a type that is not proven are not stored: the next connect would keep them.
        let taken = if proven {
            cfg.take_info(info)
        } else {
            InfoTaken::Same
        };
        let new_info = taken.stored();
        // A higher reported quick select alone gives no other sources.
        if taken == InfoTaken::Values {
            // New values can come with other sources. At a connect, only a look-up connect can
            // give new values: it did not use the missing sources and asks them again.
            // `note_http_reads` stores the ones that are missing. `info_changed` connects again.
            clear_missing(cfg, &mut self.failed_pages);
        }
        if !new_kind && !new_ids && !new_info {
            return false;
        }
        if new_kind {
            info!("[{}] receiver: {kind:?}", cfg.name);
            cfg.set_kind(kind);
        }
        if new_ids {
            info!(
                "[{}] receiver ids: serial {:?}, MAC {:?}",
                cfg.name, cfg.serial, cfg.mac
            );
        }
        true
    }

    /// The start could not connect to the web interface on the stored port that the connect used:
    /// the receiver can use another port. Remove the stored port, so that the next connect looks
    /// for it. The device manager saves the configuration. Returns true if the port was removed.
    pub(super) fn forget_web_interface_port(&mut self) -> bool {
        let Some(port) = self.connect_web_port else {
            return false;
        };
        if self.cfg.info().and_then(|i| i.web_interface_port) != Some(port) {
            return false;
        }
        let cfg = Arc::make_mut(&mut self.cfg);
        if cfg.set_web_interface_port(None) == PortChange::Unchanged {
            return false;
        }
        info!("[{}] web interface port {port} not reached", cfg.name);
        self.send_config();
        true
    }

    /// Store what the reads over HTTP found: the web interface port and the HTTP sources that the
    /// receiver showed it does not have. Only new sources are added: a connect without the stored
    /// values counts a source as there until a read tried it. A page that answered 500 to both
    /// tries is stored only if it did so on an earlier connect too: a busy receiver sometimes
    /// answers 500. The two web interface flags are stored as the library gives them: it also
    /// clears them, see `MissingSources::web_interface`. A connect without the stored values starts
    /// with both flags off, so a stored flag is removed and the web interface is asked again. The
    /// device manager saves them. Other missing sources can change which entities the receiver
    /// has: all entities are sent.
    pub(super) fn note_http_reads(&mut self) {
        let Some(avr) = &self.avr else { return };
        let port = avr.info().web_interface_port.filter(|&p| {
            self.cfg
                .info()
                .is_some_and(|i| i.web_interface_port != Some(p))
        });
        let mut missing = avr.missing_sources();
        if let Some(port) = port {
            let cfg = Arc::make_mut(&mut self.cfg);
            info!("[{}] web interface port: {port}", cfg.name);
            if cfg.set_web_interface_port(Some(port)) == PortChange::Replaced {
                // The failed pages of the old port do not count.
                self.failed_pages.clear();
            }
        }
        missing.web_pages_failed = self.failed_pages.take(missing.web_pages_failed);
        let stored = MissingSources {
            web_interface: missing.web_interface,
            web_interface_refused: missing.web_interface_refused,
            ..self.cfg.missing | missing
        };
        let new_missing = stored != self.cfg.missing;
        if new_missing {
            let cfg = Arc::make_mut(&mut self.cfg);
            cfg.missing = stored;
            info!("[{}] missing over HTTP: {:?}", cfg.name, cfg.missing);
        }
        // A new port can clear stored missing pages, see `DeviceConfig::set_web_interface_port`.
        if port.is_some() || new_missing {
            self.config_changed();
        }
    }

    /// The receiver gave other values than the stored ones. Another receiver at the address is
    /// not used: the entities become unavailable at once, as they show values of that receiver,
    /// and the receiver is looked up until it is found. Otherwise the values and the receiver
    /// kind are stored. A new type, `AppCommand` port or update method changes how the receiver is
    /// read: it is connected again at once with them, see [`Self::reconnect_now`]. Without a new
    /// connect, all entities are sent: the values can change which ones the receiver has.
    pub(super) fn info_changed(&mut self, info: Info, version: u64, ctx: &mut Ctx<Self>) {
        if let Some(e) = other_receiver(&self.cfg, &info) {
            info!("[{}] {e}", self.cfg.name);
            self.look_up = true;
            self.lost_connection(ctx);
            self.connect(ctx);
            return;
        }
        // New values can come with other sources, for example after a firmware update. The
        // connection keeps the missing sources, so connect again without them. With an old
        // configuration version the values are not stored, so the flags stay.
        let clear = info.type_proof.is_proven()
            && version == self.cfg_version
            && self.cfg.missing != MissingSources::default();
        if clear {
            debug!("[{}] missing sources cleared", self.cfg.name);
            clear_missing(Arc::make_mut(&mut self.cfg), &mut self.failed_pages);
        }
        let reconnect = clear
            || self
                .avr
                .as_ref()
                .is_some_and(|avr| read_differently(&avr.info(), &info));
        info!(
            "[{}] receiver values changed: {} on port {}, {:?}",
            self.cfg.name,
            info.receiver_type.name(),
            info.port,
            info.update_method
        );
        if self.update_receiver_info(&info, version) {
            // A new connect sends all entities.
            if reconnect {
                self.send_config();
            } else {
                self.config_changed();
            }
        }
        if reconnect {
            self.reconnect_now(ctx);
        }
    }

    /// Take the address that was found by the host name or the search, see
    /// `DeviceConfig::set_address`. Returns true if the configuration changed: the caller sends it
    /// to the device manager, which saves it.
    pub(super) fn update_address(&mut self, address: Option<String>, version: u64) -> bool {
        let Some(address) = address else { return false };
        if self.cfg_version != version || address == self.cfg.address {
            return false;
        }
        info!(
            "[{}] address changed: {} -> {address}",
            self.cfg.name, self.cfg.address
        );
        let had_host = self.cfg.host.is_some();
        Arc::make_mut(&mut self.cfg).set_address(address);
        if !had_host && let Some(host) = &self.cfg.host {
            info!("[{}] host name kept: {host}", self.cfg.name);
        }
        // The times of the old address do not apply.
        self.connect_times = discovery::ConnectTimes::default();
        true
    }
}

/// Clear the missing sources of `cfg` and the pages that failed on earlier connects. Each source
/// is then asked again.
fn clear_missing(cfg: &mut DeviceConfig, failed_pages: &mut FailedPages) {
    cfg.missing = MissingSources::default();
    failed_pages.clear();
}

/// The new values change how the receiver is read: the type, the `AppCommand` port or the update
/// method.
pub(super) fn read_differently(old: &Info, new: &Info) -> bool {
    old.receiver_type != new.receiver_type
        || old.port != new.port
        || old.update_method != new.update_method
}

impl DenonActor {
    /// The absent values of the connection changed, see `Avr::watch_absent`. The generation tells
    /// which connection sent it.
    pub(super) fn absent_values_changed(&mut self, generation: u64) {
        if generation == self.generation {
            self.signal_marks_changed();
        }
    }

    /// New configuration of the device, see [`DeviceMsg::UpdateConfig`].
    ///
    /// [`DeviceMsg::UpdateConfig`]: crate::device::DeviceMsg::UpdateConfig
    pub(super) fn update_config(&mut self, mut cfg: DeviceConfig, ctx: &mut Ctx<Self>) {
        // A change of the connection that is not handled yet goes to the stored probe first, so
        // that the new configuration does not undo it, unless the new configuration has a probe
        // with the same number.
        self.signal_marks_changed();
        // A running command keeps its own copy of the configuration.
        let old = Arc::make_mut(&mut self.cfg);
        // A setup copies the names and the form of the tuner presets from the device manager.
        // They come from this actor, and the device manager can still have older ones.
        if !old.tuner_preset_names.is_empty() {
            cfg.tuner_preset_names = std::mem::take(&mut old.tuner_preset_names);
        }
        if !old.network_favorite_names.is_empty() {
            cfg.network_favorite_names = std::mem::take(&mut old.network_favorite_names);
        }
        if old.tuner_presets_lettered.is_some() {
            cfg.tuner_presets_lettered = old.tuner_presets_lettered;
        }
        // The actor stores the probes, the reported quick selects, the reported subwoofers and
        // the answered queries of its connection: the device manager can still have older ones.
        cfg.keep_learned(old);
        let new_address = cfg.address != old.address;
        // A configuration without missing sources, for example a new setup, clears them and the
        // failed pages.
        // The connection still has them: connect again if some were stored.
        let cleared = cfg.missing == MissingSources::default() && old.missing != cfg.missing;
        if cfg.missing == MissingSources::default() {
            clear_missing(&mut cfg, &mut self.failed_pages);
        }
        let reconnect = new_address
            || cfg.use_telnet != old.use_telnet
            || cfg.signal_secs() != old.signal_secs()
            || cleared;
        if new_address {
            self.connect_times = discovery::ConnectTimes::default();
        }
        self.set_config(cfg);
        self.cfg_version += 1;
        self.on_probe(ProbeEvent::Config, ctx);
        if reconnect && self.want {
            self.reconnect_for_config(ctx);
        } else if reconnect && self.avr.is_some() {
            // During the wait of a `Disconnect`. The running command is sent first, unless a
            // connect or command comes in the wait.
            self.stale_config = true;
        }
    }
}
