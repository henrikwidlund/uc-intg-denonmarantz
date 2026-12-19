# Proposal

## Why

The driver already has a setup: it finds receivers, asks the user for the options of a receiver,
checks which settings the receiver has (the probe) and stores the receiver. This behavior is
described only in the code and in the README. This backfill writes it down as specs, so that a
later change can be checked against it, and records the decisions behind it as ADRs. Nothing in
the code changes.

## What Changes

- Specs for the setup pages that a user sees on the Remote or in the web configurator: the first
  page with _Advanced setup_, the search, the address page, the options of a receiver,
  _Configure a receiver_, the turn-on page, backup and restore, the log level, and the texts of
  setup errors.
- Specs for how the driver finds a receiver and checks that an address belongs to it: the network
  search, the description that a receiver must send, the device key, host names, IPv6 addresses
  and the lookup of a receiver whose address changed.
- Specs for the probe: when it runs, that it only reads, its time limits, which telnet connection
  it uses, and how a result is stored and replaced.
- ADRs 0011 to 0014 and 0040 for the decisions in force: the setup on the library flow, no setup
  time limit by default, the probe over the telnet connection of the driver, the MAC address as
  the device key, and no power command for a probe.

## Capabilities

### New Capabilities

- `setup-flow`: the setup pages, the options of a receiver and their limits, the configure page,
  and when a setup replaces the configured receivers.
- `receiver-discovery`: the network search, the check of the receiver ids, the device key, host
  names and the lookup of a receiver at a new address.
- `receiver-probe`: the read-only check of which settings a receiver has, when it runs, which
  connection it uses and what it stores.

### Modified Capabilities

None.

## Impact

- Code: none. The behavior is in `src/setup/` (`mod.rs`, `pages.rs`, `network.rs`, `host.rs`),
  `src/device/discovery.rs`, `src/device/actor/probe.rs`, `src/device/actor/connect.rs`
  (`look_up`), `src/driver/manager.rs` (setup requests), `src/config_store.rs` (ids, probe result,
  `merge`), `locales/en_US.json` and `resources/driver.json`.
- Integration API: the setup messages `setup_driver`, `set_driver_user_data`,
  `abort_driver_setup` and the `driver_setup_change` events, all handled by the
  `DeviceSetupFlow` of `ucr-integration`.
- Receiver requests: the setup and the lookup read the device description and the receiver values
  over HTTP, search the network with SSDP and mDNS, and the probe sends telnet queries. When the
  device description does not say whether the receiver has a tuner, the setup asks over a short
  telnet connection of its own (tuner check). All of them only read; none changes the receiver
  state. The driver never turns a receiver on for a probe.
- `config.json`: no change. The setup writes, among others, `id`, `id_kind` (only for a MAC
  address key), `serial`, `mac`, `host`, `address`, the options and `probe`; a file of an older
  driver or of the Python integration still loads (see ADR 0008).
- Dependencies: none new.
