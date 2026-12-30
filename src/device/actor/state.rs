// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! State changes of the receiver, entity updates, HTTP poll and signal reads.

use super::DenonActor;
use super::ctx::Ctx;
use super::heos_player::{heos_source, position_now};
use super::probe::ProbeEvent;
use crate::config_store::DeviceConfig;
use crate::device::DeviceEvent;
use crate::device::discovery;
use crate::device::state::Dirty;
use crate::entities::media_player::Action;
use crate::entities::{self, EntityKind, View, media_player, select, speakers};
use denon_marantz::heos::PlayerState;
use denon_marantz::proto::Power;
use denon_marantz::proto::telnet::query_for_text;
use denon_marantz::{Ask, Change, Error as AvrError, Query, Setting, State, TelnetStatus};
use log::{debug, info};
use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

/// Changes come in bursts. Entity attributes are sent once, this long after the first change.
const EMIT_DELAY: Duration = Duration::from_millis(50);
/// Some changes make the receiver change values that it does not send, see
/// [`Setting::quiet_changes`]. They are read after the burst of events is over.
pub(super) const RELOAD_DELAY: Duration = Duration::from_millis(1500);
/// The longest wait for the answers of a read after [`RELOAD_DELAY`]. A query usually counts as
/// not answered after `TelnetConfig::answer_quiet`. A receiver that answers slowly can reach this
/// limit first.
const RELOAD_ANSWER_LIMIT: Duration = Duration::from_secs(10);
/// Reads over HTTP that fail in a row, while telnet is down, before the receiver is searched
/// again.
const POLL_FAILURES_BEFORE_RECONNECT: u32 = 3;
/// Time between reads of the state over HTTP, while telnet does not run. The Python integration
/// reads every 10 seconds too.
pub(super) const HTTP_POLL_INTERVAL: Duration = Duration::from_secs(10);

/// The longest wait of the first send of a connection for HEOS, see
/// [`DenonActor::start_first_emit`]. The hold of the link ([`crate::driver::link::CONNECTED_HOLD`])
/// must outlast this wait, so that the Remote never sees the old state as connected.
pub(crate) const FIRST_EMIT_LIMIT: Duration = Duration::from_secs(1);
/// The longest time that the sends of a connection are marked as not complete, see
/// [`DenonActor::start_first_emit`]. It is longer than the longest wait for the telnet
/// answers of the start. A probe can make the start wait longer.
pub(super) const START_ANSWER_LIMIT: Duration = Duration::from_secs(30);
/// The groups that the kept option of the sound mode reads, see `DenonActor::sound_mode`.
const SOUND_MODE_GROUPS: Dirty = Dirty::SOUND_MODE.or(Dirty::SOUND_MODES);
/// The room for the entities of a send of a few groups. A set with a group of [`LARGE_GROUPS`]
/// can build more entities, so its send counts them, see [`send_capacity`].
const PART_CAPACITY: usize = 4;
/// The groups that more than [`PART_CAPACITY`] entities show: the sound settings and the signal.
/// A send of a set without them does not count its entities.
const LARGE_GROUPS: Dirty = Dirty::SOUND_SETTINGS.or(Dirty::SIGNAL);

/// The start size of the list of a send of the groups `dirty`: the count of the entities that the
/// send can build (see [`sent_kinds`]) for a set with a group of [`LARGE_GROUPS`], which a send of
/// all groups also is, else [`PART_CAPACITY`]. The count is one pass over the entity kinds, with
/// no allocation.
pub(crate) fn send_capacity(cfg: &DeviceConfig, dirty: Dirty) -> usize {
    if dirty.any(LARGE_GROUPS) {
        sent_kinds(cfg, dirty).count()
    } else {
        PART_CAPACITY
    }
}

/// The entities of a receiver with this configuration that show a group of `dirty`: the ones
/// that a send of these groups can build.
fn sent_kinds(cfg: &DeviceConfig, dirty: Dirty) -> impl Iterator<Item = EntityKind> + '_ {
    // The group check comes first: it is cheaper than the check of the configuration.
    EntityKind::every().filter(move |&kind| entities::shows(kind, dirty) && kind.has(cfg))
}

impl DenonActor {
    /// Send the attributes of all entities to the link. It sends only the changed ones on.
    /// Nothing is sent while the first send of a connection waits for HEOS: that send has all
    /// entities.
    pub(super) fn emit(&mut self) {
        if !self.heos_wait {
            self.emit_all();
        }
    }

    /// Send the attributes of all entities, also while the first send waits for HEOS.
    fn emit_all(&mut self) {
        self.dirty = Dirty::NONE;
        self.send_groups(Dirty::ALL);
    }

