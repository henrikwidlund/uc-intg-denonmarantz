## ADDED Requirements

### Requirement: The debug text of a command error is short and on one line
The debug text (`{:?}`) of a command error of the driver SHALL be the name of its kind, followed
by its text in parentheses when it has one. The text SHALL be cut and escaped like an error text
from the Remote, so a log line or a test message that holds it stays on one line.

#### Scenario: A long error text with a line break
- **WHEN** a command error with a text of 400 characters and a line break is written with `{:?}`
- **THEN** the result is one line: the name of the kind, then in parentheses the start of the text with the line break escaped and `...` at the end

#### Scenario: A kind without a text
- **WHEN** the error for a receiver that is not connected is written with `{:?}`
- **THEN** the result is `NotConnected`
