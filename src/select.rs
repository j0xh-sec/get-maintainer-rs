// SPDX-License-Identifier: GPL-2.0-only
//! `get_maintainers` and the address bookkeeping it drives. The state
//! mirrors upstream's globals.
use crate::cli::Options;
use crate::email::{
    Mailmap, clean_file_emails, file_addresses, format_email, parse_email, rfc822_valid,
    rfc822_validlist,
};
use crate::maintainers::{Maintainers, regex_x};
use crate::perl::{self, Opened, Reader};
use crate::perlre;
use crate::regex::{Match, re};
use crate::vcs::Vcs;
use std::collections::{HashMap, HashSet};

/// An entry of `@email_to` or `@list_to`: (address, role).
pub type Entry = (String, String);

pub struct State {
    pub opt: Options,
    pub m: Maintainers,
    pub mailmap: Mailmap,
    pub ignore: Vec<String>,
    pub files: Vec<String>,
    pub fixes: Vec<String>,
    pub range: Vec<String>,
    pub keyword_tvi: Vec<String>,
    pub file_emails: Vec<String>,
    pub email_to: Vec<Entry>,
    pub list_to: Vec<Entry>,
    hash_list_to: HashSet<String>,
    email_hash_name: HashSet<String>,
    email_hash_address: HashSet<String>,
    dedup_name: HashMap<String, (String, String)>,
    dedup_address: HashMap<String, (String, String)>,
    pub commit_author: HashMap<String, Vec<(String, String)>>,
    pub commit_signer: HashMap<String, Vec<(String, String, String)>>,
    pub scm: Vec<String>,
    pub web: Vec<String>,
    pub bug: Vec<String>,
    pub subsystem: Vec<String>,
    pub status: Vec<String>,
    pub substatus: Vec<String>,
    pub signature_pattern: String,
    pub vcs: Vcs,
    /// Text printed during selection (`--sections`).
    pub out: String,
}

impl State {
    pub fn new(opt: Options, m: Maintainers, mailmap: Mailmap, ignore: Vec<String>) -> Self {
        Self {
            opt,
            m,
            mailmap,
            ignore,
            files: Vec::new(),
            fixes: Vec::new(),
            range: Vec::new(),
            keyword_tvi: Vec::new(),
            file_emails: Vec::new(),
            email_to: Vec::new(),
            list_to: Vec::new(),
            hash_list_to: HashSet::new(),
            email_hash_name: HashSet::new(),
            email_hash_address: HashSet::new(),
            dedup_name: HashMap::new(),
            dedup_address: HashMap::new(),
            commit_author: HashMap::new(),
            commit_signer: HashMap::new(),
            scm: Vec::new(),
            web: Vec::new(),
            bug: Vec::new(),
            subsystem: Vec::new(),
            status: Vec::new(),
            substatus: Vec::new(),
            signature_pattern: "(Signed-off-by:|Reviewed-by:|Acked-by:)".into(),
            vcs: Vcs::default(),
            out: String::new(),
        }
    }

