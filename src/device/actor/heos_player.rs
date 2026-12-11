// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! HEOS link of the receiver: player state, position and commands.

use super::DenonActor;
use super::command::{command_name, sent};
use super::probe::ProbeEvent;
use super::state::{HEOS_PENDING, PART_PLAYER};
use crate::device::RefreshPosition;
use crate::device::commands;
use crate::device::heos;
use crate::entities::media_player;
use crate::entities::media_player::Action;
use crate::errors::ServiceError;
use actix::prelude::*;
use denon_marantz::heos::{Change as HeosChange, Position};
use denon_marantz::proto::{PlayingKind, Power};
use denon_marantz::{Avr, HeosPlayerStatus, State, Zone};
use futures::StreamExt;
use jiff::SignedDuration;
use log::{debug, info};
use std::sync::Arc;
use tokio::time::Instant;
use tokio_stream::wrappers::{BroadcastStream, WatchStream};

/// A change of the HEOS players. The generation tells which connection sent it. `None` if changes
/// were lost.
#[derive(Message)]
#[rtype(result = "()")]
struct HeosChanged(u64, Option<HeosChange>);

/// The HEOS player of the receiver is ready, or not anymore. The generation tells which connection
/// sent it.
#[derive(Message)]
#[rtype(result = "()")]
struct HeosStatusChanged(u64, HeosPlayerStatus);

/// A HEOS position with the wall-clock time of its `at`.
#[derive(Debug, Clone, Copy)]
pub(super) struct HeosPosition {
    pub position: Position,
    /// The wall-clock time of `position.at`.
    pub wall_at: jiff::Timestamp,
}

/// The position for a send now, see [`shown_position_at`].
pub(super) fn position_now(position: &HeosPosition) -> media_player::Position {
    shown_position_at(position, Instant::now())
}

/// The position at `now` in whole seconds, rounded down, with the length and the time of the
/// position. It is not more than the length: [`Position::ms_at`] stops at the length. While HEOS
/// plays, the time is the moment at which HEOS was at that whole second. While HEOS is paused,
/// it is the time of the HEOS position. So two sends in the same second give the same values,
/// and the Remote counts on from the right time.
fn shown_position_at(heos: &HeosPosition, now: Instant) -> media_player::Position {
    let position = &heos.position;
    let secs = position.ms_at(now) / 1000;
    let updated_at = if position.playing {
        (secs * 1000)
            .checked_signed_diff(position.position_ms)
            .and_then(|ms| {
                heos.wall_at
                    .checked_add(SignedDuration::from_millis(ms))
                    .ok()
            })
            .unwrap_or(heos.wall_at)
    } else {
        heos.wall_at
    };
    media_player::Position {
        position: secs,
        duration: position.duration_secs(),
        updated_at: Some(updated_at),
    }
}

/// The reported position must change: it is the first one or it is gone, it jumped, or the play
/// state or the length changed. `new` is compared with `old` counted on to the time of `new`.
fn position_moved(old: Option<&Position>, new: Option<&Position>) -> bool {
    match (old, new) {
        (None, None) => false,
        (Some(old), Some(new)) => {
            old.playing != new.playing
                || old.duration_secs() != new.duration_secs()
                || old.ms_at(new.at).abs_diff(new.position_ms) >= POSITION_JUMP_MS
        }
        _ => true,
    }
}

/// A position that differs this much from the expected one is sent. HEOS reports the position
/// every few seconds: a smaller difference is the Remote's own count.
const POSITION_JUMP_MS: u64 = 2000;

/// The wall clock moved by more than this against the monotonic clock: the wall-clock time of
/// the kept position is wrong, and the position is taken again.
const WALL_CLOCK_STEP: SignedDuration = SignedDuration::from_millis(500);

/// The wall clock moved since `heos` was taken, for example by NTP or by hand: `wall_at` counted
/// on to `now` differs from `wall_now` by more than [`WALL_CLOCK_STEP`].
fn wall_clock_moved(heos: &HeosPosition, now: Instant, wall_now: jiff::Timestamp) -> bool {
    let since = now.saturating_duration_since(heos.position.at);
    heos.wall_at
        .checked_add(since)
        .ok()
        .is_none_or(|expected| wall_now.duration_since(expected).abs() > WALL_CLOCK_STEP)
}

