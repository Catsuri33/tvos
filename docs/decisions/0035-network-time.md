# 0035: The time, from the network, and the time zone

**Decision.** netd sets the clock from the network (SNTP, `sntp.rs`). A box
whose hardware clock is wrong (a dead battery) couldn't use HTTPS: every
certificate looked expired or not valid yet (decision 0024). A WireGuard
server also refuses a box whose clock went back (decision 0032).

**When.** As soon as a link has an address, then every 12 hours. After a
failure, 5 s later, then twice as long each time, up to 15 minutes; a
network or VPN that changes starts that over.

**Who is asked**, in order, until one answers:

1. the time servers the router gives (DHCP option 42);
2. `policy/time.toml`: Cloudflare's, then PTB's (Germany's time). Not
   pool.ntp.org, which asks products to have a zone of their own there. Not
   Google's, which spreads leap seconds over the day.

*Settings > System > Advanced > Time server* replaces all of them: that
server is asked alone, and Settings says when it doesn't answer. Someone who
chooses one wants to know whom the box talks to. Empty is Auto.

**What is believed.** The answer must come from the server asked and carry
the random number sent to it, from a server that knows the time, within a
second. A date before December 2026 is refused. A server that asks to be
left alone is, for a day.

**Setting it.** Less than half a second off, the clock is slowed or hurried
until it is right; more, it is set at once. Playback has its own clock and
doesn't notice. netd then writes the hardware clock (`/dev/rtc0`), so the next
start is right from the beginning. The kernel can do that by itself
(`RTC_SYSTOHC`), but only at the right moment of a second: in one smoke test
it hadn't a minute later.

**The VPN.** Requests go where everything else goes: through the tunnel while
it works, and nowhere past the kill switch. So a box with the kill switch on
and a clock that went back can neither connect nor get the time from the
internet. A server on the local network still answers: the router's, or one
chosen by its address in Advanced. Otherwise, the kill switch has to be
turned off for a moment.

**Time zone.** *Settings > System > Time zone*, by region, then city (each
with its country). UTC until one is chosen: the network doesn't say where the
box is, and asking a website where its address is would tell it about the
box. The image has the IANA zones (Buildroot's tzdata), so summer time changes
by itself; new rules come with a new image. The system's clock and the
hardware's stay in UTC.

/etc/localtime points to /run/localtime, as resolv.conf does: the shell links
that to the chosen zone, when it starts and when the setting changes. The
shell follows at once, and an app from its next start. Only a box has that
link: on a PC, the shell keeps the PC's own zone.

**Testing.** Unit tests ask servers on the PC itself, and never set its
clock. The smoke test's box starts in 2001 (`RTC=` in `run-qemu.sh`) with a
server on the host, first in the QEMU board's `time.toml`.
`tools/vpn-test.sh` asks for the time all along its kill switch test.

## Not done

- **Authenticated time (NTS).** It needs TLS, which needs the time. Someone
  who controls the network can give a wrong date, though not one before
  December 2026.
