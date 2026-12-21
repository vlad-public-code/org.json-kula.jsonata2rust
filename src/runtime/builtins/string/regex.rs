//! JS-flavoured regular expressions and the string functions that use them
//! (`$match`, `$contains`, `$split`, `$replace`), ported from jsonata's `functions.js` and
//! `evaluateRegex` (jsonata.js).
//!
//! # Matcher protocol
//! A jsonata regex value is a function `str -> {match, start, end, groups, next}` (or undefined)
//! where `next()` continues the search from the end of the previous match and throws `D1004`
//! when it meets a zero-length match. The built-ins accept a regex value directly (no
//! intermediate objects) or any function value following the same protocol (custom matcher).
//! [`regex_match`] builds the protocol object for a regex value called as a function
//! (`/re/(str)`), with a lambda-backed `next`.
//!
//! # Deviations from JS regex semantics (see [`compile_regex`])
//! * `\d \w \s \b` are ASCII (`\s` is JS's whitespace set) as in JS without the `u`/`v` flags.
//! * `.` excludes `\n \r U+2028 U+2029` unless the `s` flag is set.
//! * `{` / `}` that do not form a quantifier are literals (JS annex B).
//! * `[]` never matches, `[^]` matches anything; `[` `&` `~` inside classes are literals.
//! * `\uHHHH` (including surrogate pairs), `\cX`, `\0`, `\v`, identity escapes are translated.
//! * Annex B (non-`u` mode): `\N` is a back-reference only when the pattern has `N` capturing
//!   groups, otherwise a legacy octal escape (`\01`, `\12`) or, for `\8`/`\9`, the digit; `\k`
//!   is a literal `k` when the pattern has no named group; inside a class a `-` next to a class
//!   escape (`[\w-.]`, `[a-\d]`) is a literal `-`.
//! * `m` flag: `^`/`$` recognise `\n` and `\r` (`regex` CRLF mode) and, for patterns that need
//!   `fancy-regex`, also U+2028/U+2029 like JS. With `regex`, `^` does not match between `\r`
//!   and `\n`, and U+2028/U+2029 are not line terminators.
//! * Not translated (differ from JS): matching is over code points, not UTF-16 units (astral
//!   characters are one unit; `.` matches a whole astral character); case-insensitive matching
//!   uses Unicode simple case folding (so with `i`, `\w`/`[a-z]` also match U+017F `ſ` and
//!   U+212A `K`, which JS's non-Unicode case canonicalisation keeps apart: `regex` folds every
//!   class item, so they cannot be excluded without giving up folding); `y` and `d` flags are
//!   ignored; look-behind with unbounded repeats follows `fancy-regex`; backtracking is limited
//!   by `fancy-regex` per match (error `U1001`), and the loops of `$match`/`$split`/`$replace`
//!   poll `Limits::timeout_ms` between matches.
//! * `index`, `start`, `end` reported to jsonata code are UTF-16 offsets (JS `String` indices).
//! * Unmatched capture groups appear as `null` in `$match` output (JS arrays hold `undefined`,
//!   which `JSON.stringify` prints as `null`); `$replace` substitutes the empty string.

use crate::error::Result;
use crate::runtime::ctx::Ctx;
use crate::runtime::value::{FuncData, LambdaData, Matcher, RegexData, Value};

use super::{arg, mkerr, num_arg, str_box_arg, t0410};

// ---------------------------------------------------------------------------------------------
// compilation: JS pattern -> regex / fancy-regex pattern
// ---------------------------------------------------------------------------------------------

const WS_BODY: &str =
    "\\t\\n\\x0B\\x0C\\r \\x{A0}\\x{1680}\\x{2000}-\\x{200A}\\x{2028}\\x{2029}\\x{202F}\\x{205F}\\x{3000}\\x{FEFF}";

const FANCY_B: &str = "(?:(?<=[A-Za-z0-9_])(?![A-Za-z0-9_])|(?<![A-Za-z0-9_])(?=[A-Za-z0-9_]))";
const FANCY_NB: &str = "(?:(?<=[A-Za-z0-9_])(?=[A-Za-z0-9_])|(?<![A-Za-z0-9_])(?![A-Za-z0-9_]))";

fn quantifier_len(c: &[char], i: usize) -> Option<usize> {
    // {n} {n,} {n,m}
    let mut j = i + 1;
    let d0 = j;
    while j < c.len() && c[j].is_ascii_digit() {
        j += 1;
    }
    if j == d0 {
        return None;
    }
    if j < c.len() && c[j] == ',' {
        j += 1;
        while j < c.len() && c[j].is_ascii_digit() {
            j += 1;
        }
    }
    if j < c.len() && c[j] == '}' {
        Some(j + 1 - i)
    } else {
        None
    }
}

fn hex4(c: &[char], i: usize) -> Option<u32> {
    if i + 4 > c.len() {
        return None;
    }
    let s: String = c[i..i + 4].iter().collect();
    if s.chars().all(|x| x.is_ascii_hexdigit()) {
        u32::from_str_radix(&s, 16).ok()
    } else {
        None
    }
}

/// Line terminators of JS regexes (`m` flag, `.`).
const FANCY_LINE_START: &str = "(?:^|(?<=[\\n\\r\\x{2028}\\x{2029}]))";
const FANCY_LINE_END: &str = "(?:$|(?=[\\n\\r\\x{2028}\\x{2029}]))";

fn octal_digit(c: Option<&char>) -> Option<u32> {
    c.and_then(|d| d.to_digit(8))
}

