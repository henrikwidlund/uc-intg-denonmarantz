// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The device manager: the configured receivers, their device actors and their devices in
//! `ucr-integration`.
//!
//! The manager runs as a local task, see [`Manager::run`]. It follows the [`DeviceStore`]: the
//! setup flow changes the stored receivers, and the manager adds, changes and removes the
//! devices of the driver to match. It stores the values that a device actor finds on the
//! receiver ([`ConfigChanged`]) and waits for the write, so the store has them before the
//! manager reads the next change. It applies each change before it reads the next one: the end
//! of a setup waits for that (`DeviceStore::settled`). It also serves the probes and start requests
//! of the setup flow, see [`HostRequests`].
//!
//! A receiver has at most one running actor and one [`DeviceLink`] at a time, from when it is
//! added until it is removed. After a panic of the link, the old actor can still be stopping. A
//! changed receiver keeps its actor, if it has one: the actor gets the new configuration. The
//! entities change to match it: `entity_set::sync` adds or removes entity kinds and gives the
//! other entities their definition, which the library sends only when it changed.
//!
//! The manager is the only sender of entity definitions. The media player lists the `repeat` and
//! `shuffle` features while HEOS is in use: the actor reports each change of that value
//! ([`ActorReport::RepeatShuffle`]), and the manager keeps it for the receiver and gives the
//! media player its definition, see [`Manager::repeat_shuffle_changed`]. `entity_set::sync`
//! builds the media player with the kept value, and a new actor after a panic starts with it. A
//! receiver that is added starts without the two features.
//!
//! For a panic of the actor, the link or the manager, see [`crate::panics`].
//!
//! Found values that the actor sent before its newest configuration count only in part, see
//! [`DeviceConfig::take_found`]. The same holds in the store when another writer, for example a
//! setup, changed the stored receiver after the manager read it: the new stored values win, in
//! the store and then in memory.
//!
//! A stored receiver that lacks a learned value of the receiver in memory, for example after a
//! restore, keeps that value: in memory and then in the store, see [`Manager::updated`].
//!
//! [`DeviceLink`]: crate::driver::link::DeviceLink

use crate::config_store::DeviceConfig;
use crate::device::{
    ActorReport, ConfigChanged, DenonActor, DeviceAddr, DeviceMsg, DeviceStatus, DeviceStopped,
    EventSink, ProbeAnswer, ProbeNow,
};
use crate::driver::entity_set::{Entities, add_entities, redefine_media_player, sync};
use crate::driver::link::{DeviceLink, connection};
use crate::panics::{
    PanicReport, Panicked, Part, RESTART_WINDOW, RESTARTS, Restarts, abort_on_panic,
};
use crate::setup::host::{HostProbe, HostRequest, HostRequests};
use denon_marantz::Error as AvrError;
use futures::future::LocalBoxFuture;
use futures::{FutureExt, Stream, StreamExt};
use log::{error, info, warn};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::AbortHandle;
use ucr_integration::config::{DeviceChange, DeviceChanges, DeviceStore};
use ucr_integration::{DeviceConnection, DeviceHandle, Error, IntegrationHandle, Wanted};

/// What a new device actor gets.
pub struct ActorStart {
    /// Shared with the device manager, which uses it to tell this actor from an older one.
    pub key: Arc<str>,
    pub cfg: DeviceConfig,
    /// To the link of the device and to the device manager, see [`EventSink::channel`].
    pub sink: EventSink,
    /// The address of the actor for its own futures, see [`DenonActor::into_task`].
    pub me: mpsc::WeakUnboundedSender<DeviceMsg>,
    /// The media player lists the `repeat` and `shuffle` features, see
    /// [`DenonActor::with_repeat_shuffle`].
    pub repeat_shuffle: bool,
}

/// Makes a device actor that reads its messages from the channel of the given
/// `UnboundedReceiver`. Returns the future of its loop, which the manager runs with
/// [`PanicReport::spawn_local`].
pub type MakeActor =
    Box<dyn Fn(ActorStart, mpsc::UnboundedReceiver<DeviceMsg>) -> LocalBoxFuture<'static, ()>>;

