//! `$formatInteger` / `$parseInteger` and the integer-picture machinery shared with the date/time
//! pictures. Port of `datetime.js` (`analyseIntegerPicture`, `_formatInteger`, `generateRegex`).

use std::collections::HashMap;
use std::sync::OnceLock;

use super::jsstr::*;
use super::{err1, err_code};
use crate::error::Result;
use crate::runtime::number::js_number_to_string;

const FEW: [&str; 20] = [
    "Zero",
    "One",
    "Two",
    "Three",
    "Four",
    "Five",
    "Six",
    "Seven",
    "Eight",
    "Nine",
    "Ten",
    "Eleven",
    "Twelve",
    "Thirteen",
    "Fourteen",
    "Fifteen",
    "Sixteen",
    "Seventeen",
    "Eighteen",
    "Nineteen",
];
const ORDINALS: [&str; 20] = [
    "Zeroth",
    "First",
    "Second",
    "Third",
    "Fourth",
    "Fifth",
    "Sixth",
    "Seventh",
    "Eighth",
    "Ninth",
    "Tenth",
    "Eleventh",
    "Twelfth",
    "Thirteenth",
    "Fourteenth",
    "Fifteenth",
    "Sixteenth",
    "Seventeenth",
    "Eighteenth",
    "Nineteenth",
];
const DECADES: [&str; 9] = ["Twenty", "Thirty", "Forty", "Fifty", "Sixty", "Seventy", "Eighty", "Ninety", "Hundred"];
const MAGNITUDES: [&str; 4] = ["Thousand", "Million", "Billion", "Trillion"];