/// JS (Annex B) `LegacyOctalEscapeSequence` starting at `c[*i]` (an octal digit): up to three
/// octal digits, value at most `\377`.
fn legacy_octal(c: &[char], i: &mut usize) -> u32 {
    let d0 = c[*i].to_digit(8).unwrap_or(0);
    *i += 1;
    let mut v = d0;
    if let Some(d) = octal_digit(c.get(*i)) {
        v = v * 8 + d;
        *i += 1;
        if d0 <= 3 {
            if let Some(d) = octal_digit(c.get(*i)) {
                v = v * 8 + d;
                *i += 1;
            }
        }
    }
    v
}

/// `\uHHHH` (with a following low surrogate escape combined into one code point) starting at
/// `c[*i]` (just after the `u`); lone surrogates become U+FFFD (not representable in UTF-8).
fn unicode_escape(c: &[char], i: &mut usize) -> Option<u32> {
    let hi = hex4(c, *i)?;
    *i += 4;
    let mut cp = hi;
    if (0xD800..0xDC00).contains(&hi) && c.get(*i) == Some(&'\\') && c.get(*i + 1) == Some(&'u') {
        if let Some(lo) = hex4(c, *i + 2) {
            if (0xDC00..0xE000).contains(&lo) {
                cp = 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
                *i += 6;
            }
        }
    }
    if (0xD800..0xE000).contains(&cp) {
        cp = 0xFFFD;
    }
    Some(cp)
}

/// `\xHH` starting at `c[*i]` (just after the `x`).
fn hex2_escape(c: &[char], i: &mut usize) -> Option<u32> {
    let (a, b) = (c.get(*i)?.to_digit(16)?, c.get(*i + 1)?.to_digit(16)?);
    *i += 2;
    Some(a * 16 + b)
}

/// Number of capturing groups and whether any is named (JS Annex B decides with them whether
/// `\N` is a back-reference or an octal escape, and whether `\k` is a named reference).
fn group_info(c: &[char]) -> (usize, bool) {
    let (mut n, mut named, mut i, mut in_class) = (0usize, false, 0usize, false);
    while i < c.len() {
        match c[i] {
            '\\' => {
                i += 2;
                continue;
            }
            '[' if !in_class => in_class = true,
            ']' if in_class => in_class = false,
            '(' if !in_class => {
                if c.get(i + 1) != Some(&'?') {
                    n += 1;
                } else if c.get(i + 2) == Some(&'<') && !matches!(c.get(i + 3), Some('=') | Some('!')) {
                    n += 1;
                    named = true;
                }
            }
            _ => {}
        }
        i += 1;
    }
    (n, named)
}

/// One item of a character class.
enum ClassItem {
    /// a single character (code point)
    Ch(u32),
    /// a class escape (`\d \w \s`, their negations, `\p{..}`), already in Rust syntax
    Set(String),
}

/// A character inside a Rust class: alphanumerics as they are, everything else as `\x{..}`
/// (so no character can act as class syntax: `-`, `[`, `]`, `^`, `&`, `~`, `\`).
fn push_class_char(o: &mut String, cp: u32) {
    match char::from_u32(cp) {
        Some(ch) if ch.is_alphanumeric() => o.push(ch),
        _ => {
            use std::fmt::Write;
            let _ = write!(o, "\\x{{{cp:X}}}");
        }
    }
}

fn ws_set(neg: bool) -> String {
    format!("[{}{}]", if neg { "^" } else { "" }, WS_BODY)
}

/// The escape inside a class at `c[*i]` (the char after the backslash).
fn class_escape(c: &[char], i: &mut usize, unicode: bool) -> ClassItem {
    let n = c[*i];
    match n {
        'd' | 'D' | 'w' | 'W' | 's' | 'S' => {
            *i += 1;
            ClassItem::Set(match n {
                'd' => "[0-9]".into(),
                'D' => "[^0-9]".into(),
                'w' => "[A-Za-z0-9_]".into(),
                'W' => "[^A-Za-z0-9_]".into(),
                's' => ws_set(false),
                _ => ws_set(true),
            })
        }
        'p' | 'P' if unicode && c.get(*i + 1) == Some(&'{') => {
            let start = *i;
            while *i < c.len() && c[*i] != '}' {
                *i += 1;
            }
            *i = (*i + 1).min(c.len());
            let mut s = String::from("\\");
            s.extend(&c[start..*i]);
            ClassItem::Set(s)
        }
        'b' => {
            *i += 1;
            ClassItem::Ch(0x08)
        }
        // Annex B `ClassControlLetter`: letters, digits and `_`
        'c' => match c.get(*i + 1) {
            Some(l) if l.is_ascii_alphanumeric() || *l == '_' => {
                *i += 2;
                ClassItem::Ch(*l as u32 % 32)
            }
            // `\c` without a control letter: a literal backslash, the `c` is read next
            _ => ClassItem::Ch('\\' as u32),
        },
        '8' | '9' => {
            *i += 1;
            ClassItem::Ch(n as u32)
        }
        _ => ClassItem::Ch(char_escape(c, i)),
    }
}

/// A character escape at `c[*i]` (the char after the backslash) as a code point: control
/// escapes, legacy octal, `\uHHHH`, `\xHH`, `\cX`, identity escapes.
fn char_escape(c: &[char], i: &mut usize) -> u32 {
    let n = c[*i];
    *i += 1;
    match n {
        'n' => 0x0A,
        'r' => 0x0D,
        't' => 0x09,
        'f' => 0x0C,
        'v' => 0x0B,
        '0'..='7' => {
            *i -= 1;
            legacy_octal(c, i)
        }
        'u' => unicode_escape(c, i).unwrap_or('u' as u32),
        'x' => hex2_escape(c, i).unwrap_or('x' as u32),
        'c' => match c.get(*i) {
            Some(l) if l.is_ascii_alphabetic() => {
                *i += 1;
                *l as u32 % 32
            }
            _ => {
                *i -= 1; // `\c` without a letter: a literal backslash, the `c` is read next
                '\\' as u32
            }
        },
        other => other as u32,
    }
}

