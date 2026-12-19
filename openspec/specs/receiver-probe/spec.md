# receiver-probe Specification

## Purpose

Defines the probe: the read-only telnet check of which settings a receiver has, when the setup and
the driver run it, which connection it uses, and how its result is stored.

## Requirements

### Requirement: Adding a receiver with telnet starts a probe
With the telnet connection mode, adding a receiver SHALL start a probe before the receiver is
stored. In HTTP mode there SHALL be no probe. While the probe runs, the setup SHALL show a page
that says that the check takes about 20 seconds, sometimes longer.

#### Scenario: Telnet mode
- **WHEN** a user adds a receiver with _Use Telnet connection_
- **THEN** the setup shows the probe page, probes the receiver, and stores it with the probe result when the probe succeeds

#### Scenario: HTTP mode
- **WHEN** a user adds a receiver with _Use HTTP connection_
- **THEN** the receiver is stored without a probe

### Requirement: The probe only reads
The probe SHALL send one telnet query per value and no command that changes the receiver state.

#### Scenario: A probe sends only queries
- **WHEN** the probe runs
- **THEN** every telnet line that it sends is a query, and the receiver state does not change

### Requirement: The probe has a time limit of 5 minutes and 3 tries
The tries of one probe SHALL share one time limit of 5 minutes, with at most 3 tries. Each try SHALL
get all the time that is left. A try that ends not complete before the limit SHALL be made again;
a try that reaches the limit SHALL end the probe. Before each try, the probe SHALL also wait for
the queries that wait already, at most 10 seconds; a longer wait SHALL end the probe with an
error.

#### Scenario: A try ends not complete before the limit
- **WHEN** a try of a probe ends before the time limit, but the order of the answers is not proven
- **THEN** the probe tries again, at most 3 tries in 5 minutes, and stores the last result as not complete when no try is complete

#### Scenario: A try reaches the limit
- **WHEN** a try of a probe is still waiting for answers when the 5 minute limit is reached
- **THEN** the probe makes no more tries, and the result is stored as not complete

### Requirement: The probe needs the main zone on
The probe SHALL start only with the main zone on. When it is off, the setup SHALL show a page that
asks the user to turn the receiver on and choose _Next_, or to skip the check. The driver SHALL
never turn the receiver on for a probe.

#### Scenario: Main zone off
- **WHEN** the setup starts a probe and the main zone of the receiver is off
- **THEN** the page "Turn on the receiver" is shown and no power command is sent

#### Scenario: Skip
- **WHEN** the user ticks _Skip the check_ on that page
- **THEN** the receiver is stored without a probe

### Requirement: Another probe error saves without a probe
When a probe of the setup fails for another reason than a main zone that is off, the setup SHALL
store the receiver without a new probe result, and the driver SHALL probe later when a probe is
due.

#### Scenario: The receiver refuses telnet
- **WHEN** the receiver refuses the telnet connection of the probe
- **THEN** the receiver is stored without a probe result

#### Scenario: No stored receiver values for an own connection
- **WHEN** the user asks for a new probe of a configured receiver that has no stored receiver values (for example from a `config.json` of the Python integration that was never connected), and the driver has no telnet connection that the probe can use
- **THEN** the setup opens no connection of its own and stores the receiver without a new probe result

### Requirement: Values the receiver does not have are left out
When a complete probe finds that the receiver does not have a value, the entities, simple commands
and buttons of that value SHALL be left out, and the telnet reads of the driver SHALL leave the
value out until a later probe finds it. Values that the receiver may not answer in its current
state, such as a value of a zone that is off, SHALL stay.

#### Scenario: A receiver without a setting
- **WHEN** a complete probe finds that the receiver does not answer the query of a setting
- **THEN** the select or switch of that setting is not offered and the telnet reads of the driver do not ask for it

### Requirement: The probe uses the telnet connection of the driver
A probe of a configured receiver SHALL run on the telnet connection of the driver when the driver
has or wants one. While the driver connects, its telnet connection is down, or the reads after a
connect or a telnet reconnect run, the setup SHALL wait up to 15 seconds for it; after that, the
setup SHALL store the receiver without a probe.

#### Scenario: The driver is connected
- **WHEN** the user ticks _Check again which settings the receiver has_ for a receiver that the driver has connected over telnet
- **THEN** the probe runs on that connection, and the probe opens no telnet connection of its own

