# Design

## Context

Current State Analysis, measured at commit `60f1959` (`main`, library pin `95465f5`):

- 6 switch kinds (`SwitchKind`, `src/entities/mod.rs:114`) and 2 number kinds (`NumberKind`,
  `src/entities/mod.rs:131`). The entity arrays, the link and the send order work on the kind
  lists, so a new kind needs no change there (`src/driver/entity_set.rs:26-33`).
- A switch is offered when the receiver may have its value and the driver reads it
  (`switch::available`, `src/entities/switch.rs:37`); a number in the same way
  (`number::available`, `src/entities/number.rs:36`). `DeviceConfig::reads_value`
  (`src/config_store.rs:972`) is true with telnet, and in HTTP mode only when one of the poll reads
  (`POLL_READS`, `src/config_store.rs:31`) gives the value.
- `number.rs` has one fixed range in whole dB as `i8` (`MIN`, `MAX`, `src/entities/number.rs:16`),
  used by `value` (`:42`), `change` (`:131`), `command` (`:157`) and `entity` (`:172`).
- Switch and number commands send nothing while the main zone is off
  (`src/device/commands.rs:378-390`). A library error that says "blocked" becomes
  `ServiceError::Blocked`, which is answered OK (`src/errors.rs:158-186`, `:96`).
- The rule "A level change turns tone control on" is in the library (`ToneControl::change`,
  `crates/denon-marantz/src/tone_control.rs`), not in the driver.
- After a connect in telnet mode the library reads the groups of `QueryGroup::START_ORDER`
  (`crates/denon-marantz-proto/src/telnet/query.rs:684`), and the driver adds 18 extra queries and
  10 queries of older receivers (`EXTRA_QUERIES`, `OLDER_QUERIES`,
  `src/device/discovery.rs:900`, `:923`).
- The settings exist today as simple commands, for example `SUBWOOFER_LEVEL_ADJUST_TOGGLE`
  (`src/entities/simple_commands.rs:203`), and three of them as sensors (dialog level adjust,
  front height, auto flag detect; `src/entities/sensor.rs:123-126`), as do the dialog level and
  the audio delay (`:126`, `:103`).
- A send builds only the entities that show a changed state group (ADR 0058). `Dirty::of`
  (`src/device/state.rs:78`) maps a setting of the library to its group, and each entity module
  names the groups that its entities read (`switch::groups`, `src/entities/switch.rs:89`;
  `number::groups`, `src/entities/number.rs:98`; `entities::shows`, `src/entities/mod.rs:346`).
  All values of the sound settings come with `Setting::SoundSettings` and mark
  `Dirty::SOUND_SETTINGS` (`:95`); the sensors of the same values read that group
  (`src/entities/sensor.rs:283-294`). `Setting::Lfc` marks nothing (`:133`): no entity shows it.
  After each change of the entities of a receiver, the link asks the actor for all entities
  (`DeviceMsg::SendAll`, `src/driver/link.rs:201-203`).

Where each new value is read today (library at `95465f5`,
`crates/denon-marantz-proto/src/telnet/query.rs`):

| Value | Query | Read after a connect |
| --- | --- | --- |
| Subwoofer | `PSSWR ?`, or `CVSW` in the `CV?` answer | library, Toggles group; the library asks `CV?` when `PSSWR ?` gets no answer |
| Audyssey LFC, Neural:X, IMAX subwoofer mode, tactile transducer, center spread, loudness management, Cinema EQ, speaker virtualizer, graphic EQ, headphone EQ | `PSLFC ?`, `PSNEURAL ?`, `PSIMAXSWM ?`, `SSTTR ?`, `PSCES ?`, `PSLOM ?`, `PSCINEMA EQ. ?`, `PSSPV ?`, `PSGEQ ?`, `PSHEQ ?` | library, Toggles group |
| Subwoofer level adjust and subwoofer levels | `PSSWL ?` | driver, `EXTRA_QUERIES` |
| Dialog level adjust and dialog level | `PSDIL ?` | driver, `EXTRA_QUERIES` |
| Audio delay | `PSDELAY ?` | driver, `EXTRA_QUERIES` |
| Front height, auto flag detect | `PSFH: ?`, `PSAFD ?` | driver, `OLDER_QUERIES` |
| Center level, dialog control, LFE level, bass sync | `PSCLV ?`, `PSDIC ?`, `PSLFE ?`, `PSBSC ?` | **not read** |

