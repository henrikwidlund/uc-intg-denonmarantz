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

15. **Speaker settings are not changed while a Dirac Live filter is active.** Facts from the
    maintainer (2026-12-23): a receiver stops showing its Dirac Live filters only when a
    speaker setting changes while a filter is active. Its own menu warns and asks first, and the
    receiver blocks most speaker changes while a filter is active, but some commands get
    through. Receivers with Dirac Live are at most two years old and allow several telnet
    connections. Device fact (2026-12-23, a full remote-sim run turned the filter off and then
    sent `SUBWOOFER_OFF`): after subwoofer off, a Denon AVC-A10H reports all Dirac Live filter
    slots as empty and ignores a filter selection, until the receiver is powered off and on
    again. `OPDLS ?` then gave an empty name, `IMP OFF` and the type `NSA` for all three slots,
    and `PSDIRAC 3` was ignored. ADR 0061 has the rule.
    - The rule (`speakers::check`, `src/entities/speakers.rs`): a command that changes a speaker
      setting is `Blocked` for a receiver with Dirac Live while the state has a selected filter
      (`DeviceState::dirac_filter` is slot 1, 2 or 3), has no filter yet (`None`), telnet is
      not open or the filter of the state can be old (`Rule::NoReports`). It is sent when telnet
      is open, the filter of the state is not marked as old and the state has
      `DiracFilter::Off`. The library state tells "not reported" and "off" apart: the value is
      `None` until the receiver reports `PSDIRAC`.
    - A receiver has Dirac Live when the setup stored it (`DeviceConfig::has_dirac`) or the
      receiver lists it (`Info::dirac_live`), see `speakers::has_dirac`. A receiver without Dirac
      Live gets every command.
    - The speaker settings, by the text that the receiver gets (`changes_speakers`,
      `src/speaker_text.rs`). A text counts when it starts with one of these forms, without
      spaces and in any case:
      - `PSSWR OFF` and `CVSW OFF`: subwoofer off;
      - `PSSWL`: the subwoofer levels and Subwoofer Level Adjust;
      - `CV`: the channel levels, with the subwoofer steps `CVSW UP` and the reset `CVZRL`,
        but not the tactile channel `CVTTR`;
      - `PSCLV`: the center level;
      - `PSFH:`: front height;
      - `PSSB:`: the surround back mode;
      - `PSBSC`: bass sync;
      - `PSDIL`: the dialog level and Dialog Level Adjust.
      `PSSWR ON`, `CVSW ON`, the speaker presets (`SPPR`), the tactile channel (`CVTTR`), the
      effect speaker selection (`PSSP:`) and a query do not count. No other command of the
      table starts with `PSBSC` or `PSDIL`: the dialog enhancer is `PSDEH`, the dialog control
      `PSDIC`.
    - A query is the name of a setting, at most one digit and `?` (`PSSWL ?`, `PSSWL2 ?`,
      `CV?`), and for a channel also a name of up to three letters (`CVFL ?`). These cover the
      forms that the library sends: `CV?`, `PSSWR ?`, `PSSWL ?`, `PSCLV ?`, `PSFH: ?`,
      `PSSB: ?`, `PSBSC ?` and `PSDIL ?`. A text with a value before the `?` (`PSSWR OFF?`,
      `CVFL 50?`) is refused: the receiver could read it as the command.
    - Why this list (maintainer, 2026-12-23): the effect speaker selection, the speaker
      virtualizer, the tactile channel and LFE level steps were sent to an AVC-A10H with an
      active filter in two full simulator runs, and the filters stayed. Bass sync, the dialog
      level and the other settings of the list were never sent with an active filter, so they
      stay on the safe side.
    - One function decides for every path, and nothing is sent when the check refuses:
      - a simple command: `Entry::changes_speakers` asks the function with the text of the
        command table when the table is read (`commands::simple_run`);
      - a simple command that toggles (`commands::checked_toggle`): the command that the toggle
        would send is written as a line and asked. So `SUBWOOFER_TOGGLE` is sent when it turns
        the subwoofers on. A toggle of an unknown state is asked too, before the unknown
        state is reported. The check and the command read the state once;
      - a switch (`switch::command`) and a number (`number::command`): the function is asked
        with the query text of the setting and the new value
        (`speakers::switch_changes_speakers`, `speakers::number_changes_speakers`). A switch
        reads the state once for the new value and the check, and a toggle of a switch with an
        unknown state is checked before the unknown state is reported. The number path turns
        the level adjust on through `switch::command`;
      - text of `send_cmd` and of the media player (`commands::action_run`).
      The remote entity, the media player, sequences, repeats and the repeat of a held button all
      run through these functions. A refused step ends a sequence, as every `Blocked` step.
    - The entities of the rule: the switches Subwoofer (off), Subwoofer Level Adjust, Dialog
      Level Adjust and Front Height, and the numbers Subwoofer 1 to 4 Level, Dialog Level,
      Center Level and Bass Sync. The "level adjust on" that a level number sends first goes
      through the switch path, so it is checked too.
    - The answer is OK (ADR 0017). The log line of this refusal is at info level, with the name
      of the receiver and the reason (`command::blocked_level`): the other `Blocked` commands
      stay at debug.
    - Tests read the tables: `every_command_that_changes_a_speaker_setting_is_checked` counts
      the commands of each setting in the command table, and
      `the_switches_and_numbers_of_the_speaker_settings_are_found` lists the entities.
    - When the driver knows the filter: the library asks `PSDIRAC ?` at the start of each telnet
      connection, the receiver sends `PSDIRAC` when the filter changes, and the driver asks it
      again after a speaker preset change (`Setting::quiet_changes`) and when the main zone goes
      on (`DenonActor::changed`). The last one is for a receiver that does not answer the query
      in standby: not verified on a device. After the start of a connection, each power on sets
      the mark below and asks it: the filter of the state is from before the standby, so the
      commands are refused until the answer is in. During the start
      (`DenonActor::start_wait`), a power on sets no mark, and the filter is asked only when the
      state has no filter or the mark
      below is set at the time of the read (`DenonActor::reload_now`). A new connection starts with a new state, so a value
      of an old connection is never used. While the telnet link of a connection is down, the
      filter in the state can be old, so the commands are refused.
    - The filter of the state is marked as old (`speakers::FilterMark`, in
      `commands::Expected`) at seven points: when the driver sends a command that selects a
      speaker preset (a simple command, the select, text that starts with `SPPR`), when the
      driver sends a command that selects a filter slot (the simple commands
      `DIRAC_LIVE_FILTER_SLOT1` to `3`, a slot option of the select, text that starts with
      `PSDIRAC` and is not `PSDIRAC OFF` or the query, see `speakers::selects_filter_slot`), when
      the receiver reports a new speaker preset, when changes of the state were lost, when
      the telnet link goes down, when the receiver reports after the start of a connection
      that the main zone went on, and when the driver sends, after the start of a connection, a
      command that can turn the main zone on. The last one is power on, the power toggle, a
      source select of the media player (it sends power on first) and text that starts with
      `PWON` or `ZMON` (`speakers::turns_main_on`), also when the zone is on already; a command
      for zone 2 or zone 3 does not count. The receiver reports the zone only a moment after
      the command, so without this mark the next step of a sequence ("power on, subwoofer
      off") would be checked against the filter from before the standby. The actor tells
      `commands::Expected` when the start has ended (`Expected::start_ended`); before that, the
      command sets no mark, as a power report during the start. `commands::action_marks_filter`
      decides for all three kinds of commands, and `Expected::mark_around` is the one place
      that sets the mark for `action_run` and `run_steps`. When the send has ended, the value
      of `mark_around` also tells the actor (`Expected::tell_marks`,
      `InternalMsg::FilterMarked`), and the actor plans the filter read
      (`DenonActor::read_old_filter`). So the read after such a step of a sequence does not
      wait for the end of the sequence: a later step of the same sequence that changes a
      speaker setting is sent when the delay between the steps is about 2 s or more (1.5 s
      and the time of the answer). After a power on from standby the power report of the
      receiver sets the mark again, so the time counts from that report. With a shorter delay
      it is refused, and the sequence ends there. After a slot select, the state has the filter of before until
      the receiver reports the slot. The driver has no toggle and no step command for the
      filter; a step of the select sends an option and is marked as that option. The first speaker preset report of a connection does not set it
      (`DenonActor::preset_seen` is false; each later report is a change, because the library
      reports a value only when it changed): the start reads the preset and the filter
      itself, so the commands are not held back after the start. Each speaker
      preset has its own filter and the receiver does not send `PSDIRAC` after a preset change,
      and the state can miss a change while telnet is down. While the mark is set, the rule is
      `Rule::NoReports`. The mark goes away when the receiver answers a `PSDIRAC ?` of the
      driver (`DenonActor::schedule_reload`) that was written after the last point: the read
      keeps the count of the marks from before its query, and a mark from after it stays. A
      command that selects a preset or a filter slot, or that can turn the main zone on, sets
      the mark before and after its send (`FilterMark::around`), so a query that was written
      before the command cannot take it away.
    - Known gap, accepted: a command that wakes the receiver without a power on of the driver
      sets no mark at its send, for example a quick select, an input command or HEOS playback,
      if the receiver wakes for it. The mark is then set when the receiver reports the main
      zone on, and a command of the list in the short time before that report is checked
      against the filter from before the standby.
    - Known gap, accepted: the first speaker preset report of a connection never sets the mark,
      also when the start got no answer to `SPPR ?`. Then the first preset change from outside
      the driver sets no mark, and a command of the list in the about 1.5 s until the read after
      that report is checked against the filter of the preset before. All three must come
      together: no start answer, a preset change outside the driver, and a command of the list
      in that time. The preset commands of the driver set the mark themselves and are not
      affected.
    - Who asks: the read after a reported preset (`Setting::quiet_changes`), and, while the
      mark is set, a read when the telnet link is up again, after lost changes, at the end of
      the start and after each command (`DenonActor::read_old_filter`). The last one covers a preset command that the receiver
      does not report, a filter slot select, and a read that got no answer. If the receiver never answers, the
      commands stay refused until it answers a later read or until a new connection: accepted.
      A refused command asks again, so a second press works once the receiver answers.
    - The mark keeps the time of its last set. A planned read asks the filter only when the
      mark is `RELOAD_DELAY` old (`FilterMark::settles_in`): else the filter waits for the rest
      of that time in its own read (`DenonActor::read_filter_later`). So a read that was planned
      for an earlier change cannot take the mark away with the filter of the preset before.
    - On a receiver with Dirac Live these reads, and the read when the main zone goes on, ask
      `PSDIRAC ?` also when the library does not offer the query: the device information does
      not list Dirac Live while the setup has the flag, or a probe found the query absent
      (`GatedAvr::ask_wait`). Without it the filter would never be known and the commands
      would stay refused. This is an exception to ADR 0044, for this one query in these reads
      only. The reads of the start do not ask it.
    - Cost: two atomic loads for a command of the list and after each command; two atomic adds,
      two atomic stores and two clock reads for a preset command, a filter slot select or a
      command that can turn the main zone on, and one message to the actor after it; one more
      atomic load for each action. No lock, and no allocation for a command that sets no mark.
      The mark adds no query and no wait to the start, and the commands of the list are sent
      as soon as the start has the filter: the read that a power report during the start of a
      connection plans about 1.5 s later on a receiver with Dirac Live that is on asks
      `PSDIRAC ?` only when the state has no filter or the mark is set then. While the
      start still waits for its telnet answers, it also waits for a query that is written
      then, so a receiver that has answered the filter query of the start
      gets no second one. A power report after the start plans the query itself.
    - HTTP mode: AppCommand does not report the selected filter, and telnet is never open. A
      receiver with Dirac Live in HTTP mode gets none of these commands. Nothing more is built
      for it.
    - remote-sim has two rules as a second layer that does not use the driver
      (`tools/remote-sim/src/subwoofer.rs`):
      - Subwoofer off is never sent while a Dirac Live slot holds a filter, or while the slots
        are not known. The second connection asks `OPDLS ?` right before the command. This is
        stricter than the driver rule: `simple_commands` turns the filter off and then sends
        every command, which is the order of the device fact above. While the rule holds,
        `SUBWOOFER_ON` is sent only when the saved settings have the subwoofers on: else the
        set back would have to turn them off.
      - A command of the driver list is not sent while the receiver reports an active filter,
        or gives no full answer. The second connection asks `PSDIRAC ?` right before the
        command. The list is the file `src/speaker_text.rs` of the driver, which the tool also
        builds.
      An answer that is missing or late counts as not known. `simple_commands` names each
      command that was not sent with the reason and does not count it as sent. `restore::write`
      asks right before each line that it sends (`Link::stop` in `send_range`), also in the
      retry: a source, a speaker preset or a Dirac filter line before it can change the answer.
      `send_order` puts the saved line that selects a filter after the last saved line of the
      list, so the filter is still off when these lines are sent. It does this after the block
      rules of the library: an allow line (`PSDIRAC OFF`) stays in its place, the filter line
      only moves to a later place and so stays after the lines that it blocks, and no rule
      blocks the filter itself. A filter that is active at the start of the set back still
      holds the lines back.
      A line that is not sent is named in the note, counted as not sent and not kept in the
      restore file. No other check of the sim sends a command of the list.
    - `tools/manual_test.sh` sends no receiver command of its own for the speaker settings.
    - Not in the list: the effect speaker selection, the speaker virtualizer, the tactile
      channel, the tactile transducer switch, the LFE level, the IMAX subwoofer mode and the
      speaker presets. The maintainer listed the settings of the rule; these are not in it.
    - Alternative: refuse only subwoofer off, while a filter slot holds a filter (the first
      version of this decision). Rejected: the receiver protects all speaker settings while a
      filter is active, and the slots say nothing about the filter in use. A user with filters
      could never turn the subwoofers off.
    - Alternative: refuse only while a filter is known to be active. Rejected: before the filter
      is read, the command would be sent.
    - Alternative: ask `PSDIRAC ?` in the driver before the command. Rejected: the state has the
      filter after the start, and a wait in a command is not needed for the safe side.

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
  command turns it on again. While a Dirac Live filter is active the command is not sent
  (decision 15).
- [A speaker setting changes under an active Dirac Live filter and the receiver reports its
  filter slots as empty] → the driver and remote-sim do not send these commands while a filter is active or
  not known (decision 15).
- [The driver sends subwoofer off while the Dirac Live filter is off, which is the order after
  which a Denon AVC-A10H reported its slots as empty] → accepted by the maintainer for the
  driver. remote-sim never sends subwoofer off while a slot holds a filter.
- [A receiver with Dirac Live never reports its selected filter, for example in HTTP mode] →
  the commands of the speaker settings are never sent to it. The log has the reason at info
  level, and the README names it.
- [The filter in the state is old] → the receiver sends `PSDIRAC` on a change, and the driver
  asks again after a speaker preset change, after a telnet reconnect, when the main zone goes on
  and on each connection. After a speaker preset change and a telnet reconnect the commands are
  refused until the answer is in (decision 15). Between another change on the receiver and its
  `PSDIRAC` line a command can still be sent.
- [The receiver does not answer the filter query after a speaker preset change or a telnet
  reconnect] → the commands of the speaker settings stay refused, also with the filter off. The
  driver asks again after each command, and a new connection reads the filter at its start.
  Accepted by the maintainer.
- [Bass sync or the dialog level is refused although the receiver would take it] → accepted:
  they were never sent with an active filter, so they are on the safe side (decision 15).
- [A user sends text that changes the speaker setup in another way, for example with the setup
  menu] → not covered.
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
- Decision 15: does a receiver in standby answer `PSDIRAC ?`? Not tested: the driver asks again
  when the main zone goes on. Which speaker commands does a receiver take while a filter is
  active, and what do they do to the filters? Known only for the effect speaker selection, the
  speaker virtualizer, the tactile channel and LFE level steps: an AVC-A10H kept its filters.
  The commands of the list are not to be tested on a receiver with filters.
- The Purpose text of the `number-entities` spec names only bass and treble. A delta cannot change
  it; fix it at archive time.
