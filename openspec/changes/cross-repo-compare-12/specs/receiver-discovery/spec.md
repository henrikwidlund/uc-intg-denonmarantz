## ADDED Requirements

### Requirement: Link-local IPv6 addresses of a host name are not used
The setup and the driver SHALL leave out the link-local IPv6 addresses (`fe80::/10`) of a host
name: they are not tried and not stored, because such an address needs a scope id and the
configuration has none. A host name with only such addresses SHALL be handled like a name that
cannot be resolved.

#### Scenario: A name with a link-local address and an IPv4 address
- **WHEN** the user enters a host name that resolves to `fe80::1` and `192.0.2.1`
- **THEN** the setup tries only `192.0.2.1`

#### Scenario: A name with only a link-local address
- **WHEN** the user adds a receiver by a host name that resolves only to `fe80::1`, and the receiver answers when it is asked by the name
- **THEN** the setup stores the name as the address and as the host name, and `fe80::1` is not stored