HTTP mode: `Info::http_reads_without` (`crates/denon-marantz/src/avr.rs:839`) gives none of the
new values in the reads that the driver polls. `AppCommand0300.xml` has only the Audyssey, output,
video, audio and channel values (`appcommand0300_definition`, `avr.rs:263`).

Library setters (`crates/denon-marantz/src/sound_control.rs`): each new switch has a `set_...`
method, the subwoofer in both forms (`set_subwoofer`, `:164`). Each new number has a setter and
an up and a down step (`steps!`, `:230`; `subwoofer_level_up`, `subwoofer_level_down`).
`Audyssey::set_lfc` refuses while a Dirac filter is active.

## Goals / Non-Goals

**Goals:**

- The 15 switches and 10 numbers of the proposal, with the rules of the existing switches and
  numbers.
- Bass and treble behave as before.

**Non-Goals:**

- A switch for each subwoofer: the receiver has one setting for all.
- InstaPrevue, Panorama, Effect, the tactile channel, the balance.
- New values in HTTP mode.
- A read of the number of subwoofers from the web interface.

## Decisions

1. **Availability is the existing rule.** `offers_query` and `reads_value(.., BeforeRead::Hidden)`
   with the query of the value. In HTTP mode `reads_value` is false for all new values, so HTTP
   mode gets no new entity.
   - The subwoofer switch uses `DeviceConfig::offers_toggle(Toggle::Subwoofer)`, the rule of the
     subwoofer simple commands: `PSSWR` or `CVSW`. It needs a read of `Query::Subwoofer` or
     `Query::ChannelVolume`. With telnet both count as read; in HTTP mode neither is read.
   - A receiver that the stored values do not rule out, but that answers neither `PSSWR ?` nor
     `CVSW`, keeps the switch with the state `UNKNOWN`. No rule hides the switch for this case
     before a device shows it (ADR 0055).
   - The center level, dialog control, LFE level and bass sync numbers also need a stored answer
     of the receiver (decision 14).
2. **A subwoofer level number above 1 needs a stored reported subwoofer.** The entities of a
   receiver come from its stored configuration, not from the live state, and `PSSWL ?` is one
   query for all four levels, so the absent marks of the probe cannot tell the subwoofers apart.
   The driver stores the highest subwoofer (1 to 4) for which the receiver reported a level, as
   the optional value `reported_subwoofers` of the receiver in `config.json`
   (`DeviceConfig::reported_subwoofers`). It works like the reported quick select count:
   - The actor reads `sound_settings.subwoofer_levels` after each change of the sound settings
     and after lost changes, and sends a higher value to the device manager
     (`save_reported_subwoofers`, next to `save_reported_quick_selects`).
   - `DeviceConfig::take_found`, `keep_learned` and `lacks_learned` treat it as a learned value:
     the higher value of the two sides wins, also when a setup stores the receiver. `take_found`
     reports new entities when the value grows to 2 or more, and the device manager then syncs
     the entity list.
   - Subwoofer 1 Level follows only the availability rule of decision 1. Subwoofer N Level, N
     from 2 to 4, also needs a stored value of at least N (`DeviceConfig::has_subwoofer`).
   - The value only grows, as the reported quick select count. A level that is not reported in
     one connection removes no entity. A removed subwoofer keeps its number until the receiver
     is removed from the driver and added again.
   - A stored value that is not a whole number from 1 to 4 is dropped on load, with the warning
     of the other values (ADR 0008).
   - Not verified on a device: that a receiver reports levels only for the subwoofers it has. If
     a receiver reports all four, it gets all four numbers, as without this rule.
   - Alternative: offer all four numbers always. Rejected: a receiver with one subwoofer shows
     three numbers without a value.
   - Alternative: read `subwoofer_count` from the web interface. Rejected: the library reads it
     from a page that the driver does not read, and not every receiver has the page.
   - Alternative: keep the value inside `info`, as the quick select count. Not possible: `info`
     is a type of the library.
   - Alternative: let the value follow the last connection, so that it can go down. Rejected: a
     connection where the receiver did not answer `PSSWL ?` would remove entities that
     activities use.
