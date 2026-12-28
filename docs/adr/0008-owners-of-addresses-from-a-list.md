# 0008: Name the owners of addresses from a list

Status: accepted, 2026-12-28

## Context

A list of connections such as `128.116.97.3:443` says little to most people. They want to know who
a program talks to. The options are:

- **Ask a DNS server for the name of each address.** ForgeScope would use the network and tell
  that server what is being looked at. It also helps little: in a test, the addresses of Roblox
  had no name, and others only had technical ones of CloudFront and Akamai.
- **Read the DNS cache of Windows.** It has the names that programs asked for, such as
  `roblox.com`. On Windows 11 build 26300 it is empty for users without administrator rights.
  With them, 7 of 10 connections of Roblox had a name, but none of Chrome, Discord or Spotify.
  Names also leave the cache after a while.
- **A list of who owns which address**, as part of ForgeScope. It works for every program and
  without special rights, but knows companies and not servers.

## Decision

The list. `tools/update-owners.ps1` writes it to `crates/forgescope-monitor/src/owners.txt`,
from what the networks of well-known companies announce according to RIPE NCC.

- The script checks that each network still belongs to the expected company, and stops if not.
- If ranges are inside each other, the smallest one counts.
- Addresses of this computer and of the local network are named as well.
- Other addresses are shown without an owner, rather than with a guess.

## Consequences

- ForgeScope still does not use the network. Only the script does, when a developer runs it.
- The list gets old. Companies rarely move many addresses, but a few will be wrong or missing.
- The owner of an address is often not the company behind the service. Many of them rent servers
  from Amazon or Google, or are behind Cloudflare or Akamai.
- An owner says nothing about whether a connection is harmless.
- The list adds about 270 KB to each program.
- The DNS cache could add names for administrators later.