/// Translate a character class whose body starts at `c[*i]` (after `[` and an optional `^`)
/// up to and including the closing `]`. JS semantics (non-`u` mode, Annex B): a `-` next to a
/// class escape (`[\w-.]`, `[x-\d]`) is a literal; `[`, `&`, `~` are literals; ranges are
/// emitted between two single characters only, so no translated text can form an
/// unintended Rust range or set operation.
fn translate_class(c: &[char], i: &mut usize, neg: bool, unicode: bool, o: &mut String) {
    enum Tok {
        Item(ClassItem),
        Dash,
    }
    let mut toks: Vec<Tok> = Vec::new();
    let mut closed = false;
    while *i < c.len() {
        match c[*i] {
            ']' => {
                *i += 1;
                closed = true;
                break;
            }
            '\\' => {
                *i += 1;
                if *i >= c.len() {
                    toks.push(Tok::Item(ClassItem::Ch('\\' as u32)));
                } else {
                    toks.push(Tok::Item(class_escape(c, i, unicode)));
                }
            }
            '-' => {
                *i += 1;
                toks.push(Tok::Dash);
            }
            ch => {
                *i += 1;
                toks.push(Tok::Item(ClassItem::Ch(ch as u32)));
            }
        }
    }
    o.push('[');
    if neg {
        o.push('^');
    }
    let item = |t: &Tok| -> ClassItem {
        match t {
            Tok::Dash => ClassItem::Ch('-' as u32),
            Tok::Item(ClassItem::Ch(x)) => ClassItem::Ch(*x),
            Tok::Item(ClassItem::Set(s)) => ClassItem::Set(s.clone()),
        }
    };
    let emit = |o: &mut String, it: &ClassItem| match it {
        ClassItem::Ch(x) => push_class_char(o, *x),
        ClassItem::Set(s) => o.push_str(s),
    };
    let mut k = 0;
    while k < toks.len() {
        let a = item(&toks[k]);
        if k + 2 < toks.len() && matches!(toks[k + 1], Tok::Dash) {
            let b = item(&toks[k + 2]);
            match (&a, &b) {
                (ClassItem::Ch(x), ClassItem::Ch(y)) => {
                    push_class_char(o, *x);
                    o.push('-');
                    push_class_char(o, *y);
                }
                // Annex B: a class escape on either side makes the `-` a literal
                _ => {
                    emit(o, &a);
                    push_class_char(o, '-' as u32);
                    emit(o, &b);
                }
            }
            k += 3;
        } else {
            emit(o, &a);
            k += 1;
        }
    }
    if closed {
        o.push(']');
    }
}

/// Translate a JS regex source (flags among `imsguyd`) to the syntax of `regex` (`fancy` =
/// false) or `fancy-regex` (`fancy` = true).
pub fn translate_js_pattern(src: &str, flags: &str, fancy: bool) -> String {
    let (dotall, unicode, multiline) = (flags.contains('s'), flags.contains('u'), flags.contains('m'));
    let c: Vec<char> = src.chars().collect();
    let (ncaps, named) = if unicode { (usize::MAX, true) } else { group_info(&c) };
    let mut o = String::with_capacity(src.len() + 16);
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch == '\\' {
            let n = match c.get(i + 1) {
                Some(&n) => n,
                None => {
                    o.push_str("\\\\");
                    i += 1;
                    continue;
                }
            };
            i += 2;
            match n {
                'd' => o.push_str("[0-9]"),
                'D' => o.push_str("[^0-9]"),
                'w' => o.push_str("[A-Za-z0-9_]"),
                'W' => o.push_str("[^A-Za-z0-9_]"),
                's' => o.push_str(&ws_set(false)),
                'S' => o.push_str(&ws_set(true)),
                // ASCII word boundary; `fancy-regex` has no `(?-u:..)`, so spell it with look-around
                'b' => o.push_str(if fancy { FANCY_B } else { "(?-u:\\b)" }),
                'B' => o.push_str(if fancy { FANCY_NB } else { "(?-u:\\B)" }),
                'v' => o.push_str("\\x0B"),
                '0' if !c.get(i).map_or(false, |x| x.is_ascii_digit()) => o.push_str("\\x00"),
                // Annex B: `\0` followed by digits is a legacy octal escape
                '0' => {
                    i -= 1;
                    let cp = legacy_octal(&c, &mut i);
                    push_class_char(&mut o, cp);
                }
                '1'..='9' => {
                    // DecimalEscape: every following digit
                    let start = i - 1;
                    let mut j = start;
                    let mut v: usize = 0;
                    while j < c.len() && c[j].is_ascii_digit() {
                        v = v.saturating_mul(10).saturating_add(c[j] as usize - '0' as usize);
                        j += 1;
                    }
                    if v <= ncaps {
                        // a back-reference (only `fancy-regex` compiles it)
                        o.push('\\');
                        o.extend(&c[start..j]);
                        i = j;
                    } else if n == '8' || n == '9' {
                        // Annex B identity escape
                        o.push(n);
                    } else {
                        i = start;
                        let cp = legacy_octal(&c, &mut i);
                        push_class_char(&mut o, cp);
                    }
                }
                'u' => match unicode_escape(&c, &mut i) {
                    Some(cp) => o.push_str(&format!("\\x{{{:X}}}", cp)),
                    None => o.push('u'),
                },
                'x' => match hex2_escape(&c, &mut i) {
                    Some(cp) => o.push_str(&format!("\\x{{{:X}}}", cp)),
                    None => o.push('x'),
                },
                'c' => match c.get(i) {
                    Some(l) if l.is_ascii_alphabetic() => {
                        o.push_str(&format!("\\x{{{:X}}}", (*l as u32) % 32));
                        i += 1;
                    }
                    _ => o.push_str("\\\\c"),
                },
                '/' => o.push('/'),
                // named back-reference; without named groups (non-`u` mode) an identity escape
                'k' if named => o.push_str("\\k"),
                // classic escapes shared with Rust
                'n' | 'r' | 't' | 'f' => {
                    o.push('\\');
                    o.push(n);
                }
                'p' | 'P' if unicode => {
                    o.push('\\');
                    o.push(n);
                }
                // other letters: identity escape in JS (non-unicode mode)
                x if x.is_ascii_alphabetic() => o.push(x),
                '<' | '>' => o.push(n),
                x => {
                    if x.is_ascii() {
                        o.push('\\');
                    }
                    o.push(x);
                }
            }
            continue;
        }
        match ch {
            '[' => {
                let mut j = i + 1;
                let neg = c.get(j) == Some(&'^');
                if neg {
                    j += 1;
                }
                if c.get(j) == Some(&']') {
                    o.push_str(if neg { "[\\s\\S]" } else { "[^\\s\\S]" });
                    i = j + 1;
                    continue;
                }
                i = j;
                translate_class(&c, &mut i, neg, unicode, &mut o);
                continue;
            }
            // `regex` has CRLF mode for `^`/`$` (see `RegexData::new`); `fancy-regex` gets JS's
            // full set of line terminators through look-around
            '^' if fancy && multiline => o.push_str(FANCY_LINE_START),
            '$' if fancy && multiline => o.push_str(FANCY_LINE_END),
            '.' if !dotall => o.push_str("[^\\n\\r\\x{2028}\\x{2029}]"),
            '{' => {
                if let Some(len) = quantifier_len(&c, i).filter(|_| i > 0) {
                    o.extend(c[i..i + len].iter());
                    i += len;
                    continue;
                }
                o.push_str("\\{");
            }
            '}' => o.push_str("\\}"),
            _ => o.push(ch),
        }
        i += 1;
    }
    o
}

