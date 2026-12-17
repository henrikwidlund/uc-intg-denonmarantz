// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Receivers of the controller: entity states, subscriptions and commands.

use crate::config_store::DeviceConfig;
use crate::controller::{Controller, R2RequestMsg, SendWsMessage};
use crate::device::{
    Command, DenonActor, DeviceAddr, DeviceEvent, DeviceMsg, DeviceStatus, DeviceStopped,
};
use crate::entities::{self, EntityKind, media_player};
use crate::errors::ServiceError;
use crate::logging::RemoteText;
use crate::util::{DeserializeMsgData, return_fut_err};
use actix::{AsyncContext, Context, Handler, ResponseFuture, SpawnHandle};
use bytestring::ByteString;
use denon_marantz::ReceiverIds;
use log::{Level, debug, info, warn};
use serde::Serialize;
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use uc_api::EntityType;
use uc_api::intg::{AvailableIntgEntity, EntityCommand};
use uc_api::ws::EventCategory;

/// Attribute with the playback position in seconds.
const MEDIA_POSITION: &str = "media_position";

/// Attribute that changes with each new position.
const POSITION_UPDATED_AT: &str = "media_position_updated_at";

/// Attribute with the length in seconds. 0 for a live station.
const MEDIA_DURATION: &str = "media_duration";

/// `entity_change` data. Borrows the attributes, so that they are not copied to serialize them.
#[derive(Serialize)]
pub(super) struct EntityChangeRef<'a, A = &'a Map<String, Value>> {
    entity_type: EntityType,
    entity_id: &'a str,
    attributes: A,
}

/// `entity_change` data of a cached entity, see [`cached_change`]. Only a counted position makes a
/// copy of the attributes.
pub(super) type CachedChange<'a> = EntityChangeRef<'a, Cow<'a, Map<String, Value>>>;

/// `entity_change` event, the same as [`uc_api::ws::WsMessage::event`] gives.
#[derive(Serialize)]
struct EntityChangeEvent<T> {
    kind: &'static str,
    msg: &'static str,
    cat: EventCategory,
    ts: jiff::Timestamp,
    msg_data: T,
}

/// Start size of the text of an event, in bytes.
const EVENT_CAPACITY: usize = 512;

/// Serialize an `entity_change` event once, to send it to each Remote.
fn entity_change_text<T: Serialize>(data: T) -> Option<ByteString> {
    let event = EntityChangeEvent {
        kind: "event",
        msg: "entity_change",
        cat: EventCategory::Entity,
        ts: jiff::Timestamp::now(),
        msg_data: data,
    };
    // Most events fit, so the text is not copied while it grows.
    let mut buf = Vec::with_capacity(EVENT_CAPACITY);
    match serde_json::to_writer(&mut buf, &event) {
        // serde_json writes valid UTF-8, so this does not fail.
        Ok(()) => String::from_utf8(buf).ok().map(Into::into),
        Err(e) => {
            warn!("entity_change serialize error: {e}");
            None
        }
    }
}

/// What makes [`Controller::update_connections`] run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ConnectTrigger {
    /// A Remote woke up or sent `connect`, or a setup ended. A used device is asked to connect
    /// even if it was used before: a connect that waits for its next try starts at once.
    Wake,
    /// A Remote went to standby, sent `disconnect` or ended. Each device that no awake Remote uses
    /// is disconnected, also one that a command connected or that waits for its next try.
    Sleep,
    /// Subscriptions or devices changed.
    Change,
}

/// The longest time that a `get_entity_states` request waits for a connect, see
/// [`Controller::hold_states`].
pub(super) const STATES_WAIT: Duration = Duration::from_secs(2);

/// A `get_entity_states` request that waits for a connect, see [`Controller::hold_states`].
pub(super) struct HeldStates {
    id: u64,
    ws_id: Arc<str>,
    req_id: u32,
    /// The name of the response message.
    msg: &'static str,
    /// Answers the request after [`Controller::states_wait`].
    timer: SpawnHandle,
}

/// What a held `get_entity_states` request waits for from a device, see
/// [`Controller::hold_states`]. A change to `No` outside the handler of the device events does not
/// answer the held requests: their timers do.
///
/// The events of the actor are matched to the connect by their order only. An event of an older
/// connect or disconnect can end the wait early: the answer then has the states from before the
/// connect, and the changes follow as events. A connect that the actor starts by itself, for
/// example a new try after a failed one, is not waited for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Settling {
    /// Nothing.
    No,
    /// The device was asked to connect, and the connect did not end yet.
    Connect,
    /// The connect ended, with or without a connection. The next states of the actor are the
    /// ones of the connect. With a connection they come at once, or after the wait for HEOS: at
    /// most `FIRST_EMIT_LIMIT` of the actor later.
    States,
}

/// One configured receiver.
pub(super) struct Device {
    pub cfg: DeviceConfig,
    pub addr: DeviceAddr,
    pub status: DeviceStatus,
    /// An awake Remote uses the device, see [`Controller::update_connections`].
    pub wanted: bool,
    /// See [`Settling`].
    settling: Settling,
    /// The number of `UpdateConfig` messages sent to the actor.
    cfg_version: u64,
}

impl Device {
    /// Send `cfg` to the actor and count it in `cfg_version`.
    pub fn send_config(&mut self) {
        self.cfg_version += 1;
        self.addr
            .do_send(DeviceMsg::UpdateConfig(Box::new(self.cfg.clone())));
    }
}

/// The configuration of all devices, in [`DeviceConfig::cmp_list_order`]. A free function, so
/// that the caller can use other fields of the controller while it holds the list.
pub(super) fn sorted_configs(devices: &HashMap<Arc<str>, Device>) -> Vec<&DeviceConfig> {
    let mut configs: Vec<&DeviceConfig> = devices.values().map(|d| &d.cfg).collect();
    configs.sort_unstable_by(|a, b| a.cmp_list_order(b));
    configs
}

impl Controller {
    /// Start the actor of a device.
    pub(super) fn add_device(&mut self, cfg: DeviceConfig, ctx: &Context<Self>) {
        let key: Arc<str> = cfg.key().into();
        let addr = DenonActor::new(key.clone(), cfg.clone(), ctx.address().recipient()).start();
        // Remove first: `insert` keeps the old key, and events are matched by the key instance.
        if let Some(old) = self.devices.remove(&*key) {
            old.addr.do_send(DeviceMsg::Stop);
        }
        self.devices.insert(
            key,
            Device {
                cfg,
                addr,
                status: DeviceStatus::Disconnected,
                wanted: false,
                settling: Settling::No,
                cfg_version: 0,
            },
        );
    }

    /// The configured receiver with `ids`, see [`DeviceConfig::same_receiver`]. A receiver with
    /// an empty id is never found.
    pub(super) fn find_device(&self, ids: ReceiverIds<'_>) -> Option<&DeviceConfig> {
        self.devices
            .values()
            .map(|d| &d.cfg)
            .find(|cfg| cfg.same_receiver(ids) == Some(true))
    }

    /// True if the key belongs to the running actor of the device.
    fn is_current(&self, key: &Arc<str>) -> bool {
        self.devices
            .get_key_value(&**key)
            .is_some_and(|(k, _)| Arc::ptr_eq(k, key))
    }

    /// Stop the actor of a device and forget the cached states of its entities.
    pub(super) fn remove_device(&mut self, key: &str) -> Option<DeviceConfig> {
        let device = self.devices.remove(key)?;
        device.addr.do_send(DeviceMsg::Stop);
        self.entities
            .retain(|id, _| EntityKind::parse(id).is_none_or(|(k, _)| k != key));
        Some(device.cfg)
    }

    /// Save the configuration of all devices without waiting for the disk.
    pub(super) fn queue_devices(&mut self) -> Result<(), ServiceError> {
        self.store.queue_devices(&sorted_configs(&self.devices))?;
        Ok(())
    }

    /// The entity definitions of all receivers, only of `entity_type` if it is given, in the
    /// order of [`send_order`].
    pub(super) fn available_entities(
        &self,
        entity_type: Option<EntityType>,
    ) -> Vec<AvailableIntgEntity> {
        let devices = &self.devices;
        let mut list: Vec<AvailableIntgEntity> = devices
            .values()
            .flat_map(|d| {
                EntityKind::all(&d.cfg)
                    .filter(|k| entity_type.is_none_or(|t| k.entity_type() == t))
                    .map(|k| entities::definition(&d.cfg, k))
            })
            .collect();
        list.sort_unstable_by(|a, b| send_order(devices, &a.entity_id, &b.entity_id));
        list
    }

    /// The ids of all entities of all receivers.
    fn all_entity_ids(&self) -> Vec<String> {
        self.devices
            .iter()
            .flat_map(|(key, d)| EntityKind::all(&d.cfg).map(|k| k.entity_id(key)))
            .collect()
    }

