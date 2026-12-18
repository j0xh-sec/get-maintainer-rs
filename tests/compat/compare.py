#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Differential runner for get_maintainer.pl and a candidate. Python is a
development tool only.

Both programs run as scripts/get_maintainer.pl inside identical sandbox
kernel trees at the same absolute path. Exit status, stdout, stderr and file
effects are compared byte for byte, with nothing normalized.

Upstream orders sections of equal pattern depth by Perl's per-process hash
order (see docs). For such cases the reference output depends on
PERL_HASH_SEED. A candidate result counts as a match only if it is identical
to the reference result under some seed. Seed-stable cases get no allowance."""
from argparse import ArgumentParser
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from dataclasses import dataclass, field
import difflib
import errno
import hashlib
import json
import re
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

PIN = "c562ba94045a68f8f6040d86f37c1a86e956df89"
BLOBS = {
    "scripts/get_maintainer.pl": "265245e568c6d3fa5a0ef6fc5e2b301938c8db45",
    "MAINTAINERS": "38fdab4554c68108289c910b8ba1d336a1d8237a",
    ".mailmap": "3b79640629dd249f971e6a387d5cf95a762be011",
    ".get_maintainer.ignore": "a5946cb30cf9ffd8e3e1278a9183ba2b54731fe6",
}
PROG = "scripts/get_maintainer.pl"
FIXTURES = Path(__file__).resolve().parent / "fixtures"
MARKER_FILES = ("COPYING", "CREDITS", "Kbuild", "Makefile", "README")
MARKER_DIRS = ("Documentation", "arch", "include", "drivers", "fs", "init", "ipc",
               "kernel", "lib", "scripts")
SEEDS = range(16)


@dataclass
class Case:
    name: str
    argv: list
    stdin: bytes = b""
    files: dict = field(default_factory=dict)   # path -> bytes, (bytes, mode) or None
    git: list = None                            # commits, see seed_git
    hg: list = None                             # commits in a Mercurial repository instead
    late: dict = field(default_factory=dict)    # files written after seeding Git (untracked)
    env: dict = field(default_factory=dict)     # None removes a variable
    maintainers: str = "fixture"                # "fixture", "pinned" or None
    mailmap: str = "fixture"                    # "fixture", "pinned" or None
    ignore: str = "fixture"                     # "fixture", "pinned" or None
    tree: bool = True                           # create the kernel tree markers
    tty_in: bool = False                        # stdin is a terminal (no input sent)
    tty_out: bool = False                       # stdout is a terminal
    stderr_limit: int = 0                       # stop after this much stderr (endless loops)
    timeout: int = 60


# The oracle is the reference with deterministic tie-breaks at its three
# hash-order sites and no other change: equal section depths in MAINTAINERS
# order, equal signer counts in string order, and the first THE REST by
# index. A candidate must match it byte for byte. Any tie-break is a
# possible Perl hash order, so the oracle's output is one upstream can give.
ORACLE_EDITS = [
    ('my ($the_rest) = grep { get_section_name($_) eq "THE REST" } keys %hash;',
     'my ($the_rest) = grep { get_section_name($_) eq "THE REST" } sort { $a <=> $b } keys %hash;'),
    ("foreach my $line (sort {$hash{$b} <=> $hash{$a}} keys %hash) {\n\t    add_categories",
     "foreach my $line (sort {$hash{$b} <=> $hash{$a} || $a <=> $b} keys %hash) {\n\t    add_categories"),
    ("foreach my $line (sort {$hash{$b} <=> $hash{$a}} keys %hash) {\n\tmy $sign_offs",
     "foreach my $line (sort {$hash{$b} <=> $hash{$a} || $a cmp $b} keys %hash) {\n\tmy $sign_offs"),
]
_ORACLE = {}


def oracle(root):
    """Path to the oracle copy of the pinned reference (built once)."""
    key = str(root.resolve())
    if key not in _ORACLE:
        text = (root / PROG).read_text()
        for old, new in ORACLE_EDITS:
            if text.count(old) != 1:
                raise SystemExit(f"oracle edit does not apply exactly once: {old[:60]!r}")
            text = text.replace(old, new)
        target = Path(tempfile.mkdtemp(prefix="get-maintainer-oracle-")) / "get_maintainer.pl"
        target.write_text(text)
        _ORACLE[key] = target
    return _ORACLE[key]


def frozen(candidate):
    """A private copy of the candidate binary, so rebuilding it while a run
    is in progress cannot change what is being compared."""
    if candidate is None:
        return None
    target = Path(tempfile.mkdtemp(prefix="get-maintainer-candidate-")) / candidate.name
    shutil.copy2(candidate, target)
    return target


def blob_id(data):
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def verify(root):
    for rel, expected in BLOBS.items():
        if blob_id((root / rel).read_bytes()) != expected:
            raise SystemExit(f"Wrong blob for {rel}. Use torvalds/linux {PIN}.")


def resource(kind, choice, root):
    if choice == "pinned":
        return (root / kind).read_bytes()
    if choice == "fixture":
        return (FIXTURES / kind.lstrip(".")).read_bytes()
    return None


def seed_git(d, env, commits):
    """Deterministic history. Dates are relative to now because the reference
    defaults to --git-since=1-year-ago."""
    def git(*args, extra=None):
        subprocess.run(["git", *args], cwd=d, env={**env, **(extra or {})}, check=True,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30)
    git("init", "-q", "--initial-branch=main", "--object-format=sha1")
    git("add", "-A")
    base = int(time.time()) - 86400 * (len(commits) + 2)
    git("commit", "-q", "-m", "Initial tree",
        extra={"GIT_AUTHOR_DATE": f"@{base} +0000", "GIT_COMMITTER_DATE": f"@{base} +0000"})
    for i, commit in enumerate(commits, 1):
        for path, data in commit["files"].items():
            target = d / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
        name, email = commit["author"].rsplit(" <", 1)
        when = f"@{base + 86400 * i} +0000"
        git("add", "-A")
        git("commit", "-q", "-m", commit["message"],
            extra={"GIT_AUTHOR_NAME": name, "GIT_AUTHOR_EMAIL": email.rstrip(">"),
                   "GIT_AUTHOR_DATE": when, "GIT_COMMITTER_DATE": when})


def seed_hg(d, env, commits):
    """The same history as seed_git, in a Mercurial repository."""
    def hg(*args):
        subprocess.run(["hg", *args], cwd=d, env=env, check=True,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=60)
    hg("init")
    hg("addremove", "-q")
    base = int(time.time()) - 86400 * (len(commits) + 2)
    hg("commit", "-q", "-u", "J Doe <j@example.org>", "-d", f"{base} 0", "-m", "Initial tree")
    for i, commit in enumerate(commits, 1):
        for path, data in commit["files"].items():
            target = d / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
        hg("addremove", "-q")
        hg("commit", "-q", "-u", commit["author"], "-d", f"{base + 86400 * i} 0",
           "-m", commit["message"])


UNREADABLE = b"\0unreadable\0"


def contents(path):
    try:
        return path.read_bytes()
    except PermissionError:
        return UNREADABLE   # fixtures may deny read access; compare by mode


def snapshot(d):
    result = {}
    for p in d.rglob("*"):
        rel = p.relative_to(d)
        if ".git" in rel.parts or ".hg" in rel.parts or not p.is_file():
            continue
        result[str(rel)] = (contents(p), p.stat().st_mode & 0o7777)
    return result


@contextmanager
def sandbox(parent):
    if parent is None:
        with tempfile.TemporaryDirectory(prefix="get-maintainer-") as tmp:
            yield Path(tmp) / "work"
        return
    child = Path(parent) / "work"
    try:
        yield child
    finally:
        shutil.rmtree(child, ignore_errors=True)


# Extra environment for runs of the unmodified reference only (coverage.py).
REFERENCE_ENV = {}


def prepare(root, candidate, case, d, *, seed=0, program=None):
    """Build the sandbox tree for one case in directory d (which must not
    exist) and return the environment to run it with."""
    d.mkdir(parents=True)
    (d / "home").mkdir()
    env = dict(PATH=os.environ["PATH"], HOME=str(d / "home"), LC_ALL="C", TZ="UTC",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="/dev/null", HGRCPATH="",
               GIT_AUTHOR_NAME="J Doe", GIT_AUTHOR_EMAIL="j@example.org",
               GIT_COMMITTER_NAME="J Doe", GIT_COMMITTER_EMAIL="j@example.org",
               PERL_HASH_SEED=str(seed),
               # Seed 0 is the unperturbed baseline. Other seeds use
               # deterministic perturbation, which explores far more orders.
               PERL_PERTURB_KEYS="0" if seed == 0 else "2")
    if candidate is None and program is None:
        env.update(REFERENCE_ENV)
    env.update(case.env)
    env = {k: v for k, v in env.items() if v is not None}
    if case.tree:
        for name in MARKER_FILES:
            (d / name).write_bytes(b"")
        for name in MARKER_DIRS:
            (d / name).mkdir(exist_ok=True)
    (d / "scripts").mkdir(exist_ok=True)
    for kind, choice in (("MAINTAINERS", case.maintainers), (".mailmap", case.mailmap),
                         (".get_maintainer.ignore", case.ignore)):
        data = resource(kind, choice, root)
        if data is not None:
            (d / kind).write_bytes(data)
    for rel, data in case.files.items():
        if Path(rel).is_absolute() or ".." in Path(rel).parts:
            raise ValueError(f"unsafe fixture path {rel!r}")
        path = d / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        if data is None:
            path.mkdir(exist_ok=True)
            continue
        data, mode = data if isinstance(data, tuple) else (data, 0o644)
        path.write_bytes(data)
        path.chmod(mode)
    if case.git is not None:
        seed_git(d, env, case.git)
    if case.hg is not None:
        seed_hg(d, env, case.hg)
    for rel, data in case.late.items():
        if Path(rel).is_absolute() or ".." in Path(rel).parts:
            raise ValueError(f"unsafe fixture path {rel!r}")
        (d / rel).parent.mkdir(parents=True, exist_ok=True)
        (d / rel).write_bytes(data)
    # Installed after seeding, so commit IDs never depend on which program
    # is under test. It stays untracked in Git fixtures.
    shutil.copyfile(program or candidate or root / PROG, d / PROG)
    (d / PROG).chmod(0o755)
    return env


def launching(start):
    """Call start(), retrying while the program is "text file busy". Each
    sandbox gets its own copy of the program, and a process forked by another
    worker thread can still hold that copy open for writing for a moment."""
    for attempt in range(20):
        try:
            return start()
        except OSError as exc:
            if exc.errno != errno.ETXTBSY or attempt == 19:
                raise
            time.sleep(0.05 * (attempt + 1))


def limited_run(argv, case, env, cwd):
    """Run a program that never exits: keep the first stderr_limit bytes of
    stderr, then kill it. Buffered stdout is lost in both programs."""
    proc = launching(lambda: subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.PIPE,
                                              stdout=subprocess.DEVNULL, stderr=subprocess.PIPE))
    proc.stdin.write(case.stdin)
    proc.stdin.close()
    err = b""
    try:
        while len(err) < case.stderr_limit:
            block = proc.stderr.read1(65536)
            if not block:
                break
            err += block
    finally:
        proc.kill()
        proc.wait()
        proc.stderr.close()
    return ("killed", b"", err[:case.stderr_limit])


def terminal_run(argv, case, env, cwd):
    """Run with stdin and/or stdout on a pseudo-terminal. Terminal output
    is read from the master side, so both programs see the same line
    discipline."""
    import errno as errno_mod
    import threading
    master, slave = os.openpty()
    chunks = []

    def reader():
        while True:
            try:
                block = os.read(master, 65536)
            except OSError as exc:
                if exc.errno == errno_mod.EIO:
                    return
                raise
            if not block:
                return
            chunks.append(block)

    thread = threading.Thread(target=reader)
    thread.start()
    try:
        proc = launching(lambda: subprocess.run(argv, cwd=cwd, env=env, timeout=case.timeout,
                              stdin=slave if case.tty_in else None,
                              input=None if case.tty_in else case.stdin,
                              stdout=slave if case.tty_out else subprocess.PIPE,
                              stderr=subprocess.PIPE))
    finally:
        os.close(slave)
        thread.join(timeout=case.timeout)
        os.close(master)
    stdout = b"".join(chunks) if case.tty_out else proc.stdout
    return (proc.returncode, stdout, proc.stderr)


def run(root, candidate, case, *, seed=0, parent=None, program=None):
    """Run one program in a fresh tree. Returns (exit, stdout, stderr, changes)."""
    with sandbox(parent) as d:
        env = prepare(root, candidate, case, d, seed=seed, program=program)
        # "{cwd}" in an argument becomes the sandbox path, which is the same
        # for both programs within one judgement.
        argv = [a.replace("{cwd}", str(d)) for a in case.argv]
        before = snapshot(d)
        try:
            if case.stderr_limit:
                result = limited_run([PROG, *argv], case, env, d)
            elif case.tty_in or case.tty_out:
                result = terminal_run([PROG, *argv], case, env, d)
            else:
                proc = launching(lambda: subprocess.run(
                    [PROG, *argv], input=case.stdin, capture_output=True,
                    cwd=d, env=env, timeout=case.timeout))
                result = (proc.returncode, proc.stdout, proc.stderr)
        except subprocess.TimeoutExpired:
            result = (-1, b"", b"timeout")
        after = snapshot(d)
        changes = {p: after.get(p) for p in sorted(before.keys() | after.keys())
                   if before.get(p) != after.get(p)}
        return (*result, changes)


def fingerprint(result):
    code, out, err, changes = result
    sha = lambda data: hashlib.sha256(data).hexdigest()
    return {"exit": code, "stdout_sha256": sha(out), "stderr_sha256": sha(err),
            "changed": {p: None if f is None else {"sha256": sha(f[0]), "mode": oct(f[1])}
                        for p, f in changes.items()}}


def show_diff(name, expected, actual):
    print("FAIL", name)
    if expected[0] != actual[0]:
        print("  exit", expected[0], "vs", actual[0])
    for stream, a, b in zip(("stdout", "stderr"), expected[1:3], actual[1:3]):
        if a != b:
            lines = [[repr(x) for x in s.splitlines(True)] for s in (a, b)]
            print("\n".join(difflib.unified_diff(*lines, "reference/" + stream,
                                                 "candidate/" + stream, lineterm=""))[:3000])
    if expected[3] != actual[3]:
        print("  file differences", fingerprint(expected)["changed"], fingerprint(actual)["changed"])


def judge(root, candidate, case):
    """Return (status, expected, actual). Without a candidate, check that
    Perl repeats itself. With one, require equality with the oracle; when
    the oracle differs from the seed-0 reference, also report whether some
    seed reproduces it (status "tie:N"), or "tie:?" if none of the 16 does."""
    with tempfile.TemporaryDirectory(prefix="get-maintainer-compare-") as parent:
        if candidate is None:
            expected = run(root, None, case, parent=parent)
            again = run(root, None, case, parent=parent)
            return ("match" if again == expected else "fail", expected, again)
        expected = run(root, None, case, parent=parent, program=oracle(root))
        actual = run(root, candidate, case, parent=parent)
        if actual != expected:
            return ("fail", expected, actual)
        if run(root, None, case, parent=parent) == expected:
            return ("match", expected, actual)
        for seed in SEEDS[1:]:
            if run(root, None, case, seed=seed, parent=parent) == expected:
                return (f"tie:{seed}", expected, actual)
        return ("tie:?", expected, actual)


def seed_variants(root, case):
    """Distinct reference results across SEEDS, keyed by fingerprint."""
    with tempfile.TemporaryDirectory(prefix="get-maintainer-seeds-") as parent:
        found = {}
        for seed in SEEDS:
            key = json.dumps(fingerprint(run(root, None, case, seed=seed, parent=parent)),
                             sort_keys=True)
            found.setdefault(key, seed)
        return sorted(found.values())


def save_failure(path, case, expected, actual):
    for role, result in (("oracle", expected), ("candidate", actual)):
        (path / role).mkdir(parents=True, exist_ok=True)
        (path / role / "exit").write_text(f"{result[0]}\n")
        (path / role / "stdout").write_bytes(result[1])
        (path / role / "stderr").write_bytes(result[2])
    (path / "argv.json").write_text(json.dumps(case.argv) + "\n")
    (path / "stdin").write_bytes(case.stdin)


def main():
    from cases import all_cases
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--linux", type=Path, required=True,
                        help="Linux tree or export with the pinned files")
    parser.add_argument("--candidate", type=Path,
                        help="binary to compare; default reruns Perl to test repeatability")
    parser.add_argument("--case", action="append", help="select cases by exact name")
    parser.add_argument("--skip", action="append", default=[],
                        help="leave out cases whose name matches this regular expression")
    parser.add_argument("--artifacts", type=Path,
                        help="directory for the outputs of failing cases")
    parser.add_argument("--record", type=Path,
                        help="write reference fingerprints and seed sensitivity as JSON")
    parser.add_argument("--jobs", type=int, default=8)
    args = parser.parse_args()
    verify(args.linux)
    cases = [c for c in all_cases() if (not args.case or c.name in args.case)
             and not any(re.search(pattern, c.name) for pattern in args.skip)]
    if not cases or len({c.name for c in cases}) != len(cases):
        parser.error("case selection is empty or has duplicate names")
    candidate = frozen(args.candidate.resolve()) if args.candidate else None
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        results = list(pool.map(lambda c: judge(args.linux, candidate, c), cases))
    failed = 0
    for case, (status, expected, actual) in zip(cases, results):
        if status == "fail":
            failed += 1
            show_diff(case.name, expected, actual)
            if args.artifacts:
                save_failure(args.artifacts / case.name, case, expected, actual)
        elif status.startswith("tie:"):
            seed = status[4:]
            how = f"upstream under PERL_HASH_SEED={seed}" if seed != "?" else "no seed of 16 reproduces it"
            print(f"MATCH {case.name} (oracle tie-break; {how})")
    if args.record:
        with ThreadPoolExecutor(max_workers=args.jobs) as pool:
            variants = list(pool.map(lambda c: seed_variants(args.linux, c), cases))
        record = {"pin": PIN, "seeds": len(SEEDS), "cases": {
            c.name: {**fingerprint(r[1]), "argv": c.argv,
                     "seed_variants": len(v), "seed_sensitive": len(v) > 1}
            for c, r, v in zip(cases, results, variants)}}
        args.record.write_text(json.dumps(record, indent=2) + "\n")
        sensitive = sum(len(v) > 1 for v in variants)
        print(f"recorded {len(cases)} cases, {sensitive} sensitive to Perl's hash seed")
    print(f"{len(cases) - failed}/{len(cases)} matched")
    return int(bool(failed))


if __name__ == "__main__":
    sys.exit(main())
