// SPDX-License-Identifier: GPL-2.0-only
//! The `-i` menu, on stderr with input from stdin. Upstream's quirks are
//! kept: after an invalid option the entry count stays 0, a bare `t` does
//! nothing, and end of input loops forever with two warnings per pass.
use crate::email::Mailmap;
use crate::perl;
use crate::regex::{self, Match};
use crate::select::{Entry, State};
use crate::vcs::Kind;
use std::collections::HashMap;

fn b(v: bool) -> u8 {
    u8::from(v)
}

impl State {
    pub fn interactive_get_maintainers(&mut self, list: Vec<Entry>) -> Vec<Entry> {
        self.vcs_exists();
        let mut selected: HashMap<usize, bool> = HashMap::new();
        let mut authored: HashMap<usize, bool> = HashMap::new();
        let mut signed: HashMap<usize, bool> = HashMap::new();
        let mut maintained = false;
        for (i, entry) in list.iter().enumerate() {
            if entry.1.has_f("^(maintainer|supporter)", regex::CASELESS) {
                maintained = true;
            }
            selected.insert(i, true);
            authored.insert(i, false);
            signed.insert(i, false);
        }
        let mut done = false;
        let mut print_options = false;
        let mut redraw = true;
        while !done {
            let mut count = 0usize;
            if redraw {
                let mut menu =
                    format!("\n{:1} {:>2} {:<65}", "*", "#", "email/list and role:stats");
                if self.opt.email_git
                    || (self.opt.git_fallback && !maintained)
                    || self.opt.git_blame
                {
                    menu.push_str("auth sign");
                }
                menu.push('\n');
                for (i, (email, role)) in list.iter().enumerate() {
                    let sel = if *selected.get(&i).unwrap_or(&false) {
                        "*"
                    } else {
                        ""
                    };
                    let by_author = self.commit_author.get(email).cloned().unwrap_or_default();
                    let by_signer = self.commit_signer.get(email).cloned().unwrap_or_default();
                    menu.push_str(&format!("{sel:1} {:>2} {email:<65}", count + 1));
                    if !by_author.is_empty() || !by_signer.is_empty() {
                        menu.push_str(&format!("{:>4} {:>4}", by_author.len(), by_signer.len()));
                    }
                    menu.push_str(&format!("\n     {role}\n"));
                    if *authored.get(&i).unwrap_or(&false) {
                        for (_, subject) in &by_author {
                            menu.push_str(&format!("     Author: {subject}\n"));
                        }
                    }
                    if *signed.get(&i).unwrap_or(&false) {
                        for (_, subject, kind) in &by_signer {
                            menu.push_str(&format!("     {kind}: {subject}\n"));
                        }
                    }
                    count += 1;
                }
                perl::warn(&menu);
            }
            let hg = self.vcs.used == Kind::Hg;
            if print_options {
                print_options = false;
                if self.vcs_exists() != Kind::None {
                    let date = if hg {
                        &self.opt.hg_since
                    } else {
                        &self.opt.git_since
                    };
                    perl::warn(&format!(
                        "\nVersion Control options:\n\
                         g  use git history      [{}]\n\
                         gf use git-fallback     [{}]\n\
                         b  use git blame        [{}]\n\
                         bs use blame signatures [{}]\n\
                         c# minimum commits      [{}]\n\
                         %# min percent          [{}]\n\
                         d# history to use       [{date}]\n\
                         x# max maintainers      [{}]\n\
                         t  all signature types  [{}]\n\
                         m  use .mailmap         [{}]\n",
                        b(self.opt.email_git),
                        b(self.opt.git_fallback),
                        b(self.opt.git_blame),
                        b(self.opt.git_blame_signatures),
                        self.opt.git_min_signatures,
                        self.opt.git_min_percent,
                        self.opt.git_max_maintainers,
                        b(self.opt.git_all_signature_types),
                        b(self.opt.mailmap),
                    ));
                }
                perl::warn(&format!(
                    "\nAdditional options:\n\
                     0  toggle all\n\
                     tm toggle maintainers\n\
                     tg toggle git entries\n\
                     tl toggle open list entries\n\
                     ts toggle subscriber list entries\n\
                     f  emails in file       [{}]\n\
                     k  keywords in file     [{}]\n\
                     r  remove duplicates    [{}]\n\
                     p# pattern match depth  [{}]\n",
                    b(self.opt.file_emails),
                    b(self.opt.keywords),
                    b(self.opt.remove_duplicates),
                    self.opt.pattern_depth,
                ));
            }
            perl::warn(
                "\n#(toggle), A#(author), S#(signed) *(all), ^(none), O(options), Y(approve): ",
            );
            let input = match crate::layer::stdin_line() {
                Some(text) => text.strip_suffix('\n').unwrap_or(&text).to_owned(),
                None => {
                    perl::warn(&format!(
                        "Use of uninitialized value $input in scalar chomp at {}",
                        perl::place(1962)
                    ));
                    perl::warn(&format!(
                        "Use of uninitialized value $input in split at {}",
                        perl::place(1966)
                    ));
                    String::new()
                }
            };
            redraw = true;
            let mut rerun = false;
            let wishes = crate::regex::re("[, ]+", 0).expect("split").split(&input);
            for wish in wishes {
                let nr = wish.to_lowercase();
                let sel: String = nr.chars().take(1).collect();
                let rest: String = nr.chars().skip(1).collect();
                let val: i64 = rest
                    .cap(r"^(\d+)$")
                    .and_then(|m| m.str(1).parse().ok())
                    .unwrap_or(0);
                let numeric: Option<i64> = nr.has(r"^\d+$").then(|| nr.parse().unwrap_or(i64::MAX));
                if sel == "y" {
                    self.opt.interactive = false;
                    done = true;
                    self.opt.rolestats = false;
                    self.opt.roles = false;
                    self.opt.substatus = Some(false);
                    break;
                } else if let Some(n) = numeric.filter(|&n| n > 0 && n as usize <= count) {
                    let k = n as usize - 1;
                    let v = *selected.get(&k).unwrap_or(&false);
                    selected.insert(k, !v);
                } else if sel == "*" || sel == "^" {
                    for i in 0..count {
                        selected.insert(i, sel == "*");
                    }
                } else if sel == "0" {
                    for i in 0..count {
                        let v = *selected.get(&i).unwrap_or(&false);
                        selected.insert(i, !v);
                    }
                } else if sel == "t" {
                    let pattern = match rest.as_str() {
                        "m" => Some("^(maintainer|supporter)"),
                        "g" => Some("^(author|commit|signer)"),
                        "l" => Some("^(open list)"),
                        "s" => Some("^(subscriber list)"),
                        _ => None,
                    };
                    if let Some(p) = pattern {
                        for i in 0..count {
                            if list.get(i).is_some_and(|e| e.1.has_f(p, regex::CASELESS)) {
                                let v = *selected.get(&i).unwrap_or(&false);
                                selected.insert(i, !v);
                            }
                        }
                    }
                } else if sel == "a" || sel == "s" {
                    let table = if sel == "a" {
                        &mut authored
                    } else {
                        &mut signed
                    };
                    if val > 0 && val as usize <= count {
                        let k = val as usize - 1;
                        let v = *table.get(&k).unwrap_or(&false);
                        table.insert(k, !v);
                    } else if rest == "*" || rest == "^" {
                        for i in 0..count {
                            table.insert(i, rest == "*");
                        }
                    }
                } else if sel == "o" {
                    print_options = true;
                    redraw = true;
                } else if sel == "g" {
                    if rest == "f" {
                        self.opt.git_fallback = !self.opt.git_fallback;
                    } else {
                        self.opt.email_git = !self.opt.email_git;
                    }
                    rerun = true;
                } else if sel == "b" {
                    if rest == "s" {
                        self.opt.git_blame_signatures = !self.opt.git_blame_signatures;
                    } else {
                        self.opt.git_blame = !self.opt.git_blame;
                    }
                    rerun = true;
                } else if sel == "c" {
                    if val > 0 {
                        self.opt.git_min_signatures = val;
                        rerun = true;
                    }
                } else if sel == "x" {
                    if val > 0 {
                        self.opt.git_max_maintainers = val;
                        rerun = true;
                    }
                } else if sel == "%" {
                    if !rest.is_empty() {
                        self.opt.git_min_percent = val;
                        rerun = true;
                    }
                } else if sel == "d" {
                    // vcs_is_git() runs vcs_exists() but tests $vcs_used.
                    self.vcs_exists();
                    if self.vcs.used == Kind::Git {
                        self.opt.git_since = rest.clone();
                    } else if self.vcs.used == Kind::Hg {
                        self.opt.hg_since = rest.clone();
                    }
                    rerun = true;
                } else if sel == "f" {
                    self.opt.file_emails = !self.opt.file_emails;
                    rerun = true;
                } else if sel == "r" {
                    self.opt.remove_duplicates = !self.opt.remove_duplicates;
                    rerun = true;
                } else if sel == "m" {
                    self.opt.mailmap = !self.opt.mailmap;
                    self.mailmap = Mailmap::read(self.opt.mailmap);
                    rerun = true;
                } else if sel == "k" {
                    self.opt.keywords = !self.opt.keywords;
                    rerun = true;
                } else if sel == "p" {
                    if !rest.is_empty() {
                        self.opt.pattern_depth = val;
                        rerun = true;
                    }
                } else if sel == "h" || sel == "?" {
                    perl::warn(HELP);
                } else {
                    perl::warn(&format!("invalid option: '{nr}'\n"));
                    redraw = false;
                }
            }
            if rerun {
                if self.opt.git_blame {
                    perl::warn("git-blame can be very slow, please have patience...");
                }
                return self.get_maintainers();
            }
        }
        list.into_iter()
            .enumerate()
            .filter(|(i, _)| *selected.get(i).unwrap_or(&false))
            .map(|(_, e)| e)
            .collect()
    }
}

const HELP: &str = "
Interactive mode allows you to select the various maintainers, submitters,
commit signers and mailing lists that could be CC'd on a patch.

Any *'d entry is selected.

If you have git or hg installed, you can choose to summarize the commit
history of files in the patch.  Also, each line of the current file can
be matched to its commit author and that commits signers with blame.

Various knobs exist to control the length of time for active commit
tracking, the maximum number of commit authors and signers to add,
and such.

Enter selections at the prompt until you are satisfied that the selected
maintainers are appropriate.  You may enter multiple selections separated
by either commas or spaces.

";
