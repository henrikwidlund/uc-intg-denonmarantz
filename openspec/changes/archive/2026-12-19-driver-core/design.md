# Design

## Context

Current State Analysis, measured at commit `c1cbe4b` (`main`):

- `src/main.rs` is the whole start: `main` runs a `current_thread` Tokio runtime with one
  `LocalSet` (`src/main.rs:32-36`); `run` starts the logger, the store, the setup flow, the
  `Integration` and the device manager, and runs until Ctrl-C or SIGTERM (`src/main.rs:90-96`).
- `src/configuration.rs`: the metadata from the compiled-in `resources/driver.json` with the
  version and release date of the build, and the reader of `UC_PRESS_AND_HOLD`.
- `build.rs` and `src/startup.rs`: the version, the dirty flag and the release date (driver-runtime
  "The driver version comes from the build").
- `Cargo.toml`: the `mdns` feature (on by default) and the `sensitive-logs` feature. The release
  profile has no `panic` setting, so a panic unwinds.
- `src/logging.rs` holds only text helpers (`RemoteText`, `RemoteError`, `error_text`). The log
  itself is written by `ucr_integration::logging`.
- `src/panics.rs`: the module docs are the rule list; `Restarts` and `abort_on_panic`.
- `src/driver/manager.rs`: `Manager::new` adds the stored receivers (`src/driver/manager.rs:170`);
  `run` wraps the loop in `abort_on_panic`; `updated`, `start_again`, `add`, `remove`, `panicked`
  and `config_changed` handle the store, setup, panic and found value messages.
- `src/driver/entity_set.rs`: `add_entities` and `sync`.
- `src/config_store.rs`: `DeviceConfig` with `unknown` for the fields that this version does not
  know (`src/config_store.rs:65`); `RETIRED_FIELDS`; the lenient reader `read_device`;
  `take_found`; `check` and `clean_learned`; `merge`; `open_devices` with the move to
  `config.json.bad-<UTC time>` and the clean-up of older moved files.
- `src/setup/host.rs`: the setup asks the manager for a probe or a `StartAgain`. In
  `src/setup/mod.rs`, `check_restore` sends `StartAgain` for each restored receiver and `merge`
  calls `config_store::merge`.
- `src/device/mod.rs:35`: `DEVICE_STOPPED` = "the receiver is not available";
  `src/errors.rs:83`: `device_stopped` is 503 with that text.
- `src/device/actor/config.rs:329-335`: the info line `receiver values changed`.
- `locales/en_US.json`: the restore error `not_a_backup` with the hint about older backups.

Library behavior that the driver takes as it is (`ucr-integration` at `a27ce7a`): the WebSocket
server, the environment variables `UC_CONFIG_HOME`, `UC_INTEGRATION_INTERFACE`,
`UC_INTEGRATION_HTTP_PORT`, `UC_DISABLE_MDNS_PUBLISH`, `UC_MDNS_LOCAL_HOSTNAME`,
`UC_SETUP_TIMEOUT`, `UC_API_MSG_TRACING`, `UC_LOG_LEVEL`; the mDNS host name made from the driver
id; at most 10 open connections; the stop with close code 1001 and a wait of up to 5 seconds; the
`DeviceStore` that writes `config.json`, keeps the add order and leaves out a second receiver with
the same id; the restore checks for an empty id and an id twice; the log line layout and the
journal priorities; the catch of a panic in a command handler or a setup page.

## Goals / Non-Goals

**Goals:**

- Write down the start, stop, logging, panic, receiver lifecycle and `config.json` behavior that
  the driver has at `c1cbe4b`, so later changes have a reference.
- Record the decisions behind it as ADRs 0002 to 0010 and 0042.

**Non-Goals:**

- No change to code or behavior.
- The setup pages, discovery and probe (change `receiver-setup`), the receiver connection
  (change `receiver-connection-and-state`) and the entities (change `entities`) are specified in
  their own changes.

## Decisions

### A separate driver that reads the Python configuration

The driver has its own driver id and reads the `config.json` of the Python integration with the
same field names, entity ids and simple command names. Alternatives: the Python driver id, or a
new file format. See
[ADR 0002](../../../../docs/adr/0002-a-rust-driver-that-takes-over-python-receivers.md).

### The library runs the driver

`ucr-integration` serves the Integration API, runs the setup, stores `config.json`, writes the
log and announces the driver. The driver adds its own code only where the library has no way.
Alternative: the own actix server and controller of the versions before the port. See
[ADR 0003](../../../../docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md).

### One device actor per receiver, all tasks on one thread

Each receiver has one actor task and one link task from add to remove. The device manager, actors
and links are local tasks of one `LocalSet`; all async tasks, also those of the libraries, run on
the one thread of a `current_thread` runtime. Alternatives: actix actors, shared state behind
locks. See [ADR 0004](../../../../docs/adr/0004-one-device-actor-per-receiver-on-one-thread.md).

### The library logger and what the log may hold

`main` starts `ucr_integration::logging` and names the driver targets. The log level page of the
library replaces the own debug log option. Values from the receiver may be logged; text from the
Remote is cut and kept on one line; backup data is never logged; full receiver lines need the
`sensitive-logs` feature. See
[ADR 0005](../../../../docs/adr/0005-log-through-the-library-logger.md) and
[ADR 0006](../../../../docs/adr/0006-what-the-log-may-hold.md).

### Unwind and restart one receiver

The build unwinds. `PanicReport::spawn_local` reports a panic of an actor or a link to the
manager, which ends both and starts the receiver again, at most 3 times in 10 minutes. A panic of
the manager aborts the process. Alternatives: `panic = "abort"`, unlimited restarts. See
[ADR 0007](../../../../docs/adr/0007-unwind-and-restart-a-receiver-after-a-panic.md).