3. **A number counts in steps.** `Spec` in `number.rs` has the lowest and highest value in steps
   (`i16`), a flag for a half step, and the unit. The value of the state, the change and the
   setter use steps; only the definition and the attribute divide by the steps per unit. `i16`
   holds the audio delay (0 to 500). Nothing is allocated on the command path except an error
   text.
   - Alternative: `f64` everywhere. Rejected: half steps then need float compares in the clamp and
     in the step count.
   - Alternative: a trait per number. Rejected: more code than one table for 12 kinds.
4. **The step of `increment` and `decrement` is in the unit of the number.** A step that rounds to
   one step of the number or less sends the up or down command of the library. Every new number
   has one, so none of them counts a single step from the known value. A larger step is counted
   from the known value and is `Blocked` while it is not known.
5. **The LFE level is shown as -10 to 0 dB.** The library value is dB below 0 dB. `increment`
   sends `PSLFE UP`.
6. **Level adjust first, in the driver, only when it is reported off.** The tone control rule is
   inside the library; the library has no such rule for the subwoofer and dialog levels, and this
   repository does not change the library. `number::command` turns the switch of `adjust` on with
   `switch::command` when the state shows it off (`adjust_first`), after the change is computed,
   so a `Blocked` step sends nothing. With an unknown state only the level change is sent.
   - This differs from the tone control rule of the library, which also turns tone control on
     while its state is not known. Every receiver with bass and treble has the tone control
     setting. The level adjust settings are not on every receiver: a receiver without one never
     reports it, and it would get an `ON` command that it does not know before each level change.
   - Alternative: turn it on unless it is reported on, as tone control. Rejected for the reason
     above.
   - Alternative: ask the library for the rule. Possible later; the driver rule then goes away.
7. **A value that the library refuses for the listed range is `Blocked`.** The range of an entity
   is the widest one (for example audio delay 0 to 500 ms). A receiver can list a narrower range
   in `Deviceinfo.xml`; the library then returns `NumberOutOfRange` and sends nothing. The user
   can send another value, so the answer is OK and the log has the reason (ADR 0017).
   - Alternative: build the range of the entity from the listed range. Rejected for now: the
     definition would change when the receiver values are read, for little gain.
8. **Four new reads**: center level, dialog control, LFE level, bass sync. They are not in
   `EXTRA_QUERIES`: the driver asks them once after the start (`LATE_QUERIES`, decision 14).
9. **Entity ids** use the snake case names of the kinds; the subwoofer levels are
   `subwoofer_1_level` to `subwoofer_4_level`, as `trigger_1`. The Audyssey LFC switch is
   `audyssey_lfc`.
10. **remote-sim** compares the new switches with the receiver in its existing table
    (`tools/remote-sim/src/oracle.rs:451` at `60f1959`), except auto flag detect: its query
    `PSAFD ?` is in the group of older receivers, which the second connection of the sim does not read. Front
    height (`PSFH: ?`) is in the sound group, which it reads. The numbers are not added
    to the table: a number without a value on the receiver would be reported as a difference.
