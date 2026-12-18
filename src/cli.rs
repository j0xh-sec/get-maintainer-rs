// SPDX-License-Identifier: GPL-2.0-only
//! Command line, configuration files and option parsing, emulating
//! Getopt::Long 2.58 with `:config no_auto_abbrev`.
use crate::email::rfc822_valid;
use crate::perl::{self, Opened, Reader};
use crate::regex::Match;

/// All option values after parsing, with upstream's defaults.
#[derive(Debug, Clone)]
pub struct Options {
    pub email: bool,
    pub email_git: bool,
    pub git_all_signature_types: bool,
    pub git_blame: bool,
    pub git_blame_signatures: bool,
    pub git_fallback: bool,
    pub git_chief_penguins: bool,
    pub git_min_signatures: i64,
    pub git_max_maintainers: i64,
    pub git_min_percent: i64,
    pub git_since: String,
    pub hg_since: String,
    pub interactive: bool,
    pub remove_duplicates: bool,
    pub mailmap: bool,
    pub maintainer: bool,
    pub reviewer: bool,
    pub usename: bool,
    pub list: bool,
    pub fixes: bool,
    pub moderated: bool,
    pub subscriber: bool,
    pub multiline: bool,
    pub roles: bool,
    pub rolestats: bool,
    pub separator: String,
    pub subsystem: bool,
    pub status: bool,
    pub substatus: Option<bool>,
    pub scm: bool,
    pub tree: bool,
    pub web: bool,
    pub bug: bool,
    pub letters: String,
    pub pattern_depth: i64,
    pub keywords: bool,
    pub keywords_in_file: bool,
    pub sections: bool,
    pub file_emails: bool,
    pub from_filename: bool,
    pub find_maintainer_files: bool,
    pub maintainer_path: Option<String>,
    pub self_test: Option<String>,
    pub json: bool,
    pub version: bool,
    pub help: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            email: true,
            email_git: false,
            git_all_signature_types: false,
            git_blame: false,
            git_blame_signatures: true,
            git_fallback: true,
            git_chief_penguins: false,
            git_min_signatures: 1,
            git_max_maintainers: 5,
            git_min_percent: 5,
            git_since: "1-year-ago".into(),
            hg_since: "-365".into(),
            interactive: false,
            remove_duplicates: true,
            mailmap: true,
            maintainer: true,
            reviewer: true,
            usename: true,
            list: true,
            fixes: true,
            moderated: true,
            subscriber: false,
            multiline: true,
            roles: false,
            rolestats: true,
            separator: ", ".into(),
            subsystem: false,
            status: false,
            substatus: None,
            scm: false,
            tree: true,
            web: false,
            bug: false,
            letters: String::new(),
            pattern_depth: 0,
            keywords: true,
            keywords_in_file: false,
            sections: false,
            file_emails: false,
            from_filename: false,
            find_maintainer_files: false,
            maintainer_path: None,
            self_test: None,
            json: false,
            version: false,
            help: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// `name!`: a negatable boolean.
    Neg,
    /// `name`: a plain flag that sets 1.
    Flag,
    /// `name=i`.
    Int,
    /// `name=s`.
    Str,
    /// `name:s`.
    OptStr,
}

/// The 46 GetOptions declarations, in upstream order.
const SPECS: &[(&str, Kind)] = &[
    ("email", Kind::Neg),
    ("git", Kind::Neg),
    ("git-all-signature-types", Kind::Neg),
    ("git-blame", Kind::Neg),
    ("git-blame-signatures", Kind::Neg),
    ("git-fallback", Kind::Neg),
    ("git-chief-penguins", Kind::Neg),
    ("git-min-signatures", Kind::Int),
    ("git-max-maintainers", Kind::Int),
    ("git-min-percent", Kind::Int),
    ("git-since", Kind::Str),
    ("hg-since", Kind::Str),
    ("i|interactive", Kind::Neg),
    ("remove-duplicates", Kind::Neg),
    ("mailmap", Kind::Neg),
    ("m", Kind::Neg),
    ("r", Kind::Neg),
    ("n", Kind::Neg),
    ("l", Kind::Neg),
    ("fixes", Kind::Neg),
    ("moderated", Kind::Neg),
    ("s", Kind::Neg),
    ("multiline", Kind::Neg),
    ("roles", Kind::Neg),
    ("rolestats", Kind::Neg),
    ("separator", Kind::Str),
    ("subsystem", Kind::Neg),
    ("status", Kind::Neg),
    ("substatus", Kind::Neg),
    ("scm", Kind::Neg),
    ("tree", Kind::Neg),
    ("web", Kind::Neg),
    ("bug", Kind::Neg),
    ("letters", Kind::Str),
    ("pattern-depth", Kind::Int),
    ("k|keywords", Kind::Neg),
    ("kf|keywords-in-file", Kind::Neg),
    ("sections", Kind::Neg),
    ("fe|file-emails", Kind::Neg),
    ("f|file", Kind::Flag),
    ("find-maintainer-files", Kind::Flag),
    ("mpath|maintainer-path", Kind::Str),
    ("self-test", Kind::OptStr),
    ("json", Kind::Neg),
    ("v|version", Kind::Flag),
    ("h|help|usage", Kind::Flag),
];

