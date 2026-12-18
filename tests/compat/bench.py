#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Compare end-to-end wall time and peak memory of the pinned Perl script
and a Rust candidate. Both run from identical isolated exports holding the
pinned MAINTAINERS, .mailmap and ignore list, with the same arguments,
inputs and environment. Before timing, the candidate's output must equal
the oracle's (the pinned script with deterministic hash-order tie-breaks,
as in compare.py); the unmodified script is what is timed."""
from argparse import ArgumentParser
import json
import os
from pathlib import Path
import platform
import shutil
import statistics
import subprocess
import sys
from tempfile import TemporaryDirectory
import time

from compare import BLOBS, PIN, PROG, frozen, oracle, verify

ENV = dict(PATH=os.environ["PATH"], LC_ALL="C", TZ="UTC",
           PERL_HASH_SEED="0", PERL_PERTURB_KEYS="0")
TREE_FILES = ["COPYING", "CREDITS", "Kbuild", "Makefile", "README"]
TREE_DIRS = ["Documentation", "arch", "include", "drivers", "fs", "init", "ipc", "kernel",
             "lib", "scripts"]
# Paths across subsystems, as empty files (only their names matter here).
FILES = [
    "net/ipv4/tcp.c", "net/ipv4/ipcomp.c", "mm/page_alloc.c", "fs/ext4/inode.c",
    "kernel/sched/core.c", "include/linux/sched.h", "drivers/gpu/drm/i915/i915_drv.c",
    "drivers/net/ethernet/intel/e1000e/netdev.c", "drivers/usb/core/hub.c",
    "arch/x86/kernel/cpu/common.c", "arch/arm64/kernel/setup.c", "sound/core/pcm.c",
    "Documentation/process/submitting-patches.rst", "tools/perf/builtin-record.c",
    "drivers/scsi/sd.c", "block/blk-mq.c", "security/selinux/hooks.c",
    "drivers/media/v4l2-core/v4l2-ioctl.c", "fs/btrfs/inode.c", "lib/string.c",
]


def patch(files):
    """A patch touching each file with a keyword-bearing line."""
    out = b"From 0123456789abcdef0123456789abcdef01234567 Mon Sep 17 00:00:00 2001\n" \
          b"From: J Doe <j@example.org>\nSubject: [PATCH] treewide: Touch\n\n" \
          b"Signed-off-by: J Doe <j@example.org>\n---\n"
    for name in files:
        b = name.encode()
        out += (b"diff --git a/" + b + b" b/" + b + b"\n--- a/" + b + b"\n+++ b/" + b + b"\n"
                b"@@ -1,3 +1,4 @@\n int a;\n+\tspin_lock_irqsave(&lock, flags);\n int b;\n int c;\n")
    return out


def workloads():
    one = ["--nogit-fallback", "-f", FILES[0]]
    every = ["--nogit-fallback", "-f", *FILES]
    return [
        ("one file", one, b""),
        ("one file, --json with every list", ["--json", "--scm", "--status", "--subsystem",
                                              "--web", "--bug", *one], b""),
        ("one file, --sections", ["--sections", *one[1:]], b""),
        (f"{len(FILES)} files in one run", every, b""),
        (f"patch touching {len(FILES)} files (stdin)", ["--nogit-fallback"], patch(FILES)),
        ("--self-test=sections (all of MAINTAINERS)", ["--self-test=sections"], b""),
    ]


def install(work, linux, program):
    for rel in BLOBS:
        (work / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(program if program and rel == PROG else linux / rel, work / rel)
    (work / PROG).chmod(0o755)
    for name in TREE_FILES:
        (work / name).write_bytes(b"")
    for name in TREE_DIRS:
        (work / name).mkdir(exist_ok=True)
    for name in FILES:
        (work / name).parent.mkdir(parents=True, exist_ok=True)
        (work / name).write_bytes(b"")


# A child forked from Python inherits Python's resident size in ru_maxrss
# (the pre-exec image is counted). This helper forks from its own small
# image, so wait4 reports the program's true peak.
MAXRSS_C = r"""
#include <stdio.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>
int main(int argc, char **argv) {
    if (argc < 3) return 125;
    pid_t pid = fork();
    if (pid < 0) return 126;
    if (pid == 0) { execvp(argv[2], argv + 2); _exit(127); }
    int status; struct rusage usage;
    if (wait4(pid, &status, 0, &usage) < 0) return 126;
    FILE *out = fopen(argv[1], "w");
    if (!out) return 126;
    fprintf(out, "%ld\n", usage.ru_maxrss);
    fclose(out);
    return WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
}
"""


def build_helper(tmp):
    compiler = shutil.which("cc")
    if not compiler:
        return None
    source, binary = Path(tmp, "maxrss.c"), Path(tmp, "maxrss")
    source.write_text(MAXRSS_C)
    subprocess.run([compiler, "-O2", "-o", str(binary), str(source)], check=True)
    return binary


def peak_rss(work, argv, data, helper):
    """Peak resident KiB of one run, or None without a C compiler."""
    if helper is None:
        return None
    report = work.parent / "maxrss.out"
    proc = subprocess.run([str(helper), str(report), PROG, *argv], cwd=work, env=ENV,
                          input=data, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if proc.returncode in (125, 126, 127):
        raise SystemExit(f"peak memory helper failed to run {PROG} ({proc.returncode})")
    return int(report.read_text())


def run_series(work, argv, data, runs):
    times, results = [], set()
    for _ in range(runs):
        start = time.perf_counter()
        proc = subprocess.Popen([PROG, *argv], cwd=work, env=ENV, stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        out, err = proc.communicate(data)
        times.append(time.perf_counter() - start)
        results.add((proc.returncode, out, err))
    if len(results) != 1:
        raise SystemExit("nondeterministic output across repeated runs")
    return times, results.pop()


def summary(times, peak):
    ordered = sorted(times)
    p95 = ordered[min(len(ordered) - 1, round(0.95 * (len(ordered) - 1)))]
    return {"median_ms": round(statistics.median(times) * 1000, 2),
            "p95_ms": round(p95 * 1000, 2), "peak_rss_kib": peak, "runs": len(times)}


def _cpu():
    try:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                return line.split(":", 1)[1].strip()
    except OSError:
        pass
    return platform.processor()


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--linux", type=Path, required=True,
                        help="Linux tree or export with the pinned files")
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--runs", type=int, default=15)
    parser.add_argument("--output", type=Path, default=Path("target/bench.json"))
    args = parser.parse_args()
    verify(args.linux)
    report = {"pin": PIN, "host": {"machine": platform.machine(), "system": platform.release(),
                                   "cpu": _cpu()}, "workloads": []}
    with TemporaryDirectory(prefix="get-maintainer-bench-") as tmp:
        perl, rust, check = Path(tmp, "perl"), Path(tmp, "rust"), Path(tmp, "oracle")
        install(perl, args.linux, None)
        install(rust, args.linux, frozen(args.candidate.resolve()))
        install(check, args.linux, oracle(args.linux))
        helper = build_helper(tmp)
        for label, argv, data in workloads():
            # One warm-up each. The candidate must equal the oracle.
            _, expected = run_series(check, argv, data, 1)
            _, actual = run_series(rust, argv, data, 1)
            if expected != actual:
                raise SystemExit(f"outputs differ for {label}; refusing to benchmark")
            _, seed0 = run_series(perl, argv, data, 1)
            perl_t, _ = run_series(perl, argv, data, args.runs)
            rust_t, _ = run_series(rust, argv, data, args.runs)
            row = {"workload": label, "argv": argv, "stdin_bytes": len(data),
                   "same_as_perl_seed_0": seed0 == actual,
                   "perl": summary(perl_t, peak_rss(perl, argv, data, helper)),
                   "rust": summary(rust_t, peak_rss(rust, argv, data, helper))}
            row["speedup_median"] = round(row["perl"]["median_ms"] / row["rust"]["median_ms"], 2)
            report["workloads"].append(row)
            print(f"{label:45} perl {row['perl']['median_ms']:8.1f} ms  "
                  f"rust {row['rust']['median_ms']:7.1f} ms  x{row['speedup_median']:<6} "
                  f"rss {row['perl']['peak_rss_kib']}/{row['rust']['peak_rss_kib']} KiB",
                  flush=True)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
