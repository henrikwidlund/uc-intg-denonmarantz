// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! How the driver finds the receiver when the stored address does not answer.

use super::parts::{EMPTY, combine};
use super::{
    COMMAND_END_WAIT, CONNECTED_LINE, EndKind, UNUSED_ADDRESS, config_back, config_device,
    connect_ms, first_error, read_config, restart, wait_available, wait_command_end,
};
use crate::driver::LogMark;
use crate::driver::log::LogText;
use crate::{Check, Ctx, Fail};
use denon_marantz::{DiscoveryConfig, ReceiverIds, discover_all_until};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::time::sleep;

/// Longest connect time in the driver log when the driver must search the network for the
/// receiver.
const MAX_SEARCH_MS: u64 = 20_000;

/// Part of the driver line when the stored address changed after a connect.
pub(super) const ADDRESS_LINE: &str = "] address changed: ";

/// Parts of the driver line when a host name was resolved. The host name goes between them.
pub(super) const HOST_LINE: &str = "] host name ";
pub(super) const RESOLVED_LINE: &str = " resolved to ";

/// Why the search part is skipped when the search of [`receiver_answers`] does not find the
/// receiver.
const NO_MDNS: &str = "the receiver does not answer mDNS here (other subnet or no mDNS reflector)";

/// The stored address does not answer: the driver must find the receiver by the host name of
/// `--host-name` (part "host name") and by a search for its MAC address or serial number (part
/// "search"). The search part is skipped if the receiver does not answer a search of the tool, see
/// [`receiver_answers`]. In the search part, a dimmer command with the current option is sent while
/// the connect still runs: it must wait for the connect and work. At the end the saved
/// `config.json` is written back and the driver is started again.
pub async fn address_lookup(ctx: &mut Ctx) -> Check {
    let good = tokio::fs::read_to_string(ctx.driver.config_file()).await?;
    let config = read_config(ctx).await?;
    let device = config_device(ctx, &config)?;
    let mac = device["mac"].as_str().map(str::to_owned);
    let serial = device["serial"].as_str().map(str::to_owned);
    let address = device["address"]
        .as_str()
        .filter(|a| !a.is_empty() && *a != UNUSED_ADDRESS)
        .ok_or_else(|| Fail::new("config.json has no address"))?
        .to_owned();
    let dimmer = ctx.select("dimmer");
    let option =
        Some(ctx.client.text(&dimmer, "current_option")).filter(|o| !o.is_empty() && o != EMPTY);
    let result = async {
        let host = match ctx.opt.host_name.clone() {
            Some(host) => host_part(ctx, &config, &address, &host).await,
            None => Err(Fail::skip("no --host-name")),
        };
        let search = match receiver_answers(mac.as_deref(), serial.as_deref()).await {
            Ok(()) => search_part(ctx, &config, &address, option.as_deref()).await,
            Err(e) => Err(e),
        };
        combine(&[("host name", host.into()), ("search", search.into())])
    }
    .await;
    let undo = config_back(ctx, good).await;
    first_error(result, undo)
}

/// The driver must connect with the addresses of `host` and store the address again.
async fn host_part(ctx: &mut Ctx, config: &Value, address: &str, host: &str) -> Check {
    let ips: Vec<String> = tokio::net::lookup_host((host, 80))
        .await
        .map_err(|e| Fail::skip(format!("{host} not resolved here: {e}")))?
        .map(|a| a.ip().to_string())
        .collect();
    if !ips.iter().any(|ip| ip == address) {
        return Err(Fail::skip(format!(
            "{host} resolves to {ips:?}, not to {address}"
        )));
    }
    let from = start(ctx, lookup_config(config, &ctx.key, Some(host))?).await?;
    let ms = connected(ctx, from, address, Some(host)).await?;
    let log = ctx.driver.log_from(from).await;
    if !log.driver_has(&format!("{HOST_LINE}{host}{RESOLVED_LINE}")) {
        return Err(Fail::new("no host name line in the driver log"));
    }
    Ok(format!("connected in {ms} ms"))
}