enum Value {
    Bool(bool),
    Int(i64),
    Str(String),
}

fn assign(opt: &mut Options, spec: &str, value: Value) {
    let primary = spec.split('|').next().unwrap_or(spec);
    let b = |v: &Value| matches!(v, Value::Bool(true));
    match (primary, value) {
        ("git-min-signatures", Value::Int(i)) => opt.git_min_signatures = i,
        ("git-max-maintainers", Value::Int(i)) => opt.git_max_maintainers = i,
        ("git-min-percent", Value::Int(i)) => opt.git_min_percent = i,
        ("pattern-depth", Value::Int(i)) => opt.pattern_depth = i,
        ("git-since", Value::Str(s)) => opt.git_since = s,
        ("hg-since", Value::Str(s)) => opt.hg_since = s,
        ("separator", Value::Str(s)) => opt.separator = s,
        ("letters", Value::Str(s)) => opt.letters = s,
        ("mpath", Value::Str(s)) => opt.maintainer_path = Some(s),
        ("self-test", Value::Str(s)) => opt.self_test = Some(s),
        (name, v) => {
            let v = b(&v);
            match name {
                "email" => opt.email = v,
                "git" => opt.email_git = v,
                "git-all-signature-types" => opt.git_all_signature_types = v,
                "git-blame" => opt.git_blame = v,
                "git-blame-signatures" => opt.git_blame_signatures = v,
                "git-fallback" => opt.git_fallback = v,
                "git-chief-penguins" => opt.git_chief_penguins = v,
                "i" => opt.interactive = v,
                "remove-duplicates" => opt.remove_duplicates = v,
                "mailmap" => opt.mailmap = v,
                "m" => opt.maintainer = v,
                "r" => opt.reviewer = v,
                "n" => opt.usename = v,
                "l" => opt.list = v,
                "fixes" => opt.fixes = v,
                "moderated" => opt.moderated = v,
                "s" => opt.subscriber = v,
                "multiline" => opt.multiline = v,
                "roles" => opt.roles = v,
                "rolestats" => opt.rolestats = v,
                "subsystem" => opt.subsystem = v,
                "status" => opt.status = v,
                "substatus" => opt.substatus = Some(v),
                "scm" => opt.scm = v,
                "tree" => opt.tree = v,
                "web" => opt.web = v,
                "bug" => opt.bug = v,
                "k" => opt.keywords = v,
                "kf" => opt.keywords_in_file = v,
                "sections" => opt.sections = v,
                "fe" => opt.file_emails = v,
                "f" => opt.from_filename = v,
                "find-maintainer-files" => opt.find_maintainer_files = v,
                "json" => opt.json = v,
                "v" => opt.version = v,
                "h" => opt.help = v,
                _ => {}
            }
        }
    }
}

/// Find a declaration by a typed name. Returns the spec, its kind and
/// whether the name was a negation.
fn lookup(name: &str) -> Option<(&'static str, Kind, bool)> {
    let lower = name.to_lowercase();
    for &(spec, kind) in SPECS {
        for alias in spec.split('|') {
            if lower == alias {
                return Some((spec, kind, false));
            }
            if kind == Kind::Neg
                && (lower.strip_prefix("no-") == Some(alias)
                    || lower.strip_prefix("no") == Some(alias))
            {
                return Some((spec, kind, true));
            }
        }
    }
    None
}

fn is_integer(s: &str) -> bool {
    s.has(r"^[-+]?[0-9]+$")
}

