# 0001: ALSA directly, no PipeWire

**Decision.** Audio goes from our processes to the kernel's ALSA devices.
No PipeWire, no WirePlumber, no alsa-lib plugins.

**Why.** PipeWire and WirePlumber exist to make things work automatically:
routing, resampling and device policy are decided for you. On this box
those are exactly the decisions we want to own. Passthrough in particular
must reach the receiver byte for byte, which is simplest with nothing in
between.

**Consequences.** We write the small mixer for UI sounds ourselves (not in
this build yet), and Bluetooth audio would mean A2DP on top of BlueZ
ourselves. Revisit only if Bluetooth audio becomes a requirement; then
consider PipeWire as a mechanism with our own session manager.
