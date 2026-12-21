//! `$formatNumber`: XPath F&O `fn:format-number` picture strings, ported from `functions.js`
//! (quirks included: the reference mixes UTF-16 indexes and string searches, so does this port).

use super::jsstr::*;
use super::{err_code, round_half_even};
use crate::error::Result;

#[derive(Clone)]
pub struct Props {
    pub decimal_separator: Chars,
    pub grouping_separator: Chars,
    pub exponent_separator: Chars,
    pub infinity: Chars,
    pub minus_sign: Chars,
    pub nan: Chars,
    pub percent: Chars,
    pub per_mille: Chars,
    pub zero_digit: Chars,
    pub digit: Chars,
    pub pattern_separator: Chars,
}

impl Default for Props {
    fn default() -> Self {
        Props {
            decimal_separator: chars("."),
            grouping_separator: chars(","),
            exponent_separator: chars("e"),
            infinity: chars("Infinity"),
            minus_sign: chars("-"),
            nan: chars("NaN"),
            percent: chars("%"),
            per_mille: chars("\u{2030}"),
            zero_digit: chars("0"),
            digit: chars("#"),
            pattern_separator: chars(";"),
        }
    }
}

impl Props {
    /// Applies one option override (unknown keys are ignored: the reference stores them unused).
    pub fn set(&mut self, key: &str, value: &str) {
        let v = chars(value);
        match key {
            "decimal-separator" => self.decimal_separator = v,
            "grouping-separator" => self.grouping_separator = v,
            "exponent-separator" => self.exponent_separator = v,
            "infinity" => self.infinity = v,
            "minus-sign" => self.minus_sign = v,
            "NaN" => self.nan = v,
            "percent" => self.percent = v,
            "per-mille" => self.per_mille = v,
            "zero-digit" => self.zero_digit = v,
            "digit" => self.digit = v,
            "pattern-separator" => self.pattern_separator = v,
            _ => {}
        }
    }
}

struct Parts {
    prefix: Chars,
    suffix: Chars,
    active: Chars,
    mantissa: Chars,
    exponent: Option<Chars>,
    integer: Chars,
    fractional: Chars,
    subpicture: Chars,
}

struct Analysed {
    integer_grouping: Vec<i64>,
    regular_grouping: i64,
    min_int: i64,
    scaling: i64,
    prefix: Chars,
    frac_grouping: Vec<i64>,
    min_frac: i64,
    max_frac: i64,
    min_exp: i64,
    suffix: Chars,
    picture: Chars,
}

/// `ch === str` where `str` is a property string (equal only when it is that single char).
fn is(ch: char, s: &[char]) -> bool {
    s.len() == 1 && s[0] == ch
}

