## MODIFIED Requirements

### Requirement: A setup save keeps learned values and ids
When a setup stores a receiver, the newer probe result, the higher reported quick select count and
the higher reported subwoofer of the setup and the store SHALL win, and the answered queries of
both SHALL be kept. A serial number or MAC address
that the setup lacks SHALL be kept from the store, and a new id SHALL keep the serial number and
the MAC address of the old one where the setup lacks them.

#### Scenario: A pairing without a MAC address
- **WHEN** a configured receiver with a stored MAC address is paired again and the pairing finds only its serial number
- **THEN** the saved receiver still has the stored MAC address

#### Scenario: A setup of a receiver with two reported subwoofers
- **WHEN** a configured receiver with the stored highest reported subwoofer 2 is set up again
- **THEN** the saved receiver still has the highest reported subwoofer 2

## ADDED Requirements

### Requirement: The highest reported subwoofer is stored and only grows
The driver SHALL store, as the optional value `reported_subwoofers` of a receiver in `config.json`,
the highest subwoofer (1 to 4) for which the receiver reported a level. A higher reported
subwoofer SHALL replace the stored value; a lower one, or a connection without a reported level,
SHALL NOT change it. A file without the value SHALL load, and the value SHALL NOT be written while
no level was reported. A stored value that is not a whole number from 1 to 4 SHALL be dropped.

#### Scenario: The receiver reports the level of subwoofer 2
- **WHEN** a receiver without a stored value reports `PSSWL2 50`
- **THEN** `config.json` gets `"reported_subwoofers": 2` for the receiver and the receiver gets the subwoofer 2 level number

#### Scenario: A file of the Python integration
- **WHEN** the driver reads a receiver without `reported_subwoofers`
- **THEN** the receiver loads, and a save does not add the value

#### Scenario: A connection that reports only subwoofer 1
- **WHEN** the stored value is 2 and the receiver reports only the level of subwoofer 1 in a later connection
- **THEN** the stored value stays 2

### Requirement: The answered queries are stored and only grow
The driver SHALL store, as the optional list `answered_queries` of a receiver in `config.json`,
the query texts of center level, dialog control, LFE level and bass sync that the receiver has
answered: in a probe, or with a value on a connection. A stored query SHALL NOT be removed, also
not by a probe without an answer. A file without the list SHALL load, and an empty list SHALL NOT
be written. Other texts SHALL be left out.

#### Scenario: The receiver reports the LFE level
- **WHEN** a receiver without stored answered queries reports `PSLFE 05`
- **THEN** `config.json` gets `"answered_queries": ["PSLFE ?"]` for the receiver and the receiver gets the LFE level number

#### Scenario: A probe gets an answer
- **WHEN** a probe of a receiver without stored answered queries gets an answer to `PSBSC ?`
- **THEN** `config.json` gets `"answered_queries": ["PSBSC ?"]` for the receiver

#### Scenario: A later probe gets no answer
- **WHEN** the stored list has `PSLFE ?` and a later complete probe gets no answer to `PSLFE ?`
- **THEN** the stored list still has `PSLFE ?`, and the absent values of the stored probe have the LFE level

#### Scenario: A file of the Python integration
- **WHEN** the driver reads a receiver without `answered_queries`
- **THEN** the receiver loads, and a save does not add the list

#### Scenario: A text of another value
- **WHEN** the stored list is `["PSLFE ?", "MV?"]`
- **THEN** the receiver loads with the answered query `PSLFE ?` only

### Requirement: A stored configuration that lacks a learned value keeps it
When the stored configuration of a configured receiver that the driver has loaded changes, for
example by a restore or a setup save, and it has an older probe result, a lower reported quick
select count, a lower reported subwoofer or fewer answered queries than the driver has, the driver
SHALL keep its values, SHALL NOT remove an entity of the receiver for them, and SHALL write them
to `config.json`. A configuration that lacks none of them SHALL cause no extra write.

#### Scenario: A restore of a backup from before the LFE level was answered
- **WHEN** the stored answered queries have `PSLFE ?` and a backup without `answered_queries` is restored while the driver runs
- **THEN** the LFE level number stays an available entity and `config.json` has `"answered_queries": ["PSLFE ?"]` again

#### Scenario: A restore of a backup from before the second subwoofer
- **WHEN** the highest reported subwoofer is 2 and a backup without `reported_subwoofers` is restored while the driver runs
- **THEN** the subwoofer 2 level number stays an available entity and `config.json` has `"reported_subwoofers": 2` again

#### Scenario: A restore of a backup with a lower quick select count
- **WHEN** the receiver reported quick select 6 and a backup with a lower reported quick select count is restored while the driver runs
- **THEN** the quick select entity keeps its options and the stored count is 6 again

#### Scenario: A receiver that is removed and added again
- **WHEN** a receiver with the highest reported subwoofer 2 is removed and then set up again
- **THEN** the new receiver has no stored highest reported subwoofer until it reports a level
