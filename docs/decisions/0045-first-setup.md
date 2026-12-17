# 0045: First setup, a few steps of Settings before Home

**Decision.** A box never set up shows setup before Home: the Settings app,
opened on `settings:setup`, a step at a time. The steps are the questions
nothing can answer for the viewer; every other setting keeps the default it
already has, with its reasons (decisions 0004, 0013, 0025 and others).

| Step | Shown | What it holds |
|---|---|---|
| Welcome | always | **Start**, and **Pair a Bluetooth remote**, optional |
| Keyboard | with a keyboard connected | Keyboard layout, before Network: a Wi-Fi password is typed with it |
| Name | always | System > Name's names, "Television" in use, and **Another name** to type one (decision 0064). Before Network: DHCP gives the router this name |
| Network | always | Wi-Fi as Settings shows it, without VPN or Ethernet: Continue says **Connected using Ethernet** (or Wi-Fi). **Skip for now** when not connected: files and discs play without a network |
| Time zone | always | System > Time zone's regions, focus on the first one |
| Display | always | Resolution, Refresh rate (confirm or go back, as in Settings), Wake switches TV input |
| Sound | always | Audio output |
| Updates | always | Automatic updates, on (decision 0054) |
| Done | always | **Go to Home** |

**Settings' own rows.** Each step's rows are taken from the Settings page
it is about (`rows/setup.rs` keeps the rows it wants by what OK does on
them), so a setting still lives in one place (decision 0019) and setup opens
the same sub-pages and Choice screens. Continue is the first row of each
step; a value chosen that answers the step (a time zone, a name, a
keyboard layout, where sound goes) goes on to the next step as Continue
would, while switches and Display's modes stay on the step; Back goes to the step before once the pages opened from a step are
closed. Nothing is saved by setup itself except that it is done: each
choice is saved when it is made, as in Settings.

**One question per screen.** Setup has its own screen (`ui/setup.slint`),
not the categories: on the left the step's icon, its question in large
type, what it is for (the Continue row's description, moved there) and
the progress as dots; on the right the choices, focus always in them, a
short list centred, a long one scrolling. The ground has a soft light from
the upper left. Pages opened from a step (Pair a new device, a region's
cities, a Wi-Fi network) keep the left side with their own title.

**On Ethernet, Wi-Fi off.** The first time setup sees Ethernet connected
(on Welcome, Keyboard or Network) while Wi-Fi isn't joined, it saves Wi-Fi off: the
cable does the work, and a radio scanning for nothing is noise for the
neighbours and for Bluetooth. Network says so, the switch is right under
Continue, and once the viewer has used it setup never touches it again.
Later, it is the viewer's switch as in Settings: unplugging the cable
doesn't turn Wi-Fi back on.

**The remote is optional.** A keyboard, a USB remote, a game controller or
the TV's remote (CEC) all work before setup starts; Bluetooth pairing is a
row of the first step, not a step of its own and not a scan started without
asking, which would pair whatever is in range.

**When it shows.** `setup_version` in settings.toml: below
`SETUP_VERSION` (1), the shell opens setup when the splash ends, and Home,
Menu and a held Home do nothing until Settings saves it. A step added later
for boxes already set up raises `SETUP_VERSION`. A box with no settings file
has 0; a file written before the key existed is a box in use and reads as 1,
so an update doesn't show setup to someone using the box. The shell starts
setup again if Settings stops without saving it, three times, then gives way
to Home with a toast: a broken Settings must not lock the viewer out. A
power cut keeps every choice made; setup starts again at Welcome.

**Left out.** Language (every label is in English: a step comes with
translations), accounts and usage reports (there are none), installing apps
(the App Store does it, on Home; Done says so), Screen saver and Power
button (their defaults are fine and a visit to Settings away).

**Testing.** `qemu-smoke.py` starts on a new data partition, so it goes
through setup (Home pressed there first, which must do nothing) and checks
the second boot goes to Home. `qemu-apps.py` marks setup done from the
serial shell. Headless shell renders start on Home; Settings renders setup
with `open:settings:setup`.
