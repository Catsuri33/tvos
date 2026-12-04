# 0023: The viewer arranges Home's apps

**Decision.** Holding OK on an app tile for half a second opens its
options. On Home: Move (Left and Right move it along the row, OK places
it, Back leaves it where it was) and Remove from Home (it stays in All
apps). In All apps: Remove from Home, or Add to Home (at the end of the
row). A shorter press opens the app, as before.

**Why holding OK.** It is what TV remotes already do (Google TV, Apple TV),
every remote, keyboard and controller has OK, and nothing else on Home or
in All apps needs a long press. Menu keeps meaning Quick settings
everywhere.

**How a hold is told from a press.** On an app tile only, the shell waits
for OK's release: released within 0.5 s, the app opens; still held then,
the options open and the release does nothing. Everywhere else OK acts
when pressed, as before, so nothing else gets slower. The evdev reader
reports OK's release (and no other key's); the desktop window reports
Enter's. HDMI-CEC remotes report presses only (cecd forwards actions): with
them OK opens the app at once and the options aren't reachable; a CEC
release can be added to cecd when a box needs it.

**What is kept.** In settings.toml: `home_order`, the row as the viewer
last arranged it, and `home_hidden`, the apps taken off Home. Home is the
apps in `home_order`, then every other app in apps.toml's order, less
`home_hidden`. So an app installed later shows at the end of the row, and
an app removed from the box drops out of the lists by itself. All apps
always lists every app, in apps.toml's order.

**Rows and featured titles follow Home.** What an app publishes for Home
(decision 0022) is shown in the order of Home's row; an app taken off
Home shows none of it, until it is put back.
