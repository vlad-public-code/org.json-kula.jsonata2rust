//! Small helpers reproducing JavaScript string / number primitives on `char` slices
//! (the reference implementation indexes UTF-16 code units; BMP text behaves identically).

use crate::runtime::number::js_number_to_string;

pub type Chars = Vec<char>;

pub fn chars(s: &str) -> Chars {
    s.chars().collect()
}

pub fn to_string(c: &[char]) -> String {
    c.iter().collect()
}

/// `hay.indexOf(needle, from)` (-1 when absent). An empty needle matches at `min(from, len)`.
pub fn index_of(hay: &[char], needle: &[char], from: usize) -> i64 {
    let from = from.min(hay.len());
    if needle.is_empty() {
        return from as i64;
    }
    if needle.len() > hay.len() {
        return -1;
    }
    let mut i = from;
    while i + needle.len() <= hay.len() {
        if &hay[i..i + needle.len()] == needle {
            return i as i64;
        }
        i += 1;
    }
    -1
}

/// `hay.lastIndexOf(needle)`.
pub fn last_index_of(hay: &[char], needle: &[char]) -> i64 {
    if needle.is_empty() {
        return hay.len() as i64;
    }
    if needle.len() > hay.len() {
        return -1;
    }
    let mut i = hay.len() - needle.len();
    loop {
        if &hay[i..i + needle.len()] == needle {
            return i as i64;
        }
        if i == 0 {
            return -1;
        }
        i -= 1;
    }
}

/// `s.substring(a, b)`: clamps to `[0, len]` and swaps when `a > b`.
pub fn substring(s: &[char], a: i64, b: i64) -> Chars {
    let len = s.len() as i64;
    let a = a.clamp(0, len);
    let b = b.clamp(0, len);
    let (a, b) = if a > b { (b, a) } else { (a, b) };
    s[a as usize..b as usize].to_vec()
}

/// `s.substring(a)`.
pub fn substring_from(s: &[char], a: i64) -> Chars {
    substring(s, a, s.len() as i64)
}

/// `s.split(sep)` for a non-empty separator (empty separator splits into characters).
pub fn split(s: &[char], sep: &[char]) -> Vec<Chars> {
    if sep.is_empty() {
        return s.iter().map(|c| vec![*c]).collect();
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    loop {
        let i = index_of(s, sep, start);
        if i < 0 {
            out.push(s[start..].to_vec());
            return out;
        }
        out.push(s[start..i as usize].to_vec());
        start = i as usize + sep.len();
    }
}

/// `str.repeat`-like `new Array(n + 1).join(ch)`.
pub fn repeat(ch: char, n: i64) -> Chars {
    if n <= 0 {
        Vec::new()
    } else {
        std::iter::repeat(ch).take(n as usize).collect()
    }
}

/// `parseInt(s)` (radix 10): leading whitespace, optional sign, digits; NaN when no digits.
pub fn parse_int(s: &str) -> f64 {
    let t = s.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let mut it = t.chars().peekable();
    let mut neg = false;
    if let Some(&c) = it.peek() {
        if c == '+' || c == '-' {
            neg = c == '-';
            it.next();
        }
    }
    let mut digits = String::new();
    for c in it {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            break;
        }
    }
    if digits.is_empty() {
        return f64::NAN;
    }
    let v: f64 = digits.parse().unwrap_or(f64::NAN);
    if neg {
        -v
    } else {
        v
    }
}

/// `Math.round`: round half towards +infinity.
pub fn math_round(x: f64) -> f64 {
    if !x.is_finite() || x.fract() == 0.0 {
        return x;
    }
    let f = x.floor();
    if x - f >= 0.5 {
        f + 1.0
    } else {
        f
    }
}

/// `x.toFixed(dp)`; exact decimal expansion of the binary value (ties away from zero, as the
/// spec picks the larger `n`; here only exact ties differ from Rust's formatting).
pub fn to_fixed(x: f64, dp: usize) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x < 0.0 { "-Infinity".into() } else { "Infinity".into() };
    }
    if x.abs() >= 1e21 {
        return js_number_to_string(x);
    }
    let dp = dp.min(100);
    let s = format!("{:.*}", dp, x.abs());
    // Rust rounds exact ties to even; JS rounds them up. Detect an exact tie via a longer expansion.
    let long = format!("{:.*}", dp + 60, x.abs());
    let tail = &long[long.len() - 60..];
    let is_tie = tail.starts_with('5') && tail[1..].bytes().all(|b| b == b'0');
    let out = if is_tie {
        // truncate then round up manually
        let mut digits: Vec<u8> = long[..long.len() - 60].bytes().collect();
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.insert(0, b'1');
                break;
            }
            i -= 1;
            match digits[i] {
                b'.' => continue,
                b'9' => digits[i] = b'0',
                d => {
                    digits[i] = d + 1;
                    break;
                }
            }
        }
        let mut t = String::from_utf8(digits).unwrap_or(s);
        if dp == 0 && t.ends_with('.') {
            t.pop();
        }
        t
    } else {
        s
    };
    if x < 0.0 {
        format!("-{out}")
    } else {
        out
    }
}

// ---- civil calendar (proleptic Gregorian), days since 1970-01-01 ---------------------------------

/// Days since the epoch of the given civil date (month 1-12).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Civil date `(year, month 1-12, day)` of a day count.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
    }
}
