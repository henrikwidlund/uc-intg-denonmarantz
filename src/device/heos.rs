// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! HEOS player of a receiver: what plays on network audio, and play, pause, stop, next and
//! previous for it. Volume and mute are not in HEOS: the zones share its volume. The library opens
//! the connection and finds the player. The driver tries the first connect again.

use crate::device::discovery::{NETWORK_RETRY_INTERVAL, NETWORK_RETRY_TIMEOUT};
use crate::errors::ServiceError;
#[cfg(test)]
use denon_marantz::heos::Heos;
use denon_marantz::heos::{Change, Error, PlayState, PlayerId, PlayerState, RepeatMode};
use denon_marantz::{Avr, HeosFailure, HeosPlayer, HeosPlayerStatus};
use log::{debug, warn};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::sleep;

/// Waits before HEOS is asked again after a failed first connect. The last wait repeats. After a
/// connect, the HEOS client connects again by itself.
#[cfg(not(test))]
pub const HEOS_WAITS: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
];
#[cfg(test)]
pub const HEOS_WAITS: [Duration; 5] = [Duration::from_millis(100); 5];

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

/// When [`keep_heos`] opens HEOS again after a failed connect.
#[derive(Debug, Clone, Copy)]
pub struct Retries {
    /// Right after wake-up the network can be not ready: until this time, a receiver that is
    /// unreachable or whose host name is not resolved is asked again every
    /// [`NETWORK_RETRY_INTERVAL`].
    fast_until: Instant,
    /// The waits for the other failures, see [`HEOS_WAITS`]. The last wait repeats. Not empty.
    waits: &'static [Duration],
}

impl Retries {
    /// The fast tries end [`NETWORK_RETRY_TIMEOUT`] after now. Empty `waits` give
    /// [`HEOS_WAITS`].
    pub fn new(waits: &'static [Duration]) -> Self {
        Self {
            fast_until: Instant::now() + NETWORK_RETRY_TIMEOUT,
            waits: if waits.is_empty() { &HEOS_WAITS } else { waits },
        }
    }

    /// `failure` can come from a network that is not ready, and the fast tries are not over.
    fn fast(&self, failure: HeosFailure) -> bool {
        matches!(failure, HeosFailure::Unreachable | HeosFailure::NotResolved)
            && Instant::now() + NETWORK_RETRY_INTERVAL < self.fast_until
    }

    /// The wait before the next connect after `failure`. `attempt` selects the wait in
    /// [`Self::waits`] and counts up, except for a fast try.
    fn wait(&self, failure: HeosFailure, attempt: &mut usize) -> Duration {
        if self.fast(failure) {
            return NETWORK_RETRY_INTERVAL;
        }
        let wait = self.waits[(*attempt).min(self.waits.len() - 1)];
        *attempt = attempt.saturating_add(1);
        wait
    }

    /// The shortest wait of [`keep_heos`] before a connect after `failure`. The wait before the
    /// next connect can be longer.
    pub fn shortest_wait(&self, failure: HeosFailure) -> Duration {
        if self.fast(failure) {
            return NETWORK_RETRY_INTERVAL;
        }
        self.waits.iter().min().copied().unwrap_or_default()
    }
}

/// Open HEOS again each time its first connect failed, with the waits of `retries`. The library
/// does not try again then. Ends when the `Avr` is dropped. The first failure after the fast tries
/// is a warning, as cover art and the play buttons then do not use HEOS. After wake-up, the
/// network is often not ready for a short time: those failures are not warned about.
pub async fn keep_heos(avr: Arc<Avr>, name: String, retries: Retries) {
    let mut status = avr.watch_heos_status();
    let mut attempt = 0;
    let mut warned = false;
    let mut last_error = None;
    loop {
        let failure = loop {
            let now = *status.borrow_and_update();
            if let HeosPlayerStatus::Failed(failure) = now {
                break failure;
            }
            if status.changed().await.is_err() {
                return;
            }
        };
        let wait = retries.wait(failure, &mut attempt);
        // `attempt` counts the long waits only.
        if !warned && attempt > 0 {
            warned = true;
            let error = last_error
                .take()
                .map(|e: denon_marantz::Error| e.to_string())
                .or_else(|| avr.heos_start_error().map(|e| e.to_string()))
                .unwrap_or_else(|| format!("{failure:?}"));
            warn!("[{name}] HEOS not reachable, cover art and HEOS controls may not work: {error}");
        }
        sleep(wait).await;
        if let Err(e) = avr.heos_connect().await {
            debug!("[{name}] HEOS connect failed: {e}");
            if !warned {
                last_error = Some(e);
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The HEOS settings of the tests on this thread: the port of the fake. Without them, the
    /// start does not open HEOS.
    pub static TEST_HEOS: std::cell::Cell<Option<denon_marantz::heos::HeosConfig>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FakeHeos, HeosItem};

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

    #[test]
    fn only_a_network_that_is_not_ready_is_asked_again_soon() {
        // Own limits: waits of the rule, not test waits. Each one is different.
        const WAITS: [Duration; 4] = [
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(3),
            Duration::from_secs(4),
        ];
        let soon = Retries {
            // Own limit: a time of the retry rule, not a wait.
            fast_until: Instant::now() + Duration::from_secs(10),
            waits: &WAITS,
        };
        let mut attempt = 0;
        for failure in [HeosFailure::Unreachable, HeosFailure::NotResolved] {
            assert_eq!(NETWORK_RETRY_INTERVAL, soon.wait(failure, &mut attempt));
            assert_eq!(NETWORK_RETRY_INTERVAL, soon.shortest_wait(failure));
        }
        assert_eq!(0, attempt);
        assert_eq!(WAITS[0], soon.wait(HeosFailure::Refused, &mut attempt));
        assert_eq!(1, attempt);
        assert_eq!(WAITS[0], soon.shortest_wait(HeosFailure::Timeout));
        // After the fast tries, these failures wait too.
        let past = Retries {
            fast_until: Instant::now(),
            waits: &WAITS,
        };
        assert_eq!(WAITS[1], past.wait(HeosFailure::Unreachable, &mut attempt));
        assert_eq!(WAITS[2], past.wait(HeosFailure::NotResolved, &mut attempt));
        for failure in [HeosFailure::Unreachable, HeosFailure::NotResolved] {
            assert_eq!(WAITS[0], past.shortest_wait(failure));
        }
        assert_eq!(3, attempt);
        assert_eq!(WAITS[3], past.wait(HeosFailure::Timeout, &mut attempt));
        for _ in 0..10 {
            past.wait(HeosFailure::Timeout, &mut attempt);
        }
        assert_eq!(WAITS[3], past.wait(HeosFailure::Timeout, &mut attempt));
    }

    #[test]
    fn the_shortest_wait_is_the_smallest_one_and_empty_waits_are_the_default() {
        // Own limits: waits of the rule, not test waits.
        const WAITS: [Duration; 3] = [
            Duration::from_secs(5),
            Duration::from_secs(1),
            Duration::from_secs(9),
        ];
        let retries = Retries {
            fast_until: Instant::now(),
            waits: &WAITS,
        };
        assert_eq!(WAITS[1], retries.shortest_wait(HeosFailure::Refused));
        // Empty waits give the default waits.
        let empty = Retries::new(&[]);
        assert_eq!(&HEOS_WAITS, empty.waits);
        let mut attempt = 0;
        assert_eq!(
            HEOS_WAITS[0],
            empty.wait(HeosFailure::Refused, &mut attempt)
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
