#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Extract a read-only inventory of the pinned get_maintainer.pl: option
declarations with their aliases, negations and value types, functions,
external commands, environment variables and the help text."""
from argparse import ArgumentParser
import json
from pathlib import Path
import re
import subprocess
import sys

from compare import PROG, verify


def options(source):
    block = re.search(r"if \(!GetOptions\((.*?)\n\t\t\)\)", source, re.S)
    if not block:
        raise SystemExit("GetOptions block not found")
    result = []
    for spec, target in re.findall(r"'([^']+)'\s*=>\s*\\\$(\w+)", block.group(1)):
        names, kind = re.match(r"([\w|-]+)([!=:+]?.*)", spec).groups()
        aliases = names.split("|")
        result.append({
            "spec": spec,
            "variable": target,
            "names": aliases,
            "negatable": kind == "!",
            "value": {"=i": "integer", "=s": "string", ":s": "optional string"}.get(kind),
        })
    return result


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--linux", type=Path, required=True, help="tree or export with the pinned files")
    args = parser.parse_args()
    verify(args.linux)
    source = (args.linux / PROG).read_text()
    # Run from the export so $P is the relative upstream invocation name.
    usage = subprocess.run(["perl", PROG, "--help"], capture_output=True, check=True,
                           cwd=args.linux.resolve(),
                           env={"PATH": "/usr/bin:/bin", "HOME": "/nonexistent",
                                "LC_ALL": "C"}).stdout.decode()
    opts = options(source)
    inventory = {
        "version": re.search(r"^my \$V = '([^']+)';", source, re.M).group(1),
        "lines": source.count("\n"),
        "getopt_config": re.search(r"use Getopt::Long qw\(([^)]*)\)", source).group(1),
        "options": opts,
        "option_declarations": len(opts),
        "option_spellings": sorted({("--" if len(n) > 1 else "-") + n for o in opts for n in o["names"]}
                                   | {"--no" + n for o in opts if o["negatable"] for n in o["names"]}),
        "functions": re.findall(r"^sub (\w+)", source, re.M),
        "environment": sorted(set(re.findall(r"\$ENV\{(\w+)\}", source))),
        "external_commands": sorted(set(re.findall(r"\b(git|hg|wget) (?:log|blame|ls-files|ls-remote|files|manifest|--spider)\b", source))),
        "perl_modules": re.findall(r"^use ([A-Z][\w:]+)", source, re.M),
        "usage": usage.replace(PROG, "$P"),
    }
    json.dump(inventory, sys.stdout, indent=2)
    print()
    return 0


if __name__ == "__main__":
    sys.exit(main())
