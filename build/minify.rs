//! Deterministic minifiers for the embedded UI. Pure functions with no
//! dependencies: `build.rs` runs them on every asset, and the crate compiles
//! them again under `cfg(test)` to keep them covered (`src/assets.rs`).
//!
//! They only drop what an engine ignores: comments, indentation, and spaces or
//! line breaks between tokens. Nothing is renamed, reordered or rewritten.

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// Index just past the quoted string that starts at `start`.
fn skip_string(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b if b == quote => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// Index just past the template literal that starts at `start`, `${...}` included.
fn skip_template(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => return i + 1,
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                let mut depth = 1usize;
                i += 2;
                while i < bytes.len() && depth > 0 {
                    match bytes[i] {
                        b'{' => depth += 1,
                        b'}' => depth -= 1,
                        b'\'' | b'"' => {
                            i = skip_string(bytes, i);
                            continue;
                        }
                        b'`' => {
                            i = skip_template(bytes, i);
                            continue;
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    bytes.len()
}

/// Index just past the regular expression literal (flags included) at `start`.
fn skip_regex(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    let mut in_class = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => {
                i += 1;
                while i < bytes.len() && is_word(bytes[i]) {
                    i += 1;
                }
                return i;
            }
            b'\n' => return i,
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

/// Words after which a `/` starts a regular expression, not a division.
const REGEX_AFTER: &[&str] =
    &["return", "typeof", "case", "in", "of", "delete", "void", "throw", "new", "else", "do", "instanceof"];

/// Drop comments and the whitespace between JavaScript tokens. A line break is
/// kept wherever automatic semicolon insertion could depend on it.
pub fn js(src: &str) -> String {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let (mut space, mut newline) = (false, false);
    // What the last token was: decides between a regex and a division.
    let mut value_before = false;
    let mut regex_before = false;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            space = true;
            newline |= b == b'\n';
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let end = src[i + 2..].find("*/").map_or(bytes.len(), |p| i + 2 + p + 2);
            newline |= src[i..end].contains('\n');
            space = true;
            i = end;
            continue;
        }

        let start = i;
        let mut is_regex = false;
        let is_value;
        if is_word(b) {
            while i < bytes.len() && is_word(bytes[i]) {
                i += 1;
            }
            is_value = !REGEX_AFTER.contains(&&src[start..i]);
        } else {
            match b {
                b'"' | b'\'' => {
                    i = skip_string(bytes, i);
                    is_value = true;
                }
                b'`' => {
                    i = skip_template(bytes, i);
                    is_value = true;
                }
                b'/' if !value_before => {
                    i = skip_regex(bytes, i);
                    is_regex = true;
                    is_value = true;
                }
                _ => {
                    i += 1;
                    is_value = matches!(b, b')' | b']' | b'}');
                }
            }
        }

        if let Some(&prev) = out.as_bytes().last() {
            // No statement can end after these, and none can start with those.
            let joins = matches!(
                prev,
                b'{' | b'(' | b'[' | b',' | b';' | b':' | b'?' | b'=' | b'&' | b'|' | b'!' | b'~' | b'*' | b'%' | b'<' | b'>' | b'^'
            ) && !regex_before
                || matches!(
                    b,
                    b'}' | b')' | b']' | b',' | b';' | b':' | b'?' | b'=' | b'&' | b'|' | b'*' | b'%' | b'<' | b'>' | b'^' | b'.'
                );
            if newline && !joins {
                out.push('\n');
            } else if space
                && ((is_word(prev) && is_word(b))
                    || (matches!(prev, b'+' | b'-') && prev == b)
                    || (prev.is_ascii_digit() && b == b'.')
                    || (prev == b'/' && b == b'/')
                    || (regex_before && is_word(b)))
            {
                out.push(' ');
            }
        }
        out.push_str(&src[start..i.min(bytes.len())]);
        value_before = is_value;
        regex_before = is_regex;
        (space, newline) = (false, false);
    }
    out
}

/// Drop comments, line breaks, and the spaces around `{`, `}`, `;` and `,`, plus
/// the one after a declaration's colon. Strings and the spaces inside
/// selectors, `calc(...)` and values stay as written.
pub fn css(src: &str) -> String {
    let lines = css_lines(src);
    let bytes = lines.as_bytes();
    let mut out = String::with_capacity(lines.len());
    let mut i = 0;
    let mut space = false;
    let mut parens = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            space = true;
            i += 1;
            continue;
        }
        let start = i;
        if b == b'"' || b == b'\'' {
            i = skip_string(bytes, i);
        } else {
            i += 1;
            while i < bytes.len() && bytes[i] >= 0x80 && bytes[i] < 0xC0 {
                i += 1;
            }
        }
        match b {
            b'(' => parens += 1,
            b')' => parens = parens.saturating_sub(1),
            _ => {}
        }
        let prev = out.as_bytes().last().copied().unwrap_or(b'{');
        let tight = matches!(prev, b'{' | b'}' | b';' | b',')
            || matches!(b, b'{' | b'}' | b';' | b',')
            || (prev == b':' && parens == 0 && ends_with_property(&out));
        if space && !tight {
            out.push(' ');
        }
        if b == b'}' && prev == b';' {
            out.pop();
        }
        out.push_str(&lines[start..i.min(bytes.len())]);
        space = false;
    }
    out
}

/// Whether `out` ends in `property:` right after `{` or `;`, i.e. the colon
/// belongs to a declaration and not to a selector such as `a :hover`.
fn ends_with_property(out: &str) -> bool {
    let Some(head) = out.strip_suffix(':') else { return false };
    let name = head.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '-');
    name.len() < head.len() && name.ends_with(['{', ';'])
}

