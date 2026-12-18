# get-maintainer-rs

[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange?logo=rust)](Cargo.toml)
[![get_maintainer.pl v0.26](https://img.shields.io/badge/get__maintainer.pl-v0.26-informational?logo=linux&logoColor=white)](https://github.com/torvalds/linux/blob/c562ba94045a68f8f6040d86f37c1a86e956df89/scripts/get_maintainer.pl)
[![7x to 43x faster than Perl](https://img.shields.io/badge/vs%20Perl-7x%E2%80%9343x%20faster-success)](#performance)

A Rust drop-in replacement for the Linux kernel's `scripts/get_maintainer.pl`,
the tool that tells you who to send a patch to.

## Installation

### Requirements

* Rust 1.88 or newer
* The PCRE2 library: `libpcre2-dev` on Debian/Ubuntu, `pcre2` on Arch/Fedora

### Install with Cargo

```sh
cargo install --locked --git https://github.com/j0xh-sec/get-maintainer-rs
```

### Build from source

```sh
cargo build --release --locked
# binary: target/release/get-maintainer-rs
```

## Usage

Run it from the top of a kernel tree, with the same arguments as
`get_maintainer.pl`:

```sh
get-maintainer-rs 0001-example.patch
git format-patch -1 --stdout | get-maintainer-rs
get-maintainer-rs -f drivers/net/ethernet/intel/e1000e/netdev.c
get-maintainer-rs --json --scm --status -f mm/page_alloc.c
```

### Replacing the Perl script

Messages name the program as it was invoked. Installed as
`scripts/get_maintainer.pl`, it gives exactly the upstream messages, and tools
that run the script directly, such as `git send-email --cc-cmd`, work
unchanged. Callers that run `perl scripts/get_maintainer.pl`, as
`checkpatch.pl` does, need to call the binary instead.

### External programs

Like upstream, it runs `git` or `hg` for history, blame and tracked-file
checks, and `wget` for `--self-test=links`.

## Compatibility

### What is tested

Every check compares this binary with the pinned Perl script, byte for byte:

* **487 test cases** (`tests/compat/cases.py`): every option name and
  negation, Git and Mercurial history, terminals, the interactive menu,
  self-test, unreadable files, invalid patterns and malformed UTF-8. Together
  they reach every `die`, `warn` and `print` in the script.
* **15,020 runs in a Linux checkout** (`tests/compat/tree.py`): one file for
  every `F:`/`X:` entry in `MAINTAINERS`, 3,000 more files, JSON, sections,
  Git history and 1,000 kernel commits as patches.

### Exceptions to parity

1. **Hash order.** Where upstream's order depends on Perl's random hash order
   (for example `net/ipv4/ipcomp.c`), the port uses one fixed order that
   upstream also produces under some `PERL_HASH_SEED`.
2. **No shell.** Git and Mercurial run without a shell. File names are split
   on whitespace as the shell would, but shell syntax such as `(` is not
   interpreted.
3. **Perl version.** Perl's own warnings are worded as in Perl 5.44.
4. **Regex engine.** Invalid patterns in `MAINTAINERS` fail with Perl's
   message, but `{3,2}` and bad `\x{}` escapes, which Perl only warns about,
   are errors here.

## Performance

Median of 15 runs on the pinned `MAINTAINERS` (AMD Ryzen 9 9900X, Perl 5.44):

| Workload | Perl | Rust | Speedup |
| --- | ---: | ---: | ---: |
| One file | 100.5 ms | 14.9 ms | 6.7× |
| 20 files in one run | 838.2 ms | 19.6 ms | 43× |
| Patch touching 20 files | 838.7 ms | 20.8 ms | 40× |
| `--self-test=sections` | 981.4 ms | 33.6 ms | 29× |

Reproduce with `tests/compat/bench.py`.

## Running tests

### Unit and end-to-end tests

```sh
cargo test --locked
```

### Against the Perl script

Needs Perl 5.44, Python 3 and Git; Mercurial and `wget` are optional.

```sh
python3 -B tests/compat/fetch.py --linux target/linux
cargo build --release --locked
python3 -B tests/compat/compare.py --linux target/linux --candidate target/release/get-maintainer-rs
python3 -B tests/compat/coverage.py --linux target/linux
```

### In a Linux checkout

```sh
python3 -B tests/compat/tree.py --tree ../linux --references target/linux \
    --candidate target/release/get-maintainer-rs --per-pattern \
    --history tests/compat/linux-history.tsv
```

## Acknowledgments

`get_maintainer.pl` is by Joe Perches and the Linux kernel contributors.

## License

GPL-2.0-only, like the original. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