11. **remote-sim checks one step of the LFE level and of the audio delay** (`sound_number_steps`
    in `tools/remote-sim/src/checks.rs`). The direction of `PSLFE UP` and the step size of
    `PSDELAY UP` come from the library docs only. For each number the check sends `decrement`
    through the driver, waits for the new value, sends `increment` and waits for the start value.
    The number is never above its start value, except at its lowest value: then it steps up
    first. If a step goes the wrong way or does not return to the start value, the number can be
    above its start value until the set back. The LFE level must move by 1 dB; for the audio delay the note has the measured step.
    A number whose value in the driver differs from the value in the saved line of the second
    connection gets no command, and the check fails: a set back to the driver value could leave
    the number above its start on the receiver.
    A number that keeps its start value for 6 s after the first step gets a note and no second
    step: the receiver does not take the step, for example while a Dirac filter is active. The
    check is skipped if no number changed.
    - Set back, as the other checks that change a setting (ADR 0035, rule 3): the start values
      and the source are saved to the restore file before the first step. After the steps, also
      after a failure, the check sets a changed number back with `set_value` through the driver.
      A number that kept its start value after its step is set back too: the receiver can take
      the step late.
      Then the second connection reads the saved values and sends a line that differs, only while
      the start source is selected, and the file is removed. After a stop, the next run sets the
      values back from the file.
    - What the check can send to the receiver, and nothing else: `PSLFE UP`, `PSLFE DOWN`,
      `PSDELAY UP` and `PSDELAY DOWN` through the driver; in the set back `PSLFE` and `PSDELAY`
      with the start value, through the driver (`set_value`) or on the second connection; the
      queries `SI?`, `PSLFE ?` and `PSDELAY ?`; one volume read on the second connection before
      the first step (`setting_start`); what the volume watch sends (a volume read, and a lower
      volume after a rise); and, only when the receiver is off at the start of the check,
      a power on through the driver with the rules of the power on of the tool (`ensure_on`,
      `on_again`, `power_on` in `tools/remote-sim/src/checks.rs`): it lowers a volume above the
      limit or above the start volume of the run, and mutes the receiver if the volume cannot be
      read after the power on. It sends no other volume command and no other mute command.
    - `restore::Queries::any_of` is new: a part of the queries that leaves out a query that the
      receiver does not offer.

12. **The device manager keeps the learned values of a receiver that it has loaded.** A restore
    of a backup, or another writer, can store a receiver with a lower `reported_subwoofers`, a lower
    reported quick select count or an older probe result than the driver has. Without a rule,
    `Manager::updated` (`src/driver/manager.rs:310`) takes the lower configuration and removes
    entities; the link then forgets their values (`src/driver/link.rs:373`), and the actor keeps
    its higher values (`keep_learned` in `update_config`, `src/device/actor/config.rs`), so it
    reports nothing new until the driver starts again. So `updated` reads
    `DeviceConfig::lacks_learned` (`src/config_store.rs:1425`) against the receiver in memory
    and, when it is true, keeps the learned values with `keep_learned` (`:1401`) before it
    compares, stores in memory and syncs the entities. No entity is removed for a learned value,
    and the actor gets the merged configuration. Then `store_learned`
    (`src/driver/manager.rs:353`) writes the learned values to the store with `keep_learned`.
    - No loop: the store change that follows the write has the values of the memory. In
      `updated` it lacks nothing and is equal to the receiver in memory, so `updated` returns
      (`src/driver/manager.rs:319`) without a message to the actor and without a write.
    - A store change of the driver itself can also lack a learned value: a found value that
      came after the write and before the manager read its store change. It takes the same
      path: one log line and a store update that changes nothing.
    - A failed write is logged with the text of the other failed writes. The memory has the
      merged values, and the next found value or setup stores them.
    - A receiver that the user removes and adds again starts without the old values: a removal
      takes the receiver out of the memory of the manager (`Manager::remove`), and the store
      change of the new receiver is an add, which does not pass `updated`. A setup save of a
      configured receiver is an update under the same key: the setup has kept the learned values
      already (`keep_stored`, `src/setup/mod.rs:291`), so it lacks nothing.
    - The quick select count is inside the receiver values (`info`). `keep_learned` raises it
      only when the new configuration has receiver values. A backup of a receiver that was read
      has them. A configuration without them has no listed quick select count either, and the
      next connect reads both again.
    - `lacks_learned` covers four values: a newer probe result, a higher reported quick select,
      a higher reported subwoofer and more answered queries (decision 14). So this also changes
      the quick select path and the probe path, which had the same gap: all four are values that
      only the connection of the receiver finds.
    - The actor needs no rule of its own. It starts with the configuration of the manager. A
      found value that it sent before it got the new configuration counts as one of an older
      version, and `take_found` takes its learned values. One that reached the manager before
      the store change is in memory already: the manager handles found values first.
    - Alternative: the actor sends its configuration back when the new one lacks a learned
      value. Rejected: the entities are removed first and added again, and the Remote sees
      both. The added entities get their values only with the send of all entities that the
      link asks for after the change (ADR 0058).
    - Alternative: leave it. Rejected: entities that activities use go away after a restore
      until the driver starts again.