/// Search the network for the receiver with the MAC address `mac` or the serial number `serial`,
/// with SSDP and mDNS as the driver does. A skip if it is not found or the search fails. Nothing
/// is searched without ids: the search part then fails on its own.
async fn receiver_answers(mac: Option<&str>, serial: Option<&str>) -> Result<(), Fail> {
    if mac.is_none() && serial.is_none() {
        return Ok(());
    }
    let ids = ReceiverIds {
        mac_address: mac,
        serial_number: serial,
    };
    let is_it = |r: &denon_marantz::DiscoveredReceiver| ids.same(r.ids()) == Some(true);
    let found = discover_all_until(&DiscoveryConfig::default(), is_it)
        .await
        .map_err(|e| Fail::skip(format!("the search of the tool failed: {e}")))?;
    if found.iter().any(is_it) {
        Ok(())
    } else {
        Err(Fail::skip(NO_MDNS))
    }
}

/// The driver must find the receiver with a search, store the address again and keep no host
/// name. A dimmer command sent during the connect must work.
async fn search_part(ctx: &mut Ctx, config: &Value, address: &str, option: Option<&str>) -> Check {
    let from = start(ctx, lookup_config(config, &ctx.key, None)?).await?;
    let command = command_during_connect(ctx, from, option).await;
    let found = connected(ctx, from, address, None).await;
    let log = ctx.driver.log_from(from).await;
    let ms = found?;
    if log.driver_has(HOST_LINE) {
        return Err(Fail::new("the driver used a host name, but none is stored"));
    }
    if ms > MAX_SEARCH_MS {
        return Err(Fail::new(format!(
            "connected in {ms} ms, more than {MAX_SEARCH_MS} ms"
        )));
    }
    match command {
        Ok(note) => Ok(format!("connected in {ms} ms, {note}")),
        Err(e) if e.skip => Ok(format!("connected in {ms} ms, command skipped: {e}")),
        Err(e) => Err(Fail::new(format!("connected in {ms} ms, command: {e}"))),
    }
}

/// Send the current dimmer option again while the driver still connects. The answer must be OK,
/// and the driver log must have the line that the command was done, see [`wait_command_end`].
/// Skips if the connect line of the driver starts before the command was sent.
async fn command_during_connect(ctx: &mut Ctx, from: LogMark, option: Option<&str>) -> Check {
    const ENDED: &str = "the connect ended before the command";
    let option = option.ok_or_else(|| Fail::skip("no dimmer option"))?;
    if ctx.driver.log_from(from).await.driver_has(CONNECTED_LINE) {
        return Err(Fail::skip(ENDED));
    }
    let dimmer = ctx.select("dimmer");
    let sent = ctx.driver.log_size().await;
    let start = Instant::now();
    ctx.client
        .command_ok(
            "select",
            &dimmer,
            "select_option",
            json!({ "option": option }),
        )
        .await?;
    let ms = start.elapsed().as_millis();
    // A command that was not done is answered OK too: only its end line tells.
    let end = wait_command_end(ctx, "select_option", sent).await?;
    let (log, _) = ctx.driver.log_lines(from).await;
    if connected_before(&log, sent) {
        return Err(Fail::skip(ENDED));
    }
    match end {
        Some(end) if end.kind == EndKind::Done => Ok(format!(
            "dimmer {option} sent during the connect, answer in {ms} ms, done {} ms later",
            end.waited.as_millis()
        )),
        Some(end) => Err(Fail::new(format!(
            "dimmer {option}{} during the connect: {}, answer in {ms} ms",
            end.kind.part(),
            end.reason
        ))),
        None => Err(Fail::new(format!(
            "dimmer {option} sent during the connect, answer in {ms} ms, no end line in the \
             driver log after {} s",
            COMMAND_END_WAIT.as_secs()
        ))),
    }
}

/// The first connect line of the driver in `log` starts before the mark `sent`. The marks of the
/// lines are exact for a log in UTF-8.
fn connected_before(log: &LogText, sent: LogMark) -> bool {
    log.driver_lines()
        .find(|l| l.message.contains(CONNECTED_LINE))
        .is_some_and(|l| l.mark() < sent)
}

/// Stop the driver, write `config` and start the driver again with a new Remote. Gives the log
/// size before the start.
async fn start(ctx: &mut Ctx, config: Value) -> Result<LogMark, Fail> {
    ctx.driver.stop().await;
    tokio::fs::write(ctx.driver.config_file(), config.to_string()).await?;
    let from = ctx.driver.log_size().await;
    restart(ctx).await?;
    ctx.client.refresh_states().await?;
    Ok(from)
}

