// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The number of media player position sends: at the driver start, while nothing changes and
//! while HEOS plays.

use super::parts::{Part, combine};
use super::{is_on, time_of};
use crate::ws::PositionSend;
use crate::{Check, Ctx, Fail};
use std::fmt::Write as _;
use std::time::Instant;

/// Seconds that the check listens after the end of the driver start before it counts.
const START_EXTRA_SECS: u64 = 3;

/// Most position sends from the driver start until [`START_EXTRA_SECS`] after its end.
const START_LIMIT: usize = 3;

/// Most sends with nothing new (see [`nothing_new`]) in the start window.
const START_SAME_LIMIT: usize = 1;

/// Seconds of the window in which nothing changes.
pub(super) const QUIET_SECS: u64 = 10;

/// Most position sends in [`QUIET_SECS`] while nothing plays.
const IDLE_LIMIT: usize = 1;

/// Most position sends in a window while HEOS plays: a new HEOS sample can come.
pub(super) const PLAYING_LIMIT: usize = 2;

/// Position sends of the media player: from the driver start until [`START_EXTRA_SECS`] after
/// its end, then in [`QUIET_SECS`] with no action. Runs right after `states`, which waits for the
/// end of the driver start. The receiver must be on. While the media player plays, the start
/// part is skipped and the quiet window has the limit [`PLAYING_LIMIT`]; else the limit is
/// [`IDLE_LIMIT`] and the playing part is skipped. The check sends nothing to the receiver.
pub async fn position_sends(ctx: &mut Ctx) -> Check {
    let mp = ctx.mp();
    let state = ctx.client.text(&mp, "state");
    if !is_on(&state) {
        return Err(Fail::skip(format!(
            "the receiver is not on (state {state})"
        )));
    }
    ctx.client.listen(START_EXTRA_SECS).await?;
    let start_end = Instant::now();
    let playing = ctx.client.text(&mp, "state") == "PLAYING";
    let start = if playing {
        Part::Skip("the media player plays".to_owned())
    } else {
        sends_in(ctx, &mp, None, START_LIMIT, START_SAME_LIMIT).into()
    };
    ctx.client.listen(QUIET_SECS).await?;
    let limit = if playing { PLAYING_LIMIT } else { IDLE_LIMIT };
    let quiet = sends_in(ctx, &mp, Some(start_end), limit, 0).into();
    let (name, other, other_part) = if playing {
        (
            "playing",
            "idle",
            Part::Skip("the media player plays".to_owned()),
        )
    } else {
        (
            "idle",
            "playing",
            Part::Skip(
                "the media player does not play; the heos step checks the sends while HEOS plays"
                    .to_owned(),
            ),
        )
    };
    combine(&[("start", start), (name, quiet), (other, other_part)])
}

/// [`check_sends`] for the sends of the media player `mp` from `from` (all sends if `None`)
/// until now.
pub(super) fn sends_in(
    ctx: &Ctx,
    mp: &str,
    from: Option<Instant>,
    limit: usize,
    same_limit: usize,
) -> Check {
    let all: Vec<&PositionSend> = ctx.client.position_sends(mp).collect();
    let split = from.map_or(0, |from| all.partition_point(|s| s.at < from));
    let origin = from.or_else(|| all.first().map(|s| s.at));
    check_sends(
        all[..split].last().copied(),
        &all[split..],
        origin,
        limit,
        same_limit,
    )
}

/// Fails if `sends` has more than `limit` sends, or more than `same_limit` sends with nothing new
/// against the send before it (`last` for the first one). The text lists each send with its time
/// after `origin`.
fn check_sends(
    last: Option<&PositionSend>,
    sends: &[&PositionSend],
    origin: Option<Instant>,
    limit: usize,
    same_limit: usize,
) -> Check {
    let mut same = 0;
    let mut list = String::new();
    let mut before = last;
    for send in sends {
        let old = before.is_some_and(|b| nothing_new(b, send));
        same += usize::from(old);
        if !list.is_empty() {
            list.push_str(", ");
        }
        let after = origin.map_or(0.0, |o| send.at.saturating_duration_since(o).as_secs_f64());
        let number = |n: Option<f64>| n.map_or("none".to_owned(), |n| n.to_string());
        let _ = write!(
            list,
            "+{after:.1} s: {} s at {} {} length {}{}",
            number(send.position),
            send.updated_at.get(11..23).unwrap_or(&send.updated_at),
            send.state,
            number(send.duration),
            if old { " (nothing new)" } else { "" }
        );
        before = Some(send);
    }
    let text = format!(
        "{} position sends (limit {limit}), {same} with nothing new (limit {same_limit}): [{list}]",
        sends.len()
    );
    if sends.len() > limit || same > same_limit {
        Err(Fail::new(text))
    } else {
        Ok(text)
    }
}