/// Parse `args` into options and remaining file arguments, warning for each
/// problem as Getopt::Long does. Returns false if any error occurred.
fn getoptions(args: Vec<String>, opt: &mut Options, files: &mut Vec<String>) -> bool {
    let mut ok = true;
    let mut rest = args.into_iter().collect::<std::collections::VecDeque<_>>();
    while let Some(arg) = rest.pop_front() {
        if arg == "--" {
            files.extend(rest.drain(..));
            break;
        }
        let body = if let Some(b) = arg.strip_prefix("--") {
            b
        } else if let Some(b) = arg.strip_prefix('-').or_else(|| arg.strip_prefix('+')) {
            if b.is_empty() {
                files.push(arg.clone());
                continue;
            }
            b
        } else {
            files.push(arg.clone());
            continue;
        };
        let (name, inline) = match body.split_once('=') {
            Some((n, v)) => (n, Some(v.to_owned())),
            None => (body, None),
        };
        let Some((spec, kind, negated)) = lookup(name) else {
            perl::warn(&format!("Unknown option: {name}\n"));
            ok = false;
            continue;
        };
        // Getopt::Long names the option as typed, in lower case.
        let canonical = name.to_lowercase();
        match kind {
            Kind::Neg | Kind::Flag => {
                if inline.is_some() {
                    perl::warn(&format!("Option {canonical} does not take an argument\n"));
                    ok = false;
                    continue;
                }
                assign(opt, spec, Value::Bool(!negated));
            }
            Kind::Str => {
                let value = match inline {
                    Some(v) if !v.is_empty() => Some(v),
                    Some(_) => None,
                    None => rest.pop_front(),
                };
                match value {
                    Some(v) => assign(opt, spec, Value::Str(v)),
                    None => {
                        perl::warn(&format!("Option {canonical} requires an argument\n"));
                        ok = false;
                    }
                }
            }
            Kind::OptStr => assign(opt, spec, Value::Str(inline.unwrap_or_default())),
            Kind::Int => {
                let (value, pushback) = match inline {
                    Some(v) if !v.is_empty() => (Some(v), false),
                    Some(_) => (None, false),
                    None => (rest.pop_front(), true),
                };
                match value {
                    Some(v) if is_integer(&v) => assign(
                        opt,
                        spec,
                        Value::Int(v.trim_start_matches('+').parse().unwrap_or(0)),
                    ),
                    Some(v) => {
                        perl::warn(&format!(
                            "Value \"{v}\" invalid for option {canonical} (integer number expected)\n"
                        ));
                        ok = false;
                        if pushback {
                            rest.push_front(v);
                        }
                    }
                    None => {
                        perl::warn(&format!("Option {canonical} requires an argument\n"));
                        ok = false;
                    }
                }
            }
        }
    }
    ok
}

/// `which_conf`: the first existing `"$dir/$name"` over `.:$HOME:.scripts`.
pub fn which_conf(name: &str) -> String {
    let home = match std::env::var_os("HOME") {
        Some(h) => String::from_utf8_lossy(std::os::unix::ffi::OsStrExt::as_bytes(h.as_os_str()))
            .into_owned(),
        None => {
            perl::warn(&format!(
                "Use of uninitialized value $ENV{{\"HOME\"}} in concatenation (.) or string at {} line 1574.\n",
                perl::program()
            ));
            String::new()
        }
    };
    for dir in perl::split_keep(&format!(".:{home}:.scripts"), ':') {
        let candidate = format!("{dir}/{name}");
        if perl::exists(&candidate) {
            return candidate;
        }
    }
    String::new()
}

/// Read the configuration file's words, to be prepended to the arguments.
fn config_words() -> Vec<String> {
    let conf = which_conf(".get_maintainer.conf");
    if !perl::is_file(&conf) {
        return vec![];
    }
    // After a comment or blank line `next` restores the loop's line; after
    // others the `foreach` over the words (left by `last` or by finishing)
    // restores its own.
    let reader = Reader::handle(
        197,
        |prev| {
            let t = prev.trim();
            if t.is_empty() || t.starts_with('#') {
                197
            } else {
                208
            }
        },
        "$conffile",
    );
    let text = match perl::read_text(&conf, reader) {
        Opened::Text(t) => t,
        Opened::Failed => {
            perl::warn(&format!(
                "{}: Can't find a readable .get_maintainer.conf file {}\n",
                perl::program(),
                perl::errno_text()
            ));
            perl::warn(&format!(
                "readline() on closed filehandle $conffile at {} line 197.\n",
                perl::program()
            ));
            return vec![];
        }
    };
    let mut words = Vec::new();
    for line in lines_of(&text) {
        let line = line.sub(r"\s*\n?$", "").gsub(r"^\s*", "").gsub(r"\s+", " ");
        if line.has(r"^\s*#") || line.has(r"^\s*$") {
            continue;
        }
        for word in line.split(' ').filter(|w| !w.is_empty()) {
            if word.starts_with('#') {
                break;
            }
            words.push(word.to_owned());
        }
    }
    words
}

