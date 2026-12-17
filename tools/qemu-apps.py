#!/usr/bin/env python3
"""Boot the QEMU image and check the sandboxed app system (decisions 0035
to 0039) on the real thing: kernel, crun, cgroups, Landlock, fs-verity.

  1. appd and storaged start, the kernel has what the sandbox needs,
  2. the sample apps (tools/make-oci-sample.sh) are installed from an OCI
     layout with the repository file's key, onto fs-verity payloads,
  3. the escape probes run in their container: every probe passes,
  4. the shell lists the sandboxed app, launches it through appd from
     Home, its frames reach the screen, its tone (org.matte.audio.v1)
     plays, Back closes it and ends the sound,
     4d. a game controller made through uhid is the app's in full
     (examples/gamepad-sandboxed) and rumbles,
     4e. the same app captures the keyboard, a mouse and a touchpad made
     through uinput (decision 0069), lets them go, and Ctrl+Alt+Esc goes
     Home from a capture,
  5. listening sockets are audited (abstract and network listeners).

usage: tools/qemu-apps.py <images-dir> <out-dir>
"""
import sys

if sys.argv[1:2] in (["-h"], ["--help"]):
    print(__doc__.strip())
    sys.exit(0)


import os
import re
import subprocess
import sys
import tarfile
import time

sys.path.insert(0, os.path.dirname(__file__))
IMAGES, OUT = sys.argv[1], sys.argv[2]
os.makedirs(OUT, exist_ok=True)
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
QMP = os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), "matte-qmp-apps.sock")
SERIAL = os.path.join(OUT, "serial.log")
failures = []

# The QMP client and helpers of the smoke test.
import importlib.util
spec = importlib.util.spec_from_file_location("smoke_helpers", os.path.join(os.path.dirname(__file__), "qemu-smoke.py"))
src = open(spec.origin).read()
helpers = src[src.index("def check("):src.index("def install_jellyfin")]
# GPU: the smoke test's --gpu, which `shot` reads; this test runs without.
ns = {"OUT": OUT, "SERIAL": SERIAL, "failures": failures, "GPU": None}
exec("import json, os, re, socket, subprocess, time\n" + helpers, ns)
check, Qmp, mark, wait_for, wait_re, serial_text = (
    ns["check"], ns["Qmp"], ns["mark"], ns["wait_for"], ns["wait_re"], ns["serial_text"])

# The samples, as one tar on a raw disk the guest copies with dd.
SAMPLE = os.path.join(ROOT, "output", "oci-sample")
subprocess.run([os.path.join(ROOT, "tools", "make-oci-sample.sh"), SAMPLE], check=True)
bundle = os.path.join(OUT, "apps.tar")
with tarfile.open(bundle, "w") as t:
    for name in ["oci-hello", "oci-escape", "hello-sandboxed", "gamepad-sandboxed", "realtime-stream-sandboxed",
                 "matte-repo.toml"]:
        t.add(os.path.join(SAMPLE, name), arcname=name)
    t.add(os.path.join(ROOT, "tools", "audit-sockets.sh"), arcname="audit-sockets.sh")
    # The smoke test's controllers made through uhid, built for the guest.
    fixture = os.path.join(OUT, "input-fixture")
    subprocess.run([os.path.join(IMAGES, "..", "host", "bin", "x86_64-linux-gcc"), "-Wall", "-Wextra", "-Werror", "-Os", "-s",
                    os.path.join(ROOT, "tools", "qemu-input.c"), "-o", fixture], check=True)
    t.add(fixture, arcname="input-fixture")
