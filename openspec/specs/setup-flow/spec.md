# setup-flow Specification

## Purpose

Defines the setup pages that a user sees on the Remote or in the web configurator, the options of
a receiver with their limits, and when a setup replaces the configured receivers.

## Requirements

### Requirement: The first page offers an advanced setup
The first setup page SHALL have an _Advanced setup_ check box, off by default. Without it, a new
setup SHALL search the network. With it, the setup SHALL also offer to enter the address of a
receiver and to restore a backup; a later setup SHALL also offer to back up and to change the log
level.

#### Scenario: A simple setup searches
- **WHEN** a user starts the setup and leaves _Advanced setup_ off
- **THEN** the setup searches the network for receivers and shows no address page

#### Scenario: An advanced setup offers more
- **WHEN** a user ticks _Advanced setup_ in a setup of a driver that has configured receivers
- **THEN** the menu also offers to back up, to restore and to change the log level, and adding a receiver offers to enter an address

### Requirement: A search without a new receiver says so
When a search finds no receiver, the setup SHALL show a "No receiver found" page. When a search
while adding a receiver finds only receivers that are configured already, it SHALL show a "No new
receiver found" page. On both pages, _Next_ SHALL search again.

#### Scenario: Nothing found
- **WHEN** the search finds no receiver
- **THEN** the page "No receiver found" asks the user to turn the receiver on and check the network, and _Next_ searches again

### Requirement: A new receiver gets an options page with its defaults
After the user chooses a found receiver, the setup SHALL show its options: show all sources,
manufacturer, connection mode, Dirac, AM/FM tuner, volume step and, where it applies, the signal
check time. Brand, Dirac and tuner SHALL come from the chosen receiver; without an answer, Dirac
SHALL be no and the tuner yes. The other defaults SHALL be sources in use only, telnet mode, 0.5 dB
and 5 seconds.

#### Scenario: Defaults of a Marantz receiver with Dirac
- **WHEN** the user chooses a found Marantz receiver that reports Dirac Live
- **THEN** the options page shows Marantz, Dirac yes, telnet mode and 0.5 dB as preselected values

### Requirement: The setup asks the receiver for its tuner
When the device description of a receiver does not say whether it has an AM/FM tuner, the setup
SHALL ask the receiver over a short telnet connection of its own, which waits at most 1.5 seconds
per step. This check gets an answer only while the receiver plays the tuner. The setup SHALL make
this check after it read the receiver: for a found receiver, for an entered address, and on the
configure page when the tuner option was never set.

#### Scenario: The receiver plays the tuner
- **WHEN** the description of a found receiver gives no tuner info and the receiver plays the tuner
- **THEN** the options page preselects the tuner option as yes

#### Scenario: No second telnet connection
- **WHEN** the receiver allows only one telnet connection, the driver holds it, and the description gives no tuner info
- **THEN** the tuner check gets no answer

### Requirement: The tuner field says when the tuner is not known
When the tuner is not known after the description and the tuner check, and the model name does not
tell, the tuner field SHALL say that the driver was unable to determine it, and the user SHALL
choose.

#### Scenario: Tuner not known
- **WHEN** the receiver gives no tuner info in its description, plays another source than the tuner, and its model name does not tell
- **THEN** the field label says that the driver was unable to determine this capability

### Requirement: The signal check time is 0 or from 3 to 3600 seconds
The signal check time SHALL accept 0 (off) or a whole number from 3 to 3600 seconds; an empty
field SHALL mean the default. Any other value SHALL show the page again with the error "The signal
check time must be 0 or from 3 to 3600". A receiver without the signal check SHALL not show the
field.

#### Scenario: A value below the lowest time
- **WHEN** the user enters 2 as the signal check time
- **THEN** the page is shown again with the error and nothing is stored

#### Scenario: A receiver without the check
- **WHEN** the receiver reports a protocol version without the signal check
- **THEN** the options page has no signal check field

### Requirement: Configure a receiver shows its options
The menu SHALL have the own action _Configure a receiver_. It SHALL first ask the receiver whether
it has Dirac, and whether it has a tuner if the tuner option was never set, then show the stored
options of the receiver with the answers. Without an answer, the stored values SHALL be shown.

