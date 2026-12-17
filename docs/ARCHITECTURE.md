# Architecture

How the driver works. The diagrams show the main paths only. The code is the reference.

## Components

```mermaid
flowchart LR
    remote["Remote Two/3<br/>(core)"]
    subgraph driver["uc-intg-denonmarantz"]
        ws["WebSocket server<br/>server/ws"]
        mdns["mDNS publish<br/>server/mdns.rs"]
        ctrl["Controller actor<br/>controller/*<br/>sessions, operation mode,<br/>setup, entity state cache"]
        store[("config.json, settings.json<br/>config_store.rs")]
        dev["DenonActor<br/>one per receiver<br/>device/actor/"]
        disc["Discovery, identify<br/>device/discovery.rs"]
        heos["HEOS player<br/>device/heos.rs"]
    end
    lib["denon-marantz library"]
    avr["Receiver<br/>telnet, HTTP, HEOS"]

    mdns -. "driver found" .-> remote
    remote <-- "WebSocket: requests, responses, events" --> ws
    ws <--> ctrl
    ctrl <--> store
    ctrl -- "Connect, Disconnect, Stop,<br/>Command, UpdateConfig,<br/>ProbeNow, StoreProbe" --> dev
    dev -- "DeviceEvent:<br/>Changes, Status, Config" --> ctrl
    ctrl -- "setup: find, identify, probe" --> disc
    dev -- "connect, look up" --> disc
    dev <--> heos
    dev <--> lib
    disc <--> lib
    heos <--> lib
    lib <--> avr
```

- `EntityKind` in `src/entities/mod.rs` lists the entities of a receiver: media player, remote,
  selects, sensors, switches and numbers. The entity id holds the device key.
- The controller connects a receiver when an awake Remote subscribed one of its entities
  (`update_connections`). It disconnects the receiver when no awake Remote uses it.