    /// `get_maintainers`.
    pub fn get_maintainers(&mut self) -> Vec<Entry> {
        self.email_hash_name.clear();
        self.email_hash_address.clear();
        self.commit_author.clear();
        self.commit_signer.clear();
        self.email_to.clear();
        self.hash_list_to.clear();
        self.list_to.clear();
        self.scm.clear();
        self.web.clear();
        self.bug.clear();
        self.subsystem.clear();
        self.status.clear();
        self.substatus.clear();
        self.dedup_name.clear();
        self.dedup_address.clear();
        self.signature_pattern = if self.opt.git_all_signature_types {
            "(.+?)[Bb][Yy]:".into()
        } else {
            "(Signed-off-by:|Reviewed-by:|Acked-by:)".into()
        };

        let mut exact = HashSet::new();
        let files = self.files.clone();
        for file in &files {
            let matched = self.match_sections(file, &mut exact);
            for (tvi, _) in matched {
                self.add_categories(tvi, "");
                if self.opt.sections {
                    self.print_section(tvi);
                }
            }
            self.maintainers_in_file(file);
        }

        if self.opt.keywords {
            let tvis = perl::sort_and_uniq(std::mem::take(&mut self.keyword_tvi));
            for line in &tvis {
                let Ok(i) = line.parse::<usize>() else {
                    continue;
                };
                let suffix = format!(
                    ":Keyword:{}",
                    self.m.keywords.get(&i).cloned().unwrap_or_default()
                );
                self.add_categories(i, &suffix);
            }
            self.keyword_tvi = tvis;
        }

        for i in 0..self.email_to.len() {
            self.email_to[i].0 = self.deduplicate_email(&self.email_to[i].0.clone());
        }
        for i in 0..self.list_to.len() {
            self.list_to[i].0 = self.deduplicate_email(&self.list_to[i].0.clone());
        }

        for file in &files {
            if self.opt.email
                && (self.opt.email_git
                    || (self.opt.git_fallback
                        && !file.has("MAINTAINERS$")
                        && !exact.contains(file)))
            {
                self.vcs_file_signoffs(file);
            }
            if self.opt.email && self.opt.git_blame {
                self.vcs_file_blame(file);
            }
        }

        if self.opt.email {
            let chief = format_email(
                "Linus Torvalds",
                "torvalds@linux-foundation.org",
                self.opt.usename,
            );
            if self.opt.git_chief_penguins {
                self.email_to.push((chief, "chief penguin".into()));
            } else if let Some(r) = re(&chief, 0) {
                self.email_to.retain(|e| !r.is_match(&e.0));
            }
            let found = self.file_emails.clone();
            for email in found {
                let mapped = self.mailmap.map(&email);
                let (name, address) = parse_email(&mapped);
                let tmp = format_email(&name, &address, self.opt.usename);
                self.push_email_address(&tmp, "");
                self.add_role(&tmp, "in file");
            }
        }

        for fix in self.fixes.clone() {
            self.vcs_add_commit_signers(&fix, "blamed_fixes");
        }

        let mut to = Vec::new();
        if self.opt.email {
            to.extend(self.email_to.iter().cloned());
        }
        if self.opt.list {
            to.extend(self.list_to.iter().cloned());
        }
        if self.opt.interactive {
            to = self.interactive_get_maintainers(to);
        }
        to
    }

    /// The matched sections for one file, in output order: by depth,
    /// descending, then by MAINTAINERS order for ties.
    fn match_sections(&self, file: &str, exact: &mut HashSet<String>) -> Vec<(usize, i64)> {
        let mut hash: Vec<(usize, i64)> = Vec::new();
        let set = |tvi: usize, v: i64, hash: &mut Vec<(usize, i64)>| {
            if let Some(e) = hash.iter_mut().find(|e| e.0 == tvi) {
                e.1 = v;
            } else {
                hash.push((tvi, v));
            }
        };
        let n = self.m.len();
        let mut tvi = self.m.first_section();
        while tvi < n {
            let start = self.m.start(tvi);
            let end = self.m.end(tvi);
            let excluded = (start..end)
                .any(|i| matches!(self.m.parsed(i), Some(('X', _))) && self.m.matches(file, i));
            if !excluded {
                for i in start..end {
                    match self.m.parsed(i) {
                        Some(('F', value)) if self.m.matches(file, i) => {
                            let mut value_pd = value.matches('/').count() as i64;
                            let file_pd = file.matches('/').count() as i64;
                            if !value.ends_with('/') {
                                value_pd += 1;
                            }
                            if value.starts_with(".*") || value.starts_with("(?:.*)") {
                                value_pd = -1;
                            }
                            if value_pd >= file_pd
                                && self.range_is_maintained(start, end)
                                && self.range_has_maintainer(start, end)
                            {
                                exact.insert(file.to_owned());
                            }
                            let depth = self.opt.pattern_depth;
                            if depth == 0 || (file_pd - value_pd) < depth {
                                set(tvi, value_pd, &mut hash);
                            }
                        }
                        Some(('N', value)) if regex_x(file, value, 952) => set(tvi, 0, &mut hash),
                        _ => {}
                    }
                }
            }
            tvi = end + 1;
        }
        // THE REST only when no other match provides a selected list.
        if let Some(rest) = hash
            .iter()
            .map(|e| e.0)
            .find(|&t| self.m.section_name(t) == "THE REST")
            && hash
                .iter()
                .any(|e| e.0 != rest && self.section_has_list(e.0))
        {
            hash.retain(|e| e.0 != rest);
        }
        hash.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        hash
    }

    fn range_is_maintained(&self, start: usize, end: usize) -> bool {
        (start..end).any(|i| {
            matches!(self.m.parsed(i), Some(('S', v)) if v.has_f("(maintain|support)", crate::regex::CASELESS))
        })
    }

    fn range_has_maintainer(&self, start: usize, end: usize) -> bool {
        (start..end).any(|i| matches!(self.m.parsed(i), Some(('M', _))))
    }

    fn section_has_list(&self, index: usize) -> bool {
        let (start, end) = (self.m.start(index), self.m.end(index));
        for i in start..end {
            let Some(m) = self.m.tv[i].cap(r"^L:\s*(.*)") else {
                continue;
            };
            let additional = m
                .str(1)
                .cap(r"[^\s]+\s+(.*)$")
                .map(|a| a.str(1).to_owned())
                .unwrap_or_default();
            if self.list_is_selected(&additional) {
                return true;
            }
        }
        false
    }