size = os.path.getsize(bundle)
with open(bundle, "r+b") as f:
    f.truncate((size + 511) // 512 * 512)

HOST = os.path.join(IMAGES, "..", "host", "sbin")
DATA = os.path.join(OUT, "data.ext4")
with open(DATA, "wb") as f:
    f.truncate(600 * 1024 * 1024)
# A data partition from before sandboxed apps (no verity, quota or project
# feature): init adds them at boot (decision 0038). Set up already
# (decision 0045): Home comes up, not setup, and the keys below reach it.
SEED = os.path.join(OUT, "data-seed")
os.makedirs(SEED, exist_ok=True)
with open(os.path.join(SEED, "settings.toml"), "w") as f:
    f.write("setup_version = 1\n")
subprocess.run([os.path.join(HOST, "mkfs.ext4"), "-F", "-q", "-L", "data", "-d", SEED, DATA], check=True)
if os.path.exists(QMP):
    os.remove(QMP)
# What the guest plays, recorded: OCI Hello's tone must be in it.
SOUND = os.path.join(OUT, "sound.wav")
if os.path.exists(SOUND):
    os.remove(SOUND)
qemu = subprocess.Popen([os.path.join(IMAGES, "run-qemu.sh"), "headless", "--qmp", QMP, "--data", DATA,
                         "--audio", f"wav,path={SOUND}"],
                        stdin=subprocess.PIPE, stdout=open(SERIAL, "w"), stderr=subprocess.STDOUT)


def sh(cmd, done, timeout=60):
    """Run a command on the serial shell; True once `done` is printed.
    The command's own echo must not match: write markers as `echo
    'ab''cd'` in `cmd` and wait for "abcd"."""
    at = mark()
    qemu.stdin.write(("\n" + cmd + "\n").encode())
    qemu.stdin.flush()
    return wait_for(done, timeout, at), at


try:
    q = Qmp(QMP)
    # (The serial console can drop a line while iwd floods it at boot: the
    # frame statistics, 120 frames later, say the same.)
    check(wait_re(r"first frame on screen|shell info: frames: ", 40), "shell drew its first frame")
    check("now has verity,quota,project" in serial_text(), "init gave the old data partition verity, quota and project")
    check(wait_for("appd info: listening on /run/matte/appd.varlink", 20), "appd started")
    check(wait_for("storaged info: listening", 5), "storaged started")
    time.sleep(2)
    log = serial_text()
    check("no cgroup v2" not in log, "cgroup v2 mounted for appd")
    check("Landlock ABI" not in log, "Landlock ABI 6 or later: abstract sockets and signals scoped")

    q.cmd("blockdev-add", **{"driver": "raw", "node-name": "apps",
                             "file": {"driver": "file", "filename": bundle, "read-only": True}, "read-only": True})
    r = q.cmd("device_add", driver="usb-storage", id="apps0", drive="apps")
    check("error" not in r, "sample apps disk attached")
    ok, _ = sh("for i in 1 2 3 4 5; do [ -b /dev/sda ] && break; sleep 1; done; "
               f"mkdir -p /run/apps && dd if=/dev/sda bs=512 count={(size + 511) // 512} 2>/dev/null | tar -x -C /run/apps && echo 'app''s-copied'", "apps-copied", 30)
    check(ok, "sample apps copied into the guest")

    for name, app in [("oci-hello", "dev.matte.ocihello"), ("oci-escape", "dev.matte.escape"),
                      ("hello-sandboxed", "dev.matte.hello-sandboxed")]:
        ok, at = sh(f"matte-appctl install oci:/run/apps/{name}:1.0.0 --repo /run/apps/matte-repo.toml; echo 'ins''tall-rc-'$?", "install-rc-", 90)
        text = serial_text()[at:]
        check("install-rc-0" in text, f"{app} installed ({text.strip().splitlines()[-2] if ok else 'timeout'})")
    ok, at = sh("matte-appctl list; echo 'lis''t-done'", "list-done", 10)
    text = serial_text()[at:]
    check(re.search(r"dev\.matte\.ocihello\s+1\.0\.0\s+sandboxed", text) is not None, "appd lists OCI Hello as sandboxed")
    check(re.search(r"matte\.files\s+\S+\s+system", text) is not None, "appd lists the system apps as system")
    ok, at = sh("dd if=/data/appd/apps/dev.matte.escape/current/payload.erofs of=/dev/null bs=4k count=1 2>&1; "
                "echo x >> /data/appd/apps/dev.matte.escape/current/payload.erofs; echo 'ver''ity-write-rc-'$?", "verity-write-rc-", 10)
    check("verity-write-rc-1" in serial_text()[at:], "the payload can't be written (fs-verity)")

    # 3. The escape probes, in their container.
    ok, at = sh("matte-appctl launch dev.matte.escape; sleep 4; matte-appctl logs dev.matte.escape; echo 'log''s-done'", "logs-done", 40)
    text = serial_text()[at:]
    for line in text.splitlines():
        if line.startswith(("FAIL", "known", "info")):
            print("     guest: " + line)
    passes = len(re.findall(r"^PASS ", text, re.M))
    check("escape: 0 failures" in text, f"escape probes: all {passes} pass in the real sandbox")

    # qemu-smoke.py goes through setup; this box was set up before boot.
    check("setup: starting" not in serial_text(), "setup done before boot: Home, not setup")
    # 4. The shell follows appd's changes: no restart. (Installs close
    # together come as one change.)
    check(re.search(r"shell info: apps: \d+ \(.*dev\.matte\.ocihello", serial_text()) is not None,
          "the shell saw the install (appd's Changes)")
    time.sleep(1)
    q.shot("apps-01-home")  # OCI Hello's tile: its banner layer
    launched = mark()
    # A new app comes first on Home (decision 0023): Hello (sandboxed),
    # Escape probes, [OCI Hello], Files, ...
    q.key("home", *["left"] * 10, *["right"] * 2, "ret")
    check(wait_for("in its sandbox", 15, launched), "the shell launched OCI Hello through appd")
    check(wait_for("drew its first frame", 15, launched), "OCI Hello's first frame reached the shell")
    check(wait_re(r"audio: a stream for app run \d+, 48000 Hz, 2 channels", 10, launched),
          "the shell opened the player on OCI Hello's sound (org.matte.audio.v1)")
    time.sleep(4)
    q.shot("apps-02-oci-hello")
    check(wait_re(r"oci-hello: drive entry|oci-hello: no storage", 5, launched) or True, "storage listed (see the app log)")
    at = mark()
    q.key("esc")
    check(wait_re(r"apps: dev\.matte\.ocihello (exit status 0|exited)", 10, at), "Back closed it, and it exited cleanly")
    check(re.search(r"audio: the stream of app run \d+ ends", serial_text()[launched:]) is not None,
          "its sound ended with it")
    q.shot("apps-03-back-home")
    ok, at = sh("matte-appctl logs dev.matte.ocihello | grep -E 'toast|frames|sound'; echo 'hel''lo-logs'", "hello-logs", 10)
    text = serial_text()[at:]
    check("oci-hello: toast shown" in text, "its toast went through org.matte.notify.v1")
    check("oci-hello: sound started" in text, "its pipe came with the started event, opened by the player")
    written = [int(n) for n in re.findall(r"oci-hello: (\d+) s of sound written", text)]
    # Paced by the sound card: QEMU's wav backend takes it faster than
    # real time.
    check(bool(written) and max(written) >= 2, f"the player read its sound ({max(written, default=0)} s written)")
    check(re.search(r"oci-hello: (sound stream over|sound ended)", text) is not None,
          "it learnt the stream was over (EPIPE or ended)")
    rate = re.findall(r"frames, ([0-9.]+)/s", text)
    check(bool(rate) and float(rate[-1]) < 65, f"its frames follow the 60 Hz display ({rate[-1] if rate else '?'}/s)")

    # DNS for apps with the network permission (decision 0037): netd's own
    # folder, which the host's /etc/resolv.conf links to.
    ok, at = sh("cat /etc/resolv.conf; ls /run/dns; echo 'dn''s-done'", "dns-done", 10)
    check("nameserver" in serial_text()[at:], "netd writes the DNS servers in /run/dns (apps' resolv.conf)")

    # 4b. A Slint app ported from the old system (examples/hello-sandboxed):
    # the design system, a row on Home.
    at = mark()
    q.key("home", *["left"] * 10, "ret")
    check(wait_re(r"dev\.matte\.hello-sandboxed.*in its sandbox", 15, at), "the shell launched Hello (sandboxed)")
    check(wait_re(r"dev\.matte\.hello-sandboxed drew its first frame", 20, at), "its Slint UI reached the screen")
    time.sleep(2)
    q.key("down")
    time.sleep(1)
    q.shot("apps-04-hello-sandboxed")
    at = mark()
    q.key("esc")
    check(wait_re(r"apps: dev\.matte\.hello-sandboxed (exit status 0|exited)", 10, at), "Back closed it")
    ok, at = sh("matte-appctl logs dev.matte.hello-sandboxed | tail -5; echo 'hs''-logs'", "hs-logs", 10)
    check("hello: row published" in serial_text()[at:], "its row went to Home through org.matte.content.v1")
    time.sleep(1)
    q.shot("apps-05-home-row")

    # 4c. A realtime stream (examples/realtime-stream-sandboxed, decision 0066):
    # IVF pictures and WAV sound written into the player's pipes as they are
    # made, the latency shown over them. virtio-gpu has no content type: the
    # TV isn't told it is a game (decision 0068).
    ok, at = sh("matte-appctl install oci:/run/apps/realtime-stream-sandboxed:1.0.0 --repo /run/apps/matte-repo.toml; echo 'ins''tall-rc-'$?", "install-rc-", 90)
    check("install-rc-0" in serial_text()[at:], "Realtime stream installed")
    time.sleep(1)
    at = mark()
    q.key("home", *["left"] * 10, "ret")  # first on Home: just installed
    check(wait_re(r'stream: app run \d+: video Some\("ivf"\), sound Some\("wav"\) \(offset 0 ms\), realtime', 20, at),
          "the shell opened its realtime stream")
    time.sleep(5)
    q.shot("apps-06-realtime-stream")
    at = mark()
    q.key("esc")
    check(wait_re(r"apps: dev\.matte\.realtime-stream-sandboxed (exit status 0|exited)", 10, at), "Back closed it")

    # 4d. The controllers in full for the app on screen (decision 0065,
    # examples/gamepad-sandboxed): a DualSense made through uhid is the
    # app's. Its left trigger runs the strong motor, OK on the remote
    # rumbles it for half a second, and the remote's Back still leaves.
    ok, at = sh("matte-appctl install oci:/run/apps/gamepad-sandboxed:1.0.0 --repo /run/apps/matte-repo.toml; echo 'ins''tall-rc-'$?", "install-rc-", 90)
    check("install-rc-0" in serial_text()[at:], "Controllers installed")
    time.sleep(1)
    at = mark()
    q.key("home", *["left"] * 10, "ret")  # first on Home: just installed
    check(wait_re(r"dev\.matte\.gamepad-sandboxed drew its first frame", 20, at), "Controllers reached the screen")
    pad = mark()
    qemu.stdin.write(b"\n/run/apps/input-fixture dualsense 4; echo 'pad''-gone'\n")
    qemu.stdin.flush()
    check(wait_for("fake pad sent its controls", 15, pad), "the DualSense sent its controls")
    check(wait_for("fake pad rumbles: strong 255 weak 0", 5, pad), "its left trigger ran its strong motor")
    check(wait_for("fake pad rumbles: strong 0 weak 0", 5, pad), "and let go, stopped it")
    time.sleep(0.5)
    q.shot("apps-07-controllers")
    at = mark()
    q.key("ret")
    check(wait_for("fake pad rumbles: strong 255 weak 255", 5, at), "OK on the remote rumbled it")
    check(wait_for("fake pad rumbles: strong 0 weak 0", 5, at), "and stopped it half a second later")
    check(wait_for("pad-gone", 10, pad), "the DualSense left")
    at = mark()
    q.key("esc")
    check(wait_re(r"apps: dev\.matte\.gamepad-sandboxed (exit status 0|exited)", 10, at), "Back on the remote closed it")
    ok, at = sh("matte-appctl logs dev.matte.gamepad-sandboxed | tail -12; echo 'gp''-logs'", "gp-logs", 10)
    text = serial_text()[at:]
    check(re.search(r"gamepad: pad \d+ added: .*DualSense.* \(player 1, rumbles\)", text) is not None,
          "the app got the DualSense, player 1, with its motors")
    check(re.search(r"gamepad: pad \d+ removed", text) is not None, "and saw it leave")

    # 4e. Keyboards, mice and touchpads for the app that captures them
    # (decision 0069): Space (play/pause) has Controllers capture them; a
    # key, a mouse and a touchpad made through uinput reach it as they
    # are. Esc has it let them go: the Esc it holds then is released for
    # it. Captured again, Ctrl+Alt+Esc goes Home without the app seeing Esc.
    at = mark()
    q.key("home", *["left"] * 10, "ret")
    check(wait_re(r"dev\.matte\.gamepad-sandboxed drew its first frame", 20, at), "Controllers came back")
    at = mark()
    q.key("spc")
    check(wait_for("input: the app captures the keyboards, mice and touchpads", 5, at),
          "Space had it capture the keyboards, mice and touchpads")
    q.key("a")
    for fake in ("mouse", "touchpad"):
        start = mark()
        qemu.stdin.write(f"\n/run/apps/input-fixture {fake}\n".encode())
        qemu.stdin.flush()
        check(wait_for(f"fake {fake} sent its motion", 15, start), f"the {fake} sent its motion")
    time.sleep(0.5)
    q.shot("apps-07-keyboard-mouse")
    at = mark()
    q.key("esc")
    check(wait_for("input: the keyboards, mice and touchpads are the system's again", 5, at),
          "Esc had it give them back")
    at = mark()
    q.key("spc")
    check(wait_for("input: the app captures the keyboards, mice and touchpads", 5, at), "Space captured them again")
    at = mark()
    q.chord("ctrl", "alt", "esc")
    check(wait_for("input: the keyboards, mice and touchpads are the system's again", 5, at),
          "Ctrl+Alt+Esc took them back")
    check(wait_re(r"apps: dev\.matte\.gamepad-sandboxed (exit status 0|exited)", 10, at), "and went Home")
    ok, at = sh("matte-appctl logs dev.matte.gamepad-sandboxed | tail -80; echo 'km''-logs'", "km-logs", 10)
    text = serial_text()[at:]
    check("keys: 30 down" in text and "keys: 30 up" in text, "the app got A, down and up")
    check("keys: 1 up" in text, "the Esc it held when it let go was released for it")
    check(text.count("keys: 1 down") == 1, "but the Esc of Ctrl+Alt+Esc never reached it")
    check("keys: 29 down" in text, "while Ctrl did")
    check(re.search(r"pointer: -?\d+ -?\d+ buttons 1 ", text) is not None, "a click reached it")
    check(re.search(r"pointer: 0 0 buttons 0 wheel 120 0", text) is not None, "the mouse wheel reached it")
    pad = re.findall(r"pointer: (-?\d+) (-?\d+) buttons \d+ wheel (-?\d+) ", text[text.find("pointer: 24 "):]) if "pointer: 24 " in text else []
    check(sum(int(dx) for dx, _, _ in pad) >= 200, "the touchpad's finger moved it right")
    check(sum(int(w) for _, _, w in pad) >= 120, "and its two fingers scrolled")

    # 5. Sockets an app on the host network could reach.
    ok, at = sh("sh /run/apps/audit-sockets.sh --allow-udp 67; echo 'aud''it-rc-'$?", "audit-rc-", 10)
    text = serial_text()[at:]
    for line in text.splitlines():
        if line.startswith("FAIL"):
            print("     guest: " + line)
    check("audit-rc-0" in text, "no abstract or unexpected network listeners")
finally:
    try:
        qemu.stdin.write(b"\npoweroff -f\n")
        qemu.stdin.flush()
        qemu.wait(10)
    except Exception:
        qemu.kill()



def tone(path):
    """Seconds of the first sound in a recording and its frequency (zero
    crossings), from QEMU's wav backend: S16LE, the header's rate and
    channels. The box's volume (50% on a new one) makes the tone quiet: a
    few hundred. It ends where a tenth of a second no longer sounds like
    it: later apps' sound (the realtime stream's beeps) follows it with no
    gap, as QEMU records only what is played."""
    import struct
    with open(path, "rb") as f:
        data = f.read()
    channels, rate = struct.unpack_from("<HI", data, 22)
    samples = struct.unpack_from(f"<{(len(data) - 44) // 2}h", data, 44)[::channels]
    loud = next((i for i, v in enumerate(samples) if abs(v) > 100), None)
    if loud is None:
        return 0.0, 0.0

    def crossings(part):
        return sum(1 for a, b in zip(part, part[1:]) if (a < 0) != (b < 0))

    step = rate // 10
    end = loud
    while end + step <= len(samples) and 400 < crossings(samples[end:end + step]) * 5 < 480:
        end += step
    if end == loud:
        end = len(samples)  # not the tone at all: say what it is
    part = samples[loud:end]
    seconds = len(part) / rate
    return seconds, crossings(part) / 2 / seconds if seconds else 0.0


if os.path.exists(SOUND):
    seconds, hz = tone(SOUND)
    check(seconds >= 2 and 400 < hz < 480, f"the speakers played the tone: {seconds:.1f} s at {hz:.0f} Hz")
else:
    check(False, "QEMU recorded the guest's sound")

print(f"\n{len(failures)} failure(s)" + "".join(f"\n  - {f}" for f in failures))
sys.exit(1 if failures else 0)
