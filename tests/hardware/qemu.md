# QEMU test plan (automated: `just smoke`)

1. Boot: first frame on screen, no text ever drawn on the display.
2. Network: eth0 gets 10.0.2.15 from QEMU's DHCP; Settings > Network shows it.
3. Remote: arrows/OK/Back/Home/Menu move through Home, All apps, Quick
   settings, Settings, the player.
4. Settings persist across reboots (data partition).
5. Power > Power off shuts down cleanly (QEMU exits).
