## ADDED Requirements

### Requirement: A standby while the driver is paused ends a long run
The step `suspended_wake` SHALL start a long run of the simple command `DIMMER_TOGGLE`, pause the
driver process, send `enter_standby` and then `exit_standby`, and let the driver go on. It SHALL
pass only when the driver logs that the run stopped, the connection to the receiver stays and no
entity becomes unavailable.

#### Scenario: A run that stops at a standby the driver did not see
- **WHEN** a maintainer runs the tool with `--only suspended_wake` and the driver ends the run in both cases
- **THEN** the step passes and the dimmer has the option of the start

#### Scenario: A driver that the tool did not start
- **WHEN** the tool did not start the driver process itself
- **THEN** the step is skipped and the note says that it needs the process

### Requirement: The suspended wake check runs with and without a command
The step `suspended_wake` SHALL run twice: with the wake-up alone, and with a single `DIM ?`
command sent right after the wake-up. With the wake-up alone, the driver SHALL log that it found
the standby together with its end. With the command, the command SHALL be answered OK.

#### Scenario: A driver that does not find the standby with its end
- **WHEN** the driver does not log, with the wake-up alone, that it found the standby together with its end
- **THEN** the step fails and names the line of the link that came, or that none came

### Requirement: The suspended wake check changes only the dimmer
The step `suspended_wake` SHALL change only the dimmer and SHALL set it back to the option of the
start, also after a failure. It SHALL let a paused driver go on before it ends, also after a
failure. If the receiver is in standby, the step SHALL switch it on first, as the other steps do.

#### Scenario: A check that fails while the driver is paused
- **WHEN** a part of the step fails after the driver process was paused
- **THEN** the driver process goes on, an open run is stopped and the dimmer is set back