const DECIMAL_GROUPS: [u32; 37] = [
    0x30, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6, 0x0D66, 0x0DE6,
    0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90, 0x1B50, 0x1BB0, 0x1C40,
    0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Primary {
    Decimal,
    Letters,
    Roman,
    Words,
    Sequence,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Case {
    Upper,
    Lower,
    Title,
}

/// Analysed integer picture.
#[derive(Clone, Debug)]
pub struct IntFormat {
    pub primary: Primary,
    pub case: Case,
    pub ordinal: bool,
    pub zero_code: u32,
    pub mandatory_digits: i64,
    pub optional_digits: i64,
    /// Regular grouping (`regular_pos` > 0): a separator every `regular_pos` digits.
    pub regular: bool,
    pub regular_pos: usize,
    pub regular_char: char,
    /// Irregular separators `(position from the right, character)`, ascending position.
    pub separators: Vec<(usize, char)>,
    pub token: String,
    pub parse_width: Option<i64>,
}

impl IntFormat {
    pub fn is_decimal(&self) -> bool {
        self.primary == Primary::Decimal
    }
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

pub fn analyse_integer_picture(picture: &str) -> Result<IntFormat> {
    let mut f = IntFormat {
        primary: Primary::Decimal,
        case: Case::Lower,
        ordinal: false,
        zero_code: 0x30,
        mandatory_digits: 0,
        optional_digits: 0,
        regular: false,
        regular_pos: 0,
        regular_char: ',',
        separators: Vec::new(),
        token: String::new(),
        parse_width: None,
    };
    let pc = chars(picture);
    let semicolon = last_index_of(&pc, &[';']);
    let primary_format: String;
    if semicolon == -1 {
        primary_format = picture.to_string();
    } else {
        primary_format = to_string(&pc[..semicolon as usize]);
        let modifier = &pc[semicolon as usize + 1..];
        if modifier.first() == Some(&'o') {
            f.ordinal = true;
        }
    }
    match primary_format.as_str() {
        "A" => {
            f.case = Case::Upper;
            f.primary = Primary::Letters;
        }
        "a" => f.primary = Primary::Letters,
        "I" => {
            f.case = Case::Upper;
            f.primary = Primary::Roman;
        }
        "i" => f.primary = Primary::Roman,
        "W" => {
            f.case = Case::Upper;
            f.primary = Primary::Words;
        }
        "Ww" => {
            f.case = Case::Title;
            f.primary = Primary::Words;
        }
        "w" => f.primary = Primary::Words,
        _ => {
            let mut zero_code: Option<u32> = None;
            let mut mandatory = 0i64;
            let mut optional = 0i64;
            let mut seps: Vec<(usize, char)> = Vec::new();
            let mut sep_pos = 0usize;
            for ch in primary_format.chars().rev() {
                let cp = ch as u32;
                let mut digit = false;
                for g in DECIMAL_GROUPS {
                    if cp >= g && cp <= g + 9 {
                        digit = true;
                        mandatory += 1;
                        sep_pos += 1;
                        match zero_code {
                            None => zero_code = Some(g),
                            Some(z) if z != g => return Err(err_code("D3131")),
                            _ => {}
                        }
                        break;
                    }
                }
                if !digit {
                    if cp == 0x23 {
                        sep_pos += 1;
                        optional += 1;
                    } else {
                        seps.push((sep_pos, ch));
                    }
                }
            }
            if mandatory > 0 {
                f.primary = Primary::Decimal;
                f.zero_code = zero_code.unwrap_or(0x30);
                f.mandatory_digits = mandatory;
                f.optional_digits = optional;
                let regular = regular_repeat(&seps);
                if regular > 0 {
                    f.regular = true;
                    f.regular_pos = regular;
                    f.regular_char = seps[0].1;
                } else {
                    f.regular = false;
                    f.separators = seps;
                }
            } else {
                f.primary = Primary::Sequence;
                f.token = primary_format;
            }
        }
    }
    Ok(f)
}

fn regular_repeat(seps: &[(usize, char)]) -> usize {
    if seps.is_empty() {
        return 0;
    }
    let c0 = seps[0].1;
    if seps.iter().any(|s| s.1 != c0) {
        return 0;
    }
    let idx: Vec<usize> = seps.iter().map(|s| s.0).collect();
    let factor = idx.iter().copied().reduce(gcd).unwrap_or(0);
    // every multiple `factor * 1..=len` must be a position (a set: linear in the picture length)
    let set: std::collections::HashSet<usize> = idx.iter().copied().collect();
    for index in 1..=idx.len() {
        if !set.contains(&(index * factor)) {
            return 0;
        }
    }
    factor
}

fn number_to_words(value: f64, ordinal: bool) -> String {
    fn lookup(num: f64, prev: bool, ord: bool) -> String {
        if num <= 19.0 {
            let n = num as usize;
            format!("{}{}", if prev { " and " } else { "" }, if ord { ORDINALS[n] } else { FEW[n] })
        } else if num < 100.0 {
            let tens = (num / 10.0).floor() as usize;
            let rem = num % 10.0;
            let mut words = format!("{}{}", if prev { " and " } else { "" }, DECADES[tens - 2]);
            if rem > 0.0 {
                words.push('-');
                words.push_str(&lookup(rem, false, ord));
            } else if ord {
                words.pop();
                words.push_str("ieth");
            }
            words
        } else if num < 1000.0 {
            let hundreds = (num / 100.0).floor() as usize;
            let rem = num % 100.0;
            let mut words = format!("{}{} Hundred", if prev { ", " } else { "" }, FEW[hundreds]);
            if rem > 0.0 {
                words.push_str(&lookup(rem, true, ord));
            } else if ord {
                words.push_str("th");
            }
            words
        } else {
            // `num >= 1000` here, so `mag >= 1`; clamped anyway, so libm rounding of `log10`
            // can never index below the table
            let mut mag = (num.log10() / 3.0).floor().max(1.0);
            if mag.is_nan() || mag > MAGNITUDES.len() as f64 {
                mag = MAGNITUDES.len() as f64;
            }
            let factor = 10f64.powf(mag * 3.0);
            let mant = (num / factor).floor();
            let remainder = num - mant * factor;
            let mut words = format!(
                "{}{} {}",
                if prev { ", " } else { "" },
                lookup(mant, false, false),
                MAGNITUDES[mag as usize - 1]
            );
            if remainder > 0.0 {
                words.push_str(&lookup(remainder, true, ord));
            } else if ord {
                words.push_str("th");
            }
            words
        }
    }
    if !value.is_finite() || value < 0.0 {
        return String::new(); // callers pass finite non-negative values; never recurse on NaN
    }
    lookup(value, false, ordinal)
}

fn decimal_to_roman(mut value: f64) -> Result<String> {
    const R: [(f64, &str); 13] = [
        (1000.0, "m"),
        (900.0, "cm"),
        (500.0, "d"),
        (400.0, "cd"),
        (100.0, "c"),
        (90.0, "xc"),
        (50.0, "l"),
        (40.0, "xl"),
        (10.0, "x"),
        (9.0, "ix"),
        (5.0, "v"),
        (4.0, "iv"),
        (1.0, "i"),
    ];
    if value >= 1e7 {
        // the reference recurses once per numeral and overflows its stack (an uncoded
        // `RangeError`) from about here on; this crate reports D1016
        return Err(crate::error::JsonataError::with_args("D1016", 0, &[("value", value.into())]).boxed());
    }
    let mut out = String::new();
    'outer: loop {
        for (v, s) in R {
            if value >= v {
                out.push_str(s);
                value -= v;
                continue 'outer;
            }
        }
        break;
    }
    Ok(out)
}

fn decimal_to_letters(mut value: f64, a: char) -> String {
    let mut letters: Vec<char> = Vec::new();
    while value > 0.0 {
        let code = ((value - 1.0) % 26.0) as u32 + a as u32;
        letters.push(char::from_u32(code).unwrap_or('?'));
        value = ((value - 1.0) / 26.0).floor();
    }
    letters.reverse();
    letters.into_iter().collect()
}

/// `_formatInteger`.
pub fn format_integer_value(value: f64, f: &IntFormat) -> Result<String> {
    let negative = value < 0.0;
    let value = value.abs();
    if !value.is_finite() && f.primary != Primary::Sequence {
        let s = js_number_to_string(value);
        return Ok(if negative { format!("-{s}") } else { s });
    }
    let mut s: String;
    match f.primary {
        Primary::Letters => s = decimal_to_letters(value, if f.case == Case::Upper { 'A' } else { 'a' }),
        Primary::Roman => {
            s = decimal_to_roman(value)?;
            if f.case == Case::Upper {
                s = s.to_uppercase();
            }
        }
        Primary::Words => {
            s = number_to_words(value, f.ordinal);
            if f.case == Case::Upper {
                s = s.to_uppercase();
            } else if f.case == Case::Lower {
                s = s.to_lowercase();
            }
        }
        Primary::Decimal => {
            let mut c = chars(&js_number_to_string(value));
            let pad = f.mandatory_digits - c.len() as i64;
            if pad > 0 {
                let mut p = repeat('0', pad);
                p.extend(c);
                c = p;
            }
            if f.zero_code != 0x30 {
                for ch in c.iter_mut() {
                    *ch = char::from_u32(*ch as u32 + f.zero_code - 0x30).unwrap_or(*ch);
                }
            }
            if f.regular {
                let n = ((c.len() as i64 - 1) / f.regular_pos as i64).max(0);
                let mut ii = n;
                while ii > 0 {
                    let pos = c.len() as i64 - ii * f.regular_pos as i64;
                    insert_js(&mut c, pos, f.regular_char);
                    ii -= 1;
                }
            } else {
                for &(position, ch) in f.separators.iter().rev() {
                    let pos = c.len() as i64 - position as i64;
                    insert_js(&mut c, pos, ch);
                }
            }
            if f.ordinal {
                let last = c.last().copied().unwrap_or(' ');
                let mut suffix = match last {
                    '1' => "st",
                    '2' => "nd",
                    '3' => "rd",
                    _ => "",
                };
                if suffix.is_empty() || (c.len() > 1 && c[c.len() - 2] == '1') {
                    suffix = "th";
                }
                c.extend(suffix.chars());
            }
            s = to_string(&c);
        }
        Primary::Sequence => return Err(err1("D3130", "value", f.token.clone())),
    }
    if negative {
        s.insert(0, '-');
    }
    Ok(s)
}

/// `s.substr(0, pos) + ch + s.substr(pos)` with JavaScript's handling of out-of-range `pos`.
fn insert_js(c: &mut Chars, pos: i64, ch: char) {
    let len = c.len() as i64;
    let head_len = pos.clamp(0, len);
    let tail_start = if pos < 0 { (len + pos).max(0) } else { pos.min(len) };
    let mut out: Chars = c[..head_len as usize].to_vec();
    out.push(ch);
    out.extend_from_slice(&c[tail_start as usize..]);
    *c = out;
}

/// `$formatInteger(value, picture)` core.
pub fn format_integer(value: f64, picture: &str) -> Result<String> {
    let f = analyse_integer_picture(picture)?;
    format_integer_value(value.floor(), &f)
}

// ---- parsing -------------------------------------------------------------------------------------

struct Words {
    /// insertion ordered keys (used by the regex)
    keys: Vec<String>,
    map: HashMap<String, f64>,
}

fn words() -> &'static Words {
    static W: OnceLock<Words> = OnceLock::new();
    W.get_or_init(|| {
        let mut keys: Vec<String> = Vec::new();
        let mut map: HashMap<String, f64> = HashMap::new();
        let mut put = |k: String, v: f64| {
            if !map.contains_key(&k) {
                keys.push(k.clone());
            }
            map.insert(k, v);
        };
        for (i, w) in FEW.iter().enumerate() {
            put(w.to_lowercase(), i as f64);
        }
        for (i, w) in ORDINALS.iter().enumerate() {
            put(w.to_lowercase(), i as f64);
        }
        for (i, w) in DECADES.iter().enumerate() {
            let l = w.to_lowercase();
            let v = ((i + 2) * 10) as f64;
            put(l.clone(), v);
            let mut stem = l.clone();
            stem.pop();
            put(format!("{stem}ieth"), v);
        }
        put("hundredth".into(), 100.0);
        for (i, w) in MAGNITUDES.iter().enumerate() {
            let l = w.to_lowercase();
            let v = 10f64.powi((i as i32 + 1) * 3);
            put(l.clone(), v);
            put(format!("{l}th"), v);
        }
        Words { keys, map }
    })
}

fn words_to_number(text: &str) -> f64 {
    static SPLIT: OnceLock<regex::Regex> = OnceLock::new();
    let re = SPLIT.get_or_init(|| regex::Regex::new(r",\s|\sand\s|[\s\\-]").unwrap());
    let w = words();
    let mut segs: Vec<f64> = vec![0.0];
    for part in re.split(text) {
        match w.map.get(part) {
            Some(&v) if v < 100.0 => {
                let mut top = segs.pop().unwrap_or(0.0);
                if top >= 1000.0 {
                    segs.push(top);
                    top = 0.0;
                }
                segs.push(top + v);
            }
            Some(&v) => {
                let top = segs.pop().unwrap_or(0.0);
                segs.push(top * v);
            }
            None => {
                let top = segs.pop().unwrap_or(0.0);
                segs.push(top * f64::NAN);
            }
        }
    }
    segs.iter().sum()
}

fn roman_to_decimal(roman: &str) -> f64 {
    let mut decimal = 0.0;
    let mut max = 1.0f64;
    for c in roman.chars().rev() {
        let v = match c {
            'M' => 1000.0,
            'D' => 500.0,
            'C' => 100.0,
            'L' => 50.0,
            'X' => 10.0,
            'V' => 5.0,
            'I' => 1.0,
            _ => {
                // `undefined < max` is false: max becomes undefined, decimal NaN
                max = f64::NAN;
                decimal += f64::NAN;
                continue;
            }
        };
        if v < max {
            decimal -= v;
        } else {
            max = v;
            decimal += v;
        }
    }
    decimal
}

fn letters_to_decimal(letters: &str, a: char) -> f64 {
    let cs: Vec<char> = letters.chars().collect();
    let mut dec = 0.0;
    for i in 0..cs.len() {
        let c = cs[cs.len() - i - 1] as i64;
        dec += ((c - a as i64 + 1) as f64) * 26f64.powi(i as i32);
    }
    dec
}

/// How an integer matcher turns matched text into a number.
#[derive(Clone, Debug)]
pub enum IntParse {
    Letters(bool),
    Roman(bool),
    Words,
    Decimal(IntFormat),
}

impl IntParse {
    pub fn apply(&self, value: &str) -> f64 {
        match self {
            IntParse::Letters(upper) => letters_to_decimal(value, if *upper { 'A' } else { 'a' }),
            IntParse::Roman(upper) => {
                if *upper {
                    roman_to_decimal(value)
                } else {
                    roman_to_decimal(&value.to_uppercase())
                }
            }
            IntParse::Words => words_to_number(&value.to_lowercase()),
            IntParse::Decimal(f) => {
                let mut digits = chars(value);
                if f.ordinal {
                    digits = substring(&digits, 0, digits.len() as i64 - 2);
                }
                if f.regular {
                    digits.retain(|c| *c != ',');
                } else {
                    for (_, ch) in &f.separators {
                        digits.retain(|c| c != ch);
                    }
                }
                if f.zero_code != 0x30 {
                    for c in digits.iter_mut() {
                        let cp = *c as i64 - f.zero_code as i64 + 0x30;
                        *c = u32::try_from(cp).ok().and_then(char::from_u32).unwrap_or(*c);
                    }
                }
                parse_int(&to_string(&digits))
            }
        }
    }
}

/// `generateRegex` for an integer format: regex source and parser.
pub fn integer_matcher(f: &IntFormat) -> Result<(String, IntParse)> {
    let upper = f.case == Case::Upper;
    Ok(match f.primary {
        Primary::Letters => ((if upper { "[A-Z]+" } else { "[a-z]+" }).to_string(), IntParse::Letters(upper)),
        Primary::Roman => ((if upper { "[MDCLXVI]+" } else { "[mdclxvi]+" }).to_string(), IntParse::Roman(upper)),
        Primary::Words => {
            let w = words();
            (format!("(?:{}|and|[\\-, ])+", w.keys.join("|")), IntParse::Words)
        }
        Primary::Decimal => {
            let mut r = String::from("[0-9]");
            match f.parse_width {
                Some(w) if w != 0 => r.push_str(&format!("{{{w}}}")),
                _ => r.push('+'),
            }
            if f.ordinal {
                r.push_str("(?:th|st|nd|rd)");
            }
            (r, IntParse::Decimal(f.clone()))
        }
        Primary::Sequence => return Err(err1("D3130", "value", f.token.clone())),
    })
}

/// `$parseInteger(value, picture)` core.
pub fn parse_integer(value: &str, picture: &str) -> Result<f64> {
    let f = analyse_integer_picture(picture)?;
    let (_, parse) = integer_matcher(&f)?;
    Ok(parse.apply(value))
}