/// Wait for the connect, then check the driver log and `config.json`: the stored address must be
/// `address` again and the host name must be `host`. Gives the connect time from the log.
async fn connected(
    ctx: &mut Ctx,
    from: LogMark,
    address: &str,
    host: Option<&str>,
) -> Result<u64, Fail> {
    wait_available(ctx, 30).await?;
    let log = ctx.driver.log_from(from).await;
    let ms = connect_ms(&log).ok_or_else(|| Fail::new("no connect line in the driver log"))?;
    if !log.driver_has(&format!("{ADDRESS_LINE}{UNUSED_ADDRESS} -> {address}")) {
        return Err(Fail::new(format!(
            "no address change to {address} in the driver log"
        )));
    }
    // The driver saves the new address after the connect.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let config = read_config(ctx).await?;
        let device = config_device(ctx, &config)?;
        let stored = (device["address"].as_str(), device["host"].as_str());
        if stored == (Some(address), host) {
            return Ok(ms);
        }
        if Instant::now() >= deadline {
            return Err(Fail::new(format!(
                "config.json after 5 s: address {}, host {}",
                device["address"], device["host"]
            )));
        }
        sleep(Duration::from_millis(200)).await;
    }
}

/// `config` with the documentation address [`UNUSED_ADDRESS`] for the receiver with the id `key`,
/// and with `host` as its host name. Without `host`, the host name is removed.
fn lookup_config(config: &Value, key: &str, host: Option<&str>) -> Result<Value, Fail> {
    let mut config = config.clone();
    let device = config
        .as_array_mut()
        .and_then(|a| a.iter_mut().find(|d| d["id"] == key))
        .and_then(Value::as_object_mut)
        .ok_or_else(|| Fail::new("the receiver is not in config.json"))?;
    device.insert("address".to_owned(), json!(UNUSED_ADDRESS));
    match host {
        Some(host) => device.insert("host".to_owned(), json!(host)),
        None => device.remove("host"),
    };
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::log::test_line;

    #[test]
    fn connected_before_compares_the_line_start_with_the_send_offset() {
        let actor = "uc_intg_denonmarantz::device::actor";
        let first = test_line("INFO", actor, "[A] start");
        let connect = test_line("INFO", actor, "[A] connected in 5 ms");
        let log = LogText::at(100, &format!("{first}{connect}"));
        let at = 100 + first.len() as u64;
        assert!(connected_before(&log, LogMark::at(at + 1)));
        assert!(!connected_before(&log, LogMark::at(at)));
        // A line cut at the send offset started before it.
        assert!(connected_before(&log, LogMark::at(at + 5)));
        assert!(!connected_before(
            &LogText::at(100, &first),
            LogMark::at(500)
        ));
        assert!(connected_before(&LogText::of(&connect), LogMark::at(1)));
        assert!(!connected_before(&LogText::of(&connect), LogMark::START));
        let library = test_line("DEBUG", "denon_marantz::telnet", "x] connected in 5 ms");
        assert!(
            !connected_before(&LogText::of(&library), LogMark::at(1)),
            "a library line"
        );
        let text = "[A] connected in 5 ms\n";
        assert!(
            !connected_before(&LogText::of(text), LogMark::at(1)),
            "no line start"
        );
    }

    fn config() -> Value {
        json!([
            {"id": "A", "address": "192.0.2.6", "host": "avr.local"},
            {"id": "B", "address": "192.0.2.7"}
        ])
    }

    #[test]
    fn lookup_config_sets_address_and_host() {
        let with = lookup_config(&config(), "A", Some("denon"))
            .ok()
            .expect("found");
        assert_eq!(with[0]["address"], UNUSED_ADDRESS);
        assert_eq!(with[0]["host"], "denon");
        assert_eq!(with[1], config()[1], "other receiver unchanged");
        let without = lookup_config(&config(), "A", None).ok().expect("found");
        assert_eq!(without[0]["address"], UNUSED_ADDRESS);
        assert!(without[0].get("host").is_none(), "{without}");
        assert!(lookup_config(&config(), "C", None).is_err());
        assert!(lookup_config(&json!({}), "A", None).is_err());
    }
}
