//! Lexer: a faithful port of the `tokenizer` in jsonata's `parser.js`.
//!
//! Notes on fidelity:
//! * The source is scanned as UTF-16 code units, exactly like the JS implementation, so every
//!   `position` is a UTF-16 offset (identical to the reference for non-BMP text).
//! * As in the reference, a token's `position` is the offset just **after** the token
//!   (the value of the scan cursor when the token is created), not where it starts.
//! * The lexer is context sensitive: when `prefix` is true a `/` is never a regex start
//!   (the parser passes `true` after an operand has been read).
use crate::error::{Arg, JsonataError, Result};

/// Kind of a lexical token (JS `token.type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Operator,
    Name,
    Variable,
    String,
    Number,
    /// `true`, `false`, `null`
    Value,
    Regex,
}

/// Value carried by a token (JS `token.value`).
#[derive(Debug, Clone, PartialEq)]
pub enum TokenValue {
    /// operator text, name, variable name (without `$`), or string literal contents
    Str(String),
    Num(f64),
    Bool(bool),
    Null,
    /// regex literal: pattern source and flags (`i`/`m` only; the JS port always adds `g`)
    Regex {
        pattern: String,
        flags: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub value: TokenValue,
    /// offset (UTF-16 units) just past the end of the token, as in the reference
    pub position: usize,
}

/// Single character operators / stop characters (the keys of the JS `operators` table that
/// are one char long).
pub fn is_operator_char(c: u16) -> bool {
    matches!(
        c,
        0x2E | 0x5B
            | 0x5D
            | 0x7B
            | 0x7D
            | 0x28
            | 0x29
            | 0x2C
            | 0x40
            | 0x23
            | 0x3B
            | 0x3A
            | 0x3F
            | 0x2B
            | 0x2D
            | 0x2A
            | 0x2F
            | 0x25
            | 0x7C
            | 0x3D
            | 0x3C
            | 0x3E
            | 0x5E
            | 0x26
            | 0x21
            | 0x7E
    )
}

fn is_ws(c: u16) -> bool {
    matches!(c, 0x20 | 0x09 | 0x0A | 0x0D | 0x0B)
}

const EOF: u16 = 0xFFFF;

pub struct Lexer {
    src: Vec<u16>,
    position: usize,
}

/// UTF-16 units to a `String`. Rust strings cannot hold a lone surrogate, so it becomes the
/// noncharacter U+FDD0, which `$encodeUrl` / `$encodeUrlComponent` report as malformed (D3140)
/// like the reference's `URIError` (only in evaluations of expressions for which
/// [`may_have_lone_surrogate`] is true, so a real U+FDD0 in input data is encoded normally).
fn s(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied()).map(|r| r.unwrap_or('\u{FDD0}')).collect()
}

/// Conservative test whether the string literals of expression `src` can contain the
/// lone-surrogate marker U+FDD0: true when the text has a `\uD800`-`\uDFFF` escape anywhere.
pub fn may_have_lone_surrogate(src: &str) -> bool {
    let b = src.as_bytes();
    b.windows(4).any(|w| {
        w[0] == b'\\' && w[1] == b'u' && (w[2] | 0x20) == b'd' && matches!(w[3] | 0x20, b'8'..=b'9' | b'a'..=b'f')
    })
}

impl Lexer {
    pub fn new(source: &str) -> Self {
        Lexer { src: source.encode_utf16().collect(), position: 0 }
    }

    /// Length of the source in UTF-16 units (the position of the `(end)` token).
    pub fn len(&self) -> usize {
        self.src.len()
    }

    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub fn is_empty(&self) -> bool {
        self.src.is_empty()
    }

    fn at(&self, i: usize) -> u16 {
        self.src.get(i).copied().unwrap_or(EOF)
    }

    fn err(code: &str, position: usize, token: Option<&str>) -> Box<JsonataError> {
        let mut args: Vec<(&str, Arg)> = Vec::new();
        if let Some(t) = token {
            args.push(("token", Arg::Str(t.to_string())));
        }
        Box::new(JsonataError::with_args(code, position, &args))
    }

    fn create(&self, kind: TokenKind, value: TokenValue) -> Token {
        Token { kind, value, position: self.position }
    }

    fn op(&self, text: &str) -> Token {
        self.create(TokenKind::Operator, TokenValue::Str(text.to_string()))
    }

    fn scan_regex(&mut self) -> Result<(String, String)> {
        // the prefix '/' has already been consumed; find the closing '/' ignoring escaped ones
        // and ones inside brackets
        let start = self.position;
        let mut depth: i32 = 0;
        let length = self.src.len();
        while self.position < length {
            let cur = self.at(self.position);
            if self.is_closing_slash(self.position, depth) {
                let pattern = s(&self.src[start..self.position]);
                if pattern.is_empty() {
                    return Err(Self::err("S0301", self.position, None));
                }
                self.position += 1;
                let fstart = self.position;
                while matches!(self.at(self.position), 0x69 | 0x6D) {
                    self.position += 1;
                }
                let flags = s(&self.src[fstart..self.position]);
                return Ok((pattern, flags));
            }
            let prev = if self.position > 0 { self.at(self.position - 1) } else { EOF };
            if matches!(cur, 0x28 | 0x5B | 0x7B) && prev != 0x5C {
                depth += 1;
            }
            if matches!(cur, 0x29 | 0x5D | 0x7D) && prev != 0x5C {
                depth -= 1;
            }
            self.position += 1;
        }
        Err(Self::err("S0302", self.position, None))
    }

