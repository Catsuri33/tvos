# 0064: The box's name, and its hostname from it

**Problem.** Other devices see the box by its name: the router's list of
clients, Spotify Connect's speakers, Jellyfin's devices, a Tailscale
tailnet (issue #183). Every box was `matte`, set by init from
`services.toml`, and every sandboxed app saw `app`.

## Decision

- **One name, the viewer's.** `device_name` in settings.toml, "Television"
  when unset (`DEFAULT_DEVICE_NAME`; choosing it again removes the key).
  A name is 1 to 40 characters, spaces collapsed, no control characters
  (`clean_device_name`). It is what people read: "Living room TV".
- **The hostname is made from it** (`hostname_of`): one DNS label, lower
  case letters, digits and hyphens, accents dropped ("Télé du salon":
  `tele-du-salon`), `matte` if nothing is left. Nobody types a hostname.
- **netd sets it.** init still sets `services.toml`'s `matte` at boot;
  netd sets the name's before it configures a link, so the first DHCP
  request already carries it, and again whenever Settings changes it.
  A lease renewed after a change gives the router the new one. Tailscale
  takes the hostname when it starts.
- **Apps are told.** A sandboxed app's container has the hostname
  (decision 0037), and `MATTE_DEVICE_NAME` holds the name itself, for an
  app that shows it (a cast receiver, a media server client). Both are
  read when the app starts.
- **Asked once, changed in Settings.** System > Name lists a few names
  ("Television", "Living room TV", "Bedroom TV"...) and *Another name*,
  which opens the keyboard on the name in use. Setup asks it as its own
  step, before Network (decision 0045). `SETUP_VERSION` stays 1: boxes
  already set up keep "Television" until the viewer changes it.
