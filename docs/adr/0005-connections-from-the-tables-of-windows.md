# 0005: Read network connections from the tables of Windows

Status: accepted, 2026-12-28

## Context

`forgescope connections` lists the network connections of a program, and
`forgescope monitor --connections` reports the ones that open or close. The options are:

- **Event Tracing for Windows**, as [decision 0004](0004-monitor-by-asking.md) expected. It
  would report every connection and the number of bytes, but following other processes usually
  requires administrator rights.
- **Capture packets.** This sees the contents, which ForgeScope does not want, and needs
  administrator rights or a driver.
- **Ask for the tables of TCP and UDP sockets.** Windows keeps them with the pid of each owner,
  and every user can read them. `netstat -ano` shows them too.

## Decision

The tables, with `GetExtendedTcpTable` and `GetExtendedUdpTable`. Files have a decision
of their own, [0006](0006-open-files-from-handles.md).

- `monitor` only looks at the network if asked. Otherwise the connections of a browser could
  bury the other events.
- Connections that are being opened or closed are listed by `connections`, but `monitor` only
  reports them once they are there or gone.
- Addresses are not translated to names. This would ask a DNS server, and ForgeScope does not
  use the network. [Decision 0008](0008-owners-of-addresses-from-a-list.md) adds their owners.
- No process is opened for `connections`, so it also works for those that cannot be.

For Chrome, Discord and `svchost`, the result was the same as that of `netstat -ano`, with 76
sockets altogether.

## Consequences

- As with everything in `monitor`, a connection that opens and closes between two lines is
  missed. This is likely for short requests.
- For UDP, Windows does not tell who the other side is. This includes HTTP/3, which browsers
  use for many websites.
- An attempt to connect that never succeeds is not reported by `monitor`.
- The amount of data is unknown.
- A program can let another process do its work, such as a service of Windows. Then the
  connection belongs to that one. With a VPN or a proxy, the other side is often that.