/// Compile a JSONata regex literal (JS syntax, flags among `imsguyd`). `RegexData::source` keeps
/// the original JS source. Uses `regex` when possible and `fancy-regex` otherwise (D15).
pub fn compile_regex(source: &str, flags: &str) -> std::result::Result<RegexData, String> {
    let t = translate_js_pattern(source, flags, false);
    let mut d = match RegexData::new(&t, flags) {
        Ok(d) if matches!(d.matcher, Matcher::Std(_)) => d,
        r => {
            // needs the backtracking engine: re-translate with fancy-compatible ``
            let t2 = translate_js_pattern(source, flags, true);
            if t2 == t {
                r?
            } else {
                RegexData::new(&t2, flags)?
            }
        }
    };
    d.source = source.into();
    Ok(d)
}

/// Longest part of the underlying regex engine's error text quoted in a compile error.
const REGEX_CAUSE_BYTES: usize = 200;

/// The error for a regex literal that does not compile (`cause` = [`compile_regex`]'s message).
///
/// The code stays `S0301` (the reference implementation's only regex-literal code, which callers
/// may match on), but the message names the real problem instead of the catalogue's "Empty
/// regular expressions are not allowed": a pattern past the compiled-size limit
/// says so; anything else says the pattern failed to compile. The cause is cut to
/// [`REGEX_CAUSE_BYTES`] at a character boundary.
pub(crate) fn regex_compile_error(position: usize, cause: &str) -> crate::error::JsonataError {
    let cause = cause.trim();
    let mut end = cause.len().min(REGEX_CAUSE_BYTES);
    while !cause.is_char_boundary(end) {
        end -= 1;
    }
    let cut = if end < cause.len() { "…" } else { "" };
    let too_big = cause.contains("size limit") || cause.contains("CompiledTooBig");
    let head = if too_big {
        "Regular expression is too large: its compiled program exceeds the 1 MiB size limit"
    } else {
        "Regular expression failed to compile"
    };
    let mut e = crate::error::JsonataError::new("S0301", position, None, None);
    e.message = format!("{head} ({}{cut})", &cause[..end]);
    e
}

// ---------------------------------------------------------------------------------------------
// raw matching
// ---------------------------------------------------------------------------------------------

/// One match: byte offsets into the subject; `groups[i]` is capture group `i + 1`.
#[derive(Debug, Clone)]
pub struct RawMatch {
    pub start: usize,
    pub end: usize,
    pub groups: Vec<Option<(usize, usize)>>,
}

