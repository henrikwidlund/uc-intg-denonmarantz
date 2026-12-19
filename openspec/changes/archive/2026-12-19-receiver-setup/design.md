# Design

## Context

Current State Analysis, measured at commit `c1cbe4b` (`main`):

- The setup is the `DeviceSetupFlow` of `ucr-integration` with `DenonSetup` as its device part
  (`denon_flow`, `src/setup/mod.rs:110`). `DenonSetup` implements `discover`, `pair`, one own menu
  action `configure_device`, `check_restore` and `merge`. It declares no settings pages. The first
  page with `uc.expert` (_Advanced setup_) is in `resources/driver.json`; the texts of the library
  pages are in `locales/en_US.json`.
- Setup errors: each error that ends the setup has a text for the user (`error_texts`,
  `src/setup/mod.rs`). A receiver that the setup cannot use gives its reason (`NotUsed`,
  `src/device/discovery.rs:1085`).
- Own pages: options, configure, asking, probing, turn on (`src/setup/pages.rs`). The signal check
  time is read by `Options::read`; its limits are in setup-flow "The signal check time is 0 or from
  3 to 3600 seconds".
- Address input: `parse_address` (`src/setup/mod.rs:145`) trims the text and checks it with
  `is_address_text` (`src/config_store.rs`); the rules are in setup-flow "An address field takes an
  IP address or a host name only".
- Network access of the setup is behind the `Network` trait (`src/setup/network.rs:17`); `Receivers`
  is the real one, the tests use a fake.
- Tuner check: `detect_tuner` (`src/setup/network.rs:453`) takes the tuner from the device
  description, else asks the receiver over a short own telnet connection (`probe_tuner` of
  `denon-marantz`), else uses the model name (`has_tuner`, `src/device/discovery.rs`).
- Discovery and identification: `discover`, `resolve`, `identify` and `Identified::new` in
  `src/device/discovery.rs`.
- Device key: `DeviceConfig::id`, `id_kind`, `IdKind` and `same_receiver`
  (`src/config_store.rs`); entity ids in `src/entities/mod.rs`.
- Lookup at connect: `look_up`, `identify_by_name` and `other_receiver`
  (`src/device/actor/connect.rs:628`). `connect_avr` calls `look_up` when there are no stored
  receiver values or the connect with them fails.
- Probe: `PROBE_LIMIT`, `PROBE_TRIES`, the read gate `ReadGate` / `GatedAvr` and the own
  connection `probe_within` in `src/device/discovery.rs`. The device actor decides all probes in
  `on_probe` and `setup_step` (`src/device/actor/probe.rs:77`). When a probe is due:
  `DeviceConfig::probe_due`; a new result gets the next number in `add_probe`
  (`src/config_store.rs`).
- The setup side of the probe: `probe_once` and `probe` (`src/setup/mod.rs`).
- Setup to driver: `ManagerHost` (`src/setup/host.rs:35`) sends `Probe` and `StartAgain` to the
  device manager (`src/driver/manager.rs`).
- `merge` (`src/config_store.rs:1755`) keeps values that the driver stored while a setup page was
  shown; it is shared with the configuration store (ADR 0009).
- Tests: `src/setup/tests.rs`, `src/device/actor/probe_tests.rs`,
  `src/device/actor/connect_tests.rs`, `src/device/discovery.rs`, `src/setup/host.rs`. remote-sim
  checks: `setup`, `abort_setup`, `configure_options`, `http_mode`, `probe_again`,
  `backup_restore`, `address_lookup`, `python_config`.

## Goals / Non-Goals

**Goals:**

- Write down the setup, discovery and probe behavior that the driver has at `c1cbe4b`.
- Record the decisions in force as ADRs 0011 to 0014 and 0040.

**Non-Goals:**

- Any change of the code or of `config.json`.
- The pages that the library owns (menu, choice, backup, restore, log level): they are specified in
  `ucr-integration`. The specs here name only what the user sees of them with this driver.
- The merge rules of `config.json` and the panic restarts: they belong to `configuration-store`
  and `panic-recovery`.

## Decisions

### The setup on the library flow (ADR 0011)

`DenonSetup` adds only what is special for receivers. The options of a new receiver are asked in
`pair`, not on a settings page, because the defaults come from the found receiver and the probe
must follow the options. The options of a configured receiver are on the own action
`configure_device`, because the page first asks the receiver for Dirac and the tuner. Each
error that ends the setup carries a short text for the user, so the Remote says what went wrong.

Alternatives considered: an own setup flow on the library; the own flow of the old actix server.

### No setup time limit by default (ADR 0012)

The driver sets no limit; the library reads `UC_SETUP_TIMEOUT`. Alternative: the old default of
3600 seconds.

### The probe over the telnet connection of the driver (ADR 0013)

