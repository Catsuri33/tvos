# 0063: Xbox controllers: on a cable, over Bluetooth, and through the Wireless Adapter

**Problem.** Games streamed from a PC (Moonlight now, Kyber later) are
played with a controller, most often an Xbox one. It can reach the box
three ways: a USB cable, Bluetooth (One S and later), or Microsoft's Xbox
Wireless Adapter, a USB dongle that talks to the controller on its own
radio, with less latency than Bluetooth and up to eight controllers. The
kernel has drivers for the first two; the adapter's is out of tree, and the
adapter works only once Microsoft's firmware, which may not be
redistributed, is loaded into it.

## Decision

- **Cable: xpad; Bluetooth: hid-microsoft.** Both built in (decision 0005),
  with their rumble (`JOYSTICK_XPAD_FF`) and xpad's player LEDs. The other
  controllers get theirs too: PlayStation, Switch, and hid-steam for the
  Steam Controller and the Steam Deck.
- **The adapter: xonedo, built into the kernel.** OpenGamingCollective's
  successor to xone, which handles only the adapter and leaves controllers
  on a cable to xpad, so the two never claim the same device. The kernel
  has no modules (decision 0005): a Buildroot *Linux extension*
  (`external/linux/linux-ext-xonedo.mk`) copies its sources, pinned to a
  commit (`external/package/xonedo`), into `drivers/input/joystick/xone`
  with a Kconfig and a Makefile of ours, before the kernel is configured.
  Only the GIP bus, the dongle and the gamepad driver are built; its
  headset, chatpad and third-party drivers are not.
  `CONFIG_JOYSTICK_XONE` is in a fragment of its own
  (`external/linux/xonedo/linux.fragment`), merged by Buildroot:
  `tools/kernel-config.sh` works on a clean kernel that has no such
  option, so it isn't in the boards' `linux.config`.
- **The firmware: downloaded when the viewer asks**, as Tailscale is
  (decision 0059). devd sees the adapter (USB `045e:02e6`, `02fe`, `02f9`,
  `091e`). Without the firmware, the shell says so once, and Settings >
  Remotes & devices shows *Download its software*, with Microsoft's terms.
  devd then downloads the Windows driver's cabinet from Microsoft's own
  servers, takes the firmware out (`cab`), checks its SHA-256 and writes
  it to `/data/firmware/xone_dongle_<product>.bin`. The URLs, file names
  and sums are in `policy/xbox-adapter.toml`, the same as xonedo's
  install script. The kernel reads that folder (`firmware_class.path=`
  on every board's command line). devd then unplugs and plugs the adapter
  in software (`authorized`), and the driver loads it. On the data
  partition, it is kept across updates and restarts; at boot the driver
  retries for 30 s, longer than `/data` takes to be mounted.
- **Pairing from Settings.** Once the adapter has its firmware, the same
  row becomes *Pair a controller*, with the number connected: devd turns
  on the driver's `pairing` (it listens for a minute) and reads
  `active_clients`. The adapter's own button pairs too.

## Consequences

- An adapter works only after a download, which needs the network and
  Microsoft's servers. If the links move, `tools/xbox-adapter-test.sh`
  (all four models, for real) fails, and the policy file is updated.
- xonedo is maintained out of tree: a new kernel may need a newer commit.
  The image build fails, rather than the adapter silently not working.
- Controllers through the adapter are input devices like the others
  (decision 0018). Rumble is there for the apps that will get controllers
  whole; nothing uses it yet.

## Tests

devd's tests use a fake sysfs and a cabinet built by the `cab` crate: the
adapter found among USB devices, its state (missing, downloading, failed,
ready, pairing, controllers), the firmware taken out only when its sum is
right, and saved in one step. The policy's tests refuse a URL that isn't
https, a bad sum or product id, and a file name with a folder. Settings'
render test shows the adapter without and with its software.
`tools/xbox-adapter-test.sh` downloads every model's firmware from
Microsoft.
