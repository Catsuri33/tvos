#!/usr/bin/env python3
"""Live CPU, memory and disk figures of the running TV OS VM.

    tools/vm-top.py [qmp-socket] [--interval SECONDS]

Run it in a second terminal next to run-qemu.sh (which keeps the serial
console). The socket defaults to output/qemu/images/qmp.sock.

CPU: the whole QEMU process and each vCPU thread. Disks: throughput per
drive (QMP query-blockstats). Memory: what the guest itself reports through
the virtio-balloon (id balloon0, kernel CONFIG_VIRTIO_BALLOON): used,
available, free, page cache and page faults. Without the balloon it falls
back to QEMU's resident memory on the host, which never shrinks.

QMP takes one client at a time, so this connects for each refresh and lets
go in between: other tools can still use the socket.
"""
import argparse
import json
import os
import socket
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_SOCK = os.path.join(ROOT, "output", "qemu", "images", "qmp.sock")
CLK = os.sysconf("SC_CLK_TCK")
PAGE = os.sysconf("SC_PAGE_SIZE")


class Qmp:
    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.settimeout(2)
        self.s.connect(path)
        self.f = self.s.makefile("rw")
        json.loads(self.f.readline())  # greeting
        self.cmd("qmp_capabilities")

    def cmd(self, name, **args):
        msg = {"execute": name}
        if args:
            msg["arguments"] = args
        self.f.write(json.dumps(msg) + "\n")
        self.f.flush()
        while True:
            r = json.loads(self.f.readline())
            if "event" not in r:
                return r

    def close(self):
        # The file object holds its own reference: both must go for the
        # socket to close and QEMU to take the next client.
        self.f.close()
        self.s.close()


def find_qemu(sock):
    """PID of the qemu-system process serving this QMP socket, and its -m."""
    real = os.path.realpath(sock)
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            with open(f"/proc/{pid}/cmdline", "rb") as f:
                argv = f.read().decode(errors="replace").split("\0")
        except OSError:
            continue
        if not argv or "qemu-system" not in os.path.basename(argv[0]):
            continue
        if not any(real in a or sock in a for a in argv):
            continue
        mem = None
        if "-m" in argv:
            mem = parse_size(argv[argv.index("-m") + 1])
        return int(pid), mem
    return None, None


def parse_size(v):
    v = v.split(",")[0].replace("size=", "")
    units = {"k": 1 << 10, "m": 1 << 20, "g": 1 << 30, "t": 1 << 40}
    if v and v[-1].lower() in units:
        return int(float(v[:-1]) * units[v[-1].lower()])
    return int(v) << 20  # QEMU's default unit is MiB


def cpu_ticks(path):
    with open(path) as f:
        fields = f.read().rsplit(")", 1)[1].split()
    return int(fields[11]) + int(fields[12])  # utime + stime


def rss(pid):
    with open(f"/proc/{pid}/statm") as f:
        return int(f.read().split()[1]) * PAGE


def human(n):
    for unit in ("B", "KiB", "MiB", "GiB"):
        if abs(n) < 1024 or unit == "GiB":
            return f"{n:.0f} {unit}" if unit == "B" else f"{n:.1f} {unit}"
        n /= 1024


