// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The position pre-filter of the media player: drops a position pair that gives the Remotes
//! nothing new, so that the library does not send it. The link gives it each pair of the actor:
//! the filter is the only place that compares pairs.
//!
//! The actor sends the HEOS position as a pair: the position in whole seconds and the time at
//! which the receiver was at that position. While playing with a length, the Remote counts on
//! from the pair.

use std::time::SystemTime;

use jiff::{SignedDuration, Timestamp};
use ucr_integration::entity::{MediaPlayerState, MediaPlayerUpdate};

/// A position pair: the position in whole seconds, and the time at which the receiver was at
/// that position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub seconds: u32,
    /// `None` without a time: the pre-filter then uses the time of now.
    pub at: Option<Timestamp>,
}

/// Changed attributes of the media player. The pre-filter adds the state, the length and the
/// position to [`Self::update`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerChange {
    /// The other attributes. `None` if none of them changed. It must not hold the state, the
    /// length or the position: the pre-filter would not see them.
    pub update: Option<MediaPlayerUpdate>,
    /// Clear the attributes that describe the media with [`MediaPlayerUpdate::clear_media`]. The
    /// state, the length and the position of this change are set after the clear. Media
    /// attributes in `update` are cleared too.
    pub clear_media: bool,
    pub state: Option<MediaPlayerState>,
    /// Length in whole seconds. 0 for no length.
    pub duration: Option<u32>,
    pub position: Option<Position>,
}

/// A position pair that was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pair {
    position: u32,
    time: Timestamp,
}

/// True if the pairs (`time`, `position`) and (`sent_time`, `sent_position`) start at the same
/// time: the times differ by exactly the difference of the positions in seconds.
fn same_start(time: Timestamp, position: u32, sent_time: Timestamp, sent_position: u32) -> bool {
    let moved = i64::from(position) - i64::from(sent_position);
    time.duration_since(sent_time) == SignedDuration::from_secs(moved)
}

/// The position pre-filter of one media player. It keeps what the Remotes have of the position:
/// the last pair that was sent, and the last known state and length.
#[derive(Debug, Default)]
pub struct PositionFilter {
    pair: Option<Pair>,
    /// Set by [`Self::forget_pair`] until the next pair is sent: each position is new.
    /// [`Self::restamp`] still uses [`Self::pair`].
    forgotten: bool,
    state: Option<MediaPlayerState>,
    duration: Option<u32>,
}

impl PositionFilter {
    /// True if `position` gives the Remotes nothing new. Each Remote has the sent pair and counts
    /// on from it while `PLAYING` with a length. The position is not new if the position and the
    /// time are those of the sent pair, or if there is a known state, `state` and `duration` are
    /// the known ones or `None`, and:
    /// - while `PLAYING` with a length (counted on), with a time: the position starts at the same
    ///   time as the sent one (time minus position is the same, see [`same_start`]). The Remote
    ///   counts on to the same values.
    /// - while not counted on (a known state that is not `PLAYING`, or a length of 0 or no
    ///   length), with or without a time: the position is the sent position. A new time changes
    ///   nothing.
    /// - while `PLAYING` with a length of 0 or no length, with a time: also a position that
    ///   starts at the same time as the sent one, as the actor sends for a live station each
    ///   second.
    ///
    /// After [`Self::forget_pair`] or a clear of the media, each position is new.
    fn same_position(
        &self,
        state: Option<MediaPlayerState>,
        duration: Option<u32>,
        position: Position,
    ) -> bool {
        let Some(sent) = self.pair.filter(|_| !self.forgotten) else {
            return false;
        };
        let Position { seconds, at } = position;
        if at == Some(sent.time) && seconds == sent.position {
            return true;
        }
        let same_state = state.is_none_or(|state| self.state == Some(state));
        let same_duration = duration.is_none_or(|duration| self.duration == Some(duration));
        if !same_state || !same_duration {
            return false;
        }
        let Some(state) = self.state else {
            return false;
        };
        let playing = state == MediaPlayerState::Playing;
        // The length of the change is the known one, or `None`.
        let counting = playing && self.duration.is_some_and(|length| length > 0);
        let starts_same = |time| same_start(time, seconds, sent.time, sent.position);
        match at {
            Some(time) if counting => starts_same(time),
            Some(time) => seconds == sent.position || (playing && starts_same(time)),
            None => !counting && seconds == sent.position,
        }
    }