    fn is_closing_slash(&self, pos: usize, depth: i32) -> bool {
        if self.at(pos) == 0x2F && depth == 0 {
            let mut backslashes = 0;
            while pos > backslashes && self.at(pos - (backslashes + 1)) == 0x5C {
                backslashes += 1;
            }
            return backslashes % 2 == 0;
        }
        false
    }

    /// Returns the next token, or `None` at end of input. `prefix` suppresses regex scanning.
    pub fn next(&mut self, prefix: bool) -> Result<Option<Token>> {
        let length = self.src.len();
        loop {
            if self.position >= length {
                return Ok(None);
            }
            let mut cur = self.at(self.position);
            while self.position < length && is_ws(cur) {
                self.position += 1;
                cur = self.at(self.position);
            }
            // comments
            if cur == 0x2F && self.at(self.position + 1) == 0x2A {
                let comment_start = self.position;
                self.position += 2;
                cur = self.at(self.position);
                while !(cur == 0x2A && self.at(self.position + 1) == 0x2F) {
                    self.position += 1;
                    cur = self.at(self.position);
                    if self.position >= length {
                        return Err(Self::err("S0106", comment_start, None));
                    }
                }
                self.position += 2;
                continue; // swallow following whitespace
            }
            return self.scan_token(prefix, cur);
        }
    }

    fn scan_token(&mut self, prefix: bool, cur: u16) -> Result<Option<Token>> {
        let length = self.src.len();
        // regex
        if !prefix && cur == 0x2F {
            self.position += 1;
            let (pattern, flags) = self.scan_regex()?;
            return Ok(Some(self.create(TokenKind::Regex, TokenValue::Regex { pattern, flags })));
        }
        let next = self.at(self.position + 1);
        // double-char operators
        let two = match (cur, next) {
            (0x2E, 0x2E) => Some(".."),
            (0x3A, 0x3D) => Some(":="),
            (0x21, 0x3D) => Some("!="),
            (0x3E, 0x3D) => Some(">="),
            (0x3C, 0x3D) => Some("<="),
            (0x2A, 0x2A) => Some("**"),
            (0x7E, 0x3E) => Some("~>"),
            (0x3F, 0x3A) => Some("?:"),
            (0x3F, 0x3F) => Some("??"),
            _ => None,
        };
        if let Some(op) = two {
            self.position += 2;
            return Ok(Some(self.op(op)));
        }
        if cur != EOF && is_operator_char(cur) {
            self.position += 1;
            let text = s(&[cur]);
            return Ok(Some(self.op(&text)));
        }
        // string literals
        if cur == 0x22 || cur == 0x27 {
            let quote = cur;
            self.position += 1;
            let mut q: Vec<u16> = Vec::new();
            while self.position < length {
                let c = self.at(self.position);
                if c == 0x5C {
                    self.position += 1;
                    let e = self.at(self.position);
                    let simple = match e {
                        0x22 => Some(0x22),
                        0x5C => Some(0x5C),
                        0x2F => Some(0x2F),
                        0x62 => Some(0x08),
                        0x66 => Some(0x0C),
                        0x6E => Some(0x0A),
                        0x72 => Some(0x0D),
                        0x74 => Some(0x09),
                        _ => None,
                    };
                    if let Some(u) = simple {
                        q.push(u);
                    } else if e == 0x75 {
                        // \u followed by up to 4 hex digits (JS only requires a non-empty hex run)
                        let end = (self.position + 5).min(length);
                        let octets = &self.src[(self.position + 1).min(length)..end];
                        let ok = !octets.is_empty()
                            && octets.iter().all(|&u| {
                                (0x30..=0x39).contains(&u) || (0x41..=0x46).contains(&u) || (0x61..=0x66).contains(&u)
                            });
                        if ok {
                            let text: String = octets.iter().map(|&u| u as u8 as char).collect();
                            let cp = u32::from_str_radix(&text, 16).unwrap_or(0);
                            q.push(cp as u16);
                            self.position += 4;
                        } else {
                            return Err(Self::err("S0104", self.position, None));
                        }
                    } else {
                        let tok = if e == EOF { String::new() } else { s(&[e]) };
                        return Err(Self::err("S0103", self.position, Some(&tok)));
                    }
                } else if c == quote {
                    self.position += 1;
                    return Ok(Some(self.create(TokenKind::String, TokenValue::Str(s(&q)))));
                } else {
                    q.push(c);
                }
                self.position += 1;
            }
            return Err(Self::err("S0101", self.position, None));
        }
        // numbers: ^-?(0|([1-9][0-9]*))(\.[0-9]+)?([Ee][-+]?[0-9]+)?
        if let Some(len) = self.match_number() {
            let text: String = self.src[self.position..self.position + len].iter().map(|&u| u as u8 as char).collect();
            let num: f64 = text.parse().unwrap_or(f64::NAN);
            if !num.is_nan() && num.is_finite() {
                self.position += len;
                return Ok(Some(self.create(TokenKind::Number, TokenValue::Num(num))));
            }
            return Err(Self::err("S0102", self.position, Some(&text)));
        }
        // quoted names
        if cur == 0x60 {
            self.position += 1;
            if let Some(off) = self.src[self.position..].iter().position(|&u| u == 0x60) {
                let end = self.position + off;
                let name = s(&self.src[self.position..end]);
                self.position = end + 1;
                return Ok(Some(self.create(TokenKind::Name, TokenValue::Str(name))));
            }
            self.position = length;
            return Err(Self::err("S0105", self.position, None));
        }
        // names / variables / keywords
        let mut i = self.position;
        loop {
            let ch = self.at(i);
            if i == length || is_ws(ch) || is_operator_char(ch) {
                if self.at(self.position) == 0x24 {
                    let name = s(&self.src[self.position + 1..i]);
                    self.position = i;
                    return Ok(Some(self.create(TokenKind::Variable, TokenValue::Str(name))));
                }
                let name = s(&self.src[self.position..i]);
                self.position = i;
                return Ok(Some(match name.as_str() {
                    "or" | "in" | "and" => self.create(TokenKind::Operator, TokenValue::Str(name)),
                    "true" => self.create(TokenKind::Value, TokenValue::Bool(true)),
                    "false" => self.create(TokenKind::Value, TokenValue::Bool(false)),
                    "null" => self.create(TokenKind::Value, TokenValue::Null),
                    _ => {
                        if self.position == length && name.is_empty() {
                            return Ok(None); // whitespace at end of input
                        }
                        self.create(TokenKind::Name, TokenValue::Str(name))
                    }
                }));
            }
            i += 1;
        }
    }