### config.json stays compatible and is checked on load

`DeviceConfig` keeps the field names of the Python integration. Only the id must be valid. A bad
address is emptied, so that a connect looks the receiver up; another value that cannot be used
takes its default or is dropped, with one warning that names the fields. Learned texts are
cleaned. Fields that the driver does not know are kept. A file that cannot be read, or that has a
receiver without a valid id, is moved aside; the newest 3 moved files are kept. A backup of
version 0.0.9-pre10 or earlier cannot be restored. See
[ADR 0008](../../../../docs/adr/0008-config-json-stays-python-compatible-and-is-checked-on-load.md)
and [ADR 0042](../../../../docs/adr/0042-backups-from-before-ucr-integration-cannot-be-restored.md).

### Merge per value

`merge` takes each value from the setup where the setup changed it, else from the store.
`take_found` takes only some found values when they are older than the newest configuration.
Alternatives: merge from the store only, or the setup always wins. See
[ADR 0009](../../../../docs/adr/0009-merge-a-stored-receiver-per-value.md).

### mDNS through the library

The `mdns` feature turns on the announcement of `ucr-integration`. Receivers are searched with
SSDP and mDNS by `denon-marantz`. Alternative: the own `mdns-sd` publisher. See
[ADR 0010](../../../../docs/adr/0010-mdns-announcement-through-the-library.md).

### Bounds

| Bound | Value | Where it is specified |
|---|---|---|
| Restarts of a receiver after a panic | 3 in any 10 minutes | panic-recovery "At most three restarts in ten minutes" |
| Text from the Remote in a log line or answer | 100 characters | logging "Text from the Remote stays short and on one line" |
| Error text in a log line or answer | 300 characters | logging "Text from the Remote stays short and on one line" |
| Id of a receiver | 100 characters | configuration-store "A file that cannot be read is moved aside" |
| Name and serial number of a receiver | 100 characters | configuration-store "Texts learned from the receiver are cleaned, not refused" |
| Address | 253 bytes | configuration-store "A bad name or address falls back" |
| Wait for the Remote connections at a stop | 5 seconds (library) | driver-runtime "Ctrl-C and SIGTERM stop the driver" |
| Moved `config.json` files | 3 | configuration-store "Only the newest 3 moved files are kept" |
| Open WebSocket connections | 10 (library) | driver-runtime "At most 10 connections are open at once" |
| Queues to the actor, to the manager (found values, panics) and from the setup | unbounded | one message per command, per found value or per panic; the actor limits the commands that wait for the receiver (change `receiver-connection-and-state`) |

## Risks / Trade-offs

Failure Mode Analysis (start and stop, `config.json` migration, setup flow, `sensitive-logs`,
task lifecycle):

- [`config.json` is broken, or a receiver has no valid id] → the file is moved to
  `config.json.bad-<UTC time>` and the driver starts empty; the user restores a backup or runs the
  setup again. All receivers are gone until then. A file that cannot be renamed stops the start.
- [A bad `config.json` at each start fills the disk with moved files] → only the newest 3 moved
  files are kept; the file of the current move is never deleted.
- [One value of a receiver cannot be used] → it takes its default or is dropped, with a warning;
  a bad address is emptied and the receiver is looked up. The other values and receivers stay.
- [A learned text, such as a serial number with a control character, would fail the check] → it
  is cleaned on read and before a setup store, so it cannot make the file fail. Found values of
  the running driver that fail the check are not stored, with a warning.
- [A backup of a newer version holds fields that this version does not know] → they are kept and
  written back, so a later update still has them.
- [The running driver stores a value while a setup page is open] → `merge` keeps the stored value
  unless the setup changed the same value.
- [Found values from before a setup undo the setup] → `take_found` takes only some of them; see
  receiver-lifecycle "Older found values count only in part".
- [A bug panics in the actor of one receiver in a loop] → 3 restarts in 10 minutes, then the
  receiver stays unavailable and the log has an error line; the other receivers keep running.
- [A panic in a `Drop` while a panic unwinds] → Rust aborts the process; the Remote starts the
  driver again.
- [The device manager panics] → the process aborts on purpose, because all receivers need the
  manager; the Remote starts the driver again.
- [A release built with `sensitive-logs`] → only CI (clippy `.github/workflows/ci.yml:81`,
  coverage `--all-features` `.github/workflows/ci.yml:239`) and local remote-sim test builds use
  the feature; the release builds (`build.yml`, `Dockerfile`) do not; the feature comment in
  `Cargo.toml` and the README say it is for tests only.
- [Text from the Remote with line breaks forges log lines] → `RemoteText` and `RemoteError`
  escape control characters and line separators and cut the text.
- [Any client on the network can control the receivers] → documented in the README; the driver
  is meant for a trusted network.
- [A stop signal while a receiver command runs] → the receiver connections end with the process;
  a command that was answered already may not reach the receiver.

## Migration Plan

None: this change writes down behavior that exists. Verification target: unit tests in
`src/configuration.rs`, `src/logging.rs`, `src/errors.rs`, `src/panics.rs`,
`src/config_store.rs`, `src/driver/entity_set.rs`; end-to-end tests with `TestDriver` in
`src/driver/manager/tests.rs` and `src/setup/tests.rs`; `tools/remote-sim` checks
`backup_restore`, `config_file`, `driver_restart` and `debug_log` with a real receiver. Default
features, `--no-default-features` and `--features sensitive-logs` in clippy.
