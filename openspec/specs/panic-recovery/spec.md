# panic-recovery Specification

## Purpose

Defines what happens when code of the driver panics: which part restarts, how often, and when the
driver stops, so that one bug does not take down all receivers.

## Requirements

### Requirement: A panic in a command or a setup page gives an error
A panic while the driver handles an entity command or a setup page SHALL be answered to the Remote
with an error. The driver and its other receivers SHALL keep running.

#### Scenario: A command handler panics
- **WHEN** the handling of an entity command panics
- **THEN** the Remote gets an error answer for that command and the next command is handled

### Requirement: A panic in the task of one receiver restarts only that receiver
A panic in the task that talks to one receiver, or in the task that sends its state to the Remote,
SHALL end the connection to that receiver and start the receiver again with its configuration and
new tasks. Its entities SHALL stay; they SHALL show the receiver as unavailable until it is
connected again. The other receivers SHALL NOT be affected.

#### Scenario: One receiver panics
- **WHEN** a Remote uses two receivers and the task of the first one panics
- **THEN** the log has an error line for the restart, the first receiver connects again, and the second one keeps its connection

#### Scenario: A command during the panic
- **WHEN** the task that talks to the receiver panics and a command for the receiver comes before the restart
- **THEN** it is answered with code 503 and the text `the receiver is not available`

### Requirement: At most three restarts in ten minutes
The driver SHALL restart a receiver after a panic at most 3 times in any 10 minutes. The next
panic in that time SHALL leave the receiver unavailable, with no connection, and each command for
it SHALL be answered with code 503 and the text `the receiver is not available`.

#### Scenario: A fourth panic
- **WHEN** the task of a receiver panics for the fourth time within 10 minutes
- **THEN** the log has an error line that the receiver stays unreachable, and its entities stay unavailable

### Requirement: A saved setup or a restart starts an unavailable receiver again
A receiver that stays unavailable after its restarts SHALL start again, with a fresh count of
restarts, when the driver restarts, and when a setup of it ends its pairing, its configure page or
a restore check. This SHALL also hold when the setup changed nothing, and when nothing is stored
after it. A restore that equals the configured receivers SHALL NOT start it. The start by a setup
SHALL be logged as info.

#### Scenario: An unchanged setup
- **WHEN** a receiver is unavailable after its restarts and a user opens its configure page and saves it without a change
- **THEN** the receiver starts again and connects when a Remote uses it

#### Scenario: A restore without a change
- **WHEN** a receiver is unavailable after its restarts and a user restores a backup that equals the configured receivers
- **THEN** the receiver stays unavailable

### Requirement: A panic of the device manager ends the driver
While the driver runs, a panic in the part of the driver that all receivers share, which adds,
changes and removes the receivers, SHALL log an error and end the process at once, so that the
Remote starts the driver again.

#### Scenario: The shared part panics
- **WHEN** the part that manages the receivers panics while the driver runs
- **THEN** the log has the error line `the device manager panicked: the driver stops` and the process aborts

### Requirement: Restarts and receivers that stay down are logged as errors
Each restart after a panic SHALL be logged as an error line that names the receiver, the task
that panicked, and the number of the restart. A receiver that stays unavailable after its
restarts SHALL be logged as an error line that names the receiver.

#### Scenario: The first restart
- **WHEN** the task of a receiver panics for the first time
- **THEN** the log has an error line with `restarting the receiver, restart 1 of 3 in 10 min`

### Requirement: A panic in another task ends only that task
A panic in a task that is not the task of a receiver or the device manager, for example a telnet
task of the receiver library, a task of one Remote connection or a helper task of the driver, SHALL
end only that task, except in the cases of the next requirement. The driver SHALL keep running, and
the device manager SHALL NOT restart a receiver for it.

#### Scenario: A telnet task of the receiver library panics
- **WHEN** a telnet task of the receiver library panics
- **THEN** the driver process keeps running and the log has no restart line for it

### Requirement: Two library tasks pass a panic on
A panic in the start task of the receiver library SHALL pass on to the task of the receiver, which
then restarts as after its own panic. A panic in the server task or the engine task of the
integration library, outside a command handler or a setup page, SHALL end the driver with an error:
the log has `a task of the driver panicked` and `Server error:`.

#### Scenario: The start task of the receiver library panics
- **WHEN** the start task of the receiver library panics while a receiver connects
- **THEN** the task of the receiver panics too and the log has a restart line for it
