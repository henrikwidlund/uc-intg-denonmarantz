# configuration-store Specification

## Purpose

Defines the `config.json` file of the driver: its format, which stays readable by the Python
integration, and how it is read, checked, cleaned, restored and merged.

## Requirements

### Requirement: config.json is the receiver list of the Python integration
`config.json` SHALL be a JSON list of receivers with the field names of the Python integration, so
that a file of the Python integration loads without a change. The driver SHALL add its own values
to each receiver, and a file without them SHALL load. Fields that the driver does not know SHALL be
kept and written back with the receiver.

#### Scenario: A file of the Python integration
- **WHEN** the driver starts with a `config.json` that the Python integration wrote
- **THEN** each receiver in it gets its entities with the same entity ids, without a new setup

#### Scenario: A field of a newer version
- **WHEN** a stored receiver has a field that the driver does not know, and the driver saves the receiver
- **THEN** the written receiver still has that field with its value

### Requirement: Values that the driver does not use are dropped
The driver SHALL NOT use or write the fields of the Python integration `update_audyssey`, `zone2`,
`zone3` and `timeout`, and the fields of older driver versions `use_telnet_for_events`,
`hdmi_output_over_http`, `listed_queries`, `quick_select_count` and `heos`.

#### Scenario: Save of a Python file
- **WHEN** the driver saves a receiver that was read from a file with `timeout: 2000`
- **THEN** the written receiver has no `timeout` field

### Requirement: The volume step is read and written as the Python integration does
A `volume_step` of 1 or more SHALL read as 1 dB. A smaller number, `null` and a missing value
SHALL read as 0.5 dB without a log line. A value that is not a number SHALL read as 0.5 dB, with
the warning of a value that cannot be used. The driver SHALL write 1 dB as `1.0` and SHALL NOT
write a step of 0.5 dB.

#### Scenario: A large step
- **WHEN** `config.json` has `"volume_step": 2.5`
- **THEN** one volume up command changes the volume by 1 dB, and the next save writes `"volume_step": 1.0`

### Requirement: Only the id of a receiver must be valid
In `config.json` and in a restore, only the `id` of a receiver SHALL have to be valid. Each other
value that cannot be used SHALL fall back, and the receiver SHALL load. The driver SHALL write one
warning for each such receiver that names the receiver and the fields, not their values. A `null`
value of a field other than `name` and `address`, and a `serial` of only white space, SHALL take
the default without a warning.

#### Scenario: An unknown receiver type
- **WHEN** a stored receiver has `"receiver_type": "future_model"`
- **THEN** the receiver loads without a receiver type, and the log has a warning that names `receiver_type` but not the value

### Requirement: A bad name or address falls back
A `name` that is missing or not a text SHALL be the `id`. An `address` that is missing, not a
text, over 253 bytes, or has white space or a control character SHALL be empty. The driver then
looks the receiver up by its host name, MAC address or serial number.

#### Scenario: An address with a space
- **WHEN** a stored receiver has the address `192.0.2.1 x`
- **THEN** the receiver loads with an empty address, the log has a warning that names `address`, and a connect looks the receiver up

### Requirement: Another bad value takes its default or is dropped
A `host`, `serial` or `mac` that cannot be used SHALL be dropped; a `mac` that is not a MAC
address cannot be used. An `id_kind` that cannot be read SHALL read as the serial number. Any
other value that cannot be read SHALL take its default or read as not set.

#### Scenario: A flag that is not a flag
- **WHEN** a stored receiver has `"use_telnet": "yes"`
- **THEN** the receiver loads with telnet on, the default, and the log has a warning that names `use_telnet`

### Requirement: A file that cannot be read is moved aside
A `config.json` that cannot be read, is not valid JSON, is not a list, or holds a receiver that is
not an object or has no valid id, SHALL be renamed, with an error line in the log, and the driver
SHALL start with no receivers. A valid id is a text of at most 100 characters without a control
character or a line separator; an empty id is valid. When the file cannot be renamed, the driver
SHALL NOT start.

#### Scenario: A broken file
- **WHEN** the driver starts with a `config.json` that is not valid JSON
- **THEN** the file is renamed to `config.json.bad-<time>`, the log has an error line, and the driver runs with no receivers

