# 0051: DNS servers: the network's, IPv6's too, or typed

**Problem.** netd took its DNS servers from one place: option 6 of the
DHCPv4 lease. Home networks often announce a single local filter (Pi-hole,
AdGuard Home) there. When it breaks (seen: its upstream refusing queries
from France, every answer SERVFAIL), every name on the box fails, App
Store installs included, with nothing to say it is DNS and no way around
it. A desktop on the same network kept working, because it also had the
router's IPv6 resolver.

## Decision

- **The kernel has IPv6** (`CONFIG_IPV6`, in the common fragment). It
  gives the links their addresses and routes from the routers'
  advertisements (SLAAC) by itself; netd configures nothing of IPv6,
  only turns it off while a VPN that should carry it is in use (decision
  0032).
- **netd reads the DNS servers routers announce** (RFC 8106 RDNSS, in
  router advertisements: `src/bin/netd/src/ra.rs`). A raw ICMPv6 socket
  receives advertisements only (filtered on type 134), from a link-local
  address with hop limit 255, on a managed link. Each server lasts the
  lifetime the router gives (0: no longer; infinite: while the link is
  up), is renewed by the next advertisement, and goes when the link loses
  its carrier or goes away. When a link comes up, netd asks for an
  advertisement (a router solicitation, three times, 4 s apart) instead of
  waiting minutes for the next one, which also covers netd restarting
  while the links are up.
- **A link's servers** are its DHCPv4 server's, then its router's IPv6
  ones. glibc reads three `nameserver` lines (MAXNS): with both kinds, at
  most two DHCPv4 ones are written, so the router's always has a place. A
  link-local server is written with its link (`fe80::1%eth0`).
- **Typed in Settings**, per link: Network > (the link) > DNS opens the
  keyboard for one or two IPv4 or IPv6 addresses; empty is Automatic. They
  are saved in `settings.toml` (`dns_servers`, by interface name) and
  replace the network's for that link (they aren't added to them), so a
  broken or filtering local resolver can be bypassed, on an IPv4-only
  network too. They apply while that link is the one used.
- **Which are written** to `/run/dns/resolv.conf`, first match:
  1. a connected VPN's (decision 0032), so its DNS can't leak;
  2. nothing while its kill switch blocks the internet;
  3. the preferred link's (Ethernet, then Wi-Fi): typed, else DHCPv4's
     then IPv6's.
- **`options timeout:2 attempts:2`** follows them: a server that doesn't
  answer costs 2 s before the next is asked, not glibc's 5. No `rotate`:
  the order is the priority above, and rotating would send lookups to the
  fallback first. A server answering SERVFAIL already makes glibc ask the
  next.
- **Status**: each interface reports `ipv6_dns` (announced) and
  `manual_dns` (typed, as applied), so Settings shows the servers in use.
- Sandboxed apps with `network` read the same file (decision 0037).

## Not done

- **DHCPv6** (option 23, when an advertisement's O flag asks for it):
  RDNSS covers home routers. Added if a network turns up that needs it.
- **IPv6 through the VPN.** Its tunnel and kill switch are IPv4: while a
  VPN that should carry IPv6 is in use, the links have no IPv6, and their
  routers' DNS servers are forgotten until it is off (decision 0032).
- **Typed servers per Wi-Fi network**: they belong to the link, not to
  the network joined.

## Tests

`src/bin/netd/src/dns.rs`: the order (VPN, typed, DHCPv4 then IPv6), the
place kept for the router's, lifetimes running out and renewed, the
file's text. `ra.rs`: advertisements read, malformed ones ignored.
`matte-settings`: the addresses Settings accepts.
