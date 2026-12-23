// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! A measurement of the Dirac Live filter query around standby and power on.

use super::{baseline_volume, ensure_on, first_error, power_back, power_on};
use crate::guard;
use crate::oracle::Oracle;
use crate::{Check, Ctx, Fail};
use denon_marantz::{Ask, Avr};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::sleep;

/// The filter query. It changes nothing.
const FILTER_QUERY: &str = "PSDIRAC ?";

/// Longest wait in ms for the answer to one [`FILTER_QUERY`].
const ANSWER_MS: u64 = 3000;

/// Time in ms from the `ZMON` report to the first [`FILTER_QUERY`] after a power on.
const AFTER_ON_MS: u64 = 1500;

/// Longest wait in s for the `ZMON` report after the power on.
const ON_SECS: u64 = 30;

/// Times in s after the driver shows the standby at which [`FILTER_QUERY`] is sent.
const STANDBY_SECS: [u64; 2] = [3, 20];

/// The power and filter lines of the second connection, each with the time it came.
type Seen = Arc<Mutex<Vec<(Instant, String)>>>;

/// Collect the power and filter lines of `avr` in the result until the task is stopped.
fn collect(avr: &Avr) -> (Seen, tokio::task::JoinHandle<()>) {
    let seen = Seen::default();
    let lines = Arc::clone(&seen);
    let mut events = avr.telnet_events();
    let task = tokio::spawn(async move {
        loop {
            let line = match events.recv().await {
                Ok(event) => {
                    let mut line = format!("{}{}", event.event.code(), event.parameter);
                    line.truncate(line.trim_end().len());
                    if !["PW", "ZM", "PSDIRAC"].iter().any(|p| line.starts_with(p)) {
                        continue;
                    }
                    line
                }
                Err(RecvError::Lagged(_)) => "lines lost".to_owned(),
                Err(RecvError::Closed) => return,
            };
            lines
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((Instant::now(), line));
        }
    });
    (seen, task)
}

/// The time of the first line of `seen` at or after `from` that `accept` takes, and the line.
fn first_line(
    seen: &Seen,
    from: Instant,
    accept: impl Fn(&str) -> bool,
) -> Option<(Instant, String)> {
    seen.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(at, line)| *at >= from && accept(line))
        .cloned()
}

/// Send [`FILTER_QUERY`] and wait at most [`ANSWER_MS`] for a filter line. Returns the text for
/// the note, with `label` first. A filter line that answers a query of the driver counts too.
async fn ask_filter(avr: &Avr, seen: &Seen, label: &str) -> Result<String, Fail> {
    let sent = Instant::now();
    avr.telnet_ask_wait(&[Ask::Raw(FILTER_QUERY)], Duration::from_millis(ANSWER_MS))
        .await?;
    // The task of [`collect`] takes the line.
    sleep(Duration::from_millis(50)).await;
    Ok(
        match first_line(seen, sent, |line| line.starts_with("PSDIRAC")) {
            Some((at, line)) => format!(
                "{label}: {line} after {} ms",
                at.duration_since(sent).as_millis()
            ),
            None => format!("{label}: no filter line in {ANSWER_MS} ms"),
        },
    )
}

/// Wait for a `ZMON` line after `from`, then send [`FILTER_QUERY`] [`AFTER_ON_MS`] later, up to
/// three times until a filter line comes. Returns the time of the `ZMON` line and the texts for
/// the note.
async fn after_on(
    oracle: Oracle,
    seen: Seen,
    from: Instant,
) -> Result<(Option<Instant>, Vec<String>), Fail> {
    let on = loop {
        if let Some((at, _)) = first_line(&seen, from, |line| line == "ZMON") {
            break at;
        }
        if from.elapsed() > Duration::from_secs(ON_SECS) {
            return Ok((None, vec![format!("no ZMON line in {ON_SECS} s")]));
        }
        sleep(Duration::from_millis(10)).await;
    };
    tokio::time::sleep_until((on + Duration::from_millis(AFTER_ON_MS)).into()).await;
    let mut results = Vec::new();
    for _ in 0..3 {
        let label = format!("{} ms after ZMON", on.elapsed().as_millis());
        let result = ask_filter(oracle.avr(), &seen, &label).await?;
        let answered = !result.contains("no filter line");
        results.push(result);
        if answered {
            break;
        }
    }
    Ok((Some(on), results))
}