/// A new HEOS position must be taken and sent: [`position_moved`], or [`wall_clock_moved`]
/// for the kept position.
fn take_position(
    old: Option<&HeosPosition>,
    new: Option<&Position>,
    now: Instant,
    wall_now: jiff::Timestamp,
) -> bool {
    position_moved(old.map(|old| &old.position), new)
        || old.is_some_and(|old| wall_clock_moved(old, now, wall_now))
}

/// The main zone is on and plays network audio: HEOS can give what the media player shows.
pub(super) fn heos_source(state: &State) -> bool {
    state.zone(Zone::Main).power == Some(Power::On)
        && state.main_playing_kind() == Some(PlayingKind::NetAudio)
}

impl DenonActor {
    /// Follow the HEOS player of the receiver, if it has one (`CommApiVers` 0301 or higher). The
    /// start of the library opens HEOS, finds the player and tries a failed first connect again.
    pub(super) fn watch_heos(&self, ctx: &mut Context<Self>) {
        let Some(avr) = &self.avr else { return };
        if !avr.info().has_heos() {
            return;
        }
        let generation = self.heos_generation;
        let status = WatchStream::new(avr.watch_heos_status())
            .map(move |status| HeosStatusChanged(generation, status));
        ctx.add_message_stream(status);
        // A lost change can be about this player.
        let changes = BroadcastStream::new(avr.heos_changes())
            .map(move |change| HeosChanged(generation, change.ok()));
        ctx.add_message_stream(changes);
    }

    /// Stop following HEOS. Dropping the `Avr` in `close` closes the connection and ends the
    /// connect tries of the library. A command that runs keeps its copy of the player until it
    /// ends.
    pub(super) fn drop_heos(&mut self) {
        self.heos_generation += 1;
        self.heos = None;
        self.heos_position = None;
    }

    /// HEOS can still change what the media player shows first: the main zone is on and plays
    /// network audio, and HEOS connects, did not give all values of its player yet, or failed to
    /// connect and the next try of the library comes before the end of the wait (see
    /// [`Self::heos_retry_in_time`]).
    /// The repeat and shuffle modes are the last values that HEOS gives. The play state is not
    /// checked: it can stay unknown, for example for some stations.
    pub(super) fn heos_pending(&self) -> bool {
        let Some(avr) = &self.avr else { return false };
        if !avr.info().has_heos() {
            return false;
        }
        if !avr.with_state(heos_source) {
            return false;
        }
        let status = *avr.watch_heos_status().borrow();
        match status {
            HeosPlayerStatus::Connecting => true,
            // The player of the actor: the library can be ready before the actor shows it.
            HeosPlayerStatus::Ready(_) => self.heos.as_ref().is_none_or(|link| {
                link.with_player(|state| state.play_mode().is_none())
                    .unwrap_or(false)
            }),
            HeosPlayerStatus::Failed(_) => self.heos_retry_in_time(avr),
            _ => false,
        }
    }

    /// After a failed connect, the next try of the library comes before the end of the wait of
    /// the first send. False if the library does not try again. Read it after each change of the
    /// HEOS status: the library sets the time before the status says that the connect failed.
    fn heos_retry_in_time(&self, avr: &Avr) -> bool {
        avr.heos_next_try()
            .zip(self.heos_wait_until)
            .is_some_and(|(next, until)| next < until)
    }

    /// Until the time limit of the first send: make the sends wait for HEOS, or end that wait, as
    /// [`Self::heos_pending`] says. Call it after each change of the HEOS status, the HEOS
    /// player, the main-zone power or the main-zone source.
    pub(super) fn check_heos_wait(&mut self, ctx: &mut Context<Self>) {
        if self.timers.heos_limit.is_none() {
            return;
        }
        if self.heos_pending() {
            self.first_emit |= HEOS_PENDING;
        } else {
            self.end_heos_wait(ctx);
        }
    }

    /// Show the HEOS player, or stop showing it.
    fn set_heos(&mut self, link: Option<heos::Link>, ctx: &mut Context<Self>) {
        if link.is_none() && self.heos.is_none() {
            return;
        }
        self.heos = link;
        self.heos_position = None;
        self.update_position();
        self.dirty_part |= PART_PLAYER;
        self.arm_emit(ctx);
    }