    /// States of the subscribed entities, or of all entities without subscriptions. The entities
    /// of the answer leave the missed list of the Remote.
    ///
    /// At the first read of a session, the receivers send the position of now, see
    /// [`Self::refresh_positions`]: a new session without `connect` has the cached position with
    /// an old time. The answer has the cached position of a playing media player counted on to
    /// now, see [`count_on_position`]. The cache keeps the pair of the actor.
    pub(super) fn entity_states(&mut self, ws_id: &str) -> Vec<CachedChange<'_>> {
        let mut first_read = false;
        if let Some(session) = self.sessions.get_mut(ws_id) {
            first_read = !session.read_states;
            session.read_states = true;
            session.read_all = !session.has_subscriptions();
            if session.read_all || session.subscribe_all {
                session.missed.clear();
            } else {
                let subscribed = &session.subscribed_entities;
                session.missed.retain(|id| !subscribed.contains(id));
            }
        }
        if first_read {
            self.refresh_positions(ws_id);
        }
        let session = self.sessions.get(ws_id);
        let now = jiff::Timestamp::now();
        let mut states: Vec<CachedChange<'_>> = self
            .entities
            .iter()
            .filter(|(id, _)| session.is_none_or(|s| !s.has_subscriptions() || s.subscribed(id)))
            .filter_map(|(id, attrs)| cached_change(id, attrs, now))
            .collect();
        let devices = &self.devices;
        states.sort_unstable_by(|a, b| send_order(devices, a.entity_id, b.entity_id));
        states
    }

    /// True if a `get_entity_states` request of the Remote must be held: the Remote waits for a
    /// receiver, or an older request of it is held, so that the answers keep their order.
    pub(super) fn must_hold_states(&self, ws_id: &str) -> bool {
        self.waits_for_states(ws_id) || self.held_states.iter().any(|held| &*held.ws_id == ws_id)
    }

    /// True if a receiver that the Remote uses was asked to connect and its states did not come
    /// yet.
    fn waits_for_states(&self, ws_id: &str) -> bool {
        self.sessions.get(ws_id).is_some_and(|session| {
            self.devices
                .iter()
                .any(|(key, device)| device.settling != Settling::No && session.uses(key))
        })
    }

    /// Answer `get_entity_states` with [`Self::entity_states`].
    pub(super) fn send_states(
        &mut self,
        ws_id: &str,
        req_id: u32,
        msg: &str,
    ) -> Result<(), ServiceError> {
        let text = {
            let states = self.entity_states(ws_id);
            let text = super::response_text(req_id, msg, &states)?;
            for state in &states {
                log_position(ws_id, state.entity_id, &state.attributes, "answer");
            }
            text
        };
        self.send_r2_response(SendWsMessage::Text(text), ws_id);
        Ok(())
    }

    /// Keep a `get_entity_states` request until each receiver that the Remote uses sent its
    /// states after the end of its connect, with or without a connection, or until
    /// [`Controller::states_wait`] is over. The answer then has the states of the connection.
    ///
    /// Only a Remote with subscriptions uses a receiver. A Remote that reads the states before it
    /// subscribes gets its answer at once: the receiver connects when it subscribes.
    ///
    /// Without this, the answer has all entities as unavailable, and one `entity_change` event
    /// per entity follows right after it. The Remote can lose these events while it is busy, for
    /// example after a driver update: the entities then stay unavailable.
    ///
    /// While its request is held, the Remote gets no `entity_change` event for a change of a
    /// receiver that it waits for: the answer has the states. A later request of the Remote waits
    /// behind a held one, see [`Self::must_hold_states`].
    ///
    /// A Remote that goes to standby while its request is held gets the answer in standby.
    pub(super) fn hold_states(
        &mut self,
        ws_id: Arc<str>,
        req_id: u32,
        msg: &'static str,
        ctx: &mut Context<Self>,
    ) {
        self.last_held = self.last_held.wrapping_add(1);
        let id = self.last_held;
        let timer = ctx.run_later(self.states_wait, move |act, ctx| {
            act.states_wait_over(id, ctx);
        });
        debug!("[{ws_id}] get_entity_states waits for the receiver");
        self.held_states.push(HeldStates {
            id,
            ws_id,
            req_id,
            msg,
            timer,
        });
    }

    /// Answer the held `get_entity_states` requests of the Remotes that do not wait for a
    /// receiver any more, oldest first.
    fn release_states(&mut self, ctx: &mut Context<Self>) {
        let mut i = 0;
        while i < self.held_states.len() {
            if self.waits_for_states(&self.held_states[i].ws_id) {
                i += 1;
                continue;
            }
            // `remove` keeps the order of the other requests.
            let held = self.held_states.remove(i);
            ctx.cancel_future(held.timer);
            self.answer_held(&held);
        }
    }

    /// The wait of the held request `id` is over: the receivers that its Remote uses are not
    /// waited for any more, and the request is answered.
    fn states_wait_over(&mut self, id: u64, ctx: &mut Context<Self>) {
        let Some(held) = self.held_states.iter().find(|held| held.id == id) else {
            return;
        };
        debug!("[{}] get_entity_states waited long enough", held.ws_id);
        if let Some(session) = self.sessions.get(&*held.ws_id) {
            for (key, device) in &mut self.devices {
                if device.settling != Settling::No && session.uses(key) {
                    device.settling = Settling::No;
                }
            }
        }
        self.release_states(ctx);
    }

    /// Answer a held request. An answer that cannot be built is only logged.
    fn answer_held(&mut self, held: &HeldStates) {
        // The Remote is gone.
        if !self.sessions.contains_key(&*held.ws_id) {
            return;
        }
        if let Err(e) = self.send_states(&held.ws_id, held.req_id, held.msg) {
            warn!("[{}] get_entity_states not answered: {e}", held.ws_id);
        }
    }

    /// Forget the held `get_entity_states` requests of a Remote that is gone.
    pub(super) fn drop_held_states(&mut self, ws_id: &str, ctx: &mut Context<Self>) {
        self.held_states.retain(|held| {
            let keep = &*held.ws_id != ws_id;
            if !keep {
                ctx.cancel_future(held.timer);
            }
            keep
        });
    }

    /// Subscribe a Remote to entities, and send only the states that it does not have. One event
    /// per entity can fill the event queue of the Remote, and the Remote then closes the
    /// connection.
    ///
    /// `None` means all entities, also the entities that come later. An empty list means none.
    /// The sent state has the cached position of a playing media player counted on to now, see
    /// [`count_on_position`]. The cache keeps the pair of the actor.
    pub(super) fn subscribe(&mut self, ws_id: &str, entity_ids: Option<Vec<String>>) {
        if entity_ids.as_ref().is_some_and(Vec::is_empty) {
            return;
        }
        let all = entity_ids.is_none();
        match self.sessions.get(ws_id) {
            None => return,
            Some(session) if all && session.subscribe_all => return,
            Some(_) => {}
        }
        let entity_ids = entity_ids.unwrap_or_else(|| self.all_entity_ids());
        let Some(session) = self.sessions.get_mut(ws_id) else {
            return;
        };
        // At the start of a session the Remote reads the states with `get_entity_states` before
        // or after it subscribes. Before: it has all states, and gets only the changes since.
        // After: it gets nothing now. Entities subscribed later get their state.
        let read_all = std::mem::take(&mut session.read_all);
        let mut new = all;
        let mut send = Vec::new();
        for id in entity_ids {
            if session.subscribed(&id) {
                continue;
            }
            new = true;
            let missed = session.missed.remove(&id);
            let send_state = session.read_states && (!read_all || missed);
            if send_state {
                if !all {
                    session.subscribed_entities.insert(id.clone());
                }
                send.push(id);
            } else if !all {
                session.subscribed_entities.insert(id);
            }
        }
        if all {
            session.subscribe_all = true;
            session.subscribed_entities.clear();
        }
        if read_all {
            let (all, subscribed) = (session.subscribe_all, &session.subscribed_entities);
            session.missed.retain(|id| all || subscribed.contains(id));
        }
        let devices = &self.devices;
        send.sort_unstable_by(|a, b| send_order(devices, a, b));
        let now = jiff::Timestamp::now();
        for id in &send {
            if let Some(change) = self
                .entities
                .get(id)
                .and_then(|a| cached_change(id, a, now))
            {
                self.send_entity_change(ws_id, &change, "subscribe");
            }
            // The cached position can have an old time.
            if let Some((key, EntityKind::MediaPlayer)) = EntityKind::parse(id) {
                self.refresh_position(key);
            }
        }
        if new {
            self.update_connections(ConnectTrigger::Change);
        }
    }

    /// Send the cached states of the entities that changed while a Remote was in standby. This
    /// happens mostly if another Remote stayed awake. Sending all entities at each wake-up can fill
    /// the event queue of the Remote.
    ///
    /// Entities that the Remote did not subscribe stay in the list: a Remote that read all states
    /// before it subscribed gets them when it subscribes. The sent state has the cached position of
    /// a playing media player counted on to now, see [`count_on_position`]. The cache keeps the
    /// pair of the actor.
    pub(super) fn send_missed_states(&mut self, ws_id: &str) {
        let Some(session) = self.sessions.get_mut(ws_id) else {
            return;
        };
        if session.standby || session.missed.is_empty() {
            return;
        }
        let (all, subscribed) = (session.subscribe_all, &session.subscribed_entities);
        let mut missed: Vec<String> = session
            .missed
            .extract_if(|id| all || subscribed.contains(id))
            .collect();
        let devices = &self.devices;
        missed.sort_unstable_by(|a, b| send_order(devices, a, b));
        let now = jiff::Timestamp::now();
        for id in &missed {
            if let Some(change) = self
                .entities
                .get(id)
                .and_then(|a| cached_change(id, a, now))
            {
                self.send_entity_change(ws_id, &change, "missed");
            }
        }
    }

    /// Ask each connected receiver that the Remote uses for the media player with the position of
    /// now, see [`RefreshPosition`]. A Remote without subscriptions reads all entities: all
    /// connected receivers are asked. The cached position can have an old time when another
    /// Remote kept the receiver connected, and the Remote does not count on from an old time. A
    /// receiver that is not connected sends its states after its connect. A pair that gives the
    /// Remote nothing new is not sent, see [`same_position`]: for example a pair with the start of
    /// the cached pair, which a send of the cache counts on, see [`count_on_position`]. A Remote
    /// with nothing missed gets the counted pair in the answer to its `get_entity_states` request,
    /// which the Remote sends after each `connect` and `exit_standby`.
    ///
    /// [`RefreshPosition`]: DeviceMsg::RefreshPosition
    pub(super) fn refresh_positions(&self, ws_id: &str) {
        for (_, device) in self.refresh_targets(ws_id) {
            device.addr.do_send(DeviceMsg::RefreshPosition);
        }
    }

    /// The receivers that [`Self::refresh_positions`] asks: the connected receivers that the
    /// Remote uses, or all connected receivers for a Remote without subscriptions.
    fn refresh_targets<'a>(&'a self, ws_id: &str) -> impl Iterator<Item = (&'a str, &'a Device)> {
        let session = self.sessions.get(ws_id);
        let all = session.is_some_and(|s| !s.has_subscriptions());
        self.devices.iter().filter_map(move |(key, device)| {
            let used = all || session.is_some_and(|s| s.uses(key));
            (used && device.status == DeviceStatus::Connected).then_some((&**key, device))
        })
    }

    /// Ask the receiver `key` for the media player with the position of now, if it is connected.
    /// See [`Self::refresh_positions`].
    fn refresh_position(&self, key: &str) {
        if let Some(device) = self.devices.get(key)
            && device.status == DeviceStatus::Connected
        {
            device.addr.do_send(DeviceMsg::RefreshPosition);
        }
    }

    /// `None` means all entities. An empty list means none.
    pub(super) fn unsubscribe(&mut self, ws_id: &str, entity_ids: Option<&[String]>) {
        if entity_ids.is_some_and(<[String]>::is_empty) {
            return;
        }
        // Some entities of all: the others stay subscribed, but not the entities that come later.
        let expand =
            entity_ids.is_some() && self.sessions.get(ws_id).is_some_and(|s| s.subscribe_all);
        let all_ids = if expand {
            self.all_entity_ids()
        } else {
            Vec::new()
        };
        let Some(session) = self.sessions.get_mut(ws_id) else {
            return;
        };
        session.subscribe_all = false;
        match entity_ids {
            None => session.subscribed_entities.clear(),
            Some(ids) => {
                session.subscribed_entities.extend(all_ids);
                for id in ids {
                    session.subscribed_entities.remove(id);
                }
            }
        }
        self.update_connections(ConnectTrigger::Change);
    }

    /// Connect the devices that an awake Remote uses, and disconnect the others. A device is used
    /// if the Remote subscribed one of its entities. See [`ConnectTrigger`].
    pub(super) fn update_connections(&mut self, trigger: ConnectTrigger) {
        let sessions = &self.sessions;
        for (key, device) in &mut self.devices {
            let wanted = sessions.values().any(|s| s.awake() && s.uses(key));
            if wanted {
                if trigger == ConnectTrigger::Wake || !device.wanted {
                    device.addr.do_send(DeviceMsg::Connect);
                    // A connected device keeps its value: its states can still be on the way.
                    if device.status != DeviceStatus::Connected {
                        device.settling = Settling::Connect;
                    }
                }
            } else {
                device.settling = Settling::No;
                if trigger == ConnectTrigger::Sleep
                    || device.wanted
                    || device.status != DeviceStatus::Disconnected
                {
                    // A command can connect a device that is not used, see `entity_command`.
                    debug!("[{}] not in use, disconnecting", device.cfg.name);
                    device.addr.do_send(DeviceMsg::Disconnect);
                }
            }
            device.wanted = wanted;
        }
    }

    /// Forget the cached states of entities that a receiver does not have any more, for example
    /// after the connection mode changed. The subscriptions stay: only the Remote changes them.
    pub(super) fn purge_entities(&mut self) {
        let devices = &self.devices;
        let keep = |id: &str| {
            EntityKind::parse(id).is_some_and(|(key, kind)| {
                devices
                    .get(key)
                    .is_some_and(|d| EntityKind::all(&d.cfg).any(|k| k == kind))
            })
        };
        self.entities.retain(|id, _| keep(id));
        self.update_connections(ConnectTrigger::Change);
    }

    pub(super) fn entity_command(
        &self,
        msg: R2RequestMsg,
    ) -> ResponseFuture<Result<Option<ByteString>, ServiceError>> {
        let req_id = msg.req_id;
        let command: EntityCommand = match msg.deserialize() {
            Ok(c) => c,
            Err(e) => return_fut_err!(e.into()),
        };
        let addr = match self.device_for(&command.entity_id) {
            Ok(v) => v,
            Err(e) => return_fut_err!(e),
        };
        // The Remote subscribes the entities it uses. The command still runs: the receiver
        // connects for it.
        if let Some((key, _)) = EntityKind::parse(&command.entity_id)
            && !self.sessions.values().any(|s| s.uses(key))
        {
            warn!(
                "command for {}, but no Remote subscribed an entity of this receiver",
                command.entity_id
            );
        }
        let (addr, kind) = addr;
        if kind.entity_type() != command.entity_type {
            return_fut_err!(ServiceError::BadRequest(format!(
                "Invalid entity type for {}",
                command.entity_id
            )));
        }
        // A command that the parse refuses does not reach the actor. The deadline starts here.
        let params = command.params.unwrap_or_default();
        let parsed = match entities::command::EntityCommand::from_api(kind, &command.cmd_id, params)
        {
            Ok(cmd) => Command::from_entity(cmd),
            Err(e) => Err((Cow::Owned(command.cmd_id), e)),
        };
        // The actor answers by the deadline, so this wait needs no timeout. It logs each error.
        let request = match parsed {
            Ok(msg) => Ok(addr.send(msg)),
            Err((name, e)) => {
                entities::command::log_refused(&name, &command.entity_id, &e);
                Err(e)
            }
        };
        let entity_id = command.entity_id;
        Box::pin(async move {
            let result = match request {
                Ok(request) => request.await,
                Err(e) => Ok(Err(e)),
            };
            command_answer(&entity_id, result)?;
            Ok(Some(command_ok_text(req_id)))
        })
    }

    /// The actor and the entity kind of an entity id. The id is text from the Remote. An id that
    /// is found here has only known parts and the key of a configured receiver.
    fn device_for(&self, entity_id: &str) -> Result<(DeviceAddr, EntityKind), ServiceError> {
        let unknown =
            || ServiceError::NotFound(format!("Unknown entity: {}", RemoteText(entity_id)));
        let (key, kind) = EntityKind::parse(entity_id).ok_or_else(unknown)?;
        let device = self.devices.get(key).ok_or_else(unknown)?;
        Ok((device.addr.clone(), kind))
    }

    fn send_entity_change(&self, ws_id: &str, change: &CachedChange<'_>, via: &str) {
        if let Some(text) = entity_change_text(change) {
            log_position(ws_id, change.entity_id, &change.attributes, via);
            self.send_r2_msg(SendWsMessage::Text(text), ws_id);
        }
    }

    /// Store changed attributes and send them to the subscribed Remotes. With `start_pending`,
    /// a value that is not known does not replace a known one, see [`entities::keep_known`].
    fn apply_changes(
        &mut self,
        key: &str,
        updates: Vec<(EntityKind, Map<String, Value>)>,
        start_pending: bool,
    ) {
        // Late event of a removed device.
        let Some(device) = self.devices.get(key) else {
            return;
        };
        let settling = device.settling != Settling::No;
        let mut entity_id = String::new();
        for (kind, mut attrs) in updates {
            entity_id.clear();
            kind.write_entity_id(key, &mut entity_id);
            // A Remote that read all states and did not subscribe yet also needs the changes.
            let wanted = self
                .sessions
                .values()
                .any(|s| s.read_all || s.subscribed(&entity_id));
            let known = if let Some(cache) = self.entities.get(&entity_id) {
                if start_pending {
                    entities::keep_known(kind, cache, &mut attrs);
                }
                keep_changes(kind, cache, &mut attrs);
                true
            } else {
                stamp_first_position(&mut attrs);
                false
            };
            if wanted && !attrs.is_empty() {
                self.send_changes(kind, &entity_id, &attrs, settling);
            }
            if !known {
                self.entities.insert(entity_id.clone(), attrs);
            } else if !attrs.is_empty()
                && let Some(cache) = self.entities.get_mut(&entity_id)
            {
                cache.append(&mut attrs);
            }
        }
    }

    /// Send `entity_change` with the changed attributes `attrs` to the Remotes that subscribed
    /// the entity. The message is serialized once.
    ///
    /// `settling`: the device of the entity is waited for, see [`Settling`]. A Remote with a held
    /// `get_entity_states` request then gets no event: its answer has the state.
    fn send_changes(
        &mut self,
        kind: EntityKind,
        entity_id: &str,
        attrs: &Map<String, Value>,
        settling: bool,
    ) {
        // A Remote in standby gets the state when it wakes up. A Remote that read all states and
        // did not subscribe yet gets it when it subscribes.
        for session in self.sessions.values_mut() {
            let subscribed = session.subscribed(entity_id);
            if ((session.standby && subscribed) || (session.read_all && !subscribed))
                && !session.missed.contains(entity_id)
            {
                session.missed.insert(entity_id.to_owned());
            }
        }
        let held = &self.held_states;
        let mut targets = self
            .sessions
            .iter()
            .filter(|(ws_id, s)| {
                !s.standby
                    && s.subscribed(entity_id)
                    && !(settling && held.iter().any(|held| held.ws_id == **ws_id))
            })
            .map(|(ws_id, _)| &**ws_id)
            .peekable();
        if targets.peek().is_none() {
            return;
        }
        let Some(text) = entity_change_text(EntityChangeRef {
            entity_type: kind.entity_type(),
            entity_id,
            attributes: attrs,
        }) else {
            return;
        };
        for target in targets {
            log_position(target, entity_id, attrs, "change");
            self.send_r2_msg(SendWsMessage::Text(text.clone()), target);
        }
    }
}

/// Log the media player position and its time that go to the Remote `ws_id`, with the state. Only
/// a message with `media_position_updated_at` is logged. A position or state that is not sent
/// shows as `-`. `via` says how it goes: `change` (event), `subscribe` or `missed` (event with the
/// cached state) or `answer` (`get_entity_states`). For `answer`, `subscribe` and `missed` the
/// position is counted on, see [`count_on_position`], so the logged pair can differ from the
/// cache.
fn log_position(ws_id: &str, entity_id: &str, attrs: &Map<String, Value>, via: &str) {
    if !log::log_enabled!(Level::Debug) {
        return;
    }
    let Some(time) = attrs.get(POSITION_UPDATED_AT) else {
        return;
    };
    let shown = |name| {
        attrs
            .get(name)
            .map_or_else(|| "-".to_owned(), Value::to_string)
    };
    let (position, state) = (shown(MEDIA_POSITION), shown("state"));
    debug!("[{ws_id}] {entity_id} position {position} at {time}, state {state} ({via})");
}

/// The answer to an entity command. A command that was not done and that the user can send again
/// is answered OK, see [`ServiceError::answers_ok`]. The parse or the actor logged the error. A
/// command for a stopped actor (the receiver was removed) is answered OK with a line in the log,
/// as the command handlers do.
fn command_answer(
    entity_id: &str,
    result: Result<Result<(), ServiceError>, DeviceStopped>,
) -> Result<(), ServiceError> {
    match result {
        Err(DeviceStopped) => {
            info!("command for {entity_id} not done: the receiver was removed");
            Ok(())
        }
        Ok(Err(e)) if e.answers_ok() => Ok(()),
        Ok(other) => other,
    }
}

/// The text of the OK answer to an entity command, the same as
/// [`uc_api::ws::WsMessage::response`] gives with `WsResultMsgData::new("OK", "Command sent")`.
/// It is written as text, so no JSON value tree is built.
fn command_ok_text(req_id: u32) -> ByteString {
    format!(
        r#"{{"kind":"resp","req_id":{req_id},"msg":"result","code":200,"msg_data":{{"code":"OK","message":"Command sent"}}}}"#
    )
    .into()
}

/// Keep only the attributes in `attrs` that differ from the cache. The caller sends them and
/// then moves them into the cache.
///
/// A `media_position` of the media player goes out with its `media_position_updated_at`. The time
/// comes from the actor; a position without a time gets the time of now. A position that gives
/// the Remote nothing new is not sent, see [`same_position`]. Without a position, the time is
/// taken out: the Remote counts on from the position and time that it has. When the state
/// becomes `PLAYING` without a position, the cached position goes out with the time of now, see
/// [`restamp_position`].
///
/// An entity that is not the media player or the remote keeps its `state` when another attribute
/// differs. The state of a select, sensor or number shows only if the receiver answers. It
/// changes seldom, so a Remote that lost that one event gets the state with the next value. A
/// switch has only its state.
fn keep_changes(kind: EntityKind, cache: &Map<String, Value>, attrs: &mut Map<String, Value>) {
    let with_state = !matches!(kind, EntityKind::MediaPlayer | EntityKind::Remote);
    let player = kind == EntityKind::MediaPlayer;
    if player && !attrs.contains_key(MEDIA_POSITION) && starts_playing(cache, attrs) {
        restamp_position(cache, attrs);
    }
    let position = player && attrs.contains_key(MEDIA_POSITION) && !same_position(cache, attrs);
    let mut same_state = false;
    let mut other_changed = false;
    attrs.retain(|name, value| {
        if name == POSITION_UPDATED_AT {
            if position && value.is_null() {
                *value = media_player::position_timestamp().into();
            }
            return position;
        }
        if player && name == MEDIA_POSITION {
            return position;
        }
        let changed = cache.get(name.as_str()) != Some(&*value);
        if with_state && name == "state" {
            // Decided below.
            same_state = !changed;
            return true;
        }
        other_changed |= changed;
        changed
    });
    if same_state && !other_changed {
        attrs.remove("state");
    }
}