/// Measures the answers to [`FILTER_QUERY`] with the receiver on, in standby (see
/// [`STANDBY_SECS`]) and [`AFTER_ON_MS`] after the `ZMON` report of a power on, and the time from
/// the power commands to the `ZMOFF` and `ZMON` reports. Runs only with `--only dirac_power_probe`.
/// It is a measurement and checks nothing. The receiver is switched off and on through the media
/// player of the driver, with the mute, the skips and the volume rules of the `power` step.
/// [`FILTER_QUERY`] is sent on the second connection. The note has the results and each power and
/// filter line of the second connection with its time.
pub async fn dirac_power_probe(ctx: &mut Ctx) -> Check {
    if ctx.opt.no_power {
        return Err(Fail::skip("--no-power"));
    }
    if guard::mute_held() {
        return Err(Fail::skip(
            "the mute guard holds its mute (the receiver can be muted): a power on could unmute it",
        ));
    }
    let Some(oracle) = ctx.oracle.clone() else {
        return Err(Fail::skip("no second connection"));
    };
    ensure_on(ctx).await?;
    let mp = ctx.mp();
    ctx.client.listen_ms(300).await?;
    let Some(muted) = ctx.client.attr(&mp, "muted").and_then(Value::as_bool) else {
        return Err(Fail::skip("the mute state is not known"));
    };
    let before = baseline_volume(ctx).await?;
    let zero = Instant::now();
    let (seen, collector) = collect(oracle.avr());
    let mut results = Vec::new();
    let result = async {
        results.push(ask_filter(oracle.avr(), &seen, "receiver on").await?);
        // Mute first: a power on can start with another volume.
        if !muted {
            ctx.client
                .command_ok("media_player", &mp, "mute", json!({}))
                .await?;
            ctx.client
                .wait_attr(&mp, "muted", 6, |v| *v == json!(true))
                .await?;
        }
        let off_sent = Instant::now();
        ctx.client
            .command_ok("media_player", &mp, "off", json!({}))
            .await?;
        ctx.client.wait_text(&mp, "state", 15, "OFF").await?;
        let off = Instant::now();
        results.push(match first_line(&seen, off_sent, |line| line == "ZMOFF") {
            Some((at, _)) => format!(
                "ZMOFF {} ms after the off command",
                at.duration_since(off_sent).as_millis()
            ),
            None => "no ZMOFF line".to_owned(),
        });
        for secs in STANDBY_SECS {
            while off.elapsed() < Duration::from_secs(secs) {
                ctx.client.listen_ms(100).await?;
            }
            let label = format!("standby for {secs} s");
            results.push(ask_filter(oracle.avr(), &seen, &label).await?);
        }
        let sent = Instant::now();
        let asks = tokio::spawn(after_on(oracle.clone(), Arc::clone(&seen), sent));
        let on = power_on(ctx).await;
        let (at, asked) = asks
            .await
            .map_err(|e| Fail::new(format!("the filter task ended: {e}")))??;
        if let Some(at) = at {
            results.push(format!(
                "ZMON {} ms after the on command",
                at.duration_since(sent).as_millis()
            ));
        }
        results.extend(asked);
        on.map(drop)
    }
    .await;
    collector.abort();
    let undo = power_back(ctx, muted, before, result.is_err()).await;
    let lines: Vec<String> = seen
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|(at, line)| format!("{} ms {line}", at.duration_since(zero).as_millis()))
        .collect();
    let note = format!("{}; lines: {}", results.join("; "), lines.join(", "));
    match first_error(result, undo) {
        Ok(()) => Ok(note),
        Err(mut e) => {
            e.msg = format!("{}; {note}", e.msg);
            Err(e)
        }
    }
}
