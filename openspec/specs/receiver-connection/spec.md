# receiver-connection Specification

## Purpose

Decides when the driver connects to a receiver, how it connects again after a failure, and how
the connection shows on the Remote.

## Requirements

### Requirement: A receiver is connected while a Remote uses it
The driver SHALL connect a receiver when at least one Remote starts to use it: the Remote is
connected, is not in standby, did not send `disconnect`, and subscribed at least one entity of
the receiver. When no Remote uses the receiver anymore, the driver SHALL disconnect it. Without
a Remote that uses it, the driver SHALL connect a receiver only for a command (see the next
requirement).

#### Scenario: A Remote subscribes an entity
- **WHEN** an awake Remote subscribes the media player of a configured receiver that is not connected
- **THEN** the driver connects to the receiver

#### Scenario: The last Remote goes to standby
- **WHEN** the only Remote that uses a connected receiver enters standby
- **THEN** the driver disconnects the receiver

#### Scenario: A receiver that no Remote uses
- **WHEN** the driver starts with two configured receivers and the Remote subscribed only the entities of the first one
- **THEN** the driver connects only the first receiver

### Requirement: A command connects a receiver that is not connected
A command for a receiver that is not connected SHALL start a connect, unless a connect runs or
the driver is in the reconnect tries after a failed connect. This connection, with its
reconnects, SHALL stay until a Remote uses the receiver and then stops using it.

#### Scenario: A command to an unused receiver
- **WHEN** a Remote sends a command to a receiver that is not connected and that no Remote uses
- **THEN** the driver connects the receiver and the connection stays after the command

#### Scenario: The connection ends with the Remote
- **WHEN** a Remote starts to use that receiver and later stops using it
- **THEN** the driver disconnects the receiver

### Requirement: A failed connect is tried again with a growing wait
After a failed connect, the driver SHALL connect again after a wait, only while the connection
is wanted: a Remote uses the receiver or a command connected it, and no disconnect came since.
The wait SHALL be 0.5 seconds after the first failed try and twice as long after each further
failed try, at most 5 seconds, and up to a fifth shorter at random. It SHALL count from the
start of the failed try and SHALL end at least 50 ms after the end of that try.

#### Scenario: Three failed tries
- **WHEN** three connects of a wanted receiver fail in a row, each within 100 ms
- **THEN** the next tries start about 0.5, 1 and 2 seconds after the start of the failed ones, each up to a fifth earlier

#### Scenario: A slow failed connect
- **WHEN** the first connect of a wanted receiver fails after 3 seconds
- **THEN** the next try starts 50 ms after the end of the failed one

#### Scenario: No Remote uses the receiver anymore
- **WHEN** the Remote that used the receiver enters standby during the wait
- **THEN** the driver makes no further connect tries

#### Scenario: Many failed tries
- **WHEN** ten connects of a wanted receiver fail in a row, each within 100 ms
- **THEN** the wait before the next try is at most 5 seconds

### Requirement: The count of failed tries starts again
The count of failed tries SHALL start again at a connect request of a Remote, a command that
starts a connect, a connect again at once, and a connect that works.

#### Scenario: A connection after failed tries
- **WHEN** a connect works after three failed tries, and a later connect fails within 100 ms
- **THEN** the next try starts about 0.5 seconds after the start of that failed connect

### Requirement: A command fails at once during the reconnect tries
After a failed connect, a command SHALL not start a connect and SHALL not wait for one, during
the reconnect wait and during the next tries. This ends at a connect request or a disconnect
request of a Remote, and at a connect again at once.

#### Scenario: A command after a failed connect
- **WHEN** a connect to a receiver failed and a Remote sends a command during the reconnect wait
- **THEN** the command is not sent, the answer is OK and the log has the reason

### Requirement: A command waits for a connect that starts a new count of tries
A command SHALL wait for a running connect that starts a new count of tries: the first try after
a connect request or a command, a connect again at once, and a try during which a Remote asked
to connect.

#### Scenario: A command right after a wake-up
- **WHEN** the Remote wakes up, asks to connect, and sends a command while this first connect runs
- **THEN** the command waits for the connect and is sent when the connect ends in time

### Requirement: A connect request during a running connect is not delayed
When a Remote asks to connect while a connect runs, for example after a wake-up, the commands
that come after SHALL wait for this connect. If it fails, the driver SHALL start the next
connect at once, without the reconnect wait.

#### Scenario: The Remote wakes during a reconnect try
- **WHEN** a reconnect try runs, the Remote wakes up and asks to connect, and the try fails
- **THEN** the driver starts the next connect at once, and a command from the Remote waits for it

### Requirement: A connect uses the stored receiver values
A connect with a stored address and stored receiver values SHALL use them and send no request
before the start of the receiver. If that start fails, or another receiver answers at the
address, the driver SHALL look the receiver up: first at the stored address, then at the
addresses of its host name, then on the network by its MAC address or serial number.

#### Scenario: The receiver has a new address
- **WHEN** the start at the stored address fails, the receiver has no host name, and the network search finds the receiver by its MAC address at another address
- **THEN** the driver connects at the new address and stores it