/// Search `s` starting at byte offset `from` (which must be on a char boundary). Anchors and
/// look-behind see the whole string, like `RegExp#exec` with `lastIndex`.
pub fn regex_exec(re: &RegexData, s: &str, from: usize) -> Result<Option<RawMatch>> {
    if from > s.len() {
        return Ok(None);
    }
    match &re.matcher {
        // no capture groups: a plain search is enough (no capture set to build)
        Matcher::Std(r) if r.captures_len() == 1 => {
            Ok(r.find_at(s, from).map(|m| RawMatch { start: m.start(), end: m.end(), groups: Vec::new() }))
        }
        Matcher::Std(r) => Ok(r.captures_at(s, from).map(|c| {
            let m0 = c.get(0).unwrap();
            RawMatch {
                start: m0.start(),
                end: m0.end(),
                groups: (1..c.len()).map(|i| c.get(i).map(|m| (m.start(), m.end()))).collect(),
            }
        })),
        Matcher::Fancy(r) if r.captures_len() == 1 => match r.find_from_pos(s, from) {
            Ok(Some(m)) => Ok(Some(RawMatch { start: m.start(), end: m.end(), groups: Vec::new() })),
            Ok(None) => Ok(None),
            Err(e) => Err(mkerr("U1001", format!("Regular expression evaluation failed: {e}"), None, None)),
        },
        Matcher::Fancy(r) => match r.captures_from_pos(s, from) {
            Ok(Some(c)) => {
                let m0 = c.get(0).unwrap();
                Ok(Some(RawMatch {
                    start: m0.start(),
                    end: m0.end(),
                    groups: (1..c.len()).map(|i| c.get(i).map(|m| (m.start(), m.end()))).collect(),
                }))
            }
            Ok(None) => Ok(None),
            Err(e) => Err(mkerr("U1001", format!("Regular expression evaluation failed: {e}"), None, None)),
        },
    }
}

fn d1004(re: &RegexData) -> Box<crate::error::JsonataError> {
    mkerr("D1004", "Regular expression matches zero length string".into(), None, Some(re.source.to_string()))
}

/// Running byte -> UTF-16 offset conversion (matches arrive in increasing order).
struct U16Pos {
    ascii: bool,
    byte: usize,
    u16: usize,
}
impl U16Pos {
    fn new(s: &str) -> Self {
        U16Pos { ascii: s.is_ascii(), byte: 0, u16: 0 }
    }
    fn at(&mut self, s: &str, b: usize) -> usize {
        if self.ascii {
            return b;
        }
        if b < self.byte {
            self.byte = 0;
            self.u16 = 0;
        }
        let b = snap(s, b);
        if b < self.byte {
            self.byte = 0;
            self.u16 = 0;
        }
        self.u16 += s[self.byte..b].encode_utf16().count();
        self.byte = b;
        self.u16
    }
}

/// UTF-16 offset -> byte offset (clamped).
fn u16_to_byte(s: &str, n: f64) -> usize {
    if !(n > 0.0) {
        return 0;
    }
    let n = n as usize;
    if s.is_ascii() {
        return n.min(s.len());
    }
    let mut u = 0;
    for (i, c) in s.char_indices() {
        if u >= n {
            return i;
        }
        u += c.len_utf16();
    }
    s.len()
}

// ---------------------------------------------------------------------------------------------
// matcher protocol (regex values and custom matcher functions)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Next<'a> {
    Re(&'a RegexData),
    /// `next` of a custom matcher result (anything that is not a function ends the iteration).
    Custom(Value<'a>),
}

struct M<'a> {
    start: usize,
    end: usize,
    text: &'a str,
    groups: Vec<Option<&'a str>>,
    next: Next<'a>,
}

impl<'a> M<'a> {
    fn from_raw(re: &'a RegexData, s: &'a str, r: RawMatch) -> M<'a> {
        M {
            start: r.start,
            end: r.end,
            text: &s[r.start..r.end],
            groups: r.groups.iter().map(|g| g.map(|(a, b)| &s[a..b])).collect(),
            next: Next::Re(re),
        }
    }
}

fn custom_result<'a>(ctx: &mut Ctx<'a>, v: Value<'a>, s: &'a str, fname: &str) -> Result<Option<M<'a>>> {
    let bad = || {
        mkerr(
            "T1010",
            format!(
                "The matcher function argument passed to function {fname} does not return the correct object structure"
            ),
            Some(fname),
            None,
        )
    };
    if v.is_undefined() || v.is_null() {
        return Ok(None);
    }
    if !v.is_object() {
        return Err(bad());
    }
    let ar = ctx.arena;
    let start = v.object_get("start", ar).as_f64();
    let end = v.object_get("end", ar).as_f64();
    let groups = v.object_get("groups", ar);
    let next = v.object_get("next", ar);
    // the reference tests `result.end === 'number'` (always false), so `end` alone is not enough
    if start.is_none() && !groups.is_array() && !next.is_function() {
        return Err(bad());
    }
    let sb = start.map(|x| u16_to_byte(s, x)).unwrap_or(0);
    let text = match v.object_get("match", ar).as_str() {
        Some(t) => t,
        None => {
            let eb = end.map(|x| u16_to_byte(s, x)).unwrap_or(sb);
            if sb <= eb {
                &s[sb..eb]
            } else {
                ""
            }
        }
    };
    let eb = end.map(|x| u16_to_byte(s, x)).unwrap_or(sb + text.len());
    let groups = groups.array_iter(ar).map(|g| g.as_str()).collect();
    Ok(Some(M { start: sb, end: eb, text, groups, next: Next::Custom(next) }))
}

fn first<'a>(ctx: &mut Ctx<'a>, matcher: Value<'a>, sval: Value<'a>, fname: &str) -> Result<Option<M<'a>>> {
    let s = sval.as_str().unwrap_or("");
    match matcher {
        Value::Regex(re) => Ok(regex_exec(re, s, 0)?.map(|r| M::from_raw(re, s, r))),
        Value::Function(_) => {
            let r = ctx.call(matcher, &[sval])?;
            custom_result(ctx, r, s, fname)
        }
        _ => Err(t0410(fname, 1)),
    }
}