/// Makes a [`DenonActor`].
pub fn make_denon(
    start: ActorStart,
    rx: mpsc::UnboundedReceiver<DeviceMsg>,
) -> LocalBoxFuture<'static, ()> {
    let actor =
        DenonActor::new(start.key, start.cfg, start.sink).with_repeat_shuffle(start.repeat_shuffle);
    Box::pin(actor.into_task(start.me, rx))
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

/// The actor and the link of a receiver, made by [`Manager::run_device`].
struct Run {
    /// The key instance that the actor and the link got: a [`ConfigChanged`] or a [`Panicked`]
    /// from the actor or link of a removed or restarted receiver with the same key has another
    /// key instance.
    key: Arc<str>,
    /// The number of `UpdateConfig` messages sent to the actor. A [`ConfigChanged`] with another
    /// version was sent before the newest one.
    cfg_version: u64,
    /// The link of the actor.
    link: AbortHandle,
}

/// One configured receiver.
struct Device {
    cfg: DeviceConfig,
    /// The address of the actor. The handlers of the entities have clones of it.
    actor: DeviceAddr,
    handle: DeviceHandle,
    /// The entities, for the link.
    entities: watch::Sender<Entities>,
    /// `None` after a panic past the restart limit, see [`crate::panics`]. Also `None` during a
    /// restart.
    run: Option<Run>,
    /// The restarts after a panic, see [`Manager::panicked`].
    restarts: Restarts,
    /// The media player lists the `repeat` and `shuffle` features, see
    /// [`Manager::repeat_shuffle_changed`]. A new actor of the receiver starts with this value.
    repeat_shuffle: bool,
}

impl Device {
    /// Stop the link and the actor of [`Self::run`], which then is `None`.
    fn end_run(&mut self) {
        if let Some(run) = self.run.take() {
            run.link.abort();
        }
        self.actor.do_send(DeviceMsg::Stop);
    }

    /// Change the entities to `self.cfg`. The link sees added and removed entities.
    /// `press_and_hold`: see [`Manager::press_and_hold`].
    async fn sync_entities(&self, press_and_hold: bool) -> Result<(), Error> {
        let mut entities = self.entities.borrow().clone();
        let result = sync(
            &self.handle,
            &mut entities,
            &self.cfg,
            &self.actor,
            press_and_hold,
            self.repeat_shuffle,
        )
        .await;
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
    make_actor: MakeActor,
    reports: mpsc::UnboundedSender<ActorReport>,
    reports_rx: mpsc::UnboundedReceiver<ActorReport>,
    /// The panics of the actors and links.
    panics: mpsc::UnboundedSender<Panicked>,
    panics_rx: mpsc::UnboundedReceiver<Panicked>,
    store: DeviceStore<DeviceConfig>,
    /// The media players and the remote entities have the press-and-hold feature, see
    /// [`crate::configuration::ENV_PRESS_AND_HOLD`].
    press_and_hold: bool,
}

impl Manager {
    /// A manager with the receivers of `store`. `make_actor` makes each device actor, see
    /// [`make_denon`]. `press_and_hold`: see [`Self::press_and_hold`].
    ///
    /// # Errors
    ///
    /// An error of the library while a receiver is added.
    pub async fn new(
        integration: IntegrationHandle,
        store: DeviceStore<DeviceConfig>,
        make_actor: MakeActor,
        press_and_hold: bool,
    ) -> Result<Self, Error> {
        let (reports, reports_rx) = mpsc::unbounded_channel();
        let (panics, panics_rx) = mpsc::unbounded_channel();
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
            make_actor,
            reports,
            reports_rx,
            panics,
            panics_rx,
            store,
            press_and_hold,
        };
        for cfg in devices {
            manager.add(cfg).await?;
        }
        Ok(manager)
    }

