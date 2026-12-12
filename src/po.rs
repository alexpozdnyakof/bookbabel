//! Minimal gettext PO catalog reader/writer.
//!
//! Supports what mdbook-xgettext/mdbook-gettext produce: comment lines
//! (`# ...`), `msgid`/`msgstr` strings with C-style escapes, and multiline
//! `""`-continuation blocks. The standard PO header entry (`msgid ""`) is
//! captured verbatim into `Catalog::header`; everything else round-trips
//! through `Entry { comments, msgid, msgstr }`.

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Raw comment lines (each including the leading `#`), in file order.
    pub comments: Vec<String>,
    pub msgid: String,
    pub msgstr: String,
}

impl Entry {
    pub fn is_fuzzy(&self) -> bool {
        self.comments.iter().any(|c| {
            c.starts_with("#,") && c[2..].split(',').any(|f| f.trim() == "fuzzy")
        })
    }

    pub fn set_fuzzy(&mut self, fuzzy: bool) {
        if fuzzy == self.is_fuzzy() {
            return;
        }
        if fuzzy {
            if let Some(pos) = self
                .comments
                .iter()
                .rposition(|c| c.starts_with("#,"))
            {
                let flags = self.comments[pos]
                    .trim_start_matches("#,")
                    .split(',')
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .chain(std::iter::once("fuzzy"))
                    .collect::<Vec<_>>()
                    .join(", ");
                self.comments[pos] = format!("#, {flags}");
            } else {
                self.comments.push("#, fuzzy".to_string());
            }
        } else {
            let mut out = Vec::with_capacity(self.comments.len());
            for c in self.comments.drain(..) {
                if c.starts_with("#,") {
                    let rest = c[2..]
                        .split(',')
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty() && *s != "fuzzy")
                        .collect::<Vec<_>>();
                    if !rest.is_empty() {
                        out.push(format!("#, {}", rest.join(", ")));
                    }
                } else {
                    out.push(c);
                }
            }
            self.comments = out;
        }
    }
}

#[derive(Debug, Clone)]
pub struct Catalog {
    pub entries: Vec<Entry>,
    /// Serialized PO header (comments + `msgid ""` block). Written back
    /// verbatim before all entries.
    pub header: String,
}

#[derive(PartialEq, Clone, Copy)]
enum Field {
    None,
    Id,
    Str,
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }
    out
}

/// Parse a single `"..."` payload (content between the outer quotes).
fn parse_quoted(line: &str) -> Option<String> {
    let line = line.trim();
    let inner = line.strip_prefix('"')?.strip_suffix('"')?;
    Some(unescape(inner))
}

/// Serialize one PO string field, splitting at newlines into continuation
/// lines exactly like gettext tooling does.
fn po_string(key: &str, value: &str) -> String {
    if value.is_empty() {
        return format!("{key} \"\"\n");
    }
    let mut s = String::new();
    let mut rest = value;
    let mut first = true;
    while !rest.is_empty() {
        let (chunk, tail) = match rest.find('\n') {
            Some(i) => (&rest[..=i], &rest[i + 1..]),
            None => (rest, ""),
        };
        if first {
            s.push_str(&format!("{key} \"{}\"\n", escape(chunk)));
            first = false;
        } else {
            s.push_str(&format!("\"{}\"\n", escape(chunk)));
        }
        rest = tail;
    }
    s
}

pub fn parse(text: &str) -> Result<Catalog, String> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut comments: Vec<String> = Vec::new();
    let mut msgid = String::new();
    let mut msgstr = String::new();
    let mut field = Field::None;
    let mut entry_open = false;

    macro_rules! flush {
        () => {{
            if entry_open {
                entries.push(Entry {
                    comments: std::mem::take(&mut comments),
                    msgid: std::mem::take(&mut msgid),
                    msgstr: std::mem::take(&mut msgstr),
                });
                #[allow(unused_assignments)]
                {
                    entry_open = false;
                }
            }
            #[allow(unused_assignments)]
            {
                field = Field::None;
            }
        }};
    }

    for raw in text.lines() {
        let line = raw.trim_end();
        if line.starts_with("#~") {
            continue; // obsolete entry left by msgmerge/po4a
        }
        if line.starts_with('#') {
            comments.push(line.to_string());
            continue;
        }
        if let Some(payload) = line.strip_prefix("msgid ") {
            if entry_open {
                flush!();
            }
            msgid = parse_quoted(payload).ok_or_else(|| format!("bad msgid line: {raw}"))?;
            entry_open = true;
            field = Field::Id;
        } else if let Some(payload) = line.strip_prefix("msgstr ") {
            if !entry_open {
                return Err(format!("msgstr before msgid: {raw}"));
            }
            msgstr = parse_quoted(payload).ok_or_else(|| format!("bad msgstr line: {raw}"))?;
            field = Field::Str;
        } else if line.starts_with('"') {
            let payload =
                parse_quoted(line).ok_or_else(|| format!("bad continuation line: {raw}"))?;
            match field {
                Field::Id => msgid.push_str(&payload),
                Field::Str => msgstr.push_str(&payload),
                Field::None => return Err(format!("continuation outside entry: {raw}")),
            }
        } else if line.is_empty() {
            flush!();
        } else {
            return Err(format!("unrecognized line: {raw}"));
        }
    }
    flush!();

    // Extract the standard PO header entry (msgid "") into `header`.
    let mut header = String::new();
    if !entries.is_empty() && entries[0].msgid.is_empty() {
        let h = entries.remove(0);
        for c in &h.comments {
            header.push_str(c);
            header.push('\n');
        }
        header.push_str(&po_string("msgid", &h.msgid));
        header.push_str(&po_string("msgstr", &h.msgstr));
        header.push('\n');
    }

    Ok(Catalog { entries, header })
}