fn advance<'a>(ctx: &mut Ctx<'a>, m: &M<'a>, s: &'a str, fname: &str) -> Result<Option<M<'a>>> {
    match m.next {
        Next::Re(re) => {
            if m.end >= s.len() {
                return Ok(None);
            }
            match regex_exec(re, s, m.end)? {
                None => Ok(None),
                Some(r) if r.start == r.end => Err(d1004(re)),
                Some(r) => Ok(Some(M::from_raw(re, s, r))),
            }
        }
        Next::Custom(f) => {
            if f.is_function() {
                let r = ctx.call(f, &[])?;
                custom_result(ctx, r, s, fname)
            } else {
                Ok(None)
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// matcher object for regex values called as functions
// ---------------------------------------------------------------------------------------------

fn groups_value<'a>(ctx: &Ctx<'a>, groups: &[Option<&'a str>]) -> Value<'a> {
    let items: Vec<Value<'a>> = groups
        .iter()
        .map(|g| match g {
            Some(t) => ctx.arena.str_ref(t),
            None => Value::Null,
        })
        .collect();
    ctx.arena.array(&items, 0)
}

/// jsonata matcher result object `{match, start, end, groups, next}` for `m`.
fn matcher_object<'a>(ctx: &mut Ctx<'a>, m: &M<'a>, s: &'a str, sval: Value<'a>, pos: &mut U16Pos) -> Value<'a> {
    let st = pos.at(s, m.start) as f64;
    let en = pos.at(s, m.end) as f64;
    let next = match m.next {
        Next::Re(re) => {
            let captured: &'a [Value<'a>] =
                ctx.arena.bump().alloc_slice_copy(&[Value::Regex(re), sval, Value::Number(m.end as f64)]);
            let code: &'a (dyn std::any::Any + Send + Sync) = &();
            Value::Function(ctx.arena.bump().alloc(FuncData::Lambda(LambdaData {
                code,
                call: next_lambda,
                captured,
                arity: 0,
            })))
        }
        Next::Custom(f) => f,
    };
    let groups = groups_value(ctx, &m.groups);
    ctx.arena.object_from_pairs(
        ctx.engine,
        &[
            ("match", ctx.arena.str_ref(m.text)),
            ("start", Value::Number(st)),
            ("end", Value::Number(en)),
            ("groups", groups),
            ("next", next),
        ],
    )
}

fn next_lambda<'x>(l: &LambdaData<'x>, ctx: &mut Ctx<'x>, _args: &[Value<'x>]) -> Result<Value<'x>> {
    if let (Value::Regex(re), sval, Value::Number(end)) = (l.captured[0], l.captured[1], l.captured[2]) {
        let s = sval.as_str().unwrap_or("");
        let end = end as usize;
        if end >= s.len() {
            return Ok(Value::Undefined);
        }
        return match regex_exec(re, s, end)? {
            None => Ok(Value::Undefined),
            Some(r) if r.start == r.end => Err(d1004(re)),
            Some(r) => {
                let m = M::from_raw(re, s, r);
                let mut pos = U16Pos::new(s);
                Ok(matcher_object(ctx, &m, s, sval, &mut pos))
            }
        };
    }
    Ok(Value::Undefined)
}

/// A regex value called as a function (`/re/(str)`): the jsonata matcher object
/// `{match, start, end, groups, next}` for the first match, or `Undefined` when there is none.
/// `start`/`end` are UTF-16 offsets; `next` is a function value yielding the following match
/// (or undefined; `D1004` on a zero-length match). A non-string `s` gives `T0410`;
/// undefined gives undefined.
pub fn regex_match<'a>(ctx: &mut Ctx<'a>, re: &'a RegexData, s: Value<'a>) -> Result<Value<'a>> {
    let st = match s {
        Value::Undefined => return Ok(Value::Undefined),
        Value::String(b) => b.as_str(),
        _ => return Err(t0410("regex", 0)),
    };
    match regex_exec(re, st, 0)? {
        None => Ok(Value::Undefined),
        Some(r) => {
            let m = M::from_raw(re, st, r);
            let mut pos = U16Pos::new(st);
            Ok(matcher_object(ctx, &m, st, s, &mut pos))
        }
    }
}

// ---------------------------------------------------------------------------------------------
// $contains
// ---------------------------------------------------------------------------------------------

pub fn fn_contains<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let sb = str_box_arg(args, 0, "contains")?;
    let token = arg(args, 1);
    let sb = match (sb, token) {
        (Some(s), t) if !t.is_undefined() => s,
        _ => return Ok(Value::Undefined),
    };
    match token {
        Value::String(t) => Ok(Value::Bool(sb.as_str().contains(t.as_str()))),
        Value::Function(_) => {
            // custom matcher: the reference only tests the result for `undefined`; other falsy
            // results (`null`, `false`, `0`, `""`) skip the structure check and count as found
            let r = ctx.call(token, &[Value::String(sb)])?;
            if r.is_undefined() {
                return Ok(Value::Bool(false));
            }
            if !crate::runtime::builtins::collections::js_truthy(r) {
                return Ok(Value::Bool(true));
            }
            custom_result(ctx, r, sb.as_str(), "contains")?;
            Ok(Value::Bool(true))
        }
        _ => Ok(Value::Bool(first(ctx, token, Value::String(sb), "contains")?.is_some())),
    }
}

// ---------------------------------------------------------------------------------------------
// $match
// ---------------------------------------------------------------------------------------------

