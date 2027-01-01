# Architecture

How the driver works. The diagrams show the main paths only. The code is the reference.

File paths in this document are relative to `src/`, unless they start with another folder of the
repository (`resources/`, `locales/`, `tools/`) or name a file in its root (`Cargo.toml`,
`build.rs`, `README.md`). A table or a list that names its folder gives the file names in that
folder. Each part names the file and the main type or function of its rule. The doc comments there
have the details.

Contents:

- [Terms](#terms): the words that this document uses
- [Components](#components): the parts of the driver and who talks to whom
  - [Device manager](#device-manager)
  - [Stop](#stop)
  - [Panics](#panics)
- [Source layout](#source-layout): which file holds which part
  - [Build features](#build-features)
  - [Files on disk](#files-on-disk)
- [Setup](#setup): how a receiver is added and changed
  - [Address](#address)
  - [Probe](#probe)
  - [What a setup stores](#what-a-setup-stores)
- [Device connection](#device-connection): when the driver connects to a receiver, and what
  follows a failed or lost connection
  - [Connect at once](#connect-at-once)
  - [Reconnect](#reconnect)
  - [Look-up](#look-up)
  - [HTTP mode and telnet](#http-mode-and-telnet)
  - [Disconnect and close](#disconnect-and-close)
  - [Connection in `ucr-integration`](#connection-in-ucr-integration)
  - [Release gate](#release-gate)
- [Entities](#entities): which entities a receiver has, and which file builds them
- [Entity command](#entity-command): the path of a Remote command to the receiver
  - [Answers](#answers)
  - [Queue](#queue)
  - [Send again](#send-again)
  - [Dirac Live](#dirac-live)
  - [Long runs](#long-runs)
  - [Press-and-hold](#press-and-hold)
  - [HEOS commands](#heos-commands)
- [State changes](#state-changes): the path of a receiver event to the Remote
  - [Start of a connection](#start-of-a-connection)
  - [Media player features](#media-player-features)
  - [Position](#position)
  - [Values for the configuration](#values-for-the-configuration)
- [Limits](#limits): the counts, sizes and times that limit what the driver does

## Terms

- **`ucr-integration`**: the library that talks to the Remote. It has the WebSocket server, the
  setup flow, the device store and the entity states.
- **`denon-marantz`**: the library that talks to the receiver over telnet, HTTP and HEOS.
- **Device key**: the `id` of a receiver in `config.json`, its MAC address or its serial number.
  Each entity id of the receiver ends with it.
- **Actor** (device actor): `DenonActor` in `device/actor/`. Each receiver has one. It holds the
  connection to the receiver, and the other parts talk to it with messages (`DeviceMsg`).
- **Device manager**: `Manager` in `driver/manager.rs`. It starts and stops the actor and the
  link of each receiver in `config.json`, and stores what an actor finds on its receiver. See
  [Device manager](#device-manager).
- **Link**: this word has three uses.
  - The link (device link): `DeviceLink` in `driver/link.rs`. It connects one actor to its device
    in `ucr-integration`. "The link" without another word is this one.
  - The telnet link: the telnet connection of `denon-marantz` to the receiver.
  - The HEOS link: the HEOS connection to the receiver (`device/actor/heos_player.rs`).
- **Wanted**: a receiver is wanted while a Remote uses it (`Wanted` of `ucr-integration`). See
  [Connection in `ucr-integration`](#connection-in-ucr-integration).
- **The start** (of a receiver connection): the first reads of a new connection (`start` in
  `device/discovery.rs`, which calls `start_with` of `denon-marantz`): first the zones, then
  telnet and the web pages in the background. See
  [Start of a connection](#start-of-a-connection).
- **HTTP mode**: the connection mode of the setup without telnet (_Use HTTP connection_,
  `use_telnet` is false in `config.json`). The actor then reads the state over HTTP. See
  [HTTP mode and telnet](#http-mode-and-telnet) and
  [HTTP connection mode](../README.md#http-connection-mode) in `README.md`.
- **Command lane**: `ucr-integration` runs the command handlers of all entities of one receiver
  one at a time. A handler that waits holds the next command of that receiver. See
  [Entity command](#entity-command).
- **Remote run**: the actions of one command of the remote entity or the media player
  (`RemoteRun` in `entities/remote.rs`). A run with more than one step runs in the background,
  see [Long runs](#long-runs).
- **Hold** (press-and-hold): a held button of the Remote. It comes as one hold and one release,
  and the actor repeats the command until the release. See [Press-and-hold](#press-and-hold).
- **Missed standby**: a standby of the Remote that ended before the link saw it. This happens
  when the driver is suspended with the Remote: after the resume, the link finds the standby
  (`enter_standby`) and its end (`exit_standby`) together. The actor then gets `StandbyEnded`.
- **Release gate**: `ReleaseGate` in `driver/release_gate.rs`. After a missed standby, it decides
  who sends `StandbyEnded` to the actor: the link or a command handler. See
  [Release gate](#release-gate).
- **Filter mark** (Dirac Live): `FilterMark` in `entities/speakers.rs`. While it is set, the
  Dirac Live filter in the state can be old, and a receiver with Dirac Live gets no command
  that changes a speaker setting. See [Dirac Live](#dirac-live).
- **Probe**, **simple command**, **telnet mode**: see [Terms](../README.md#terms) in
  `README.md`.

## Components

The driver stands between two libraries: `ucr-integration` talks to the Remote, and
`denon-marantz` talks to the receiver. Each receiver has one actor, and the other parts talk to
it with messages.

```mermaid
flowchart LR
    remote["Remote Two/3<br/>(core)"]
    subgraph driver["uc-intg-denonmarantz"]
        lib_intg["ucr-integration<br/>WebSocket server, mDNS,<br/>setup flow, device store"]
        setup["Setup<br/>setup/*"]
        mgr["Device manager<br/>driver/manager.rs"]
        link["DeviceLink<br/>one per receiver<br/>driver/link.rs"]
        handlers["Command handlers<br/>driver/handlers.rs"]
        dev["DenonActor<br/>one per receiver<br/>device/actor/"]
        disc["Discovery, identify<br/>device/discovery.rs"]
        heos["HEOS player<br/>device/heos.rs"]
    end
    store[("config.json<br/>DeviceStore")]
    lib["denon-marantz library"]
    avr["Receiver<br/>telnet, HTTP, HEOS"]

    remote <-- "WebSocket" --> lib_intg
    lib_intg <--> store
    lib_intg -- "setup pages" --> setup
    setup -- "find, identify, probe" --> disc
    setup -- "probe of a configured receiver,<br/>StartAgain" --> mgr
    store -- "changes" --> mgr
    mgr -- "UpdateConfig, Stop, ProbeNow" --> dev
    dev -- "ConfigChanged, RepeatShuffle, Panicked" --> mgr
    link -- "Panicked" --> mgr
    lib_intg -- "entity command" --> handlers
    handlers -- "Command, StandbyEnded" --> dev
    link -- "Connect, Disconnect, StandbyEnded,<br/>RefreshPosition, SendAll" --> dev
    dev -- "DeviceEvent:<br/>Changes, Status" --> link
    link -- "entity updates, connection" --> lib_intg
    dev -- "connect, look up" --> disc
    dev <--> heos
    dev <--> lib
    disc <--> lib
    heos <--> lib
    lib <--> avr
```

- `main.rs` starts the logger, opens the `DeviceStore`, builds the setup flow, binds the
  `Integration` of `ucr-integration`, and runs the device manager as a local task. All tasks run
  on one thread in a `LocalSet`.
- `ucr-integration` serves the Remote: the WebSocket API, the mDNS announcement (feature
  `mdns`, see [Build features](#build-features)), the sessions, the standby of each Remote, the
  subscriptions, the entity states and the setup pages. It sends an entity change only when a
  value changed.
- `EntityKind` in `entities/mod.rs` lists the entities of a receiver: media player, remote,
  selects, sensors, switches and numbers. The entity id holds the device key. See
  [Entities](#entities).
- The device manager (`driver/manager.rs`) follows the `DeviceStore`, see
  [Device manager](#device-manager).
- The link (`driver/link.rs`) connects one actor to its device in `ucr-integration`, see
  [Connection in `ucr-integration`](#connection-in-ucr-integration) and
  [State changes](#state-changes).
- The command handlers (`driver/handlers.rs`) parse each command that `ucr-integration` gives
  them and send it to the actor, see [Entity command](#entity-command).
- `config.json` holds the receivers, see [Files on disk](#files-on-disk).
- `ucr-integration` writes the log (`ucr_integration::logging`). `main` starts it and names the
  log targets of the driver: the driver itself, `denon_marantz` and `ucr_integration`. The log
  level page of the setup flow of `ucr-integration` sets the level, and `ucr-integration` keeps
  it in `log_level.json`.
  `UC_LOG_LEVEL` and `RUST_LOG` set the default level. A level chosen on the page replaces it.
  `logging` has only helpers that keep texts from the Remote short and on one line.
- `tools/remote-sim` runs the driver against a simulated Remote for tests.

### Device manager

The device manager (`Manager` in `driver/manager.rs`) keeps `ucr-integration` and the actors in
step with the `DeviceStore` (`config.json`), and stores what an actor finds on its receiver.

- `Manager` follows the `DeviceStore`. Each receiver gets one device in `ucr-integration` with
  its entities, and at most one running `DenonActor` and one `DeviceLink` at a time, from when
  it is added until it is removed. After a panic of the link, the old actor can still be
  stopping. See [Panics](#panics). A receiver with an empty id is skipped.
- A changed receiver keeps its actor, if it has one: the actor gets `UpdateConfig`, and
  `entity_set::sync` adds, removes and redefines entities to match the new configuration. A
  receiver without an actor (see [Panics](#panics)) starts again with the new configuration
  first, then its entities change.
- When the new configuration changes the set of entities of the receiver, the sync adds the new
  entities and removes the ones that the receiver does not have anymore. The sync also gives
  the media player and the remote entity their new definitions. The sync does not change the
  `repeat` and `shuffle` features of the media player, see
  [Media player features](#media-player-features).
- The Remote takes changed features of the media player without a new add. For new UI pages and
  new simple commands, the user must add the media player and the remote entity again on the
  Remote.
- A removed receiver leaves `ucr-integration` first, then its link and its actor stop. So a
  command handler rarely meets a stopped actor; it answers 503.
- The manager answers the probes of the setup flow (`setup/host.rs`) through the actor, on a
  local task, so the manager does not wait. A receiver without an actor answers `NoLink`.
- Before `ucr-integration` stores a receiver of a setup or a restore, the setup sends
  `StartAgain`. The manager starts a receiver without an actor again (see [Panics](#panics)); it
  ignores the request for a running receiver. The start also happens when `ucr-integration` then
  stores nothing: an aborted setup, a failed write, or a paired receiver that `ucr-integration`
  refuses as configured already.
- The actor reports each change of the `repeat` and `shuffle` features of the media player to
  the manager (`ActorReport::RepeatShuffle`), and only the manager sends entity definitions, see
  [Media player features](#media-player-features).

#### Found values

The manager stores what an actor learns from its receiver.

- The actor sends found values (`ConfigChanged`) to the manager. The manager takes them
  (`DeviceConfig::take_found` in `config_store.rs`), syncs the entities when the values can
  change the set of entities of the receiver, and stores them. What the values are is in
  [Values for the configuration](#values-for-the-configuration).
- Found values that the actor sent before its newest `UpdateConfig` (an older version) count
  only in part. A setup does not set the values that are still taken.

  | Found value | Sent after the newest `UpdateConfig` | Sent before it |
  |---|---|---|
  | The names of the tuner presets and of the favorites | Taken | Taken |
  | The form of the tuner presets | Taken | Taken |
  | A newer probe | Taken | Taken |
  | A higher reported quick select | Taken | Taken |
  | A higher reported subwoofer | Taken | Taken |
  | More answered queries | Taken | Taken |
  | The address and the host name, the receiver kind, the ids, the receiver values and the missing sources | Taken | Not taken |

- The same holds in the store when another writer, for example a setup, changed the stored
  receiver after the manager read it: the found values count as sent before the newest
  `UpdateConfig` (`store_found`). The new stored values win, in the store and then in memory.
- After a failed write, a found value is stored only when the actor finds it again, for example
  at the next start. A setup write or a later write of found values replaces it in memory.
- A stored configuration can lack a learned value that the manager has in memory for the
  receiver, for example after a restore. The learned values are a newer probe, a higher reported
  quick select, a higher reported subwoofer and more answered queries. The manager keeps such a
  value: it takes the value before it changes the entities, so no entity is removed, and writes
  it to the store. A receiver that was removed and added again is new in memory and gets no old
  value.

### Stop

At SIGTERM or SIGINT (Ctrl-C), `ucr-integration` closes each Remote connection with the
WebSocket close code 1001 and stops the server. A second signal ends the driver at once. The
connections to the receivers are not closed: they end with the process.

### Panics

A panic in a handler, in the actor or link of a receiver, or in the device manager has its own
rules: what is restarted, how often, and when the driver stops. They are in the module docs of
`panics.rs`.

A receiver without an actor:

- After a panic of its actor or its link, the manager restarts a receiver with a new actor and a
  new link, at most `RESTARTS` (3) times in `RESTART_WINDOW` (10 min). The next panic in that
  time leaves the receiver without an actor (`Manager::panicked` in `driver/manager.rs`).
- Such a receiver shows as unreachable. Its commands answer 503, and a probe of the setup opens
  its own connection.
- These start the receiver again, with a new count of restarts:
  - A setup of the receiver, also one with the same values. The setup sends `StartAgain` when
    its pairing, its configure action or its restore check ends (`Manager::start_again`).
  - A change of the stored configuration of the receiver (`Manager::updated`).
  - A restart of the driver.
- A restore that equals the configured receivers stores nothing and starts nothing.

## Source layout

Use this table to find the code of a part of the driver.

| Module                   | What it holds                                                         |
|--------------------------|-----------------------------------------------------------------------|
| `main.rs`                | The start and the stop of the driver                                  |
| `startup.rs`             | The version and the build information of the build, from `build.rs`   |
| `configuration.rs`       | The driver metadata, the builder, the switch `UC_PRESS_AND_HOLD`      |
| `config_store.rs`        | `DeviceConfig`, the check of a stored receiver, `config.json`         |
| `errors.rs`              | `ServiceError`, `BlockReason`, to `ucr-integration` `CommandError`    |
| `logging.rs`             | Helpers that keep texts from the Remote short and on one line         |
| `panics.rs`              | What follows a panic in a task of the driver                          |
| `speaker_text.rs`        | Which texts of the command table change a speaker setting             |
| `setup/mod.rs`           | The receiver steps of the setup flow (`DenonSetup`, `denon_flow`)     |
| `setup/pages.rs`         | The own pages of the setup flow and the options of a receiver         |
| `setup/network.rs`       | What the setup asks the receivers on the network (`Network`)          |
| `setup/host.rs`          | The requests of the setup flow to the device manager (`ManagerHost`)  |
| `driver/manager.rs`      | The device manager                                                    |
| `driver/link.rs`         | The link of one device actor to its device in `ucr-integration`       |
| `driver/release_gate.rs` | Who tells the actor that a standby ended before it was seen           |
| `driver/handlers.rs`     | The command handlers of the entities                                  |
| `driver/entity_set.rs`   | Entities of one receiver in `ucr-integration`: add, remove, redefine  |
| `driver/position.rs`     | The position pre-filter of the media player                           |
| `device/mod.rs`          | `DeviceMsg`, `DeviceAddr`, `DeviceStatus`, `DeviceEvent`              |
| `device/actor/`          | `DenonActor`, see below                                               |
| `device/state.rs`        | `Dirty`, the groups of changed receiver state                         |
| `device/commands.rs`     | The run of an entity command on a receiver                            |
| `device/discovery.rs`    | The search for receivers on the network, and the connect to them      |
| `device/heos.rs`         | The HEOS player of a receiver                                         |
| `entities/`              | The entities: ids, definitions, attributes and command mapping        |
| `test_support.rs`        | Tests only: the fake receiver, the wait helpers and `TestDriver`      |
| `wait_limit_tests.rs`    | Tests only: checks that the waits of the tests use `WAIT_LIMIT`       |

The files of `device/actor/`:

| File             | What it holds                                                         |
|------------------|-----------------------------------------------------------------------|
| `mod.rs`         | The actor for one receiver (`DenonActor`) and its loop                |
| `ctx.rs`         | The context of the actor: its futures, timers and streams             |
| `connect.rs`     | Connect, reconnect, look up and close of the receiver connection      |
| `command.rs`     | Commands and remote runs: wait, send and send again                   |
| `config.rs`      | The values of the receiver that are saved in the configuration        |
| `heos_player.rs` | The HEOS link of the receiver: player state, position and commands    |
| `probe.rs`       | The probe of the values that the receiver has, for actor and setup    |
| `state.rs`       | State changes of the receiver, entity updates, HTTP poll, signal reads |

### Build features

The cargo features of the driver are in `Cargo.toml`.

- `mdns` (default) turns on the mDNS announcement of `ucr-integration` (its feature `mdns`). A
  Remote finds a driver on a computer with it. The build for the Remote is made without it.
- `sensitive-logs` turns on `denon-marantz/sensitive-logs`: trace logs with the full telnet and
  HEOS lines. They can hold titles and account names. It is only for tests and never part of a
  release.
- `Cargo.toml` turns on the features `mdns`, `serde`, `heos` and `https` of `denon-marantz`. It
  uses `ucr-integration` without its default features, with `logging`.

### Files on disk

`config.json` is in the configuration folder (`ucr_integration::config::config_dir`, read in
`main.rs`). `README.md` ("Run on a computer") lists the files for a user.

- `config.json` holds the receivers. `open_devices` in `config_store.rs` opens it in a
  `DeviceStore` of `ucr-integration`. A missing file gives an empty list. `ucr-integration`
  writes the file.
- `config_store` checks each stored receiver. Only a receiver without a valid `id` refuses the
  file or a backup. Another value that cannot be used takes its default or is dropped, with a
  warning in the log. Fields that the driver does not know are kept.
- A `config.json` that cannot be read, or that has a receiver that the driver refuses, is moved
  to `config.json.bad-<UTC time>` (`bad_path`). So the next save does not overwrite it. The list
  then starts empty. A name that is taken gets `-1`, `-2` and so on. Only the newest 3 moved files
  are kept (`BAD_KEEP`).
- `log_level.json` holds a log level that was chosen in the setup. `ucr-integration` reads and
  writes it.
- Four files are compiled into the driver and are not read from disk: `resources/driver.json`
  (the driver metadata, `configuration.rs`), `resources/commands.tsv` and
  `resources/remote_ui.json` (see [Entities](#entities)), and `locales/en_US.json`
  (`setup/mod.rs`).

## Setup

The setup adds and changes the receivers. It runs on `DeviceSetupFlow` of `ucr-integration`, so
the driver has only the receiver steps.

The flow is `denon_flow` in `setup/mod.rs`.
`ucr-integration` shows the menu, the advanced setup, the address page, the "not found" pages,
the choice of the found receivers and of a configured receiver, the backup, the restore and the
log level (`log_level`, in the advanced setup), and writes the receivers to the
`DeviceStore`. `DenonSetup` adds what is special for the receivers:

- `discover` searches the network, or asks the receiver at the address that the user entered.
- `pair` asks for the options of the chosen receiver on the page after the choice, reads the
  receiver again (`identify`), and probes it. A failed read ends the setup with an error.
- The own menu action _Configure a receiver_ (`configure_device`) shows the options of a
  configured receiver. In the advanced setup it also has the address. It first asks the receiver
  for Dirac, and for the tuner when it was never set (`Receivers::detect` in
  `setup/network.rs`).

### Address

A new host name is resolved before the save. A new IP address is checked before the save: if
another receiver answers there, the page shows again with an error.

### Probe

A probe asks a receiver which values it has.

- With telnet, a new receiver is probed before the save. The probe finds the values that the
  receiver does not have. _Configure a receiver_ probes again when telnet is on and _Check again
  which settings the receiver has_ is on.
- A configured receiver is probed through its device actor (`ProbeNow`, through the manager).
  The setup opens its own connection only when the actor wants no telnet connection (HTTP
  mode, or not connected and no Remote uses the receiver), or when the receiver has no actor
  (see [Panics](#panics)). The result goes to the
  store with the receiver, and the actor gets it with `UpdateConfig`.
- With the main zone off, a page asks to turn the receiver on. Then the setup probes again, or
  saves without a probe when the user skips it.
- Another probe error saves without a probe: the actor probes later.

### What a setup stores

A setup must not undo what the actor stored while the setup ran.

- `merge` keeps the values that the actor stored while the setup ran.
- A first setup and a reset replace all receivers, but only when the setup ends with a
  receiver. A restore always replaces all receivers.
- What the manager does after the store changed is in [Device manager](#device-manager).

## Device connection

A receiver connects while a Remote uses it or a command needs it. The state is `DeviceStatus`
in `device/mod.rs`, changed by `DenonActor` in `device/actor/`.

```mermaid
stateDiagram-v2
    [*] --> Disconnected
    Disconnected --> Connecting: Connect, command, reconnect timer
    Connecting --> Connected: started (on_connected)
    Connecting --> Disconnected: failed, not found [reconnect timer]
    Connecting --> Connecting: failed, not found after a Connect while it ran [unavailable, connect starts again]
    Connecting --> Disconnected: Disconnect
    Connected --> Disconnected: Disconnect [waits up to 2 s for a running command]
    Connected --> Connecting: 3 failed HTTP reads (HTTP mode, or telnet down)
    Connected --> Connecting: setup change (address, telnet, signal time) or missing sources cleared
    Connected --> Connecting: type, AppCommand port or read method changed
    Connected --> Disconnected: another receiver answers [unavailable, look-up starts at once]
    Connected --> Connecting: start cannot connect to the web interface on the stored port
```

### Connect at once

Each change from `Connected` to `Connecting` closes the connection and connects again at once
(`reconnect_now`). The status goes to `Connecting`, so the link keeps the shown connection. If
the receiver answered, the entities keep their state through this connect. Only if it fails do
they become unavailable. The next connect then waits for the reconnect timer, unless a
`Connect` came during this one (see [Reconnect](#reconnect)). After failed HTTP reads, the
entities are unavailable already.

### Reconnect

After a failed connect the actor tries again, fast at first.

- Reconnect timer: the `RetryPolicy` of `ucr-integration` with a longest wait of 5 s
  (`retry_policy` in `device/actor/connect.rs`). 0.5 s after the first failed try,
  doubled for each further one, at most 5 s, shortened at random by up to a fifth. The wait
  counts from the start of the connect that failed, and is at least 50 ms. The timer runs only
  while the receiver is wanted.
- These reset the number of tries: a `Connect` or a command that starts a connect, a `Connect`
  while a connect runs, a connect that works, and each connect at once (`reconnect_now`), also
  without a connection: a setup change during the reconnect wait or during a running connect.
- A command for a receiver that is not connected starts a connect. After a failed connect, a
  command is not sent, does not wait and does not start a connect. This holds during the
  reconnect wait and during the next tries. A connect that a command started gets reconnect
  tries too. They end only at a `Disconnect`.
- A `Connect` during the reconnect wait connects at once. Commands wait for this connect.
- A `Connect` while a connect runs is in
  [A failed connect that is tried again at once](#a-failed-connect-that-is-tried-again-at-once).
- A setup change also restarts a running connect or a reconnect wait.

#### A failed connect that is tried again at once

A `Connect` can come while a connect runs, for example after the Remote woke. Commands wait for
this connect. If it fails or does not find the receiver, the entities become unavailable and the
next connect starts at once: the Remote wants the receiver now, so the actor does not wait for
the timer. A command does not do this.

The close of such a failed connect (`CloseKind::ConnectRetry`,
[ADR 0072](adr/0072-the-close-of-a-failed-connect-that-is-retried-at-once-keeps-what-waits.md))
keeps what has sent nothing and still waits. No connection existed, so no run sends at this
close.

| At the close | What happens |
|---|---|
| A remote run that waits for the connect | It waits for the next connect, until the deadline of its command. |
| A hold whose first send still waits (for the connect or for the command before it) | It is sent on the next connection when that connect works, and repeats until its release. It waits for one more connect only. |
| A single command that waits for the connect | It is sent on the next connection. It waits for one more connect only. |
| A repeat on the receiver of the failed connect | It ends (`stop_sends`). |
| A hold whose first send went to the receiver of the failed connect | It does not repeat (`HeldRepeat::ended`). |

"One more connect only": if the next connect fails too and is tried again at once, the hold or
the single command is not sent and its answer is `Timeout`.

### Look-up

A connect that fails with the stored values looks the receiver up.

- A connect with a stored address and stored receiver values uses them. If that fails, the
  receiver is looked up: first at the stored address, then at the addresses of its host name,
  then on the network by its ids.
- When another receiver answers at the address, the entities become unavailable at once: they
  show values of that receiver. The connects look the receiver up until one works.
- When missing sources are stored, new receiver values with a proven receiver type clear them,
  and the actor connects again.
- A start that cannot connect to the web interface on the stored port removes the port and
  connects again, so that `denon-marantz` looks for the port.

### HTTP mode and telnet

HTTP mode is the connection mode of the setup without telnet (_Use HTTP connection_). The actor
reads the state over HTTP when it has no telnet link: in HTTP mode, and in telnet mode while
the telnet link is lost.

- In HTTP mode the actor reads the state over HTTP every 10 s.
- A lost telnet link does not change the status. The actor then reads the state over HTTP at
  once and every 10 s, until telnet is back.
- `denon-marantz` opens a lost telnet link again, with the waits of its defaults
  (`TelnetConfig::reconnect_min` and `reconnect_max`). `telnet_config` sets
  `TelnetConfig::stable_after` to `TELNET_KEEP_ALIVE` (10 s): a connection that ends sooner has
  not shown that the link works. The rustdoc of `stable_after` in `denon-marantz` says what
  such a connection does to the waits. After a network restart, a receiver can accept and reset
  connections for a while, so telnet can come back later than with the default of
  `denon-marantz`
  ([ADR 0050](adr/0050-receiver-timing-comes-from-the-library-with-a-stable-telnet-time.md)).
- A `Connect` to a live receiver in telnet mode, while the telnet status of `denon-marantz` is
  not connected, ends the wait before the next telnet try (`wake_telnet`). While `keep_telnet`
  runs, the actor wakes it, and the doc of `keep_telnet` gives the rules. Else the actor calls
  `Avr::telnet_connect`, and the rustdoc of that call in `denon-marantz` says when the next try
  comes. A link that died but that `denon-marantz` has not seen as lost still counts as
  connected: the wake does nothing, and the keep-alive finds the loss. In HTTP mode the wake
  does nothing.
  The wake matters when the actor stayed connected, for example for a second Remote that was
  awake.

### Disconnect and close

What the entities show after a connection ends depends on why it ended.

- Dropping the last `Arc<Avr>` closes telnet and HEOS gracefully in the background, up to 1 s
  each, while the runtime runs. `denon-marantz` does this. It is the same for the connection of
  the actor and for the own connection of the setup probe.
- At driver exit, open connections to the receiver are not closed gracefully.
- After a `Disconnect` that came while the receiver answered, the entities keep their state
  until the next connect. A change from `Connected` to `Connecting` keeps it the same way, until
  that connect ends.
- Otherwise the entities become unavailable when the receiver does not answer on telnet or
  HTTP, or the connection is lost.

### Connection in `ucr-integration`

The link (`DeviceLink` in `driver/link.rs`) connects the actor while a Remote uses the receiver,
and shows the status of the actor as the connection of the device.

- `ucr-integration` tells each link whether a Remote uses its receiver (`Wanted`): a Remote that
  is connected, not in standby, did not send `disconnect`, and subscribed at least one entity of
  the receiver.
- `DeviceLink` connects the actor when a Remote starts to use the receiver, and disconnects it
  when no Remote uses it.
- `DeviceLink` sends the changes of the actor to the entities, and the status of the actor as
  the connection of the device.

### Release gate

A standby of the Remote that ended before the link saw it gets its own message, `StandbyEnded`.
It must reach the actor before the command of the press that woke the Remote, and the release
gate makes sure of this.

- The link counts each time the receiver stops being used (`Wanted::released`), also when a
  Remote uses it again before the link looks. This happens when the driver is suspended with
  the Remote: after the resume, the link finds the standby and its end together. The link then
  sends one `StandbyEnded` in place of `Disconnect` and `Connect`, and `RefreshPosition` when
  the actor is connected. The actor ends the remote runs that send and the repeat of a held
  button (`stop_sends`), keeps the commands and remote runs that wait for the connect or for the
  command before them, closes nothing, counts no disconnect, and then does what `Connect` does
  ([ADR 0071](adr/0071-a-standby-that-ended-before-the-link-saw-it-ends-the-runs-that-send.md)).
  A release before the `Connect` of the link disconnects nothing.
- The command handlers run on another task than the link, so the press that woke the Remote can
  reach the actor before the link looks. A `StandbyEnded` after that press would end its run
  after the first step. The link and the handlers of a receiver share a release gate
  (`ReleaseGate` in `driver/release_gate.rs`, kept in `Entities`): the first of them that finds
  a release with the receiver wanted takes it and sends `StandbyEnded`, a handler before its
  command and while it holds the gate. The link then sends no second `StandbyEnded`; it still
  sends `RefreshPosition` when the actor is connected. A handler takes no release while the
  receiver is not wanted: the link sends `Disconnect` for it. The link takes the releases of
  the gate as seen at a `Disconnect` and at a wake while it has no open `Connect`, which is also
  its start
  ([ADR 0073](adr/0073-the-command-that-finds-the-end-of-a-standby-first-sends-standbyended-before-itself.md)).

## Entities

`entities/` builds the entities of one receiver. Each receiver has a media player and a remote,
and the selects (`SelectKind`), sensors (`SensorKind`), switches (`SwitchKind`) and numbers
(`NumberKind`) that a receiver with its configuration has (`EntityKind::all`).

Each kind module has `entity`, which builds the entity for `ucr-integration`.
`driver/entity_set.rs` calls it when it adds or redefines an entity.

The files of `entities/`:

- `mod.rs`: the entity kinds and ids (`media_player.<key>`, `remote.<key>` and
  `<type>.<kind>.<key>` for the other kinds), `View`, and `change`, which builds the attributes
  of an entity that shows a marked group, see [State changes](#state-changes).
- `media_player.rs`: the entity with its features and simple commands, `attributes`, and
  `parse`, which maps a command to an `Action`. `parse_held` maps a held button.
- `remote.rs`: the entity with its simple commands, button mapping and UI pages, and `parse`,
  which gives a `RemoteRun`. `parse_held` maps a held button. The button mapping and the UI
  pages come from `resources/remote_ui.json`, which is compiled in. The file has the pages for
  Denon and for Marantz. `pages_for` leaves out the buttons of commands that the receiver does
  not have, and a page without buttons.
- `select.rs`: the entity, `attributes`, `parse`, which gives a `SelectOp`, and
  `select_option`.
- `sensor.rs`: the entity and `attributes`. A sensor has no commands.
- `switch.rs`: the entity, `parse`, which gives a `SwitchOp`, and `command`.
- `number.rs`: the entity, `attributes`, `parse`, which gives a `NumberOp`, and `command`.
- `simple_commands.rs`: the simple commands of the media player and the remote entity. The
  table is `resources/commands.tsv`, which is compiled in: name, protocol, brand, the text for
  telnet and, if only some receivers have the command, the feature. `supported` gives the names
  of the commands that a receiver has, and both entities list them. `simple_commands/typed.rs`
  has the simple commands that use the typed calls of `denon-marantz`.
- `speakers.rs`: the rule for speaker settings on a receiver with Dirac Live, see
  [Dirac Live](#dirac-live).
- `command/mod.rs`: `EntityCommand::parse`, which the command handlers call. It gives a
  `DeviceOp` for the device actor. What the actor does with it is in
  [Entity command](#entity-command).
- `tools/remote-sim` also reads `resources/commands.tsv` and `resources/remote_ui.json` for its
  checks.

## Entity command

This part follows a command from the Remote to the receiver.

The handler answers a command right after the parse, and the actor runs it in the background:
all entities of a receiver share one command lane in `ucr-integration` (see [Terms](#terms)).

```mermaid
sequenceDiagram
    participant R as Remote
    participant I as ucr-integration
    participant H as Command handler
    participant D as DenonActor
    participant L as denon-marantz
    participant K as DeviceLink

    R->>I: entity_command
    I->>H: command
    H->>H: parse
    H->>D: Command (deadline 9 s)
    H-->>I: OK or parse error
    I-->>R: result
    D->>D: connect if needed
    D->>D: wait for the connect and the commands before it
    D->>L: commands::run (telnet or HTTP)
    L-->>D: Ok or error (logged)
    L->>D: Change
    D->>K: DeviceEvent::Changes
    K->>I: entity update
    I->>R: entity_change
```

### Answers

A command that the user can send again is answered OK, and the log has the reason
([ADR 0017](adr/0017-answer-ok-when-the-user-can-send-again.md)). The reason for this rule: the
Remote shows an error that the user must close for each answer that is not OK, and the user
must be able to press again without closing it first.

- The command handler (`driver/handlers.rs`) parses the command first. A refused command is
  answered at once (OK when the user can send it again, see below), reaches no actor and starts
  no connect. A command for an actor that has stopped answers 503.
- The handler answers right after the parse and does not wait for the result: a handler that
  waits for a slow receiver would hold the next command in the command lane. The actor logs
  each error.
- An error that the user can send again (`ServiceError::answers_ok`) answers OK: blocked, not
  connected, service unavailable, timeout or too many commands waiting. The log has the reason.
- When a handler finds the end of a standby before the link does, it sends `StandbyEnded` to
  the actor before its command (the release gate, see [Release gate](#release-gate)).

### Queue

A command waits in the actor for the connect and for the commands before it, but not for long.

- The wait for the connect and the commands before it ends 1 s before the deadline. Then
  nothing is sent, and the log has a line.
- `ucr-integration` does not hold a command while the receiver connects:
  `configuration::builder` sets its `connect_wait` to zero. The actor waits for the connect.
- At most 8 commands of a receiver wait for the connect or the commands before them
  (`MAX_WAITING_CMDS`), so that a burst of key presses is not sent late. A further command or
  the start of a hold is dropped before a connect starts and does not end the runs. It answers
  OK, and the log has a warning. HEOS commands, remote commands with more than one step and the
  release or stop of a hold are not counted and never dropped.
- A command that does not read the receiver state does not wait for the end of the connect. It
  is sent when the running connect has a receiver that takes commands.

### Send again

A command that was surely not sent (no receiver yet, or `denon-marantz` answers
`NotConnected`) is sent once more (`send_again`).

### Dirac Live

A command that changes a speaker setting is not sent while a Dirac Live filter is active or not
known
([ADR 0061](adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md)).

- For a receiver with Dirac Live, a command that changes a speaker setting is blocked in each
  of these cases (`speakers::check`,
  [ADR 0061](adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md)):
  - The state has a selected Dirac Live filter.
  - The state has no filter yet.
  - Telnet is not open.
  - The filter of the state can be old: the filter mark is set (`speakers::FilterMark`).
- The filter mark is set at these points, and stays until the receiver answers a new filter
  query:
  - A speaker preset change.
  - A filter slot that the driver selects.
  - A telnet reconnect.
  - A main zone power on after the start of a connection.
  - A command of the driver after the start that can turn the main zone on
    (`commands::action_marks_filter` for the media player and the remote entity,
    `select::select_option` for the select entity).

  [ADR 0062](adr/0062-when-the-selected-dirac-live-filter-counts-as-not-known.md),
  [ADR 0066](adr/0066-the-points-that-set-the-filter-mark-hold-for-every-entity.md) and
  [ADR 0070](adr/0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md) have
  the full list.
- `denon-marantz` decides which command changes a speaker setting (`changes_speaker_setting` of
  `denon_marantz::proto::telnet` for a text and of `Command` for a typed command), and which
  text selects a speaker preset or a filter slot (`selects_speaker_preset`,
  `selects_dirac_slot`), turns the main zone on or selects its source (`turns_main_zone_on`,
  `selects_main_source`). `speaker_text.rs`, which `tools/remote-sim` also builds, splits a
  text of the command table into its commands for it.
- The paths are the switches (`switch::command`), the numbers (`number::command`), the simple
  commands (`commands::simple_run`), their toggles (`commands::checked_toggle`) and text of the
  user (`commands::action_run`).
- The log line of this refusal is at info level: the reason of a command that is not possible
  is a `BlockReason` (`errors.rs`), and its variant gives the level (`BlockReason::level`,
  [ADR 0065](adr/0065-a-command-that-is-not-possible-carries-a-typed-reason.md)).
- The filter is asked again when the main zone goes on, and after a command while the filter of
  the state can be old (`DenonActor::read_old_filter`). A power on during the start of a
  connection asks only while the state has no filter or the filter of the state can be old, and
  it does not mark the filter as old.

### Long runs

A remote command with more than one step runs in the background, and other events can end it.

- Any new command that can be sent, a `Disconnect` (standby of the Remote) or a closed
  connection ends the run.
- A `StandbyEnded` (a standby that ended before the link saw it) ends the run only when it sends
  already: a run that waits for the connect or for the command before it is kept and sent. The
  run of the press that woke the Remote comes after the `StandbyEnded` (the release gate), so
  it is sent in full.
- A failed connect that the driver tries again at once, because a Remote asked for the receiver
  during it, does not end a run that waits for the connect, see
  [A failed connect that is tried again at once](#a-failed-connect-that-is-tried-again-at-once).
- A command past its deadline does not end the run.
- Without press-and-hold, `stop_send` is not supported.

### Press-and-hold

A held button of the Remote comes as one hold and one release. The actor repeats a command that
has a pace until the release.

- Press-and-hold is off by default. `UC_PRESS_AND_HOLD` (`1` or `true`), read once at the start,
  turns it on: the remote entity and the media player then have the feature `press_and_hold`,
  and `ucr-integration` sends a held button as one hold and, when the hold ends, one release. A
  `stop_send` for the remote entity while nothing is held is a stop. The handler sends the three
  to the device actor. `ucr-integration` answers a `stop_send` for the media player that matches
  no hold of the media player with OK itself, and it ends nothing. A hold of one entity ends the
  hold of the other entity of the receiver: `ucr-integration` sends the release first.
- A hold of the remote entity and a hold of the media player parse to the same operation
  (`remote::parse_held`, `media_player::parse_held`), so the device actor has one hold path.
- A hold is a command of one step. Its run has a pace (`hold_pace`) when the command repeats:
  volume up and down, the cursor keys and each entry of the command table whose receiver text
  ends with ` UP` or ` DOWN` and that is not a toggle (`Entry::is_level_step`, 108 entries).
  Each other command is a tap, and its release does nothing. A hold that the parse refuses
  gets the error of its tap and does not reach the actor.
- The release of a refused or dropped hold still reaches the actor and ends the runs that
  started before the hold, as a new command does. A refused or dropped tap does not end them.
- The first send of a hold runs as any other command. When it worked, the actor starts the
  repeat (`commands::repeat_action`): it sends the action again, each send one pace after the
  start of the one before and only after that one ended, with the command lock for each send
  only. The pace is `hold_pace` per receiver step (`repeat_pace`): a volume command with the
  1 dB step sends two receiver steps, so its repeats are twice `hold_pace` apart.
- The repeat goes to the receiver that `target` gives when the first send ends. Before the start
  ends, volume and cursor steps go to the receiver of the running connect. When the start works
  with that receiver, it becomes the live receiver and the repeat goes on. When another receiver
  replaces it, or the start ends with another receiver, the actor sends `early_end` and the
  repeat ends.
- While a hold repeats, the reads of `denon-marantz` wait. An HTTP read waits while an HTTP
  command waits or runs, and for `background_pause` (250 ms) after it. A telnet query waits the
  same pause after a telnet command. Each pace of a hold is shorter than 250 ms, so these reads
  wait until the hold ends. In the two points below, `background_pause`, `start_with`,
  `all_synced` and `basic_synced` are names of `denon-marantz`. `Stall`, `after_start` and
  `TELNET_WAIT` are names of the driver in `device/discovery.rs`.
  - `start_with` opens telnet only after its first HTTP read, so the sends before go over HTTP.
    That read, and with it the connect, waits until the hold ends. A connect with a `Stall`
    limit starts again on the same receiver, which does not end the repeat.
  - After the connect, the sends go over telnet when it is open. With telnet, the queries of the
    start wait (`all_synced` in `after_start`), and `TELNET_WAIT` bounds that wait. In HTTP mode,
    the HTTP reads of the start wait (`basic_synced`), until the hold ends.
- The release and the stop are answered OK at once. `stop_runs` ends the runs and the repeat at
  a new command, the release, the stop, a `Disconnect` (also at standby) and a close of the
  connection, but not the close of a failed connect that the driver tries again at once
  (`CloseKind::ConnectRetry`). A run or a repeat also ends after a send that fails. A hold that
  ends before its first send ended sends no repeat.
- `stop_sends` ends the runs that send and the repeat at a `StandbyEnded`. A hold that has not
  ended its first send at the `StandbyEnded` is kept with its repeat: it is sent and repeats
  until its release. `ucr-integration` sends the release of a hold from before the standby. The
  hold that woke the Remote comes after the `StandbyEnded` (the release gate), so its repeat
  goes on.
- `stop_sends` also ends the repeat at the close of a failed connect that the driver tries again
  at once. What a hold does at this close is in the table of
  [A failed connect that is tried again at once](#a-failed-connect-that-is-tried-again-at-once).

### HEOS commands

Play, pause, stop, next, previous, repeat and shuffle go to HEOS while the media player shows
HEOS. The `repeat` and `shuffle` features of the media player use the same test
(`denon_marantz::heos_in_use`), see [Media player features](#media-player-features).

## State changes

This part follows a change from the receiver to the Remote.

```mermaid
sequenceDiagram
    participant L as denon-marantz
    participant D as DenonActor
    participant K as DeviceLink
    participant I as ucr-integration
    participant R as Remote

    L->>D: Change
    D->>D: mark the groups of the change (Dirty)
    D->>D: collect changes for 50 ms (EMIT_DELAY)
    D->>D: build the attributes (entities::change)
    D->>K: DeviceEvent::Changes
    K->>K: leave out the values equal to the known ones (apply)
    K->>K: position pre-filter (media player only)
    K->>I: entity update
    I->>R: entity_change
```

- `denon-marantz` sends a `Change` for each changed receiver value. HEOS sends its own changes.
- Each change marks its state groups in a set (`Dirty` in `device/state.rs`). A setting
  that no entity shows marks nothing. The power of the main zone, a new connection status, lost
  changes and a configuration change that can change the entities mark all groups
  ([ADR 0058](adr/0058-entities-are-built-from-dirty-groups.md)).
- The actor collects changes for 50 ms (`EMIT_DELAY`). Then it builds the attributes of the
  entities that show a marked group, from the `State` of `denon-marantz` (`View`,
  `entities::change`). The media player and the selects build their lists only when a group of
  the list is marked.
- The actor sends typed attributes (`entities::Change`). The link keeps the last value of each
  attribute (`Known`), without the position pair of the media player, and gives
  `ucr-integration` only the changed ones. A volume or mute that is not known is left out.
  `ucr-integration` sends an `entity_change` to the Remotes. What goes out for the position of
  the media player is in [Position](#position).
- `ucr-integration` keeps the entity states, answers `get_entity_states`, and sends the
  changes that a Remote in standby missed when it wakes up.
- A select, sensor or number has a `state` besides its value. As with its value, the link
  sends the state only when it changes: `apply` in `driver/link.rs` leaves out each value
  that is the same as the known one (`drop_same`). The state shows only if the receiver answers.
  A switch has only its state.
- When the set of entities of the receiver changed (an entity was added or removed), the link
  forgets the known attributes of the kinds that are gone. Then the link asks the actor for all
  entities (`DeviceMsg::SendAll`).

### Start of a connection

The answers of the start take some seconds. Until they are in, the link keeps a known value
where a send has none.

- After a connect, the actor sends all entities at once. The answers of the start take some
  seconds (`StartSynced`, or the end of the page reads without telnet). Until they are in, the
  actor marks its sends (`start_pending`) while the entities are available and the main zone
  is on.
  - For a marked send, the link keeps a known value (`Known` in `driver/link.rs`) when the
    send has none for it (`Attributes::keep_known` in `entities/`): an empty select option or
    option list, an empty sensor value with its unit, the switch state `UNKNOWN`, a number
    without a value, an empty sound mode or sound mode list, and an empty title, artist, album
    or image of the media player, or a title equal to the source, while the source is the same.
    So after a standby of the Remote, an entity keeps its value until the receiver gives the
    new one.
  - While the main zone is on and plays network audio, and HEOS has given no play state yet,
    the media player send has no `state` (`View::play_state_pending` in `entities/mod.rs`):
    the link keeps its state. This needs the state of a main zone that is on in the link: the
    last media player state that the actor sent is `ON`, `PLAYING`, `PAUSED`
    or `BUFFERING` (`DenonActor::player_state_sent`). So the first send of a new actor has the
    state, and so does a power on after a wake-up with the main zone off. The state is held
    only until the first media player send of the connection with a state, a media command
    that worked (`track_pause`), or the end of the start (`DenonActor::hold_play_state`).
    After that, each media player send of the connection has its state.
  - An entity that gets the state `UNAVAILABLE` takes all values of the send.
  - While the main zone is not on, no send is marked: most values are empty by rule then, and
    a switch or number without a value loses its value too.
  - The center level, dialog control, LFE level and bass sync are asked once after the start
    (`LATE_QUERIES`, `read_late_values` in `device/discovery.rs`), and the actor does not
    wait for the answers: a receiver may never answer one of them. So a new connection has no
    value for them when the start ends. A send with the sound settings has the mark `keep_late`
    while the entities are available, also after the start and while the main zone is in
    standby: the link then keeps the known value of these four numbers when the send has none
    ([ADR 0060](adr/0060-a-value-that-a-receiver-may-never-answer-is-asked-after-the-start.md)).
  - When the answers are in, or after 30 s (`START_ANSWER_LIMIT`), the actor sends all entities
    without the mark `start_pending`.
- With HEOS, while the main zone is on and plays network audio, the first send waits until HEOS
  has the play mode, the last value that HEOS gives. It waits 1 s at most (`FIRST_EMIT_LIMIT`).
  After a failed HEOS connect, the wait goes on only if the next try of `denon-marantz`
  (`Avr::heos_next_try`) comes before this limit. Right after wake-up, the network can be not
  ready: `denon-marantz` tries a receiver that is unreachable or whose host name is not resolved
  again every 50 ms for 3 s after the start, so the wait goes on (`heos_retry_in_time` in
  `device/actor/heos_player.rs`). A change to network audio in this time makes the next sends
  wait too, unless a wait has ended before. The end of the wait sends all entities.

### Media player features

The media player lists the `repeat` and `shuffle` features only while HEOS is in use, so the
Remote shows the two buttons only while they work
([ADR 0074](adr/0074-the-repeat-and-shuffle-features-follow-heos.md)).

- Each send that reads the media groups of the media player (`send_groups`,
  `media_player::reads_media`) checks whether the media player must list the `repeat` and
  `shuffle` features. A send of only the volume or the mute does not check. The rule
  (`media_player::lists_repeat_shuffle`) has three answers:
  - List them: HEOS is in use (`denon_marantz::heos_in_use`).
  - Do not list them: the receiver has no HEOS, the main zone is not on, its source is not
    network audio, or HEOS is not in use.
  - Not known: the actor has no connection to the receiver, the power or the source of the main
    zone is not known, there is no HEOS player state, or HEOS has not given the play mode yet.

  A known answer that differs from the value of the actor changes that value. The actor then
  writes the info line `media player features: repeat and shuffle on` (or `off`) and sends the
  report to the manager. An answer that is not known changes nothing: the media player keeps
  the two features as they are, for example over a standby of the Remote.
- The actor reports each change of this value to the manager (`ActorReport::RepeatShuffle`), on
  the channel of the found values. The manager keeps the value for the receiver
  (`Device::repeat_shuffle`) and gives the media player its new definition
  (`entity_set::redefine_media_player`). The manager drops a report of an actor that is not the
  running one. A receiver that is added starts without the two features. A new actor after a
  panic starts with the value of the manager (`ActorStart::repeat_shuffle`). Only the manager
  sends entity definitions.
- A sync of the entities (see [Device manager](#device-manager)) builds the media player with
  the `repeat` and `shuffle` value of the manager, so a sync does not change these two features.
- The commands repeat and shuffle go to HEOS with the same test, see
  [HEOS commands](#heos-commands).

### Position

The Remote counts the position itself while playing, so the driver sends a position pair only
when it gives the Remote something new.

- A `media_position` of the media player goes out with its `media_position_updated_at`. The
  Remote counts on from this pair while playing, so it can show another position than the actor
  sent last.
- Without a position, no time is sent, and the Remote keeps its pair, unless the state becomes
  `PLAYING` (see `restamp` below).
- Each send of the media player has the position at the time of the send, in whole seconds
  rounded down: while HEOS plays, it counts on from the last position that HEOS reported
  (`position_now` in `device/actor/heos_player.rs`).
- The actor gives the time of this pair. While HEOS plays, it is the moment at which HEOS was at
  that whole second (always in the last second, or the moment at which HEOS reached the length
  in whole seconds). While HEOS is paused, it is the time of the HEOS position. The actor keeps
  the wall-clock time of each HEOS position for this. So all sends in the same second have the
  same pair.
- The position pre-filter of the link (`PositionFilter` in `driver/position.rs`) drops a pair
  that gives the Remotes nothing new (`same_position`). The last three rows of the table hold
  only with a known state, and when the state and the length of the send are the known ones.

  | Case | A pair gives the Remotes nothing new when |
  |---|---|
  | Each state | It is equal to the sent pair. |
  | `PLAYING` with a length (the Remote counts on) | It starts at the same time as the sent pair: time minus position is the same. |
  | Not counted on: a state that is not `PLAYING`, or a length of 0 or no length | It has the sent position, with or without a time. |
  | `PLAYING` with a length of 0 or no length | Also when it has the same start as the sent pair, as the actor sends for a live station. |

  So while HEOS plays, only a new start goes out, for example after a jump, a new song or a new
  sample.
- When the state becomes `PLAYING` and the send has no position, the sent position goes out with
  the time of now (`restamp`): the Remote did not count the sent pair on.
- A position without a time from the actor (for example the position 0 without HEOS) gets the
  time of now.
- When the wall clock moves by more than 0.5 s against the monotonic clock
  (`wall_clock_moved`), the actor takes the position again and sends it. A refresh
  (`RefreshPosition`) checks it too. The actor sends on its own only for a position that moved
  (`position_moved` in `device/actor/heos_player.rs`); between them, the Remote counts.
- At the start, `Attributes::keep_known` can take the position out with an unknown title: then
  the Remote keeps its pair, unless the state becomes `PLAYING`.
- When HEOS gives no position, the media player send has this position (`attributes` in
  `entities/media_player.rs`):
  - A new HEOS item gets the position 0 and the length 0: the Remote shows no progress bar
    until HEOS reports the position. This is also the case for a new item at a connect. An item
    with the same text as the last item with text that a media player send read from HEOS
    (song, station, album and artist, and both radio or both music) is not new: the picture and
    the ids can differ (`View::keep_position`, `same_shown_item`). Its position is left out,
    and the Remote keeps its pair, unless the state becomes `PLAYING` (`restamp`).
  - While HEOS is in use (`heos_in_use`) with an item without text, the position is left out.
    An item without text has no song, station, album or artist (`NowPlaying::has_text`);
    `denon-marantz` gives it as no item when it has no picture either. The last item with text
    stays the item to compare with. When HEOS reports a position for an item without text, it
    goes out with its length.
  - Without HEOS, for example when HEOS is stopped or another source plays, the position is 0.
  - After a send with the position 0 (another source, power off, HEOS stopped), the same item
    shows 0, with the time of the change to `PLAYING` (`restamp`), until HEOS gives the
    position (about 1 s).
- When a Remote starts to use the receiver (`Wanted::woken`: a wake-up, a `connect`, or a first
  subscribe), the link makes the pre-filter send the next pair (`forget_pair`) and asks a
  connected actor for the position of now (`RefreshPosition`). The Remote does not count on from
  an old time. The actor sends only while the main zone plays HEOS and HEOS gave a position
  (`heos_position`). Each new connection also makes the pre-filter send the next pair.

### Values for the configuration

What the actor learns from the receiver goes to the device manager as `ConfigChanged`: the
address, the receiver kind and ids, receiver values, probe results, missing sources, the form
of the tuner presets and the names of tuner presets and network favorites. The manager stores
it in `config.json` (see [Device manager](#device-manager)).

## Limits

This table has the counts, sizes and times that limit what the Remote, `config.json` or a fault
can make the driver do. The time limits of the connection are in
[Device connection](#device-connection). The limits of the connections to the
receiver are in the `denon-marantz` library, and the limits of the connection to the Remote are in
`ucr-integration`.

| Limit | Constant | Value | File |
|---|---|---|---|
| Entity commands of one receiver that wait for the connect or for the command before them | `MAX_WAITING_CMDS` | 8 | `device/actor/command.rs` |
| Deadline of an entity command, counted from its arrival | `COMMAND_LIMIT` | 9 s | `device/mod.rs` |
| Messages that the actor handles in a row before it polls its futures | `MAX_MESSAGES_IN_A_ROW` | 256 | `device/actor/mod.rs` |
| Commands in one sequence of the remote entity | `MAX_SEQUENCE` | 100 | `entities/remote.rs` |
| Presses of one sequence run (commands times repeat count) | `MAX_PRESSES` | 200 | `entities/remote.rs` |
| Repeat count of a remote command | `MAX_REPEAT` | 20 | `entities/remote.rs` |
| Pause between the commands of a remote command or sequence | `MAX_DELAY_MS` | 5000 ms | `entities/remote.rs` |
| Text that is sent to the receiver as it is | `MAX_RAW_LEN` | 28 characters | `entities/media_player.rs` |
| Address or host name of a receiver | `MAX_ADDRESS_LEN` | 253 bytes | `config_store.rs` |
| Name, id and serial number of a receiver | `MAX_TEXT_CHARS` | 100 characters | `config_store.rs` |
| Moved `config.json` files that are kept | `BAD_KEEP` | 3 | `config_store.rs` |
| Restarts of a receiver after a panic | `RESTARTS` in `RESTART_WINDOW` | 3 in 10 min | `panics.rs` |
| Text from the Remote in a log line or in an error answer | `REMOTE_TEXT_CHARS` | 100 characters | `logging.rs` |
| Error text in a log line or in an error answer | `ERROR_TEXT_CHARS` | 300 characters | `logging.rs` |

- A command beyond `MAX_WAITING_CMDS` is dropped and answers OK, see [Queue](#queue).
- A command that cannot be sent 1 s before its deadline is not sent, see [Queue](#queue).
- A sequence above `MAX_SEQUENCE` or `MAX_PRESSES` is refused. Nothing is sent.
- A repeat count or a pause above its limit is lowered to the limit.
- A text above `MAX_RAW_LEN` is not sent. The command is not supported (501).
- When `config.json` or a backup is read, a longer id refuses the receiver, a longer address is
  emptied, a longer host name is dropped and a longer name is cut, see `config_store.rs`.
- The oldest moved `config.json` file beyond `BAD_KEEP` is deleted.
- A panic after `RESTARTS` restarts leaves the receiver unreachable, see [Panics](#panics).
- A longer text in a log line or in an error answer is cut.

These channels have no size limit:

| Channel | Filled by | File |
|---|---|---|
| Events of an actor for its link (`DeviceEvent`) | The receiver: one event for the changes of a short time (`EMIT_DELAY`, 50 ms), and one for each change of the connection status | `device/mod.rs` |
| Reports of the actors for the device manager (`ActorReport`) | The receiver: a change of a stored value or of the `repeat` and `shuffle` features | `device/mod.rs` |
| Messages for an actor (`DeviceMsg`) | The Remote: commands and connection changes. The device manager, the setup, the link and the actor itself: a few for each connect, command or configuration change | `device/mod.rs` |
| Requests of the setup flow for the device manager (`HostRequest`) | The Remote: the steps of a setup | `setup/host.rs` |
| Panics of tasks for the device manager | The driver: one for each panic | `panics.rs` |

- The link passes the changes on to `ucr-integration`, which does not wait for a Remote: it
  closes the connection of a Remote that does not read its messages.
- The actor handles a message without a wait. A command that cannot be sent yet counts toward
  `MAX_WAITING_CMDS`.