#### Scenario: No telnet connection comes
- **WHEN** the driver is connecting to the receiver and has no telnet connection after 15 seconds
- **THEN** the receiver is saved without a probe

### Requirement: The setup probes on its own connection only when the driver has no telnet connection for it
For a configured receiver, the setup SHALL open its own telnet connection for the probe only when
the driver does not want a telnet connection (HTTP mode, or the receiver is not in use and not
connected), or the driver gave the receiver up after repeated panics.

#### Scenario: The receiver is not in use
- **WHEN** the user asks for a new probe of a configured receiver that has stored receiver values, that no Remote uses, and that the driver has not connected
- **THEN** the setup probes on a telnet connection of its own

### Requirement: The reads of the driver wait while a probe runs on its connection
While a probe runs on the telnet connection of the driver, the reads that the driver starts on
that receiver SHALL wait until the probe ends. Commands from the Remote SHALL still be sent. The
keep-alive and the signal check of the `denon-marantz` library SHALL go on.

#### Scenario: A command during the probe
- **WHEN** the user presses volume up while the probe runs
- **THEN** the command is sent to the receiver without a wait for the end of the probe

### Requirement: A probe of the setup ends a probe of the driver
When the setup asks for a probe while the driver runs a probe that it started by itself, the
driver SHALL end its own probe and run the probe of the setup.

#### Scenario: The driver probes when the setup asks
- **WHEN** the driver runs its own probe and the user saves the configure page with _Check again which settings the receiver has_
- **THEN** the probe of the driver ends and the probe of the setup runs on the same connection

### Requirement: The own connection of the setup also gets the HEOS version
When the setup probes on its own connection a receiver with HEOS, it SHALL also open HEOS and wait
up to 5 seconds after the probe, so that the result has the HEOS version. A result without the
HEOS version SHALL not make a probe due: when HEOS is ready and no probe is due, the driver SHALL
add the version to the stored result.

#### Scenario: HEOS is slow
- **WHEN** HEOS is not ready 5 seconds after the probe on the own connection
- **THEN** the probe result is stored without the HEOS version, and the driver adds it when HEOS is ready

### Requirement: The driver probes by itself when a probe is due
With telnet, while a probe is due, the driver SHALL probe by itself once telnet is up, the reads
after the connect or the last telnet reconnect are done, and the main zone is on. A probe is due
when no probe is stored, the last probe was not complete, the firmware or the HEOS version
changed, the last probe left a signal value open, or the last probe has no quick select count.

#### Scenario: A firmware update
- **WHEN** the driver connects and the firmware is not the one of the stored probe
- **THEN** the driver probes the receiver again when the main zone is on

### Requirement: The driver stops probing by itself in a connection after a result or an error
In one connection, the driver SHALL not probe by itself again after a probe result was stored, or
after its probe failed for another reason than a main zone that is off or a lost telnet
connection. A probe that lost the telnet connection SHALL be made again after the reconnect.

#### Scenario: An incomplete probe
- **WHEN** a probe of the driver ends not complete
- **THEN** the driver does not probe again until the next connection

### Requirement: A newer probe result wins
Each stored probe result SHALL get a number higher than the stored one. When the setup and the
driver both store a result, the higher number SHALL be kept; with the same number, the result of
the setup SHALL be kept. A new probe SHALL keep the results of earlier probes for the values that
it cannot check.

#### Scenario: The driver probed while a setup page was open
- **WHEN** the driver stores a new probe while the configure page is shown, and the user then saves the page without a new probe
- **THEN** the stored receiver keeps the probe of the driver

### Requirement: The result of a setup probe is stored when the setup ends early
A probe of the setup that runs on the connection of the driver SHALL be stored by the driver,
also when the setup ends before the probe ends. A probe on the own connection of the setup SHALL
end with the setup.

#### Scenario: The user cancels during the probe
- **WHEN** the user cancels the setup while a probe runs on the connection of the driver
- **THEN** the driver still stores the probe result

### Requirement: The configure page can ask for a new probe
The configure page SHALL have the check box _Check again which settings the receiver has_, off by
default. With telnet and the box ticked, saving the page SHALL probe the receiver with the same
steps as a new receiver.

#### Scenario: Box ticked in HTTP mode
- **WHEN** the user ticks the box and chooses _Use HTTP connection_
- **THEN** the options are saved without a probe
