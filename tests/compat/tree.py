#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Compare the oracle (the pinned reference with deterministic tie-breaks)
and a candidate inside a full Linux checkout at the pin.

Both run as scripts/get_maintainer.pl from the tree root. The oracle is
installed in the tree for its phase and restored from Git afterwards; the
candidate gets the same argv[0] without touching any file. The checkout
must be clean and is verified unchanged at the end."""
from argparse import ArgumentParser
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

from compare import BLOBS, PIN, PROG, blob_id, fingerprint, frozen, oracle, show_diff


def git(tree, *args):
    return subprocess.run(["git", "-C", str(tree), *args], check=True, capture_output=True,
                          timeout=600).stdout


def check_tree(tree):
    if git(tree, "rev-parse", "HEAD").decode().strip() != PIN:
        raise SystemExit(f"{tree} must be checked out at {PIN}")
    for rel, expected in BLOBS.items():
        if blob_id((tree / rel).read_bytes()) != expected:
            raise SystemExit(f"{rel} differs from the pinned blob")
    status = git(tree, "status", "--porcelain", "--untracked-files=no")
    if status:
        raise SystemExit(f"{tree} has local changes:\n{status.decode()[:2000]}")


def spread(items, count):
    """A deterministic, evenly spaced sample."""
    if count <= 0:
        return []
    if count >= len(items):
        return items
    step = len(items) / count
    return [items[int(i * step)] for i in range(count)]


def pattern_files(tree, files):
    """For each F: and X: entry of MAINTAINERS, the first tracked file it
    matches (upstream's glob rewriting, without the directory test, which
    only adds a slash). Entries that match nothing are skipped."""
    chosen = []
    seen = set()
    for raw in (tree / "MAINTAINERS").read_text(errors="replace").splitlines():
        m = re.match(r"^([FX]):\s*(.*)", raw)
        if not m:
            continue
        value = m.group(2)
        rx = (value.replace(".", r"\.").replace("**", "\0").replace("*", ".*")
              .replace("?", ".").replace("\0", "(?:.*)"))
        if (tree / rx).is_dir() and not rx.endswith("/"):
            rx += "/"
        try:
            compiled = re.compile("^" + rx)
        except re.error:
            continue
        for f in files:
            if compiled.match(f) and (rx.endswith("/") or "(?:" in rx
                                      or f.count("/") == rx.count("/")):
                if f not in seen:
                    seen.add(f)
                    chosen.append(f)
                break
    return chosen


def cases(tree, args):
    files = sorted(git(tree, "ls-files").decode().splitlines())
    out = []
    if args.per_pattern:
        for f in pattern_files(tree, files):
            out.append((f"pattern-{f}", ["--nogit-fallback", "-f", f], b""))
    for f in spread(files, args.files):
        out.append((f"file-{f}", ["--nogit-fallback", "-f", f], b""))
    # Names the shell would split: the port splits them the same way.
    for f in [f for f in files if any(c.isspace() for c in f)]:
        out.append((f"spaced-{f}", ["-f", f], b""))
        out.append((f"spaced-git-{f}", ["--git", "-f", f], b""))
    for f in spread(files[7::13], args.files // 6):
        out.append((f"sections-{f}", ["--sections", "-f", f], b""))
    for f in spread(files[3::11], args.files // 6):
        out.append((f"json-{f}", ["--json", "--roles", "--scm", "--status", "--subsystem",
                                  "--web", "--bug", "--nogit-fallback", "-f", f], b""))
    for f in spread(files[5::17], args.git_files):
        out.append((f"default-{f}", ["-f", f], b""))
    for f in spread(files[1::19], args.git_files):
        out.append((f"git-{f}", ["--git", "--nogit-fallback", "-f", f], b""))
    if args.history:
        rows = [line.split("\t") for line in Path(args.history).read_text().splitlines()[1:]]
        load = (lambda sha: from_api(args.history_cache, sha)) if args.history_cache else \
            (lambda sha: git(tree, "format-patch", "-M", "--stdout", "-1", sha))
        for _, sha, *_ in spread(rows, args.patches):
            out.append((f"patch-{sha[:12]}", ["--nogit-fallback"], load(sha)))
        for _, sha, *_ in spread(rows[3::7], args.patches // 10):
            out.append((f"patch-json-{sha[:12]}", ["--nogit-fallback", "--json", "--scm", "--status",
                                                   "--subsystem", "--web", "--bug"], load(sha)))
    out.append(("self-test-sections", ["--self-test=sections"], b""))
    if args.patterns:
        out.append(("self-test-patterns", ["--self-test=patterns"], b""))
    return out


def from_api(cache, sha):
    """A mail envelope from a cached GitHub commit record (sha, message,
    files with unified hunks)."""
    row = json.loads((cache / f"{sha}.json").read_text())
    if row["sha"] != sha or not row["files"]:
        raise ValueError(f"invalid history record {sha}")
    subject, _, log = row["message"].partition("\n")
    text = f"Subject: [PATCH] {subject}\n\n{log.strip()}\n---\n"
    for change in row["files"]:
        name = change["filename"]
        if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.+/-]*", name) or ".." in name:
            raise ValueError("unexpected path in exported patch")
        hunks = change.get("patch", "")
        text += f"diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n{hunks}"
        if not text.endswith("\n"):
            text += "\n"
    return text.encode()


def execute(tree, executable, case, env, timeout):
    name, argv, data = case
    try:
        proc = subprocess.run([PROG, *argv], executable=executable, cwd=tree, env=env,
                              input=data, capture_output=True, timeout=timeout)
        return (proc.returncode, proc.stdout, proc.stderr)
    except subprocess.TimeoutExpired:
        return (-1, b"", b"timeout")


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--tree", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--references", type=Path, default=Path("target/linux"),
                        help="export holding the pinned reference (for the oracle)")
    parser.add_argument("--files", type=int, default=3000)
    parser.add_argument("--git-files", type=int, default=30)
    parser.add_argument("--history", type=Path, help="TSV manifest of commits (split, sha, ...)")
    parser.add_argument("--history-cache", type=Path,
                        help="directory of cached commit records (sha.json) used instead of git format-patch")
    parser.add_argument("--patches", type=int, default=300)
    parser.add_argument("--patterns", action="store_true", help="also run the slow patterns self-test")
    parser.add_argument("--per-pattern", action="store_true",
                        help="add one file for each F: and X: entry of MAINTAINERS")
    parser.add_argument("--only", help="run only cases whose name matches this regular expression")
    parser.add_argument("--jobs", type=int, default=8)
    parser.add_argument("--timeout", type=int, default=600)
    parser.add_argument("--artifacts", type=Path, default=Path("target/tree"))
    args = parser.parse_args()
    tree = args.tree.resolve()
    candidate = frozen(args.candidate.resolve())
    check_tree(tree)
    all_cases = cases(tree, args)
    if args.only:
        all_cases = [c for c in all_cases if re.search(args.only, c[0])]
    print(f"{len(all_cases)} cases", flush=True)
    script = tree / PROG
    with TemporaryDirectory(prefix="get-maintainer-tree-") as tmp:
        home = Path(tmp, "home")
        home.mkdir()
        env = dict(PATH=os.environ["PATH"], HOME=str(home), LC_ALL="C", TZ="UTC",
                   GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="/dev/null",
                   PERL_HASH_SEED="0", PERL_PERTURB_KEYS="0")
        try:
            shutil.copyfile(oracle(args.references), script)
            script.chmod(0o755)
            with ThreadPoolExecutor(max_workers=args.jobs) as pool:
                expected = list(pool.map(lambda c: execute(tree, None, c, env, args.timeout), all_cases))
        finally:
            git(tree, "checkout", "--", PROG)
        with ThreadPoolExecutor(max_workers=args.jobs) as pool:
            actual = list(pool.map(lambda c: execute(tree, str(candidate), c, env, args.timeout), all_cases))
        check_tree(tree)
    failed = 0
    results = {}
    args.artifacts.mkdir(parents=True, exist_ok=True)
    for (name, argv, data), a, b in zip(all_cases, expected, actual):
        passed = a == b and a[0] >= 0 and b"panicked at" not in b[2]
        results[name] = {"argv": argv, "passed": passed, "reference": fingerprint((*a, {}))}
        if not passed:
            failed += 1
            show_diff(name, (*a, {}), (*b, {}))
            path = args.artifacts / name.replace("/", "_")
            for role, r in (("oracle", a), ("candidate", b)):
                (path / role).mkdir(parents=True, exist_ok=True)
                (path / role / "stdout").write_bytes(r[1])
                (path / role / "stderr").write_bytes(r[2])
                (path / role / "exit").write_text(f"{r[0]}\n")
            (path / "stdin").write_bytes(data)
            (path / "argv.json").write_text(json.dumps(argv) + "\n")
    (args.artifacts / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    print(f"{len(all_cases) - failed}/{len(all_cases)} matched")
    return int(bool(failed))


if __name__ == "__main__":
    sys.exit(main())
