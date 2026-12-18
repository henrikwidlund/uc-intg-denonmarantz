// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The device manager: the configured receivers, their device actors and their devices in
//! `ucr-integration`.
//!
//! The manager runs as a local task, see [`Manager::run`]. It follows the [`DeviceStore`]: the
//! setup flow changes the stored receivers, and the manager adds, changes and removes the
//! devices of the driver to match. It stores the values that a device actor finds on the
//! receiver ([`ConfigChanged`]) and waits for the write, so the store has them before the
//! manager reads the next change. It also serves the probes of the setup flow, see
//! [`HostRequests`].
//!
//! Each receiver has one actor and one [`DeviceLink`], from when it is added until it is
//! removed. A changed receiver keeps its actor: the actor gets the new configuration. The
//! entities change to match it: `entity_set::sync` adds or removes entity kinds and redefines
//! the entities whose definition changed.
//!
//! Found values that the actor sent before its newest configuration count only in part, see
//! [`DeviceConfig::take_found`]. The same holds in the store when another writer, for example a
//! setup, changed the stored receiver after the manager read it: the new stored values win, in
//! the store and then in memory.
//!
//! [`DeviceLink`]: crate::driver::link::DeviceLink

use crate::config_store::DeviceConfig;
use crate::device::{
    ConfigChanged, DenonActor, DeviceAddr, DeviceMsg, DeviceStopped, EventSink, ProbeAnswer,
    ProbeNow,
};
use crate::driver::entity_set::{Entities, add_entities, sync};
use crate::driver::link::DeviceLink;
use crate::setup::host::{HostProbe, HostRequest, HostRequests};
use denon_marantz::Error as AvrError;
use futures::{FutureExt, Stream, StreamExt};
use log::{info, warn};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::AbortHandle;
use ucr_integration::config::{DeviceChange, DeviceChanges, DeviceStore};
use ucr_integration::{DeviceHandle, Error, IntegrationHandle};

/// What a new device actor gets.
pub struct ActorStart {
    /// Shared with the device manager, which uses it to tell this actor from an older one.
    pub key: Arc<str>,
    pub cfg: DeviceConfig,
    /// To the link of the device and to the device manager, see [`EventSink::channel`].
    pub sink: EventSink,
}

/// Starts a device actor and returns its address.
pub type StartActor = Box<dyn Fn(ActorStart) -> DeviceAddr>;

/// Starts a [`DenonActor`].
pub fn start_denon(start: ActorStart) -> DeviceAddr {
    DenonActor::new(start.key, start.cfg, start.sink).start()
}

/// Put the values that the actor found into `stored`, the stored receiver, as
/// [`DeviceConfig::take_found`] does with `current`. `before` is the receiver in memory before
/// it took `found`. A `stored` that differs from `before` in any value was changed by another
/// writer, for example a setup: it takes `found` as one that is not current, so that the found
/// values do not undo the new ones. After a failed write, a found value is stored only when the
/// actor finds it again, for example at the next start. A setup write or a later write of found
/// values replaces it in memory.
fn store_found(
    stored: &mut DeviceConfig,
    before: &DeviceConfig,
    found: DeviceConfig,
    current: bool,
) {
    let current = current && *stored == *before;
    stored.take_found(found, current);
}

/// One configured receiver.
struct Device {
    /// The key that the actor got: a [`ConfigChanged`] from the actor of a removed receiver with
    /// the same key has another key instance.
    key: Arc<str>,
    cfg: DeviceConfig,
    /// The number of `UpdateConfig` messages sent to the actor. A [`ConfigChanged`] with another
    /// version was sent before the newest one.
    cfg_version: u64,
    /// The address of the actor.
    actor: DeviceAddr,
    handle: DeviceHandle,
    /// The entities, for the link.
    entities: watch::Sender<Entities>,
    /// The link of the actor.
    link: AbortHandle,
}

impl Device {
    /// Change the entities from `old`, the configuration that they have, to `self.cfg`. The
    /// link sees added and removed entities.
    async fn sync_entities(&self, old: &DeviceConfig) -> Result<(), Error> {
        let mut entities = self.entities.borrow().clone();
        let result = sync(&self.handle, &mut entities, old, &self.cfg, &self.actor).await;
        // On an error, `entities` has the entities that the library has.
        if !result
            .as_ref()
            .is_ok_and(|s| s.added.is_empty() && s.removed.is_empty())
        {
            self.entities.send_replace(entities);
        }
        result.map(drop)
    }
}