#### Scenario: An id that is not a text
- **WHEN** the driver starts with a `config.json` in which one receiver has `"id": 7`
- **THEN** the file is renamed to `config.json.bad-<time>`, and the driver runs with no receivers

### Requirement: A moved file has a free name with the UTC time
A moved `config.json` SHALL get the name `config.json.bad-<UTC time>`, with the time in the form
`YYYYMMDDTHHMMSSZ`. When that name is taken, `-1`, `-2` and so on SHALL be added. The next save
SHALL NOT overwrite the moved file.

#### Scenario: Two moves in the same second
- **WHEN** `config.json.bad-20261219T081500Z` exists and a bad `config.json` is moved at that time
- **THEN** the file is renamed to `config.json.bad-20261219T081500Z-1` and the older file stays

### Requirement: Only the newest 3 moved files are kept
After a move, the driver SHALL delete the oldest moved files, the files and folders whose names
start with `config.json.bad-`, so that 3 are left with the new one. The file of this move SHALL
never be deleted. Names with the Unix time in seconds SHALL count as older than names with the
UTC time. Each deleted file SHALL be logged as info, and a failed delete as a warning.

#### Scenario: A fourth bad file
- **WHEN** the folder holds 3 moved files and the driver moves one more bad `config.json`
- **THEN** the oldest moved file is deleted, and 3 moved files are left, the new one with them

### Requirement: A receiver id is in the list once
A receiver with the id of a receiver before it in the file SHALL be left out with a warning, and
the next save SHALL write the file without it. The first receiver with an empty id SHALL be kept
in the file.

#### Scenario: An id twice
- **WHEN** `config.json` holds two receivers with the same id
- **THEN** the driver uses the first one and the next save writes only the first one

### Requirement: Texts learned from the receiver are cleaned, not refused
In `config.json` and in a restore, the name and the serial number of a receiver SHALL have their
control characters and line separators removed and SHALL be cut to 100 characters; the serial
number SHALL also lose white space at its ends. Control characters and line separators SHALL also
be removed from the preset and favorite names and the stored receiver values. Such a text SHALL
NOT make the file or the restore fail.

#### Scenario: A serial number with a control character
- **WHEN** a stored receiver has a serial number with a tab character
- **THEN** the file loads, and the receiver has the serial number without the tab

### Requirement: A restore refuses a backup with a bad id
A restore SHALL refuse a backup, and change nothing, when it is not a JSON list, or when a
receiver in it is not an object, has an id that is missing, not a text, empty, over 100 characters
or with a control character or a line separator, or has the id of another receiver in the list.
Other values SHALL be read as in `config.json`. A restored empty list SHALL remove all receivers.

#### Scenario: An id twice
- **WHEN** a user restores a backup in which two receivers have the same id
- **THEN** the restore page shows an error and the configured receivers stay as they were

#### Scenario: An address with a space
- **WHEN** a user restores a backup with the address `192.0.2.1 x`
- **THEN** the receiver is restored with an empty address, and a connect looks it up

### Requirement: A text that is not a backup is refused with its position
A restore SHALL refuse a text that is not a JSON list of receivers, with an error that names the
line and the column, and change nothing. The English text of the error SHALL also say that a
backup of an older version cannot be restored and that a new backup is needed. A backup of version
0.0.9-pre10 or earlier is such a text.

#### Scenario: A backup of version 0.0.9-pre10
- **WHEN** a user pastes a backup that version 0.0.9-pre10 made
- **THEN** the restore page shows the error and nothing changes

### Requirement: A setup save merges each value with the store
When a setup stores a receiver that the running driver changed while the setup page was open, each
value SHALL be the one of the setup where the setup changed it, else the stored one. The id and its
kind SHALL be the ones of the setup. A changed address SHALL take the host name of the setup with
it.

#### Scenario: Preset names learned during the setup
- **WHEN** the driver stores new preset names while a user changes the volume step on the configure page
- **THEN** the saved receiver has the new volume step and the new preset names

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

### Requirement: Receivers are listed in the order they were added
The driver SHALL keep the receivers in `config.json` and in the setup lists in the order in which
they were added.

#### Scenario: Two receivers
- **WHEN** a user adds receiver B and then receiver A
- **THEN** the configured receivers are listed as B, then A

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
