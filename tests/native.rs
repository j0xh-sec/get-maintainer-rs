// SPDX-License-Identifier: GPL-2.0-only
//! End-to-end checks of the binary that need neither Perl nor a kernel
//! tree. The differential suite in tests/compat is the full specification.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const MAINTAINERS: &str = "\
List of maintainers

DEMO CORE
M:\tAlice Example <alice@example.org>
R:\tBob Reviewer <bob@example.org>
L:\tdemo@lists.example.org
S:\tMaintained
T:\tgit git://git.example.org/demo.git
F:\tdrivers/demo/
X:\tdrivers/demo/excluded/
K:\t\\bdemo_magic\\b

J\u{00dc}RGEN'S DRIVER
M:\tJ\u{00fc}rgen M\u{00fc}ller <jm@example.org>
S:\tOdd Fixes
F:\tdrivers/demo/odd.c

THE REST
M:\tLinus Torvalds <torvalds@linux-foundation.org>
L:\tlinux-kernel@vger.kernel.org
S:\tBuried alive in reporters
F:\t*
F:\t*/
";

/// A minimal tree: the files upstream's kernel-tree check looks for, and a
/// MAINTAINERS file.
fn tree(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "get-maintainer-native-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    for dir in [
        "Documentation",
        "arch",
        "include",
        "drivers/demo/excluded",
        "fs",
        "init",
        "ipc",
        "kernel",
        "lib",
        "scripts",
    ] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    for file in ["COPYING", "CREDITS", "Kbuild", "Makefile", "README"] {
        fs::write(root.join(file), "").unwrap();
    }
    fs::write(root.join("MAINTAINERS"), MAINTAINERS).unwrap();
    fs::write(root.join("drivers/demo/core.c"), "int demo_magic;\n").unwrap();
    fs::write(root.join("drivers/demo/odd.c"), "int odd;\n").unwrap();
    fs::write(root.join("drivers/demo/excluded/x.c"), "int x;\n").unwrap();
    root
}

fn run(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_get-maintainer-rs"))
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn file_roles_and_lists() {
    let dir = tree("roles");
    let out = run(
        &dir,
        &["--nogit-fallback", "-f", "drivers/demo/core.c"],
        b"",
    );
    assert_eq!(out.status.code(), Some(0));
    // THE REST's list is dropped when another section supplies one.
    assert_eq!(
        text(&out.stdout),
        "Alice Example <alice@example.org> (maintainer:DEMO CORE)\n\
         Bob Reviewer <bob@example.org> (reviewer:DEMO CORE)\n\
         demo@lists.example.org (open list:DEMO CORE)\n"
    );
    let out = run(
        &dir,
        &["--nogit-fallback", "-f", "drivers/demo/excluded/x.c"],
        b"",
    );
    assert_eq!(
        text(&out.stdout),
        "linux-kernel@vger.kernel.org (open list)\n"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn patch_on_stdin_with_keywords() {
    let dir = tree("patch");
    let patch = b"Subject: [PATCH] kernel: use demo\n---\n\
        diff --git a/kernel/x.c b/kernel/x.c\n--- a/kernel/x.c\n+++ b/kernel/x.c\n\
        @@ -1,1 +1,2 @@\n int a;\n+int demo_magic;\n";
    let out = run(&dir, &["--nogit-fallback", "--norolestats"], patch);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("Alice Example <alice@example.org>\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("linux-kernel@vger.kernel.org\n"),
        "{stdout}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn json_is_encoded_twice_like_upstream() {
    let dir = tree("json");
    let out = run(
        &dir,
        &["--nogit-fallback", "--json", "-f", "drivers/demo/odd.c"],
        b"",
    );
    assert_eq!(out.status.code(), Some(0));
    // JSON::PP writes UTF-8 bytes; the UTF-8 output layer encodes them again.
    assert!(
        text(&out.stdout).starts_with(
            "{\"maintainers\":[{\"email\":\"jm@example.org\",\"name\":\"\\\"JÃ¼rgen MÃ¼ller\\\"\","
        ),
        "{}",
        text(&out.stdout)
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sections_and_status() {
    let dir = tree("sections");
    let out = run(
        &dir,
        &[
            "--nogit-fallback",
            "--sections",
            "-f",
            "drivers/demo/core.c",
        ],
        b"",
    );
    let stdout = text(&out.stdout);
    assert!(
        stdout.starts_with("DEMO CORE\nM:\tAlice Example <alice@example.org>\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("\nT:\tgit git://git.example.org/demo.git\n"),
        "{stdout}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn early_exits_match_upstream_codes() {
    let dir = tree("exits");
    let out = run(&dir, &["--version"], b"");
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).ends_with(" 0.26\n"));
    // die exits with errno: ENOENT is left over from the failed lookups of
    // .get_maintainer.conf and .get_maintainer.ignore.
    let out = run(&dir, &["--bogus", "-f", "x"], b"");
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        text(&out.stderr).lines().next(),
        Some("Unknown option: bogus")
    );
    let out = run(&dir, &["-f", "no/such/file.c"], b"");
    assert_eq!(out.status.code(), Some(2));
    // After a successful open, errno is ENOTTY (25).
    let out = run(&dir, &["--noemail", "-f", "drivers/demo/core.c"], b"");
    assert_eq!(out.status.code(), Some(25));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn malformed_utf8_warns_and_continues() {
    let dir = tree("utf8");
    let patch = b"--- a/drivers/demo/core.c\n+++ b/drivers/demo/core.c\n@@ -1,1 +1,1 @@\n+\xe9\n";
    let out = run(&dir, &["--nogit-fallback"], patch);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stderr).starts_with("UTF-8 \"\\xE9\" does not map to Unicode at "));
    assert!(text(&out.stdout).contains("alice@example.org"));
    fs::remove_dir_all(dir).unwrap();
}
