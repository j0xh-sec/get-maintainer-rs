# SPDX-License-Identifier: GPL-2.0-only
"""Starter differential cases. Each case is deliberately small; together they
touch every option declaration, MAINTAINERS entry type and input mode that
can run offline."""
from pathlib import Path
import shutil

from compare import Case

FIXTURES = Path(__file__).resolve().parent / "fixtures"
# 30 lines of 40 bytes: anything after this starts in the second 1024-byte
# read, where Perl adds "<$handle> line N" to decode warnings.
PAD = b"".join(b"# padding line %02d to fill the buffer\n" % i for i in range(30))

CORE = "drivers/demo/core.c"
SOURCES = {
    CORE: b"int demo_magic;\n/* Contact: Pat Source <pat@example.org> */\n",
    "drivers/demo/net/eth.c": b"int eth;\n",
    "drivers/demo/excluded/skip.c": b"int skip;\n",
    "drivers/demo/odd1.c": b"int odd;\n",
    "drivers/other/demo_net_phy.c": b"int phy;\n",
    "drivers/orphan/o.c": b"int o;\n",
    "drivers/old/legacy.c": b"int legacy;\n",
    "drivers/tie/t.c": b"int t;\n",
    "tools/a/b/demo.c": b"int tool;\n",
    "lib/demo/m.c": b"int m;\n",
    "fs/demofs/super.c": b"int super;\n",
    "include/linux/demo.h": b"#define DEMO 1\n",
    "kernel/nomatch.c": b"int nomatch;\n",
    "Documentation/process/demo.rst": b"Demo\n",
}


def patch(path, added, subject="demo: Change", extra=b""):
    return (b"From 0123456789abcdef0123456789abcdef01234567 Mon Sep 17 00:00:00 2001\n"
            b"From: J Doe <j@example.org>\nSubject: [PATCH] " + subject.encode() + b"\n\n"
            + extra + b"Signed-off-by: J Doe <j@example.org>\n---\n"
            b"diff --git a/" + path.encode() + b" b/" + path.encode() + b"\n"
            b"--- a/" + path.encode() + b"\n+++ b/" + path.encode() + b"\n"
            b"@@ -1,1 +1,2 @@\n int a;\n+" + added + b"\n")


PATCH_CORE = patch(CORE, b"int extra;", extra=b"Fixes: 0123456789ab (\"demo: Old\")\n")
PATCH_KEYWORD = patch("kernel/nomatch.c", b"int demo_magic_user;", subject="kernel: Use demo")
PATCH_KEYWORD_STRICT = patch("kernel/nomatch.c", b"call(demo_magic);", subject="kernel: Use demo")
PATCH_MULTI = patch("drivers/tie/t.c", b"int x;") + patch("fs/demofs/super.c", b"int y;")
PATCH_RENAME = (b"Subject: [PATCH] demo: Move\n\n---\n"
                b"diff --git a/drivers/old/legacy.c b/drivers/demo/legacy.c\n"
                b"similarity index 100%\nrename from drivers/old/legacy.c\n"
                b"rename to drivers/demo/legacy.c\n"
                b"diff --git a/lib/demo/m.c b/lib/demo/m.c\n old mode 100644\n"
                b" mode change 100644 => 100755 lib/demo/m.c\n")
PATCH_BAD_UTF8 = patch(CORE, b"/* caf\xe9 \xff */")
PATCH_BLAME = (b"Subject: [PATCH] demo: Tweak\n\n---\n"
               b"--- a/drivers/demo/core.c\n+++ b/drivers/demo/core.c\n"
               b"@@ -1,3 +1,3 @@\n int demo_magic;\n-int v2;\n+int v3;\n")

# Self-test findings: duplicate header, sections without F: or status,
# patterns matching nothing, and a misordered entry.
BROKEN = (b"List of maintainers\n\nDEMO CORE\nM:\tAlice Example <alice@example.org>\n"
          b"S:\tMaintained\nF:\tdrivers/demo/\n\nDEMO CORE\nM:\tAlice Example <alice@example.org>\n"
          b"F:\tdrivers/demo/\n\nNO FILES\nM:\tBob Reviewer <bob@example.org>\nS:\tMaintained\n\n"
          b"MISSING\nM:\tCarol Net <carol@example.org>\nS:\tMaintained\nF:\tdrivers/nowhere/\n"
          b"F:\tdrivers/demo/*.nothing\n\nTHE REST\nM:\tLinus Torvalds <torvalds@linux-foundation.org>\n"
          b"S:\tBuried alive in reporters\nF:\t*\nF:\t*/\n")