pub fn fn_match<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let sb = match str_box_arg(args, 0, "match")? {
        None => return Ok(Value::Undefined),
        Some(s) => s,
    };
    let limit = num_arg(args, 2, "match")?;
    if let Some(l) = limit {
        if l < 0.0 {
            return Err(mkerr(
                "D3040",
                "Third argument of match function must evaluate to a positive number".into(),
                Some("match"),
                Some(crate::runtime::number::js_number_to_string(l)),
            ));
        }
    }
    let s = sb.as_str();
    let sval = Value::String(sb);
    let mut out = ctx.arena.vec();
    if limit.map_or(true, |l| l > 0.0) {
        let mut pos = U16Pos { ascii: sb.is_ascii(), byte: 0, u16: 0 };
        let mut count = 0.0;
        let mut m = first(ctx, arg(args, 1), sval, "match")?;
        while let Some(cur) = m {
            if let Some(l) = limit {
                if count >= l {
                    break;
                }
            }
            let idx = pos.at(s, cur.start) as f64;
            let groups = groups_value(ctx, &cur.groups);
            let obj = ctx.arena.object_from_pairs(
                ctx.engine,
                &[("match", ctx.arena.str_ref(cur.text)), ("index", Value::Number(idx)), ("groups", groups)],
            );
            out.push(obj);
            ctx.check_time()?;
            m = advance(ctx, &cur, s, "match")?;
            count += 1.0;
        }
    }
    Ok(ctx.arena.array_from_vec(out, crate::runtime::flags::SEQUENCE))
}

// ---------------------------------------------------------------------------------------------
// $split
// ---------------------------------------------------------------------------------------------

pub fn fn_split<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let sb = match str_box_arg(args, 0, "split")? {
        None => return Ok(Value::Undefined),
        Some(s) => s,
    };
    let sep = arg(args, 1);
    let limit = num_arg(args, 2, "split")?;
    if let Some(l) = limit {
        if l < 0.0 {
            return Err(mkerr(
                "D3020",
                "Third argument of split function must evaluate to a positive number".into(),
                Some("split"),
                Some(crate::runtime::number::js_number_to_string(l)),
            ));
        }
    }
    let s = sb.as_str();
    let mut out = ctx.arena.vec();
    if limit.map_or(true, |l| l > 0.0) {
        match sep {
            Value::String(sp) => {
                let sp = sp.as_str();
                // JS: ToUint32(limit)
                let max = limit.map_or(usize::MAX, |l| (l.trunc() as u64 & 0xFFFF_FFFF) as usize);
                // every part costs a value and a string header in the arena (about 40 bytes per
                // part; one part per input byte at worst): check before building
                const PART: usize = std::mem::size_of::<Value<'static>>()
                    + std::mem::size_of::<crate::runtime::value::StrBox<'static>>();
                if sp.is_empty() {
                    ctx.check_alloc(s.len().min(max).saturating_mul(PART))?;
                    // by code point: JS splits by UTF-16 unit, giving two lone surrogates for an
                    // astral character, which a Rust string cannot hold (documented deviation)
                    for (i, c) in s.char_indices() {
                        if out.len() >= max {
                            break;
                        }
                        out.push(ctx.arena.str_ref(&s[i..i + c.len_utf8()]));
                    }
                } else if sp.len() == 1 && sp.is_ascii() {
                    // one ASCII byte: a memchr-style scan instead of the general substring searcher
                    for part in s.split(sp.as_bytes()[0] as char) {
                        if out.len() >= max {
                            break;
                        }
                        if out.len() & 0xFFFF == 0xFFFF {
                            ctx.check_alloc(0x10000 * PART)?;
                        }
                        out.push(ctx.arena.str_ref(part));
                    }
                } else {
                    for part in s.split(sp) {
                        if out.len() >= max {
                            break;
                        }
                        if out.len() & 0xFFFF == 0xFFFF {
                            ctx.check_alloc(0x10000 * PART)?;
                        }
                        out.push(ctx.arena.str_ref(part));
                    }
                }
            }
            _ => {
                let sval = Value::String(sb);
                let mut count = 0.0;
                let mut m = first(ctx, sep, sval, "split")?;
                if m.is_some() {
                    let mut start = 0usize;
                    while let Some(cur) = m {
                        if let Some(l) = limit {
                            if count >= l {
                                break;
                            }
                        }
                        let (a, b) = if start <= cur.start { (start, cur.start) } else { (cur.start, start) };
                        out.push(ctx.arena.str_ref(sl(s, a, b)));
                        start = cur.end;
                        ctx.check_time()?;
                        m = advance(ctx, &cur, s, "split")?;
                        count += 1.0;
                    }
                    if limit.map_or(true, |l| count < l) {
                        out.push(ctx.arena.str_ref(sl(s, start, s.len())));
                    }
                } else {
                    out.push(sval);
                }
            }
        }
    }
    Ok(ctx.arena.array_from_vec(out, 0))
}

// ---------------------------------------------------------------------------------------------
// $replace
// ---------------------------------------------------------------------------------------------

/// JS `parseInt(s, 10)`: leading whitespace, optional sign, digits; `None` for NaN.
fn js_parse_int(s: &str) -> Option<i64> {
    let t = s.trim_start();
    let (neg, rest) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let v = digits.parse::<i64>().unwrap_or(i64::MAX);
    Some(if neg { -v } else { v })
}

/// Smallest char boundary of `s` at or after `p` (clamped to `s.len()`).
fn snap(s: &str, p: usize) -> usize {
    let mut p = p.min(s.len());
    while !s.is_char_boundary(p) {
        p += 1;
    }
    p
}

/// Panic-free `&s[a..b]`: offsets are clamped and moved to char boundaries (custom matchers can
/// return offsets that do not belong to `s`); an inverted range gives `""`.
fn sl(s: &str, a: usize, b: usize) -> &str {
    let (a, b) = (snap(s, a), snap(s, b));
    if a >= b {
        ""
    } else {
        &s[a..b]
    }
}