    /// Start the wait for HEOS and the mark of a new connection, and send the first values.
    ///
    /// The answers of the start take some seconds. Until they are in, the sends are marked, see
    /// [`Self::start_pending`]: the link keeps a value that it has when the send has none,
    /// and the value follows when the receiver gives it. All entities are sent at once. After
    /// [`START_ANSWER_LIMIT`], the sends are not marked.
    ///
    /// With HEOS on a network source, the first send waits until HEOS is ready, at most
    /// [`FIRST_EMIT_LIMIT`]. After a failed HEOS connect, the wait goes on only if the next try
    /// of the library comes before the limit.
    pub(super) fn start_first_emit(&mut self, ctx: &mut Ctx<Self>) {
        self.start_wait = true;
        self.heos_wait = false;
        self.hold_play_state = self.player_state_sent;
        self.heos_wait_until = Some(tokio::time::Instant::now() + self.first_emit_limit);
        if self.heos_pending() {
            self.heos_wait = true;
        }
        let limit = ctx.run_later(self.first_emit_limit, |act, _| {
            act.timers.heos_limit = None;
            if act.heos_wait {
                debug!(
                    "[{}] the first values are sent before HEOS is ready",
                    act.cfg.name
                );
                act.heos_wait = false;
                act.first_send();
            }
        });
        if let Some(old) = self.timers.heos_limit.replace(limit) {
            ctx.cancel(old);
        }
        let limit = ctx.run_later(self.start_answer_limit, |act, ctx| {
            act.timers.start_limit = None;
            if act.start_wait {
                debug!(
                    "[{}] the answers of the start are not in at the time limit",
                    act.cfg.name
                );
                let _ = act.start_answered(ctx);
            }
        });
        if let Some(old) = self.timers.start_limit.replace(limit) {
            ctx.cancel(old);
        }
        if !self.heos_wait {
            self.first_send();
        }
    }

    /// Send all entities at the start of a connection or at the end of a wait for HEOS.
    fn first_send(&mut self) {
        if let Some(at) = self.connected_at {
            debug!(
                "[{}] first values sent {} ms after the connect",
                self.cfg.name,
                at.elapsed().as_millis()
            );
        }
        self.emit_all();
    }

    /// The answers of the start are in, or their time limit is over: send all entities without
    /// the mark. The source can come with these answers, so the wait for HEOS is checked before
    /// the send. Returns true if it sent all entities.
    #[must_use]
    pub(super) fn start_answered(&mut self, ctx: &mut Ctx<Self>) -> bool {
        if !self.start_wait {
            return false;
        }
        self.start_wait = false;
        // A command that can turn the main zone on sets the filter mark from here on.
        self.expected.start_ended();
        // The sends below have the state.
        self.hold_play_state = false;
        if let Some(limit) = self.timers.start_limit.take() {
            ctx.cancel(limit);
        }
        if let Some(at) = self.connected_at {
            debug!(
                "[{}] the start has ended {} ms after the connect",
                self.cfg.name,
                at.elapsed().as_millis()
            );
        }
        let waited = self.heos_wait;
        self.check_heos_wait(ctx);
        if self.heos_wait {
            return false;
        }
        // The end of a wait for HEOS has sent all entities.
        if !waited {
            self.emit_all();
        }
        true
    }

    /// The wait for HEOS is over: send all entities. The time limit of the wait ends too: a
    /// later change does not start the wait again.
    pub(super) fn end_heos_wait(&mut self, ctx: &mut Ctx<Self>) {
        if !self.heos_wait {
            return;
        }
        self.heos_wait = false;
        if let Some(limit) = self.timers.heos_limit.take() {
            ctx.cancel(limit);
        }
        self.first_send();
    }

    /// Send the attributes of the entities that show a group of `dirty`, see [`entities::change`].
    /// The media player is the first entity of the send. Nothing is sent if the receiver has
    /// none of these entities.
    fn send_groups(&mut self, dirty: Dirty) {
        let media = media_player::reads_media(dirty);
        if let Some(avr) = &self.avr {
            // Only the media player with its media attributes shows the picture.
            if media {
                self.last_artwork = avr.artwork_url();
            }
            if dirty.any(SOUND_MODE_GROUPS) {
                avr.with_state(
                    |state| match select::active_sound_mode(state, self.sound_groups) {
                        select::ActiveSoundMode::Option(mode)
                            if self.sound_mode.as_deref() != Some(mode) =>
                        {
                            self.sound_mode = Some(mode.to_owned());
                        }
                        select::ActiveSoundMode::NoOption => self.sound_mode = None,
                        select::ActiveSoundMode::Option(_) | select::ActiveSoundMode::Unknown => {}
                    },
                );
            }
        }
        let mut changes = Vec::with_capacity(send_capacity(&self.cfg, dirty));
        // Only the media player reads HEOS: the HEOS state is locked while it is built. The
        // volume and the mute do not read it.
        let built = self.heos.as_ref().filter(|_| media).and_then(|link| {
            link.with_player(|heos| {
                let listed = self.lists_repeat_shuffle(Some(heos));
                self.build(Some(heos), dirty, true, &mut changes);
                // No copy of the item if it is the same one. An item without text (no item,
                // or an item with only a picture) is not taken: the item before it stays.
                let item = heos
                    .now_playing
                    .as_ref()
                    .filter(|now| {
                        now.has_text()
                            && self
                                .sent_item
                                .as_ref()
                                .is_none_or(|sent| !Arc::ptr_eq(sent, now))
                    })
                    .cloned();
                (listed, item)
            })
        });
        let listed = if let Some((listed, item)) = built {
            if let Some(item) = item {
                self.sent_item = Some(item);
            }
            listed
        } else {
            if entities::shows(EntityKind::MediaPlayer, dirty) {
                self.build(None, dirty, true, &mut changes);
            }
            // A media send without a HEOS player state.
            media.then(|| self.lists_repeat_shuffle(None)).flatten()
        };
        self.check_repeat_shuffle(listed);
        self.build(None, dirty, false, &mut changes);
        if let Some(entities::Change::MediaPlayer(attrs)) = changes.first()
            && let Some(state) = attrs.state
        {
            use ucr_integration::entity::MediaPlayerState as S;
            self.hold_play_state = false;
            self.player_state_sent = matches!(state, S::On | S::Playing | S::Paused | S::Buffering);
        }
        if changes.is_empty() {
            return;
        }
        self.events.send_event(DeviceEvent::Changes {
            changes,
            start_pending: self.start_pending(),
            keep_late: dirty.any(Dirty::SOUND_SETTINGS) && self.available(),
        });
    }