#### Scenario: The receiver answers
- **WHEN** a user chooses _Configure a receiver_ for a receiver that reports Dirac Live
- **THEN** the configure page shows Dirac yes

### Requirement: The configure page has the address in the advanced setup
In the advanced setup, the configure page SHALL also have the IP address or host name of the
receiver, filled with the stored host name, else the stored address. An unchanged field SHALL keep
the address and the host name. An empty field SHALL keep the address and end the host name.

#### Scenario: Not in the advanced setup
- **WHEN** a user configures a receiver without _Advanced setup_
- **THEN** the configure page has no address field

### Requirement: A new IP address is checked once before it is saved
When the user enters a new IP address on the configure page, the setup SHALL ask that address
once and wait at most 2 seconds. If another receiver answers there, the page SHALL show again with
the error "Another receiver answers at <address>" and nothing SHALL be saved. Without an answer,
the address SHALL be saved.

#### Scenario: Another receiver at the address
- **WHEN** the user enters an IP address where a receiver with other ids answers
- **THEN** the page is shown again with the error and the entries of the user

#### Scenario: No answer
- **WHEN** the user enters an IP address where no receiver answers within 2 seconds
- **THEN** the address is saved

### Requirement: An address field takes an IP address or a host name only
An address field SHALL accept an IP address or a host name. A link-local IPv6 address has its
own requirement. White space at the start and the end SHALL be removed. Text with white space
inside, control characters or more than 253 bytes SHALL show the page again with "Invalid
address: ...".
A port, a path or a URL SHALL show it again with "Enter only an IP address or a host name, without
a port or a path: ...".

#### Scenario: A URL
- **WHEN** the user enters `http://192.0.2.10/`
- **THEN** the page is shown again with the error that asks for an address without a path, and the text in quotes, cut to 60 characters

#### Scenario: An address with a port
- **WHEN** the user enters `192.0.2.10:23`
- **THEN** the page is shown again with the error that asks for an address without a port

### Requirement: A setup replaces the receivers only when it ends with one
A first setup and a reset SHALL replace the configured receivers only when the setup ends with a
receiver. A restore SHALL replace all configured receivers; a restored empty list SHALL remove
all. A receiver of the backup that is configured SHALL keep the values that the driver learned
from the receiver, as the configuration-store requirement "A stored configuration that lacks a
learned value keeps it" says. A setup that is canceled SHALL keep the configured receivers.

#### Scenario: A canceled first setup
- **WHEN** a first setup is canceled before a receiver is added
- **THEN** the configured receivers stay

#### Scenario: An empty restore
- **WHEN** a user restores a backup with an empty list
- **THEN** all receivers are removed

#### Scenario: A restore of a backup without the answered queries
- **WHEN** a user restores a backup in which a configured receiver has no `answered_queries`, and the driver has the answered query `PSLFE ?` for it
- **THEN** the receiver has the other values of the backup and keeps the answered query and the LFE level number

#### Scenario: A restore of an older backup of a configured receiver
- **WHEN** a user restores a backup in which a configured receiver has a lower reported quick select count
- **THEN** the receiver has the other values of the backup and keeps its reported quick select count

### Requirement: The driver sets no setup time limit by default
The driver SHALL set no time limit for a setup unless the environment variable `UC_SETUP_TIMEOUT`
sets one in seconds; `0` SHALL mean no limit. The Remote has its own setup limit, which the driver
does not control.

#### Scenario: A user waits on a page
- **WHEN** `UC_SETUP_TIMEOUT` is not set and a setup page stays open for a long time
- **THEN** the driver does not end the setup

### Requirement: A saved setup starts a stopped receiver again
When a setup saves or adds a receiver that the driver gave up after repeated panics in its tasks,
the driver SHALL start that receiver again, also when the setup changed nothing. A restore SHALL
start it again only when the backup differs from the configured receivers. The panic-recovery spec
has the rules of the restart.

#### Scenario: A receiver that was given up
- **WHEN** a receiver is unavailable after repeated panics and the user saves its options again
- **THEN** the driver starts the receiver again

### Requirement: A receiver without an id is not stored
The setup SHALL not store a receiver without an id. _Configure a receiver_ SHALL end with an error
for a configured receiver with an empty id; the user adds it again with the search, which stores
it with a new id.