def bar(frac, width=30):
    frac = max(0.0, min(1.0, frac))
    full = int(frac * width)
    return "[" + "#" * full + "." * (width - full) + "]"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("sock", nargs="?", default=DEFAULT_SOCK)
    ap.add_argument("--interval", type=float, default=1.0)
    a = ap.parse_args()

    pid, mem_size = find_qemu(a.sock)
    if pid is None:
        sys.exit(f"vm-top: no running qemu-system uses {a.sock}")

    balloon = False
    try:
        q = Qmp(a.sock)
        r = q.cmd("qom-set", path="/machine/peripheral/balloon0",
                  property="guest-stats-polling-interval", value=max(1, int(a.interval)))
        balloon = "error" not in r
        q.close()
    except OSError as e:
        sys.exit(f"vm-top: QMP {a.sock}: {e} (is another client holding it?)")

    prev = None
    ncpu = os.cpu_count() or 1
    sys.stdout.write("\033[?25l")  # hide cursor
    try:
        while True:
            t = time.monotonic()
            try:
                q = Qmp(a.sock)
                status = q.cmd("query-status").get("return", {}).get("status", "?")
                vcpus = q.cmd("query-cpus-fast").get("return", [])
                blocks = q.cmd("query-blockstats").get("return", [])
                # Drives with no medium (q35's empty CD-ROM) are left out.
                empty = {b["device"] for b in q.cmd("query-block").get("return", [])
                         if b.get("device") and "inserted" not in b}
                guest = None
                if balloon:
                    guest = q.cmd("qom-get", path="/machine/peripheral/balloon0",
                                  property="guest-stats").get("return")
                q.close()
            except OSError:
                if not os.path.exists(f"/proc/{pid}"):
                    print("\nvm-top: the VM has stopped")
                    return
                time.sleep(a.interval)
                continue

            try:
                proc = cpu_ticks(f"/proc/{pid}/stat")
                threads = {v["cpu-index"]: cpu_ticks(f"/proc/{pid}/task/{v['thread-id']}/stat")
                           for v in vcpus}
                resident = rss(pid)
            except OSError:
                print("\nvm-top: the VM has stopped")
                return
            disks = {(b.get("device") or b.get("node-name") or b.get("qdev") or "?"):
                     (b["stats"]["rd_bytes"], b["stats"]["wr_bytes"]) for b in blocks
                     if b.get("device") not in empty}
            cur = (t, proc, threads, disks)

            out = ["\033[H\033[2J", f"TV OS VM  pid {pid}  {status}  "
                   f"(every {a.interval:g} s, Ctrl-C to quit)\n\n"]
            if prev:
                dt = t - prev[0]
                pct = (proc - prev[1]) / CLK / dt * 100
                out.append(f"CPU (QEMU)   {bar(pct / (100 * max(1, len(vcpus))))} "
                           f"{pct:6.1f} %  of {len(vcpus)} vCPU, {pct / ncpu:.1f} % of the host\n")
                for idx in sorted(threads):
                    p = (threads[idx] - prev[2].get(idx, threads[idx])) / CLK / dt * 100
                    out.append(f"  vCPU {idx}     {bar(p / 100)} {p:6.1f} %\n")
            else:
                out.append("CPU          (measuring...)\n")

            out.append("\n")
            if guest and guest.get("stats"):
                st = guest["stats"]
                total = st.get("stat-total-memory", -1)
                avail = st.get("stat-available-memory", -1)
                if total > 0 and avail >= 0:
                    used = total - avail
                    out.append(f"RAM          {bar(used / total)} {human(used)} used of {human(total)}"
                               f" ({used / total * 100:.0f} %)\n")
                    out.append(f"             available {human(avail)}"
                               f"  free {human(st.get('stat-free-memory', 0))}"
                               f"  page cache {human(st.get('stat-disk-caches', 0))}\n")
                    out.append(f"             page faults {st.get('stat-major-faults', 0)} major, "
                               f"{st.get('stat-minor-faults', 0)} minor\n")
                else:
                    out.append("RAM          waiting for the guest's first report...\n")
            else:
                # No balloon: only QEMU's resident memory, which never shrinks.
                out.append("RAM          guest figures need virtio-balloon (rebuild the image); "
                           "host side meanwhile:\n")
                if mem_size:
                    out.append(f"             {bar(resident / mem_size)} {human(resident)} "
                               f"resident of {human(mem_size)}\n")
                else:
                    out.append(f"             {human(resident)} resident\n")

            out.append("\nDisk         read/s      write/s     read total  write total\n")
            for name, (rd, wr) in sorted(disks.items()):
                if prev and name in prev[3]:
                    dt = t - prev[0]
                    r_s = (rd - prev[3][name][0]) / dt
                    w_s = (wr - prev[3][name][1]) / dt
                    out.append(f"  {name[:10]:<10} {human(r_s) + '/s':<11} {human(w_s) + '/s':<11} "
                               f"{human(rd):<11} {human(wr)}\n")
                else:
                    out.append(f"  {name[:10]:<10} {'-':<11} {'-':<11} {human(rd):<11} {human(wr)}\n")

            sys.stdout.write("".join(out))
            sys.stdout.flush()
            prev = cur
            time.sleep(max(0.0, a.interval - (time.monotonic() - t)))
    except KeyboardInterrupt:
        print()
    finally:
        sys.stdout.write("\033[?25h")


if __name__ == "__main__":
    main()
