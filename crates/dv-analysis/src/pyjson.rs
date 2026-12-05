//! Emulation of CPython's `json.JSONDecodeError` messages (C scanner) for text that
//! `serde_json` rejected, so user-visible validator/loader messages match the Python original.
//!
//! Known gap: Python accepts `NaN`, `Infinity` and `-Infinity` literals; serde_json does not, so
//! such lines are reported as invalid here (the fallback message is serde's own text).

struct Scan<'a> {
    s: &'a [char],
}

type Res<T> = Result<T, (String, usize)>;

fn ws(s: &[char], mut i: usize) -> usize {
    while i < s.len() && matches!(s[i], ' ' | '\t' | '\n' | '\r') {
        i += 1;
    }
    i
}

impl Scan<'_> {
    fn value(&self, idx: usize) -> Res<usize> {
        let s = self.s;
        let expecting = || ("Expecting value".to_string(), idx);
        match s.get(idx).copied() {
            Some('"') => self.string(idx + 1),
            Some('{') => self.object(idx + 1),
            Some('[') => self.array(idx + 1),
            Some('n') if lit(s, idx, "null") => Ok(idx + 4),
            Some('t') if lit(s, idx, "true") => Ok(idx + 4),
            Some('f') if lit(s, idx, "false") => Ok(idx + 5),
            Some('N') if lit(s, idx, "NaN") => Ok(idx + 3),
            Some('I') if lit(s, idx, "Infinity") => Ok(idx + 8),
            Some('-') if lit(s, idx, "-Infinity") => Ok(idx + 9),
            Some(c) if c == '-' || c.is_ascii_digit() => self.number(idx).ok_or_else(expecting),
            _ => Err(expecting()),
        }
    }

    fn number(&self, start: usize) -> Option<usize> {
        let s = self.s;
        let digit = |i: usize| s.get(i).is_some_and(char::is_ascii_digit);
        let mut i = start;
        if s[i] == '-' {
            i += 1;
        }
        if !digit(i) {
            return None;
        }
        if s[i] == '0' {
            i += 1;
        } else {
            while digit(i) {
                i += 1;
            }
        }
        if s.get(i) == Some(&'.') && digit(i + 1) {
            i += 1;
            while digit(i) {
                i += 1;
            }
        }
        if matches!(s.get(i), Some('e' | 'E')) {
            let mut j = i + 1;
            if matches!(s.get(j), Some('+' | '-')) {
                j += 1;
            }
            if digit(j) {
                while digit(j) {
                    j += 1;
                }
                i = j;
            }
        }
        Some(i)
    }

    /// `begin` is the index just after the opening quote.
    fn string(&self, begin: usize) -> Res<usize> {
        let s = self.s;
        let unterminated = || ("Unterminated string starting at".to_string(), begin - 1);
        let mut i = begin;
        loop {
            let c = *s.get(i).ok_or_else(unterminated)?;
            match c {
                '"' => return Ok(i + 1),
                '\\' => {
                    let esc = *s.get(i + 1).ok_or_else(unterminated)?;
                    if esc == 'u' {
                        let ok =
                            i + 6 < s.len() && s[i + 2..i + 6].iter().all(char::is_ascii_hexdigit);
                        if !ok {
                            return Err(("Invalid \\uXXXX escape".into(), i + 1));
                        }
                        i += 6;
                    } else if matches!(esc, '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') {
                        i += 2;
                    } else {
                        return Err(("Invalid \\escape".into(), i));
                    }
                }
                c if (c as u32) < 0x20 => {
                    return Err(("Invalid control character at".into(), i));
                }
                _ => i += 1,
            }
        }
    }

    fn object(&self, mut end: usize) -> Res<usize> {
        let s = self.s;
        let prop = |at: usize| {
            (
                "Expecting property name enclosed in double quotes".to_string(),
                at,
            )
        };
        end = ws(s, end);
        match s.get(end) {
            Some('}') => return Ok(end + 1),
            Some('"') => {}
            _ => return Err(prop(end)),
        }
        loop {
            end = self.string(end + 1)?;
            end = ws(s, end);
            if s.get(end) != Some(&':') {
                return Err(("Expecting ':' delimiter".into(), end));
            }
            end = ws(s, end + 1);
            end = self.value(end)?;
            end = ws(s, end);
            match s.get(end) {
                Some('}') => return Ok(end + 1),
                Some(',') => {}
                _ => return Err(("Expecting ',' delimiter".into(), end)),
            }
            end = ws(s, end + 1);
            if s.get(end) != Some(&'"') {
                return Err(prop(end));
            }
        }
    }

    fn array(&self, mut end: usize) -> Res<usize> {
        let s = self.s;
        end = ws(s, end);
        if s.get(end) == Some(&']') {
            return Ok(end + 1);
        }
        loop {
            end = self.value(end)?;
            end = ws(s, end);
            match s.get(end) {
                Some(']') => return Ok(end + 1),
                Some(',') => {}
                _ => return Err(("Expecting ',' delimiter".into(), end)),
            }
            end = ws(s, end + 1);
        }
    }
}

