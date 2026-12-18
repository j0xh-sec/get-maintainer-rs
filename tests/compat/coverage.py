#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Statement coverage of the pinned get_maintainer.pl under the differential
cases: run every case once against the unmodified reference with a line-hit
recorder (perl/Devel/LineHits.pm), then list each die, warn and print
statement that no case reaches. Every one must be reached."""
from argparse import ArgumentParser
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import sys
import tempfile

import compare
from cases import all_cases

HERE = Path(__file__).resolve().parent


def statements(source):
    """Line numbers of die, warn and print statements, skipping comments
    and heredoc bodies."""
    out, heredoc = [], None
    for number, text in enumerate(source.splitlines(), 1):
        if heredoc is not None:
            if text.strip() == heredoc:
                heredoc = None
            continue
        code = text.split("#", 1)[0] if not text.lstrip().startswith("#") else ""
        tag = re.search(r'<<\s*"?(\w+)"?', code)
        if re.search(r"\b(die|warn|print|printf)\b", code):
            out.append(number)
        if tag:
            heredoc = tag.group(1)
    return out


def message_seen(text, output):
    quoted = re.search(r'"(.*)"', text)
    if not quoted:
        return False
    # Variables ($P, $x->{file}, ${name}, punctuation such as $!) and escapes.
    pieces = re.split(r"\$\w+(?:->\{\w+\})?|\$\{\w+\}|\$[^\w\s{]|\\n|\\t", quoted.group(1))
    longest = max(pieces, key=len).strip()
    return len(longest) >= 8 and longest in output


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--linux", type=Path, required=True)
    parser.add_argument("--jobs", type=int, default=8)
    args = parser.parse_args()
    compare.verify(args.linux)
    with tempfile.TemporaryDirectory(prefix="get-maintainer-coverage-") as tmp:
        hits_file = Path(tmp, "hits")
        compare.REFERENCE_ENV.update(PERL5OPT="-d:LineHits", PERL5LIB=str(HERE / "perl"),
                                     LINEHITS_OUT=str(hits_file))
        cases = list(all_cases())
        with ThreadPoolExecutor(max_workers=args.jobs) as pool:
            results = list(pool.map(lambda c: compare.run(args.linux, None, c), cases))
        hits = {int(line) for line in hits_file.read_text().split()} if hits_file.exists() else set()
    output = b"\n".join(r[1] + b"\n" + r[2] for r in results).decode(errors="replace")
    source = (args.linux / compare.PROG).read_text()
    lines = source.splitlines()
    wanted = statements(source)
    # Perl's line hook fires once per statement, at its first line, so an
    # `or die`/`or warn` continuation line counts as reached when its
    # message appears in some case's output.
    missed = [n for n in wanted if n not in hits and not message_seen(lines[n - 1], output)]
    print(f"{len(cases)} cases, {len(hits)} distinct lines run")
    print(f"die/warn/print statements reached: {len(wanted) - len(missed)}/{len(wanted)}")
    for n in missed:
        print(f"  not reached: line {n}: {lines[n - 1].strip()[:100]}")
    return int(bool(missed))


if __name__ == "__main__":
    sys.exit(main())