    fn match_number(&self) -> Option<usize> {
        let p = self.position;
        let digit = |i: usize| (0x30..=0x39).contains(&self.at(i));
        let mut i = p;
        if self.at(i) == 0x2D {
            i += 1;
        }
        if self.at(i) == 0x30 {
            i += 1;
        } else if (0x31..=0x39).contains(&self.at(i)) {
            while digit(i) {
                i += 1;
            }
        } else {
            return None;
        }
        if self.at(i) == 0x2E && digit(i + 1) {
            i += 1;
            while digit(i) {
                i += 1;
            }
        }
        if matches!(self.at(i), 0x45 | 0x65) {
            let mut j = i + 1;
            if matches!(self.at(j), 0x2B | 0x2D) {
                j += 1;
            }
            if digit(j) {
                while digit(j) {
                    j += 1;
                }
                i = j;
            }
        }
        Some(i - p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(src: &str) -> Vec<(TokenKind, TokenValue, usize)> {
        let mut l = Lexer::new(src);
        let mut out = vec![];
        while let Some(t) = l.next(false).unwrap() {
            out.push((t.kind, t.value, t.position));
        }
        out
    }

    #[test]
    fn basic_tokens_and_end_positions() {
        let t = all("a.b + 12.5");
        assert_eq!(t.len(), 5);
        assert_eq!(t[0], (TokenKind::Name, TokenValue::Str("a".into()), 1));
        assert_eq!(t[4].1, TokenValue::Num(12.5));
        assert_eq!(t[4].2, 10);
    }

    #[test]
    fn strings_and_escapes() {
        let t = all(r#""a\n\u0041\"" 'x'"#);
        assert_eq!(t[0].1, TokenValue::Str("a\nA\"".into()));
        assert_eq!(t[1].1, TokenValue::Str("x".into()));
    }

    #[test]
    fn regex_and_comments() {
        let t = all("/* c */ /ab[/]c/i");
        assert_eq!(t[0].1, TokenValue::Regex { pattern: "ab[/]c".into(), flags: "i".into() });
    }

    #[test]
    fn errors() {
        let e = Lexer::new("\"abc").next(false).unwrap_err();
        assert_eq!((e.code.as_str(), e.position), ("S0101", 4));
        let e = Lexer::new("`abc").next(false).unwrap_err();
        assert_eq!(e.code, "S0105");
        let e = Lexer::new("/* abc").next(false).unwrap_err();
        assert_eq!((e.code.as_str(), e.position), ("S0106", 0));
        let e = Lexer::new("1e999").next(false).unwrap_err();
        assert_eq!(e.code, "S0102");
        let e = Lexer::new("\"\\q\"").next(false).unwrap_err();
        assert_eq!((e.code.as_str(), e.token.as_deref()), ("S0103", Some("q")));
    }
}