fn lit(s: &[char], i: usize, word: &str) -> bool {
    word.chars()
        .enumerate()
        .all(|(k, c)| s.get(i + k) == Some(&c))
}

/// The text of Python's `json.JSONDecodeError` for `text`, or `None` when Python would accept it.
pub fn decode_error(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let sc = Scan { s: &chars };
    let start = ws(&chars, 0);
    let (msg, pos) = match sc.value(start) {
        Ok(end) => {
            let end = ws(&chars, end);
            if end == chars.len() {
                return None;
            }
            ("Extra data".to_string(), end)
        }
        Err(e) => e,
    };
    let lineno = chars[..pos].iter().filter(|c| **c == '\n').count() + 1;
    let colno = match chars[..pos].iter().rposition(|c| *c == '\n') {
        Some(nl) => pos - nl,
        None => pos + 1,
    };
    Some(format!("{msg}: line {lineno} column {colno} (char {pos})"))
}

/// Message for a line serde rejected: Python's wording when we can reproduce it, else serde's.
pub fn message(text: &str, fallback: &serde_json::Error) -> String {
    decode_error(text).unwrap_or_else(|| fallback.to_string())
}

#[cfg(test)]
mod tests {
    use super::decode_error;

    #[test]
    fn matches_cpython_messages() {
        let cases = [
            (
                "{not json",
                "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)",
            ),
            ("invalid", "Expecting value: line 1 column 1 (char 0)"),
            ("", "Expecting value: line 1 column 1 (char 0)"),
            (
                "{\"a\" 1}",
                "Expecting ':' delimiter: line 1 column 6 (char 5)",
            ),
            (
                "{\"a\":1 \"b\":2}",
                "Expecting ',' delimiter: line 1 column 8 (char 7)",
            ),
            ("[1,]", "Expecting value: line 1 column 4 (char 3)"),
            ("[1 2]", "Expecting ',' delimiter: line 1 column 4 (char 3)"),
            ("{\"a\":1} x", "Extra data: line 1 column 9 (char 8)"),
            (
                "\"abc",
                "Unterminated string starting at: line 1 column 1 (char 0)",
            ),
            ("\"a\\xb\"", "Invalid \\escape: line 1 column 3 (char 2)"),
            (
                "\"\\u12\"",
                "Invalid \\uXXXX escape: line 1 column 3 (char 2)",
            ),
            (
                "[\"a\nb\"]",
                "Invalid control character at: line 1 column 4 (char 3)",
            ),
            (
                "{\"a\":\n tru}",
                "Expecting value: line 2 column 2 (char 7)",
            ),
            ("-", "Expecting value: line 1 column 1 (char 0)"),
            ("01", "Extra data: line 1 column 2 (char 1)"),
        ];
        for (text, want) in cases {
            assert_eq!(decode_error(text).as_deref(), Some(want), "{text:?}");
        }
        assert_eq!(decode_error("[1, {\"a\": [null, 2.5e3]}]"), None);
    }
}