/// Strip `/* ... */` comments outside string literals, trim each line, and
/// drop empty lines.
fn css_lines(src: &str) -> String {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let bytes = src.as_bytes();
    let mut stripped = String::with_capacity(src.len());
    let mut i = 0;
    let mut seg_start = 0;
    let mut quote: Option<u8> = None;
    let mut escaped = false;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            stripped.push_str(&src[seg_start..i]);
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < bytes.len() { i + 2 } else { bytes.len() };
            seg_start = i;
            continue;
        }
        i += 1;
    }
    stripped.push_str(&src[seg_start..]);

    let mut out = String::with_capacity(stripped.len());
    for line in stripped.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(trimmed);
    }
    out
}

fn starts_with_ignore_ascii_case(haystack: &[u8], pos: usize, needle: &[u8]) -> bool {
    haystack
        .get(pos..pos + needle.len())
        .is_some_and(|slice| slice.eq_ignore_ascii_case(needle))
}

/// Strip `<!-- ... -->` comments outside tags and `<textarea>`/`<pre>`, trim
/// line leading/trailing whitespace outside `<textarea>`/`<pre>`, and drop empty lines.
pub fn html(src: &str) -> String {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let bytes = src.as_bytes();
    let mut stripped = String::with_capacity(src.len());
    let mut i = 0;
    let mut seg_start = 0;
    let mut in_tag = false;
    let mut attr_quote: Option<u8> = None;
    let mut raw_end: Option<&[u8]> = None;

    while i < bytes.len() {
        if let Some(end_tag) = raw_end {
            if starts_with_ignore_ascii_case(bytes, i, end_tag) {
                raw_end = None;
                i += end_tag.len();
                continue;
            }
            i += 1;
            continue;
        }

        let b = bytes[i];
        if in_tag {
            if let Some(q) = attr_quote {
                if b == q {
                    attr_quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                attr_quote = Some(b);
            } else if b == b'>' {
                in_tag = false;
            }
            i += 1;
            continue;
        }

        if b == b'<' {
            if starts_with_ignore_ascii_case(bytes, i, b"<!--") {
                stripped.push_str(&src[seg_start..i]);
                i += 4;
                while i + 2 < bytes.len()
                    && !(bytes[i] == b'-' && bytes[i + 1] == b'-' && bytes[i + 2] == b'>')
                {
                    i += 1;
                }
                i = if i + 2 < bytes.len() { i + 3 } else { bytes.len() };
                seg_start = i;
                continue;
            }
            if starts_with_ignore_ascii_case(bytes, i, b"<textarea")
                && bytes
                    .get(i + 9)
                    .is_some_and(|&c| c == b'>' || c.is_ascii_whitespace())
            {
                raw_end = Some(b"</textarea>");
                i += 9;
                continue;
            }
            if starts_with_ignore_ascii_case(bytes, i, b"<pre")
                && bytes
                    .get(i + 4)
                    .is_some_and(|&c| c == b'>' || c.is_ascii_whitespace())
            {
                raw_end = Some(b"</pre>");
                i += 4;
                continue;
            }
            in_tag = true;
        }
        i += 1;
    }
    stripped.push_str(&src[seg_start..]);

    let mut out = String::with_capacity(stripped.len());
    let mut preserve_tag: Option<&str> = None;
    for line in stripped.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let lower = line.to_ascii_lowercase();
        if let Some(end_marker) = preserve_tag {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(line);
            if lower.contains(end_marker) {
                preserve_tag = None;
            }
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(trimmed);
        if lower.contains("<textarea") && !lower.contains("</textarea>") {
            preserve_tag = Some("</textarea>");
        } else if (lower.contains("<pre>") || lower.contains("<pre ")) && !lower.contains("</pre>") {
            preserve_tag = Some("</pre>");
        }
    }
    out
}

/// Strip all ASCII whitespace outside JSON string literals, respecting `\"` escapes.
pub fn json(src: &str) -> String {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let bytes = src.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut in_string = false;
    let mut escaped = false;

    for &b in bytes {
        if in_string {
            out.push(b);
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
        } else if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            continue;
        } else {
            if b == b'"' {
                in_string = true;
            }
            out.push(b);
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| src.to_string())
}
