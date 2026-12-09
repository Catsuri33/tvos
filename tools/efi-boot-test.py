#!/usr/bin/env python3
"""Boot a UEFI board image (amd, intel, nvidia, or their -dev variants) the way a
PC boots it from a USB stick: OVMF firmware, disk.img as a USB mass-storage
device on xHCI, an Intel e1000e NIC, a plain framebuffer (the firmware's
GOP). QEMU has no AMD or Intel GPU, so the shell can't start; everything
else runs.

Release images: checked on the serial console.
Development images (-dev): their logs go to the screen and to the data
partition, so the test also screenshots the framebuffer and reads
/data/log back from the stick afterwards.

usage: tools/efi-boot-test.py <board> <out-dir> [--ovmf-code PATH] [--ovmf-vars PATH]
--ovmf-code / --ovmf-vars select the firmware files (default: the first of
Arch's, Debian's and Fedora's usual paths that exists).
"""
import argparse, json, os, shutil, socket, subprocess, sys, time

_ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_ap.add_argument("board", help="amd, intel, nvidia, or their -dev variants")
_ap.add_argument("out", help="where screenshots and logs go")
_ap.add_argument("--ovmf-code", metavar="PATH", help="the OVMF code firmware")
_ap.add_argument("--ovmf-vars", metavar="PATH", help="the OVMF variables template")
ARGS = _ap.parse_args()

BOARD, OUT = ARGS.board, ARGS.out
IMAGES = os.path.join("output", BOARD, "images")
HOST = os.path.join("output", BOARD, "host", "sbin")
DEV = BOARD.endswith("-dev")
os.makedirs(OUT, exist_ok=True)
SERIAL = os.path.join(OUT, "serial.log")
DISK = os.path.join(OUT, "disk.img")   # a copy: the test never touches the build output
QMP = os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), f"matte-efi-{BOARD}.sock")
shutil.copy(os.path.join(IMAGES, "disk.img"), DISK)


def ovmf(given, option, candidates):
    path = given or next((c for c in candidates if os.path.exists(c)), None)
    if not path:
        sys.exit(f"no OVMF firmware found; pass {option} (tried {', '.join(candidates)})")
    return path


OVMF_CODE = ovmf(ARGS.ovmf_code, "--ovmf-code",
                 ["/usr/share/edk2/x64/OVMF_CODE.4m.fd",       # Arch
                  "/usr/share/OVMF/OVMF_CODE_4M.fd",           # Debian, Ubuntu
                  "/usr/share/edk2/ovmf/OVMF_CODE.fd"])        # Fedora
OVMF_VARS = ovmf(ARGS.ovmf_vars, "--ovmf-vars",
                 ["/usr/share/edk2/x64/OVMF_VARS.4m.fd",
                  "/usr/share/OVMF/OVMF_VARS_4M.fd",
                  "/usr/share/edk2/ovmf/OVMF_VARS.fd"])
shutil.copy(OVMF_VARS, os.path.join(OUT, "vars.fd"))
failures = []


def check(ok, what):
    print(("PASS " if ok else "FAIL ") + what, flush=True)
    if not ok:
        failures.append(what)


def serial():
    try:
        return open(SERIAL, errors="replace").read()
    except FileNotFoundError:
        return ""


def wait_serial(text, timeout):
    end = time.time() + timeout
    while time.time() < end:
        if text in serial():
            return True
        time.sleep(0.2)
    return False


accel = ["-accel", "kvm", "-cpu", "host"] if os.access("/dev/kvm", os.W_OK) else ["-accel", "tcg"]
if os.path.exists(QMP):
    os.remove(QMP)