    /// Follow the stored receivers, handle the found values of the actors and the panics of the
    /// actors and links, and serve the `requests` of the setup flow. Ends when the driver stops.
    /// A panic of the manager ends the driver: all receivers need it.
    pub async fn run(self, requests: HostRequests) {
        // Boxed: the future is large.
        let serve = Box::pin(self.serve(requests, futures::stream::pending()));
        abort_on_panic("device manager", serve).await;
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
                // A panic comes first: found values of a panicked actor are then ignored, and no
                // message goes to a stopped actor. The configurations that the actors found come
                // before a later change.
                biased;
                Some(panicked) = self.panics_rx.recv() => self.panicked(panicked).await,
                Some(report) = self.reports_rx.recv() => match report {
                    ActorReport::Config(changed) => self.config_changed(changed).await,
                    ActorReport::RepeatShuffle { key, listed } => {
                        self.repeat_shuffle_changed(&key, listed).await
                    }
                },
                Some(change) = self.changes.next() => self.store_changed(change).await,
                request = requests.next(), if setup => {
                    match request {
                        Some(HostRequest::Probe(key, reply)) => {
                            self.probe(&key, reply);
                            Ok(())
                        }
                        Some(HostRequest::StartAgain(key)) => self.start_again(&key).await,
                        None => {
                            setup = false;
                            Ok(())
                        }
                    }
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
    /// has these values already gets no message. A receiver without an actor starts again with
    /// the new configuration before its entities change, see [`Self::start_again`]: a command
    /// during the change waits in the queue of the new actor, and the new link sees the change.
    ///
    /// A `new` that lacks a learned value of the receiver in memory (see
    /// [`DeviceConfig::lacks_learned`]), for example from a restore, keeps that value, so no
    /// entity is removed for it. The store then gets the value again, see
    /// [`Self::store_learned`].
    async fn updated(&mut self, mut new: DeviceConfig) -> Result<(), Error> {
        let Some(device) = self.devices.get_mut(new.id.as_str()) else {
            // An earlier add failed.
            return self.add(new).await;
        };
        let lacks_learned = new.lacks_learned(&device.cfg);
        if lacks_learned {
            new.keep_learned(&device.cfg);
        }
        if new == device.cfg {
            if lacks_learned {
                self.store_learned(&new).await;
            }
            return Ok(());
        }
        info!("[{}] configuration changed", new.name);
        let old = std::mem::replace(&mut device.cfg, new);
        let result = if let Some(run) = &mut device.run {
            device
                .actor
                .do_send(DeviceMsg::UpdateConfig(Box::new(device.cfg.clone())));
            run.cfg_version += 1;
            device.sync_entities(self.press_and_hold).await
        } else {
            let started = self.start_again(&old.id).await;
            let synced = match self.devices.get(old.id.as_str()) {
                Some(device) => device.sync_entities(self.press_and_hold).await,
                None => Ok(()),
            };
            // The first error.
            started.and(synced)
        };
        if let Some(device) = self.devices.get(old.id.as_str()).filter(|_| lacks_learned) {
            let learned = device.cfg.clone();
            self.store_learned(&learned).await;
        }
        result
    }

    /// The stored receiver lacks a learned value that `learned`, the receiver in memory, has: the
    /// stored receiver takes it with [`DeviceConfig::keep_learned`]. The store change that
    /// follows has the values of the memory, so [`Self::updated`] ends there. A failed write is
    /// logged: the memory keeps the value, and the next found value or setup stores it.
    async fn store_learned(&self, learned: &DeviceConfig) {
        info!("[{}] storing the learned values again", learned.name);
        let update = |stored: &mut DeviceConfig| {
            stored.keep_learned(learned);
        };
        if let Err(e) = self.store.update(&learned.id, update).await {
            warn!("Saving the configuration failed: {e}");
        }
    }

    /// Start the receiver with `key` again for a setup, if it has no actor (see
    /// [`crate::panics`]): with the configuration in memory and new restarts. A running receiver
    /// or a key that is not configured changes nothing. So a setup that comes both as a
    /// [`HostRequest::StartAgain`] and as a store change starts the receiver once.
    async fn start_again(&mut self, key: &str) -> Result<(), Error> {
        let Some(device) = self.devices.get_mut(key).filter(|d| d.run.is_none()) else {
            return Ok(());
        };
        device.restarts = Restarts::default();
        info!(
            "[{}] starting the receiver again for a setup",
            device.cfg.name
        );
        self.restart(key).await
    }

    /// Add a receiver with a new actor. A receiver with an empty id is skipped: a setup stores
    /// it again with a new id.
    ///
    /// # Errors
    ///
    /// An error of the library. Then the receiver is not added, and no actor runs.
    async fn add(&mut self, cfg: DeviceConfig) -> Result<(), Error> {
        if cfg.id.is_empty() {
            warn!("[{}] skipped: its id is empty", cfg.name);
            return Ok(());
        }
        let handle = self.integration.add_device(&cfg.id).await?;
        // Right after the device was added, before its entities: a Remote can start to use the
        // device as soon as it has an entity.
        let wanted = handle.wanted();
        // Commands wait in the queue until the actor runs.
        let channel = mpsc::unbounded_channel();
        let actor = DeviceAddr::new(channel.0.clone());
        let entities = match add_entities(&handle, &cfg, &actor, self.press_and_hold).await {
            Ok(entities) => entities,
            Err(e) => {
                let _ = handle.remove().await;
                return Err(e);
            }
        };
        let (entities, _) = watch::channel(entities);
        let mut device = Device {
            cfg,
            actor,
            handle,
            entities,
            run: None,
            restarts: Restarts::default(),
            repeat_shuffle: false,
        };
        let run = self.run_device(&device, wanted, channel);
        let key = run.key.clone();
        device.run = Some(run);
        self.devices.insert(key, device);
        Ok(())
    }

    /// Remove a receiver: remove it from the library, then stop its link and its actor. So a
    /// command handler rarely meets a stopped actor. A key that is not configured changes nothing.
    async fn remove(&mut self, key: &str) -> Result<(), Error> {
        let Some(mut device) = self.devices.remove(key) else {
            return Ok(());
        };
        let result = device.handle.remove().await;
        device.end_run();
        result
    }

    /// Start an actor and a link for `device`, with a new key instance, on the new channel
    /// `(tx, rx)`. [`Device::actor`] then sends to `tx`, the actor reads `rx`, and its own address
    /// is a weak sender of `tx`: all three use the same channel. The link gets `wanted`, see
    /// [`DeviceLink::new`]. A panic of the actor or the link goes to [`Self::panicked`].
    fn run_device(
        &self,
        device: &Device,
        wanted: Wanted,
        (tx, rx): (
            mpsc::UnboundedSender<DeviceMsg>,
            mpsc::UnboundedReceiver<DeviceMsg>,
        ),
    ) -> Run {
        let me = tx.downgrade();
        device.actor.repoint(tx);
        let key: Arc<str> = device.cfg.id.as_str().into();
        let (sink, events) = EventSink::channel(self.reports.clone());
        let start = ActorStart {
            key: key.clone(),
            cfg: device.cfg.clone(),
            sink,
            me,
            repeat_shuffle: device.repeat_shuffle,
        };
        let actor = (self.make_actor)(start, rx);
        self.panic_report(&key).spawn_local(Part::Actor, actor);
        let link = DeviceLink::new(
            device.handle.clone(),
            wanted,
            device.entities.subscribe(),
            device.actor.clone(),
            events,
        );
        let link = self.panic_report(&key).spawn_local(Part::Link, link.run());
        Run {
            key,
            // The first version of the actor.
            cfg_version: 0,
            link,
        }
    }

    /// The report of the panics of the actor or link that gets the key instance `key`.
    fn panic_report(&self, key: &Arc<str>) -> PanicReport {
        PanicReport::new(key.clone(), self.panics.clone())
    }

    /// The actor or the link of a receiver panicked: stop what is left of both, and restart the
    /// receiver with a new actor and link. At most [`RESTARTS`] restarts in [`RESTART_WINDOW`];
    /// after a panic past that limit, the receiver stays unreachable until a setup of it is saved,
    /// see [`Self::start_again`], or the driver restarts.
    async fn panicked(&mut self, panicked: Panicked) -> Result<(), Error> {
        let Panicked { key, part } = panicked;
        // From the actor or link of a removed receiver, or of one that was restarted. A receiver
        // without an actor has stopped both already: the other one can panic at its stop.
        let Some(device) = self
            .devices
            .get_mut(&*key)
            .filter(|d| d.run.as_ref().is_some_and(|r| Arc::ptr_eq(&r.key, &key)))
        else {
            return Ok(());
        };
        // On the sender of the old actor, before the restart points the address to the new one.
        device.end_run();
        let minutes = RESTART_WINDOW.as_secs() / 60;
        let Some(count) = device.restarts.add(tokio::time::Instant::now()) else {
            error!(
                "[{}] the {part} panicked after {RESTARTS} restarts in {minutes} min: the \
                 receiver stays unreachable until a setup of it is saved or the driver restarts",
                device.cfg.name
            );
            return device
                .handle
                .set_connection(DeviceConnection::Unreachable)
                .await;
        };
        error!(
            "[{}] the {part} panicked: restarting the receiver, restart {count} of {RESTARTS} \
             in {minutes} min",
            device.cfg.name
        );
        self.restart(&key).await
    }

    /// Start a new actor and link for the receiver with `key`, with the configuration in memory,
    /// see [`Self::run_device`]. The entities stay, and the address of their handlers sends to
    /// the new actor. The caller has stopped the old actor and link.
    async fn restart(&mut self, key: &str) -> Result<(), Error> {
        let Some(device) = self.devices.get(key) else {
            return Ok(());
        };
        debug_assert!(device.run.is_none(), "the old actor and link are stopped");
        let wanted = device.handle.wanted();
        let shown = connection(DeviceStatus::Disconnected, wanted.get());
        // From here on, messages wait in the queue of the new actor.
        let run = self.run_device(device, wanted, mpsc::unbounded_channel());
        let Some(device) = self.devices.get_mut(key) else {
            return Ok(());
        };
        device.run = Some(run);
        // The new actor sends no status at its start, so the library still shows the connection
        // of the old link. The new link task first runs after this call returns or waits. After
        // a connect it shows `Connected` with the next changes of the actor, or at the end of
        // `CONNECTED_HOLD`. A failed connect of a wanted receiver shows `Unreachable`, as
        // `shown` does.
        match shown {
            Some(shown) => device.handle.set_connection(shown).await,
            None => Ok(()),
        }
    }

    /// Take the values that the actor found on the receiver, change the entities to match, and
    /// store the values.
    async fn config_changed(&mut self, changed: ConfigChanged) -> Result<(), Error> {
        let ConfigChanged { key, version, cfg } = changed;
        // From the actor of a removed or restarted receiver, or the old actor of a receiver
        // without an actor (its link panicked past the restart limit).
        let Some((device, cfg_version)) = self.devices.get_mut(&*key).and_then(|d| {
            let run = d.run.as_ref().filter(|r| Arc::ptr_eq(&r.key, &key))?;
            let cfg_version = run.cfg_version;
            Some((d, cfg_version))
        }) else {
            return Ok(());
        };
        let found = *cfg;
        // A configuration from before the newest `UpdateConfig` counts only in part.
        let current = version == cfg_version;
        let mut learned = device.cfg.clone();
        let Some(new_entities) = learned.take_found(found.clone(), current) else {
            return Ok(());
        };
        // A receiver that fails the check is not read back as it is, so it is not stored.
        if let Err(e) = learned.check() {
            warn!("[{}] found values not saved: {e}", device.cfg.name);
            return Ok(());
        }
        info!("[{}] saving what the receiver reported", learned.name);
        let before = std::mem::replace(&mut device.cfg, learned);
        let result = if new_entities {
            device.sync_entities(self.press_and_hold).await
        } else {
            Ok(())
        };
        let update = |stored: &mut DeviceConfig| store_found(stored, &before, found, current);
        if let Err(e) = self.store.update(&key, update).await {
            warn!("Saving the configuration failed: {e}");
        }
        result
    }

    /// The running actor of a receiver reports that its media player must list the `repeat` and
    /// `shuffle` features (`listed`), or must not list them: keep the value and give the media
    /// player its definition. The entity keeps its attributes and its subscriptions. A report of
    /// another key instance is dropped, as in [`Self::config_changed`].
    async fn repeat_shuffle_changed(&mut self, key: &Arc<str>, listed: bool) -> Result<(), Error> {
        let Some(device) = self
            .devices
            .get_mut(&**key)
            .filter(|d| d.run.as_ref().is_some_and(|r| Arc::ptr_eq(&r.key, key)))
        else {
            return Ok(());
        };
        device.repeat_shuffle = listed;
        // A copy: the borrow of the watch value does not last over the call of the library.
        let entities = device.entities.borrow().clone();
        redefine_media_player(&entities, &device.cfg, self.press_and_hold, listed).await
    }

    /// Probe the receiver with `key` through its actor, on a local task: the manager does not
    /// wait for the answer. A receiver that is not configured or has no actor answers
    /// [`HostProbe::NoLink`].
    fn probe(&self, key: &str, reply: oneshot::Sender<HostProbe>) {
        let Some(device) = self.devices.get(key).filter(|d| d.run.is_some()) else {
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
