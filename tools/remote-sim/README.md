# remote-sim

`tools/remote-sim` is a program that acts as the Remote and runs all tests that do not need a real Remote, with a
real receiver. `tools/manual_test.sh` runs the tests that need a real Remote (see
[Device tests](../../docs/development.md#device-tests)). Run `tools/remote-sim` first.

> [!WARNING]
> The tool changes many receiver settings and sets them back, but the set back is not perfect. It does not send
> commands for settings that it cannot read, but a set back can still miss a value or set a wrong one. Make a
> backup of the receiver settings before you run it, for example with the save of the configuration in the web
> page or the app of the receiver. `simple_commands` prints this warning when it starts.

Contents:

- [Run](#run)
- [Results](#results)
- [What it does](#what-it-does)
- [Safety rules for the volume](#safety-rules-for-the-volume)
  - [Mute guard](#mute-guard)
  - [Set back at the end](#set-back-at-the-end)
- [Ctrl-C and other signals](#ctrl-c-and-other-signals)
- [Safety rules for Dirac Live](#safety-rules-for-dirac-live)
- [Volume watch](#volume-watch)
- [Restore file](#restore-file)
- [How settings are set back](#how-settings-are-set-back)
- [Checks](#checks) (a table of all checks, then one entry for each check)
- [Source set back after a question](#source-set-back-after-a-question)
- [Questions on the terminal](#questions-on-the-terminal)
- [Options](#options)
- [Log files](#log-files)
- [Checks of the tool](#checks-of-the-tool)

## Run

```shell
cargo run --manifest-path tools/remote-sim/Cargo.toml -- <receiver address>
```

- Before it starts the driver, the tool builds it with `cargo build --locked` (the dev profile) in the
  repository folder. It starts the binary that cargo names, so the target folder of cargo is used, for example
  from `CARGO_TARGET_DIR`. If the build fails, the tool stops before it connects to the receiver.
- `--release` builds the driver with `cargo build --release --locked`. The release build takes much longer.
  Use it when the result depends on the speed of the driver: the times of `start_commands`, the times after
  the connect in the note of `standby`, or the last run before a release. The tool itself needs no release
  build.
- It starts the driver without mDNS.
- The results go to `test-results/remote-sim-results-<time>.md` in the repository folder. See
  [Results](#results).
- On a terminal, the checks with "asks" in the column "Person" of [Checks](#checks) ask questions, so a person
  must be there. Without a terminal no question is asked. Most of these checks or their parts are then skipped,
  and a check that must ask you to set the source back fails. See
  [Questions on the terminal](#questions-on-the-terminal).

To check only the selects and the switches:

```shell
cargo run --manifest-path tools/remote-sim/Cargo.toml -- <receiver address> \
  --only selects,select_sweep,extra_entities --no-power
```

`--only` always adds the base steps `setup`, `entities` and `states` and the end steps `restore_power` and
`log`. See `--only` in [Options](#options).

Exit codes:

| Exit code          | Meaning                                                                                    |
|--------------------|--------------------------------------------------------------------------------------------|
| 0                  | No check failed.                                                                           |
| 1                  | At least one check failed.                                                                 |
| 2                  | The tool stopped before the first check, for example wrong options or a failed build.      |
| 130, 143, 129, 131 | A signal came. See [Ctrl-C and other signals](#ctrl-c-and-other-signals).                  |

After a signal, the exit code is the code of the signal, also if a check failed.

## Results

The tool writes the results file `test-results/remote-sim-results-<time>.md` in the repository folder at the
end of the run. `<time>` is a time stamp in seconds since 1970-01-01, taken after the build of the driver. The
tool makes the folder if it is missing, and prints the summary and the path of the file.

The file has one line for each step that ran, then an empty line, then the summary. The tool also prints each
line on the terminal when the step ends. A line starts with a tag, the name of the step and the time that the
step took. A note follows if the step gave one, and your answers to its questions in `[owner: ...]`:

```text
<tag>  <step> (<time> ms): <note> [owner: <answers>]
```

| Tag    | Meaning                                                                                          |
|--------|--------------------------------------------------------------------------------------------------|
| `PASS` | The check passed.                                                                                |
| `SKIP` | The check, or a part that it needs, did not run, and nothing failed. The note says why.          |
| `FAIL` | The check failed. The note says what failed.                                                     |
| `STOP` | A signal stopped this step. See [Ctrl-C and other signals](#ctrl-c-and-other-signals).           |

- A step that did not run has no line: the options leave it out, `metadata` or a base step failed, or a signal
  stopped the run before it.
- A `STOP` line for a signal between two steps has no step name and no time.
- The summary has the number of failed and of skipped checks: `<n> checks failed, <m> skipped`. After a signal
  it also names the signal, see [Ctrl-C and other signals](#ctrl-c-and-other-signals).
- A `FAIL` line gives the exit code 1, unless a signal came. A `SKIP` line does not change the exit code. See
  the exit codes in [Run](#run).

## What it does

A run has these steps:

1. The tool builds the driver (not with `--no-build` or `--driver`).
2. If a [restore file](#restore-file) of an earlier run is there, the tool connects to the receiver and sets
   the saved settings back.
3. It starts the driver, with its configuration and its log in a temporary folder. It prints the path.
4. It connects to the driver as the Remote, over WebSocket.
5. `metadata` runs, then the base steps: `setup` adds the receiver to the driver, `entities` reads the entity
   list, and `states` subscribes the entities and waits until the receiver is available. `states` also opens a
   second connection of the tool to the receiver (not with `--no-oracle`). The checks compare the values of the
   driver with this connection.
6. The other checks run in the order of the table in [Checks](#checks). If `metadata` or a base step fails,
   they do not run.
7. The end steps run: `restore_power` sets the power, the mute state and the volume back, and `log` checks the
   driver log.
8. The tool stops the driver and writes the results file (see [Results](#results)).

The rules of the `simple_commands` check (which commands it sends and which not) are in its entry:
[`simple_commands`](#simple_commands).

General rules:

- It opens a second connection to the receiver and checks that every select and sensor shows what the receiver
  has, after each change. The source select and sensor are not compared when two sources of the receiver have
  the same name (a source without a name counts with its display name).
- A read on the second connection waits for the answers, at most 15 s. Queries of sound settings that the
  current sound mode does not use are asked, but not waited for. A query that the receiver does not answer while
  it answers others counts as not answered after a short quiet time. While the receiver answers none of the
  queries, they are asked again; the note "no answer within 15 s" names the queries that still have no answer
  at 15 s. While the main zone is not on, the first read does not wait.
- After a speaker preset change the receiver can be busy: the tool waits up to 45 s until it answers again.
- The tool connects to the driver with the WebSocket client of the Remote (`ucr-ws-client`). The client reads
  the WebSocket all the time, also during long telnet or HTTP work, so it answers the pings of the driver and
  the driver does not close the connection. Like the Remote, the client also sends a ping every 30 s.
- Some checks ask you to do something. See [Questions on the terminal](#questions-on-the-terminal).
- The checks switch the receiver on and off and change source, sound mode and some settings, and restore them,
  also when a check fails, unless you choose at a question to leave the source as it is.
- A source change stops HEOS and AirPlay, and they do not start again.

## Safety rules for the volume

- The checks never set the volume above -40 dB.
- A power on can start with a higher volume of the receiver: if it is above -40 dB, it is lowered to -40 dB at
  once.
- When `signal` or the Bluetooth part of `media_info` finds a volume above -40 dB, it lowers it and fails.
  `heos` and next and previous of `media_keys` do the same once HEOS plays after you started it; when HEOS
  already plays at the start, `heos` and next and previous of `media_keys` are skipped on a volume above
  -40 dB.
- If only the driver shows that volume and the receiver is not above -40 dB, it first waits up to 5 s for the
  driver to show -40 dB or less: then it does not fail. This wait is watched too.
- If the second connection cannot read the volume, a check that makes sound or changes the source fails. If a
  source must be set back then, it asks you to do it.
- The `mute` check runs only if all of these are true:
  - the mute guard does not hold its mute (see step 6 of the [mute guard](#mute-guard));
  - the mute state is known and the receiver is not muted;
  - the receiver volume is at or below -40 dB;
  - the driver shows the receiver volume rounded down (the player shows whole numbers, 27.5 shows as 27).
- An unmute comes only after the volume is at or below the volume before the change and at or below -40 dB (the
  volume of the receiver, or of the driver without the second connection).
- While the mute guard holds its mute, the `volume` and `power` checks skip too: a volume command or a power on
  can unmute the receiver.
- Each source that a check selects goes through the [mute guard](#mute-guard).
- After a stop with Ctrl-C or another signal, the end steps still run. See
  [Ctrl-C and other signals](#ctrl-c-and-other-signals).
- At the end, `restore_power` sets the power, the mute state and the volume back. See
  [Set back at the end](#set-back-at-the-end).

### Mute guard

The receiver gives the input levels only for the current source, so a new source can be checked only after the
switch. The guard mutes the receiver before the switch and unmutes it only if the levels of the new source pass.

- Only the guard selects a source. Each source that a check selects itself goes through the guard:
  - the `source` check;
  - the source change of `http_mode`;
  - the tuner part of `media_info`;
  - the source commands of `simple_commands`;
  - every set back of the start source;
  - the set back of the saved source from the restore file.
- The checks select the new source through the driver. The set back of saved settings (`simple_commands` and
  the restore file) selects it on the second connection.
- The guard asks, mutes, reads the pages, selects the source from before and unmutes on the second connection.
- Each value of the receiver that the guard uses comes from a question that the receiver answered at that time.
- A receiver that was muted before the guard stays muted.
- Sources that you select yourself after a question (`NET` for HEOS, `BT`) do not go through the guard.

The steps:

1. It asks the mute state and the source. If the receiver is not muted, it mutes it.
   - No source is selected if one of these is true:
     - a query is not answered;
     - the mute state or the source is not known;
     - for a select through the driver, the driver has no single name for the new source or the source from
       before;
     - the mute fails.
   - The check (or the part) then skips, `http_mode` and `simple_commands` only add a note, and a set back
     fails.
   - After a failed mute it tries to unmute with the rule of step 4.
2. It selects the source and waits until the receiver has it.
   - The wait has one rule for every select. For a select through the driver, the driver must show the name of
     the source and then the second connection must report it. For a select on the second connection, only the
     second connection counts.
   - A try that does not get there is sent again, at most 3 times in all.
   - The driver refuses a command only with the code 501; any other answer counts as sent. A command that the
     receiver state does not allow, or that came while the receiver was not connected, is answered OK and
     counts as sent: the guard waits, and the try fails.
   - If the driver refuses a source command of `simple_commands` on the first try, nothing reached the
     receiver: the guard reads no levels, selects nothing back, only unmutes as in step 4, and the note lists
     the command as refused.
   - A refusal after an earlier try (also a try that ended in an error), or a refusal of a source select of the
     media player, fails that try.
   - A select that was tried counts as a source that is not checked until the guard checks it (see step 6).
     Only a guard that tried no select, or got that first refusal, never holds its mute for this reason.
   - The `source` check switch time runs from the first select until the receiver has the source.
   - If the source is not known on the second connection, nothing is asked, muted or selected: the check (or
     the part) skips, or the check fails; `simple_commands` adds a note.
3. It reads the source names and input levels pages again (once more after 1 s if the read fails).
4. If the levels pass (see `--avoid-sources` in [Options](#options)), it unmutes, but only if it muted the
   receiver itself, and only while the receiver volume is at or below -40 dB and at or below the volume at
   the start of the check (for the restore file: the volume before the set back).
5. If the levels do not pass, cannot be read, or the select failed, it selects the source from before again on
   the second connection while the receiver is still muted. It waits by the rule of step 2 (for a select
   through the driver, also until the driver shows the name of that source). Then it unmutes with the rule of
   step 4. What the caller does then:
   - A new source skips the check (or the part), or fails it if the select failed.
   - `http_mode` adds the note "source not changed".
   - A set back of the start source fails, and the check asks you to set the source back.
   - `simple_commands` sends no more source commands and adds a note.
   - The set back from the restore file stops.
   - If the source from before cannot be selected again, the source is not checked: the guard holds its mute
     as in step 6, also if the receiver was muted before the guard. If the guard muted the receiver itself, it
     is a stop as in step 6; else the check fails.
6. The guard holds its mute for the rest of the run and after it, if one of these is true:
   - an unmute of the guard is not allowed (the volume is above a limit or not known) or fails;
   - the current source is not checked (see step 5 and the last point of this step).

   While the guard holds its mute:
   - The receiver stays muted, or, if the mute of the guard failed, it is not unmuted. Unmute it by hand.
   - No part of the tool unmutes it: not later guards, not the `mute` check (it skips) and not
     `restore_power`.
   - No part of the tool switches the receiver on, because a power on can unmute it. A check that needs it
     skips: "the mute guard holds its mute: the receiver is not switched on". A power off still works.
   - No guard selects a source, also if the receiver is muted: the guard gives "the mute guard holds its mute:
     no source is selected".
   - The guard stops the check like a volume rise that was not lowered (see the
     [volume watch](#volume-watch)): the check fails, selects no more source, and asks you to set the source
     back.
   - `simple_commands` sends no more commands and its set back selects no source.
   - The set back from the restore file stops; at the start of a run the file stays.
   - If the volume watch ends a wait after the guard tried a select and before it checked the source, the
     levels of the source were not checked: the guard holds its mute, also if the receiver was muted before
     the guard, and the receiver stays muted until you unmute it by hand.

### Set back at the end

`restore_power` sets the power and the mute state back to the start. With the second connection, it also lowers
the volume to the start volume (not above -40 dB) if it is higher.

- While the mute guard holds its mute (see step 6 of the [mute guard](#mute-guard)), it does not unmute and
  does not switch the receiver on: it skips and says why.
- It does not wait for a volume answer while the main zone is known to be off or in standby. If the receiver
  does not answer the volume query, it starts new queries for up to 30 s, and each query waits up to 25 s for
  its answer.
- The power at the start is the power of the main zone on the second connection. `states` fails if the driver
  does not show that power within 5 s. Without the second connection, or if it does not know the power, the
  receiver counts as on unless the driver shows `OFF`.
- A receiver that was off gets no `off` command only if the driver shows `OFF` and the second connection does
  not say that the main zone is on. After an `off` command, the second connection must see the main zone go
  off within 10 s, else `restore_power` fails.

## Ctrl-C and other signals

| Signal          | Example           | Exit code |
|-----------------|-------------------|-----------|
| Ctrl-C (SIGINT) | Ctrl-C            | 130       |
| SIGTERM         | `kill <pid>`      | 143       |
| SIGHUP          | a closed terminal | 129       |
| SIGQUIT         | `Ctrl-\`          | 131       |

- SIGTERM, SIGHUP and SIGQUIT count like Ctrl-C, on macOS and Linux only, from the first start of the driver
  on. The texts name the signal. The exit code is 128 plus the signal number.
- After a closed terminal, the texts of the tool are lost; the results file has the report.

The first signal while the checks run:

- It stops the check that runs, at the point where it waits, and no other check starts. The tool says so on the
  terminal.
- The stopped check can leave the driver stopped or with another configuration. So the tool gets the driver
  ready:
  1. It stops the driver.
  2. It writes back the `config.json` that it read after the `states` step. A stop before the end of `states`
     keeps `config.json` as it is.
  3. It starts the driver again and connects a new Remote.
  4. If the `entities` step has read the media player entity, it reads the entity states and waits until the
     receiver is available and the media player shows its power state.
- Then the end steps `restore_power` and `log` run.
- The report gets a `STOP` line for the stopped check, the summary ends with "stopped by" and the name of the
  signal, for example "stopped by Ctrl-C", the results file is written and the exit code is the code of the
  signal.
- If the stopped check noted a volume failure (a rise, or a volume read or lowering that failed), the `STOP`
  line names it and the check counts as failed.

What is set back after such a stop:

- The end steps set back only the power, the mute state and a volume above the start volume.
- What the stopped check changed is not set back: for example the source, the sound mode, the dimmer, a
  select, the tone control, the bass, the sleep timer, or HEOS that plays or is paused. Check these by hand.
- The settings and the source of `simple_commands` and `settings_restore`, and the LFE level and the audio
  delay of `sound_number_steps`, are in the [restore file](#restore-file): the next run sets them back at its
  start.
- If the stop comes while the mute guard has tried a select and has not checked the source, the guard holds its
  mute as in step 6 of the [mute guard](#mute-guard): `restore_power` does not unmute and does not switch the
  receiver on, and you unmute by hand.
- If the stop comes after the guard muted and before it tried a select, the source is not changed and
  `restore_power` unmutes by its normal rule.

The first signal while the end steps run:

- It does not stop them. The tool says so on the terminal, and the end steps run to their end.
- The summary names the signal, for example "SIGTERM while the end steps ran", the results file is written and
  the exit code is the code of that signal.

A second signal:

- A second signal that is Ctrl-C, SIGTERM or SIGQUIT ends the tool at once, also if it is not the same signal
  as the first. This holds at two times:
  - while the tool gets the driver ready after the stop of the checks (driver stop, `config.json`, driver
    start, new Remote, read of the entity states, wait until the receiver is available, wait for the power
    state);
  - while the end steps run.
- The driver is stopped and nothing more is set back.
- The results file is written with the checks until then, a `STOP` line for the step that was stopped or that
  ran (no line if there is no such step), and a summary that starts with "NOT COMPLETE" and names the signal.
- The exit code is the code of the second signal.
- Check the power, the mute state and the volume by hand. A receiver that the guard muted stays muted, and the
  next run takes muted as its start state.
- The same holds after a crash of the tool, but then no results file is written.
- Signals of the same kind that come very close together can count as one. If a second signal does not end
  the tool, send Ctrl-C, SIGTERM or SIGQUIT again.

SIGHUP:

- SIGHUP counts only as the first signal. A SIGHUP after another signal (also after a SIGHUP) is ignored: it
  never ends the tool at once and does not change the exit code. So a terminal that closes cannot end the end
  steps, which set the receiver back. The tool says one time that it ignored a SIGHUP.
- The tool takes SIGHUP, SIGINT, SIGTERM and SIGQUIT also when the parent process set them to ignore. So
  `nohup` does not keep the checks running: a SIGHUP as the first signal stops the checks, and the end steps
  run.

A signal before the first check ends the tool at once:

- During the driver build and the set back of the restore file, the tool has not taken the signals. Ctrl-C
  and, on macOS and Linux, SIGTERM, SIGHUP and SIGQUIT end it as they end any program, without a text of the
  tool. A signal that the parent process set to ignore does nothing there.
- During the driver start and the connect of the Remote, Ctrl-C and, on macOS and Linux, SIGTERM, SIGHUP and
  SIGQUIT end it. The tool says "the tool ends before the first check", stops the driver and ends with the code
  of the signal.
- A stop during the set back of the restore file keeps the file, and a receiver that the guard muted stays
  muted.

A signal after the last step:

- Ctrl-C or another signal skips the wait for the close of the second connection. The driver is still stopped
  and the results file is still written.
- The summary ends with, for example, "Ctrl-C after the last step" and the exit code is the code of that
  signal.
- A SIGHUP does this only as the first signal of the run.

The driver process:

- On macOS and Linux the driver has its own process group, so Ctrl-C, `Ctrl-\` and a closed terminal go only to
  the tool, not to the driver. The tool stops the driver on each path.
- A panic of the tool stops the driver.
- A signal that the tool cannot take, for example SIGKILL, or a crash that ends the process at once leaves the
  driver running: the terminal does not stop it. The tool sends nothing more to the receiver, but the driver
  stays connected to it and keeps the port; the next run says that the port is in use. Stop the driver by
  hand: find its process id with `lsof -i :19090` (the port of `--port`), then `kill <pid>`.

## Safety rules for Dirac Live

A receiver changes its speaker settings only after a warning in its own menu while a Dirac Live filter is
active, but it takes some commands without one. After subwoofer off, a Denon AVC-A10H reports all Dirac Live
filter slots as empty and ignores a filter selection, until the receiver is powered off and on again. So the
tool has two rules. For both, the second connection asks the receiver right before the command. The tool does
not use the values of the driver, so the rules also hold when the driver is wrong. An answer that is missing or
late counts as not known.

1. No command that turns the subwoofers off is sent while a Dirac Live slot of the receiver holds a filter, or
   while the slots are not known (`OPDLS ?`). This is stricter than the rule of the driver, which looks only
   at the active filter: `simple_commands` turns the filter off and then sends every command, and that is the
   order after which the receiver reported its slots as empty.
   - A receiver with Dirac Live gets the command only when it answers now that all three slots are empty. A
     receiver without Dirac Live gets it unless a slot reports a filter.
   - `simple_commands` does not send `SUBWOOFER_OFF` and `SUBWOOFER_TOGGLE` then. It sends `SUBWOOFER_ON` only
     when the saved settings have the subwoofers on: else the set back would have to turn them off. A command
     of another command file whose text sets `PSSWR` or `CVSW` to on or off follows the same rule.
2. No command that changes a speaker setting is sent while the receiver reports an active Dirac Live filter, or
   while the filter is not known (`PSDIRAC ?`). The list is the one that the driver uses
   (`changes_speaker_setting` of the library, see "Speaker settings and Dirac Live" in the README of the
   driver): subwoofer off, the subwoofer levels and
   level adjust, the channel levels without the tactile channel, the center level, front height, the surround
   back mode, bass sync, the dialog level and dialog level adjust. A receiver without Dirac Live gets these
   commands. The effect speaker selection and the tactile channel are not in the list and are sent.

- `simple_commands` names each command that was not sent, with the reason, and does not count it as sent.
- The set back asks right before each saved line that it sends, also in its retry and for
  `remote-sim-restore.txt` at the start of a run: a source, a speaker preset or a Dirac filter line before it
  can change the answer. A line that is not sent is named in the note with the reason and counted as not sent.
  It is not kept in the file. The receiver then stays different from its start value, and the note is the only
  place that has the value: set it by hand.
- The set back sends a saved line that selects a Dirac Live filter after the last saved line of the list of
  rule 2, also after a saved subwoofer off line. The filter is still off then, so rule 2 lets these lines
  through. Rule 1 still holds a subwoofer off line back. The filter line stays after the saved lines that an
  active filter blocks (see [Settings that block others](#settings-that-block-others)), and a line that turns
  the filter off keeps its place. A filter that is active at the start of the set back still holds the lines of
  the list back.
- No other check sends a command of these lists: the subwoofer switch and the level numbers are only compared
  with the receiver.
- Do not turn the subwoofers off by hand, or change the speaker setup, on a receiver with Dirac Live filters
  during a test.

## Volume watch

A check that makes sound reads the receiver volume about every second while it waits and sound can play:

- while a question asks you to play something or to set the source back;
- while it waits for the signal, the source, Bluetooth or HEOS after your answer;
- while HEOS plays in `heos` and next and previous of `media_keys` (also when HEOS already plays at the start)
  and while HEOS is paused at their end;
- while a source that the check selected plays or is set back;
- while `http_mode` changes the sound mode and the bass and sets them back;
- while `sound_mode`, `select_sweep`, `extra_entities` and `sound_number_steps` change a setting and set it
  back;
- while `simple_commands` and `settings_restore` set the settings back;
- while `simple_commands` compares the entities after its source commands and at the end.

What happens:

- If the volume goes above the volume at the start, the wait ends, the volume is set back and the check (or the
  part) fails. This is also true when the volume goes up at the same time as your answer.
- Right after each wait ends, also after s + Enter, the end of the input, an error or a time-out, the volume is
  read once more and set back the same way.
- A volume read waits up to 25 s for its answer: the check can ask many queries on the second connection at
  the same time, for example when it reads all values again (about 11 s on a real receiver), and the volume
  query is sent after them. Meanwhile a rise is seen only when the answer comes.
- If a volume read or a lowering fails, the check fails, and for the rest of the check it asks no more sound
  questions, sends no sound command and selects no source: if the source changed, it asks you to set it back.
- A rise is always in the result, also when the check stops with another error.
- If the wait ends while the set back is in its Auro detour (see [Auro settings](#auro-settings)), the receiver
  can stay in the Auro-3D sound mode until the next run sets the settings back.
- The volume at the start is the receiver volume: a check that makes sound is skipped without the second
  connection. When HEOS already plays at the start, the check only reads the volume at the start.

## Restore file

The settings that the simple commands change and the source are saved in `remote-sim-restore.txt` in the
repository folder first. `sound_number_steps` saves the LFE level, the audio delay and the source there.

- If a run stops before they are set back, the next run sets them back at its start. After it connects, it
  builds its queries from the fixed list and the library query of each line of the file that the receiver may
  have. It never adds the volume, the mute, the quick select, Smart Select or a query of another zone. It then
  reads the queries of the lines of the file and the source query. When it sends a Dirac line again, it also
  reads the values that a Dirac filter changes: tone control, bass, treble, MultEQ, Dynamic EQ, reference level
  and dynamic volume. A line of a setting whose query the receiver does not offer now is not sent.
  When all other lines were set back, the file then keeps only such lines and the source as a line that is
  never sent, so a later run sends them only while that source is selected. The note names these lines apart
  from the lines that are never sent. If the receiver will not offer these settings again, remove the file by
  hand.
- While the file is still there, the checks that change these settings are skipped.

How the saved lines are sent is in [How settings are set back](#how-settings-are-set-back).

### Reading and saving the settings

- If the source is not read, the check is skipped.
- A source that may not be selected is saved only as a line that is never sent.
- A sleep timer that counts down is not saved: an old value would set a longer time. `settings_restore` is
  skipped while the sleep timer counts down.
- If a value changes while the settings are read (two different answers to one query, for example `PSBAS 50`
  and `PSBAS 52`), the read is refused: the check is skipped, or the set back fails, and the text names the
  lines. If only the sound mode changes while the settings are saved (it follows the input signal), its
  lines are left out, the other settings are saved and set back, and the result names the left out lines.
  The reads of the set back refuse such a change.

## How settings are set back

The set back sends the saved lines of the [restore file](#restore-file): at the start of a run, and at the end
of `simple_commands`, `settings_restore` and `sound_number_steps`.

### Lines that are never sent

The note on the terminal names them:

- lines of the file that do not set a saved setting;
- an All Zone Stereo line other than `MNZST OFF` (All Zone Stereo on can switch on other zones);
- a second answer to a query that has only one answer line. The channel levels have one line for each channel
  and the subwoofer levels one line for each subwoofer. The Bluetooth output, the tactile channel level, the
  dialog level and the subwoofer level answer with an on or off line and a value line. Each of these lines is
  kept once.

A line of a setting whose query the receiver does not offer now is not in this list: it stays in the file for a
later run (see [Restore file](#restore-file)), and the note names it apart.

A left-out line that sets a value counts as the answer to its query, so a later line of the same kind is left out
too.

### When nothing is set back and the file stays

- At the start of a run, the volume before the set back is not known or is above -40 dB (the same rule as for
  `settings_restore`). The note says which of the two. If it is above -40 dB, lower the volume and start the
  tool again. If it is not known, the note gives the error of the volume read.
- The file has a source line that is never sent and also a source line that would be sent.
- The file has no source line: the settings could go to another source. The same holds while the main zone is
  not on.
- Some settings are kept for each source, so if the source cannot be set back and is not the saved source
  already, nothing is set back. This is also true at the end of a check, and when the source must be set back
  while the main zone is off.

The source is set back only if the main zone is on, exactly one source was saved, and both the saved source and
the current source may be selected (see `--avoid-sources` in [Options](#options)). The saved source is
selected with the [mute guard](#mute-guard). If the guard does not unmute in the set back at the start of a
run, it holds its mute for the whole run and after it (see step 6 of the mute guard).

### When the set back stops

- If the saved source was the source at the start of this set back, the source rule was not checked: if the
  source changes before or while the settings are sent (each read of the receiver checks it), nothing more is
  sent and the file stays.
- If the receiver does not take the saved source or the saved speaker preset, nothing more is set back and the
  file stays: the other settings could change the settings of another source or preset. This is also true if the
  receiver loses the saved source during the set back, and if the saved source does not pass the mute guard.
- The note says why the set back stopped.
- If the source changed and the set back of `simple_commands` stopped early, it asks you to set the source back.
  `settings_restore` then sets only the sleep timer back and removes the file: it changes no other setting.

### Settings that block others

Some settings block others: the receiver ignores a change of the blocked setting while the blocking setting
does not have a certain value. For example a Dirac filter blocks tone control, Dynamic EQ, reference level,
dynamic volume, LFC and containment amount, Dynamic EQ off blocks the reference level, tone control off blocks
bass and treble, and tactile transducer off blocks the tactile channel. The set back uses the rules of the
library. When it sends a blocked setting, it first sets the blocking setting to the value that allows the
change, and sets it back to its saved value after the last blocked setting. Inner settings go back first: tone
control and Dynamic EQ before the Dirac filter. After a Dirac line it waits 1 s when a setting that the filter
blocks follows. A blocking setting that the receiver already has at the value that allows the change is not
sent, unless a line of an outer blocking setting is sent too: that line can change it.

### Auro settings

The receiver takes the Auro settings (Auro-3D mode, Auro-Matic preset and strength) only in an Auro sound mode
(Auro-3D or Auro 2D Surround). It still answers their queries in other modes. The library has a block rule for
this. When the set back sends Auro lines, it first picks one way into an Auro mode:

1. The saved sound mode is an Auro mode: it is sent first, unless the receiver already has it.
2. The saved sound mode is not an Auro mode: it goes back after the Auro lines. This way is used only when the
   volume is known and at or below -40 dB, and the library can select the saved sound mode. If the receiver
   already reports an Auro mode, no sound mode is sent first. Else a detour selects Auro-3D first.
3. There is no saved sound mode line (for example `MS?` had no answer at the save), and the receiver already
   reports an Auro mode: no sound mode is sent.
4. Else there is no way: there is no saved sound mode line and the receiver is not in an Auro mode, or the
   volume or the saved sound mode does not allow way 2. The Auro lines are not sent and count as not set back,
   the note gives the reason, and the file stays.

For the first three ways the set back follows one rule: it waits up to 5 s until the receiver reports an Auro
mode, waits 0.5 s, sends the Auro lines, and reads them back in the Auro mode after 1 s. Each Auro line gets one
result from all passes of the set back: the newest read in an Auro mode that asked for the line decides if it has
an answer. If it has no answer, or no such read was made, the last read decides. A saved sound mode is selected by
its group, for example `DOLBY AUDIO-DSUR` with `MSDOLBY DIGITAL`: the name that the receiver reports is not a
command.

- After the Auro lines, a saved sound mode that is not an Auro mode is always sent, also after an error.
- If the receiver does not report an Auro mode, the Auro lines are not sent. This is only a note, like a sound
  mode that the receiver does not take, and does not keep the file. A line that an earlier pass of the same set
  back sent in an Auro mode is not a note: it is judged as above, and if it is not taken it counts as not set
  back.
- If the receiver is still in an Auro mode at the end, the saved sound mode line counts as not set back, and the
  file stays.

### Sound mode and reads

A sound mode that the receiver does not take is only a note and does not keep the file: the input signal can limit
the sound modes.

A read is skipped with "telnet events were lost during the read" if the tool could not keep up with the telnet
lines of the receiver: an answer can then be missing. A check that only read is skipped. A set back stops, also
before its first line is sent, and the restore file stays: in a check this is a failure, at the start of a run
the note says so.

A read waits for the answers, at most 15 s, by the rules in [What it does](#what-it-does). The queries that
still have no answer at 15 s are printed on the terminal, and the note of the settings that were not set back
names them: the receiver may have taken such a setting but not reported it. For the read before the simple
commands, the note of the commands left out because their value was not saved names them.

### Volume during the set back

- At the start of a run, the volume is read before the set back. If it is not known or above -40 dB, nothing
  is sent (see
  [When nothing is set back and the file stays](#when-nothing-is-set-back-and-the-file-stays)). After the set
  back a volume above that volume is lowered to it (it is never raised), and the note says so.
- At the end of `simple_commands` and `settings_restore`, the set back is watched (see the
  [volume watch](#volume-watch)): a rise is set back and the check fails. A volume above -40 dB after the set
  back is lowered to -40 dB and the check fails. A volume that is not known fails the check too. In both cases
  `simple_commands` asks you to set the source back if it changed.
- `settings_restore` is skipped if no volume is known or the volume is above -40 dB.
- If a volume read or a lowering failed while the simple commands were sent or set back, the set back selects
  no source: if the source changed, it asks you to set it back.

## Checks

The table is in run order. The name of each step links to its entry below the table. The entries are in the
same order.

The column "Runs" says when a step runs:

- default: in a run without `--only`, or when `--only` names it.
- base: in every run, also with `--only`, because the other checks need it. `--skip` refuses it.
- end: at the end of every run, also with `--only` and `--skip`, and after a stop with a signal.
- `--only`: only when `--only` names it.

`--skip` leaves out a default step and an `--only` step, see `--only` and `--skip` in [Options](#options).

The column "Person" says if the step asks on the terminal, see
[Questions on the terminal](#questions-on-the-terminal):

- asks: the step asks a question, unless it is skipped before.
- asks when needed: the step asks only in some cases, see its entry below.
- no: the step asks nothing.

| Step | Runs | Person | What it checks |
| --- | --- | --- | --- |
| [`metadata`](#metadata) | default | no | The driver gives its version and its metadata, with the driver id and a setup schema. |
| [`setup`](#setup) | base | asks when needed | A new setup adds the receiver, and the probe of the setup is saved. |
| [`entities`](#entities) | base | no | The driver has the expected entities, each with a valid id and an English name. |
| [`states`](#states) | base | no | The receiver gets available, and the start of the second connection does not make the driver lose it. |
| [`position_sends`](#position_sends) | default | no | The number of position sends at the start and with no action. |
| [`values`](#values) | default | no | The values of the driver match the second connection. |
| [`signal`](#signal) | default | asks | The signal sensors with an HDR source and with an SDR source. |
| [`heos`](#heos) | default | asks when needed | The media player matches a second HEOS connection, with pause and play, the `repeat` and `shuffle` features and a wake-up. |
| [`media_keys`](#media_keys) | default | asks when needed | The navigation and playback keys of the media player. |
| [`media_info`](#media_info) | default | asks | The media info of the tuner and of Bluetooth. |
| [`remote_ui`](#remote_ui) | default | no | The remote entity has its simple commands, pages, button mapping and the `send_cmd` feature. |
| [`standby`](#standby) | default | no | A standby and a wake-up of the Remote: the driver connects again and shows no unknown value. |
| [`remote_wake`](#remote_wake) | default | no | A new Remote connection gets a known state of the media player at once. |
| [`quick_wake`](#quick_wake) | default | no | Standby and wake-up events with short gaps end in one connect. |
| [`unused_receiver`](#unused_receiver) | default | no | A receiver without subscribed entities is not connected. |
| [`selects`](#selects) | default | no | The dimmer and the ECO mode select change, and the sensor of each follows. |
| [`remote_commands`](#remote_commands) | default | no | `send_cmd` with repeat, `send_cmd_sequence` and the stop of a run, with the dimmer. |
| [`standby_run`](#standby_run) | `--only` | no | A standby of the Remote stops a long run of the remote entity. |
| [`suspended_wake`](#suspended_wake) | default; macOS and Linux only | no | A standby and a wake-up that the driver reads at the same time after it was stopped. |
| [`dirac_power_probe`](#dirac_power_probe) | `--only`; not with `--no-power` | no | The answers to `PSDIRAC ?` around a power off and on. No pass rule. |
| [`mute`](#mute) | default | no | Mute and unmute. |
| [`source`](#source) | default | asks when needed | Another source is selected and set back, and a source without media shows its name as the title. |
| [`sound_mode`](#sound_mode) | default | no | Another sound mode is selected and set back. |
| [`volume`](#volume) | default | no | One volume up step below the start volume, and the set back. |
| [`power`](#power) | default; not with `--no-power` | no | The receiver switches off and on. |
| [`abort_setup`](#abort_setup) | default | no | A command works while a setup is open, and all stays after its abort. |
| [`setup_off`](#setup_off) | `--only`; not with `--http` | no | New setups while the main zone is off. |
| [`http_mode`](#http_mode) | default; not with `--http` | asks when needed | The driver in HTTP mode, and the switch back to telnet. |
| [`configure_options`](#configure_options) | default | no | "Show all sources" changes the source list without a restart of the driver. |
| [`volume_step`](#volume_step) | default | no | The setup option for the volume step: 1 dB and 0.5 dB. |
| [`hold`](#hold) | `--only`; needs `UC_PRESS_AND_HOLD=1` | no | Press-and-hold of `volume_down` on the remote entity and on the media player. |
| [`probe_again`](#probe_again) | default; with telnet only | asks when needed | A new probe from the configure page is saved. |
| [`backup_restore`](#backup_restore) | default | no | A backup can be restored, and the entities stay the same. |
| [`unreachable`](#unreachable) | default | no | An address where nothing answers: the receiver gets unavailable, and a command is answered. |
| [`config_file`](#config_file) | default | no | `config.json` has the fields of the Python integration and a valid id. |
| [`address_lookup`](#address_lookup) | default | no | The driver finds the receiver again when the stored address is wrong. |
| [`driver_restart`](#driver_restart) | default | no | The driver ends by itself after SIGTERM and has the same entities after the start. |
| [`start_commands`](#start_commands) | `--only` | no | The time of commands right after the start of the driver. No pass rule. |
| [`debug_log`](#debug_log) | default | no | The log level page of the advanced setup. |
| [`python_config`](#python_config) | default; with telnet only | no | The driver takes a `config.json` of the Python integration. |
| [`broken_config`](#broken_config) | default | no | With a `config.json` that is not valid JSON, the driver runs and moves the file away. |
| [`select_sweep`](#select_sweep) | default | no | Every option of the selects, and the set back. |
| [`extra_entities`](#extra_entities) | default | no | The tone control switch and the bass level change and are set back. |
| [`sound_number_steps`](#sound_number_steps) | default | no | One step of the LFE level number and of the audio delay number, and the step back. |
| [`settings_restore`](#settings_restore) | default | no | The save and the set back of the settings that `simple_commands` uses. |
| [`simple_commands`](#simple_commands) | default | asks when needed | The simple commands of the remote entity, and the set back of the settings. |
| [`receiver_restart`](#receiver_restart) | `--only` | no | The driver connects again after a restart of the network of the receiver. |
| [`restore_power`](#restore_power) | end | no | Sets the power, the mute state and the volume back. |
| [`log`](#log) | end | asks when needed | The driver log has no panic and no ERROR line, and the WARN lines are of a known kind. |

### `metadata`

`metadata` asks the driver for its version and metadata. The driver id must be `denonavr_rs` and the metadata
must have a setup schema.

### `setup`

`setup` adds the receiver with a new setup. It waits up to 330 s for the end of the setup.
- It ticks the advanced setup on the intro page and chooses the address on the advanced page.
- An address that is not valid must be refused: the address page must come again.
- The receiver at the address gets the options page; the check keeps its defaults.
- With telnet, the setup ends with the probe of the values that the receiver has. The report shows the absent
  and unknown values.
- If the main zone is off, the driver shows a page; the check asks you to turn the receiver on (Enter probes
  again, s + Enter skips the probe). Without a terminal it skips the probe.
- After a skip, the check fails if the skip changed the probe in `config.json`.
- Without a skip, it fails if the driver log shows that the probe failed, if `config.json` has no probe
  within 10 s after the setup, or if the probe is not complete. A probe without a firmware id only gets a
  note.
- On a receiver with HEOS and a probe of the setup without the HEOS version (HEOS was not ready in time), the
  check subscribes all entities, so that the driver connects, and waits up to 60 s until the driver has added
  the HEOS version in `config.json`.
- With `--http`, the check then sets the connection mode to HTTP on the configure page. It fails if
  `config.json` still has telnet.

### `entities`

`entities` reads the entity list. It needs a media player, exactly one remote entity, the volume dB sensor,
the input source and dimmer selects, more than 6 selects and more than 7 sensors. Each entity needs a valid
id and an English name.

### `states`

`states` subscribes all entities, sends `connect` (the order of the Remote) and waits until the receiver is
available and its power is known. It saves the mute state and the volume at the start. Then it waits until the driver logs the end of its start
(at most 35 s): a second connection that starts at the same time makes the driver start much slower. Then it
opens the second connection (see `--no-oracle` in [Options](#options)). If the start does not end in time, the
step goes on and its note says so. The driver must not lose the receiver when the second connection starts,
and it must show the power of the main zone within 5 s.

### `position_sends`

`position_sends` counts the media player events with `media_position_updated_at` (position sends). It sends
nothing to the receiver and is skipped if the receiver is not on.
- Start: from the driver start until 3 s after the driver logged the end of its start: at most 3 sends, and
  at most 1 with nothing new. Skipped while the media player plays.
- Then it listens 10 s with no action: at most 1 send, or at most 2 while the media player plays (a new HEOS
  sample can come), and none with nothing new.
- Nothing new: the send has the state and the length of the send before it, and, while `PLAYING` with a
  length, the same start (time minus position); else the same position, or while `PLAYING` the same start.
- A failure lists each send with its time after the window start, position, time, state and length.

### `values`

`values` compares the selects, sensors, switches and numbers with the second connection, also the HDR input and
output sensors. An HDR sensor without a value on the second connection is compared only on a receiver with
HEOS, which gives the signal on telnet; the other values that come from a web page are not compared without a
value. The media player volume must be the absolute volume sensor rounded down.

### `signal`

`signal` (after `values`) asks you to play an HDR10 or Dolby Vision source, then an SDR source. Each question
lists the sources in `--avoid-sources`: do not use them. With `--avoid-sources`, the check is skipped if the
source names page cannot be read, or if the input levels of the current source do not pass (see
`--avoid-sources` in [Options](#options)).
- Signal: it waits up to 20 s until the second connection has the signal, else it asks again. HDR means
  BT.2020 or an HDR format on the input or the output. SDR means a known color space without BT.2020 and
  without an HDR format. Then it compares the color space, HDR and pixel depth sensors with the second
  connection. A sensor without a value on the second connection is not compared if the value comes from a web
  page: the page can have failed. The HDR sensors are such sensors only on a receiver without HEOS, which
  gives no signal on telnet: the SDR note then says that HDR was not compared.
- Time: the driver must show the change within the signal check time + 5 s. In HTTP mode this time is rounded
  up to a multiple of 10 s. Without a signal check (a time of 0, or telnet mode on a receiver without HEOS), a
  late change does not fail.
- Skip: the check is skipped without a terminal, the second connection, signal sensors or a source shown by
  the driver, if no volume is known or the higher of the receiver and the driver volume is above -40 dB, and
  if you skip both the HDR and the SDR question.
- Volume: the volume at the start is read before the source names page. If the receiver volume is above it
  after that page and `config.json` are read, it is set back and the check fails before the first question.
  The questions and the waits for the signal on the second connection and in the driver are watched (see the
  [volume watch](#volume-watch)): a rise is set back and that signal kind fails. After each question, and once
  more at the end, a volume above -40 dB is lowered to -40 dB and the check fails. If a volume read or a
  lowering fails, the check fails and asks no more questions; it asks you to set the source back. At the end
  a receiver volume above the volume at the start is set back, and the check fails.
- Set back: at the end the start source is set back (see
  [Source set back after a question](#source-set-back-after-a-question)).

### `heos`

`heos` compares the media player with a second HEOS connection, and pauses and plays once if the item can
pause. If it fails after the pause was sent and before the play was answered, the failure text ends with
"HEOS may be left paused".
- If HEOS plays nothing on the main zone, it asks you to start HEOS Music. The question is not asked, and the
  check is skipped, if one of these is true: no terminal, no `--avoid-sources`, no second connection, no
  volume is known, the higher of the receiver and the driver volume is above -40 dB, the source names page
  cannot be read, the input levels of the current source do not pass, the start source cannot be set back,
  or the second connection does not know the start source after one `SI?` query.
- If the receiver was off, the check switched it on and then skips before the question or because you do not
  say that HEOS plays, the receiver is put back to standby.
- You select the HEOS source (`NET`), so `--avoid-sources` does not apply to it.
- Once HEOS plays, a volume above -40 dB is lowered to -40 dB and the check fails; if that lowering or the
  volume read fails, it asks you to set the source back if it changed.
- Repeat and shuffle are compared with the HEOS state read just before.
- The `repeat` and `shuffle` features of the media player are read from the available entities of the driver
  at up to four points. These reads send nothing to the receiver. At the start of the check, the media
  player must list neither; this is compared only if the second connection shows a main zone source that is
  not network audio. While HEOS plays, it must list both, and again after the wake-up event at the end of
  the compare. After the end steps, if they ran, when the main zone is on a source that is not network audio
  again, it must list neither. The reads after the start are asked again every 200 ms for up to 5 s. The
  check fails if a list does not fit. The result has a line with the time for each read. It also has the
  number of driver log lines with `media player features:` that the driver wrote from the start to the end
  of the check. The driver writes such a line each time it changes the two features. The number fails
  nothing.
- Then it listens 10 s with no action: at most 2 position sends and none with nothing new, as in
  `position_sends`.
- At the end of the compare, it sends the standby event and the wake-up event while HEOS plays. After the
  wake-up, the media player must get no empty title, artist, album or image and no state other than
  `PLAYING`. Until a new title comes, it must also get no position 0 (if the position was above 5 s
  before the standby) and no length 0 (if the length was known). Before the standby it waits up to 30 s for
  a position above 5 s and then up to 10 s for the next position of the receiver, because the receiver needs
  about a second to play again after a pause; after the wake-up it listens until the start of the driver has ended. Each position
  after the wake-up, also the one in the `get_entity_states` answer, must not be more than 1.5 s behind the
  position that the Remote counted to. The note lists each position with its time. An item that reaches
  its length in this time starts again from 0: its positions from then on are not checked.
- The question, the wait for HEOS and the compare while HEOS plays are watched (see the
  [volume watch](#volume-watch)).
- When HEOS already plays at the start, the compare is also watched, and right after it a receiver volume
  above the volume at the start is set back (the check then fails). The check is then skipped without the
  second connection or if the volume is above -40 dB or not known.
- After this question the check always ends like this, also after a failure:
  1. It reads the events for a moment (also watched).
  2. It pauses HEOS if it plays, or stops it if the item cannot pause (also watched). If HEOS answers that it
     is busy, the pause or stop is sent one more time after 250 ms.
  3. Right after the pause, it sets a receiver volume above the volume at the start back (the check then
     fails).
  4. It sets the start source back (see
     [Source set back after a question](#source-set-back-after-a-question)). If a volume read or a lowering
     failed, the check asks you to set the source back.

### `media_keys`

`media_keys` (after `heos`, so that the checks that can ask you to start HEOS run together) sends the navigation and playback keys of the media player. It sends no
volume or source command, except the lowering after a power on, the lowering of a volume above the volume at
the start while HEOS plays (see next and previous), and when it asks you to start HEOS: then a volume above
-40 dB or above the volume at the start is lowered and the start source is set back. The parts:
- Menu: with the second connection and a receiver that has the menu query, it opens the setup menu, sends the
  cursor keys down, up and right, enter and back while the menu is open, and closes it. Left is not sent: it
  closes the menu. The menu is always closed at the end. It is skipped if the menu is open at the start, and
  with `--http`: without telnet the driver does not know the menu state.
- Info and option: with the same needs, it sends info, option and back while the setup menu is closed.
- Channel: only on the analog tuner on a preset, at or below -40 dB: channel up, then down, and the preset and
  frequency must come back. It is skipped if the preset and the frequency do not change after channel up, also
  after a tuner query: the tuner may have only one preset.
- Next and previous: only while HEOS plays a queue item on `NET` with at least 30 s left, shuffle off and a
  next item, at or below -40 dB: next, then previous, and the item must come back.
  - Previous is not sent, and the part is skipped, if the next item has less than 30 s left: the HEOS queue
    then stays on the next item. If the position of the next item is not known, previous is sent.
  - If HEOS does not play, it asks you to start HEOS Music, with the same rules as the `heos` check (see
    above); s + Enter then skips only next and previous. Then the start item is what HEOS plays once the
    source is `NET`; the part is skipped if HEOS does not play then.
  - If the start item plays again before previous (for example after previous in the HEOS app), the part
    passes and previous is not sent if the driver shows the next title and then the start title again (else
    the part fails). If HEOS plays another item instead of the next item before previous, the part is skipped;
    if HEOS paused or stopped, the part fails.
  - The receiver is not put back to standby here: `restore_power` does it at the end.
  - If the driver does not show the HEOS title within 8 s (4 s when HEOS already played at the start), the
    part is skipped. A wrong driver title after next fails the part also when previous is not sent.
    The same goes for the length: while HEOS plays the next item, the driver must show its HEOS
    length within 4 s.
  - The keys are watched (see the [volume watch](#volume-watch)); if the watch ends them, the report says that
    next and previous may not be done and that the HEOS item may not be set back.
  - When HEOS already plays at the start, the part is skipped without the second connection or if no volume
    is known, and right after the keys a receiver volume above the volume at the start is set back (the part
    then fails).
  - After this question the part always ends like the `heos` check: it pauses or stops HEOS, sets a receiver
    volume above the volume at the start back (the part then fails) and sets the start source back.

### `media_info`

`media_info` (after `media_keys`) is skipped without `--avoid-sources` or the second connection. Without a
terminal, it is also skipped if the tuner part cannot run: the driver shows no tuner entities, or `--http` is
given. It fails if a part fails
and is skipped only if both parts are skipped. The start source is read once, before the parts. The parts:
- Tuner (skipped with `--http`: the tuner text needs telnet): it selects the `TUNER` source (not HD Radio) and
  checks the title (the title from the receiver, else the frequency text) and the artist (the artist from the
  receiver, else the band). If the text is still wrong after the wait and the receiver reports no frequency
  and no title (the tuner is not tuned), the part is skipped. If the driver still shows a frequency then, the
  part fails: the value is old.
  - The tuner and the set back of the start source are selected with the [mute guard](#mute-guard). If the
    tuner does not pass the guard, the guard selects the start source again and the part is skipped.
  - While the tuner plays and while the source is set back, the volume is watched (see the
    [volume watch](#volume-watch)). Then it sets a receiver volume above the volume at the start back (the
    part then fails, also if the volume is not known), and sets the start source back. If that fails, it asks
    you to set the source back, and the part fails.
  - If a volume read or a lowering failed, the check does not select the start source: it asks you to set it
    back, and the Bluetooth part is skipped. If that happens right after a set back that worked, it does not
    ask you.
  - The part runs only if the driver shows the tuner entities and the frequency sensor (the driver shows it
    only in telnet mode), the `TUNER` source and the start source may be selected and are in the source list,
    and a volume is known and the higher of the receiver and the driver volume is at or below -40 dB. If the
    tuner is the start source, no source is selected.
  - The volume at the start is read before the source names page. If the receiver volume is above it after
    that read, it is set back and the part fails before the tuner is selected; if a volume read or a lowering
    fails there, the Bluetooth part is skipped.
- Bluetooth: it asks you to play music from a phone over Bluetooth, then shows the media info and asks if it
  is right.
  - The part runs only with a terminal, input levels of the current source that pass and a volume of the
    receiver and the driver at or below -40 dB. It is skipped if the start source is not back after the tuner
    part, or if a volume read or a lowering failed in the tuner part. A rise that was set back does not skip it
    by itself.
  - You select the `BT` source, so `--avoid-sources` does not apply to it.
  - If the receiver volume is above the volume at the start after the source names page is read, it is set
    back and the part fails before the play prompt. If the volume is above -40 dB when Bluetooth starts, it is
    lowered to -40 dB and the part fails.
  - The play prompt, the wait for the Bluetooth source, the wait for the media info, the question, the moment
    at the end and the stop prompt are watched (see the [volume watch](#volume-watch)). A stop prompt with a
    rise while or right after it is asked again, at most 3 times in total; the report has each rise.
  - Before the question, at the end and after the stop prompt, a receiver volume above the receiver volume at
    the start is set back, and the part fails. At the end this comes first. Then the start source is set back
    (see [Source set back after a question](#source-set-back-after-a-question); if a volume read or a lowering
    failed, the check asks you to do it), and it asks you to stop the music on the phone. It does not ask
    that if you skipped the play prompt.

### `remote_ui`

`remote_ui` checks the remote entity: more than 300 simple commands, the number of pages, a button mapping
and the `send_cmd` feature. It must offer no tuner, Dirac or picture mode commands for a receiver without
them, and the number of quick select buttons must fit the receiver.

### `standby`

`standby` sends the standby event: the media player must not become unavailable. Then it sends the wake-up
event: the driver must connect again within 8 s and show the values of the receiver. Until the driver has the
answers of its start (at most 30 s), no entity may get an unknown value: an empty sensor or select value, a
number without a value, the state `UNKNOWN`, an empty sound mode or source, or a volume or mute state without
a value. The note shows how long after the connect the driver sent the first values and had the answers of
the start.

### `remote_wake`

`remote_wake` connects a new Remote. The first state of the media player must be known and not unavailable.

### `quick_wake`

`quick_wake` sends standby and wake-up events with short gaps.
- No connect may fail in the step.
- After the last standby the driver must stay disconnected until the last wake-up event: the line of
  `ucr-integration` that traces the received `exit_standby` event, or the time the sim sends the event when the
  log has no such line.
- From then on, the driver must connect once, not drop the connection, log no driver line at level WARN
  or ERROR, and keep the telnet link open (with telnet, it must open).

### `unused_receiver`

`unused_receiver` adds a second receiver to `config.json`, with an address where nothing answers. The driver
must not try to connect it without subscribed entities. It must try once an entity is subscribed, and stop
when the last one is unsubscribed: the driver line "not used by an awake Remote, disconnecting". It writes the saved `config.json` back at the end.

### `selects`

`selects` changes the dimmer and the ECO mode select, checks the sensor of each and sets them back. It
waits for the end of the driver start first: the receiver is slow to take a command while the driver reads
the start values. `remote_commands` waits in the same way.

### `remote_commands`

`remote_commands` sends `DIMMER_TOGGLE` with the remote entity and sets the dimmer back after each part, also
after a failure. The check is skipped if the start dimmer option is not known: the toggles could not be set
back. The parts:
- Learn: it sends one toggle and then one more, to learn the dimmer values after one and after two toggles.
- Sequence and repeat: a sequence of two toggles and a command with repeat 2 must each give the value of two
  toggles. The repeat must be answered before its second step. The value must also stay for the pause
  between the two steps (0.3 s in the sequence, 1 s in the repeat) plus 0.5 s.
- If two toggles do not give a clear result (the dimmer is back at its start value, or the value did not
  change again), these two values are not checked, and the note says so.
- Stop: a run with repeat 20 and 2 s between the steps is ended after 0.5 s by a new run of two `DIM ?`
  queries. The driver log must have the line "stopped, steps sent" for it, and the dimmer must not change in
  the next 2.5 s.
- After a failure, a run that can still be open (its stop was not seen) gets such a new run before the dimmer
  is set back.

### `standby_run`

`standby_run` runs only with `--only standby_run`. It sends the standby event while a long run of the remote
entity is active. It does this for two runs, one after the other: a `send_cmd` with `DIMMER_TOGGLE` and
repeat 20, and a `send_cmd_sequence` of two `DIMMER_TOGGLE` with repeat 10, both with 2 s between the steps.
The standby event comes 1.5 s after the start of each run. The driver log must have the line "stopped, steps
sent" for the run in less than 1.5 s, and the
dimmer on the second connection must not change in the next 2.5 s. Without the second connection the dimmer
is not checked, and the note says so. It sends the wake-up event after each run, and at the end it sets the
dimmer back to its start option, also after a failure. Only the dimmer changes; a receiver in standby is switched on first, as in the other checks, and the end steps
set the power back. The check is skipped if the start dimmer option is not known.
- A run whose stop was not seen gets a new run of two `DIM ?` queries before the dimmer is set back.

### `suspended_wake`

`suspended_wake` stops the driver process with SIGSTOP, like a Remote that stops its drivers in standby, while
a long run of the remote entity is active. The driver then reads the standby event and the wake-up event at
the same time. macOS and Linux only; on other systems the check is skipped.
- It does this for two cases, one after the other: a wake-up alone, and a wake-up with a command, the
  dimmer query `DIM ?` with repeat 3 and 300 ms between the steps. Each case starts a `send_cmd` with
  `DIMMER_TOGGLE`, repeat 20 and 2 s between the steps. After 1.5 s the driver is stopped and the standby
  event is sent. After 8 s the wake-up event and the command of the case are sent, with no wait for an
  answer, and the driver runs again (SIGCONT).
- Each of these actions gets a line with the ms since the start of the check, written when the tool sends
  it, for example `1620 ms: wake-up alone: SIGSTOP is sent to the driver`.
- The command must be answered with code 200. The driver log must have the line "stopped, steps sent" for
  the run within 3 s. The second step of the run is due while the driver is stopped, so the driver can
  send it right when it runs again, before the stop: the check waits until the dimmer on the second
  connection has had one value for 1 s. The dimmer must then not change in the next 2.5 s. Without the
  second connection the dimmer is not checked, and the note says so.
- The driver answers a command before it runs it, so the code says nothing about the run of `DIM ?`. The end
  of the standby must not cut that run: the driver log must have its line "sending" and no line that says how
  it ended ("stopped, steps sent", "not sent", "failed", "ignored", "not run"). A run that sends all its
  steps logs no such line. `DIM ?` is a query: it changes nothing on the receiver.
- The connection to the receiver must stay: no status line of the driver, no lost telnet link, no driver
  line at level WARN or ERROR, and no entity that becomes unavailable.
- A new command ends a run also without a standby, so only the case with the wake-up alone shows that the
  end of the standby stops the run. In that case the driver log must have the line "standby ended before it
  was seen, ending the runs that send" of the link. If it is missing, the check fails and says whether the
  line "not used by an awake Remote, disconnecting" came in its place.
- The driver is stopped for 8 s: `ucr-integration` closes a WebSocket connection after 40 s without data. A
  longer standby needs a real Remote. The driver can still read the standby before the wake-up: it then
  disconnects, and the check fails.
- At the end it sets the dimmer back to its start option, also after a failure. A driver that is still
  stopped runs again first, and a run whose stop was not seen gets a new run of two `DIM ?` queries before
  the dimmer is set back. Only the dimmer changes; a receiver in standby is switched on first, as in the
  other checks. The check is skipped if the start dimmer option is not known.

### `dirac_power_probe`

`dirac_power_probe` runs only with `--only dirac_power_probe`. It is a measurement and checks nothing. It
switches the receiver off and on through the media player of the driver, with the mute, the skips and the volume
rules of `power`. On the second connection it sends only the query `PSDIRAC ?`: with the receiver on, 3 s and
20 s after the standby, and 1.5 s after the `ZMON` report of the power on. The note has the answers, the time
from the off command to `ZMOFF` and from the on command to `ZMON`, and each power and filter line with its time.

### `mute`

`mute` mutes and unmutes. See [Safety rules for the volume](#safety-rules-for-the-volume) for when it runs.

### `source`

`source` selects another source (see `--avoid-sources`), checks that a source without media shows its name as
the title, and sets the start source back.
- The checks that work in standby run first (`--avoid-sources`, the second connection, two sources in the
  driver list), so the receiver is not switched on only to skip. It is skipped if the volume is above -40 dB
  or not known.
- The new source and the set back are selected with the [mute guard](#mute-guard). If the new source does
  not pass the guard, the guard selects the start source again and the check is skipped.
- While the new source plays and while the start source is set back, the volume is watched (see the
  [volume watch](#volume-watch)).
- If a volume read or a lowering fails, or the set back fails, the check asks you to set the source back. If a
  volume read or a lowering fails right after a set back that worked, it does not ask you.
- If the receiver was off and the check skips after it switched it on, the receiver is put back to standby.

### `sound_mode`

`sound_mode` selects another sound mode and sets it back. The change is watched (see the
[volume watch](#volume-watch)).

### `volume`

`volume` lowers the volume by 2, sends one volume up and sets the volume back. It reads the step on the
`volume_db` sensor; the player must show the receiver volume rounded down. The volume never goes above
its start value. It is skipped without the second connection, if the driver does not show the receiver
volume rounded down, if the volume is above -40 dB, or if it is below 3 or not a whole number.

### `power`

`power` switches the receiver off and on. `--no-power` skips it.

### `abort_setup`

`abort_setup` aborts a setup flow at its menu, two times. While the first flow is open, it sends the current
dimmer option again (no change on the receiver). Within 11 s the driver must write a line that the
`select_option` command was done; any other end line or no line fails the check. If the dimmer option is not
known, no command is sent and the note says so. The configuration and the entities must stay, and the media
player must be available after it.

### `setup_off`

`setup_off` switches the receiver off (never on) and adds it again with new setups: HTTP with an answer at
once, HTTP with an answer after 6 minutes on the options page, then telnet, which must show the turn-on page
(the check skips the probe). Then it answers with no open setup and notes the result code. It takes about
8 minutes. Not with `--http`. It runs only with `--only setup_off`.

### `http_mode`

`http_mode` switches the driver to HTTP mode and back to telnet. It is skipped with `--http`.
- Signal check: in HTTP mode it sets the signal check time to 0 and checks that the HDR, pixel depth, FRL and
  color space sensors are removed, then sets it to 5 and checks that they are back.
- Bass: it lowers the bass by one step and sets it back, only if tone control is on and the Dirac filter is
  off, and not if the volume is above -40 dB or not known (the change is watched, see the
  [volume watch](#volume-watch)). A bass value with decimals is rounded to whole dB.
- The report shows the MultEQ and Dynamic EQ values.
- It changes the dimmer (if the driver offers it over HTTP) and the sound mode (if the driver showed one with
  telnet).
- Source: it selects another source (see `--avoid-sources`), but not if the volume is above -40 dB or not
  known. The source change and its set back are watched like in `source` (see the
  [volume watch](#volume-watch)) and go through the [mute guard](#mute-guard). If the new source does not
  pass the guard, the guard selects the start source again and the note says that the source was not changed.
- It sets the signal check time, the source, the dimmer and the sound mode back.
- If the set back of the source in HTTP mode fails, or a volume read or a lowering fails while the new source
  plays, it asks you at once to set the source back, before the switch back to telnet. If a volume read or a
  lowering fails while the source is set back and the set back works, it does not ask you, and the source is
  not selected again after the switch back to telnet. If the check cannot set the source back after the switch
  back to telnet, it asks you too.
- Sound mode: the sound mode change and its set back are watched (see the [volume watch](#volume-watch)) with
  the volume at the start of the source change, or else with the volume read before the sound mode change: a
  rise is set back and the check fails. The sound mode is not changed if that volume is above -40 dB or not
  known.
- If a rise in the sound mode change was not lowered or a volume read failed, the check selects no source
  after the switch back to telnet: if the source is not the start source, it asks you to set it back. If you
  leave the source as it is, the check fails.
- If the old sound mode does not come back, it is only a note if the driver shows a mode and the second
  connection shows that the receiver is no longer in the mode set in HTTP mode: the input signal can change,
  for example with a source change, and the receiver then picks a mode that fits the signal. It fails without
  the mode of the second connection, if the second connection did not show a new mode within 5 s after the
  change, and if the receiver is back in its mode from before the change.
- If the switch back to telnet fails, the signal check time and the sound mode are not set back, and the check
  fails.

### `configure_options`

`configure_options` (after `http_mode`) changes "Show all sources", sets it back and checks the source list
without a restart of the driver. If the second connection shows a source that is not in use, the list must
have more sources with the option on. Else it must have at least as many, and the note says "not tested: no
hidden source".

### `volume_step`

`volume_step` (after `configure_options`) sets the setup option for the volume step to 1 dB and to 0.5 dB.
For each, it checks `config.json` and the size of one `volume_up` step on the `volume_db` sensor. The
player must show the receiver volume rounded down (27.5 shows as 27). The volume starts 2 dB below the
start value and stays below it. The option and the volume are set back. It skips like the `volume` check.

### `hold`

`hold` runs only with `--only hold`. It needs press-and-hold: run the tool with `UC_PRESS_AND_HOLD=1`, which
the driver gets, else it skips. It fails if only the remote entity has the feature. It holds `volume_down` for
1 s with the requests of a held button, first on the remote entity (`send_cmd` with `press` every 100 ms, then
`stop_send`), then on the media player (`volume_down` with `press` every 100 ms, then `stop_send`). In each
part the receiver volume must go down by at least 1.5 dB, never up, and after the release at most one volume
step more (0.5 dB, or 1 dB with the 1 dB step of the setup). Each part reads its start volume from the
receiver and sets it back, also after a failure. A failure in the first part ends the check. Each part skips
like the `volume` check.

### `probe_again`

`probe_again` (with telnet only) ticks "Check again which settings the receiver has" on the configure page.
It waits up to 330 s for the end of the setup.
- The probe only reads values; nothing is turned on.
- If the main zone is off, the check asks you to turn the receiver on, as in `setup` (Enter probes again,
  s + Enter skips the probe). Without a terminal it skips the probe.
- The check fails as in `setup`: a skip must keep the probe that `config.json` had before. Without a skip,
  `config.json` must get a probe with a higher `number` than before within 10 s after the setup.

### `backup_restore`

`backup_restore` makes a backup with the menu of the advanced setup and restores it. The backup must have the
receiver of the checks. After the restore, the entities must be the same and the receiver must be available.
The backup is the same as the stored receivers, so the restore changes nothing.

### `unreachable`

`unreachable` configures the documentation address `192.0.2.1`, where nothing answers.
- The receiver must become unavailable within 20 s. If it does not, the check passes only if the driver found
  the receiver again by its id and saved its address.
- Then the Dim dimmer command is sent: the driver must answer OK in less than 10 s. Within 11 s it must write a
  line that the `select_option` command was not sent (or ignored, not run, failed or stopped) to its log. A
  "done" line passes only if the driver found the receiver again by its id and saved its address. An error
  answer or no end line fails the check.
- Then the address is configured again and the dimmer is set back to its start option. If the start option
  is not known, no dimmer command is sent.

### `config_file`

`config_file` checks that `config.json` has the fields of the Python integration, the receiver type, the
update method and the serial number, and that the id is the MAC address or the serial number.

### `address_lookup`

`address_lookup` (after `config_file`) writes the documentation address `192.0.2.1`, where nothing answers, as
the stored address in `config.json` and starts the driver again. The driver must find the receiver and store
its address again. It writes the saved `config.json` back at the end. The parts:
- Host name: with `--host-name`, the host name is stored too, and the driver must use it. The part is skipped
  without `--host-name`, or if the name does not resolve to the receiver address on this computer.
- Search: without a host name, the driver must find the receiver by its MAC address or serial number within
  20 s. While the driver still connects, the dimmer is set to the option it already has: the command must wait
  for the connect and work. The check waits for the line in the driver log that says how the command ended:
  an OK answer with a "not done" line (not sent, ignored, not run, failed or stopped), or with no end line
  within 11 s, fails the part. The part is skipped if the connect ended before the dimmer command was sent.
  Before the part, the tool searches the network itself, as the driver does (SSDP and mDNS, about 3 s). The
  part is skipped if this search does not find the receiver by its MAC address or serial number: the receiver
  does not answer mDNS here, for example on another subnet with no mDNS reflector.
- The note has one text for each part. If both parts are skipped, the check is skipped, and the note gives
  the reason of each part: "host name skipped: ...; search skipped: ...".

### `driver_restart`

`driver_restart` stops the driver and starts it again with the same `config.json`. On macOS and Linux, the
driver must stop by itself after SIGTERM, with the line "Stopped" and exit code 0. The driver must offer the
same entities right after the start, show the power of the main zone, and then show the values of the
receiver.
- The tool stops the driver with SIGTERM on macOS and Linux and waits up to 6 s for its end. SIGCONT
  follows the SIGTERM, so a driver that `suspended_wake` stopped can end. A driver that still runs is killed.
  On other systems the driver is killed at once.

### `start_commands`

`start_commands` runs only with `--only start_commands`. It is a measurement and checks nothing. It starts
the driver again and, from the connect line of the driver on, sends `DIMMER_TOGGLE` with the remote entity
every 2 s, 13 times. The result has a line with the time for each toggle, for each change of the dimmer
sensor and for each change of the dimmer on the second connection. The dimmer is set back at the end.

### `debug_log`

`debug_log` checks the log level page of the advanced setup with a driver that is started without
`RUST_LOG` and `UC_LOG_LEVEL`. It sets `log_level.json` back at the end, also after a failure.
- The driver is started with no chosen level (no `log_level.json`).
- In the setup it chooses _Debug for this driver only_ (`driver:debug`). Then the Remote goes to standby
  and wakes up, so that the driver connects to the receiver again. After that the log must have debug
  lines of the driver and of `ucr-integration`, and of the library: the driver names these targets.
- If the driver did not connect again, the library lines are not needed and the note says "library debug
  lines not tested".

### `python_config`

`python_config` starts the driver with a `config.json` of the Python integration, with the serial number as
the id. The driver must keep the serial number as the key and add the MAC address and the serial number.
It writes the saved `config.json` back at the end. It is skipped in HTTP mode: the driver does not probe.
The level numbers of subwoofer 2 to 4 and the numbers Center Level, Dialog Control, LFE Level and Bass Sync
need not be there right after the start: the Python file does not say what the receiver reported.

### `broken_config`

`broken_config` starts the driver with a `config.json` that is not valid JSON. The driver must run and move
the file away. It writes the saved `config.json` back at the end.

### `select_sweep`

`select_sweep` selects every option of the selects (see `--kinds` in [Options](#options)), checks the
entities after each change and sets the selects back. The sweep is watched (see the
[volume watch](#volume-watch)).
Before the next option, it waits for the driver line that says how `select_option` ended. A "not sent",
"failed" or "stopped" line fails the option, and so does no end line within 11 s; an "ignored" or "not run"
line counts as refused.

### `extra_entities`

`extra_entities` changes the tone control switch and the bass level and sets them back.
- Tone control: it is switched off and on again only if it is on at the start. If it is off, nothing is sent
  for it and the note says "tone control is off, not toggled".
- Bass: it is lowered by one step first and then raised again, so it is never above its start value. At the
  lowest value it is not changed. The bass is changed only if tone control is on and the Dirac filter is
  off: else nothing is sent for it and the note says "bass not changed" with the reason.

### `sound_number_steps`

`sound_number_steps` checks one step of the LFE level number and of the audio delay number: the direction,
the size, and that the step back gives the start value.
- For each number it sends `decrement`, waits for the new value, sends `increment` and waits for the start
  value. The number is never above its start value, except at its lowest value (for example an audio
  delay of 0 ms): then it steps up first, with `increment` and then `decrement`. If a step goes the wrong
  way or does not return to the start value, the number can be above its start value until the set back.
  The LFE level must move by 1 dB. For the audio delay the note has the measured step in ms.
- A number is not changed if the driver does not offer it, if the entity has no range, if it has no value,
  if the second connection did not read its value, or if the range has only one value.
- A number that keeps its start value for 6 s after the first step gets the note "did not change it" and
  no second step: the receiver does not take the step, for example while a Dirac filter is active. The
  number is still set back with `set_value`: the receiver can take the step late. The check is skipped if
  no number changed.
- A number whose value in the driver differs from the value that the second connection read is not changed,
  and the check fails with both values: a set back could leave the number above its start on the receiver.
- What the check can send to the receiver, and nothing else: `PSLFE UP`, `PSLFE DOWN`, `PSDELAY UP` and
  `PSDELAY DOWN` through the driver; in the set back `PSLFE` and `PSDELAY` with the start value, through the
  driver (`set_value`) or on the second connection; the queries `SI?`, `PSLFE ?` and `PSDELAY ?`; one volume
  read on the second connection before the first step; what the [volume watch](#volume-watch) sends (a
  volume read, and a lower volume after a rise); and, only when the receiver is off at the start of the
  check, a power on through the driver with the rules of the power on of the tool: it lowers a volume above
  the limit or above the start volume of the run, and mutes the receiver if the volume cannot be read after
  the power on. It sends no other volume command and no other mute command.
- The start values and the source are saved in the [restore file](#restore-file) before the first step. At
  the end the second connection reads the values again and sends a saved line that differs, only while the
  start source is selected. Then the file is removed.
- The check is skipped without the second connection, while a restore file is still there, if the source is
  not read, and if the volume at its start is above -40 dB. It fails if the second connection cannot read the
  volume (see [Safety rules for the volume](#safety-rules-for-the-volume)). The changes and the set back run
  under the [volume watch](#volume-watch).

### `settings_restore`

`settings_restore` checks the save and the set back of `simple_commands`: it saves the settings, changes the
sleep timer, sets the settings back and checks that all came back. See [Restore file](#restore-file) and
[How settings are set back](#how-settings-are-set-back).

### `simple_commands`

`simple_commands` sends the simple commands of the remote entity and sets the settings back. See
[Restore file](#restore-file) and [How settings are set back](#how-settings-are-set-back).

- It sends the simple commands that the driver offers on the remote entity (`simple_commands`), but not:
  - the commands only for Marantz receivers;
  - commands with `VOLUME` in the name (also Dynamic Volume);
  - commands with `RESET` as a whole part of the name;
  - the tuner preset, band, frequency and mode commands (they cannot be set back);
  - Quick Select, Smart Select, zone favorites and memory commands;
  - the network restart, the triggers, the remote lock and the LFE level of the 7.1 input;
  - All Zone Stereo on (it can switch on the other zones, and the zone power is not saved);
  - subwoofer level adjust on, off and toggle (the subwoofer can get louder);
  - subwoofer off and subwoofer toggle while a Dirac Live slot of the receiver holds a filter or the slots
    are not known, and each command that changes a speaker setting while a Dirac Live filter is active or not
    known, see [Safety rules for Dirac Live](#safety-rules-for-dirac-live).
- The speaker and Auro-Matic 3D presets are sent and set back.
- Before the commands, it reads the settings with a fixed list of queries and the library query of each command
  that the receiver may have (from its protocol version and its device information). The settings are set back
  in this order: the source, the input mode and the digital codec (they limit the sound modes), the fixed list,
  then the other queries. A speaker preset that differs is sent alone right after the source, before the input
  mode and the digital codec.
- A command is sent only if its value can be set back. It is left out, and counted in the result, when:
  - no query reads its value, for example the panel lock, the HDMI CEC and the repeat and random modes of
    network audio, and on current receivers the commands of older models;
  - the saved settings have no value for it: for example the receiver does not answer the query, such as the
    room size (`PSRSZ ?`) in a sound mode without it, or the sleep timer counts down.
- Some commands change no setting and are always sent: the info, channel level and source menus, the
  status and the next and previous item or page of network audio. Page up and down are not in this list: with the
  tuner as source they can change the tuner preset, so they are left out as commands that no query reads.
- While the simple commands are sent, the sound can stop for some seconds, for example when HDMI audio goes to
  the TV.
- The simple command check sends the source commands after the other commands.
  - A command that can change the source is sent only if the command tables give it exactly one known source
    code and that source may be selected.
  - Each source command goes through the [mute guard](#mute-guard).
  - If a source does not pass the guard, or the guard cannot start, the source commands after it are not sent
    and the note says why.
- The compares of `simple_commands` after its source commands and the compare at the end are watched (see the
  [volume watch](#volume-watch)): a rise is set back and the check fails. If a volume read or a lowering fails
  there, no more commands are sent.

### `receiver_restart`

`receiver_restart` runs only with `--only receiver_restart`. It sends `NETWORK_RESTART` to the receiver and
checks that the driver connects again (at most 3 minutes) and shows the values of the receiver.

### `restore_power`

`restore_power` sets the power, the mute state and the volume back at the end. See
[Set back at the end](#set-back-at-the-end).

### `log`

`log` fails on a panic or a line at level ERROR in the driver log, from the driver or another crate (except
the line of the broken file check). It shows the lines at level WARN. Lines of a known kind are marked as
expected, with the reason: `connect failed` while a check uses an address where nothing answers. The list is `EXPECTED_WARNINGS` in
`src/checks.rs`; a line matches by its target and a part of its message. Only if a line is of an unknown kind,
it shows the unknown lines and asks once if all of them are expected: n + Enter fails the check. The report
line names the count of expected and unknown lines, and your answer.

## Source set back after a question

This applies to `signal`, `heos`, the Bluetooth part of `media_info`, and next and previous of `media_keys`.

- If the source changed, the check selects the start source again only if the volume is known, at or below
  -40 dB and not above the volume at the start, and the start source and the current source may be selected
  (see `--avoid-sources` in [Options](#options)), and no volume read or lowering failed.
- The read of the source names for this rule is watched too (see the [volume watch](#volume-watch)). If the
  volume goes above the volume at the start while or right after the read of the source names, the check does
  not select it. This read does not check the input levels: the mute guard checks the levels of the start
  source after the switch.
- Else it asks you to set it back and waits up to 15 s for the driver to show it, then up to 15 s more for the
  second connection. The question and this wait are watched (see the [volume watch](#volume-watch)).
- After your answer, also after s + Enter or the end of the input, a receiver volume above the volume at the
  start is set back, and the check (or the part) fails, also if the volume is not known.
- If you leave the source as it is, the check (or the part) is skipped when nothing failed.
- For this set back, the volume at the start is the receiver volume: the driver can show an old volume after a
  power on. The check is skipped if the driver or the receiver volume is above -40 dB, or without the second
  connection.

When any check selects the start source again, it uses the [mute guard](#mute-guard). It waits for the driver
to show the source, and then for the second connection to have it too. If the start source does not pass the
guard, the guard selects the source from before again, and the set back fails: the check asks you to set the
source back.

## Questions on the terminal

- The questions are asked on the terminal. Each question says what each key does.
- What s + Enter does is different for each question: for example it skips the check, skips a part of it, leaves
  the source as it is or only adds a note.
- The questions and the answers go to the report line of the check.
- Without a terminal, no question is asked: the check or the part of it that needs the answer is skipped, and
  `log` does not check the WARN lines of an unknown kind. If a check cannot set the source back itself and needs
  to ask you, it fails without a terminal: the source stays changed.
- A run in the background (for example with `&`) whose input is the terminal is paused at once, until you bring
  it back with `fg`. Start such a run with `< /dev/null`: then no question is asked.

## Options

| Option                  | What it does                                            | Default                          |
|-------------------------|---------------------------------------------------------|----------------------------------|
| `--only a,b`            | Runs only these checks                                  | all checks                       |
| `--skip a,b`            | Leaves out these checks                                 | none                             |
| `--kinds a,b`           | Limits the select sweep to these selects                | all selects                      |
| `--avoid-sources a,b`   | Sources that the checks never select                    | the names in `avoid-sources.txt` |
| `--host-name <name>`    | Host name for the `address_lookup` check                | none                             |
| `--no-build`            | Starts the driver binary as it is, without a build      | the tool builds the driver       |
| `--release`             | Builds and starts the driver of the release profile     | the dev profile                  |
| `--driver <path>`       | Starts this driver binary as it is, without a build     | the binary that the build gives  |
| `--no-power`            | Skips the `power` check                                 | the check runs                   |
| `--no-oracle`           | Does not open the second connection                     | the connection is opened         |
| `--http`                | Switches the driver to HTTP mode after `setup`          | telnet                           |
| `--port <port>`         | The port of the driver                                  | 19090                            |
| `--commands <path>`     | The command table                                       | `resources/commands.tsv`         |

Only one receiver address is allowed. An unknown option is refused.

The texts below are in the order of the table. Options whose rules belong together share one text.

`--only a,b` and `--skip a,b`:

- They select checks by name, for example `--only selects,select_sweep`. Both can be given more than once.
- A missing value and unknown or empty step names are refused.
- `--only` also runs `setup`, `entities` and `states`, because the other checks need them, and `--skip` refuses
  them.
- A check that is in both lists does not run.
- `restore_power` and `log` always run at the end, also with `--only` and `--skip`.
- If `metadata`, `setup`, `entities` or `states` fails, only `restore_power` and `log` run after it.
- `dirac_power_probe`, `hold`, `receiver_restart`, `setup_off`, `standby_run` and `start_commands` run only if
  `--only` names them.

`--kinds a,b`:

- `--kinds a,b` limits the select sweep to these selects, for example `dirac_filter`.
- `--kinds` and `--avoid-sources` can both be given more than once; the lists are joined.
- For both, a missing value, a value without names and a value that starts with `-` are refused. Spaces around
  names are removed.

`--avoid-sources a,b` (see `--kinds` for the rules of its value):

- The checks never select a source whose telnet name (for example `BD`) or name contains one of these, without
  case.
- The names are the display name (for example `Internet Radio`), the user name, the default name and the name
  that the device on the input reports, from the second connection and the web interface.
- A source without a name from the receiver, a source that is not on the source names page, a source that the
  receiver does not report as in use, and a tuner source without a tuner are not selected either.
- Without the second connection or the source names page of the web interface, no source is selected.
- The input levels page has the levels of the current source only: one level for the whole source (for example
  `NET`), or a level for the analog and one for the digital inputs (a source with physical inputs). The levels
  pass when each known level is at or below 0 dB and the page has the level of the whole source or both input
  levels. A higher level makes the source louder at the same volume.
- No check selects a new source while the levels of the current source (the start source, which the set back
  selects again) do not pass. The levels of the new source are checked after the switch by the
  [mute guard](#mute-guard). A set back of the start source after a question does not read the levels first:
  the guard checks them after the switch.
- If the source names page or the input levels cannot be read, they are read once more after 1 s.
- Without this option and without names in `tools/remote-sim/avoid-sources.txt`, the checks select no source:
  - the `source` and `media_info` checks are skipped;
  - `heos` does not ask you to start HEOS Music;
  - `signal` asks you to set the start source back if it changed;
  - `http_mode` does not change the source;
  - the simple command check sends no source command.
- If the source at the start may not be selected, the checks select no source either, because they select the
  start source again after the change. `signal` and the Bluetooth part of `media_info` then ask you to set it
  back, and `heos` is skipped.

`tools/remote-sim/avoid-sources.txt` (the file of `--avoid-sources`):

- The names in this file are always added to `--avoid-sources`, separated by commas or new lines.
- Git ignores this file, so it can hold the real names of your sources.
- Write one short name per entry, for example `Blu-ray`, and no comments: the whole entry must be part of a name
  or the telnet name of the source.

`--host-name <name>`: the host name of the receiver for the `address_lookup` check. Without it, the host name
part of that check is skipped.

`--no-build`, `--release` and `--driver <path>`:

- `--no-build` does not build the driver: the tool starts the default driver binary as it is. This is
  `target/debug/uc-intg-denonmarantz` in the repository folder, or `target/release/uc-intg-denonmarantz` with
  `--release`.
- `--release` uses the release profile for the build and for the default binary of `--no-build`. Without it,
  both use the dev profile.
- `--driver <path>` starts that binary as it is, also together with `--no-build` or `--release`.
- If the default binary is missing with `--no-build`, or the path of `--driver` is not a file, the run stops
  before the receiver is contacted.
- If the binary is in a repository and may be older than its source, the tool prints a warning and goes on.

`--no-power`: it skips the `power` check. The other checks still switch the receiver on if it is off.

`--no-oracle`: it does not open the second connection. The values are then not compared with the receiver.

- Without the second connection the volume cannot be read from the receiver, so the checks do not switch the
  receiver on: a check that needs a power on is skipped.
- The `power`, `volume`, `sound_mode`, `select_sweep`, `extra_entities`, `sound_number_steps`,
  `settings_restore`, `simple_commands`, `signal`, `media_info` and `media_keys` checks are also skipped.
- `heos` does not ask you to start HEOS Music, and no source is selected.
- The `mute` check then uses the volume of the driver.
- The set back of the restore file at the start still connects to the receiver.

`--http`: at the end of `setup`, the tool sets the connection mode to HTTP on the configure page. All later
steps run in HTTP mode. `setup` fails if `config.json` still has telnet. Skipped: `http_mode`, `probe_again`,
`python_config`, the tuner part of `media_info` and the menu part of `media_keys`.

`--port <port>`: if another process uses the port, the run stops before the build and before the receiver is
contacted.

`--commands <path>`: the default command table is `resources/commands.tsv` in the repository folder. The
default paths do not depend on the current folder, so the tool works from any folder.

## Log files

- With `RUST_LOG` set and not empty, the tool also writes its own log `sim.log`, with the telnet queries and
  event codes of the second connection, in the same folder as the driver log. `RUST_LOG` selects what is logged;
  the tool prints the path. A filter for only some library modules, for example `denon_marantz::telnet=trace`,
  leaves out the connection of each line: add `denon_marantz=info` to it. If `RUST_LOG` is not a valid filter,
  the tool prints "RUST_LOG not valid: {e}, no sim.log", where `{e}` is the error, and writes no `sim.log`.
- `RUST_LOG` is added after the default driver log filter. A level in it replaces the default level for the same
  name, for example `denon_marantz=trace,denon_marantz_heos=trace`.
- The checks read debug lines of the driver, so do not set `uc_intg_denonmarantz` or `denon_marantz` below
  `debug`. The default filter also has `ucr_integration::msg=debug`, and the tool sets `UC_API_MSG_TRACING=in`:
  `ucr-integration` then logs each message that the driver gets at debug level, with the secrets left out.
  `quick_wake` reads the line of the wake-up event.
- A level chosen on the log level page of the setup is kept in `log_level.json` in the configuration folder
  and is laid over `RUST_LOG`. `debug_log` removes the file while it runs and sets it back at the end.
- The driver writes its log lines to standard output. The tool writes standard output and standard error
  (for example a panic) to `driver.log` in the configuration folder.
- The checks read the driver log by lines: `<time> <level> <spans>: <target>: <message>`, the layout of the log
  output of `ucr-integration`. Only a line with spans has the `<spans>: ` part. A text only counts in the message
  of a line, and only for the targets that the check needs. Most checks read only the lines of the driver (target
  `uc_intg_denonmarantz`). The lines for an open or lost telnet link in `quick_wake` and `receiver_restart` come
  only from the library (target `denon_marantz`). The lines of the received messages come from `ucr-integration`
  (target `ucr_integration::msg`). The `log` check, the count of debug lines in `debug_log` and the connect lines
  of the other receiver in `unused_receiver` read the lines of all targets. A line without this start, for
  example the second line of a message, only counts for the panic in `log`.
- Only the `debug_log` check starts the driver without `RUST_LOG`, so that its level is info or the level
  chosen in the setup. The tool always starts the driver without `UC_LOG_LEVEL`.
- The trace shows the full telnet and HEOS lines only if the driver is built with
  `cargo build --features sensitive-logs`. Start the tool with `--no-build` then, else its own build
  replaces that binary. These lines can hold titles and account names: do not share such a log.

## Checks of the tool

CI checks the format of the tool, runs clippy, builds its docs and runs its unit tests, but not the checks against
a receiver. CI sets `RUSTFLAGS="-D warnings"` for all of them. Run the same checks after you change the tool:

```shell
cargo fmt --all --check --manifest-path tools/remote-sim/Cargo.toml
tools/fmt-comments.sh --check
cargo clippy --locked --all-targets --manifest-path tools/remote-sim/Cargo.toml -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps --document-private-items --manifest-path tools/remote-sim/Cargo.toml
cargo test --locked --manifest-path tools/remote-sim/Cargo.toml --no-fail-fast
```
