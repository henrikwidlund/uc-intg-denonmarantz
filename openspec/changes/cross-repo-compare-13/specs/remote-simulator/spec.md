## ADDED Requirements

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