/// Expand `$n`, `$0`, `$$` in `repl` for match `m` (jsonata's replacer closure, verbatim logic).
fn expand_replacement(repl: &str, m: &M<'_>, out: &mut String) {
    let b = repl.as_bytes();
    let ng = m.groups.len();
    let mut position = 0usize;
    let find = |from: usize| sl(repl, from, repl.len()).find('$').map(|i| i + snap(repl, from));
    let mut idx = find(position);
    while let Some(i) = idx {
        if position >= repl.len() {
            break;
        }
        out.push_str(sl(repl, position, i));
        position = i + 1;
        match b.get(position) {
            Some(b'$') => {
                out.push('$');
                position += 1;
            }
            Some(b'0') => {
                out.push_str(m.text);
                position += 1;
            }
            _ => {
                let max_digits =
                    if ng == 0 { 1 } else { ((ng as f64).ln() * std::f64::consts::LOG10_E).floor() as usize + 1 };
                let take = |n: usize| -> String { sl(repl, position, repl.len()).chars().take(n).collect() };
                let mut index = js_parse_int(&take(max_digits));
                if max_digits > 1 && index.map_or(false, |v| v > ng as i64) {
                    index = js_parse_int(&take(max_digits - 1));
                }
                match index {
                    Some(ix) => {
                        if ng > 0 && ix >= 1 && (ix as usize) <= ng {
                            if let Some(g) = m.groups[ix as usize - 1] {
                                out.push_str(g);
                            }
                        }
                        position += ix.to_string().len();
                    }
                    None => out.push('$'),
                }
            }
        }
        position = snap(repl, position);
        idx = find(position);
    }
    out.push_str(sl(repl, position, repl.len()));
}

pub fn fn_replace<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let sb = match str_box_arg(args, 0, "replace")? {
        None => return Ok(Value::Undefined),
        Some(s) => s,
    };
    let pattern = arg(args, 1);
    let replacement = arg(args, 2);
    let limit = num_arg(args, 3, "replace")?;
    if let Value::String(p) = pattern {
        if p.as_str().is_empty() {
            return Err(mkerr(
                "D3010",
                "Second argument of replace function cannot be an empty string".into(),
                Some("replace"),
                Some(String::new()),
            ));
        }
    }
    if let Some(l) = limit {
        if l < 0.0 {
            return Err(mkerr(
                "D3011",
                "Fourth argument of replace function must evaluate to a positive number".into(),
                Some("replace"),
                Some(crate::runtime::number::js_number_to_string(l)),
            ));
        }
    }
    if !(replacement.is_string() || replacement.is_function()) {
        return Err(t0410("replace", 2));
    }
    if !limit.map_or(true, |l| l > 0.0) {
        return Ok(Value::String(sb));
    }
    let s = sb.as_str();
    let sval = Value::String(sb);
    // the result can be |s| x |replacement|: bound it before it is built (see `Ctx::check_output`)
    if let (Value::String(p), Value::String(r)) = (pattern, replacement) {
        let (p, r) = (p.as_str(), r.as_str());
        if r.len() > p.len() {
            let max = limit.map_or(usize::MAX, |l| if l >= usize::MAX as f64 { usize::MAX } else { l.ceil() as usize });
            let n = s.matches(p).take(max).count();
            ctx.check_output(s.len().saturating_add(n.saturating_mul(r.len() - p.len())), "replace")?;
        }
    }
    let budget = ctx.output_budget();
    let mut result = String::with_capacity(s.len().min(budget));
    let mut position = 0usize;
    let mut count = 0.0;
    let under = |count: f64| limit.map_or(true, |l| count < l);

    // Produce the substitute text for a match.
    macro_rules! substitute {
        ($m:expr, $pos:expr) => {{
            let m: &M<'a> = $m;
            match replacement {
                Value::String(r) => expand_replacement(r.as_str(), m, &mut result),
                f => {
                    let obj = matcher_object(ctx, m, s, sval, $pos);
                    let r = ctx.call(f, &[obj])?;
                    match r {
                        Value::String(t) => result.push_str(t.as_str()),
                        other => {
                            return Err(mkerr(
                                "D3012",
                                "Attempted to replace a matched string with a non-string value".into(),
                                Some("replace"),
                                other.to_json_string().ok(),
                            ))
                        }
                    }
                }
            }
        }};
    }

    match pattern {
        Value::String(p) => {
            let p = p.as_str();
            let mut pos = U16Pos::new(s);
            while let Some(i) = s[position..].find(p).map(|i| i + position) {
                if !under(count) {
                    break;
                }
                result.push_str(&s[position..i]);
                match replacement {
                    // string pattern + string replacement: used verbatim (no `$` expansion)
                    Value::String(r) => result.push_str(r.as_str()),
                    _ => {
                        let m = M {
                            start: i,
                            end: i + p.len(),
                            text: &s[i..i + p.len()],
                            groups: vec![],
                            next: Next::Custom(Value::Undefined),
                        };
                        substitute!(&m, &mut pos);
                    }
                }
                position = i + p.len();
                count += 1.0;
                if result.len() > budget {
                    ctx.check_output(result.len(), "replace")?;
                }
                ctx.check_time()?;
            }
            result.push_str(&s[position..]);
        }
        _ => {
            let mut pos = U16Pos::new(s);
            let mut m = first(ctx, pattern, sval, "replace")?;
            if m.is_none() {
                return Ok(sval);
            }
            while let Some(cur) = m {
                if !under(count) {
                    break;
                }
                result.push_str(sl(s, position.min(cur.start), cur.start));
                substitute!(&cur, &mut pos);
                position = cur.start + cur.text.len();
                count += 1.0;
                if result.len() > budget {
                    ctx.check_output(result.len(), "replace")?;
                }
                ctx.check_time()?;
                m = advance(ctx, &cur, s, "replace")?;
            }
            result.push_str(sl(s, position, s.len()));
        }
    }
    Ok(ctx.arena.str(&result))
}