    fn list_is_selected(&self, additional: &str) -> bool {
        if additional.has("subscribers-only") {
            self.opt.subscriber
        } else if additional.has("moderated") {
            self.opt.list && self.opt.moderated
        } else {
            self.opt.list
        }
    }

    fn maintainer_role(&self, index: usize) -> String {
        let (start, end) = (self.m.start(index), self.m.end(index));
        let mut status = "unknown".to_owned();
        for i in start + 1..end {
            if let Some(('S', v)) = self.m.parsed(i) {
                status = v.clone();
            }
        }
        let role = if status.to_lowercase() == "buried alive in reporters" {
            "chief penguin"
        } else {
            "maintainer"
        };
        format!("{role}:{}", self.m.subsystem_name(index))
    }

    fn list_role(&self, index: usize) -> String {
        let name = self.m.subsystem_name(index);
        if name == "THE REST" {
            String::new()
        } else {
            name
        }
    }

    /// `add_categories`.
    pub fn add_categories(&mut self, index: usize, suffix: &str) {
        let (start, end) = (self.m.start(index), self.m.end(index));
        let title = self.m.tv.get(start).cloned().unwrap_or_default();
        self.subsystem.push(title.clone());
        let mut status = "Unknown".to_owned();
        for i in start + 1..end {
            let Some((kind, value)) = self.m.parsed(i).cloned() else {
                continue;
            };
            match kind {
                'L' => {
                    let mut address = value.clone();
                    let mut additional = String::new();
                    let mut role = self.list_role(i);
                    if !role.is_empty() {
                        role = format!(":{role}");
                    }
                    if let Some(m) = value.cap(r"([^\s]+)\s+(.*)$") {
                        address = m.str(1).to_owned();
                        additional = m.str(2).to_owned();
                    }
                    let key = address.to_lowercase();
                    if additional.has("subscribers-only") {
                        if self.opt.subscriber && !self.hash_list_to.contains(&key) {
                            self.hash_list_to.insert(key);
                            self.list_to
                                .push((address, format!("subscriber list{role}{suffix}")));
                        }
                    } else if self.opt.list && !self.hash_list_to.contains(&key) {
                        if additional.has("moderated") {
                            if self.opt.moderated {
                                self.hash_list_to.insert(key);
                                self.list_to
                                    .push((address, format!("moderated list{role}{suffix}")));
                            }
                        } else {
                            self.hash_list_to.insert(key);
                            self.list_to
                                .push((address, format!("open list{role}{suffix}")));
                        }
                    }
                }
                'M' if self.opt.maintainer => {
                    let role = self.maintainer_role(i);
                    self.push_email_addresses(&value, &format!("{role}{suffix}"));
                }
                'R' if self.opt.reviewer => {
                    let subs = self.m.subsystem_name(i);
                    self.push_email_addresses(&value, &format!("reviewer:{subs}{suffix}"));
                }
                'T' => self.scm.push(format!("{value}{suffix}")),
                'W' => self.web.push(format!("{value}{suffix}")),
                'B' => self.bug.push(format!("{value}{suffix}")),
                'S' => {
                    self.status.push(format!("{value}{suffix}"));
                    status = value;
                }
                _ => {}
            }
        }
        if title != "THE REST" && status != "Maintained" {
            self.substatus
                .push(format!("{title} status: {status}{suffix}"));
        }
    }

    /// Print one matched section for `--sections` and `--letters`.
    fn print_section(&mut self, index: usize) {
        let (start, end) = (self.m.start(index), self.m.end(index));
        for i in start..end {
            let mut line = self.m.tv[i].clone();
            if line.has("^[FX]:") {
                line = line
                    .gsub(r"([^\\])\.([^\*])", "$1?$2")
                    .gsub(r"([^\\])\.$", "$1?")
                    .gsub(r"\\\.", ".")
                    .gsub(r"\(\?:\.\*\)", "**")
                    .gsub(r"\.\*", "*");
            }
            let letter = line.cap("^([A-Z]):").map(|m| m.str(1).to_owned());
            if let Some(l) = &letter {
                line = line.sub("^([A-Z]):", "$1:\t");
                let selected = self.opt.letters.is_empty()
                    || re(l, crate::regex::CASELESS).is_some_and(|r| r.is_match(&self.opt.letters));
                if selected {
                    self.out.push_str(&line);
                    self.out.push('\n');
                }
            } else {
                self.out.push_str(&line);
                self.out.push('\n');
            }
        }
        self.out.push('\n');
    }

