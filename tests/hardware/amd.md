# AMD mini PC test plan (manual)

1. Firmware logo, then the splash, with no blank in between if the firmware
   mode is acceptable (check `display:` line on serial: "kept firmware mode").
2. TV remote through a Pulse-Eight adapter: arrows/OK/Back reach the shell.
3. HDMI audio: Settings > Sound lists the receiver and its
   passthrough formats; compare with the receiver's manual.
4. USB: plug a keyboard or controller: toast "<name> connected", and it
   moves the focus (no allowlist, decision 0005).
5. Pull the Ethernet cable: address removed, Settings shows "No cable";
   plug back: DHCP again.
6. Kill the shell (`kill` from serial): init restarts it, splash shows.
7. Batteries (decision 0036): a DualSense over Bluetooth, then over USB; a
   wireless keyboard or mouse; Bluetooth headphones. Each shows its level in
   Settings > Remotes & devices, once, and a toast when it connects. The controller on its
   cable shows as charging. The headphones still play with the same codec
   (Diagnostics).