    /// The position of a change with `state` and `position`. When `state` is `PLAYING`, the
    /// known state is not, and the change has no position or the sent position with any time,
    /// it is the sent position without a time. It then goes out with the time of now: the Remote
    /// did not count the sent pair on, and a time that comes with the sent position is from
    /// before the play. Else it is `position`.
    fn restamp(
        &self,
        state: Option<MediaPlayerState>,
        position: Option<Position>,
    ) -> Option<Position> {
        let starts_playing = state == Some(MediaPlayerState::Playing)
            && self.state != Some(MediaPlayerState::Playing);
        let Some(sent) = self.pair.filter(|_| starts_playing) else {
            return position;
        };
        if position.is_some_and(|position| position.seconds != sent.position) {
            return position;
        }
        Some(Position {
            seconds: sent.position,
            at: None,
        })
    }

    /// Makes the next pair be sent, also one that gives the Remotes nothing new. For a wake of a
    /// Remote and for a new connection: a Remote can show an old pair as the position of now. A
    /// change to `PLAYING` without a position or with the sent position still sends the sent
    /// position with the time of now, see [`Self::restamp`].
    pub const fn forget_pair(&mut self) {
        self.forgotten = true;
    }

    /// The update of the media player for the library. A position pair that gives the Remotes
    /// nothing new is left out, see [`Self::same_position`]. A pair without a time gets the time
    /// of now. A change to `PLAYING` without a position or with the sent position sends the sent
    /// position with the time of now, see [`Self::restamp`]. A clear of the media forgets the pair
    /// and the length. `None` if nothing is left.
    pub fn apply(&mut self, change: PlayerChange) -> Option<MediaPlayerUpdate> {
        let PlayerChange {
            update,
            clear_media,
            state,
            duration,
            position,
        } = change;
        if clear_media {
            self.pair = None;
            self.duration = None;
        }
        let pair = self
            .restamp(state, position)
            .filter(|&position| !self.same_position(state, duration, position))
            .map(|Position { seconds, at }| Pair {
                position: seconds,
                time: at.unwrap_or_else(Timestamp::now),
            });
        if pair.is_some() {
            self.pair = pair;
            self.forgotten = false;
        }
        if state.is_some() {
            self.state = state;
        }
        if duration.is_some() {
            self.duration = duration;
        }
        if update.is_none()
            && !clear_media
            && state.is_none()
            && duration.is_none()
            && pair.is_none()
        {
            return None;
        }
        let mut update = update.unwrap_or_default();
        // First, so that the state, the length and the position below are kept.
        if clear_media {
            update = update.clear_media();
        }
        if let Some(state) = state {
            update = update.state(state);
        }
        if let Some(duration) = duration {
            update = update.duration(duration);
        }
        if let Some(Pair { position, time }) = pair {
            // A time out of the range of `SystemTime` goes without a time: the library adds the
            // time of now if the position or the state changed.
            update = match SystemTime::try_from(time) {
                Ok(time) => update.position_at(position, time),
                Err(_) => update.position(position),
            };
        }
        Some(update)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::alloc_count;
    use MediaPlayerState as S;
    use serde_json::{Map, Value, json};
    use ucr_integration::entity::{EntityKind as _, MediaPlayer};

    /// Attribute with the playback position in seconds.
    const MEDIA_POSITION: &str = "media_position";

    /// Attribute with the time of the position.
    const POSITION_UPDATED_AT: &str = "media_position_updated_at";

    /// A change with a state.
    fn state(state: S) -> PlayerChange {
        PlayerChange {
            state: Some(state),
            ..PlayerChange::default()
        }
    }

    /// A change with a position pair. `secs`: the time of [`at`] for `secs`, or `None` for no
    /// time.
    fn pair(position: u32, secs: Option<f64>) -> PlayerChange {
        PlayerChange {
            position: Some(Position {
                seconds: position,
                at: secs.map(at),
            }),
            ..PlayerChange::default()
        }
    }

    /// A change with a state, a length and a position pair, see [`pair`].
    fn full(state: S, duration: Option<u32>, position: u32, secs: Option<f64>) -> PlayerChange {
        PlayerChange {
            state: Some(state),
            duration,
            ..pair(position, secs)
        }
    }

    /// A change with the source only, as the link gives it after it took the values that are
    /// not known yet out (see `entities::Attributes::keep_known`).
    fn source_only() -> PlayerChange {
        PlayerChange {
            update: Some(MediaPlayerUpdate::new().source("Online Music")),
            ..PlayerChange::default()
        }
    }

    /// A filter that has seen `change`.
    fn filter_after(change: PlayerChange) -> PositionFilter {
        let mut filter = PositionFilter::default();
        filter.apply(change);
        filter
    }

    /// Run the filter on `change` and return the attributes that the library sends.
    fn apply(filter: &mut PositionFilter, change: PlayerChange) -> Map<String, Value> {
        filter.apply(change).map_or_default(MediaPlayer::attributes)
    }

    /// Whether the filter keeps the position pair of `change`.
    fn sends_pair(filter: &mut PositionFilter, change: PlayerChange) -> bool {
        let left = apply(filter, change);
        assert_eq!(
            left.contains_key(MEDIA_POSITION),
            left.contains_key(POSITION_UPDATED_AT),
            "{left:?}"
        );
        left.contains_key(MEDIA_POSITION)
    }

    /// The time `secs` seconds after `2026-12-10T08:45:28.250Z`, in whole milliseconds.
    fn at(secs: f64) -> Timestamp {
        let base: Timestamp = "2026-12-10T08:45:28.250Z".parse().expect("time");
        let offset = SignedDuration::try_from_secs_f64(secs).expect("offset");
        let time = base.checked_add(offset).expect("time");
        time.round(jiff::Unit::Millisecond).expect("time")
    }

    /// [`at`] as the library sends it: in UTC with milliseconds.
    fn time_after(secs: f64) -> String {
        at(secs).strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
    }

    /// The time `secs` seconds before now.
    fn ago(secs: i64) -> Timestamp {
        Timestamp::now() - SignedDuration::from_secs(secs)
    }

    /// True if the sent time of `left` is less than 5 s before now.
    fn is_fresh(left: &Map<String, Value>) -> bool {
        let sent_at = left[POSITION_UPDATED_AT]
            .as_str()
            .and_then(|time| time.parse::<Timestamp>().ok())
            .expect("time");
        Timestamp::now().duration_since(sent_at).as_secs_f64() < 5.0
    }

    /// The keys of `left`, sorted.
    fn keys(left: &Map<String, Value>) -> Vec<&str> {
        let mut keys: Vec<&str> = left.keys().map(String::as_str).collect();
        keys.sort_unstable();
        keys
    }

    /// A send of the start without the title: the link took the title and the position out. The
    /// state alone sends no position, unless it becomes `PLAYING`.
    #[test]
    fn a_position_left_out_at_the_start_sends_no_time_unless_it_starts_playing() {
        let known = || filter_after(full(S::Paused, Some(200), 75, Some(0.0)));
        let start = |state_now| PlayerChange {
            state: Some(state_now),
            ..source_only()
        };
        let paused = apply(&mut known(), start(S::Paused));
        assert_eq!(vec!["source", "state"], keys(&paused));
        // A change to `PLAYING` sends the sent position with a new time, see
        // `PositionFilter::restamp`.
        let playing = apply(&mut known(), start(S::Playing));
        assert_eq!(
            vec![MEDIA_POSITION, POSITION_UPDATED_AT, "source", "state"],
            keys(&playing)
        );
        assert_eq!(json!(75), playing[MEDIA_POSITION]);
        assert!(is_fresh(&playing), "{playing:?}");
    }

    /// The filter has the position 2 from 21 s ago while playing. A change without a state and
    /// without a position sends no position: only a change to `PLAYING` gets the sent position
    /// with a new time.
    #[test]
    fn a_change_without_a_state_sends_no_position() {
        let mut filter = filter_after(PlayerChange {
            state: Some(S::Playing),
            duration: Some(300),
            position: Some(Position {
                seconds: 2,
                at: Some(ago(21)),
            }),
            ..PlayerChange::default()
        });
        let left = apply(&mut filter, source_only());
        assert_eq!(vec!["source"], keys(&left));
    }

    /// After a long standby, the Remote has the sent pair with an old time and does not count on
    /// from it. A position equal to the count of that pair goes out with the time of now.
    #[test]
    fn a_position_equal_to_the_count_of_an_old_pair_is_sent() {
        let mut filter = filter_after(PlayerChange {
            state: Some(S::Playing),
            duration: Some(600),
            position: Some(Position {
                seconds: 38,
                at: Some(ago(300)),
            }),
            ..PlayerChange::default()
        });
        let left = apply(&mut filter, full(S::Playing, Some(600), 338, None));
        assert_eq!(
            vec![
                "media_duration",
                MEDIA_POSITION,
                POSITION_UPDATED_AT,
                "state"
            ],
            keys(&left)
        );
        assert_eq!(json!(338), left[MEDIA_POSITION]);
        assert!(is_fresh(&left), "{left:?}");
    }

    #[test]
    fn a_position_goes_out_with_its_time() {
        let mut filter = PositionFilter::default();
        let untimed = || full(S::Playing, Some(300), 10, None);
        // A position without a time always goes out, with the time of now.
        for _ in 0..2 {
            let left = apply(&mut filter, untimed());
            assert!(is_fresh(&left), "{left:?}");
            assert_eq!(json!(10), left[MEDIA_POSITION]);
        }
        // The time of the actor is kept.
        let left = apply(&mut filter, pair(30, Some(0.0)));
        assert_eq!(json!(time_after(0.0)), left[POSITION_UPDATED_AT]);
        assert_eq!(json!(30), left[MEDIA_POSITION]);
        // The same pair is not sent again.
        assert!(!sends_pair(&mut filter, pair(30, Some(0.0))));
        // A new time or a new position goes out with both.
        for (position, secs) in [(30, 5.0), (31, 5.0)] {
            let left = apply(&mut filter, pair(position, Some(secs)));
            assert_eq!(vec![MEDIA_POSITION, POSITION_UPDATED_AT], keys(&left));
            assert_eq!(json!(time_after(secs)), left[POSITION_UPDATED_AT]);
            assert_eq!(json!(position), left[MEDIA_POSITION]);
        }
    }

    /// A position without a time that is not counted on (a state that is not `PLAYING`, or
    /// `PLAYING` with a length of 0 or no length) goes out once. The same position again with the
    /// same state gets no new time. With a length, `PLAYING` gets a new time each time.
    #[test]
    fn a_position_that_is_not_counted_on_gets_no_new_time() {
        let zero = |state| full(state, Some(0), 0, None);
        for state_now in [S::On, S::Off, S::Paused, S::Unavailable] {
            let mut filter = filter_after(state(state_now));
            let first = apply(&mut filter, zero(state_now));
            assert_eq!(
                vec![
                    "media_duration",
                    MEDIA_POSITION,
                    POSITION_UPDATED_AT,
                    "state"
                ],
                keys(&first),
                "{state_now:?}"
            );
            let sent = filter.pair;
            for _ in 0..3 {
                assert!(!sends_pair(&mut filter, zero(state_now)), "{state_now:?}");
                // A send without a state, as the media player sends a change of the volume.
                let no_state = PlayerChange {
                    state: None,
                    ..zero(state_now)
                };
                assert!(!sends_pair(&mut filter, no_state), "{state_now:?}");
            }
            assert_eq!(sent, filter.pair);
        }
        // A new state or a new position goes out with a new time.
        let mut filter = filter_after(zero(S::On));
        assert!(sends_pair(&mut filter, zero(S::Off)));
        let moved = apply(&mut filter, full(S::Off, Some(0), 5, None));
        assert!(is_fresh(&moved), "{moved:?}");
        // `PLAYING` with a length of 0 or no length, as without HEOS: not counted on.
        assert!(sends_pair(&mut filter, zero(S::Playing)));
        assert!(!sends_pair(&mut filter, zero(S::Playing)));
        let no_length = || full(S::Playing, None, 0, None);
        let mut without_length = filter_after(state(S::Playing));
        assert!(sends_pair(&mut without_length, no_length()));
        assert!(!sends_pair(&mut without_length, no_length()));
        // `PLAYING` with a length: the Remote counts on, so the position gets the time of now.
        let with_length = || full(S::Playing, Some(300), 0, None);
        assert!(sends_pair(&mut filter, with_length()));
        assert!(sends_pair(&mut filter, with_length()));
    }

    /// A pair with a time and a state that is not `PLAYING`, or `PLAYING` with a length of 0 or no
    /// length, is not counted on: the same position with a new time is not sent.
    #[test]
    fn a_pair_that_is_not_counted_on_is_not_sent_with_a_new_time() {
        let with = |state, position, secs| full(state, Some(300), position, Some(secs));
        for state_now in [S::Paused, S::On, S::Off] {
            let mut filter = filter_after(with(state_now, 90, 0.0));
            let sent = filter.pair;
            assert!(
                !sends_pair(&mut filter, with(state_now, 90, 5.0)),
                "{state_now:?}"
            );
            assert_eq!(sent, filter.pair);
            // A new position goes out.
            assert!(
                sends_pair(&mut filter, with(state_now, 91, 6.0)),
                "{state_now:?}"
            );
            // A change to `PLAYING` with another position sends the new pair with the state.
            let left = apply(&mut filter, with(S::Playing, 92, 7.0));
            assert_eq!(
                vec![
                    "media_duration",
                    MEDIA_POSITION,
                    POSITION_UPDATED_AT,
                    "state"
                ],
                keys(&left),
                "{state_now:?}"
            );
            assert_eq!(json!(time_after(7.0)), left[POSITION_UPDATED_AT]);
        }
        // `PLAYING` with a length of 0 or no length: the same position with a new time is not
        // sent. A live station that counts on with the same start is not sent either.
        for length in [Some(0), None] {
            let live = |position, secs| full(S::Playing, length, position, Some(secs));
            let mut filter = filter_after(live(0, 0.0));
            let sent = filter.pair;
            assert!(!sends_pair(&mut filter, live(0, 5.0)), "{length:?}");
            assert!(!sends_pair(&mut filter, live(5, 5.0)), "{length:?}");
            assert_eq!(sent, filter.pair);
            // Another start goes out.
            assert!(sends_pair(&mut filter, live(9, 5.0)), "{length:?}");
        }
    }

    /// When the state becomes `PLAYING` and the change has no position, the sent position goes
    /// out with the time of now: the Remote did not count the sent pair on, and its time is old.
    #[test]
    fn a_change_to_playing_without_a_position_sends_the_sent_position_with_a_new_time() {
        for (state_now, length) in [(S::Paused, 300), (S::On, 0)] {
            let mut filter = filter_after(full(state_now, Some(length), 75, Some(0.0)));
            let left = apply(&mut filter, state(S::Playing));
            assert_eq!(
                vec![MEDIA_POSITION, POSITION_UPDATED_AT, "state"],
                keys(&left),
                "{state_now:?}"
            );
            assert_eq!(json!(75), left[MEDIA_POSITION]);
            assert!(is_fresh(&left), "{left:?}");
            assert_ne!(Some(at(0.0)), filter.pair.map(|pair| pair.time));
        }
        // Still `PLAYING`, or a change with a position: no new time for the sent pair.
        let mut filter = filter_after(full(S::Playing, Some(300), 20, Some(0.0)));
        assert!(!sends_pair(&mut filter, state(S::Playing)));
        let mut filter = filter_after(full(S::Paused, Some(300), 20, Some(0.0)));
        let left = apply(&mut filter, full(S::Playing, Some(300), 21, Some(0.0)));
        assert_eq!(json!(time_after(0.0)), left[POSITION_UPDATED_AT]);
        assert_eq!(json!(21), left[MEDIA_POSITION]);
        // Without a sent pair, only the state goes out.
        let mut filter = filter_after(state(S::Paused));
        let left = apply(&mut filter, state(S::Playing));
        assert_eq!(vec!["state"], keys(&left));
    }

    /// A new state, for example a pause on the receiver, comes with the position of the actor at
    /// that time: both go out with a new time.
    #[test]
    fn a_new_state_goes_out_with_the_position_of_the_send_and_a_new_time() {
        let mut filter = filter_after(full(S::Playing, Some(300), 38, Some(0.0)));
        let left = apply(&mut filter, full(S::Paused, Some(300), 157, None));
        assert_eq!(
            vec![
                "media_duration",
                MEDIA_POSITION,
                POSITION_UPDATED_AT,
                "state"
            ],
            keys(&left)
        );
        assert_eq!(json!(157), left[MEDIA_POSITION]);
        assert!(is_fresh(&left), "{left:?}");
        assert_eq!(Some(157), filter.pair.map(|pair| pair.position));
    }

    /// The first position: a position without a time gets the time of now, so that the Remote
    /// counts on from the start. The time of the actor is kept.
    #[test]
    fn the_first_position_gets_a_time() {
        let left = apply(&mut PositionFilter::default(), pair(10, None));
        assert!(is_fresh(&left), "{left:?}");
        let left = apply(&mut PositionFilter::default(), pair(10, Some(0.0)));
        assert_eq!(json!(time_after(0.0)), left[POSITION_UPDATED_AT]);
        // A change without a position gets no time.
        let left = apply(&mut PositionFilter::default(), state(S::On));
        assert_eq!(vec!["state"], keys(&left));
    }

    /// While `PLAYING` with a length, a position without a time is sent each time with the time
    /// of now. A position and time that are both equal to the sent ones are not sent.
    #[test]
    fn a_position_equal_to_the_sent_one_is_sent_only_with_a_new_time() {
        let mut filter = PositionFilter::default();
        let sent: Vec<bool> = [None, None, Some(0.0), Some(0.0)]
            .into_iter()
            .map(|secs| sends_pair(&mut filter, full(S::Playing, Some(300), 30, secs)))
            .collect();
        assert_eq!(vec![true, true, true, false], sent);
        assert_eq!(Some(at(0.0)), filter.pair.map(|pair| pair.time));
    }

    /// After [`PositionFilter::forget_pair`], the next pair is sent, also with the same start.
    /// The pairs after it are filtered again. The state and the length are kept.
    #[test]
    fn forget_pair_sends_the_next_pair() {
        let playing = |position, secs| full(S::Playing, Some(300), position, Some(secs));
        let mut filter = filter_after(playing(85, 0.0));
        assert!(!sends_pair(&mut filter, pair(90, Some(5.0))));
        // The sent pair itself goes out again.
        filter.forget_pair();
        let left = apply(&mut filter, pair(85, Some(0.0)));
        assert_eq!(json!(85), left[MEDIA_POSITION]);
        assert_eq!(json!(time_after(0.0)), left[POSITION_UPDATED_AT]);
        filter.forget_pair();
        let left = apply(&mut filter, pair(95, Some(10.0)));
        assert_eq!(json!(95), left[MEDIA_POSITION]);
        assert_eq!(json!(time_after(10.0)), left[POSITION_UPDATED_AT]);
        assert!(!sends_pair(&mut filter, pair(96, Some(11.0))));
        assert_eq!(
            (Some(S::Playing), Some(300)),
            (filter.state, filter.duration)
        );
        // Paused: the same position goes out once more.
        let mut paused = filter_after(full(S::Paused, Some(300), 40, None));
        assert!(!sends_pair(&mut paused, pair(40, None)));
        paused.forget_pair();
        assert!(sends_pair(&mut paused, pair(40, None)));
        assert!(!sends_pair(&mut paused, pair(40, None)));
    }

    /// After [`PositionFilter::forget_pair`], a change to `PLAYING` without a position still
    /// sends the sent position with the time of now.
    #[test]
    fn forget_pair_keeps_the_position_for_a_change_to_playing() {
        let mut filter = filter_after(full(S::Paused, Some(300), 75, Some(0.0)));
        filter.forget_pair();
        let left = apply(&mut filter, state(S::Playing));
        assert_eq!(
            vec![MEDIA_POSITION, POSITION_UPDATED_AT, "state"],
            keys(&left)
        );
        assert_eq!(json!(75), left[MEDIA_POSITION]);
        assert!(is_fresh(&left), "{left:?}");
        // The sent pair ends the forget: a pair with the same start is filtered again.
        let sent = filter.pair.expect("a sent pair");
        let moved = SignedDuration::from_secs(5);
        let next = PlayerChange {
            position: Some(Position {
                seconds: 80,
                at: Some(sent.time + moved),
            }),
            ..PlayerChange::default()
        };
        assert!(!sends_pair(&mut filter, next));
    }

    /// A change to `PLAYING` with exactly the sent pair sends the sent position with the time of
    /// now, also after [`PositionFilter::forget_pair`]: the time of the pair is the old one of the
    /// pause.
    #[test]
    fn a_change_to_playing_with_the_sent_pair_gets_a_new_time() {
        for forget in [false, true] {
            let mut filter = filter_after(full(S::Paused, Some(300), 75, Some(0.0)));
            if forget {
                filter.forget_pair();
            }
            let left = apply(&mut filter, full(S::Playing, Some(300), 75, Some(0.0)));
            assert_eq!(
                vec![
                    "media_duration",
                    MEDIA_POSITION,
                    POSITION_UPDATED_AT,
                    "state"
                ],
                keys(&left),
                "{forget}"
            );
            assert_eq!(json!(75), left[MEDIA_POSITION], "{forget}");
            assert!(is_fresh(&left), "{forget}: {left:?}");
            assert_ne!(Some(at(0.0)), filter.pair.map(|pair| pair.time), "{forget}");
        }
    }

    /// A pause sends 75 with a time. A send while paused with the same position and a new time is
    /// filtered, so the filter keeps the first time. After [`PositionFilter::forget_pair`], the
    /// change to `PLAYING` with 75 and the newer time still goes out with the time of now: both
    /// times are from before the play.
    #[test]
    fn a_change_to_playing_with_the_sent_position_and_another_time_gets_a_new_time() {
        let mut filter = filter_after(full(S::Paused, Some(300), 75, Some(0.0)));
        assert!(!sends_pair(
            &mut filter,
            full(S::Paused, Some(300), 75, Some(5.0))
        ));
        assert_eq!(Some(at(0.0)), filter.pair.map(|pair| pair.time));
        filter.forget_pair();
        let left = apply(&mut filter, full(S::Playing, Some(300), 75, Some(5.0)));
        assert_eq!(json!(75), left[MEDIA_POSITION]);
        assert!(is_fresh(&left), "{left:?}");
        assert!(at(5.0) < filter.pair.expect("a sent pair").time);
    }

    /// While HEOS plays, the actor sends each second the next position with the time of that
    /// second: the start (time minus position) stays the same. Such a pair is not sent. A pair
    /// with another start is sent, also one that differs by less than 1 s. The changes have no
    /// state and no length when they are the known ones, as the link gives them.
    #[test]
    fn a_playing_pair_with_the_same_start_is_not_sent() {
        let first = || filter_after(full(S::Playing, Some(300), 85, Some(0.0)));
        let mut filter = first();
        let sent = filter.pair;
        for second in 1..=7_u32 {
            let next = pair(85 + second, Some(f64::from(second)));
            assert!(!sends_pair(&mut filter, next), "{second}");
        }
        // The filter keeps the first pair.
        assert_eq!(sent, filter.pair);
        // A jump, a new song or a new sample gives another start.
        for (position, secs) in [(95, 3.0), (90, 5.3), (3, 10.0)] {
            let left = apply(&mut first(), pair(position, Some(secs)));
            assert_eq!(
                vec![MEDIA_POSITION, POSITION_UPDATED_AT],
                keys(&left),
                "{position}"
            );
            assert_eq!(json!(position), left[MEDIA_POSITION]);
        }
        // A new length or a new state goes out with the pair.
        let longer = PlayerChange {
            duration: Some(400),
            ..pair(90, Some(5.0))
        };
        let left = apply(&mut first(), longer);
        assert_eq!(
            vec!["media_duration", MEDIA_POSITION, POSITION_UPDATED_AT],
            keys(&left)
        );
        let paused = PlayerChange {
            state: Some(S::Paused),
            ..pair(90, Some(5.0))
        };
        let left = apply(&mut first(), paused);
        assert_eq!(
            vec![MEDIA_POSITION, POSITION_UPDATED_AT, "state"],
            keys(&left)
        );
        // Not `PLAYING`: the Remote does not count on, so a pair with the same start and a new
        // position is new.
        let mut paused = first();
        apply(&mut paused, state(S::Paused));
        let left = apply(&mut paused, pair(90, Some(5.0)));
        assert_eq!(vec![MEDIA_POSITION, POSITION_UPDATED_AT], keys(&left));
    }

    /// A clear of the media sends `null` for the media attributes, with the state of the change
    /// kept. It forgets the pair and the length: the next pair is sent, also with the same start,
    /// and a change to `PLAYING` sends no old position.
    #[test]
    fn a_clear_forgets_the_pair() {
        let playing = |position, secs| full(S::Playing, Some(300), position, Some(secs));
        let mut filter = filter_after(playing(85, 0.0));
        let clear = PlayerChange {
            update: Some(MediaPlayerUpdate::new().title("Song").volume(20)),
            clear_media: true,
            ..state(S::Off)
        };
        let left = apply(&mut filter, clear);
        assert_eq!(json!("OFF"), left["state"]);
        assert_eq!(json!(20), left["volume"]);
        for key in [
            "media_title",
            "media_duration",
            MEDIA_POSITION,
            POSITION_UPDATED_AT,
        ] {
            assert_eq!(Value::Null, left[key], "{key}");
        }
        assert_eq!(
            (None, Some(S::Off), None),
            (filter.pair, filter.state, filter.duration)
        );
        assert!(!sends_pair(&mut filter, state(S::Playing)));
        // The same start and length as before the clear go out.
        let left = apply(&mut filter, playing(90, 5.0));
        assert_eq!(json!(90), left[MEDIA_POSITION]);
        assert_eq!(json!(300), left["media_duration"]);
        assert!(!sends_pair(&mut filter, playing(91, 6.0)));
        // A clear alone is not empty.
        let clear = PlayerChange {
            clear_media: true,
            ..PlayerChange::default()
        };
        assert!(filter.apply(clear).is_some());
    }

    /// The check of a pair with the same start, the most common position change while playing.
    #[test]
    fn alloc_same_start_check() {
        let filter = filter_after(full(S::Playing, Some(300), 85, Some(0.0)));
        let next = Position {
            seconds: 86,
            at: Some(at(1.0)),
        };
        let mut same = true;
        let (allocs, _) = alloc_count(|| {}, || same &= filter.same_position(None, None, next));
        assert!(same);
        assert_eq!(0, allocs);
    }

    /// A position change only, with the same start: nothing goes to the library, and nothing is
    /// allocated.
    #[test]
    fn alloc_filter_of_a_same_start_position() {
        let mut filter = filter_after(full(S::Playing, Some(300), 85, Some(0.0)));
        let change = pair(86, Some(1.0));
        let mut left = None;
        let (allocs, _) = alloc_count(|| {}, || left = filter.apply(change.clone()));
        assert_eq!(None, left);
        assert_eq!(0, allocs);
    }

    /// The filter with a known state on a pair with the same start: the pair is left out, and
    /// only the state goes to the library. The update of the library allocates the name, the
    /// text and the map node of the state.
    #[test]
    fn alloc_filter_of_a_same_start_pair() {
        let mut filter = filter_after(full(S::Playing, Some(300), 85, Some(0.0)));
        let change = full(S::Playing, None, 86, Some(1.0));
        let mut left = None;
        let (allocs, _) = alloc_count(|| {}, || left = filter.apply(change.clone()));
        let left = left.map(MediaPlayer::attributes);
        assert_eq!(Some(json!({ "state": "PLAYING" })), left.map(Value::Object));
        assert_eq!(3, allocs);
    }

    /// A new pair, as after a seek: the update of the library allocates the 2 names, the time
    /// text (3 blocks, as the text grows while the library writes it) and the map node.
    #[test]
    fn alloc_filter_of_a_sent_pair() {
        let mut filter = filter_after(full(S::Playing, Some(300), 85, Some(0.0)));
        let time = at(3.0);
        let mut seconds = 85;
        let mut sent = true;
        let (allocs, _) = alloc_count(
            || {},
            || {
                // Each run jumps to another start.
                seconds += 10;
                let change = PlayerChange {
                    position: Some(Position {
                        seconds,
                        at: Some(time),
                    }),
                    ..PlayerChange::default()
                };
                sent &= filter.apply(change).is_some();
            },
        );
        assert!(sent);
        assert_eq!(6, allocs);
    }
}
