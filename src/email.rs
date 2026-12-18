// SPDX-License-Identifier: GPL-2.0-only
//! Address parsing and formatting, RFC 822 validation, mailmap and file
//! email extraction.
use crate::perl::{self, Opened, Reader};
use crate::regex::{self, Match, re};
use std::collections::HashMap;
use std::sync::OnceLock;

/// `escape_name`: quote names with characters outside ASCII `\w`, space
/// and `-`, escaping unescaped double quotes.
pub fn escape_name(name: &str) -> String {
    let must_quote = name
        .chars()
        .any(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == ' ' || c == '-'));
    if !must_quote {
        return name.to_owned();
    }
    let escaped = name.gsub(r#"(?<!\\)""#, r#"\""#);
    format!("\"{escaped}\"")
}

/// Trim, strip one leading and one trailing `"`, then `escape_name`.
fn normalize_name(name: &str) -> String {
    let trimmed = name.gsub(r"^\s+|\s+$", "");
    let unquoted = trimmed.gsub(r#"^"|"$"#, "");
    escape_name(&unquoted)
}

/// `parse_email`: (name, address).
pub fn parse_email(text: &str) -> (String, String) {
    let (name, address) = if let Some(m) = text.cap_f(r"^([^<]+)<(.+@.*)>.*$", 0) {
        (m.str(1).to_owned(), m.str(2).to_owned())
    } else if let Some(m) = text.cap(r"^\s*<(.+@\S*)>.*$") {
        (String::new(), m.str(1).to_owned())
    } else if let Some(m) = text.cap(r"^(.+@\S*).*$") {
        (String::new(), m.str(1).to_owned())
    } else {
        (String::new(), String::new())
    };
    (normalize_name(&name), address.gsub(r"^\s+|\s+$", ""))
}

/// `format_email`.
pub fn format_email(name: &str, address: &str, usename: bool) -> String {
    let name = normalize_name(name);
    let address = address.gsub(r"^\s+|\s+$", "");
    if usename {
        if name.is_empty() {
            address
        } else {
            format!("{name} <{address}>")
        }
    } else {
        address
    }
}

const LWSP: &str = r"(?:(?:\r\n)?[ \t])";
const CHAR: &str = r"[\000-\377]";

/// `make_rfc822re`, built from the same pieces as upstream.
fn rfc822re() -> &'static str {
    static RE: OnceLock<String> = OnceLock::new();
    RE.get_or_init(|| {
        let specials = r#"()<>@,;:\\".\[\]"#;
        let controls = r"\000-\037\177";
        let dtext = r"[^\[\]\r\\]";
        let domain_literal = format!(r"\[(?:{dtext}|\\.)*\]{LWSP}*");
        let quoted_string = format!(r#""(?:[^\"\r\\]|\\.|{LWSP})*"{LWSP}*"#);
        let atom = format!(r#"[^{specials} {controls}]+(?:{LWSP}+|\Z|(?=[\["{specials}]))"#);
        let word = format!("(?:{atom}|{quoted_string})");
        let localpart = format!(r"{word}(?:\.{LWSP}*{word})*");
        let sub_domain = format!("(?:{atom}|{domain_literal})");
        let domain = format!(r"{sub_domain}(?:\.{LWSP}*{sub_domain})*");
        let addr_spec = format!("{localpart}@{LWSP}*{domain}");
        let phrase = format!("{word}*");
        let route = format!("(?:@{domain}(?:,@{LWSP}*{domain})*:{LWSP}*)");
        let route_addr = format!(r"\<{LWSP}*{route}?{addr_spec}\>{LWSP}*");
        let mailbox = format!("(?:{addr_spec}|{phrase}{route_addr})");
        let group = format!(r"{phrase}:{LWSP}*(?:{mailbox}(?:,\s*{mailbox})*)?;\s*");
        let address = format!("(?:{mailbox}|{group})");
        format!("{LWSP}*{address}")
    })
}

/// `rfc822_strip_comments`: replace comments outside quotes with a space.
fn strip_comments(s: &str) -> String {
    let pattern = r#"^((?:[^"\\]|\\.)*(?:"(?:[^"\\]|\\.)*"(?:[^"\\]|\\.)*)*)\((?:[^()\\]|\\.)*\)"#;
    let mut s = s.to_owned();
    loop {
        let (next, count) = re(pattern, regex::DOTALL)
            .expect("rfc822 comment pattern")
            .replace(&s, false, |m| format!("{} ", m.str(1)));
        if count == 0 {
            return s;
        }
        s = next;
    }
}

fn latin1_only(s: &str) -> bool {
    re(&format!("^{CHAR}*$"), 0)
        .expect("char pattern")
        .is_match(s)
}

/// `rfc822_valid`.
pub fn rfc822_valid(s: &str) -> bool {
    let s = strip_comments(s);
    re(&format!("^{}$", rfc822re()), regex::DOTALL)
        .expect("rfc822 pattern")
        .is_match(&s)
        && latin1_only(&s)
}

/// `rfc822_validlist` in list context: `None` when invalid, else the
/// addresses found.
pub fn rfc822_validlist(s: &str) -> Option<Vec<String>> {
    let s = strip_comments(s);
    let r = rfc822re();
    let whole = re(&format!("^(?:{r})?(?:,(?:{r})?)*$"), regex::DOTALL).expect("rfc822 list");
    if !(whole.is_match(&s) && latin1_only(&s)) {
        return None;
    }
    let each = re(&format!("(?:^|,{LWSP}*)({r})"), regex::DOTALL).expect("rfc822 item");
    Some(each.all(&s).iter().map(|m| m.str(1).to_owned()).collect())
}

/// The parsed `.mailmap`.
#[derive(Default)]
pub struct Mailmap {
    names: HashMap<String, String>,
    addresses: HashMap<String, String>,
}

impl Mailmap {
    /// `read_mailmap`: empty unless enabled and present.
    pub fn read(enabled: bool) -> Self {
        let mut map = Self::default();
        if !enabled || !perl::is_file("./.mailmap") {
            return map;
        }
        // A blank line (after removing the comment) takes `next`; every
        // branch of the `if` chain declares a `my` variable.
        let reader = Reader::handle(
            487,
            |prev| {
                if prev.split('#').next().unwrap_or("").trim().is_empty() {
                    487
                } else {
                    499
                }
            },
            "$mailmap_file",
        );
        let text = match perl::read_text("./.mailmap", reader) {
            Opened::Text(t) => t,
            Opened::Failed => {
                perl::warn(&format!(
                    "{}: Can't open .mailmap: {}\n",
                    perl::program(),
                    perl::errno_text()
                ));
                perl::warn(&format!(
                    "readline() on closed filehandle $mailmap_file at {} line 487.\n",
                    perl::program()
                ));
                return map;
            }
        };
        for line in crate::cli::lines_of(&text) {
            let line = line.sub(r"#.*$", "").gsub(r"^\s+|\s+$", "");
            if line.has(r"^\s*$") {
                continue;
            }
            if let Some(m) = line.cap(r"^([^<]+)<([^>]+)>$") {
                let real = m.str(1).sub(r"\s+$", "");
                let (name, address) = parse_email(&format!("{real} <{}>", m.str(2)));
                map.names.insert(address, name);
            } else if let Some(m) = line.cap(r"^<([^>]+)>\s*<([^>]+)>$") {
                map.addresses
                    .insert(m.str(2).to_owned(), m.str(1).to_owned());
            } else if let Some(m) = line.cap(r"^(.+)<([^>]+)>\s*<([^>]+)>$") {
                let real = m.str(1).sub(r"\s+$", "");
                let (name, address) = parse_email(&format!("{real} <{}>", m.str(2)));
                map.names.insert(m.str(3).to_owned(), name);
                map.addresses.insert(m.str(3).to_owned(), address);
            } else if let Some(m) = line.cap(r"^(.+)<([^>]+)>\s*(.+)\s*<([^>]+)>$") {
                let real = m.str(1).sub(r"\s+$", "");
                let (name, address) = parse_email(&format!("{real} <{}>", m.str(2)));
                let wrong = m.str(3).sub(r"\s+$", "");
                let (wname, waddress) = parse_email(&format!("{wrong} <{}>", m.str(4)));
                let key = format_email(&wname, &waddress, true);
                map.names.insert(key.clone(), name);
                map.addresses.insert(key, address);
            }
        }
        map
    }

    /// `mailmap_email`.
    pub fn map(&self, line: &str) -> String {
        let (name, address) = parse_email(line);
        let key = format_email(&name, &address, true);
        let (mut real_name, mut real_address) = (name, address.clone());
        if self.names.contains_key(&key) || self.addresses.contains_key(&key) {
            if let Some(n) = self.names.get(&key) {
                real_name = n.clone();
            }
            if let Some(a) = self.addresses.get(&key) {
                real_address = a.clone();
            }
        } else {
            if let Some(n) = self.names.get(&address) {
                real_name = n.clone();
            }
            if let Some(a) = self.addresses.get(&address) {
                real_address = a.clone();
            }
        }
        format_email(&real_name, &real_address, true)
    }
}

/// The candidate addresses `maintainers_in_file` extracts from text.
pub fn file_addresses(text: &str) -> Vec<String> {
    let pattern = r#"[\p{L}"' ,.+-]*\s*[,]*\s*[(<{]{0,1}[A-Za-z0-9_.+-]+@[A-Za-z0-9.-]+\.[A-Za-z0-9]+[)>}]{0,1}"#;
    re(pattern, 0)
        .expect("file email pattern")
        .all(text)
        .iter()
        .map(|m| m.str(0).to_owned())
        .collect()
}

/// `clean_file_emails`.
pub fn clean_file_emails(found: Vec<String>, usename: bool) -> Vec<String> {
    found
        .into_iter()
        .map(|email| {
            let email = email.gsub(
                r"[(<{]{0,1}([A-Za-z0-9_.+-]+@[A-Za-z0-9.-]+)[)>}]{0,1}",
                "<$1>",
            );
            let (name, address) = parse_email(&email);
            let name = name.sub(r#"^"(.*)"$"#, "$1");
            let mut parts = re(r"[^\p{L}',.+-]", 0).expect("split pattern").split(&name);
            parts.retain(|p| !p.has(r"^['\,\.\+-]$"));
            let mut name = if parts.len() > 2 {
                let n = parts.len();
                let (first, middle, last) = (&parts[n - 3], &parts[n - 2], &parts[n - 1]);
                let initial = |s: &str| {
                    let len = s.chars().count();
                    (len == 1 && s.has(r"\p{L}")) || (len == 2 && s.ends_with('.'))
                };
                let short = |s: &str| {
                    let len = s.chars().count();
                    len == 1 || (len == 2 && s.ends_with('.'))
                };
                if initial(first) || short(middle) {
                    format!("{first} {middle} {last}")
                } else {
                    format!("{middle} {last}")
                }
            } else {
                parts.join(" ")
            };
            if name.chars().last().is_some_and(|c| c == ',' || c == '.') {
                name.pop();
            }
            if name.chars().next().is_some_and(|c| c == ',' || c == '.') {
                name.remove(0);
            }
            format_email(&name, &address, usename)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format() {
        assert_eq!(
            parse_email("Alice <a@b.org>"),
            ("Alice".into(), "a@b.org".into())
        );
        assert_eq!(parse_email("<a@b.org>"), (String::new(), "a@b.org".into()));
        assert_eq!(
            format_email("Jürgen", "j@x.org", true),
            "\"Jürgen\" <j@x.org>"
        );
        assert_eq!(format_email(r#""A, B""#, "x@y", true), "\"A, B\" <x@y>");
    }

    #[test]
    fn rfc822() {
        assert!(rfc822_valid("Alice Example <alice@example.org>"));
        assert!(!rfc822_valid("not an address"));
        assert_eq!(
            rfc822_validlist("a@b.org, c@d.org").map(|v| v.len()),
            Some(2)
        );
    }
}
