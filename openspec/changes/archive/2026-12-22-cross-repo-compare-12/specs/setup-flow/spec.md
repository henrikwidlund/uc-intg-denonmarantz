## ADDED Requirements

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

## MODIFIED Requirements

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