/// True if the state in `attrs` is `PLAYING` and the cached state is not.
fn starts_playing(cache: &Map<String, Value>, attrs: &Map<String, Value>) -> bool {
    attrs.get("state").and_then(Value::as_str) == Some("PLAYING")
        && cache.get("state").and_then(Value::as_str) != Some("PLAYING")
}

/// Put the cached position into `attrs` without a time, so that it goes out with the time of now.
/// The Remote then counts on from now, not from the old time of a pair that it did not count on.
/// Nothing is put in if the cache has no position or no time.
fn restamp_position(cache: &Map<String, Value>, attrs: &mut Map<String, Value>) {
    if let Some(position) = cache.get(MEDIA_POSITION)
        && cache.contains_key(POSITION_UPDATED_AT)
    {
        attrs.insert(MEDIA_POSITION.to_owned(), position.clone());
        attrs.insert(POSITION_UPDATED_AT.to_owned(), Value::Null);
    }
}

/// True if the position in `attrs` gives the Remote nothing new against the cache. The cache has
/// the pair of the actor. Each Remote has the cached pair, or a counted pair with the same start,
/// see [`count_on_position`]. The position is not new if the position and the time are those of
/// the cache, or if there is a cached state, the state and the length are the same as in the
/// cache or left out, and:
/// - while `PLAYING` with a length (counted on), with a time: the position starts at the same
///   time as the cached one (time minus position is the same). The Remote counts on to the same
///   values.
/// - while not counted on (a cached state that is not `PLAYING`, or a length of 0 or no length),
///   with or without a time: the position is the cached position. A new time changes nothing.
/// - while `PLAYING` with a length of 0 or no length, with a time: also a position that starts at
///   the same time as the cached one, as the actor sends for a live station each second.
///
/// Any other position without a time gets the time of now.
fn same_position(cache: &Map<String, Value>, attrs: &Map<String, Value>) -> bool {
    let (Some(time), Some(position)) = (attrs.get(POSITION_UPDATED_AT), attrs.get(MEDIA_POSITION))
    else {
        return false;
    };
    let (Some(cached_time), Some(cached_position)) =
        (cache.get(POSITION_UPDATED_AT), cache.get(MEDIA_POSITION))
    else {
        return false;
    };
    if time.is_string() && time == cached_time && position == cached_position {
        return true;
    }
    let same = |name| {
        attrs
            .get(name)
            .is_none_or(|value| cache.get(name) == Some(value))
    };
    if !same("state") || !same(MEDIA_DURATION) {
        return false;
    }
    let (Some(position), Some(cached_position)) = (position.as_u64(), cached_position.as_u64())
    else {
        return false;
    };
    let Some(state) = cache.get("state").and_then(Value::as_str) else {
        return false;
    };
    let playing = state == "PLAYING";
    // The length of `attrs` is the cached one, or left out.
    let counting = playing
        && cache
            .get(MEDIA_DURATION)
            .and_then(Value::as_u64)
            .is_some_and(|length| length > 0);
    let starts_same = |time: &str| {
        cached_time
            .as_str()
            .is_some_and(|cached_time| same_start(time, position, cached_time, cached_position))
    };
    match time {
        Value::String(time) if counting => starts_same(time),
        Value::String(time) => position == cached_position || (playing && starts_same(time)),
        Value::Null => !counting && position == cached_position,
        _ => false,
    }
}

/// True if the pairs (`time`, `position`) and (`cached_time`, `cached_position`) start at the
/// same time: the times differ by exactly the difference of the positions in seconds.
fn same_start(time: &str, position: u64, cached_time: &str, cached_position: u64) -> bool {
    let (Ok(time), Ok(cached_time)) = (
        time.parse::<jiff::Timestamp>(),
        cached_time.parse::<jiff::Timestamp>(),
    ) else {
        return false;
    };
    let (Ok(secs), Ok(cached_secs)) = (i64::try_from(position), i64::try_from(cached_position))
    else {
        return false;
    };
    time.duration_since(cached_time) == jiff::SignedDuration::from_secs(secs - cached_secs)
}

/// The cached attributes of a playing media player with the position counted on to `now`, in
/// whole seconds, for a send of the cache. After a wake-up the Remote does not count on from an
/// old time: it would show the old position. `elapsed` is the number of whole seconds from
/// `media_position_updated_at` to `now`. The position grows by `elapsed`, and the time by
/// `elapsed` seconds, so the time stays in the last second. Sends in the same second have the
/// same pair, as with the actor. The position stops at the length (`media_duration`), with the
/// time at which it reached the length.
///
/// Only the copy that is sent has the counted pair: the cache keeps the pair of the actor. Both
/// pairs have the same start, see [`same_position`]. A Remote in standby is not marked as missed
/// for a count.
///
/// The cached attributes are returned without a copy when the state is not `PLAYING`, the
/// position is not a whole number of 0 or more, the length is 0 or not there, the time is not a
/// valid text, the time is not at least 1 s before `now`, or the position is at or after the
/// length.
fn count_on_position(
    attrs: &Map<String, Value>,
    now: jiff::Timestamp,
) -> Cow<'_, Map<String, Value>> {
    match counted_pair(attrs, now) {
        Some((position, time)) => {
            let mut counted = attrs.clone();
            // Both attributes are there: `counted_pair` read them.
            if let Some(value) = counted.get_mut(MEDIA_POSITION) {
                *value = position.into();
            }
            if let Some(value) = counted.get_mut(POSITION_UPDATED_AT) {
                *value = media_player::position_text(time).into();
            }
            Cow::Owned(counted)
        }
        None => Cow::Borrowed(attrs),
    }
}

/// The counted position and time of [`count_on_position`], or `None` if nothing is counted.
fn counted_pair(
    attrs: &Map<String, Value>,
    now: jiff::Timestamp,
) -> Option<(u64, jiff::Timestamp)> {
    if attrs.get("state").and_then(Value::as_str) != Some("PLAYING") {
        return None;
    }
    let position = attrs.get(MEDIA_POSITION).and_then(Value::as_u64)?;
    let duration = attrs
        .get(MEDIA_DURATION)
        .and_then(Value::as_u64)
        .filter(|&duration| duration > 0)?;
    let time = attrs
        .get(POSITION_UPDATED_AT)
        .and_then(Value::as_str)
        .and_then(|text| text.parse::<jiff::Timestamp>().ok())?;
    // `as_secs` rounds toward zero: whole seconds rounded down for a time in the past.
    let elapsed = u64::try_from(now.duration_since(time).as_secs()).ok()?;
    let step = if position.saturating_add(elapsed) >= duration {
        // Also 0 when the position is at or after the length.
        duration.saturating_sub(position)
    } else {
        elapsed
    };
    if step == 0 {
        return None;
    }
    let new_time = time
        .checked_add(jiff::SignedDuration::from_secs(i64::try_from(step).ok()?))
        .ok()?;
    Some((position.saturating_add(step), new_time))
}

/// The first attributes of an entity: a position without a time gets the time of now, so that
/// the Remote counts on from the start.
fn stamp_first_position(attrs: &mut Map<String, Value>) {
    if attrs.contains_key(MEDIA_POSITION)
        && let Some(time) = attrs.get_mut(POSITION_UPDATED_AT)
        && time.is_null()
    {
        *time = media_player::position_timestamp().into();
    }
}

/// The order in which entity states are sent: first all media players, then all remotes, then all
/// other entities. Media players and remotes are the most important on the Remote. Inside each
/// group: in the order of [`DeviceConfig::cmp_list_order`], then by entity id, so that the order
/// does not change between calls. The names are read only when the keys differ. A receiver that is
/// not in `devices` comes first. An entity id that does not parse is in the last group.
fn send_order(devices: &HashMap<Arc<str>, Device>, a: &str, b: &str) -> Ordering {
    let (rank_a, key_a) = rank_and_key(a);
    let (rank_b, key_b) = rank_and_key(b);
    rank_a.cmp(&rank_b).then_with(|| {
        if key_a == key_b {
            return a.cmp(b);
        }
        match (devices.get(key_a), devices.get(key_b)) {
            (Some(da), Some(db)) => da.cfg.cmp_list_order(&db.cfg),
            (da, db) => da
                .is_some()
                .cmp(&db.is_some())
                .then_with(|| key_a.cmp(key_b)),
        }
    })
}

/// The rank of an entity in `send_order` and the key of its receiver.
fn rank_and_key(entity_id: &str) -> (u8, &str) {
    match EntityKind::parse(entity_id) {
        Some((key, EntityKind::MediaPlayer)) => (0, key),
        Some((key, EntityKind::Remote)) => (1, key),
        Some((key, _)) => (2, key),
        None => (2, ""),
    }
}

/// `entity_change` data of a cached entity. A media player has its position counted on to
/// `now`, see [`count_on_position`].
fn cached_change<'a>(
    entity_id: &'a str,
    attributes: &'a Map<String, Value>,
    now: jiff::Timestamp,
) -> Option<CachedChange<'a>> {
    let (_, kind) = EntityKind::parse(entity_id)?;
    let attributes = if kind == EntityKind::MediaPlayer {
        count_on_position(attributes, now)
    } else {
        Cow::Borrowed(attributes)
    };
    Some(EntityChangeRef {
        entity_type: kind.entity_type(),
        entity_id,
        attributes,
    })
}

impl Handler<DeviceEvent> for Controller {
    type Result = ();