/// A read of the [`Manager`] between two changes. Only tests send one.
type Inspect = Box<dyn FnOnce(&Manager)>;

/// The configured receivers, see the module docs.
pub struct Manager {
    integration: IntegrationHandle,
    devices: HashMap<Arc<str>, Device>,
    changes: DeviceChanges<DeviceConfig>,
    start_actor: StartActor,
    configs: mpsc::UnboundedSender<ConfigChanged>,
    configs_rx: mpsc::UnboundedReceiver<ConfigChanged>,
    store: DeviceStore<DeviceConfig>,
}

impl Manager {
    /// A manager with the receivers of `store`. `start_actor` starts each device actor, see
    /// [`start_denon`].
    ///
    /// # Errors
    ///
    /// An error of the library while a receiver is added.
    pub async fn new(
        integration: IntegrationHandle,
        store: DeviceStore<DeviceConfig>,
        start_actor: StartActor,
    ) -> Result<Self, Error> {
        let (configs, configs_rx) = mpsc::unbounded_channel();
        // The first changes are the stored receivers. Later changes, also those while the
        // receivers are added below, come as changes of this list.
        let mut changes = store.changes();
        let mut devices = Vec::new();
        while let Some(Some(DeviceChange::Added(cfg))) = changes.next().now_or_never() {
            devices.push(cfg);
        }
        info!("{} configured receivers", devices.len());
        let mut manager = Self {
            integration,
            devices: HashMap::with_capacity(devices.len()),
            changes,
            start_actor,
            configs,
            configs_rx,
            store,
        };
        for cfg in devices {
            manager.add(cfg).await?;
        }
        Ok(manager)
    }

    /// Follow the stored receivers, store the configurations of the actors and serve the
    /// `requests` of the setup flow. Ends when the driver stops.
    pub async fn run(self, requests: HostRequests) {
        self.serve(requests, futures::stream::pending()).await;
    }

    /// As [`Self::run`], and answer the reads of a test. Ends also when the test drops its
    /// [`tests::Reader`].
    #[cfg(test)]
    async fn run_read(self, requests: HostRequests, reads: tests::Reads) {
        let reads = tokio_stream::wrappers::UnboundedReceiverStream::new(reads.rx);
        self.serve(requests, reads).await;
    }

    /// The loop of [`Self::run`]. Each item of `reads` reads the manager between two changes.
    async fn serve(
        mut self,
        mut requests: HostRequests,
        mut reads: impl Stream<Item = Inspect> + Unpin,
    ) {
        // The setup flow has a sender of the requests.
        let mut setup = true;
        loop {
            let result = tokio::select! {
                // The configurations that the actors found come before a later change.
                biased;
                Some(changed) = self.configs_rx.recv() => self.config_changed(changed).await,
                Some(change) = self.changes.next() => self.store_changed(change).await,
                request = requests.next(), if setup => {
                    match request {
                        Some(HostRequest::Probe(key, reply)) => self.probe(&key, reply),
                        None => setup = false,
                    }
                    Ok(())
                }
                read = reads.next() => match read {
                    Some(read) => {
                        read(&self);
                        Ok(())
                    }
                    // The test is done.
                    None => break,
                },
            };
            match result {
                Ok(()) => {}
                Err(Error::Stopped) => {
                    info!("device manager stopped: the driver stops");
                    break;
                }
                Err(e) => warn!("changing the receivers failed: {e}"),
            }
        }
    }

    /// Change the devices of the driver to match a change of the store.
    async fn store_changed(&mut self, change: DeviceChange<DeviceConfig>) -> Result<(), Error> {
        match change {
            DeviceChange::Added(cfg) => {
                info!("[{}] added", cfg.name);
                self.add(cfg).await
            }
            DeviceChange::Updated { new, .. } => self.updated(new).await,
            DeviceChange::Removed(cfg) => {
                info!("[{}] removed", cfg.name);
                self.remove(&cfg.id).await
            }
            // The library may add other kinds of change.
            _ => Ok(()),
        }
    }

    /// A stored receiver changed to `new`: by the manager itself, a setup or a restore. The
    /// actor gets the new configuration, and the entities change to match it. A receiver that
    /// has these values already gets no message.
    async fn updated(&mut self, new: DeviceConfig) -> Result<(), Error> {
        let Some(device) = self.devices.get_mut(new.id.as_str()) else {
            // An earlier add failed.
            return self.add(new).await;
        };
        if new == device.cfg {
            return Ok(());
        }
        info!("[{}] configuration changed", new.name);
        let old = std::mem::replace(&mut device.cfg, new);
        device
            .actor
            .do_send(DeviceMsg::UpdateConfig(Box::new(device.cfg.clone())));
        device.cfg_version += 1;
        device.sync_entities(&old).await
    }