    /// What [`media_player::lists_repeat_shuffle`] says for the connected receiver and the HEOS
    /// player state `heos`, if there is one. `None` without a connection. A caller with a
    /// player state has locked the HEOS player: the state of the receiver is locked after it.
    fn lists_repeat_shuffle(&self, heos: Option<&PlayerState>) -> Option<bool> {
        let avr = self.avr.as_ref()?;
        let has_heos = avr.info().has_heos();
        avr.with_state(|state| media_player::lists_repeat_shuffle(state, has_heos, heos))
    }

    /// Take the answer of [`Self::lists_repeat_shuffle`] of a media send. A known value that
    /// differs from the one of the media player is logged and reported to the device manager,
    /// which gives the media player its definition. `None` (not known) keeps the value.
    fn check_repeat_shuffle(&mut self, listed: Option<bool>) {
        let Some(listed) = listed.filter(|&listed| listed != self.repeat_shuffle) else {
            return;
        };
        self.repeat_shuffle = listed;
        info!(
            "[{}] media player features: repeat and shuffle {}",
            self.cfg.name,
            if listed { "on" } else { "off" }
        );
        self.events
            .send_repeat_shuffle(Arc::clone(&self.key), listed);
    }

    /// The entities show the values of the receiver: it is connected, or the state is kept.
    fn available(&self) -> bool {
        self.linked() || self.keep_state
    }

    /// The values of a send are not complete: the answers of the start are not in, the entities are
    /// available and the main zone is on. The link then keeps a value that it has when the send has
    /// none, see [`entities::Attributes::keep_known`]. While the entities are not available or the
    /// main zone is not on, most values are empty by rule and must go out. A switch or a number
    /// that is not known then goes out too.
    fn start_pending(&self) -> bool {
        self.start_wait && self.available() && self.main_on()
    }

    /// The main zone is on, in the state of the receiver or in the last state without one.
    fn main_on(&self) -> bool {
        let main_on =
            |state: &State| state.zone(denon_marantz::Zone::Main).power == Some(Power::On);
        self.avr
            .as_ref()
            .map_or_else(|| main_on(&self.last), |avr| avr.with_state(main_on))
    }

    /// Add the attributes that depend on the groups `dirty` to `out`: of the media player if
    /// `player` is true, else of the other entities. See [`push_changes`].
    fn build(
        &self,
        heos: Option<&PlayerState>,
        dirty: Dirty,
        player: bool,
        out: &mut Vec<entities::Change>,
    ) {
        let connected = self.available();
        let artwork = self.last_artwork.as_deref();
        let sound_mode = self.sound_mode.as_deref();
        if let Some(avr) = &self.avr {
            // See `View::play_state_pending`.
            let keep_play_state =
                self.hold_play_state && connected && player && avr.info().has_heos();
            // A borrow of the state: no copy. It is not held longer than this call.
            avr.with_state(|state| {
                let view = View {
                    state,
                    cfg: &self.cfg,
                    connected,
                    artwork_url: artwork,
                    paused: self.paused,
                    sound_mode,
                    sound_groups: self.sound_groups,
                    heos,
                    position: self.heos_position.as_ref().map(position_now),
                    play_state_pending: keep_play_state && heos_source(state),
                    keep_position: heos
                        .and_then(|player| player.now_playing.as_ref())
                        .is_some_and(|now| {
                            self.sent_item.as_ref().is_some_and(|sent| {
                                Arc::ptr_eq(sent, now) || media_player::same_shown_item(sent, now)
                            })
                        }),
                };
                push_changes(&view, dirty, player, out);
            });
        } else {
            let view = View {
                state: &self.last,
                cfg: &self.cfg,
                connected,
                artwork_url: artwork,
                paused: self.paused,
                sound_mode,
                sound_groups: self.sound_groups,
                heos: None,
                position: None,
                play_state_pending: false,
                keep_position: false,
            };
            push_changes(&view, dirty, player, out);
        }
    }

    /// Send the entities that show a group that changed since the last send. Nothing is sent if
    /// a send since the change has sent all entities.
    pub(super) fn flush_emit(&mut self) {
        // A first send that waits for HEOS has all entities.
        if self.heos_wait {
            return;
        }
        let dirty = std::mem::take(&mut self.dirty);
        if !dirty.is_empty() {
            self.send_groups(dirty);
        }
    }

