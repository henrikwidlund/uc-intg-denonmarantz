## MODIFIED Requirements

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
