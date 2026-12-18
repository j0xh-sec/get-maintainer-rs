// SPDX-License-Identifier: GPL-2.0-only
//! Text and JSON output.
use crate::email::parse_email;
use crate::regex::Match;

/// `output(list)`: one item per line, or joined by the separator.
pub fn output(items: &[String], multiline: bool, separator: &str) -> String {
    if items.is_empty() {
        return String::new();
    }
    if multiline {
        items.iter().map(|i| format!("{i}\n")).collect()
    } else {
        format!("{}\n", items.join(separator))
    }
}

/// JSON::PP string encoding (characters stay as they are; the result is
/// later encoded to UTF-8 bytes).
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_array(items: &[String]) -> String {
    format!(
        "[{}]",
        items
            .iter()
            .map(|i| json_string(i))
            .collect::<Vec<_>>()
            .join(",")
    )
}

pub struct JsonParts<'a> {
    pub maintainers: &'a [String],
    pub roles: bool,
    pub scm: Option<&'a [String]>,
    pub status: Option<&'a [String]>,
    pub subsystem: Option<&'a [String]>,
    pub web: Option<&'a [String]>,
    pub bug: Option<&'a [String]>,
}

/// The JSON document as UTF-8 text with sorted keys and no spaces.
fn json_text(p: &JsonParts<'_>) -> String {
    let mut entries = Vec::new();
    for m in p.maintainers {
        let (address, role) = match m.cap(r"^(.*?)\s+\((.+)\)\s*$").filter(|_| p.roles) {
            Some(c) => (c.str(1).to_owned(), Some(c.str(2).to_owned())),
            None => (m.clone(), None),
        };
        let (name, email) = parse_email(&address);
        let mut fields = vec![("email", email), ("name", name)];
        if let Some(r) = role.filter(|r| !r.is_empty()) {
            fields.push(("role", r));
        }
        let body: Vec<String> = fields
            .iter()
            .map(|(k, v)| format!("{}:{}", json_string(k), json_string(v)))
            .collect();
        entries.push(format!("{{{}}}", body.join(",")));
    }
    // Keys in sorted order: bug, maintainers, scm, status, subsystem, web.
    let mut doc = Vec::new();
    if let Some(v) = p.bug {
        doc.push(format!("\"bug\":{}", json_array(v)));
    }
    doc.push(format!("\"maintainers\":[{}]", entries.join(",")));
    for (key, value) in [
        ("scm", p.scm),
        ("status", p.status),
        ("subsystem", p.subsystem),
        ("web", p.web),
    ] {
        if let Some(v) = value {
            doc.push(format!("\"{key}\":{}", json_array(v)));
        }
    }
    format!("{{{}}}\n", doc.join(","))
}

/// The bytes upstream writes: JSON::PP's UTF-8 bytes, each treated as a
/// character and encoded again by the UTF-8 output layer.
pub fn json_bytes(p: &JsonParts<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    for &b in json_text(p).as_bytes() {
        if b < 0x80 {
            out.push(b);
        } else {
            let mut buf = [0u8; 4];
            out.extend_from_slice(char::from(b).encode_utf8(&mut buf).as_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_double_encodes_and_sorts() {
        let m = vec!["\"Jürgen\" <j@x.org> (maintainer:X)".to_owned()];
        let parts = JsonParts {
            maintainers: &m,
            roles: true,
            scm: None,
            status: None,
            subsystem: None,
            web: None,
            bug: None,
        };
        let bytes = json_bytes(&parts);
        let text = String::from_utf8(bytes).unwrap();
        assert_eq!(
            text,
            "{\"maintainers\":[{\"email\":\"j@x.org\",\"name\":\"\\\"JÃ¼rgen\\\"\",\"role\":\"maintainer:X\"}]}\n"
        );
    }
}