    /// Changes do not come as events: the state is read over HTTP.
    fn needs_poll(&self) -> bool {
        !self.cfg.use_telnet || !self.telnet_up
    }

    /// Read the values `queries` again, after a change that makes the receiver change them
    /// without sending them, see [`Setting::quiet_changes`]. Nothing is read while telnet is down:
    /// after a reconnect the values are read again.
    ///
    /// A busy receiver does not answer every query. The queries without an answer are asked once
    /// more after `page_retry_delay`, see [`Self::reload_again`]. The library leaves a `DC?`
    /// that counts as not answered out of `unanswered`, so it is not asked again. A `DC?` that is
    /// still open at [`RELOAD_ANSWER_LIMIT`] is asked again.
    fn schedule_reload(&mut self, ctx: &mut Ctx<Self>, queries: &[Query]) {
        if !self.telnet_up {
            return;
        }
        for &query in queries {
            if !self.reload_queries.contains(&query) {
                self.reload_queries.push(query);
            }
        }
        if self.reload_due {
            return;
        }
        self.reload_due = true;
        ctx.run_later(RELOAD_DELAY, |act, ctx| act.reload_now(ctx));
    }

    /// Read the values of [`Self::schedule_reload`] now. The Dirac Live filter waits until its
    /// mark is [`RELOAD_DELAY`] old, see [`Self::read_filter_later`]: the read can have been
    /// planned before the last speaker preset change or filter slot select. On a receiver with
    /// Dirac Live the filter is asked also when the receiver does not offer it: the commands of
    /// the speaker settings need it.
    ///
    /// The read after a main zone power on during the start (`power_filter_read`) asks the filter
    /// only when the state has none or its mark is set: the start of a connection can wait for
    /// this read, and it has read the filter itself. A power on after the start has set the mark
    /// and planned the query itself, see [`Self::changed`].
    fn reload_now(&mut self, ctx: &mut Ctx<Self>) {
        self.reload_due = false;
        let power_read = std::mem::take(&mut self.power_filter_read);
        let Some(avr) = self.gated().filter(|_| self.telnet_up) else {
            self.reload_queries.clear();
            return;
        };
        let info = avr.avr().info();
        let dirac = speakers::has_dirac(&self.cfg, avr.avr());
        let asked = |query| info.offers(query) || (dirac && is_filter(query));
        // Checked here and not when the read is planned: the state and the mark can change in
        // between.
        if power_read
            && dirac
            && !self.reload_queries.contains(&Query::DiracFilter)
            && (self.expected.filter.is_set()
                || avr
                    .avr()
                    .with_state(|state| state.device().dirac_filter.is_none()))
        {
            self.reload_queries.push(Query::DiracFilter);
        }
        // Only for a receiver with Dirac Live: no other receiver needs the mark.
        if dirac
            && let Some(wait) = self.expected.filter.settles_in(RELOAD_DELAY)
            && let Some(at) = self
                .reload_queries
                .iter()
                .position(|&query| is_filter(query))
        {
            self.reload_queries.remove(at);
            self.read_filter_later(ctx, wait);
        }
        let asks: Vec<Ask<'static>> = self
            .reload_queries
            .drain(..)
            .filter(|&query| asked(query))
            .map(Ask::from)
            .collect();
        self.read_values(ctx, avr, asks);
    }

    /// Read the Dirac Live filter after `wait`, the time until its mark is [`RELOAD_DELAY`] old.
    /// A mark that is set again in that time makes the read wait again.
    fn read_filter_later(&mut self, ctx: &mut Ctx<Self>, wait: Duration) {
        if self.filter_read_due {
            return;
        }
        self.filter_read_due = true;
        ctx.run_later(wait, |act, ctx| {
            act.filter_read_due = false;
            let Some(avr) = act.gated().filter(|_| act.telnet_up) else {
                return;
            };
            if let Some(wait) = act.expected.filter.settles_in(RELOAD_DELAY) {
                act.read_filter_later(ctx, wait);
            } else if speakers::has_dirac(&act.cfg, avr.avr()) {
                act.read_values(ctx, avr, vec![Ask::Query(Query::DiracFilter)]);
            }
        });
    }