13. **The new entities read the state groups of their settings** (ADR 0058). The table:

    | Entity | Group | Marked by |
    | --- | --- | --- |
    | Audyssey LFC switch | `Dirty::LFC` (new) | `Setting::Lfc` |
    | The 14 other new switches | `Dirty::SOUND_SETTINGS` | `Setting::SoundSettings` |
    | The 10 new numbers | `Dirty::SOUND_SETTINGS` | `Setting::SoundSettings` |

    - The library keeps the LFC value outside the sound settings and reports it with its own
      setting, so it gets its own group. The switch is the first entity that shows it.
    - The subwoofer switch in the `CVSW` form also reads the sound settings: the library stores
      `CVSW ON` and `CVSW OFF` there and reports `Setting::SoundSettings`, not
      `Setting::ChannelVolumes`.
    - The switches and numbers that share a value with a sensor (dialog level adjust, dialog
      level, audio delay, front height, auto flag detect) read the group of that sensor.
    - A subwoofer level number that is added after a higher reported subwoofer gets its value
      with the send of all entities that the link asks for after each change of the entities.
      `save_reported_subwoofers` needs no send of its own, as `save_reported_quick_selects`.
    - A change of the sound settings builds 33 entities in the test configuration (12 sensors,
      14 switches, 7 numbers), where it built the 12 sensors. A switch and a number allocate
      nothing. The send takes 17 allocations: the sensors allocate, and the list of changes grows
      from its start size (`PART_CAPACITY`, `src/device/actor/state.rs:53`).
      `alloc_sound_settings_update` holds the limit.
    - Tests: `src/entities/group_tests.rs` has a telnet line for each new entity and for the new
      group, and its configuration has all four subwoofer level numbers.