    /// Add a receiver with a new actor. A receiver with an empty id is skipped: a setup stores
    /// it again with a new id.
    ///
    /// # Errors
    ///
    /// An error of the library. Then the receiver is not added and its actor is stopped.
    async fn add(&mut self, cfg: DeviceConfig) -> Result<(), Error> {
        if cfg.id.is_empty() {
            warn!("[{}] skipped: its id is empty", cfg.name);
            return Ok(());
        }
        let handle = self.integration.add_device(&cfg.id).await?;
        // Right after the device was added, before its entities: a Remote can start to use the
        // device as soon as it has an entity.
        let wanted = handle.wanted();
        let key: Arc<str> = cfg.id.as_str().into();
        let (sink, events) = EventSink::channel(self.configs.clone());
        let actor = (self.start_actor)(ActorStart {
            key: key.clone(),
            cfg: cfg.clone(),
            sink,
        });
        let entities = match add_entities(&handle, &cfg, &actor).await {
            Ok(entities) => entities,
            Err(e) => {
                let _ = handle.remove().await;
                actor.do_send(DeviceMsg::Stop);
                return Err(e);
            }
        };
        let (entities, link_entities) = watch::channel(entities);
        let link = DeviceLink::new(handle.clone(), wanted, link_entities, actor.clone(), events);
        let link = tokio::task::spawn_local(link.run()).abort_handle();
        let device = Device {
            key: key.clone(),
            cfg,
            // The first version of the actor.
            cfg_version: 0,
            actor,
            handle,
            entities,
            link,
        };
        self.devices.insert(key, device);
        Ok(())
    }

    /// Remove a receiver: remove it from the library, then stop its link and its actor. So a
    /// command handler rarely meets a stopped actor. A key that is not configured changes nothing.
    async fn remove(&mut self, key: &str) -> Result<(), Error> {
        let Some(device) = self.devices.remove(key) else {
            return Ok(());
        };
        let result = device.handle.remove().await;
        device.link.abort();
        device.actor.do_send(DeviceMsg::Stop);
        result
    }

    /// Take the values that the actor found on the receiver, change the entities to match, and
    /// store the values.
    async fn config_changed(&mut self, changed: ConfigChanged) -> Result<(), Error> {
        let ConfigChanged { key, version, cfg } = changed;
        // From the actor of a removed receiver.
        let Some(device) = self
            .devices
            .get_mut(&*key)
            .filter(|d| Arc::ptr_eq(&d.key, &key))
        else {
            return Ok(());
        };
        let found = *cfg;
        // A configuration from before the newest `UpdateConfig` counts only in part.
        let current = version == device.cfg_version;
        let mut learned = device.cfg.clone();
        let Some(new_entities) = learned.take_found(found.clone(), current) else {
            return Ok(());
        };
        // A receiver that cannot be read again is not stored.
        if let Err(e) = learned.check() {
            warn!("[{}] found values not saved: {e}", device.cfg.name);
            return Ok(());
        }
        info!("[{}] saving what the receiver reported", learned.name);
        let before = std::mem::replace(&mut device.cfg, learned);
        let result = if new_entities {
            device.sync_entities(&before).await
        } else {
            Ok(())
        };
        let update = |stored: &mut DeviceConfig| store_found(stored, &before, found, current);
        if let Err(e) = self.store.update(&key, update).await {
            warn!("Saving the configuration failed: {e}");
        }
        result
    }

    /// Probe the receiver with `key` through its actor, on a local task: the manager does not
    /// wait for the answer.
    fn probe(&self, key: &str, reply: oneshot::Sender<HostProbe>) {
        let Some(device) = self.devices.get(key) else {
            let _ = reply.send(HostProbe::NoLink);
            return;
        };
        let answer = device.actor.send(ProbeNow);
        tokio::task::spawn_local(async move {
            let probe = match answer.await {
                Ok(ProbeAnswer::Probed(result)) => HostProbe::Probed(result),
                Ok(ProbeAnswer::NoLink) => HostProbe::NoLink,
                // The actor stopped, or it ended the probe: for example the connection closed.
                Err(DeviceStopped) => HostProbe::Probed(Err(AvrError::NotConnected)),
            };
            let _ = reply.send(probe);
        });
    }
}

#[cfg(test)]
mod tests;