    fn handle(&mut self, msg: DeviceEvent, ctx: &mut Self::Context) {
        if let DeviceEvent::Changes { key, .. }
        | DeviceEvent::Config { key, .. }
        | DeviceEvent::Status { key, .. } = &msg
            && !self.is_current(key)
        {
            // From a removed or replaced actor.
            return;
        }
        match msg {
            DeviceEvent::Changes {
                key,
                changes,
                start_pending,
            } => {
                self.apply_changes(&key, changes, start_pending);
                if let Some(device) = self.devices.get_mut(&*key)
                    && device.settling == Settling::States
                {
                    device.settling = Settling::No;
                    self.release_states(ctx);
                }
            }
            DeviceEvent::Config { key, version, cfg } => {
                let Some(device) = self.devices.get_mut(&*key) else {
                    return;
                };
                // Sent before the actor got the newest configuration: only what the receiver
                // showed is taken (see `DeviceConfig::take_found`), the rest would undo a setup or
                // the options. The actor learns it again at the next connect.
                let current = version == device.cfg_version;
                if !current {
                    debug!("[{}] old configuration of the actor", device.cfg.name);
                }
                // The event can be older than the settings of the controller.
                let Some(new_entities) = device.cfg.take_found(*cfg, current) else {
                    return;
                };
                info!("[{}] saving what the receiver reported", device.cfg.name);
                if new_entities {
                    info!(
                        "[{}] the receiver values changed: if the media player or remote entity was \
                         added before, add it again to get the new features, commands and UI pages",
                        device.cfg.name
                    );
                    // The receiver can have fewer entities now.
                    self.purge_entities();
                }
                // The device actors share this thread: do not wait for the disk.
                if let Err(e) = self.queue_devices() {
                    warn!("Saving the configuration failed: {e}");
                }
            }
            DeviceEvent::Status { key, status, .. } => {
                let Some(device) = self.devices.get_mut(&*key) else {
                    return;
                };
                device.status = status;
                // The connect ended. The actor sends the states after this status: at once, or
                // with a connection after its wait for HEOS, while a Remote uses the device.
                if status != DeviceStatus::Connecting && device.settling == Settling::Connect {
                    device.settling = Settling::States;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_store::DriverSettings;
    use crate::configuration::{HeartbeatSettings, Settings};
    use crate::controller::test_util::TestDir;
    use crate::controller::{R2EventMsg, R2Session};
    use actix::Actor;
    use denon_marantz::WebPages;
    use serde_json::json;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use uc_api::intg::ws::R2Event;

    /// Collects the texts sent to a Remote.
    struct Remote(Arc<Mutex<Vec<String>>>);

    impl Actor for Remote {
        type Context = Context<Self>;
    }

    impl Handler<SendWsMessage> for Remote {
        type Result = ();
        fn handle(&mut self, msg: SendWsMessage, _: &mut Context<Self>) {
            if let SendWsMessage::Text(text) = msg
                && let Ok(mut texts) = self.0.lock()
            {
                texts.push(text.to_string());
            }
        }
    }

    /// A Remote with room for `capacity` messages. The test sends all messages before the Remote
    /// reads them.
    fn big_remote(texts: &Arc<Mutex<Vec<String>>>, capacity: usize) -> R2Session {
        let texts = Arc::clone(texts);
        let addr = Remote::create(move |ctx| {
            ctx.set_mailbox_capacity(capacity);
            Remote(texts)
        });
        R2Session::new(addr.recipient())
    }

    fn sent(texts: &Mutex<Vec<String>>) -> Vec<String> {
        texts.lock().expect("lock").clone()
    }

    /// A controller that is not started, and the guard of its configuration folder. Each call
    /// has its own folder.
    fn new_controller() -> (Controller, TestDir) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = TestDir::new(&format!(
            "missed-{}",
            NEXT.fetch_add(1, AtomicOrdering::Relaxed)
        ));
        let settings = Settings {
            interface: "127.0.0.1".into(),
            http_port: 0,
            config_home: dir.path().to_path_buf(),
            heartbeat: HeartbeatSettings::default(),
        };
        let metadata = serde_json::from_value(json!({})).expect("metadata");
        let controller = Controller::new(settings, DriverSettings::default(), metadata);
        (controller, dir)
    }

    /// Sleep a fixed time. Only for checks that nothing more comes, not to wait for a message.
    async fn pause() {
        // Time for messages that must not come. Each call has its own label too.
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    /// Wait until the Remote got at least `count` texts.
    async fn until_sent(texts: &Mutex<Vec<String>>, count: usize) {
        crate::test_support::until_with(
            &format!("{count} texts"),
            || texts.lock().expect("lock").len() >= count,
            || format!("got: {:?}", sent(texts)),
        )
        .await;
    }

    #[actix::test]
    async fn a_remote_that_read_all_states_gets_only_the_changes_when_it_subscribes() {
        let (mut controller, _dir) = new_controller();
        let ids = ["media_player.KEY", "remote.KEY", "sensor.mute.KEY"];
        for id in ids {
            controller
                .entities
                .insert(id.into(), map(json!({ "state": "ON" })));
        }
        let texts = Arc::default();
        let session = R2Session::new(Remote(Arc::clone(&texts)).start().recipient());
        controller.sessions.insert("a".into(), session);
        // The Remote reads the states before it subscribes, for example after a restart of the
        // driver or at the end of a setup.
        assert_eq!(3, controller.entity_states("a").len());
        let (_, kind) = EntityKind::parse(ids[0]).expect("id");
        controller
            .entities
            .insert(ids[0].into(), map(json!({ "state": "OFF" })));
        controller.send_changes(kind, ids[0], &map(json!({ "state": "OFF" })), false);
        controller.subscribe("a", Some(vec![ids[0].into(), ids[1].into()]));
        until_sent(&texts, 1).await;
        // Time for more texts that must not come.
        pause().await;
        let sent_now = sent(&texts);
        assert_eq!(1, sent_now.len());
        assert!(sent_now[0].contains(ids[0]), "{}", sent_now[0]);
        // An entity that is added later gets its state.
        controller.subscribe("a", Some(vec![ids[2].into()]));
        until_sent(&texts, 2).await;
        // Time for more texts that must not come.
        pause().await;
        assert_eq!(2, sent(&texts).len());
    }

    #[actix::test]
    async fn the_media_player_and_the_remote_come_first() {
        let (mut controller, _dir) = new_controller();
        let ids = [
            "sensor.mute.KEY",
            "select.dimmer.KEY",
            "remote.KEY",
            "switch.tone_control.KEY",
            "media_player.KEY",
        ];
        for id in ids {
            controller
                .entities
                .insert(id.into(), map(json!({ "state": "ON" })));
        }
        let texts = Arc::default();
        let session = R2Session::new(Remote(Arc::clone(&texts)).start().recipient());
        controller.sessions.insert("a".into(), session);
        let first: Vec<&str> = controller
            .entity_states("a")
            .iter()
            .take(2)
            .map(|s| s.entity_id)
            .collect();
        assert_eq!(vec!["media_player.KEY", "remote.KEY"], first);
        // Entities that are added later get their state.
        controller.subscribe("a", Some(vec!["number.bass.KEY".into()]));
        controller.subscribe("a", Some(ids.map(str::to_owned).to_vec()));
        until_sent(&texts, 5).await;
        // Time for more texts that must not come.
        pause().await;
        let sent_now = sent(&texts);
        assert_eq!(5, sent_now.len());
        assert!(sent_now[0].contains("media_player.KEY"), "{}", sent_now[0]);
        assert!(sent_now[1].contains("remote.KEY"), "{}", sent_now[1]);
    }

    #[actix::test]
    async fn receivers_with_the_same_name_keep_their_order() {
        let (mut controller, _dir) = new_controller();
        let devices = [
            ("E", "Same"),
            ("B", "Same"),
            ("G", "Same"),
            ("C", "alpha"),
            ("D", "Same"),
            ("F", "Same"),
            ("A", "Same"),
        ];
        for (key, name) in devices {
            add_idle_device(&mut controller, key);
            controller.devices.get_mut(key).expect("device").cfg.name = name.into();
            let ids = [
                format!("sensor.mute.{key}"),
                format!("remote.{key}"),
                format!("select.dimmer.{key}"),
                format!("media_player.{key}"),
            ];
            for id in ids {
                controller
                    .entities
                    .insert(id, map(json!({ "state": "ON" })));
            }
        }
        let keys: Vec<&str> = sorted_configs(&controller.devices)
            .into_iter()
            .map(DeviceConfig::key)
            .collect();
        let sorted = ["C", "A", "B", "D", "E", "F", "G"];
        assert_eq!(sorted.to_vec(), keys);
        let players: Vec<String> = controller
            .available_entities(Some(EntityType::MediaPlayer))
            .into_iter()
            .map(|e| e.entity_id)
            .collect();
        let expected: Vec<String> = sorted.iter().map(|k| format!("media_player.{k}")).collect();
        assert_eq!(expected, players);
        // Media players, then remotes, then the other entities of each receiver in turn.
        let mut order: Vec<String> = ["media_player", "remote"]
            .iter()
            .flat_map(|ty| sorted.iter().map(move |k| format!("{ty}.{k}")))
            .collect();
        for k in sorted {
            order.extend([format!("select.dimmer.{k}"), format!("sensor.mute.{k}")]);
        }
        let texts = Arc::default();
        let session_a = R2Session::new(Remote(Arc::clone(&texts)).start().recipient());
        controller.sessions.insert("a".into(), session_a);
        let states: Vec<&str> = controller
            .entity_states("a")
            .iter()
            .map(|s| s.entity_id)
            .collect();
        assert_eq!(order, states);
        let check = |texts: &Arc<_>| {
            let sent_now = sent(texts);
            assert_eq!(order.len(), sent_now.len());
            for (text, id) in sent_now.iter().zip(&order) {
                assert!(text.contains(&format!(r#""{id}""#)), "{id}: {text}");
            }
        };
        // A Remote that did not read all states gets them in the same order when it subscribes.
        let texts = Arc::default();
        let session_b = big_remote(&texts, order.len());
        controller.sessions.insert("b".into(), session_b);
        session(&mut controller, "b").read_states = true;
        controller.subscribe("b", Some(order.iter().rev().cloned().collect()));
        until_sent(&texts, order.len()).await;
        // Time for more texts that must not come.
        pause().await;
        check(&texts);
        // The states missed in standby come in the same order.
        let texts = Arc::default();
        let session_c = big_remote(&texts, order.len());
        controller.sessions.insert("c".into(), session_c);
        controller.subscribe("c", None);
        session(&mut controller, "c")
            .missed
            .extend(order.iter().cloned());
        controller.send_missed_states("c");
        until_sent(&texts, order.len()).await;
        // Time for more texts that must not come.
        pause().await;
        check(&texts);
    }

    #[actix::test]
    async fn available_entities_of_two_receivers_are_in_send_order() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "B");
        add_idle_device(&mut controller, "A");
        let ids: Vec<String> = controller
            .available_entities(None)
            .into_iter()
            .map(|e| e.entity_id)
            .collect();
        assert_eq!(
            ["media_player.A", "media_player.B", "remote.A", "remote.B"],
            ids[..4]
        );
        // The other entities: all of the first receiver, then all of the second one.
        let rest = &ids[4..];
        assert!(rest.len() >= 2, "{rest:?}");
        let of = |id: &String, key: &str| EntityKind::parse(id).is_some_and(|(k, _)| k == key);
        let first_b = rest.iter().position(|id| of(id, "B")).expect("B");
        assert!(first_b > 0, "{rest:?}");
        assert!(rest[..first_b].iter().all(|id| of(id, "A")), "{rest:?}");
        assert!(rest[first_b..].iter().all(|id| of(id, "B")), "{rest:?}");
        let mut sorted = ids.clone();
        sorted.sort_unstable_by(|a, b| send_order(&controller.devices, a, b));
        assert_eq!(sorted, ids);

        let remotes: Vec<String> = controller
            .available_entities(Some(EntityType::Remote))
            .into_iter()
            .map(|e| e.entity_id)
            .collect();
        assert_eq!(["remote.A", "remote.B"], remotes[..]);
    }

    #[actix::test]
    async fn ids_that_do_not_parse_and_unknown_receivers_have_a_fixed_place() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        let mut ids = [
            "sensor.mute.A",
            "sensor.mute.GONE",
            "remote.GONE",
            "media_player.A",
            "not an id",
        ];
        ids.sort_unstable_by(|a, b| send_order(&controller.devices, a, b));
        // A receiver that is not in `devices` comes first.
        assert_eq!(
            [
                "media_player.A",
                "remote.GONE",
                "not an id",
                "sensor.mute.GONE",
                "sensor.mute.A",
            ],
            ids
        );
    }

    #[actix::test]
    async fn a_remote_that_wakes_up_gets_only_the_changes_it_missed() {
        let (mut controller, _dir) = new_controller();
        let id = "media_player.KEY";
        let (_, kind) = EntityKind::parse(id).expect("id");
        controller
            .entities
            .insert(id.into(), map(json!({ "state": "ON" })));
        let (a, b) = (Arc::default(), Arc::default());
        for (ws_id, texts) in [("a", &a), ("b", &b)] {
            let mut session = R2Session::new(Remote(Arc::clone(texts)).start().recipient());
            session.subscribed_entities.insert(id.into());
            controller.sessions.insert(ws_id.into(), session);
        }
        let set_standby = |c: &mut Controller, standby| {
            c.sessions.get_mut("a").expect("session").standby = standby;
        };

        set_standby(&mut controller, true);
        controller
            .entities
            .insert(id.into(), map(json!({ "state": "OFF" })));
        controller.send_changes(kind, id, &map(json!({ "state": "OFF" })), false);
        until_sent(&b, 1).await;
        // Time for more texts that must not come.
        pause().await;
        assert_eq!(1, sent(&b).len());
        assert_eq!(0, sent(&a).len());
        set_standby(&mut controller, false);
        controller.send_missed_states("a");
        until_sent(&a, 1).await;
        // Time for more texts that must not come.
        pause().await;
        let texts = sent(&a);
        assert_eq!(1, texts.len());
        assert!(texts[0].contains(r#""state":"OFF""#), "{}", texts[0]);
        // Nothing changed during this standby.
        set_standby(&mut controller, true);
        set_standby(&mut controller, false);
        controller.send_missed_states("a");
        // Time for texts that must not come.
        pause().await;
        assert_eq!(1, sent(&a).len());
    }

    #[actix::test]
    async fn a_remote_in_standby_keeps_its_missed_list() {
        let (mut controller, _dir) = new_controller();
        let id = "media_player.KEY";
        controller
            .entities
            .insert(id.into(), map(json!({ "state": "ON" })));
        let texts = Arc::default();
        let mut remote = R2Session::new(Remote(Arc::clone(&texts)).start().recipient());
        remote.subscribed_entities.insert(id.into());
        remote.standby = true;
        remote.missed.insert(id.into());
        controller.sessions.insert("a".into(), remote);
        controller.send_missed_states("a");
        assert!(session(&mut controller, "a").missed.contains(id));
        // Time for a text that must not come.
        pause().await;
        assert_eq!(0, sent(&texts).len());
    }

    /// A device without an actor: its queue is closed, so a send to it fails at once.
    fn add_idle_device(controller: &mut Controller, key: &str) {
        let cfg: DeviceConfig =
            serde_json::from_value(json!({ "id": key, "name": key, "address": "192.0.2.1" }))
                .expect("config");
        let addr = DeviceAddr::new(tokio::sync::mpsc::unbounded_channel().0);
        controller.devices.insert(
            key.into(),
            Device {
                cfg,
                addr,
                status: DeviceStatus::Disconnected,
                wanted: false,
                settling: Settling::No,
                cfg_version: 0,
            },
        );
    }

    fn add_session(controller: &mut Controller, ws_id: &str) {
        let session = R2Session::new(Remote(Arc::default()).start().recipient());
        controller.sessions.insert(ws_id.into(), session);
    }

    fn session<'a>(controller: &'a mut Controller, ws_id: &str) -> &'a mut R2Session {
        controller.sessions.get_mut(ws_id).expect("session")
    }

    fn wanted(controller: &Controller) -> Vec<&str> {
        let mut keys: Vec<&str> = controller
            .devices
            .iter()
            .filter(|(_, d)| d.wanted)
            .map(|(k, _)| &**k)
            .collect();
        keys.sort_unstable();
        keys
    }

    /// The keys of [`Controller::refresh_targets`] for the Remote `ws_id`, sorted.
    fn refresh_keys<'a>(controller: &'a Controller, ws_id: &str) -> Vec<&'a str> {
        let mut keys: Vec<&str> = controller.refresh_targets(ws_id).map(|(k, _)| k).collect();
        keys.sort_unstable();
        keys
    }

    #[actix::test]
    async fn only_connected_receivers_that_the_remote_uses_refresh_the_position() {
        let (mut controller, _dir) = new_controller();
        for key in ["A", "B", "C"] {
            add_idle_device(&mut controller, key);
        }
        for key in ["A", "B"] {
            controller.devices.get_mut(key).expect("device").status = DeviceStatus::Connected;
        }
        add_session(&mut controller, "a");
        // Without subscriptions: all connected receivers.
        assert_eq!(vec!["A", "B"], refresh_keys(&controller, "a"));
        session(&mut controller, "a")
            .subscribed_entities
            .extend(["remote.A".into(), "media_player.C".into()]);
        assert_eq!(vec!["A"], refresh_keys(&controller, "a"));
        // A subscription to all entities: all connected receivers.
        session(&mut controller, "a").subscribe_all = true;
        assert_eq!(vec!["A", "B"], refresh_keys(&controller, "a"));
        assert_eq!(Vec::<&str>::new(), refresh_keys(&controller, "unknown"));
    }

    #[actix::test]
    async fn only_the_receivers_with_subscribed_entities_are_connected() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        add_idle_device(&mut controller, "B");
        add_session(&mut controller, "a");
        // `connect` before `subscribe_events`, for example after a driver start.
        controller.update_connections(ConnectTrigger::Wake);
        assert_eq!(Vec::<&str>::new(), wanted(&controller));
        controller.subscribe("a", Some(vec!["media_player.A".into(), "remote.A".into()]));
        assert_eq!(vec!["A"], wanted(&controller));
        controller.unsubscribe("a", Some(&["media_player.A".into()]));
        assert_eq!(vec!["A"], wanted(&controller));
        controller.unsubscribe("a", Some(&["remote.A".into()]));
        assert_eq!(Vec::<&str>::new(), wanted(&controller));
        // An empty list unsubscribes nothing. No list means all entities.
        controller.subscribe("a", Some(vec!["media_player.B".into()]));
        controller.unsubscribe("a", Some(&[]));
        assert_eq!(vec!["B"], wanted(&controller));
        controller.unsubscribe("a", None);
        assert_eq!(Vec::<&str>::new(), wanted(&controller));
    }

    #[actix::test]
    async fn a_receiver_stays_connected_while_an_awake_remote_uses_it() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        add_idle_device(&mut controller, "B");
        for ws_id in ["a", "b"] {
            add_session(&mut controller, ws_id);
            controller.subscribe(ws_id, Some(vec!["media_player.A".into()]));
        }
        controller.subscribe("b", Some(vec!["media_player.B".into()]));
        assert_eq!(vec!["A", "B"], wanted(&controller));
        session(&mut controller, "b").standby = true;
        controller.update_connections(ConnectTrigger::Sleep);
        assert_eq!(vec!["A"], wanted(&controller));
        // `disconnect` of the last awake Remote.
        session(&mut controller, "a").paused = true;
        controller.update_connections(ConnectTrigger::Sleep);
        assert_eq!(Vec::<&str>::new(), wanted(&controller));
        session(&mut controller, "b").standby = false;
        controller.update_connections(ConnectTrigger::Wake);
        assert_eq!(vec!["A", "B"], wanted(&controller));
        // A Remote that ends takes its subscriptions with it.
        controller.sessions.remove("b");
        controller.update_connections(ConnectTrigger::Sleep);
        assert_eq!(Vec::<&str>::new(), wanted(&controller));
    }