    /// Ask `asks` and wait for the answers, see [`Self::schedule_reload`].
    fn read_values(&self, ctx: &mut Ctx<Self>, avr: discovery::GatedAvr, asks: Vec<Ask<'static>>) {
        if asks.is_empty() {
            return;
        }
        let generation = self.generation;
        // The answer is good for the marks up to this point, see `FilterMark`.
        let filter_asked = asks
            .contains(&Ask::Query(Query::DiracFilter))
            .then(|| self.expected.filter.asked());
        // Changes when telnet goes down or comes up after this point.
        let link = avr.avr().telnet_status();
        let mut closed = self.attempt.subscribe();
        // Only a receiver with Dirac Live gets the filter query when it is absent.
        let always = speakers::has_dirac(&self.cfg, avr.avr()).then_some(Query::DiracFilter);
        let read = async move {
            tokio::select! {
                wait = avr.ask_wait(asks, always, RELOAD_ANSWER_LIMIT) => Some(wait),
                // The connection is closed. The end of the read drops its copy of the `Avr`.
                _ = closed.changed() => None,
            }
        };
        ctx.spawn(read, move |wait, act: &mut Self, ctx| {
            let unanswered = match wait {
                Some(Ok(wait)) => wait.unanswered,
                Some(Err(e)) => {
                    debug!("[{}] values not read: {e}", act.cfg.name);
                    return;
                }
                None => return,
            };
            if let Some(asked) = filter_asked
                && act.generation == generation
                && !unanswered
                    .iter()
                    .any(|text| query_for_text(text) == Some(Query::DiracFilter))
            {
                act.expected.filter.answered(asked);
            }
            if unanswered.is_empty() {
                return;
            }
            ctx.run_later(act.page_retry_delay, move |act, _| {
                act.reload_again(generation, &link, unanswered);
            });
        });
    }

    /// The receiver has Dirac Live, see [`speakers::has_dirac`].
    fn has_dirac(&self) -> bool {
        self.avr
            .as_ref()
            .is_some_and(|avr| speakers::has_dirac(&self.cfg, avr))
    }

    /// Read the Dirac Live filter if the one in the state can be old, see `FilterMark`. It is
    /// called after each command, at the end of the start, when the telnet link is up again and
    /// after lost changes: a command that selects a speaker preset or a filter slot, or that
    /// can turn the main zone on after the start, sets the mark, and a read without an answer is
    /// done again this way. It is also called when such a command tells that its send has ended
    /// (`InternalMsg::FilterMarked`): a step of a remote run does not wait for the end of the
    /// run, and a send can end after its command was answered with a timeout. A read that is
    /// planned already is not planned twice.
    pub(super) fn read_old_filter(&mut self, ctx: &mut Ctx<Self>) {
        if self.expected.filter.is_set() && self.has_dirac() {
            self.schedule_reload(ctx, &[Query::DiracFilter]);
        }
    }

    /// Ask the queries `unanswered` of a read of [`Self::schedule_reload`] once more, so that
    /// their values do not stay old until the next connect. They include the queries that were
    /// still open at [`RELOAD_ANSWER_LIMIT`]: the receiver can have dropped them. It does not
    /// wait for the answers, and it does not ask a third time.
    ///
    /// Nothing is asked if the connection is not the one of `generation`, if telnet is down, or
    /// if `link` shows that telnet went down after the read started: a new connection reads all
    /// values. A query that a planned read has in `reload_queries` is left to that read.
    fn reload_again(
        &self,
        generation: u64,
        link: &watch::Receiver<TelnetStatus>,
        mut unanswered: Vec<Cow<'static, str>>,
    ) {
        if self.generation != generation || !self.telnet_up || link.has_changed().unwrap_or(true) {
            return;
        }
        let Some(avr) = self.gated() else { return };
        unanswered.retain(|text| {
            query_for_text(text).is_none_or(|query| !self.reload_queries.contains(&query))
        });
        if unanswered.is_empty() {
            return;
        }
        let cfg = Arc::clone(&self.cfg);
        debug!(
            "[{}] asking {} telnet queries again: {unanswered:?}",
            cfg.name,
            unanswered.len()
        );
        tokio::task::spawn_local(async move {
            let asks: Vec<Ask<'_>> = unanswered.iter().map(|query| Ask::Raw(query)).collect();
            if let Err(e) = avr.ask(asks).await {
                debug!("[{}] telnet queries not asked again: {e}", cfg.name);
            }
        });
    }

    /// Send all entities soon.
    pub(super) fn schedule_emit(&mut self, ctx: &mut Ctx<Self>) {
        self.mark(Dirty::ALL, ctx);
    }

    /// Send the entities that show a changed setting soon. A setting that no entity shows sends
    /// nothing.
    fn schedule_emit_for(&mut self, change: Change, ctx: &mut Ctx<Self>) {
        let dirty = Dirty::of(change.setting, change.zone);
        if !dirty.is_empty() {
            self.mark(dirty, ctx);
        }
    }

    /// Mark the groups `dirty` and send their entities soon.
    pub(super) fn mark(&mut self, dirty: Dirty, ctx: &mut Ctx<Self>) {
        debug_assert!(
            dirty == Dirty::ALL || !dirty.any(Dirty::POWER),
            "`POWER` is marked only as a part of `ALL`"
        );
        self.dirty |= dirty;
        self.arm_emit(ctx);
    }

    pub(super) fn arm_emit(&mut self, ctx: &mut Ctx<Self>) {
        if !self.emit_due {
            self.emit_due = true;
            ctx.run_later(EMIT_DELAY, |act, _| {
                act.emit_due = false;
                act.flush_emit();
            });
        }
    }