/// `msgfmt` requires translated entries to keep the same leading/trailing
/// newlines as `msgid`; LLM responses are usually trimmed.
fn normalize_newlines(msgid: &str, msgstr: &str) -> String {
    if msgstr.is_empty() {
        return String::new();
    }
    let mut s = msgstr.to_string();
    if msgid.starts_with('\n') && !s.starts_with('\n') {
        s.insert(0, '\n');
    }
    if msgid.ends_with('\n') && !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

pub fn save(cat: &Catalog) -> String {
    let mut out = String::new();
    if !cat.header.is_empty() {
        out.push_str(&cat.header);
    }
    for e in &cat.entries {
        for c in &e.comments {
            out.push_str(c);
            out.push('\n');
        }
        out.push_str(&po_string("msgid", &e.msgid));
        let msgstr = normalize_newlines(&e.msgid, &e.msgstr);
        out.push_str(&po_string("msgstr", &msgstr));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# header comment\nmsgid \"\"\nmsgstr \"\"\n\"Content-Type: text/plain; charset=UTF-8\\n\"\n\n#: src/a.md:1\n#, fuzzy\nmsgid \"Hello\"\nmsgstr \"Привет\"\n\nmsgid \"World\"\nmsgstr \"\"\n";

    #[test]
    fn parse_extracts_header() {
        let cat = parse(SAMPLE).unwrap();
        assert_eq!(cat.entries.len(), 2);
        assert!(cat.header.contains("Content-Type"));
        assert!(cat.header.contains("# header comment"));
        assert_eq!(cat.entries[0].msgid, "Hello");
        assert_eq!(cat.entries[0].msgstr, "Привет");
        assert!(cat.entries[0].is_fuzzy());
        assert!(!cat.entries[1].is_fuzzy());
    }

    #[test]
    fn roundtrip_is_stable() {
        let cat = parse(SAMPLE).unwrap();
        let out = save(&cat);
        let cat2 = parse(&out).unwrap();
        assert_eq!(cat.entries, cat2.entries);
        assert_eq!(cat.header, cat2.header);
        // and a third pass must not drift
        let out2 = save(&cat2);
        assert_eq!(out, out2);
    }

    #[test]
    fn multiline_and_escapes() {
        let src = "msgid \"\"\nmsgstr \"\"\n\"Project: x\\n\"\n\nmsgid \"\"\n\"line1\\n\"\n\"quote \\\" x\"\nmsgstr \"\"\n\"перевод\\n\"\n\"две строки\"\n";
        let cat = parse(src).unwrap();
        assert_eq!(cat.entries.len(), 1);
        assert_eq!(cat.entries[0].msgid, "line1\nquote \" x");
        assert_eq!(cat.entries[0].msgstr, "перевод\nдве строки");
    }

    #[test]
    fn save_normalizes_trailing_newlines() {
        let cat = parse("msgid \"\"\nmsgstr \"\"\n\"Language: ru\\n\"\n\nmsgid \"<ul>\\n\"\n\"</ul>\\n\"\nmsgstr \"<ul>\\n\"\n\"</ul>\"\n").unwrap();
        let saved = save(&cat);
        assert!(saved.contains("\"</ul>\\n\"\n"));
        let reparsed = parse(&saved).unwrap();
        assert_eq!(reparsed.entries[0].msgstr, "<ul>\n</ul>\n");
    }

    #[test]
    fn set_fuzzy_toggle() {
        let mut e = Entry {
            comments: vec!["#: src/a.md:1".into()],
            msgid: "a".into(),
            msgstr: "b".into(),
        };
        e.set_fuzzy(true);
        assert!(e.is_fuzzy());
        e.set_fuzzy(false);
        assert!(!e.is_fuzzy());
        assert_eq!(e.comments, vec!["#: src/a.md:1".to_string()]);
    }

    #[test]
    fn set_fuzzy_merges_into_existing_flags_line() {
        let mut e = Entry {
            comments: vec!["#, python-format".into()],
            msgid: "a".into(),
            msgstr: "b".into(),
        };
        e.set_fuzzy(true);
        assert_eq!(e.comments, vec!["#, python-format, fuzzy".to_string()]);
        e.set_fuzzy(false);
        assert_eq!(e.comments, vec!["#, python-format".to_string()]);
    }
}
