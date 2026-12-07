# 0032: VPN with WireGuard

## Decision

- **The system has the VPN, not an app.** A tunnel needs the kernel, routes
  and DNS, and must work while no app runs: it belongs to netd, which owns
  addressing already (decision 0009). Every app uses it without knowing.
- **WireGuard only**, the kernel's (`CONFIG_WIREGUARD`, in the common
  fragment). netd makes the interface (`wg0`), gives it its keys and peers
  and adds its routes over netlink (`src/bin/netd/src/wg.rs`): the box has
  no `wg`, `wg-quick` or `ip`.
- **Configurations** are `wg-quick`'s files, read by `tvos-wireguard`
  (`src/lib/wireguard`), which netd and Settings share. netd saves each in
  `/data/wireguard`, private to root, under an id of its own. Keys go in
  with `VpnImport` and never come out: the status has the server's public
  key only, and errors never quote a key.
- **What the box doesn't do is left out and said** before the VPN is
  added: IPv6 (the kernel has none), and commands (`PostUp`...), which are
  **never run**: a file from a USB drive must not be able to run anything.
  A file that couldn't work at all is refused with why.
- **One at a time**, named by the `vpn_active` setting.
- **At startup**, the one with *Connect at startup* on (`vpn_at_startup`), or
  none, whatever was in use when the box stopped. At most one has it, since
  one is used at a time. *Add and connect* turns it on for the new VPN if no
  other has it. netd applies it once per boot (a mark in `/run`): restarted
  alone, it goes on with the VPN in use.
- **A page of its own**: most viewers never need a VPN, so Network & internet
  has one row for it, with its state, that opens the list.
- **OpenVPN and Tailscale** have their place in *Add a VPN*, marked "Not
  supported yet": OK does nothing there.
- **Over the preferred link** (Ethernet, then Wi-Fi). When that link or its
  lease changes, the tunnel is made again over the new one. A route of its
  own keeps the server outside the tunnel.
- **Routes** are the file's `AllowedIPs`, with metric 50: before Ethernet's
  and Wi-Fi's default routes (100, 600), after the connected networks (0).
  So the local network is always reached directly, also with `0.0.0.0/0`,
  and also if the network behind the VPN has the same addresses.
- **Only while the server answers.** Routes and DNS servers are added after
  the first handshake and removed when the server is gone: a VPN that is
  down never cuts the box off. netd then tries again every 30 s, with the
  server's name resolved again, since a home's address changes.
- **Connected means a handshake**, not an interface that is up. The kernel
  reports none by an event, so netd looks when one is due: often during the
  first 20 s, then once the last one would be too old (200 s; a live tunnel
  has one every 2 to 3 minutes). `PersistentKeepalive` is 25 s when the file
  has none: it starts the handshake and keeps the router's NAT open.
- **Seen from Home**: a padlock by the network's icon in the top bar, and
  "· VPN" on Quick settings' network tile, while it is connected. No padlock:
  nothing goes through a VPN, whether it is off or its server is gone.
- **Statistics** (on a connected VPN's page): data received and sent since
  the tunnel was made, the speed now, how long it has been connected, the
  server's address and its last handshake. The kernel counts and tells
  nobody, so Settings asks netd (`VpnStats`) every 2 s, only while that page
  is open. Nothing is kept once the tunnel closes.
- **Adding one** (Settings > Network & internet > VPN > Add a VPN): from a `.conf` file
  on a USB drive (at its top or in `wireguard/`), or typed, field by field;
  a wrong one is kept and corrected. MTU, keepalive and listen port are
  under *Advanced*, "Auto" unless a number is typed. Both end on a page that says what goes
  through the VPN, the server and what isn't used, before anything is saved.
- **Changing one**: every field of a saved VPN but its keys is shown and
  can be changed. Keys never leave netd, so they stay "Unchanged" unless a
  new one is typed. Settings sends only what differs (`VpnEdit`); netd
  changes those lines and keeps the rest of the file (further peers, comments). A
  change that couldn't work is refused and the file left as it was. The
  tunnel in use is made again, unless only the name changed.

## Testing

`tools/vpn-test.sh` runs netd's tunnel against a real server in network
namespaces, without root: data through it, `0.0.0.0/0`, the local network
kept, DNS, a VPN changed while in use, the link lost, a server that doesn't answer. The smoke test adds
the VPN on the test stick through the UI and renames it, against a server in the VM
(`services.d/vpn-testbed.toml`), and checks the handshake, that no log has
the key and that the next boot connects by itself. Both ends are in one
network stack there, so it can't check data.

## Not done

- **A kill switch**: without the tunnel, traffic goes out directly.
- **OpenVPN, Tailscale**: each is a daemon more, with its own accounts and
  files (an `.ovpn` can ask to run scripts, which must stay impossible).
- **IPv6**, several VPNs at once, choosing which apps use it.
- **The clock.** A server refuses a handshake dated before the last one it
  saw. The box has no NTP client: if its hardware clock goes back, the
  server doesn't answer until the clock has caught up.
- **Keeping the keys from installed apps**, which aren't sandboxed and run
  as the shell's user (decision 0022).