pub fn format_number(value: f64, picture: &str, props: &Props) -> Result<String> {
    let zero_code = props.zero_digit.first().copied().unwrap_or('0') as u32;
    let family: Chars = (0..10).map(|i| char::from_u32(zero_code + i).unwrap_or('\u{fffd}')).collect();
    let in_family = |c: char| family.contains(&c);
    let is_active = |c: char| {
        family.contains(&c)
            || is(c, &props.decimal_separator)
            || is(c, &props.exponent_separator)
            || is(c, &props.grouping_separator)
            || is(c, &props.digit)
            || is(c, &props.pattern_separator)
    };
    let pc = chars(picture);
    let sub_pictures = split(&pc, &props.pattern_separator);
    if sub_pictures.len() > 2 {
        return Err(err_code("D3080"));
    }

    let split_parts = |sub: &Chars| -> Parts {
        let n = sub.len();
        let mut prefix: Chars = Vec::new();
        for (i, &ch) in sub.iter().enumerate() {
            if is_active(ch) && !is(ch, &props.exponent_separator) {
                prefix = sub[..i].to_vec();
                break;
            }
        }
        let mut suffix: Chars = Vec::new();
        for i in (0..n).rev() {
            let ch = sub[i];
            if is_active(ch) && !is(ch, &props.exponent_separator) {
                suffix = sub[i + 1..].to_vec();
                break;
            }
        }
        let active = substring(sub, prefix.len() as i64, n as i64 - suffix.len() as i64);
        let exp_pos = index_of(sub, &props.exponent_separator, prefix.len());
        let (mantissa, exponent) = if exp_pos == -1 || exp_pos > n as i64 - suffix.len() as i64 {
            (active.clone(), None)
        } else {
            (substring(&active, 0, exp_pos), Some(substring_from(&active, exp_pos + 1)))
        };
        let dec_pos = index_of(&mantissa, &props.decimal_separator, 0);
        let (integer, fractional) = if dec_pos == -1 {
            (mantissa.clone(), suffix.clone())
        } else {
            (substring(&mantissa, 0, dec_pos), substring_from(&mantissa, dec_pos + 1))
        };
        Parts { prefix, suffix, active, mantissa, exponent, integer, fractional, subpicture: sub.clone() }
    };

    let validate = |p: &Parts| -> Result<()> {
        let mut error: Option<&str> = None;
        let sub = &p.subpicture;
        let dec_pos = index_of(sub, &props.decimal_separator, 0);
        if dec_pos != last_index_of(sub, &props.decimal_separator) {
            error = Some("D3081");
        }
        if index_of(sub, &props.percent, 0) != last_index_of(sub, &props.percent) {
            error = Some("D3082");
        }
        if index_of(sub, &props.per_mille, 0) != last_index_of(sub, &props.per_mille) {
            error = Some("D3083");
        }
        let has_pct = index_of(sub, &props.percent, 0) != -1;
        let has_pm = index_of(sub, &props.per_mille, 0) != -1;
        if has_pct && has_pm {
            error = Some("D3084");
        }
        let valid = p.mantissa.iter().any(|&c| in_family(c) || is(c, &props.digit));
        if !valid {
            error = Some("D3085");
        }
        if p.active.iter().any(|&c| !is_active(c)) {
            error = Some("D3086");
        }
        let char_at = |i: i64| -> Option<char> {
            if i >= 0 && (i as usize) < sub.len() {
                Some(sub[i as usize])
            } else {
                None
            }
        };
        if dec_pos != -1 {
            let g = |c: Option<char>| c.map(|c| is(c, &props.grouping_separator)).unwrap_or(false);
            if g(char_at(dec_pos - 1)) || g(char_at(dec_pos + 1)) {
                error = Some("D3087");
            }
        } else if p.integer.last().map(|&c| is(c, &props.grouping_separator)).unwrap_or(false) {
            error = Some("D3088");
        }
        let mut gg = props.grouping_separator.clone();
        gg.extend_from_slice(&props.grouping_separator);
        if index_of(sub, &gg, 0) != -1 {
            error = Some("D3089");
        }
        let opt = index_of(&p.integer, &props.digit, 0);
        if opt != -1 && substring(&p.integer, 0, opt).iter().any(|&c| in_family(c)) {
            error = Some("D3090");
        }
        let opt = last_index_of(&p.fractional, &props.digit);
        if opt != -1 && substring_from(&p.fractional, opt).iter().any(|&c| in_family(c)) {
            error = Some("D3091");
        }
        if let Some(e) = &p.exponent {
            if !e.is_empty() && (has_pct || has_pm) {
                error = Some("D3092");
            }
            if e.is_empty() || e.iter().any(|&c| !in_family(c)) {
                error = Some("D3093");
            }
        }
        match error {
            Some(c) => Err(err_code(c)),
            None => Ok(()),
        }
    };

    let analyse = |p: &Parts| -> Analysed {
        let grouping_positions = |part: &Chars, to_left: bool| -> Vec<i64> {
            let mut positions = Vec::new();
            let mut gp = index_of(part, &props.grouping_separator, 0);
            while gp != -1 {
                let seg: Chars = if to_left { substring(part, 0, gp) } else { substring_from(part, gp) };
                let n = seg.iter().filter(|&&c| in_family(c) || is(c, &props.digit)).count();
                positions.push(n as i64);
                gp = index_of(&p.integer, &props.grouping_separator, gp as usize + 1);
            }
            positions
        };
        let integer_grouping = grouping_positions(&p.integer, false);
        let regular = |idx: &Vec<i64>| -> i64 {
            if idx.is_empty() {
                return 0;
            }
            fn g(a: i64, b: i64) -> i64 {
                if b == 0 {
                    a
                } else {
                    g(b, a % b)
                }
            }
            let factor = idx.iter().copied().reduce(g).unwrap_or(0);
            // a set: linear in the picture length (pictures may come from data)
            let set: std::collections::HashSet<i64> = idx.iter().copied().collect();
            for index in 1..=idx.len() as i64 {
                if !set.contains(&(index * factor)) {
                    return 0;
                }
            }
            factor
        };
        let regular_grouping = regular(&integer_grouping);
        let frac_grouping = grouping_positions(&p.fractional, true);
        let mut min_int = p.integer.iter().filter(|&&c| in_family(c)).count() as i64;
        let scaling = min_int;
        let mut min_frac = p.fractional.iter().filter(|&&c| in_family(c)).count() as i64;
        let mut max_frac = p.fractional.iter().filter(|&&c| in_family(c) || is(c, &props.digit)).count() as i64;
        let exp_present = p.exponent.is_some();
        if min_int == 0 && max_frac == 0 {
            if exp_present {
                min_frac = 1;
                max_frac = 1;
            } else {
                min_int = 1;
            }
        }
        if exp_present && min_int == 0 && index_of(&p.integer, &props.digit, 0) != -1 {
            min_int = 1;
        }
        if min_int == 0 && min_frac == 0 {
            min_frac = 1;
        }
        let min_exp = match &p.exponent {
            Some(e) => e.iter().filter(|&&c| in_family(c)).count() as i64,
            None => 0,
        };
        Analysed {
            integer_grouping,
            regular_grouping,
            min_int,
            scaling,
            prefix: p.prefix.clone(),
            frac_grouping,
            min_frac,
            max_frac,
            min_exp,
            suffix: p.suffix.clone(),
            picture: p.subpicture.clone(),
        }
    };

    let parts: Vec<Parts> = sub_pictures.iter().map(split_parts).collect();
    for p in &parts {
        validate(p)?;
    }
    let mut vars: Vec<Analysed> = parts.iter().map(analyse).collect();
    if vars.len() == 1 {
        let a = &vars[0];
        let mut prefix = props.minus_sign.clone();
        prefix.extend_from_slice(&a.prefix);
        let b = Analysed {
            integer_grouping: a.integer_grouping.clone(),
            regular_grouping: a.regular_grouping,
            min_int: a.min_int,
            scaling: a.scaling,
            prefix,
            frac_grouping: a.frac_grouping.clone(),
            min_frac: a.min_frac,
            max_frac: a.max_frac,
            min_exp: a.min_exp,
            suffix: a.suffix.clone(),
            picture: a.picture.clone(),
        };
        vars.push(b);
    }

    let pic = if value >= 0.0 { &vars[0] } else { &vars[1] };
    let adjusted = if index_of(&pic.picture, &props.percent, 0) != -1 {
        value * 100.0
    } else if index_of(&pic.picture, &props.per_mille, 0) != -1 {
        value * 1000.0
    } else {
        value
    };

    let mut mantissa;
    let mut exponent: Option<f64> = None;
    if pic.min_exp == 0 {
        mantissa = adjusted;
    } else {
        let max_m = 10f64.powf(pic.scaling as f64);
        let min_m = 10f64.powf(pic.scaling as f64 - 1.0);
        mantissa = adjusted;
        let mut e = 0.0;
        // a non-finite mantissa (JSON `1e400` is Infinity) would never get below `max_m`; the
        // iteration cap covers every finite double and degenerate scalings
        if mantissa != 0.0 && mantissa.is_finite() {
            let mut guard = 0;
            while mantissa.abs() < min_m && guard < 2200 {
                mantissa *= 10.0;
                e -= 1.0;
                guard += 1;
            }
            while mantissa.abs() > max_m && guard < 2200 {
                mantissa /= 10.0;
                e += 1.0;
                guard += 1;
            }
        }
        exponent = Some(e);
    }
    let rounded = round_half_even(mantissa, Some(pic.max_frac as f64));

    let zero_digit = props.zero_digit.first().copied().unwrap_or('0');
    let make_string = |v: f64, dp: usize| -> Chars {
        let s = to_fixed(v.abs(), dp);
        s.chars().map(|d| if d.is_ascii_digit() { family[d as usize - 48] } else { d }).collect()
    };
    let dec_sep = &props.decimal_separator;
    let group_sep = &props.grouping_separator;
    let mut sv = make_string(rounded, pic.max_frac.max(0) as usize);
    let dp = index_of(&sv, &['.'], 0);
    if dp == -1 {
        sv.extend_from_slice(dec_sep);
    } else {
        // String.replace('.', sep): first occurrence only
        let mut out = sv[..dp as usize].to_vec();
        out.extend_from_slice(dec_sep);
        out.extend_from_slice(&sv[dp as usize + 1..]);
        sv = out;
    }
    let lead = sv.iter().take_while(|&&c| c == zero_digit).count();
    sv.drain(..lead);
    while sv.last() == Some(&zero_digit) {
        sv.pop();
    }
    // bullets 8 & 9
    let mut decimal_pos = index_of(&sv, dec_sep, 0);
    let pad_left = pic.min_int - decimal_pos;
    let pad_right = pic.min_frac - (sv.len() as i64 - decimal_pos - 1);
    let mut pre = repeat(zero_digit, pad_left);
    pre.extend(sv);
    sv = pre;
    sv.extend(repeat(zero_digit, pad_right));
    decimal_pos = index_of(&sv, dec_sep, 0);
    // bullet 10
    if pic.regular_grouping > 0 {
        // The reference inserts a separator at `decimal_pos - g * regular` for g = 1..=count,
        // right to left, so each position is still an index of the original string (all lie in
        // 1..decimal_pos): one linear pass gives the same text.
        let group_count = (decimal_pos - 1).div_euclid(pic.regular_grouping);
        if group_count > 0 {
            let lowest = decimal_pos - group_count * pic.regular_grouping;
            let mut out = Vec::with_capacity(sv.len() + group_count as usize * group_sep.len());
            for (i, &c) in sv.iter().enumerate() {
                let i = i as i64;
                if i >= lowest && i < decimal_pos && (decimal_pos - i) % pic.regular_grouping == 0 {
                    out.extend_from_slice(group_sep);
                }
                out.push(c);
            }
            sv = out;
        }
    } else {
        for &pos in &pic.integer_grouping {
            insert_at(&mut sv, decimal_pos - pos, group_sep);
            decimal_pos += 1;
        }
    }
    // bullet 11
    decimal_pos = index_of(&sv, dec_sep, 0);
    for &pos in &pic.frac_grouping {
        insert_at(&mut sv, pos + decimal_pos + 1, group_sep);
    }
    // bullet 12
    decimal_pos = index_of(&sv, dec_sep, 0);
    if index_of(&pic.picture, dec_sep, 0) == -1 || decimal_pos == sv.len() as i64 - 1 {
        sv.pop();
    }
    // bullet 13
    if let Some(e) = exponent {
        let mut se = make_string(e, 0);
        let pad = pic.min_exp - se.len() as i64;
        if pad > 0 {
            let mut p = repeat(zero_digit, pad);
            p.extend(se);
            se = p;
        }
        sv.extend_from_slice(&props.exponent_separator);
        if e < 0.0 {
            sv.extend_from_slice(&props.minus_sign);
        }
        sv.extend(se);
    }
    // bullet 14
    let mut out = pic.prefix.clone();
    out.extend(sv);
    out.extend_from_slice(&pic.suffix);
    Ok(to_string(&out))
}

/// `s = s.slice(0, at) + sep + s.slice(at)` (JS `slice` index rules: negative counts from the
/// end, clamped), done in place.
fn insert_at(s: &mut Chars, at: i64, sep: &[char]) {
    let len = s.len() as i64;
    let at = if at < 0 { (len + at).max(0) } else { at.min(len) } as usize;
    s.splice(at..at, sep.iter().copied());
}
