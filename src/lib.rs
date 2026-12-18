// SPDX-License-Identifier: GPL-2.0-only
//! A native implementation of the Linux kernel's `scripts/get_maintainer.pl`
//! (v0.26). `run` follows upstream's startup order so warnings, errno and
//! exit codes line up.
mod cli;
mod email;
mod input;
mod interactive;
mod layer;
mod maintainers;
mod output;
mod perl;
mod perlre;
mod regex;
mod select;
mod selftest;
mod vcs;

use std::cell::RefCell;
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;

/// The version upstream reports.
pub const VERSION: &str = "0.26";

thread_local! {
    static STDOUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Buffer text for stdout (Perl's block-buffered STDOUT).
fn print(text: &str) {
    print_bytes(text.as_bytes());
}

fn print_bytes(bytes: &[u8]) {
    STDOUT.with_borrow_mut(|b| b.extend_from_slice(bytes));
}

/// Write buffered stdout. Called before any exit.
pub fn flush_stdout() {
    STDOUT.with_borrow_mut(|b| {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(b);
        let _ = out.flush();
        b.clear();
    });
}

fn lossy(s: &OsString) -> String {
    String::from_utf8_lossy(s.as_bytes()).into_owned()
}

/// `top_of_kernel_tree("./")`, stopping at the first failing test.
fn top_of_kernel_tree() -> bool {
    ["COPYING", "CREDITS", "Kbuild"]
        .iter()
        .all(|f| perl::is_file(&format!("./{f}")))
        && perl::exists("./MAINTAINERS")
        && ["Makefile", "README"]
            .iter()
            .all(|f| perl::is_file(&format!("./{f}")))
        && [
            "Documentation",
            "arch",
            "include",
            "drivers",
            "fs",
            "init",
            "ipc",
            "kernel",
            "lib",
            "scripts",
        ]
        .iter()
        .all(|d| perl::is_dir(&format!("./{d}")))
}

/// Run one invocation with `argv` (including the program name) and return
/// the exit status.
pub fn run(argv: impl IntoIterator<Item = OsString>) -> i32 {
    let mut args = argv.into_iter().map(|a| lossy(&a));
    perl::set_program(&args.next().unwrap_or_else(|| "get-maintainer-rs".into()));
    let cur_path = std::env::current_dir()
        .map(|p| format!("{}/", String::from_utf8_lossy(p.as_os_str().as_bytes())))
        .unwrap_or_else(|_| "/".into());

    let cli::Parsed {
        mut opt,
        files,
        ignore,
    } = cli::parse(args.collect());
    if opt.help {
        print(&cli::usage(&opt));
        return 0;
    }
    if opt.version {
        print(&format!("{} {VERSION}\n", perl::program()));
        return 0;
    }
    if opt.self_test.is_some() {
        let m = maintainers::Maintainers::read(&opt);
        let mut state = select::State::new(opt, m, email::Mailmap::default(), ignore);
        state.self_test();
        return 0;
    }
    if perl::is_tty(0) && files.is_empty() {
        perl::die(&format!(
            "{}: missing patchfile or -f file - use --help if necessary\n",
            perl::program()
        ));
    }
    if opt.separator != ", " {
        opt.multiline = false;
    }
    if opt.interactive {
        opt.rolestats = true;
    }
    if opt.rolestats {
        opt.roles = true;
    }
    if opt.substatus.is_none() {
        opt.substatus = Some(opt.email && opt.roles && perl::is_tty(1));
    }
    if opt.sections || !opt.letters.is_empty() {
        opt.sections = true;
        opt.email = false;
        opt.list = false;
        opt.scm = false;
        opt.status = false;
        opt.subsystem = false;
        opt.web = false;
        opt.bug = false;
        opt.keywords = false;
        opt.keywords_in_file = false;
        opt.interactive = false;
    } else if !(opt.email || opt.scm || opt.status || opt.subsystem || opt.web || opt.bug) {
        perl::die(&format!(
            "{}:  Missing required option: email, scm, status, subsystem, web or bug\n",
            perl::program()
        ));
    }
    if opt.email
        && !(opt.maintainer
            || opt.reviewer
            || opt.list
            || opt.subscriber
            || opt.email_git
            || opt.git_chief_penguins
            || opt.git_blame)
    {
        perl::die(&format!(
            "{}: Please select at least 1 email option\n",
            perl::program()
        ));
    }
    if opt.tree && !top_of_kernel_tree() {
        perl::die(&format!(
            "{}: The current directory does not appear to be a linux kernel source tree.\n",
            perl::program()
        ));
    }

    let m = maintainers::Maintainers::read(&opt);
    let mailmap = email::Mailmap::read(opt.mailmap);
    let mut state = select::State::new(opt, m, mailmap, ignore);
    state.read_inputs(files, &cur_path);

    let entries = state.get_maintainers();
    let opt = state.opt.clone();
    let maintainers = if entries.is_empty() {
        vec![]
    } else {
        select::merge_email(&entries, opt.roles)
    };
    let substatus_on = opt.substatus.unwrap_or(false);
    let scm = perl::uniq(std::mem::take(&mut state.scm));
    let substatus = perl::uniq(std::mem::take(&mut state.substatus));
    let status = perl::uniq(std::mem::take(&mut state.status));
    let subsystem = perl::uniq(std::mem::take(&mut state.subsystem));
    let web = perl::uniq(std::mem::take(&mut state.web));
    let bug = perl::uniq(std::mem::take(&mut state.bug));

    print(&state.out);
    if opt.json {
        let parts = output::JsonParts {
            maintainers: &maintainers,
            roles: opt.roles,
            scm: opt.scm.then_some(scm.as_slice()),
            status: opt.status.then_some(status.as_slice()),
            subsystem: opt.subsystem.then_some(subsystem.as_slice()),
            web: opt.web.then_some(web.as_slice()),
            bug: opt.bug.then_some(bug.as_slice()),
        };
        print_bytes(&output::json_bytes(&parts));
    } else {
        let out = |items: &[String]| output::output(items, opt.multiline, &opt.separator);
        print(&out(&maintainers));
        if opt.scm {
            print(&out(&scm));
        }
        if substatus_on {
            print(&out(&substatus));
        }
        if opt.status {
            print(&out(&status));
        }
        if opt.subsystem {
            print(&out(&subsystem));
        }
        if opt.web {
            print(&out(&web));
        }
        if opt.bug {
            print(&out(&bug));
        }
    }
    0
}