/// True if `new` shows the Remote nothing new after `last`: the same state and length, and
/// - while `PLAYING` with a length: the same start (time minus position);
/// - else: the same position, or while `PLAYING` the same start.
fn nothing_new(last: &PositionSend, new: &PositionSend) -> bool {
    if last.state != new.state || last.duration != new.duration {
        return false;
    }
    let (Some(p0), Some(p1)) = (last.position, new.position) else {
        return false;
    };
    let same_start = || match (time_of(&last.updated_at), time_of(&new.updated_at)) {
        (Some(t0), Some(t1)) => (t1.duration_since(t0).as_secs_f64() - (p1 - p0)).abs() < 0.001,
        _ => false,
    };
    let playing = new.state == "PLAYING";
    if playing && new.duration.is_some_and(|d| d > 0.0) {
        same_start()
    } else {
        p0 == p1 || (playing && same_start())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(position: f64, second: u32, state: &str, duration: Option<f64>) -> PositionSend {
        PositionSend {
            entity: "mp".to_owned(),
            at: Instant::now(),
            position: Some(position),
            updated_at: format!("2026-12-11T10:00:{second:02}.000000+00:00"),
            state: state.to_owned(),
            duration,
        }
    }

    #[test]
    fn nothing_new_follows_the_driver_rule() {
        let len = Some(200.0);
        // Playing with a length: the same start is nothing new, a jump is new.
        assert!(nothing_new(
            &send(10.0, 0, "PLAYING", len),
            &send(11.0, 1, "PLAYING", len)
        ));
        assert!(!nothing_new(
            &send(10.0, 0, "PLAYING", len),
            &send(14.0, 1, "PLAYING", len)
        ));
        // A new state or length is new.
        assert!(!nothing_new(
            &send(10.0, 0, "PLAYING", len),
            &send(10.0, 0, "PAUSED", len)
        ));
        assert!(!nothing_new(
            &send(10.0, 0, "PLAYING", len),
            &send(11.0, 1, "PLAYING", Some(201.0))
        ));
        // Not playing: a new time with the same position is nothing new.
        assert!(nothing_new(
            &send(0.0, 0, "ON", None),
            &send(0.0, 5, "ON", None)
        ));
        assert!(!nothing_new(
            &send(0.0, 0, "ON", None),
            &send(3.0, 5, "ON", None)
        ));
        // Playing without a length: the same position or the same start is nothing new.
        assert!(nothing_new(
            &send(0.0, 0, "PLAYING", None),
            &send(0.0, 4, "PLAYING", None)
        ));
        assert!(nothing_new(
            &send(5.0, 0, "PLAYING", None),
            &send(9.0, 4, "PLAYING", None)
        ));
    }

    #[test]
    fn check_sends_counts_and_lists() {
        let a = send(0.0, 0, "ON", None);
        let b = send(0.0, 1, "ON", None);
        let c = send(0.0, 2, "ON", None);
        // The first send is new without a send before it.
        assert!(check_sends(None, &[&a], None, 1, 0).is_ok());
        // The first send is compared with the one before the window.
        let fail = check_sends(Some(&a), &[&b], None, 1, 0).unwrap_err();
        assert!(
            fail.msg.contains("1 with nothing new (limit 0)"),
            "{}",
            fail.msg
        );
        assert!(
            fail.msg
                .contains("0 s at 10:00:01.000 ON length none (nothing new)")
        );
        // Too many sends fail.
        let fail = check_sends(None, &[&a, &b, &c], None, 2, 5).unwrap_err();
        assert!(
            fail.msg.starts_with("3 position sends (limit 2)"),
            "{}",
            fail.msg
        );
    }
}