    /// Take the HEOS position if [`take_position`] is true. Returns true if the position changed:
    /// it then needs a send. Each send of the media player has the position of
    /// [`position_now`].
    fn update_position(&mut self) -> bool {
        // The wall clock first: `wall_at` is then never after the moment of `now`.
        let wall_now = jiff::Timestamp::now();
        let now = Instant::now();
        let position = self
            .heos
            .as_ref()
            .and_then(|link| link.with_player(|player| player.position_at(now)).flatten());
        let changed = take_position(
            self.heos_position.as_ref(),
            position.as_ref(),
            now,
            wall_now,
        );
        if changed {
            // `position_at` gives a position at `now`.
            self.heos_position = position.map(|position| HeosPosition {
                position,
                wall_at: wall_now,
            });
        }
        changed
    }

    /// The HEOS player and the action of a command that goes to HEOS: the actions of
    /// [`commands::is_heos_action`], while the media player shows HEOS. `None` if the command does
    /// not go to HEOS.
    pub(super) fn heos_target(&self, job: &commands::Job) -> Option<(heos::Link, Action)> {
        let link = self.heos.as_ref()?;
        let avr = self.avr.as_ref()?;
        let action = job.action()?;
        if !commands::is_heos_action(action) || !link.in_use(avr) {
            return None;
        }
        // The actions for HEOS hold no text: the copy does not allocate.
        Some((link.clone(), action.clone()))
    }

    /// Run a command of [`Self::heos_target`] on HEOS. It does not wait for the commands of the
    /// receiver: HEOS is another connection.
    pub(super) fn heos_command(
        &self,
        link: heos::Link,
        action: Action,
        job: commands::Job,
    ) -> ResponseActFuture<Self, Result<(), ServiceError>> {
        let cfg = Arc::clone(&self.cfg);
        Box::pin(
            async move {
                let msg = job.msg();
                let result = commands::heos_run(&link, &action, Some(msg.deadline)).await;
                sent(result, &cfg.name, command_name(msg), false)
            }
            .into_actor(self),
        )
    }
}

impl Handler<HeosChanged> for DenonActor {
    type Result = ();

    fn handle(&mut self, msg: HeosChanged, ctx: &mut Self::Context) {
        let Some(link) = self.heos.as_ref().filter(|_| msg.0 == self.heos_generation) else {
            return;
        };
        if msg
            .1
            .as_ref()
            .is_some_and(|change| !heos::concerns(link.pid(), change))
        {
            return;
        }
        // The library sends a play state change when the value changed, and after the library lost
        // changes. Changes lost here come as `None` and are not logged.
        if matches!(msg.1, Some(HeosChange::PlayState(_))) {
            debug!(
                "[{}] HEOS play state: {:?}",
                self.cfg.name,
                link.with_player(|player| player.play_state).flatten()
            );
        }
        // A position that the Remote counts on by itself is not sent.
        let progress = matches!(msg.1, Some(HeosChange::Progress(_)));
        let send = self.update_position() || !progress;
        if send {
            self.dirty_part |= PART_PLAYER;
        }
        // After the flag: a first send that goes out here also covers this change.
        self.check_heos_wait(ctx);
        if send {
            self.arm_emit(ctx);
        }
    }
}

impl Handler<RefreshPosition> for DenonActor {
    type Result = ();

    fn handle(&mut self, _: RefreshPosition, ctx: &mut Self::Context) {
        // Takes the position again after a step of the wall clock, see `take_position`. A change
        // goes out like a HEOS change, also a position that HEOS cleared.
        let changed = self.update_position();
        if self.heos_position.is_none() && !changed {
            return;
        }
        let in_use = self
            .heos
            .as_ref()
            .zip(self.avr.as_ref())
            .is_some_and(|(link, avr)| link.in_use(avr));
        if changed || in_use {
            self.dirty_part |= PART_PLAYER;
            self.arm_emit(ctx);
        }
    }
}

impl Handler<HeosStatusChanged> for DenonActor {
    type Result = ();

