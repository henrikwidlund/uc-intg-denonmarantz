# remote-simulator Specification

## Purpose

Defines `tools/remote-sim`, the test program that acts as the Remote and checks the driver against a
real receiver, and the safety rules it keeps for the receiver and the room.

## Requirements

### Requirement: The tool acts as the Remote against the driver and a real receiver
The tool SHALL start the driver without mDNS and connect to it with the WebSocket client of the
Remote (`ucr-ws-client`), which answers the pings of the driver and sends a ping every 30 s. It
SHALL run the setup, read the entities and run its checks against one real receiver whose address
is given on the command line.

#### Scenario: A full run
- **WHEN** a maintainer runs the tool with the address of a receiver and without `--only`
- **THEN** the tool starts the driver, sets up the receiver through the setup pages and runs all checks except `hold` and `receiver_restart` in a fixed order, with `restore_power` and `log` last

### Requirement: The tool builds the driver first
Before it starts the driver, the tool SHALL build it with `cargo build --release --locked` in the
repository folder and start the binary that cargo names. A failed build SHALL stop the tool before
it connects to the receiver. `--no-build` SHALL start the existing binary without a build, and
`--driver <path>` SHALL start the given binary.

#### Scenario: A failed build
- **WHEN** the driver does not compile
- **THEN** the tool exits with code 2 and has not contacted the receiver

### Requirement: Entities are compared with the receiver
The tool SHALL open a second connection to the receiver and, after each change, check that every
select and sensor that it can compare shows the value the receiver has. The source select and
sensor SHALL NOT be compared when two sources of the receiver have the same name. `--no-oracle`
SHALL skip that connection and every check that needs it.

#### Scenario: A sound mode change
- **WHEN** a check changes the sound mode through the driver
- **THEN** the tool reads the sound mode on the second connection and fails the check if the select of the driver shows another value

### Requirement: The volume never goes above -40 dB
No check SHALL set the receiver volume above -40 dB. A volume above -40 dB after a power on SHALL
be lowered at once to at most -40 dB. A check that finds a volume above -40 dB while sound can
play SHALL lower it and fail. A check that makes sound SHALL read the volume on the second
connection about every second, and SHALL skip without that connection. A rise above the volume at
the start of the check SHALL be lowered and fail the check.

#### Scenario: A loud start volume
- **WHEN** the receiver is switched on and comes up at -30 dB
- **THEN** the tool lowers the volume to at most -40 dB at once

### Requirement: Each source select goes through a mute guard
Each source that the tool selects SHALL be selected while the receiver is muted. When the input
levels of the new source pass, the tool SHALL unmute only while the volume is known, at or below
-40 dB and at or below the volume at the start of the check. When that volume rule blocks the
unmute, the tool SHALL keep the mute, select no more sources in the check, and leave the source
for the maintainer to set back. A receiver that was muted before SHALL stay muted.

#### Scenario: The volume blocks the unmute
- **WHEN** the input levels of the new source pass but the volume is now above the volume at the start of the check
- **THEN** the receiver stays muted on the new source, the check selects no more sources and fails, and the tool asks the maintainer to set the source back

### Requirement: A source with failed input levels is left at once
When the input levels of a newly selected source are above 0 dB or cannot be read, or the select
fails, the tool SHALL select the source from before while the receiver is still muted, and then
unmute with the volume rule of the mute guard. When the source from before cannot be selected
again, the receiver SHALL stay muted.

#### Scenario: A source with a high input level
- **WHEN** a check selects a source whose input level is above 0 dB
- **THEN** the tool selects the source from before while the receiver is muted, unmutes with the volume rule, and skips the part

### Requirement: Sources can be avoided
The tool SHALL never select a source whose name or telnet name contains a name given with
`--avoid-sources` or in the git-ignored file `tools/remote-sim/avoid-sources.txt`. Without any such
name, the tool SHALL select no source, and the checks that need a source change SHALL skip.

#### Scenario: No avoided sources
- **WHEN** the tool runs without `--avoid-sources` and without names in `avoid-sources.txt`
- **THEN** the `source` and `media_info` checks are skipped and the simple command check sends no source command

### Requirement: The tool sets back what it changed
Each check SHALL set back what it changed, also when it fails, except the source after a stop of
the mute guard and the changes of a check that a signal stopped. Before the simple commands, the
tool SHALL save the settings it can read and the source in `remote-sim-restore.txt`. A run that stops
before the set back SHALL leave the file.

#### Scenario: A run that stops in the simple commands
- **WHEN** a run stops while the simple command check has changed settings
- **THEN** `remote-sim-restore.txt` stays and holds the saved settings

