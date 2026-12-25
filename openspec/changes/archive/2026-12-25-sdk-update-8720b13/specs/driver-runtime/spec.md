## RENAMED Requirements

- FROM: `### Requirement: A bad listen or setup variable stops the start`
- TO: `### Requirement: A bad listen variable stops the start`
- FROM: `### Requirement: The driver does not check who connects`
- TO: `### Requirement: Without a token, the driver does not check who connects`

## MODIFIED Requirements

### Requirement: A bad listen variable stops the start
The driver SHALL NOT start when `UC_INTEGRATION_INTERFACE` is not an IP address or
`UC_INTEGRATION_HTTP_PORT` is not a port number. It SHALL log an error that names the variable.

#### Scenario: A bad port
- **WHEN** the driver starts with `UC_INTEGRATION_HTTP_PORT=abc`
- **THEN** it logs an error and the process ends without listening

### Requirement: Without a token, the driver does not check who connects
When `UC_INTEGRATION_WEBSOCKET_TOKEN` is not set or empty, the driver SHALL accept a WebSocket
client that reaches its port without a check of who it is. Each such client can send commands,
run the setup and read the backup.

#### Scenario: A client on the network
- **WHEN** the driver runs without `UC_INTEGRATION_WEBSOCKET_TOKEN` and a WebSocket client on the network connects to the port of the driver
- **THEN** it can send entity commands and open the setup like a Remote

## ADDED Requirements

### Requirement: A bad setup timeout does not stop the start
When `UC_SETUP_TIMEOUT` is not a whole number of seconds, the driver SHALL start, SHALL log an
error that names the variable and the value, and SHALL treat the variable as not set.

#### Scenario: A value with a unit
- **WHEN** the driver starts with `UC_SETUP_TIMEOUT=5m`
- **THEN** the driver runs, the log has an error with `UC_SETUP_TIMEOUT` and `5m`, and a setup has no time limit

### Requirement: A token from the environment is required from each client
When `UC_INTEGRATION_WEBSOCKET_TOKEN` is set and not empty, the driver SHALL let a WebSocket
client use it only after the client has sent this token, in the `auth-token` header of the
connection request or in an `auth` message. The driver SHALL answer a wrong token with code 401
and close the connection. The token SHALL NOT appear in the log. The mDNS announcement SHALL say
that a token is needed.

#### Scenario: The right token
- **WHEN** the driver runs with `UC_INTEGRATION_WEBSOCKET_TOKEN=s3cret` and a client sends `auth` with the token `s3cret`
- **THEN** the client can send entity commands and open the setup

#### Scenario: A wrong token
- **WHEN** the driver runs with `UC_INTEGRATION_WEBSOCKET_TOKEN=s3cret` and a client sends `auth` with another token
- **THEN** the answer has code 401 and the driver closes the connection

#### Scenario: A request before the token
- **WHEN** the driver runs with `UC_INTEGRATION_WEBSOCKET_TOKEN=s3cret` and a client sends an entity command before the token
- **THEN** the answer has code 401 and nothing is sent to the receiver
