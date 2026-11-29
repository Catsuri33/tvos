# AMD mini PC test plan (manual)

1. Firmware logo, then the splash, with no blank in between if the firmware
   mode is acceptable (check `display:` line on serial: "kept firmware mode").
2. TV remote through a Pulse-Eight adapter: arrows/OK/Back reach the shell.
3. HDMI audio: Settings > Display & sound lists the receiver and its
   passthrough formats; compare with the receiver's manual.
4. USB: plug an unlisted device: toast "isn't supported", no driver bound
   (`cat /sys/bus/usb/devices/*/authorized`).
5. Pull the Ethernet cable: address removed, Settings shows "No cable";
   plug back: DHCP again.
6. Kill the shell (`kill` from serial): init restarts it, splash shows.
