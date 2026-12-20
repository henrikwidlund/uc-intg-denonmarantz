## MODIFIED Requirements

### Requirement: A silent telnet link is checked and counted as lost
When the telnet connection gets no data for 10 seconds, the driver SHALL ask the receiver for
its power state. When it gets no data for 20 seconds, the telnet connection SHALL count as lost
and be opened again, as "A lost telnet link is opened again with a growing wait" says.

#### Scenario: The receiver stops sending
- **WHEN** a telnet connection gets no data for 10 seconds
- **THEN** the driver sends a power query on it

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

## ADDED Requirements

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