- A Remote is awake when it is not in standby and did not send `disconnect`.
- A command for a receiver that is not connected starts a connect, except after a failed connect
  (see [Device connection](#device-connection)).
- `config_store` writes the files on one background thread, so the actors do not wait for the
  disk.
- `logging` turns the debug log on and off from the setup. `RUST_LOG` overrides it.
- `tools/remote-sim` runs the driver against a simulated Remote for tests.

Stop: at SIGTERM, SIGINT or SIGQUIT (Ctrl-C on Windows), the driver tells each Remote connection
to close with the WebSocket close code 1001. It waits up to 2 s until each connection has queued
its close frame and told the controller that it left. Then it stops the server, which waits up to
3 s for its connections to end. A second signal ends the driver at once. The connections to the
receivers are not closed: they end with the process.

## Device manager and link (not used by main.rs yet)

The driver on `ucr-integration` is in `src/driver/`. `main.rs` does not use it yet: the actix
controller above runs the driver.

- `Manager` (`manager.rs`) follows the `DeviceStore`. Each receiver gets one `DenonActor`, one
  device in the library with its entities, and one `DeviceLink`, from when it is added until it
  is removed. A receiver with an empty id is skipped.
- A changed receiver keeps its actor: the actor gets `UpdateConfig`, and `entity_set::sync`
  adds, removes and redefines entities to match the new configuration.
- A removed receiver leaves the library first, then its link and its actor stop. So a command
  handler rarely meets a stopped actor; it answers 503.
- The actor sends found values (`ConfigChanged`) to the manager. The manager takes them, syncs
  the entities when the receiver can have other entities, and stores them.
- Found values that the actor sent before its newest `UpdateConfig` (an older version) count
  only in part: the names of the tuner presets and favorites, the form of the tuner presets, a
  newer probe and a higher reported quick select. The same holds in the store when another
  writer, for example a setup, changed the stored receiver after the manager read it: the new
  stored values win, in the store and then in memory. After a failed write, a found value is
  stored only when the actor finds it again, for example at the next start. A setup write or a
  later write of found values replaces it in memory.
- The manager answers the probes of the setup flow (`setup/host.rs`) through the actor, on a
  local task, so the manager does not wait.
- `DeviceLink` (`link.rs`) connects the actor when a Remote starts to use the receiver, and
  disconnects it when no Remote uses it. It sends the changes of the actor to the entities.

## Operation mode

The `operation_mode` state machine in `src/controller/mod.rs` (`rust_fsm`). Labels on the arrows
are the inputs. `[timer start]` and `[timer stop]` are the `SetupFlowTimer` and
`CancelSetupFlowTimer` outputs.

```mermaid
stateDiagram-v2
    [*] --> RequireSetup
    RequireSetup --> Running: ConfigurationAvailable
    RequireSetup --> RequireSetup: AbortSetup
    RequireSetup --> SetupFlow: SetupDriverRequest [timer start]
    Running --> SetupFlow: SetupDriverRequest [timer start]
    Running --> RequireSetup: AbortSetup
    SetupFlow --> WaitSetupUserData: RequestUserInput
    SetupFlow --> Running: Successful [timer stop]
    SetupFlow --> SetupError: SetupError [timer stop]
    SetupFlow --> RequireSetup: AbortSetup [timer stop]
    WaitSetupUserData --> SetupFlow: SetupUserData
    WaitSetupUserData --> SetupError: SetupError [timer stop]
    WaitSetupUserData --> RequireSetup: AbortSetup [timer stop]
    SetupError --> Running: ConfigurationAvailable
    SetupError --> RequireSetup: AbortSetup
    SetupError --> SetupFlow: SetupDriverRequest [timer start]
    SetupError --> SetupError: SetupError
```

- At start, `ConfigurationAvailable` comes when `config.json` has receivers.
- `AbortSetup` comes with the `abort_driver_setup` event, or when the Remote that started the
  setup closes its connection. Another Remote cannot continue or abort the setup.
- After an abort or a failed setup, the controller sends `ConfigurationAvailable` again when
  receivers are configured, so the mode goes back to `Running`.
- The configured receivers stay usable during a setup.
- When the setup timer ends (`UC_SETUP_TIMEOUT`, default 3600 s, 0 turns it off), the setup
  ends with `SetupError`.

## Setup pages

`SetupState` in `src/controller/handler/setup.rs` is the page that the setup waits for. Input
that is not valid shows the same page again with an error.

```mermaid
stateDiagram-v2
    state "Setup ends: Ok or error" as Done

    [*] --> RestoreChoice: first setup
    [*] --> ConfigMode: reconfigure

    RestoreChoice --> Restore: restore from backup
    RestoreChoice --> Discover: continue

    ConfigMode --> Discover: add, reset
    ConfigMode --> Configure: configure device
    ConfigMode --> Backup: backup
    ConfigMode --> Restore: restore
    ConfigMode --> Done: settings, remove

    Discover --> ChooseDevice: receivers found
    Discover --> Done: none found, discovery failed
    ChooseDevice --> DeviceOptions: more than one receiver to choose from
    ChooseDevice --> Done: receiver identified, probed, config saved
    DeviceOptions --> Done: receiver identified, probed, config saved
    ChooseDevice --> TurnOn: main zone off at the probe
    DeviceOptions --> TurnOn: main zone off at the probe
    Configure --> TurnOn: main zone off at the probe
    TurnOn --> TurnOn: main zone still off at the next probe
    TurnOn --> Done: probed or skipped, config saved
    Configure --> Done: config saved
    Restore --> Done: config saved
    Backup --> Done
    Done --> [*]
```

- `Discover` takes an optional address.
- With one receiver to choose from, `ChooseDevice` also shows its options. With more, the
  options of the chosen receiver come on the `DeviceOptions` page.
- The chosen receiver is read again (`identify_host`). A failed read ends the setup with an
  error.
- `Configure` first asks the receiver for Dirac, and for the tuner when it was never set
  (`Receivers::detect` in `src/setup/network.rs`).
- A new host name is resolved before the save. A new IP address is checked before the save: if
  another receiver answers there, the page shows again with an error.
- With telnet, a new receiver is probed before the save (`probe_and_save`). The probe finds the
  values that the receiver does not have.
- `Configure` probes again when telnet is on and _Check again which settings the receiver has_
  is on.
- A configured receiver is probed through its device actor (`ProbeNow`). The setup opens its own
  connection only when the actor is in HTTP mode, or is not connected and not asked to connect.
  The actor then gets the result with `StoreProbe`.
- If the actor waits for telnet and it does not come in time, the receiver is saved without a
  probe.
- With the main zone off, `TurnOn` asks to turn the receiver on. Then the setup probes again,
  or saves without a probe when the user skips it.
- Another probe error saves without a probe: the actor probes later.
- Every page that changes receivers writes `config.json` first (`apply_after_save`). If the
  write fails, nothing changes and the setup ends with an error.
- A first setup and `reset` replace all receivers, but only when the setup ends with a
  receiver. Restore always replaces all receivers.

## Device connection

`DeviceStatus` in `src/device/mod.rs`, changed by `DenonActor` in `src/device/actor/`.

```mermaid
stateDiagram-v2
    [*] --> Disconnected
    Disconnected --> Connecting: Connect, command, reconnect timer
    Connecting --> Connected: started (on_connected)
    Connecting --> Disconnected: failed, not found [reconnect timer]
    Connecting --> Disconnected: Disconnect
    Connected --> Disconnected: Disconnect [waits up to 2 s for a running command]
    Connected --> Connecting: 3 failed HTTP reads (HTTP mode, or telnet down)
    Connected --> Connecting: setup change (address, telnet, signal time) or missing sources cleared
    Connected --> Connecting: type, AppCommand port or read method changed, another receiver answers
    Connected --> Connecting: start cannot connect to the web interface on the stored port
```

- Each change from `Connected` to `Connecting` closes the connection first: the status is
  `Disconnected` for a moment.
- Reconnect timer: 2 s times the number of tries, at most 30 s. The timer runs only while the
  receiver is wanted.
- These reset the number of tries: a `Connect` or a command that starts a connect, a reconnect
  after a setup change or after failed HTTP reads, and a connection that stayed up for 60 s.
- After a failed connect, a command fails at once and does not start a connect. This holds
  during the reconnect wait and during the next tries.
- A `Connect` during the reconnect wait connects at once. Commands wait for this connect.
- A setup change also restarts a running connect or a reconnect wait.
- A connect with a stored address and stored receiver values uses them. If that fails, the
  receiver is looked up: first at the stored address, then at the addresses of its host name,
  then on the network by its ids.
- When another receiver answers at the address, the connects look the receiver up until one
  works.
- When missing sources are stored, new receiver values with a proven receiver type clear them,
  and the actor connects again.
- In HTTP mode the actor reads the state over HTTP every 10 s.
- A start that cannot connect to the web interface on the stored port removes the port and
  connects again, so that the library looks for the port.
- A lost telnet link does not change the status. The actor then reads the state over HTTP at
  once and every 10 s, until telnet is back.
- Dropping the last `Arc<Avr>` closes telnet and HEOS gracefully in the background, up to 1 s
  each, while the runtime runs. The library does this. It is the same for the connection of the
  actor and for the own connection of the setup probe.
- At driver exit, open connections to the receiver are not closed gracefully.
- After a `Disconnect` that came while the receiver answered, the entities keep their state
  until the next connect.
- Otherwise the entities become unavailable when the receiver does not answer on telnet or
  HTTP, or the connection is lost.

## Entity command

```mermaid
sequenceDiagram
    participant R as Remote
    participant C as Controller
    participant D as DenonActor
    participant L as denon-marantz

    R->>C: entity_command
    C->>D: Command (deadline 9 s)
    D->>D: connect if needed
    D->>D: wait for the connect and the commands before it
    D->>L: commands::run (telnet or HTTP)
    L-->>D: Ok or error
    D-->>C: Ok or error
    C-->>R: result
    L->>D: Change
    D->>C: DeviceEvent::Changes
    C->>R: entity_change (subscribed Remotes not in standby)
```

- The controller and the command handler parse the command first. A refused command is answered
  at once (OK when the user can send it again, see below), reaches no actor and starts no
  connect.
- The command handler answers right after the parse and does not wait for the result. The actor
  logs each error. The diagram shows the controller path; on the handler path the handler takes
  the place of the controller and answers before the actor runs the command.
- On the controller path, the result comes after the send. A send that is not done at the
  deadline answers with a timeout and ends in the background.
- The wait for the connect and the commands before it ends 1 s before the deadline. Then
  nothing is sent and the answer is a timeout.
- A command that does not read the receiver state does not wait for the end of the connect. It
  is sent when the running connect has a receiver that takes commands.
- A command that was surely not sent (no receiver yet, or the library answers `NotConnected`)
  is sent once more (`send_again`).
- The Remote gets OK for a command that was not done and that the user can send again: blocked,
  not connected, service unavailable or timeout (`ServiceError::answers_ok`). The log has the
  reason.
- A remote command with more than one step answers at once and runs in the background. Any new
  command that can be sent, or a closed connection, ends it. A command past its deadline does
  not.
- Play, pause, stop, next, previous, repeat and shuffle go to HEOS while the media player shows
  HEOS.

## State changes

- The library sends a `Change` for each changed receiver value. HEOS sends its own changes.
- The actor collects changes for 50 ms (`EMIT_DELAY`). Then it builds the attributes of the
  entities that the changes can touch, from the library `State` (`View`, `build_changes`).
- After a connect, the actor sends all entities at once. The answers of the start take some
  seconds (`StartSynced`, or the end of the page reads without telnet). Until they are in, the
  actor marks its sends (`start_pending`) while the entities are available and the main zone
  is on.
  - For a marked send, the controller keeps a value of its cache when the send has none for
    it (`entities::keep_known`): an empty select option or option list, an empty sensor value
    with its unit, the switch state `UNKNOWN`, a number without a value, an empty sound mode
    or sound mode list, and an empty title, artist, album or image of the media player while
    the source is the same. So after a standby of the Remote, an entity keeps its value until
    the receiver gives the new one.
  - While the main zone is on and plays network audio, and HEOS has given no play state yet,
    the media player send has no `state` (`View::play_state_pending` in `src/entities/mod.rs`):
    the controller keeps its state. This needs the state of a main zone that is on in the
    controller: the last media player state that the actor sent is `ON`, `PLAYING`, `PAUSED`
    or `BUFFERING` (`DenonActor::player_state_sent`). So the first send of a new actor has the
    state, and so does a power on after a wake-up with the main zone off. The state is held
    only until the first media player send of the connection with a state, a media command
    that worked (`track_pause`), or the end of the start (`DenonActor::hold_play_state`).
    After that, each media player send of the connection has its state.
  - An entity that gets the state `UNAVAILABLE` takes all values of the send.
  - While the main zone is not on, no send is marked: most values are empty by rule then, and
    a switch or number without a value loses its value too.
  - When the answers are in, or after 30 s (`START_ANSWER_LIMIT`), the actor sends all entities
    without the mark.
- With HEOS, while the main zone is on and plays network audio, the first send waits until HEOS
  has the play mode, the last value that HEOS gives. It waits 1 s at most (`FIRST_EMIT_LIMIT`).
  After a failed HEOS connect, the wait goes on only if the next try of the library
  (`Avr::heos_next_try`) comes before this limit. Right after wake-up, the network can be not
  ready: the library tries a receiver that is unreachable or whose host name is not resolved again
  every 50 ms for 3 s after the start, so the wait goes on (`heos_retry_in_time` in
  `src/device/actor/heos_player.rs`).
  A change to network audio in this time makes the next sends wait too, unless a wait has
  ended before. The end of the wait sends all entities.
- The controller merges the attributes into its cache and sends only the changed ones as
  `entity_change`. A `media_position` of the media player goes out with its
  `media_position_updated_at`: the Remote counts on from this pair while playing, so it can show
  another position than the cache has. Without a position, no time is sent, and the Remote keeps its
  pair, unless the state becomes `PLAYING` (see `restamp_position` below). Each send of the media
  player has the position at the time of the send, in whole seconds rounded down: while HEOS plays,
  it counts on from the last position that HEOS reported (`position_now` in
  `src/device/actor/heos_player.rs`). The actor gives the time of this pair: while HEOS plays, the
  moment at which HEOS was at that whole second (always in the last second, or the moment at which
  HEOS reached the length in whole seconds); while HEOS is paused, the time of the HEOS position.
  The actor keeps the wall-clock time of each HEOS position for this. So all sends in the same
  second have the same pair. The controller does not send a pair that gives the Remote nothing new
  (`same_position` in `src/controller/devices.rs`): a pair equal to the cache, or, with a cached
  state and the same state and length as the cache: while `PLAYING` with a length, a pair that
  starts at the same time as the cached pair (time minus position is the same); while not counted on
  (a state that is not `PLAYING`, or a length of 0 or no length), the cached position with or
  without a time; while `PLAYING` with a length of 0 or no length, also a pair with the same start,
  as the actor sends for a live station. So while HEOS plays, only a new start goes out, for example
  after a jump, a new song or a new sample. When the state becomes `PLAYING` and the send has no
  position, the cached position goes out with the time of now (`restamp_position`): the Remote did
  not count the cached pair on. When the wall clock moves by more than 0.5 s against the monotonic
  clock (`wall_clock_moved`), the actor takes the position again and sends it. A refresh
  (`RefreshPosition`) checks it too. A position without a time from the actor (for example the
  position 0 without HEOS) gets the time of the send, unless it is not sent (see above). The actor
  sends on its own only for a position that moved (see `position_moved` there); between them, the
  Remote counts. At the start, `entities::keep_known` can take the position out with an unknown
  title: then the Remote keeps its pair, unless the state becomes `PLAYING`.
- A send of the cache (the answer to `get_entity_states`, the missed states and the states at a
  subscribe) counts the cached pair of a playing media player on to the time of the send
  (`count_on_position` in `src/controller/devices.rs`). After a wake-up, the Remote does not count
  on from an old time: it would show the position before the standby until HEOS reports the
  position. The count uses whole seconds, as the actor does: the position grows by the whole seconds
  since `media_position_updated_at`, and the time by the same seconds, so sends in the same second
  have the same pair. The count stops at the length, with the time at which the position reached it.
  Only the sent copy has the counted pair: the cache keeps the pair of the actor. Both pairs have
  the same start. A count does not mark a Remote in standby as missed. Nothing is counted when the
  state is not `PLAYING`, without a position, with a length of 0 or no length, without a valid time,
  with a time less than 1 s before the send or in the future, or when the position is at or after
  the length.
- When HEOS gives no position, the media player send has this position (`attributes` in
  `src/entities/media_player.rs`):
  - A new HEOS item gets the position 0 and the length 0: the Remote shows no progress bar
    until HEOS reports the position. This is also the case for a new item at a connect. An item
    with the same text as the last item with text that a media player send read from HEOS
    (song, station, album and artist, and both radio or both music) is not new: the picture and
    the ids can differ (`View::keep_position`, `same_shown_item`). Its position is left out,
    and the Remote keeps its pair, unless the state becomes `PLAYING` (`restamp_position`).
  - While HEOS is in use (`heos_in_use`) with an item without text, the position is left out.
    An item without text has no song, station, album or artist (`has_text`); the library gives
    it as no item when it has no picture either. The last item with text stays the item to
    compare with. When HEOS reports a position for an item without text, it goes out with its
    length.
  - Without HEOS, for example when HEOS is stopped or another source plays, the position is 0.
  - After a send with the position 0 (another source, power off, HEOS stopped), the same item
    shows 0, with the time of the change to `PLAYING` (`restamp_position`), until HEOS gives the
    position (about 1 s).
- A Remote in standby gets the missed entities at `exit_standby`, at `connect` or with its next
  request:
  - At `exit_standby`, `connect` and `get_device_state` they come after `device_state`.
  - A `get_entity_states` request sends no missed entities: its answer holds the states.
  - Each other request sends them before its answer.
  - Then the controller asks each connected receiver that the Remote uses for the media player
    with the position of now (`RefreshPosition`, `Controller::refresh_positions`). For a Remote
    without subscriptions, it asks all connected receivers. The cached position can have an old
    time when another Remote kept the receiver connected, and the Remote does not count on from
    an old time. The actor sends only while the main zone plays HEOS and HEOS gave a position
    (`heos_position`). The controller sends this position only if it gives the Remote something
    new (`same_position`): a send of the cache counts a playing position on to now, so a pair
    with the same start is not sent again. A Remote with nothing missed gets the counted pair in
    the answer to its `get_entity_states` request, which the Remote sends after each `connect`
    and `exit_standby`. A receiver that connects sends its states anyway.
  - The controller asks at each `connect` and `exit_standby`, after a request that wakes a
    Remote, at the first state read of a session (`get_entity_states`), and at a subscribe that
    sends the cached media player (`subscribe`, only that receiver). A new session sends no
    `connect` event.
- A select, sensor or number sends its `state` with each changed value. The state shows only if
  the receiver answers. It changes seldom, so a Remote that lost that event gets the state with
  the next value. A switch has only its state.
- A `get_entity_states` request waits while a receiver that the Remote uses connects, when the
  controller asked for that connect (`Controller::hold_states`). A connect that the actor starts
  by itself is not waited for.
- The request is answered when each such receiver sent its states after the end of the connect,
  with or without a connection, or after 2 seconds (`STATES_WAIT`).
- While its request waits, the Remote gets no `entity_change` event for a change of a receiver
  that it waits for: the answer holds the states.
- A Remote without subscriptions uses no receiver: its request does not wait.
- A later request of the same Remote waits behind a held one, so that the answers keep their
  order.
- Entity states and the `get_available_entities` list go out in this order: media players, then
  remotes, then the other entities.
- What the actor learns from the receiver comes as `DeviceEvent::Config`: the address, the
  receiver kind and ids, receiver values, probe results, missing sources, the form of the tuner
  presets and the names of tuner presets and network favorites. The controller saves it in
  `config.json`.
- A `DeviceEvent::Config` that the actor sent before it got the newest `UpdateConfig` gives only
  the names, the form of the tuner presets, a newer probe result and a higher reported quick
  select.
- If the receiver can have other entities, the controller removes the cached states of the ones
  that are gone. It logs that the media player and remote entities must be added again: the
  Remote keeps the definitions that it got when they were added.