#### Scenario: Configure a receiver with an empty id
- **WHEN** a user chooses _Configure a receiver_ for a receiver whose stored id is empty
- **THEN** the setup ends with the error "The receiver has no serial number or MAC address that can be used." and nothing is stored

### Requirement: A failed read of the chosen receiver says why
When the setup cannot read the chosen receiver, it SHALL end with an error of the matching kind
and a short text for the user, and it SHALL log the failure once, with the address and the cause.

#### Scenario: No answer in time
- **WHEN** the read of the chosen receiver times out
- **THEN** the setup ends with a timeout error and the text "The receiver did not answer in time. Make sure it is on."

#### Scenario: Not reachable
- **WHEN** the chosen receiver cannot be reached
- **THEN** the setup ends with a connection error and the text "The receiver could not be reached. Make sure it is on and on the same network."

### Requirement: A receiver that cannot be used says why
When the chosen receiver answers but cannot be used, the setup SHALL end with an error and a short
text: for answers that do not prove a Denon or Marantz receiver, or no device description, "The
receiver did not answer as a Denon or Marantz receiver. Try again."; for no usable id, "The
receiver has no serial number or MAC address that can be used.".

#### Scenario: No MAC address
- **WHEN** the user chooses a newer receiver that gives no MAC address
- **THEN** the setup ends with the error "The receiver has no serial number or MAC address that can be used."

### Requirement: A failed search says so
When the network search of the setup fails, the setup SHALL end with an error and the text "The
search for receivers failed. Try again.".

#### Scenario: The search fails
- **WHEN** the network search of the setup fails
- **THEN** the setup ends with an error and the text "The search for receivers failed. Try again."

### Requirement: Other setup errors use the texts of the library
Another failed read of the chosen receiver SHALL end the setup with the text of the library for an
unexpected failure. A receiver that cannot be stored SHALL end the setup with the text of the
library for a configuration that cannot be stored.

#### Scenario: A receiver that fails the store check
- **WHEN** the receiver that the setup returns fails the check of the stored values
- **THEN** the setup ends with an error and the library text for a configuration that cannot be stored

### Requirement: A setup that adds a receiver ends with its entities
A setup that changes the stored receivers SHALL end only after the driver has added, changed or
removed their entities, or after 5 seconds, whichever comes first. After 5 seconds the setup SHALL end
all the same, with a warning in the log.

#### Scenario: The Remote asks for the entities at the end of a setup
- **WHEN** a setup adds a receiver and the Remote asks for the available entities when the setup ends
- **THEN** the answer has the entities of the new receiver

### Requirement: Square brackets are accepted only around an IPv6 address
An address field SHALL accept square brackets only around an IPv6 address. Other text with `[` or
`]` SHALL show the page again with "Enter only an IP address or a host name, without a port or a
path: ...".

#### Scenario: A host name in brackets
- **WHEN** the user enters `[avr.local]`
- **THEN** the page is shown again with the error that asks for an IP address or a host name, and nothing is stored

#### Scenario: An IPv4 address in brackets
- **WHEN** the user enters `[192.0.2.1]`
- **THEN** the page is shown again with the error that asks for an IP address or a host name

#### Scenario: Empty brackets
- **WHEN** the user enters `[]`
- **THEN** the page is shown again with the error that asks for an IP address or a host name

### Requirement: A link-local IPv6 address needs a zone
An address field SHALL accept a link-local IPv6 address (`fe80::/10`) only with a zone, with or
without square brackets. Without a zone it SHALL show the page again with "A link-local IPv6
address needs a zone, for example fe80::1%eth0: ...". An address that `config.json` already has
is not checked this way when the driver loads it.

#### Scenario: A link-local address without a zone
- **WHEN** the user enters `fe80::1` or `[fe80::1]`
- **THEN** the page is shown again with the error that asks for a zone, and nothing is stored

#### Scenario: A link-local address with a zone
- **WHEN** the user enters `[fe80::1%eth0]`
- **THEN** the address `fe80::1%eth0` is accepted

#### Scenario: A stored link-local address without a zone
- **WHEN** `config.json` has a receiver with the address `fe80::1`
- **THEN** the driver loads the receiver with this address
