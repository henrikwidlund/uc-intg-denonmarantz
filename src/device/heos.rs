// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! HEOS player of a receiver: what plays on network audio, and play, pause, stop, next, previous,
//! repeat and shuffle for it. Volume and mute are not in HEOS: the zones share its volume. The
//! library opens the connection, finds the player and tries a failed first connect again.

use crate::errors::ServiceError;
#[cfg(test)]
use denon_marantz::heos::Heos;
use denon_marantz::heos::{Change, Error, PlayState, PlayerId, PlayerState, RepeatMode};
use denon_marantz::{Avr, HeosPlayer};
use log::warn;
use std::sync::Arc;
#[cfg(test)]
use std::time::Duration;

/// The HEOS player of a receiver. It does not keep the connection open: the `Avr` owns it.
#[derive(Debug, Clone)]
pub struct Link {
    player: HeosPlayer,
    /// The name of the receiver, for the log.
    name: Arc<str>,
}

impl Link {
    /// `None` if the connection is closed. `name` is the name of the receiver, for the log.
    pub fn new(player: &HeosPlayer, name: &str) -> Option<Self> {
        player.client().map(|_| Self::with(player.clone(), name))
    }

    #[cfg(test)]
    fn of(heos: &Arc<Heos>, pid: PlayerId) -> Self {
        Self::with(HeosPlayer::of(heos, pid), "AVR")
    }

    fn with(player: HeosPlayer, name: &str) -> Self {
        Self {
            player,
            name: name.into(),
        }
    }

    /// The result of a command for the caller. The HEOS client sends a command once more after
    /// a busy answer, and the commands behind it wait. A busy answer in `sent` is the answer to
    /// that second send, or to the first one if the connection ended in the wait: it is logged
    /// and gives `Ok`. The command was not done.
    fn done(&self, sent: Result<(), Error>) -> Result<(), Error> {
        match sent {
            Err(e) if is_busy(&e) => {
                let name = &self.name;
                warn!("[{name}] HEOS is busy, command not done: {e}");
                Ok(())
            }
            other => other,
        }
    }

    /// Run `read` with the state of the player, without a copy. `None` while the player is not
    /// known or the connection is closed. The state is locked while `read` runs: keep it short.
    pub fn with_player<T>(&self, read: impl FnOnce(&PlayerState) -> T) -> Option<T> {
        self.player.with_state(read)
    }

    pub const fn pid(&self) -> PlayerId {
        self.player.pid()
    }

    /// HEOS plays in the main zone on this player ([`denon_marantz::heos_in_use`]). False while the
    /// connection is closed. The player is locked before the state, as in the library.
    pub fn in_use(&self, avr: &Avr) -> bool {
        self.with_player(|player| avr.with_state(|state| denon_marantz::heos_in_use(state, player)))
            .unwrap_or(false)
    }

    /// Play, or pause what plays. An item that cannot pause is stopped while it plays.
    pub async fn play_pause(&self) -> Result<(), ServiceError> {
        match self.player.play_pause().await {
            Err(Error::NotPossible { .. })
                if self.with_player(|p| p.play_state == Some(PlayState::Play)) == Some(true) =>
            {
                Ok(self.done(self.player.set_play_state(PlayState::Stop).await)?)
            }
            sent => Ok(self.done(sent.map(drop))?),
        }
    }

    pub async fn set_play_state(&self, state: PlayState) -> Result<(), ServiceError> {
        Ok(self.done(self.player.set_play_state(state).await)?)
    }

    /// Set the repeat mode. Shuffle stays as it is.
    pub async fn set_repeat(&self, repeat: RepeatMode) -> Result<(), ServiceError> {
        Ok(self.done(self.player.set_repeat(repeat).await)?)
    }

    /// Set the shuffle mode. Repeat stays as it is.
    pub async fn set_shuffle(&self, shuffle: bool) -> Result<(), ServiceError> {
        Ok(self.done(self.player.set_shuffle(shuffle).await)?)
    }

    pub async fn next(&self) -> Result<(), ServiceError> {
        Ok(self.done(self.player.play_next().await)?)
    }

    pub async fn previous(&self) -> Result<(), ServiceError> {
        Ok(self.done(self.player.play_previous().await)?)
    }
}

/// True if HEOS answered that it is busy. `is_transient` is also true for errors without an
/// answer, for example a timeout. `is_rejected` is true only for an answer, so both are true
/// only for a busy answer.
const fn is_busy(e: &Error) -> bool {
    e.is_transient() && e.is_rejected()
}