### Requirement: The next run sets back the settings of a stopped run
At its start, the tool SHALL set back the saved settings of `remote-sim-restore.txt` that the
receiver offers, only when it reaches the receiver, the main zone is on, the volume is known and
at or below -40 dB, and the saved source may be selected. Otherwise it SHALL send nothing, keep the
file and say why.

#### Scenario: The receiver is in standby
- **WHEN** a run starts while `remote-sim-restore.txt` exists and the main zone of the receiver is in standby
- **THEN** the tool sends nothing to set the settings back, keeps the file, and says that the main zone is not on

### Requirement: The end steps set back the power, the mute state and the volume
At the end, `restore_power` SHALL set back the power and the mute state, after the `entities` step
has run. It SHALL switch the receiver on again only with the second connection and the start
values of the `states` step. With the second connection, it SHALL first lower the volume to the
start volume, not above -40 dB, if it is higher. While the mute guard holds its mute,
`restore_power` SHALL NOT unmute and SHALL NOT switch the receiver on.

#### Scenario: The mute guard still holds its mute
- **WHEN** a run stops after the mute guard tried a select and before it checked the source
- **THEN** `restore_power` does not unmute, does not switch the receiver on, and says why it skips

### Requirement: A signal stops the run safely
The first Ctrl-C, SIGTERM, SIGHUP or SIGQUIT while the checks run SHALL stop the running check and
start no other check. The tool SHALL then restart the driver with the `config.json` it read after
the `states` step, or with the file as it is after a stop before that step, run `restore_power`
and `log`, write the results file, and exit with 128 plus the signal number (130, 143, 129 or
131). Other changes of the stopped check stay, except the settings in the restore file.

#### Scenario: Ctrl-C during a check
- **WHEN** a maintainer presses Ctrl-C during the `volume` check
- **THEN** the report has a `STOP` line for `volume`, the power and the mute state are set back,
  with the second connection a volume above the start volume is lowered, and the exit code is 130

### Requirement: Checks are chosen with options
`--only a,b` SHALL run only the named checks plus `setup`, `entities` and `states`; `--skip a,b`
SHALL leave out the named checks and refuse those three. `restore_power` and `log` SHALL always run
at the end. `hold` and `receiver_restart` SHALL run only when `--only` names them. `--http` SHALL
switch the driver to the HTTP connection mode after `setup`. An unknown option or check name SHALL
be refused.

#### Scenario: An unknown check name
- **WHEN** a maintainer runs the tool with `--only mutee`
- **THEN** the tool refuses the option and exits with code 2 before it contacts the receiver

### Requirement: Results and exit codes
The tool SHALL write its results to `test-results/remote-sim-results-<time>.md` in the repository
folder. The exit code SHALL be 0 when no check failed, 1 when at least one check failed, 2 when an
error stopped the tool before the first check, and 128 plus the signal number when a stop signal
came.

#### Scenario: One failed check
- **WHEN** one check fails and the others pass
- **THEN** the results file lists the failed check and the exit code is 1

### Requirement: Checks that need a person ask on the terminal
A check that needs a person SHALL ask on the terminal, and each question SHALL say what each key
does. Without a terminal, no question SHALL be asked: the part that needs the answer SHALL be
skipped, and a check that cannot set the source back itself SHALL fail.

#### Scenario: A run without a terminal
- **WHEN** the tool runs with its input from `/dev/null`
- **THEN** no question is asked and the parts that need an answer are skipped

### Requirement: The standby of the Remote ends a long run
The step `standby_run` SHALL run only when `--only` names it. It SHALL start a long run of the
simple command `DIMMER_TOGGLE` on the remote entity and send `enter_standby` while the run is
active. The step SHALL pass only when the driver logs that the run stopped and, with a second
connection, the dimmer of the receiver does not change after that.

#### Scenario: A run that stops at the standby
- **WHEN** a maintainer runs the tool with `--only standby_run` and the driver stops the run at `enter_standby`
- **THEN** the step passes and the dimmer has the option of the start

#### Scenario: A run that goes on after the standby
- **WHEN** the dimmer of the receiver still changes after the driver got `enter_standby`
- **THEN** the step fails and the dimmer is set back to the option of the start

#### Scenario: No second connection
- **WHEN** the tool has no second connection to the receiver
- **THEN** the dimmer of the receiver is not checked and the note of the step says so

### Requirement: The standby run check changes only the dimmer
The step `standby_run` SHALL change only the dimmer and SHALL set it back to the option of the
start, also after a failure. If the receiver is in standby, the step SHALL switch it on first, as
the other steps do.

#### Scenario: A wake-up that fails
- **WHEN** the driver does not connect again after the wake-up of the step
- **THEN** the step fails and still sends the set back of the dimmer
