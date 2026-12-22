# receiver-discovery Specification

## Purpose

Defines how the driver finds Denon and Marantz receivers, how it identifies a receiver and checks
that an address belongs to it, and how it finds a configured receiver again at a new address.

## Requirements

### Requirement: The search finds receivers on the same network
The setup search SHALL find receivers on the same network as the driver with SSDP and mDNS, and
list each found receiver once with its name, model and address. A receiver on another network
SHALL be added by entering its address in the advanced setup.

#### Scenario: Two receivers on the network
- **WHEN** two receivers on the network of the driver answer the search
- **THEN** the choice page lists both, each as name, model and address

### Requirement: A receiver must send its description
The setup SHALL read the device description of a receiver before it adds it. When the receiver
does not send it, or its answers do not prove the receiver type, the receiver SHALL not be added:
a receiver chosen from the search SHALL end the setup with the error "The receiver did not answer
as a Denon or Marantz receiver. Try again.", and an entered address SHALL show the address page
again with "No receiver was found.". The log SHALL give the reason.

#### Scenario: A chosen receiver without a description
- **WHEN** the user chooses a found receiver that sends no device description
- **THEN** the setup ends with an error that says the receiver did not answer as a Denon or Marantz receiver, nothing is stored, and the log says that the receiver did not send its description

#### Scenario: An entered address without a description
- **WHEN** the user enters the address of a receiver that sends no device description
- **THEN** the address page is shown again with the error "No receiver was found."

### Requirement: The device key is the MAC address
The key of a receiver in its entity ids SHALL be its MAC address, as 12 uppercase hexadecimal
digits. A receiver that gives no MAC address but a serial number, as receivers from about 2011 and
older do, SHALL use the serial number. A newer receiver without a MAC address SHALL not be added.
A receiver from the Python integration SHALL keep the serial number.

#### Scenario: A newer receiver
- **WHEN** a receiver that gives the MAC address `00:05:CD:12:34:56` is added
- **THEN** its media player entity id is `media_player.0005CD123456`

#### Scenario: A receiver of the Python integration
- **WHEN** the driver loads a `config.json` of the Python integration without `id_kind`
- **THEN** the receiver keeps its serial number as its key and its entity ids stay the same

### Requirement: A found receiver is matched to a configured one by its ids
The setup SHALL treat a found receiver as a configured one when its ids match the ids of the
configured receiver: by the MAC address when both have one, else by the serial number. A receiver
with the same serial number but another MAC address SHALL not match. A paired receiver that is
configured already SHALL keep its key and the values that the driver learned from it.

#### Scenario: A receiver with another key kind
- **WHEN** a receiver configured with its serial number as key is found again by the search
  while the user adds a receiver
- **THEN** the setup does not offer it as a new receiver; when no other receiver is found, the
  page says that it is configured already

#### Scenario: The address of a configured receiver while adding
- **WHEN** the user adds a receiver and enters the address of a receiver that is configured already as "Living room"
- **THEN** the address page is shown again with the error "This receiver is configured already as Living room."

### Requirement: A host name is stored with its IP address
When a receiver is added by a host name, the setup SHALL try the IP addresses of the name, IPv4
addresses first, and store the name and the IP address where the receiver answered. The driver
SHALL connect to that IP address. If the name cannot be resolved, the setup SHALL ask the receiver
by the name and store the name as the address.

#### Scenario: A name with two addresses
- **WHEN** the user enters a host name with two IP addresses and the receiver answers at the second
- **THEN** the setup stores the name and the second IP address

#### Scenario: A name that cannot be resolved
- **WHEN** the user enters a host name that cannot be resolved within 3 seconds, and the receiver answers when it is asked by the name
- **THEN** the setup stores the name as the address and as the host name

### Requirement: Host name waits
For an entered host name, the setup SHALL wait at most 3 seconds to resolve the name, and at most
10 seconds in all for the resolve and the reads of all its IP addresses.

#### Scenario: A new receiver at a name that does not answer
- **WHEN** the user adds a receiver by a host name and no address answers within 10 seconds
- **THEN** nothing is stored and the address page is shown again with the error "No receiver was found."

### Requirement: A changed host name of a configured receiver is always saved
When the user enters a new host name on the configure page, the setup SHALL store the first IP
address where the receiver answers. If none answers in time, it SHALL store the first IP address
where no other receiver answers; if other receivers answer at all its IP addresses or the name
cannot be resolved, it SHALL store the name as the address.

#### Scenario: The receiver is off
- **WHEN** the user enters a host name for a configured receiver that is off
- **THEN** the setup saves the name and its first IP address

### Requirement: IPv6 addresses are stored without brackets
An IPv6 address that the user enters with or without brackets SHALL be stored without them.

#### Scenario: An address in brackets
- **WHEN** the user enters `[2001:db8::10]`
- **THEN** `config.json` has the address `2001:db8::10`

### Requirement: A receiver at a new address is looked up
When the driver connects without a stored address or receiver values, after another receiver
answered at the stored address, or after the start with the stored values failed, the driver SHALL
look the receiver up: first the stored address if there is one, then the other IP addresses of the
stored host name, then a network search for its MAC address or serial number. It SHALL use and
store the address where it finds the receiver.

#### Scenario: The router gave the receiver a new address
- **WHEN** the stored address does not answer, no host name is stored, and the search finds the receiver by its MAC address at a new address
- **THEN** the driver connects at the new address and stores it

### Requirement: Another receiver at the address is never used
The driver SHALL not use a receiver whose MAC address or serial number shows that it is not the
configured receiver, at the stored address or at any address of a lookup.

#### Scenario: Another receiver at the stored address
- **WHEN** another receiver answers at the stored address
- **THEN** the driver logs that another receiver answers there and goes on with the host name and the search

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