    /// `maintainers_in_file`.
    fn maintainers_in_file(&mut self, file: &str) {
        if file.has(r"\bMAINTAINERS$") {
            return;
        }
        if perl::is_file(file) && (self.opt.file_emails || file.has(r"\.yaml$")) {
            let reader = Reader::slurp(460);
            let text = match perl::read_text(file, reader) {
                Opened::Text(t) => t,
                Opened::Failed => perl::die(&format!(
                    "{}: Can't open {file}: {}\n",
                    perl::program(),
                    perl::errno_text()
                )),
            };
            let found = clean_file_emails(file_addresses(&text), self.opt.usename);
            self.file_emails.extend(found);
        }
    }

    fn email_inuse(&self, name: &str, address: &str) -> bool {
        (name.is_empty() && address.is_empty())
            || (!name.is_empty() && self.email_hash_name.contains(&name.to_lowercase()))
            || (!address.is_empty() && self.email_hash_address.contains(&address.to_lowercase()))
    }

    /// `push_email_address`.
    pub fn push_email_address(&mut self, line: &str, role: &str) -> bool {
        let (name, address) = parse_email(line);
        if address.is_empty() {
            return false;
        }
        if !self.opt.remove_duplicates {
            self.email_to
                .push((format_email(&name, &address, self.opt.usename), role.into()));
        } else if !self.email_inuse(&name, &address) {
            self.email_to
                .push((format_email(&name, &address, self.opt.usename), role.into()));
            if !name.is_empty() {
                self.email_hash_name.insert(name.to_lowercase());
            }
            self.email_hash_address.insert(address.to_lowercase());
        }
        true
    }

    /// `push_email_addresses`.
    fn push_email_addresses(&mut self, value: &str, role: &str) {
        if rfc822_valid(value) {
            self.push_email_address(value, role);
        } else if let Some(list) = rfc822_validlist(value) {
            for entry in list {
                if !perl::truthy(&entry) {
                    break;
                }
                self.push_email_address(&entry, role);
            }
        } else if !self.push_email_address(value, role) {
            perl::warn(&format!("Invalid MAINTAINERS address: '{value}'\n"));
        }
    }

    /// `add_role`.
    pub fn add_role(&mut self, line: &str, role: &str) {
        let (name, address) = parse_email(line);
        let email = format_email(&name, &address, self.opt.usename);
        let dedup = self.opt.remove_duplicates;
        // `m/$role/` runs only after the address test, at line 1537 or 1547.
        let line = if dedup { 1537 } else { 1547 };
        let mut role_re = None;
        let mut lacks = |entry_role: &str| {
            role.is_empty()
                || !role_re
                    .get_or_insert_with(|| perlre::compile(role, 0, line))
                    .is_match(entry_role)
        };
        for entry in &mut self.email_to {
            let hit = if dedup {
                let (en, ea) = parse_email(&entry.0);
                name == en || address == ea
            } else {
                email == entry.0
            };
            if hit && lacks(&entry.1) {
                entry.1 = if entry.1.is_empty() {
                    role.to_owned()
                } else {
                    format!("{},{role}", entry.1)
                };
            }
        }
    }

    /// `deduplicate_email`.
    pub fn deduplicate_email(&mut self, email: &str) -> String {
        let (name, address) = parse_email(email);
        let email = self.mailmap.map(&format_email(&name, &address, true));
        if !self.opt.remove_duplicates {
            return email;
        }
        let (mut name, mut address) = parse_email(&email);
        let mut matched = false;
        if let Some(pair) = (!name.is_empty())
            .then(|| self.dedup_name.get(&name.to_lowercase()))
            .flatten()
        {
            (name, address) = pair.clone();
            matched = true;
        } else if let Some(pair) = self.dedup_address.get(&address.to_lowercase()) {
            (name, address) = pair.clone();
            matched = true;
        }
        if !matched {
            self.dedup_name
                .insert(name.to_lowercase(), (name.clone(), address.clone()));
            self.dedup_address
                .insert(address.to_lowercase(), (name.clone(), address.clone()));
        }
        self.mailmap.map(&format_email(&name, &address, true))
    }

    /// `ignore_email_address`.
    pub fn ignored(&self, address: &str) -> bool {
        self.ignore.iter().any(|i| i == address)
    }
}

/// `merge_email`: first occurrence of each address, with roles if wanted.
pub fn merge_email(entries: &[Entry], roles: bool) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (address, role) in entries {
        if seen.insert(address.clone()) {
            out.push(if roles {
                format!("{address} ({role})")
            } else {
                address.clone()
            });
        }
    }
    out
}
