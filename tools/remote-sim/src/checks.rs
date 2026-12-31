// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The checks of the steps in `crate::STEPS`.

use crate::driver::LogMark;
use crate::driver::log::{LogLine, LogText};
use crate::guard::{self, NotDone, Switched};
use crate::oracle::{self, Oracle, driver_name, label_suffix};
use crate::restore;
use crate::speaker_text::table_text_changes_speakers;
use crate::subwoofer;
use crate::ws::{Client, field_ids, field_value};
use crate::{Check, Ctx, Fail};
use denon_marantz::proto::{DiracFilter, PlayingKind, Power, SourceInfo};
use denon_marantz::{Brand, Command, Query, Source, Volume, Zone};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::net::IpAddr;
use std::time::{Duration, Instant};
use tokio::time::sleep;

mod dirac_probe;
mod keys;
mod lookup;
mod media;
mod parts;
mod prompt;
mod sends;
mod signal;

use parts::EMPTY;

pub use dirac_probe::dirac_power_probe;
pub use keys::media_keys;
pub use lookup::address_lookup;
pub use media::media_info;
use prompt::{
    Answer, Ask, ENDED_EARLY, NO_WATCH, Note, Raised, SKIP_CHECK, STOP_TEXT, Watched, add_failure,
    ask, ask_watched, end_watch, listen_watched, note_rise, owner_ask_watched, rise_result,
    sound_allowed, stop_fail, stops, watched, watched_any, without_stop,
};
pub use prompt::{Rises, stdin_lines, stop_text_once, terminal};
pub use sends::position_sends;
pub use signal::signal;

/// The UI pages and the simple commands of the driver.
const UI_PAGES: &str = include_str!("../../../resources/remote_ui.json");
const COMMANDS: &str = include_str!("../../../resources/commands.tsv");

/// Highest volume that a check sets, on the scale of the Remote (dB plus 80): -40 dB.
pub const MAX_VOLUME: f64 = 40.0;

macro_rules! ensure {
    ($cond:expr, $($msg:tt)+) => {
        let ok: bool = $cond;
        if !ok {
            return Err(Fail::new(format!($($msg)+)));
        }
    };
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect()
}

fn is_on(state: &str) -> bool {
    matches!(state, "ON" | "PLAYING" | "PAUSED")
}

/// The media player state `state` tells the power of the receiver. `UNAVAILABLE`, `UNKNOWN` and
/// no state do not.
fn power_known(state: &str) -> bool {
    !matches!(state, "" | "UNAVAILABLE" | "UNKNOWN")
}

/// The receiver counts as on at the start with every media player state but `OFF`. Only a
/// receiver that was off is switched off at the end.
fn on_at_start(state: &str) -> bool {
    state != "OFF"
}

/// The receiver counts as on at the start. `power` is the power of the main zone on the second
/// connection: if it is known, the receiver was on only with [`Power::On`]. Else `state`, the
/// media player state, tells it, see [`on_at_start`].
fn start_on(state: &str, power: Option<Power>) -> bool {
    power.map_or_else(|| on_at_start(state), |power| power == Power::On)
}

/// [`restore_power`] sends no `off` command to a receiver that was off: the media player state
/// `state` is `OFF`, and `power`, the power of the main zone on the second connection, is not on.
/// An unknown power does not count as on.
fn off_like_start(state: &str, power: Option<Power>) -> bool {
    state == "OFF" && power != Some(Power::On)
}

async fn entity_list(ctx: &mut Ctx) -> Result<Vec<Value>, Fail> {
    let data = ctx
        .client
        .request_ok("get_available_entities", Value::Null)
        .await?;
    Ok(data["available_entities"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

/// The longest time [`settled_entity_list`] asks again.
const ENTITY_LIST_WAIT: Duration = Duration::from_secs(3);

/// The entity list after a setup. The setup ends before the driver has added all entities, and the
/// sim does not get `entity_available` events: ask again every 100 ms until two lists in a row have
/// the same length, for at most [`ENTITY_LIST_WAIT`].
async fn settled_entity_list(ctx: &mut Ctx) -> Result<Vec<Value>, Fail> {
    let end = Instant::now() + ENTITY_LIST_WAIT;
    let mut list = entity_list(ctx).await?;
    loop {
        ctx.client.listen_ms(100).await?;
        let next = entity_list(ctx).await?;
        if next.len() == list.len() || Instant::now() >= end {
            return Ok(next);
        }
        list = next;
    }
}

async fn entity_ids(ctx: &mut Ctx) -> Result<BTreeSet<String>, Fail> {
    Ok(entity_list(ctx)
        .await?
        .iter()
        .filter_map(|e| e["entity_id"].as_str().map(str::to_owned))
        .collect())
}

/// Subscribe to all entities like the Remote does, then read their states.
async fn subscribe_all(ctx: &mut Ctx) -> Result<usize, Fail> {
    let ids: Vec<String> = entity_ids(ctx).await?.into_iter().collect();
    ctx.client
        .request_ok("subscribe_events", json!({ "entity_ids": ids }))
        .await?;
    ctx.client.refresh_states().await?;
    Ok(ids.len())
}

/// Sets [`Ctx::tuner`] from `config.json`. The driver checks the tuner again at each connect.
async fn read_tuner(ctx: &mut Ctx) -> Result<(), Fail> {
    let config = read_config(ctx).await?;
    let device = config_device(ctx, &config)?;
    ctx.tuner = has_tuner(device);
    Ok(())
}

/// The same rule as the driver: without the setup option, only a receiver that is known to have
/// no tuner gets no tuner entities.
fn has_tuner(device: &Value) -> bool {
    device["tuner"]
        .as_bool()
        .unwrap_or(device["has_tuner"] != false)
}

/// The Dirac filter that a `DIRAC_LIVE_FILTER_*` command selects.
fn dirac_filter(name: &str) -> Option<DiracFilter> {
    Some(match name.strip_prefix("DIRAC_LIVE_FILTER_")? {
        "SLOT1" => DiracFilter::Slot1,
        "SLOT2" => DiracFilter::Slot2,
        "SLOT3" => DiracFilter::Slot3,
        "OFF" => DiracFilter::Off,
        _ => return None,
    })
}

/// The second connection says that the slot of the filter has no filter. The receiver ignores
/// such a slot.
fn empty_slot(ctx: &Ctx, filter: DiracFilter) -> bool {
    ctx.oracle.as_ref().is_some_and(|oracle| {
        oracle.with_state(|state| {
            state
                .device()
                .dirac_slot(filter)
                .is_some_and(|s| !s.has_filter())
        })
    })
}

/// The Dirac filter that the second connection has. `None` without that connection.
fn oracle_dirac(ctx: &Ctx) -> Option<DiracFilter> {
    ctx.oracle
        .as_ref()?
        .with_state(|state| state.device().dirac_filter)
}

/// Wait for a state of the media player that is not `UNAVAILABLE`.
async fn wait_available(ctx: &mut Ctx, secs: u64) -> Result<String, Fail> {
    let mp = ctx.mp();
    let state = ctx
        .client
        .wait_attr(&mp, "state", secs, |v| {
            v.as_str().is_some_and(|s| s != "UNAVAILABLE")
        })
        .await?;
    Ok(state.as_str().unwrap_or_default().to_owned())
}

/// Longest wait of [`wait_power`] in seconds.
const POWER_KNOWN_SECS: u64 = 15;

/// Longest wait of [`states`] in seconds for a media player state that agrees with the power of
/// the main zone on the second connection.
const POWER_AGREE_SECS: u64 = 5;

/// Longest wait of [`restore_power`] in seconds for the second connection to see the main zone go
/// off.
const POWER_OFF_SECS: u64 = 10;

/// Wait for a state of the media player that tells the power of the receiver, see
/// [`power_known`].
async fn wait_power(ctx: &mut Ctx) -> Result<String, Fail> {
    let mp = ctx.mp();
    let state = ctx
        .client
        .wait_attr(&mp, "state", POWER_KNOWN_SECS, |v| {
            v.as_str().is_some_and(power_known)
        })
        .await
        .map_err(|e| {
            Fail::new(format!(
                "the driver does not show the power of the receiver: {e}"
            ))
        })?;
    Ok(state.as_str().unwrap_or_default().to_owned())
}

fn norm(text: &str) -> String {
    text.parse::<f64>()
        .map_or_else(|_| text.to_owned(), |f| format!("{f:.1}"))
}

fn shown(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => norm(s),
        Some(Value::Number(n)) => norm(&n.to_string()),
        Some(other) => other.to_string(),
        None => "none".to_owned(),
    }
}

/// Values that depend on the source: the receiver answers the query for some sources only, for
/// example not for an HDMI source. The second connection can hold the value of another source.
const NOT_REPORTED: [&str; 4] = [
    "select.digital_codec",
    "sensor.digital_codec",
    "select.picture_mode",
    "sensor.picture_mode",
];

/// Values that come from the web pages of the receiver. HDR is not listed: with SDR it has no
/// value. HDR without a value is compared only when the receiver gives the signal on telnet, see
/// [`compared_without_value`].
const WEB_PAGE_VALUES: [&str; 10] = [
    "select.monitor_output",
    "sensor.monitor_output",
    "select.picture_mode",
    "sensor.picture_mode",
    "select.digital_codec",
    "sensor.digital_codec",
    "sensor.colorspace_input",
    "sensor.colorspace_output",
    "sensor.pixel_depth_input",
    "sensor.pixel_depth_output",
];

/// The value `name` (for example `sensor.hdr_input`) is compared when the second connection has no
/// value for it. A value of the web pages is not: a web page that failed gives no value. HDR has
/// no value with SDR, so it is compared without a value only if `telnet_signal` is true: the
/// receiver gives the signal on telnet (`Info::has_signal_check`). Without the signal on telnet,
/// HDR comes only from a web page.
fn compared_without_value(name: &str, telnet_signal: bool) -> bool {
    if name.starts_with("sensor.hdr_") {
        telnet_signal
    } else {
        !WEB_PAGE_VALUES.contains(&name)
    }
}

/// The difference between the media player state `state` and `power`, the power of the main zone
/// on the second connection: one of them is on and the other is not. `None` if they agree or the
/// power is not known.
fn power_mismatch(state: &str, power: Option<Power>) -> Option<String> {
    let on = power? == Power::On;
    (is_on(state) != on).then(|| {
        let shown = if state.is_empty() { "no state" } else { state };
        let receiver = if on { "on" } else { "off" };
        format!("state: shows {shown}, the receiver is {receiver}")
    })
}

/// Values of selects and sensors that differ from the values of the receiver. A value without a
/// value on the second connection is compared only if [`compared_without_value`] says so. If the
/// media player and the second connection do not agree on the power, that is the only difference,
/// see [`power_mismatch`]. The values are compared only when both are on.
fn mismatches(ctx: &Ctx, offered: &BTreeSet<String>) -> Vec<String> {
    let Some(oracle) = &ctx.oracle else {
        return Vec::new();
    };
    let telnet_signal = oracle.avr().info().has_signal_check();
    let shown_state = ctx.client.text(&ctx.mp(), "state");
    let driver_on = is_on(&shown_state);
    // Only the expected values are copied, not the whole state.
    let (power, expected) = oracle.with_state(|state| {
        let power = state.zone(Zone::Main).power;
        let expected = (driver_on && power == Some(Power::On)).then(|| oracle::expected(state));
        (power, expected)
    });
    if let Some(bad) = power_mismatch(&shown_state, power) {
        return vec![bad];
    }
    let Some(expected) = expected else {
        return Vec::new();
    };
    let mut bad = Vec::new();
    for (name, expected) in expected {
        let Some((kind, rest)) = name.split_once('.') else {
            continue;
        };
        let id = format!("{kind}.{rest}.{}", ctx.key);
        // The driver leaves out the entities of features that the receiver does not list.
        if !offered.contains(&id) {
            continue;
        }
        let attr = match kind {
            "select" => "current_option",
            "switch" => "state",
            _ => "value",
        };
        let got = shown(ctx.client.attr(&id, attr));
        // The web pages of the receiver sometimes answer with an error. The second connection
        // then has no value: that is not a difference of the driver.
        if (expected.is_none() && !compared_without_value(name, telnet_signal))
            || NOT_REPORTED.contains(&name)
        {
            continue;
        }
        // The driver hides the tuner entities on a receiver without a tuner.
        if !ctx.tuner && rest.starts_with("tuner_") {
            continue;
        }
        let empty = if kind == "switch" { "UNKNOWN" } else { EMPTY };
        let want = norm(expected.as_deref().unwrap_or(empty));
        if got != want {
            bad.push(format!("{name}: shows {got}, receiver has {want}"));
        }
    }
    bad
}

/// Wait until all entities show what the receiver has.
async fn verify_all(ctx: &mut Ctx, secs: u64) -> Result<(), Fail> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    let offered = entity_ids(ctx).await?;
    loop {
        let bad = mismatches(ctx, &offered);
        if bad.is_empty() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(Fail::new(format!(
                "different from the receiver: {}",
                bad.join("; ")
            )));
        }
        ctx.client.listen_ms(300).await?;
    }
}

/// Read the receiver again on the second connection and compare.
async fn verify_fresh(ctx: &mut Ctx) -> Result<(), Fail> {
    if let Some(oracle) = &ctx.oracle {
        oracle.refresh().await?;
    }
    ctx.client.listen(1).await?;
    verify_all(ctx, 6).await
}

fn current_volume(ctx: &Ctx) -> Option<f64> {
    ctx.client.attr(&ctx.mp(), "volume")?.as_f64()
}

/// The volume that the media player shows for the receiver volume `receiver`: the driver rounds
/// it down to a whole number, for example 23.5 to 23. Use it only to compare with the player.
/// Safety limits use the receiver volume, which is the higher one.
fn player_volume_of(receiver: f64) -> f64 {
    receiver.floor()
}

/// The higher of two volumes. A missing volume does not count.
fn highest(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// The lower of two volumes. A missing volume does not count.
fn lowest(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// The volume that the driver shows, after the waiting events are read. It can be old: the
/// library keeps the volume of before a standby.
async fn driver_volume(ctx: &mut Ctx) -> Result<Option<f64>, Fail> {
    ctx.client.listen_ms(300).await?;
    Ok(current_volume(ctx))
}

/// The volume that the receiver has, asked on the second connection. `None` without that
/// connection.
async fn receiver_volume(ctx: &Ctx) -> Result<Option<f64>, Fail> {
    match &ctx.oracle {
        Some(oracle) => Ok(Some(oracle.fresh_volume().await?)),
        None => Ok(None),
    }
}

/// The volume before a change, as the limit for a set back, see [`baseline_of`].
async fn baseline_volume(ctx: &mut Ctx) -> Result<Option<f64>, Fail> {
    let receiver = receiver_volume(ctx).await?;
    Ok(baseline_of(receiver, driver_volume(ctx).await?))
}

/// The lower of the `receiver` and the `driver` volume. A driver volume that is the player volume
/// of the receiver ([`player_volume_of`]) counts as the receiver volume: the player cannot show a
/// half step. The result is never above the receiver volume.
fn baseline_of(receiver: Option<f64>, driver: Option<f64>) -> Option<f64> {
    let driver = match (receiver, driver) {
        (Some(r), Some(d)) if d == player_volume_of(r) => Some(r),
        _ => driver,
    };
    lowest(receiver, driver)
}

/// The highest known volume: the higher of the receiver and the driver volume. Fails without a
/// known volume.
async fn highest_volume(ctx: &mut Ctx) -> Result<f64, Fail> {
    let receiver = receiver_volume(ctx).await?;
    highest(receiver, driver_volume(ctx).await?).ok_or_else(|| Fail::new("no volume"))
}

/// Why a change that makes sound may not start: the higher of the receiver and the driver volume
/// is above [`MAX_VOLUME`] or not known. `None` if it may start.
async fn too_loud(ctx: &mut Ctx) -> Result<Option<String>, Fail> {
    let receiver = receiver_volume(ctx).await?;
    Ok(loud_volume(highest(receiver, driver_volume(ctx).await?)))
}

/// Lower the volume to [`MAX_VOLUME`] if the higher of the receiver and the driver volume is above
/// it: the owner or a phone can set the volume. `None` if it is not above or not known. `Some` with
/// the values if it was above: the caller fails with this text. Only a receiver volume above the
/// limit is lowered, see [`lower_volume`]. If the receiver read says that the receiver is not above
/// the limit, the driver can show an old, higher volume: the check waits up to
/// [`DRIVER_VOLUME_SECS`] for the driver volume to drop to the limit, and gives `None` if it does.
/// Sound can play meanwhile: with `watch`, the start volume of the caller, and a second connection,
/// the wait is watched with [`watched_any`]. A rise while or right after the wait gives `Some` with
/// its text if it was lowered, else an error. `None` as `watch` if the caller watches the volume
/// already. Error if it was not lowered.
async fn cap_volume(ctx: &mut Ctx, watch: Option<f64>) -> Result<Option<String>, Fail> {
    let receiver = receiver_volume(ctx).await?;
    let driver = driver_volume(ctx).await?;
    let Some(high) = highest(receiver, driver).filter(|v| *v > MAX_VOLUME) else {
        return Ok(None);
    };
    let known = |v: Option<f64>| v.map_or_else(|| "unknown".to_owned(), |v| v.to_string());
    let values = format!(
        "the volume {high} (receiver {}, driver {}) is above the limit {MAX_VOLUME}",
        known(receiver),
        known(driver)
    );
    match lower_volume(ctx, None).await {
        // The driver can show an old, higher volume. Without the second connection, `None` does
        // not come from a receiver read.
        Ok(None) => {
            if receiver.is_some_and(|r| r <= MAX_VOLUME) {
                let mp = ctx.mp();
                let wait = async |ctx: &mut Ctx| {
                    ctx.client
                        .wait_attr(&mp, "volume", DRIVER_VOLUME_SECS, |v| {
                            v.as_f64().is_some_and(|x| x <= MAX_VOLUME)
                        })
                        .await
                        .map(|_| ())
                };
                let waited = match watch {
                    Some(start) if ctx.oracle.is_some() => {
                        watched_any(
                            ctx,
                            start,
                            "while the check waited for the driver volume",
                            wait,
                        )
                        .await
                    }
                    _ => wait(ctx).await.map(Watched::Done),
                };
                let rise = match waited {
                    Ok(Watched::Done(())) => return Ok(None),
                    Ok(Watched::Ended(rise) | Watched::After((), rise)) => rise,
                    Err(e) => {
                        return Ok(Some(format!(
                            "{values}, nothing was sent: the receiver is not above the limit; \
                             the wait for the driver volume ended: {e}"
                        )));
                    }
                };
                let text = format!("{values}; {}", rise.fail);
                return if rise.lowered {
                    Ok(Some(text))
                } else {
                    Err(Fail::new(text))
                };
            }
            Ok(Some(format!(
                "{values}, nothing was sent: the receiver is not above the limit"
            )))
        }
        Ok(Some(sent)) => Ok(Some(format!("{values}, it was lowered to {sent}"))),
        Err(e) => Err(Fail::new(format!("{values}, not lowered: {e}"))),
    }
}

/// Seconds that [`cap_volume`] waits for the driver to drop an old, higher volume.
const DRIVER_VOLUME_SECS: u64 = 5;

/// Why nothing that makes sound may start at the volume `volume`, or `None` if it may.
fn loud_volume(volume: Option<f64>) -> Option<String> {
    sound_volume(volume).err()
}

/// The volume `volume` if something that makes sound may start at it. Error: why not, the volume
/// is above [`MAX_VOLUME`] or not known.
fn sound_volume(volume: Option<f64>) -> Result<f64, String> {
    match volume {
        None => Err("the volume is not known".to_owned()),
        Some(v) if v <= MAX_VOLUME => Ok(v),
        Some(v) => Err(format!("the volume {v} is above the limit {MAX_VOLUME}")),
    }
}

/// The start volume of a check that makes sound, from the `receiver` and the `driver` volume
/// before it. Error with the reason to skip if the higher of the two is above [`MAX_VOLUME`], see
/// [`sound_volume`], or without a receiver read: then the volume cannot be watched. The start
/// volume is the receiver volume: the driver can show an old volume, for example after a power
/// on. It is the limit for the set back of the source and for a rise of the receiver volume.
fn start_volume(receiver: Option<f64>, driver: Option<f64>) -> Result<f64, String> {
    sound_volume(highest(receiver, driver))?;
    receiver.ok_or_else(|| NO_WATCH.to_owned())
}

/// The start volume of a check that changes a sound setting, from [`start_volume`]. Skips with its
/// reason.
async fn setting_start(ctx: &mut Ctx) -> Result<f64, Fail> {
    let receiver = receiver_volume(ctx).await?;
    start_volume(receiver, driver_volume(ctx).await?).map_err(Fail::skip)
}

/// The result of a wait `waited` of [`watched`] with its rise: a rise is a failure, also after
/// an `Ok` result or a skip.
fn with_rise<T>(waited: Result<Watched<T>, Fail>) -> Result<T, Fail> {
    match end_watch(waited) {
        (result, None) => result,
        (Ok(_), Some(rise)) => Err(rise.fail),
        (Err(e), Some(rise)) => Err(Fail::new(format!("{e}; {}", rise.fail))),
    }
}

/// Switch the receiver on. A power on can set the power-on volume of the receiver: it is lowered
/// at once if it is above the limit. The library keeps the volume of before the standby, so the
/// driver can show that old volume at once. The receiver is asked on the second connection, and
/// without that connection the receiver is not switched on. Each power on of the tool goes through
/// here. A skip, and nothing is sent, while the mute guard holds its mute ([`guard::mute_held`]): a
/// power on can unmute the receiver.
async fn power_on(ctx: &mut Ctx) -> Result<String, Fail> {
    if guard::mute_held() {
        return Err(Fail::skip(
            "the mute guard holds its mute: the receiver is not switched on",
        ));
    }
    if ctx.oracle.is_none() {
        return Err(Fail::skip(
            "no second connection: no power on, the volume after it cannot be read from the receiver",
        ));
    }
    let mp = ctx.mp();
    let on = async {
        ctx.client
            .command_ok("media_player", &mp, "on", json!({}))
            .await?;
        ctx.client
            .wait_attr(&mp, "state", 20, |v| v.as_str().is_some_and(is_on))
            .await?;
        ctx.client.listen(1).await
    }
    .await;
    // The volume check runs also after an error: the receiver can be on.
    let check = power_on_volume(ctx).await;
    match on {
        Ok(()) => check,
        Err(e) => join_errors(Err(Fail::new(format!("power on: {e}"))), check.map(|_| ()))
            .map(|()| String::new()),
    }
}

/// The volume check after a power on: read the volume of the receiver, with one more try. If it
/// is not known, mute. If it is above the limit, lower it and fail.
async fn power_on_volume(ctx: &mut Ctx) -> Result<String, Fail> {
    let mp = ctx.mp();
    let ask = async |ctx: &mut Ctx| {
        receiver_volume(ctx)
            .await
            .and_then(|v| v.ok_or_else(|| Fail::new("no second connection")))
    };
    // One more try, then mute: the volume can be loud.
    let v = match ask(ctx).await {
        Ok(v) => v,
        Err(_) => match ask(ctx).await {
            Ok(v) => v,
            Err(e) => {
                let mute = async {
                    ctx.client
                        .command_ok("media_player", &mp, "mute", json!({}))
                        .await?;
                    ctx.client
                        .wait_attr(&mp, "muted", 6, |v| *v == json!(true))
                        .await
                };
                let muted = match mute.await {
                    Ok(_) => "the receiver was muted".to_owned(),
                    Err(m) => format!("mute failed: {m}"),
                };
                return Err(Fail::new(format!(
                    "the volume after power on is not known after 2 tries: {e}; {muted}"
                )));
            }
        },
    };
    if v <= MAX_VOLUME {
        return Ok(String::new());
    }
    let sent = lower_volume(ctx, None).await.map_err(|e| {
        Fail::new(format!(
            "the volume after power on was {v} (limit {MAX_VOLUME}), not lowered: {e}"
        ))
    })?;
    let done = sent.map_or_else(
        || "nothing was sent: the receiver is not above the limit".to_owned(),
        |sent| format!("it was lowered to {sent}"),
    );
    Err(Fail::new(format!(
        "the volume after power on was {v} (limit {MAX_VOLUME}), {done}"
    )))
}

async fn ensure_on(ctx: &mut Ctx) -> Result<(), Fail> {
    let state = ctx.client.text(&ctx.mp(), "state");
    if !is_on(&state) {
        switch_on(ctx).await?;
    }
    Ok(())
}

/// Switch the receiver on. If it was on at the start, the volume is lowered to the start volume
/// with [`on_again`] (to [`MAX_VOLUME`] if the start volume is not known); else [`power_on`]
/// lowers it to [`MAX_VOLUME`].
async fn switch_on(ctx: &mut Ctx) -> Result<(), Fail> {
    match ctx.start.as_ref().filter(|_| ctx.was_on).map(|s| s.volume) {
        Some(volume) => on_again(ctx, volume).await,
        None => power_on(ctx).await.map(|_| ()),
    }
}

/// Select an option of a select entity and wait for the sensor of the same value.
async fn change_select(ctx: &mut Ctx, kind: &str, secs: u64) -> Result<(String, String), Fail> {
    let select = ctx.select(kind);
    let current = ctx.client.text(&select, "current_option");
    let options = strings(ctx.client.attr(&select, "options").unwrap_or(&Value::Null));
    let Some(other) = options
        .iter()
        .find(|o| **o != current && *o != EMPTY)
        .cloned()
    else {
        return Err(Fail::skip(format!(
            "{kind} has no other option: {options:?}"
        )));
    };
    ctx.client
        .command_ok(
            "select",
            &select,
            "select_option",
            json!({ "option": other }),
        )
        .await?;
    ctx.client
        .wait_text(&select, "current_option", secs, &other)
        .await?;
    Ok((current, other))
}

async fn set_option(ctx: &mut Ctx, kind: &str, option: &str, secs: u64) -> Result<(), Fail> {
    let select = ctx.select(kind);
    ctx.client
        .command_ok(
            "select",
            &select,
            "select_option",
            json!({ "option": option }),
        )
        .await?;
    ctx.client
        .wait_text(&select, "current_option", secs, option)
        .await
}

/// Join the result of a check with the result of the step that sets the receiver or the driver
/// back. The error of the check comes first. A failed set back is always a failure, also after a
/// skip.
fn first_error<T>(body: Result<T, Fail>, undo: Result<(), Fail>) -> Result<T, Fail> {
    match (body, undo) {
        (body, Ok(())) => body,
        (Ok(_), Err(undo)) => Err(Fail::new(format!("not set back: {undo}"))),
        (Err(body), Err(undo)) => Err(Fail::new(format!("{body}; not set back: {undo}"))),
    }
}

/// The highest volume that a set back or an unmute may leave: not above the volume before the
/// change and not above [`MAX_VOLUME`].
fn unmute_limit(before: Option<f64>) -> f64 {
    before.map_or(MAX_VOLUME, |b| b.min(MAX_VOLUME))
}

/// The telnet command that sets the volume of the main zone to `target`, on the scale of the
/// Remote: `MV35` for 35, `MV355` for 35.5. `None` for a value that is not a whole or a half
/// number, or that is outside 0 to [`MAX_VOLUME`].
fn mv_command(target: f64) -> Option<String> {
    if !(0.0..=MAX_VOLUME).contains(&target) || (target * 2.0).fract() != 0.0 {
        return None;
    }
    let volume = Volume::from_db_above_min_rounded(target as f32)?;
    let mut line = String::new();
    Command::SetVolume(volume)
        .write_line(Brand::Denon, Zone::Main, &mut line)
        .ok()?;
    line.truncate(line.trim_end_matches('\r').len());
    Some(line)
}

/// How a volume is sent.
#[derive(Debug, PartialEq)]
enum VolumePlan {
    /// A volume command of the media player.
    Volume(f64),
    /// A telnet command through the remote entity. If the answer is an error (code 400, 404, 500
    /// or 501) or no answer comes, `fallback`, the next lower whole number, goes as a volume
    /// command of the media player. A command that was not done and that can be sent again is
    /// answered OK: `fallback` is not sent, and the caller sees it in the wait that follows.
    Raw { command: String, fallback: f64 },
}

/// How to send the volume `target`. A whole number goes as a volume command. A half number goes
/// as a telnet command. Another number goes as the next lower whole number. Fails for a volume
/// that is above [`MAX_VOLUME`], below 0 or not a number.
fn volume_plan(target: f64) -> Result<VolumePlan, Fail> {
    ensure!(
        (0.0..=MAX_VOLUME).contains(&target),
        "volume {target} is not in 0 to {MAX_VOLUME}, not sent"
    );
    if target.fract() == 0.0 {
        return Ok(VolumePlan::Volume(target));
    }
    Ok(match mv_command(target) {
        Some(command) => VolumePlan::Raw {
            command,
            fallback: target.floor(),
        },
        None => VolumePlan::Volume(target.floor()),
    })
}

/// Set the volume by the plan of [`volume_plan`]. Returns the volume that was sent.
async fn set_volume(ctx: &mut Ctx, target: f64) -> Result<f64, Fail> {
    let mp = ctx.mp();
    let sent = match volume_plan(target)? {
        VolumePlan::Volume(v) => v,
        VolumePlan::Raw { command, fallback } => {
            let remote = ctx.remote();
            let answer = ctx
                .client
                .command("remote", &remote, "send_cmd", json!({ "command": command }))
                .await;
            if answer.is_ok_and(|(response, _)| response["code"] == 200) {
                return Ok(target);
            }
            fallback
        }
    };
    ctx.client
        .command_ok("media_player", &mp, "volume", json!({ "volume": sent }))
        .await?;
    Ok(sent)
}

/// The volume to send when the receiver has `fresh` and the limit is `limit`: the limit if the
/// volume is above it, else nothing.
fn volume_to_send(fresh: f64, limit: f64) -> Option<f64> {
    (fresh > limit).then_some(limit)
}

/// The volume `v` is above `baseline`, the volume at the start, or above [`MAX_VOLUME`].
fn above_baseline(v: f64, baseline: Option<f64>) -> bool {
    v > unmute_limit(baseline)
}

/// Join two results, for example of set back steps. All errors are kept, the first one first.
fn join_errors(a: Result<(), Fail>, b: Result<(), Fail>) -> Result<(), Fail> {
    match (a, b) {
        (Ok(()), b) => b,
        (a, Ok(())) => a,
        (Err(a), Err(b)) => Err(Fail::new(format!("{a}; {b}"))),
    }
}

/// Lower the volume to [`unmute_limit`] if the receiver has a higher one. Only the volume of the
/// receiver (second connection) decides if a volume is sent: the driver can show an old, higher
/// volume, and the limit can be above the real volume. Without that connection nothing is sent,
/// and a driver volume above the limit is an error. If the receiver is above the limit after the
/// lowering, it is lowered once more and this is an error. Returns the volume that was sent, `None`
/// if nothing was sent.
async fn lower_volume(ctx: &mut Ctx, before: Option<f64>) -> Result<Option<f64>, Fail> {
    let mp = ctx.mp();
    let limit = unmute_limit(before);
    let Some(now) = receiver_volume(ctx).await? else {
        let shown = driver_volume(ctx)
            .await?
            .ok_or_else(|| Fail::new("no volume"))?;
        ensure!(
            shown <= limit,
            "volume {shown} above {limit}, not lowered: no second connection"
        );
        return Ok(None);
    };
    let Some(limit) = volume_to_send(now, limit) else {
        return Ok(None);
    };
    let sent = set_volume(ctx, limit).await?;
    ctx.client
        .wait_attr(&mp, "volume", 6, |v| v.as_f64().is_some_and(|x| x <= limit))
        .await
        .map_err(|e| Fail::new(format!("volume not lowered to {limit}: {e}")))?;
    let after = receiver_volume(ctx).await?.unwrap_or(limit);
    if after <= limit {
        return Ok(Some(sent));
    }
    // The volume can go up again during the wait, which is not watched: lower it once more at once.
    // This is still an error.
    let again = async {
        set_volume(ctx, limit).await?;
        let waited = ctx
            .client
            .wait_attr(&mp, "volume", 2, |v| v.as_f64().is_some_and(|x| x <= limit))
            .await;
        let again = receiver_volume(ctx).await?.unwrap_or(limit);
        let waited = waited.err().map_or_else(String::new, |e| format!(" ({e})"));
        Ok::<_, Fail>(format!("volume {again}{waited}"))
    }
    .await
    .unwrap_or_else(|e| format!("failed: {e}"));
    Err(Fail::new(format!(
        "volume {after} after lowering to {limit}, lowered once more: {again}"
    )))
}

/// Unmute, but first lower the volume with [`lower_volume`]. Unmutes only if the higher of the
/// receiver and the driver volume is at or below the limit. Each set back of the mute state goes
/// through here, also the one of `restore_power`. Error, and nothing is sent, after a stop of the
/// mute guard, see [`guard::unmute_gate`]: the owner unmutes by hand.
async fn unmute_safely(ctx: &mut Ctx, before: Option<f64>) -> Result<(), Fail> {
    guard::unmute_gate()?;
    let mp = ctx.mp();
    let limit = unmute_limit(before);
    lower_volume(ctx, before)
        .await
        .map_err(|e| Fail::new(format!("{e}, not unmuted")))?;
    let now = highest_volume(ctx)
        .await
        .map_err(|e| Fail::new(format!("{e}, not unmuted")))?;
    ensure!(now <= limit, "volume {now} above {limit}, not unmuted");
    ctx.client
        .command_ok("media_player", &mp, "unmute", json!({}))
        .await?;
    ctx.client
        .wait_attr(&mp, "muted", 6, |v| *v == json!(false))
        .await?;
    Ok(())
}

/// Set the mute state to `muted`. Without `force`, nothing is sent if the driver shows that
/// state. An unmute goes through [`unmute_safely`].
async fn set_muted(
    ctx: &mut Ctx,
    muted: bool,
    before: Option<f64>,
    force: bool,
) -> Result<(), Fail> {
    let mp = ctx.mp();
    ctx.client.listen_ms(300).await?;
    if !force && ctx.client.attr(&mp, "muted") == Some(&json!(muted)) {
        return Ok(());
    }
    if !muted {
        return unmute_safely(ctx, before).await;
    }
    ctx.client
        .command_ok("media_player", &mp, "mute", json!({}))
        .await?;
    ctx.client
        .wait_attr(&mp, "muted", 6, |v| *v == json!(true))
        .await?;
    Ok(())
}

/// Set a select back to `old`. Without `force`, nothing is sent if the select shows `old`.
/// Does nothing without a real old option.
async fn select_back(
    ctx: &mut Ctx,
    kind: &str,
    old: &str,
    secs: u64,
    force: bool,
) -> Result<(), Fail> {
    if old.is_empty() || old == EMPTY {
        return Ok(());
    }
    ctx.client.listen_ms(300).await?;
    if !force && ctx.client.text(&ctx.select(kind), "current_option") == old {
        return Ok(());
    }
    set_option(ctx, kind, old, secs)
        .await
        .map_err(|e| Fail::new(format!("{kind} back to {old}: {e}")))
}

// ---------------------------------------------------------------- setup

pub async fn metadata(ctx: &mut Ctx) -> Check {
    let version = ctx
        .client
        .request_ok("get_driver_version", Value::Null)
        .await?;
    let metadata = ctx
        .client
        .request_ok("get_driver_metadata", Value::Null)
        .await?;
    ensure!(
        metadata["driver_id"] == "denonavr_rs",
        "driver_id is {}",
        metadata["driver_id"]
    );
    ensure!(
        metadata["setup_data_schema"].is_object(),
        "no setup_data_schema"
    );
    Ok(format!("driver {}", version["version"]["driver"]))
}

// The ids of the fields of the setup flow of `ucr-integration` (`field_ids` in
// `src/setup/devices/mod.rs` of the library).

/// The checkbox of the intro page for the advanced setup.
const EXPERT_FIELD: &str = "uc.expert";
/// The action of the menu of a later setup.
const MENU_FIELD: &str = "uc.action";
/// The configured receiver for the action of the menu.
const DEVICE_FIELD: &str = "uc.device";
/// The choice of the advanced page: `search`, `address` or `restore`.
const MODE_FIELD: &str = "uc.mode";
/// The address on the address page.
const ADDRESS_FIELD: &str = "uc.address";
/// The text of the backup and of the restore page.
const BACKUP_FIELD: &str = "uc.config";

/// The menu action of the driver that configures a receiver (`CONFIGURE_DEVICE` in
/// `src/setup/mod.rs`).
const CONFIGURE_ACTION: &str = "configure_device";

/// Ask the driver to start a setup flow, with the advanced setup ticked on the intro page: a first
/// setup can enter the address, the configure page has the address, and the menu has the backup
/// and the restore. Setup events that were not read are dropped first, so the next page is a page
/// of this flow.
async fn request_setup(ctx: &mut Ctx, reconfigure: bool) -> Result<(), Fail> {
    ctx.client.clear_setup();
    ctx.client
        .request_ok(
            "setup_driver",
            json!({ "reconfigure": reconfigure, "setup_data": { EXPERT_FIELD: "true" } }),
        )
        .await
        .map(drop)
}

/// Start a setup flow with [`request_setup`] and wait for its first page.
async fn start_setup(ctx: &mut Ctx, reconfigure: bool) -> Result<Value, Fail> {
    request_setup(ctx, reconfigure).await?;
    ctx.client.next_page(10).await
}

/// Longest wait for a page after the receiver was chosen: the driver asks the receiver first.
const ASK_PAGE_SECS: u64 = 30;

/// Start a setup flow of the configured driver and choose `action` in the menu. If the flow asks
/// for the receiver, it gets the receiver of the checks. Returns the page after that.
async fn menu_action(ctx: &mut Ctx, action: &str) -> Result<Value, Fail> {
    let key = ctx.key.clone();
    let page = start_setup(ctx, true).await?;
    ensure!(
        field_ids(&page).iter().any(|f| f == MENU_FIELD),
        "menu page: {page}"
    );
    ctx.client.answer(json!({ MENU_FIELD: action })).await?;
    let page = ctx.client.next_page(ASK_PAGE_SECS).await?;
    if !field_ids(&page).iter().any(|f| f == DEVICE_FIELD) {
        return Ok(page);
    }
    ctx.client.answer(json!({ DEVICE_FIELD: key })).await?;
    ctx.client.next_page(ASK_PAGE_SECS).await
}

/// A first setup with the address of the receiver: the advanced page, the address page (a bad
/// address shows it again), then the options page of the receiver with its defaults.
pub async fn setup_first(ctx: &mut Ctx) -> Check {
    let address = ctx.opt.address.clone();
    let page = start_setup(ctx, false).await?;
    ensure!(
        field_ids(&page).iter().any(|f| f == MODE_FIELD),
        "advanced page: {page}"
    );
    ctx.client.answer(json!({ MODE_FIELD: "address" })).await?;
    let page = ctx.client.next_page(10).await?;
    ensure!(
        field_ids(&page).iter().any(|f| f == ADDRESS_FIELD),
        "address page: {page}"
    );
    // An address with a space is refused and the page comes again.
    ctx.client
        .answer(json!({ ADDRESS_FIELD: "not an address" }))
        .await?;
    let again = ctx.client.next_page(10).await?;
    ensure!(
        field_ids(&again).iter().any(|f| f == ADDRESS_FIELD),
        "no address page after a bad address: {again}"
    );
    // The one receiver at the address is chosen without a page.
    ctx.client.answer(json!({ ADDRESS_FIELD: address })).await?;
    let page = ctx.client.next_page(ASK_PAGE_SECS).await?;
    ensure!(
        field_ids(&page).contains(&"connection_mode".to_owned()),
        "options page: {page}"
    );
    let dirac = field_value(&page, "is_dirac_supported").unwrap_or_default();
    let start = ctx.driver.line_end().await;
    // A field that is not sent keeps the value of the page.
    ctx.client.answer(json!({})).await?;
    let skipped = probe_pages(ctx).await?;
    let probe = if skipped {
        saved_first_probe(&read_config(ctx).await?)
    } else {
        // A failed probe saves no probe: no wait for it.
        let log = ctx.driver.log_from(start).await;
        ensure!(
            !log.driver_has(PROBE_FAILED_LINE),
            "the probe failed, see the driver log"
        );
        let probe = first_probe(ctx).await?;
        heos_probe(ctx, probe).await?
    };
    let log = ctx.driver.log_from(start).await;
    // A new setup has no probe before.
    let probe_note = probe_note(&probe, &Value::Null, skipped, &log)?;
    if ctx.opt.http {
        // The `entities` step sets the key too; the configure page needs it now.
        let list = entity_list(ctx).await?;
        set_key(ctx, &list)?;
        let values = SetupValues {
            telnet: Some(false),
            ..SetupValues::default()
        };
        configure_with(ctx, &address, values)
            .await
            .map_err(|e| Fail::new(format!("switch to HTTP mode: {e}")))?;
        let config = read_config(ctx).await?;
        ensure!(
            config_device(ctx, &config)?["use_telnet"] == false,
            "switch to HTTP mode: config.json still has telnet"
        );
        return Ok(format!(
            "Dirac in the setup: {dirac}; {probe_note}; HTTP mode"
        ));
    }
    Ok(format!("Dirac in the setup: {dirac}; {probe_note}"))
}

/// Longest wait for the end of the setup after the receiver was chosen, and for the probe of the
/// driver in `python_config`. The probe asks each value of the receiver on telnet: about 20 s, at
/// most 300 s for all its tries.
const PROBE_WAIT_SECS: u64 = 330;

/// Answer the pages of the setup probe until the setup ends. The driver shows a page while the
/// main zone is off: the owner turns the receiver on, or the probe is skipped. Returns true if
/// it was skipped.
async fn probe_pages(ctx: &mut Ctx) -> Result<bool, Fail> {
    let mut skipped = false;
    while let Some(page) = ctx.client.next_page_or_done(PROBE_WAIT_SECS).await? {
        ensure!(
            field_ids(&page).contains(&"skip".to_owned()),
            "unexpected setup page: {page}"
        );
        let answer = ask(
            ctx,
            Ask::Action {
                done: "the main zone is on, probe again",
                skip: "skip the probe of the setup",
            },
            "The setup probe needs the main zone on. Turn the receiver on.",
        )
        .await?;
        skipped = answer != Answer::Done;
        ctx.client
            .answer(json!({ "skip": skipped.to_string() }))
            .await?;
    }
    Ok(skipped)
}

/// Part of a driver line of a setup probe that failed. The setup then saves without a new probe.
const PROBE_FAILED_LINE: &str = "probe failed, saving without it";

/// The note on the probe that a setup step saved in `config.json`. `before` is the probe in
/// `config.json` before the step, and `log` the driver log of the step. Fails if a skip changed
/// the probe. Without a skip, fails if a driver line shows that the probe failed, or if the saved
/// probe is missing or not complete. A probe without a firmware id only gets a note.
fn probe_note(probe: &Value, before: &Value, skipped: bool, log: &LogText) -> Result<String, Fail> {
    if skipped {
        ensure!(
            probe == before,
            "the probe changed after the skip: {probe}, before: {before}"
        );
        return Ok("probe skipped".into());
    }
    ensure!(
        !log.driver_has(PROBE_FAILED_LINE),
        "the probe failed, see the driver log"
    );
    ensure!(!probe.is_null(), "the setup saved no probe");
    ensure!(probe["complete"] == true, "probe not complete: {probe}");
    let firmware = &probe["firmware"];
    let id = if firmware["heos"].is_null() && firmware["description"].is_null() {
        "; note: no firmware id"
    } else {
        ""
    };
    Ok(format!(
        "probe: absent {}, unknown {}{id}",
        probe["absent"], probe["unknown"]
    ))
}

/// An entity id has only ASCII letters, digits and `-`, `_` and `.`, and is not empty.
fn valid_entity_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// The entity ids that are not valid. A missing id is shown as `?`.
fn invalid_ids(list: &[Value]) -> Vec<&str> {
    list.iter()
        .map(|e| e["entity_id"].as_str().unwrap_or("?"))
        .filter(|id| !valid_entity_id(id))
        .collect()
}

/// The ids of the entities without an English name.
fn unnamed(list: &[Value]) -> Vec<&str> {
    list.iter()
        .filter(|e| e["name"]["en"].as_str().is_none_or(str::is_empty))
        .map(|e| e["entity_id"].as_str().unwrap_or("?"))
        .collect()
}

/// Set the device key from the media player in `list`.
fn set_key(ctx: &mut Ctx, list: &[Value]) -> Result<(), Fail> {
    let mp = list
        .iter()
        .filter_map(|e| e["entity_id"].as_str())
        .find(|id| id.starts_with("media_player."))
        .ok_or_else(|| Fail::new("no media player entity"))?;
    ctx.key = mp.trim_start_matches("media_player.").to_owned();
    Ok(())
}

pub async fn entities(ctx: &mut Ctx) -> Check {
    let list = settled_entity_list(ctx).await?;
    set_key(ctx, &list)?;
    read_tuner(ctx).await?;
    let count = |ty: &str| list.iter().filter(|e| e["entity_type"] == ty).count();
    let (selects, sensors) = (count("select"), count("sensor"));
    ensure!(count("remote") == 1, "remote entities: {}", count("remote"));
    let name_of = |id: String| {
        list.iter()
            .find(|e| e["entity_id"] == id.as_str())
            .map(|e| e["name"]["en"].as_str().unwrap_or_default().to_owned())
    };
    let volume_name =
        name_of(ctx.sensor("volume_db")).ok_or_else(|| Fail::new("no volume sensor"))?;
    ensure!(
        volume_name.ends_with("Volume dB"),
        "volume sensor name: {volume_name}"
    );
    ensure!(
        name_of(ctx.select("input_source")).is_some() && name_of(ctx.select("dimmer")).is_some(),
        "input source or dimmer select is missing"
    );
    ensure!(
        sensors > 7 && selects > 6,
        "{selects} selects, {sensors} sensors"
    );
    let bad = invalid_ids(&list);
    ensure!(bad.is_empty(), "invalid entity ids: {bad:?}");
    let unnamed = unnamed(&list);
    ensure!(
        unnamed.is_empty(),
        "entities without an English name: {unnamed:?}"
    );
    Ok(format!(
        "key {}, {selects} selects, {sensors} sensors",
        ctx.key
    ))
}

/// Longest wait for [`START_ANSWERS`]: the driver time limit for the start answers is 30 s.
const START_ENDED_WAIT: Duration = Duration::from_secs(35);

/// `Some(true)` if the last [`CONNECTED_LINE`] or [`START_ANSWERS`] driver line of `log` is
/// [`START_ANSWERS`], `Some(false)` if it is [`CONNECTED_LINE`], `None` if `log` has neither.
fn start_ended(log: &LogText) -> Option<bool> {
    log.driver_lines()
        .filter_map(|l| {
            if l.message.contains(START_ANSWERS) {
                Some(true)
            } else if l.message.contains(CONNECTED_LINE) {
                Some(false)
            } else {
                None
            }
        })
        .last()
}

/// Wait until the start of the last driver connection has ended, at most [`START_ENDED_WAIT`].
/// The connection can be older than the `states` step. A second connection that starts at the
/// same time slows the start of the driver. Returns false if the start did not end.
async fn wait_start_ended(ctx: &mut Ctx) -> Result<bool, Fail> {
    let start = Instant::now();
    while ctx.driver.find_last(start_ended).await.0 != Some(true) {
        if start.elapsed() >= START_ENDED_WAIT {
            return Ok(false);
        }
        ctx.client.listen(1).await?;
    }
    Ok(true)
}

pub async fn states(ctx: &mut Ctx) -> Check {
    // The order of the Remote: subscribe first, then `connect`.
    let count = subscribe_all(ctx).await?;
    ctx.client.send_event("connect").await?;
    let state = wait_available(ctx, 20).await?;
    // Set before the wait: if the power stays unknown, the end must not switch the receiver off.
    ctx.was_on = on_at_start(&state);
    let state = wait_power(ctx).await?;
    ctx.was_on = on_at_start(&state);
    ctx.client.listen(2).await?;
    let mp = ctx.mp();
    // The driver values first: `restore_power` needs them if a later part of this step fails.
    ctx.start = Some(crate::Start {
        muted: ctx.client.attr(&mp, "muted").and_then(Value::as_bool),
        volume: current_volume(ctx),
    });
    read_tuner(ctx).await?;
    let ended = wait_start_ended(ctx).await?;
    let address = ctx.opt.address.clone();
    let connect = async {
        if ctx.opt.no_oracle {
            Err(Fail::new("not wanted"))
        } else {
            Oracle::connect(&address).await
        }
    };
    let oracle = match connect.await {
        Ok(oracle) => {
            // The receiver tells its power: a wrong driver state must not change what the end
            // steps do.
            let power = oracle.with_state(|state| state.zone(Zone::Main).power);
            ctx.was_on = start_on(&state, power);
            ctx.oracle = Some(oracle);
            // The second telnet connection must not push the driver out.
            ctx.client.listen(3).await?;
            // Read the start volume again, with the volume of the receiver.
            if ctx.was_on
                && let Ok(volume) = baseline_volume(ctx).await
                && let Some(start) = &mut ctx.start
            {
                start.volume = volume;
            }
            // A mute state that the receiver and the driver do not agree on is not known.
            let receiver_muted = ctx
                .oracle
                .as_ref()
                .and_then(|oracle| oracle.state().zone(Zone::Main).muted);
            if let Some(start) = &mut ctx.start
                && start.muted != receiver_muted
            {
                start.muted = None;
            }
            let after = ctx.client.text(&mp, "state");
            ensure!(
                after != "UNAVAILABLE",
                "the driver lost the receiver when a second telnet connection started"
            );
            // The driver can show a power change a moment later.
            if let Some(power) = power {
                let on = power == Power::On;
                let agreed = ctx
                    .client
                    .wait_attr(&mp, "state", POWER_AGREE_SECS, |v| {
                        v.as_str().is_some_and(|s| is_on(s) == on)
                    })
                    .await;
                if let Err(e) = agreed {
                    let shown = ctx.client.text(&mp, "state");
                    return Err(power_mismatch(&shown, Some(power)).map_or(e, Fail::new));
                }
            }
            "values are compared with a second connection".to_owned()
        }
        Err(e) => format!("NO second connection ({e}): values are not compared with the receiver"),
    };
    let unknown: Vec<&str> = [
        "tone_control",
        "dynamic_eq",
        "trigger_1",
        "bluetooth_transmitter",
    ]
    .into_iter()
    .filter(|k| ctx.client.text(&format!("switch.{k}.{}", ctx.key), "state") == "UNKNOWN")
    .collect();
    let start_note = if ended {
        "driver start ended".to_owned()
    } else {
        format!(
            "NO end of the driver start in {} s",
            START_ENDED_WAIT.as_secs()
        )
    };
    Ok(format!(
        "{count} entities, state {state}, volume {}, source {}, {start_note}, {oracle}, switches without a value: {unknown:?}",
        ctx.client.text(&mp, "volume"),
        ctx.client.text(&mp, "source")
    ))
}

pub async fn values(ctx: &mut Ctx) -> Check {
    ensure_on(ctx).await?;
    let mp = ctx.mp();
    let c = &ctx.client;
    let source = c.text(&mp, "source");
    ensure!(!source.is_empty(), "no source");
    ensure!(
        strings(c.attr(&mp, "source_list").unwrap_or(&Value::Null)).contains(&source),
        "source {source} is not in the source list"
    );
    ensure!(
        c.text(&ctx.sensor("input_source"), "value") == source,
        "input source sensor: {}",
        c.text(&ctx.sensor("input_source"), "value")
    );
    ensure!(
        c.text(&ctx.select("input_source"), "current_option") == source,
        "input source select: {}",
        c.text(&ctx.select("input_source"), "current_option")
    );
    let vol = current_volume(ctx).ok_or_else(|| Fail::new("no volume"))?;
    let sensor = ctx
        .client
        .attr(&ctx.sensor("volume_absolute"), "value")
        .and_then(Value::as_f64);
    // The sensor keeps a half step, the player does not.
    ensure!(
        sensor.map(player_volume_of) == Some(vol),
        "absolute volume sensor {sensor:?}, player {vol}"
    );
    let muted = ctx.client.attr(&mp, "muted") == Some(&json!(true));
    let mute = ctx.client.text(&ctx.sensor("mute"), "value");
    ensure!(
        mute == if muted { "on" } else { "off" },
        "mute sensor {mute}, player muted {muted}"
    );
    verify_fresh(ctx).await?;
    let empty: Vec<String> = SENSORS
        .iter()
        .filter(|k| ctx.client.text(&ctx.sensor(k), "value") == EMPTY)
        .map(|k| (*k).to_owned())
        .collect();
    Ok(format!(
        "volume {vol}, source {source}, sensors without a value: {empty:?}"
    ))
}

pub async fn remote_ui(ctx: &mut Ctx) -> Check {
    let list = entity_list(ctx).await?;
    let id = ctx.remote();
    let remote = list
        .iter()
        .find(|e| e["entity_id"] == id.as_str())
        .ok_or_else(|| Fail::new("no remote entity"))?;
    let options = &remote["options"];
    let simple = options["simple_commands"].as_array().map_or(0, Vec::len);
    let pages = options["user_interface"]["pages"]
        .as_array()
        .map_or(0, Vec::len);
    // A page is left out when the driver offers none of its buttons. A button of a command that is
    // not in the table of simple commands always stays.
    let config = read_config(ctx).await?;
    let device = config_device(ctx, &config)?;
    let slots = serde_json::from_value::<Option<denon_marantz::Info>>(device["info"].clone())
        .ok()
        .flatten()
        .map(|info| quick_selects(&info, device));
    let offered: BTreeSet<&str> = options["simple_commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let table: BTreeSet<&str> = COMMANDS
        .lines()
        .filter_map(|l| l.split('\t').next())
        .collect();
    let ui: Value =
        serde_json::from_str(UI_PAGES).map_err(|e| Fail::new(format!("remote_ui.json: {e}")))?;
    let brand = if device["is_denon"] == false {
        "marantz"
    } else {
        "denon"
    };
    let expected = ui[brand]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|page| {
            page["items"].as_array().into_iter().flatten().any(|item| {
                item["command"]["cmd_id"]
                    .as_str()
                    .is_none_or(|c| !table.contains(c) || offered.contains(c))
            })
        })
        .count();
    let quick = options["user_interface"]["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|p| p["items"].as_array().into_iter().flatten())
        .filter_map(|i| i["command"]["cmd_id"].as_str())
        .filter(|c| c.starts_with("QUICK_SELECT_") || c.starts_with("SMART_SELECT_"))
        .count();
    ensure!(simple > 300, "{simple} simple commands");
    ensure!(pages == expected, "{pages} UI pages, expected {expected}");
    // The page count follows the offered commands. These rules are checked on their own.
    let has = |prefix: &str| offered.iter().any(|c| c.starts_with(prefix));
    ensure!(
        has_tuner(device) || !has("TUNER_"),
        "tuner commands without a tuner"
    );
    ensure!(
        device["is_dirac_supported"] == true || !has("DIRAC_"),
        "Dirac commands without Dirac"
    );
    let picture = ctx.oracle.as_ref().map(|oracle| {
        let features = oracle.avr().info().features;
        features.is_none_or(|f| f.has(denon_marantz::DeviceFeature::PictureMode))
    });
    ensure!(
        picture != Some(false) || !has("PICTURE_MODE_"),
        "picture mode commands, but the receiver does not list picture mode"
    );
    ensure!(
        slots.is_none_or(|n| usize::from(n) == quick),
        "{quick} quick select buttons, the receiver has {slots:?}"
    );
    ensure!(options["button_mapping"].is_array(), "no button mapping");
    let features = strings(&remote["features"]);
    ensure!(
        features.contains(&"send_cmd".to_owned()),
        "features: {features:?}"
    );
    Ok(format!(
        "{simple} simple commands, {pages} pages, {quick} quick select buttons"
    ))
}

// ---------------------------------------------------------------- wake and sleep

/// Part of a driver line for a full connect.
const CONNECTED_LINE: &str = "] connected in ";

pub async fn standby(ctx: &mut Ctx) -> Check {
    ensure_on(ctx).await?;
    let mp = ctx.mp();
    ctx.client.send_event("enter_standby").await?;
    let asleep = async {
        ctx.client.listen(3).await?;
        let state = ctx.client.text(&mp, "state");
        ensure!(state != "UNAVAILABLE", "state in standby: {state}");
        Ok(())
    }
    .await;
    if let Err(e) = asleep {
        return first_error(Err(e), wake_again(ctx).await);
    }
    let mark = ctx.driver.log_size().await;
    let count = ctx.client.change_count();
    ctx.client.send_event("exit_standby").await?;
    let start = Instant::now();
    while !ctx.driver.log_from(mark).await.driver_has(CONNECTED_LINE) {
        ensure!(
            start.elapsed() < Duration::from_secs(8),
            "no new connection after exit_standby"
        );
        ctx.client.listen(1).await?;
    }
    let took = start.elapsed().as_millis();
    ctx.client.refresh_states().await?;
    let state = wait_available(ctx, 5).await?;
    ctx.client.listen(3).await?;
    verify_fresh(ctx).await?;
    // The start of the driver takes some seconds. Until its end, no value may go to unknown.
    let synced = Instant::now();
    while !ctx.driver.log_from(mark).await.driver_has(START_ANSWERS) {
        if synced.elapsed() > Duration::from_secs(30) {
            break;
        }
        ctx.client.listen(1).await?;
    }
    ctx.client.listen(1).await?;
    // A value of [`NOT_REPORTED`] can be known from an event before the standby. The new
    // connection cannot read it, so it goes to unknown at the end of the start.
    let (not_reported, unknown): (Vec<String>, Vec<String>) = unknown_changes(&ctx.client, count)
        .into_iter()
        .partition(|change| NOT_REPORTED.iter().any(|kind| change.starts_with(kind)));
    let first = first_values_note(&ctx.driver.log_from(mark).await);
    ensure!(
        unknown.is_empty(),
        "unknown values after the wake-up: {}; {first}",
        unknown.join(", ")
    );
    let note = if not_reported.is_empty() {
        String::new()
    } else {
        format!(
            ", values that the receiver does not report went to unknown: {}",
            not_reported.join(", ")
        )
    };
    Ok(format!(
        "connected {took} ms after exit_standby, state {state}, {first}, no unknown values sent{note}"
    ))
}

/// The unknown values in the `entity_change` events after the first `from` watched values, see
/// [`Client::change_count`]: an empty sensor or select value, a number without a value, an
/// unknown state, an empty sound mode or source and a volume or mute state without a value.
fn unknown_changes(client: &Client, from: usize) -> Vec<String> {
    client
        .changes_from(from)
        .filter(|(_, name, value)| match *name {
            "value" => *value == "--" || *value == "null",
            "current_option" => *value == "--",
            "state" => *value == "UNKNOWN",
            "sound_mode" | "source" => value.is_empty(),
            "volume" | "muted" => *value == "null",
            _ => false,
        })
        .map(|(id, name, value)| format!("{id} {name} {value:?}"))
        .collect()
}

/// Part of the driver line for the first send of a connection. The time in ms follows.
const FIRST_VALUES: &str = "] first values sent ";

/// Part of the driver line for a first send that the time limit of the wait for HEOS started.
const FIRST_LIMIT: &str = "] the first values are sent before HEOS is ready";

/// Part of the driver line for the end of the start. The time in ms follows.
const START_ANSWERS: &str = "] the start has ended ";

/// The time in ms after `part` in the last driver line of `log` with it.
fn ms_after<'a>(log: &'a LogText, part: &str) -> Option<&'a str> {
    log.driver_lines()
        .filter_map(|l| l.message.rsplit_once(part))
        .last()
        .and_then(|(_, rest)| rest.split_once(" ms"))
        .map(|(ms, _)| ms)
}

/// What the driver lines of `log` say about the first send of the last connection.
fn first_values_note(log: &LogText) -> String {
    let first = match ms_after(log, FIRST_VALUES) {
        Some(ms) if log.driver_has(FIRST_LIMIT) => {
            format!("first values {ms} ms after the connect, before HEOS was ready")
        }
        Some(ms) => format!("first values {ms} ms after the connect"),
        None => "no line for the first values".to_owned(),
    };
    match ms_after(log, START_ANSWERS) {
        Some(ms) => format!("{first}, answers of the start after {ms} ms"),
        None => format!("{first}, the answers of the start are not in"),
    }
}

/// The media title of the media player `mp`. Without a media title, the driver shows the name of
/// the source as the title: then this is empty.
fn media_title(c: &Client, mp: &str) -> String {
    let title = c.text(mp, "media_title");
    if title == c.text(mp, "source") {
        String::new()
    } else {
        title
    }
}

/// The Remote goes to standby and wakes up while HEOS plays `title` on a network source. The
/// media player must get no empty title, artist, album or image, no title equal to the source
/// (see [`media_title`]) and no other state than `PLAYING` after the wake-up, and no position or
/// length 0 of the same item (see [`zero_after_wake`]). Before the standby it waits up to 30 s
/// for a position above [`WAKE_ZERO_MIN_POSITION`]; after the wake-up it listens until the
/// start has ended. A title that is not `title` is only a note: the item can end. Returns the
/// note of [`first_values_note`] and the values that came.
async fn heos_wake(ctx: &mut Ctx, mp: &str, title: &str) -> Check {
    let above = |v: &Value| v.as_f64().is_some_and(|p| p > WAKE_ZERO_MIN_POSITION);
    let position_note = match ctx.client.wait_attr(mp, "media_position", 30, above).await {
        Ok(_) => "position known before the standby",
        Err(_) => "no position before the standby, position 0 not checked",
    };
    // The receiver needs about a second to play again after a pause, and the count of the Remote
    // runs in that time. Wait for the next position of the receiver, at most 10 s, so that the
    // count starts from a value of the receiver.
    ctx.client.listen(2).await?;
    let stamp = ctx.client.text(mp, "media_position_updated_at");
    let newer = |v: &Value| v.as_str().is_some_and(|t| t != stamp);
    let _ = ctx
        .client
        .wait_attr(mp, "media_position_updated_at", 10, newer)
        .await;
    let number = |ctx: &Ctx, name| ctx.client.attr(mp, name).and_then(Value::as_f64);
    let position = number(ctx, "media_position");
    let duration = number(ctx, "media_duration");
    let counted_from = position.zip(time_of(&ctx.client.text(mp, "media_position_updated_at")));
    let source = ctx.client.text(mp, "source");
    let from = ctx.driver.line_end().await;
    ctx.client.send_event("enter_standby").await?;
    let asleep = wait_status(ctx, from, "Disconnected", Duration::from_secs(5)).await;
    let mark = match asleep {
        Ok(mark) => mark,
        Err(e) => return first_error(Err(e), wake_again(ctx).await),
    };
    let count = ctx.client.change_count();
    ctx.client.send_event("exit_standby").await?;
    wait_status(ctx, mark, "Connected", Duration::from_secs(8)).await?;
    // The Remote asks for the states at a wake-up.
    ctx.client.refresh_states().await?;
    let answer = (
        number(ctx, "media_position"),
        ctx.client.text(mp, "media_position_updated_at"),
    );
    let woke = Instant::now();
    while !ctx.driver.log_from(mark).await.driver_has(START_ANSWERS)
        && woke.elapsed() < START_ENDED_WAIT
    {
        ctx.client.listen(1).await?;
    }
    ctx.client.listen(3).await?;
    let of_player: Vec<(&str, &str)> = ctx
        .client
        .changes_from(count)
        .filter(|(id, name, _)| *id == mp && (*name == "state" || name.starts_with("media_")))
        .map(|(_, name, value)| (name, value))
        .collect();
    let changes: Vec<String> = of_player
        .iter()
        .map(|(name, value)| format!("{name} {value:?}"))
        .collect();
    let bad = of_player.iter().any(|(name, value)| match *name {
        "state" => *value != "PLAYING",
        "media_position" | "media_duration" => false,
        "media_title" => value.is_empty() || *value == source,
        _ => value.is_empty(),
    });
    let first = first_values_note(&ctx.driver.log_from(mark).await);
    ensure!(
        !bad,
        "after a wake-up while HEOS played {title:?}: {}; {first}",
        changes.join(", ")
    );
    let answer_position = answer.0.map(|p| p.to_string());
    let mut counts = Vec::with_capacity(of_player.len() + 2);
    if let Some(p) = &answer_position {
        counts.push(("media_position", p.as_str()));
        counts.push(("media_position_updated_at", answer.1.as_str()));
    }
    counts.extend_from_slice(&of_player);
    let positions = position_steps(counted_from, &counts, title, duration);
    if let Some(back) = positions.iter().find(|p| p.back > WAKE_BACK_LIMIT) {
        return Err(Fail::new(format!(
            "after a wake-up while HEOS played {title:?}: position {} s at {}, {:.1} s behind the count of the Remote; positions: [{}]; {first}",
            back.position,
            back.time,
            back.back,
            steps_text(&positions)
        )));
    }
    // An item that reached its end while the check listened starts again from 0.
    let ended = counted_from.zip(duration).is_some_and(|((p, at), d)| {
        d > 0.0
            && p + jiff::Timestamp::now().duration_since(at).as_secs_f64() >= d - WAKE_BACK_LIMIT
    });
    let position = if ended { None } else { position };
    if let Some(zero) = zero_after_wake(&of_player, title, position, duration) {
        return Err(Fail::new(format!(
            "after a wake-up while HEOS played {title:?}: {zero}; {first}"
        )));
    }
    Ok(format!(
        "wake-up while HEOS played: {position_note}, {first}, positions: [{}], item and state values sent: [{}]",
        steps_text(&positions),
        changes.join(", ")
    ))
}

/// Most seconds that a position after the wake-up may be behind the count of the Remote.
const WAKE_BACK_LIMIT: f64 = 1.5;

/// A position with a new time after the wake-up: `back` is how many seconds it is behind the
/// position that the Remote counted to at `time`.
struct PositionStep {
    position: f64,
    time: String,
    back: f64,
}

/// The time of a `media_position_updated_at` value.
fn time_of(text: &str) -> Option<jiff::Timestamp> {
    text.parse().ok()
}

/// Each new time in `changes` (attribute name and value, in the order they came), with the
/// position that the Remote counts from after it. `start` is the position and its time before
/// the standby. The Remote counts on from the last position while the state is `PLAYING`. A title
/// that is not empty and not `title` ends the list: a new item starts again. A time at which the
/// count is within [`WAKE_BACK_LIMIT`] of `duration` or past it ends the list too: the item has
/// ended, and it or the next one starts from 0.
fn position_steps(
    start: Option<(f64, jiff::Timestamp)>,
    changes: &[(&str, &str)],
    title: &str,
    duration: Option<f64>,
) -> Vec<PositionStep> {
    let mut steps = Vec::new();
    let Some((mut position, mut at)) = start else {
        return steps;
    };
    let mut playing = true;
    let mut pending = None;
    for (name, value) in changes {
        match *name {
            "media_title" if !value.is_empty() && *value != title => break,
            "state" => playing = *value == "PLAYING",
            "media_position" => pending = value.parse::<f64>().ok(),
            "media_position_updated_at" => {
                let Some(time) = time_of(value) else { continue };
                let counted = if playing {
                    position + time.duration_since(at).as_secs_f64()
                } else {
                    position
                };
                if duration.is_some_and(|d| d > 0.0 && counted >= d - WAKE_BACK_LIMIT) {
                    break;
                }
                let new = pending.take().unwrap_or(counted);
                steps.push(PositionStep {
                    position: new,
                    time: (*value).to_owned(),
                    back: counted - new,
                });
                position = new;
                at = time;
            }
            _ => {}
        }
    }
    steps
}

/// The positions of `steps` for a note: position, time of day and seconds behind the count.
fn steps_text(steps: &[PositionStep]) -> String {
    steps
        .iter()
        .map(|s| {
            format!(
                "{} s at {} ({:+.1} s)",
                s.position,
                s.time.get(11..23).unwrap_or(&s.time),
                -s.back
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A position above this many seconds before the standby must not become 0 after the wake-up.
const WAKE_ZERO_MIN_POSITION: f64 = 5.0;

/// The first `media_position` or `media_duration` 0 in `changes` of the media player after a
/// wake-up while the item `title` plays. A position 0 counts only if `position` before the
/// standby was above [`WAKE_ZERO_MIN_POSITION`], a length 0 only if `duration` was not 0. After
/// a new title that is not empty, the item has changed and nothing counts.
fn zero_after_wake(
    changes: &[(&str, &str)],
    title: &str,
    position: Option<f64>,
    duration: Option<f64>,
) -> Option<String> {
    for (name, value) in changes {
        let zero = value.parse::<f64>() == Ok(0.0);
        match *name {
            "media_title" if !value.is_empty() && *value != title => return None,
            "media_position" if zero && position.is_some_and(|p| p > WAKE_ZERO_MIN_POSITION) => {
                return Some(format!(
                    "position 0, {} s before the standby",
                    position.unwrap_or_default()
                ));
            }
            "media_duration" if zero && duration.is_some_and(|d| d != 0.0) => {
                return Some(format!(
                    "length 0, {} s before the standby",
                    duration.unwrap_or_default()
                ));
            }
            _ => {}
        }
    }
    None
}

pub async fn remote_wake(ctx: &mut Ctx) -> Check {
    let start = Instant::now();
    ctx.reconnect().await?;
    ctx.client.refresh_states().await?;
    let first = ctx.client.text(&ctx.mp(), "state");
    let took = start.elapsed().as_millis();
    ensure!(
        !first.is_empty() && first != "UNAVAILABLE",
        "first state after a new connect: {first:?}"
    );
    subscribe_all(ctx).await?;
    Ok(format!("state {first} after {took} ms"))
}

/// The waits in ms in [`quick_wake`]: from a wake-up to the next standby, and from that standby
/// to the next wake-up. A connect takes about 30 to 60 ms. A short first wait sends the standby
/// while the connect still runs. A long first wait with a short second wait sends the wake-up
/// while the old link still closes.
const QUICK_GAPS_MS: [(u64, u64); 6] =
    [(0, 0), (20, 20), (100, 0), (100, 5), (100, 20), (400, 400)];

/// The status names of the driver.
const STATUSES: [&str; 3] = ["Disconnected", "Connecting", "Connected"];

/// Part of a driver status line. The new status follows after ` -> `.
const STATUS_LINE: &str = "] status ";

/// The new status of a status line of the driver, for example `Connected`.
fn new_status<'a>(line: &LogLine<'a>) -> Option<&'a str> {
    if !line.is_driver() || !line.message.contains(STATUS_LINE) {
        return None;
    }
    let (_, status) = line.message.rsplit_once(" -> ")?;
    let status = status.trim();
    STATUSES.contains(&status).then_some(status)
}

/// The status of the last status line of the driver.
fn last_status(log: &LogText) -> Option<&str> {
    log.entries().filter_map(|l| new_status(&l)).last()
}

/// The number of status lines of the driver that change to `status`.
fn status_count(log: &LogText, status: &str) -> usize {
    log.entries()
        .filter(|l| new_status(l) == Some(status))
        .count()
}

/// Parts of driver lines for a failed connect of a receiver.
const FAILED_LINES: [&str; 2] = ["] connect failed: ", "] not found on the network"];

/// Part of a driver line for a connect that a disconnect stopped.
const CANCEL_LINE: &str = "] connect canceled";

/// The number of failed receiver connects in the driver lines.
fn failed_connects(log: &LogText) -> usize {
    log.driver_lines()
        .filter(|l| FAILED_LINES.iter().any(|p| l.message.contains(p)))
        .count()
}

/// The number of canceled receiver connects in the driver lines.
fn canceled_connects(log: &LogText) -> usize {
    log.driver_count(CANCEL_LINE)
}

/// The time of the last full connect in the driver lines, in ms.
fn connect_ms(log: &LogText) -> Option<u64> {
    let line = log
        .driver_lines()
        .filter(|l| l.message.contains(CONNECTED_LINE))
        .last()?;
    let (_, rest) = line.message.rsplit_once(CONNECTED_LINE)?;
    rest.split_once(" ms")?.0.parse().ok()
}

/// Part of a driver line for a telnet link that did not open at the connect. The driver tries
/// again.
const TELNET_RETRY: &str = "] telnet not open, trying again";

/// The `msg` of the wake-up event.
const WAKE_EVENT: &str = "exit_standby";

/// The mark of the first traced message of the wake-up event in `log` at or after `wake`, see
/// [`LogLine::is_traced_in`]. `wake`, the mark taken just before the event was sent, if there is
/// none. Lines of the standby that come after `wake` but before the event do not count as lines
/// after the wake-up.
fn wake_start(log: &LogText, wake: LogMark) -> LogMark {
    log.entries()
        .find(|l| l.mark() >= wake && l.is_traced_in(WAKE_EVENT))
        .map_or(wake, |l| l.mark())
}

/// Checks the log from the last wake-up event of [`quick_wake`] on, see [`wake_start`]: no failed
/// connect since the step started, then exactly one connect, no drop and no driver line at level
/// WARN or ERROR. The telnet link must not be lost and must be open again after a telnet retry.
/// With `telnet`, it must open. Returns the number of telnet retry lines after the last wake-up.
/// The driver logs at most one for each connect.
fn after_wake(tail: &LogText, failed: usize, telnet: bool) -> Result<usize, String> {
    if failed > 0 {
        return Err(format!("connects failed: {failed}"));
    }
    let connects = status_count(tail, "Connected");
    let drops = status_count(tail, "Disconnected");
    if connects != 1 || drops != 0 {
        return Err(format!(
            "after the last exit_standby: {connects} connects, {drops} drops"
        ));
    }
    let problems: Vec<&str> = tail
        .driver_lines()
        .filter(LogLine::is_problem)
        .map(|l| l.line)
        .collect();
    if !problems.is_empty() {
        return Err(format!(
            "driver lines at WARN or ERROR after the last exit_standby: {}",
            problems.join(" | ")
        ));
    }
    if tail.entries().any(|l| is_loss(&l)) {
        return Err("telnet link lost after the last exit_standby".to_owned());
    }
    let retry = tail
        .driver_lines()
        .filter(|l| l.message.contains(TELNET_RETRY))
        .last();
    if let Some(retry) = retry
        && !tail
            .entries()
            .any(|l| l.mark() >= retry.mark() && is_telnet_connect(&l))
    {
        return Err("telnet not open after the last exit_standby".to_owned());
    }
    if telnet && !tail.entries().any(|l| is_telnet_connect(&l)) {
        return Err("telnet not connected after the last exit_standby".to_owned());
    }
    Ok(tail.driver_count(TELNET_RETRY))
}

/// The first new status of the driver in the lines of `log` from the mark `from` up to the mark
/// `event`, the traced line of the wake-up event (see [`wake_start`]). In standby the driver must
/// stay disconnected until this line.
fn standby_status(log: &LogText, from: LogMark, event: LogMark) -> Option<&str> {
    log.entries()
        .skip_while(|l| l.mark() < from)
        .take_while(|l| l.mark() < event)
        .find_map(|l| new_status(&l))
}

/// Wait up to `limit` until the last status line of the driver log after `from` shows `status`.
/// Status lines before `from` do not count. Returns the mark after the whole lines in which it
/// was seen.
async fn wait_status(
    ctx: &mut Ctx,
    from: LogMark,
    status: &str,
    limit: Duration,
) -> Result<LogMark, Fail> {
    debug_assert!(STATUSES.contains(&status), "{status}");
    let start = Instant::now();
    loop {
        let (log, end) = ctx.driver.log_lines(from).await;
        let last = last_status(&log);
        if last == Some(status) {
            return Ok(end);
        }
        ensure!(
            start.elapsed() < limit,
            "status {}, not {status}, after {} s",
            last.unwrap_or("none"),
            limit.as_secs()
        );
        ctx.client.listen_ms(200).await?;
    }
}

/// Wake the Remote up after a failed step, else the next checks run in standby. Waits until the
/// driver is connected after the wake-up, see [`woke`]. When the driver looks connected 1 s after
/// the wake-up, it checks again 2 s later. When it is not connected at either check, it waits up
/// to 7 s for `Connected`.
async fn wake_again(ctx: &mut Ctx) -> Result<(), Fail> {
    let (before, from) = ctx
        .driver
        .find_last(|log| last_status(log).map(str::to_owned))
        .await;
    ctx.client.send_event("exit_standby").await?;
    ctx.client.listen_ms(1000).await?;
    let (tail, _) = ctx.driver.log_lines(from).await;
    if woke(before.as_deref(), last_status(&tail)) {
        ctx.client.listen_ms(2000).await?;
        let (tail, _) = ctx.driver.log_lines(from).await;
        if woke(before.as_deref(), last_status(&tail)) {
            return Ok(());
        }
    }
    wait_status(ctx, from, "Connected", Duration::from_secs(7))
        .await
        .map(drop)
}

/// Whether the driver is connected after a wake-up: the last status line after it is
/// `Connected`, or there is none and the last one before it is `Connected`.
fn woke(before: Option<&str>, after: Option<&str>) -> bool {
    after.or(before) == Some("Connected")
}

/// The standby and wake-up events of [`quick_wake`], up to the last standby. `from` is the mark
/// in the driver log where the step starts. Returns the mark after the lines in which the driver
/// is disconnected.
async fn standby_burst(ctx: &mut Ctx, from: LogMark) -> Result<LogMark, Fail> {
    ctx.client.send_event("enter_standby").await?;
    wait_status(ctx, from, "Disconnected", Duration::from_secs(5)).await?;
    for (awake, asleep) in QUICK_GAPS_MS {
        ctx.client.send_event("exit_standby").await?;
        ctx.client.listen_ms(awake).await?;
        ctx.client.send_event("enter_standby").await?;
        ctx.client.listen_ms(asleep).await?;
    }
    wait_status(ctx, from, "Disconnected", Duration::from_secs(3)).await
}

/// The Remote wakes up and goes to standby again with short gaps. With the short gaps, a standby
/// can come while a connect still runs, and a wake-up while the old link still closes. After the
/// last standby the driver must disconnect from the receiver and stay disconnected until the last
/// wake-up event, see [`wake_start`]. No connect may fail during the step. From then on, the
/// driver must connect once, stay connected, log no driver line at level WARN or ERROR and show the
/// values of the receiver. If the step fails before the last wake-up, the Remote wakes up again.
/// The result shows the connect time of the driver, how many connects were canceled in the step and
/// how many telnet retry lines came after the last wake-up.
pub async fn quick_wake(ctx: &mut Ctx) -> Check {
    ensure_on(ctx).await?;
    // The end of the whole lines, so the step text does not start inside a line.
    let start = ctx.driver.line_end().await;
    ensure!(start > LogMark::START, "the driver log has no whole line");
    let config = read_config(ctx).await?;
    let telnet = config_device(ctx, &config)?["use_telnet"] != false;
    let from = match standby_burst(ctx, start).await {
        Ok(from) => from,
        Err(e) => return first_error(Err(e), wake_again(ctx).await),
    };
    // The end of the whole lines before the last wake-up. Only the lower bound for the search of
    // the driver line of the wake-up event, which bounds both windows.
    let wake = ctx.driver.line_end().await;
    if wake < from {
        let fail = Fail::new("the driver log could not be read");
        return first_error(Err(fail), wake_again(ctx).await);
    }
    ctx.client.send_event("exit_standby").await?;
    wait_status(ctx, from, "Connected", Duration::from_secs(8)).await?;
    ctx.client.listen(2).await?;
    let (step, _) = ctx.driver.log_lines(start).await;
    let failed = failed_connects(&step);
    let event = wake_start(&step, wake);
    if let Some(status) = standby_status(&step, from, event) {
        return Err(Fail::new(format!(
            "status {status} in standby before the last exit_standby"
        )));
    }
    let (tail, _) = ctx.driver.log_lines(event).await;
    let retries = after_wake(&tail, failed, telnet).map_err(Fail::new)?;
    let ms = connect_ms(&tail).map_or_else(|| "?".to_owned(), |ms| ms.to_string());
    let canceled = canceled_connects(&step);
    ctx.client.refresh_states().await?;
    let state = wait_available(ctx, 5).await?;
    verify_fresh(ctx).await?;
    Ok(format!(
        "driver connect {ms} ms, state {state}, {canceled} canceled connects, \
         {retries} telnet retry lines after the last exit_standby"
    ))
}

/// The longest wait for the driver to connect again after the network restart of the receiver.
const RESTART_LIMIT: Duration = Duration::from_secs(180);

/// Start of a library message for a lost telnet link. The library logs it in
/// `crates/denon-marantz/src/telnet.rs`.
const LIBRARY_LOSS: &str = "telnet connection lost";

/// Start of a library message for an open telnet link. The library logs it in
/// `crates/denon-marantz/src/telnet.rs`.
const LIBRARY_TELNET: &str = "telnet connected";

/// True for a library line for a lost telnet link.
fn is_loss(line: &LogLine<'_>) -> bool {
    line.is_library() && line.message.starts_with(LIBRARY_LOSS)
}

/// True for a library line for an open telnet link.
fn is_telnet_connect(line: &LogLine<'_>) -> bool {
    line.is_library() && line.message.starts_with(LIBRARY_TELNET)
}

/// True for a connect line: a full connect of the driver, or an open telnet link.
fn is_connect(line: &LogLine<'_>) -> bool {
    (line.is_driver() && line.message.contains(CONNECTED_LINE)) || is_telnet_connect(line)
}

/// The mark of the last loss line in `log`, if any.
fn last_loss(log: &LogText) -> Option<LogMark> {
    log.entries().filter(is_loss).last().map(|l| l.mark())
}

/// A connect line of `log` starts at or after the mark `from`.
fn connected_after(log: &LogText, from: LogMark) -> bool {
    log.entries().any(|l| l.mark() >= from && is_connect(&l))
}

/// Restart the network of the receiver with the `NETWORK_RESTART` command, like a receiver that
/// restarts. The driver must connect again and show the values of the receiver. The second
/// connection is opened again. Only with `--only receiver_restart`.
pub async fn receiver_restart(ctx: &mut Ctx) -> Check {
    ensure_on(ctx).await?;
    // Start at a line end, so the first line read is whole.
    let mark = ctx.driver.line_end().await;
    let remote = ctx.remote();
    ctx.client
        .command_ok(
            "remote",
            &remote,
            "send_cmd",
            json!({ "command": "NETWORK_RESTART" }),
        )
        .await?;
    let start = Instant::now();
    let mp = ctx.mp();
    // Only a connect line after the last loss line counts: the link must go down first.
    let mut from: Option<LogMark> = None;
    let mut lost = 0;
    loop {
        let (log, end) = ctx.driver.log_lines(mark).await;
        if let Some(at) = last_loss(&log) {
            from = Some(at);
        } else if from.is_none() && ctx.client.text(&mp, "state") == "UNAVAILABLE" {
            from = Some(end);
        }
        if from.is_some() && lost == 0 {
            lost = start.elapsed().as_secs().max(1);
        }
        if from.is_some_and(|at| connected_after(&log, at)) {
            break;
        }
        ensure!(
            start.elapsed() < RESTART_LIMIT,
            "{} {} s after the network restart",
            if from.is_none() {
                "the connection was not lost".to_owned()
            } else {
                format!("lost after {lost} s, no new connection")
            },
            RESTART_LIMIT.as_secs()
        );
        ctx.client.listen(1).await?;
    }
    let took = start.elapsed().as_secs();
    // The new second connection replaces the old one only when it works: the old one connects
    // again by itself, and restore_power needs one to lower the volume.
    if ctx.oracle.is_some() {
        let address = ctx.opt.address.clone();
        let mut tries = 0;
        let new = loop {
            tries += 1;
            match Oracle::connect(&address).await {
                Ok(oracle) => break oracle,
                Err(e) if tries >= 10 => {
                    return Err(Fail::new(format!(
                        "the driver connected again after {took} s, a new second connection failed: {e}. The old one is kept"
                    )));
                }
                Err(_) => sleep(Duration::from_secs(3)).await,
            }
        };
        if let Some(old) = ctx.oracle.replace(new) {
            old.close().await;
        }
    }
    wait_available(ctx, 20).await?;
    ctx.client.listen(3).await?;
    verify_fresh(ctx).await?;
    Ok(format!(
        "lost after {lost} s, connected again {took} s after the network restart"
    ))
}

// ---------------------------------------------------------------- control

pub async fn selects(ctx: &mut Ctx) -> Check {
    ensure_on(ctx).await?;
    // The receiver is slow to take a command while the driver reads the start values.
    wait_start_ended(ctx).await?;
    // The options before the change, for the set back.
    let mut changed: Vec<(&str, String)> = Vec::new();
    let result = async {
        let mut note = Vec::new();
        for kind in ["dimmer", "eco_mode"] {
            changed.push((kind, ctx.client.text(&ctx.select(kind), "current_option")));
            let start = Instant::now();
            let (old, new) = change_select(ctx, kind, 6).await?;
            let sensor = ctx.sensor(kind);
            ctx.client.wait_text(&sensor, "value", 6, &new).await?;
            note.push(format!(
                "{kind} {old} -> {new} in {} ms",
                start.elapsed().as_millis()
            ));
            set_option(ctx, kind, &old, 6).await?;
            verify_all(ctx, 6).await?;
        }
        Ok(note.join(", "))
    }
    .await;
    let mut undo = Ok(());
    for (kind, old) in &changed {
        let back = select_back(ctx, kind, old, 6, result.is_err()).await;
        undo = undo.and(back);
    }
    first_error(result, undo)
}

/// Part of the driver line when a new run ends a run of the remote entity. The command name in
/// quotes comes before it and the number of sent steps after it.
const RUN_STOPPED_LINE: &str = " stopped, steps sent: ";

/// The parameters of a run that ends a long run: a new run of more than one step ends the run
/// before it. The steps are dimmer queries, so the run changes nothing.
fn end_run() -> Value {
    json!({ "sequence": ["DIM ?", "DIM ?"] })
}

/// The number of steps in the first driver line of `log` that says that a run of `command` was
/// stopped.
fn steps_sent(log: &LogText, command: &str) -> Option<u64> {
    log.driver_lines().find_map(|l| {
        let (head, steps) = l.message.split_once(RUN_STOPPED_LINE)?;
        head.strip_suffix('"')
            .is_some_and(|head| head.ends_with(command))
            .then(|| steps.trim().parse().ok())
            .flatten()
    })
}

/// Wait up to 3 s for the driver line that says that a run of `command` was stopped, in the whole
/// lines after `from`. Returns its number of sent steps.
async fn wait_run_stopped(ctx: &mut Ctx, from: LogMark, command: &str) -> Result<u64, Fail> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (log, _) = ctx.driver.log_lines(from).await;
        if let Some(steps) = steps_sent(&log, command) {
            return Ok(steps);
        }
        ensure!(
            Instant::now() < deadline,
            "no driver line '{command}{RUN_STOPPED_LINE}' in 3 s"
        );
        ctx.client.listen_ms(100).await?;
    }
}

/// The dimmer value after `steps` toggles from `start`, where one toggle gives `first` and two
/// toggles give `second`. `None` for more steps: the value is not known.
fn after_toggles<'a>(
    steps: u64,
    start: &'a str,
    first: &'a str,
    second: &'a str,
) -> Option<&'a str> {
    match steps {
        0 => Some(start),
        1 => Some(first),
        2 => Some(second),
        _ => None,
    }
}

/// Two toggles from `start` give a clear result: `second`, the value after them, is not the start
/// value and not `first`, the value after one toggle. A dimmer with two values is back at the
/// start value after two toggles, which looks like no toggle.
fn two_toggles_clear(start: &str, first: &str, second: &str) -> bool {
    second != start && second != first
}

/// Pause in ms between the two steps of the repeat case of [`remote_commands`]. The answer must
/// come before the second step.
const REPEAT_DELAY_MS: u64 = 1000;

/// Pause in ms between the steps of the long run of [`remote_commands`] and [`standby_run`].
const STOPPED_DELAY_MS: u64 = 2000;

/// Time in ms from the answer to the start of the long run of [`remote_commands`] until the new
/// run that ends it is sent.
const STOP_AFTER_MS: u64 = 500;

/// Pause in ms between the two steps of the sequence case of [`remote_commands`].
const SEQUENCE_DELAY_MS: u64 = 300;

/// Listen for `delay_ms`, the pause between two steps of a run of [`remote_commands`], plus
/// 500 ms, then fail if the dimmer sensor does not show `second`, the value after two toggles: a
/// run that sends a third toggle sends it in this time. `case` names the run in the error.
async fn still_two_toggles(
    ctx: &mut Ctx,
    sensor: &str,
    delay_ms: u64,
    second: &str,
    case: &str,
) -> Result<(), Fail> {
    ctx.client.listen_ms(delay_ms + 500).await?;
    let shown = ctx.client.text(sensor, "value");
    ensure!(
        shown == second,
        "after {case}: the dimmer went on to {shown} from {second}, the value after two toggles"
    );
    Ok(())
}

/// Stop a long run of `command` that was sent and not seen stopped: send a
/// new run (see [`end_run`]), without a look at its result, and wait for the driver line of the
/// stop after `from`, see [`wait_run_stopped`]. An error says that the stop was not seen: the run
/// may still go on.
async fn stop_run(ctx: &mut Ctx, remote: &str, from: LogMark, command: &str) -> Result<(), Fail> {
    let _ = ctx
        .client
        .command("remote", remote, "send_cmd_sequence", end_run())
        .await;
    wait_run_stopped(ctx, from, command)
        .await
        .map(drop)
        .map_err(|e| Fail::new(format!("the run of {command} was not seen stopped: {e}")))
}

/// Commands of the remote entity, all with `DIMMER_TOGGLE`: one command, a sequence of two, a
/// repeat of two and a long run that a new run ends. One and two toggles from the start value
/// are sent first, to learn the values that they give. After each case the dimmer sensor must
/// show the value of its number of toggles, and the dimmer is set back to its start option, also
/// after a failure. If two toggles do not give a clear result (see [`two_toggles_clear`]), the
/// values after the sequence and the repeat are not checked and the note says so. Else the value
/// must also stay after the sequence and the repeat, see [`still_two_toggles`]. Skips if the
/// start dimmer option is not known: the toggles could not be set back. A long run that can still
/// be open (its stop was not seen) gets a new run before the dimmer is set back, see
/// [`stop_run`].
pub async fn remote_commands(ctx: &mut Ctx) -> Check {
    const TOGGLE: &str = "DIMMER_TOGGLE";
    ensure_on(ctx).await?;
    // The receiver is slow to take a command while the driver reads the start values.
    wait_start_ended(ctx).await?;
    let remote = ctx.remote();
    let sensor = ctx.sensor("dimmer");
    let old = ctx.client.text(&ctx.select("dimmer"), "current_option");
    if old.is_empty() || old == EMPTY {
        return Err(Fail::skip("the start dimmer option is not known"));
    }
    // The log position before the long run, while the run can be open: its command was sent and
    // its stop was not seen.
    let mut open_run = None;
    let result = async {
        let toggle = json!({ "command": TOGGLE });
        ctx.client
            .command_ok("remote", &remote, "send_cmd", toggle.clone())
            .await?;
        let first = ctx
            .client
            .wait_attr(&sensor, "value", 6, |v| {
                v.as_str().is_some_and(|s| s != old)
            })
            .await?;
        let first = first.as_str().unwrap_or_default().to_owned();
        // One more toggle, to learn the value after two toggles.
        ctx.client
            .command_ok("remote", &remote, "send_cmd", toggle)
            .await?;
        let second = ctx
            .client
            .wait_attr(&sensor, "value", 6, |v| {
                v.as_str().is_some_and(|s| s != first)
            })
            .await
            .map_err(|e| Fail::new(format!("second toggle: {e}")))?;
        let second = second.as_str().unwrap_or_default().to_owned();
        set_option(ctx, "dimmer", &old, 6).await?;
        let clear = two_toggles_clear(&old, &first, &second);
        // A sequence of the same command, two times.
        ctx.client
            .command_ok(
                "remote",
                &remote,
                "send_cmd_sequence",
                json!({ "sequence": [TOGGLE, TOGGLE], "delay": SEQUENCE_DELAY_MS }),
            )
            .await?;
        if clear {
            ctx.client
                .wait_text(&sensor, "value", 6, &second)
                .await
                .map_err(|e| Fail::new(format!("after a sequence of two toggles: {e}")))?;
            let case = "a sequence of two toggles";
            still_two_toggles(ctx, &sensor, SEQUENCE_DELAY_MS, &second, case).await?;
        } else {
            ctx.client.listen(2).await?;
        }
        set_option(ctx, "dimmer", &old, 6).await?;
        // Repeat and delay. The answer comes before the run ends.
        let start = Instant::now();
        ctx.client
            .command_ok(
                "remote",
                &remote,
                "send_cmd",
                json!({ "command": TOGGLE, "repeat": 2, "delay": REPEAT_DELAY_MS }),
            )
            .await?;
        let repeat = start.elapsed().as_millis();
        ensure!(
            repeat < u128::from(REPEAT_DELAY_MS),
            "repeat 2 with delay {REPEAT_DELAY_MS} answered after {repeat} ms"
        );
        if clear {
            ctx.client
                .wait_text(&sensor, "value", 6, &second)
                .await
                .map_err(|e| Fail::new(format!("after a repeat of two toggles: {e}")))?;
            let case = "a repeat of two toggles";
            still_two_toggles(ctx, &sensor, REPEAT_DELAY_MS, &second, case).await?;
        } else {
            ctx.client.listen_ms(REPEAT_DELAY_MS + 1000).await?;
        }
        set_option(ctx, "dimmer", &old, 6).await?;
        // A new run ends a long run.
        let mark = ctx.driver.line_end().await;
        open_run = Some(mark);
        ctx.client
            .command_ok(
                "remote",
                &remote,
                "send_cmd",
                json!({ "command": TOGGLE, "repeat": 20, "delay": STOPPED_DELAY_MS }),
            )
            .await?;
        ctx.client.listen_ms(STOP_AFTER_MS).await?;
        ctx.client
            .command_ok("remote", &remote, "send_cmd_sequence", end_run())
            .await?;
        let steps = wait_run_stopped(ctx, mark, TOGGLE).await?;
        open_run = None;
        ensure!(steps < 20, "new run: the driver log says {steps} steps");
        // A run that goes on sends its next step in this time.
        ctx.client.listen_ms(STOPPED_DELAY_MS + 500).await?;
        let shown = ctx.client.text(&sensor, "value");
        if let Some(expected) = after_toggles(steps, &old, &first, &second) {
            ensure!(
                shown == expected,
                "run ended after {steps} steps: the dimmer shows {shown}, not {expected}"
            );
        }
        set_option(ctx, "dimmer", &old, 6).await?;
        // The remote entity refuses an empty command.
        let (response, _) = ctx
            .client
            .command("remote", &remote, "send_cmd", json!({ "command": "" }))
            .await?;
        ensure!(
            response["code"] == 400,
            "empty command: code {}",
            response["code"]
        );
        verify_all(ctx, 6).await?;
        let two = if clear {
            format!("a sequence and a repeat of two give {second}")
        } else {
            format!(
                "two toggles give {second}: the value after a sequence and a repeat is not checked"
            )
        };
        Ok(format!(
            "dimmer {old} -> {first} by one toggle, {two}, repeat answered after {repeat} ms, \
             a new run ended a run after {steps} steps"
        ))
    }
    .await;
    // A run that goes on would toggle the dimmer after its set back.
    let stopped = match open_run {
        Some(mark) => stop_run(ctx, &remote, mark, TOGGLE).await,
        None => Ok(()),
    };
    let back = select_back(ctx, "dimmer", &old, 6, result.is_err()).await;
    first_error(result, join_errors(stopped, back))
}

/// Time in ms from the answer to the start of the long run of [`standby_run`] until
/// `enter_standby` is sent: after the first step of the run and before its second step.
const STANDBY_AFTER_MS: u64 = 1500;

/// Longest time in ms from `enter_standby` to the stopped line of the run in [`standby_run`].
/// The driver stops the run when it gets the disconnect of the standby.
const STANDBY_RUN_STOP_MS: u128 = 1500;

/// Longest time in ms that [`standby_run`] waits, after the stop of the run, for the receiver to
/// report the dimmer step that was sent before the stop.
const STANDBY_REPORT_MS: u64 = 5000;

/// The Remote goes to standby while a long run of the remote entity is active. Runs only with
/// `--only standby_run`.
///
/// Two runs are checked, one after the other: a `send_cmd` with `DIMMER_TOGGLE` and repeat 20,
/// and a `send_cmd_sequence` of two `DIMMER_TOGGLE` with repeat 10, both with
/// [`STOPPED_DELAY_MS`] between the steps. For each run, `enter_standby` is sent
/// [`STANDBY_AFTER_MS`] after its start. The driver must log the stop of the run (see
/// [`wait_run_stopped`]) in less than [`STANDBY_RUN_STOP_MS`]. The check waits until the second
/// connection shows the step that was sent (at most [`STANDBY_REPORT_MS`]); then the dimmer on
/// the second connection must not change in the time of one more step. The Remote wakes up
/// before the second run and at the end. Then the dimmer is set back to its start option, also
/// after a failure. A run whose stop was not seen gets a new run before the dimmer is set back,
/// see [`stop_run`]. Skips if the start dimmer option is not known: the toggles could not be set
/// back.
pub async fn standby_run(ctx: &mut Ctx) -> Check {
    const TOGGLE: &str = "DIMMER_TOGGLE";
    const SEQUENCE: &str = "send_cmd_sequence";
    ensure_on(ctx).await?;
    // The receiver is slow to take a command while the driver reads the start values.
    wait_start_ended(ctx).await?;
    let remote = ctx.remote();
    let sensor = ctx.sensor("dimmer");
    let old = ctx.client.text(&ctx.select("dimmer"), "current_option");
    if old.is_empty() || old == EMPTY {
        return Err(Fail::skip("the start dimmer option is not known"));
    }
    // The command, the name of the run in the driver log, and the parameters: 20 steps each.
    let runs = [
        (
            "send_cmd",
            TOGGLE,
            json!({ "command": TOGGLE, "repeat": 20, "delay": STOPPED_DELAY_MS }),
        ),
        (
            SEQUENCE,
            SEQUENCE,
            json!({ "sequence": [TOGGLE, TOGGLE], "repeat": 10, "delay": STOPPED_DELAY_MS }),
        ),
    ];
    let mut mark = ctx.driver.line_end().await;
    // The log name of a run whose stop was not seen.
    let mut open_run = None;
    let mut asleep = false;
    let result = async {
        let mut notes = Vec::with_capacity(runs.len());
        for (command, name, params) in runs {
            if asleep {
                wake_again(ctx).await?;
                wait_start_ended(ctx).await?;
                asleep = false;
            }
            mark = ctx.driver.line_end().await;
            let (_, at_start) = dimmers(ctx, &sensor);
            open_run = Some(name);
            ctx.client
                .command_ok("remote", &remote, command, params)
                .await?;
            ctx.client.listen_ms(STANDBY_AFTER_MS).await?;
            asleep = true;
            let start = Instant::now();
            ctx.client.send_event("enter_standby").await?;
            let steps = wait_run_stopped(ctx, mark, name).await.map_err(|e| {
                Fail::new(format!("enter_standby did not stop the {command} run: {e}"))
            })?;
            let took = start.elapsed().as_millis();
            open_run = None;
            ensure!(
                took < STANDBY_RUN_STOP_MS,
                "the {command} run stopped {took} ms after enter_standby, limit \
                 {STANDBY_RUN_STOP_MS} ms"
            );
            ensure!(steps < 20, "{command}: the driver log says {steps} steps");
            // The receiver can report a step that was sent before the stop late.
            if steps > 0 && ctx.oracle.is_some() {
                let deadline = Instant::now() + Duration::from_millis(STANDBY_REPORT_MS);
                while dimmers(ctx, &sensor).1 == at_start {
                    ensure!(
                        Instant::now() < deadline,
                        "{command}: the receiver did not report the dimmer step in \
                         {STANDBY_REPORT_MS} ms"
                    );
                    ctx.client.listen_ms(100).await?;
                }
            }
            let (_, before) = dimmers(ctx, &sensor);
            // A run that goes on sends its next step in this time.
            ctx.client.listen_ms(STOPPED_DELAY_MS + 500).await?;
            let (_, after) = dimmers(ctx, &sensor);
            ensure!(
                before == after,
                "{command}: the dimmer of the receiver went from {before} to {after} after the \
                 run was stopped"
            );
            notes.push(format!("{command} after {steps} steps in {took} ms"));
        }
        let receiver = if ctx.oracle.is_some() {
            "the dimmer of the receiver did not change after it"
        } else {
            "the dimmer of the receiver is not checked: no second connection"
        };
        Ok(format!(
            "enter_standby stopped the runs ({}), {receiver}",
            notes.join(", ")
        ))
    }
    .await;
    let undo = async {
        // A failed wake-up does not end the undo: the dimmer is still set back.
        let awake: Result<(), Fail> = async {
            if asleep {
                wake_again(ctx).await?;
                wait_start_ended(ctx).await?;
            }
            Ok(())
        }
        .await;
        // A run that goes on would toggle the dimmer after its set back.
        let stopped = match open_run {
            Some(name) => stop_run(ctx, &remote, mark, name).await,
            None => Ok(()),
        };
        let back = select_back(ctx, "dimmer", &old, 10, true).await;
        join_errors(awake, join_errors(stopped, back))
    }
    .await;
    first_error(result, undo)
}

/// Time in s that [`suspended_wake`] keeps the driver process stopped. Far below the 40 s after
/// which `ucr-integration` closes a WebSocket connection with no data.
const SUSPEND_SECS: u64 = 8;

/// The command that [`suspended_wake`] sends with the wake-up: a query of the dimmer, so it
/// changes nothing on the receiver.
const WAKE_QUERY: &str = "DIM ?";

/// How often [`suspended_wake`] sends [`WAKE_QUERY`] in the run of the wake-up. Not 4: the driver
/// runs a repeat of 4 one time.
const WAKE_REPEAT: u64 = 3;

/// Pause in ms between the steps of the run of the wake-up.
const WAKE_DELAY_MS: u64 = 300;

/// Part of the driver line when a command or a run starts to send. The id of the receiver comes
/// before it and the command name in quotes after it.
const SENDING_LINE: &str = "] sending ";

/// Checks that the run of `command` in the lines of `log` from `since` on started to send and
/// was not cut: the driver log has its [`SENDING_LINE`] and no line that says how it ended (see
/// [`command_end`]). A run that sends all its steps logs no end line.
fn run_not_cut(log: &LogText, command: &str, since: LogMark) -> Result<(), String> {
    let sending = format!("{SENDING_LINE}\"{command}\" after ");
    let sent = log
        .driver_lines()
        .any(|l| l.mark() >= since && l.message.contains(&sending));
    if !sent {
        return Err(format!("no driver line {sending:?}: the run did not start"));
    }
    match command_end(log, command, since) {
        Some((kind, reason)) => Err(format!(
            "the run did not send all its steps: \"{command}\"{}: {reason}",
            kind.part()
        )),
        None => Ok(()),
    }
}

/// Part of the driver line when the link finds a standby together with its end. The id of the
/// receiver comes before it.
const STANDBY_ENDED_LINE: &str = "] standby ended before it was seen, ending the runs that send";

/// Checks that the link found the standby together with its end: the driver log has
/// [`STANDBY_ENDED_LINE`]. The error says which line of the link came in its place:
/// [`NOT_IN_USE_LINE`] of a standby that the driver read before the wake-up, or none.
fn found_with_its_end(log: &LogText) -> Result<(), String> {
    if log.driver_has(STANDBY_ENDED_LINE) {
        return Ok(());
    }
    let came = if log.driver_has(NOT_IN_USE_LINE) {
        format!("{NOT_IN_USE_LINE:?} came, the driver read the standby before the wake-up")
    } else {
        "no line of the link came".to_owned()
    };
    Err(format!("no driver line {STANDBY_ENDED_LINE:?}: {came}"))
}

/// Checks the driver log of a standby that ended while the driver process was stopped: the
/// connection to the receiver must stay. No status line of the driver, no lost telnet link and no
/// driver line at level WARN or ERROR.
fn after_suspended(log: &LogText) -> Result<(), String> {
    let statuses: Vec<&str> = log
        .entries()
        .filter(|l| new_status(l).is_some())
        .map(|l| l.line)
        .collect();
    if !statuses.is_empty() {
        return Err(format!(
            "the connection did not stay: {}",
            statuses.join(" | ")
        ));
    }
    if log.entries().any(|l| is_loss(&l)) {
        return Err("telnet link lost".to_owned());
    }
    let problems: Vec<&str> = log
        .driver_lines()
        .filter(LogLine::is_problem)
        .map(|l| l.line)
        .collect();
    if !problems.is_empty() {
        return Err(format!(
            "driver lines at WARN or ERROR: {}",
            problems.join(" | ")
        ));
    }
    Ok(())
}

/// Write `action` to stderr with the ms since `begin`.
fn step_line(begin: Instant, action: impl std::fmt::Display) {
    crate::say(format_args!(
        "  {} ms: {action}",
        begin.elapsed().as_millis()
    ));
}

/// The Remote stops the driver process in its standby, so the driver can read a standby and the
/// wake-up after it at the same time. Unix only: the driver process is stopped with SIGSTOP.
///
/// Two cases are checked, one after the other: a wake-up alone, and a wake-up with a command
/// ([`WAKE_QUERY`] with repeat [`WAKE_REPEAT`] and [`WAKE_DELAY_MS`] between the steps). For
/// each case, a `send_cmd` with `DIMMER_TOGGLE` and repeat 20 is
/// started with [`STOPPED_DELAY_MS`] between the steps. [`STANDBY_AFTER_MS`] later the driver is
/// stopped, `enter_standby` is sent, and after [`SUSPEND_SECS`] `exit_standby` and the command of
/// the case, with no wait for an answer. Then the driver runs again. The command must be answered
/// with code 200. The driver must log the stop of the run (see [`wait_run_stopped`]), and the
/// dimmer on the second connection must not change in the time of one more step. The connection
/// to the receiver must stay (see [`after_suspended`]), and no entity may become unavailable.
///
/// The driver answers a command before the device actor runs it, so the code says nothing about
/// the run of the wake-up. The end of the standby must not cut that run: the driver log must
/// show that it started to send and must have no line that says how it ended (see
/// [`run_not_cut`]).
///
/// A new command ends a run also without a standby, so only the first case shows that the end of
/// the standby stops the run. In the first case the link of the driver must log that it found
/// the standby with its end (see [`found_with_its_end`]). The driver can still read the standby
/// before the wake-up: it then disconnects, and the check fails.
///
/// At the end the dimmer is set back to its start option, also after a failure. A driver that is
/// still stopped runs again first, and a run whose stop was not seen gets a new run before the
/// dimmer is set back, see [`stop_run`]. Skips if the start dimmer option is not known: the
/// toggles could not be set back.
pub async fn suspended_wake(ctx: &mut Ctx) -> Check {
    const TOGGLE: &str = "DIMMER_TOGGLE";
    let begin = Instant::now();
    if !cfg!(unix) {
        return Err(Fail::skip("SIGSTOP needs unix"));
    }
    if !ctx.driver.alive() {
        return Err(Fail::skip(
            "no driver process that the tool started: SIGSTOP needs its process id",
        ));
    }
    ensure_on(ctx).await?;
    // The receiver is slow to take a command while the driver reads the start values.
    wait_start_ended(ctx).await?;
    let remote = ctx.remote();
    let mp = ctx.mp();
    let sensor = ctx.sensor("dimmer");
    let old = ctx.client.text(&ctx.select("dimmer"), "current_option");
    if old.is_empty() || old == EMPTY {
        return Err(Fail::skip("the start dimmer option is not known"));
    }
    let mut mark = ctx.driver.line_end().await;
    // The run was sent and its stop was not seen.
    let mut open_run = false;
    // SIGSTOP was sent, or its send failed, and SIGCONT was not sent after it.
    let mut paused = false;
    let result = async {
        let mut notes = Vec::with_capacity(2);
        for with_command in [false, true] {
            let case = if with_command {
                "wake-up with a command"
            } else {
                "wake-up alone"
            };
            mark = ctx.driver.line_end().await;
            let (_, at_start) = dimmers(ctx, &sensor);
            let changes = ctx.client.change_count();
            open_run = true;
            step_line(
                begin,
                format_args!("{case}: send_cmd {TOGGLE} with repeat 20 is sent"),
            );
            ctx.client
                .command_ok(
                    "remote",
                    &remote,
                    "send_cmd",
                    json!({ "command": TOGGLE, "repeat": 20, "delay": STOPPED_DELAY_MS }),
                )
                .await?;
            ctx.client.listen_ms(STANDBY_AFTER_MS).await?;
            paused = true;
            step_line(begin, format_args!("{case}: SIGSTOP is sent to the driver"));
            ensure!(ctx.driver.pause().await, "SIGSTOP of the driver not sent");
            step_line(begin, format_args!("{case}: enter_standby is sent"));
            ctx.client.send_event("enter_standby").await?;
            ctx.client.listen(SUSPEND_SECS).await?;
            step_line(begin, format_args!("{case}: exit_standby is sent"));
            ctx.client.send_event("exit_standby").await?;
            let id = if with_command {
                let query = json!({
                    "command": WAKE_QUERY,
                    "repeat": WAKE_REPEAT,
                    "delay": WAKE_DELAY_MS,
                });
                step_line(
                    begin,
                    format_args!("{case}: send_cmd {WAKE_QUERY} with repeat {WAKE_REPEAT} is sent"),
                );
                Some(
                    ctx.client
                        .send_command("remote", &remote, "send_cmd", query)
                        .await?,
                )
            } else {
                None
            };
            step_line(begin, format_args!("{case}: SIGCONT is sent to the driver"));
            ensure!(ctx.driver.resume().await, "SIGCONT of the driver not sent");
            paused = false;
            // Before any other wait of the client: other waits drop the response.
            if let Some(id) = id {
                let response = ctx.client.response(id, "entity_command").await?;
                ensure!(
                    response["code"] == 200,
                    "{case}: {WAKE_QUERY} answered with code {}, {}",
                    response["code"],
                    response["msg_data"]
                );
            }
            let stopped = wait_run_stopped(ctx, mark, TOGGLE).await;
            // Before the error of the run: a run that goes on has this cause.
            if !with_command {
                let (log, _) = ctx.driver.log_lines(mark).await;
                found_with_its_end(&log).map_err(|e| Fail::new(format!("{case}: {e}")))?;
            }
            let steps =
                stopped.map_err(|e| Fail::new(format!("{case}: the run was not stopped: {e}")))?;
            open_run = false;
            ensure!(steps < 20, "{case}: the driver log says {steps} steps");
            // The receiver can report a step that was sent before the stop late.
            if steps > 0 && ctx.oracle.is_some() {
                let deadline = Instant::now() + Duration::from_millis(STANDBY_REPORT_MS);
                while dimmers(ctx, &sensor).1 == at_start {
                    ensure!(
                        Instant::now() < deadline,
                        "{case}: the receiver did not report the dimmer step in \
                         {STANDBY_REPORT_MS} ms"
                    );
                    ctx.client.listen_ms(100).await?;
                }
            }
            // A step whose delay ended while the driver was paused is sent when the driver goes
            // on, before the stop. Wait until the dimmer has had one value for 1 s.
            let (_, mut before) = dimmers(ctx, &sensor);
            let mut same_since = Instant::now();
            let deadline = Instant::now() + Duration::from_millis(STANDBY_REPORT_MS);
            while same_since.elapsed() < Duration::from_secs(1) && Instant::now() < deadline {
                ctx.client.listen_ms(100).await?;
                let (_, now) = dimmers(ctx, &sensor);
                if now != before {
                    before = now;
                    same_since = Instant::now();
                }
            }
            // A run that goes on sends its next step in this time.
            ctx.client.listen_ms(STOPPED_DELAY_MS + 500).await?;
            let (_, after) = dimmers(ctx, &sensor);
            ensure!(
                before == after,
                "{case}: the dimmer of the receiver went from {before} to {after} after the run \
                 was stopped"
            );
            let (log, _) = ctx.driver.log_lines(mark).await;
            after_suspended(&log).map_err(|e| Fail::new(format!("{case}: {e}")))?;
            // The run of the wake-up has had the time of all its steps: the waits above are
            // longer than its pauses.
            if with_command {
                run_not_cut(&log, WAKE_QUERY, mark)
                    .map_err(|e| Fail::new(format!("{case}: the run of {WAKE_QUERY}: {e}")))?;
            }
            let gone: Vec<&str> = ctx
                .client
                .changes_from(changes)
                .filter(|(_, name, value)| *name == "state" && *value == "UNAVAILABLE")
                .map(|(entity, _, _)| entity)
                .collect();
            ensure!(
                gone.is_empty(),
                "{case}: entities became unavailable: {}",
                gone.join(", ")
            );
            let wake_run = if with_command {
                ", the run of the wake-up was not cut"
            } else {
                ""
            };
            notes.push(format!("{case}: run stopped after {steps} steps{wake_run}"));
        }
        ctx.client.refresh_states().await?;
        let state = ctx.client.text(&mp, "state");
        ensure!(
            !state.is_empty() && state != "UNAVAILABLE",
            "state of the media player at the end: {state:?}"
        );
        let receiver = if ctx.oracle.is_some() {
            "the dimmer of the receiver did not change after it"
        } else {
            "the dimmer of the receiver is not checked: no second connection"
        };
        Ok(format!(
            "driver stopped {SUSPEND_SECS} s over each standby, connection kept ({}), \
             {receiver}, state {state}",
            notes.join(", ")
        ))
    }
    .await;
    let undo = async {
        // A driver that stays stopped answers nothing: the other set backs need it.
        let resumed = if paused && !ctx.driver.resume().await {
            Err(Fail::new("SIGCONT of the driver not sent"))
        } else {
            Ok(())
        };
        // A run that goes on would toggle the dimmer after its set back.
        let stopped = if open_run {
            stop_run(ctx, &remote, mark, TOGGLE).await
        } else {
            Ok(())
        };
        let back = select_back(ctx, "dimmer", &old, 10, true).await;
        join_errors(resumed, join_errors(stopped, back))
    }
    .await;
    first_error(result, undo)
}

/// Mute and unmute. Runs only if the receiver is not muted and its volume is at or below the
/// limit: the unmute at the end must not make it loud. Skips while the mute guard holds its mute
/// ([`guard::mute_held`]). The unmute and its set back after an error go through
/// [`guard::unmute_gate`].
pub async fn mute(ctx: &mut Ctx) -> Check {
    if guard::mute_held() {
        return Err(Fail::skip(
            "the mute guard holds its mute (the receiver can be muted): the owner unmutes it by hand",
        ));
    }
    ensure_on(ctx).await?;
    let mp = ctx.mp();
    ctx.client.listen_ms(300).await?;
    match ctx.client.attr(&mp, "muted").and_then(Value::as_bool) {
        None => return Err(Fail::skip("the mute state is not known")),
        Some(true) => return Err(Fail::skip("the receiver is muted at the start")),
        Some(false) => {}
    }
    // One read of each value: the limit and the check use the same pair.
    let receiver = receiver_volume(ctx).await?;
    let driver = driver_volume(ctx).await?;
    if receiver.is_some() && receiver.map(player_volume_of) != driver {
        return Err(Fail::skip(format!(
            "the driver shows the volume {driver:?}, the receiver {receiver:?}: the driver value is old"
        )));
    }
    let before = baseline_of(receiver, driver);
    let high = highest(receiver, driver).ok_or_else(|| Fail::new("no volume"))?;
    if high > MAX_VOLUME {
        return Err(Fail::skip(format!(
            "the volume {high} is above the limit {MAX_VOLUME}"
        )));
    }
    let result = async {
        for target in [true, false] {
            if !target {
                let now = highest_volume(ctx).await?;
                let limit = unmute_limit(before);
                ensure!(
                    now <= limit,
                    "volume {now} above {limit} while muted, not unmuted by the check"
                );
                guard::unmute_gate()?;
            }
            ctx.client
                .command_ok("media_player", &mp, "mute_toggle", json!({}))
                .await?;
            ctx.client
                .wait_attr(&mp, "muted", 6, |v| *v == json!(target))
                .await?;
            let sensor = ctx.sensor("mute");
            let expected = if target { "on" } else { "off" };
            ctx.client.wait_text(&sensor, "value", 6, expected).await?;
            verify_all(ctx, 6).await?;
        }
        Ok(String::new())
    }
    .await;
    let undo = set_muted(ctx, false, before, result.is_err()).await;
    first_error(result, undo)
}

/// Select another source and set the start source back. The checks that work in standby run before
/// [`ensure_on`], so that the receiver is not switched on only to skip. The start source, the web
/// interface read of [`read_sources`] and the volume are checked after it: the driver shows no
/// source in standby. A skip of [`source_start`] or of the mute guard puts a receiver that was off
/// (see [`was_off`]) back to standby with [`standby_again`]. Only this check and `heos` do that:
/// they can skip right after they switched the receiver on. The other steps leave the power to
/// `restore_power` at the end. While the new source plays and while the start source is set back,
/// the receiver volume is watched with the start volume (see [`watched`] and [`restore_source`]): a
/// rise is lowered and fails. If a rise was not lowered or a volume read failed, the check selects
/// no source: the owner is asked with [`owner_source_back`]. Such a rise or failed read right after
/// a set back that worked asks no owner: the source is back. The new source and the set back are
/// selected with the mute guard (see [`select_new`] and [`select_again`]). If the levels of the new
/// source do not pass the guard, the guard selects the start source again and the check skips. If
/// the guard cannot start, the check skips too.
pub async fn source(ctx: &mut Ctx) -> Check {
    source_oracle(ctx).map_err(Fail::skip)?;
    let mp = ctx.mp();
    let list = strings(ctx.client.attr(&mp, "source_list").unwrap_or(&Value::Null));
    if !has_two_sources(&list) {
        return Err(Fail::skip(format!(
            "the driver list has less than two sources ({list:?}): no source is selected"
        )));
    }
    let was_off = was_off(ctx);
    ensure_on(ctx).await?;
    let SourceStart {
        old,
        list,
        sources,
        new,
        volume,
    } = match source_start(ctx).await {
        Ok(start) => start,
        Err(e) if e.skip && was_off => return Err(standby_again(ctx, e).await),
        Err(e) => return Err(e),
    };
    // The new source can play: the receiver volume is watched until the source is set back.
    let waited = watched(
        ctx,
        volume,
        "while the check waited for the source",
        async |ctx: &mut Ctx| {
            let took = match select_new(ctx, &new, &list, 8, volume).await?.done() {
                Ok(took) => took,
                Err(not_done) => return Ok(Err(not_done)),
            };
            ctx.client
                .wait_text(&ctx.select("input_source"), "current_option", 4, &new)
                .await?;
            let title = match source_title(&sources, &new) {
                Some(title) => {
                    ctx.client
                        .wait_text(&mp, "media_title", 4, title)
                        .await
                        .map_err(|e| Fail::new(format!("title of {new}: {e}")))?;
                    "the title is the source name"
                }
                None => {
                    "the title is not checked: a playing source, or the name fits no single source"
                }
            };
            Ok(Ok((took, title)))
        },
    )
    .await;
    let (result, rise) = end_watch(waited);
    let (result, rise) = match result {
        Ok(Ok(done)) => (Ok(done), rise),
        // The mute guard selected the start source again, or selected nothing: nothing is set
        // back.
        Ok(Err(NotDone::Skip(why))) => {
            let result = add_failure(
                Err(Fail::skip(format!("{old} -> {new}: {why}"))),
                rise_result(rise),
            );
            return match result {
                Err(e) if e.skip && was_off => Err(standby_again(ctx, e).await),
                result => result,
            };
        }
        Ok(Err(NotDone::VolumeStop(why))) => (
            Err(Fail::new(GUARD_STOPPED)),
            Some(guard_stop(ctx, rise, &why)),
        ),
        Err(e) => (Err(e), rise),
    };
    if stops(&rise) {
        // The check selects no source: the owner sets it back.
        let back = owner_source_back(ctx, &old, VOLUME_NOT_SAFE, volume).await;
        let result = add_failure(result.map(|_| format!("{old} -> {new}")), rise_result(rise));
        return add_set_back(result, back);
    }
    let (back, back_rise) = restore_source(ctx, &old, 4, volume).await;
    let tries = match back {
        Ok(tries) => tries,
        Err(e) => {
            let owner =
                owner_source_back(ctx, &old, &format!("the set back failed: {e}"), volume).await;
            let result = add_failure(result.map(|_| format!("{old} -> {new}")), rise_result(rise));
            let result = add_failure(result, rise_result(back_rise));
            return add_set_back(result, owner_result(Some(e.msg), owner));
        }
    };
    let result = add_failure(result, rise_result(rise));
    let (took, title) = add_failure(result, rise_result(back_rise))?;
    verify_all(ctx, 6).await?;
    let odd = if list.iter().any(|s| s == "Source") {
        ", the list has a `Source` entry"
    } else {
        ""
    };
    Ok(format!(
        "{old} -> {new} in {took} ms ({title}), back in {tries} tries{odd}"
    ))
}

/// The time and the title of the source change in [`source`]: no note.
impl Note for (u128, &str) {}

/// The media title that the driver shows for the source with the name `label` of the driver list:
/// the name, for a source that does not report what plays. The driver decides this by the source,
/// not by the name. `None` for a source that reports what plays, or for a name that fits no source
/// or more than one.
fn source_title<'a>(sources: &[SourceInfo], label: &'a str) -> Option<&'a str> {
    one_fit(sources, label)
        .filter(|info| !info.source.reports_playing())
        .map(|_| label)
}

/// The driver list `list` has two sources: the start source and one more to select. The `Source`
/// entry does not count, see [`other_source`].
fn has_two_sources(list: &[String]) -> bool {
    list.iter().filter(|s| *s != "Source").nth(1).is_some()
}

/// What [`source_start`] read after [`ensure_on`].
struct SourceStart {
    /// The start source that the driver shows.
    old: String,
    /// The source list of the driver.
    list: Vec<String>,
    /// The sources of the receiver.
    sources: Vec<SourceInfo>,
    /// The source to select.
    new: String,
    /// The start volume from [`start_volume`]: the limit for a rise while the new source plays and
    /// for the set back.
    volume: f64,
}

/// Read the start values of [`source`] after [`ensure_on`]. Skips if [`read_sources`] or
/// [`other_source`] fails, or if [`start_volume`] finds the volume too high or not known.
async fn source_start(ctx: &mut Ctx) -> Result<SourceStart, Fail> {
    let mp = ctx.mp();
    let old = ctx.client.text(&mp, "source");
    let list = strings(ctx.client.attr(&mp, "source_list").unwrap_or(&Value::Null));
    let sources = read_sources(ctx).await.map_err(Fail::skip)?;
    let new = other_source(&source_rule(ctx, &sources), &old, &list).map_err(Fail::skip)?;
    let receiver = receiver_volume(ctx).await?;
    let volume = start_volume(receiver, driver_volume(ctx).await?)
        .map_err(|why| Fail::skip(format!("{why}: no source is selected")))?;
    Ok(SourceStart {
        old,
        list,
        sources,
        new,
        volume,
    })
}

/// A source of the driver list `list` to select for a check, or why there is none. The start
/// source `old` must be one that a check may select, because the set back selects it again. The
/// receiver lists a `Source` entry that cannot be selected: it is not used.
fn other_source(rule: &SourceRule<'_>, old: &str, list: &[String]) -> Result<String, String> {
    if rule.opt.avoid_sources.is_empty() {
        return Err("no --avoid-sources: no source is selected".to_owned());
    }
    start_source_ok(rule, old, list)?;
    list.iter()
        .find(|s| **s != old && *s != "Source" && rule.label_ok(s))
        .cloned()
        .ok_or_else(|| "only one source".to_owned())
}

/// The sources of the receiver from the second connection, with the default and automatic names
/// of the web interface, after [`source_gate`]. Error: why no source may be selected.
async fn read_sources(ctx: &Ctx) -> Result<Vec<SourceInfo>, String> {
    let oracle = source_gate(&ctx.opt, ctx.oracle.as_ref())
        .await
        .map_err(|e| format!("{e}: no source is selected"))?;
    Ok(oracle.with_state(|state| state.device().sources.as_slice().to_vec()))
}

/// The sources as [`read_sources`] gives them, but without the levels gate: [`oracle_gate`], then
/// the pages are read with [`guard::read_pages`]. For a set back of the start source: the guard
/// checks the levels of the start source after the switch. Error: why no source may be selected.
async fn sources_without_levels(ctx: &Ctx) -> Result<Vec<SourceInfo>, String> {
    let names = async {
        let oracle = oracle_gate(&ctx.opt, ctx.oracle.as_ref())?;
        guard::read_pages(oracle.avr(), |state| {
            state.device().sources.as_slice().to_vec()
        })
        .await
    };
    names
        .await
        .map_err(|e| format!("{e}: no source is selected"))
}

/// The second connection that [`read_sources`] reads. Error: why no source may be selected, see
/// [`oracle_gate`].
fn source_oracle(ctx: &Ctx) -> Result<&Oracle, String> {
    oracle_gate(&ctx.opt, ctx.oracle.as_ref()).map_err(|e| format!("{e}: no source is selected"))
}

/// The second connection `oracle` if sources may be selected with it. Error: why not, without
/// `--avoid-sources`, without that connection, or with `--no-oracle`.
fn oracle_gate<'a>(
    opt: &crate::Options,
    oracle: Option<&'a Oracle>,
) -> Result<&'a Oracle, &'static str> {
    if opt.avoid_sources.is_empty() {
        return Err("no --avoid-sources");
    }
    let oracle = oracle.ok_or("no second connection")?;
    if opt.no_oracle {
        return Err("--no-oracle");
    }
    Ok(oracle)
}

/// The gates before a check selects a new source: [`oracle_gate`], then the source names and the
/// input levels are read from the web interface with [`guard::read_pages`], and the levels must
/// pass [`guard::levels_ok`]. The levels belong to the source now, which the guard or a set back
/// can select again. The levels of the new source are checked by [`guard::select`] after the
/// switch. A set back of the start source reads only the names, see [`sources_without_levels`].
/// Returns the second connection. Error: why no source may be selected.
async fn source_gate<'a>(
    opt: &crate::Options,
    oracle: Option<&'a Oracle>,
) -> Result<&'a Oracle, String> {
    let oracle = oracle_gate(opt, oracle)?;
    guard::read_pages(oracle.avr(), |state| {
        guard::levels_ok(&state.device().source_levels)
    })
    .await??;
    Ok(oracle)
}

/// Why the saved source `saved` of an earlier run may not be set back, or `None` if it may: it and
/// the current source must both pass the source rule of this run, after [`source_gate`]. The
/// receiver may have a tuner: the setup has not run yet.
pub async fn source_set_back(
    oracle: &Oracle,
    opt: &crate::Options,
    saved: &Source,
) -> Option<String> {
    let state = match source_gate(opt, Some(oracle)).await {
        Ok(oracle) => oracle.state(),
        Err(e) => return Some(e),
    };
    let sources = state.device().sources.as_slice();
    let rule = SourceRule {
        opt,
        sources,
        tuner: true,
    };
    let current = state.zone(Zone::Main).source.as_ref();
    if !rule.source_ok(saved) {
        Some(format!("the saved source {saved} may not be selected"))
    } else if !current.is_some_and(|c| rule.source_ok(c)) {
        Some(format!(
            "the source {} may not be changed",
            current.map_or("(unknown)", Source::display_name)
        ))
    } else {
        None
    }
}

/// The entry of `source` in `sources`, see [`Source::is_same`].
fn source_info<'a>(sources: &'a [SourceInfo], source: &Source) -> Option<&'a SourceInfo> {
    sources.iter().find(|s| s.source.is_same(source))
}

/// The source rule of the run for these sources.
fn source_rule<'a>(ctx: &'a Ctx, sources: &'a [SourceInfo]) -> SourceRule<'a> {
    SourceRule {
        opt: &ctx.opt,
        sources,
        tuner: ctx.tuner,
    }
}

/// Which sources the checks may select.
struct SourceRule<'a> {
    opt: &'a crate::Options,
    /// The sources of the receiver, from [`read_sources`].
    sources: &'a [SourceInfo],
    /// The receiver has a tuner.
    tuner: bool,
}

impl SourceRule<'_> {
    fn info(&self, source: &Source) -> Option<&SourceInfo> {
        source_info(self.sources, source)
    }

    /// The source may be selected.
    fn source_ok(&self, source: &Source) -> bool {
        self.info(source)
            .is_some_and(|info| may_send_source(self.opt, info, self.tuner))
    }

    /// The source with this name in the driver list may be selected. The driver has only the
    /// telnet names, so it shows the user name, else the display name, and adds the telnet name,
    /// else the display name, in parentheses when two sources have the same name. The default name
    /// also counts here: it can only make a name fit more than one source. A name that fits more
    /// than one source is not selected.
    fn label_ok(&self, label: &str) -> bool {
        one_fit(self.sources, label).is_some_and(|info| may_send_source(self.opt, info, self.tuner))
    }
}

/// The only source in `sources` that the name `label` of the driver list fits (see
/// [`label_fits`]). `None` if it fits no source or more than one.
fn one_fit<'a>(sources: &'a [SourceInfo], label: &str) -> Option<&'a SourceInfo> {
    let mut found = sources.iter().filter(|s| label_fits(s, label));
    match (found.next(), found.next()) {
        (Some(info), None) => Some(info),
        _ => None,
    }
}

/// The name and the text in parentheses of a label like `name (text)`. `None` for a label
/// without parentheses at its end.
fn split_suffix(label: &str) -> Option<(&str, &str)> {
    label.strip_suffix(')')?.rsplit_once(" (")
}

/// The driver can show the source with this name. The telnet name counts too.
fn label_fits(info: &SourceInfo, label: &str) -> bool {
    let names = [
        info.name.as_deref(),
        info.default_name.as_deref(),
        Some(info.source.display_name()),
        info.source.select_text(),
    ];
    let suffix = label_suffix(&info.source);
    let with_suffix = split_suffix(label)
        .filter(|(_, s)| *s == suffix)
        .map(|(name, _)| name);
    names
        .into_iter()
        .flatten()
        .any(|name| name == label || with_suffix == Some(name))
}

/// Select the old source again with [`select_again`]. The source can play, so the receiver volume
/// is watched with [`watched`] while the set back runs: a volume above `start`, the volume before
/// the sound, ends the set back and is lowered; [`watched`] reads the volume once more after it.
/// Not run after a stop, see [`sound_allowed`]: the owner sets the source back then. Returns the
/// result of the set back (the number of tries) and the rise.
async fn restore_source(
    ctx: &mut Ctx,
    old: &str,
    secs: u64,
    start: f64,
) -> (Result<u32, Fail>, Option<Raised>) {
    let waited = watched(
        ctx,
        start,
        "while the source was set back",
        async |ctx: &mut Ctx| select_again(ctx, old, secs, start).await,
    )
    .await;
    end_watch(waited)
}

/// Select the old source again with the mute guard, see [`guard::select`]. `start` is the volume at
/// the start of the check, on the scale of the Remote (dB plus 80), for the unmute. It is always
/// sent: after an error the driver can show a source that is old. The select goes through
/// [`driver_select`] with [`SelectCommand::MediaPlayer`]; the guard waits up to `secs` seconds for
/// the driver. Returns the number of tries.
///
/// Error, and nothing is sent, if the second connection does not know the source `old`. Error, and
/// no source is sent, if the guard could not start. Error if the select fails, or if the levels of
/// `old` do not pass the guard (the guard then selected the source before again). If the guard does
/// not unmute ([`Switched::VolumeStop`]), the stop is noted with [`guard_stop`], so no more source
/// selects follow, and the error makes the caller ask the owner to set the source back.
async fn select_again(ctx: &mut Ctx, old: &str, secs: u64, start: f64) -> Result<u32, Fail> {
    let target = label_source(ctx, old).ok_or_else(|| {
        Fail::new(format!(
            "the second connection does not know the source {old}: no source is selected"
        ))
    })?;
    // A source command switches the receiver on: switch it on with the volume check first.
    // Without the second connection, `power_on` skips, so no source is sent.
    ctx.client.listen_ms(300).await?;
    if receiver_off(ctx) || !is_on(&ctx.client.text(&ctx.mp(), "state")) {
        switch_on(ctx).await?;
    }
    let switched = driver_select(ctx, start, &target, secs, SelectCommand::MediaPlayer)
        .await
        .map_err(|e| Fail::new(format!("the source did not go back to {old}: {e}")))?;
    match switched {
        Switched::Done(selected) => Ok(selected.tries),
        Switched::Back(why) => Err(Fail::new(format!(
            "the mute guard did not keep {old}: {why}"
        ))),
        Switched::NotSent(why) => Err(Fail::new(format!("the mute guard did not start: {why}"))),
        Switched::VolumeStop(why) => Err(guard_stop(ctx, None, &why).fail),
    }
}

/// A driver command that selects a source, see [`driver_select`].
#[derive(Clone, Copy)]
enum SelectCommand<'a> {
    /// The `select_source` command of the media player, with the name that the guard gives.
    MediaPlayer,
    /// The source or tuner command `name` of the remote entity `remote`.
    Remote { remote: &'a str, name: &'a str },
}

impl SelectCommand<'_> {
    /// What a refusal of the first try means: the one place that chooses it. A media player
    /// select that the driver refuses failed. A remote command that the driver refuses is done:
    /// [`send_commands`] notes it as refused.
    const fn refusal(self) -> guard::RefusalIs {
        match self {
            Self::MediaPlayer => guard::RefusalIs::FailedTry,
            Self::Remote { .. } => guard::RefusalIs::Done,
        }
    }

    /// Send the command once, with `label`, the name of the source in the driver. The answer
    /// counts as [`select_sent`] says.
    async fn send(
        self,
        ctx: &mut Ctx,
        label: &str,
    ) -> Result<guard::Sent<(Value, Duration)>, Fail> {
        let answer = match self {
            Self::MediaPlayer => {
                let mp = ctx.mp();
                let params = json!({ "source": label });
                ctx.client
                    .command("media_player", &mp, "select_source", params)
                    .await?
            }
            Self::Remote { remote, name } => {
                let params = json!({ "command": name });
                ctx.client
                    .command("remote", remote, "send_cmd", params)
                    .await?
            }
        };
        Ok(select_sent(answer))
    }
}

/// Select `target` with `command` and the mute guard, see [`guard::select`]. `start` is the
/// volume at the start of the check, on the scale of the Remote (dB plus 80). The guard waits up
/// to `secs` seconds until the driver shows the source. A refusal counts as
/// [`SelectCommand::refusal`] says.
async fn driver_select(
    ctx: &mut Ctx,
    start: f64,
    target: &Source,
    secs: u64,
    command: SelectCommand<'_>,
) -> Result<Switched<guard::Selected<(Value, Duration)>>, Fail> {
    let oracle = guard_oracle(ctx)?;
    guard::select(
        oracle.avr(),
        ctx,
        start,
        target,
        secs,
        command.refusal(),
        async |ctx: &mut Ctx, label: &str| command.send(ctx, label).await,
    )
    .await
}

/// The codes with which the driver refuses a command: it sent nothing to the receiver. A command
/// that the receiver state does not allow, or that came while the receiver was not connected, is
/// answered OK.
const REFUSED_CODES: [u64; 1] = [501];

/// The driver refused the command of the answer `answer`, see [`REFUSED_CODES`].
fn driver_refused(answer: &Value) -> bool {
    answer["code"]
        .as_u64()
        .is_some_and(|code| REFUSED_CODES.contains(&code))
}

/// How the driver answer `answer` (the answer and the time it took) of a source select counts
/// for the guard: [`guard::Sent::Refused`] only if the driver refused it (see [`driver_refused`]).
/// Any other answer, also another error code, may have reached the receiver, so it is
/// [`guard::Sent::Sent`]: the guard waits for the source.
fn select_sent(answer: (Value, Duration)) -> guard::Sent<(Value, Duration)> {
    if driver_refused(&answer.0) {
        guard::Sent::Refused(answer)
    } else {
        guard::Sent::Sent(answer)
    }
}

impl guard::Driver for Ctx {
    async fn wait_shown(&mut self, label: &str, secs: u64) -> Result<(), Fail> {
        let mp = self.mp();
        self.client.wait_text(&mp, "source", secs, label).await
    }

    fn label(&self, source: &Source) -> Option<String> {
        driver_label(self, source)
    }
}

/// The source with the name `label` of the driver list, from the sources of the second connection
/// (see [`source_of_label`]). `None` without that connection.
fn label_source(ctx: &Ctx, label: &str) -> Option<Source> {
    ctx.oracle
        .as_ref()?
        .with_state(|state| source_of_label(state.device().sources.as_slice(), label).cloned())
}

/// The source in `sources` that the name `label` of the driver list fits (see [`label_fits`]).
/// `None` if it fits no source or more than one.
fn source_of_label<'a>(sources: &'a [SourceInfo], label: &str) -> Option<&'a Source> {
    one_fit(sources, label).map(|info| &info.source)
}

/// The name of `source` in the source list of the driver, from one state of the second
/// connection, see [`label_of_source`]. `None` without that connection or without the driver
/// list.
fn driver_label(ctx: &Ctx, source: &Source) -> Option<String> {
    let oracle = ctx.oracle.as_ref()?;
    let list = ctx.client.attr(&ctx.mp(), "source_list")?.as_array()?;
    let labels = list.iter().filter_map(Value::as_str);
    oracle.with_state(|state| {
        label_of_source(state.device().sources.as_slice(), labels, source).map(str::to_owned)
    })
}

/// The name of `source` in the driver names `labels`: the only name that [`source_of_label`]
/// reads back as `source` (compared with [`Source::is_same`]) in `sources`. `None` if `sources`
/// does not list `source`, or if no name or more than one fits.
fn label_of_source<'a>(
    sources: &[SourceInfo],
    labels: impl IntoIterator<Item = &'a str>,
    source: &Source,
) -> Option<&'a str> {
    let info = sources.iter().find(|info| info.source.is_same(source))?;
    let mut found = labels.into_iter().filter(|label| {
        label_fits(info, label)
            && source_of_label(sources, label).is_some_and(|s| s.is_same(source))
    });
    match (found.next(), found.next()) {
        (Some(label), None) => Some(label),
        _ => None,
    }
}

/// The error of a check that [`Switched::VolumeStop`] stopped. [`guard_stop`] has the reason.
const GUARD_STOPPED: &str = "stopped by the mute guard";

/// Handle a [`Switched::VolumeStop`] of the mute guard, with the text `why`, like a rise that was
/// not lowered: note it for the step (see [`note_rise`]), so no more source selects follow, and
/// join it with `rise`, the rise of the volume watch. The caller asks the owner to set the source
/// back, as after [`stops`].
fn guard_stop(ctx: &mut Ctx, rise: Option<Raised>, why: &str) -> Raised {
    let mut stop = note_rise(
        ctx,
        Raised::new(format!("the mute guard did not unmute: {why}"), false),
    );
    if let Some(rise) = rise {
        stop.add(without_stop(&rise.fail.msg));
    }
    stop
}

/// A copy of the second connection for [`guard::select`], which needs `ctx` too. Error without
/// that connection: no source is selected without the guard.
fn guard_oracle(ctx: &Ctx) -> Result<Oracle, Fail> {
    ctx.oracle.clone().ok_or_else(|| {
        Fail::new("no second connection: no source is selected without the mute guard")
    })
}

/// Select the source `new` of the driver list with the mute guard (see [`guard::select`]) through
/// [`driver_select`] with [`SelectCommand::MediaPlayer`]; the guard waits up to `secs`
/// seconds for the driver. `start` is the volume at the start of the check, on the scale of the
/// Remote (dB plus 80). `list` is the source list of the driver, for the error text. The value is
/// the switch time in ms: from the first select until the driver and the second connection have
/// the source. [`Switched::NotSent`] if the second connection does not know the source `new`.
async fn select_new(
    ctx: &mut Ctx,
    new: &str,
    list: &[String],
    secs: u64,
    start: f64,
) -> Result<Switched<u128>, Fail> {
    guard_oracle(ctx)?;
    let Some(target) = label_source(ctx, new) else {
        return Ok(Switched::NotSent(format!(
            "the second connection does not know the source {new}: no source is selected"
        )));
    };
    driver_select(ctx, start, &target, secs, SelectCommand::MediaPlayer)
        .await
        .map(|switched| switched.map(|selected| selected.ms))
        .map_err(|e| Fail::new(format!("{e}. Wanted: {new}, source list: {list:?}")))
}

/// Wait up to `secs` seconds until the driver shows the source `old`, then up to `secs` seconds
/// more until the second connection has it too, see [`same_source`]. Without that connection, or
/// while it does not know the source, only the driver counts.
async fn wait_source(ctx: &mut Ctx, old: &str, secs: u64) -> Result<(), Fail> {
    let mp = ctx.mp();
    ctx.client.wait_text(&mp, "source", secs, old).await?;
    if ctx.oracle.is_none() {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let receiver = receiver_source(ctx);
        let now = receiver
            .as_ref()
            .map(|(source, info)| (source, info.as_ref()));
        if same_source(now, old, old) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(Fail::new(format!(
                "the driver shows {old}, but the receiver has {:?} after {secs} s",
                source_text(ctx)
            )));
        }
        ctx.client
            .listen_until(deadline.min(Instant::now() + Duration::from_millis(200)))
            .await?;
    }
}

/// Why the start source `old` of the driver list `list` cannot be set back, or `Ok` if it can.
fn start_source_ok(rule: &SourceRule<'_>, old: &str, list: &[String]) -> Result<(), String> {
    if old.is_empty() || old == "Source" || !list.iter().any(|s| s == old) {
        return Err(format!(
            "the source {old:?} is not in the list, it could not be set back"
        ));
    }
    if !rule.label_ok(old) {
        return Err(format!(
            "the source {old} may not be selected, the set back would select it"
        ));
    }
    Ok(())
}

/// The HTTP poll time of the driver (`HTTP_POLL_INTERVAL` in `src/device/actor/state.rs`). In HTTP
/// mode the driver shows a change of the receiver only after its next poll.
const HTTP_POLL_SECS: u64 = 10;
/// Time for the driver to show a change after its signal check, after its poll or after a report
/// of the receiver.
const DRIVER_SLACK_SECS: u64 = 5;
/// Seconds that the driver may take to show a source that the owner selected.
const OWNER_BACK_SECS: u64 = HTTP_POLL_SECS + DRIVER_SLACK_SECS;
/// Why the check selects no source after a rise that was not lowered or a failed volume read.
const VOLUME_NOT_SAFE: &str =
    "the receiver volume was not lowered or could not be read, so the check selects no source";
/// Why [`simple_commands`] selects no source after the volume check that follows its set back.
const CAP_NOT_SAFE: &str = "the volume after the set back was above the limit or not known, so the check selects no source";

/// The result of a set back of the source.
#[derive(Debug, PartialEq)]
struct SetBack {
    /// Text for the note. Empty if there is nothing to say.
    note: String,
    /// Not set back: the owner left the source as it is. The check skips if nothing failed.
    skipped: bool,
}

impl SetBack {
    const fn note(note: String) -> Self {
        Self {
            note,
            skipped: false,
        }
    }
}

/// Add the set back `back` of [`source_back`] to the result of the check, as in
/// [`add_back_note`]. A skipped set back makes a passed check a skip.
fn add_set_back(result: Check, back: Result<SetBack, Fail>) -> Check {
    let back = match back {
        Ok(back) => back,
        // A failed set back joins the result as in `add_back_note`.
        Err(e) => return first_error(result, Err(e)),
    };
    let result = if back.note.is_empty() {
        result
    } else {
        add_back_note(result, Ok(&back.note))
    };
    match result {
        Ok(note) if back.skipped => Err(Fail::skip(note)),
        result => result,
    }
}

/// The source of the main zone from the second connection, see [`state_source`]. The second
/// connection has a change at once; in HTTP mode the driver shows it only after its next poll.
/// `None` without that connection or if the source is not known.
fn receiver_source(ctx: &Ctx) -> Option<(Source, Option<SourceInfo>)> {
    state_source(&ctx.oracle.as_ref()?.state())
}

/// The source of the main zone in `state` and, if the receiver lists it, the info of that source.
/// `None` if the source is not known.
fn state_source(state: &denon_marantz::State) -> Option<(Source, Option<SourceInfo>)> {
    let source = state.zone(Zone::Main).source.clone()?;
    let info = state.device().sources.get(&source).cloned();
    Some((source, info))
}

/// The current source for a note: the name or the display name from the second connection, else
/// the source that the driver shows.
fn source_text(ctx: &Ctx) -> String {
    match receiver_source(ctx) {
        Some((source, info)) => info
            .and_then(|i| i.name)
            .unwrap_or_else(|| source.display_name().to_owned()),
        None => ctx.client.text(&ctx.mp(), "source"),
    }
}

/// Why the set back may not select a source at the volume `volume`, or `Ok` if it may: the volume
/// must be known and not above `start`, the volume at the start of the check, or [`MAX_VOLUME`].
fn back_volume_ok(volume: Option<f64>, start: f64) -> Result<(), String> {
    match volume {
        Some(v) if v <= MAX_VOLUME && v <= start => Ok(()),
        Some(v) if v <= MAX_VOLUME => {
            Err(format!("the volume {v} is above the start volume {start}"))
        }
        Some(v) => Err(format!("the volume {v} is above the limit {MAX_VOLUME}")),
        None => Err("the volume is not known".to_owned()),
    }
}

/// What [`source_back`] does.
#[derive(Debug, PartialEq)]
enum Back {
    /// The receiver has the start source: nothing is sent.
    Same,
    /// The check selects the start source.
    Select,
    /// The owner is asked, for this reason.
    Owner(String),
}

/// What [`source_back`] does with the start source `old` of the driver list `list`. The current
/// source comes from [`receiver_source`], else from the driver. To select `old`, the volume must
/// pass [`back_volume_ok`] with `start_volume`, `old` must pass [`start_source_ok`], and the
/// current source must pass [`now_ok`]. The volume is the receiver volume, and the driver volume
/// only without a receiver read: the driver can show an old volume. Sound can play while the
/// sources are read from the web interface: the read is watched with [`watched_any`] and
/// `start_volume`. A rise while or right after the read asks the owner, also when the receiver has
/// the start source. A stop of the step (see [`sound_allowed`]) asks the owner too, unless the
/// receiver has the start source. Returns the rule and that rise.
async fn back_rule(
    ctx: &mut Ctx,
    old: &str,
    list: &[String],
    start_volume: f64,
) -> (Result<Back, Fail>, Option<Raised>) {
    let waited = watched_any(
        ctx,
        start_volume,
        "while the check read the sources",
        async |ctx: &mut Ctx| back_rule_read(ctx, old, list, start_volume).await,
    )
    .await;
    match waited {
        // With the start source, nothing is selected and the owner is not asked.
        Ok(Watched::Done(rule)) if sound_allowed(ctx).is_err() && rule != Back::Same => {
            (Ok(Back::Owner(VOLUME_NOT_SAFE.to_owned())), None)
        }
        Ok(Watched::Done(rule)) => (Ok(rule), None),
        Ok(Watched::Ended(rise) | Watched::After(_, rise)) => {
            let why = if rise.lowered {
                "the receiver volume went above the start volume while or right after the check \
                 read the sources"
            } else {
                VOLUME_NOT_SAFE
            };
            (Ok(Back::Owner(why.to_owned())), Some(rise))
        }
        Err(e) => (Err(e), None),
    }
}

/// The reads and the rule of [`back_rule`]. The caller watches the volume.
async fn back_rule_read(
    ctx: &mut Ctx,
    old: &str,
    list: &[String],
    start_volume: f64,
) -> Result<Back, Fail> {
    ctx.client.listen_ms(300).await?;
    let receiver = receiver_source(ctx);
    let label = ctx.client.text(&ctx.mp(), "source");
    let now = receiver
        .as_ref()
        .map(|(source, info)| (source, info.as_ref()));
    if same_source(now, &label, old) {
        return Ok(Back::Same);
    }
    // A failed read is an error: `source_back` asks the owner and fails.
    let volume = match receiver_volume(ctx).await? {
        Some(v) => Some(v),
        None => driver_volume(ctx).await?,
    };
    if let Err(why) = back_volume_ok(volume, start_volume) {
        return Ok(Back::Owner(why));
    }
    let sources = match sources_without_levels(ctx).await {
        Ok(sources) => sources,
        Err(why) => return Ok(Back::Owner(why)),
    };
    let rule = source_rule(ctx, &sources);
    let now = receiver.as_ref().map(|(source, _)| source);
    Ok(
        match start_source_ok(&rule, old, list).and_then(|()| now_ok(&rule, now, &label)) {
            Ok(()) => Back::Select,
            Err(why) => Back::Owner(why),
        },
    )
}

/// The receiver has the start source `old`, a name from the driver list. `receiver` is the source
/// and the info from [`receiver_source`], `label` the source that the driver shows; `label` counts
/// only without `receiver`. The source info has the name that the driver shows (see
/// [`driver_name`]), with the telnet name, else the display name, in parentheses when two sources
/// have the same name (see [`label_suffix`]). The default name does not count: the driver does not
/// show it. Without an info, the display name of the source. False if `old` is empty.
fn same_source(receiver: Option<(&Source, Option<&SourceInfo>)>, label: &str, old: &str) -> bool {
    if old.is_empty() {
        return false;
    }
    match receiver {
        Some((_, Some(info))) => {
            let name = driver_name(info);
            old == name || split_suffix(old) == Some((name, label_suffix(&info.source)))
        }
        Some((source, None)) => source.display_name() == old,
        None => label == old,
    }
}

/// Why the current source may not be changed by the rule `rule`, or `Ok` if it may. `source` is
/// the source from the second connection, `label` the name that the driver shows. The source
/// decides if it is known: the driver can show an old source.
fn now_ok(rule: &SourceRule<'_>, source: Option<&Source>, label: &str) -> Result<(), String> {
    let ok = match source {
        Some(source) => rule.source_ok(source),
        None => rule.label_ok(label),
    };
    if ok {
        return Ok(());
    }
    let now = match source {
        Some(source) => source.display_name(),
        None if label.is_empty() => "(unknown)",
        None => label,
    };
    Err(format!("the source {now} may not be changed"))
}

/// Set the start source `old` of the driver list `list` back. `start_volume` is the volume at the
/// start of the check. With `owner`, the reason why the check selects no source (see
/// [`VOLUME_NOT_SAFE`]), the owner is asked with [`owner_source_back`] at once, unless the receiver
/// has `old`. Else [`back_rule`] decides: nothing is sent if the receiver has `old`; the check
/// selects `old` with [`restore_source`]; or the owner is asked, also if the rule could not be read
/// or the select failed. `start_volume` also goes to [`restore_source`] and [`owner_source_back`].
/// A failed set back of the check is a failure, and so is a rise of the volume while [`back_rule`]
/// reads the sources, or while or after the check sets the source back.
async fn source_back(
    ctx: &mut Ctx,
    old: &str,
    list: &[String],
    start_volume: f64,
    owner: Option<&str>,
) -> Result<SetBack, Fail> {
    let (rule, mut rule_rise) = match owner {
        // The owner is not asked if the receiver has the start source. Nothing is sent here.
        Some(why) => {
            let read = ctx.client.listen_ms(300).await;
            let receiver = receiver_source(ctx);
            let label = ctx.client.text(&ctx.mp(), "source");
            let now = receiver
                .as_ref()
                .map(|(source, info)| (source, info.as_ref()));
            if read.is_ok() && same_source(now, &label, old) {
                (Ok(Back::Same), None)
            } else {
                (Ok(Back::Owner(why.to_owned())), None)
            }
        }
        None => back_rule(ctx, old, list, start_volume).await,
    };
    // The owner path joins the rise of the rule itself.
    let rule_failure = match rule {
        Ok(Back::Owner(_)) => Ok(()),
        _ => rise_result(rule_rise.take()),
    };
    let (why, failed, rise) = match rule {
        Ok(Back::Same) => {
            let back = SetBack::note("the receiver has the start source".to_owned());
            return add_failure(Ok(back), rule_failure);
        }
        Ok(Back::Select) => match restore_source(ctx, old, 4, start_volume).await {
            (Ok(tries), rise) => {
                let back = SetBack::note(format!("source set back to {old} in {tries} tries"));
                return add_failure(add_failure(Ok(back), rule_failure), rise_result(rise));
            }
            (Err(e), rise) => (format!("the set back failed: {e}"), Some(e.msg), rise),
        },
        Ok(Back::Owner(why)) => (why, None, rule_rise),
        Err(e) => (
            format!("the check could not read the state: {e}"),
            Some(e.msg),
            None,
        ),
    };
    let owner = owner_source_back(ctx, old, &why, start_volume).await;
    let back = add_failure(owner_result(failed, owner), rule_failure);
    add_failure(back, rise_result(rise))
}

/// The result of a set back by the owner, `owner`. `failed` is the error of a set back of the
/// check before it: then the set back is a failure, also when the owner set the source back.
fn owner_result(failed: Option<String>, owner: Result<SetBack, Fail>) -> Result<SetBack, Fail> {
    match (failed, owner) {
        (None, owner) => owner,
        // The note of a skip has `why`, which has the error.
        (Some(_), Ok(back)) if back.skipped => Err(Fail::new(format!(
            "the check could not set the source back; {}",
            back.note
        ))),
        (Some(msg), Ok(back)) => Err(Fail::new(format!(
            "the check could not set the source back: {msg}; {}",
            back.note
        ))),
        // The error of the owner can contain `msg` (in `why`): then it is said only once.
        (Some(msg), Err(e)) if e.msg.contains(&msg) => Err(Fail::new(format!(
            "the check could not set the source back; {e}"
        ))),
        (Some(msg), Err(e)) => Err(Fail::new(format!(
            "the check could not set the source back: {msg}; {e}"
        ))),
    }
}

impl Note for SetBack {
    fn note(&self) -> &str {
        &self.note
    }
}

/// Ask the owner to set the start source `old` back, because the check does not: `why`. The answer
/// s + Enter leaves the source as it is: the set back is skipped. The prompt is watched with
/// [`owner_ask_watched`], also after a stop: a receiver volume above the start volume `start` ends
/// the prompt, is lowered and fails. The wait of [`wait_source`] is watched with [`watched_any`]
/// too. Right after the prompt and the wait, the watch reads the volume once more and sets a volume
/// above `start` back: a rise or a failed read is a failure. Fails also if the owner says that it
/// is set back but [`wait_source`] with [`OWNER_BACK_SECS`] fails (the driver or the second
/// connection does not have `old`), if the input ended, if there is no terminal, or if the prompt
/// fails (for example a closed WebSocket). Skips without a second connection, see [`watched_any`].
/// See [`owner_back`] for the rise apart.
async fn owner_source_back(
    ctx: &mut Ctx,
    old: &str,
    why: &str,
    start: f64,
) -> Result<SetBack, Fail> {
    let (result, rise) = owner_back(ctx, old, why, start).await;
    add_failure(result, rise_result(rise))
}

/// [`owner_source_back`] with the rise apart: the result without the rise, and the rise. An `Ok`
/// result that is not skipped means that the source is back, also with a rise after the answer. A
/// rise that ends the prompt or the wait of [`wait_source`] gives an error: then it is not known
/// whether the source is back.
async fn owner_back(
    ctx: &mut Ctx,
    old: &str,
    why: &str,
    start: f64,
) -> (Result<SetBack, Fail>, Option<Raised>) {
    let target = if old.is_empty() {
        "the source it had before the check".to_owned()
    } else {
        format!("{old:?}")
    };
    let text =
        format!("Set the source of the receiver back to {target}. The check does not: {why}.");
    let kind = Ask::Action {
        done: "it is set back",
        skip: "leave the source as it is, the check or the part skips if nothing failed",
    };
    let (answer, mut rise) = match owner_ask_watched(ctx, kind, &text, None, start).await {
        Ok(Watched::Done(answer)) => (answer, None),
        Ok(Watched::After(answer, rise)) => (answer, Some(rise)),
        Ok(Watched::Ended(rise)) => {
            let e = Fail::new(format!("the source is not set back to {target}: {why}"));
            return (Err(e), Some(rise));
        }
        Err(e) => return (Err(e), None),
    };
    let result = match answer {
        // Without a start source the check cannot know which source the owner selected.
        Answer::Done if old.is_empty() => Ok(SetBack::note(format!(
            "the owner set the source back, the receiver has {:?}",
            source_text(ctx)
        ))),
        Answer::Done => {
            let waited = watched_any(
                ctx,
                start,
                "while the check waited for the source",
                async |ctx: &mut Ctx| wait_source(ctx, old, OWNER_BACK_SECS).await,
            )
            .await;
            match waited {
                Ok(Watched::Done(())) => Ok(SetBack::note(format!(
                    "the owner set the source back to {old}"
                ))),
                Ok(Watched::After((), after)) => {
                    rise = Some(match rise {
                        Some(first) => join_rises(first, after),
                        None => after,
                    });
                    Ok(SetBack::note(format!(
                        "the owner set the source back to {old}"
                    )))
                }
                Ok(Watched::Ended(after)) => {
                    let e =
                        Fail::new("the owner said it is set back, the wait for the source ended");
                    let rise = match rise {
                        Some(first) => join_rises(first, after),
                        None => after,
                    };
                    return (Err(e), Some(rise));
                }
                Err(e) => Err(Fail::new(format!(
                    "the owner said it is set back, but: {e}"
                ))),
            }
        }
        Answer::Skip => Ok(SetBack {
            note: format!(
                "source not set back to {target}: {why}; the owner left it at {:?}",
                source_text(ctx)
            ),
            skipped: true,
        }),
        Answer::NoTerminal => Err(Fail::new(format!(
            "the source is not set back to {target}: {why}; no terminal"
        ))),
        Answer::NoInput => Err(Fail::new(format!(
            "the source is not set back to {target}: {why}; the input ended"
        ))),
        Answer::Yes | Answer::No => Err(Fail::new(format!(
            "the source is not set back to {target}: {why}"
        ))),
    };
    (result, rise)
}

/// True if the driver can select the sound mode `name`: the library has a code for it as a list
/// name, or it is a group name with a select code, like the driver's `sound_mode_choice`.
fn sound_mode_has_code(name: &str) -> bool {
    use denon_marantz::proto::SoundModeGroup;
    SoundModeGroup::from_list_name(name)
        .and_then(SoundModeGroup::select_code)
        .is_some()
        || SoundModeGroup::from_select_code(name).is_some()
}

/// Prefer a plain mode that is not the current one. Only modes with a code, see
/// [`sound_mode_has_code`].
fn pick_sound_mode(list: &[String], current: &str) -> Option<String> {
    let different = |m: &&String| !m.eq_ignore_ascii_case(current) && sound_mode_has_code(m);
    ["stereo", "movie", "music"]
        .iter()
        .find_map(|p| {
            list.iter()
                .filter(different)
                .find(|m| m.to_lowercase().contains(p))
        })
        .or_else(|| list.iter().find(different))
        .cloned()
}

async fn select_sound(ctx: &mut Ctx, mode: &str) -> Result<(), Fail> {
    let mp = ctx.mp();
    ctx.client
        .command_ok(
            "media_player",
            &mp,
            "select_sound_mode",
            json!({ "mode": mode }),
        )
        .await
}

/// Select another sound mode and set it back. The receiver volume is watched with the start volume
/// from [`start_volume`] while the mode changes and while it is set back, see [`watched`]: a rise
/// is lowered and fails.
pub async fn sound_mode(ctx: &mut Ctx) -> Check {
    ensure_on(ctx).await?;
    let mp = ctx.mp();
    let old = ctx.client.text(&mp, "sound_mode");
    let list = strings(
        ctx.client
            .attr(&mp, "sound_mode_list")
            .unwrap_or(&Value::Null),
    );
    ensure!(!list.is_empty(), "the sound mode list is empty");
    if old.is_empty() {
        return Err(Fail::skip(
            "no sound mode is shown, it could not be set back",
        ));
    }
    if !list.iter().any(|m| m.eq_ignore_ascii_case(&old)) {
        return Err(Fail::skip(format!(
            "the sound mode {old} is not in the list, it could not be set back"
        )));
    }
    if !sound_mode_has_code(&old) {
        return Err(Fail::skip(format!(
            "the library has no code for the sound mode {old}, it could not be set back"
        )));
    }
    let new = pick_sound_mode(&list, &old).ok_or_else(|| Fail::skip("no other sound mode"))?;
    // A sound mode can make the sound louder: the receiver volume is watched with the start volume.
    let start = setting_start(ctx).await?;
    let waited = watched(
        ctx,
        start,
        "while the sound mode was changed",
        async |ctx: &mut Ctx| {
            select_sound(ctx, &new).await?;
            // The receiver can report the mode in other letter case than the list.
            ctx.client
                .wait_attr(&mp, "sound_mode", 10, |v| {
                    v.as_str().is_some_and(|m| m.eq_ignore_ascii_case(&new))
                })
                .await?;
            let shown = ctx.client.text(&mp, "sound_mode");
            ensure!(
                ctx.client.text(&ctx.sensor("sound_mode"), "value") != EMPTY,
                "the sound mode sensor is empty"
            );
            verify_all(ctx, 6).await?;
            Ok(shown)
        },
    )
    .await;
    let result = with_rise(waited);
    let undo = with_rise(
        watched_any(
            ctx,
            start,
            "while the sound mode was set back",
            async |ctx: &mut Ctx| restore_sound(ctx, &old, &list, result.is_err()).await,
        )
        .await,
    );
    let shown = first_error(result, undo)?;
    verify_all(ctx, 6).await?;
    Ok(format!("{old} -> {new} (receiver: {shown}), restored"))
}

/// Select the old mode again. Without `force`, nothing is sent if the old mode is shown. The
/// receiver can report a name that is not in the list. The name comes from the list that the
/// driver shows now, else from `list`, the list at the start of the check.
async fn restore_sound(ctx: &mut Ctx, old: &str, list: &[String], force: bool) -> Result<(), Fail> {
    let mp = ctx.mp();
    let is_old = |v: &Value| v.as_str().is_some_and(|m| m.eq_ignore_ascii_case(old));
    if old.is_empty() {
        return Err(Fail::new("no sound mode was shown before"));
    }
    ctx.client.listen_ms(300).await?;
    if !force && ctx.client.attr(&mp, "sound_mode").is_some_and(is_old) {
        return Ok(());
    }
    let now = ctx
        .client
        .attr(&mp, "sound_mode_list")
        .map(strings)
        .unwrap_or_default();
    let Some(name) = now
        .iter()
        .chain(list)
        .find(|m| m.eq_ignore_ascii_case(old))
        .cloned()
    else {
        return Err(Fail::new(format!(
            "the old mode {old} is not in the list {now:?} or {list:?}"
        )));
    };
    select_sound(ctx, &name).await?;
    ctx.client
        .wait_attr(&mp, "sound_mode", 10, is_old)
        .await
        .map(|_| ())
        .map_err(|e| Fail::new(format!("sound mode {old}: {e}")))
}

/// Change the volume and set it back. Skips while the mute guard holds its mute
/// ([`guard::mute_held`]): a volume command can unmute the receiver.
pub async fn volume(ctx: &mut Ctx) -> Check {
    let start = volume_start(ctx).await?;
    let mp = ctx.mp();
    let result = async {
        // Down first: the volume never goes above the start value.
        set_volume_down(ctx, start).await?;
        ctx.client
            .command_ok("media_player", &mp, "volume_up", json!({}))
            .await?;
        // The sensor shows a 0.5 dB step. The player shows the volume rounded down.
        let sensor = ctx.sensor("volume_db");
        let up = ctx
            .client
            .wait_attr(&sensor, "value", 6, |v| {
                v.as_f64()
                    .is_some_and(|x| x + 80.0 > start - VOLUME_STEP_DOWN)
            })
            .await?;
        let up = up.as_f64().map_or(start, |x| x + 80.0);
        ensure!(
            up <= start,
            "volume_up went to {up}, above the start value {start}"
        );
        wait_player_floor(ctx, up).await?;
        Ok(format!("volume {start}, up step gave {up}, restored"))
    }
    .await;
    let undo = volume_back(ctx, start).await;
    first_error(result, undo)
}

/// The volume of the receiver, for a check that changes the volume. Skips while the mute guard
/// holds its mute, and for a volume that the check cannot change safely.
async fn volume_start(ctx: &mut Ctx) -> Result<f64, Fail> {
    if guard::mute_held() {
        return Err(Fail::skip(
            "the mute guard holds its mute (the receiver can be muted): a volume command could unmute it",
        ));
    }
    ensure_on(ctx).await?;
    // The start volume comes from the receiver: the driver can show an old, higher volume.
    let Some(start) = receiver_volume(ctx).await? else {
        return Err(Fail::skip(
            "no second connection: the start volume cannot be read from the receiver",
        ));
    };
    let shown = driver_volume(ctx).await?;
    if shown != Some(player_volume_of(start)) {
        return Err(Fail::skip(format!(
            "the driver shows the volume {shown:?}, the receiver {start}: the driver value is old"
        )));
    }
    if start > MAX_VOLUME {
        return Err(Fail::skip(format!(
            "the volume {start} is above the limit {MAX_VOLUME}"
        )));
    }
    if start < 3.0 || start.fract() != 0.0 {
        return Err(Fail::skip(format!(
            "the volume {start} is too low or not a whole number"
        )));
    }
    Ok(start)
}

/// Set the volume to [`VOLUME_STEP_DOWN`] below `start` and wait until the driver shows it.
async fn set_volume_down(ctx: &mut Ctx, start: f64) -> Result<(), Fail> {
    set_volume(ctx, start - VOLUME_STEP_DOWN).await?;
    wait_player_floor(ctx, start - VOLUME_STEP_DOWN).await?;
    let sensor = ctx.sensor("volume_db");
    ctx.client
        .wait_attr(&sensor, "value", 6, |v| {
            v.as_f64() == Some(start - VOLUME_STEP_DOWN - 80.0)
        })
        .await?;
    Ok(())
}

/// Set the setup option for the volume step: 1 dB (`one`) or 0.5 dB. `config.json` must have
/// `1.0` for 1 dB and no value for 0.5 dB.
async fn set_volume_step(ctx: &mut Ctx, one: bool) -> Result<(), Fail> {
    let address = ctx.opt.address.clone();
    let values = SetupValues {
        volume_step_one: Some(one),
        ..SetupValues::default()
    };
    let missing = configure_with(ctx, &address, values).await?;
    ensure!(
        missing.is_empty(),
        "the setup page has no volume_step field"
    );
    let config = read_config(ctx).await?;
    let saved = &config_device(ctx, &config)?["volume_step"];
    let expected = if one { json!(1.0) } else { Value::Null };
    ensure!(*saved == expected, "1 dB {one}: config.json has {saved}");
    wait_available(ctx, 20).await.map(drop)
}

/// Wait until the player shows the receiver volume `volume`, see [`player_volume_of`].
async fn wait_player_floor(ctx: &mut Ctx, volume: f64) -> Result<(), Fail> {
    let mp = ctx.mp();
    let whole = player_volume_of(volume);
    ctx.client
        .wait_attr(&mp, "volume", 6, |v| v.as_f64() == Some(whole))
        .await?;
    Ok(())
}

/// Send `volume_up` and check that the volume goes from `from` up by `step` and stays there. The
/// `volume_db` sensor shows the step; the player shows the volume rounded down.
async fn volume_up_by(ctx: &mut Ctx, from: f64, step: f64) -> Result<(), Fail> {
    let mp = ctx.mp();
    let to = from + step;
    ctx.client
        .command_ok("media_player", &mp, "volume_up", json!({}))
        .await?;
    let sensor = ctx.sensor("volume_db");
    ctx.client
        .wait_attr(&sensor, "value", 6, |v| v.as_f64() == Some(to - 80.0))
        .await?;
    wait_player_floor(ctx, to).await?;
    // Time for a step that must not come.
    ctx.client.listen_ms(700).await?;
    let now = ctx
        .client
        .attr(&sensor, "value")
        .and_then(Value::as_f64)
        .map(|x| x + 80.0);
    ensure!(
        now == Some(to),
        "volume_up with the step {step}: the volume is {now:?}, not {to}"
    );
    let shown = current_volume(ctx);
    let whole = player_volume_of(to);
    ensure!(
        shown == Some(whole),
        "volume_up with the step {step}: the player shows {shown:?}, not {whole}"
    );
    Ok(())
}

/// Change the setup option for the volume step and check the size of a `volume_up` step: 1 dB,
/// then 0.5 dB. The volume starts 2 dB below the start value and stays below it. The option and
/// the volume are set back, also after a failure.
pub async fn volume_step(ctx: &mut Ctx) -> Check {
    let start = volume_start(ctx).await?;
    let config = read_config(ctx).await?;
    let one_at_start = config_device(ctx, &config)?["volume_step"] == 1.0;
    let result = async {
        set_volume_step(ctx, true).await?;
        set_volume_down(ctx, start).await?;
        volume_up_by(ctx, start - VOLUME_STEP_DOWN, 1.0).await?;
        set_volume_step(ctx, false).await?;
        volume_up_by(ctx, start - VOLUME_STEP_DOWN + 1.0, 0.5).await?;
        Ok(format!(
            "volume {start}: up by 1 dB, then by 0.5 dB, restored"
        ))
    }
    .await;
    // Always set back, also after a failure.
    let undo = async {
        // The volume is set back also when the option is not.
        let option = set_volume_step(ctx, one_at_start).await;
        let volume = volume_back(ctx, start).await;
        join_errors(option, volume)
    }
    .await;
    first_error(result, undo)
}

/// The lowest volume that the volume check sets, below its start volume.
const VOLUME_STEP_DOWN: f64 = 2.0;

/// How long `hold` holds `volume_down`.
const HOLD_TIME: Duration = Duration::from_secs(1);

/// Hold `volume_down` for [`HOLD_TIME`] with the press-and-hold requests of the Remote, first on
/// the remote entity (`send_cmd` with `press` every 100 ms, then `stop_send`), then on the media
/// player (`volume_down` with `press` every 100 ms, then `stop_send`). For each, check that the
/// receiver volume went down a few steps and stopped at the release, with at most one volume step
/// of the setup after it. The volume only goes down. Each part reads its start volume from the
/// receiver and sets it back, also after a failure. Skips when the remote entity has no
/// press-and-hold: start the tool with `UC_PRESS_AND_HOLD=1`, which the driver gets. Fails when
/// only the remote entity has it.
pub async fn hold(ctx: &mut Ctx) -> Check {
    let (remote, mp) = (ctx.remote(), ctx.mp());
    let entities = entity_list(ctx).await?;
    let has_feature = |id: &str| {
        entities
            .iter()
            .find(|e| e["entity_id"] == json!(id))
            .is_some_and(|e| {
                strings(&e["features"])
                    .iter()
                    .any(|f| f == "press_and_hold")
            })
    };
    if !has_feature(&remote) {
        return Err(Fail::skip(
            "the remote entity has no press-and-hold: run the tool with UC_PRESS_AND_HOLD=1",
        ));
    }
    ensure!(
        has_feature(&mp),
        "the remote entity has press-and-hold, the media player has not"
    );
    // One repeat can be on its way at the release: one volume step of the setup.
    let config = read_config(ctx).await?;
    let step = if config_device(ctx, &config)?["volume_step"] == 1.0 {
        1.0
    } else {
        0.5
    };
    let held = json!({ "command": "volume_down", "repeat": 4, "press": true });
    let on_remote = hold_volume_down(ctx, ("remote", &remote, "send_cmd", held), step).await?;
    let held = json!({ "press": true });
    let on_player = hold_volume_down(ctx, ("media_player", &mp, "volume_down", held), step).await?;
    Ok(format!(
        "remote entity: {on_remote}; media player: {on_player}"
    ))
}

/// One part of [`hold`]: send the request `held` (entity type, entity id, command id, parameters)
/// every 100 ms for [`HOLD_TIME`], then `stop_send`, and check the receiver volume against the
/// start volume and the volume step `step`. The start volume is read from the receiver here, so
/// that a volume that someone else set after an earlier part is the one that is set back. It is
/// set back also after a failure. It skips like the `volume` check.
async fn hold_volume_down(
    ctx: &mut Ctx,
    (entity_type, entity_id, cmd_id, held): (&str, &str, &str, Value),
    step: f64,
) -> Check {
    let start = volume_start(ctx).await?;
    // The volume after the hold, for the undo.
    let mut lowest = None;
    let result = async {
        let end = Instant::now() + HOLD_TIME;
        while Instant::now() < end {
            ctx.client
                .command_ok(entity_type, entity_id, cmd_id, held.clone())
                .await?;
            ctx.client.listen_ms(100).await?;
        }
        ctx.client
            .command_ok(entity_type, entity_id, "stop_send", json!({}))
            .await?;
        let no_volume = || Fail::new("the receiver volume cannot be read");
        let released = receiver_volume(ctx).await?.ok_or_else(no_volume)?;
        // Time for steps that must not come.
        ctx.client.listen_ms(1500).await?;
        let after = receiver_volume(ctx).await?.ok_or_else(no_volume)?;
        lowest = Some(after);
        ensure!(
            after <= released && released <= start,
            "the volume went up: {start} at the start, {released} at the release, {after} after"
        );
        ensure!(
            start - after >= 1.5,
            "the volume went down only from {start} to {after}"
        );
        ensure!(
            released - after <= step,
            "the volume went on after the release: {released} at the release, {after} after, \
             step {step}"
        );
        Ok(format!(
            "volume {start}: {released} at the release, {after} after"
        ))
    }
    .await;
    // Back up to the start volume, which is not above the limit. A volume below the one after the
    // hold was set by someone else: it stays.
    let undo = async {
        let fresh = receiver_volume(ctx)
            .await?
            .ok_or_else(|| Fail::new("no second connection"))?;
        if lowest.is_some_and(|low| fresh < low) {
            return Ok(());
        }
        set_volume(ctx, start).await?;
        wait_player_floor(ctx, start).await
    }
    .await;
    first_error(result, undo)
}

/// The volume that the volume check sends to set the volume back: `start` if `fresh` is not
/// `start` and not below the lowest volume that the check sets. A lower volume was set by someone
/// else: it stays.
fn volume_back_target(fresh: f64, start: f64) -> Option<f64> {
    (fresh != start && fresh >= start - VOLUME_STEP_DOWN).then_some(start)
}

/// Set the volume back to `start`, the volume of the receiver before the change, by the rule of
/// [`volume_back_target`]. `start` is not above [`MAX_VOLUME`]: the volume check skips a higher
/// start volume.
async fn volume_back(ctx: &mut Ctx, start: f64) -> Result<(), Fail> {
    let fresh = receiver_volume(ctx)
        .await?
        .ok_or_else(|| Fail::new("no second connection"))?;
    let Some(start) = volume_back_target(fresh, start) else {
        return Ok(());
    };
    let sent = set_volume(ctx, start).await?;
    wait_player_floor(ctx, sent).await
}

/// Switch the receiver off and on. Skips while the mute guard holds its mute
/// ([`guard::mute_held`]): a power on can unmute the receiver.
pub async fn power(ctx: &mut Ctx) -> Check {
    if ctx.opt.no_power {
        return Err(Fail::skip("--no-power"));
    }
    if guard::mute_held() {
        return Err(Fail::skip(
            "the mute guard holds its mute (the receiver can be muted): a power on could unmute it",
        ));
    }
    if ctx.oracle.is_none() {
        return Err(Fail::skip(
            "no second connection: the volume after a power on cannot be read from the receiver",
        ));
    }
    ensure_on(ctx).await?;
    let mp = ctx.mp();
    ctx.client.listen_ms(300).await?;
    let Some(muted) = ctx.client.attr(&mp, "muted").and_then(Value::as_bool) else {
        return Err(Fail::skip("the mute state is not known"));
    };
    let before = baseline_volume(ctx).await?;
    let result = async {
        // Mute first: a power on can start with another volume.
        if !muted {
            ctx.client
                .command_ok("media_player", &mp, "mute", json!({}))
                .await?;
            ctx.client
                .wait_attr(&mp, "muted", 6, |v| *v == json!(true))
                .await?;
        }
        ctx.client
            .command_ok("media_player", &mp, "off", json!({}))
            .await?;
        ctx.client.wait_text(&mp, "state", 15, "OFF").await?;
        ctx.client.listen(1).await?;
        let (volume_sensor, eco) = (ctx.sensor("volume_db"), ctx.select("eco_mode"));
        ensure!(
            ctx.client.text(&volume_sensor, "value") == EMPTY,
            "volume sensor while off"
        );
        ensure!(
            ctx.client.text(&eco, "current_option") == EMPTY,
            "eco select while off"
        );
        ensure!(
            ctx.client.text(&mp, "source").is_empty(),
            "source while off"
        );
        let start = Instant::now();
        let on = power_on(ctx).await;
        let took = start.elapsed().as_millis();
        on?;
        ctx.client
            .wait_attr(&volume_sensor, "value", 10, |v| v.as_f64().is_some())
            .await?;
        Ok(took)
    }
    .await;
    let undo = power_back(ctx, muted, before, result.is_err()).await;
    let took = first_error(result, undo)?;
    verify_fresh(ctx).await?;
    Ok(format!("off, then on after {took} ms, values are back"))
}

/// Switch the receiver on with [`on_again`] if the driver or the second connection says that it
/// is off, else lower the volume with [`lower_volume`]. Then set the mute state back to `muted`.
/// `before` is the volume before the check. `force` is passed to [`set_muted`].
async fn power_back(
    ctx: &mut Ctx,
    muted: bool,
    before: Option<f64>,
    force: bool,
) -> Result<(), Fail> {
    ctx.client.listen_ms(300).await?;
    let volume = if !is_on(&ctx.client.text(&ctx.mp(), "state")) || receiver_off(ctx) {
        on_again(ctx, before).await
    } else {
        lower_volume(ctx, before).await.map(|_| ())
    };
    // The mute step runs also after an error: an unmute goes through `unmute_safely`.
    let mute = set_muted(ctx, muted, before, force).await;
    join_errors(volume, mute)
}

/// The second connection says that the main zone is not on. False without that connection.
fn receiver_off(ctx: &Ctx) -> bool {
    ctx.oracle
        .as_ref()
        .is_some_and(|oracle| oracle.state().zone(Zone::Main).power != Some(Power::On))
}

/// The receiver is off before a power on: the driver does not show it on, and the second
/// connection says that the main zone is off or in standby. An unknown power does not count, and
/// without the second connection the receiver is not off. A power off after a skip goes only to a
/// receiver that was off.
fn was_off(ctx: &Ctx) -> bool {
    !is_on(&ctx.client.text(&ctx.mp(), "state")) && main_zone_off(ctx)
}

/// The second connection says that the main zone is off or in standby. An unknown power and no
/// second connection give `false`.
fn main_zone_off(ctx: &Ctx) -> bool {
    ctx.oracle.as_ref().is_some_and(|oracle| {
        matches!(
            oracle.state().zone(Zone::Main).power,
            Some(Power::Off | Power::Standby)
        )
    })
}

/// Switch the receiver on with [`power_on`], then lower the volume with [`lower_volume`]. The
/// volume is lowered also after an error of [`power_on`], except after a skip.
async fn on_again(ctx: &mut Ctx, before: Option<f64>) -> Result<(), Fail> {
    let on = power_on(ctx).await.map(|_| ());
    if on.as_ref().is_err_and(|e| e.skip) {
        return on;
    }
    let lowered = lower_volume(ctx, before).await.map(|_| ());
    join_errors(on, lowered)
}

// ---------------------------------------------------------------- setup changes

/// Change a setup option of the receiver and wait until the setup is done.
async fn configure(ctx: &mut Ctx, address: &str, telnet: Option<bool>) -> Result<(), Fail> {
    let values = SetupValues {
        telnet,
        ..SetupValues::default()
    };
    configure_with(ctx, address, values).await.map(drop)
}

/// Setup fields for [`configure_with`]. `None` keeps the value that the setup page shows.
#[derive(Clone, Copy, Default)]
struct SetupValues {
    /// Telnet, else HTTP.
    telnet: Option<bool>,
    signal_poll_secs: Option<u16>,
    show_all_inputs: Option<bool>,
    /// 1 dB, else 0.5 dB.
    volume_step_one: Option<bool>,
}

// The signal times are the same as in `config_store.rs` and `setup/pages.rs` of the driver.

/// Default signal time of the driver in seconds.
const DEFAULT_SIGNAL_SECS: u16 = 5;
/// Lowest signal time of the driver in seconds, other than 0.
const MIN_SIGNAL_SECS: u16 = 3;
/// Highest signal time of the setup page in seconds.
const MAX_SIGNAL_SECS: u16 = 3600;

/// The signal time that the setup page shows for the receiver entry of `config.json`: no value is
/// [`DEFAULT_SIGNAL_SECS`], 0 stays 0, other values are moved into the range of the page.
fn signal_secs(device: &Value) -> u16 {
    match device["signal_poll_secs"].as_u64() {
        None => DEFAULT_SIGNAL_SECS,
        Some(0) => 0,
        Some(secs) => u16::try_from(secs)
            .unwrap_or(u16::MAX)
            .clamp(MIN_SIGNAL_SECS, MAX_SIGNAL_SECS),
    }
}

/// Change setup fields of the receiver and wait until the setup is done. A value of `values`
/// without a field on the setup page is not sent: the result lists the ids of these fields.
async fn configure_with(
    ctx: &mut Ctx,
    address: &str,
    values: SetupValues,
) -> Result<Vec<&'static str>, Fail> {
    let page = configure_page(ctx).await?;
    let ids = field_ids(&page);
    let has = |id: &str| ids.iter().any(|f| f == id);
    // The Remote sends all values as text.
    let mut answer = json!({ "address": address });
    if let Some(telnet) = values.telnet {
        answer["connection_mode"] = if telnet { "use_telnet" } else { "use_http" }.into();
    }
    let fields = [
        (
            "signal_poll_secs",
            values.signal_poll_secs.map(|s| s.to_string()),
        ),
        (
            "show_all_inputs",
            values.show_all_inputs.map(|on| on.to_string()),
        ),
        (
            "volume_step",
            values
                .volume_step_one
                .map(|one| if one { "1" } else { "0.5" }.to_owned()),
        ),
    ];
    let mut missing = Vec::new();
    for (id, value) in fields {
        match value {
            Some(value) if has(id) => answer[id] = value.into(),
            Some(_) => missing.push(id),
            None => {}
        }
    }
    ctx.client.answer(answer).await?;
    ctx.client.setup_done(20).await?;
    Ok(missing)
}

/// Start the setup again and open the page of _Configure a receiver_ for the receiver. The
/// advanced setup shows the address on it.
async fn configure_page(ctx: &mut Ctx) -> Result<Value, Fail> {
    let page = menu_action(ctx, CONFIGURE_ACTION).await?;
    ensure!(
        field_ids(&page).contains(&"connection_mode".to_owned()),
        "configure page: {page}"
    );
    Ok(page)
}

/// Tick "Check again which settings the receiver has" on the configure page, with telnet. The
/// probe only reads. If the main zone is off, the driver shows a page: the check asks you to turn
/// the receiver on, or skips the probe (see [`probe_pages`]). A skip must keep the stored probe.
/// Else `config.json` must have a complete probe, see [`probe_note`].
pub async fn probe_again(ctx: &mut Ctx) -> Check {
    let config = read_config(ctx).await?;
    if config_device(ctx, &config)?["use_telnet"] == false {
        return Err(Fail::skip("HTTP mode: the driver does not probe"));
    }
    let before = config_device(ctx, &config)?["probe"].clone();
    let address = ctx.opt.address.clone();
    let start = ctx.driver.line_end().await;
    let page = configure_page(ctx).await?;
    ensure!(
        field_ids(&page).contains(&"probe_again".to_owned()),
        "no probe_again on the configure page: {page}"
    );
    // The Remote sends all values as text.
    ctx.client
        .answer(json!({ "address": address, "probe_again": "true" }))
        .await?;
    let skipped = probe_pages(ctx).await?;
    let probe = if skipped {
        config_device(ctx, &read_config(ctx).await?)?["probe"].clone()
    } else {
        // A failed probe saves no new one: no wait for it.
        let log = ctx.driver.log_from(start).await;
        ensure!(
            !log.driver_has(PROBE_FAILED_LINE),
            "the probe failed, see the driver log"
        );
        newer_probe(ctx, &before).await?
    };
    let log = ctx.driver.log_from(start).await;
    probe_note(&probe, &before, skipped, &log)
}

/// The probe of the first device in `config.json` once it is there: the device actor saves the
/// probe of the setup after the setup ends. Fails if it does not come in [`NEWER_PROBE_SECS`].
async fn first_probe(ctx: &mut Ctx) -> Result<Value, Fail> {
    let deadline = Instant::now() + Duration::from_secs(NEWER_PROBE_SECS);
    loop {
        let config = read_config(ctx).await?;
        let probe = saved_first_probe(&config);
        if !probe.is_null() {
            return Ok(probe);
        }
        ensure!(Instant::now() < deadline, "no probe saved: {config}");
        sleep(Duration::from_millis(200)).await;
    }
}

/// On a receiver with HEOS, the probe of the first device in `config.json` once it has the HEOS
/// version, else `probe`. A probe of the setup without the HEOS version (HEOS was not ready in
/// time) gets the version from the driver when HEOS is ready, without a new probe. The Remote
/// subscribes all entities first, so that the driver connects to the receiver. Fails if it does
/// not come in [`HEOS_VERSION_SECS`].
async fn heos_probe(ctx: &mut Ctx, probe: Value) -> Result<Value, Fail> {
    let config = read_config(ctx).await?;
    let has_heos = config
        .as_array()
        .and_then(|devices| devices.first())
        .and_then(|device| {
            serde_json::from_value::<denon_marantz::Info>(device["info"].clone()).ok()
        })
        .is_some_and(|info| info.has_heos());
    if !has_heos || !probe["firmware"]["heos"].is_null() {
        return Ok(probe);
    }
    // The driver connects to the receiver only for a Remote that uses its entities.
    subscribe_all(ctx).await?;
    ctx.client.send_event("connect").await?;
    let deadline = Instant::now() + Duration::from_secs(HEOS_VERSION_SECS);
    loop {
        let config = read_config(ctx).await?;
        let probe = saved_first_probe(&config);
        if !probe["firmware"]["heos"].is_null() {
            return Ok(probe);
        }
        ensure!(
            Instant::now() < deadline,
            "no probe with the HEOS version saved: {probe}"
        );
        sleep(Duration::from_secs(1)).await;
    }
}

/// Longest wait of [`heos_probe`]: the driver connects, then HEOS gets ready.
const HEOS_VERSION_SECS: u64 = 60;

/// The probe of the first device in `config`, or null.
fn saved_first_probe(config: &Value) -> Value {
    config
        .as_array()
        .and_then(|devices| devices.first())
        .map_or(Value::Null, |device| device["probe"].clone())
}

/// How long [`newer_probe`] and [`first_probe`] wait for the saved probe.
const NEWER_PROBE_SECS: u64 = 10;

/// The probe in `config.json` once its number is higher than the one of `before`: the probe can
/// be saved after the setup ends. Fails if it does not come in [`NEWER_PROBE_SECS`].
async fn newer_probe(ctx: &mut Ctx, before: &Value) -> Result<Value, Fail> {
    let number = |probe: &Value| probe["number"].as_u64().unwrap_or(0);
    let deadline = Instant::now() + Duration::from_secs(NEWER_PROBE_SECS);
    loop {
        let config = read_config(ctx).await?;
        let probe = &config_device(ctx, &config)?["probe"];
        if !probe.is_null() && number(probe) > number(before) {
            return Ok(probe.clone());
        }
        ensure!(
            Instant::now() < deadline,
            "no newer probe saved: {probe}, before: {before}"
        );
        sleep(Duration::from_millis(200)).await;
    }
}

/// A Remote that reads the entities again after a mode change.
async fn refresh_remote(ctx: &mut Ctx) -> Result<usize, Fail> {
    ctx.reconnect().await?;
    ctx.client.forget_states();
    subscribe_all(ctx).await
}

/// Fails if `after` has other entity ids than `before`. Lists the missing and the new ids.
fn same_ids(before: &BTreeSet<String>, after: &BTreeSet<String>, when: &str) -> Result<(), Fail> {
    let missing: Vec<_> = before.difference(after).collect();
    let extra: Vec<_> = after.difference(before).collect();
    ensure!(
        missing.is_empty() && extra.is_empty(),
        "entities {when}: missing {missing:?}, new {extra:?}"
    );
    Ok(())
}

/// Abort the setup flow like a user on the Remote. Setup events that come in the next 500 ms are
/// dropped.
async fn abort_driver_setup(ctx: &mut Ctx) -> Result<(), Fail> {
    ctx.client
        .send(json!({
            "kind": "event",
            "msg": "abort_driver_setup",
            "cat": "DEVICE",
            "msg_data": { "error": "ABORTED" },
        }))
        .await?;
    ctx.client.listen_ms(500).await?;
    ctx.client.clear_setup();
    Ok(())
}

/// The user aborts a setup flow, two times. While the first flow is open, the current dimmer
/// option is sent again: the driver log must show that the command was done. The configuration and
/// the entities must stay, and the media player must be available after it.
pub async fn abort_setup(ctx: &mut Ctx) -> Check {
    let config = tokio::fs::read_to_string(ctx.driver.config_file()).await?;
    let ids = entity_ids(ctx).await?;
    let dimmer = ctx.select("dimmer");
    let option =
        Some(ctx.client.text(&dimmer, "current_option")).filter(|o| !o.is_empty() && o != EMPTY);
    let mut note = "no command during the setup: the dimmer option is not known".to_owned();
    for round in 1..=2 {
        request_setup(ctx, true).await?;
        // The setup flow is open now: abort it also when the page or the command fails.
        let page = match ctx.client.next_page(10).await {
            Ok(page) if field_ids(&page).iter().any(|f| f == MENU_FIELD) => Ok(()),
            Ok(page) => Err(Fail::new(format!("first page of setup {round}: {page}"))),
            Err(e) => Err(e),
        };
        let command = match option.as_deref() {
            Some(option) if round == 1 => dimmer_during_setup(ctx, option).await.map(|n| note = n),
            _ => Ok(()),
        };
        let abort = abort_driver_setup(ctx)
            .await
            .map_err(|e| Fail::new(format!("abort: {e}")));
        join_errors(join_errors(page, command), abort)?;
    }
    ctx.client.refresh_states().await?;
    let state = wait_available(ctx, 10).await?;
    let after = tokio::fs::read_to_string(ctx.driver.config_file()).await?;
    ensure!(after == config, "config.json changed after the abort");
    same_ids(&ids, &entity_ids(ctx).await?, "after the abort")?;
    Ok(format!("state {state} after two aborted setups, {note}"))
}

/// Send the current dimmer option `option` again while a setup flow is open. The receiver does
/// not change. The driver log must have the line that the command was done, see
/// [`wait_command_end`].
async fn dimmer_during_setup(ctx: &mut Ctx, option: &str) -> Result<String, Fail> {
    let dimmer = ctx.select("dimmer");
    let sent = ctx.driver.log_size().await;
    ctx.client
        .command_ok(
            "select",
            &dimmer,
            "select_option",
            json!({ "option": option }),
        )
        .await?;
    match wait_command_end(ctx, "select_option", sent).await? {
        Some(end) if end.kind == EndKind::Done => Ok(format!(
            "dimmer {option} done during the setup after {} ms",
            end.waited.as_millis()
        )),
        Some(end) => Err(Fail::new(format!(
            "dimmer {option}{} during the setup: {}",
            end.kind.part(),
            end.reason
        ))),
        None => Err(Fail::new(format!(
            "dimmer {option} during the setup: no end line in the driver log after {} s",
            COMMAND_END_WAIT.as_secs()
        ))),
    }
}

/// Wait before the answer of the options page in the second setup of [`setup_off`].
const SETUP_OFF_WAIT_SECS: u64 = 360;

/// New setups of the receiver of the checks while the main zone is off: HTTP with an answer at
/// once, HTTP with an answer after [`SETUP_OFF_WAIT_SECS`], then telnet, which must show the
/// turn-on page (the check skips the probe). Then an answer with no open setup. The receiver is
/// switched off, never on.
pub async fn setup_off(ctx: &mut Ctx) -> Check {
    ensure!(!ctx.opt.http, "not with --http: the last setup sets telnet");
    if ctx.client.text(&ctx.mp(), "state") != "OFF" {
        switch_off(ctx).await?;
    }
    let mut notes = Vec::new();
    for (name, telnet, wait) in [
        ("HTTP at once", false, 0),
        ("HTTP after wait", false, SETUP_OFF_WAIT_SECS),
        ("telnet", true, 0),
    ] {
        let note = setup_while_off(ctx, telnet, wait)
            .await
            .map_err(|e| Fail::new(format!("{name}: {e}")))?;
        notes.push(format!("{name}: {note}"));
    }
    let late = ctx
        .client
        .request("set_driver_user_data", json!({ "input_values": {} }))
        .await?;
    notes.push(format!("answer without setup: code {}", late["code"]));
    let config = read_config(ctx).await?;
    ensure!(
        config_device(ctx, &config)?["use_telnet"] == true,
        "config.json has no telnet after the last setup"
    );
    Ok(notes.join("; "))
}

/// One new setup with the address of the receiver. Waits `wait` seconds on the options page.
/// With `telnet`, the turn-on page must come; it is answered with a skip.
async fn setup_while_off(ctx: &mut Ctx, telnet: bool, wait: u64) -> Result<String, Fail> {
    let address = ctx.opt.address.clone();
    let page = start_setup(ctx, false).await?;
    ensure!(
        field_ids(&page).iter().any(|f| f == MODE_FIELD),
        "advanced page: {page}"
    );
    ctx.client.answer(json!({ MODE_FIELD: "address" })).await?;
    ctx.client.next_page(10).await?;
    ctx.client.answer(json!({ ADDRESS_FIELD: address })).await?;
    let page = ctx.client.next_page(ASK_PAGE_SECS).await?;
    ensure!(
        field_ids(&page).contains(&"connection_mode".to_owned()),
        "options page: {page}"
    );
    for _ in 0..wait {
        ctx.client.listen_ms(1000).await?;
    }
    let mode = if telnet { "use_telnet" } else { "use_http" };
    let start = Instant::now();
    ctx.client
        .answer(json!({ "show_all_inputs": "true", "connection_mode": mode, "volume_step": "0.5" }))
        .await?;
    let mut turn_on = false;
    while let Some(page) = ctx.client.next_page_or_done(PROBE_WAIT_SECS).await? {
        ensure!(
            telnet && field_ids(&page).contains(&"skip".to_owned()),
            "unexpected page: {page}"
        );
        turn_on = true;
        ctx.client.answer(json!({ "skip": "true" })).await?;
    }
    ensure!(turn_on == telnet, "no turn-on page with telnet");
    let page = if turn_on { ", turn-on page shown" } else { "" };
    Ok(format!("OK after {} ms{page}", start.elapsed().as_millis()))
}

pub async fn http_mode(ctx: &mut Ctx) -> Check {
    if ctx.opt.http {
        return Err(Fail::skip("--http: the driver is in HTTP mode"));
    }
    ensure_on(ctx).await?;
    let mp = ctx.mp();
    // After a connect, the driver can show the sound mode a few seconds later: it waits for the
    // list of the receiver.
    let start = Instant::now();
    let old_sound = ctx
        .client
        .wait_attr(&mp, "sound_mode", 10, |v| {
            v.as_str().is_some_and(|m| !m.is_empty())
        })
        .await
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let waited = start.elapsed().as_millis();
    let mut changes = HttpChanges::default();
    let result = http_checks(ctx, &old_sound, &mut changes).await;
    // Always go back to telnet and set the signal time, the source and the sound mode back, also
    // after a failure.
    let force = result.is_err();
    let address = ctx.opt.address.clone();
    // A note if the old sound mode did not come back and the receiver is in a third mode: neither
    // the mode before nor the mode set in HTTP mode (see [`other_sound`]).
    let mut kept = None;
    let undo = async {
        let telnet = async {
            let values = SetupValues {
                telnet: Some(true),
                signal_poll_secs: changes.signal_secs,
                ..SetupValues::default()
            };
            let missing = configure_with(ctx, &address, values).await?;
            refresh_remote(ctx).await?;
            wait_available(ctx, 20).await?;
            // The signal time is not set back without its field.
            ensure!(
                missing.is_empty(),
                "the setup page has no {missing:?} field"
            );
            Ok(())
        };
        let telnet = telnet
            .await
            .map(|_| ())
            .map_err(|e| Fail::new(format!("back to telnet: {e}")));
        // The source is set back also if the switch to telnet failed. The shown source is not
        // trusted then.
        let source = match &changes.source {
            Some((source, volume)) => {
                let (source, volume) = (source.clone(), *volume);
                let stop = changes.stop;
                async {
                    ctx.client.listen_ms(300).await?;
                    if telnet.is_err() || ctx.client.text(&mp, "source") != source {
                        if stop {
                            // The check selects no source after a rise that was not lowered.
                            let owner =
                                owner_source_back(ctx, &source, VOLUME_NOT_SAFE, volume).await;
                            return owner_not_skipped(owner);
                        }
                        return http_source_back(ctx, &source, volume).await;
                    }
                    Ok(())
                }
                .await
            }
            None => Ok(()),
        };
        let failed = telnet.is_err();
        let errors = join_errors(telnet, source);
        // Without telnet the list of sound modes is not known. Without a mode shown before,
        // `http_checks` does not change the sound mode.
        if failed || old_sound.is_empty() {
            return errors;
        }
        // The list of the receiver comes over telnet after the connect. Until then the list has
        // the groups of HTTP mode, which do not have every mode.
        let has_old = |v: &Value| {
            v.as_array().is_some_and(|modes| {
                modes.iter().any(|m| {
                    m.as_str()
                        .is_some_and(|m| m.eq_ignore_ascii_case(&old_sound))
                })
            })
        };
        let list = ctx
            .client
            .wait_attr(&mp, "sound_mode_list", 10, has_old)
            .await
            .ok()
            .or_else(|| ctx.client.attr(&mp, "sound_mode_list").cloned())
            .unwrap_or(Value::Null);
        // The sound mode change can change the sound: the receiver volume is watched with the start
        // volume of `http_checks`. If it was not read, no sound mode was changed: nothing is sent.
        let list = strings(&list);
        let (sound, rise) = match changes.volume {
            Some(limit) => end_watch(
                watched_any(
                    ctx,
                    limit,
                    "while the sound mode was set back",
                    async |ctx: &mut Ctx| restore_sound(ctx, &old_sound, &list, force).await,
                )
                .await,
            ),
            None => (Ok(()), None),
        };
        let sound = match sound {
            Err(e) => {
                let now = ctx.client.text(&mp, "sound_mode");
                let receiver = receiver_sound(ctx);
                if !now.is_empty() && other_sound(&receiver, changes.sound.as_ref()) {
                    kept = Some(format!(
                        "not restored, the driver shows {now}, the receiver {receiver} ({e})"
                    ));
                    Ok(())
                } else {
                    Err(e)
                }
            }
            ok => ok,
        };
        join_errors(errors, add_failure(sound, rise_result(rise)))
    }
    .await;
    let note = first_error(result, undo)?;
    let shown = match (old_sound.is_empty(), kept) {
        (true, _) => "not shown".to_owned(),
        (false, Some(kept)) => format!("shown after {waited} ms, {kept}"),
        (false, None) => format!("shown after {waited} ms, restored"),
    };
    Ok(format!("{note} (sound mode with telnet {shown})"))
}

/// The receiver has a mode `now` that is neither of `modes`: its modes before and after the change
/// in HTTP mode. All are the raw modes of the second connection. The input signal can change, for
/// example with a source change, and the receiver then picks a mode that fits the signal: the old
/// mode may not come back. False without `modes`.
fn other_sound(now: &str, modes: Option<&(String, String)>) -> bool {
    modes.is_some_and(|(before, after)| {
        !now.is_empty() && !now.eq_ignore_ascii_case(before) && !now.eq_ignore_ascii_case(after)
    })
}

/// The raw sound mode of the receiver from the second connection. Empty without that connection or
/// a mode.
fn receiver_sound(ctx: &Ctx) -> String {
    ctx.oracle
        .as_ref()
        .and_then(|oracle| oracle.state().zone(Zone::Main).sound_mode.clone())
        .unwrap_or_default()
}

/// Set the start source `old` back in the undo of [`http_mode`]. The check selects it with
/// [`restore_source`] and the start volume `start`. If that fails, the owner is asked with
/// [`owner_source_back`], the same as in [`source_back`]. A failed set back of the check is a
/// failure, and so are a rise and a set back that the owner skipped.
async fn http_source_back(ctx: &mut Ctx, old: &str, start: f64) -> Result<(), Fail> {
    let (why, failed, rise) = match restore_source(ctx, old, 4, start).await {
        (Ok(_), rise) => return rise_result(rise),
        (Err(e), rise) => (format!("the set back failed: {e}"), Some(e.msg), rise),
    };
    let owner = owner_source_back(ctx, old, &why, start).await;
    owner_not_skipped(add_failure(owner_result(failed, owner), rise_result(rise)))
}

/// The set back `back` of the owner in [`http_mode`], which does not skip: a source that the owner
/// left as it is fails.
fn owner_not_skipped(back: Result<SetBack, Fail>) -> Result<(), Fail> {
    let back = back?;
    if back.skipped {
        return Err(Fail::new(back.note));
    }
    Ok(())
}

/// What [`http_checks`] changed, for [`http_mode`] to set back.
#[derive(Default)]
struct HttpChanges {
    /// The source at the start and the start volume from [`start_volume`]. Set before a source
    /// change. `None` again when [`http_mode`] must not select the source: after a rise in the
    /// source change or its set back that was not lowered or a failed volume read there, or after
    /// a failed set back of [`http_checks`]. A stop in the sound mode change sets `stop` instead.
    source: Option<(String, f64)>,
    /// The start volume from [`start_volume`]. Set before a source change, or else before the
    /// sound mode change, and kept when `source` is `None` again. The sound mode change and its
    /// set back in [`http_mode`] are watched with it.
    volume: Option<f64>,
    /// A rise of the receiver volume in the sound mode change was not lowered, or a volume read
    /// failed: [`http_mode`] selects no source and asks the owner, see [`VOLUME_NOT_SAFE`].
    stop: bool,
    /// The signal time at the start, as the setup page shows it (see [`signal_secs`]). Set before
    /// a change of the signal time.
    signal_secs: Option<u16>,
    /// The raw sound modes of the receiver (second connection) before and after the change in
    /// HTTP mode.
    sound: Option<(String, String)>,
}

/// The checks in HTTP mode. The sound mode is changed only if `old_sound`, the mode shown with
/// telnet, is known: [`http_mode`] sets it back. `changes` gets the values at the start before
/// they are changed, for [`http_mode`] to set them back with the switch back to telnet, and the
/// sound modes of the receiver before and after the change. The source change and its set back
/// are watched with the start volume as in [`source`]: a rise is lowered and fails. After a rise
/// that was not lowered or a failed volume read during the source change, the owner sets the
/// source back. The owner is also asked at once if the set back of the check fails. After a rise
/// that was not lowered or a failed volume read during a set back that worked, the source is back
/// and the owner is not asked.
async fn http_checks(ctx: &mut Ctx, old_sound: &str, changes: &mut HttpChanges) -> Check {
    let mp = ctx.mp();
    let before = entity_ids(ctx).await?.len();
    let address = ctx.opt.address.clone();
    configure(ctx, &address, Some(false)).await?;
    let count = refresh_remote(ctx).await?;
    ensure!(
        count < before,
        "{count} entities in HTTP mode, {before} with telnet"
    );
    let (expected, info_note) = check_http_entities(ctx).await?;
    wait_available(ctx, 20).await?;
    let count = |prefix: &str| expected.iter().filter(|i| i.starts_with(prefix)).count();
    let mut note = vec![format!(
        "{} selects, {} sensors, {} switches, {} numbers",
        count("select."),
        count("sensor."),
        count("switch."),
        count("number."),
    )];
    note.extend(info_note);
    let (signal_note, fresh) = signal_entities(ctx, &expected, changes).await?;
    note.push(signal_note);
    // The signal time changes the entities: the dimmer and the bass use the last set.
    let expected = fresh.unwrap_or(expected);

    // Receivers read with the status pages have no dimmer over HTTP.
    if expected.contains("select.dimmer") {
        let old = ctx.client.text(&ctx.select("dimmer"), "current_option");
        let result = async {
            let start = Instant::now();
            let (old, new) = change_select(ctx, "dimmer", 12).await?;
            let took = start.elapsed().as_millis();
            ctx.client
                .wait_text(&ctx.sensor("dimmer"), "value", 12, &new)
                .await?;
            set_option(ctx, "dimmer", &old, 12).await?;
            Ok(took)
        }
        .await;
        let back = select_back(ctx, "dimmer", &old, 12, result.is_err()).await;
        let took = first_error(result, back)?;
        note.push(format!("dimmer {took} ms"));
    } else {
        note.push("no dimmer over HTTP".to_owned());
    }
    note.push(http_bass(ctx, &expected).await?);

    let old = ctx.client.text(&mp, "source");
    let list = strings(ctx.client.attr(&mp, "source_list").unwrap_or(&Value::Null));
    ensure!(!list.is_empty(), "no source list over HTTP");
    let picked = read_sources(ctx)
        .await
        .and_then(|sources| other_source(&source_rule(ctx, &sources), &old, &list));
    let picked = match picked {
        Ok(new) => {
            let receiver = receiver_volume(ctx).await?;
            start_volume(receiver, driver_volume(ctx).await?).map(|volume| (new, volume))
        }
        Err(why) => Err(why),
    };
    match picked {
        Ok((new, volume)) => {
            changes.source = Some((old.clone(), volume));
            changes.volume = Some(volume);
            // The new source can play: the receiver volume is watched until it is set back.
            let waited = watched(
                ctx,
                volume,
                "while the check waited for the source",
                async |ctx: &mut Ctx| select_new(ctx, &new, &list, 12, volume).await,
            )
            .await;
            let (result, rise) = end_watch(waited);
            let changed = match result.map(Switched::done) {
                // The mute guard selected the start source again, or selected nothing: nothing is
                // set back.
                Ok(Err(NotDone::Skip(why))) => {
                    if stops(&rise) {
                        changes.source = None;
                    }
                    rise_result(rise)?;
                    note.push(format!("source not changed: {why}"));
                    None
                }
                // The guard did not unmute: as after a rise that was not lowered, the owner sets
                // the source back.
                Ok(Err(NotDone::VolumeStop(why))) => Some((
                    Err(Fail::new(GUARD_STOPPED)),
                    Some(guard_stop(ctx, rise, &why)),
                )),
                Ok(Ok(took)) => Some((Ok(took), rise)),
                Err(e) => Some((Err(e), rise)),
            };
            if let Some((result, rise)) = changed {
                let took = result.as_ref().ok().copied();
                let result = result.map(|_| ());
                let (back, back_rise) = if stops(&rise) {
                    // The check selects no source: the owner sets it back, and `http_mode`
                    // does not.
                    changes.source = None;
                    let owner = owner_source_back(ctx, &old, VOLUME_NOT_SAFE, volume).await;
                    (owner_not_skipped(owner), None)
                } else {
                    let (back, back_rise) = restore_source(ctx, &old, 12, volume).await;
                    // After a failed set back the owner sets the source back at once: the
                    // switch to telnet in `http_mode` is not watched. After a rise that was
                    // not lowered the source is back, but `http_mode` selects no source.
                    let back = match back {
                        Err(e) => {
                            changes.source = None;
                            let why = format!("the set back failed: {e}");
                            let owner = owner_source_back(ctx, &old, &why, volume).await;
                            owner_not_skipped(owner_result(Some(e.msg), owner))
                        }
                        Ok(_) => {
                            if stops(&back_rise) {
                                changes.source = None;
                            }
                            Ok(())
                        }
                    };
                    (back, back_rise)
                };
                add_failure(
                    first_error(add_failure(result, rise_result(rise)), back),
                    rise_result(back_rise),
                )?;
                if let Some(took) = took {
                    note.push(format!("source {took} ms"));
                }
            }
        }
        Err(why) => note.push(format!("source not changed: {why}")),
    }

    if old_sound.is_empty() {
        note.push("sound mode not changed: no mode was shown with telnet".to_owned());
        return Ok(note.join(", "));
    }
    let old = ctx.client.text(&mp, "sound_mode");
    let groups = strings(
        ctx.client
            .attr(&mp, "sound_mode_list")
            .unwrap_or(&Value::Null),
    );
    ensure!(
        groups.iter().any(|g| g == "STEREO"),
        "sound mode groups: {groups:?}"
    );
    let group = if old.eq_ignore_ascii_case("stereo") {
        "MOVIE"
    } else {
        "STEREO"
    };
    // The sound mode change can change the sound: the receiver volume is watched with the start
    // volume of the source change, or with one read here.
    let volume = match changes.volume {
        Some(volume) => volume,
        None => {
            let receiver = receiver_volume(ctx).await?;
            match start_volume(receiver, driver_volume(ctx).await?) {
                Ok(volume) => volume,
                Err(why) => {
                    note.push(format!("sound mode not changed: {why}"));
                    return Ok(note.join(", "));
                }
            }
        }
    };
    changes.volume = Some(volume);
    let receiver_before = receiver_sound(ctx);
    let start = Instant::now();
    let waited = watched(
        ctx,
        volume,
        "while the sound mode was changed",
        async |ctx: &mut Ctx| change_sound(ctx, group, &old, &receiver_before).await,
    )
    .await;
    let (sound, rise) = end_watch(waited);
    changes.stop = stops(&rise);
    // Without a mode before the change, or without a change, `sound` stays `None`, so a failed set
    // back fails.
    let sound = add_failure(sound.map(|s| s.unwrap_or_default()), rise_result(rise))?;
    changes.sound = (!sound.is_empty()).then_some((receiver_before, sound));
    note.push(format!("sound mode {} ms", start.elapsed().as_millis()));
    note.push(format!("sound mode was {old} in HTTP mode"));
    Ok(note.join(", "))
}

/// Select the sound mode group `group` in [`http_checks`] and wait until the driver shows another
/// mode than `old`. Returns the new raw mode of the receiver (second connection), or `None` if
/// `before` is empty or the receiver does not report another mode within 5 s: it can get the new
/// mode later than the driver.
async fn change_sound(
    ctx: &mut Ctx,
    group: &str,
    old: &str,
    before: &str,
) -> Result<Option<String>, Fail> {
    let mp = ctx.mp();
    select_sound(ctx, group).await?;
    ctx.client
        .wait_attr(&mp, "sound_mode", 15, |v| {
            v.as_str().is_some_and(|m| !m.is_empty() && m != old)
        })
        .await?;
    if before.is_empty() {
        return Ok(None);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let now = receiver_sound(ctx);
        if !now.is_empty() && !now.eq_ignore_ascii_case(before) {
            return Ok(Some(now));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        ctx.client.listen_ms(200).await?;
    }
}

/// Check that the driver offers the entities of HTTP mode that [`http_entities`] expects for
/// `config.json` as it is now. Returns the expected ids without the key and the note of
/// [`http_entities`].
async fn check_http_entities(
    ctx: &mut Ctx,
) -> Result<(BTreeSet<&'static str>, Option<String>), Fail> {
    let list = entity_ids(ctx).await?;
    let config = read_config(ctx).await?;
    let (expected, info_note) = http_entities(config_device(ctx, &config)?);
    let suffix = format!(".{}", ctx.key);
    let shown: BTreeSet<&str> = list
        .iter()
        .filter_map(|id| id.strip_suffix(suffix.as_str()))
        .filter(|id| id.contains('.'))
        .collect();
    let missing: Vec<_> = expected.difference(&shown).collect();
    let unexpected: Vec<_> = shown.difference(&expected).collect();
    ensure!(
        missing.is_empty() && unexpected.is_empty(),
        "HTTP mode entities missing: {missing:?}, not expected: {unexpected:?}"
    );
    Ok((expected, info_note))
}

/// In HTTP mode, set the signal time to 0 and then to [`DEFAULT_SIGNAL_SECS`], and check the
/// entities after each change with [`check_http_entities`]. With 0 the driver does not read the
/// signal pages, so their sensors go away. `start` is the expected set before the changes.
/// `changes.signal_secs` gets the value at the start before the first change. It is `None` again
/// if the setup page has no signal field.
/// Returns the note and the expected set of the last change, `None` if no change was sent.
async fn signal_entities(
    ctx: &mut Ctx,
    start: &BTreeSet<&'static str>,
    changes: &mut HttpChanges,
) -> Result<(String, Option<BTreeSet<&'static str>>), Fail> {
    let config = read_config(ctx).await?;
    let first = signal_secs(config_device(ctx, &config)?);
    let address = ctx.opt.address.clone();
    let mut note = format!("signal time {first} s");
    changes.signal_secs = Some(first);
    let mut last = None;
    for secs in [0, DEFAULT_SIGNAL_SECS] {
        let values = SetupValues {
            telnet: Some(false),
            signal_poll_secs: Some(secs),
            ..SetupValues::default()
        };
        let missing = configure_with(ctx, &address, values)
            .await
            .map_err(|e| Fail::new(format!("signal time {secs} s: {e}")))?;
        if !missing.is_empty() {
            // The value was not sent.
            if secs == 0 {
                changes.signal_secs = None;
            }
            let _ = write!(
                note,
                ", {secs} s not sent: the setup page has no signal_poll_secs field"
            );
            return Ok((note, last));
        }
        let config = read_config(ctx).await?;
        let saved = signal_secs(config_device(ctx, &config)?);
        ensure!(
            saved == secs,
            "signal time {secs} s: config.json has {saved} s"
        );
        refresh_remote(ctx).await?;
        let (expected, _) = check_http_entities(ctx)
            .await
            .map_err(|e| Fail::new(format!("signal time {secs} s: {e}")))?;
        let gone: Vec<_> = start.difference(&expected).collect();
        let new: Vec<_> = expected.difference(start).collect();
        let _ = write!(
            note,
            ", {secs} s: {} entities, gone {gone:?}, new {new:?}",
            expected.len()
        );
        last = Some(expected);
    }
    wait_available(ctx, 20).await?;
    Ok((note, last))
}

/// Why the bass is not changed, or `None` if it may be changed. `tone` is the state of the tone
/// control switch, `dirac_off` is from [`dirac_off`]. The tone control and the Dirac filter are
/// not changed for the bass.
fn bass_skip(tone: &str, dirac_off: Option<bool>) -> Option<String> {
    if tone != "ON" {
        return Some(format!("the tone control is {tone:?}, not ON"));
    }
    match dirac_off {
        Some(true) => None,
        Some(false) => Some("a Dirac filter is on".to_owned()),
        None => Some("the Dirac filter is not known".to_owned()),
    }
}

/// True if the Dirac filter is off, `None` if it is not known. `receiver` is the filter of the
/// second connection, `select` the option of the Dirac filter select of the driver if it has one,
/// `supported` the Dirac setup option.
fn dirac_off(receiver: Option<DiracFilter>, select: Option<&str>, supported: bool) -> Option<bool> {
    match (receiver, select) {
        (Some(filter), _) => Some(filter == DiracFilter::Off),
        (None, Some("" | EMPTY)) => None,
        (None, Some(option)) => Some(option == DiracFilter::Off.label()),
        (None, None) => (!supported).then_some(true),
    }
}

/// A number entity value in whole dB, for example the bass level. The driver can send it as a
/// float, so it is rounded. `None` if it is not a finite number.
fn whole_db(value: &Value) -> Option<i64> {
    value
        .as_f64()
        .filter(|v| v.is_finite())
        .map(|v| v.round() as i64)
}

/// The bass level one `step` lower than `value`, or `None` if that is below `min`.
fn bass_lower(value: i64, step: i64, min: i64) -> Option<i64> {
    value.checked_sub(step).filter(|v| *v >= min)
}

/// The step and the lowest value of the bass number entity `bass` in whole dB, from its options.
/// Without the options: 1 and -6.
async fn bass_range(ctx: &mut Ctx, bass: &str) -> Result<(i64, i64), Fail> {
    let options = entity_list(ctx)
        .await?
        .into_iter()
        .find(|e| e["entity_id"] == bass)
        .map(|mut e| e["options"].take())
        .unwrap_or_default();
    let step = options["step"]
        .as_f64()
        .map_or(1, |s| (s.round() as i64).max(1));
    let min = options["min"].as_f64().map_or(-6, |m| m.round() as i64);
    Ok((step, min))
}

/// In HTTP mode, lower the bass one step and set it back. The driver must show the new value
/// in 2 s. Only with the tone control on and the Dirac filter off. The change and the set back are
/// watched with the start volume from [`start_volume`]; without it the bass is not changed. The
/// note also has what MultEQ and Dynamic EQ show. `expected` is the set of [`check_http_entities`].
async fn http_bass(ctx: &mut Ctx, expected: &BTreeSet<&'static str>) -> Result<String, Fail> {
    let key = ctx.key.clone();
    let shown = |kind: &str, attr: &str, ctx: &Ctx| {
        if expected.contains(kind) {
            ctx.client.text(&format!("{kind}.{key}"), attr)
        } else {
            "not offered".to_owned()
        }
    };
    // After a connect, the values can come a moment later. A missing value is reported below.
    let bass = format!("number.bass.{key}");
    let tone_id = format!("switch.tone_control.{key}");
    if expected.contains("number.bass") {
        let _ = ctx
            .client
            .wait_attr(&bass, "value", 10, |v| whole_db(v).is_some())
            .await;
    }
    if expected.contains("switch.tone_control") {
        let _ = ctx
            .client
            .wait_attr(&tone_id, "state", 10, |v| {
                v.as_str().is_some_and(|s| s == "ON" || s == "OFF")
            })
            .await;
    }
    let eq = format!(
        "MultEQ {:?}, Dynamic EQ {:?}",
        shown("select.multi_eq", "current_option", ctx),
        shown("switch.dynamic_eq", "state", ctx)
    );
    if !expected.contains("number.bass") {
        return Ok(format!("no bass over HTTP, {eq}"));
    }
    let tone = shown("switch.tone_control", "state", ctx);
    let select = expected.contains("select.dirac_filter").then(|| {
        ctx.client
            .text(&ctx.select("dirac_filter"), "current_option")
    });
    let config = read_config(ctx).await?;
    let supported = config_device(ctx, &config)?["is_dirac_supported"] == true;
    let off = dirac_off(oracle_dirac(ctx), select.as_deref(), supported);
    if let Some(why) = bass_skip(&tone, off) {
        return Ok(format!("bass not changed: {why}, {eq}"));
    }
    let (step, min) = bass_range(ctx, &bass).await?;
    let Some(start) = ctx.client.attr(&bass, "value").and_then(whole_db) else {
        return Ok(format!("bass has no value, {eq}"));
    };
    let Some(lower) = bass_lower(start, step, min) else {
        return Ok(format!("bass {start} dB is the lowest value, {eq}"));
    };
    let volume = match setting_start(ctx).await {
        Ok(volume) => volume,
        Err(e) if e.skip => return Ok(format!("bass not changed: {e}, {eq}")),
        Err(e) => return Err(e),
    };
    let begin = Instant::now();
    let waited = watched(
        ctx,
        volume,
        "while the bass was changed",
        async |ctx: &mut Ctx| {
            ctx.client
                .command_ok("number", &bass, "set_value", json!({ "value": lower }))
                .await?;
            ctx.client
                .wait_attr(&bass, "value", 2, |v| whole_db(v) == Some(lower))
                .await?;
            Ok(begin.elapsed().as_millis())
        },
    )
    .await;
    let result = with_rise(waited);
    let back = with_rise(
        watched_any(
            ctx,
            volume,
            "while the bass was set back",
            async |ctx: &mut Ctx| {
                tone_back(ctx, &tone_id, None, &bass, Some(start), result.is_err()).await
            },
        )
        .await,
    );
    let took = first_error(result, back)?;
    Ok(format!(
        "bass {start} -> {lower} dB in {took} ms, set back, {eq}"
    ))
}

/// The number of sources in the source list of the driver, read with `get_entity_states`. Reads
/// again until the media player is available with a source list and `done` takes the number, or
/// `secs` pass. Fails if the media player has no source list or is not available after 20 s more.
/// With `secs` 0 it returns the first number of a ready media player.
async fn source_count(
    ctx: &mut Ctx,
    secs: u64,
    done: impl Fn(usize) -> bool,
) -> Result<usize, Fail> {
    let mp = ctx.mp();
    let start = Instant::now();
    loop {
        ctx.client.refresh_states().await?;
        let count = ctx
            .client
            .attr(&mp, "source_list")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let state = ctx.client.text(&mp, "state");
        let ready = count > 0 && state != "UNAVAILABLE";
        let waited = start.elapsed();
        if ready && (done(count) || waited >= Duration::from_secs(secs)) {
            return Ok(count);
        }
        ensure!(
            waited < Duration::from_secs(secs + 20),
            "no source list: {count} sources, state {state}"
        );
        ctx.client.listen_ms(500).await?;
    }
}

/// Set the setup option "Show all sources" and check that `config.json` has it.
async fn set_show_all(ctx: &mut Ctx, on: bool) -> Result<(), Fail> {
    let address = ctx.opt.address.clone();
    let values = SetupValues {
        show_all_inputs: Some(on),
        ..SetupValues::default()
    };
    let missing = configure_with(ctx, &address, values).await?;
    ensure!(
        missing.is_empty(),
        "the setup page has no show_all_inputs field"
    );
    let config = read_config(ctx).await?;
    let saved = &config_device(ctx, &config)?["show_all_inputs"];
    ensure!(
        *saved == on,
        "show_all_inputs {on}: config.json has {saved}"
    );
    Ok(())
}

/// Time for the source list to change after a change of "Show all sources", in seconds.
const SHOW_ALL_SECS: u64 = 6;

/// Note of [`configure_options`] when the receiver has no source that is hidden.
const NO_HIDDEN_SOURCE: &str = "not tested: no hidden source";

/// The second connection shows a source that is not in use: the driver hides it unless "Show all
/// sources" is on. `false` without the second connection.
fn has_hidden_source(ctx: &Ctx) -> bool {
    ctx.oracle.as_ref().is_some_and(|oracle| {
        oracle.with_state(|state| hidden_source(state.device().sources.as_slice()))
    })
}

/// One of `sources` is not in use.
fn hidden_source(sources: &[SourceInfo]) -> bool {
    sources.iter().any(|s| s.in_use == Some(false))
}

/// Compare the numbers of sources with "Show all sources" on (`on`) and off (`off`). With a
/// hidden source (`hidden`), on must show more sources. Else it must show at least as many, and
/// the note ends with [`NO_HIDDEN_SOURCE`].
fn show_all_result(on: usize, off: usize, hidden: bool) -> Result<String, String> {
    let counts = format!("{on} sources with all sources shown, {off} without");
    match (hidden, on.cmp(&off)) {
        (true, std::cmp::Ordering::Greater) => Ok(counts),
        (true, _) => Err(format!(
            "{counts}, but the receiver has a source that is not in use"
        )),
        (false, std::cmp::Ordering::Less) => Err(counts),
        (false, _) => Ok(format!("{counts} ({NO_HIDDEN_SOURCE})")),
    }
}

/// Change the setup option "Show all sources" and check that the driver uses it without a restart.
/// If the second connection shows a source that is not in use, the source list must have more
/// sources with the option on than with it off; else at least as many, see [`show_all_result`].
/// The option is set back to the value of `config.json`, also after a failure.
pub async fn configure_options(ctx: &mut Ctx) -> Check {
    let config = read_config(ctx).await?;
    let start = config_device(ctx, &config)?["show_all_inputs"] == true;
    let before = source_count(ctx, 0, |_| true).await?;
    let hidden = has_hidden_source(ctx);
    let result = async {
        set_show_all(ctx, !start).await?;
        let after = source_count(ctx, SHOW_ALL_SECS, |n| n != before).await?;
        let (on, off) = if start {
            (before, after)
        } else {
            (after, before)
        };
        show_all_result(on, off, hidden).map_err(Fail::new)
    }
    .await;
    // Always set back, also after a failure.
    let undo = async {
        set_show_all(ctx, start).await?;
        let back = source_count(ctx, SHOW_ALL_SECS, |n| n == before).await?;
        ensure!(
            back == before,
            "{back} sources after the set back, {before} at the start"
        );
        Ok(())
    }
    .await;
    let note = first_error(result, undo)?;
    Ok(format!("{note}, set back to {start}"))
}

/// The backup of the menu shows the receivers as text, with the receiver of the checks. The restore
/// of the menu takes the backup. A backup that is the same as the stored receivers changes nothing:
/// the entities must be the same after it.
pub async fn backup_restore(ctx: &mut Ctx) -> Check {
    let key = ctx.key.clone();
    let ids = entity_ids(ctx).await?;
    let page = menu_action(ctx, "backup").await?;
    let backup = field_value(&page, BACKUP_FIELD)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| Fail::new(format!("no backup text: {page}")))?;
    let parsed: Value =
        serde_json::from_str(&backup).map_err(|e| Fail::new(format!("backup text: {e}")))?;
    ensure!(
        parsed
            .as_array()
            .is_some_and(|a| a.iter().any(|d| d["id"] == key.as_str())),
        "the backup has no receiver with the id {key}"
    );
    ctx.client.answer(json!({})).await?;
    ctx.client.setup_done(10).await?;

    let page = menu_action(ctx, "restore").await?;
    ensure!(
        field_ids(&page).iter().any(|f| f == BACKUP_FIELD),
        "restore page: {page}"
    );
    ctx.client.answer(json!({ BACKUP_FIELD: backup })).await?;
    ctx.client.setup_done(20).await?;
    refresh_remote(ctx).await?;
    let after = entity_ids(ctx).await?;
    ensure!(after == ids, "entities differ after the restore");
    wait_available(ctx, 20).await?;
    Ok(format!("backup of {} characters restored", backup.len()))
}

/// Configure an address that does not answer. The look-up of the driver often finds the receiver
/// again by its ids: if the receiver does not become unavailable in 20 s, the check passes when
/// the driver saved the old address again. Else a dimmer command is sent. The driver must answer
/// OK in less than 10 s and log that the command was not done (see [`wait_command_end`]). A done
/// command passes only if the driver found the receiver again by its id and saved its address. An
/// error answer or no end line fails the check. Then the address is configured again, and the
/// dimmer is set back to its start option. Without a known start option no dimmer command is
/// sent, so nothing needs a set back.
pub async fn unreachable(ctx: &mut Ctx) -> Check {
    ensure_on(ctx).await?;
    let mp = ctx.mp();
    let address = ctx.opt.address.clone();
    // The command below can change the dimmer, which is set back at the end.
    let old_dimmer = ctx.client.text(&ctx.select("dimmer"), "current_option");
    // The Dim command was sent: the set back is sent also if the driver shows the start option.
    let mut dim_sent = false;
    let result = async {
        // 192.0.2.0/24 is for documentation: nothing answers at [`UNUSED_ADDRESS`].
        configure(ctx, UNUSED_ADDRESS, None).await?;
        let down = ctx.client.wait_text(&mp, "state", 20, "UNAVAILABLE").await;
        if down.is_err() {
            ensure!(
                address_saved(ctx, &address).await?,
                "still available with an address that does not answer"
            );
            return Ok("the driver found the receiver again by its id".to_owned());
        }
        if old_dimmer.is_empty() || old_dimmer == EMPTY {
            return Ok(
                "unavailable, no dimmer command: the start dimmer option is not known".to_owned(),
            );
        }
        let select = ctx.select("dimmer");
        dim_sent = true;
        let sent = ctx.driver.log_size().await;
        let (response, took) = ctx
            .client
            .command(
                "select",
                &select,
                "select_option",
                json!({ "option": "Dim" }),
            )
            .await?;
        // Without a connection the driver answers OK and logs that the command was not done.
        ensure!(
            response["code"] == 200,
            "code {}, {}",
            response["code"],
            response["msg_data"]
        );
        ensure!(
            took < Duration::from_secs(10),
            "the command took {} ms",
            took.as_millis()
        );
        let Some(end) = wait_command_end(ctx, "select_option", sent).await? else {
            return Err(Fail::new(format!(
                "answered in {} ms, no end line in the driver log after {} s",
                took.as_millis(),
                COMMAND_END_WAIT.as_secs()
            )));
        };
        if end.kind != EndKind::Done {
            return Ok(format!(
                "unavailable, answered in {} ms, the driver logged {} ms later that the command \
                 was{} ({})",
                took.as_millis(),
                end.waited.as_millis(),
                end.kind.part(),
                end.reason
            ));
        }
        // The driver can find the receiver by its id while the command waits. It saves the
        // address a moment after the answer.
        ensure!(
            address_saved(ctx, &address).await?,
            "a command was done without a connection, and the address was not saved"
        );
        Ok(format!(
            "the driver found the receiver again by its id while the command waited {} ms",
            end.waited.as_millis()
        ))
    }
    .await;
    let restored = async {
        configure(ctx, &address, None).await?;
        wait_available(ctx, 60).await.map(drop)
    }
    .await;
    if let Err(e) = restored {
        if !dim_sent {
            return first_error(result, Err(e));
        }
        return Err(Fail::new(match result {
            Ok(_) => format!("dimmer not set back: {e}"),
            Err(body) => format!("{body}; dimmer not set back: {e}"),
        }));
    }
    let back = select_back(ctx, "dimmer", &old_dimmer, 6, dim_sent).await;
    first_error(result, back)
}

/// Wait up to 5 s until `config.json` has `address` for the receiver: the driver found the
/// receiver by its id and saved the address. The receiver address can be a host name, and the
/// driver can save one of its IP addresses.
async fn address_saved(ctx: &Ctx, address: &str) -> Result<bool, Fail> {
    let ips: Vec<IpAddr> = tokio::net::lookup_host((address, 0))
        .await
        .map(|addrs| addrs.map(|a| a.ip()).collect())
        .unwrap_or_default();
    for _ in 0..10 {
        let config = read_config(ctx).await?;
        if is_address(&config_device(ctx, &config)?["address"], address, &ips) {
            return Ok(true);
        }
        sleep(Duration::from_millis(500)).await;
    }
    Ok(false)
}

/// The `address` field of a configuration is `address`, or one of `ips`, the IP addresses of
/// `address`.
fn is_address(field: &Value, address: &str, ips: &[IpAddr]) -> bool {
    field.as_str().is_some_and(|field| {
        field == address || field.parse::<IpAddr>().is_ok_and(|ip| ips.contains(&ip))
    })
}

// ---------------------------------------------------------------- configuration file

async fn read_config(ctx: &Ctx) -> Result<Value, Fail> {
    let text = tokio::fs::read_to_string(ctx.driver.config_file()).await?;
    serde_json::from_str(&text).map_err(|e| Fail::new(format!("config.json: {e}")))
}

/// Fields of the file of the Python integration that the driver writes. `signal_poll_secs` is not a
/// field of the Python integration: it is not written while it has no value.
const PYTHON_FIELDS: [&str; 8] = [
    "id",
    "name",
    "address",
    "support_sound_mode",
    "show_all_inputs",
    "use_telnet",
    "is_denon",
    "is_dirac_supported",
];

/// The entry of the receiver in `config.json`.
fn config_device<'a>(ctx: &Ctx, config: &'a Value) -> Result<&'a Value, Fail> {
    config
        .as_array()
        .and_then(|a| a.iter().find(|d| d["id"] == ctx.key.as_str()))
        .ok_or_else(|| Fail::new("the receiver is not in config.json"))
}

/// Entities that have a value, with the query of the value and whether the Python integration
/// has them without telnet. The tuner, network favorite and tuner frequency entities have no
/// query: they come with telnet only.
const QUERIED: [(&str, Query, bool); 65] = {
    use Query as Q;
    [
        ("select.sound_mode", Q::SoundMode, true),
        ("select.input_source", Q::Source, true),
        ("select.reference_level_offset", Q::ReferenceLevel, true),
        ("select.dynamic_volume", Q::DynamicVolume, true),
        ("select.dimmer", Q::Dimmer, true),
        ("select.eco_mode", Q::Eco, true),
        ("select.monitor_output", Q::HdmiOutput, false),
        ("select.speaker_preset", Q::SpeakerPreset, false),
        ("select.picture_mode", Q::PictureMode, false),
        ("select.digital_codec", Q::DigitalCodec, false),
        ("select.dirac_filter", Q::DiracFilter, false),
        ("select.multi_eq", Q::MultEq, false),
        ("select.quick_select", Q::QuickSelect, false),
        ("select.bluetooth_output", Q::BluetoothTransmitter, false),
        ("sensor.volume_db", Q::Volume, true),
        ("sensor.volume_absolute", Q::Volume, true),
        ("sensor.sound_mode", Q::SoundMode, true),
        ("sensor.input_source", Q::Source, true),
        ("sensor.mute", Q::Mute, true),
        ("sensor.dimmer", Q::Dimmer, true),
        ("sensor.eco_mode", Q::Eco, true),
        ("sensor.sleep_timer", Q::Sleep, false),
        ("sensor.audio_delay", Q::AudioDelay, false),
        ("sensor.audio_signal", Q::AudioSignal, false),
        ("sensor.audio_sampling_rate", Q::SamplingRate, false),
        ("sensor.monitor_output", Q::HdmiOutput, false),
        ("sensor.video_hdmi_signal_in", Q::VideoInput, false),
        ("sensor.video_hdmi_signal_out", Q::VideoOutput, false),
        ("sensor.input_channels", Q::InputChannels, false),
        ("sensor.output_channels", Q::OutputChannels, false),
        ("sensor.max_resolution", Q::HdmiMaxResolution, false),
        ("sensor.hdr_input", Q::HdrFormat, false),
        ("sensor.hdr_output", Q::HdrFormat, false),
        ("sensor.pixel_depth_input", Q::PixelDepth, false),
        ("sensor.pixel_depth_output", Q::PixelDepth, false),
        ("sensor.max_frl_input", Q::MaxFrl, false),
        ("sensor.max_frl_output", Q::MaxFrl, false),
        ("sensor.colorspace_input", Q::ColorSpace, false),
        ("sensor.colorspace_output", Q::ColorSpace, false),
        ("sensor.picture_mode", Q::PictureMode, false),
        ("sensor.all_zone_stereo", Q::AllZoneStereo, false),
        ("sensor.digital_codec", Q::DigitalCodec, false),
        ("sensor.dirac_filter", Q::DiracFilter, false),
        ("sensor.pro_logic_mode", Q::ProLogicMode, false),
        ("sensor.surround_back_mode", Q::SurroundBackMode, false),
        ("sensor.front_height", Q::FrontHeight, false),
        ("sensor.dynamic_compression", Q::DynamicCompression, false),
        ("sensor.auto_flag_detect", Q::AutoFlagDetect, false),
        ("sensor.dialog_level_adjust", Q::DialogLevel, false),
        ("sensor.dialog_level", Q::DialogLevel, false),
        ("sensor.audyssey_dsx", Q::AudysseyDsx, false),
        ("sensor.stage_width", Q::StageWidth, false),
        ("sensor.stage_height", Q::StageHeight, false),
        ("sensor.height_gain", Q::HeightGain, false),
        ("sensor.insta_prevue", Q::InstaPrevue, false),
        ("sensor.bluetooth_level", Q::BluetoothLevel, false),
        ("sensor.sound_mode_category", Q::SoundModeCategory, false),
        ("switch.tone_control", Q::ToneControl, false),
        ("switch.dynamic_eq", Q::DynamicEq, false),
        ("switch.trigger_1", Q::Trigger, false),
        ("switch.trigger_2", Q::Trigger, false),
        ("switch.trigger_3", Q::Trigger, false),
        (
            "switch.bluetooth_transmitter",
            Q::BluetoothTransmitter,
            false,
        ),
        ("number.bass", Q::Bass, false),
        ("number.treble", Q::Treble, false),
    ]
};

/// The selects, sensors, switches and numbers in HTTP mode for the `info` of the receiver in
/// `config.json`, as ids without the key. With `info`, an entity comes if the receiver may have
/// the value and the HTTP poll (`Avr::update` and `Avr::refresh_signal_pages`, which also does the
/// read of `Avr::update_signal_and_settings`; with a signal time of 0 only
/// `Avr::update_signal_and_settings`) reads it. The sources in `missing` give no values.
/// Without `info`, the entities of the Python integration come. Dirac also needs the setup option,
/// and the quick select its first slot. An `info` that does not load counts as none, as in the
/// driver: the note says so.
fn http_entities(device: &Value) -> (BTreeSet<&'static str>, Option<String>) {
    use denon_marantz::{HttpReads, Info, MissingSources};
    let (mut info, note) = match serde_json::from_value::<Option<Info>>(device["info"].clone()) {
        Ok(info) => (info, None),
        Err(e) => (None, Some(format!("info in config.json not read: {e}"))),
    };
    // The file has no absent values in `info`: the driver uses the ones of the probe.
    if let Some(info) = &mut info {
        info.absent = serde_json::from_value(device["probe"]["absent"].clone()).unwrap_or_default();
    }
    let missing: MissingSources =
        serde_json::from_value(device["missing"].clone()).unwrap_or_default();
    // The reads of the HTTP mode, `POLL_READS` in the driver. A signal time of 0 does not read the
    // signal pages.
    let mut poll = HttpReads::UPDATE | HttpReads::SIGNAL_AND_SETTINGS;
    if device["signal_poll_secs"] != 0 {
        poll |= HttpReads::SIGNAL_PAGES;
    }
    let dirac = device["is_dirac_supported"] == true;
    let entities = QUERIED
        .iter()
        .filter(|(name, query, base)| {
            let setup = match *name {
                "select.dirac_filter" | "sensor.dirac_filter" => dirac,
                "select.quick_select" => {
                    info.as_ref().is_none_or(|i| quick_selects(i, device) >= 1)
                }
                _ => true,
            };
            let read = info.as_ref().map_or(*base, |info| {
                info.offers(*query) && info.http_reads_without(*query, missing).intersects(poll)
            });
            setup && read
        })
        .map(|(name, _, _)| *name)
        .collect();
    (entities, note)
}

pub async fn config_file(ctx: &mut Ctx) -> Check {
    let config = read_config(ctx).await?;
    let device = config_device(ctx, &config)?;
    let missing: Vec<_> = PYTHON_FIELDS
        .iter()
        .filter(|f| device.get(**f).is_none())
        .collect();
    ensure!(
        missing.is_empty(),
        "fields missing in config.json: {missing:?}"
    );
    // `mac` is missing on receivers that do not give it. `id_kind` is missing for the serial
    // number.
    let kind = ["receiver_type", "update_method", "serial"];
    let missing: Vec<_> = kind.iter().filter(|f| device.get(**f).is_none()).collect();
    ensure!(
        missing.is_empty(),
        "fields missing in config.json: {missing:?}"
    );
    let id_field = if device["id_kind"] == "mac" {
        "mac"
    } else {
        "serial"
    };
    ensure!(
        device[id_field] == device["id"],
        "id {} is not the {id_field} {}",
        device["id"],
        device[id_field]
    );
    Ok(format!(
        "id {} ({}), serial {}, mac {}, address {}, use_telnet {}, receiver_type {}, update_method {}, quick_select_count {}",
        device["id"],
        device["id_kind"],
        device["serial"],
        device["mac"],
        device["address"],
        device["use_telnet"],
        device["receiver_type"],
        device["update_method"],
        device["info"]["quick_select_count"]
    ))
}

/// After a start, the driver reads the web pages and the Sound group in the background: wait until
/// all entities show the values of the receiver.
async fn settle(ctx: &mut Ctx) -> Result<(), Fail> {
    wait_available(ctx, 20).await?;
    verify_all(ctx, 45)
        .await
        .map_err(|e| Fail::new(format!("45 s after the start: {e}")))
}

/// The configuration files that the driver moved away because it could not read them.
async fn bad_configs(ctx: &Ctx) -> Result<Vec<std::path::PathBuf>, Fail> {
    let mut entries = tokio::fs::read_dir(&ctx.driver.dir).await?;
    let mut found = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("config.json.bad-")
        {
            found.push(entry.path());
        }
    }
    Ok(found)
}

/// The device key and the configuration file of the driver after the base steps. A check can
/// change both, for example `python_config` and `unreachable`. [`after_stop`] sets them back.
pub struct Good {
    key: String,
    config: Vec<u8>,
}

impl Good {
    /// Read both now. `None` if the configuration file cannot be read or is not JSON.
    pub async fn read(ctx: &Ctx) -> Option<Self> {
        let config = tokio::fs::read(ctx.driver.config_file()).await.ok()?;
        serde_json::from_slice::<Value>(&config).ok()?;
        Some(Self {
            key: ctx.key.clone(),
            config,
        })
    }
}

/// Get the driver ready for the end steps after the checks were stopped with a signal. The stopped
/// check can leave the driver stopped, started without `RUST_LOG`, in a setup flow, in standby,
/// or with a changed configuration file or device key, and on systems other than unix a Ctrl-C
/// on a terminal goes to the driver process too. So the driver is stopped, the device key and the
/// configuration file of [`Ctx::good`] are set back (they are left as they are after a stop in
/// the base steps), and the driver is started with a new Remote connection. If a device key is
/// known, it then reads the entity states and waits until the receiver is available and the media
/// player shows the power of the receiver. Nothing is sent to the receiver here.
pub async fn after_stop(ctx: &mut Ctx) -> Result<(), Fail> {
    ctx.driver.stop().await;
    let file = match &ctx.good {
        Some(good) => {
            ctx.key.clone_from(&good.key);
            let path = ctx.driver.config_file();
            tokio::fs::write(&path, &good.config)
                .await
                .map_err(|e| Fail::new(format!("{} not set back: {e}", path.display())))
        }
        None => Ok(()),
    };
    let started = async {
        restart(ctx).await?;
        if ctx.key.is_empty() {
            return Ok(());
        }
        ctx.client.refresh_states().await?;
        wait_available(ctx, 20).await?;
        wait_power(ctx).await.map(drop)
    }
    .await;
    join_errors(file, started)
}

/// Start the driver again and connect a new Remote.
async fn restart(ctx: &mut Ctx) -> Result<(), Fail> {
    ctx.driver.start().await?;
    ctx.reconnect().await
}

/// Start the driver again without `RUST_LOG` and connect a new Remote.
async fn restart_plain(ctx: &mut Ctx) -> Result<(), Fail> {
    ctx.driver.start_with(false).await?;
    ctx.reconnect().await
}

/// The power that the media player must show after a start of the driver.
#[derive(Debug, PartialEq)]
enum ShownPower {
    /// An on state: `ON`, `PLAYING` or `PAUSED`.
    On,
    /// `OFF`.
    Off,
    /// Not known: no wait.
    Unknown,
}

/// What the media player must show for the power of the main zone from the second connection.
fn restart_wait(power: Option<Power>) -> ShownPower {
    match power {
        Some(Power::On) => ShownPower::On,
        Some(Power::Standby | Power::Off) => ShownPower::Off,
        _ => ShownPower::Unknown,
    }
}

/// Driver line at the end of a stop by SIGTERM.
const DRIVER_STOPPED: &str = "Stopped";

/// Start the driver again with the same configuration file. On unix the driver must stop by itself
/// after SIGTERM, with the [`DRIVER_STOPPED`] line and exit code 0. Right after the start the
/// driver must offer the same entities, because the Remote reads them when it connects. If the
/// second connection knows the power of the main zone, the media player must show it, and with the
/// main zone on, the entities must then show the values of the receiver. If the start fails, the
/// driver is started once more for the later steps.
pub async fn driver_restart(ctx: &mut Ctx) -> Check {
    let ids = entity_ids(ctx).await?;
    let mark = ctx.driver.log_size().await;
    let exit = ctx.driver.stop().await;
    // Read before the start: the new driver writes to the same log.
    let stopped_line = ctx
        .driver
        .log_from(mark)
        .await
        .driver_lines()
        .any(|l| l.message == DRIVER_STOPPED);
    let start = Instant::now();
    if let Err(e) = restart(ctx).await {
        // Start once more, else all later steps fail without a driver.
        let again = restart(ctx)
            .await
            .map_err(|e| Fail::new(format!("second start: {e}")));
        return first_error(Err(e), again);
    }
    same_ids(&ids, &entity_ids(ctx).await?, "after the restart")?;
    subscribe_all(ctx).await?;
    if cfg!(unix) {
        ensure!(
            exit.is_some_and(|e| e.success()),
            "the driver did not end by itself with exit code 0 after SIGTERM: {exit:?}"
        );
        ensure!(
            stopped_line,
            "no {DRIVER_STOPPED:?} line in the driver log after SIGTERM"
        );
    }
    // `verify_all` in `settle` takes every state that is not on for a main zone in standby or
    // off: the media player must show OFF then, so it is checked here. For a main zone that is
    // on, this wait gives a clear error text.
    let power = ctx
        .oracle
        .as_ref()
        .and_then(|oracle| oracle.state().zone(Zone::Main).power);
    let mp = ctx.mp();
    match restart_wait(power) {
        ShownPower::On => {
            ctx.client
                .wait_attr(&mp, "state", 20, |v| v.as_str().is_some_and(is_on))
                .await
                .map_err(|e| {
                    Fail::new(format!(
                        "the receiver is on, the driver does not show it: {e}"
                    ))
                })?;
        }
        ShownPower::Off => {
            ctx.client
                .wait_text(&mp, "state", 20, "OFF")
                .await
                .map_err(|e| {
                    Fail::new(format!(
                        "the receiver is off, the driver does not show it: {e}"
                    ))
                })?;
        }
        ShownPower::Unknown => {}
    }
    settle(ctx).await?;
    let compared = if ctx.oracle.is_none() || receiver_off(ctx) {
        ", values not compared"
    } else {
        ""
    };
    Ok(format!(
        "{} entities, settled {} ms after the start{compared}",
        ids.len(),
        start.elapsed().as_millis()
    ))
}

/// Time between two toggles of `start_commands`.
const START_SEND_GAP: Duration = Duration::from_secs(2);

/// Number of toggles of `start_commands`: 26 s with [`START_SEND_GAP`].
const START_SENDS: u32 = 13;

/// How long `start_commands` watches for late changes after the last toggle.
const START_LATE_WAIT: Duration = Duration::from_secs(10);

/// The dimmer that the driver shows and the dimmer that the second connection has.
fn dimmers(ctx: &Ctx, sensor: &str) -> (String, String) {
    let receiver = ctx.oracle.as_ref().map_or_else(String::new, |oracle| {
        format!("{:?}", oracle.with_state(|state| state.device().dimmer))
    });
    (ctx.client.text(sensor, "value"), receiver)
}

/// Read events until `until` and add a line for each change of [`dimmers`] to `lines`.
async fn watch_dimmers(
    ctx: &mut Ctx,
    sensor: &str,
    until: Instant,
    zero: Instant,
    last: &mut (String, String),
    lines: &mut Vec<String>,
) -> Result<(), Fail> {
    while Instant::now() < until {
        ctx.client.listen_ms(20).await?;
        let now = dimmers(ctx, sensor);
        if now.0 != last.0 {
            lines.push(start_line(zero, format_args!("sensor: {}", now.0)));
        }
        if now.1 != last.1 {
            lines.push(start_line(zero, format_args!("receiver: {}", now.1)));
        }
        *last = now;
    }
    Ok(())
}

/// A line of `start_commands`, with the time of day and the time since `zero`. It is also shown.
fn start_line(zero: Instant, what: impl std::fmt::Display) -> String {
    let line = format!(
        "{} +{} ms {what}",
        jiff::Timestamp::now(),
        zero.elapsed().as_millis()
    );
    crate::say(&line);
    line
}

/// Measure commands in the start phase of the driver. Runs only with `--only start_commands`.
/// The driver is started again, and from its connect line on, `DIMMER_TOGGLE` is sent with the
/// remote entity every [`START_SEND_GAP`], [`START_SENDS`] times. The note has a line for each
/// toggle (with the answer code and time), for each change of the dimmer sensor and for each
/// change of the dimmer on the second connection. Nothing is checked. The dimmer is set back to
/// its start option, also after a failure. Skips if the start dimmer option is not known.
pub async fn start_commands(ctx: &mut Ctx) -> Check {
    ensure_on(ctx).await?;
    wait_start_ended(ctx).await?;
    let remote = ctx.remote();
    let sensor = ctx.sensor("dimmer");
    let old = ctx.client.text(&ctx.select("dimmer"), "current_option");
    if old.is_empty() || old == EMPTY {
        return Err(Fail::skip("the start dimmer option is not known"));
    }
    let mark = ctx.driver.log_size().await;
    ctx.driver.stop().await;
    let mut lines = Vec::new();
    let result = async {
        restart(ctx).await?;
        subscribe_all(ctx).await?;
        let wait = Instant::now();
        while !ctx.driver.log_from(mark).await.driver_has(CONNECTED_LINE) {
            ensure!(
                wait.elapsed() < Duration::from_secs(30),
                "no connect line of the driver in 30 s"
            );
            ctx.client.listen_ms(20).await?;
        }
        let zero = Instant::now();
        let mut last = dimmers(ctx, &sensor);
        lines.push(start_line(
            zero,
            format_args!("connected, sensor: {}, receiver: {}", last.0, last.1),
        ));
        for n in 1..=START_SENDS {
            let sent = Instant::now();
            let (response, took) = ctx
                .client
                .command(
                    "remote",
                    &remote,
                    "send_cmd",
                    json!({ "command": "DIMMER_TOGGLE" }),
                )
                .await?;
            lines.push(start_line(
                zero,
                format_args!(
                    "toggle {n}: code {} after {} ms",
                    response["code"],
                    took.as_millis()
                ),
            ));
            let until = sent + START_SEND_GAP;
            watch_dimmers(ctx, &sensor, until, zero, &mut last, &mut lines).await?;
        }
        let until = Instant::now() + START_LATE_WAIT;
        watch_dimmers(ctx, &sensor, until, zero, &mut last, &mut lines).await
    }
    .await;
    let undo = async {
        wait_start_ended(ctx).await?;
        set_option(ctx, "dimmer", &old, 10).await
    }
    .await;
    first_error(result, undo)?;
    Ok(format!("\n  {}", lines.join("\n  ")))
}

/// File of `ucr-integration` with the log level that was chosen in the setup. There is no file
/// while the default level is chosen.
const LEVEL_FILE: &str = "log_level.json";

/// The menu action of `ucr-integration` for the log level page.
const LOG_LEVEL_ACTION: &str = "log_level";

/// The choice on the log level page.
const LOG_LEVEL_FIELD: &str = "uc.log_level";

/// Value of the log level page: debug for the targets of the driver.
const DRIVER_DEBUG: &str = "driver:debug";

/// Target of the lines of `ucr-integration`. The driver names it as one of its targets.
const UCR_TARGET: &str = "ucr_integration";

/// Number of debug lines of the driver, of the library and of `ucr-integration` in `log`.
fn debug_counts(log: &LogText) -> (usize, usize, usize) {
    log.entries()
        .filter(|l| l.level == "DEBUG")
        .fold((0, 0, 0), |(driver, library, ucr), l| {
            let is_ucr = l.target == UCR_TARGET
                || l.target
                    .strip_prefix(UCR_TARGET)
                    .is_some_and(|rest| rest.starts_with("::"));
            (
                driver + usize::from(l.is_driver()),
                library + usize::from(l.is_library()),
                ucr + usize::from(is_ucr),
            )
        })
}

/// Make the driver talk to the receiver: the Remote goes to standby and wakes up, so the driver
/// closes its connection and opens it again. Nothing that changes the receiver is sent. The
/// wake-up is sent also when the standby failed.
async fn standby_and_wake(ctx: &mut Ctx) -> Result<(), Fail> {
    let from = ctx.driver.line_end().await;
    let asleep = async {
        ctx.client.send_event("enter_standby").await?;
        wait_status(ctx, from, "Disconnected", Duration::from_secs(5))
            .await
            .map(drop)
    }
    .await;
    first_error(asleep, wake_again(ctx).await)
}

/// The note about the library debug lines after debug was chosen for the driver: `library` lines
/// in the time in which the driver had to connect again, with the result `traffic` of that
/// connect. Error if the driver connected again and the library logged no debug line. If it did
/// not connect again, the library had no reason to log: the note says that this is not tested. If
/// the library logged lines and `traffic` is an error, the note has the error.
fn library_note(library: usize, traffic: Result<(), Fail>) -> Result<String, String> {
    match (library, traffic) {
        (0, Ok(())) => Err(
            "no debug lines of the library after debug was chosen and the driver connected again"
                .to_owned(),
        ),
        (0, Err(e)) => Ok(format!(
            "library debug lines not tested: the driver did not connect again ({e})"
        )),
        (count, Ok(())) => Ok(format!("{count} library debug lines")),
        (count, Err(e)) => Ok(format!(
            "{count} library debug lines (standby and wake-up failed: {e})"
        )),
    }
}

/// Choose `level` on the log level page of the setup.
async fn save_log_level(ctx: &mut Ctx, level: &str) -> Result<(), Fail> {
    let page = menu_action(ctx, LOG_LEVEL_ACTION).await?;
    ensure!(
        field_ids(&page).iter().any(|f| f == LOG_LEVEL_FIELD),
        "log level page without {LOG_LEVEL_FIELD}: {page}"
    );
    ctx.client.answer(json!({ LOG_LEVEL_FIELD: level })).await?;
    ctx.client.setup_done(20).await
}

/// Write `before` back to the file at `path`. `None` removes the file, because there was none
/// before.
async fn restore_file(path: &std::path::Path, before: Option<&[u8]>) -> Result<(), Fail> {
    match before {
        Some(bytes) => tokio::fs::write(path, bytes).await,
        None => match tokio::fs::remove_file(path).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
    .map_err(|e| Fail::new(format!("{} not set back: {e}", path.display())))
}

/// Start the driver with no chosen log level, then choose debug for the driver on the log level
/// page. The driver starts without `RUST_LOG` and `UC_LOG_LEVEL`. With debug chosen, the driver,
/// the library and `ucr-integration` must write debug lines, as the driver names them as its
/// targets. The library logs only when it talks to the receiver, so the driver is made to connect
/// again with [`standby_and_wake`], see [`library_note`].
async fn debug_log_checks(ctx: &mut Ctx, level_file: &std::path::Path) -> Check {
    ctx.driver.stop().await;
    restore_file(level_file, None).await?;
    restart_plain(ctx).await?;
    entity_ids(ctx).await?;

    save_log_level(ctx, DRIVER_DEBUG).await?;
    let mark = ctx.driver.log_size().await;
    let traffic = standby_and_wake(ctx).await;
    let (driver, library, ucr) = debug_counts(&ctx.driver.log_from(mark).await);
    ensure!(
        driver > 0 && ucr > 0,
        "{driver} driver and {ucr} ucr-integration debug lines after debug was chosen"
    );
    let library = library_note(library, traffic).map_err(Fail::new)?;
    Ok(format!(
        "with debug chosen: {driver} driver, {ucr} ucr-integration debug lines, {library}"
    ))
}

/// The log level page of the setup. The driver of the other checks gets `RUST_LOG`. At the end,
/// on all paths, the level file is set back and the driver is started again with `RUST_LOG`.
pub async fn debug_log(ctx: &mut Ctx) -> Check {
    let level_file = ctx.driver.dir.join(LEVEL_FILE);
    let before = match tokio::fs::read(&level_file).await {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let result = debug_log_checks(ctx, &level_file).await;
    ctx.driver.stop().await;
    let file = restore_file(&level_file, before.as_deref()).await;
    let started = async {
        // Start once more, else all later steps fail without a driver. A failed first start is
        // still a failure.
        let first = match restart(ctx).await {
            Err(e) => {
                restart(ctx)
                    .await
                    .map_err(|again| Fail::new(format!("{e}; second start: {again}")))?;
                Err(e)
            }
            Ok(()) => Ok(()),
        };
        let ready = async {
            subscribe_all(ctx).await?;
            wait_available(ctx, 20).await?;
            wait_power(ctx).await.map(drop)
        }
        .await;
        join_errors(first, ready)
    }
    .await;
    first_error(result, join_errors(file, started))
}

/// The file of the Python integration with the fields that the driver writes (`PYTHON_FIELDS`), and
/// the serial number is the id. The driver must keep the serial number as the key and add the MAC
/// address and the serial number.
pub async fn python_config(ctx: &mut Ctx) -> Check {
    let ids = entity_ids(ctx).await?;
    let good = tokio::fs::read_to_string(ctx.driver.config_file()).await?;
    let config = read_config(ctx).await?;
    let device = config_device(ctx, &config)?;
    if device["use_telnet"] == false {
        return Err(Fail::skip("HTTP mode: the driver does not probe"));
    }
    let serial = device["serial"]
        .as_str()
        .ok_or_else(|| Fail::new("config.json has no serial number"))?
        .to_owned();
    let mac = device["mac"].clone();
    // The setup option "Receiver has a tuner" is not in the file of the Python integration. Without
    // it, `has_tuner` decides, and the driver finds it again at the connect: the tuner entities can
    // come or go.
    let tuner_differs = has_tuner(device) != (device["has_tuner"] != false);
    let mut python = serde_json::Map::new();
    for field in PYTHON_FIELDS {
        if let Some(value) = device.get(field) {
            python.insert(field.to_owned(), value.clone());
        }
    }
    python.insert("id".to_owned(), json!(serial));
    // The same entities with the serial number as the key.
    let mac_key = std::mem::replace(&mut ctx.key, serial.clone());
    let expected: BTreeSet<String> = ids
        .iter()
        .map(|id| {
            id.strip_suffix(mac_key.as_str())
                .map_or_else(|| id.clone(), |kind| format!("{kind}{serial}"))
        })
        .collect();
    ctx.driver.stop().await;
    let result = async {
        tokio::fs::write(ctx.driver.config_file(), json!([python]).to_string()).await?;
        restart(ctx).await?;
        // Right after the start the receiver may not be read yet: the driver can offer more
        // entities.
        let before = entity_ids(ctx).await?;
        // A Python configuration has no learned values: these numbers come after the receiver
        // reports the levels of subwoofer 2 to 4 or answers the query of the number.
        const LEARNED: [&str; 7] = [
            "number.subwoofer_2_level.",
            "number.subwoofer_3_level.",
            "number.subwoofer_4_level.",
            "number.center_level.",
            "number.dialog_control.",
            "number.lfe_level.",
            "number.bass_sync.",
        ];
        let missing: Vec<_> = expected
            .difference(&before)
            .filter(|id| !LEARNED.iter().any(|kind| id.starts_with(kind)))
            .collect();
        ensure!(
            missing.is_empty(),
            "entities missing with the key {serial}: {missing:?}"
        );
        subscribe_all(ctx).await?;
        let state = wait_available(ctx, 20).await?;
        // The driver saves the ids off its main thread.
        let end = Instant::now() + Duration::from_secs(5);
        let saved = loop {
            let config = read_config(ctx).await?;
            let device = config_device(ctx, &config)?.clone();
            if device.get("mac").is_some() || Instant::now() > end {
                break device;
            }
            sleep(Duration::from_millis(100)).await;
        };
        ensure!(
            saved["mac"] == mac && saved["serial"] == serial.as_str(),
            "ids not added: serial {}, mac {}",
            saved["serial"],
            saved["mac"]
        );
        ensure!(
            saved.get("id_kind").is_none(),
            "id_kind {} written for a serial number key",
            saved["id_kind"]
        );
        // A Python configuration has no probe: until the driver stores its own, it offers the
        // entities of values that the receiver does not have.
        let end = Instant::now() + Duration::from_secs(PROBE_WAIT_SECS);
        loop {
            let config = read_config(ctx).await?;
            if !config_device(ctx, &config)?["probe"].is_null() {
                break;
            }
            ensure!(Instant::now() < end, "the driver saved no probe");
            sleep(Duration::from_secs(1)).await;
        }
        // After the read, the entities follow what the receiver lists.
        let end = Instant::now() + Duration::from_secs(10);
        let tuner = |id: &&String| tuner_differs && id.contains(".tuner_");
        let after = loop {
            let ids = entity_ids(ctx).await?;
            let same = ids.symmetric_difference(&expected).all(|id| tuner(&id));
            if same || Instant::now() > end {
                break ids;
            }
            sleep(Duration::from_millis(200)).await;
        };
        let missing: Vec<_> = expected
            .difference(&after)
            .filter(|id| !tuner(id))
            .collect();
        let other: Vec<_> = after
            .difference(&expected)
            .filter(|id| !tuner(id))
            .collect();
        ensure!(
            missing.is_empty() && other.is_empty(),
            "entities differ after the read with the key {serial}: missing {missing:?}, not expected {other:?}"
        );
        Ok(format!(
            "same {} entities with the key {serial} ({} tuner entities differ), state {state}, mac {} added",
            expected.len(),
            after.symmetric_difference(&expected).count(),
            saved["mac"]
        ))
    }
    .await;
    ctx.key = mac_key;
    let undo = config_back(ctx, good).await;
    first_error(result, undo)
}

/// Stop the driver, write the saved configuration file `good` and start the driver again.
async fn config_back(ctx: &mut Ctx, good: String) -> Result<(), Fail> {
    ctx.driver.stop().await;
    tokio::fs::write(ctx.driver.config_file(), good).await?;
    restart(ctx).await?;
    subscribe_all(ctx).await?;
    settle(ctx).await
}

/// Name of the receiver that is added but not used.
const UNUSED_NAME: &str = "Unused receiver";
/// Address of the receiver that is added but not used, and of the receiver in `unreachable`. It
/// is a documentation address: nothing answers there.
const UNUSED_ADDRESS: &str = "192.0.2.1";

/// Id of the receiver that is added but not used.
const UNUSED_ID: &str = "0000000000F1";

/// Part of the driver line when a receiver without subscribed entities is disconnected. The id of
/// the receiver comes before it.
const NOT_IN_USE_LINE: &str = "] not used by an awake Remote, disconnecting";

/// A second receiver without subscribed entities is not connected. It connects once an entity
/// is subscribed, and disconnects when the last one is unsubscribed.
pub async fn unused_receiver(ctx: &mut Ctx) -> Check {
    let good = tokio::fs::read_to_string(ctx.driver.config_file()).await?;
    let mut config = read_config(ctx).await?;
    let mut unused = config_device(ctx, &config)?.clone();
    unused["id"] = json!(UNUSED_ID);
    unused["id_kind"] = json!("mac");
    unused["mac"] = json!(UNUSED_ID);
    unused["serial"] = json!("UNUSED000001");
    unused["name"] = json!(UNUSED_NAME);
    unused["address"] = json!(UNUSED_ADDRESS);
    config
        .as_array_mut()
        .ok_or_else(|| Fail::new("config.json is not a list"))?
        .push(unused);
    ctx.driver.stop().await;
    // The driver is stopped, so the log does not grow.
    let from = ctx.driver.log_size().await;
    let result = async {
        tokio::fs::write(ctx.driver.config_file(), config.to_string()).await?;
        ctx.driver.start().await?;
        ctx.client = crate::ws::Client::connect(ctx.driver.port).await?;
        let ids = entity_ids(ctx).await?;
        let (used, other): (Vec<String>, Vec<String>) =
            ids.into_iter().partition(|id| id.ends_with(ctx.key.as_str()));
        ensure!(!other.is_empty(), "no entities of the unused receiver");
        ctx.client
            .request_ok("subscribe_events", json!({ "entity_ids": used }))
            .await?;
        ctx.client.send_event("connect").await?;
        ctx.client.refresh_states().await?;
        wait_available(ctx, 20).await?;
        ctx.client.listen(3).await?;
        // The name in brackets starts the lines of its actor. The entity list holds the name
        // without brackets. The library lines have the address in their fields or spans, so the
        // whole line of all targets counts.
        let name = format!("[{UNUSED_NAME}]");
        let tried = |log: &LogText| {
            log.entries()
                .any(|l| l.line.contains(UNUSED_ADDRESS) || l.message.contains(&name))
        };
        ensure!(
            !tried(&ctx.driver.log_from(from).await),
            "the unused receiver was connected"
        );
        // A subscribed entity makes it used.
        let from = ctx.driver.log_size().await;
        let one = other[0].clone();
        ctx.client
            .request_ok("subscribe_events", json!({ "entity_ids": [one] }))
            .await?;
        ctx.client.listen(2).await?;
        ensure!(
            tried(&ctx.driver.log_from(from).await),
            "no connect after the subscribe"
        );
        let from = ctx.driver.log_size().await;
        ctx.client
            .request_ok("unsubscribe_events", json!({ "entity_ids": [one] }))
            .await?;
        ctx.client.listen(1).await?;
        let log = ctx.driver.log_from(from).await;
        ensure!(
            log.driver_has(&format!("[{UNUSED_ID}{NOT_IN_USE_LINE}")),
            "no disconnect after the unsubscribe"
        );
        Ok("not connected without subscriptions; connected after a subscribe, disconnected after the unsubscribe".to_owned())
    }
    .await;
    let undo = config_back(ctx, good).await;
    first_error(result, undo)
}

pub async fn broken_config(ctx: &mut Ctx) -> Check {
    let good = tokio::fs::read_to_string(ctx.driver.config_file()).await?;
    ctx.driver.stop().await;
    let result = async {
        tokio::fs::write(ctx.driver.config_file(), "[{\"broken\": ").await?;
        // Without a receiver the driver needs a setup: it does not give entities.
        ctx.driver.start().await?;
        ctx.client = crate::ws::Client::connect(ctx.driver.port).await?;
        ctx.client
            .request_ok("get_driver_version", Value::Null)
            .await?;
        ensure!(ctx.driver.alive(), "the driver ended");
        let moved = bad_configs(ctx).await?.len();
        ensure!(moved == 1, "{moved} moved files");
        Ok("the driver runs, the file was moved".to_owned())
    }
    .await;
    ctx.driver.stop().await;
    for path in bad_configs(ctx).await.unwrap_or_default() {
        let _ = tokio::fs::remove_file(path).await;
    }
    let undo = config_back(ctx, good).await;
    first_error(result, undo)
}

// ---------------------------------------------------------------- end

/// Set the power and the mute state back to the start. A receiver that was off is switched off;
/// nothing is sent if [`off_like_start`] says so, after the waiting events are read. After the
/// `off` command, [`main_zone_goes_off`] must see the main zone go off.
/// A receiver that was on is switched on if it is off. With the second connection, the volume is
/// lowered to the start volume (not above [`MAX_VOLUME`]) first, then the mute state is set back;
/// an unmute goes through [`unmute_safely`] with the start volume. [`volume_answer`] runs first,
/// unless the second connection says that the main zone is off or in standby. Does nothing without
/// a device key (set by `entities`), and does not switch on without the start values (read by
/// `states`), without the second connection, or while the mute guard holds its mute (see
/// [`power_on`]): then the receiver stays off and the skip tells the owner why.
pub async fn restore_power(ctx: &mut Ctx) -> Check {
    if ctx.key.is_empty() {
        return Ok("no device key, nothing to do".into());
    }
    let mp = ctx.mp();
    if !ctx.was_on {
        // The client has the state of its last read: read the waiting events first.
        ctx.client.listen_ms(300).await?;
        let power = ctx
            .oracle
            .as_ref()
            .and_then(|oracle| oracle.with_state(|state| state.zone(Zone::Main).power));
        if off_like_start(&ctx.client.text(&mp, "state"), power) {
            return Ok("the receiver is off, like at the start".into());
        }
        switch_off(ctx).await?;
        main_zone_goes_off(ctx).await?;
        return Ok("the receiver is off again, like at the start".into());
    }
    let Some((muted, volume)) = ctx.start.as_ref().map(|s| (s.muted, s.volume)) else {
        return Ok(
            "no start values (the states step did not read them), nothing is set back".into(),
        );
    };
    let mut notes: Vec<String> = Vec::new();
    ctx.client.listen_ms(300).await?;
    let mut errors = Ok(());
    // While the main zone is off or in standby, the volume query gets no answer, and the retries
    // take `VOLUME_RETRY` or more. An unknown power, for example right after a network restart,
    // still gets the retries: the receiver can answer late.
    if !main_zone_off(ctx) {
        notes.extend(volume_answer(ctx).await);
    }
    if !is_on(&ctx.client.text(&mp, "state")) || receiver_off(ctx) {
        let on = on_again(ctx, volume).await;
        if on.as_ref().is_err_and(|e| e.skip) {
            return on.map(|()| String::new());
        }
        if on.is_ok() {
            notes.push("the receiver is on again, like at the start".into());
        }
        errors = on;
    } else if ctx.oracle.is_some() {
        errors = lower_volume(ctx, volume).await.map(|_| ());
    }
    // The driver or the second connection can show another mute state.
    let receiver_muted = ctx
        .oracle
        .as_ref()
        .and_then(|oracle| oracle.state().zone(Zone::Main).muted);
    if muted.is_none() {
        notes.push("the mute state at the start is not known, it is not set back".into());
    }
    if let Some(muted) = muted
        && (ctx.client.attr(&mp, "muted") != Some(&json!(muted))
            || receiver_muted.is_some_and(|m| m != muted))
    {
        let mute = set_muted(ctx, muted, volume, true).await;
        if mute.is_ok() {
            notes.push(
                if muted {
                    "muted again"
                } else {
                    "unmuted again"
                }
                .into(),
            );
        }
        errors = join_errors(errors, mute);
    }
    errors.map(|()| notes.join(", "))
}

/// Wait at most [`POWER_OFF_SECS`] until the second connection does not say that the main zone
/// is on. The events of the driver are read in that time. Does nothing without that connection.
async fn main_zone_goes_off(ctx: &mut Ctx) -> Result<(), Fail> {
    let deadline = Instant::now() + Duration::from_secs(POWER_OFF_SECS);
    while ctx.oracle.as_ref().is_some_and(Oracle::main_on) {
        ensure!(
            Instant::now() < deadline,
            "the receiver is still on {POWER_OFF_SECS} s after the off command"
        );
        ctx.client.listen_ms(200).await?;
    }
    Ok(())
}

/// Switch the receiver off with the driver and wait until the driver shows `OFF`.
async fn switch_off(ctx: &mut Ctx) -> Result<(), Fail> {
    let mp = ctx.mp();
    ctx.client
        .command_ok("media_player", &mp, "off", json!({}))
        .await?;
    ctx.client.wait_text(&mp, "state", 15, "OFF").await?;
    sleep(Duration::from_millis(200)).await;
    Ok(())
}

/// Time in which [`restore_power`] starts new volume queries. Right after a
/// network restart the receiver can answer late.
const VOLUME_RETRY: Duration = Duration::from_secs(30);

/// Ask the receiver for the volume until it answers. A new query starts only within
/// [`VOLUME_RETRY`], and each query waits for its answer. Gives a note if it answered only after
/// more than one query, or not at all. Does nothing without the second connection.
async fn volume_answer(ctx: &Ctx) -> Option<String> {
    let oracle = ctx.oracle.as_ref()?;
    let start = Instant::now();
    let mut tries = 0u32;
    loop {
        tries += 1;
        match oracle.fresh_volume().await {
            Ok(_) if tries == 1 => return None,
            Ok(_) => {
                return Some(format!(
                    "the receiver answered the volume query after {tries} queries"
                ));
            }
            Err(e) if start.elapsed() >= VOLUME_RETRY => {
                return Some(format!("no volume after {tries} queries: {e}"));
            }
            Err(_) => sleep(Duration::from_secs(1)).await,
        }
    }
}

/// The panic line of the driver log and the line after it, which holds the panic message. A
/// panic line has no log line start, so the raw text is read.
fn panic_line(log: &LogText) -> Option<String> {
    let mut lines = log.raw().lines();
    let line = lines.find(|l| l.starts_with("thread '") && l.contains(" panicked at "))?;
    Some(match lines.next() {
        Some(message) => format!("{line} {message}"),
        None => line.to_owned(),
    })
}

/// The lines of all targets at `level` in `log`.
fn level_lines<'a>(log: &'a LogText, level: &str) -> Vec<LogLine<'a>> {
    log.entries().filter(|l| l.level == level).collect()
}

/// Part of the driver line at ERROR for a broken config file.
const MOVED_LINE: &str = "The file was moved to";

/// The WARN lines that the checks cause on purpose: the target, a part of the message, and why
/// the line is expected.
const EXPECTED_WARNINGS: [(&str, &str, &str); 1] = [
    // `unreachable`, `address_lookup` and `unused_receiver` use the documentation address
    // `UNUSED_ADDRESS`, where nothing answers.
    (
        "uc_intg_denonmarantz::device::actor::connect",
        "] connect failed: ",
        "a check uses an address where nothing answers",
    ),
];

/// Why `line` is expected, see [`EXPECTED_WARNINGS`]. `None` for an unknown line.
fn expected_warning(line: &LogLine) -> Option<&'static str> {
    EXPECTED_WARNINGS
        .iter()
        .find(|(target, part, _)| line.target == *target && line.message.contains(part))
        .map(|&(_, _, why)| why)
}

pub async fn log(ctx: &mut Ctx) -> Check {
    let text = ctx.driver.log_text().await;
    // The broken file check causes one ERROR line.
    let errors: Vec<LogLine> = level_lines(&text, "ERROR")
        .into_iter()
        .filter(|l| !(l.is_driver() && l.message.contains(MOVED_LINE)))
        .collect();
    let (expected, unknown): (Vec<LogLine>, Vec<LogLine>) = level_lines(&text, "WARN")
        .into_iter()
        .partition(|l| expected_warning(l).is_some());
    for line in &errors {
        crate::out(format_args!("      {}", line.line));
    }
    for line in &expected {
        let why = expected_warning(line).unwrap_or_default();
        crate::out(format_args!("      expected ({why}): {}", line.line));
    }
    if let Some(line) = panic_line(&text) {
        return Err(Fail::new(format!(
            "the driver panicked: {line}; {} ERROR lines in the log",
            errors.len()
        )));
    }
    ensure!(errors.is_empty(), "{} ERROR lines in the log", errors.len());
    // A command that is sent while the receiver is not connected, or that gets no answer in
    // time, gives a WARN line of an unknown kind. Without an answer, without a terminal, or
    // after an error of the prompt (for example a closed WebSocket), the unknown lines do not
    // fail the check.
    let mut note = String::new();
    if !unknown.is_empty() {
        crate::out("      WARN lines of an unknown kind:");
        for line in &unknown {
            crate::out(format_args!("      {}", line.line));
        }
        let kind = Ask::Question {
            yes: "all are expected",
            no: "one is not expected",
            skip: "do not check them",
        };
        let question = "Is each WARN line above from a check that was expected to warn?";
        match ask(ctx, kind, question).await {
            Ok(Answer::NoTerminal) => {
                note = " (not checked by the owner: no terminal)".to_owned();
            }
            Ok(answer) => {
                ensure!(
                    answer != Answer::No,
                    "the owner found an unexpected WARN line in {} unknown warnings",
                    unknown.len()
                );
                let said = match answer {
                    Answer::Skip => "not checked",
                    Answer::NoInput => "no answer, the input ended",
                    _ => "all expected",
                };
                note = format!(" (owner: {said})");
            }
            Err(e) => note = format!(" (not checked by the owner: {e})"),
        }
    }
    Ok(format!(
        "{} expected warnings, {} unknown{note}, no errors. Log: {}",
        expected.len(),
        unknown.len(),
        ctx.driver.log_path().display()
    ))
}

// ---------------------------------------------------------------- sweeps

const SENSORS: [&str; 29] = [
    "volume_db",
    "volume_absolute",
    "sound_mode",
    "input_source",
    "mute",
    "dimmer",
    "eco_mode",
    "sleep_timer",
    "audio_delay",
    "audio_signal",
    "audio_sampling_rate",
    "monitor_output",
    "video_hdmi_signal_in",
    "video_hdmi_signal_out",
    "input_channels",
    "output_channels",
    "max_resolution",
    "hdr_input",
    "hdr_output",
    "pixel_depth_input",
    "pixel_depth_output",
    "max_frl_input",
    "max_frl_output",
    "colorspace_input",
    "colorspace_output",
    "picture_mode",
    "tuner_frequency",
    "all_zone_stereo",
    "digital_codec",
];

/// What happened when one option was selected.
enum Outcome {
    /// The select and its sensor showed the option, and the receiver has the same value.
    Verified,
    /// The driver refused the option with a reason: a rule of the receiver.
    Refused(String),
    /// The command was answered OK, but the receiver did not change, and the driver shows what
    /// the receiver has. The driver may have sent nothing.
    Ignored,
    /// There is no value of the receiver to compare with. False if the select did not show the
    /// option.
    Unverifiable(bool),
}

/// Counts per kind of select.
#[derive(Default)]
struct Tally {
    verified: usize,
    refused: Vec<String>,
    ignored: usize,
    /// The options that did not change, and the ones without a value to compare.
    detail: Vec<String>,
    unverifiable: usize,
    /// Unverifiable options that the select did not show.
    not_shown: usize,
    /// All options with an outcome.
    tried: usize,
}

impl Tally {
    fn add(&mut self, outcome: Outcome) {
        self.tried += 1;
        match outcome {
            Outcome::Verified => self.verified += 1,
            Outcome::Refused(reason) => {
                if !self.refused.contains(&reason) {
                    self.refused.push(reason);
                }
            }
            Outcome::Ignored => self.ignored += 1,
            Outcome::Unverifiable(shown) => {
                self.unverifiable += 1;
                self.not_shown += usize::from(!shown);
            }
        }
    }

    fn describe(&self) -> String {
        let mut parts = vec![format!("{} verified", self.verified)];
        if !self.refused.is_empty() {
            parts.push(format!("refused: {}", self.refused.join("; ")));
        }
        if self.ignored > 0 {
            parts.push(format!(
                "{} did not change (see the driver log): {}",
                self.ignored,
                self.detail.join(", ")
            ));
        }
        if self.unverifiable > 0 {
            parts.push(format!(
                "{} unverifiable ({} not shown by the select)",
                self.unverifiable, self.not_shown
            ));
        }
        parts.join(", ")
    }
}

/// The receiver has a value of this select, so the driver can be compared with it.
fn receiver_has(ctx: &Ctx, kind: &str) -> bool {
    let name = format!("select.{kind}");
    ctx.oracle.as_ref().is_some_and(|oracle| {
        oracle.with_state(|state| {
            oracle::expected(state)
                .iter()
                .any(|(n, v)| *n == name && v.is_some())
        })
    })
}

/// The longest wait for the expected options in [`sweep_select`] and for a known Dirac filter in
/// [`select_sweep`], in seconds.
const OPTIONS_WAIT_SECS: u64 = 5;

/// Select every option of one select, then the start option again. Adds what went wrong to
/// `problems`, also a set back that leaves another option (see [`outcome_problem`]). `None` if the
/// select has no options. With `expected`, it first waits up to [`OPTIONS_WAIT_SECS`] until the
/// driver shows these options. Other options are a problem. If the options matched, no option tried
/// while more than one is expected is a problem too.
async fn sweep_select(
    ctx: &mut Ctx,
    kind: &str,
    expected: Option<&Value>,
    problems: &mut Vec<String>,
) -> Result<Option<Tally>, Fail> {
    let select = ctx.select(kind);
    let mut options_ok = true;
    if let Some(expected) = expected
        && let Err(e) = ctx
            .client
            .wait_attr(&select, "options", OPTIONS_WAIT_SECS, |v| v == expected)
            .await
    {
        options_ok = false;
        problems.push(format!("{kind}: expected the options {expected}: {e}"));
    }
    let Some(options) = ctx
        .client
        .attr(&select, "options")
        .and_then(Value::as_array)
        .cloned()
    else {
        problems.push(format!("{kind}: no options"));
        return Ok(None);
    };
    let original = ctx
        .client
        .attr(&select, "current_option")
        .cloned()
        .unwrap_or(Value::Null);
    let mut tally = Tally::default();
    // The library says before sending if it will refuse: the driver must agree.
    let feature = match kind {
        "reference_level_offset" => Some(denon_marantz::Feature::ReferenceLevelOffset),
        "dynamic_volume" => Some(denon_marantz::Feature::Audyssey),
        _ => None,
    };
    let status = match (&ctx.oracle, feature) {
        (Some(oracle), Some(feature)) => {
            oracle.refresh().await?;
            Some(oracle.status(feature))
        }
        _ => None,
    };
    for option in options
        .iter()
        .filter(|o| **o != json!(EMPTY) && **o != original)
    {
        match sweep_one(ctx, kind, option).await {
            Ok(outcome) => {
                if matches!(outcome, Outcome::Ignored) {
                    tally.detail.push(format!(
                        "{option} (from {})",
                        ctx.client.text(&select, "current_option")
                    ));
                }
                tally.add(outcome);
            }
            Err(e) => problems.push(format!("{kind} -> {option}: {e}")),
        }
    }
    if options_ok
        && expected
            .and_then(Value::as_array)
            .is_some_and(|e| e.len() > 1)
        && tally.tried == 0
    {
        problems.push(format!("{kind}: no option was tried or all failed"));
    }
    // A problem of the set back counts only if the driver does not show the start option then: a
    // receiver that ignored the sweep was never changed.
    if original != Value::Null && original != json!(EMPTY) {
        let what = format!("{kind} back to {original}");
        match sweep_one(ctx, kind, &original).await {
            Ok(outcome) => {
                if ctx.client.attr(&select, "current_option") != Some(&original) {
                    problems.extend(outcome_problem(&what, &outcome, kind == "dirac_filter"));
                }
            }
            Err(e) => problems.push(format!("{what}: {e}")),
        }
    }
    if let Some(status) = status {
        let refused = !tally.refused.is_empty();
        if refused == status.can_send() && tally.tried > 0 {
            problems.push(format!(
                "{kind}: the library says {status:?}, the driver {}",
                if refused { "refused" } else { "did not refuse" }
            ));
        }
    }
    Ok(Some(tally))
}

/// Select every option of the selects and check the entities after each change. The sweep and the
/// set back are watched with the start volume from [`start_volume`], see [`watched`]: a rise is
/// lowered and fails. A rise that stops the sweep sets back each select with [`selects_back`].
pub async fn select_sweep(ctx: &mut Ctx) -> Check {
    // Without the second connection, Dynamic EQ cannot be set back.
    if ctx.oracle.is_none() {
        return Err(Fail::skip(
            "no second connection: Dynamic EQ could not be set back",
        ));
    }
    ensure_on(ctx).await?;
    let mut problems = Vec::new();
    let dirac = ctx.select("dirac_filter");
    let dirac_offered = ctx.client.attr(&dirac, "options").is_some();
    let sweeps_dirac = dirac_offered && sweeps_kind(ctx, "dirac_filter");
    // The Dirac filter and slots at the start, before the sweep makes the receiver busy: the
    // receiver may just have been switched on. They are read again, then the driver must show a
    // known filter (not `--`). See [`dirac_start`].
    let mut read_ok = true;
    let mut known = true;
    if dirac_offered {
        if let Some(oracle) = &ctx.oracle {
            let asks = [
                denon_marantz::Ask::Query(Query::DiracSlots),
                denon_marantz::Ask::Query(Query::DiracFilter),
            ];
            let asked = oracle::ask_wait(oracle.avr(), &asks, oracle::ANSWER_LIMIT).await?;
            if sweeps_dirac && !asked.unanswered.is_empty() {
                let late: Vec<&str> = asked.unanswered.iter().map(AsRef::as_ref).collect();
                let why = if asked.late {
                    restore::no_answer(&late)
                } else {
                    format!("not answered: {}", late.join(", "))
                };
                problems.push(format!("dirac_filter: slots or filter not read: {why}"));
                read_ok = false;
            }
        }
        let is_known = |v: &Value| v.as_str().is_some_and(|shown| shown != EMPTY);
        if let Err(e) = ctx
            .client
            .wait_attr(&dirac, "current_option", OPTIONS_WAIT_SECS, is_known)
            .await
        {
            if sweeps_dirac {
                problems.push(format!("dirac_filter: start filter not known: {e}"));
            }
            known = false;
        }
    }
    let dirac_original = ctx
        .client
        .attr(&dirac, "current_option")
        .cloned()
        .unwrap_or(Value::Null);
    let start = dirac_start(sweeps_dirac, read_ok, known, &dirac_original);
    // The Dirac options at the start. Right after another setting, for example the speaker preset,
    // the receiver can be busy and the driver can show fewer.
    let dirac_options = ctx.oracle.as_ref().filter(|_| start.ready).map(|oracle| {
        oracle.with_state(|state| {
            let device = state.device();
            let active = if start.set_off {
                Some(DiracFilter::Off)
            } else {
                device.dirac_filter
            };
            json!(oracle::dirac_options(device, active))
        })
    });
    // The saved Dynamic EQ answer lines. `None` until they are read.
    let mut dynamic_eq: Option<restore::Saved<'static>> = None;
    // The options before the sweep, to set back a select that a rise stopped in the middle.
    let originals: Vec<(&str, Value)> = SWEEP_KINDS
        .iter()
        .map(|kind| {
            let shown = ctx.client.attr(&ctx.select(kind), "current_option");
            (*kind, shown.cloned().unwrap_or(Value::Null))
        })
        .collect();
    // Speaker presets, Dynamic Volume and the reference level can make the sound louder.
    let volume = setting_start(ctx).await?;
    let waited = watched(
        ctx,
        volume,
        "while the selects were changed",
        async |ctx: &mut Ctx| {
            // The receiver ignores the Audyssey settings while a Dirac filter is selected.
            if start.set_off {
                let outcome = sweep_one(ctx, "dirac_filter", &json!("Off")).await?;
                problems.extend(outcome_problem("dirac_filter -> Off", &outcome, true));
            }
            // The reference level needs Dynamic EQ. It is set back at the end.
            if let Some(oracle) = &ctx.oracle {
                dynamic_eq = Some(
                    restore::read(oracle.avr(), &restore::HEAD_QUERIES.only(&["PSDYNEQ ?"]))
                        .await?,
                );
            }
            let mut summary = Vec::new();
            // Dynamic EQ is switched on only if its value was saved: else it cannot be set back.
            if dynamic_eq
                .as_ref()
                .is_some_and(|saved| saved.lines().iter().any(|l| l.starts_with("PSDYNEQ")))
            {
                let remote = ctx.remote();
                ctx.client
                    .command_ok(
                        "remote",
                        &remote,
                        "send_cmd",
                        json!({ "command": "DYNAMIC_EQ_ON" }),
                    )
                    .await?;
                ctx.client.listen(1).await?;
            } else {
                summary.push(
                    "Dynamic EQ not switched on: the receiver did not answer its query".to_owned(),
                );
            }
            let mut verified = 0;
            // The driver leaves out the selects of features that the receiver does not list.
            let offered = entity_ids(ctx).await?;
            for kind in SWEEP_KINDS {
                if !sweeps_kind(ctx, kind) {
                    continue;
                }
                if !offered.contains(&ctx.select(kind)) {
                    summary.push(format!("{kind}: not offered"));
                    continue;
                }
                if kind == "dirac_filter" && !start.ready {
                    if !dirac_offered {
                        problems.push(format!("{kind}: no options"));
                    }
                    summary.push(format!("{kind}: not swept"));
                    continue;
                }
                let expected = dirac_options.as_ref().filter(|_| kind == "dirac_filter");
                if let Some(tally) = sweep_select(ctx, kind, expected, &mut problems).await? {
                    verified += tally.verified;
                    summary.push(format!("{kind}: {}", tally.describe()));
                }
            }
            Ok((summary, verified))
        },
    )
    .await;
    let ended = matches!(waited, Ok(Watched::Ended(_)));
    let result = with_rise(waited);
    let sweep = if result.is_ok() && problems.is_empty() {
        Sweep::Clean
    } else {
        Sweep::Failed
    };
    let undo = with_rise(
        watched_any(
            ctx,
            volume,
            "while the selects were set back",
            async |ctx: &mut Ctx| {
                if ended {
                    selects_back(ctx, &originals, &mut problems).await;
                }
                sweep_back(ctx, &dirac_original, dynamic_eq.as_ref(), sweep).await
            },
        )
        .await,
    );
    let (summary, verified) = first_error(result, undo).map_err(|e| {
        if problems.is_empty() {
            e
        } else {
            Fail::new(format!("{e}. Other problems: {}", problems.join(" | ")))
        }
    })?;
    verify_fresh(ctx)
        .await
        .map_err(|e| Fail::new(format!("at the end: {e}")))?;
    if !problems.is_empty() {
        return Err(Fail::new(format!(
            "{} problems: {}",
            problems.len(),
            problems.join(" | ")
        )));
    }
    ensure!(
        verified > 0,
        "nothing was verified. {}",
        summary.join(" | ")
    );
    Ok(format!("{verified} verified. {}", summary.join(" | ")))
}

/// `--kinds` is empty or has `kind`.
fn sweeps_kind(ctx: &Ctx, kind: &str) -> bool {
    ctx.opt.kinds.is_empty() || ctx.opt.kinds.iter().any(|k| k == kind)
}

/// What [`select_sweep`] does with the Dirac filter, see [`dirac_start`].
#[derive(Debug, PartialEq, Eq)]
struct DiracStart {
    /// The Dirac filter is swept.
    ready: bool,
    /// The filter is set to `Off` before the other selects. The receiver ignores the Audyssey
    /// settings while a Dirac filter is selected.
    set_off: bool,
}

/// The Dirac part of [`select_sweep`]. `swept`: the select is offered and in `--kinds`. `read_ok`:
/// the second connection read the slots and the filter. `known`: the driver showed a known
/// filter. `shown`: the option that the driver shows at the start. The filter is swept only if
/// all three are true. It is set to `Off` first only if the driver shows a filter: an unknown
/// filter (`--`) could not be set back.
fn dirac_start(swept: bool, read_ok: bool, known: bool, shown: &Value) -> DiracStart {
    DiracStart {
        ready: swept && read_ok && known,
        set_off: shown
            .as_str()
            .is_some_and(|shown| shown != "Off" && shown != EMPTY),
    }
}

/// The selects of [`select_sweep`], in the order of the sweep.
const SWEEP_KINDS: [&str; 9] = [
    "dimmer",
    "eco_mode",
    "reference_level_offset",
    "dynamic_volume",
    "monitor_output",
    "speaker_preset",
    "picture_mode",
    "digital_codec",
    "dirac_filter",
];

/// The problem of a set that gave `outcome`, `what` names the set. Refused and ignored are
/// problems, and with `not_shown` also an option that the select did not show and that has no
/// value of the receiver to compare.
fn outcome_problem(what: &str, outcome: &Outcome, not_shown: bool) -> Option<String> {
    match outcome {
        Outcome::Refused(reason) => Some(format!("{what}: refused: {reason}")),
        Outcome::Ignored => Some(format!("{what}: did not change (see the driver log)")),
        Outcome::Unverifiable(false) if not_shown => {
            Some(format!("{what}: not shown by the select"))
        }
        Outcome::Verified | Outcome::Unverifiable(_) => None,
    }
}

/// Set each select of `originals` back to its option before the sweep if the driver shows another
/// one, after a rise stopped [`select_sweep`] in the middle. The Dirac filter is left to
/// [`sweep_back`]. Adds what went wrong to `problems`.
async fn selects_back(ctx: &mut Ctx, originals: &[(&str, Value)], problems: &mut Vec<String>) {
    for (kind, original) in originals {
        let shown = ctx.client.attr(&ctx.select(kind), "current_option");
        if *kind == "dirac_filter"
            || original.is_null()
            || original == EMPTY
            || shown == Some(original)
        {
            continue;
        }
        let what = format!("{kind} back to {original}");
        match sweep_one(ctx, kind, original).await {
            Ok(outcome) => problems.extend(outcome_problem(&what, &outcome, false)),
            Err(e) => problems.push(format!("{what}: {e}")),
        }
    }
}

/// How the select sweep ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sweep {
    /// No error and no problem.
    Clean,
    /// An error or a problem.
    Failed,
}

/// Whether [`sweep_back`] sends the Dirac filter `dirac`. It is not sent if the start filter is
/// not known, or if the sweep is [`Sweep::Clean`] and the driver shows `dirac` (`shown`): the
/// driver and the receiver were then compared, if the receiver gives the filter.
fn dirac_back_needed(dirac: &Value, shown: Option<&Value>, sweep: Sweep) -> bool {
    *dirac != Value::Null
        && dirac.as_str() != Some(EMPTY)
        && !(sweep == Sweep::Clean && shown == Some(dirac))
}

/// Set the Dirac filter back to `dirac` if [`dirac_back_needed`], then Dynamic EQ to the saved
/// answer lines. A refused, ignored or not shown Dirac filter counts as not set back.
async fn sweep_back(
    ctx: &mut Ctx,
    dirac: &Value,
    dynamic_eq: Option<&restore::Saved<'_>>,
    sweep: Sweep,
) -> Result<(), Fail> {
    let mut problems = Vec::new();
    let shown = ctx
        .client
        .attr(&ctx.select("dirac_filter"), "current_option");
    if dirac_back_needed(dirac, shown, sweep) {
        let what = format!("dirac_filter back to {dirac}");
        match sweep_one(ctx, "dirac_filter", dirac).await {
            Ok(outcome) => problems.extend(outcome_problem(&what, &outcome, true)),
            Err(e) => problems.push(format!("{what}: {e}")),
        }
    }
    if let (Some(oracle), Some(saved)) = (&ctx.oracle, dynamic_eq) {
        match restore::write(oracle.avr(), saved, restore::SourceSend::Never)
            .await
            .map(|missed| (missed.late_note(), missed.into_lines()))
        {
            Ok((_, missed)) if missed.is_empty() => {}
            Ok((late, missed)) => {
                problems.push(format!("Dynamic EQ not set back: {missed:?}{late}"));
            }
            Err(e) => problems.push(format!("Dynamic EQ not set back: {e}")),
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(Fail::new(problems.join(" | ")))
    }
}

/// How a command ended, from the driver line of the device actor: `[{receiver}] "{cmd_id}"`,
/// then the part of [`END_PARTS`]. A command that was answered first can have
/// " after the answer" in the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EndKind {
    /// `done in {ms} ms` or `done after the answer`.
    Done,
    /// Not sent to the receiver, for example without a connection.
    NotSent,
    /// The receiver state does not allow it.
    Ignored,
    /// The receiver or the connection gave an error.
    Failed,
    /// The request or the receiver state does not allow it.
    NotRun,
    /// Stopped by standby, a new wake-up or a new command. It may have run.
    Stopped,
}

/// The part of each end line right after the command id.
const END_PARTS: [(&str, EndKind); 6] = [
    (" done", EndKind::Done),
    (" not sent", EndKind::NotSent),
    (" ignored", EndKind::Ignored),
    (" failed", EndKind::Failed),
    (" not run", EndKind::NotRun),
    (" stopped", EndKind::Stopped),
];

impl EndKind {
    /// The part of the driver line, see [`END_PARTS`].
    pub(super) fn part(self) -> &'static str {
        END_PARTS
            .iter()
            .find_map(|&(part, kind)| (kind == self).then_some(part))
            .unwrap_or_default()
    }

    /// The receiver state or the request does not allow the command. The other kinds that are not
    /// [`EndKind::Done`] are errors.
    pub(super) const fn refused(self) -> bool {
        matches!(self, Self::Ignored | Self::NotRun)
    }
}

/// The kind and the reason in the first driver line of `log` that starts at `since` or later and
/// says how the command `cmd_id` ended. The reason of a done or stopped command is the rest of
/// the line.
fn command_end<'a>(log: &'a LogText, cmd_id: &str, since: LogMark) -> Option<(EndKind, &'a str)> {
    log.driver_lines()
        .filter(|l| l.mark() >= since)
        .find_map(|l| {
            let (_, rest) = l.message.strip_prefix('[')?.split_once("] ")?;
            let rest = rest
                .strip_prefix('"')?
                .strip_prefix(cmd_id)?
                .strip_prefix('"')?;
            let (kind, rest) = END_PARTS
                .iter()
                .find_map(|&(part, kind)| Some((kind, rest.strip_prefix(part)?)))?;
            let reason = match kind {
                EndKind::Done | EndKind::Stopped => rest.trim_start_matches([',', ' ']),
                _ => rest.split_once(": ")?.1,
            };
            Some((kind, reason))
        })
}

/// The end of a command, see [`wait_command_end`].
#[derive(Debug)]
pub(super) struct CommandEnd {
    pub kind: EndKind,
    pub reason: String,
    /// The time from the start of the wait until the line was there.
    pub waited: Duration,
}

/// Longest wait for the end line of a command: a little above `COMMAND_LIMIT` (9 s,
/// `src/device/mod.rs`), after which the device actor gives up a command.
pub(super) const COMMAND_END_WAIT: Duration = Duration::from_secs(11);

/// Wait for the driver line after `since` that says how the command `cmd_id` ended, see
/// [`command_end`]. The driver answers a command before the device actor runs it, so the line
/// comes after the answer. Returns as soon as the line is there. `None` if it does not come in
/// [`COMMAND_END_WAIT`]. The `done` line is a debug line: the log filter of the driver must show
/// the debug lines of the driver target, as `log_filter` in `driver.rs` does.
pub(super) async fn wait_command_end(
    ctx: &mut Ctx,
    cmd_id: &str,
    since: LogMark,
) -> Result<Option<CommandEnd>, Fail> {
    let start = Instant::now();
    loop {
        let log = ctx.driver.log_from(since).await;
        if let Some((kind, reason)) = command_end(&log, cmd_id, since) {
            return Ok(Some(CommandEnd {
                kind,
                reason: reason.to_owned(),
                waited: start.elapsed(),
            }));
        }
        if start.elapsed() >= COMMAND_END_WAIT {
            return Ok(None);
        }
        ctx.client.listen_ms(100).await?;
    }
}

/// The longest wait of [`sweep_one`] for the driver to show a new speaker preset, in seconds:
/// [`PRESET_QUIET`](crate::oracle::PRESET_QUIET), the time that the receiver can be busy.
const PRESET_ECHO_SECS: u64 = crate::oracle::PRESET_QUIET.as_secs();

/// Set one option, wait for the select and its sensor, then compare with the receiver.
async fn sweep_one(ctx: &mut Ctx, kind: &str, option: &Value) -> Result<Outcome, Fail> {
    let select = ctx.select(kind);
    let log_start = ctx.driver.log_size().await;
    let (response, _) = ctx
        .client
        .command(
            "select",
            &select,
            "select_option",
            json!({ "option": option }),
        )
        .await?;
    if driver_refused(&response) {
        let reason = response["msg_data"]["message"]
            .as_str()
            .unwrap_or("no reason");
        return Ok(Outcome::Refused(reason.to_owned()));
    }
    ensure!(
        response["code"] == 200,
        "code {}, {}",
        response["code"],
        response["msg_data"]
    );
    let wanted = shown(Some(option));
    // Each command is answered with OK before the device actor runs it. The wait for its end line
    // keeps a late line from counting for the next option. An ignored or not run option counts as
    // refused, any other end that is not done fails the sweep.
    let end = wait_command_end(ctx, "select_option", log_start)
        .await?
        .ok_or_else(|| {
            Fail::new(format!(
                "no end line of select_option in the driver log after {} s",
                COMMAND_END_WAIT.as_secs()
            ))
        })?;
    match end.kind {
        EndKind::Done => {}
        kind if kind.refused() => return Ok(Outcome::Refused(end.reason)),
        kind => {
            return Err(Fail::new(format!(
                "select_option{}: {}",
                kind.part(),
                end.reason
            )));
        }
    }
    // A preset change reloads many values: many events follow.
    let wait = if kind == "speaker_preset" {
        PRESET_ECHO_SECS
    } else {
        8
    };
    let reached = ctx
        .client
        .wait_attr(&select, "current_option", wait, |v| {
            shown(Some(v)) == wanted
        })
        .await;
    if let Err(e) = reached {
        // The receiver can ignore a setting. The driver is right if it shows what the receiver
        // has. Without a value of the receiver, nothing is known.
        if !receiver_has(ctx, kind) {
            return Ok(Outcome::Unverifiable(false));
        }
        return match verify_all(ctx, 3).await {
            Ok(()) => Ok(Outcome::Ignored),
            Err(_) => Err(e),
        };
    }
    if kind == "speaker_preset"
        && let Some(oracle) = &ctx.oracle
    {
        oracle.ask_after_preset().await?;
    }
    if SENSORS.contains(&kind) {
        let sensor = ctx.sensor(kind);
        ctx.client
            .wait_attr(&sensor, "value", 6, |v| shown(Some(v)) == wanted)
            .await?;
    }
    // Without a value of the receiver for this select, the other entities are still compared:
    // they show the values that depend on it.
    verify_all(ctx, 6).await?;
    if !receiver_has(ctx, kind) {
        return Ok(Outcome::Unverifiable(true));
    }
    Ok(Outcome::Verified)
}

/// Names that the sweep does not send: they recall settings with a volume, store settings or
/// reset them. Triggers can switch other equipment. A remote lock that is not set back keeps the
/// remote control of the receiver locked. All Zone Stereo on can switch on the other zones, and
/// the power of the zones is not saved. The receiver answers the LFE level of the 7.1 input
/// only while that input is used, so it cannot be set back. A tuner preset goes to a stored
/// frequency: preset up and down do not come back to the start frequency, and the sweep does not
/// set the frequency back. The tuner band, frequency and mode have no query that the set back
/// uses, so they cannot be set back either. Subwoofer level adjust on or off changes whether the
/// subwoofer level trims apply, so the subwoofer can get louder. `RESET` counts only as a whole
/// part between `_`, so the speaker and Auro-Matic 3D presets are sent: the queries of
/// [`restore::HEAD`] set them back. [`send_commands`] also leaves out the commands that
/// [`set_back_rule`] leaves out.
fn skipped(name: &str) -> bool {
    name.split('_').any(|part| part == "RESET")
        || [
            "ZONE_FAVORITE",
            "QUICK_",
            "SMART_",
            "TUNER_PRESET",
            "TUNER_BAND",
            "TUNER_FREQUENCY",
            "TUNER_MODE",
            "MEMORY",
            "VOLUME",
            "NETWORK_RESTART",
            "TRIGGER",
            "REMOTE_CONTROL_LOCK",
            "ALL_ZONE_STEREO_ON",
            "LFE_7_1_IN",
            "SUBWOOFER_LEVEL_ADJUST",
        ]
        .iter()
        .any(|p| name.contains(p))
}

/// Check the save and restore of `simple_commands`: save the settings, change the sleep timer, set
/// the settings back and check that they all came back. The sleep timer works on every input and
/// does not change the sound. The start volume comes from [`start_volume`] before the change: the
/// check skips if it gives an error. The set back is watched with [`watched_any`] and the start
/// volume, also right after it: a rise is lowered and fails. A volume above the limit or not known
/// after it (see [`restore::cap_volume`]) fails too.
pub async fn settings_restore(ctx: &mut Ctx) -> Check {
    ensure_on(ctx).await?;
    // A copy that shares the connection: `watched_any` needs `ctx` while the set back uses it.
    let Some(oracle) = ctx.oracle.clone() else {
        return Err(Fail::skip("needs the second connection"));
    };
    restore::ensure_nothing_left()?;
    let receiver = receiver_volume(ctx).await?;
    let start = start_volume(receiver, driver_volume(ctx).await?).map_err(Fail::skip)?;
    let avr = oracle.avr();
    let queries = &restore::Queries::for_commands(&avr.info(), []);
    let mut saved = restore::read_for_save(avr, &queries.whole()).await?;
    restore::ensure_source(saved.lines())?;
    if let Some(line) = saved.lines().iter().find(|l| restore::sleep_counts(l)) {
        return Err(Fail::skip(format!(
            "the sleep timer counts down ({line}): it cannot be set back"
        )));
    }
    saved.keep_sendable();
    // The check does not change the source. A marked line is never sent, so a file left by a stop
    // never selects a source.
    saved.mark_source();
    let sleep = saved
        .lines()
        .iter()
        .find(|l| l.starts_with("SLP"))
        .cloned()
        .ok_or_else(|| Fail::skip(format!("no sleep timer value. Read: {:?}", saved.lines())))?;
    restore::save(saved.lines()).await?;
    let other = ["SLP120", "SLP090"]
        .into_iter()
        .find(|l| *l != sleep)
        .unwrap_or("SLP120");
    let changed = async {
        avr.telnet_send(Zone::Main, Command::Raw(other)).await?;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let changed = restore::read(avr, &queries.only(&["SLP?"])).await?;
        // The timer counts down: a value near the set one is also a change.
        ensure!(
            changed.lines().iter().any(|l| l != &sleep && l != "SLPOFF"),
            "the sleep timer did not change to {other}: {:?}",
            changed.lines()
        );
        Ok(())
    }
    .await;
    // True if the set back ran, which can send lines and then fail.
    let writing = changed.is_ok();
    let (result, rise) = match changed {
        Ok(()) => {
            // The set back or the owner can change the volume, for example with a speaker preset.
            let waited = watched_any(
                ctx,
                start,
                "while the settings were set back",
                async |_: &mut Ctx| restore::write(avr, &saved, restore::SourceSend::Never).await,
            )
            .await;
            end_watch(waited)
        }
        Err(e) => (Err(e), None),
    };
    // The volume is read after the set back and only lowered, as after an early stop.
    let volume = restore::cap_volume(&oracle).await;
    let check = async {
        let mut missed = match result {
            Ok(missed) => missed,
            Err(e) => {
                // A failed send can still reach the receiver, the receiver can take the new timer
                // after the read, or the set back can stop early.
                let undo = sleep_back(avr, &sleep).await;
                // The check changes only the sleep timer. A set back that stopped while it sent can
                // leave other settings changed, for example Dirac: the file stays.
                if undo.is_ok() && !writing {
                    restore::forget().await;
                }
                let e = if writing {
                    Fail::new(format!(
                        "{e}. The settings stay in {}",
                        restore::FILE.display()
                    ))
                } else {
                    e
                };
                return first_error(Err(e), undo);
            }
        };
        // The write stopped because of the source or the speaker preset. The sleep timer is the
        // same for every source and preset, so it is set back. The check changes no other setting,
        // so then nothing is left to set back.
        if let Some(why) = missed.stopped() {
            return Err(match sleep_back(avr, &sleep).await {
                Ok(()) => {
                    restore::forget().await;
                    Fail::new(format!(
                        "the set back stopped: {why}. The sleep timer was set back"
                    ))
                }
                Err(e) => Fail::new(format!(
                    "the set back stopped: {why}. Not set back: {e}. The settings stay in {}",
                    restore::FILE.display()
                )),
            });
        }
        let restore::Notes {
            sound, note: late, ..
        } = missed.take_notes();
        let missed = missed.into_lines();
        let body = if missed.is_empty() {
            Ok(())
        } else {
            Err(Fail::new(format!(
                "not set back: {missed:?}{}{late}. They stay in {}",
                if sound.is_empty() {
                    String::new()
                } else {
                    format!(", {sound:?}")
                },
                restore::FILE.display()
            )))
        };
        body?;
        restore::forget().await;
        ensure!(
            !restore::FILE.exists(),
            "{} was not removed",
            restore::FILE.display()
        );
        let sound_note = if sound.is_empty() {
            late
        } else {
            format!(
                ", sound mode not taken: {sound:?}{}{late}",
                restore::SOUND_NOTE
            )
        };
        Ok(format!(
            "{} settings read, {sleep} -> {other} -> {sleep}, all set back{sound_note}{}",
            saved.lines().len(),
            saved.sound_note()
        ))
    }
    .await
    .map_err(|mut e| {
        e.msg.push_str(&saved.sound_note());
        e
    });
    add_failure(add_cap(check, &volume), rise_result(rise))
}

/// Add the note `cap` of [`restore::cap_volume`] to the text of `check`. A note means that the
/// volume was above the limit or not known: a failure, also after a skip. An empty note leaves
/// `check` as it is.
fn add_cap(check: Check, cap: &str) -> Check {
    if cap.is_empty() {
        return check;
    }
    let mut msg = match check {
        Ok(text) => text,
        Err(e) => e.msg,
    };
    msg.push_str(cap);
    Err(Fail::new(msg))
}

/// Set the sleep timer back to the saved line `sleep`.
async fn sleep_back(avr: &denon_marantz::Avr, sleep: &str) -> Result<(), Fail> {
    let saved = restore::Saved::new(&restore::HEAD_QUERIES, vec![sleep.to_owned()]);
    let missed = restore::write(avr, &saved, restore::SourceSend::Never).await?;
    let late = missed.late_note();
    let missed = missed.into_lines();
    ensure!(missed.is_empty(), "sleep timer: {missed:?}{late}");
    Ok(())
}

/// Send every simple command of the remote entity, and check the entities against the receiver. The
/// settings that the commands change and the source are saved first and set back at the end, also
/// when the check fails. The queries of the settings are [`restore::HEAD`] and the library queries
/// of the commands, see [`restore::Queries::for_commands`]. A command whose value cannot be set
/// back is not sent, see [`set_back_rule`]. [`SET_BACK_WARNING`] is printed first. The source is
/// set back only if it may be selected and the source now may be changed. The set back is watched
/// with [`watched_any`] and the start volume of [`send_simple_commands`] (the limit if it is not
/// known), also right after it: a rise is lowered and fails. A volume above the limit or not
/// known after it (see [`restore::cap_volume`]) fails too. If a rise was not lowered or a volume
/// read failed in the commands, or no start volume is known, the set back selects no source.
/// After such a rise in the commands or in the set back, the owner is asked with
/// [`owner_source_back`] if the source changed. The owner is also asked if the source changed and
/// the set back stopped early or failed, for example when the receiver lost the source in the set
/// back, or when the volume after the set back was above the limit or not known (see
/// [`CAP_NOT_SAFE`]). After a stop of the mute guard in a source command, the set back selects no
/// source and the owner is asked too.
pub async fn simple_commands(ctx: &mut Ctx) -> Check {
    crate::out(SET_BACK_WARNING);
    ensure_on(ctx).await?;
    // A copy that shares the connection: `watched_any` needs `ctx` while the set back uses it.
    let Some(oracle) = ctx.oracle.clone() else {
        return Err(Fail::skip(
            "needs the second connection: it saves the settings",
        ));
    };
    restore::ensure_nothing_left()?;
    let commands = CommandTable::read(ctx).await?;
    let queries = restore::Queries::for_commands(
        &oracle.avr().info(),
        commands.candidates().map(|(_, text)| text),
    );
    let mut saved = restore::read_for_save(oracle.avr(), &queries.whole()).await?;
    restore::ensure_source(saved.lines())?;
    saved.keep_sendable();
    let start_source = restore::saved_source(saved.lines()).and_then(Source::from_name);
    let start_label = ctx.client.text(&ctx.mp(), "source");
    let plan = match read_sources(ctx).await {
        Ok(sources) => SourcePlan::new(&source_rule(ctx, &sources), start_source.as_ref()),
        Err(why) => SourcePlan::none(why),
    };
    // The file never holds a source that may not be selected: the next run would select it.
    if !plan.start_ok {
        saved.mark_source();
    }
    restore::save(saved.lines()).await?;
    let answered = restore::Answered::new(&saved);
    let saved_on = subwoofer::saved_on(saved.lines());
    let (result, volume) = send_simple_commands(ctx, &plan, &answered, &commands, saved_on).await;
    // The plan checked the start source. As in `source_set_back`, the source now must pass the
    // rule too.
    let now_ok = oracle
        .state()
        .zone(Zone::Main)
        .source
        .as_ref()
        .is_some_and(|now| plan.allows(now));
    // Without a start volume the set back is not watched against it: no source is selected.
    let allowed = !volume.stop && sound_allowed(ctx).is_ok();
    let source = match volume.start {
        Some(start) if plan.start_ok && now_ok && allowed => restore::SourceSend::Allowed { start },
        _ => restore::SourceSend::Never,
    };
    // Without a start volume no command was sent: the limit is the start volume.
    let start = volume.start.unwrap_or(MAX_VOLUME);
    // The file stays if a setting did not come back: the next run sends them again. A sound mode
    // that the receiver did not take does not keep the file. The set back or the owner can change
    // the volume, for example with a speaker preset.
    let waited = watched_any(
        ctx,
        start,
        "while the settings were set back",
        async |_: &mut Ctx| restore::write(oracle.avr(), &saved, source).await,
    )
    .await;
    let (missed, rise) = end_watch(waited);
    // The volume is read after the set back and only lowered, as after an early stop.
    let cap = restore::cap_volume(&oracle).await;
    // A set back that stopped early can leave another source.
    let stopped = match &missed {
        Ok(missed) => missed.stopped().map(str::to_owned),
        Err(e) => Some(e.msg.clone()),
    };
    // The mute guard of the source line did not unmute: as after a rise that was not lowered.
    let guard_stopped = match missed.as_ref().ok().and_then(restore::Missed::guard_stop) {
        Some(why) => {
            guard_stop(ctx, None, &format!("in the set back: {why}"));
            true
        }
        None => false,
    };
    // A cap that lowered or could not check the volume sends the source set back to the owner too.
    let why = if volume.stop || stops(&rise) || guard_stopped {
        Some(VOLUME_NOT_SAFE.to_owned())
    } else if !cap.is_empty() {
        Some(CAP_NOT_SAFE.to_owned())
    } else {
        stopped.map(|why| format!("the set back failed: {why}"))
    };
    let back = match why {
        Some(why) => {
            Some(simple_source_back(ctx, &start_label, start_source.as_ref(), start, &why).await)
        }
        None => None,
    };
    let check = match missed {
        Ok(missed) => set_back_result(result, missed, &saved).await,
        Err(e) => add_failure(
            result,
            Err(Fail::new(format!(
                "{e}{}. The settings stay in {}",
                saved.sound_note(),
                restore::FILE.display()
            ))),
        ),
    };
    let check = add_cap(check, &cap);
    let check = match back {
        Some(back) => add_set_back(check, back),
        None => check,
    };
    add_failure(check, rise_result(rise))
}

/// Set the start source back through the owner in [`simple_commands`], for the reason `why`: a rise
/// that was not lowered or a failed volume read (see [`VOLUME_NOT_SAFE`]), a volume above the limit
/// or not known after the set back (see [`CAP_NOT_SAFE`]), or a set back that stopped early.
/// `label` is the source that the driver showed at the start, `saved` the saved start source.
/// Nothing is asked if the source did not change, see [`saved_source_changed`]. Without `saved`
/// the owner is asked.
async fn simple_source_back(
    ctx: &mut Ctx,
    label: &str,
    saved: Option<&Source>,
    start: f64,
    why: &str,
) -> Result<SetBack, Fail> {
    let now_label = ctx.client.text(&ctx.mp(), "source");
    if saved
        .is_some_and(|saved| !saved_source_changed(&now_label, label, main_source_is(ctx, saved)))
    {
        return Ok(SetBack::note("the source did not change".to_owned()));
    }
    owner_source_back(ctx, label, why, start).await
}

/// The result of [`simple_commands`] from the result `result` of the commands and the lines
/// `missed` that the set back of the `saved` lines did not set back. Removes [`restore::FILE`] if
/// nothing is missed.
async fn set_back_result(
    result: Check,
    mut missed: restore::Missed,
    saved: &restore::Saved<'_>,
) -> Check {
    let restore::Notes {
        sound,
        unsent,
        note: answer_note,
    } = missed.take_notes();
    let not_sent = missed.stopped().map(str::to_owned);
    let sent = not_sent.is_none();
    let mut missed = missed.into_lines();
    if missed.is_empty() {
        restore::forget().await;
    }
    // The receiver often does not take the audio restorer back here, but takes it at the start of
    // the next run. It is not a failure: the line stays in the file for the next run.
    let late: Vec<String> = if sent {
        missed
            .extract_if(.., |line| line.starts_with("PSRSTR"))
            .collect()
    } else {
        Vec::new()
    };
    let mut late_note = if late.is_empty() {
        String::new()
    } else {
        format!(". Not taken: {late:?}. The next run sets them back")
    };
    if !sound.is_empty() {
        let _ = write!(
            late_note,
            ". Sound mode not taken: {sound:?}{}",
            restore::SOUND_NOTE
        );
    }
    if let Some(why) = not_sent {
        let _ = write!(late_note, ". The set back stopped: {why}");
    }
    late_note.push_str(&answer_note);
    late_note.push_str(&saved.sound_note());
    match (result, missed.is_empty()) {
        (Ok(note), true) => Ok(format!(
            "{note}, {} settings set back{late_note}",
            saved
                .sent_count()
                .saturating_sub(late.len() + sound.len() + unsent)
        )),
        (Ok(note), false) => Err(Fail::new(format!(
            "{note}. Settings not set back: {missed:?}{late_note}"
        ))),
        (Err(mut e), true) => {
            e.msg.push_str(&late_note);
            Err(e)
        }
        (Err(e), false) => Err(Fail::new(format!(
            "{}. Settings not set back: {missed:?}{late_note}",
            e.msg
        ))),
    }
}

/// The numbers of the commands that [`send_commands`] leaves out, see [`SetBackRule`].
#[derive(Debug, Clone, Copy)]
struct LeftOut {
    no_query: usize,
    not_saved: usize,
}

impl LeftOut {
    /// Add the numbers to `note`. After the commands that were not saved, it names the queries
    /// `late` of the read that had no answer (see [`restore::no_answer`]).
    fn add_note(self, note: &mut String, late: &[&str]) {
        let Self {
            no_query,
            not_saved,
        } = self;
        if no_query > 0 {
            let _ = write!(
                note,
                ", {no_query} commands left out: no query reads their value, so it cannot be set back"
            );
        }
        if not_saved > 0 {
            let _ = write!(
                note,
                ", {not_saved} commands left out: their value was not saved, so it cannot be set back"
            );
            if !late.is_empty() {
                let _ = write!(note, " ({})", restore::no_answer(late));
            }
        }
    }

    /// Fails if `sent` and the commands left out are 250 or fewer. The commands left out count:
    /// their number depends on the receiver model and mode, not on the driver.
    fn check_count(self, sent: usize) -> Result<(), Fail> {
        let Self {
            no_query,
            not_saved,
        } = self;
        let counted = sent + no_query + not_saved;
        ensure!(
            counted > 250,
            "only {counted} commands offered ({no_query} with no query, {not_saved} not saved)"
        );
        Ok(())
    }
}

/// Name, brand and text of a line of the command table.
fn command_fields(line: &str) -> Option<(&str, &str, &str)> {
    let mut parts = line.split('\t');
    let name = parts.next()?;
    let brand = parts.nth(1)?;
    Some((name, brand, parts.next().unwrap_or_default()))
}

/// Printed when [`simple_commands`] starts.
const SET_BACK_WARNING: &str = "
  WARNING: simple_commands changes many receiver settings and then sets them back.
  The set back is not perfect. The check does not send commands for settings that it cannot
  read, but the set back can still miss a value or set a wrong one. Make a backup of the
  receiver settings before you run it, for example with the save of the configuration in the
  web page or the app of the receiver.
";

/// The command table and the simple commands that the remote entity offers.
struct CommandTable {
    offered: Vec<String>,
    table: String,
}

impl CommandTable {
    /// Read the simple commands of the remote entity and the command table of `--commands`.
    async fn read(ctx: &mut Ctx) -> Result<Self, Fail> {
        let remote = ctx.remote();
        let list = entity_list(ctx).await?;
        let offered = strings(
            &list
                .iter()
                .find(|e| e["entity_id"] == remote.as_str())
                .map_or(Value::Null, |e| e["options"]["simple_commands"].clone()),
        );
        let table = tokio::fs::read_to_string(&ctx.opt.commands)
            .await
            .map_err(|e| Fail::new(format!("{}: {e}", ctx.opt.commands.display())))?;
        Ok(Self { offered, table })
    }

    /// Name and text of each command of the table that [`send_commands`] may send: it is not only
    /// for Marantz, the remote entity offers it and [`skipped`] does not leave it out.
    fn candidates(&self) -> impl Iterator<Item = (&str, &str)> {
        self.table
            .lines()
            .filter_map(command_fields)
            .filter(|(name, brand, _)| {
                *brand != "marantz" && self.offered.iter().any(|o| o == name) && !skipped(name)
            })
            .map(|(name, _, text)| (name, text))
    }
}

/// Commands that change no setting, so they need no set back, by name and text. Both must match:
/// another command file can give a name another text.
const STATELESS: &[(&str, &str)] = &[
    // Show a page of the on-screen menu.
    ("INFO_MENU", "MNINF"),
    ("CHANNEL_LEVEL_ADJUST_MENU", "MNCHL"),
    // Show or hide the source menu on the screen.
    ("SOURCE_MENU_ON", "MNSRC ON"),
    ("SOURCE_MENU_OFF", "MNSRC OFF"),
    // Show the status on the screen or the display.
    ("STATUS", "RCSHP0230030"),
    // Move to the next or the previous item or page of network audio.
    ("NETWORK_NEXT", "NS9D"),
    ("NETWORK_PREVIOUS", "NS9E"),
    ("NETWORK_PAGE_NEXT", "NS9X"),
    ("NETWORK_PAGE_PREVIOUS", "NS9Y"),
];

/// The command `name` with the text `text` is in [`STATELESS`].
fn is_stateless(name: &str, text: &str) -> bool {
    STATELESS.contains(&(name, text))
}

/// What [`send_commands`] does with a command, see [`set_back_rule`].
#[derive(Debug, PartialEq, Eq)]
enum SetBackRule {
    /// The command is sent.
    Send,
    /// Left out: no query of the set back reads its value.
    NoQuery,
    /// Left out: a query reads its value, but the saved settings have no value of its kind. For
    /// example, the receiver did not answer the query.
    NotSaved,
}

/// The rule for the command `name` with the text `text`. A command of [`is_stateless`] is sent.
/// Other commands are sent only if the set back can set back their value, see
/// [`restore::Answered::can_set_back`].
fn set_back_rule(answered: &restore::Answered<'_>, name: &str, text: &str) -> SetBackRule {
    if is_stateless(name, text) || answered.can_set_back(text) {
        SetBackRule::Send
    } else if answered.has_query(text) {
        SetBackRule::NotSaved
    } else {
        SetBackRule::NoQuery
    }
}

/// The volume state of [`send_simple_commands`].
#[derive(Default)]
struct CommandVolume {
    /// The start volume: the receiver volume before the commands, not above [`MAX_VOLUME`].
    /// `None` if it was not read: then no command was sent.
    start: Option<f64>,
    /// A volume read failed, or a volume above the limit was not lowered, also in a watched
    /// compare (see [`watched_compare`]): the volume can still be above the start volume, so the
    /// set back selects no source. A stop of the mute guard ([`Switched::VolumeStop`]) sets it
    /// too.
    stop: bool,
}

/// Send the simple commands of `commands` and the plan `plan` with [`send_commands`]. `answered`
/// holds the kinds of answer of the saved settings, and `saved_on` tells if they have the
/// subwoofers on. Returns the result and the volume state.
async fn send_simple_commands(
    ctx: &mut Ctx,
    plan: &SourcePlan,
    answered: &restore::Answered<'_>,
    commands: &CommandTable,
    saved_on: bool,
) -> (Check, CommandVolume) {
    let mut volume = CommandVolume::default();
    let result = send_commands(ctx, plan, answered, commands, saved_on, &mut volume).await;
    (result, volume)
}

/// The commands of [`send_simple_commands`], from [`CommandTable::candidates`]. A command whose
/// value the set back cannot set back is left out, see [`set_back_rule`]. `volume` gets the start
/// volume and the stop flag. The compares after the source commands and the last compare run with
/// [`watched_compare`]. A source command that gives [`Switched::Back`] or [`Switched::NotSent`]
/// ends the commands with a note; [`Switched::VolumeStop`] ends them with an error. A command
/// that changes the on and off setting of the subwoofers is not sent when [`subwoofer_stop`]
/// gives a reason; `saved_on` tells if the saved settings have the subwoofers on. A command that
/// changes a speaker setting is not sent when [`speaker_stop`] gives a reason. The note names the
/// command and the reason, and the command does not count as sent.
async fn send_commands(
    ctx: &mut Ctx,
    plan: &SourcePlan,
    answered: &restore::Answered<'_>,
    commands: &CommandTable,
    saved_on: bool,
    volume: &mut CommandVolume,
) -> Check {
    let remote = ctx.remote();
    // The sources of the source (`SI`) commands. The table built into the driver counts too, in
    // case `--commands` is another file.
    let source_codes: Vec<(&str, &str)> = COMMANDS
        .lines()
        .chain(commands.table.lines())
        .filter_map(command_fields)
        .filter_map(|(name, _, text)| Some((name, text.strip_prefix("SI")?)))
        .collect();
    let mut source_count = 0;
    let mut no_query = 0;
    let mut not_saved = 0;
    let mut names: Vec<&str> = commands
        .candidates()
        .filter(|(name, text)| match set_back_rule(answered, name, text) {
            SetBackRule::Send => true,
            SetBackRule::NoQuery => {
                no_query += 1;
                false
            }
            SetBackRule::NotSaved => {
                not_saved += 1;
                false
            }
        })
        .map(|(name, _)| name)
        .filter(|n| {
            let code = code_of(&source_codes, n);
            let ok = plan.command_ok(changes_source(n, &source_codes), code);
            source_count += usize::from(ok && code != CodeOf::None);
            ok
        })
        .collect();
    // Source and tuner commands go last: some settings are kept for each source, so the other
    // commands change the settings of the start source, which the set back compares.
    names.sort_by_key(|n| changes_source(n, &source_codes));
    let mut source_note = if plan.start_ok {
        format!(", {source_count} source commands")
    } else {
        format!(", no source or tuner command: {}", plan.why)
    };
    let left_out = LeftOut {
        no_query,
        not_saved,
    };
    left_out.add_note(&mut source_note, answered.late());
    left_out.check_count(names.len())?;
    let mut problems = Vec::new();
    let mut refused: Vec<String> = Vec::new();
    // The commands that change the on and off setting of the subwoofers. `kept_on`: the commands
    // that were not sent for a Dirac Live rule, with the reason.
    let subwoofer_changes: Vec<(&str, subwoofer::Change)> = commands
        .candidates()
        .filter_map(|(name, text)| Some((name, subwoofer::change(name, text)?)))
        .collect();
    // The commands that change a speaker setting. The table built into the driver counts too, in
    // case `--commands` is another file.
    let speaker_changes: Vec<&str> = COMMANDS
        .lines()
        .chain(commands.table.lines())
        .filter_map(command_fields)
        .filter(|(_, _, text)| table_text_changes_speakers(text))
        .map(|(name, _, _)| name)
        .collect();
    let mut kept_on: Vec<String> = Vec::new();
    // No command may leave the volume above the volume of the receiver at the start, or above
    // the limit. A start volume above the limit is lowered once.
    // A failed read stops the sound: the volume is not known.
    volume.stop = true;
    let start = receiver_volume(ctx)
        .await?
        .ok_or_else(|| Fail::new("no second connection"))?;
    volume.start = Some(start.min(MAX_VOLUME));
    let mut start_note = String::new();
    if start > MAX_VOLUME {
        let sent = lower_volume(ctx, None).await.map_err(|e| {
            Fail::new(format!(
                "the start volume {start} is above the limit {MAX_VOLUME}, not lowered: {e}"
            ))
        })?;
        start_note = sent.map_or_else(
            || format!(". The start volume {start} was above {MAX_VOLUME}, nothing was sent: the receiver is not above it now"),
            |sent| format!(". The start volume {start} was lowered to {sent}"),
        );
    }
    volume.stop = false;
    let watch_start = start.min(MAX_VOLUME);
    let baseline = Some(watch_start);
    let limit = unmute_limit(baseline);
    // A speaker preset command was sent since the last compare.
    let mut preset_sent = false;
    let mut sent = names.len();
    for (i, name) in names.iter().enumerate() {
        // A source or tuner command can switch the zone on, at a volume that is lowered only
        // afterwards. These commands are sent last, so the stop skips only them.
        if changes_source(name, &source_codes)
            && ctx
                .oracle
                .as_ref()
                .is_none_or(|o| o.state().zone(Zone::Main).power != Some(Power::On))
        {
            // First, so that the list stays short and still shows it.
            problems.insert(
                0,
                format!(
                    "{name} and the source commands after it not sent: the main zone is not on"
                ),
            );
            sent = i;
            break;
        }
        let (response, took) = if changes_source(name, &source_codes) {
            match send_source_command(ctx, &remote, name, &source_codes, watch_start).await {
                Ok(Switched::Done(answer)) => answer,
                Ok(Switched::Back(why)) => {
                    let _ = write!(
                        source_note,
                        ". {name} did not pass the mute guard: {why}. The source commands after it not sent"
                    );
                    sent = i + 1;
                    break;
                }
                Ok(Switched::NotSent(why)) => {
                    let _ = write!(
                        source_note,
                        ". {name} and the source commands after it not sent: {why}"
                    );
                    sent = i;
                    break;
                }
                // As after a rise that was not lowered: no more command, and the set back selects
                // no source.
                Ok(Switched::VolumeStop(why)) => {
                    volume.stop = true;
                    let text = guard_stop(ctx, None, &format!("{name}: {why}")).fail.msg;
                    return Err(Fail::new(format!(
                        "{text}. Earlier problems: {}",
                        problems.join(" | ")
                    )));
                }
                Err(e) => {
                    return Err(Fail::new(format!(
                        "{name}: {e}. Earlier problems: {}",
                        problems.join(" | ")
                    )));
                }
            }
        } else if let Some(why) = subwoofer_stop(ctx, &subwoofer_changes, name, saved_on).await {
            kept_on.push(format!("{name}: {why}"));
            // Not sent. The steps after a command that was answered OK still run.
            (json!({ "code": 200 }), Duration::ZERO)
        } else if let Some(why) = speaker_stop(ctx, &speaker_changes, name).await {
            kept_on.push(format!("{name}: {why}"));
            // Not sent. The steps after a command that was answered OK still run.
            (json!({ "code": 200 }), Duration::ZERO)
        } else {
            ctx.client
                .command("remote", &remote, "send_cmd", json!({ "command": name }))
                .await?
        };
        // A command that the driver did not do is answered OK too, for example when the receiver
        // state does not allow it: it is counted like a command that was done.
        if driver_refused(&response) {
            let reason = response["msg_data"]["message"]
                .as_str()
                .unwrap_or("no reason");
            refused.push(format!("{name}: {reason}"));
        } else if response["code"] != 200 {
            problems.push(format!("{name}: code {}", response["code"]));
        } else if took > Duration::from_secs(10) {
            problems.push(format!("{name}: took {} ms", took.as_millis()));
        }
        ctx.client.listen_ms(300).await?;
        preset_sent |= name.starts_with("SPEAKER_PRESET");
        if response["code"] == 200 && !wait_for_filter(ctx, name).await? {
            problems.push(format!("{name}: the receiver did not select the filter"));
        }
        // The cached values decide if the receiver is asked: the second connection follows the
        // changes of the receiver. The receiver is asked before anything is sent.
        let seen = highest(
            current_volume(ctx),
            ctx.oracle.as_ref().and_then(Oracle::volume),
        );
        if seen.is_some_and(|v| above_baseline(v, baseline)) {
            volume.stop = true;
            let real = match receiver_volume(ctx).await {
                Ok(real) => real,
                Err(e) => {
                    let text = format!("{name}: the volume could not be read: {e}");
                    note_rise(ctx, Raised::new(text.clone(), false));
                    return Err(Fail::new(format!(
                        "{text}. Earlier problems: {}",
                        problems.join(" | ")
                    )));
                }
            };
            if real.is_none_or(|v| above_baseline(v, baseline)) {
                let real = real.map_or_else(|| "an unknown volume".to_owned(), |v| v.to_string());
                let sent = match lower_volume(ctx, baseline).await {
                    Ok(sent) => sent,
                    Err(e) => {
                        let text = format!(
                            "{name}: the volume went to {real}, above {limit}, not lowered: {e}"
                        );
                        note_rise(ctx, Raised::new(text.clone(), false));
                        return Err(Fail::new(format!(
                            "{text}. Earlier problems: {}",
                            problems.join(" | ")
                        )));
                    }
                };
                let done = sent.map_or_else(
                    || "nothing was sent: the receiver is not above it now".to_owned(),
                    |sent| format!("it was lowered to {sent}"),
                );
                let text = format!("{name}: the volume went to {real}, above {limit}, {done}");
                note_rise(ctx, Raised::new(text.clone(), true));
                problems.push(text);
            }
            volume.stop = false;
        }
        if i % 10 == 9 {
            // Source commands go last: if `name` is one, the source can play.
            if changes_source(name, &source_codes) {
                let at = format!("after {name}");
                let go_on = watched_compare(
                    ctx,
                    watch_start,
                    &at,
                    "while the entities were compared after the source commands",
                    volume,
                    &mut problems,
                    async |ctx: &mut Ctx, problems: &mut Vec<String>| {
                        compare_group(ctx, name, preset_sent, problems).await
                    },
                )
                .await?;
                if !go_on {
                    problems.insert(
                        0,
                        format!("the commands after {name} not sent: {STOP_TEXT}"),
                    );
                    sent = i + 1;
                    break;
                }
            } else {
                compare_group(ctx, name, preset_sent, &mut problems).await?;
            }
            preset_sent = false;
        }
    }
    watched_compare(
        ctx,
        watch_start,
        "at the end",
        "while the entities were compared at the end",
        volume,
        &mut problems,
        async |ctx: &mut Ctx, _: &mut Vec<String>| {
            verify_fresh(ctx)
                .await
                .map_err(|e| Fail::new(format!("at the end: {e}")))
        },
    )
    .await?;
    let sent = sent - kept_on.len();
    let kept_note = if kept_on.is_empty() {
        String::new()
    } else {
        format!(", not sent because of the Dirac Live filters: {kept_on:?}")
    };
    if problems.is_empty() {
        // The effect of one command is not checked: only that the entities showed the values of
        // the receiver after each group of 10 commands.
        Ok(format!(
            "{sent} of {} commands sent, {} answered OK ({} refused with a reason: {refused:?}){source_note}{kept_note}, the effect of each is not verified, entities matched the receiver after every 10 commands{start_note}",
            names.len(),
            sent - refused.len(),
            refused.len()
        ))
    } else {
        problems.truncate(12);
        Err(Fail::new(format!(
            "{sent} of {} commands sent{source_note}{kept_note}. Problems: {}{start_note}",
            names.len(),
            problems.join(" | ")
        )))
    }
}

/// Why [`send_commands`] does not send the command `name`, or `None` if it sends it. Only a
/// command of `changes`, the commands that change the on and off setting of the subwoofers, can
/// get a reason, see [`subwoofer::left_out`]. The second connection asks the receiver for its
/// Dirac Live slots right before the command (see [`subwoofer::keep_on`]): a command before it,
/// for example a speaker preset, can change them. Without the second connection the slots are
/// not known.
async fn subwoofer_stop(
    ctx: &Ctx,
    changes: &[(&str, subwoofer::Change)],
    name: &str,
    saved_on: bool,
) -> Option<String> {
    let (_, change) = changes.iter().find(|(changed, _)| *changed == name)?;
    let keep_on = match &ctx.oracle {
        Some(oracle) => subwoofer::keep_on(oracle.avr()).await,
        None => Some(subwoofer::NOT_KNOWN),
    };
    subwoofer::left_out(*change, keep_on, saved_on)
}

/// Why [`send_commands`] does not send the command `name`, or `None` if it sends it. Only a
/// command of `changes`, the commands that change a speaker setting, can get a reason. The second
/// connection asks the receiver for its Dirac Live filter right before the command (see
/// [`subwoofer::keep_speakers`]): a command before it can select a filter. Without the second
/// connection the filter is not known.
async fn speaker_stop(ctx: &Ctx, changes: &[&str], name: &str) -> Option<&'static str> {
    if !changes.contains(&name) {
        return None;
    }
    match &ctx.oracle {
        Some(oracle) => subwoofer::keep_speakers(oracle.avr()).await,
        None => Some(subwoofer::FILTER_NOT_KNOWN),
    }
}

/// Send the source or tuner command `name` of the remote entity `remote` with the mute guard, see
/// [`guard::select`]. `start` is the volume at the start of the commands, on the scale of the
/// Remote (dB plus 80), for the unmute. The target is the source of the code of `name` in
/// `source_codes`; the guard waits until the driver shows its name ([`driver_label`]) and the
/// second connection reports it, see [`driver_select`] with [`SelectCommand::Remote`]: a command
/// that the driver refuses on the first try is done, and its answer says so.
/// [`Switched::NotSent`], and nothing is sent, if the tables give `name` more than one code, or if
/// the guard does not start (for example when the driver has no single name for the source). Error,
/// and nothing is sent, if [`Source::from_name`] does not read the code. Returns the answer of the
/// driver and the time it took.
async fn send_source_command(
    ctx: &mut Ctx,
    remote: &str,
    name: &str,
    source_codes: &[(&str, &str)],
    start: f64,
) -> Result<Switched<(Value, Duration)>, Fail> {
    let code = match code_of(source_codes, name) {
        CodeOf::One(code) => Some(code),
        CodeOf::None => None,
        CodeOf::Many => {
            return Ok(Switched::NotSent(format!(
                "the command tables give {name} more than one source code: no source is selected"
            )));
        }
    };
    let target = code
        .and_then(Source::from_name)
        .ok_or_else(|| Fail::new(format!("{name} has no known source code")))?;
    let command = SelectCommand::Remote { remote, name };
    let switched = driver_select(ctx, start, &target, SOURCE_COMMAND_SECS, command).await?;
    Ok(switched.map(|selected| selected.value))
}

/// The source code of a simple command in the command tables, see [`code_of`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeOf<'a> {
    /// No table gives the command a code.
    None,
    /// The tables give the command this code, maybe more than once.
    One(&'a str),
    /// The tables give the command different codes.
    Many,
}

/// The source code of the command `name` in `source_codes`, the pairs of command name and code.
fn code_of<'a>(source_codes: &[(&str, &'a str)], name: &str) -> CodeOf<'a> {
    let mut codes = source_codes
        .iter()
        .filter(|(n, _)| *n == name)
        .map(|(_, code)| *code);
    match codes.next() {
        None => CodeOf::None,
        Some(code) if codes.all(|other| other == code) => CodeOf::One(code),
        Some(_) => CodeOf::Many,
    }
}

/// The longest wait in seconds until the driver shows the source of a source command, see
/// [`send_source_command`].
const SOURCE_COMMAND_SECS: u64 = 12;

/// Run the compare `wait` of [`send_commands`] with [`watched_any`] and the start volume `start`: a
/// source command can play. The watch reads the volume once more after the wait. A rise goes to
/// `problems` with the prefix `at`, so it fails the check. After a rise that was not lowered or a
/// failed volume read, `volume.stop` is set and the result is `Ok(false)`: no more command is sent.
/// Error if `wait` fails; the error then has the rise too. `when` says in the text when the volume
/// was read during the wait.
async fn watched_compare(
    ctx: &mut Ctx,
    start: f64,
    at: &str,
    when: &str,
    volume: &mut CommandVolume,
    problems: &mut Vec<String>,
    wait: impl AsyncFnOnce(&mut Ctx, &mut Vec<String>) -> Result<(), Fail>,
) -> Result<bool, Fail> {
    let waited = watched_any(ctx, start, when, async |ctx: &mut Ctx| {
        wait(ctx, &mut *problems).await
    })
    .await;
    let (result, rise) = match waited {
        Ok(Watched::Ended(rise)) => (Ok(()), Some(rise)),
        waited => end_watch(waited),
    };
    let stop = stops(&rise);
    volume.stop |= stop;
    match (result, rise) {
        (Ok(()), Some(rise)) => problems.push(format!("{at}: {}", rise.fail)),
        (result, rise) => add_failure(result, rise_result(rise))?,
    }
    Ok(!stop)
}

/// A source may be selected: the receiver gives its name, the source names page gives its default
/// name, the receiver reports it as in use, and neither its telnet name, its display name nor any
/// of its other names contains a name of `--avoid-sources`, without case. Tuner sources only with
/// a tuner. Without `--avoid-sources`, no source.
///
/// A source without a default name is not on the names page, so the name of the device on its
/// input is not known either. Without a name, the receiver may not have sent it yet.
fn may_send_source(opt: &crate::Options, info: &SourceInfo, tuner: bool) -> bool {
    if !tuner && TUNERS.contains(&info.source) {
        return false;
    }
    if info.in_use != Some(true) || info.name.is_none() || info.default_name.is_none() {
        return false;
    }
    [
        info.source.select_text(),
        Some(info.source.display_name()),
        info.name.as_deref(),
        info.default_name.as_deref(),
        info.auto_name.as_deref(),
    ]
    .into_iter()
    .flatten()
    .all(|name| opt.may_select(name))
}

/// The simple command `name` can change the source: a source command or a tuner command.
fn changes_source(name: &str, source_codes: &[(&str, &str)]) -> bool {
    name.starts_with("TUNER_") || source_codes.iter().any(|(n, _)| *n == name)
}

/// The tuner sources.
const TUNERS: [Source; 2] = [Source::Tuner, Source::HdRadio];

/// Which source and tuner commands the simple command check sends.
struct SourcePlan {
    /// The start source may be selected. The set back at the end selects it again, so no source
    /// or tuner command is sent without it.
    start_ok: bool,
    /// The sources that may be selected.
    allowed: Vec<Source>,
    /// Why no source command is sent, when `start_ok` is false.
    why: String,
}

impl SourcePlan {
    /// The plan for the start source `start`.
    fn new(rule: &SourceRule<'_>, start: Option<&Source>) -> Self {
        let start_ok = start.is_some_and(|source| rule.source_ok(source));
        let allowed = rule
            .sources
            .iter()
            .filter(|s| may_send_source(rule.opt, s, rule.tuner))
            .map(|s| s.source.clone())
            .collect();
        let why = if start_ok {
            String::new()
        } else {
            format!(
                "the start source {} may not be selected",
                start.map_or("(unknown)", Source::display_name)
            )
        };
        Self {
            start_ok,
            allowed,
            why,
        }
    }

    /// No source or tuner command, for this reason.
    fn none(why: String) -> Self {
        Self {
            start_ok: false,
            allowed: Vec::new(),
            why,
        }
    }

    /// The source may be selected.
    fn allows(&self, source: &Source) -> bool {
        self.allowed.iter().any(|a| a.is_same(source))
    }

    /// A simple command may be sent. `changes` tells if it can change the source (see
    /// [`changes_source`]). `code` is the telnet name of the source that it selects (see
    /// [`code_of`]). A command that can change the source is sent only with the start source
    /// allowed and exactly one code, a known source that may be selected: the mute guard needs
    /// the source.
    fn command_ok(&self, changes: bool, code: CodeOf<'_>) -> bool {
        if !changes {
            return true;
        }
        let CodeOf::One(c) = code else {
            return false;
        };
        self.start_ok && Source::from_name(c).is_some_and(|s| self.allows(&s))
    }
}

/// After a Dirac filter command, wait until the receiver has the filter: until the driver sees
/// the new filter, it can block a tone control command. It answers such a command OK and the
/// value does not change. False if the receiver did not select it.
async fn wait_for_filter(ctx: &mut Ctx, name: &str) -> Result<bool, Fail> {
    let Some(filter) = dirac_filter(name) else {
        return Ok(true);
    };
    if oracle_dirac(ctx).is_none() || empty_slot(ctx, filter) {
        return Ok(true);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while oracle_dirac(ctx) != Some(filter) && Instant::now() < deadline {
        ctx.client.listen_ms(200).await?;
    }
    let selected = oracle_dirac(ctx) == Some(filter);
    ctx.client.listen_ms(300).await?;
    Ok(selected)
}

/// Compare the entities with the receiver after a group of commands. Fails if the receiver is
/// not on anymore.
async fn compare_group(
    ctx: &mut Ctx,
    name: &str,
    preset_sent: bool,
    problems: &mut Vec<String>,
) -> Result<(), Fail> {
    if preset_sent
        && let Some(oracle) = &ctx.oracle
        && let Err(e) = oracle.ask_after_preset().await
    {
        problems.push(format!(
            "after {name}: values of the speaker preset not asked: {e}"
        ));
    }
    if let Err(e) = verify_all(ctx, 6).await {
        problems.push(format!("after {name}: {e}"));
    }
    ensure_on(ctx).await.map_err(|e| {
        Fail::new(format!(
            "after {name}: {e}. Earlier problems: {}",
            problems.join(" | ")
        ))
    })
}

// ---------------------------------------------------------------- extra entities

/// Note of [`extra_entities`] when the tone control is off at the start.
const TONE_OFF_NOTE: &str = "tone control is off, not toggled";

/// If [`extra_entities`] toggles the tone control from the switch state `before`: only when it is
/// on. Then the tone control goes off and on again, so the check never switches on a tone control
/// that was off: its bass and treble levels can make the sound louder.
fn tone_toggled(before: &str) -> bool {
    before == "ON"
}

/// Why [`extra_entities`] does not change the bass, from [`bass_skip`], or `None` if it may be
/// changed. `tone` is the id of the tone control switch.
async fn extra_bass_skip(ctx: &mut Ctx, tone: &str) -> Result<Option<String>, Fail> {
    let state = ctx.client.text(tone, "state");
    let id = ctx.select("dirac_filter");
    let select = entity_ids(ctx)
        .await?
        .contains(&id)
        .then(|| ctx.client.text(&id, "current_option"));
    let config = read_config(ctx).await?;
    let supported = config_device(ctx, &config)?["is_dirac_supported"] == true;
    let off = dirac_off(oracle_dirac(ctx), select.as_deref(), supported);
    Ok(bass_skip(&state, off))
}

/// Switch the tone control off and on again if it is on (see [`tone_toggled`]), and change the
/// bass level, then restore both. The bass is changed only if [`bass_skip`] allows it: with the
/// tone control on and the Dirac filter off. The triggers and the Bluetooth transmitter are not
/// changed: they can switch other equipment. The changes and the set back are watched with the
/// start volume from [`start_volume`], see [`watched`]: a rise is lowered and fails.
pub async fn extra_entities(ctx: &mut Ctx) -> Check {
    ensure_on(ctx).await?;
    verify_fresh(ctx).await?;
    let mut notes = Vec::new();

    let tone = format!("switch.tone_control.{}", ctx.key);
    let before = ctx.client.text(&tone, "state");
    ensure!(
        before == "ON" || before == "OFF",
        "tone control switch shows {before}"
    );
    let bass = format!("number.bass.{}", ctx.key);
    // What the body can have changed: only these are set back.
    let mut tone_changed = false;
    // The bass level before its change. `None` while the bass is not changed.
    let mut bass_start = None;
    // The tone and bass changes can make the sound louder: the receiver volume is watched.
    let volume = setting_start(ctx).await?;
    let waited = watched(
        ctx,
        volume,
        "while the tone was changed",
        async |ctx: &mut Ctx| {
            if tone_toggled(&before) {
                tone_changed = true;
                let (response, _) = ctx
                    .client
                    .command("switch", &tone, "toggle", json!({}))
                    .await?;
                if driver_refused(&response) {
                    tone_changed = false;
                    // Only a command that the driver does not support is refused (code 501). A
                    // command that is blocked, for example by a Dirac filter, is answered OK and
                    // the value does not change.
                    notes.push(format!(
                        "tone control refused: {}",
                        response["msg_data"]["message"]
                            .as_str()
                            .unwrap_or("no reason")
                    ));
                } else {
                    ensure!(response["code"] == 200, "toggle: code {}", response["code"]);
                    if ctx
                        .client
                        .wait_text(&tone, "state", 6, "OFF")
                        .await
                        .is_err()
                    {
                        // The receiver can ignore it, for example in a direct sound mode, or
                        // the driver blocked it and sent nothing. The driver is right if it
                        // shows what the receiver has.
                        verify_all(ctx, 3).await?;
                        notes.push("tone control: did not change (see the driver log)".to_owned());
                    } else {
                        verify_all(ctx, 6).await?;
                        ctx.client
                            .command_ok("switch", &tone, "toggle", json!({}))
                            .await?;
                        ctx.client.wait_text(&tone, "state", 6, &before).await?;
                        verify_all(ctx, 6).await?;
                        notes.push("tone control toggled and restored".to_owned());
                    }
                }
            } else {
                notes.push(TONE_OFF_NOTE.to_owned());
            }

            if let Some(why) = extra_bass_skip(ctx, &tone).await? {
                notes.push(format!("bass not changed: {why}"));
                return Ok(notes.join(", "));
            }
            let (step, min) = bass_range(ctx, &bass).await?;
            let start = ctx.client.attr(&bass, "value").and_then(whole_db);
            // Down first, then back up: the bass is never above its start.
            match start.map(|start| (start, bass_lower(start, step, min))) {
                None => notes.push("bass has no value".to_owned()),
                Some((start, None)) => {
                    notes.push(format!("bass {start} dB is the lowest value, not changed"));
                }
                Some((start, Some(moved))) => {
                    bass_start = Some(start);
                    let (response, _) = ctx
                        .client
                        .command("number", &bass, "decrement", json!({}))
                        .await?;
                    if driver_refused(&response) {
                        bass_start = None;
                        // Only a command that the driver does not support is refused (code
                        // 501). A command that is blocked, for example by a Dirac filter, is
                        // answered OK and the value does not change.
                        notes.push(format!(
                            "bass refused: {}",
                            response["msg_data"]["message"]
                                .as_str()
                                .unwrap_or("no reason")
                        ));
                        return Ok(notes.join(", "));
                    }
                    ensure!(
                        response["code"] == 200,
                        "decrement: code {}",
                        response["code"]
                    );
                    let moved_to = ctx
                        .client
                        .wait_attr(&bass, "value", 6, |v| whole_db(v) == Some(moved))
                        .await;
                    if moved_to.is_err() {
                        verify_all(ctx, 3).await?;
                        notes.push("bass: did not change (see the driver log)".to_owned());
                    } else {
                        verify_all(ctx, 6).await?;
                        ctx.client
                            .command_ok("number", &bass, "increment", json!({}))
                            .await?;
                        ctx.client
                            .wait_attr(&bass, "value", 6, |v| whole_db(v) == Some(start))
                            .await?;
                        verify_all(ctx, 6).await?;
                        notes.push(format!("bass {start} -> {moved} -> {start} dB"));
                    }
                }
            }
            Ok(notes.join(", "))
        },
    )
    .await;
    let result = with_rise(waited);
    let tone_before = tone_changed.then_some(before.as_str());
    let undo = with_rise(
        watched_any(
            ctx,
            volume,
            "while the tone was set back",
            async |ctx: &mut Ctx| {
                tone_back(ctx, &tone, tone_before, &bass, bass_start, result.is_err()).await
            },
        )
        .await,
    );
    first_error(result, undo)
}

/// Set the tone control switch back to `tone_before`, then the bass level back to `bass_start`.
/// `None` means that the check did not change the value: nothing is sent for it. Without `force`,
/// a value that the driver shows as the old one is not sent. The bass is read with [`whole_db`].
async fn tone_back(
    ctx: &mut Ctx,
    tone: &str,
    tone_before: Option<&str>,
    bass: &str,
    bass_start: Option<i64>,
    force: bool,
) -> Result<(), Fail> {
    ctx.client.listen_ms(300).await?;
    let tone_result = async {
        if let Some(tone_before) = tone_before
            && (force || ctx.client.text(tone, "state") != tone_before)
        {
            let cmd = if tone_before == "ON" { "on" } else { "off" };
            ctx.client
                .command_ok("switch", tone, cmd, json!({}))
                .await?;
            ctx.client.wait_text(tone, "state", 6, tone_before).await?;
        }
        Ok(())
    }
    .await;
    let bass_result = async {
        if let Some(start) = bass_start
            && (force || ctx.client.attr(bass, "value").and_then(whole_db) != Some(start))
        {
            ctx.client
                .command_ok("number", bass, "set_value", json!({ "value": start }))
                .await?;
            ctx.client
                .wait_attr(bass, "value", 6, |v| whole_db(v) == Some(start))
                .await?;
        }
        Ok(())
    }
    .await;
    join_errors(tone_result, bass_result)
}

/// A number that [`sound_number_steps`] changes by one step.
struct StepNumber {
    /// The name in the entity id.
    name: &'static str,
    /// The name in the notes.
    label: &'static str,
    /// The start of the telnet line with the value.
    line: &'static str,
    unit: &'static str,
    /// One step must change the value by exactly 1.
    one: bool,
    /// The telnet line has the value without its minus sign.
    negative: bool,
}

/// The numbers of [`sound_number_steps`].
const STEP_NUMBERS: [StepNumber; 2] = [
    StepNumber {
        name: "lfe_level",
        label: "LFE level",
        line: "PSLFE ",
        unit: "dB",
        one: true,
        negative: true,
    },
    StepNumber {
        name: "audio_delay",
        label: "audio delay",
        line: "PSDELAY ",
        unit: "ms",
        one: false,
        negative: false,
    },
];

/// The queries that [`sound_number_steps`] saves: the source and the values of [`STEP_NUMBERS`].
const STEP_QUERIES: [&str; 3] = ["SI?", "PSLFE ?", "PSDELAY ?"];

/// A number that [`sound_number_steps`] changes: its entity id, the value at the start and the
/// direction of the first step.
struct StepPlan {
    number: &'static StepNumber,
    id: String,
    start: i64,
    up: bool,
}

/// The first step of a number goes down (`true`) or up, from the value `start` in the range `min`
/// to `max`. Down first, then back up: the number is never above its start. Only at the lowest
/// value the first step goes up. `None` if the range has no other value: the number is not
/// changed.
fn first_step_down(start: i64, min: i64, max: i64) -> Option<bool> {
    if start > min {
        Some(true)
    } else if start < max {
        Some(false)
    } else {
        None
    }
}

/// The value of `number` in its saved telnet line `line`, for example -3 for `PSLFE 03` and 120
/// for `PSDELAY 120`. `None` if the line is not the line of the number with only digits.
fn saved_value(number: &StepNumber, line: &str) -> Option<i64> {
    let digits = line.strip_prefix(number.line)?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: i64 = digits.parse().ok()?;
    Some(if number.negative { -value } else { value })
}

/// Error with both values unless the receiver line `line` has the value `driver` that the driver
/// shows. A set back to another value than the one of the receiver could leave the number above
/// its real start.
fn same_start(number: &StepNumber, driver: i64, line: &str) -> Result<(), String> {
    if saved_value(number, line) == Some(driver) {
        return Ok(());
    }
    let (label, unit) = (number.label, number.unit);
    Err(format!(
        "{label}: the driver shows {driver} {unit}, the receiver has `{line}`"
    ))
}

/// The change of the value after the first step, from `start` to `moved`. Error if the value went
/// the other way, or if a number with [`StepNumber::one`] changed by more than 1.
fn step_change(number: &StepNumber, start: i64, moved: i64, up: bool) -> Result<i64, String> {
    let change = moved.saturating_sub(start);
    let (label, unit) = (number.label, number.unit);
    let way = if up { "increment" } else { "decrement" };
    if (change > 0) != up || change == 0 {
        return Err(format!("{label}: {way} changed {start} to {moved} {unit}"));
    }
    if number.one && change.abs() != 1 {
        return Err(format!(
            "{label}: {way} changed {start} to {moved} {unit}, not by 1"
        ));
    }
    Ok(change)
}

/// Check the direction and the size of one step of the LFE level and the audio delay numbers
/// ([`STEP_NUMBERS`]): send `decrement`, wait for the new value, send `increment` and wait for the
/// start value. The number is never above its start value, except at its lowest value: then it
/// steps up first, see [`first_step_down`]. If a step goes the wrong way or does not return to
/// the start value, the number can be above its start value until the set back. A number is not
/// changed if the driver does not offer it, if the entity has no range, if it has no value, if
/// the second connection did not read its value, or if the range has only one value. A number
/// whose driver value is not the value in the saved line of the second connection is not changed
/// either, and the check fails, see [`same_start`]. A number that keeps its start value after the
/// first step gets a note and no second step: the receiver does not take the step, for example
/// while a Dirac filter is active. Such a number is still set back with `set_value`: the receiver
/// can take the step late. The check is skipped if no number changed.
///
/// The check sends through the driver `increment`, `decrement` and, in the set back, `set_value`
/// with the start value, to these two numbers, and a power on if the receiver is off
/// ([`ensure_on`]): that lowers a volume above the limit or above the start volume of the run,
/// and mutes the receiver if the volume cannot be read after the power on. After a rise of the
/// volume, the volume watch lowers the volume through the driver, see [`lower_volume`]. The full
/// list of what the check can send is in the README of the tool, section "Checks", at
/// `sound_number_steps`. The start values and the source are saved to the restore file first (see
/// [`restore::save`]): after a stop, the next run sets them back. At the end the saved lines are
/// compared on the second connection, and a line that differs is sent again with
/// [`restore::write`], only while the start source is selected. The changes and the set back are
/// watched with the start volume from [`setting_start`], see [`watched`]: a rise is lowered and
/// fails.
pub async fn sound_number_steps(ctx: &mut Ctx) -> Check {
    ensure_on(ctx).await?;
    // A copy that shares the connection: `watched_any` needs `ctx` while the set back uses it.
    let Some(oracle) = ctx.oracle.clone() else {
        return Err(Fail::skip("needs the second connection"));
    };
    restore::ensure_nothing_left()?;
    let volume = setting_start(ctx).await?;
    let avr = oracle.avr();
    let queries = restore::Queries::for_commands(&avr.info(), ["PSLFE UP", "PSDELAY UP"]);
    let mut saved = restore::read_for_save(avr, &queries.any_of(&STEP_QUERIES)).await?;
    restore::ensure_source(saved.lines())?;
    saved.keep_sendable();
    // The check does not change the source. A marked line is never sent, so a file left by a stop
    // never selects a source.
    saved.mark_source();

    let entities = entity_list(ctx).await?;
    let mut notes = Vec::new();
    // The numbers whose driver value is not the value of the receiver: the check fails.
    let mut different = Vec::new();
    let mut plans = Vec::new();
    for number in &STEP_NUMBERS {
        let label = number.label;
        let id = format!("number.{}.{}", number.name, ctx.key);
        let Some(entity) = entities.iter().find(|e| e["entity_id"] == id.as_str()) else {
            notes.push(format!("{label}: not offered"));
            continue;
        };
        let range = |name: &str| whole_db(&entity["options"][name]);
        let (Some(min), Some(max)) = (range("min"), range("max")) else {
            notes.push(format!("{label}: no range"));
            continue;
        };
        let Some(start) = ctx.client.attr(&id, "value").and_then(whole_db) else {
            notes.push(format!("{label}: no value"));
            continue;
        };
        // Without a saved line, a stop could leave the value changed.
        let Some(line) = saved.lines().iter().find(|l| l.starts_with(number.line)) else {
            notes.push(format!("{label}: not read on the second connection"));
            continue;
        };
        if let Err(differs) = same_start(number, start, line) {
            notes.push(differs.clone());
            different.push(differs);
            continue;
        }
        match first_step_down(start, min, max) {
            Some(down) => plans.push(StepPlan {
                number,
                id,
                start,
                up: !down,
            }),
            None => notes.push(format!(
                "{label}: {start} {} is the only value of the range",
                number.unit
            )),
        }
    }
    if plans.is_empty() {
        ensure!(
            different.is_empty(),
            "nothing changed: {}",
            notes.join(", ")
        );
        return Err(Fail::skip(format!("nothing changed: {}", notes.join(", "))));
    }
    restore::save(saved.lines()).await?;
    // The numbers that got a command: only these are set back through the driver.
    let mut sent = 0;
    // The numbers that kept their start value after the first step.
    let mut unchanged = 0;
    let waited = watched(
        ctx,
        volume,
        "while a sound number was changed",
        async |ctx: &mut Ctx| {
            for plan in &plans {
                let StepPlan {
                    number,
                    id,
                    start,
                    up,
                } = plan;
                let (first, second) = if *up {
                    ("increment", "decrement")
                } else {
                    ("decrement", "increment")
                };
                sent += 1;
                ctx.client
                    .command_ok("number", id, first, json!({}))
                    .await?;
                let moved = ctx
                    .client
                    .wait_attr(id, "value", 6, |v| whole_db(v).is_some_and(|v| v != *start))
                    .await;
                let moved = match moved {
                    Ok(moved) => whole_db(&moved).unwrap_or(*start),
                    // The receiver does not take the step, for example while a Dirac filter is
                    // active: the number has its start value, so there is no step to check.
                    Err(e)
                        if e.to_string().contains("no expected value")
                            && ctx.client.attr(id, "value").and_then(whole_db) == Some(*start) =>
                    {
                        unchanged += 1;
                        notes.push(format!("{}: {first} did not change it", number.label));
                        continue;
                    }
                    Err(e) => {
                        return Err(Fail::new(format!(
                            "{}: {first} did not change it: {e}",
                            number.label
                        )));
                    }
                };
                let change = step_change(number, *start, moved, *up).map_err(Fail::new)?;
                ctx.client
                    .command_ok("number", id, second, json!({}))
                    .await?;
                ctx.client
                    .wait_attr(id, "value", 6, |v| whole_db(v) == Some(*start))
                    .await
                    .map_err(|e| {
                        Fail::new(format!(
                            "{}: {second} did not go back to {start}: {e}",
                            number.label
                        ))
                    })?;
                notes.push(format!(
                    "{}: {first} {start} -> {moved} {unit} (step {change}), \
                     {second} back to {start}",
                    number.label,
                    unit = number.unit
                ));
            }
            Ok(())
        },
    )
    .await;
    let result = with_rise(waited);
    let changed = &plans[..sent];
    let undo = with_rise(
        watched_any(
            ctx,
            volume,
            "while the sound numbers were set back",
            async |ctx: &mut Ctx| {
                // A number that kept its start value is set back too: the receiver can take the
                // step late.
                let driver = steps_back(ctx, changed, result.is_err() || unchanged > 0).await;
                // The second connection reads the saved values and sends a line that differs.
                let receiver = saved_back(avr, &saved).await;
                join_errors(driver, receiver)
            },
        )
        .await,
    );
    let result = result.and_then(|()| {
        ensure!(different.is_empty(), "{}", notes.join(", "));
        if unchanged == plans.len() {
            return Err(Fail::skip(format!("nothing changed: {}", notes.join(", "))));
        }
        Ok(notes.join(", "))
    });
    first_error(result, undo)
}

/// Set each number of `changed` back to its start value with `set_value` through the driver.
/// Without `force`, a value that the driver shows as the start value is not sent. All numbers are
/// tried, also after an error.
async fn steps_back(ctx: &mut Ctx, changed: &[StepPlan], force: bool) -> Result<(), Fail> {
    ctx.client.listen_ms(300).await?;
    let mut result = Ok(());
    for plan in changed {
        let StepPlan { id, start, .. } = plan;
        let back = async {
            if force || ctx.client.attr(id, "value").and_then(whole_db) != Some(*start) {
                ctx.client
                    .command_ok("number", id, "set_value", json!({ "value": start }))
                    .await?;
                ctx.client
                    .wait_attr(id, "value", 6, |v| whole_db(v) == Some(*start))
                    .await?;
            }
            Ok(())
        }
        .await;
        result = join_errors(result, back);
    }
    result
}

/// Compare the saved lines of [`sound_number_steps`] with the receiver and send the lines that
/// differ, see [`restore::write`]. The restore file is removed when the receiver has all saved
/// values. Else it stays, and the error names the lines.
async fn saved_back(avr: &denon_marantz::Avr, saved: &restore::Saved<'_>) -> Result<(), Fail> {
    let missed = restore::write(avr, saved, restore::SourceSend::Never).await?;
    if let Some(why) = missed.stopped() {
        return Err(Fail::new(format!(
            "the set back stopped: {why}. The values stay in {}",
            restore::FILE.display()
        )));
    }
    let late = missed.late_note();
    let missed = missed.into_lines();
    ensure!(
        missed.is_empty(),
        "{missed:?}{late}. The values stay in {}",
        restore::FILE.display()
    );
    restore::forget().await;
    Ok(())
}

/// The position may differ this much from the one of the second HEOS connection, in seconds.
const HEOS_POSITION_SLACK: i64 = 4;

/// HEOS: what plays, the position, the number of events and play and pause, compared with a second
/// HEOS connection. If HEOS does not play on the main zone, the owner is asked to start it, see
/// [`start_heos`]. The check sends no volume command, except the lowering after a power on, the
/// lowering with [`cap_volume`] in [`start_heos`], the lowering of a volume above the start volume
/// by the volume watch (see [`start_heos`], [`heos_compare`] and [`heos_played_watched`]) and in
/// [`heos_end`], and in the set back of the source. If the owner was asked to start HEOS, the end
/// steps of [`heos_end`] run, also after a failure: HEOS is paused or stopped, a volume above the
/// start volume is lowered and the start source is set back. If the check switched the receiver on
/// and the owner did not start HEOS, a skip puts the receiver back to standby with
/// [`standby_again`]. The `repeat` and `shuffle` features of the media player are read at the
/// start ([`modes_at_start`]), while HEOS plays and after the wake-up at the end of the compare
/// (both in [`heos_playing_checks`]), and after the end steps ([`modes_after_set_back`]); the
/// result has a line with the time for each read. It also has the number of driver lines with
/// [`FEATURES_LINE`] that were logged in the check; the number fails nothing.
pub async fn heos(ctx: &mut Ctx) -> Check {
    use denon_marantz_heos::Heos;
    let mp = ctx.mp();
    let log_start = ctx.driver.line_end().await;
    let features = player_features(ctx, &mp).await?;
    let mut reads = Vec::with_capacity(4);
    modes_at_start(ctx, &features, &mut reads)?;
    let heos = match Heos::connect(ctx.opt.address.as_str()).await {
        Ok(heos) => heos,
        Err(e) => {
            // While HEOS is not known, the driver offers the HEOS features already.
            let config = read_config(ctx).await?;
            ensure!(
                config_device(ctx, &config)?["heos"] != json!(true),
                "the driver saved that the receiver has HEOS, but HEOS does not answer: {e}"
            );
            return Err(Fail::skip(format!("no HEOS: {e}")));
        }
    };
    let mut started = None;
    let result = heos_compare(ctx, &heos, &features, &mut started, &mut reads).await;
    let ended = started.is_some();
    let result = match started {
        Some(start) => {
            let result = heos_end(ctx, &heos, &start, result).await;
            match result {
                // The receiver was switched on only for HEOS, and the owner did not start it.
                Err(e) if e.skip && start.was_off && !start.answered => {
                    Err(standby_again(ctx, e).await)
                }
                result => result,
            }
        }
        None => result,
    };
    let result = if ended {
        let back = modes_after_set_back(ctx, &mp, &mut reads).await;
        add_failure(result, back)
    } else {
        result
    };
    heos.close().await;
    let lines = ctx
        .driver
        .log_from(log_start)
        .await
        .driver_count(FEATURES_LINE);
    add_back_note(
        result,
        Ok::<_, Fail>(format!(
            "feature reads:\n  {}\nmedia player features lines of the driver: {lines}",
            reads.join("\n  ")
        )),
    )
}

/// Part of the driver line that says that the features of the media player changed.
const FEATURES_LINE: &str = "] media player features: ";

/// The longest time [`wait_modes`] asks again.
const MODES_WAIT: Duration = Duration::from_secs(5);

/// The features of the media player `mp` in the available entities of the driver. The read sends
/// nothing to the receiver.
async fn player_features(ctx: &mut Ctx, mp: &str) -> Result<Vec<String>, Fail> {
    let entities = entity_list(ctx).await?;
    Ok(entities
        .iter()
        .find(|e| e["entity_id"] == json!(mp))
        .map_or_default(|e| strings(&e["features"])))
}

/// `features` lists `repeat`, and it lists `shuffle`.
fn modes(features: &[String]) -> (bool, bool) {
    let lists = |name| features.iter().any(|f| f == name);
    (lists("repeat"), lists("shuffle"))
}

/// A line of [`heos`] for a read of the features of the media player, with the time of day:
/// `when` says when it was read, `found` is the answer of [`modes`], `rest` is added as it is.
/// It is also shown.
fn modes_line(when: &str, found: (bool, bool), rest: impl std::fmt::Display) -> String {
    let listed = |is: bool| if is { "listed" } else { "not listed" };
    let line = format!(
        "{} {when}: repeat {}, shuffle {}{rest}",
        jiff::Timestamp::now(),
        listed(found.0),
        listed(found.1)
    );
    crate::say(&line);
    line
}

/// The main zone source of the second connection is not network audio. `None` without that
/// connection or if the source is not known.
fn main_not_net_audio(ctx: &Ctx) -> Option<bool> {
    let state = ctx.oracle.as_ref()?.state();
    state.zone(Zone::Main).source.as_ref()?;
    Some(state.main_playing_kind() != Some(PlayingKind::NetAudio))
}

/// The first feature read of [`heos`]: `features` of the media player must list no `repeat` and
/// no `shuffle` if [`main_not_net_audio`] says that the source is not network audio. On a network
/// source or without a known source they are not compared: the driver can keep the two features
/// while the HEOS state is not known. Adds the line of [`modes_line`] to `reads`.
fn modes_at_start(ctx: &Ctx, features: &[String], reads: &mut Vec<String>) -> Result<(), Fail> {
    let found = modes(features);
    let when = "at the start";
    match main_not_net_audio(ctx) {
        Some(true) => {
            let line = modes_line(when, found, "");
            ensure!(
                found == (false, false),
                "the media player lists repeat or shuffle on a source that is not network \
                 audio: {line}"
            );
            reads.push(line);
        }
        Some(false) => reads.push(modes_line(
            when,
            found,
            ", not compared: the source is network audio",
        )),
        None => reads.push(modes_line(
            when,
            found,
            ", not compared: the source is not known",
        )),
    }
    Ok(())
}

/// Read the features of the media player `mp` until `repeat` and `shuffle` are both listed
/// (`want`) or both not listed, every 200 ms for at most [`MODES_WAIT`]: the sim gets no
/// `entity_available` events. Adds the line of [`modes_line`] for the last read to `reads`.
/// Fails if the last read does not fit.
async fn wait_modes(
    ctx: &mut Ctx,
    mp: &str,
    want: bool,
    when: &str,
    reads: &mut Vec<String>,
) -> Result<(), Fail> {
    let start = Instant::now();
    loop {
        let found = modes(&player_features(ctx, mp).await?);
        let fits = found == (want, want);
        if fits || start.elapsed() >= MODES_WAIT {
            let after = format!(" after {} ms", start.elapsed().as_millis());
            reads.push(modes_line(when, found, after));
            ensure!(
                fits,
                "{when}: the media player must list {} repeat and shuffle, it has repeat {}, \
                 shuffle {}",
                if want { "both" } else { "no" },
                found.0,
                found.1
            );
            return Ok(());
        }
        ctx.client.listen_ms(200).await?;
    }
}

/// The last feature read of [`heos`], after the end steps of [`heos_end`]: with a main zone
/// source that is not network audio (see [`main_not_net_audio`]), the media player must list no
/// `repeat` and no `shuffle`, see [`wait_modes`]. Else the features are not read: the source was
/// not set back.
async fn modes_after_set_back(
    ctx: &mut Ctx,
    mp: &str,
    reads: &mut Vec<String>,
) -> Result<(), Fail> {
    if main_not_net_audio(ctx) == Some(true) {
        wait_modes(ctx, mp, false, "after the source was set back", reads).await
    } else {
        reads.push(format!(
            "{} after the end steps: not read, the source is network audio or not known",
            jiff::Timestamp::now()
        ));
        Ok(())
    }
}

/// What [`start_heos`] read before it asked the owner to start HEOS, and if the owner said that
/// HEOS plays.
struct HeosStart {
    /// The HEOS player of the receiver.
    pid: denon_marantz_heos::PlayerId,
    /// The source that the driver showed.
    source: String,
    /// The source list of the driver.
    list: Vec<String>,
    /// The source from the second connection, see [`state_source`].
    receiver_source: Source,
    /// The start volume from [`start_volume`]: the limit for the set back of the source, for a
    /// rise at the end (see [`heos_end`]) and for a rise while the owner prompt of the set back
    /// waits.
    volume: f64,
    /// The receiver was off before [`start_heos`] switched it on, see [`was_off`].
    was_off: bool,
    /// The owner said that HEOS plays.
    answered: bool,
    /// A rise of the receiver volume was not lowered or a volume read failed: the source set back
    /// goes through the owner, see [`VOLUME_NOT_SAFE`].
    stop: bool,
}

/// The end steps of [`heos`] and of the track part of [`media_keys`] after the owner was asked to
/// start HEOS, added to the result `result`. The check first reads the events for 300 ms, or for
/// 2 s if the owner did not say that HEOS plays: HEOS can start a moment after the answer. The
/// volume is watched while it reads, see [`listen_watched`]. Then HEOS is paused or stopped with
/// [`end_heos_play`], watched with [`watched_any`] too, also after a stop: the watch lowers a
/// receiver volume above the start volume while or right after the pause (a failure). A rise of the
/// read and a rise of the pause are joined with [`join_rises`]. Then the start source is set back
/// with [`heos_source_back`]: through the owner if a rise was not lowered or a volume read failed,
/// here or before (see [`HeosStart::stop`]).
async fn heos_end(
    ctx: &mut Ctx,
    heos: &denon_marantz_heos::Heos,
    start: &HeosStart,
    result: Check,
) -> Check {
    let ms = if start.answered { 300 } else { 2000 };
    let (settle, ended) = listen_watched(ctx, ms, start.volume, "at the end").await;
    let paused = watched_any(
        ctx,
        start.volume,
        "while HEOS was paused or stopped",
        async |_: &mut Ctx| end_heos_play(heos, start.pid).await,
    )
    .await;
    let (paused, pause_rise) = match paused {
        Ok(Watched::Done(note)) => (Ok(note), None),
        Ok(Watched::After(note, rise)) => (Ok(note), Some(rise)),
        Ok(Watched::Ended(rise)) => (
            Err(Fail::new(format!(
                "HEOS not paused or stopped at the end: {ENDED_EARLY}"
            ))),
            Some(rise),
        ),
        Err(e) => (Err(e), None),
    };
    let result = add_back_note(result, paused);
    let rise = match (ended, pause_rise) {
        (Some(first), Some(second)) => Some(join_rises(first, second)),
        (first, second) => first.or(second),
    };
    let stop = start.stop || stops(&rise);
    // The source is set back also after a failed read: the owner can still be asked.
    let back = heos_source_back(ctx, start, stop).await;
    add_failure(
        add_set_back(first_error(result, settle), back),
        rise_result(rise),
    )
}

/// One rise with the texts of the rises `first` and `second`. It is lowered only if both were.
pub(crate) fn join_rises(first: Raised, second: Raised) -> Raised {
    // A rise that was not lowered goes last: its text ends with the stop text.
    let (first, second) = if first.lowered {
        (first, second)
    } else {
        (second, first)
    };
    // The stop text comes once, at the end.
    let msg = &first.fail.msg;
    let msg = match msg
        .strip_suffix(STOP_TEXT)
        .and_then(|m| m.strip_suffix("; "))
    {
        Some(m) if !first.lowered => m,
        _ => msg,
    };
    Raised::new(
        format!("{msg}; {}", second.fail.msg),
        first.lowered && second.lowered,
    )
}

/// Set the start source of `start` back with [`source_back`] if the driver or the second
/// connection shows another source. The owner prompt is watched with the start volume. With
/// `stop`, the owner is asked at once: the check selects no source.
async fn heos_source_back(ctx: &mut Ctx, start: &HeosStart, stop: bool) -> Result<SetBack, Fail> {
    let label = ctx.client.text(&ctx.mp(), "source");
    let now = main_source(ctx);
    if !source_changed(&label, &start.source, now.as_ref(), &start.receiver_source) {
        return Ok(SetBack::note("the source did not change".to_owned()));
    }
    let owner = stop.then_some(VOLUME_NOT_SAFE);
    source_back(ctx, &start.source, &start.list, start.volume, owner).await
}

/// The main zone source from the second connection, see [`state_source`]. `None` without that
/// connection or if it is not known. To compare it with a source, use [`main_source_is`].
fn main_source(ctx: &Ctx) -> Option<Source> {
    ctx.oracle
        .as_ref()
        .and_then(|oracle| oracle.state().zone(Zone::Main).source.clone())
}

/// The driver shows the source `label` and not the start source `old`, or the second connection
/// has the source `now` and not the start source `old_source` (see [`Source::is_same`]). The
/// source of the second connection is compared only when it is known.
fn source_changed(label: &str, old: &str, now: Option<&Source>, old_source: &Source) -> bool {
    label != old || now.is_some_and(|s| !s.is_same(old_source))
}

/// [`source_changed`] for a saved start source. `is_saved` says if the main source of the second
/// connection is the saved source, see [`main_source_is`]. It is compared only when it is known.
fn saved_source_changed(label: &str, old: &str, is_saved: Option<bool>) -> bool {
    label != old || is_saved == Some(false)
}

/// The main zone source of the second connection is `source`, see [`Source::is_same`]. `None`
/// without that connection or if the source is not known.
fn main_source_is(ctx: &Ctx, source: &Source) -> Option<bool> {
    let state = ctx.oracle.as_ref()?.state();
    state.zone(Zone::Main).source.as_ref()?;
    Some(state.main_source_is(source))
}

/// The station of a HEOS item, `""` if it is blank or not known.
fn heos_station<'a>(media: &'a denon_marantz_heos::NowPlaying<'_>) -> &'a str {
    media
        .station
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or("")
}

/// The title of a HEOS item: the song, else the station. Empty when both are blank: then the
/// driver shows the name of the source.
fn heos_title<'a>(media: &'a denon_marantz_heos::NowPlaying<'_>) -> &'a str {
    if media.song.trim().is_empty() {
        heos_station(media)
    } else {
        &media.song
    }
}

/// The album that the driver shows for a HEOS item: the album, else the station when the song is
/// the title. Without a song, the station is the title, so the album stays.
fn heos_album<'a>(media: &'a denon_marantz_heos::NowPlaying<'_>) -> &'a str {
    if media.song.trim().is_empty() || !media.album.trim().is_empty() {
        &media.album
    } else {
        heos_station(media)
    }
}

/// The part of [`heos`] after the connect to HEOS: the HEOS connection `heos` and the features
/// `features` of the media player. `started` gets the start values if the owner is asked to start
/// HEOS. `reads` gets the lines of the feature reads while HEOS plays. Then the compare of
/// [`heos_playing_checks`] is watched with [`watched`] and the start volume: a rise ends it and
/// fails. If HEOS played at the start, [`heos_played_watched`] watches the compare.
async fn heos_compare(
    ctx: &mut Ctx,
    heos: &denon_marantz_heos::Heos,
    features: &[String],
    started: &mut Option<HeosStart>,
    reads: &mut Vec<String>,
) -> Check {
    ensure!(
        features.iter().any(|f| f == "media_position"),
        "HEOS answers, but the media player has no position feature"
    );
    let ip = ctx
        .opt
        .address
        .parse()
        .map_err(|_| Fail::skip("the address is not an IP address"))?;
    let pid = heos
        .player_by_ip(ip)
        .ok_or_else(|| Fail::new("HEOS has no player with the address of the receiver"))?;
    let player = heos
        .player(pid)
        .ok_or_else(|| Fail::new("HEOS player not read"))?;
    let (player, media) = match heos_playing(&player) {
        Some(media) => (player, media),
        None => start_heos(ctx, heos, pid, started, None, SKIP_CHECK).await?,
    };
    let Some(start) = started.as_mut() else {
        return heos_played_watched(ctx, "", async |ctx: &mut Ctx| {
            heos_playing_checks(ctx, heos, pid, &player, &media, reads).await
        })
        .await;
    };
    let waited = watched(
        ctx,
        start.volume,
        "while HEOS played",
        async |ctx: &mut Ctx| heos_playing_checks(ctx, heos, pid, &player, &media, reads).await,
    )
    .await;
    match waited {
        Ok(Watched::Done(note)) => Ok(note),
        Ok(Watched::After(note, rise)) => {
            add_failure(Ok(note), Err(stop_fail(&mut start.stop, rise)))
        }
        Ok(Watched::Ended(rise)) => Err(stop_fail(&mut start.stop, rise)),
        Err(e) => Err(e),
    }
}

/// Run `wait` while HEOS plays and the check did not start it. The receiver volume at the start is
/// the start volume, see [`start_volume`]: the check only reads it. `wait` is watched with
/// [`watched`], which reads the volume once more after it. A rise is lowered and fails. A rise that
/// ends `wait` gets `ended` after its text, if `ended` is not empty. Skips without a second
/// connection or if [`start_volume`] gives an error.
async fn heos_played_watched(
    ctx: &mut Ctx,
    ended: &str,
    wait: impl AsyncFnOnce(&mut Ctx) -> Check,
) -> Check {
    let Some(receiver) = receiver_volume(ctx).await? else {
        return Err(Fail::skip(
            "no second connection: the receiver volume is not known, so it cannot be watched",
        ));
    };
    let volume = start_volume(Some(receiver), driver_volume(ctx).await?)
        .map_err(|why| Fail::skip(format!("{why}: the volume is not watched")))?;
    let waited = watched(ctx, volume, "while HEOS played", wait).await;
    let early = matches!(waited, Ok(Watched::Ended(_)));
    let (result, mut rise) = end_watch(waited);
    if let Some(rise) = rise.as_mut().filter(|_| early && !ended.is_empty()) {
        rise.add(ended);
    }
    add_failure(result, rise_result(rise))
}

/// The compare of [`heos_compare`] while HEOS plays `media` on the player `pid`: what plays, the
/// position, the number of events, and play and pause. The media player must list the `repeat`
/// and `shuffle` features, and again after the wake-up of [`heos_wake`], see [`wait_modes`];
/// `reads` gets the line of each of the two reads.
async fn heos_playing_checks(
    ctx: &mut Ctx,
    heos: &denon_marantz_heos::Heos,
    pid: denon_marantz_heos::PlayerId,
    player: &denon_marantz_heos::PlayerState,
    media: &denon_marantz_heos::NowPlaying<'static>,
    reads: &mut Vec<String>,
) -> Check {
    use denon_marantz_heos::{PlayState, RepeatMode};
    let mp = ctx.mp();
    let title = heos_title(media);
    let album = heos_album(media);
    let source = ctx.client.text(&mp, "source");
    let shown = if title.is_empty() { &source } else { title };
    ctx.client.wait_text(&mp, "media_title", 8, shown).await?;
    ctx.client.wait_text(&mp, "state", 4, "PLAYING").await?;
    ensure!(
        ctx.client.text(&mp, "media_artist") == media.artist.as_ref(),
        "artist {:?}, HEOS has {:?}",
        ctx.client.text(&mp, "media_artist"),
        media.artist
    );
    ensure!(
        ctx.client.text(&mp, "media_album") == album,
        "album {:?}, HEOS has {album:?}",
        ctx.client.text(&mp, "media_album")
    );
    wait_modes(ctx, &mp, true, "while HEOS plays", reads).await?;
    // The owner can change shuffle and repeat while HEOS plays.
    let fresh = heos
        .player(pid)
        .ok_or_else(|| Fail::new("HEOS player not read"))?;
    if let Some(mode) = fresh.play_mode() {
        let repeat = match mode.repeat {
            RepeatMode::OnAll => "ALL",
            RepeatMode::OnOne => "ONE",
            _ => "OFF",
        };
        ensure!(
            ctx.client.text(&mp, "repeat") == repeat,
            "repeat {:?}, HEOS has {repeat}",
            ctx.client.text(&mp, "repeat")
        );
        let shuffle = ctx.client.attr(&mp, "shuffle").and_then(Value::as_bool);
        ensure!(
            shuffle == Some(mode.shuffle),
            "shuffle {shuffle:?}, HEOS has {}",
            mode.shuffle
        );
    }
    ensure!(
        ctx.client.text(&mp, "media_image_url") == media.image_url.as_ref(),
        "image {:?}, HEOS has {:?}",
        ctx.client.text(&mp, "media_image_url"),
        media.image_url
    );

    // The position: the Remote counts on from `media_position_updated_at`.
    let position = heos_position(ctx, &mp)?;
    let fresh = heos
        .player(pid)
        .and_then(|p| Some((p.progress?, heos_now(&p)?)));
    let note_position = if let Some((progress, expected)) = fresh {
        ensure!(
            (position - expected).abs() <= HEOS_POSITION_SLACK,
            "position {position} s, HEOS has {expected} s"
        );
        let duration = ctx
            .client
            .attr(&mp, "media_duration")
            .and_then(Value::as_u64);
        ensure!(
            duration == Some(progress.duration_ms / 1000),
            "duration {duration:?}, HEOS has {} s",
            progress.duration_ms / 1000
        );
        format!("position {position} s")
    } else {
        "HEOS sent no position yet".to_owned()
    };

    // HEOS sends the position every few seconds. The driver sends it only when the Remote would
    // show something new, see `sends::nothing_new`. A new HEOS sample can come.
    let from = Instant::now();
    ctx.client.listen(sends::QUIET_SECS).await?;
    let note_sends =
        sends::sends_in(ctx, &mp, Some(from), sends::PLAYING_LIMIT, 0).map_err(|e| {
            Fail::new(format!(
                "in {} s while HEOS played: {}",
                sends::QUIET_SECS,
                e.msg
            ))
        })?;

    // Play and pause go to HEOS. An item that cannot pause is not paused here: it would stop.
    let note_pause = if player.controls().pause {
        // From the send of the pause until the play is answered, an error can leave HEOS paused.
        let paused = async {
            ctx.client
                .command_ok("media_player", &mp, "play_pause", json!({}))
                .await?;
            let played_at = ctx.client.text(&mp, "media_position_updated_at");
            ctx.client.wait_text(&mp, "state", 6, "PAUSED").await?;
            let heos_state = heos.player(pid).and_then(|p| p.play_state);
            ensure!(
                heos_state == Some(PlayState::Pause),
                "the driver shows PAUSED, HEOS has {heos_state:?}"
            );
            // The Remote stops its count at the time of the pause.
            let paused_at = ctx.client.text(&mp, "media_position_updated_at");
            ensure!(
                paused_at != played_at,
                "media_position_updated_at did not change with the pause"
            );
            ctx.client
                .command_ok("media_player", &mp, "play_pause", json!({}))
                .await?;
            Ok(paused_at)
        }
        .await;
        let paused_at = paused.map_err(left_paused)?;
        ctx.client.wait_text(&mp, "state", 6, "PLAYING").await?;
        ensure!(
            ctx.client.text(&mp, "media_position_updated_at") != paused_at,
            "media_position_updated_at did not change with the play"
        );
        let position = heos_position(ctx, &mp)?;
        if let Some(expected) = heos.player(pid).as_ref().and_then(heos_now) {
            ensure!(
                (position - expected).abs() <= HEOS_POSITION_SLACK,
                "after the play: position {position} s, HEOS has {expected} s"
            );
        }
        "paused and played, the position followed".to_owned()
    } else {
        "the item cannot pause: not paused".to_owned()
    };
    let note_wake = heos_wake(ctx, &mp, title).await?;
    wait_modes(ctx, &mp, true, "after the wake-up while HEOS plays", reads).await?;
    Ok(format!(
        "{title:?}, {note_position}, in {} s: {note_sends}, {note_pause}, {note_wake}",
        sends::QUIET_SECS
    ))
}

/// Text at the end of a failure of [`heos_playing_checks`] after it sent the pause and before the
/// play was answered.
const LEFT_PAUSED: &str = "HEOS may be left paused";

/// The failure `fail` with [`LEFT_PAUSED`] after its text.
fn left_paused(mut fail: Fail) -> Fail {
    fail.msg.push_str(". ");
    fail.msg.push_str(LEFT_PAUSED);
    fail
}

/// What the HEOS player plays, if its state is play.
fn heos_playing(
    player: &denon_marantz_heos::PlayerState,
) -> Option<denon_marantz_heos::NowPlaying<'static>> {
    player
        .current_media()
        .filter(|_| player.play_state == Some(denon_marantz_heos::PlayState::Play))
        .cloned()
}

/// Time for the HEOS player to play after the owner started it, in seconds.
const HEOS_START_SECS: u64 = 30;

/// HEOS does not play: switch the receiver on with [`ensure_on`], read the start values with
/// [`heos_start`], ask the owner to start HEOS Music, then read the player again and wait for its
/// play state. `hint` is a line under the prompt, `skip` says what s + Enter means. `started` gets
/// the start values before the question. Skips if there is no terminal, without `--avoid-sources`
/// or without the second connection, if [`ensure_on`] skips, if [`heos_start`] skips, or if the
/// owner does not answer. If the receiver was off before [`ensure_on`] (see [`was_off`]), a skip
/// of [`heos_start`] puts it back to standby with [`standby_again`]; after the question, [`heos`]
/// does that. The track part of `media_keys` has no standby step: the receiver is on before it.
/// The source rule does not apply to [`HEOS_SOURCE`]: the owner selects it. The prompt is watched
/// with [`ask_watched`] and the wait for the play state with [`watched`], both with the start
/// volume: a rise ends them and fails, and a rise that was not lowered sets [`HeosStart::stop`].
/// Right after the prompt and once HEOS plays, the watch reads the volume once more and lowers a
/// rise before any key is sent; a rise fails. The caller runs [`heos_end`]. Fails if
/// [`ensure_on`] or [`heos_start`] fails, if the prompt cannot be read, if HEOS does not play
/// [`HEOS_START_SECS`] after the answer, or if the volume is above [`MAX_VOLUME`] once HEOS plays
/// (it is lowered with [`cap_volume`]). A failed lowering or volume read there sets
/// [`HeosStart::stop`] too.
async fn start_heos(
    ctx: &mut Ctx,
    heos: &denon_marantz_heos::Heos,
    pid: denon_marantz_heos::PlayerId,
    started: &mut Option<HeosStart>,
    hint: Option<&str>,
    skip: &'static str,
) -> Result<
    (
        denon_marantz_heos::PlayerState,
        denon_marantz_heos::NowPlaying<'static>,
    ),
    Fail,
> {
    let kind = Ask::Action {
        done: "it plays",
        skip,
    };
    let text = "Start HEOS Music on the receiver. This makes sound.";
    // Without a terminal the receiver is not switched on only to skip.
    if !terminal() {
        ctx.answers
            .push(format!("{text:?}: not asked, no terminal"));
        return Err(heos_not_playing("no terminal"));
    }
    // Without `--avoid-sources` or the second connection the receiver is not switched on only to
    // skip.
    source_oracle(ctx).map_err(heos_not_playing)?;
    // The receiver is switched on first with the volume check: a power on by HEOS can set a loud
    // power-on volume.
    let was_off = was_off(ctx);
    ensure_on(ctx)
        .await
        .map_err(|e| if e.skip { heos_not_playing(e.msg) } else { e })?;
    let start = match heos_start(ctx, pid, was_off).await {
        Ok(start) => start,
        Err(e) if e.skip && was_off => return Err(standby_again(ctx, e).await),
        Err(e) => return Err(e),
    };
    let start = started.insert(start);
    let answer = match ask_watched(ctx, kind, text, hint, start.volume).await? {
        Watched::Done(answer) => answer,
        Watched::After(answer, rise) => {
            // HEOS can start a moment after the answer: the end steps read the events for less
            // time only after the answer "it plays".
            start.answered = answer == Answer::Done;
            return Err(stop_fail(&mut start.stop, rise));
        }
        Watched::Ended(rise) => {
            return Err(stop_fail(&mut start.stop, rise));
        }
    };
    if answer != Answer::Done {
        return Err(heos_not_playing(format_args!("answer {answer:?}")));
    }
    start.answered = true;
    let waited = watched(
        ctx,
        start.volume,
        "while the check waited for HEOS",
        async |ctx: &mut Ctx| wait_heos_play(ctx, heos, pid).await,
    )
    .await;
    let rise = match waited {
        Ok(Watched::Done(Ok(found))) => return Ok(found),
        Ok(Watched::Done(Err(rise)) | Watched::Ended(rise)) => rise,
        Ok(Watched::After(Err(first), rise)) => join_rises(first, rise),
        Ok(Watched::After(Ok(_), rise)) => rise,
        Err(e) => return Err(e),
    };
    Err(stop_fail(&mut start.stop, rise))
}

/// Wait up to [`HEOS_START_SECS`] until the HEOS player `pid` plays. Returns its state and what it
/// plays. At the end of that time the player is read once more: a play event can be lost. Fails
/// if it does not play then, or if the volume is above [`MAX_VOLUME`] once it plays (it is
/// lowered with [`cap_volume`]). An error of [`cap_volume`] that is not a skip gives a [`Raised`]
/// that was not lowered: the volume can still be above the limit. The caller watches the volume.
async fn wait_heos_play(
    ctx: &mut Ctx,
    heos: &denon_marantz_heos::Heos,
    pid: denon_marantz_heos::PlayerId,
) -> Result<
    Result<
        (
            denon_marantz_heos::PlayerState,
            denon_marantz_heos::NowPlaying<'static>,
        ),
        Raised,
    >,
    Fail,
> {
    // A failed read is not a failure: the events of the player can still come.
    let deadline = Instant::now() + Duration::from_secs(HEOS_START_SECS);
    let mut refresh = heos.refresh().await.err();
    let mut read_again = false;
    loop {
        // The state is copied only when HEOS plays.
        let playing = heos.with_player(pid, |p| heos_playing(p).map(|m| (p.clone(), m)));
        if let Some(found) = playing.flatten() {
            // The owner can change the volume in the HEOS app.
            return match cap_volume(ctx, None).await {
                Ok(None) => Ok(Ok(found)),
                Ok(Some(loud)) => {
                    let rise = Raised::new(format!("after HEOS started {loud}"), true);
                    Ok(Err(note_rise(ctx, rise)))
                }
                Err(e) if e.skip => Err(e),
                Err(e) => {
                    let rise = Raised::new(format!("after HEOS started {e}"), false);
                    Ok(Err(note_rise(ctx, rise)))
                }
            };
        }
        if Instant::now() >= deadline && !read_again {
            // A play event can be lost: the player is read once more before the check fails.
            refresh = heos.refresh().await.err().or(refresh);
            read_again = true;
            continue;
        }
        if read_again {
            let state = heos.with_player(pid, |p| p.play_state).flatten();
            let refresh = refresh.map_or_else(String::new, |e| format!(", read failed: {e}"));
            return Err(Fail::new(format!(
                "HEOS does not play {HEOS_START_SECS} s after the answer: state {state:?}{refresh}"
            )));
        }
        ctx.client.listen_ms(200).await?;
    }
}

/// The source that HEOS Music selects.
const HEOS_SOURCE: Source = Source::Net;

/// The skip of [`start_heos`] and [`heos_start`]: HEOS does not play, for the reason `why`.
fn heos_not_playing(why: impl std::fmt::Display) -> Fail {
    Fail::skip(format!("HEOS does not play ({why})"))
}

/// Time that [`ask_main_source`] waits for the answer to the source query, in milliseconds.
const SOURCE_ANSWER_MS: u64 = 2000;

/// The start values of [`start_heos`], read after [`ensure_on`]. `was_off` says if the receiver
/// was off before it. The start volume comes from [`start_volume`]. Skips if the volume is above
/// [`MAX_VOLUME`] or not known, if [`read_sources`] fails, if [`start_source_ok`] says that the
/// start source cannot be set back, or if the second connection does not know the source after
/// [`ask_main_source`]: the switch to [`HEOS_SOURCE`] could then not be seen. Fails if the
/// volume cannot be read or the query cannot be sent.
async fn heos_start(
    ctx: &mut Ctx,
    pid: denon_marantz_heos::PlayerId,
    was_off: bool,
) -> Result<HeosStart, Fail> {
    let receiver = receiver_volume(ctx).await?;
    let volume = start_volume(receiver, driver_volume(ctx).await?).map_err(heos_not_playing)?;
    // The input levels of the current source must pass `guard::levels_ok`: a higher level makes the
    // source louder.
    let sources = read_sources(ctx).await.map_err(heos_not_playing)?;
    let rule = source_rule(ctx, &sources);
    // The start source is set back at the end, so it must be one that may be selected.
    let mp = ctx.mp();
    let source = ctx.client.text(&mp, "source");
    let list = strings(ctx.client.attr(&mp, "source_list").unwrap_or(&Value::Null));
    start_source_ok(&rule, &source, &list).map_err(heos_not_playing)?;
    let receiver_source = match main_source(ctx) {
        Some(source) => source,
        None => ask_main_source(ctx).await?.ok_or_else(|| {
            heos_not_playing(
                "the second connection does not know the source, so the switch to HEOS cannot be \
                 seen",
            )
        })?,
    };
    Ok(HeosStart {
        pid,
        source,
        list,
        receiver_source,
        volume,
        was_off,
        answered: false,
        stop: false,
    })
}

/// Ask the second connection once for the source of the main zone (a read-only query) and wait
/// up to [`SOURCE_ANSWER_MS`] until [`main_source`] knows it. `None` without that connection or
/// if the source is still not known.
async fn ask_main_source(ctx: &mut Ctx) -> Result<Option<Source>, Fail> {
    let Some(oracle) = &ctx.oracle else {
        return Ok(None);
    };
    oracle
        .avr()
        .telnet_ask(&[denon_marantz::Ask::Query(Query::Source)])
        .await?;
    let deadline = Instant::now() + Duration::from_millis(SOURCE_ANSWER_MS);
    loop {
        if let Some(source) = main_source(ctx) {
            return Ok(Some(source));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        ctx.client
            .listen_until(deadline.min(Instant::now() + Duration::from_millis(200)))
            .await?;
    }
}

/// Switch the receiver off with [`switch_off`] after the skip or the failure `fail`, because the
/// check switched it on, and add that to the text. A failed switch off is a failure.
async fn standby_again(ctx: &mut Ctx, mut fail: Fail) -> Fail {
    match switch_off(ctx).await {
        Ok(()) => {
            fail.msg
                .push_str("; the receiver was off before the check, it is in standby again");
            fail
        }
        Err(e) => Fail::new(format!("{fail}; not set back to standby: {e}")),
    }
}

/// Pause the HEOS player `pid` if it plays, or stop it if the item cannot pause (for example a
/// station). The player is read again first: the last play event can still be on its way.
/// Returns the note for the check. Fails if the pause or the stop command fails. If the HEOS
/// device answers that it is busy, the HEOS client sends the command one more time. It fails if
/// the device is still busy then.
async fn end_heos_play(
    heos: &denon_marantz_heos::Heos,
    pid: denon_marantz_heos::PlayerId,
) -> Result<&'static str, Fail> {
    use denon_marantz_heos::PlayState;
    // A failed read is not a failure: the state from the events is used.
    let _ = heos.refresh().await;
    let state = heos.with_player(pid, |p| (p.play_state, p.controls().pause));
    let (state, can_pause) = state.unwrap_or((None, false));
    let Some(send) = heos_end_state(state, can_pause) else {
        return Ok("HEOS did not play at the end, not paused or stopped");
    };
    let (step, note) = if send == PlayState::Stop {
        ("stop", "HEOS stopped at the end: the item cannot pause")
    } else {
        ("pause", "HEOS paused at the end")
    };
    heos.set_play_state(pid, send)
        .await
        .map_err(|e| Fail::new(format!("HEOS {step} at the end failed: {e}")))?;
    Ok(note)
}

/// The play state that [`end_heos_play`] sends for the play state `state`, or `None` if the
/// player does not play. An item that cannot pause (`can_pause`) is stopped.
fn heos_end_state(
    state: Option<denon_marantz_heos::PlayState>,
    can_pause: bool,
) -> Option<denon_marantz_heos::PlayState> {
    use denon_marantz_heos::PlayState;
    match state {
        Some(PlayState::Play) if can_pause => Some(PlayState::Pause),
        Some(PlayState::Play) => Some(PlayState::Stop),
        _ => None,
    }
}

/// Add the note `back` of an end step, for example [`end_heos_play`], to the result of the
/// check. A skip stays a skip. A failed end step fails the check, as in [`first_error`].
fn add_back_note(result: Check, back: Result<impl AsRef<str>, Fail>) -> Check {
    match (result, back) {
        (Ok(note), Ok(back)) => Ok(format!("{note}, {}", back.as_ref())),
        (Err(mut fail), Ok(back)) => {
            let _ = write!(fail.msg, "; {}", back.as_ref());
            Err(fail)
        }
        (result, Err(back)) => first_error(result, Err(back)),
    }
}

/// The position of the second HEOS connection now, in seconds, see
/// [`PlayerState::position_ms_at`](denon_marantz_heos::PlayerState::position_ms_at).
fn heos_now(player: &denon_marantz_heos::PlayerState) -> Option<i64> {
    let ms = player.position_ms_at(tokio::time::Instant::now())?;
    Some(i64::try_from(ms / 1000).unwrap_or(i64::MAX))
}

/// The position that the Remote shows now: the sent position plus the time since it was sent, not
/// past the length if the length is known.
fn heos_position(ctx: &Ctx, mp: &str) -> Result<i64, Fail> {
    let sent = ctx
        .client
        .attr(mp, "media_position")
        .and_then(Value::as_i64)
        .ok_or_else(|| Fail::new("no media_position"))?;
    let at = ctx.client.text(mp, "media_position_updated_at");
    let at = at
        .parse::<jiff::Timestamp>()
        .map_err(|e| Fail::new(format!("media_position_updated_at {at:?}: {e}")))?;
    let since = jiff::Timestamp::now().duration_since(at).as_secs();
    let duration = ctx
        .client
        .attr(mp, "media_duration")
        .and_then(Value::as_i64);
    Ok(not_past_length(sent + since, duration))
}

/// The position, not past the length if the length is known, the same as the library.
fn not_past_length(position: i64, duration: Option<i64>) -> i64 {
    match duration {
        Some(duration) if duration > 0 => position.min(duration),
        _ => position,
    }
}

/// The number of quick selects that the driver offers: the stored receiver values and the
/// highest quick select that the stored probe found.
fn quick_selects(info: &denon_marantz::Info, device: &Value) -> u8 {
    let probed = device["probe"]["quick_selects"]
        .as_u64()
        .and_then(|n| u8::try_from(n).ok())
        .unwrap_or(0);
    denon_marantz::quick_select_slots(
        info.quick_select_count,
        probed.max(info.reported_quick_selects),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::log::{code_part, test_line};
    use denon_marantz::{Brand, DeviceFeatures, Info};

    /// Target of the device actor of the driver.
    const ACTOR: &str = "uc_intg_denonmarantz::device::actor";

    /// Target of the telnet module of the library.
    const TELNET: &str = "denon_marantz::telnet";

    #[test]
    fn known_warn_kinds_are_expected_and_others_are_unknown() {
        let warn = |target: &str, message: &str| {
            let text = LogText::of(&test_line("WARN", target, message));
            text.entries().next().map(|l| expected_warning(&l))
        };
        let connect = "uc_intg_denonmarantz::device::actor::connect";
        assert_eq!(
            warn(connect, "[Denon AVC-X] connect failed: timeout"),
            Some(Some("a check uses an address where nothing answers"))
        );
        // The build keeps the version within 20 characters, so this line is not expected.
        assert_eq!(
            warn(
                "ucr_integration::metadata",
                "the version is longer than 20 characters"
            ),
            Some(None)
        );
        // The same text from another target, and another text of a known target.
        assert_eq!(warn(ACTOR, "[A] connect failed: timeout"), Some(None));
        assert_eq!(
            warn(connect, "[A] select_option failed: timeout"),
            Some(None)
        );
    }

    #[test]
    fn a_set_gives_a_problem_when_refused_ignored_or_not_shown() {
        let problem = |outcome, not_shown| outcome_problem("x", &outcome, not_shown);
        assert_eq!(
            problem(Outcome::Refused("no".to_owned()), false).as_deref(),
            Some("x: refused: no")
        );
        assert_eq!(
            problem(Outcome::Ignored, false).as_deref(),
            Some("x: did not change (see the driver log)")
        );
        assert_eq!(
            problem(Outcome::Unverifiable(false), true).as_deref(),
            Some("x: not shown by the select")
        );
        assert_eq!(problem(Outcome::Unverifiable(false), false), None);
        assert_eq!(problem(Outcome::Unverifiable(true), true), None);
        assert_eq!(problem(Outcome::Verified, true), None);
    }

    #[test]
    fn the_dirac_filter_is_swept_only_from_a_known_start() {
        let slot = json!("Cinema");
        let off = json!("Off");
        let unknown = json!(EMPTY);
        let start = |ready, set_off| DiracStart { ready, set_off };
        // Arguments: swept, read_ok, known, shown.
        assert_eq!(
            dirac_start(true, true, true, &slot),
            start(true, true),
            "a slot"
        );
        assert_eq!(
            dirac_start(true, true, true, &off),
            start(true, false),
            "Off"
        );
        assert_eq!(
            dirac_start(true, true, false, &unknown),
            start(false, false),
            "not known"
        );
        assert_eq!(
            dirac_start(false, true, true, &slot),
            start(false, true),
            "not in --kinds"
        );
        assert_eq!(
            dirac_start(true, false, true, &slot),
            start(false, true),
            "slots not read"
        );
        assert_eq!(
            dirac_start(false, true, true, &Value::Null),
            start(false, false),
            "not offered"
        );
    }

    /// Each text that the checks look for in driver lines is in a code line of the driver source.
    #[test]
    fn driver_texts_are_in_the_driver_source() {
        use lookup::{ADDRESS_LINE, HOST_LINE, RESOLVED_LINE};
        let actor_src = [
            include_str!("../../../src/device/actor/mod.rs"),
            include_str!("../../../src/device/actor/command.rs"),
            include_str!("../../../src/device/actor/config.rs"),
            include_str!("../../../src/device/actor/connect.rs"),
            include_str!("../../../src/device/actor/heos_player.rs"),
            include_str!("../../../src/device/actor/probe.rs"),
            include_str!("../../../src/device/actor/state.rs"),
        ]
        .map(code_part)
        .join("\n");
        let actor = ("src/device/actor/", actor_src.as_str());
        let setup = (
            "src/setup/mod.rs",
            include_str!("../../../src/setup/mod.rs"),
        );
        let device = (
            "src/device/mod.rs",
            include_str!("../../../src/device/mod.rs"),
        );
        let mut texts = vec![
            ("PROBE_FAILED_LINE", PROBE_FAILED_LINE.to_owned(), setup),
            ("CONNECTED_LINE", format!("{CONNECTED_LINE}{{}} ms"), actor),
            (
                "STATUS_LINE",
                format!("{STATUS_LINE}{{old:?}} -> {{status:?}}"),
                actor,
            ),
            ("CANCEL_LINE", CANCEL_LINE.to_owned(), actor),
            (
                "FEATURES_LINE",
                format!("\"[{{}}{FEATURES_LINE}repeat and shuffle {{}}\","),
                actor,
            ),
            (
                "FIRST_VALUES",
                format!("{FIRST_VALUES}{{}} ms after the connect"),
                actor,
            ),
            ("FIRST_LIMIT", FIRST_LIMIT.to_owned(), actor),
            (
                "START_ANSWERS",
                format!("{START_ANSWERS}{{}} ms after the connect"),
                actor,
            ),
            (
                "RUN_STOPPED_LINE",
                format!("{{}}{RUN_STOPPED_LINE}{{steps}}\","),
                actor,
            ),
            (
                "SENDING_LINE",
                format!("\"[{{name}}{SENDING_LINE}{{}} after {{waited}} ms{{when}}\","),
                actor,
            ),
            (
                "TELNET_RETRY",
                TELNET_RETRY.to_owned(),
                (
                    "src/device/discovery.rs",
                    include_str!("../../../src/device/discovery.rs"),
                ),
            ),
            (
                "DRIVER_STOPPED",
                format!("info!(\"{DRIVER_STOPPED}\");"),
                ("src/main.rs", include_str!("../../../src/main.rs")),
            ),
            (
                "HOST_LINE",
                format!("{HOST_LINE}{{host}}{RESOLVED_LINE}"),
                actor,
            ),
            ("ADDRESS_LINE", format!("{ADDRESS_LINE}{{}} -> "), actor),
            (
                "NOT_IN_USE_LINE",
                format!("\"[{{}}{NOT_IN_USE_LINE}\","),
                (
                    "src/driver/link.rs",
                    include_str!("../../../src/driver/link.rs"),
                ),
            ),
            (
                "STANDBY_ENDED_LINE",
                format!("\"[{{}}{STANDBY_ENDED_LINE}\","),
                (
                    "src/driver/link.rs",
                    include_str!("../../../src/driver/link.rs"),
                ),
            ),
            (
                "CONFIGURE_ACTION",
                format!("const CONFIGURE_DEVICE: &str = \"{CONFIGURE_ACTION}\";"),
                setup,
            ),
            (
                "EXPERT_FIELD",
                format!("\"id\": \"{EXPERT_FIELD}\""),
                (
                    "resources/driver.json",
                    include_str!("../../../resources/driver.json"),
                ),
            ),
            (
                "END_PARTS",
                format!("\"[{{name}}] {{}}{} in {{took}} ms\"", EndKind::Done.part()),
                actor,
            ),
            (
                "END_PARTS",
                format!(
                    "\"[{{name}}] {{cmd_name}}{} after the answer\"",
                    EndKind::Done.part()
                ),
                actor,
            ),
            (
                "END_PARTS",
                format!("\"[{{name}}] {{}}{} by standby", EndKind::Stopped.part()),
                actor,
            ),
            (
                "MOVED_LINE",
                format!(". {MOVED_LINE} {{}}"),
                (
                    "src/config_store.rs",
                    include_str!("../../../src/config_store.rs"),
                ),
            ),
        ];
        texts.extend(FAILED_LINES.map(|t| ("FAILED_LINES", t.to_owned(), actor)));
        // The lines of a command that was not done, see `sent` in the device actor.
        texts.extend(
            [
                EndKind::NotSent,
                EndKind::Ignored,
                EndKind::Failed,
                EndKind::NotRun,
            ]
            .map(|kind| {
                let text = format!("\"[{{name}}] {{cmd_name}}{}{{after}}: ", kind.part());
                ("END_PARTS", text, actor)
            }),
        );
        // The log name of the command is its command id, which `command_end` gets: the `name()`
        // of the library command.
        texts.push((
            "command_end",
            "let name = cmd.name();".to_owned(),
            (
                "src/entities/select.rs",
                include_str!("../../../src/entities/select.rs"),
            ),
        ));
        for (name, text, (file, src)) in texts {
            let found = code_part(src)
                .lines()
                .any(|l| !l.trim_start().starts_with("//") && l.contains(&text));
            assert!(found, "{name}: {text:?} is not in a code line of {file}");
        }

        let (_, body) = code_part(device.1)
            .split_once("pub enum DeviceStatus {")
            .unwrap();
        let (body, _) = body.split_once('}').unwrap();
        let variants: Vec<&str> = body
            .lines()
            .map(|l| l.trim().trim_end_matches(','))
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect();
        assert_eq!(
            STATUSES.as_slice(),
            variants,
            "STATUSES: not the DeviceStatus variants of {}",
            device.0
        );
    }

    #[test]
    fn command_end_finds_the_line_of_the_command_after_the_mark() {
        const ACTOR: &str = "uc_intg_denonmarantz::device::actor::command";
        let line = |level, cmd: &str, part: &str, reason: &str| {
            let message = format!("[A] \"{cmd}\"{part}: {reason}");
            test_line(level, ACTOR, &message)
        };
        let other = line("WARN", "select_next", " failed", "Timeout");
        let first = line(
            "INFO",
            "select_option",
            " not sent",
            "no time left after 9 ms",
        );
        let second = line("DEBUG", "select_option", " ignored", "Blocked");
        let log = LogText::at(100, &format!("{other}{first}{second}"));
        let at = 100 + other.len() as u64;
        let not_sent = Some((EndKind::NotSent, "no time left after 9 ms"));
        assert_eq!(
            command_end(&log, "select_option", LogMark::at(100)),
            not_sent
        );
        assert_eq!(
            command_end(&log, "select_option", LogMark::at(at)),
            not_sent
        );
        // A line that starts before the mark does not count.
        assert_eq!(
            command_end(&log, "select_option", LogMark::at(at + 1)),
            Some((EndKind::Ignored, "Blocked"))
        );
        let end = at + (first.len() + second.len()) as u64;
        assert_eq!(
            command_end(&log, "select_option", LogMark::at(end - 1)),
            None
        );
        assert_eq!(
            command_end(&log, "select_next", LogMark::START),
            Some((EndKind::Failed, "Timeout"))
        );
        assert_eq!(command_end(&log, "select", LogMark::START), None);
        let late = line("INFO", "select_option", " not run after the answer", "x");
        assert_eq!(
            command_end(&LogText::of(&late), "select_option", LogMark::START),
            Some((EndKind::NotRun, "x"))
        );
        let library = test_line(
            "WARN",
            "denon_marantz::telnet",
            "[A] \"select_option\" not sent: x",
        );
        assert_eq!(
            command_end(&LogText::of(&library), "select_option", LogMark::START),
            None,
            "a library line"
        );
        let ends = [
            (
                "[A] \"select_option\" done in 5 ms",
                EndKind::Done,
                "in 5 ms",
            ),
            (
                "[A] \"select_option\" done after the answer",
                EndKind::Done,
                "after the answer",
            ),
            (
                "[A] \"select_option\" stopped by standby or a new wake-up, it may have run",
                EndKind::Stopped,
                "by standby or a new wake-up, it may have run",
            ),
            (
                "[A] \"select_option\" stopped, steps sent: 2",
                EndKind::Stopped,
                "steps sent: 2",
            ),
        ];
        for (message, kind, reason) in ends {
            let log = test_line("DEBUG", ACTOR, message);
            assert_eq!(
                command_end(&LogText::of(&log), "select_option", LogMark::START),
                Some((kind, reason)),
                "{message}"
            );
        }
        let sending = test_line("DEBUG", ACTOR, "[A] sending \"select_option\" after 0 ms");
        assert_eq!(
            command_end(&LogText::of(&sending), "select_option", LogMark::START),
            None
        );
        assert!(EndKind::Ignored.refused() && EndKind::NotRun.refused());
        assert!(!EndKind::NotSent.refused() && !EndKind::Failed.refused());
        assert!(!EndKind::Done.refused() && !EndKind::Stopped.refused());
    }

    /// Driver lines of the device actor at INFO, one for each message.
    fn actor(messages: &[&str]) -> String {
        messages
            .iter()
            .map(|m| test_line("INFO", ACTOR, m))
            .collect()
    }

    /// A log text of driver lines of the device actor at INFO.
    fn actor_log(messages: &[&str]) -> LogText {
        LogText::of(&actor(messages))
    }

    #[test]
    fn position_steps_follow_the_count_of_the_remote() {
        let t = |s: &str| format!("2026-12-10T16:00:{s}+00:00");
        let start = time_of(&t("00.000000")).map(|at| (100.0, at));
        let (t1, t2, t3) = (t("10.000000"), t("11.000000"), t("12.000000"));
        let steps = position_steps(
            start,
            &[
                ("media_position", "110"),
                ("media_position_updated_at", &t1),
                ("media_position", "107"),
                ("media_position_updated_at", &t2),
                ("media_position_updated_at", &t3),
            ],
            "Song",
            None,
        );
        let backs: Vec<f64> = steps.iter().map(|s| s.back).collect();
        assert_eq!(vec![0.0, 4.0, 0.0], backs);
        // A time without a position while paused keeps the position.
        let paused = position_steps(
            start,
            &[("state", "PAUSED"), ("media_position_updated_at", &t1)],
            "Song",
            None,
        );
        assert_eq!(100.0, paused[0].position);
        // A new item ends the list.
        let new = position_steps(
            start,
            &[
                ("media_title", "Next"),
                ("media_position", "0"),
                ("media_position_updated_at", &t1),
            ],
            "Song",
            None,
        );
        assert!(new.is_empty());
        assert!(
            position_steps(None, &[("media_position_updated_at", &t1)], "Song", None).is_empty()
        );
        // The item ends at 110 s: a position 0 at that time is not behind the count.
        let ended = position_steps(
            start,
            &[("media_position", "0"), ("media_position_updated_at", &t1)],
            "Song",
            Some(110.0),
        );
        assert!(ended.is_empty());
        // The same position 0 in the middle of a longer item is behind the count.
        let back = position_steps(
            start,
            &[("media_position", "0"), ("media_position_updated_at", &t1)],
            "Song",
            Some(200.0),
        );
        assert_eq!(vec![110.0], back.iter().map(|s| s.back).collect::<Vec<_>>());
    }

    #[test]
    fn a_zero_after_a_wake_of_the_same_item_fails() {
        let song = "Song";
        let wake =
            |changes: &[(&str, &str)]| zero_after_wake(changes, song, Some(75.0), Some(200.0));
        assert_eq!(
            None,
            wake(&[("media_position", "76"), ("state", "PLAYING")])
        );
        assert!(wake(&[("media_position", "0")]).is_some());
        assert!(wake(&[("media_position", "0.0")]).is_some());
        assert!(wake(&[("media_title", ""), ("media_duration", "0")]).is_some());
        assert!(wake(&[("media_title", song), ("media_position", "0")]).is_some());
        // A new item starts at 0.
        assert_eq!(
            None,
            wake(&[("media_title", "Next"), ("media_position", "0")])
        );
        // A position near the start, or a length that was 0, does not count.
        assert_eq!(
            None,
            zero_after_wake(&[("media_position", "0")], song, Some(3.0), None)
        );
        assert_eq!(
            None,
            zero_after_wake(&[("media_duration", "0")], song, None, Some(0.0))
        );
    }

    #[test]
    fn the_start_ended_after_the_last_connect_only() {
        let connected = format!("[AVR{CONNECTED_LINE}35 ms");
        let ended = format!("[AVR{START_ANSWERS}6000 ms after the connect");
        assert_eq!(None, start_ended(&actor_log(&["other"])));
        assert_eq!(Some(false), start_ended(&actor_log(&[&connected])));
        assert_eq!(
            Some(true),
            start_ended(&actor_log(&[&connected, "other", &ended]))
        );
        assert_eq!(
            Some(false),
            start_ended(&actor_log(&[&connected, &ended, &connected]))
        );
    }

    #[test]
    fn only_sound_modes_with_a_code_are_picked() {
        assert!(sound_mode_has_code("Stereo"));
        assert!(sound_mode_has_code("DOLBY DIGITAL"));
        assert!(sound_mode_has_code("MCH STEREO"));
        assert!(sound_mode_has_code("MOVIE"));
        assert!(!sound_mode_has_code("All Zone Stereo"));
        assert!(!sound_mode_has_code("ALL ZONE STEREO"));
        assert!(!sound_mode_has_code("Foo"));
        let list = ["All Zone Stereo", "Foo", "Multi Ch Stereo"].map(String::from);
        assert_eq!(
            Some("Multi Ch Stereo".to_owned()),
            pick_sound_mode(&list, "Stereo")
        );
        let none = ["All Zone Stereo", "Foo"].map(String::from);
        assert_eq!(None, pick_sound_mode(&none, "Stereo"));
    }

    #[test]
    fn the_remote_position_stops_at_the_length() {
        assert_eq!(not_past_length(210, Some(200)), 200);
        assert_eq!(not_past_length(150, Some(200)), 150);
        // A live station has no length.
        assert_eq!(not_past_length(210, Some(0)), 210);
        assert_eq!(not_past_length(210, None), 210);
    }

    #[test]
    fn owner_result_says_the_error_once() {
        let text = |r: Result<SetBack, Fail>| match r {
            Ok(back) => (true, back.note),
            Err(e) => (false, e.msg),
        };
        let owner = Err(Fail::new(
            "not set back: the set back failed: E; no terminal",
        ));
        assert_eq!(
            text(owner_result(Some("E".to_owned()), owner)),
            (
                false,
                "the check could not set the source back; not set back: the set back failed: E; no terminal"
                    .to_owned()
            )
        );
        let owner = Err(Fail::new("the prompt failed"));
        assert_eq!(
            text(owner_result(Some("E".to_owned()), owner)),
            (
                false,
                "the check could not set the source back: E; the prompt failed".to_owned()
            )
        );
        let back = Ok(SetBack::note("the owner set it back".to_owned()));
        assert_eq!(
            text(owner_result(None, back)),
            (true, "the owner set it back".to_owned())
        );
        let left = Ok(SetBack {
            note: "left: E".to_owned(),
            skipped: true,
        });
        assert_eq!(
            text(owner_result(Some("E".to_owned()), left)),
            (
                false,
                "the check could not set the source back; left: E".to_owned()
            )
        );
        let back = Ok(SetBack::note("back".to_owned()));
        assert_eq!(
            text(owner_result(Some("E".to_owned()), back)),
            (
                false,
                "the check could not set the source back: E; back".to_owned()
            )
        );
    }

    fn check(result: Result<u8, Fail>) -> (Option<u8>, String, bool) {
        match result {
            Ok(v) => (Some(v), String::new(), false),
            Err(f) => (None, f.msg, f.skip),
        }
    }

    #[test]
    fn first_error_keeps_a_clean_result() {
        assert_eq!(
            check(first_error(Ok(1), Ok(()))),
            (Some(1), String::new(), false)
        );
        assert_eq!(
            check(first_error(Err(Fail::new("body")), Ok(()))),
            (None, "body".to_owned(), false)
        );
        assert_eq!(
            check(first_error(Err(Fail::skip("why")), Ok(()))),
            (None, "why".to_owned(), true),
            "a skip stays a skip"
        );
    }

    #[test]
    fn first_error_reports_a_failed_undo() {
        assert_eq!(
            check(first_error(Ok(1), Err(Fail::new("undo")))),
            (None, "not set back: undo".to_owned(), false)
        );
        assert_eq!(
            check(first_error(Err(Fail::new("body")), Err(Fail::new("undo")))),
            (None, "body; not set back: undo".to_owned(), false),
            "the error of the check comes first"
        );
        assert_eq!(
            check(first_error(Err(Fail::skip("why")), Err(Fail::new("undo")))),
            (None, "why; not set back: undo".to_owned(), false),
            "a skip with a failed undo is a failure"
        );
        assert_eq!(
            check(first_error(Ok(1), Err(Fail::skip("undo")))),
            (None, "not set back: undo".to_owned(), false),
            "a failed undo is never a skip"
        );
    }

    #[test]
    fn the_player_shows_the_receiver_volume_rounded_down() {
        assert_eq!(player_volume_of(23.0), 23.0);
        assert_eq!(player_volume_of(23.5), 23.0);
        assert_eq!(player_volume_of(0.5), 0.0);
    }

    #[test]
    fn the_baseline_is_never_above_the_receiver() {
        assert_eq!(baseline_of(None, None), None);
        assert_eq!(baseline_of(Some(23.5), None), Some(23.5));
        assert_eq!(baseline_of(None, Some(23.0)), Some(23.0));
        assert_eq!(
            baseline_of(Some(23.5), Some(23.0)),
            Some(23.5),
            "the player of 23.5"
        );
        assert_eq!(
            baseline_of(Some(23.5), Some(22.0)),
            Some(22.0),
            "an old driver value"
        );
        assert_eq!(
            baseline_of(Some(23.0), Some(24.0)),
            Some(23.0),
            "an old driver value"
        );
    }

    #[test]
    fn lowest_takes_the_lower_known_volume() {
        assert_eq!(lowest(None, None), None);
        assert_eq!(lowest(Some(30.0), None), Some(30.0));
        assert_eq!(lowest(None, Some(30.0)), Some(30.0));
        assert_eq!(lowest(Some(30.0), Some(35.5)), Some(30.0));
        assert_eq!(lowest(Some(35.5), Some(30.0)), Some(30.0));
    }

    #[test]
    fn highest_takes_the_higher_known_volume() {
        assert_eq!(highest(None, None), None);
        assert_eq!(highest(Some(30.0), None), Some(30.0));
        assert_eq!(highest(None, Some(30.0)), Some(30.0));
        assert_eq!(highest(Some(30.0), Some(35.5)), Some(35.5));
        assert_eq!(highest(Some(35.5), Some(30.0)), Some(35.5));
    }

    #[test]
    fn loud_volume_blocks_a_high_or_unknown_volume() {
        assert!(loud_volume(None).is_some());
        assert!(loud_volume(Some(MAX_VOLUME + 0.5)).is_some());
        assert_eq!(loud_volume(Some(MAX_VOLUME)), None);
        assert_eq!(loud_volume(Some(0.0)), None);
        assert!(loud_volume(Some(f64::NAN)).is_some(), "not a number");
    }

    #[test]
    fn heos_is_paused_or_stopped_only_while_it_plays() {
        use denon_marantz_heos::PlayState;
        assert_eq!(
            heos_end_state(Some(PlayState::Play), true),
            Some(PlayState::Pause)
        );
        assert_eq!(
            heos_end_state(Some(PlayState::Play), false),
            Some(PlayState::Stop),
            "an item that cannot pause"
        );
        assert_eq!(heos_end_state(Some(PlayState::Pause), true), None);
        assert_eq!(heos_end_state(Some(PlayState::Stop), false), None);
        assert_eq!(heos_end_state(None, true), None);
    }

    #[test]
    fn source_change_uses_the_label_and_the_known_sources() {
        assert!(!source_changed("TV", "TV", Some(&src("TV")), &src("TV")));
        assert!(source_changed(
            "HEOS Music",
            "TV",
            Some(&src("NET")),
            &src("TV")
        ));
        assert!(
            source_changed("TV", "TV", Some(&src("NET")), &src("TV")),
            "the driver can show an old source"
        );
        assert!(source_changed("HEOS Music", "TV", None, &src("TV")));
        assert!(!source_changed("TV", "TV", None, &src("TV")));
    }

    #[test]
    fn a_saved_source_is_compared_only_when_it_is_known() {
        assert!(!saved_source_changed("TV", "TV", Some(true)));
        assert!(saved_source_changed("TV", "TV", Some(false)));
        assert!(saved_source_changed("HEOS Music", "TV", Some(true)));
        assert!(!saved_source_changed("TV", "TV", None));
    }

    #[test]
    fn start_source_must_be_listed_and_allowed() {
        let opt = options(&["disc"]);
        let sources = [
            source("TV", Some("TV Audio"), None),
            source("BD", Some("Disc"), None),
            source("NET", Some("HEOS Music"), None),
        ];
        let rule = SourceRule {
            opt: &opt,
            sources: &sources,
            tuner: false,
        };
        let shown = list(&["TV Audio", "Disc", "HEOS Music", "Source"]);
        assert_eq!(start_source_ok(&rule, "TV Audio", &shown), Ok(()));
        assert_eq!(start_source_ok(&rule, "HEOS Music", &shown), Ok(()));
        assert!(start_source_ok(&rule, "Disc", &shown).is_err(), "avoided");
        assert!(start_source_ok(&rule, "", &shown).is_err(), "no source");
        assert!(start_source_ok(&rule, "Source", &shown).is_err());
        assert!(
            start_source_ok(&rule, "CD", &shown).is_err(),
            "not in the list"
        );
    }

    #[test]
    fn same_source_compares_what_the_driver_shows() {
        let bd = source("BD", Some("DISC"), None);
        let mut renamed = source("BD", Some("DISC"), None);
        renamed.default_name = Some("Blu-ray".to_owned());
        let unnamed = source("TV", None, None);
        assert!(same_source(Some((&src("BD"), Some(&bd))), "", "DISC"));
        assert!(same_source(Some((&src("BD"), Some(&bd))), "", "DISC (BD)"));
        assert!(!same_source(Some((&src("BD"), Some(&bd))), "", "DISC (TV)"));
        assert!(
            same_source(Some((&src("BD"), Some(&bd))), "Apple TV", "DISC"),
            "the receiver decides, the driver can be late"
        );
        assert!(
            !same_source(Some((&src("BD"), Some(&renamed))), "", "Blu-ray"),
            "the driver does not show the default name"
        );
        assert!(same_source(Some((&src("TV"), Some(&unnamed))), "", "TV"));
        assert!(
            !same_source(Some((&src("BD"), Some(&bd))), "", ""),
            "no start source"
        );
        assert!(same_source(None, "DISC", "DISC"));
        assert!(!same_source(None, "", ""));
        assert!(!same_source(None, "Apple TV", "DISC"));
        assert!(!same_source(Some((&src("GAME"), None)), "", "DISC"));
    }

    fn state(lines: &[&str]) -> denon_marantz::State {
        use denon_marantz::proto::telnet::Message;
        let mut state = denon_marantz::State::new(true);
        for line in lines {
            let message = Message::parse(line).unwrap_or_else(|| panic!("not a message: {line}"));
            state.apply_message(&message);
        }
        state
    }

    #[test]
    fn a_source_gets_the_info_of_its_list_entry() {
        let radio = state(&["SSFUNIRADIO My Radio", "SIIRADIO"]);
        let (source, info) = state_source(&radio).expect("source");
        let info = info.expect("info of IRADIO");
        assert_eq!(Source::InternetRadio, info.source);
        assert!(same_source(Some((&source, Some(&info))), "", "My Radio"));
        assert!(same_source(
            Some((&source, Some(&info))),
            "",
            "My Radio (IRADIO)"
        ));
        assert!(!same_source(
            Some((&source, Some(&info))),
            "",
            "Internet Radio"
        ));
        // The second telnet name of internet radio has the same entry.
        let irp = state(&["SSFUNIRADIO My Radio", "SIIRP"]);
        let (source, info) = state_source(&irp).expect("source");
        assert_eq!(Source::InternetRadioIrp, source);
        assert_eq!(
            Some(Source::InternetRadio),
            info.map(|i| i.source),
            "entry of IRP"
        );
        // Not listed: the display name.
        let (source, info) = state_source(&state(&["SIIRADIO"])).expect("source");
        assert!(info.is_none());
        assert!(same_source(Some((&source, None)), "", "Internet Radio"));
        let (source, info) = state_source(&state(&["SSFUNBD Blu-ray", "SIBD"])).expect("source");
        assert_eq!(
            (Source::Bluray, Some(Source::Bluray)),
            (source, info.map(|i| i.source))
        );
        assert!(state_source(&state(&["PWON"])).is_none());
    }

    #[test]
    fn a_source_info_is_found_for_both_names_of_internet_radio() {
        let sources = [
            source("IRADIO", Some("My Radio"), None),
            source("BD", None, None),
        ];
        let found = |name: &str| source_info(&sources, &src(name)).map(|i| &i.source);
        assert_eq!(Some(&Source::Bluray), found("BD"));
        assert_eq!(Some(&Source::InternetRadio), found("IRP"));
        assert_eq!(Some(&Source::InternetRadio), found("Internet Radio"));
        assert_eq!(None, found("XYZ"));
    }

    #[test]
    fn the_start_volume_is_the_receiver_volume_if_the_higher_one_is_safe() {
        assert_eq!(Ok(30.0), start_volume(Some(30.0), Some(35.0)), "old driver");
        assert_eq!(
            Ok(35.0),
            start_volume(Some(35.0), Some(30.0)),
            "the receiver is higher"
        );
        assert_eq!(Ok(30.0), start_volume(Some(30.0), None));
        assert_eq!(
            Err(NO_WATCH.to_owned()),
            start_volume(None, Some(30.0)),
            "no receiver read"
        );
        assert_eq!(
            Ok(MAX_VOLUME),
            start_volume(Some(MAX_VOLUME), Some(MAX_VOLUME))
        );
        // An old, high driver value skips the check.
        let loud = start_volume(Some(30.0), Some(MAX_VOLUME + 1.0)).unwrap_err();
        assert!(loud.contains("above the limit"), "{loud}");
        assert!(start_volume(Some(MAX_VOLUME + 1.0), None).is_err());
        assert_eq!(
            Err("the volume is not known".to_owned()),
            start_volume(None, None)
        );
    }

    #[test]
    fn hdr_without_a_value_is_compared_only_with_the_signal_on_telnet() {
        assert!(compared_without_value("sensor.hdr_input", true));
        assert!(!compared_without_value("sensor.hdr_output", false));
        assert!(!compared_without_value("sensor.colorspace_input", true));
        assert!(!compared_without_value("select.picture_mode", true));
        assert!(compared_without_value("sensor.volume_db", false));
        assert!(compared_without_value("select.dimmer", false));
    }

    #[test]
    fn now_ok_follows_the_source_rule() {
        let opt = options(&["disc"]);
        let sources = [
            source("MPLAY", Some("Apple TV"), None),
            source("BD", Some("DISC"), None),
            source("GAME", Some("Same"), None),
            source("TV", Some("Same"), None),
        ];
        let rule = SourceRule {
            opt: &opt,
            sources: &sources,
            tuner: false,
        };
        assert_eq!(now_ok(&rule, None, "Apple TV"), Ok(()));
        assert_eq!(
            now_ok(&rule, None, "DISC"),
            Err("the source DISC may not be changed".to_owned())
        );
        assert_eq!(
            now_ok(&rule, None, ""),
            Err("the source (unknown) may not be changed".to_owned())
        );
        // The source of the second connection decides: the driver can show an old source.
        assert_eq!(now_ok(&rule, Some(&src("MPLAY")), "DISC"), Ok(()));
        assert_eq!(
            now_ok(&rule, Some(&src("BD")), "Apple TV"),
            Err("the source BD may not be changed".to_owned())
        );
        // Two sources with the same name: only the source of the second connection can tell them
        // apart.
        assert!(now_ok(&rule, None, "Same").is_err());
        assert_eq!(now_ok(&rule, Some(&src("GAME")), "Same"), Ok(()));
        // A source that the receiver does not list.
        assert_eq!(
            now_ok(&rule, Some(&src("NET")), "HEOS Music"),
            Err("the source NET may not be changed".to_owned())
        );
    }

    #[test]
    fn every_auro_preset_command_has_a_restore_query() {
        let queries = &restore::HEAD_QUERIES;
        let empty = restore::Saved::new(queries, Vec::new());
        let nothing_saved = restore::Answered::new(&empty);
        let saved = restore::Saved::new(queries, vec!["PSAUROPR SMA".to_owned()]);
        let preset_saved = restore::Answered::new(&saved);
        let mut presets = 0;
        for (name, _, text) in COMMANDS.lines().filter_map(command_fields) {
            if name.starts_with("AUROMATIC_3D_PRESET") {
                presets += 1;
                assert!(nothing_saved.has_query(text), "{name}");
                assert_eq!(
                    set_back_rule(&nothing_saved, name, text),
                    SetBackRule::NotSaved,
                    "{name}"
                );
                assert_eq!(
                    set_back_rule(&preset_saved, name, text),
                    SetBackRule::Send,
                    "{name}"
                );
            }
        }
        assert!(presets > 0, "the command table has no Auro-Matic 3D preset");
    }

    /// The commands of the built-in table that [`send_commands`] may send when the remote entity
    /// offers all of them.
    fn all_candidates() -> impl Iterator<Item = (&'static str, &'static str)> {
        static ALL: std::sync::LazyLock<CommandTable> = std::sync::LazyLock::new(|| CommandTable {
            offered: COMMANDS
                .lines()
                .filter_map(command_fields)
                .map(|(name, _, _)| name.to_owned())
                .collect(),
            table: COMMANDS.to_owned(),
        });
        ALL.candidates()
    }

    #[test]
    fn candidates_are_offered_not_only_for_marantz_and_not_skipped() {
        let table = CommandTable {
            offered: ["DIMMER_OFF", "MARANTZ_ONLY", "QUICK_SELECT_1"]
                .map(str::to_owned)
                .to_vec(),
            table: "DIMMER_OFF\tx\tall\tDIM OFF\n\
                    DIMMER_DARK\tx\tall\tDIM DAR\n\
                    MARANTZ_ONLY\tx\tmarantz\tPSX ON\n\
                    QUICK_SELECT_1\tx\tall\tMSQUICK1\n"
                .to_owned(),
        };
        assert_eq!(
            vec![("DIMMER_OFF", "DIM OFF")],
            table.candidates().collect::<Vec<_>>()
        );
    }

    /// Info of a Denon receiver, see [`restore::test_info`].
    fn info(version: &str, features: Option<DeviceFeatures>) -> Info {
        restore::test_info(Brand::Denon, version, features)
    }

    #[test]
    fn a_probe_must_be_saved_and_complete_unless_it_was_skipped() {
        let probe = json!({
            "firmware": { "heos": null, "description": "1.0" },
            "absent": ["VSVST ?"],
            "complete": true
        });
        let message = format!("{PROBE_FAILED_LINE}: timeout");
        let setup = "uc_intg_denonmarantz::setup";
        let failed = LogText::of(&test_line("WARN", setup, &message));
        let other = LogText::of(&format!(
            "{}{message}\n",
            test_line("DEBUG", "denon_marantz::avr", "title:")
        ));
        let empty = LogText::of("");
        let incomplete = json!({ "firmware": { "heos": "3.1" }, "complete": false });
        // Before: none for a new setup, a stored one on the configure page.
        for before in [Value::Null, incomplete.clone()] {
            let Ok(note) = probe_note(&probe, &before, false, &empty) else {
                panic!("no note")
            };
            assert!(note.contains(r#"["VSVST ?"]"#), "{note}");
            assert!(probe_note(&before, &before, true, &empty).is_ok());
            assert!(probe_note(&Value::Null, &before, false, &empty).is_err());
            assert!(probe_note(&probe, &before, false, &failed).is_err());
            assert!(
                probe_note(&probe, &before, false, &other).is_ok(),
                "a library line and a line without a start do not count"
            );
            assert!(probe_note(&incomplete, &before, false, &empty).is_err());
            // A missing firmware id is only a note.
            let no_firmware = json!({ "firmware": {}, "complete": true });
            let Ok(note) = probe_note(&no_firmware, &before, false, &empty) else {
                panic!("no note")
            };
            assert!(note.contains("no firmware id"), "{note}");
            // A skip keeps the probe from before.
            assert!(probe_note(&probe, &before, true, &empty).is_err());
        }
    }

    #[test]
    fn the_queries_follow_the_commands_that_the_receiver_offers() {
        let texts = || all_candidates().map(|(_, text)| text);
        // A current receiver such as the AVC-A10H. The device information has no feature list,
        // so all features count as present.
        let current = restore::Queries::for_commands(&info("0301", None), texts());
        let head = restore::HEAD.len();
        // The input mode and the digital codec go right after the source.
        assert_eq!(current.all()[..3], ["SI?", "SD?", "DC?"]);
        assert_eq!(current.all()[3..head + 2], restore::HEAD[1..]);
        assert_eq!(
            current.all()[head + 2..],
            [
                "DIM ?",
                "STBY?",
                "PSNEURAL ?",
                "PSDEH ?",
                "PSDIM ?",
                "PSCEW ?",
                "PSCNTAMT ?",
                "PSSWR ?",
                "PSSWL ?",
                "PSLFE ?",
                "PSBSC ?",
                "PV?",
                "PSDIL ?",
            ]
        );
        // An early query that no command has is not asked.
        let dimmer_only = restore::Queries::for_commands(&info("0301", None), ["DIM OFF"]);
        assert_eq!(dimmer_only.all()[..2], ["SI?", "MS?"]);
        assert_eq!(dimmer_only.all()[head..], ["DIM ?"]);
        // A zone command adds nothing: the read keeps only the lines of the main zone.
        let zone = restore::Queries::for_commands(&info("0301", None), ["Z2PSBAS 50", "Z2ON"]);
        assert_eq!(zone.all(), restore::HEAD);
        // A Denon receiver of 2013 has the queries of the older models.
        let older = restore::Queries::for_commands(&info("0210", None), texts());
        for query in ["PSMODE: ?", "PSSB: ?", "MNPRV?", "PSSWL ?"] {
            assert!(older.all().contains(&query), "{query}");
            assert_eq!(
                current.all().contains(&query),
                query == "PSSWL ?",
                "{query}"
            );
        }
        // A query of a feature that the device information does not list is left out.
        let none_listed =
            restore::Queries::for_commands(&info("0301", Some(DeviceFeatures::default())), texts());
        assert!(!none_listed.all().contains(&"PSNEURAL ?"));
        assert!(!none_listed.all().contains(&"DIM ?"));
        // The auto standby needs no feature.
        assert!(none_listed.all().contains(&"STBY?"));
    }

    #[test]
    fn the_left_out_commands_are_named_and_counted() {
        let mut note = String::new();
        LeftOut {
            no_query: 0,
            not_saved: 0,
        }
        .add_note(&mut note, &["MS?"]);
        assert!(note.is_empty());
        let left_out = LeftOut {
            no_query: 2,
            not_saved: 3,
        };
        left_out.add_note(&mut note, &[]);
        assert_eq!(
            note,
            ", 2 commands left out: no query reads their value, so it cannot be set back\
             , 3 commands left out: their value was not saved, so it cannot be set back"
        );
        let mut note = String::new();
        LeftOut {
            no_query: 0,
            not_saved: 1,
        }
        .add_note(&mut note, &["PSDYNEQ ?"]);
        assert_eq!(
            note,
            ", 1 commands left out: their value was not saved, so it cannot be set back \
             (no answer within 15 s to [\"PSDYNEQ ?\"])"
        );
        assert!(left_out.check_count(246).is_ok());
        assert_eq!(
            left_out.check_count(245).unwrap_err().msg,
            "only 250 commands offered (2 with no query, 3 not saved)"
        );
    }

    #[test]
    fn a_marantz_receiver_has_no_query_of_values_that_it_does_not_have() {
        // The dialog level is not in the specs of 2013.
        let marantz = restore::test_info(Brand::Marantz, "0210", None);
        let queries =
            restore::Queries::for_commands(&marantz, all_candidates().map(|(_, text)| text));
        let saved = restore::Saved::new(&queries, vec!["SITV".to_owned()]);
        let answered = restore::Answered::new(&saved);
        for (name, text) in [
            ("SURROUND_BACK_MODE_ON", "PSSB:ON"),
            ("AUTO_FLAG_DETECT_ON", "PSAFD ON"),
            ("DIALOG_LEVEL_ADJUST_ON", "PSDIL ON"),
        ] {
            assert_eq!(
                set_back_rule(&answered, name, text),
                SetBackRule::NoQuery,
                "{name}"
            );
        }
        // The Pro Logic mode has a query for both brands.
        assert!(queries.all().contains(&"PSMODE: ?"));
        // The room size is Denon only. The dialog level is in the current specs of both brands.
        let current = restore::test_info(Brand::Marantz, "0301", None);
        let queries =
            restore::Queries::for_commands(&current, all_candidates().map(|(_, text)| text));
        assert!(!queries.all().contains(&"PSRSZ ?"));
        assert!(queries.all().contains(&"PSDIL ?"));
    }

    #[test]
    fn only_commands_whose_value_can_be_set_back_are_sent() {
        let queries = restore::Queries::for_commands(
            &info("0301", None),
            all_candidates().map(|(_, text)| text),
        );
        let saved = restore::Saved::new(
            &queries,
            vec![
                "SITV".to_owned(),
                "DIM OFF".to_owned(),
                "PSSWL 49".to_owned(),
            ],
        );
        let answered = restore::Answered::new(&saved);
        let rule = |name, text| set_back_rule(&answered, name, text);
        assert_eq!(rule("DIMMER_DIM", "DIM DIM"), SetBackRule::Send);
        assert_eq!(rule("SUBWOOFER1_LEVEL_UP", "PSSWL UP"), SetBackRule::Send);
        assert_eq!(
            rule("SUBWOOFER2_LEVEL_UP", "PSSWL2 UP"),
            SetBackRule::NotSaved,
            "each subwoofer is a kind of its own"
        );
        assert_eq!(rule("AUTO_STANDBY_OFF", "STBYOFF"), SetBackRule::NotSaved);
        assert_eq!(rule("INPUT_CD", "SICD"), SetBackRule::Send, "source rule");
        assert_eq!(
            rule("PANEL_LOCK_PANEL", "SYPANEL LOCK ON"),
            SetBackRule::NoQuery
        );
        assert_eq!(rule("NETWORK_REPEAT_ONE", "NS9H"), SetBackRule::NoQuery);
        assert_eq!(
            rule("HDMI_CEC_ON", "RCKSK0410826 / RCRC51608408"),
            SetBackRule::NoQuery
        );
        for (name, text) in all_candidates().filter(|&(name, text)| is_stateless(name, text)) {
            assert_eq!(rule(name, text), SetBackRule::Send, "{name}");
            assert!(!answered.has_query(text), "{name} changes a value: {text}");
        }
        assert_eq!(
            all_candidates()
                .filter(|&(name, text)| is_stateless(name, text))
                .count(),
            STATELESS.len(),
            "each stateless command is in the table"
        );
        assert_eq!(
            rule("INFO_MENU", "PSDIRAC 1"),
            SetBackRule::NotSaved,
            "a stateless name with another text is checked as any command"
        );
        assert_eq!(rule("STATUS", "SYPANEL LOCK ON"), SetBackRule::NoQuery);
        // The commands left out with no query: those that no library query reads, and on a
        // current receiver those of the older models.
        let no_query: Vec<&str> = all_candidates()
            .filter(|(name, text)| !is_stateless(name, text) && !answered.has_query(text))
            .map(|(name, _)| name)
            .collect();
        assert_eq!(
            no_query,
            [
                "PANEL_LOCK_PANEL",
                "PANEL_LOCK_OFF",
                "HDMI_CEC_ON",
                "HDMI_CEC_OFF",
                "PAGE_UP",
                "PAGE_DOWN",
                "INPUT_MODE_SELECT",
                "DOLBY_ATMOS_TOGGLE",
                "PRO_LOGIC_MODE_CINEMA",
                "PRO_LOGIC_MODE_MUSIC",
                "PRO_LOGIC_MODE_GAME",
                "PRO_LOGIC_MODE_PRO_LOGIC",
                "PRO_LOGIC_MODE_HEIGHT",
                "SURROUND_BACK_MODE_OFF",
                "SURROUND_BACK_MODE_ON",
                "SURROUND_BACK_MODE_MATRIX_ON",
                "SURROUND_BACK_MODE_PL2X_CINEMA",
                "SURROUND_BACK_MODE_PL2X_MUSIC",
                "SURROUND_BACK_MODE_ES_MATRIX",
                "DYNAMIC_COMPRESSION_OFF",
                "DYNAMIC_COMPRESSION_LOW",
                "DYNAMIC_COMPRESSION_MID",
                "DYNAMIC_COMPRESSION_HIGH",
                "AUTO_FLAG_DETECT_ON",
                "AUTO_FLAG_DETECT_OFF",
                "AUTO_FLAG_DETECT_TOGGLE",
                "AUDYSSEY_DSX_OFF",
                "AUDYSSEY_DSX_HEIGHT",
                "AUDYSSEY_DSX_WIDE",
                "AUDYSSEY_DSX_HEIGHT_WIDE",
                "STAGE_WIDTH_UP",
                "STAGE_WIDTH_DOWN",
                "STAGE_HEIGHT_UP",
                "STAGE_HEIGHT_DOWN",
                "HEIGHT_GAIN_LOW",
                "HEIGHT_GAIN_MEDIUM",
                "HEIGHT_GAIN_HIGH",
                "INSTA_PREVUE_ON",
                "INSTA_PREVUE_OFF",
                "INSTA_PREVUE_TOGGLE",
                "NETWORK_REPEAT_ONE",
                "NETWORK_REPEAT_ALL",
                "NETWORK_REPEAT_OFF",
                "NETWORK_REPEAT_TOGGLE",
                "NETWORK_RANDOM_ON",
                "NETWORK_RANDOM_OFF",
                "NETWORK_RANDOM_TOGGLE",
            ]
        );
    }

    #[test]
    fn skipped_matches_reset_only_as_a_whole_part() {
        assert!(skipped("CHANNEL_VOLUMES_RESET"));
        assert!(skipped("RESET"));
        assert!(skipped("TUNER_PRESET_UP"), "the frequency is not set back");
        assert!(skipped("TUNER_PRESET_DOWN"));
        assert!(skipped("TUNER_BAND_AM"), "the band is not set back");
        assert!(skipped("TUNER_BAND_FM"));
        assert!(
            skipped("TUNER_FREQUENCY_UP"),
            "the frequency is not set back"
        );
        assert!(skipped("TUNER_FREQUENCY_DOWN"));
        assert!(skipped("TUNER_MODE_AUTO"), "the mode is not set back");
        assert!(skipped("TUNER_MODE_MANUAL"));
        assert!(!skipped("INPUT_TUNER"));
        assert!(
            skipped("ALL_ZONE_STEREO_ON"),
            "it can switch on the other zones"
        );
        assert!(!skipped("ALL_ZONE_STEREO_OFF"));
        assert!(!skipped("SPEAKER_PRESET_1"));
        assert!(!skipped("SPEAKER_PRESET_TOGGLE"));
        assert!(!skipped("AUROMATIC_3D_PRESET_SMALL"));
        assert!(skipped("QUICK_SELECT_1"));
        assert!(skipped("VOLUME_UP"));
        assert!(
            skipped("SUBWOOFER_LEVEL_ADJUST_OFF"),
            "it can make the subwoofer louder"
        );
        assert!(skipped("SUBWOOFER_LEVEL_ADJUST_ON"));
        assert!(skipped("SUBWOOFER_LEVEL_ADJUST_TOGGLE"));
        assert!(!skipped("SUBWOOFER1_LEVEL_UP"));
        assert!(!skipped("SUBWOOFER_ON"));
    }

    #[test]
    fn has_two_sources_does_not_count_the_source_entry() {
        let list = |v: &[&str]| v.iter().map(|&s| s.to_owned()).collect::<Vec<_>>();
        assert!(!has_two_sources(&[]));
        assert!(!has_two_sources(&list(&["CD"])));
        assert!(!has_two_sources(&list(&["CD", "Source"])));
        assert!(has_two_sources(&list(&["CD", "Source", "TV"])));
        assert!(has_two_sources(&list(&["CD", "TV"])));
    }

    #[test]
    fn oracle_gate_needs_the_avoid_list_and_the_second_connection() {
        let none = crate::tests::options(&[]);
        assert_eq!(oracle_gate(&none, None).err(), Some("no --avoid-sources"));
        let avoid = crate::tests::options(&["Disc"]);
        assert_eq!(
            oracle_gate(&avoid, None).err(),
            Some("no second connection")
        );
        // The `--avoid-sources` check comes first.
        let mut no_oracle = crate::tests::options(&[]);
        no_oracle.no_oracle = true;
        assert_eq!(
            oracle_gate(&no_oracle, None).err(),
            Some("no --avoid-sources")
        );
        // `--no-oracle` opens no second connection. The `--no-oracle` error and the pass need a
        // connection, so they are not tested here.
        no_oracle.avoid_sources = vec!["Disc".to_owned()];
        assert_eq!(
            oracle_gate(&no_oracle, None).err(),
            Some("no second connection")
        );
    }

    fn heos_item(
        song: &str,
        album: &str,
        station: Option<&str>,
    ) -> denon_marantz_heos::NowPlaying<'static> {
        use std::borrow::Cow;
        denon_marantz_heos::NowPlaying {
            media_type: denon_marantz_heos::MediaType::Song,
            song: Cow::Owned(song.to_owned()),
            station: station.map(|s| Cow::Owned(s.to_owned())),
            album: Cow::Owned(album.to_owned()),
            artist: Cow::Borrowed(""),
            image_url: Cow::Borrowed(""),
            album_id: None,
            mid: None,
            qid: None,
            sid: None,
        }
    }

    #[test]
    fn the_heos_album_is_the_album_else_the_station_under_a_song() {
        assert_eq!(
            "Album",
            heos_album(&heos_item("Song", "Album", Some("Radio")))
        );
        assert_eq!("Radio", heos_album(&heos_item("Song", "", Some("Radio"))));
        assert_eq!("Radio", heos_album(&heos_item("Song", " ", Some("Radio"))));
        assert_eq!("", heos_album(&heos_item("Song", "", Some(" "))));
        assert_eq!("", heos_album(&heos_item("Song", "", None)));
        // Without a song the station is the title: the album stays.
        assert_eq!("", heos_album(&heos_item("", "", Some("Radio"))));
        assert_eq!("Album", heos_album(&heos_item(" ", "Album", Some("Radio"))));
    }

    #[test]
    fn whole_db_rounds_floats() {
        assert_eq!(whole_db(&json!(-3)), Some(-3));
        assert_eq!(whole_db(&json!(-3.0)), Some(-3));
        assert_eq!(whole_db(&json!(1.4)), Some(1));
        assert_eq!(whole_db(&json!(-1.6)), Some(-2));
        assert_eq!(whole_db(&json!("1")), None);
        assert_eq!(whole_db(&Value::Null), None);
    }

    #[test]
    fn the_sweep_sends_no_tuner_command() {
        let mut tuner = 0;
        for line in COMMANDS.lines() {
            let Some((name, _, _)) = command_fields(line) else {
                continue;
            };
            if name.starts_with("TUNER_") {
                tuner += 1;
                assert!(skipped(name), "{name} is not skipped");
            }
        }
        assert!(tuner > 0, "the command table has no tuner command");
    }

    #[test]
    fn the_presets_that_the_sweep_sends_are_set_back() {
        for line in COMMANDS.lines() {
            let Some((name, _, text)) = command_fields(line) else {
                continue;
            };
            if name.contains("PRESET") && !skipped(name) {
                let code = text.split(' ').next().unwrap_or_default();
                assert!(
                    restore::HEAD
                        .iter()
                        .any(|q| denon_marantz::proto::telnet::answer_prefix(q) == code),
                    "{name} ({text}) has no query in restore::HEAD"
                );
            }
        }
    }

    #[test]
    fn add_back_note_keeps_the_result_and_the_skip() {
        let paused = "HEOS paused at the end";
        assert_eq!(
            add_back_note(Ok("done".to_owned()), Ok(paused)).ok(),
            Some(format!("done, {paused}"))
        );
        let fail = add_back_note(Err(Fail::skip("why")), Ok(paused)).unwrap_err();
        assert_eq!((fail.msg, fail.skip), (format!("why; {paused}"), true));
        let fail = add_back_note(Err(Fail::new("body")), Ok(paused.to_owned())).unwrap_err();
        assert_eq!((fail.msg, fail.skip), (format!("body; {paused}"), false));
        let failed = || -> Result<&str, Fail> { Err(Fail::new("pause")) };
        let fail = add_back_note(Ok("done".to_owned()), failed()).unwrap_err();
        assert_eq!(
            (fail.msg, fail.skip),
            ("not set back: pause".to_owned(), false)
        );
        let fail = add_back_note(Err(Fail::skip("why")), failed()).unwrap_err();
        assert_eq!(
            (fail.msg, fail.skip),
            ("why; not set back: pause".to_owned(), false)
        );
    }

    #[test]
    fn add_failure_keeps_the_note_of_a_set_back_and_fails() {
        let rise = || rise_result(Some(Raised::new("v".to_owned(), true)));
        let msg = |result: Result<SetBack, Fail>| result.map_err(|e| (e.msg, e.skip));
        assert_eq!(
            msg(add_failure(Ok(SetBack::note("back".to_owned())), Ok(()))),
            Ok(SetBack::note("back".to_owned()))
        );
        assert_eq!(
            msg(add_failure(Ok(SetBack::note("back".to_owned())), rise())),
            Err(("back; v".to_owned(), false))
        );
        assert_eq!(
            msg(add_failure(Ok(SetBack::note(String::new())), rise())),
            Err(("v".to_owned(), false))
        );
        let skipped = SetBack {
            note: "left".to_owned(),
            skipped: true,
        };
        assert_eq!(
            msg(add_failure(Ok(skipped), rise())),
            Err(("left; v".to_owned(), false)),
            "a skipped set back with a rise is a failure"
        );
        assert_eq!(
            msg(add_failure(Err(Fail::new("e")), rise())),
            Err(("e; v".to_owned(), false))
        );
    }

    #[test]
    fn add_cap_fails_with_a_cap_note() {
        let e = add_cap(Ok("a".to_owned()), ". v").unwrap_err();
        assert_eq!((e.msg.as_str(), e.skip), ("a. v", false));
        let e = add_cap(Err(Fail::skip("a")), ". v").unwrap_err();
        assert_eq!((e.msg.as_str(), e.skip), ("a. v", false));
        assert_eq!(add_cap(Ok("a".to_owned()), "").ok(), Some("a".to_owned()));
        assert!(add_cap(Err(Fail::skip("a")), "").unwrap_err().skip);
    }

    #[test]
    fn add_set_back_skips_a_passed_check_if_the_owner_left_the_source() {
        let skipped = |note: &str| {
            Ok(SetBack {
                note: note.to_owned(),
                skipped: true,
            })
        };
        let note = |note: &str| Ok(SetBack::note(note.to_owned()));
        assert_eq!(
            add_set_back(Ok("done".to_owned()), note("set back")).ok(),
            Some("done, set back".to_owned())
        );
        assert_eq!(
            add_set_back(Ok("done".to_owned()), note("")).ok(),
            Some("done".to_owned()),
            "the source did not change"
        );
        let fail = add_set_back(Ok("done".to_owned()), skipped("left")).unwrap_err();
        assert_eq!((fail.msg, fail.skip), ("done, left".to_owned(), true));
        let fail = add_set_back(Err(Fail::new("body")), skipped("left")).unwrap_err();
        assert_eq!((fail.msg, fail.skip), ("body; left".to_owned(), false));
        let fail = add_set_back(Err(Fail::skip("why")), skipped("left")).unwrap_err();
        assert_eq!((fail.msg, fail.skip), ("why; left".to_owned(), true));
        let fail = add_set_back(Err(Fail::skip("why")), Err(Fail::new("back"))).unwrap_err();
        assert_eq!(
            (fail.msg, fail.skip),
            ("why; not set back: back".to_owned(), false)
        );
    }

    #[test]
    fn back_volume_ok_needs_a_known_volume_at_or_below_the_start() {
        assert_eq!(back_volume_ok(Some(30.0), 30.0), Ok(()));
        assert_eq!(back_volume_ok(Some(20.0), 30.0), Ok(()));
        assert!(back_volume_ok(Some(30.5), 30.0).is_err(), "above the start");
        assert!(back_volume_ok(None, 30.0).is_err(), "not known");
        assert!(
            back_volume_ok(Some(MAX_VOLUME + 0.5), 60.0).is_err(),
            "above the limit"
        );
        assert_eq!(back_volume_ok(Some(MAX_VOLUME), 60.0), Ok(()));
        assert!(
            back_volume_ok(Some(f64::NAN), 30.0).is_err(),
            "not a number"
        );
    }

    #[test]
    fn sound_volume_gives_the_volume_or_why_not() {
        assert_eq!(sound_volume(Some(MAX_VOLUME)), Ok(MAX_VOLUME));
        assert!(sound_volume(Some(MAX_VOLUME + 0.5)).is_err());
        assert!(sound_volume(None).is_err());
    }

    use crate::tests::options;

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    /// The source with the name `name`.
    fn src(name: &str) -> Source {
        Source::from_name(name).expect("source")
    }

    fn source(telnet_name: &str, name: Option<&str>, auto_name: Option<&str>) -> SourceInfo {
        SourceInfo {
            source: src(telnet_name),
            name: name.map(str::to_owned),
            in_use: Some(true),
            default_name: Some(telnet_name.to_owned()),
            auto_name: auto_name.map(str::to_owned),
            hdmi_input: None,
            digital_input: None,
            analog_input: None,
            video_input: None,
        }
    }

    #[test]
    fn a_source_without_media_shows_its_name_as_the_title() {
        let sources = [
            source("MPLAY", Some("Apple TV"), None),
            source("NET", Some("HEOS Music"), None),
            source("TUNER", None, None),
            source("GAME", Some("TV"), None),
            source("SAT/CBL", Some("TV"), None),
        ];
        assert_eq!(Some("Apple TV"), source_title(&sources, "Apple TV"));
        assert_eq!(Some("TV (GAME)"), source_title(&sources, "TV (GAME)"));
        assert_eq!(None, source_title(&sources, "HEOS Music"), "network audio");
        assert_eq!(None, source_title(&sources, "TUNER"), "tuner");
        assert_eq!(None, source_title(&sources, "TV"), "two sources");
        assert_eq!(None, source_title(&sources, "Blu-ray"), "no source");
    }

    #[test]
    fn signal_time_as_the_setup_page_shows_it() {
        let secs = |v: Value| signal_secs(&json!({ "signal_poll_secs": v }));
        assert_eq!(DEFAULT_SIGNAL_SECS, signal_secs(&json!({})));
        assert_eq!(DEFAULT_SIGNAL_SECS, secs(Value::Null));
        assert_eq!(0, secs(json!(0)));
        assert_eq!(MIN_SIGNAL_SECS, secs(json!(1)));
        assert_eq!(10, secs(json!(10)));
        assert_eq!(MAX_SIGNAL_SECS, secs(json!(60000)));
        assert_eq!(MAX_SIGNAL_SECS, secs(json!(100_000)));
    }

    #[test]
    fn bass_changes_only_with_tone_control_on_and_dirac_off() {
        assert_eq!(None, bass_skip("ON", Some(true)));
        assert!(bass_skip("OFF", Some(true)).is_some());
        assert!(bass_skip("UNKNOWN", Some(true)).is_some());
        assert!(bass_skip("not offered", Some(true)).is_some());
        assert!(bass_skip("ON", Some(false)).is_some());
        assert!(bass_skip("ON", None).is_some());
    }

    #[test]
    fn dirac_off_prefers_the_receiver() {
        let off = DiracFilter::Off.label();
        assert_eq!(
            Some(true),
            dirac_off(Some(DiracFilter::Off), Some("Slot 1"), true)
        );
        assert_eq!(
            Some(false),
            dirac_off(Some(DiracFilter::Slot2), Some(off), true)
        );
        assert_eq!(Some(true), dirac_off(None, Some(off), true));
        assert_eq!(Some(false), dirac_off(None, Some("Cinema"), true));
        assert_eq!(None, dirac_off(None, Some(EMPTY), true));
        assert_eq!(None, dirac_off(None, Some(""), true));
        assert_eq!(None, dirac_off(None, None, true), "no select, Dirac set up");
        assert_eq!(Some(true), dirac_off(None, None, false), "no Dirac");
    }

    #[test]
    fn bass_goes_one_step_lower_within_the_range() {
        assert_eq!(Some(-1), bass_lower(0, 1, -6));
        assert_eq!(Some(-6), bass_lower(-5, 1, -6));
        assert_eq!(None, bass_lower(-6, 1, -6));
        assert_eq!(Some(-4), bass_lower(-2, 2, -6));
        assert_eq!(None, bass_lower(-5, 2, -6));
        assert_eq!(None, bass_lower(i64::MIN, 1, i64::MIN));
    }

    #[test]
    fn a_sound_number_steps_down_first_unless_it_is_at_the_bottom() {
        assert_eq!(Some(true), first_step_down(-3, -10, 0));
        assert_eq!(Some(true), first_step_down(0, -10, 0));
        assert_eq!(Some(true), first_step_down(500, 0, 500));
        assert_eq!(Some(true), first_step_down(1, 0, 500));
        // At the lowest value the first step goes up.
        assert_eq!(Some(false), first_step_down(-10, -10, 0));
        assert_eq!(Some(false), first_step_down(0, 0, 500));
        // A range with one value.
        assert_eq!(None, first_step_down(0, 0, 0));
    }

    #[test]
    fn a_sound_number_is_changed_only_from_the_value_of_the_receiver() {
        let [lfe, delay] = &STEP_NUMBERS;
        assert_eq!(Some(-3), saved_value(lfe, "PSLFE 03"));
        assert_eq!(Some(0), saved_value(lfe, "PSLFE 00"));
        assert_eq!(Some(120), saved_value(delay, "PSDELAY 120"));
        assert_eq!(Ok(()), same_start(lfe, -3, "PSLFE 03"));
        assert_eq!(Ok(()), same_start(delay, 0, "PSDELAY 000"));
        // Another value.
        assert_eq!(
            Err("LFE level: the driver shows -3 dB, the receiver has `PSLFE 05`".to_owned()),
            same_start(lfe, -3, "PSLFE 05")
        );
        assert!(same_start(lfe, 3, "PSLFE 03").is_err());
        assert!(same_start(delay, 100, "PSDELAY 120").is_err());
        assert!(same_start(lfe, -3, "PSLFE 035").is_err());
        // More digits with the same value.
        assert_eq!(Some(-3), saved_value(lfe, "PSLFE 003"));
        // Not the line of the number, or not only digits.
        for line in ["PSLFE ", "PSLFE -3", "PSLFE 0.5", "PSLFE UP", "PSDELAY 003"] {
            assert_eq!(None, saved_value(lfe, line), "{line}");
            assert!(same_start(lfe, -3, line).is_err(), "{line}");
        }
        assert_eq!(None, saved_value(delay, "PSDELAY +10"));
    }

    #[test]
    fn a_step_of_a_sound_number_must_go_the_right_way() {
        let [lfe, delay] = &STEP_NUMBERS;
        assert_eq!(Ok(1), step_change(lfe, -3, -2, true));
        assert_eq!(Ok(-1), step_change(lfe, 0, -1, false));
        // The other way, no change, or more than 1 dB.
        assert!(step_change(lfe, -3, -4, true).is_err());
        assert!(step_change(lfe, 0, 1, false).is_err());
        assert!(step_change(lfe, -3, -3, true).is_err());
        assert!(step_change(lfe, -3, -1, true).is_err());
        // The audio delay can have any step size.
        assert_eq!(Ok(1), step_change(delay, 100, 101, true));
        assert_eq!(Ok(5), step_change(delay, 100, 105, true));
        assert!(step_change(delay, 100, 95, true).is_err());
        assert!(step_change(delay, 100, 100, true).is_err());
    }

    #[test]
    fn a_source_may_be_selected_only_with_a_name_that_is_not_avoided() {
        let opt = options(&["disc"]);
        let tv = source("MPLAY", Some("Apple TV"), None);
        assert!(may_send_source(&opt, &tv, false));
        assert!(
            !may_send_source(&options(&[]), &tv, false),
            "no --avoid-sources"
        );
        let renamed = source("BD", Some("DISC"), None);
        assert!(!may_send_source(&opt, &renamed, false));
        let auto = source("BD", Some("Blu-ray"), Some("Disc Player 1"));
        assert!(!may_send_source(&opt, &auto, false), "auto name");
        let default = SourceInfo {
            default_name: Some("Disc".to_owned()),
            ..source("BD", Some("Blu-ray"), None)
        };
        assert!(!may_send_source(&opt, &default, false), "default name");
        assert!(
            !may_send_source(&options(&["bd"]), &auto, false),
            "telnet name"
        );
        let radio = source("IRADIO", Some("Radio"), None);
        assert!(may_send_source(&opt, &radio, false));
        assert!(
            !may_send_source(&options(&["Internet Radio"]), &radio, false),
            "display name"
        );
        let no_name = source("CD", None, None);
        assert!(!may_send_source(&opt, &no_name, false), "name not known");
        let not_on_page = SourceInfo {
            default_name: None,
            ..source("DVD", Some("DVD"), None)
        };
        assert!(
            !may_send_source(&opt, &not_on_page, false),
            "not on the names page"
        );
        let hidden = SourceInfo {
            in_use: Some(false),
            ..source("CD", Some("CD"), None)
        };
        assert!(!may_send_source(&opt, &hidden, false));
        let unknown = SourceInfo {
            in_use: None,
            ..source("CD", Some("CD"), None)
        };
        assert!(!may_send_source(&opt, &unknown, false), "in use not known");
        for name in ["TUNER", "HDRADIO"] {
            let tuner = source(name, Some("Radio"), None);
            assert!(!may_send_source(&opt, &tuner, false), "{name}");
            assert!(may_send_source(&opt, &tuner, true), "{name}");
        }
    }

    #[test]
    fn debug_counts_split_the_driver_the_library_and_ucr_integration() {
        let actor = "uc_intg_denonmarantz::device::actor";
        let text = [
            test_line("DEBUG", actor, "[A] status Connecting -> Connected"),
            test_line("INFO", actor, "[A] a DEBUG word"),
            test_line("DEBUG", "denon_marantz::telnet", "telnet connected"),
            test_line("DEBUG", "denon_marantz_heos", "connected"),
            test_line("DEBUG", "actix_server", "other crate"),
            test_line("DEBUG", "uc_intg_denonmarantz", "[A] <- {}"),
            test_line("DEBUG", "ucr_integration::msg", "{} direction=\"in\""),
            test_line("DEBUG", "ucr_integration", "x"),
            test_line("DEBUG", "ucr_integration_x", "other crate"),
            test_line("INFO", "ucr_integration::transport", "info"),
        ]
        .concat();
        assert_eq!((2, 2, 2), debug_counts(&LogText::of(&text)));
        assert_eq!((0, 0, 0), debug_counts(&LogText::of("")));
    }

    #[test]
    fn the_library_must_log_only_after_a_new_connect() {
        assert_eq!(
            Ok("3 library debug lines".to_owned()),
            library_note(3, Ok(()))
        );
        assert_eq!(
            Ok("1 library debug lines (standby and wake-up failed: late)".to_owned()),
            library_note(1, Err(Fail::new("late")))
        );
        assert!(library_note(0, Ok(())).is_err());
        assert_eq!(
            Ok(
                "library debug lines not tested: the driver did not connect again (late)"
                    .to_owned()
            ),
            library_note(0, Err(Fail::new("late")))
        );
    }

    #[tokio::test]
    async fn the_level_file_is_set_back() {
        let dir = std::env::temp_dir().join(format!("remote-sim-level-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join(LEVEL_FILE);
        std::fs::write(&path, r#""debug""#).expect("write");
        let before = br#""driver:debug""#;
        assert!(restore_file(&path, Some(before)).await.is_ok());
        assert_eq!(before.as_slice(), std::fs::read(&path).expect("read"));
        assert!(restore_file(&path, None).await.is_ok());
        assert!(!path.exists(), "a file that did not exist is removed");
        assert!(restore_file(&path, None).await.is_ok(), "no file");
        // A folder at the path cannot be written or removed as a file.
        std::fs::create_dir(&path).expect("folder");
        for before in [Some(before.as_slice()), None] {
            let error = restore_file(&path, before).await.expect_err("folder");
            assert!(error.msg.contains("not set back"), "{}", error.msg);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn steps_sent_reads_the_stop_line_of_the_command() {
        let actor = "uc_intg_denonmarantz::device::actor";
        let other = test_line(
            "DEBUG",
            actor,
            r#"[A] "MUTE_TOGGLE" stopped, steps sent: 7"#,
        );
        let sending = test_line("DEBUG", actor, r#"[A] sending "DIMMER_TOGGLE" after 0 ms"#);
        let stop = test_line(
            "DEBUG",
            actor,
            r#"[A] "DIMMER_TOGGLE" stopped, steps sent: 1"#,
        );
        let library = test_line(
            "DEBUG",
            "denon_marantz",
            r#"[A] "DIMMER_TOGGLE" stopped, steps sent: 9"#,
        );
        let log = LogText::of(&format!("{other}{sending}{library}{stop}"));
        assert_eq!(Some(1), steps_sent(&log, "DIMMER_TOGGLE"));
        assert_eq!(Some(7), steps_sent(&log, "MUTE_TOGGLE"));
        assert_eq!(None, steps_sent(&log, "DIMMER_DIM"));
        let cut = test_line(
            "DEBUG",
            actor,
            r#"[A] "DIMMER_TOGGLE" stopped, steps sent: x"#,
        );
        assert_eq!(None, steps_sent(&LogText::of(&cut), "DIMMER_TOGGLE"));
    }

    #[test]
    fn run_not_cut_needs_the_sending_line_and_no_end_line() {
        let actor = "uc_intg_denonmarantz::device::actor::command";
        let sending = test_line("DEBUG", actor, r#"[A] sending "DIM ?" after 2 ms"#);
        let other = test_line(
            "DEBUG",
            actor,
            r#"[A] "DIMMER_TOGGLE" stopped, steps sent: 1"#,
        );
        let log = LogText::of(&format!("{other}{sending}"));
        assert_eq!(Ok(()), run_not_cut(&log, "DIM ?", LogMark::START));
        let no_start = run_not_cut(&LogText::of(&other), "DIM ?", LogMark::START);
        assert!(no_start.is_err_and(|e| e.contains("did not start")));
        let ends = [
            r#"[A] "DIM ?" stopped, steps sent: 1"#,
            r#"[A] "DIM ?" not sent: no time left"#,
            r#"[A] "DIM ?" failed: Timeout"#,
        ];
        for end in ends {
            let end = test_line("DEBUG", actor, end);
            let log = LogText::of(&format!("{sending}{end}"));
            let cut = run_not_cut(&log, "DIM ?", LogMark::START);
            assert!(
                cut.is_err_and(|e| e.contains("did not send all its steps")),
                "{end}"
            );
        }
    }

    #[test]
    fn toggles_from_the_start_value() {
        assert_eq!(Some("Bright"), after_toggles(0, "Bright", "Dim", "Dark"));
        assert_eq!(Some("Dim"), after_toggles(1, "Bright", "Dim", "Dark"));
        assert_eq!(Some("Dark"), after_toggles(2, "Bright", "Dim", "Dark"));
        assert_eq!(None, after_toggles(3, "Bright", "Dim", "Dark"));
        assert!(two_toggles_clear("Bright", "Dim", "Dark"));
        assert!(!two_toggles_clear("Bright", "Off", "Bright"), "two values");
        assert!(!two_toggles_clear("Bright", "Dim", "Dim"));
    }

    #[test]
    fn show_all_needs_more_sources_only_with_a_hidden_source() {
        let counts = "9 sources with all sources shown, 7 without";
        assert_eq!(Ok(counts.to_owned()), show_all_result(9, 7, true));
        assert!(
            show_all_result(7, 7, true).is_err(),
            "equal with a hidden source"
        );
        assert!(show_all_result(6, 7, true).is_err());
        assert_eq!(
            Ok(format!("{counts} ({NO_HIDDEN_SOURCE})")),
            show_all_result(9, 7, false)
        );
        assert_eq!(
            Ok(format!(
                "7 sources with all sources shown, 7 without ({NO_HIDDEN_SOURCE})"
            )),
            show_all_result(7, 7, false)
        );
        assert!(show_all_result(6, 7, false).is_err());
        let used = source("CD", None, None);
        let hidden = SourceInfo {
            in_use: Some(false),
            ..source("DVD", None, None)
        };
        let unknown = SourceInfo {
            in_use: None,
            ..source("TV", None, None)
        };
        assert!(!hidden_source(&[]));
        assert!(!hidden_source(&[used.clone(), unknown]));
        assert!(hidden_source(&[used, hidden]));
    }

    #[test]
    fn the_tone_control_is_toggled_only_when_it_is_on() {
        assert!(tone_toggled("ON"));
        assert!(!tone_toggled("OFF"));
        assert!(!tone_toggled("UNKNOWN"));
    }

    #[test]
    fn a_failure_after_the_pause_says_that_heos_may_be_paused() {
        let fail = left_paused(Fail::skip("no answer"));
        assert_eq!("no answer. HEOS may be left paused", fail.msg);
        assert!(fail.skip, "a skip stays a skip");
    }

    #[test]
    fn panic_line_finds_the_panic() {
        let panic_line = |text: &str| super::panic_line(&LogText::of(text));
        assert_eq!(None, panic_line(""));
        assert_eq!(None, panic_line("ts  INFO x: [A] connected in 20 ms\n"));
        assert_eq!(
            None,
            panic_line("ts DEBUG x: [A] title: Everybody panicked at once\n"),
            "receiver text"
        );
        assert_eq!(
            None,
            panic_line("ts DEBUG x: [A] title: 'Tom' panicked at noon\n"),
            "receiver text with a quote"
        );
        assert_eq!(
            None,
            panic_line("ts DEBUG x: [A] title: thread 'a' panicked at b\n"),
            "receiver text with the whole panic text"
        );
        assert_eq!(
            Some("thread '<unnamed>' (7) panicked at src/x.rs:1:2: boom".to_owned()),
            panic_line("thread '<unnamed>' (7) panicked at src/x.rs:1:2:\nboom\n"),
            "thread without a name"
        );
        assert_eq!(
            Some("thread 'main' panicked at src/x.rs:1:2:".to_owned()),
            panic_line("thread 'main' panicked at src/x.rs:1:2:"),
            "format without a thread id, no message line"
        );
        let log = "ts  INFO x: start\n\
                   \n\
                   thread 'actix-rt|system:0|arbiter:0' (15243207) panicked at src/x.rs:1:2:\n\
                   boom\n\
                   note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n";
        assert_eq!(
            Some(
                "thread 'actix-rt|system:0|arbiter:0' (15243207) panicked at src/x.rs:1:2: boom"
                    .to_owned()
            ),
            panic_line(log)
        );
    }

    #[test]
    fn command_end_wait_is_longer_than_the_command_limit() {
        let device = code_part(include_str!("../../../src/device/mod.rs"));
        assert!(device.contains("pub const COMMAND_LIMIT: Duration = Duration::from_secs(9);"));
        const { assert!(COMMAND_END_WAIT.as_secs() > 9) };
    }

    #[test]
    fn driver_times_are_the_same_as_in_the_driver() {
        let state = code_part(include_str!("../../../src/device/actor/state.rs"));
        assert!(state.contains(&format!(
            "const HTTP_POLL_INTERVAL: Duration = Duration::from_secs({HTTP_POLL_SECS});"
        )));
        let store = code_part(include_str!("../../../src/config_store.rs"));
        assert!(store.contains(&format!(
            "pub const DEFAULT_SIGNAL_SECS: u16 = {DEFAULT_SIGNAL_SECS};"
        )));
        assert!(store.contains(&format!(
            "pub const MIN_SIGNAL_SECS: u16 = {MIN_SIGNAL_SECS};"
        )));
        let setup = code_part(include_str!("../../../src/setup/pages.rs"));
        assert!(setup.contains(&format!(
            "const MAX_SIGNAL_POLL_SECS: u16 = {MAX_SIGNAL_SECS};"
        )));
    }

    #[test]
    fn the_power_is_known_only_from_a_power_state() {
        for state in ["ON", "PLAYING", "PAUSED", "OFF"] {
            assert!(power_known(state), "{state}");
        }
        for state in ["", "UNAVAILABLE", "UNKNOWN"] {
            assert!(!power_known(state), "{state:?}");
        }
    }

    #[test]
    fn only_off_counts_as_off_at_the_start() {
        assert!(!on_at_start("OFF"));
        for state in ["ON", "PLAYING", "PAUSED", "UNKNOWN", "UNAVAILABLE", ""] {
            assert!(on_at_start(state), "{state:?}");
        }
    }

    #[test]
    fn power_mismatch_compares_the_state_with_the_main_zone() {
        for state in ["ON", "PLAYING", "PAUSED"] {
            assert_eq!(None, power_mismatch(state, Some(Power::On)), "{state}");
            assert_eq!(
                Some(format!("state: shows {state}, the receiver is off")),
                power_mismatch(state, Some(Power::Standby))
            );
            assert!(power_mismatch(state, Some(Power::Off)).is_some(), "{state}");
        }
        for state in ["OFF", "UNKNOWN", "UNAVAILABLE"] {
            assert_eq!(
                Some(format!("state: shows {state}, the receiver is on")),
                power_mismatch(state, Some(Power::On))
            );
            // Both off: nothing to compare.
            assert_eq!(None, power_mismatch(state, Some(Power::Standby)), "{state}");
            assert_eq!(None, power_mismatch(state, Some(Power::Off)), "{state}");
        }
        assert_eq!(
            Some("state: shows no state, the receiver is on".to_owned()),
            power_mismatch("", Some(Power::On))
        );
        // The second connection does not know the power.
        for state in ["ON", "OFF", "UNKNOWN", ""] {
            assert_eq!(None, power_mismatch(state, None), "{state:?}");
        }
    }

    #[test]
    fn split_suffix_takes_the_last_parentheses() {
        assert_eq!(Some(("TV", "GAME")), split_suffix("TV (GAME)"));
        assert_eq!(Some(("A (B)", "C")), split_suffix("A (B) (C)"));
        assert_eq!(None, split_suffix("TV"));
        assert_eq!(None, split_suffix("TV (GAME"));
        assert_eq!(None, split_suffix("TV(GAME)"));
    }

    #[test]
    fn same_ids_lists_missing_and_new_ids() {
        let set =
            |ids: &[&str]| -> BTreeSet<String> { ids.iter().map(|&i| i.to_owned()).collect() };
        assert!(same_ids(&set(&["a", "b"]), &set(&["a", "b"]), "now").is_ok());
        let e = same_ids(&set(&["a", "b"]), &set(&["a", "c"]), "now").expect_err("differs");
        assert_eq!(e.msg, r#"entities now: missing ["b"], new ["c"]"#);
    }

    #[test]
    fn unnamed_finds_entities_without_an_english_name() {
        let list = [
            json!({ "entity_id": "a", "name": { "en": "A" } }),
            json!({ "entity_id": "b", "name": { "en": "" } }),
            json!({ "entity_id": "c", "name": { "de": "C" } }),
            json!({ "entity_id": "d" }),
            json!({ "name": {} }),
        ];
        assert_eq!(vec!["b", "c", "d", "?"], unnamed(&list));
    }

    #[test]
    fn the_start_power_comes_from_the_receiver_when_it_is_known() {
        for state in [
            "ON",
            "PLAYING",
            "PAUSED",
            "OFF",
            "UNKNOWN",
            "UNAVAILABLE",
            "",
        ] {
            assert!(start_on(state, Some(Power::On)), "{state:?}");
            assert!(!start_on(state, Some(Power::Standby)), "{state:?}");
            assert!(!start_on(state, Some(Power::Off)), "{state:?}");
            assert_eq!(on_at_start(state), start_on(state, None), "{state:?}");
        }
        assert!(!start_on("OFF", None));
        assert!(start_on("ON", None));
    }

    #[test]
    fn no_off_command_only_when_the_driver_and_the_receiver_are_off() {
        assert!(off_like_start("OFF", None), "no second connection");
        assert!(off_like_start("OFF", Some(Power::Standby)));
        assert!(off_like_start("OFF", Some(Power::Off)));
        assert!(
            !off_like_start("OFF", Some(Power::On)),
            "wrong driver state"
        );
        for state in ["ON", "PLAYING", "PAUSED", "UNKNOWN", "UNAVAILABLE", ""] {
            for power in [
                None,
                Some(Power::On),
                Some(Power::Standby),
                Some(Power::Off),
            ] {
                assert!(!off_like_start(state, power), "{state:?} {power:?}");
            }
        }
    }

    #[test]
    fn restart_wait_follows_the_main_zone_power() {
        assert_eq!(ShownPower::On, restart_wait(Some(Power::On)));
        assert_eq!(ShownPower::Off, restart_wait(Some(Power::Standby)));
        assert_eq!(ShownPower::Off, restart_wait(Some(Power::Off)));
        assert_eq!(ShownPower::Unknown, restart_wait(None));
    }

    #[test]
    fn invalid_ids_lists_bad_and_missing_ids() {
        let list = [
            json!({ "entity_id": "media_player.A1" }),
            json!({ "entity_id": "sensor.a b" }),
            json!({ "name": { "en": "X" } }),
        ];
        assert_eq!(vec!["sensor.a b", "?"], invalid_ids(&list));
    }

    #[test]
    fn valid_entity_id_allows_only_safe_characters() {
        assert!(valid_entity_id("media_player.0123ABC"));
        assert!(valid_entity_id("select.input_source.AB-12_c"));
        assert!(valid_entity_id(&format!("sensor.{}", "a".repeat(60))));
        assert!(!valid_entity_id(""));
        assert!(!valid_entity_id("media player.1"));
        assert!(!valid_entity_id("sensor.vol/1"));
        assert!(!valid_entity_id("sensor.völ"));
    }

    #[test]
    fn quick_gaps_cover_both_races() {
        assert!(
            QUICK_GAPS_MS.iter().any(|&(awake, _)| awake < 30),
            "a standby while a connect runs"
        );
        assert!(
            QUICK_GAPS_MS
                .iter()
                .any(|&(awake, asleep)| awake >= 100 && asleep == 0),
            "a wake-up while the old link closes"
        );
    }

    #[test]
    fn woke_needs_the_connected_status() {
        assert!(woke(None, Some("Connected")));
        assert!(woke(Some("Disconnected"), Some("Connected")));
        assert!(woke(Some("Connected"), None), "the driver stayed connected");
        assert!(!woke(Some("Connected"), Some("Disconnected")));
        assert!(!woke(Some("Connected"), Some("Connecting")));
        assert!(!woke(Some("Disconnected"), None));
        assert!(!woke(None, None));
    }

    #[test]
    fn last_status_reads_the_last_status_line() {
        assert_eq!(None, last_status(&LogText::of("")));
        assert_eq!(None, last_status(&actor_log(&["[A] connected in 20 ms"])));
        let text = actor(&[
            "[A] status Disconnected -> Connecting",
            "[A] status Connecting -> Connected",
            "[A] connected in 20 ms",
        ]);
        assert_eq!(Some("Connected"), last_status(&LogText::of(&text)));
        let text = format!(
            "{text}2026-11-26T10:00:00.000000Z DEBUG {ACTOR}: [A] status \
             Connected -> Disconnected\r\n"
        );
        assert_eq!(Some("Disconnected"), last_status(&LogText::of(&text)));
        let text = "2026-11-26T10:00:00.000000Z DEBUG uc_intg_denonmarantz::device::actor: \
                   [A] status Disconnected -> Connecting\n\
                   2026-11-26T10:00:00.050000Z DEBUG denon_marantz::avr: status page not available\n";
        assert_eq!(
            Some("Connecting"),
            last_status(&LogText::of(text)),
            "a line without -> does not count"
        );
        let ws = "uc_intg_denonmarantz::server::ws::connection";
        let text = format!(
            "{text}{}",
            test_line("DEBUG", ws, "[ws1] -> {\"kind\":\"event\"}")
        );
        assert_eq!(
            Some("Connecting"),
            last_status(&LogText::of(&text)),
            "a WebSocket line does not count"
        );
        let library = test_line("DEBUG", TELNET, "[A] status Connecting -> Disconnected");
        let message = "[A] status Connecting -> Disconnected\n";
        let text = format!("{text}{library}{message}");
        assert_eq!(
            Some("Connecting"),
            last_status(&LogText::of(&text)),
            "a library line and a line without a start do not count"
        );
        let text = format!(
            "{text}{}",
            actor(&["[A] status Connecting -> Disconnected"])
        );
        assert_eq!(Some("Disconnected"), last_status(&LogText::of(&text)));
        assert_eq!(
            None,
            last_status(&actor_log(&["[A] status Connected -> Foo"]))
        );
        let cut = format!(
            "{}{}",
            actor(&["[A] status Connecting -> Connected"]),
            test_line("INFO", ACTOR, "[A] status Connected -> Disconn").trim_end()
        );
        assert_eq!(
            Some("Connected"),
            last_status(&LogText::of(&cut)),
            "a cut last line does not count"
        );
    }

    #[test]
    fn status_count_counts_one_new_status() {
        let ws = test_line(
            "DEBUG",
            "uc_intg_denonmarantz::server::ws::connection",
            "[ws1] -> Connected",
        );
        let text = format!(
            "{}{}{ws}",
            actor(&[
                "[A] status Disconnected -> Connecting",
                "[A] status Connecting -> Connected",
                "[A] status Connected -> Disconnected",
            ]),
            test_line("INFO", ACTOR, "[A] status Disconnected -> Connected\r").as_str()
        );
        let log = LogText::of(&text);
        assert_eq!(2, status_count(&log, "Connected"));
        assert_eq!(1, status_count(&log, "Disconnected"));
        assert_eq!(1, status_count(&log, "Connecting"));
        assert_eq!(0, status_count(&log, "Foo"), "an unknown status");
        assert_eq!(0, status_count(&LogText::of(""), "Connected"));
        let log = actor_log(&[
            "[A] address changed: 1 -> 2",
            "[A] status page failed: a -> b",
            "[A -> B] status Connecting -> Connected",
        ]);
        assert_eq!(1, status_count(&log, "Connected"));
        assert_eq!(Some("Connected"), last_status(&log));
    }

    #[test]
    fn connect_ms_reads_the_last_connect() {
        assert_eq!(None, connect_ms(&LogText::of("")));
        assert_eq!(None, connect_ms(&actor_log(&["[A] connected in ? ms"])));
        let log = actor_log(&["[A] connected in 20 ms", "[A] connected in 45 ms"]);
        assert_eq!(Some(45), connect_ms(&log));
        let text = format!(
            "{}{}[A] connected in 70 ms\n",
            actor(&["[A] connected in 20 ms"]),
            test_line("DEBUG", TELNET, "x] connected in 60 ms")
        );
        assert_eq!(
            Some(20),
            connect_ms(&LogText::of(&text)),
            "a library line and a line without a start do not count"
        );
    }

    #[test]
    fn after_wake_needs_one_connect_and_no_drop() {
        let after_wake =
            |text: &str, failed, telnet| after_wake(&LogText::of(text), failed, telnet);
        let one = actor(&[
            "[A] status Disconnected -> Connecting",
            "[A] status Connecting -> Connected",
        ]);
        assert_eq!(Ok(0), after_wake(&one, 0, false));
        assert_eq!(
            Err("connects failed: 1".to_owned()),
            after_wake(&one, 1, false)
        );
        assert!(after_wake("", 0, false).is_err(), "no connect");
        let dropped = format!(
            "{one}{}",
            actor(&[
                "[A] status Connected -> Disconnected",
                "[A] status Disconnected -> Connecting",
                "[A] status Connecting -> Connected",
            ])
        );
        assert_eq!(
            Err("after the last exit_standby: 2 connects, 1 drops".to_owned()),
            after_wake(&dropped, 0, false)
        );
        let lost = format!("{one}{}", actor(&["[A] status Connected -> Disconnected"]));
        assert!(after_wake(&lost, 0, false).is_err(), "lost link");
        let retry = format!(
            "{one}{}",
            test_line("DEBUG", ACTOR, "[A] telnet not open, trying again: refused")
        );
        assert_eq!(
            Err("telnet not open after the last exit_standby".to_owned()),
            after_wake(&retry, 0, true)
        );
        let open = format!(
            "{retry}{}",
            test_line("DEBUG", TELNET, "telnet connected host=h")
        );
        assert_eq!(Ok(1), after_wake(&open, 0, true));
        let driver = format!("{retry}{}", actor(&["[A] telnet connected"]));
        assert_eq!(
            Err("telnet not open after the last exit_standby".to_owned()),
            after_wake(&driver, 0, true),
            "a driver line does not count"
        );
        let lost = format!(
            "{open}{}",
            test_line(
                "DEBUG",
                TELNET,
                "telnet connection lost host=h reason=closed by the receiver"
            )
        );
        assert_eq!(
            Err("telnet link lost after the last exit_standby".to_owned()),
            after_wake(&lost, 0, true)
        );
        let again = format!(
            "{open}{}",
            test_line("DEBUG", ACTOR, "[A] telnet not open, trying again: refused")
        );
        assert!(
            after_wake(&again, 0, true).is_err(),
            "only a later open counts"
        );
        assert_eq!(
            Err("telnet not connected after the last exit_standby".to_owned()),
            after_wake(&one, 0, true)
        );
        let started = format!(
            "{one}{}",
            test_line("DEBUG", TELNET, "telnet connected host=h")
        );
        assert_eq!(Ok(0), after_wake(&started, 0, true));
        // Text in a message or in a line without a start is not a telnet line.
        let fake = format!(
            "{one}{}[A] telnet connected\n{}",
            test_line("DEBUG", "denon_marantz::avr", "title: telnet connected"),
            test_line("DEBUG", ACTOR, "[A] title: telnet connection lost")
        );
        assert_eq!(
            Err("telnet not connected after the last exit_standby".to_owned()),
            after_wake(&fake, 0, true)
        );
    }

    #[test]
    fn standby_status_counts_only_lines_before_the_wake_up() {
        let warn = test_line("WARN", ACTOR, "[A] HTTP read failed: timeout");
        let connecting = test_line("INFO", ACTOR, "[A] status Disconnected -> Connecting");
        let text = format!("{connecting}{warn}{connecting}");
        let log = LogText::at(100, &text);
        let mark = |at: usize| LogMark::at(100 + at as u64);
        let from = mark(connecting.len());
        assert_eq!(
            None,
            standby_status(&log, from, mark(connecting.len() + warn.len())),
            "a WARN line only"
        );
        assert_eq!(
            Some("Connecting"),
            standby_status(&log, from, mark(text.len())),
            "a connect in standby"
        );
        assert_eq!(
            None,
            standby_status(&log, from, from),
            "nothing between the marks"
        );
    }

    /// The traced line of the event `msg` from the Remote.
    fn traced_event(msg: &str) -> String {
        test_line(
            "DEBUG",
            "ucr_integration::msg",
            &format!(r#"{{"kind":"event","msg":"{msg}"}} direction="in""#),
        )
    }

    #[test]
    fn standby_status_ends_at_the_wake_up_event() {
        let event = traced_event("exit_standby");
        let down = test_line("INFO", ACTOR, "[A] status Connected -> Disconnected");
        let connecting = test_line("INFO", ACTOR, "[A] status Disconnected -> Connecting");
        let mark = |at: usize| LogMark::at(100 + at as u64);
        let late = format!("{down}{connecting}{event}");
        let log = LogText::at(100, &late);
        let from = mark(down.len());
        let at = wake_start(&log, from);
        assert_eq!(mark(down.len() + connecting.len()), at);
        assert_eq!(
            Some("Connecting"),
            standby_status(&log, from, at),
            "a connect after the sim mark but before the event"
        );
        let woke = format!("{down}{event}{connecting}");
        let log = LogText::at(100, &woke);
        let at = wake_start(&log, from);
        assert_eq!(mark(down.len()), at);
        assert_eq!(
            None,
            standby_status(&log, from, at),
            "a connect after the event"
        );
    }

    #[test]
    fn wake_start_is_the_first_wake_up_event_after_the_mark() {
        let event = traced_event("exit_standby");
        let standby = traced_event("enter_standby");
        let status = test_line("INFO", ACTOR, "[A] status Connecting -> Disconnected");
        let text = format!("{event}{status}{standby}{event}{event}");
        let log = LogText::at(100, &text);
        let mark = |at: usize| LogMark::at(100 + at as u64);
        let wake = mark(event.len());
        let second = mark(event.len() + status.len() + standby.len());
        assert_eq!(
            second,
            wake_start(&log, wake),
            "the first event at or after the mark"
        );
        assert_eq!(
            second,
            wake_start(&log, second),
            "an event at the mark counts"
        );
        let end = mark(text.len());
        assert_eq!(end, wake_start(&log, end), "no event: the mark");
        let library = event.replace("ucr_integration::msg", TELNET);
        let other = LogText::at(100, &format!("{status}{library}"));
        assert_eq!(
            mark(0),
            wake_start(&other, mark(0)),
            "only a traced line counts"
        );
    }

    #[test]
    fn found_with_its_end_needs_the_line_of_the_link() {
        const LINK: &str = "uc_intg_denonmarantz::driver::link";
        let check = |message: &str| {
            let text = test_line("DEBUG", LINK, message);
            found_with_its_end(&LogText::of(&text))
        };
        assert_eq!(Ok(()), check(&format!("[A{STANDBY_ENDED_LINE}")));
        let read_before = check(&format!("[A{NOT_IN_USE_LINE}"));
        assert!(
            read_before.is_err_and(|e| e.contains("disconnecting\" came")),
            "the line that came is named"
        );
        let none = found_with_its_end(&LogText::of(""));
        assert!(none.is_err_and(|e| e.ends_with("no line of the link came")));
    }

    #[test]
    fn after_suspended_needs_a_kept_connection() {
        let check = |text: &str| after_suspended(&LogText::of(text));
        let stopped = actor(&["[A] \"DIMMER_TOGGLE\" stopped, steps sent: 1"]);
        assert_eq!(Ok(()), check(""));
        assert_eq!(Ok(()), check(&stopped));
        for status in [
            "[A] status Connected -> Disconnected",
            "[A] status Disconnected -> Connecting",
            "[A] status Connecting -> Connected",
        ] {
            let text = format!("{stopped}{}", actor(&[status]));
            assert!(
                check(&text).is_err_and(|e| e.starts_with("the connection did not stay: ")),
                "{status}"
            );
        }
        let lost = test_line("WARN", "denon_marantz::telnet", LIBRARY_LOSS);
        assert_eq!(
            Err("telnet link lost".to_owned()),
            check(&format!("{stopped}{lost}"))
        );
        let warn = test_line("WARN", ACTOR, "[A] HTTP read failed: timeout");
        assert_eq!(
            Err(format!(
                "driver lines at WARN or ERROR: {}",
                warn.trim_end()
            )),
            check(&format!("{stopped}{warn}"))
        );
    }

    #[test]
    fn after_wake_fails_on_driver_warnings_and_errors() {
        let after_wake = |text: &str| after_wake(&LogText::of(text), 0, false);
        let one = actor(&[
            "[A] status Disconnected -> Connecting",
            "[A] status Connecting -> Connected",
        ]);
        let warn = test_line("WARN", ACTOR, "[A] HTTP read failed: timeout");
        let error = test_line("ERROR", "uc_intg_denonmarantz", "broken");
        let Err(e) = after_wake(&format!("{one}{warn}{error}")) else {
            panic!("a WARN and an ERROR line");
        };
        assert_eq!(
            format!(
                "driver lines at WARN or ERROR after the last exit_standby: {} | {}",
                warn.trim_end(),
                error.trim_end()
            ),
            e
        );
        let library = test_line("WARN", TELNET, "telnet read failed");
        let actix = test_line("ERROR", "actix_server::builder", "x");
        let text = test_line("INFO", ACTOR, "[A] title: WARN ERROR");
        assert_eq!(
            Ok(0),
            after_wake(&format!("{one}{library}{actix}{text}WARN at the start\n")),
            "lines of other targets, levels in a message and lines without a start"
        );
    }

    #[test]
    fn failed_connects_counts_only_receiver_connects() {
        let log = actor_log(&[
            "[A] connect failed: timeout",
            "[A] not found on the network",
            "[A] HEOS connect failed: refused",
            "telnet reconnect failed",
            "HEOS reconnect failed",
            "[A] connect with the stored values failed: timeout",
        ]);
        assert_eq!(2, failed_connects(&log));
        assert_eq!(0, failed_connects(&LogText::of("")));
        let other = format!(
            "{}[A] connect failed: timeout\n",
            test_line("DEBUG", TELNET, "x] connect failed: timeout")
        );
        assert_eq!(0, failed_connects(&LogText::of(&other)));
    }

    #[test]
    fn canceled_connects_counts_cancel_lines() {
        let log = actor_log(&[
            "[A] connect canceled",
            "[A] connect canceled",
            "[A] result of an old connect attempt ignored",
        ]);
        assert_eq!(2, canceled_connects(&log));
        assert_eq!(0, canceled_connects(&LogText::of("")));
    }

    #[test]
    fn only_a_connect_after_the_last_loss_counts() {
        let old = actor(&["[A] connected in 20 ms"]);
        assert_eq!(None, last_loss(&LogText::of(&old)));
        let lost = format!(
            "{old}{}",
            test_line("DEBUG", TELNET, "telnet connection lost host=h reason=x")
        );
        let log = LogText::of(&lost);
        let at = last_loss(&log).expect("lost");
        assert_eq!(LogMark::at(old.len() as u64), at);
        assert!(
            !connected_after(&log, at),
            "the old connect is before the loss"
        );
        let again = format!(
            "{lost}{}{}",
            test_line("DEBUG", TELNET, "telnet connection lost host=h reason=y"),
            test_line("DEBUG", TELNET, "telnet connected host=h")
        );
        let log = LogText::of(&again);
        let at = last_loss(&log).expect("lost");
        assert_eq!(LogMark::at(lost.len() as u64), at, "the last loss line");
        assert!(connected_after(&log, at));
        let log = LogText::at(1000, &again);
        assert_eq!(
            Some(LogMark::at(1000 + lost.len() as u64)),
            last_loss(&log),
            "a log read from a later mark"
        );
        let second = LogMark::at(old.len() as u64);
        let open = format!(
            "{lost}{}",
            test_line("DEBUG", TELNET, "telnet connected host=h")
        );
        assert!(connected_after(&LogText::of(&open), second));
        let driver = format!("{lost}{}", actor(&["[A] telnet connected"]));
        assert!(
            !connected_after(&LogText::of(&driver), second),
            "a driver line does not count"
        );
        let loss = test_line("DEBUG", TELNET, "telnet connection lost host=h reason=x");
        assert!(
            !connected_after(&LogText::of(&loss), LogMark::START),
            "not a connect line"
        );
        let end = LogMark::at(old.len() as u64);
        assert!(!connected_after(&LogText::of(&old), end), "past the end");
        let fake = format!(
            "{lost}telnet connected\n{}",
            test_line("DEBUG", "denon_marantz::avr", "title: telnet connected")
        );
        assert!(
            !connected_after(&LogText::of(&fake), second),
            "a line without a start and text in a message"
        );
    }

    #[test]
    fn a_driver_label_fits_one_source() {
        let bd = source("BD", Some("Blu-ray"), None);
        assert!(label_fits(&bd, "Blu-ray"));
        assert!(label_fits(&bd, "Blu-ray (BD)"));
        assert!(label_fits(&bd, "BD"));
        assert!(!label_fits(&bd, "Blu-ray (DVD)"));
        assert!(!label_fits(&bd, "Blu"));
        let opt = options(&["disc"]);
        let sources = [bd, source("DVD", Some("Blu-ray"), None)];
        let rule = SourceRule {
            opt: &opt,
            sources: &sources,
            tuner: false,
        };
        assert!(!rule.label_ok("Blu-ray"), "two sources have the name");
        assert!(rule.label_ok("Blu-ray (DVD)"));
        assert!(!rule.label_ok("Apple TV"), "not a source of the receiver");
    }

    fn receiver_sources() -> Vec<SourceInfo> {
        vec![
            source("BD", Some("DISC"), None),
            source("TV", Some("TV Audio"), None),
            source("MPLAY", Some("Apple TV"), None),
        ]
    }

    #[test]
    fn a_driver_name_maps_to_one_source_and_back() {
        let sources = [
            source("GAME", Some("TV"), None),
            source("TV", Some("TV"), None),
            source("SAT/CBL", Some("Cable"), None),
            source("IRADIO", Some("Radio"), None),
            source("BD", Some("DISC"), None),
        ];
        let labels = ["TV (GAME)", "TV (TV)", "Cable (SAT/CBL)", "Radio", "DISC"];
        // A shared name fits both sources; the name with the suffix fits one.
        assert_eq!(source_of_label(&sources, "TV"), None, "shared name");
        assert_eq!(source_of_label(&sources, "TV (GAME)"), Some(&src("GAME")));
        assert_eq!(
            label_of_source(&sources, labels, &src("GAME")),
            Some("TV (GAME)")
        );
        assert_eq!(
            label_of_source(&sources, labels, &src("TV")),
            Some("TV (TV)")
        );
        assert_eq!(
            source_of_label(&sources, "Cable (SAT/CBL)"),
            Some(&src("SAT/CBL"))
        );
        assert_eq!(
            label_of_source(&sources, labels, &src("SAT/CBL")),
            Some("Cable (SAT/CBL)")
        );
        // Both telnet names of internet radio are the same input.
        assert_eq!(
            label_of_source(&sources, labels, &src("IRP")),
            Some("Radio")
        );
        assert_eq!(source_of_label(&sources, "Foo"), None, "no match");
        assert_eq!(
            label_of_source(&sources, ["Foo"], &src("BD")),
            None,
            "no name in the driver"
        );
        assert_eq!(
            label_of_source(&sources, ["DISC", "DISC"], &src("BD")),
            None,
            "two names"
        );
        assert_eq!(
            label_of_source(&sources, labels, &src("CD")),
            None,
            "not a source of the receiver"
        );
    }

    #[test]
    fn a_command_has_one_source_code_or_none() {
        let codes = [
            ("INPUT_TV", "TV"),
            ("INPUT_TV", "TV"),
            ("INPUT_X", "TV"),
            ("INPUT_X", "BD"),
        ];
        assert_eq!(code_of(&codes, "INPUT_TV"), CodeOf::One("TV"));
        assert_eq!(code_of(&codes, "INPUT_X"), CodeOf::Many);
        assert_eq!(code_of(&codes, "SLEEP_OFF"), CodeOf::None);
    }

    #[test]
    fn only_a_refusal_of_the_driver_means_nothing_was_sent() {
        let sent = |code: u64| {
            matches!(
                select_sent((json!({ "code": code }), Duration::ZERO)),
                guard::Sent::Sent(_)
            )
        };
        assert!(!sent(501));
        // The answer codes of the driver other than 501.
        for code in [200, 400, 404, 408, 409, 500, 503] {
            assert!(sent(code), "{code}");
        }
        assert!(
            matches!(
                select_sent((json!({}), Duration::ZERO)),
                guard::Sent::Sent(_)
            ),
            "no code"
        );
    }

    #[test]
    fn refused_codes_match_the_driver_source() {
        assert_eq!(REFUSED_CODES, [501]);
        // `NotImplemented` is 501 in the library.
        let src = code_part(include_str!("../../../src/errors.rs"));
        assert!(src.contains(
            "ServiceError::NotSupported(text) => Self::NotImplemented(error_text(text)),"
        ));
        // The errors that the driver answers with OK. White space is left out: the test does not
        // depend on the line breaks.
        let mut errors = code_part(include_str!("../../../src/errors.rs")).to_owned();
        errors.retain(|c| !c.is_whitespace());
        let (_, answers_ok) = errors.split_once("fnanswers_ok(").expect("answers_ok");
        let (_, value) = answers_ok
            .split_once(
                "Self::Blocked(_)|Self::NotConnected|Self::ServiceUnavailable(_)|Self::Timeout=>",
            )
            .expect("the arm");
        assert!(value.trim_start_matches('{').starts_with("true"));
        let handlers = code_part(include_str!("../../../src/driver/handlers.rs"));
        assert!(handlers.contains("if e.answers_ok() {\n        return Ok(());"));
    }

    #[test]
    fn other_source_is_one_that_may_be_selected() {
        let opt = options(&["disc"]);
        let sources = receiver_sources();
        let rule = SourceRule {
            opt: &opt,
            sources: &sources,
            tuner: false,
        };
        let shown = list(&["Source", "DISC", "TV Audio", "Apple TV"]);
        assert_eq!(
            other_source(&rule, "TV Audio", &shown),
            Ok("Apple TV".to_owned())
        );
        assert_eq!(
            other_source(&rule, "Apple TV", &shown),
            Ok("TV Audio".to_owned())
        );
        let two = list(&["Source", "DISC", "Apple TV"]);
        assert!(
            other_source(&rule, "Apple TV", &two).is_err(),
            "only one source"
        );
        // The telnet name counts too: `BD` avoids the source shown as `DISC`.
        let by_telnet_name = options(&["bd", "tv audio"]);
        let rule = SourceRule {
            opt: &by_telnet_name,
            ..rule
        };
        let shown = list(&["DISC", "Apple TV", "TV Audio"]);
        assert!(other_source(&rule, "Apple TV", &shown).is_err());
    }

    #[test]
    fn other_source_needs_a_start_source_that_can_be_set_back() {
        let shown = list(&["Source", "DISC", "TV Audio", "Apple TV"]);
        let sources = receiver_sources();
        let opt = options(&["disc"]);
        let rule = SourceRule {
            opt: &opt,
            sources: &sources,
            tuner: false,
        };
        let none = options(&[]);
        let no_avoid = SourceRule { opt: &none, ..rule };
        assert!(other_source(&no_avoid, "TV Audio", &shown).is_err());
        assert!(other_source(&rule, "", &shown).is_err(), "no start source");
        assert!(other_source(&rule, "Source", &shown).is_err());
        assert!(
            other_source(&rule, "CD", &shown).is_err(),
            "not in the list"
        );
        assert!(
            other_source(&rule, "DISC", &shown).is_err(),
            "the set back would select an avoided source"
        );
    }

    #[test]
    fn source_and_tuner_commands_are_sent_last() {
        let codes = [("INPUT_TV", "TV")];
        let mut names = vec!["INPUT_TV", "MUTE_ON", "TUNER_BAND_FM", "SLEEP_OFF"];
        names.sort_by_key(|n| changes_source(n, &codes));
        assert_eq!(
            vec!["MUTE_ON", "SLEEP_OFF", "INPUT_TV", "TUNER_BAND_FM"],
            names
        );
    }

    #[test]
    fn source_and_tuner_commands_follow_the_start_source() {
        let opt = options(&["disc"]);
        let mut sources = receiver_sources();
        sources.push(source("TUNER", Some("Radio"), None));
        let rule = SourceRule {
            opt: &opt,
            sources: &sources,
            tuner: true,
        };
        let plan = SourcePlan::new(&rule, Some(&src("MPLAY")));
        assert!(plan.command_ok(true, CodeOf::One("TV")));
        assert!(!plan.command_ok(true, CodeOf::One("BD")), "avoided");
        assert!(!plan.command_ok(true, CodeOf::One("CD")), "not a source");
        assert!(!plan.command_ok(true, CodeOf::Many), "more than one code");
        assert!(
            !plan.command_ok(true, CodeOf::None),
            "a tuner command has no source code"
        );
        assert!(plan.command_ok(false, CodeOf::None));

        let avoided_start = SourcePlan::new(&rule, Some(&src("BD")));
        assert!(!avoided_start.start_ok);
        assert!(avoided_start.why.contains("BD"), "{}", avoided_start.why);
        assert!(!avoided_start.command_ok(true, CodeOf::One("TV")));
        assert!(!avoided_start.command_ok(true, CodeOf::None));
        assert!(avoided_start.command_ok(false, CodeOf::None));
        assert!(!SourcePlan::new(&rule, None).start_ok, "unknown start");
        assert!(
            !SourcePlan::new(&rule, Some(&src("CD"))).start_ok,
            "not known"
        );

        let radio = options(&["disc", "radio"]);
        let rule = SourceRule {
            opt: &radio,
            ..rule
        };
        let plan = SourcePlan::new(&rule, Some(&src("MPLAY")));
        assert!(plan.start_ok);
        assert!(
            !plan.command_ok(true, CodeOf::One("TUNER")),
            "tuner avoided"
        );
        let no_tuner = &sources[..3];
        let rule = SourceRule {
            opt: &opt,
            sources: no_tuner,
            tuner: false,
        };
        let plan = SourcePlan::new(&rule, Some(&src("MPLAY")));
        assert!(
            !plan.command_ok(true, CodeOf::One("TUNER")),
            "no tuner source"
        );

        let none = SourcePlan::none("no --avoid-sources".to_owned());
        assert!(!none.command_ok(true, CodeOf::One("TV")));
        assert!(!none.command_ok(true, CodeOf::None));
        assert!(none.command_ok(false, CodeOf::None));
    }

    #[test]
    fn a_volume_is_sent_only_when_the_receiver_is_above_the_limit() {
        assert_eq!(volume_to_send(45.0, 40.0), Some(40.0));
        assert_eq!(volume_to_send(40.5, 40.0), Some(40.0));
        assert_eq!(volume_to_send(40.0, 40.0), None);
        assert_eq!(volume_to_send(20.0, 40.0), None, "never up to the limit");
    }

    #[test]
    fn the_volume_check_sets_back_only_its_own_changes() {
        assert_eq!(volume_back_target(30.0, 30.0), None, "already at the start");
        assert_eq!(
            volume_back_target(28.0, 30.0),
            Some(30.0),
            "the lowest step"
        );
        assert_eq!(volume_back_target(29.0, 30.0), Some(30.0));
        assert_eq!(
            volume_back_target(31.0, 30.0),
            Some(30.0),
            "above the start"
        );
        assert_eq!(
            volume_back_target(27.5, 30.0),
            None,
            "set lower by someone else"
        );
    }

    #[test]
    fn above_baseline_uses_the_start_and_the_limit() {
        assert!(above_baseline(30.5, Some(30.0)));
        assert!(!above_baseline(30.0, Some(30.0)));
        assert!(!above_baseline(29.0, Some(30.0)));
        assert!(above_baseline(40.5, Some(55.0)), "the limit counts");
        assert!(above_baseline(40.5, None));
        assert!(!above_baseline(40.0, None));
    }

    #[test]
    fn other_sound_needs_another_receiver_mode() {
        let modes = ("DOLBY SURROUND".to_owned(), "STEREO".to_owned());
        assert!(other_sound("MULTI CH IN", Some(&modes)));
        assert!(!other_sound("Stereo", Some(&modes)));
        assert!(!other_sound("dolby surround", Some(&modes)));
        assert!(!other_sound("", Some(&modes)));
        assert!(!other_sound("MULTI CH IN", None));
    }

    #[test]
    fn joined_rises_have_the_stop_text_once_at_the_end() {
        let rise = |t: &str, lowered| Raised::new(t.to_owned(), lowered);
        let both = join_rises(rise("a", false), rise("b", false));
        assert_eq!(format!("b; a; {STOP_TEXT}"), both.fail.msg);
        assert!(!both.lowered);
        let one = join_rises(rise("a", false), rise("b", true));
        assert_eq!(format!("b; a; {STOP_TEXT}"), one.fail.msg);
        let none = join_rises(rise("a", true), rise("b", true));
        assert_eq!("a; b", none.fail.msg);
        assert!(none.lowered);
    }

    #[test]
    fn join_errors_keeps_all_errors() {
        let msg = |r: Result<(), Fail>| r.err().map(|f| (f.msg, f.skip));
        assert_eq!(msg(join_errors(Ok(()), Ok(()))), None);
        assert_eq!(
            msg(join_errors(Err(Fail::new("a")), Ok(()))),
            Some(("a".to_owned(), false))
        );
        assert_eq!(
            msg(join_errors(Ok(()), Err(Fail::new("b")))),
            Some(("b".to_owned(), false))
        );
        assert_eq!(
            msg(join_errors(Err(Fail::new("a")), Err(Fail::skip("b")))),
            Some(("a; b".to_owned(), false))
        );
    }

    #[test]
    fn unmute_limit_is_never_above_the_start_or_the_limit() {
        assert_eq!(unmute_limit(None), MAX_VOLUME);
        assert_eq!(unmute_limit(Some(30.0)), 30.0);
        assert_eq!(unmute_limit(Some(MAX_VOLUME)), MAX_VOLUME);
        assert_eq!(unmute_limit(Some(55.5)), MAX_VOLUME);
        assert_eq!(unmute_limit(Some(35.5)), 35.5, "a half step stays");
        assert_eq!(unmute_limit(Some(0.5)), 0.5);
    }

    #[test]
    fn volume_plan_never_sends_above_the_limit() {
        assert_eq!(
            volume_plan(35.5).ok(),
            Some(VolumePlan::Raw {
                command: "MV355".to_owned(),
                fallback: 35.0
            })
        );
        assert_eq!(volume_plan(35.0).ok(), Some(VolumePlan::Volume(35.0)));
        assert_eq!(
            volume_plan(0.5).ok(),
            Some(VolumePlan::Raw {
                command: "MV005".to_owned(),
                fallback: 0.0
            })
        );
        assert_eq!(volume_plan(0.0).ok(), Some(VolumePlan::Volume(0.0)));
        assert_eq!(
            volume_plan(35.25).ok(),
            Some(VolumePlan::Volume(35.0)),
            "the next lower whole number"
        );
        assert_eq!(volume_plan(MAX_VOLUME).ok(), Some(VolumePlan::Volume(40.0)));
        assert!(volume_plan(40.5).is_err(), "above the limit");
        assert!(volume_plan(-1.0).is_err());
        assert!(volume_plan(f64::NAN).is_err());
    }

    #[test]
    fn mv_command_sets_whole_and_half_steps_up_to_the_limit() {
        assert_eq!(mv_command(35.5).as_deref(), Some("MV355"));
        assert_eq!(mv_command(5.5).as_deref(), Some("MV055"));
        assert_eq!(mv_command(35.0).as_deref(), Some("MV35"));
        assert_eq!(mv_command(0.0).as_deref(), Some("MV00"));
        assert_eq!(mv_command(0.5).as_deref(), Some("MV005"));
        assert_eq!(mv_command(MAX_VOLUME).as_deref(), Some("MV40"));
        assert_eq!(mv_command(40.5), None, "above the limit");
        assert_eq!(mv_command(-0.5), None);
        assert_eq!(mv_command(35.25), None, "not a half step");
        assert_eq!(mv_command(f64::NAN), None);
    }

    #[test]
    fn the_dirac_filter_is_skipped_only_after_a_clean_sweep_that_shows_it() {
        let start = json!("Filter 1");
        let other = json!("Off");
        assert!(!dirac_back_needed(&start, Some(&start), Sweep::Clean));
        assert!(dirac_back_needed(&start, Some(&start), Sweep::Failed));
        assert!(dirac_back_needed(&start, Some(&other), Sweep::Clean));
        assert!(dirac_back_needed(&start, None, Sweep::Clean));
        // The start filter is not known.
        assert!(!dirac_back_needed(&Value::Null, None, Sweep::Failed));
        assert!(!dirac_back_needed(
            &json!(EMPTY),
            Some(&other),
            Sweep::Failed
        ));
    }

    #[test]
    fn a_saved_address_matches_the_name_or_its_ips() {
        let ips: [IpAddr; 1] = ["192.0.2.6".parse().unwrap()];
        assert!(is_address(&json!("avr.local"), "avr.local", &ips));
        assert!(is_address(&json!("192.0.2.6"), "avr.local", &ips));
        assert!(!is_address(&json!("192.0.2.1"), "avr.local", &ips));
        assert!(is_address(&json!("192.0.2.6"), "192.0.2.6", &[]));
        assert!(!is_address(&json!("192.0.2.1"), "192.0.2.6", &[]));
        assert!(!is_address(&Value::Null, "avr.local", &ips));
    }
}