14. **The start never waits for the four new reads, and their numbers need a first answer.** A
    new entity must not make the start slower: the time until the entities are in sync and
    commands can be sent. The library waits for each query that the driver asks by name before
    the start ends, and a query without an answer counts as not answered only after
    `TelnetConfig::answer_quiet` (2 s). The driver then asks it once more (`read_missing_pages`).
    A Denon AVC-A10H does not answer `PSCLV ?` in any tested sound mode: with the four reads in
    the extra values, the start ended about 2 s later (measured on a quiet receiver: the miss
    of `PSCLV ?` came 5.2 s after the connect, the last other miss 3.5 s after it).
    - The four queries are `LATE_QUERIES` (`src/device/discovery.rs`), not part of
      `EXTRA_QUERIES`. The driver asks them once per connection after the start has ended
      (`read_late_values`, called by `read_missing_pages` right after `synced`), with
      `Avr::telnet_ask`, which does not wait. This holds for every one of them, also one that the
      receiver has answered before: a query that answered once can be silent later, for example
      in another sound mode, and nothing would take it out of the waited queries again.
    - The ask goes through `GatedAvr::ask`, as the other telnet reads of the driver: it waits
      while a probe runs, and it leaves out a value that the receiver does not offer or that the
      stored probe found absent (ADR 0044). `PSCLV ?` is never absent: it depends on the sound
      mode and no known mode is sure to answer it, so a probe has it as unknown, and it is asked.
    - The values are not asked again on that connection: not after a telnet link that opens
      again (`relink_refresh` reads only the extra values), and not after a change of the sound
      mode or the signal. The reads after a change (`schedule_reload`) do not hold the four
      queries. In HTTP mode nothing is asked.
    - A query without an answer after the start is in no list that the driver asks again:
      `StartReport::telnet_not_answered` is made before it, and the reads after a change wait
      only for their own queries (`Avr::telnet_ask_wait` "does not wait for the other queries in
      the queue").
    - The driver stores which of the four queries the receiver has answered, as the optional
      list `answered_queries` of the receiver in `config.json` (`DeviceConfig::answered_queries`,
      the query texts, the stored form of a `QuerySet` of the library, as the absent values of
      the probe). It is a learned value as `reported_subwoofers` (decision 2): `keep_learned`,
      `lacks_learned`, `take_found`, `merge` and the rule of the device manager (decision 12)
      treat it the same way, and it only grows.
    - It grows from two sources. A probe result lists the query as answered
      (`ProbeResult::answered_late`, which `DeviceConfig::set_probe` moves to the list; the
      stored probe result does not have it). Or a value of the query arrives on a connection:
      the actor reads the four values of the state after each change of the sound settings and
      after lost changes (`save_answered_queries`, next to `save_reported_subwoofers`; one
      read of the state gives both, `save_sound_values`).
    - The list decides only the entities: the number of a query is offered only while the query
      is in the list (`DeviceConfig::lacks_answer`, read by `number::available`). When the list
      grows, the actor sends the configuration, the device manager merges it and syncs the
      entities, and the link asks for all entities: the path of a subwoofer level number after a
      higher reported subwoofer (decision 13).
    - The absent values of the probe keep their rule. A query that the stored probe found
      absent is not asked and has no number, also when it is in the list, until a later probe
      gets an answer to it (living spec `receiver-probe`). A value for such a query that arrives
      on a connection, for example the answer to another client, is added to the list and shows
      nothing until then.
    - Why the probe result alone does not decide the number: each probe has only the answers of
      that probe, and the library keeps no union. `PSCLV ?` is unknown in every probe that gets
      no answer. So the number of a value that answers in some sound modes would come and go
      with the mode at the probe.
    - When telnet is not open at the end of the start, the ask is lost for that connection. The
      values and a first number then come on a later connection or probe.
    - A new connection has no value of the four when its start ends, and the send at the end of
      the start is not marked (ADR 0018). So a number that had a value would show no value
      until the answer to the late ask. Each send with the group of the sound settings therefore
      has the mark `keep_late` (`DeviceEvent::Changes`) while the entities are available
      (`DenonActor::available`). With it, the link handles a number of the four (`number::late`)
      as in a marked send: a number without a value keeps the known value
      (`NumberAttrs::keep_known`). A number without a known value, the first connection of a
      driver process and a number with the state `UNAVAILABLE` are as without the mark. The
      mark reads no receiver state and allocates nothing.
    - The mark is also set while the main zone is in standby, other than the mark of the start:
      the Remote can wake up while the receiver is in standby, the new connection has no value
      of the four, and nothing asks them again after the power on. Without the mark the known
      value would be lost until the next connection.
    - ADR 0060 has the rule for values that a receiver may never answer.
    - Alternative: ask the four before the send at the end of the start. Rejected: it is a wait
      in the start.
    - Alternative: show the value of the last connection from the last state of the actor.
      Rejected: the link has the rule and the value that the Remote got already.
    - Alternative: ask the four with the extra values once the receiver has answered them.
      Rejected: a query that is learned from the echo of a set command, or that is silent in
      some sound modes, would make every later start wait.
    - Alternative: ask the four only when the stored probe result lists them as answered.
      Rejected for the reasons above.
    - Alternative: keep the four in the extra values. Rejected: the start ends later on a
      receiver that does not answer one of them.

## Risks / Trade-offs

Failure Mode Analysis (receiver commands that change the state; entities the Remote gets):

- [A receiver with one subwoofer shows four level numbers] → the numbers 2 to 4 need a reported
  level (decision 2).
- [A receiver reports a level for a subwoofer that it does not have] → not verified on a device;
  the receiver then gets a number that changes nothing, as without the rule.
- [The level of a second subwoofer is not reported at the first connect] → its number comes when
  the receiver reports the level, and the Remote lists it as a new available entity.
- [A removed subwoofer keeps its level number] → the value only grows; the README says how to
  clear it.
- [A backup restore brings a lower `reported_subwoofers`, quick select count or an older probe
  and entities go away] → the device manager keeps the learned values, so no entity is removed
  (decision 12). A user cannot lower the values with a restore.
- [The store write of the learned values fails] → a line in the log; the memory and the actor
  have the values, and the next found value or setup stores them. Until then `config.json` has
  the lower values, and a start of the driver loads them.
- [The store write of the learned values loops] → the store change that follows is equal to the
  memory, and `updated` returns (decision 12).
- [A receiver that was removed and added again gets the values of the old one] → the manager
  has no receiver in memory for it, and an add does not pass `updated` (decision 12).
- [A restore comes while the actor connects] → the actor takes the merged configuration as any
  new configuration; a value that the connect finds after it is sent to the manager as today.
- [`config.json` has a `reported_subwoofers` that is not 1 to 4] → the value is dropped on load,
  the receiver loads.
- [A subwoofer level change turns subwoofer level adjust on without being asked] → only when the
  receiver has reported it off; the README says so. The switch shows the new state.
- [A receiver does not have the level adjust setting] → it never reports it, so the driver sends
  only the level change (decision 6).
- [The level adjust is off and the receiver has not reported it yet] → the level change is sent
  without it, and the receiver stores the level without using it. The driver asks the value
  after each connect, so this is only the time before the answer.
- [The Remote turns the subwoofer off by mistake] → the switch shows the state, and one more
  command turns it on again. No test turns it off on a real receiver.
- [A setting does not apply in the current sound mode and the receiver ignores it] → the receiver
  sends no answer, the switch keeps the old state. Same as the simple commands today.
- [A value is not answered in the current sound mode] → the switch shows `UNKNOWN` and a toggle
  is blocked; `on` and `off` are sent.
- [A receiver answers neither `PSSWR ?` nor `CVSW`] → the Subwoofer switch stays `UNKNOWN`: a
  toggle is blocked, `on` and `off` are sent (decision 1). The device test notes whether the
  test receiver answers `PSSWR ?`.
- [`PSLFE UP` lowers the level on some receiver] → not known; the sim check `sound_number_steps`
  checks the direction on the test receiver (decision 11). It steps down first, so a receiver
  that follows the library docs is never above its start value, except at its lowest value:
  then it steps up first.
- [The sim check stops between a step and its set back] → the start values are in the restore
  file, and the next run sets them back (decision 11).
- [`UP` and `DOWN` of the audio delay move by more than 1 ms on some receiver] → the number shows
  the value that the receiver reports after the step.
- [Receivers before about 2016 take an audio delay of 0 to 200 ms] → a higher value is sent and
  the receiver ignores it, unless it lists the range (decision 7).
- [25 more entities slow the start of the Remote connection] → the start waits for no new
  query: the four new reads are sent after it (decision 14); the entity sends are per kind as
  today.
- [A receiver never answers one of the four new reads] → the query is sent once per connection
  after the start, and the receiver has no number for it (decision 14).
- [A receiver answers one of the four new reads only in some sound modes] → its number comes with
  the first answer and stays. In a mode without an answer the number has no value.
- [A probe finds one of the four new reads absent although the receiver has the value] → the
  value is not asked and has no number until a later probe gets an answer, as every absent value.
- [The value of one of the four numbers changes while the telnet link is down] → the receiver
  sends no event for it and the link that opens again does not ask it, so the number shows the
  old value until the next change or connection.
- [Telnet is not open at the end of the start] → the four reads are not sent on that connection
  (decision 14).
- [A receiver does not answer one of the four reads on a new connection, and the number had a
  value] → the number keeps the old value until the receiver reports the value: the value can
  be old (decision 14).
- [The main zone is in standby at the end of the start] → the four reads are sent once also
  then. If the receiver is silent, the number keeps the value that the Remote has, or has none,
  and gets its value with the next event or connection.
- [The Remote shows a kept value while the driver has none yet] → one step works. A step above
  one step is refused with the text of `STEP_NEEDS_VALUE`, answered OK, until the value arrives.
- [The ask after the start is still open when a probe starts] → the probe first waits for the
  open queries (`Avr::telnet_sync`), so it can start up to `answer_quiet` later. The start of the
  connection is not later.
- [LFC with a Dirac filter] → the library refuses, nothing is sent, answer OK, as Dynamic EQ.
- [A level command makes the room loud] → no new command changes the volume of the main zone. A
  subwoofer or center level can raise one channel by at most 24 dB, from -12 to 12 dB, and only
  when the user sends it. The device test sends no subwoofer, center or dialog level command. It
  changes the LFE level by 1 dB and the audio delay by one step, sets both back, and watches the
  volume meanwhile (decision 11).

Bounds: no new queue, timeout or retry. At most four more queries per telnet connection, sent
once after the start.

## Migration Plan

Stored data: `config.json` gets the optional value `reported_subwoofers` when a receiver reports a
subwoofer level. Nothing is converted: a file without it loads, and an older driver or the Python
integration reads a file with it. A receiver in telnet mode gets the new entities at the next
start of the driver; the Remote lists them as available entities. The level numbers of subwoofer
2 to 4 come after the first connect that reports their level. `config.json` also gets the
optional list `answered_queries` when the receiver answers one of the four new reads; the center
level, dialog control, LFE level and bass sync numbers come with the first answer to their query,
which the driver asks after the start of each connection. A file without the list loads.

Verification target: unit tests and tests against the fake receiver (`src/test_support.rs`),
default features. Then `tools/remote-sim` with a real receiver: the entity list has the new
entities, the new switches show the values of the receiver, `config.json` has
`reported_subwoofers` for a receiver that reports a subwoofer level, and `sound_number_steps`
passes (decision 11). That check changes the receiver state and sets it back. A real Remote is
not needed.

## Open Questions

- Decision 2: does a receiver report levels only for the subwoofers it has? The device test
  shows it for the test receiver.
- Decision 5: `sound_number_steps` ran on a Denon AVC-A10H on 2026-12-22. `PSDELAY DOWN` and
  `PSDELAY UP` moved the audio delay by 1 ms in the right direction. The receiver did not take
  `PSLFE DOWN` (a Dirac filter was active), so the direction of `PSLFE UP` is still taken from
  the library docs.
- Decision 14: a Denon AVC-A10H does not answer `PSCLV ?` in any tested sound mode, so Center
  Level is not offered on it, and the driver asks `PSCLV ?` once per connection after the start.
  Not tested: whether `PSDIC ?`, `PSLFE ?` and `PSBSC ?` are silent without a signal or with
  2 channel PCM.
- The Purpose text of the `number-entities` spec names only bass and treble. A delta cannot change
  it; fix it at archive time.
