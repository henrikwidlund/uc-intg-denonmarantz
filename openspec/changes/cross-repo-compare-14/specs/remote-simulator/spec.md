## MODIFIED Requirements

### Requirement: The standby of the Remote ends a long run
The step `standby_run` SHALL run only when `--only` names it. It SHALL start a long run of the
simple command `DIMMER_TOGGLE` on the remote entity and send `enter_standby` while the run is
active, first for a `send_cmd` with a repeat count and then for a `send_cmd_sequence`. The step
SHALL pass only when the driver logs for each run that it stopped and, with a second connection,
the dimmer of the receiver does not change after that.

#### Scenario: A run that stops at the standby
- **WHEN** a maintainer runs the tool with `--only standby_run` and the driver stops both runs at `enter_standby`
- **THEN** the step passes and the dimmer has the option of the start

#### Scenario: A run that goes on after the standby
- **WHEN** the dimmer of the receiver still changes after the driver got `enter_standby`
- **THEN** the step fails and the dimmer is set back to the option of the start

#### Scenario: A sequence that goes on after the standby
- **WHEN** the driver stops the `send_cmd` run at `enter_standby` and does not log the stop of the `send_cmd_sequence` run
- **THEN** the step fails, names `send_cmd_sequence`, and the dimmer is set back to the option of the start

#### Scenario: No second connection
- **WHEN** the tool has no second connection to the receiver
- **THEN** the dimmer of the receiver is not checked and the note of the step says so
