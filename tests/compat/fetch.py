#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Download the pinned reference files from the public torvalds/linux
repository. Each file is verified against its Git blob ID before it is
written, so a changed or truncated download is rejected."""
from argparse import ArgumentParser
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sys
import time
import urllib.error
import urllib.request

from compare import BLOBS, PIN, blob_id

BASE = f"https://raw.githubusercontent.com/torvalds/linux/{PIN}/"
ATTEMPTS = 8


def delay(error, attempt):
    """Honor Retry-After on rate limiting, else back off."""
    if isinstance(error, urllib.error.HTTPError):
        retry = error.headers.get("Retry-After", "")
        if retry.isdigit():
            return min(int(retry), 300)
    return min(2 ** attempt * 3, 120)


def fetch(rel, expected, dest):
    target = dest / rel
    if target.is_file() and blob_id(target.read_bytes()) == expected:
        return rel
    request = urllib.request.Request(BASE + rel, headers={"User-Agent": "get-maintainer-rs-compat"})
    for attempt in range(ATTEMPTS):
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                data = response.read()
            break
        except OSError as error:
            if attempt == ATTEMPTS - 1:
                raise
            time.sleep(delay(error, attempt))
    if blob_id(data) != expected:
        raise SystemExit(f"{rel}: downloaded bytes do not match blob {expected}")
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(data)
    return rel


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--linux", type=Path, default=Path("target/linux"),
                        help="destination for the pinned reference files")
    parser.add_argument("--jobs", type=int, default=3)
    args = parser.parse_args()
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        done = list(pool.map(lambda item: fetch(item[0], item[1], args.linux), BLOBS.items()))
    print(f"verified {len(done)} files at {PIN}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
