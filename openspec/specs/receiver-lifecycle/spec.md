# receiver-lifecycle Specification

## Purpose

Defines how configured receivers become devices with entities, and how an added, changed or
removed receiver, or a value the driver learns from the receiver, reaches the entities and
`config.json`.

## Requirements

### Requirement: Each stored receiver gets its entities
Each receiver in `config.json` SHALL get its entities on the Remote when the driver starts, and
each receiver that a setup or a restore adds SHALL get its entities when it is stored. The driver
SHALL log the number of configured receivers at the start.

#### Scenario: Start with two receivers
- **WHEN** the driver starts with two receivers in `config.json`
- **THEN** the log says `2 configured receivers` and a Remote sees the entities of both receivers as available entities

### Requirement: A receiver that the library refuses is added at its next change
When the library refuses to add a receiver while the driver runs, the driver SHALL log a warning
with `changing the receivers failed`, and the receiver SHALL have no entities. The next stored
change of that receiver SHALL add it again.

#### Scenario: A failed add
- **WHEN** the library refuses a receiver that a setup adds, and a later setup of it is saved with a change
- **THEN** the log has the warning for the first add, and the receiver gets its entities with the later setup

### Requirement: A receiver with an empty id is skipped
A stored receiver with an empty id SHALL get no entities, and the driver SHALL log a warning that
names it. A new pairing of the receiver in the setup SHALL store it with a new id.

#### Scenario: An empty id in the file
- **WHEN** `config.json` holds a receiver with `"id": ""`
- **THEN** the driver starts, the receiver has no entities, and the log has a line that it was skipped because its id is empty

### Requirement: A changed receiver keeps its task and changes its entities
When a setup or a restore changes a stored receiver, the driver SHALL give the new configuration
to the running task of that receiver, and SHALL add, remove and redefine its entities to match the
new configuration. A receiver without a running task after its panic restarts SHALL start again
with the new configuration. A redefined entity SHALL keep its state and its subscriptions.

#### Scenario: A new name
- **WHEN** a restore gives a configured receiver a new name
- **THEN** its entities get the new name and keep their state

#### Scenario: HTTP only
- **WHEN** a setup changes a receiver from telnet to HTTP only
- **THEN** the entities that need telnet are removed from the available entities

### Requirement: A store with the same values changes nothing
A store of a receiver with the values that it has already SHALL NOT change its task or its
entities. A setup of a receiver that stays unavailable after its panic restarts SHALL still start
it again.

#### Scenario: A restore with a changed and an unchanged receiver
- **WHEN** a user restores a backup in which only the name of one of two connected receivers differs
- **THEN** only the entities of that receiver change, and the connection of the other receiver stays

### Requirement: A changed connection makes the receiver connect again
A change of the address, of the connection mode or of the signal check time, or a new
configuration that clears the stored missing sources, SHALL make the task of the receiver connect
again with the new configuration when a Remote uses the receiver.

#### Scenario: A new address
- **WHEN** a Remote uses a connected receiver and a setup stores a new address for it
- **THEN** the driver connects to the receiver at the new address

### Requirement: A removed receiver loses its entities first
When a receiver is removed from the store, the driver SHALL remove its device and entities from
the library first and then end its connection. A command that still reaches the receiver SHALL be
answered with code 503.

#### Scenario: Remove a receiver
- **WHEN** a setup removes a configured receiver
- **THEN** its entities are not available and its connection ends

### Requirement: Values found on the receiver are stored
The driver SHALL store in `config.json` what it finds on the receiver: the address and the host
name, the serial number and the MAC address, the receiver kind, the receiver values and the probe
result, the reported subwoofer, the answered queries, the missing sources, the form and the names
of the tuner presets and the names of the network favorites. Found values that fail the check of
a stored receiver SHALL NOT be stored, with a warning. A failed write SHALL be logged as a
warning.

#### Scenario: Preset names
- **WHEN** a connected receiver reports the names of its tuner presets for the first time
- **THEN** `config.json` holds the names after the log line `saving what the receiver reported`

#### Scenario: A subwoofer level
- **WHEN** a connected receiver without a stored highest reported subwoofer reports the level of subwoofer 2
- **THEN** `config.json` holds `"reported_subwoofers": 2` for the receiver

#### Scenario: An LFE level
- **WHEN** a connected receiver without stored answered queries reports `PSLFE 05`
- **THEN** `config.json` holds `"answered_queries": ["PSLFE ?"]` for the receiver

### Requirement: Older found values count only in part
Found values that the receiver reported before the newest configuration reached its connection, or
that come after another writer such as a setup changed the stored receiver, SHALL change only the
names of the tuner presets and favorites, the form of the tuner presets, a newer probe result, a
higher reported quick select count, a higher reported subwoofer and more answered queries. The
values of the setup SHALL win, in the store and in memory.

#### Scenario: A setup address and an old found address
- **WHEN** a setup stores a new address while the receiver connection still reports the old one
- **THEN** `config.json` keeps the address of the setup

#### Scenario: An old found value with a higher subwoofer
- **WHEN** a setup stores a receiver, and found values from before that setup have the highest reported subwoofer 2 while the store has none
- **THEN** `config.json` gets `"reported_subwoofers": 2` and keeps the other values of the setup

### Requirement: Found values that change the entities update them at once
When found values change which entities a receiver can have, for example after a new probe or a
firmware update, the driver SHALL add, remove or redefine the entities at once.

#### Scenario: A probe finds a missing value
- **WHEN** a new probe finds that the receiver does not have a value that has a sensor
- **THEN** the sensor entity is removed from the available entities

### Requirement: The log names a change of the receiver values
When the receiver reports other receiver values than the stored ones, and its serial number and
MAC address do not show another receiver, the driver SHALL write an info line that says that the
receiver values changed, with the receiver type, the port and the read method. The Remote keeps
the features, UI pages and simple commands that it got when the entity was added, so the user
adds the media player and remote entities again after such a line.

#### Scenario: A firmware update changes the values
- **WHEN** the driver connects to a receiver that reports other receiver values than the stored ones
- **THEN** the log has an info line with `receiver values changed`, the receiver type, the port and the read method