    /// Read the state over HTTP and show if the receiver answers. It does nothing while telnet
    /// reports the changes, or while an earlier read runs. The signal has its own timer, see
    /// `poll_signal`.
    pub(super) fn poll_http(&mut self, ctx: &mut Ctx<Self>) {
        if !self.needs_poll() || self.polling {
            return;
        }
        let Some(avr) = self.gated() else { return };
        self.polling = true;
        let generation = self.generation;
        let read = async move { avr.update().await };
        let handle = ctx.spawn(read, move |result, act: &mut Self, ctx| {
            // A result of an older connection must not clear the flag of the new one.
            if act.generation != generation {
                return;
            }
            if let Err(e) = &result {
                debug!("[{}] read over HTTP failed: {e}", act.cfg.name);
            }
            act.poll_read_done(result.is_ok(), ctx);
        });
        self.timers.poll_read = Some(handle);
    }

    /// Take the result of the read of [`Self::poll_http`]: `ok` if the receiver answered.
    pub(super) fn poll_read_done(&mut self, ok: bool, ctx: &mut Ctx<Self>) {
        self.polling = false;
        self.timers.poll_read = None;
        self.note_http_reads();
        // Changes of the values come as events. The entities show the link too.
        let flipped = self.http_ok != ok;
        self.http_ok = ok;
        if ok {
            self.poll_failures = 0;
            self.http_checked = true;
        } else if self.needs_poll() {
            // A read that ends after telnet came back is not counted.
            self.poll_failures += 1;
            // The receiver can have a new address. Connect again: this searches for its
            // serial number.
            if self.poll_failures >= POLL_FAILURES_BEFORE_RECONNECT && self.want {
                self.poll_failures = 0;
                info!(
                    "[{}] the receiver does not answer, searching it again",
                    self.cfg.name
                );
                self.reconnect_now(ctx);
                return;
            }
        }
        if flipped {
            self.schedule_emit(ctx);
        }
    }

    /// The time of the signal timer, see [`signal_every`].
    pub(super) fn signal_every(&self) -> Option<Duration> {
        let every = signal_every(&self.cfg, self.poll_interval)?;
        Some(self.signal_interval.unwrap_or(every))
    }

    /// Read the signal over HTTP: Audyssey, the signal and the HDMI output
    /// (`update_signal_and_settings`, only on receivers that use `AppCommand`) and the signal
    /// pages. HDR, pixel depth, color space and FRL come only from the video page. With a signal
    /// time of 0, only `update_signal_and_settings`. `POLL_READS` in `config_store` names these
    /// reads: keep them the same.
    ///
    /// In telnet mode it reads only while telnet is down: telnet reports the signal, and on
    /// receivers with `CommApiVers` 0301 or higher the library checks it
    /// (`TelnetConfig::signal_check`). While telnet is down, a blank answer clears values that
    /// telnet gave, for example the Audyssey values of a receiver with Dirac Live; telnet gives
    /// them again after a reconnect. It reads only while the state read works; in telnet mode,
    /// only after a state read that worked since telnet went down. It runs on its own, so a web
    /// interface that does not answer does not delay the state. One read runs at a time.
    pub(super) fn poll_signal(&mut self, ctx: &mut Ctx<Self>) {
        // A slow receiver must not get a new read before the old one is done.
        if self.signal_polling
            || !self.http_ok
            || (self.cfg.use_telnet && (self.telnet_up || !self.http_checked))
        {
            return;
        }
        let Some(avr) = self.gated() else { return };
        self.signal_polling = true;
        let generation = self.generation;
        let pages = self.cfg.signal_secs() > 0;
        let read = async move {
            if pages {
                avr.refresh_signal_pages().await
            } else {
                avr.update_signal_and_settings().await.map(|_| ())
            }
        };
        let handle = ctx.spawn(read, move |result, act: &mut Self, _| {
            // `NothingRead`: no page gave values, for example all answered 404.
            if let Err(e) = result
                && !matches!(e, AvrError::NothingRead)
            {
                debug!("[{}] signal not read: {e}", act.cfg.name);
            }
            if act.generation == generation {
                act.signal_polling = false;
                act.timers.signal_read = None;
                act.note_http_reads();
            }
        });
        self.timers.signal_read = Some(handle);
    }

    /// A new main-zone source, a change of the source list, a main-zone power change, or a title
    /// that plays again ends the pause.
    fn clear_pause(&mut self, change: Change) {
        if !self.paused {
            return;
        }
        if ends_pause(change.setting, change.zone, self.net_audio_playing()) {
            self.paused = false;
        }
    }

    /// Whether network audio plays now.
    pub(super) fn net_audio_playing(&self) -> bool {
        self.avr.as_ref().is_some_and(|avr| {
            avr.with_state(|state| state.device().now_playing.is_playing()) == Some(true)
        })
    }

    /// Log the size and the first names of the sound mode list. Nothing is read when debug is off.
    fn log_sound_modes(&self) {
        if !log::log_enabled!(log::Level::Debug) {
            return;
        }
        let Some(avr) = &self.avr else { return };
        avr.with_state(|state| {
            let modes = state.device().sound_modes.as_slice();
            let mut first = [""; 3];
            for (name, mode) in first.iter_mut().zip(modes) {
                *name = &mode.name;
            }
            let shown = &first[..modes.len().min(first.len())];
            debug!(
                "[{}] sound mode list: {} modes, first {shown:?}",
                self.cfg.name,
                modes.len()
            );
        });
    }