    #[actix::test]
    async fn a_subscription_of_all_entities_covers_the_entities_that_come_later() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        let texts = Arc::default();
        let remote = R2Session::new(Remote(Arc::clone(&texts)).start().recipient());
        controller.sessions.insert("a".into(), remote);
        controller.subscribe("a", None);
        assert_eq!(vec!["A"], wanted(&controller));
        // A receiver that a setup adds.
        add_idle_device(&mut controller, "B");
        controller.update_connections(ConnectTrigger::Change);
        assert_eq!(vec!["A", "B"], wanted(&controller));
        controller.apply_changes(
            "B",
            vec![(EntityKind::MediaPlayer, map(json!({ "state": "ON" })))],
            false,
        );
        until_sent(&texts, 1).await;
        // Time for more texts that must not come.
        pause().await;
        let sent_now = sent(&texts);
        assert_eq!(1, sent_now.len());
        assert!(sent_now[0].contains("media_player.B"), "{}", sent_now[0]);
        // Some entities of all: the other entities stay subscribed.
        let all = controller.all_entity_ids().len();
        controller.unsubscribe("a", Some(&["media_player.B".into()]));
        let s = session(&mut controller, "a");
        assert!(!s.subscribe_all);
        assert_eq!(all - 1, s.subscribed_entities.len());
        assert!(!s.subscribed("media_player.B"));
        assert!(s.subscribed("remote.B"));
        controller.unsubscribe("a", None);
        assert!(!session(&mut controller, "a").has_subscriptions());
        assert_eq!(Vec::<&str>::new(), wanted(&controller));
    }

    #[actix::test]
    async fn the_driver_keeps_the_subscriptions_of_entities_that_go_away() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        add_session(&mut controller, "a");
        let ids = vec!["media_player.A".to_owned(), "sensor.mute.X".to_owned()];
        controller.subscribe("a", Some(ids.clone()));
        controller
            .entities
            .insert("sensor.mute.X".into(), map(json!({ "state": "ON" })));
        controller.purge_entities();
        assert!(!controller.entities.contains_key("sensor.mute.X"));
        let mut subscribed: Vec<String> = session(&mut controller, "a")
            .subscribed_entities
            .iter()
            .cloned()
            .collect();
        subscribed.sort_unstable();
        assert_eq!(ids, subscribed);
        controller.remove_device("A");
        assert_eq!(2, session(&mut controller, "a").subscribed_entities.len());
    }

    #[actix::test]
    async fn a_remote_that_slept_before_it_subscribed_gets_the_change_when_it_subscribes() {
        let (mut controller, _dir) = new_controller();
        let id = "media_player.KEY";
        let (_, kind) = EntityKind::parse(id).expect("id");
        controller
            .entities
            .insert(id.into(), map(json!({ "state": "ON" })));
        let texts = Arc::default();
        let remote = R2Session::new(Remote(Arc::clone(&texts)).start().recipient());
        controller.sessions.insert("a".into(), remote);
        assert_eq!(1, controller.entity_states("a").len());
        session(&mut controller, "a").standby = true;
        controller
            .entities
            .insert(id.into(), map(json!({ "state": "OFF" })));
        controller.send_changes(kind, id, &map(json!({ "state": "OFF" })), false);
        session(&mut controller, "a").standby = false;
        controller.send_missed_states("a");
        // Time for texts that must not come.
        pause().await;
        assert_eq!(0, sent(&texts).len());
        controller.subscribe("a", Some(vec![id.into()]));
        until_sent(&texts, 1).await;
        // Time for more texts that must not come.
        pause().await;
        let texts = sent(&texts);
        assert_eq!(1, texts.len());
        assert!(texts[0].contains(r#""state":"OFF""#), "{}", texts[0]);
    }

    #[actix::test]
    async fn a_configuration_that_the_actor_sent_before_a_setup_saves_only_the_names() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        let (key, device) = controller.devices.get_key_value("A").expect("device");
        let key = Arc::clone(key);
        let mut found = device.cfg.clone();
        found.missing.web_pages = WebPages::of(denon_marantz::proto::VIDEO_SIGNAL_PATH);
        found.tuner_preset_names = vec!["A1 Radio".into()];
        let event = |version| DeviceEvent::Config {
            key: Arc::clone(&key),
            version,
            cfg: Box::new(found.clone()),
        };
        // A setup sends a new configuration while an event of the actor is on its way.
        controller
            .devices
            .get_mut("A")
            .expect("device")
            .send_config();
        let mut ctx = Context::new();
        controller.handle(event(0), &mut ctx);
        // Names that the actor learned are kept: a setup does not set them.
        let cfg = &controller.devices["A"].cfg;
        assert!(cfg.missing.web_pages.is_empty());
        assert_eq!(found.tuner_preset_names, cfg.tuner_preset_names);
        controller.handle(event(1), &mut ctx);
        assert!(!controller.devices["A"].cfg.missing.web_pages.is_empty());
    }

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().cloned().expect("object")
    }

    /// The attributes of `attrs` that differ from the cache. They are moved into the cache, as
    /// `apply_changes` does.
    fn changes(
        cache: &mut Map<String, Value>,
        mut attrs: Map<String, Value>,
    ) -> Map<String, Value> {
        keep_changes(EntityKind::MediaPlayer, cache, &mut attrs);
        cache.append(&mut attrs.clone());
        attrs
    }

    /// A Remote that collects its texts and subscribed `ids`, with the cached state
    /// `UNAVAILABLE` for each of them.
    fn subscribed_remote(controller: &mut Controller, ids: &[&str]) -> Arc<Mutex<Vec<String>>> {
        let texts = Arc::default();
        let session = R2Session::new(Remote(Arc::clone(&texts)).start().recipient());
        controller.sessions.insert("a".into(), session);
        for id in ids {
            controller
                .entities
                .insert((*id).into(), map(json!({ "state": "UNAVAILABLE" })));
        }
        controller.subscribe("a", Some(ids.iter().map(|id| (*id).into()).collect()));
        texts
    }

    /// The key instance of the device `key`: events are matched by it.
    fn device_key(controller: &Controller, key: &str) -> Arc<str> {
        let (key, _) = controller.devices.get_key_value(key).expect("device");
        Arc::clone(key)
    }

    fn status(controller: &Controller, status: DeviceStatus) -> DeviceEvent {
        DeviceEvent::Status {
            key: device_key(controller, "A"),
            status,
            // The controller does not read it.
            wanted: true,
        }
    }

    /// The states of `ids` as the actor sends them.
    fn states(controller: &Controller, ids: &[&str], attrs: &Value) -> DeviceEvent {
        DeviceEvent::Changes {
            key: device_key(controller, "A"),
            changes: ids
                .iter()
                .map(|id| (EntityKind::parse(id).expect("id").1, map(attrs.clone())))
                .collect(),
            start_pending: false,
        }
    }

    fn json_texts(texts: &Mutex<Vec<String>>) -> Vec<Value> {
        sent(texts)
            .iter()
            .map(|text| serde_json::from_str(text).expect("json"))
            .collect()
    }

    #[actix::test]
    async fn an_entity_states_request_waits_for_the_states_of_the_connection() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        let ids = ["media_player.A", "sensor.mute.A"];
        let texts = subscribed_remote(&mut controller, &ids);
        assert!(controller.waits_for_states("a"));
        controller.hold_states("a".into(), 7, "entity_states", &mut ctx);

        let event = status(&controller, DeviceStatus::Connecting);
        controller.handle(event, &mut ctx);
        let event = status(&controller, DeviceStatus::Connected);
        controller.handle(event, &mut ctx);
        assert!(controller.waits_for_states("a"), "the states did not come");
        let event = states(&controller, &ids, &json!({ "state": "ON" }));
        controller.handle(event, &mut ctx);
        assert!(!controller.waits_for_states("a"));
        assert!(controller.held_states.is_empty());

        // The answer has the new states, and no event came for them.
        until_sent(&texts, 1).await;
        let event = states(&controller, &ids[..1], &json!({ "state": "PLAYING" }));
        controller.handle(event, &mut ctx);
        until_sent(&texts, 2).await;
        let got = json_texts(&texts);
        assert_eq!(2, got.len(), "{got:?}");
        assert_eq!(json!(7), got[0]["req_id"]);
        let answer = got[0]["msg_data"].as_array().expect("list");
        assert_eq!(2, answer.len());
        assert!(answer.iter().all(|e| e["attributes"]["state"] == "ON"));
        assert_eq!("entity_change", got[1]["msg"]);
        assert_eq!("PLAYING", got[1]["msg_data"]["attributes"]["state"]);
        // The next request is answered at once.
        assert!(!controller.waits_for_states("a"));
    }

    #[actix::test]
    async fn a_held_entity_states_request_is_answered_when_the_connect_fails() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        let texts = subscribed_remote(&mut controller, &["sensor.mute.A"]);
        controller.hold_states("a".into(), 7, "entity_states", &mut ctx);
        let event = status(&controller, DeviceStatus::Connecting);
        controller.handle(event, &mut ctx);
        assert_eq!(1, controller.held_states.len());
        // The states that a standby kept.
        let ids = ["sensor.mute.A"];
        let event = states(&controller, &ids, &json!({ "state": "ON" }));
        controller.handle(event, &mut ctx);
        assert_eq!(1, controller.held_states.len(), "the connect runs");
        let event = status(&controller, DeviceStatus::Disconnected);
        controller.handle(event, &mut ctx);
        assert_eq!(1, controller.held_states.len(), "the states did not come");
        let event = states(&controller, &ids, &json!({ "state": "UNAVAILABLE" }));
        controller.handle(event, &mut ctx);
        assert!(controller.held_states.is_empty());
        until_sent(&texts, 1).await;
        let got = json_texts(&texts);
        assert_eq!(1, got.len(), "{got:?}");
        let state = &got[0]["msg_data"][0]["attributes"]["state"];
        assert_eq!("UNAVAILABLE", state);
    }

    #[actix::test]
    async fn the_timer_answers_a_held_entity_states_request() {
        let (mut controller, _dir) = new_controller();
        controller.states_wait = Duration::from_millis(50);
        add_idle_device(&mut controller, "A");
        let texts = subscribed_remote(&mut controller, &["sensor.mute.A"]);
        let controller = controller.start();
        let request = R2RequestMsg {
            ws_id: "a".into(),
            req_id: 7,
            request: uc_api::intg::ws::R2Request::GetEntityStates,
            msg_data: None,
        };
        let answer = controller.send(request).await.expect("send").expect("ok");
        assert!(answer.is_none(), "the controller sends the answer");
        until_sent(&texts, 1).await;
        assert_eq!(json!(7), json_texts(&texts)[0]["req_id"]);
    }

    #[actix::test]
    async fn a_held_entity_states_request_is_answered_after_the_wait() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        add_idle_device(&mut controller, "B");
        let texts = subscribed_remote(&mut controller, &["sensor.mute.A"]);
        // A receiver that this Remote does not use.
        controller.devices.get_mut("B").expect("B").settling = Settling::Connect;
        controller.hold_states("a".into(), 7, "entity_states", &mut ctx);
        controller.hold_states("a".into(), 8, "entity_states", &mut ctx);
        let first = controller.held_states[0].id;
        controller.states_wait_over(first, &mut ctx);
        // Both requests of the Remote are answered, oldest first.
        assert!(controller.held_states.is_empty());
        assert!(!controller.waits_for_states("a"));
        assert_eq!(Settling::Connect, controller.devices["B"].settling);
        until_sent(&texts, 2).await;
        let got = json_texts(&texts);
        assert_eq!(
            vec![json!(7), json!(8)],
            [&got[0], &got[1]].map(|m| m["req_id"].clone())
        );
        // An old timer does nothing.
        controller.states_wait_over(first, &mut ctx);
    }

    #[actix::test]
    async fn the_held_requests_of_a_remote_that_is_gone_are_dropped() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        let texts = subscribed_remote(&mut controller, &["sensor.mute.A"]);
        controller.hold_states("a".into(), 7, "entity_states", &mut ctx);
        controller.sessions.remove("a");
        controller.drop_held_states("a", &mut ctx);
        assert!(controller.held_states.is_empty());
        // A receiver that no Remote uses is not waited for.
        controller.update_connections(ConnectTrigger::Sleep);
        assert_eq!(Settling::No, controller.devices["A"].settling);
        // Time for an answer that must not come.
        pause().await;
        assert_eq!(Vec::<String>::new(), sent(&texts));
    }

    #[actix::test]
    async fn a_connected_receiver_is_not_waited_for() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        controller.devices.get_mut("A").expect("A").status = DeviceStatus::Connected;
        let _texts = subscribed_remote(&mut controller, &["sensor.mute.A"]);
        assert!(!controller.waits_for_states("a"));
        // A receiver that this Remote does not use.
        add_idle_device(&mut controller, "B");
        controller.devices.get_mut("B").expect("B").settling = Settling::Connect;
        assert!(!controller.waits_for_states("a"));
        // A Remote without subscriptions uses no receiver.
        add_session(&mut controller, "b");
        assert!(!controller.waits_for_states("b"));
        assert!(!controller.waits_for_states("none"));
    }

    #[actix::test]
    async fn a_connect_is_waited_for_until_its_states_come() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        let _texts = subscribed_remote(&mut controller, &["sensor.mute.A"]);
        let settling = |controller: &Controller| controller.devices["A"].settling;
        assert_eq!(Settling::Connect, settling(&controller));
        let event = status(&controller, DeviceStatus::Connecting);
        controller.handle(event, &mut ctx);
        controller.update_connections(ConnectTrigger::Wake);
        assert_eq!(Settling::Connect, settling(&controller));
        let event = status(&controller, DeviceStatus::Connected);
        controller.handle(event, &mut ctx);
        // The states of the connection are on the way.
        controller.update_connections(ConnectTrigger::Wake);
        assert_eq!(Settling::States, settling(&controller));
        let event = states(&controller, &["sensor.mute.A"], &json!({ "state": "ON" }));
        controller.handle(event, &mut ctx);
        controller.update_connections(ConnectTrigger::Wake);
        assert_eq!(Settling::No, settling(&controller));
    }

    #[actix::test]
    async fn the_states_of_a_connection_answer_all_held_remotes() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        add_idle_device(&mut controller, "B");
        controller.devices.get_mut("B").expect("B").status = DeviceStatus::Connected;
        let ids = ["sensor.mute.A", "sensor.mute.B"];
        let texts = subscribed_remote(&mut controller, &ids);
        let other = Arc::default();
        let session = R2Session::new(Remote(Arc::clone(&other)).start().recipient());
        controller.sessions.insert("b".into(), session);
        controller.subscribe("b", Some(vec![ids[0].into()]));
        // A Remote without a held request.
        let free = Arc::default();
        let session = R2Session::new(Remote(Arc::clone(&free)).start().recipient());
        controller.sessions.insert("c".into(), session);
        controller.subscribe("c", Some(vec![ids[0].into()]));
        controller.hold_states("a".into(), 7, "entity_states", &mut ctx);
        controller.hold_states("b".into(), 8, "entity_states", &mut ctx);

        // A change of the connected receiver is sent to the held Remote.
        let change = |controller: &Controller, key, id: &str| DeviceEvent::Changes {
            key: device_key(controller, key),
            changes: vec![(
                EntityKind::parse(id).expect("id").1,
                map(json!({ "state": "ON", "value": "on" })),
            )],
            start_pending: false,
        };
        let event = change(&controller, "B", ids[1]);
        controller.handle(event, &mut ctx);
        assert_eq!(2, controller.held_states.len());
        let event = status(&controller, DeviceStatus::Connected);
        controller.handle(event, &mut ctx);
        let event = change(&controller, "A", ids[0]);
        controller.handle(event, &mut ctx);
        assert!(controller.held_states.is_empty());

        until_sent(&texts, 2).await;
        until_sent(&other, 1).await;
        until_sent(&free, 1).await;
        // Time for more messages that must not come.
        pause().await;
        let got = json_texts(&texts);
        assert_eq!(2, got.len(), "{got:?}");
        assert_eq!(json!(ids[1]), got[0]["msg_data"]["entity_id"]);
        let answer = got[1]["msg_data"].as_array().expect("list");
        assert_eq!(2, answer.len());
        assert!(answer.iter().all(|e| e["attributes"]["value"] == "on"));
        let got = json_texts(&other);
        assert_eq!(1, got.len(), "{got:?}");
        assert_eq!(json!(8), got[0]["req_id"]);
        // It gets the change of the receiver that the other Remotes wait for.
        let got = json_texts(&free);
        assert_eq!(1, got.len(), "{got:?}");
        assert_eq!("entity_change", got[0]["msg"]);
        assert_eq!(json!(ids[0]), got[0]["msg_data"]["entity_id"]);
    }

    #[actix::test]
    async fn a_remote_with_a_held_request_keeps_the_order_of_its_answers() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        let texts = subscribed_remote(&mut controller, &["sensor.mute.A"]);
        assert!(controller.must_hold_states("a"));
        controller.hold_states("a".into(), 7, "entity_states", &mut ctx);
        // The receiver is not waited for any more, and nothing answered the request.
        controller.devices.get_mut("A").expect("A").settling = Settling::No;
        assert!(controller.must_hold_states("a"));
        assert!(!controller.must_hold_states("none"));
        controller.hold_states("a".into(), 8, "entity_states", &mut ctx);
        let first = controller.held_states[0].id;
        controller.states_wait_over(first, &mut ctx);
        until_sent(&texts, 2).await;
        let got = json_texts(&texts);
        assert_eq!(
            vec![json!(7), json!(8)],
            [&got[0], &got[1]].map(|m| m["req_id"].clone())
        );
        assert!(!controller.must_hold_states("a"));
    }

    #[actix::test]
    async fn a_held_request_stays_when_its_receiver_is_replaced_or_removed() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        let ids = ["sensor.mute.A"];
        let texts = subscribed_remote(&mut controller, &ids);
        controller.hold_states("a".into(), 7, "entity_states", &mut ctx);
        // The events of the actor that is replaced.
        let connected = status(&controller, DeviceStatus::Connected);
        let old_states = states(&controller, &ids, &json!({ "state": "ON" }));
        // A restored backup replaces the receiver: a new actor with a new key instance.
        controller.remove_device("A");
        add_idle_device(&mut controller, "A");
        controller.purge_entities();
        assert_eq!(Settling::Connect, controller.devices["A"].settling);
        controller.handle(connected, &mut ctx);
        controller.handle(old_states, &mut ctx);
        assert_eq!(Settling::Connect, controller.devices["A"].settling);
        assert_eq!(1, controller.held_states.len(), "old events answer nothing");

        controller.remove_device("A");
        controller.purge_entities();
        assert!(!controller.waits_for_states("a"));
        assert_eq!(1, controller.held_states.len());
        let first = controller.held_states[0].id;
        controller.states_wait_over(first, &mut ctx);
        assert!(controller.held_states.is_empty());
        until_sent(&texts, 1).await;
        let got = json_texts(&texts);
        assert_eq!(1, got.len(), "{got:?}");
        assert_eq!(json!(7), got[0]["req_id"]);
        // The receiver and its entities are gone.
        assert_eq!(json!([]), got[0]["msg_data"]);
    }

    #[actix::test]
    async fn a_held_request_follows_the_subscriptions_of_its_remote() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        add_idle_device(&mut controller, "B");
        let ids = ["sensor.mute.A"];
        let texts = subscribed_remote(&mut controller, &ids);
        controller.hold_states("a".into(), 7, "entity_states", &mut ctx);
        // The Remote subscribes an entity of a second receiver: it is waited for too.
        controller.subscribe("a", Some(vec!["sensor.mute.B".into()]));
        assert_eq!(Settling::Connect, controller.devices["B"].settling);
        let event = status(&controller, DeviceStatus::Connected);
        controller.handle(event, &mut ctx);
        let event = states(&controller, &ids, &json!({ "state": "ON" }));
        controller.handle(event, &mut ctx);
        assert_eq!(Settling::No, controller.devices["A"].settling);
        assert_eq!(1, controller.held_states.len(), "B is waited for");
        // Without the entity, B is not waited for. The timer answers the request.
        controller.unsubscribe("a", Some(&["sensor.mute.B".into()]));
        assert_eq!(Settling::No, controller.devices["B"].settling);
        assert!(!controller.waits_for_states("a"));
        assert_eq!(1, controller.held_states.len());
        let first = controller.held_states[0].id;
        controller.states_wait_over(first, &mut ctx);
        assert!(controller.held_states.is_empty());
        until_sent(&texts, 1).await;
        // Time for more messages that must not come.
        pause().await;
        let got = json_texts(&texts);
        assert_eq!(1, got.len(), "{got:?}");
        assert_eq!(json!(7), got[0]["req_id"]);
        let answer = got[0]["msg_data"].as_array().expect("list");
        assert_eq!(1, answer.len());
        assert_eq!(json!(ids[0]), answer[0]["entity_id"]);
        assert_eq!("ON", answer[0]["attributes"]["state"]);
    }

    #[actix::test]
    async fn one_timer_answers_all_remotes_that_wait_for_the_receiver() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        let ids = ["sensor.mute.A"];
        let texts = subscribed_remote(&mut controller, &ids);
        let other = Arc::default();
        let session = R2Session::new(Remote(Arc::clone(&other)).start().recipient());
        controller.sessions.insert("b".into(), session);
        controller.subscribe("b", Some(vec![ids[0].into()]));
        controller.hold_states("a".into(), 7, "entity_states", &mut ctx);
        controller.hold_states("b".into(), 8, "entity_states", &mut ctx);
        let first = controller.held_states[0].id;
        controller.states_wait_over(first, &mut ctx);
        assert!(controller.held_states.is_empty());
        assert_eq!(Settling::No, controller.devices["A"].settling);
        until_sent(&texts, 1).await;
        until_sent(&other, 1).await;
        // Time for more messages that must not come.
        pause().await;
        let got = json_texts(&texts);
        assert_eq!(1, got.len(), "{got:?}");
        assert_eq!(json!(7), got[0]["req_id"]);
        let got = json_texts(&other);
        assert_eq!(1, got.len(), "{got:?}");
        assert_eq!(json!(8), got[0]["req_id"]);
    }

    /// A change that the held Remote did not get as an event is in the answer of the timer.
    #[actix::test]
    async fn the_answer_after_the_wait_has_the_changes_of_the_wait() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        let ids = ["sensor.mute.A"];
        let texts = subscribed_remote(&mut controller, &ids);
        controller.hold_states("a".into(), 7, "entity_states", &mut ctx);
        // The connect did not end: these states do not answer the request.
        let event = states(&controller, &ids, &json!({ "state": "ON" }));
        controller.handle(event, &mut ctx);
        assert_eq!(1, controller.held_states.len());
        // Time for an event that must not come.
        pause().await;
        assert_eq!(Vec::<String>::new(), sent(&texts), "no event");
        let id = controller.held_states[0].id;
        controller.states_wait_over(id, &mut ctx);
        until_sent(&texts, 1).await;
        let got = json_texts(&texts);
        assert_eq!(1, got.len(), "{got:?}");
        assert_eq!(json!(7), got[0]["req_id"]);
        assert_eq!("ON", got[0]["msg_data"][0]["attributes"]["state"]);
    }

    /// The receiver is not used any more, so its states do not answer the request. The timer
    /// does, and the answer is sent to the Remote in standby.
    #[actix::test]
    async fn standby_leaves_a_held_request_to_the_timer() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        let ids = ["sensor.mute.A"];
        let texts = subscribed_remote(&mut controller, &ids);
        controller.hold_states("a".into(), 7, "entity_states", &mut ctx);
        let standby = R2EventMsg {
            ws_id: "a".into(),
            event: R2Event::EnterStandby,
        };
        controller.handle(standby, &mut ctx);
        assert_eq!(Settling::No, controller.devices["A"].settling);
        assert_eq!(1, controller.held_states.len());
        let event = status(&controller, DeviceStatus::Connected);
        controller.handle(event, &mut ctx);
        let event = states(&controller, &ids, &json!({ "state": "ON" }));
        controller.handle(event, &mut ctx);
        assert_eq!(1, controller.held_states.len(), "only the timer answers");
        // Time for a message that must not come.
        pause().await;
        assert_eq!(Vec::<String>::new(), sent(&texts));
        let id = controller.held_states[0].id;
        controller.states_wait_over(id, &mut ctx);
        assert!(controller.held_states.is_empty());
        assert!(controller.sessions["a"].standby);
        until_sent(&texts, 1).await;
        let got = json_texts(&texts);
        assert_eq!(1, got.len(), "{got:?}");
        assert_eq!(json!(7), got[0]["req_id"]);
    }

    #[test]
    fn a_value_entity_sends_its_state_with_each_change() {
        let (_, sensor) = EntityKind::parse("sensor.mute.A").expect("id");
        let cache = map(json!({ "state": "ON", "value": 1, "unit": null }));
        let kept = |kind, attrs: Value| {
            let mut attrs = map(attrs);
            keep_changes(kind, &cache, &mut attrs);
            attrs
        };
        let changed = kept(sensor, json!({ "state": "ON", "value": 2, "unit": null }));
        assert_eq!(vec!["state", "value"], keys(&changed));
        let same = kept(sensor, json!({ "state": "ON", "value": 1, "unit": null }));
        assert!(same.is_empty());
        let state = kept(sensor, json!({ "state": "UNAVAILABLE", "value": 1 }));
        assert_eq!(vec!["state"], keys(&state));
        // A change without a state gets none.
        assert_eq!(vec!["value"], keys(&kept(sensor, json!({ "value": 3 }))));
        // The media player and the remote send only what changed.
        for kind in [EntityKind::MediaPlayer, EntityKind::Remote] {
            let changed = kept(kind, json!({ "state": "ON", "value": 2 }));
            assert_eq!(vec!["value"], keys(&changed));
        }
    }

    #[test]
    fn keep_changes_keeps_only_changes() {
        let mut cache = map(json!({ "state": "ON", "media_position": 1 }));
        let changed = changes(
            &mut cache,
            map(json!({ "state": "ON", "media_title": "Song" })),
        );
        assert_eq!(vec!["media_title"], keys(&changed));
        assert_eq!(Some(&json!("Song")), cache.get("media_title"));
        assert_eq!(vec!["media_position", "media_title", "state"], keys(&cache));
    }

    #[test]
    fn position_attribute_names_are_the_ones_of_the_api() {
        use uc_api::MediaPlayerAttribute as Attr;
        assert_eq!(Attr::MediaPosition.as_ref(), MEDIA_POSITION);
        assert_eq!(Attr::MediaPositionUpdatedAt.as_ref(), POSITION_UPDATED_AT);
        assert_eq!(Attr::MediaDuration.as_ref(), MEDIA_DURATION);
    }

    #[test]
    fn a_position_left_out_at_the_start_sends_no_time_unless_it_starts_playing() {
        let cache = || {
            map(json!({
                "state": "PAUSED",
                "source": "Online Music",
                "media_title": "Song",
                "media_position": 75,
                "media_duration": 200,
                POSITION_UPDATED_AT: "T",
            }))
        };
        // A send of the start without the title: the position is kept.
        let start = |state: &str| {
            let cache = cache();
            let mut attrs = map(json!({
                "state": state,
                "source": "Online Music",
                "media_title": "",
                "media_position": 0,
                "media_duration": 0,
                POSITION_UPDATED_AT: null,
            }));
            entities::keep_known(EntityKind::MediaPlayer, &cache, &mut attrs);
            keep_changes(EntityKind::MediaPlayer, &cache, &mut attrs);
            attrs
        };
        assert!(start("PAUSED").is_empty());
        // A change to `PLAYING` sends the cached position with a new time, see
        // `restamp_position`.
        let playing = start("PLAYING");
        assert_eq!(
            vec!["media_position", POSITION_UPDATED_AT, "state"],
            keys(&playing)
        );
        assert_eq!(json!(75), playing[MEDIA_POSITION]);
        assert!(
            playing[POSITION_UPDATED_AT]
                .as_str()
                .is_some_and(|t| t != "T")
        );
    }

    /// A wake-up from standby: the cache has the position 2 from 21 s ago while playing. The
    /// first send of the new connection comes before HEOS is ready: HEOS has given no title, and
    /// no play state, so the send has no state (see `View::play_state_pending`).
    #[test]
    fn the_first_send_of_a_wake_up_sends_no_position_and_no_time() {
        let cache = map(json!({
            "state": "PLAYING",
            "source": "Online Music",
            "media_title": "Song",
            "media_position": 2,
            "media_duration": 300,
            POSITION_UPDATED_AT: ago(21.0),
        }));
        let mut attrs = map(json!({
            "source": "Online Music",
            "media_title": "",
            "media_position": 0,
            "media_duration": 0,
            POSITION_UPDATED_AT: null,
        }));
        entities::keep_known(EntityKind::MediaPlayer, &cache, &mut attrs);
        keep_changes(EntityKind::MediaPlayer, &cache, &mut attrs);
        assert!(attrs.is_empty(), "{attrs:?}");
    }

    /// After a long standby, the Remote has the cached pair with an old time and does not count
    /// on from it. A position equal to the count of that pair goes out with the time of now.
    #[test]
    fn a_position_equal_to_the_count_of_an_old_pair_is_sent() {
        let mut cache = map(json!({
            "state": "PLAYING",
            "media_title": "Song",
            "media_position": 38,
            "media_duration": 600,
            POSITION_UPDATED_AT: ago(300.0),
        }));
        let attrs = map(json!({
            "state": "PLAYING",
            "media_title": "Song",
            "media_position": 338,
            "media_duration": 600,
            POSITION_UPDATED_AT: null,
        }));
        let changed = changes(&mut cache, attrs);
        assert_eq!(vec!["media_position", POSITION_UPDATED_AT], keys(&changed));
        assert_eq!(json!(338), changed[MEDIA_POSITION]);
        let sent_at = changed[POSITION_UPDATED_AT]
            .as_str()
            .and_then(|time| time.parse::<jiff::Timestamp>().ok())
            .expect("time");
        let age = jiff::Timestamp::now().duration_since(sent_at);
        assert!(age.as_secs_f64() < 5.0, "{age:?}");
    }

    /// A time for `media_position_updated_at`, `secs` seconds before now.
    fn ago(secs: f64) -> String {
        media_player::position_text(
            jiff::Timestamp::now() - jiff::SignedDuration::from_secs_f64(secs),
        )
    }

    fn keys(m: &Map<String, Value>) -> Vec<&str> {
        let mut k: Vec<&str> = m.keys().map(String::as_str).collect();
        k.sort_unstable();
        k
    }

    #[test]
    fn a_position_goes_out_with_its_time() {
        let at = || {
            map(json!({
                "state": "PLAYING",
                "media_position": 10,
                MEDIA_DURATION: 300,
                POSITION_UPDATED_AT: null,
            }))
        };
        let mut cache = at();
        // A position without a time always goes out, with the time of now.
        let changed = changes(&mut cache, at());
        assert_eq!(vec!["media_position", POSITION_UPDATED_AT], keys(&changed));
        assert!(changed[POSITION_UPDATED_AT].is_string());
        assert_eq!(changed[POSITION_UPDATED_AT], cache[POSITION_UPDATED_AT]);
        // The time of the actor is kept.
        let timed = |position: u64, time: &str| {
            map(
                json!({ "state": "PLAYING", "media_position": position, POSITION_UPDATED_AT: time }),
            )
        };
        let changed = changes(&mut cache, timed(30, "T"));
        assert_eq!(json!("T"), changed[POSITION_UPDATED_AT]);
        assert_eq!(json!(30), changed[MEDIA_POSITION]);
        // The same pair is not sent again.
        assert!(changes(&mut cache, timed(30, "T")).is_empty());
        // A new time or a new position goes out with both.
        for (position, time) in [(30, "U"), (31, "U")] {
            let changed = changes(&mut cache, timed(position, time));
            assert_eq!(vec!["media_position", POSITION_UPDATED_AT], keys(&changed));
            assert_eq!(json!(time), changed[POSITION_UPDATED_AT]);
            assert_eq!(json!(position), changed[MEDIA_POSITION]);
        }
        // Without a position, the time is taken out.
        let titled = map(json!({ "media_title": "Song", POSITION_UPDATED_AT: "U" }));
        assert_eq!(vec!["media_title"], keys(&changes(&mut cache, titled)));
        let no_position = map(json!({ "state": "PLAYING", POSITION_UPDATED_AT: null }));
        assert!(changes(&mut cache, no_position).is_empty());
        // A position without the time attribute gets no time.
        let no_time = changes(&mut cache, map(json!({ "media_position": 30 })));
        assert_eq!(vec!["media_position"], keys(&no_time));
    }

    /// A position without a time that is not counted on (a state that is not `PLAYING`, or
    /// `PLAYING` with a length of 0 or no length) goes out once. The same position again with the
    /// same state gets no new time. With a length, `PLAYING` gets a new time each time.
    #[test]
    fn a_position_that_is_not_counted_on_gets_no_new_time() {
        let zero = |state: &str| {
            map(json!({
                "state": state,
                MEDIA_POSITION: 0,
                MEDIA_DURATION: 0,
                POSITION_UPDATED_AT: null,
            }))
        };
        for state in ["ON", "OFF", "PAUSED", "UNAVAILABLE"] {
            let mut cache = map(json!({ "state": state }));
            let first = changes(&mut cache, zero(state));
            assert_eq!(
                vec![MEDIA_DURATION, MEDIA_POSITION, POSITION_UPDATED_AT],
                keys(&first)
            );
            let cached = cache.clone();
            for _ in 0..3 {
                assert!(changes(&mut cache, zero(state)).is_empty(), "{state}");
                // A send without a state, as the media player sends a change of the volume.
                let mut no_state = zero(state);
                no_state.remove("state");
                assert!(changes(&mut cache, no_state).is_empty(), "{state}");
            }
            assert_eq!(cached, cache);
        }
        // A new state or a new position goes out with a new time.
        let mut cache = map(json!({ "state": "ON" }));
        changes(&mut cache, zero("ON"));
        let off = changes(&mut cache, zero("OFF"));
        assert_eq!(
            vec![MEDIA_POSITION, POSITION_UPDATED_AT, "state"],
            keys(&off)
        );
        let mut moved = zero("OFF");
        moved.insert(MEDIA_POSITION.into(), json!(5));
        assert_eq!(
            vec![MEDIA_POSITION, POSITION_UPDATED_AT],
            keys(&changes(&mut cache, moved))
        );
        // `PLAYING` with a length of 0 or no length, as without HEOS: not counted on.
        changes(&mut cache, zero("PLAYING"));
        assert!(changes(&mut cache, zero("PLAYING")).is_empty());
        let mut no_length = zero("PLAYING");
        no_length.remove(MEDIA_DURATION);
        let mut cache_no_length = cache.clone();
        cache_no_length.remove(MEDIA_DURATION);
        assert!(changes(&mut cache_no_length, no_length).is_empty());
        // `PLAYING` with a length: the Remote counts on, so the position gets the time of now.
        let with_length = || {
            let mut attrs = zero("PLAYING");
            attrs.insert(MEDIA_DURATION.into(), json!(300));
            attrs
        };
        changes(&mut cache, with_length());
        let again = changes(&mut cache, with_length());
        assert_eq!(vec![MEDIA_POSITION, POSITION_UPDATED_AT], keys(&again));
    }

    /// A pair with a time and a state that is not `PLAYING`, or `PLAYING` with a length of 0 or no
    /// length, is not counted on: the same position with a new time is not sent.
    #[test]
    fn a_pair_that_is_not_counted_on_is_not_sent_with_a_new_time() {
        let pair = |state: &str, position: u64, secs: f64| {
            map(json!({
                "state": state,
                MEDIA_POSITION: position,
                MEDIA_DURATION: 300,
                POSITION_UPDATED_AT: media_player::position_text(after_cached(secs)),
            }))
        };
        for state in ["PAUSED", "ON", "OFF"] {
            let mut cache = map(json!({ "state": state }));
            changes(&mut cache, pair(state, 90, 0.0));
            let cached = cache.clone();
            assert!(
                changes(&mut cache, pair(state, 90, 5.0)).is_empty(),
                "{state}"
            );
            assert_eq!(cached, cache);
            // A new position goes out.
            let changed = changes(&mut cache, pair(state, 91, 6.0));
            assert_eq!(vec![MEDIA_POSITION, POSITION_UPDATED_AT], keys(&changed));
            // A change to `PLAYING` sends the new pair with the state.
            let changed = changes(&mut cache, pair("PLAYING", 91, 7.0));
            assert_eq!(
                vec![MEDIA_POSITION, POSITION_UPDATED_AT, "state"],
                keys(&changed)
            );
        }
        // `PLAYING` with a length of 0 or no length: the same position with a new time is not
        // sent. A live station that counts on with the same start is not sent either.
        for length in [Some(0), None] {
            let live = |position: u64, secs: f64| {
                let mut attrs = pair("PLAYING", position, secs);
                match length {
                    Some(length) => attrs.insert(MEDIA_DURATION.into(), json!(length)),
                    None => attrs.remove(MEDIA_DURATION),
                };
                attrs
            };
            let mut cache = map(json!({ "state": "PLAYING" }));
            changes(&mut cache, live(0, 0.0));
            let cached = cache.clone();
            assert!(changes(&mut cache, live(0, 5.0)).is_empty(), "{length:?}");
            assert!(changes(&mut cache, live(5, 5.0)).is_empty(), "{length:?}");
            assert_eq!(cached, cache);
            // Another start goes out.
            let changed = changes(&mut cache, live(9, 5.0));
            assert_eq!(vec![MEDIA_POSITION, POSITION_UPDATED_AT], keys(&changed));
        }
    }

    /// When the state becomes `PLAYING` and the send has no position, the cached position goes out
    /// with the time of now: the Remote did not count the cached pair on, and its time is old.
    #[test]
    fn a_change_to_playing_without_a_position_sends_the_cached_position_with_a_new_time() {
        for (state, length) in [("PAUSED", 300), ("ON", 0)] {
            let mut cache = map(json!({
                "state": state,
                MEDIA_POSITION: 75,
                MEDIA_DURATION: length,
                POSITION_UPDATED_AT: CACHED_AT,
            }));
            let changed = changes(&mut cache, map(json!({ "state": "PLAYING" })));
            assert_eq!(
                vec![MEDIA_POSITION, POSITION_UPDATED_AT, "state"],
                keys(&changed),
                "{state}"
            );
            assert_eq!(json!(75), changed[MEDIA_POSITION]);
            let sent_at = changed[POSITION_UPDATED_AT].as_str().map(at).expect("time");
            let age = jiff::Timestamp::now().duration_since(sent_at);
            assert!(age.as_secs_f64() < 5.0, "{age:?}");
            assert_eq!(changed[POSITION_UPDATED_AT], cache[POSITION_UPDATED_AT]);
        }
        // Still `PLAYING`, or a send with a position: no new time from the cache.
        let mut cache = cached_pair("PLAYING", 300);
        assert!(changes(&mut cache, map(json!({ "state": "PLAYING" }))).is_empty());
        let mut cache = cached_pair("PAUSED", 300);
        let mut resumed = cached_pair("PLAYING", 300);
        resumed.insert(MEDIA_POSITION.into(), json!(21));
        let changed = changes(&mut cache, resumed);
        assert_eq!(json!(CACHED_AT), changed[POSITION_UPDATED_AT]);
        assert_eq!(json!(21), changed[MEDIA_POSITION]);
        // A cache without a time gets no position.
        let mut cache = map(json!({ "state": "PAUSED", MEDIA_POSITION: 75 }));
        let changed = changes(&mut cache, map(json!({ "state": "PLAYING" })));
        assert_eq!(vec!["state"], keys(&changed));
    }

    /// While HEOS plays, the actor sends each second the next position with the time of that
    /// second: the start (time minus position) stays the same. Such a pair is not sent. A pair
    /// with another start is sent, also one that differs by less than 1 s.
    #[test]
    fn a_playing_pair_with_the_same_start_is_not_sent() {
        let playing = |state: &str, position: u64, secs: f64| {
            map(json!({
                "state": state,
                MEDIA_POSITION: position,
                MEDIA_DURATION: 300,
                POSITION_UPDATED_AT: media_player::position_text(after_cached(secs)),
            }))
        };
        let mut cache = map(json!({ "state": "PLAYING" }));
        changes(&mut cache, playing("PLAYING", 85, 0.0));
        let cached = cache.clone();
        for second in 1..=7_u32 {
            let next = playing("PLAYING", 85 + u64::from(second), f64::from(second));
            assert!(changes(&mut cache, next).is_empty(), "{second}");
        }
        // The cache keeps the first pair.
        assert_eq!(cached, cache);
        // A jump, a new song or a new sample gives another start.
        for (position, secs) in [(95, 3.0), (90, 5.3), (3, 10.0)] {
            let mut cache = cached.clone();
            let changed = changes(&mut cache, playing("PLAYING", position, secs));
            assert_eq!(
                vec![MEDIA_POSITION, POSITION_UPDATED_AT],
                keys(&changed),
                "{position}"
            );
            assert_eq!(json!(position), changed[MEDIA_POSITION]);
        }
        // A new length or a new state goes out with the pair.
        let mut longer = playing("PLAYING", 90, 5.0);
        longer.insert(MEDIA_DURATION.into(), json!(400));
        let changed = changes(&mut cached.clone(), longer);
        assert_eq!(
            vec![MEDIA_DURATION, MEDIA_POSITION, POSITION_UPDATED_AT],
            keys(&changed)
        );
        let changed = changes(&mut cached.clone(), playing("PAUSED", 90, 5.0));
        assert_eq!(
            vec![MEDIA_POSITION, POSITION_UPDATED_AT, "state"],
            keys(&changed)
        );
        // Not `PLAYING`: the Remote does not count on, so a pair with the same start and a new
        // position is new.
        let mut paused = cached;
        paused.insert("state".into(), json!("PAUSED"));
        let changed = changes(&mut paused, playing("PAUSED", 90, 5.0));
        assert_eq!(vec![MEDIA_POSITION, POSITION_UPDATED_AT], keys(&changed));
    }

    /// A new state, for example a pause on the receiver, comes with the position of the actor at
    /// that time: both go out with a new time.
    #[test]
    fn a_new_state_goes_out_with_the_position_of_the_send_and_a_new_time() {
        let mut cache = map(json!({
            "state": "PLAYING",
            "media_position": 38,
            "media_duration": 300,
            POSITION_UPDATED_AT: "T",
        }));
        let paused = map(json!({
            "state": "PAUSED",
            "media_position": 157,
            "media_duration": 300,
            POSITION_UPDATED_AT: null,
        }));
        let changed = changes(&mut cache, paused);
        assert_eq!(
            vec!["media_position", POSITION_UPDATED_AT, "state"],
            keys(&changed)
        );
        assert_eq!(json!(157), changed[MEDIA_POSITION]);
        assert!(
            changed[POSITION_UPDATED_AT]
                .as_str()
                .is_some_and(|t| t != "T")
        );
        assert_eq!(json!(157), cache[MEDIA_POSITION]);
        assert_eq!(changed[POSITION_UPDATED_AT], cache[POSITION_UPDATED_AT]);
    }

    #[test]
    fn the_first_position_gets_a_time() {
        let mut attrs = map(json!({ "media_position": 10, POSITION_UPDATED_AT: null }));
        stamp_first_position(&mut attrs);
        assert!(attrs[POSITION_UPDATED_AT].is_string());
        // The time of the actor is kept.
        let mut timed = map(json!({ "media_position": 10, POSITION_UPDATED_AT: "T" }));
        stamp_first_position(&mut timed);
        assert_eq!(json!("T"), timed[POSITION_UPDATED_AT]);
        // An entity without a position gets no time.
        let mut other = map(json!({ "state": "ON" }));
        stamp_first_position(&mut other);
        assert_eq!(None, other.get(POSITION_UPDATED_AT));
    }

    /// The time of the cached pair in the tests of [`count_on_position`].
    const CACHED_AT: &str = "2026-12-10T08:45:28.250000+00:00";

    fn at(text: &str) -> jiff::Timestamp {
        text.parse().expect("time")
    }

    /// `secs` seconds after [`CACHED_AT`].
    fn after_cached(secs: f64) -> jiff::Timestamp {
        at(CACHED_AT) + jiff::SignedDuration::from_secs_f64(secs)
    }

    /// A cached media player with the position 20 at [`CACHED_AT`].
    fn cached_pair(state: &str, duration: u64) -> Map<String, Value> {
        map(json!({
            "state": state,
            "media_title": "Song",
            MEDIA_POSITION: 20,
            MEDIA_DURATION: duration,
            POSITION_UPDATED_AT: CACHED_AT,
        }))
    }

    /// The position and the time of `attrs`.
    fn pair(attrs: &Map<String, Value>) -> (Value, Value) {
        (
            attrs[MEDIA_POSITION].clone(),
            attrs[POSITION_UPDATED_AT].clone(),
        )
    }

    /// True if [`count_on_position`] counts nothing: the cached attributes are sent without a
    /// copy.
    fn not_counted(attrs: &Map<String, Value>, now: jiff::Timestamp) -> bool {
        matches!(count_on_position(attrs, now), Cow::Borrowed(_))
    }

    #[test]
    fn a_playing_pair_is_counted_on_in_whole_seconds() {
        let cached = cached_pair("PLAYING", 300);
        let attrs = count_on_position(&cached, after_cached(19.7));
        assert_eq!(
            (json!(39), json!("2026-12-10T08:45:47.250000+00:00")),
            pair(&attrs)
        );
        // The other attributes stay.
        assert_eq!(json!(300), attrs[MEDIA_DURATION]);
        assert_eq!(json!("PLAYING"), attrs["state"]);
        assert_eq!(json!("Song"), attrs["media_title"]);
        // A live station has no length: the Remote does not count on, so nothing is counted.
        let live = cached_pair("PLAYING", 0);
        assert!(not_counted(&live, after_cached(1000.0)));
        let mut no_length = cached_pair("PLAYING", 300);
        no_length.remove(MEDIA_DURATION);
        assert!(not_counted(&no_length, after_cached(1000.0)));
    }

    #[test]
    fn counts_in_the_same_second_give_the_same_pair() {
        let cached = cached_pair("PLAYING", 300);
        let first = count_on_position(&cached, after_cached(19.1));
        let second = count_on_position(&cached, after_cached(19.9));
        assert_eq!(pair(&first), pair(&second));
        // A count of the counted pair in the same second counts nothing.
        assert!(not_counted(&first, after_cached(19.9)));
    }

    #[test]
    fn only_a_playing_pair_is_counted_on() {
        for state in ["PAUSED", "ON", "BUFFERING", "OFF", "UNAVAILABLE"] {
            let attrs = cached_pair(state, 300);
            assert!(not_counted(&attrs, after_cached(19.7)), "{state}");
        }
        let mut no_state = cached_pair("PLAYING", 300);
        no_state.remove("state");
        assert!(not_counted(&no_state, after_cached(19.7)));
    }

    #[test]
    fn a_count_stops_at_the_length() {
        let attrs = cached_pair("PLAYING", 30);
        // The length was reached 10 s after the cached time.
        assert_eq!(
            (json!(30), json!("2026-12-10T08:45:38.250000+00:00")),
            pair(&count_on_position(&attrs, after_cached(19.7)))
        );
        // Exactly at the length.
        let exact = cached_pair("PLAYING", 39);
        assert_eq!(
            (json!(39), json!("2026-12-10T08:45:47.250000+00:00")),
            pair(&count_on_position(&exact, after_cached(19.7)))
        );
        // A position at or after the length stays.
        for duration in [20, 10] {
            let attrs = cached_pair("PLAYING", duration);
            assert!(not_counted(&attrs, after_cached(19.7)), "{duration}");
        }
    }

    #[test]
    fn a_pair_without_a_valid_past_time_is_not_counted_on() {
        for time in [Value::Null, json!("T"), json!(5)] {
            let mut attrs = cached_pair("PLAYING", 300);
            attrs.insert(POSITION_UPDATED_AT.into(), time.clone());
            assert!(not_counted(&attrs, after_cached(19.7)), "{time}");
        }
        let mut no_time = cached_pair("PLAYING", 300);
        no_time.remove(POSITION_UPDATED_AT);
        assert!(not_counted(&no_time, after_cached(19.7)));
        // A time in the future, or less than 1 s ago.
        for secs in [-5.0, -0.5, 0.0, 0.9] {
            let attrs = cached_pair("PLAYING", 300);
            assert!(not_counted(&attrs, after_cached(secs)), "{secs}");
        }
    }

    #[test]
    fn a_position_that_is_not_a_number_is_not_counted_on() {
        for position in [Value::Null, json!("20"), json!(-1), json!(20.5)] {
            let mut attrs = cached_pair("PLAYING", 300);
            attrs.insert(MEDIA_POSITION.into(), position.clone());
            assert!(not_counted(&attrs, after_cached(19.7)), "{position}");
        }
        let mut no_position = cached_pair("PLAYING", 300);
        no_position.remove(MEDIA_POSITION);
        assert!(not_counted(&no_position, after_cached(19.7)));
    }

    /// A cached media player with the position 20, with a time `secs` seconds before now.
    fn old_pair(state: &str, secs: f64) -> Map<String, Value> {
        map(json!({
            "state": state,
            MEDIA_POSITION: 20,
            MEDIA_DURATION: 300,
            POSITION_UPDATED_AT: ago(secs),
        }))
    }

    /// The pair of `attrs` counted on by `secs` seconds.
    fn pair_after(attrs: &Map<String, Value>, secs: i64) -> (Value, Value) {
        let position = attrs[MEDIA_POSITION].as_u64().expect("position");
        let time = attrs[POSITION_UPDATED_AT].as_str().map(at).expect("time");
        let secs_u64 = u64::try_from(secs).expect("secs");
        (
            json!(position + secs_u64),
            json!(media_player::position_text(
                time + jiff::SignedDuration::from_secs(secs)
            )),
        )
    }

    /// The position and the time of the attributes of the only event in `texts`.
    fn event_pair(texts: &Mutex<Vec<String>>) -> (Value, Value) {
        let got = json_texts(texts);
        assert_eq!(1, got.len(), "{got:?}");
        let attrs = got[0]["msg_data"]["attributes"]
            .as_object()
            .cloned()
            .expect("attributes");
        pair(&attrs)
    }

    /// After a wake-up, the answer to `get_entity_states` has the cached pair of a playing media
    /// player counted on to now. The cache keeps the pair of the actor. A second answer in the
    /// same second has the same pair.
    #[actix::test]
    async fn an_answer_counts_on_the_cached_playing_pair() {
        let (mut controller, _dir) = new_controller();
        let id = "media_player.A";
        // 0.05 s more than 19 s: the test has 0.95 s before the count reaches 20.
        let cached = old_pair("PLAYING", 19.05);
        controller.entities.insert(id.into(), cached.clone());
        add_session(&mut controller, "a");
        let answer = |controller: &mut Controller| {
            let states = controller.entity_states("a");
            assert_eq!(1, states.len());
            pair(&states[0].attributes)
        };
        let expected = pair_after(&cached, 19);
        assert_eq!(expected, answer(&mut controller));
        assert_eq!(cached, controller.entities[id]);
        assert_eq!(expected, answer(&mut controller));
    }

    #[actix::test]
    async fn an_answer_keeps_the_cached_pair_of_a_paused_media_player() {
        let (mut controller, _dir) = new_controller();
        let id = "media_player.A";
        let cached = old_pair("PAUSED", 19.5);
        controller.entities.insert(id.into(), cached.clone());
        add_session(&mut controller, "a");
        let states = controller.entity_states("a");
        assert!(matches!(states[0].attributes, Cow::Borrowed(_)));
        assert_eq!(pair(&cached), pair(&states[0].attributes));
        assert_eq!(cached, controller.entities[id]);
    }

    /// The cached states sent as events, for a missed change and at a subscribe, have the counted
    /// pair too. The cache keeps the pair of the actor.
    #[actix::test]
    async fn missed_and_subscribed_states_count_on_the_cached_playing_pair() {
        let (mut controller, _dir) = new_controller();
        let id = "media_player.A";
        // 0.05 s more than 19 s: the test has 0.95 s before the count reaches 20.
        let cached = old_pair("PLAYING", 19.05);
        let expected = pair_after(&cached, 19);
        controller.entities.insert(id.into(), cached.clone());

        let texts = Arc::default();
        let mut remote = R2Session::new(Remote(Arc::clone(&texts)).start().recipient());
        remote.subscribed_entities.insert(id.into());
        remote.missed.insert(id.into());
        controller.sessions.insert("a".into(), remote);
        controller.send_missed_states("a");
        until_sent(&texts, 1).await;
        assert_eq!(expected, event_pair(&texts));
        assert_eq!(cached, controller.entities[id]);

        // A new cached pair, so that this part has its own 0.95 s.
        let cached = old_pair("PLAYING", 19.05);
        let expected = pair_after(&cached, 19);
        controller.entities.insert(id.into(), cached.clone());
        let texts = Arc::default();
        let mut remote = R2Session::new(Remote(Arc::clone(&texts)).start().recipient());
        remote.read_states = true;
        controller.sessions.insert("b".into(), remote);
        controller.subscribe("b", Some(vec![id.into()]));
        until_sent(&texts, 1).await;
        assert_eq!(expected, event_pair(&texts));
        assert_eq!(cached, controller.entities[id]);
    }

    /// After a counted answer, an actor pair with the same start as the cached pair is not sent,
    /// neither the cached pair nor the counted pair. A pair with another start is sent.
    #[actix::test]
    async fn after_a_counted_answer_only_an_actor_pair_with_a_new_start_is_sent() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        let id = "media_player.A";
        let texts = subscribed_remote(&mut controller, &[id]);
        // 0.05 s more than 19 s: the test has 0.95 s before the count reaches 20.
        let cached = old_pair("PLAYING", 19.05);
        controller.entities.insert(id.into(), cached.clone());
        let counted = pair_after(&cached, 19);
        assert_eq!(counted, pair(&controller.entity_states("a")[0].attributes));
        let actor_pair = |(position, time): (Value, Value)| {
            let attrs = map(json!({ MEDIA_POSITION: position, POSITION_UPDATED_AT: time }));
            vec![(EntityKind::MediaPlayer, attrs)]
        };
        controller.apply_changes("A", actor_pair(pair(&cached)), false);
        controller.apply_changes("A", actor_pair(counted.clone()), false);
        let moved = pair_after(&cached, 25);
        let moved = (json!(40), moved.1);
        controller.apply_changes("A", actor_pair(moved.clone()), false);
        until_sent(&texts, 1).await;
        // Time for a send of a pair with the same start that must not come.
        pause().await;
        assert_eq!(moved, event_pair(&texts));
        assert_eq!(moved, pair(&controller.entities[id]));
    }

    /// While `PLAYING` with a length, a position without a time from the actor is sent each time
    /// with the time of now. A position and time that are both equal to the cache are not sent.
    #[actix::test]
    async fn a_position_equal_to_the_cache_is_sent_only_with_a_new_time() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        let ids = ["media_player.A"];
        let texts = subscribed_remote(&mut controller, &ids);
        let time = "2026-12-10T13:46:50.000000+00:00";
        for time in [Value::Null, Value::Null, json!(time), json!(time)] {
            let attrs = json!({
                "state": "PLAYING",
                MEDIA_POSITION: 30,
                MEDIA_DURATION: 300,
                POSITION_UPDATED_AT: time,
            });
            let event = states(&controller, &ids, &attrs);
            controller.handle(event, &mut ctx);
        }
        until_sent(&texts, 3).await;
        // Time for a send of the same pair that must not come.
        pause().await;
        let got = json_texts(&texts);
        assert_eq!(3, got.len(), "{got:?}");
        for event in &got {
            assert_eq!("entity_change", event["msg"]);
            let attrs = &event["msg_data"]["attributes"];
            assert_eq!(json!(30), attrs[MEDIA_POSITION]);
            assert!(attrs[POSITION_UPDATED_AT].is_string(), "{attrs}");
        }
        assert_eq!(
            json!(time),
            got[2]["msg_data"]["attributes"][POSITION_UPDATED_AT]
        );
    }

    #[actix::test]
    async fn a_change_that_no_remote_wants_updates_the_cache_only() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        let texts = Arc::default();
        let session = R2Session::new(Remote(Arc::clone(&texts)).start().recipient());
        controller.sessions.insert("a".into(), session);
        for position in [1, 2] {
            let attrs = map(json!({ "media_position": position, "state": "PLAYING" }));
            controller.apply_changes("A", vec![(EntityKind::MediaPlayer, attrs)], false);
        }
        let cache = &controller.entities["media_player.A"];
        assert_eq!(Some(&json!(2)), cache.get("media_position"));
        assert_eq!(vec!["media_position", "state"], keys(cache));
        // Time for a text that must not come.
        pause().await;
        assert_eq!(0, sent(&texts).len());
    }

    #[actix::test]
    async fn a_subscribed_remote_gets_only_the_changed_attributes() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        let texts = Arc::default();
        let mut session = R2Session::new(Remote(Arc::clone(&texts)).start().recipient());
        session.subscribed_entities.insert("media_player.A".into());
        controller.sessions.insert("a".into(), session);
        for volume in [1, 2, 2] {
            let attrs = map(json!({ "state": "ON", "volume": volume }));
            controller.apply_changes("A", vec![(EntityKind::MediaPlayer, attrs)], false);
        }
        until_sent(&texts, 2).await;
        // Time for more texts that must not come.
        pause().await;
        let attributes: Vec<Value> = sent(&texts)
            .iter()
            .map(|text| {
                let event: Value = serde_json::from_str(text).expect("json");
                event["msg_data"]["attributes"].clone()
            })
            .collect();
        assert_eq!(
            vec![
                json!({ "state": "ON", "volume": 1 }),
                json!({ "volume": 2 })
            ],
            attributes
        );
        assert_eq!(
            map(json!({ "state": "ON", "volume": 2 })),
            controller.entities["media_player.A"]
        );
    }

    /// The id of a sensor of the device `A`.
    const SENSOR: &str = "sensor.mute.A";

    /// The attributes of the sensor with the known value "55".
    fn known_value() -> Map<String, Value> {
        map(json!({ "state": "ON", "value": "55", "unit": "%" }))
    }

    /// A change of [`SENSOR`] to the attributes `attrs`, as the actor sends it.
    fn sensor_change(attrs: Value) -> Vec<(EntityKind, Map<String, Value>)> {
        let (_, sensor) = EntityKind::parse(SENSOR).expect("id");
        vec![(sensor, map(attrs))]
    }

    /// The attributes of the `entity_change` texts.
    fn sent_attributes(texts: &Mutex<Vec<String>>) -> Vec<Value> {
        json_texts(texts)
            .iter()
            .map(|event| event["msg_data"]["attributes"].clone())
            .collect()
    }

    #[actix::test]
    async fn a_marked_change_without_a_value_keeps_the_value_of_the_cache() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        let texts = subscribed_remote(&mut controller, &[SENSOR]);
        controller.entities.insert(SENSOR.into(), known_value());
        let unknown = json!({ "state": "ON", "value": "--", "unit": null });
        controller.apply_changes("A", sensor_change(unknown.clone()), true);
        // Time for a text that must not come.
        pause().await;
        assert_eq!(0, sent(&texts).len());
        assert_eq!(known_value(), controller.entities[SENSOR]);
        // The same change without the mark replaces the value.
        controller.apply_changes("A", sensor_change(unknown.clone()), false);
        until_sent(&texts, 1).await;
        assert_eq!(vec![unknown.clone()], sent_attributes(&texts));
        assert_eq!(map(unknown), controller.entities[SENSOR]);
    }

    #[actix::test]
    async fn a_marked_change_of_an_entity_without_a_cache_entry_is_stored_as_it_is() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        let unknown = json!({ "state": "ON", "value": "--", "unit": null });
        controller.apply_changes("A", sensor_change(unknown.clone()), true);
        assert_eq!(map(unknown), controller.entities[SENSOR]);
    }

    #[actix::test]
    async fn a_marked_change_to_unavailable_replaces_the_value() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        let texts = subscribed_remote(&mut controller, &[SENSOR]);
        controller.entities.insert(SENSOR.into(), known_value());
        let unavailable = json!({ "state": "UNAVAILABLE", "value": "--", "unit": null });
        controller.apply_changes("A", sensor_change(unavailable.clone()), true);
        until_sent(&texts, 1).await;
        // Time for more texts that must not come.
        pause().await;
        assert_eq!(vec![unavailable.clone()], sent_attributes(&texts));
        assert_eq!(map(unavailable), controller.entities[SENSOR]);
    }

    #[actix::test]
    async fn a_marked_change_to_available_changes_the_state_and_keeps_the_value() {
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        let texts = subscribed_remote(&mut controller, &[SENSOR]);
        let lost = map(json!({ "state": "UNAVAILABLE", "value": "55", "unit": "%" }));
        controller.entities.insert(SENSOR.into(), lost);
        let connected = json!({ "state": "ON", "value": "--", "unit": null });
        controller.apply_changes("A", sensor_change(connected), true);
        until_sent(&texts, 1).await;
        // Time for more texts that must not come.
        pause().await;
        assert_eq!(vec![json!({ "state": "ON" })], sent_attributes(&texts));
        assert_eq!(known_value(), controller.entities[SENSOR]);
    }

    #[actix::test]
    async fn a_marked_change_keeps_a_media_text_until_a_change_without_the_mark() {
        const PLAYER: &str = "media_player.A";
        let (mut controller, _dir) = new_controller();
        add_idle_device(&mut controller, "A");
        let texts = subscribed_remote(&mut controller, &[PLAYER]);
        let known = map(json!({ "state": "ON", "source": "Tuner", "media_title": "Song" }));
        controller.entities.insert(PLAYER.into(), known.clone());
        let (_, player) = EntityKind::parse(PLAYER).expect("id");
        let empty = map(json!({ "state": "ON", "source": "Tuner", "media_title": "" }));
        controller.apply_changes("A", vec![(player, empty.clone())], true);
        // Time for a text that must not come.
        pause().await;
        assert_eq!(Vec::<Value>::new(), sent_attributes(&texts));
        assert_eq!(known, controller.entities[PLAYER]);

        controller.apply_changes("A", vec![(player, empty.clone())], false);
        until_sent(&texts, 1).await;
        assert_eq!(vec![json!({ "media_title": "" })], sent_attributes(&texts));
        assert_eq!(empty, controller.entities[PLAYER]);
    }

    #[actix::test]
    async fn a_marked_change_without_a_new_value_answers_a_held_request_with_the_cache() {
        let (mut controller, _dir) = new_controller();
        let mut ctx = Context::new();
        add_idle_device(&mut controller, "A");
        let texts = subscribed_remote(&mut controller, &[SENSOR]);
        controller.entities.insert(SENSOR.into(), known_value());
        controller.hold_states("a".into(), 7, "entity_states", &mut ctx);
        let event = status(&controller, DeviceStatus::Connecting);
        controller.handle(event, &mut ctx);
        let event = status(&controller, DeviceStatus::Connected);
        controller.handle(event, &mut ctx);
        assert_eq!(Settling::States, controller.devices["A"].settling);
        assert_eq!(1, controller.held_states.len(), "the states did not come");

        // No attribute of the change is left: the value is not known and the state is the same.
        let event = DeviceEvent::Changes {
            key: device_key(&controller, "A"),
            changes: sensor_change(json!({ "state": "ON", "value": "--", "unit": null })),
            start_pending: true,
        };
        controller.handle(event, &mut ctx);
        assert_eq!(Settling::No, controller.devices["A"].settling);
        assert!(controller.held_states.is_empty());
        assert_eq!(known_value(), controller.entities[SENSOR]);

        until_sent(&texts, 1).await;
        // Time for an `entity_change` that must not come.
        pause().await;
        let got = json_texts(&texts);
        assert_eq!(1, got.len(), "{got:?}");
        assert_eq!(json!(7), got[0]["req_id"]);
        let answer = got[0]["msg_data"].as_array().expect("list");
        assert_eq!(1, answer.len(), "{answer:?}");
        assert_eq!(json!(SENSOR), answer[0]["entity_id"]);
        assert_eq!(Value::Object(known_value()), answer[0]["attributes"]);
    }

    /// The text of a volume event and of an event with a new title: the buffer and the shared
    /// handle of the text. Most of the bytes are the [`EVENT_CAPACITY`] of the buffer. The bytes
    /// limit is about 5 % above the measured value, because other targets and Rust versions can
    /// allocate a little more.
    #[test]
    fn alloc_entity_change_text() {
        let volume = map(json!({ "volume": 45 }));
        let title = map(json!({
            "media_title": "A title of a song with a long name",
            "media_artist": "An artist",
            "media_album": "An album",
            "media_image_url": "http://192.0.2.1/img/album%20art_S_.jpg",
        }));
        let text = |attributes: &Map<String, Value>| {
            entity_change_text(EntityChangeRef {
                entity_type: EntityType::MediaPlayer,
                entity_id: "media_player.SERIAL0000001",
                attributes,
            })
            .expect("text")
        };
        text(&volume);
        for (name, attrs) in [("volume", &volume), ("title", &title)] {
            let mut len = 0;
            let info =
                allocation_counter::measure(|| len = std::hint::black_box(text(attrs)).len());
            println!(
                "{name} event, {len} bytes of text: {} allocations, {} bytes",
                info.count_total, info.bytes_total
            );
            assert!(
                info.count_total <= 2 && info.bytes_total <= 563,
                "{name}: {info:?}"
            );
        }
    }

    #[test]
    fn entity_change_text_has_the_attributes() {
        let attrs = map(json!({ "media_title": "Song" }));
        let text = entity_change_text(EntityChangeRef {
            entity_type: EntityType::MediaPlayer,
            entity_id: "media_player.x",
            attributes: &attrs,
        })
        .expect("text");
        let v: Value = serde_json::from_str(&text).expect("json");
        assert_eq!("event", v["kind"]);
        assert_eq!("entity_change", v["msg"]);
        assert_eq!("ENTITY", v["cat"]);
        assert!(v["ts"].is_string());
        assert_eq!(
            json!({ "entity_type": "media_player", "entity_id": "media_player.x", "attributes": { "media_title": "Song" } }),
            v["msg_data"]
        );
    }

    #[test]
    fn command_ok_text_is_the_same_as_a_ws_message_response() {
        use uc_api::ws::{WsMessage, WsResultMsgData};
        for req_id in [0, 7, u32::MAX] {
            let data = WsResultMsgData::new("OK", "Command sent");
            let expected =
                serde_json::to_value(WsMessage::response(req_id, "result", data)).expect("json");
            let text = command_ok_text(req_id);
            assert_eq!(
                expected,
                serde_json::from_str::<Value>(&text).expect("json")
            );
        }
    }

    /// The text of the OK answer to an entity command: the text and its shared handle.
    #[test]
    fn alloc_command_ok_text() {
        command_ok_text(1);
        let info = allocation_counter::measure(|| {
            std::hint::black_box(command_ok_text(std::hint::black_box(u32::MAX)));
        });
        println!(
            "command answer: {} allocations, {} bytes",
            info.count_total, info.bytes_total
        );
        assert!(info.count_total <= 2, "{info:?}");
    }

    #[actix::test]
    async fn an_unknown_entity_id_is_named_in_quotes_on_one_line() {
        let (controller, _dir) = new_controller();
        let e = controller.device_for("media_player.a\nb").err();
        assert_eq!(
            Some(ServiceError::NotFound(
                r#"Unknown entity: "media_player.a\nb""#.into()
            )),
            e
        );
    }

    #[test]
    fn a_command_the_user_can_send_again_is_answered_ok() {
        let again = [
            ServiceError::Blocked("x".into()),
            ServiceError::NotConnected,
            ServiceError::ServiceUnavailable("x".into()),
            ServiceError::Timeout,
        ];
        for e in again {
            assert_eq!(Ok(()), command_answer("media_player.a", Ok(Err(e))));
        }
        let errors: [fn() -> ServiceError; 5] = [
            || ServiceError::BadRequest("x".into()),
            || ServiceError::SerializationError("x".into()),
            || ServiceError::NotFound("x".into()),
            || ServiceError::NotSupported("x".into()),
            || ServiceError::InternalServerError("x".into()),
        ];
        for e in errors {
            assert_eq!(Err(e()), command_answer("media_player.a", Ok(Err(e()))));
        }
        assert_eq!(Ok(()), command_answer("media_player.a", Ok(Ok(()))));
        // The receiver was removed.
        assert_eq!(Ok(()), command_answer("media_player.a", Err(DeviceStopped)));
    }
}