/// Whether a change can change what the media player of `pid` shows.
pub fn concerns(pid: PlayerId, change: &Change) -> bool {
    match change {
        Change::Players | Change::PlayersNotRead => true,
        Change::PlayState(p)
        | Change::NowPlaying(p)
        | Change::Progress(p)
        | Change::PlayMode(p) => *p == pid,
        _ => false,
    }
}

#[cfg(test)]
thread_local! {
    /// The HEOS settings of the tests on this thread: the port of the fake. Without them, the
    /// start does not open HEOS.
    pub static TEST_HEOS: std::cell::Cell<Option<denon_marantz::heos::HeosConfig>> =
        const { std::cell::Cell::new(None) };
    /// The waits of the HEOS tries of the start in the tests on this thread, see
    /// [`test_heos_retry`].
    pub static TEST_HEOS_WAITS: std::cell::Cell<&'static [Duration]> =
        const { std::cell::Cell::new(&[TEST_HEOS_WAIT]) };
}

/// The default wait of [`TEST_HEOS_WAITS`].
#[cfg(test)]
pub const TEST_HEOS_WAIT: Duration = Duration::from_millis(100);

/// The HEOS tries of the start in the tests on this thread: the library default with the waits
/// of [`TEST_HEOS_WAITS`].
#[cfg(test)]
pub fn test_heos_retry() -> denon_marantz::HeosRetry {
    let mut retry = denon_marantz::HeosRetry::default();
    retry.waits = TEST_HEOS_WAITS.with(std::cell::Cell::get);
    retry
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FakeHeos, HeosItem};
    use std::time::Instant;
    use tokio::time::sleep;

    async fn link(fake: &FakeHeos) -> (Arc<Heos>, Link) {
        let heos = Arc::new(
            Heos::connect_with("127.0.0.1", fake.config())
                .await
                .expect("connect"),
        );
        let pid = heos.players()[0].pid();
        let link = Link::of(&heos, pid);
        (heos, link)
    }

    /// A change of a player concerns only that player. A change of the list of players concerns
    /// every player. A queue change and a playback error concern no player.
    #[test]
    fn a_change_concerns_its_player_and_the_list_every_player() {
        let (own, other) = (PlayerId(1), PlayerId(2));
        for of in [
            Change::PlayState,
            Change::NowPlaying,
            Change::Progress,
            Change::PlayMode,
        ] {
            assert!(concerns(own, &of(own)), "{:?}", of(own));
            assert!(!concerns(own, &of(other)), "{:?}", of(other));
        }
        assert!(concerns(own, &Change::Players));
        assert!(concerns(own, &Change::PlayersNotRead));
        assert!(!concerns(own, &Change::Queue(own)));
        let error = Change::PlaybackError {
            pid: own,
            error: "failed".into(),
        };
        assert!(!concerns(own, &error));
    }

    #[test]
    fn heos_tries_a_network_that_is_not_ready_like_the_receiver() {
        let retry = denon_marantz::HeosRetry::default();
        assert_eq!(
            crate::device::discovery::NETWORK_RETRY_INTERVAL,
            retry.fast_interval
        );
        assert_eq!(
            crate::device::discovery::NETWORK_RETRY_TIMEOUT,
            retry.fast_window
        );
    }

    #[tokio::test]
    async fn a_station_that_cannot_pause_or_skip_is_stopped_and_not_skipped() {
        let fake = FakeHeos::start("127.0.0.1", HeosItem::station()).await;
        let (_heos, link) = link(&fake).await;
        assert!(matches!(link.next().await, Err(ServiceError::Blocked(_))));
        assert!(matches!(
            link.previous().await,
            Err(ServiceError::Blocked(_))
        ));
        link.play_pause().await.expect("stop");
        let received = fake.received();
        assert!(
            received
                .iter()
                .any(|l| l == "player/set_play_state?pid=7&state=stop"),
            "{received:?}"
        );
        assert!(
            !received.iter().any(|l| l.starts_with("player/play_next")
                || l.starts_with("player/play_previous")),
            "{received:?}"
        );
    }

    /// The wait of the HEOS client before it sends a command once more after a busy answer.
    fn busy_wait(fake: &FakeHeos) -> Duration {
        fake.config().busy_retry.expect("busy retry")
    }

    #[tokio::test]
    async fn a_busy_command_is_sent_once_more_and_answers_ok() {
        use denon_marantz::heos::proto::ErrorCode;
        for code in [
            ErrorCode::ProcessingPreviousCommand,
            ErrorCode::TooManyCommands,
        ] {
            let fake = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
            let (_heos, link) = link(&fake).await;
            fake.fail_commands(1, code.id());
            let started = Instant::now();
            link.next().await.expect("next");
            assert!(
                started.elapsed() >= busy_wait(&fake),
                "{:?}",
                started.elapsed()
            );
            assert_eq!(2, fake.count("player/play_next"), "{code:?}");
        }
    }

    #[tokio::test]
    async fn a_busy_play_pause_is_sent_once_more_and_answers_ok() {
        let fake = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let (_heos, link) = link(&fake).await;
        fake.fail_commands(1, 13);
        link.play_pause().await.expect("pause");
        // The second send is the same command.
        let received = fake.received();
        let pauses = received
            .iter()
            .filter(|l| *l == "player/set_play_state?pid=7&state=pause")
            .count();
        assert_eq!(2, pauses, "{received:?}");
        assert_eq!(2, fake.count("player/set_play_state"), "{received:?}");
    }

    #[tokio::test]
    async fn a_busy_stop_of_a_station_is_sent_once_more_and_answers_ok() {
        let fake = FakeHeos::start("127.0.0.1", HeosItem::station()).await;
        let (_heos, link) = link(&fake).await;
        fake.fail_commands(1, 13);
        link.play_pause().await.expect("stop");
        let received = fake.received();
        let stops = received
            .iter()
            .filter(|l| *l == "player/set_play_state?pid=7&state=stop")
            .count();
        assert_eq!(2, stops, "{received:?}");
        assert_eq!(2, fake.count("player/set_play_state"), "{received:?}");
    }

    #[tokio::test]
    async fn a_command_that_is_busy_twice_answers_ok_and_is_not_sent_a_third_time() {
        let fake = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let (_heos, link) = link(&fake).await;
        // More busy answers than sends: a third send would get one too.
        fake.fail_commands(3, 13);
        link.previous().await.expect("previous");
        assert_eq!(2, fake.count("player/play_previous"));
    }

    #[tokio::test]
    async fn each_command_that_is_busy_twice_answers_ok() {
        let cases = [
            ("play_pause", false, "player/set_play_state"),
            ("play_pause", true, "player/set_play_state"),
            ("stop", false, "player/set_play_state"),
            ("next", false, "player/play_next"),
            ("repeat", false, "player/set_play_mode"),
            ("shuffle", false, "player/set_play_mode"),
        ];
        for (command, station, line) in cases {
            let item = if station {
                HeosItem::station()
            } else {
                HeosItem::song()
            };
            let fake = FakeHeos::start("127.0.0.1", item).await;
            let (_heos, link) = link(&fake).await;
            fake.fail_commands(3, 13);
            let result = match command {
                "play_pause" => link.play_pause().await,
                "stop" => link.set_play_state(PlayState::Stop).await,
                "next" => link.next().await,
                "repeat" => link.set_repeat(RepeatMode::OnAll).await,
                "shuffle" => link.set_shuffle(true).await,
                other => panic!("{other}"),
            };
            assert_eq!(Ok(()), result, "{command}");
            assert_eq!(2, fake.count(line), "{command}");
        }
    }

    #[tokio::test]
    async fn a_command_that_fails_and_is_not_busy_is_not_sent_once_more() {
        let fake = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let (_heos, link) = link(&fake).await;
        // 5: the resource is not available now. It is not a busy answer.
        fake.fail_commands(1, 5);
        let result = link.next().await;
        assert!(
            matches!(result, Err(ServiceError::Blocked(_))),
            "{result:?}"
        );
        assert_eq!(1, fake.count("player/play_next"));
        // No answer: a timeout, and no second send.
        fake.hang();
        let result = link.set_play_state(PlayState::Stop).await;
        assert!(matches!(result, Err(ServiceError::Timeout)), "{result:?}");
        assert_eq!(1, fake.count("player/set_play_state"));
    }

    #[tokio::test]
    async fn a_busy_answer_and_then_another_error_gives_that_error() {
        let fake = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let (_heos, link) = link(&fake).await;
        // 13: busy. 5: the resource is not available now.
        fake.fail_commands_in_order(&[13, 5]);
        let result = link.next().await;
        assert!(
            matches!(result, Err(ServiceError::Blocked(_))),
            "{result:?}"
        );
        assert_eq!(2, fake.count("player/play_next"));
    }

    #[tokio::test]
    async fn a_command_waits_for_a_busy_command_before_it() {
        let fake = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let (_heos, link) = link(&fake).await;
        fake.fail_commands(1, 13);
        // `join!` polls `next` first: it is in the queue of the client before `previous`.
        let (next, previous) = tokio::join!(link.next(), link.previous());
        next.expect("next");
        previous.expect("previous");
        let skips: Vec<String> = fake
            .received()
            .into_iter()
            .filter(|l| l.starts_with("player/play_"))
            .collect();
        assert_eq!(
            vec![
                "player/play_next?pid=7",
                "player/play_next?pid=7",
                "player/play_previous?pid=7"
            ],
            skips
        );
    }

    #[tokio::test]
    async fn a_command_whose_time_ends_behind_a_busy_command_is_not_sent() {
        use crate::device::commands::heos_run;
        use crate::entities::media_player::Action;
        let fake = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let (_heos, link) = link(&fake).await;
        fake.fail_commands(1, 13);
        // Own limit: the deadline comes while `next` waits for its second send.
        let deadline = Some(tokio::time::Instant::now() + busy_wait(&fake) / 2);
        // `join!` polls `next` first: it is in the queue of the client before `previous`.
        let (next, previous) =
            tokio::join!(link.next(), heos_run(&link, &Action::Previous, deadline));
        next.expect("next");
        assert!(
            matches!(previous, Err(ServiceError::Timeout)),
            "{previous:?}"
        );
        assert_eq!(2, fake.count("player/play_next"));
        assert_eq!(0, fake.count("player/play_previous"));
        // A later command is sent.
        link.previous().await.expect("previous");
        assert_eq!(1, fake.count("player/play_previous"));
    }

    #[tokio::test]
    async fn a_busy_command_ends_at_its_time_limit() {
        use crate::device::commands::heos_run;
        use crate::entities::media_player::Action;
        let fake = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let (_heos, link) = link(&fake).await;
        fake.fail_commands(1, 13);
        let wait = busy_wait(&fake);
        // Own limit: the deadline comes during the wait for the second send.
        let deadline = Some(tokio::time::Instant::now() + wait / 2);
        let result = heos_run(&link, &Action::Next, deadline).await;
        assert!(matches!(result, Err(ServiceError::Timeout)), "{result:?}");
        // Time for a second send that must not come: the caller stopped waiting.
        sleep(wait).await;
        assert_eq!(1, fake.count("player/play_next"));
    }

    #[tokio::test]
    async fn a_command_after_its_deadline_is_not_sent() {
        use crate::device::commands::heos_run;
        use crate::entities::media_player::Action;
        let fake = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let (_heos, link) = link(&fake).await;
        let repeat = Action::Repeat(RepeatMode::OnAll);
        let deadline = Some(tokio::time::Instant::now());
        let result = heos_run(&link, &repeat, deadline).await;
        assert!(matches!(result, Err(ServiceError::Timeout)), "{result:?}");
        // Shuffle sends the repeat mode that HEOS has: still off.
        heos_run(&link, &Action::Shuffle(true), None)
            .await
            .expect("shuffle");
        let modes: Vec<String> = fake
            .received()
            .into_iter()
            .filter(|l| l.starts_with("player/set_play_mode"))
            .collect();
        assert_eq!(
            vec!["player/set_play_mode?pid=7&repeat=off&shuffle=on"],
            modes
        );
    }

    #[tokio::test]
    async fn play_pause_pauses_a_song_that_plays() {
        let fake = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let (_heos, link) = link(&fake).await;
        link.play_pause().await.expect("pause");
        assert!(
            fake.received()
                .iter()
                .any(|l| l == "player/set_play_state?pid=7&state=pause"),
            "{:?}",
            fake.received()
        );
    }

    #[tokio::test]
    async fn a_closed_connection_gives_no_state_and_an_error() {
        let fake = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let (heos, link) = link(&fake).await;
        assert!(link.with_player(|_| ()).is_some());
        drop(heos);
        assert!(link.with_player(|_| ()).is_none());
        assert!(link.play_pause().await.is_err());
    }
}
