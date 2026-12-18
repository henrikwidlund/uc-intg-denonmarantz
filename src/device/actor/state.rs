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
use crate::entities::media_player::Action;
use crate::entities::{self, EntityKind, SelectKind, SensorKind, View, media_player, select};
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
/// The answers of the start are not in: the sends are marked, see
/// [`DenonActor::start_pending`]. The bit stays after the connection is closed: the last state
/// is not complete either.
pub(super) const START_PENDING: u8 = 1;
/// The sends wait for HEOS, see [`DenonActor::heos_pending`]. Nothing is sent.
pub(super) const HEOS_PENDING: u8 = 2;

impl DenonActor {
    /// Send the attributes of all entities to the link. It sends only the changed ones on.
    /// Nothing is sent while the first send of a connection waits for HEOS: that send has all
    /// entities.
    pub(super) fn emit(&mut self) {
        if self.first_emit & HEOS_PENDING == 0 {
            self.emit_now();
        }
    }

    /// Send the attributes of all entities, also while the first send waits for HEOS.
    fn emit_now(&mut self) {
        self.dirty_labels = true;
        self.emit_changed();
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
        self.first_emit = START_PENDING;
        self.hold_play_state = self.player_state_sent;
        self.heos_wait_until = Some(tokio::time::Instant::now() + self.first_emit_limit);
        if self.heos_pending() {
            self.first_emit |= HEOS_PENDING;
        }
        let limit = ctx.run_later(self.first_emit_limit, |act, _| {
            act.timers.heos_limit = None;
            if act.first_emit & HEOS_PENDING != 0 {
                debug!(
                    "[{}] the first values are sent before HEOS is ready",
                    act.cfg.name
                );
                act.first_emit &= !HEOS_PENDING;
                act.first_send();
            }
        });
        if let Some(old) = self.timers.heos_limit.replace(limit) {
            ctx.cancel(old);
        }
        let limit = ctx.run_later(self.start_answer_limit, |act, ctx| {
            act.timers.start_limit = None;
            if act.first_emit & START_PENDING != 0 {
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
        if self.first_emit & HEOS_PENDING == 0 {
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
        self.emit_now();
    }

    /// The answers of the start are in, or their time limit is over: send all entities without
    /// the mark. The source can come with these answers, so the wait for HEOS is checked before
    /// the send. Returns true if it sent all entities.
    #[must_use]
    pub(super) fn start_answered(&mut self, ctx: &mut Ctx<Self>) -> bool {
        if self.first_emit & START_PENDING == 0 {
            return false;
        }
        self.first_emit &= !START_PENDING;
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
        let waited = self.first_emit & HEOS_PENDING != 0;
        self.check_heos_wait(ctx);
        if self.first_emit != 0 {
            return false;
        }
        // The end of a wait for HEOS has sent all entities.
        if !waited {
            self.emit_now();
        }
        true
    }

    /// The wait for HEOS is over: send all entities. The time limit of the wait ends too: a
    /// later change does not start the wait again.
    pub(super) fn end_heos_wait(&mut self, ctx: &mut Ctx<Self>) {
        if self.first_emit & HEOS_PENDING == 0 {
            return;
        }
        self.first_emit &= !HEOS_PENDING;
        if let Some(limit) = self.timers.heos_limit.take() {
            ctx.cancel(limit);
        }
        self.first_send();
    }

    /// Send the attributes of all entities. The selects with many options give only their current
    /// option, unless their options changed.
    fn emit_changed(&mut self) {
        self.dirty_full = false;
        self.dirty_part = 0;
        let labels = std::mem::take(&mut self.dirty_labels);
        self.emit_kinds(|_| true, labels, false);
    }

    /// Send the attributes of the entities that `keep` takes. Without `labels`, the selects with
    /// many options give only their current option. With `levels`, the media player gives only
    /// its volume and mute.
    fn emit_kinds(&mut self, keep: impl Fn(EntityKind) -> bool, labels: bool, levels: bool) {
        let with_player = keep(EntityKind::MediaPlayer);
        if let Some(avr) = &self.avr {
            // Only the media player with all attributes shows the picture.
            if with_player && !levels {
                self.last_artwork = avr.artwork_url();
            }
            // The volume and the mute do not use the sound mode.
            if !levels {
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
        let player = |kind| kind == EntityKind::MediaPlayer;
        // The media player is the first entity of the send.
        let mut changes = Vec::new();
        if with_player {
            // Only the media player reads HEOS: the HEOS state is locked while it is built. The
            // volume and the mute do not read it.
            let built = self.heos.as_ref().filter(|_| !levels).and_then(|link| {
                link.with_player(|heos| {
                    self.build(Some(heos), player, labels, levels, &mut changes);
                    // No copy of the item if it is the same one. An item without text (no item,
                    // or an item with only a picture) is not taken: the item before it stays.
                    heos.now_playing
                        .as_ref()
                        .filter(|now| {
                            media_player::has_text(now)
                                && self
                                    .sent_item
                                    .as_ref()
                                    .is_none_or(|sent| !Arc::ptr_eq(sent, now))
                        })
                        .cloned()
                })
            });
            match built {
                Some(Some(item)) => self.sent_item = Some(item),
                Some(None) => {}
                None => self.build(None, player, labels, levels, &mut changes),
            }
        }
        let others = |kind| !player(kind) && keep(kind);
        self.build(None, others, labels, levels, &mut changes);
        if let Some(entities::Change::MediaPlayer(attrs)) = changes.first()
            && let Some(state) = attrs.state
        {
            use ucr_integration::entity::MediaPlayerState as S;
            self.hold_play_state = false;
            self.player_state_sent = matches!(state, S::On | S::Playing | S::Paused | S::Buffering);
        }
        self.events.send_event(DeviceEvent::Changes {
            changes,
            start_pending: self.start_pending(),
        });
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
        let main_on =
            |state: &State| state.zone(denon_marantz::Zone::Main).power == Some(Power::On);
        self.first_emit & START_PENDING != 0
            && self.available()
            && self
                .avr
                .as_ref()
                .map_or_else(|| main_on(&self.last), |avr| avr.with_state(main_on))
    }

    /// Add the attributes of the entities that `keep` takes to `out`. See [`build_changes`].
    fn build(
        &self,
        heos: Option<&PlayerState>,
        keep: impl Fn(EntityKind) -> bool,
        labels: bool,
        levels: bool,
        out: &mut Vec<entities::Change>,
    ) {
        let connected = self.available();
        let artwork = self.last_artwork.as_deref();
        let sound_mode = self.sound_mode.as_deref();
        if let Some(avr) = &self.avr {
            // See `View::play_state_pending`.
            let keep_play_state = self.hold_play_state
                && connected
                && keep(EntityKind::MediaPlayer)
                && avr.info().has_heos();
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
                build_changes(&view, keep, labels, levels, out);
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
            build_changes(&view, keep, labels, levels, out);
        }
    }

    /// Send what the changes since the last send can have changed. A volume, mute or title change
    /// builds only the entities that show them: this is most of the events. A volume or mute
    /// change alone builds only these two attributes of the media player. Nothing is sent if a
    /// send since the change has sent all entities.
    pub(super) fn flush_emit(&mut self) {
        // A first send that waits for HEOS has all entities.
        if self.first_emit & HEOS_PENDING != 0 {
            return;
        }
        if self.dirty_full {
            self.emit_changed();
            return;
        }
        let part = std::mem::take(&mut self.dirty_part);
        if part == 0 {
            return;
        }
        let levels = part & PART_PLAYER == 0;
        self.emit_kinds(|kind| part_bit(kind) & part != 0, false, levels);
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
        ctx.run_later(RELOAD_DELAY, |act, ctx| {
            act.reload_due = false;
            let Some(avr) = act.gated().filter(|_| act.telnet_up) else {
                act.reload_queries.clear();
                return;
            };
            let info = avr.avr().info();
            let asks: Vec<Ask<'static>> = act
                .reload_queries
                .drain(..)
                .filter(|&query| info.offers(query))
                .map(Ask::from)
                .collect();
            let generation = act.generation;
            // Changes when telnet goes down or comes up after this point.
            let link = avr.avr().telnet_status();
            let mut closed = act.attempt.subscribe();
            let read = async move {
                tokio::select! {
                    wait = avr.ask_wait(asks, RELOAD_ANSWER_LIMIT) => Some(wait),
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
                if unanswered.is_empty() {
                    return;
                }
                ctx.run_later(act.page_retry_delay, move |act, _| {
                    act.reload_again(generation, &link, unanswered);
                });
            });
        });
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
        self.dirty_full = true;
        self.dirty_labels = true;
        self.arm_emit(ctx);
    }

    /// Send the entities of a changed setting soon.
    fn schedule_emit_for(&mut self, change: Change, ctx: &mut Ctx<Self>) {
        match setting_parts(change.setting) {
            Some(part) => self.dirty_part |= part,
            None => self.dirty_full = true,
        }
        // The selects with many options have no options while the main zone is off. New names
        // come with `save_names`.
        if change.setting == Setting::Power && is_main(change.zone) {
            self.dirty_labels = true;
        }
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
                self.lost_connection(ctx);
                self.attempts = 0;
                self.connect(ctx);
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
            self.dirty_part |= PART_PLAYER;
            self.arm_emit(ctx);
        }
    }
}

/// The entities that a volume, mute or title change can change, as bits.
const fn setting_parts(setting: Setting) -> Option<u8> {
    match setting {
        Setting::Volume => Some(PART_LEVELS | PART_VOLUME_DB | PART_VOLUME_ABSOLUTE),
        Setting::Muted => Some(PART_LEVELS | PART_MUTE),
        Setting::NowPlaying => Some(PART_PLAYER),
        _ => None,
    }
}

/// The media player with all attributes.
pub(super) const PART_PLAYER: u8 = 1;
const PART_VOLUME_DB: u8 = 2;
const PART_VOLUME_ABSOLUTE: u8 = 4;
const PART_MUTE: u8 = 8;
/// The media player with its volume and mute only, see [`media_player::level_attributes`].
/// `PART_PLAYER` includes them.
const PART_LEVELS: u8 = 16;

/// The bits of an entity in `setting_parts`. Zero: the entity is in no part.
const fn part_bit(kind: EntityKind) -> u8 {
    match kind {
        EntityKind::MediaPlayer => PART_PLAYER | PART_LEVELS,
        EntityKind::Sensor(SensorKind::VolumeDb) => PART_VOLUME_DB,
        EntityKind::Sensor(SensorKind::VolumeAbsolute) => PART_VOLUME_ABSOLUTE,
        EntityKind::Sensor(SensorKind::Mute) => PART_MUTE,
        _ => 0,
    }
}

/// The selects with many options: their options change only with the main-zone power or new
/// stored names.
const fn has_many_options(kind: EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::Select(SelectKind::NetworkFavorite | SelectKind::TunerPreset)
    )
}

/// Add the attributes of the entities that `keep` takes to `out`. Without `labels`, the selects
/// with many options give only their current option. With `levels`, the media player gives only
/// its volume and mute: the link keeps its other attributes.
fn build_changes(
    view: &View<'_>,
    keep: impl Fn(EntityKind) -> bool,
    labels: bool,
    levels: bool,
    out: &mut Vec<entities::Change>,
) {
    let kinds = EntityKind::all(view.cfg).filter(|kind| keep(*kind));
    out.extend(kinds.map(|kind| {
        if levels && kind == EntityKind::MediaPlayer {
            entities::Change::MediaPlayer(Box::new(media_player::level_attributes(view)))
        } else if labels || !has_many_options(kind) {
            entities::attributes(view, kind)
        } else {
            entities::current_attributes(view, kind)
        }
    }));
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
                    if change.setting == Setting::Power {
                        self.on_probe(ProbeEvent::Power, ctx);
                    }
                    // The library sends a change only when the value changed, or for the
                    // source, when its kind changed.
                    if let Some(avr) = &self.avr {
                        let main = denon_marantz::Zone::Main;
                        if change.setting == Setting::Power {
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
                }
                // A new name can change what the main source plays.
                Setting::Sources => self.ask_names(),
                Setting::QuickSelectNames => self.save_reported_quick_selects(),
                _ => {}
            }
            self.schedule_emit_for(change, ctx);
            // HEOS is waited for only while the main zone plays network audio. After the line
            // above: a first send that goes out here also covers this change.
            if matches!(change.setting, Setting::Source | Setting::Power) && is_main(change.zone) {
                self.check_heos_wait(ctx);
            }
        } else {
            // Changes were lost.
            self.save_reported_quick_selects();
            self.schedule_emit(ctx);
            // A lost change can be the main-zone power or source.
            self.check_heos_wait(ctx);
        }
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
    use denon_marantz::State;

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

    fn test_state(lines: &[&str]) -> State {
        use denon_marantz::proto::telnet::Message;
        let mut state = State::new(true);
        for line in lines {
            let message = Message::parse(line).expect("message");
            state.apply_message(&message);
        }
        state
    }

    /// The entities whose attributes differ between two states.
    fn changed_kinds(before: &State, after: &State) -> Vec<EntityKind> {
        let cfg = DeviceConfig {
            address: "192.0.2.1".into(),
            ..crate::test_support::test_cfg()
        };
        let all = |state: &State| {
            let mode = select::active_sound_mode(state, true).option();
            let view = View {
                state,
                cfg: &cfg,
                connected: true,
                artwork_url: None,
                paused: false,
                sound_mode: mode,
                sound_groups: true,
                heos: None,
                position: None,
                play_state_pending: false,
                keep_position: false,
            };
            let mut changes = Vec::new();
            build_changes(&view, |_| true, true, false, &mut changes);
            changes
        };
        all(before)
            .into_iter()
            .zip(all(after))
            .filter(|(a, b)| a != b)
            .map(|(a, _)| a.kind())
            .collect()
    }

    /// A partial send must contain every entity that the change can change: a missed entity would
    /// show an old value.
    #[test]
    fn a_partial_send_has_all_the_entities_that_the_change_changes() {
        let base = [
            "PWON",
            "MV45",
            "MUOFF",
            "SINET",
            "NSE0Now Playing",
            "NSE1A Title",
        ];
        for (setting, change) in [
            (Setting::Volume, "MV46"),
            (Setting::Muted, "MUON"),
            (Setting::NowPlaying, "NSE1Another Title"),
            (Setting::NowPlaying, "NSE2An Artist"),
        ] {
            let before = test_state(&base);
            let mut lines = base.to_vec();
            lines.push(change);
            let after = test_state(&lines);
            let part = setting_parts(setting).expect("a partial setting");
            let changed = changed_kinds(&before, &after);
            assert!(!changed.is_empty(), "{change} changes nothing");
            for kind in changed {
                assert!(
                    part_bit(kind) & part != 0,
                    "{change} changes {kind:?}, which is not sent"
                );
            }
        }
    }

    /// The media player of a volume or mute change has only the volume and the mute. They must be
    /// all the attributes that such a change changes: the link keeps the other ones.
    #[test]
    fn a_volume_or_mute_change_changes_only_the_attributes_that_are_sent() {
        let cfg = DeviceConfig {
            address: "192.0.2.1".into(),
            ..crate::test_support::test_cfg()
        };
        let player = |state: &State, levels: bool| {
            let view = View {
                state,
                cfg: &cfg,
                connected: true,
                artwork_url: None,
                paused: false,
                sound_mode: None,
                sound_groups: true,
                heos: None,
                position: None,
                play_state_pending: false,
                keep_position: false,
            };
            let mut changes = Vec::new();
            let keep = |kind| kind == EntityKind::MediaPlayer;
            build_changes(&view, keep, false, levels, &mut changes);
            assert_eq!(1, changes.len());
            let change = changes.pop().expect("the media player");
            assert_eq!(EntityKind::MediaPlayer, change.kind());
            entities::tests::json(&change)
        };
        let base = ["PWON", "MV45", "MUOFF", "SINET"];
        for (setting, change) in [(Setting::Volume, "MV46"), (Setting::Muted, "MUON")] {
            let part = setting_parts(setting).expect("a partial setting");
            assert_eq!(0, part & PART_PLAYER, "{change}");
            assert_ne!(0, part & PART_LEVELS, "{change}");
            let before = test_state(&base);
            let mut lines = base.to_vec();
            lines.push(change);
            let after = test_state(&lines);
            let (old, new) = (player(&before, false), player(&after, false));
            let sent = player(&after, true);
            let keys: Vec<&str> = sent.keys().map(String::as_str).collect();
            assert_eq!(vec!["muted", "volume"], keys);
            let mut changed = 0;
            for (key, value) in &new {
                if old.get(key) != Some(value) {
                    assert_eq!(Some(value), sent.get(key), "{change} changes {key}");
                    changed += 1;
                }
            }
            assert_eq!(1, changed, "{change}");
        }
        // A title change sends all attributes.
        assert_eq!(Some(PART_PLAYER), setting_parts(Setting::NowPlaying));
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
    fn other_settings_send_all_entities() {
        for setting in [
            Setting::Power,
            Setting::Source,
            Setting::SoundMode,
            Setting::Signal,
        ] {
            assert_eq!(None, setting_parts(setting), "{setting:?}");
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
