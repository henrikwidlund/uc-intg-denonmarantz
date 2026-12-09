// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! HEOS link of the receiver: player state, position and commands.

use super::command::{command_name, sent};
use super::probe::ProbeEvent;
use super::state::{HEOS_PENDING, PART_PLAYER};
use super::{DenonActor, HeosPosition};
use crate::device::commands;
use crate::device::heos;
use crate::entities::media_player;
use crate::entities::media_player::Action;
use crate::errors::ServiceError;
use actix::prelude::*;
use denon_marantz::heos::{Change as HeosChange, PlayState};
use denon_marantz::proto::{PlayingKind, Power};
use denon_marantz::{HeosPlayerStatus, Zone};
use futures::StreamExt;
use log::{debug, info};
use std::sync::Arc;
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

impl HeosPosition {
    /// The position now, if it counts on from `at`. Not past the length, if the length is known.
    fn expected(&self) -> u64 {
        if !self.playing {
            return self.shown.position;
        }
        let now = self.shown.position + self.at.elapsed().as_secs();
        if self.shown.duration > 0 {
            now.min(self.shown.duration)
        } else {
            now
        }
    }
}

/// The shown position must change: it is the first one or it is gone, it jumped, or the play
/// state or the length changed.
fn position_moved(old: Option<&HeosPosition>, new: Option<&HeosPosition>) -> bool {
    match (old, new) {
        (None, None) => false,
        (Some(old), Some(new)) => {
            old.playing != new.playing
                || old.shown.duration != new.shown.duration
                || old.expected().abs_diff(new.shown.position) >= POSITION_JUMP
        }
        _ => true,
    }
}

/// A position that differs this much from the expected one is sent. HEOS reports the position
/// every few seconds: a smaller difference is the Remote's own count.
const POSITION_JUMP: u64 = 2;

impl DenonActor {
    /// Follow the HEOS player of the receiver, if it has one (`CommApiVers` 0301 or higher). The
    /// start of the library opens HEOS and finds the player. Here a failed first connect is tried
    /// again.
    pub(super) fn watch_heos(&mut self, ctx: &mut Context<Self>) {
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
        let keep = heos::keep_heos(Arc::clone(avr), self.cfg.name.clone());
        self.timers.heos = Some(ctx.spawn(keep.into_actor(self)));
    }

    /// Stop following HEOS. Dropping the `Avr` in `close` closes the connection. A command that
    /// runs keeps its copy of the player until it ends.
    pub(super) fn drop_heos(&mut self, ctx: &mut Context<Self>) {
        if let Some(handle) = self.timers.heos.take() {
            ctx.cancel_future(handle);
        }
        self.heos_generation += 1;
        self.heos = None;
        self.heos_position = None;
    }

    /// HEOS can still change what the media player shows first: the main zone is on and plays
    /// network audio, and HEOS connects or did not give all values of its player yet. The repeat
    /// and shuffle modes are the last values that HEOS gives. The play state is not checked: it
    /// can stay unknown, for example for some stations.
    pub(super) fn heos_pending(&self) -> bool {
        let Some(avr) = &self.avr else { return false };
        if !avr.info().has_heos() {
            return false;
        }
        let net_audio = avr.with_state(|state| {
            state.zone(Zone::Main).power == Some(Power::On)
                && state.main_playing_kind() == Some(PlayingKind::NetAudio)
        });
        if !net_audio {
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
            _ => false,
        }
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

    /// Take the HEOS position if it jumped, or if the play state or the length changed. Returns
    /// true if the shown position changed.
    fn update_position(&mut self) -> bool {
        let now = self.heos.as_ref().and_then(|link| {
            link.with_player(|player| {
                let duration_ms = player.progress?.duration_ms;
                let at = tokio::time::Instant::now();
                let position_ms = player.position_ms_at(at)?;
                Some(HeosPosition {
                    shown: media_player::Position {
                        position: position_ms / 1000,
                        duration: duration_ms / 1000,
                    },
                    playing: player.play_state == Some(PlayState::Play),
                    at,
                })
            })
            .flatten()
        });
        let changed = position_moved(self.heos_position.as_ref(), now.as_ref());
        if changed {
            self.heos_position = now;
            self.position_moved = true;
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

    #[test]
    fn the_position_is_sent_only_when_it_jumps_or_the_play_state_changes() {
        let at = |position, playing, ago: u64| HeosPosition {
            shown: media_player::Position {
                position,
                duration: 200,
            },
            playing,
            at: tokio::time::Instant::now()
                .checked_sub(Duration::from_secs(ago))
                .expect("time"),
        };
        // Played 5 s since 10: 15 is expected, the Remote counts by itself.
        assert!(!position_moved(
            Some(&at(10, true, 5)),
            Some(&at(15, true, 0))
        ));
        assert!(!position_moved(
            Some(&at(10, true, 5)),
            Some(&at(16, true, 0))
        ));
        // A seek.
        assert!(position_moved(
            Some(&at(10, true, 5)),
            Some(&at(60, true, 0))
        ));
        // Paused: the position stays, the state changes.
        assert!(position_moved(
            Some(&at(10, true, 5)),
            Some(&at(15, false, 0))
        ));
        assert!(!position_moved(
            Some(&at(15, false, 5)),
            Some(&at(15, false, 0))
        ));
        // A new item with another length.
        let mut other = at(0, true, 0);
        other.shown.duration = 100;
        assert!(position_moved(Some(&at(10, true, 5)), Some(&other)));
        assert!(position_moved(None, Some(&other)));
        assert!(position_moved(Some(&other), None));
        assert!(!position_moved(None, None));
        // The track ended: the position stays at the length.
        assert!(!position_moved(
            Some(&at(190, true, 30)),
            Some(&at(200, true, 0))
        ));
        // A live station has no length: the position counts on.
        let live = |position, ago| {
            let mut p = at(position, true, ago);
            p.shown.duration = 0;
            p
        };
        assert!(!position_moved(Some(&live(190, 30)), Some(&live(220, 0))));
        assert!(position_moved(Some(&live(190, 30)), Some(&live(200, 0))));
    }
}