# Self-test of SCM and links without the network: the sandbox itself is a
# Git repository, and port 9 on localhost refuses connections.
SCM = (b"List of maintainers\n\nDEMO SCM\nM:\tAlice Example <alice@example.org>\nS:\tMaintained\n"
       b"F:\tdrivers/demo/\nT:\tgit .\nT:\tgit ./absent-repo master\nT:\tcvs something\n"
       b"T:\tgit .\nW:\thttp://127.0.0.1:9/demo\nB:\thttp://127.0.0.1:9/demo\nQ:\tftp://ignored\n")

# Deterministic history for the VCS features. Dates are set by seed_git.
COMMITS = [
    {"author": "Ann Dev <ann@example.org>", "files": {CORE: SOURCES[CORE] + b"int v1;\n"},
     "message": "demo: First\n\nSigned-off-by: Ann Dev <ann@example.org>\n"
                "Acked-by: Alice Example <alice@example.org>\n"},
    {"author": "Ben Dev <ben@example.org>", "files": {CORE: SOURCES[CORE] + b"int v2;\n"},
     "message": "demo: Second\n\nSigned-off-by: Ben Dev <ben@example.org>\n"
                "Reviewed-by: Bob Reviewer <bob@example.org>\n"
                "Tested-by: Tess Tester <tess@example.org>\n"},
    {"author": "Ann Dev <ann@example.org>", "files": {"drivers/orphan/o.c": b"int o2;\n"},
     "message": "orphan: Touch\n\nSigned-off-by: Ann Dev <ann@example.org>\n"},
    {"author": "Old Name <old@example.org>", "files": {"drivers/orphan/o.c": b"int o3;\n"},
     "message": "orphan: Again\n\nSigned-off-by: Old Name <old@example.org>\n"
                "Signed-off-by: Linus Torvalds <torvalds@linux-foundation.org>\n"},
]


# Byte patterns for Encode's tokenizer: overlongs, surrogates,
# noncharacters, values above U+10FFFF, Perl's 5- to 13-byte extended
# forms, lone continuation bytes and truncated sequences.
PROBES = [(p.hex(), p) for p in [
    b"\xc0\x80", b"\xc1\xbf", b"\xc2", b"\xc2A", b"\xe0\x80\x80", b"\xe0\xa0", b"\xed\xa0\x80",
    b"\xed\xbf\xbf", b"\xef\xbf\xbe", b"\xef\xbf\xbf", b"\xef\xb7\x90", b"\xf0\x80\x80\x80",
    b"\xf0\x9f\x98", b"\xf4\x8f\xbf\xbf", b"\xf4\x90\x80\x80", b"\xf5\x80\x80\x80",
    b"\xf7\xbf\xbf\xbf", b"\xf8\x88\x80\x80\x80", b"\xfb\xbf\xbf\xbf\xbf",
    b"\xfc\x84\x80\x80\x80\x80", b"\xfd\xbf\xbf\xbf\xbf\xbf", b"\xfe" + b"\x80" * 6,
    b"\xff" + b"\x80" * 12, b"\xff", b"\x80", b"\xbf\xbf", b"\xf0\x9f\x98\x80",
    b"\xf3\xbf\xbf\xbf", b"\xf4\x8f\xbf\xbe", b"\xe9\n",
]]


def probe(pattern, where):
    """A patch on stdin with the pattern in the middle of the first buffer,
    at the very end of input, or starting at byte 1022 or 1023."""
    head = patch(CORE, b"int x;")
    if where == "mid":
        return head + b"+" + pattern + b"Z\n"
    if where == "end":
        return head + b"+x" + pattern
    start = int(where[2:])
    pad = b""
    while len(head) + len(pad) + 41 <= start:
        pad += b"+" + b"p" * 39 + b"\n"
    fill = start - len(head) - len(pad) - 1
    tail = b"".join(b"+%04d tail line after the buffer edge\n" % i for i in range(40))
    return head + pad + b"+" + b"q" * fill + pattern + b"Z\n" + tail


# A value for each option that takes one, for the every-spelling cases.
OPTION_VALUES = {
    "email_git_min_signatures": "1", "email_git_max_maintainers": "2", "email_git_min_percent": "10",
    "email_git_since": "2-years-ago", "email_hg_since": "-730", "output_separator": " | ",
    "letters": "MRL", "pattern_depth": "1", "maintainer_path": "MAINTAINERS",
}


