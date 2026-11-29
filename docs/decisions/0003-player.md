# 0003: Player built from libraries, not libmpv

**Decision.** The player will be FFmpeg's libavformat/libavcodec with
VA-API for decoding and libplacebo for rendering and tone mapping, with our
own clock, A/V sync, frame pacing and track selection.

**Why.** libmpv is excellent, but its sync and presentation logic would be
mpv's, which is exactly the part we want to own.

**Status in this build.** The process, IPC, clock (`tvos_media::Clock`),
cadence analysis and display-mode matching are real and tested. Decoding is
not linked yet: `demo://` titles play as a simulated stream, and local
files are probed with ffprobe in desktop builds. The shell labels playback
"Simulated stream" on screen.