The setup asks the device manager for a probe through `ManagerHost::probe`; the device actor
of the receiver decides where the probe runs. The rules are in receiver-probe "The probe uses the
telnet connection of the driver", "The setup probes on its own connection only when the driver has
no telnet connection for it" and "A probe of the setup ends a probe of the driver". All reads of
the driver go through `GatedAvr` and wait while a probe holds the gate (receiver-probe "The reads
of the driver wait while a probe runs on its connection"). Clippy refuses the ungated read methods
of the library (`clippy.toml`).

The tuner check of the setup is not part of the probe: it opens a short telnet connection of its
own (`probe_tuner`), and gives no answer on a receiver that allows only one connection while the
driver holds it. The user then chooses the tuner option.

Alternative considered: always a connection of the setup.

### The probe never turns the receiver on (ADR 0040)

The setup never sends a power command. With `MainZoneOff`, it shows the turn-on page and probes
again after _Next_, or stores without a probe after _Skip the check_. Every other error stores
without a probe; the actor probes later, when a probe is due (`probe_due`) and the main zone is
on.

Alternative considered: turning the receiver on for the probe.

### The MAC address as the device key (ADR 0014)

`Identified::new` sets the key from `Info::stable_id` of the library: the MAC address, or the
serial number for an old receiver. `candidate_id` (`src/setup/mod.rs:193`) gives a found
receiver the key of the configured receiver with the same MAC address or serial number, so a
receiver from the Python integration keeps its serial number key.

Alternative considered: the serial number for all receivers.

## Risks / Trade-offs

Failure Mode Analysis (setup flow, `config.json`, receiver connection):

- [A user enters a URL, a port or control characters] → `parse_address` refuses it and the page is
  shown again; the echo is cut and escaped, so the log stays one line.
- [Another receiver answers at a new IP address] → the configure page is shown again; at connect,
  `other_receiver` refuses it and the lookup goes on.
- [A configured receiver is off while the user changes its address] → the address is saved
  (setup-flow "A new IP address is checked once before it is saved").
- [A host name with many addresses that do not answer] → one limit for the resolve and the reads
  of all addresses (receiver-discovery "Host name waits" and "A changed host name of a configured
  receiver is always saved").
- [A receiver without a description or without a MAC address] → not added; the log says why,
  and a chosen receiver ends the setup with a text for the user.
- [The search or the read of a chosen receiver fails] → the setup ends with a text that says why
  (setup-flow "A failed read of the chosen receiver says why" and "A failed search says so").
- [A receiver with an empty id] → never stored by the setup; the driver skips such a stored one.
- [An old receiver with one telnet connection] → the probe runs on the connection of the driver;
  the tuner check gets no answer while the driver is connected, and the user chooses the tuner
  option.
- [A configured receiver with no stored receiver values and no telnet connection of the driver]
  → saved without a probe; the driver probes later when a probe is due.
- [The probe hangs or the receiver sends many lines] → a hang uses the whole limit in one try;
  the result is stored as not complete and the driver probes again in a later connection.
- [The probe runs while the user sends commands] → commands do not wait for the gate.
- [The probe blocks the reads of the driver] → the reads wait for the probe limit, plus at most
  one short wait (10 seconds) before the last try; closing the connection ends the probe and frees the gate.
- [The main zone is off] → the turn-on page; the driver never turns the receiver on.
- [The setup is canceled during a probe] → a probe on the actor connection is still stored by
  the actor; a probe on the own connection ends and its connections close in the background.
- [The driver stores a probe while a setup page is open] → `merge` and `keep_stored` keep the
  higher probe number.
- [A receiver whose actor stopped after panics] → the setup probes on its own connection, then
  `start_again` starts the receiver.

Bounds:

| Bound | Value | When exceeded |
|---|---|---|
| Probe, all tries | 5 minutes, at most 3 tries; each try gets the time that is left | the last result is stored as not complete; no more tries |
| Wait before each probe try for the queries that wait already | 10 s | the probe ends with an error: saved without a probe |
| Wait of the setup for the telnet connection of the driver | 15 s | saved without a probe |
| HEOS wait after a probe on the own connection | 5 s | result without the HEOS version; the driver adds it later |
| Host name resolve | 3 s | the name counts as not resolved |
| Host name resolve and the reads of all its addresses | 10 s | new receiver: not added; configured receiver: see receiver-discovery "A changed host name of a configured receiver is always saved" |
| Check of a new IP address on the configure page | 2 s | saved without the check |
| Tuner check | 1.5 s per step | no answer from the check |
| Signal check time on the options page | 0 or 3 to 3600 s | page shown again with an error |
| Address text | 253 bytes | page shown again with an error |
| Setup time | none in the driver, unless `UC_SETUP_TIMEOUT` | the library ends the setup; the Remote also has its own limit |

## Migration Plan

None: this change is a backfill and changes no code. The behavior is verified by the unit tests
and the end-to-end tests with `TestDriver` listed in `tasks.md` (default features), and by the
remote-sim checks named there with a real receiver.