qemu = subprocess.Popen([
    "qemu-system-x86_64", "-machine", "q35", *accel, "-smp", "2", "-m", "1024",
    "-drive", f"if=pflash,format=raw,readonly=on,file={OVMF_CODE}",
    "-drive", f"if=pflash,format=raw,file={OUT}/vars.fd",
    "-device", "qemu-xhci,id=xhci",
    "-drive", f"file={DISK},if=none,id=stick,format=raw",
    "-device", "usb-storage,bus=xhci.0,drive=stick,bootindex=0",
    "-netdev", "user,id=n", "-device", "e1000e,netdev=n",
    "-vga", "std", "-display", "none",
    "-serial", f"file:{SERIAL}", "-monitor", "none", "-no-reboot",
    "-qmp", f"unix:{QMP},server=on,wait=off",
])
try:
    check(not wait_serial("Kernel panic", 8) and qemu.poll() is None, "no kernel panic (root found on the USB stick)")
    if not DEV:
        check(wait_serial("init info: Matte init", 30), "matte-init runs from the squashfs root on the stick")
        check(wait_serial("netd info: eth0: 10.0.2.15", 30), "netd configured the Intel e1000e NIC over DHCP")
        check(wait_serial('system disks ["sda"]', 10), "devd treats the boot stick as the system disk")
        check(wait_serial("no DRM device with a connected output", 10), "shell reports the missing GPU")
    else:
        check(wait_serial("simple-framebuffer", 10) or wait_serial("simpledrm", 10),
              "kernel log on the firmware framebuffer (simpledrm)")
        # The services' logs go to the screen, the kernel's to serial too:
        # once the NIC is up (DHCP running), give them a moment to settle.
        check(wait_serial("NIC Link is Up", 40), "the Intel e1000e NIC came up")
        time.sleep(5)
        s = socket.socket(socket.AF_UNIX)
        s.connect(QMP)
        f = s.makefile("rw")
        json.loads(f.readline())
        for cmd in ({"execute": "qmp_capabilities"},
                    {"execute": "screendump", "arguments": {"filename": f"{OUT}/screen.ppm"}}):
            f.write(json.dumps(cmd) + "\n")
            f.flush()
            json.loads(f.readline())
        time.sleep(0.5)
        subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-i", f"{OUT}/screen.ppm", f"{OUT}/screen.png"])
        # Text on screen: a fair share of light pixels on the black console.
        raw = open(f"{OUT}/screen.ppm", "rb").read()
        header_end = raw.index(b"255\n") + 4
        px = raw[header_end:]
        light = sum(1 for i in range(0, len(px) - 2, 3 * 7) if px[i] > 128)
        check(light > 500, f"boot log is on screen ({light} lit sample pixels)")
    check("panicked" not in serial(), "no service panicked")
finally:
    qemu.kill()
    qemu.wait()

if DEV:
    # Read the logs back from the stick's data partition (GPT partition 3).
    table = json.loads(subprocess.run(["sfdisk", "-J", DISK], capture_output=True, text=True).stdout)
    part = table["partitiontable"]["partitions"][2]
    data = os.path.join(OUT, "data.ext4")
    with open(DISK, "rb") as src, open(data, "wb") as dst:
        src.seek(part["start"] * 512)
        dst.write(src.read(part["size"] * 512))
    # The power was pulled, as on a real box that hangs: replay the ext4
    # journal first, as mounting the stick on another computer would.
    subprocess.run([os.path.join(HOST, "e2fsck"), "-p", data], capture_output=True)
    def cat(path):
        return subprocess.run([os.path.join(HOST, "debugfs"), "-R", f"cat {path}", data],
                              capture_output=True, text=True).stdout
    latest = cat("/log/latest").strip()
    check(latest == "boot-1", f"/data/log/latest names this boot ({latest!r})")
    kernel = cat(f"/log/{latest}/kernel.log")
    check("Linux version" in kernel, "kernel.log saved, from the first line of the boot")
    # Without PAT, GPU drivers map display buffers uncached: >1 s per frame.
    check("PAT support disabled" not in kernel and "x86/PAT: Configuration" in kernel,
          "PAT enabled (write-combined display buffers)")
    check("eth0: 10.0.2.15" in cat(f"/log/{latest}/netd.log"), "netd.log saved")
    check("no DRM device" in cat(f"/log/{latest}/shell.log"), "shell.log saved, with why it couldn't start")
    check("Matte init" in cat(f"/log/{latest}/init.log") or "development build" in cat(f"/log/{latest}/init.log"),
          "init.log saved")

print(f"\n{len(failures)} failure(s); logs in {OUT}")
sys.exit(1 if failures else 0)