    /// Remember the pause after a media command that worked, and end the hold of the play state.
    /// The receiver sends its own changes: only the media player is sent, and only if the pause
    /// changed or the state was held.
    pub(super) fn track_pause(
        &mut self,
        change: PauseChange,
        was_playing: bool,
        ctx: &mut Ctx<Self>,
    ) {
        let paused = match change {
            PauseChange::Flip => !self.paused && was_playing,
            PauseChange::End => false,
        };
        let held = std::mem::take(&mut self.hold_play_state);
        if paused != self.paused || held {
            self.paused = paused;
            self.mark(Dirty::PLAYER, ctx);
        }
    }
}

/// Add the attributes that depend on the groups `dirty` to `out`: of the media player if `player`
/// is true, else of the other entities, in the order of [`EntityKind::all`].
fn push_changes(view: &View<'_>, dirty: Dirty, player: bool, out: &mut Vec<entities::Change>) {
    if player {
        out.extend(entities::change(view, EntityKind::MediaPlayer, dirty));
    } else {
        let kinds = sent_kinds(view.cfg, dirty).filter(|&kind| kind != EntityKind::MediaPlayer);
        out.extend(kinds.filter_map(|kind| entities::change(view, kind, dirty)));
    }
}

/// Whether a change is of the main zone or of the whole receiver.
const fn is_main(zone: Option<denon_marantz::Zone>) -> bool {
    matches!(zone, None | Some(denon_marantz::Zone::Main))
}

/// What a command that worked does to the remembered pause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PauseChange {
    /// Play or pause: network audio that plays is paused, a pause ends.
    Flip,
    /// The pause ends.
    End,
}

/// What an action does to the remembered pause. `None`: nothing.
pub(super) const fn pause_change(action: &Action) -> Option<PauseChange> {
    match action {
        Action::PlayPause => Some(PauseChange::Flip),
        Action::Stop | Action::Next | Action::Previous | Action::Off | Action::Toggle => {
            Some(PauseChange::End)
        }
        _ => None,
    }
}

/// `query` is the one of the Dirac Live filter.
fn is_filter(query: Query) -> bool {
    query == Query::DiracFilter
}

/// A new main-zone source, a change of the source list or a main-zone power change ends a pause.
/// So does a title that plays again. A new source name can change what the source plays.
const fn ends_pause(setting: Setting, zone: Option<denon_marantz::Zone>, playing: bool) -> bool {
    match setting {
        Setting::Source | Setting::Power => is_main(zone),
        Setting::Sources => true,
        Setting::NowPlaying => playing,
        _ => false,
    }
}

impl DenonActor {
    /// A state change of the receiver. The generation tells which connection sent it. `None` if
    /// changes were lost.
    pub(super) fn changed(&mut self, generation: u64, change: Option<Change>, ctx: &mut Ctx<Self>) {
        if generation != self.generation {
            return;
        }
        if let Some(change) = change {
            // Each speaker preset has its own Dirac Live filter. The read below asks for it. The
            // first report of a connection is no change while the start runs: the start reads
            // the filter itself. A first report after the start can be a change from outside.
            if change.setting == Setting::SpeakerPreset {
                if self.preset_seen || !self.start_wait {
                    self.expected.filter.set();
                }
                self.preset_seen = true;
            }
            let quiet = change.setting.quiet_changes(change.zone);
            if !quiet.is_empty() {
                self.schedule_reload(ctx, quiet);
            }
            self.clear_pause(change);
            // The kept sound mode can be missing from a new list.
            if change.setting == Setting::SoundModes {
                self.sound_mode = None;
                self.log_sound_modes();
            }
            match change.setting {
                Setting::Tuner => {
                    self.save_preset_form();
                    self.schedule_names_save(discovery::Names::TunerPresets, ctx);
                }
                Setting::NetworkPresetNames => {
                    self.schedule_names_save(discovery::Names::NetworkFavorites, ctx);
                }
                Setting::Source | Setting::Power if is_main(change.zone) => {
                    self.main_source_or_power_changed(change.setting, ctx);
                }
                // A new name can change what the main source plays.
                Setting::Sources => self.ask_names(),
                Setting::QuickSelectNames => self.save_reported_quick_selects(),
                Setting::SoundSettings => self.save_sound_values(),
                _ => {}
            }
            self.schedule_emit_for(change, ctx);
            // HEOS is waited for only while the main zone plays network audio. After the line
            // above: a first send that goes out here also covers this change.
            if matches!(change.setting, Setting::Source | Setting::Power) && is_main(change.zone) {
                self.check_heos_wait(ctx);
            }
        } else {
            self.changes_lost(ctx);
        }
    }