### Requirement: A slow start is started again
A try to start the receiver, or to identify it during a lookup, that takes more than 3 times as
long as the fastest of the last 5 starts, and at least 0.2 seconds, SHALL be started again, at
most 4 times in one connect. The network search SHALL have no such limit. There SHALL be no
limit at the first connect after the driver or the device task of the receiver starts, after a
setup with a new address, and when the limit would be over 2 seconds.

#### Scenario: A start stalls after a wake-up
- **WHEN** the fastest of the last starts took 100 ms and a start runs for 300 ms
- **THEN** the driver starts it again

#### Scenario: A slow receiver
- **WHEN** the fastest of the last starts took 800 ms
- **THEN** a start is never cut and started again

### Requirement: Short connect timeouts and fast tries after a wake-up
An HTTP connection to the receiver that does not open in 0.25 seconds SHALL count as failed;
the web interface SHALL have 1 second, and 3 seconds on Windows. A try to identify or start the
receiver that fails with a network error SHALL be tried again every 50 ms, until 3 seconds after
the connect started; a lookup by host name gets 3 seconds of its own.

#### Scenario: The network of the Remote comes up after a wake-up
- **WHEN** the first tries of a connect fail with a network error and the network works 1 second later
- **THEN** a try within the next 50 ms connects

### Requirement: A silent telnet link is checked and counted as lost
When the telnet connection gets no data for 10 seconds, the driver SHALL ask the receiver for
its power state. When it gets no data for 20 seconds, the telnet connection SHALL count as lost
and be opened again, as "A lost telnet link is opened again with a growing wait" says.

#### Scenario: The receiver stops sending
- **WHEN** a telnet connection gets no data for 10 seconds
- **THEN** the driver sends a power query on it

### Requirement: A lost telnet link is covered by HTTP reads
A lost telnet link SHALL not change the connection status that the Remote sees. The driver
SHALL then read the state over HTTP at once and every 10 seconds, until telnet is back.

#### Scenario: Telnet drops, HTTP works
- **WHEN** the telnet link of a connected receiver drops and the web interface still answers
- **THEN** the entities stay available and the driver reads the state over HTTP every 10 seconds

### Requirement: A failed HTTP read shows the entities as unavailable
While telnet is down, and in the connection mode _Use HTTP connection_, the entities SHALL show
unavailable after an HTTP read of the state that failed, and available again after a read that
works.

#### Scenario: One read fails
- **WHEN** telnet is down and an HTTP read of the state fails
- **THEN** the entities show unavailable until a read works

### Requirement: Three failed HTTP reads connect again at once
While telnet is down, and in the connection mode _Use HTTP connection_, the driver SHALL connect
again at once after 3 HTTP reads of the state in a row failed, while the connection is wanted.

#### Scenario: The receiver is gone
- **WHEN** telnet is down and three HTTP reads in a row fail
- **THEN** the entities are unavailable and the driver connects again at once

### Requirement: Telnet that the start could not open is opened again
In telnet mode, when the start of a connection could not open telnet, the connection SHALL stay,
and the driver SHALL try to open telnet until it is open or the connection closes: after a
network error every 50 ms until 3 seconds after the start of the connect, else after a wait of
0.5 seconds that doubles after each failed try, at most 30 seconds. Until telnet is open, the
driver SHALL read the state over HTTP. A Remote can end a wait, as "A Remote that wakes ends the
telnet wait" says.

#### Scenario: Telnet is refused at the start
- **WHEN** the web interface answers at a connect and the telnet port refuses the connection
- **THEN** the receiver is connected, its state is read over HTTP, and telnet is tried again until it opens

### Requirement: Some changes connect again at once
These SHALL close the connection and, while the connection is wanted, connect again at once with
a new count of tries: a setup change of the address, the connection mode or the signal check
time; a setup that clears the stored missing sources; new receiver values that change how the
receiver is read (type, `AppCommand` port or read method) or that clear the stored missing
sources; a stored web interface port that the start cannot connect to; and 3 failed HTTP reads
in a row.

#### Scenario: A setup change
- **WHEN** the user saves a new signal check time for a connected receiver
- **THEN** the driver closes the connection and connects again at once

### Requirement: A connect again at once keeps the entity states
During a connect again at once, the Remote SHALL keep the connection status that it shows. If
the receiver answered on telnet or over HTTP right before, the entities SHALL keep their states
during this connect. If this connect fails, they SHALL become unavailable.

#### Scenario: A setup change of a receiver that answers
- **WHEN** the user saves a new signal check time for a connected receiver that answers
- **THEN** the entities keep their states during the new connect and are not shown as unavailable

### Requirement: The Remote sees the connection status of each receiver
The entities of a receiver SHALL be shown as unavailable when a connect fails while the
connection is wanted, when a connect with the stored values finds another receiver at the
stored address, and while the receiver answers neither on telnet nor over HTTP. A disconnect
that was asked for, for example at standby of the Remote, SHALL keep the entity states. A
connect in progress SHALL keep the status that the Remote shows.

