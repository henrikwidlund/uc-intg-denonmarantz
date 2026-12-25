## MODIFIED Requirements

### Requirement: A pair that shows nothing new is not sent
The driver SHALL not send a pair equal to the sent pair. When the state and length are the known
ones, it SHALL also not send: while playing with a length, a pair with the same start (time minus
position) as the sent pair; while not playing, or playing without a length, the sent position with
any time; while playing without a length, also a pair with the same start. This does not hold for
the next pair after a wake-up or a new connection.

#### Scenario: HEOS plays on
- **WHEN** HEOS plays a song with a length and the next send has a pair with the same start
- **THEN** the pair is not sent

#### Scenario: Nothing plays
- **WHEN** nothing plays and a change of the media player has the position 0 again
- **THEN** the position is not sent again