    /// The source or the power of the main zone changed. `setting` is `Setting::Source` or
    /// `Setting::Power`.
    fn main_source_or_power_changed(&mut self, setting: Setting, ctx: &mut Ctx<Self>) {
        if setting == Setting::Power {
            self.on_probe(ProbeEvent::Power, ctx);
        }
        // The library sends a change only when the value changed, or for the source, when its
        // kind changed.
        if let Some(avr) = &self.avr {
            let main = denon_marantz::Zone::Main;
            if setting == Setting::Power {
                debug!(
                    "[{}] power: {:?}",
                    self.cfg.name,
                    avr.with_state(|state| state.zone(main).power)
                );
            } else {
                debug!(
                    "[{}] source: {}",
                    self.cfg.name,
                    avr.with_state(|state| format!("{:?}", state.zone(main).source))
                );
            }
        }
        self.ask_names();
        // A receiver in standby can leave the query for the Dirac Live filter without an answer,
        // and `speakers::check` holds commands back while the filter is not known. During the
        // start, the read asks the filter only if it is not known or its mark is set at that
        // time, see `Self::reload_now`. After the start, the filter of the state is from before
        // the standby: its mark is set, and the read always asks it. The answer to this read
        // takes the mark away. A command of the driver that can turn the main zone on has set
        // the mark before this report, see `Expected::mark_around` and
        // `Expected::mark_main_on`.
        if setting == Setting::Power && self.has_dirac() && self.main_on() {
            if self.start_wait {
                self.power_filter_read = true;
                self.schedule_reload(ctx, &[]);
            } else {
                self.expected.filter.set();
                self.schedule_reload(ctx, &[Query::DiracFilter]);
            }
        }
    }

    /// Changes were lost.
    fn changes_lost(&mut self, ctx: &mut Ctx<Self>) {
        self.save_reported_quick_selects();
        self.save_sound_values();
        self.schedule_emit(ctx);
        // A lost change can be the main-zone power or source.
        self.check_heos_wait(ctx);
        // It can also be the speaker preset, which has its own Dirac Live filter.
        self.preset_seen = self
            .avr
            .as_ref()
            .is_some_and(|avr| avr.with_state(|state| state.device().speaker_preset.is_some()));
        self.expected.filter.set();
        self.read_old_filter(ctx);
    }
}

/// The time of the signal timer, see `DeviceConfig::signal_secs`, rounded up to a multiple of the
/// HTTP poll time (`poll`), at least one. It reads over HTTP, so the reads of the state and of the
/// signal stay apart. In telnet mode, 0 turns it off.
fn signal_every(cfg: &DeviceConfig, poll: Duration) -> Option<Duration> {
    let secs = cfg.signal_secs();
    if cfg.use_telnet && secs == 0 {
        return None;
    }
    let poll_ms = u64::try_from(poll.as_millis()).unwrap_or(u64::MAX).max(1);
    let steps = (u64::from(secs) * 1000).div_ceil(poll_ms).max(1);
    Some(Duration::from_millis(steps.saturating_mul(poll_ms)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_signal_timer_is_a_multiple_of_the_http_poll() {
        let every = |use_telnet, secs| {
            let cfg: DeviceConfig =
                serde_json::from_str(r#"{"id":"A","name":"N","address":"h"}"#).expect("json");
            let cfg = DeviceConfig {
                use_telnet,
                signal_poll_secs: secs,
                ..cfg
            };
            signal_every(&cfg, HTTP_POLL_INTERVAL)
        };
        let secs = |s| Some(Duration::from_secs(s));
        assert_eq!(None, every(true, Some(0)));
        assert_eq!(secs(10), every(true, None));
        assert_eq!(secs(30), every(true, Some(30)));
        // A multiple of the poll time.
        assert_eq!(secs(20), every(true, Some(15)));
        assert_eq!(secs(20), every(false, Some(11)));
        // In HTTP mode 0 still reads `AppCommand0300`.
        assert_eq!(secs(10), every(false, Some(0)));
        assert_eq!(secs(10), every(false, Some(5)));
        assert_eq!(secs(30), every(false, Some(30)));
    }

    #[test]
    fn only_the_actions_that_end_or_flip_a_pause_change_it() {
        assert_eq!(Some(PauseChange::Flip), pause_change(&Action::PlayPause));
        for action in [
            Action::Stop,
            Action::Next,
            Action::Previous,
            Action::Off,
            Action::Toggle,
        ] {
            assert_eq!(Some(PauseChange::End), pause_change(&action), "{action:?}");
        }
        for action in [Action::On, Action::VolumeUp, Action::Mute(true)] {
            assert_eq!(None, pause_change(&action), "{action:?}");
        }
    }

    #[test]
    fn a_new_source_a_source_list_change_or_a_power_change_end_the_pause() {
        let main = Some(denon_marantz::Zone::Main);
        assert!(ends_pause(Setting::Source, main, false));
        assert!(ends_pause(Setting::Source, None, false));
        assert!(ends_pause(Setting::Sources, None, false));
        assert!(ends_pause(Setting::Power, main, false));
    }

    #[test]
    fn a_change_in_another_zone_does_not_end_the_pause() {
        for zone in [denon_marantz::Zone::Zone2, denon_marantz::Zone::Zone3] {
            assert!(!ends_pause(Setting::Source, Some(zone), false));
            assert!(!ends_pause(Setting::Power, Some(zone), false));
        }
    }

    #[test]
    fn a_title_that_plays_again_ends_the_pause() {
        assert!(ends_pause(Setting::NowPlaying, None, true));
        assert!(!ends_pause(Setting::NowPlaying, None, false));
        assert!(!ends_pause(Setting::Volume, None, true));
    }
}