#### Scenario: Standby keeps the states
- **WHEN** the Remote enters standby and the driver disconnects the receiver
- **THEN** the entities keep their states and are not shown as unavailable

#### Scenario: A failed connect
- **WHEN** a Remote uses the receiver and the connect fails
- **THEN** the entities of the receiver are shown as unavailable

### Requirement: A disconnect waits for a running command
A disconnect request of a connected receiver SHALL wait up to 2 seconds for the single commands
that came before it and are being sent or wait to be sent, before the connection is closed. Remote
runs with more than one step and the repeat of a held button SHALL end at once. A connect request
or a command that comes during this wait SHALL keep the connection.

#### Scenario: Power off before standby
- **WHEN** the Remote sends power off and enters standby right after it
- **THEN** the power off command is sent before the connection closes

### Requirement: The web interface port is found and stored
With no stored port, the first read of the web interface SHALL try port 11080 (HTTP) and port
10443 (HTTPS) at the same time and store the port that answers. The driver SHALL accept any
HTTPS certificate. When a start cannot connect to the web interface on the stored port (a
timeout does not count), the driver SHALL remove the port and, while the connection is wanted,
connect again at once.

#### Scenario: A receiver with HTTPS
- **WHEN** a receiver without a stored port answers only on port 10443
- **THEN** the driver stores 10443 and uses it on the next connects

#### Scenario: The stored port is refused
- **WHEN** the receiver refuses a connection on the stored port during a start
- **THEN** the driver removes the stored port and connects again

### Requirement: Telnet and HEOS close gracefully
When the driver drops a connection to a receiver while it runs, it SHALL close telnet and HEOS
gracefully in the background, waiting up to 1 second for each. At driver exit, open connections
SHALL not be closed gracefully.

#### Scenario: Standby of the Remote
- **WHEN** the driver disconnects a receiver because the Remote entered standby
- **THEN** telnet and HEOS are closed gracefully in the background

### Requirement: A lost telnet link is opened again with a growing wait
In telnet mode, the receiver library SHALL open a lost telnet connection again, as its
requirement "A lost connection is opened again with growing waits" says (telnet-connection
capability of `denon-marantz`). The driver SHALL set the time that a connection must last to
count as stable to 10 seconds, the keep-alive time: a shorter connection has not shown that the
link works. For such a connection the library requirement "A short connection keeps the wait
growing" applies.

#### Scenario: The receiver resets each connection
- **WHEN** after a network restart the receiver accepts each telnet connection and resets it at once, and no Remote wakes
- **THEN** the waits before the tries grow, as the library requirement "A short connection keeps the wait growing" says

#### Scenario: A connection that works
- **WHEN** a connection that the library opened again after a loss lasts more than 10 seconds and is then lost, and no Remote wakes
- **THEN** the wait before the next try starts again at the shortest wait of the library

### Requirement: A Remote that wakes ends the telnet wait
When a Remote wakes for a connected receiver in telnet mode while the driver does not count its
telnet link as open, the driver SHALL ask to end the telnet wait. During the tries of "Telnet that
the start could not open is opened again", the next try SHALL come at once or 0.5 seconds after the
last try, whichever is later, unless it comes sooner without the wake. Else the library requirements
"telnet_connect ends a wait to connect again" and "A call during a try counts for the next wait"
apply.

#### Scenario: A second Remote kept the receiver connected
- **GIVEN** the driver stayed connected to a receiver, its telnet link counts as lost, no telnet try runs, the last try was 6 seconds ago, and the next try would come 10 seconds from now
- **WHEN** a Remote wakes and uses the receiver
- **THEN** telnet is tried again at once

#### Scenario: A link that died during standby
- **WHEN** the telnet link died while the Remote was in standby, the driver does not count it as lost yet, and the Remote wakes
- **THEN** the wake starts no telnet try

#### Scenario: HTTP mode
- **WHEN** a Remote wakes and uses a connected receiver in the connection mode _Use HTTP connection_
- **THEN** the driver does not open telnet

### Requirement: A standby that ended before the driver saw it keeps the connection
When the driver finds a standby of the last Remote that uses the receiver together with its end,
it SHALL NOT close the connection to the receiver and SHALL NOT stop a running connect. It SHALL
handle the end of the standby as a Remote that starts to use the receiver. A later standby SHALL
disconnect the receiver. A standby from before the driver connected the receiver for a Remote
SHALL NOT disconnect it.

#### Scenario: The driver was suspended with the Remote
- **WHEN** the driver connected the receiver for a Remote and then finds `enter_standby` and `exit_standby` of that Remote at once
- **THEN** the connection to the receiver stays open

#### Scenario: A later standby
- **WHEN** the driver found a standby together with its end, and the Remote then enters standby
- **THEN** the driver disconnects the receiver

#### Scenario: A standby before the connect
- **WHEN** the Remote went to standby before the driver connected the receiver for it, and the Remote then leaves standby
- **THEN** the driver connects the receiver and does not disconnect it