/// Split decoded text into Perl readline records, each keeping its `\n`.
pub fn lines_of(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// Read the ignore list: valid RFC 822 addresses, one per line.
fn ignore_list() -> Vec<String> {
    let file = which_conf(".get_maintainer.ignore");
    if !perl::is_file(&file) {
        return vec![];
    }
    // A blank line (after removing the comment) takes `next`; others end
    // with the `if (rfc822_valid(...))` statement.
    let reader = Reader::handle(
        222,
        |prev| {
            let t = prev.trim();
            if t.split('#').next().unwrap_or("").trim().is_empty() {
                222
            } else {
                231
            }
        },
        "$ignore",
    );
    let text = match perl::read_text(&file, reader) {
        Opened::Text(t) => t,
        Opened::Failed => {
            perl::warn(&format!(
                "{}: Can't find a readable .get_maintainer.ignore file {}\n",
                perl::program(),
                perl::errno_text()
            ));
            perl::warn(&format!(
                "readline() on closed filehandle $ignore at {} line 222.\n",
                perl::program()
            ));
            return vec![];
        }
    };
    let mut out = Vec::new();
    for line in lines_of(&text) {
        let line = line
            .sub(r"\s*\n?$", "")
            .sub(r"^\s*", "")
            .sub(r"\s+$", "")
            .sub(r"#.*$", "");
        if line.has(r"^\s*$") {
            continue;
        }
        if rfc822_valid(&line) {
            out.push(line);
        }
    }
    out
}

/// The parsed command line: options, file arguments and ignore list.
pub struct Parsed {
    pub opt: Options,
    pub files: Vec<String>,
    pub ignore: Vec<String>,
}

pub fn parse(args: Vec<String>) -> Parsed {
    let mut argv = config_words();
    argv.extend(args);
    let ignore = ignore_list();
    if argv.len() > 1 && argv.iter().any(|a| a.has(r"^-{1,2}self-test(?:=|$)")) {
        perl::die(&format!(
            "{}: using --self-test does not allow any other option or argument\n",
            perl::program()
        ));
    }
    let mut opt = Options::default();
    let mut files = Vec::new();
    if !getoptions(argv, &mut opt, &mut files) {
        perl::die(&format!(
            "{}: invalid argument - use --help if necessary\n",
            perl::program()
        ));
    }
    Parsed { opt, files, ignore }
}

/// The usage text with values after option parsing.
pub fn usage(opt: &Options) -> String {
    let b = |v: bool| u8::from(v).to_string();
    include_str!("../data/usage.txt")
        .replace(
            "${signature_pattern}",
            "(Signed-off-by:|Reviewed-by:|Acked-by:)",
        )
        .replace("${penguin_chiefs}", "(Linus Torvalds)")
        .replace(
            "$email_git_all_signature_types",
            &b(opt.git_all_signature_types),
        )
        .replace("$email_git_fallback", &b(opt.git_fallback))
        .replace(
            "$email_git_min_signatures",
            &opt.git_min_signatures.to_string(),
        )
        .replace(
            "$email_git_max_maintainers",
            &opt.git_max_maintainers.to_string(),
        )
        .replace("$email_git_min_percent", &opt.git_min_percent.to_string())
        .replace("$email_git_since", &opt.git_since)
        .replace("$email_hg_since", &opt.hg_since)
        .replace("$keywords_in_file", &b(opt.keywords_in_file))
        .replace("$keywords", &b(opt.keywords))
        .replace("$email_use_mailmap", &b(opt.mailmap))
        .replace("$V", crate::VERSION)
        .replace("$P", &perl::program())
        .replace("\\*", "*")
        .replace("\\@", "@")
}