    fn handle(&mut self, msg: HeosStatusChanged, ctx: &mut Self::Context) {
        if msg.0 != self.heos_generation {
            return;
        }
        let name = &self.cfg.name;
        let link = match msg.1 {
            HeosPlayerStatus::Ready(_) => {
                let link = self
                    .avr
                    .as_ref()
                    .and_then(|avr| avr.heos())
                    .and_then(|player| heos::Link::new(&player, name));
                if link.is_some() {
                    info!("[{name}] HEOS connected");
                } else if self.heos.is_some() {
                    debug!("[{name}] HEOS player lost: {:?}", msg.1);
                }
                link
            }
            status => {
                if matches!(status, HeosPlayerStatus::WaitingForPlayer) {
                    info!("[{name}] HEOS has no player with this address yet");
                }
                if self.heos.is_some() {
                    debug!("[{name}] HEOS player lost: {status:?}");
                }
                None
            }
        };
        let ready = link.is_some();
        self.set_heos(link, ctx);
        self.check_heos_wait(ctx);
        // The HEOS version shows a firmware update.
        if ready {
            self.on_probe(ProbeEvent::HeosReady, ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A position of `position_ms`, taken `ago_ms` before now, with a length of `duration`
    /// seconds. Use it with a paused clock.
    fn at(position_ms: u64, playing: bool, ago_ms: u64, duration: u64) -> Position {
        Position {
            position_ms,
            duration_ms: duration * 1000,
            playing,
            at: Instant::now()
                .checked_sub(Duration::from_millis(ago_ms))
                .expect("time"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_position_is_sent_only_when_it_jumps_or_the_play_state_changes() {
        let s = |position: u64, playing, ago: u64| at(position * 1000, playing, ago * 1000, 200);
        // Played 5 s since 10: 15 is expected, the Remote counts by itself.
        assert!(!position_moved(
            Some(&s(10, true, 5)),
            Some(&s(15, true, 0))
        ));
        assert!(!position_moved(
            Some(&s(10, true, 5)),
            Some(&s(16, true, 0))
        ));
        // 1.999 s off is still the count, 2 s is a jump.
        assert!(!position_moved(
            Some(&s(10, true, 5)),
            Some(&at(16_999, true, 0, 200))
        ));
        assert!(position_moved(
            Some(&s(10, true, 5)),
            Some(&at(17_000, true, 0, 200))
        ));
        // A seek.
        assert!(position_moved(Some(&s(10, true, 5)), Some(&s(60, true, 0))));
        // Paused: the position stays, the state changes.
        assert!(position_moved(
            Some(&s(10, true, 5)),
            Some(&s(15, false, 0))
        ));
        assert!(!position_moved(
            Some(&s(15, false, 5)),
            Some(&s(15, false, 0))
        ));
        // A new item with another length.
        let other = at(0, true, 0, 100);
        assert!(position_moved(Some(&s(10, true, 5)), Some(&other)));
        assert!(position_moved(None, Some(&other)));
        assert!(position_moved(Some(&other), None));
        assert!(!position_moved(None, None));
        // The track ended: the position stays at the length.
        assert!(!position_moved(
            Some(&s(190, true, 30)),
            Some(&s(200, true, 0))
        ));
        // A live station has no length: the position counts on.
        let live = |position: u64, ago: u64| at(position * 1000, true, ago * 1000, 0);
        assert!(!position_moved(Some(&live(190, 30)), Some(&live(220, 0))));
        assert!(position_moved(Some(&live(190, 30)), Some(&live(200, 0))));
    }

    /// The wall-clock time of `at` in the positions of [`timed`].
    const WALL: jiff::Timestamp = jiff::Timestamp::constant(1_800_000_000, 0);

    /// `position` with the wall-clock time [`WALL`] for its `at`.
    fn timed(position: Position) -> HeosPosition {
        HeosPosition {
            position,
            wall_at: WALL,
        }
    }

    /// The wall-clock time of now for a position of [`timed`].
    fn wall_now(heos: &HeosPosition) -> jiff::Timestamp {
        let since = Instant::now().duration_since(heos.position.at);
        heos.wall_at + since
    }

    /// [`WALL`] plus `ms` milliseconds.
    fn wall_plus(ms: i64) -> jiff::Timestamp {
        WALL + SignedDuration::from_millis(ms)
    }

    #[tokio::test(start_paused = true)]
    async fn a_step_of_the_wall_clock_takes_the_position_again() {
        // Kept 5 s ago at the wall-clock time `WALL` moved by `step_ms`; HEOS did not jump.
        let take = |step_ms| {
            let kept = HeosPosition {
                position: at(10_000, true, 5000, 200),
                wall_at: wall_plus(step_ms),
            };
            let new = at(15_000, true, 0, 200);
            take_position(Some(&kept), Some(&new), Instant::now(), wall_plus(5000))
        };
        assert!(!take(0));
        assert!(!take(100));
        assert!(!take(-100));
        assert!(!take(500));
        assert!(take(501));
        assert!(take(-501));
        assert!(take(2000));
        assert!(take(-2000));
    }

    #[tokio::test(start_paused = true)]
    async fn a_send_has_the_position_of_now() {
        // Played 5 s since 10.
        let now = position_now(&timed(at(10_000, true, 5000, 200)));
        assert_eq!((15, 200), (now.position, now.duration));
        // Paused: the position stays.
        let paused = position_now(&timed(at(10_000, false, 5000, 200)));
        assert_eq!(10, paused.position);
        // Not past the length, also while paused, and without a length it counts on.
        let end = |position| position_now(&timed(position)).position;
        assert_eq!(200, end(at(190_000, true, 30_000, 200)));
        assert_eq!(200, end(at(200_999, false, 0, 200)));
        assert_eq!(220, end(at(190_000, true, 30_000, 0)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_send_rounds_down_with_the_time_of_that_second() {
        // 10.999 s reported 1.9 s ago is 12.899 s: HEOS was at 12 s 1.001 s after the report.
        let now = position_now(&timed(at(10_999, true, 1900, 200)));
        assert_eq!(12, now.position);
        assert_eq!(Some(wall_plus(1001)), now.updated_at);
        // 10.6 s now: HEOS was at 10 s 0.6 s before the report.
        let now = position_now(&timed(at(10_600, true, 0, 200)));
        assert_eq!(10, now.position);
        assert_eq!(Some(wall_plus(-600)), now.updated_at);
    }

    #[tokio::test(start_paused = true)]
    async fn sends_in_the_same_second_have_the_same_position_and_time() {
        let heos = timed(at(74_300, true, 0, 200));
        tokio::time::advance(Duration::from_millis(100)).await;
        let first = position_now(&heos);
        tokio::time::advance(Duration::from_millis(500)).await;
        assert_eq!(first, position_now(&heos));
        assert_eq!(74, first.position);
        // 1.3 s after the first send: one second on, and the time is one second later.
        tokio::time::advance(Duration::from_millis(700)).await;
        let next = position_now(&heos);
        assert_eq!(75, next.position);
        let first_at = first.updated_at.expect("time");
        assert_eq!(
            Some(first_at + SignedDuration::from_secs(1)),
            next.updated_at
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_time_of_a_playing_position_is_in_the_last_second() {
        for (position_ms, duration) in [(74_300, 200), (0, 200), (12_999, 0), (5_000, 0)] {
            let heos = timed(at(position_ms, true, 0, duration));
            for _ in 0..100 {
                tokio::time::advance(Duration::from_millis(37)).await;
                let now = wall_now(&heos);
                let time = position_now(&heos).updated_at.expect("time");
                assert!(time <= now, "{time} after {now}");
                assert!(
                    now.duration_since(time) < SignedDuration::from_secs(1),
                    "{time} before {now}"
                );
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_paused_position_keeps_its_time() {
        let heos = timed(at(74_600, false, 0, 200));
        let first = position_now(&heos);
        assert_eq!(74, first.position);
        assert_eq!(Some(WALL), first.updated_at);
        tokio::time::advance(Duration::from_secs(90)).await;
        assert_eq!(first, position_now(&heos));
    }

    #[tokio::test(start_paused = true)]
    async fn a_position_at_the_length_keeps_its_time() {
        // HEOS reaches the length of 200 s 0.5 s after the report.
        let heos = timed(at(199_500, true, 0, 200));
        tokio::time::advance(Duration::from_secs(3)).await;
        let end = position_now(&heos);
        assert_eq!((200, 200), (end.position, end.duration));
        assert_eq!(Some(wall_plus(500)), end.updated_at);
        tokio::time::advance(Duration::from_secs(60)).await;
        assert_eq!(end, position_now(&heos));
    }

    #[tokio::test(start_paused = true)]
    async fn a_length_counts_in_whole_seconds() {
        let with_length = |duration_ms| Position {
            duration_ms,
            ..at(10_000, true, 0, 0)
        };
        // 200.4 s and 200.9 s are both 200 s: the length did not change.
        assert!(!position_moved(
            Some(&with_length(200_400)),
            Some(&with_length(200_900))
        ));
        // The position does not go past the length in whole seconds.
        let end = Position {
            position_ms: 200_600,
            ..with_length(200_700)
        };
        let now = position_now(&timed(end));
        assert_eq!((200, 200), (now.position, now.duration));
    }
}