def spelling_cases(core):
    """Every name of every option (long and short dash forms), and both
    negation forms of every negatable option, on a Git fixture."""
    import json
    inventory = json.loads((Path(__file__).resolve().parent / "inventory.json").read_text())
    out = []
    for option in inventory["options"]:
        var, value = option["variable"], OPTION_VALUES.get(option["variable"])
        for name in option["names"]:
            if var in ("help", "version"):
                argv = [f"--{name}"]
            elif var == "self_test":
                argv = [f"--{name}"]
            elif value is not None:
                argv = [f"--{name}={value}", "-f", core]
            else:
                argv = [f"-{name}" if len(name) == 1 else f"--{name}", "-f", core]
            stdin = b"y\n" if var == "interactive" else b""
            out.append(case(f"spelling-{name}", argv, git=COMMITS, stdin=stdin))
        if option["negatable"]:
            for name in option["names"]:
                for form in (f"--no{name}", f"--no-{name}"):
                    out.append(case(f"negation-{form[2:]}", [form, "-f", core], git=COMMITS))
    return out


def case(name, argv, **kw):
    kw["files"] = {**SOURCES, **kw.get("files", {})}
    return Case(name, list(argv), **kw)


def all_cases():
    f = ["-f", CORE]
    yield from [
        # Command line and early exits
        case("help", ["--help"]),
        case("usage-alias", ["--usage"]),
        case("version", ["--version"]),
        case("version-short", ["-v"]),
        case("unknown-option", ["--bogus", *f]),
        case("no-auto-abbrev", ["--versio"]),
        case("negated-value-option", ["--nojson", "--noweb", *f]),
        case("integer-invalid", ["--pattern-depth=x", *f]),
        case("self-test-mixed", ["--self-test", *f]),
        case("no-email-selection", ["--nom", "--nor", "--nol", *f]),
        case("no-output-selection", ["--noemail", *f]),
        case("not-kernel-tree", ["-f", "x.c"], tree=False, files={"x.c": b"int x;\n"}),
        case("no-tree-flag", ["--no-tree", *f], tree=False),
        case("missing-maintainers-tree", f, maintainers=None),
        case("missing-maintainers-no-tree", ["--no-tree", *f], maintainers=None),
        case("file-not-found", ["-f", "missing.c"]),
        case("directory-argument", ["-f", "drivers/demo"]),
        case("dash-argument", ["-"], stdin=PATCH_CORE),
        # MAINTAINERS matching in file mode
        case("file-core", f),
        case("file-excluded", ["-f", "drivers/demo/excluded/skip.c"]),
        case("file-net-supported", ["-f", "drivers/demo/net/eth.c"]),
        case("file-name-regex", ["-f", "drivers/other/demo_net_phy.c"]),
        case("file-glob", ["-f", "drivers/demo/odd1.c"]),
        case("file-orphan", ["-f", "drivers/orphan/o.c"]),
        case("file-obsolete", ["-f", "drivers/old/legacy.c"]),
        case("file-equal-depth", ["-f", "drivers/tie/t.c"]),
        case("file-globstar", ["-f", "tools/a/b/demo.c"]),
        case("file-the-rest", ["-f", "kernel/nomatch.c"]),
        case("file-utf8-name", ["-f", "fs/demofs/super.c"]),
        case("file-mailmap", ["-f", "lib/demo/m.c"]),
        case("file-nomailmap", ["--nomailmap", "-f", "lib/demo/m.c"]),
        case("file-duplicates", ["-f", "include/linux/demo.h"]),
        case("no-remove-duplicates", ["--no-remove-duplicates", "-f", "include/linux/demo.h"]),
        case("ignore-list-absent", ["-f", "include/linux/demo.h"], ignore=None),
        case("multiple-files", ["-f", CORE, "fs/demofs/super.c"]),
        case("absolute-path", ["-f", "./drivers/demo/../demo/core.c"]),
        # Output selection and formatting
        case("roles", ["--roles", *f]),
        case("norolestats", ["--norolestats", *f]),
        case("separator", ["--separator", " ; ", *f]),
        case("nomultiline", ["--nomultiline", *f]),
        case("no-names", ["--non", *f]),
        case("maintainers-only", ["--nor", "--nol", *f]),
        case("reviewers-only", ["--nom", "--nol", *f]),
        case("subscriber-lists", ["-s", "-f", "drivers/demo/odd1.c"]),
        case("nomoderated", ["--nomoderated", "-f", "drivers/demo/net/eth.c"]),
        case("all-categories", ["--scm", "--web", "--bug", "--status", "--subsystem", *f]),
        case("substatus", ["--substatus", "--roles", *f]),
        case("sections", ["--sections", *f]),
        case("letters", ["--letters=MRF", *f]),
        case("pattern-depth", ["--pattern-depth=1", "-f", "drivers/demo/net/eth.c"]),
        case("keywords-in-file", ["--kf", "-f", "kernel/nomatch.c"],
             files={"kernel/nomatch.c": b"int demo_magic;\n"}),
        case("file-emails", ["--fe", *f]),
        case("json", ["--json", *f]),
        case("json-all", ["--json", "--roles", "--scm", "--status", "--subsystem", "--web", "--bug", *f]),
        case("json-utf8-name", ["--json", "-f", "fs/demofs/super.c"]),
        # Patch input
        case("patch-stdin", [], stdin=PATCH_CORE),
        case("patch-file", ["core.patch"], files={"core.patch": PATCH_CORE}),
        case("patch-nofixes", ["--nofixes"], stdin=PATCH_CORE),
        case("patch-keyword", [], stdin=PATCH_KEYWORD_STRICT),
        case("patch-keyword-partial", [], stdin=PATCH_KEYWORD),
        case("patch-nokeywords", ["--nok"], stdin=PATCH_KEYWORD_STRICT),
        case("patch-multi", [], stdin=PATCH_MULTI),
        case("patch-rename-mode", [], stdin=PATCH_RENAME),
        case("patch-invalid-utf8", [], stdin=PATCH_BAD_UTF8),
        case("not-a-patch", ["notes.txt"], files={"notes.txt": b"plain notes\n"}),
        # Configuration and environment
        case("conf-cwd", f, files={".get_maintainer.conf": b"--roles\n--nol # lists off\n  # note\n"}),
        case("conf-home", f, files={"home/.get_maintainer.conf": b"--nor\n"}),
        case("conf-scripts", f, files={".scripts/.get_maintainer.conf": b"--json\n"}),
        case("conf-invalid", f, files={".get_maintainer.conf": b"--no-such-option\n"}),
        case("home-unset", f, env={"HOME": None}),
        case("path-unset", f, env={"PATH": None}),
        case("mpath-directory", ["--mpath", "maint", *f], files={
            "maint/core": b"DEMO SPLIT\nM:\tSplit Person <split@example.org>\nS:\tMaintained\nF:\tdrivers/demo/\n",
            "maint/.hidden": b"HIDDEN\nM:\tNobody <nobody@example.org>\nF:\t*\n"}),
        case("mpath-file", ["--mpath", "alt/MAINTAINERS", *f], files={
            "alt/MAINTAINERS": b"ALT\nM:\tAlt Person <alt@example.org>\nS:\tMaintained\nF:\tdrivers/\n"}),
        case("mpath-missing", ["--mpath", "absent", *f]),
        case("mpath-tilde", ["--mpath", "~/M", *f], files={
            "home/M": b"HOME\nM:\tHome Person <home@example.org>\nS:\tMaintained\nF:\tdrivers/\n"}),
        case("find-maintainer-files", ["--find-maintainer-files", "--mpath", ".", *f], files={
            "drivers/demo/MAINTAINERS": b"NESTED\nM:\tNested Person <nested@example.org>\nS:\tMaintained\nF:\tdrivers/demo/\n"}),
        # Version control
        case("git-signers", ["--git", *f], git=COMMITS),
        case("git-fallback", ["-f", "drivers/orphan/o.c"], git=COMMITS),
        case("git-nofallback", ["--nogit-fallback", "-f", "drivers/orphan/o.c"], git=COMMITS),
        case("git-min-signatures", ["--git", "--git-min-signatures=2", *f], git=COMMITS),
        case("git-max-maintainers", ["--git", "--git-max-maintainers=1", *f], git=COMMITS),
        case("git-min-percent", ["--git", "--git-min-percent=60", *f], git=COMMITS),
        case("git-all-signature-types", ["--git", "--git-all-signature-types", *f], git=COMMITS),
        case("git-chief-penguins", ["--git", "--git-chief-penguins", "-f", "drivers/orphan/o.c"], git=COMMITS),
        case("git-since", ["--git", "--git-since=1-hour-ago", *f], git=COMMITS),
        case("git-norolestats", ["--git", "--norolestats", *f], git=COMMITS),
        case("git-blame", ["--git-blame", "blame.patch"], git=COMMITS, files={"blame.patch": PATCH_BLAME}),
        case("git-no-signers", ["-f", "unsigned.c"], git=COMMITS, files={"unsigned.c": b"int u;\n"}),
        case("git-untracked-file", ["-f", "untracked.c"], git=COMMITS, late={"untracked.c": b"int u;\n"}),
        case("git-tracked-without-f", [CORE], git=COMMITS),
        case("self-test-sections", ["--self-test=sections"], git=[]),
        case("self-test-patterns", ["--self-test=patterns"], git=[]),
        case("self-test-broken-sections", ["--self-test=sections"], git=[], files={"MAINTAINERS": BROKEN}),
        case("self-test-broken-patterns", ["--self-test=patterns"], git=[], files={"MAINTAINERS": BROKEN}),
        # Terminals (pseudo-terminal on stdin and/or stdout)
        case("tty-no-arguments", [], tty_in=True),
        case("tty-in-file", f, tty_in=True),
        case("tty-in-no-email-option", ["--nom", "--nor", "--nol", *f], tty_in=True),
        case("tty-in-missing-option", ["--noemail", *f], tty_in=True),
        case("tty-out-substatus", ["-f", "drivers/demo/odd1.c"], tty_out=True),
        case("tty-out-nosubstatus", ["--nosubstatus", "-f", "drivers/demo/odd1.c"], tty_out=True),
        case("tty-out-norolestats", ["--norolestats", "-f", "drivers/demo/odd1.c"], tty_out=True),
        case("tty-both-json", ["--json", *f], tty_in=True, tty_out=True),
        case("tty-both-not-tree", ["-f", "x.c"], tree=False, files={"x.c": b"int x;\n"}, tty_in=True, tty_out=True),
        # Interactive menu (choices on stdin)
        case("interactive-approve", ["-i", *f], stdin=b"y\n"),
        case("interactive-toggle", ["-i", *f], stdin=b"1\n2 3\ny\n"),
        case("interactive-invalid", ["-i", *f], stdin=b"zz\n1\ny\n"),
        case("interactive-options", ["-i", *f], stdin=b"o\ny\n"),
        case("interactive-help", ["-i", *f], stdin=b"h,?\ny\n"),
        case("interactive-list-toggles", ["-i", *f], stdin=b"tm\ntl\nts\ntg\nt\n*\n^\n0\ny\n"),
        case("interactive-git", ["-i", "--git", *f], git=COMMITS, stdin=b"a1,s1\na*\ns^\no\nc2\ny\n"),
        case("interactive-knobs", ["-i", "--git", *f], git=COMMITS, stdin=b"%50\nx1\nd1-month-ago\ny\n"),
        case("interactive-mailmap", ["-i", "-f", "lib/demo/m.c"], stdin=b"m\ny\n"),
        case("interactive-toggles-rerun", ["-i", *f], stdin=b"f\nr\nk\np1\ngf\ny\n"),
        case("interactive-utf8-line2", ["-i", *f], stdin=b"1\n\xe9\ny\n"),
        case("interactive-utf8-later", ["-i", *f], stdin=b"zz\n" * 400 + b"\xe9\n" + b"y\n"),
        case("interactive-eof-after-lines", ["-i", *f], stdin=b"1\n2\n", stderr_limit=20000),
        case("interactive-eof-empty", ["-i", *f], stdin=b"", stderr_limit=20000),
        case("interactive-eof-partial", ["-i", *f], stdin=b"1\nzz", stderr_limit=20000),
        case("interactive-blame", ["-i", "--git-blame", *f], git=COMMITS, stdin=b"bs\nb\ny\n"),
        # Option parser details
        case("opt-caseless-long", ["--ROLES", *f]),
        case("opt-caseless-short", ["-F", CORE]),
        case("opt-single-dash-long", ["-roles", *f]),
        case("opt-plus-prefix", ["+roles", *f]),
        case("opt-no-dash-negation", ["--no-roles", "--norolestats", *f]),
        case("opt-double-dash", ["-f", "--", CORE]),
        case("opt-after-file", ["-f", CORE, "--json"]),
        case("opt-separator-dashed", ["--separator", "--json", *f]),
        case("opt-separator-doubledash", [*f, "--separator", "--"]),
        case("opt-separator-missing", [*f, "--separator"]),
        case("opt-int-space", ["--pattern-depth", "1", "-f", "drivers/demo/net/eth.c"]),
        case("opt-int-plus", ["--pattern-depth=+1", "-f", "drivers/demo/net/eth.c"]),
        case("opt-int-negative", ["--pattern-depth=-1", "-f", "drivers/demo/net/eth.c"]),
        case("opt-int-next-invalid", ["--pattern-depth", "x", *f]),
        case("opt-int-empty", ["--pattern-depth=", *f]),
        case("opt-bool-with-value", ["--roles=1", *f]),
        case("opt-alias-with-value", ["--KF=1", "--noRoles=1", *f]),
        case("opt-unknown-cases", ["--BoGuS", "--no-bogus", "--nof", *f]),
        case("opt-letters-empty", ["--letters=", *f]),
        case("opt-version-and-help", ["--version", "--help"]),
        case("opt-help-values", ["--git-min-signatures=+3", "--git-since=2-years-ago", "--nok", "--help"]),
        case("opt-empty-argument", ["-f", ""]),
        case("opt-git-without-vcs", ["--git", *f]),
        case("opt-hg-since", ["--hg-since=-30", "--git", *f], git=COMMITS),
        # Inputs
        case("input-patch-missing", ["missing.patch"]),
        case("input-patch-directory", ["drivers/demo"]),
        case("input-mpath-empty-dir", ["--mpath", "emptydir", *f], files={"emptydir": None}),
        case("input-dotdot", ["-f", "drivers/demo/../demo/net/eth.c"]),
        case("input-slashes", ["-f", ".//drivers//demo/./core.c"]),
        case("input-trailing-dot", ["-f", "drivers/demo/."]),
        case("input-dir-dotdot", ["-f", "drivers/demo/net/.."]),
        case("input-dot-only", ["-f", "."]),
        case("input-dot-slash", ["-f", "./"]),
        case("input-leading-dotdot", ["-f", "../x.c"]),
        case("input-double-slash-abs", ["-f", "//etc//hostname"]),
        case("input-root-dotdot", ["-f", "/../etc/hostname"]),
        case("input-dir-no-slash", ["--sections", "-f", "drivers/demo"]),
        case("input-file-slash", ["-f", "drivers/demo/core.c/"]),
        case("input-absolute", ["-f", "{cwd}/drivers/demo/core.c"]),
        case("input-absolute-dir", ["--sections", "-f", "{cwd}/drivers/demo"]),
        case("input-absolute-patch", ["{cwd}/p.patch"], files={"p.patch": PATCH_CORE}),
        case("input-absolute-dotdot", ["-f", "{cwd}/drivers/../drivers/demo/core.c"]),
        case("input-two-patches", ["a.patch", "b.patch"], files={"a.patch": PATCH_MULTI, "b.patch": PATCH_CORE}),
        case("input-patch-and-file", ["-f", CORE, "lib/demo/m.c"]),
        case("input-yaml-emails", ["-f", "Documentation/devicetree/bindings/demo.yaml"], files={
            "Documentation/devicetree/bindings/demo.yaml": b"maintainers:\n  - Yamal Person <yamal@example.org>\n  - (other@example.org)\n"}),
        case("input-file-emails-names", ["--fe", "-f", "kernel/emails.c"], files={
            "kernel/emails.c": b"/* J. R. R. Tolkien <jrr@example.org>, A B C D <abcd@example.org>,\n"
                               b" Mr. Smith <smith@example.org> 'Quote' <q@example.org> plain@example.org */\n"}),
        case("input-find-nested", ["--find-maintainer-files", "--mpath", "nest", *f], files={
            "nest/MAINTAINERS": b"TOP\nM:\tTop <top@example.org>\nS:\tMaintained\nF:\tdrivers/\n",
            "nest/a/MAINTAINERS": b"NEST A\nM:\tNa <na@example.org>\nS:\tMaintained\nF:\tdrivers/demo/\n",
            "nest/b/c/MAINTAINERS": b"NEST C\nM:\tNc <nc@example.org>\nS:\tMaintained\nF:\tdrivers/demo/core.c\n",
            "nest/.git/MAINTAINERS": b"HIDDEN\nM:\tH <h@example.org>\nF:\t*\n"}),
        # Malformed UTF-8
        case("utf8-first-chunk", [], stdin=patch(CORE, b"int x; /* \xe9 */")),
        case("utf8-later-chunk", [], stdin=b"".join(b"line %d\n" % i for i in range(400)) + patch(CORE, b"/* \xe9 */")),
        case("utf8-tokens", [], stdin=patch(CORE, b"/* \xc0\xaf \xed\xa0\x80 \xef\xbf\xbf \xf4\x90\x80\x80 \xff\xfe \x80 */")),
        case("utf8-truncated-end", [], stdin=patch(CORE, b"int x;") + b"\xe2\x82"),
        case("utf8-in-file-keywords", ["--kf", "-f", "kernel/bad.c"], files={"kernel/bad.c": b"demo_magic \xff\n"}),
        # Malformed UTF-8 byte patterns at each buffer position
        *[case(f"utf8-probe-{name}-{where}", [], stdin=probe(pattern, where))
          for name, pattern in PROBES for where in ("mid", "end", "at1022", "at1023")],
        # Decode warnings from each reader, in the first and a later read
        *[case(f"utf8-{name}-{where}", argv, files={path: make(where)}) for name, argv, path, make in [
            ("maintainers", f, "MAINTAINERS", lambda w: (
                b"\xe9 preamble\n" + (FIXTURES / "MAINTAINERS").read_bytes() if w == "first" else
                (FIXTURES / "MAINTAINERS").read_bytes() + b"\nBAD\nM:\tB\xe9d <bad@example.org>\nS:\tMaintained\nF:\tnone/\n")),
            ("mailmap", ["-f", "lib/demo/m.c"], ".mailmap", lambda w: (
                (b"" if w == "first" else PAD) + b"# \xe9\n" + (FIXTURES / "mailmap").read_bytes())),
            ("ignore", f, ".get_maintainer.ignore", lambda w: (
                (b"" if w == "first" else PAD) + b"# \xe9\n" + (FIXTURES / "get_maintainer.ignore").read_bytes())),
            ("conf", f, ".get_maintainer.conf", lambda w: (
                (b"" if w == "first" else PAD) + b"# \xe9\n--roles\n")),
            ("file-emails", ["--fe", "-f", "kernel/big.c"], "kernel/big.c", lambda w: (
                (b"" if w == "first" else PAD) + b"/* \xe9 Big Person <big@example.org> */\n")),
            ("keywords-in-file", ["--kf", "-f", "kernel/big.c"], "kernel/big.c", lambda w: (
                (b"" if w == "first" else PAD) + b"/* \xe9 */ demo_magic\n")),
        ] for where in ("first", "later")],
        # Self-test against a local repository and a closed port
        case("self-test-scm", ["--self-test=scm"], git=[], files={"MAINTAINERS": SCM}),
        case("self-test-links", ["--self-test=links"], git=[], files={"MAINTAINERS": SCM}),
        case("self-test-all-local", ["--self-test"], git=[], files={"MAINTAINERS": SCM}),
        case("self-test-no-vcs", ["--self-test=patterns"]),
        # Mercurial, when hg is installed (otherwise these are not generated)
        *([] if shutil.which("hg") is None else [
            case("hg-signers", ["--git", *f], hg=COMMITS),
            case("hg-fallback", f, hg=COMMITS),
            case("hg-orphan", ["-f", "drivers/orphan/o.c"], hg=COMMITS),
            case("hg-all-signature-types", ["--git", "--git-all-signature-types", *f], hg=COMMITS),
            case("hg-since", ["--git", "--hg-since=-1", *f], hg=COMMITS),
            case("hg-blame", ["--git-blame", *f], hg=COMMITS),
            case("hg-blame-signatures", ["--git-blame", "--git-blame-signatures", *f], hg=COMMITS),
            case("hg-patch-blame", ["--git-blame"], hg=COMMITS, stdin=PATCH_CORE),
            case("hg-untracked", ["-f", "drivers/demo/new.c"], hg=COMMITS,
                 late={"drivers/demo/new.c": b"int n;\n"}),
            case("hg-untracked-patch", ["drivers/demo/new.c"], hg=COMMITS,
                 late={"drivers/demo/new.c": b"int n;\n"}),
            case("hg-self-test-patterns", ["--self-test=patterns"], hg=COMMITS),
            case("hg-interactive", ["-i", "--git", *f], hg=COMMITS, stdin=b"d1-month-ago\no\ny\n"),
            case("hg-rolestats-off", ["--git", "--norolestats", *f], hg=COMMITS),
        ]),
        # MAINTAINERS entries that are not valid regular expressions
        *[case(f"bad-regex-{name}", argv, files={"MAINTAINERS": (FIXTURES / "MAINTAINERS").read_bytes()
                                                  + b"\nODD PATTERNS\nM:\tOdd <odd@example.org>\nS:\tMaintained\n" + entry})
          for name, entry, argv in [
              ("n-paren", b"N:\tfoo(\n", f),
              ("n-bracket", b"N:\tdemo[\n", f),
              ("n-quantifier", b"N:\t*core\n", f),
              ("n-backref", b"N:\t(a)\\2\n", f),
              ("n-posix-class", b"N:\t[[:alpha:]]ore\n", f),
              ("n-unicode-prop", b"N:\t\\p{Lu}\n", f),
              ("n-lookbehind", b"N:\t(?<=demo/)core\n", f),
              ("k-paren", b"K:\tdemo_(\n", ["--kf", *f]),
              ("k-bracket-self-test", b"K:\tmagic[\n", ["--self-test=sections"]),
              ("k-x-comment", b"K:\tdemo # comment\n", ["--kf", *f]),
              ("f-bracket", b"F:\tdrivers/demo/[\n", f),
              ("f-paren", b"F:\tdrivers/demo/(core\n", f),
              ("f-brace", b"F:\tdrivers/demo/c{2,}ore.c\n", f),
              ("f-plus", b"F:\tdrivers/demo+/core.c\n", f),
              ("x-bracket", b"X:\tdrivers/demo/[\n", f),
              ("f-dollar", b"F:\tdrivers/demo/core.c$\n", f),
              ("f-backslash-end", b"F:\tdrivers/demo\\\n", f),
          ]],
        case("bad-regex-k-in-patch", [], stdin=PATCH_KEYWORD,
             files={"MAINTAINERS": (FIXTURES / "MAINTAINERS").read_bytes()
                    + b"\nODD KEYWORD\nM:\tOdd <odd@example.org>\nS:\tMaintained\nK:\tdemo_(\n"}),
        *[case(f"bad-regex-role{suffix}", argv,
               files={"MAINTAINERS": (FIXTURES / "MAINTAINERS").read_bytes()
                      + b"\nODD (UNBALANCED\nM:\tAlice Example <alice@example.org>\nS:\tMaintained\nF:\tdrivers/demo/\n"})
          for suffix, argv in [("", f), ("-no-dedup", ["--noremove-duplicates", *f])]],
        case("bad-regex-self-test-patterns", ["--self-test=patterns"], git=COMMITS,
             files={"MAINTAINERS": (FIXTURES / "MAINTAINERS").read_bytes()
                    + b"\nODD PATTERN\nM:\tOdd <odd@example.org>\nS:\tMaintained\nF:\tdrivers/demo/[\n"}),
        *[case(f"git-metachar-name-{label}", ["--git", "-f", name], git=[
              {"author": "Ann Dev <ann@example.org>", "files": {name: b"int a;\n"},
               "message": "demo: Add\n\nSigned-off-by: Ann Dev <ann@example.org>\n"},
              {"author": "Ben Dev <ben@example.org>", "files": {name: b"int a;\nint b;\n"},
               "message": "demo: Grow\n\nSigned-off-by: Ben Dev <ben@example.org>\n"}])
          for label, name in [("plus", "drivers/demo/x+y.c"), ("plus-end", "drivers/demo/xy+.c"),
                              # A "(" makes upstream's shell fail; see README, Exceptions to parity.
                              ("bracket", "drivers/demo/a[b].c"), ("open-bracket", "drivers/demo/a[b.c"),
                              ("dot", "drivers/demo/a.b.c")]],
        # Unreadable inputs (mode 000; a root user can still read them, and
        # then both programs take the readable path)
        case("unreadable-conf", f, files={".get_maintainer.conf": (b"--roles\n", 0o000)}),
        case("unreadable-ignore", f, files={".get_maintainer.ignore": (b"alice@example.org\n", 0o000)}),
        case("unreadable-maintainers", f, files={"MAINTAINERS": ((FIXTURES / "MAINTAINERS").read_bytes(), 0o000)}),
        case("unreadable-mailmap", ["-f", "lib/demo/m.c"], files={".mailmap": ((FIXTURES / "mailmap").read_bytes(), 0o000)}),
        case("unreadable-file-emails", ["--fe", "-f", "kernel/locked.c"], files={"kernel/locked.c": (b"int x;\n", 0o000)}),
        case("unreadable-keywords-in-file", ["--kf", "-f", "kernel/locked.c"], files={"kernel/locked.c": (b"int x;\n", 0o000)}),
        case("unreadable-patch", ["locked.patch"], files={"locked.patch": (PATCH_CORE, 0o000)}),
        # Entries the self-test and address checks reject
        case("self-test-section-without-mail", ["--self-test=sections"],
             files={"MAINTAINERS": (FIXTURES / "MAINTAINERS").read_bytes()
                    + b"\nNO MAIL\nS:\tMaintained\nF:\tdrivers/nomail/\n"}),
        case("invalid-maintainers-address", f,
             files={"MAINTAINERS": (FIXTURES / "MAINTAINERS").read_bytes()
                    + b"\nBAD ADDRESS\nM:\tNot An Address\nM:\tBroken <a@@b>\nS:\tMaintained\nF:\tdrivers/demo/\n"}),
        # Every option name and negation form
        *spelling_cases(CORE),
        # Pinned upstream MAINTAINERS and .mailmap
        *[case(name, argv, maintainers="pinned", mailmap="pinned", ignore="pinned",
               files={"kernel/sched/core.c": b"", "net/ipv4/ipcomp.c": b""})
          for name, argv in [
              ("pinned-sched", ["-f", "kernel/sched/core.c"]),
              ("pinned-ipcomp", ["-f", "net/ipv4/ipcomp.c"]),
              ("pinned-json", ["--json", "--roles", "-f", "kernel/sched/core.c"]),
              ("pinned-sections", ["--sections", "-f", "kernel/sched/core.c"]),
              ("pinned-all", ["--scm", "--web", "--bug", "--status", "--subsystem", "-f", "net/ipv4/ipcomp.c"]),
          ]],
    ]
