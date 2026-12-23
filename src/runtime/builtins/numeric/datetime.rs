//! `$fromMillis` / `$toMillis` / `$now`: XPath F&O `format-dateTime` picture strings, ported from
//! `datetime.js` with an own civil-calendar implementation (no date/time dependency).
//! Time zones are fixed `+hhmm` offsets only, exactly like the reference.

use std::collections::HashMap;

use super::format_integer::*;
use super::jsstr::*;
use super::{err1, err_code};
use crate::error::Result;

/// Largest width modifier (`[Y,N]`, `[f,N]`) accepted in a date/time picture.
const MAX_PICTURE_WIDTH: i64 = 1_000_000;

const DAY: i64 = 86_400_000;
const DAYS: [&str; 8] = ["", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn default_presentation(c: char) -> Option<&'static str> {
    Some(match c {
        'Y' | 'M' | 'D' | 'd' | 'W' | 'w' | 'X' | 'x' | 'H' | 'h' | 'f' => "1",
        'F' | 'P' | 'C' | 'E' => "n",
        'm' | 's' => "01",
        'Z' | 'z' => "01:01",
        _ => return None,
    })
}

#[derive(Clone, Debug)]
struct Marker {
    component: Option<char>,
    width_min: Option<i64>,
    width_max: Option<i64>,
    has_width: bool,
    presentation2: Option<char>,
    names: Option<Case>,
    int_format: Option<IntFormat>,
    /// year truncation (`-1` = none)
    n: i64,
}

#[derive(Clone, Debug)]
enum Part {
    Literal(String),
    Marker(Marker),
}

fn width_of(s: &str) -> Option<i64> {
    if s == "*" {
        None
    } else {
        let v = parse_int(s);
        if v.is_nan() {
            None
        } else {
            Some(v as i64)
        }
    }
}

fn analyse_picture(picture: &str) -> Result<Vec<Part>> {
    let pc = chars(picture);
    let mut spec: Vec<Part> = Vec::new();
    let add_literal = |spec: &mut Vec<Part>, start: usize, end: usize| {
        if end > start {
            let lit = to_string(&pc[start..end]).replace("]]", "]");
            spec.push(Part::Literal(lit));
        }
    };
    let mut start = 0usize;
    let mut pos = 0usize;
    while pos < pc.len() {
        if pc[pos] == '[' {
            if pc.get(pos + 1) == Some(&'[') {
                add_literal(&mut spec, start, pos);
                spec.push(Part::Literal("[".into()));
                pos += 2;
                start = pos;
                continue;
            }
            add_literal(&mut spec, start, pos);
            start = pos;
            let close = index_of(&pc, &[']'], start);
            if close == -1 {
                return Err(err_code("D3135"));
            }
            pos = close as usize;
            let marker: Chars = pc[start + 1..pos].iter().copied().filter(|c| !c.is_whitespace()).collect();
            let component = marker.first().copied();
            let mut m = Marker {
                component,
                width_min: None,
                width_max: None,
                has_width: false,
                presentation2: None,
                names: None,
                int_format: None,
                n: 0,
            };
            let comma = last_index_of(&marker, &[',']);
            let pres_mod: Chars;
            if comma != -1 {
                let width_mod = substring_from(&marker, comma + 1);
                let dash = index_of(&width_mod, &['-'], 0);
                let (min, max) = if dash == -1 {
                    (to_string(&width_mod), None)
                } else {
                    (to_string(&substring(&width_mod, 0, dash)), Some(to_string(&substring_from(&width_mod, dash + 1))))
                };
                m.has_width = true;
                m.width_min = width_of(&min);
                m.width_max = max.as_deref().and_then(width_of);
                if m.width_min.is_some_and(|w| w > MAX_PICTURE_WIDTH)
                    || m.width_max.is_some_and(|w| w > MAX_PICTURE_WIDTH)
                {
                    // the formatted component would be that wide: an output-size limit (D1015)
                    return Err(crate::error::JsonataError::with_args(
                        "D1015",
                        0,
                        &[("token", "fromMillis".into()), ("value", (MAX_PICTURE_WIDTH as f64).into())],
                    )
                    .boxed());
                }
                pres_mod = substring(&marker, 1, comma);
            } else {
                pres_mod = substring_from(&marker, 1);
            }
            let presentation1: String;
            if pres_mod.len() == 1 {
                presentation1 = to_string(&pres_mod);
            } else if pres_mod.len() > 1 {
                let last = *pres_mod.last().unwrap();
                if "atco".contains(last) {
                    m.presentation2 = Some(last);
                    presentation1 = to_string(&pres_mod[..pres_mod.len() - 1]);
                } else {
                    presentation1 = to_string(&pres_mod);
                }
            } else {
                match component.and_then(default_presentation) {
                    Some(p) => presentation1 = p.to_string(),
                    None => {
                        return Err(err1("D3132", "value", component.map(String::from).unwrap_or_default()));
                    }
                }
            }
            let ordinal = m.presentation2 == Some('o');
            let comp = component.unwrap_or('\0');
            let p1: Chars = chars(&presentation1);
            if p1.first() == Some(&'n') {
                m.names = Some(Case::Lower);
            } else if p1.first() == Some(&'N') {
                m.names = Some(if p1.get(1) == Some(&'n') { Case::Title } else { Case::Upper });
            } else if "YMDdFWwXxHhmsf".contains(comp) {
                let mut pic = presentation1.clone();
                if let Some(p2) = m.presentation2 {
                    pic.push(';');
                    pic.push(p2);
                }
                let _ = ordinal;
                let mut f = analyse_integer_picture(&pic)?;
                if m.has_width {
                    if let Some(min) = m.width_min {
                        if f.is_decimal() && f.mandatory_digits < min {
                            f.mandatory_digits = min;
                        }
                    }
                }
                if comp == 'Y' {
                    m.n = -1;
                    match (m.has_width, m.width_max) {
                        (true, Some(max)) => {
                            m.n = max;
                            f.mandatory_digits = max;
                        }
                        _ => {
                            if f.is_decimal() {
                                let w = f.mandatory_digits + f.optional_digits;
                                if w >= 2 {
                                    m.n = w;
                                }
                            }
                        }
                    }
                }
                // an integer directly following another integer needs a precise parse width
                if let Some(Part::Marker(prev)) = spec.last_mut() {
                    if let Some(pf) = prev.int_format.as_mut() {
                        pf.parse_width = Some(pf.mandatory_digits);
                    }
                }
                m.int_format = Some(f);
            }
            if comp == 'Z' || comp == 'z' {
                m.int_format = Some(analyse_integer_picture(&presentation1)?);
            }
            spec.push(Part::Marker(m));
            start = pos + 1;
        }
        pos += 1;
    }
    add_literal(&mut spec, start, pos);
    Ok(spec)
}

// ---- calendar fragments ----------------------------------------------------------------------------

enum Frag {
    Num(f64),
    Str(&'static str),
    Undef,
}

fn weekday_of_days(days: i64) -> i64 {
    (days + 4).rem_euclid(7) // 0 = Sunday
}

fn start_of_first_week(year: i64, month0: i64) -> i64 {
    let (y, m) = (year + month0.div_euclid(12), month0.rem_euclid(12));
    let jan1 = days_from_civil(y, m + 1, 1) * DAY;
    let mut d = weekday_of_days(jan1 / DAY);
    if d == 0 {
        d = 7;
    }
    if d > 4 {
        jan1 + (8 - d) * DAY
    } else {
        jan1 - (d - 1) * DAY
    }
}

fn delta_weeks(start: i64, end: i64) -> f64 {
    (end - start) as f64 / (DAY * 7) as f64 + 1.0
}

fn fragment(t: i64, component: char) -> Frag {
    let days = t.div_euclid(DAY);
    let ms = t.rem_euclid(DAY);
    let (y, m, d) = civil_from_days(days);
    match component {
        'Y' => Frag::Num(y as f64),
        'M' => Frag::Num(m as f64),
        'D' => Frag::Num(d as f64),
        'd' => Frag::Num((days - days_from_civil(y, 1, 1) + 1) as f64),
        'F' => {
            let w = weekday_of_days(days);
            Frag::Num(if w == 0 { 7.0 } else { w as f64 })
        }
        'W' => {
            let sow1 = start_of_first_week(y, 0);
            let today = days_from_civil(y, m, d) * DAY;
            let mut week = delta_weeks(sow1, today);
            if week > 52.0 {
                if today >= start_of_first_week(y + 1, 0) {
                    week = 1.0;
                }
            } else if week < 1.0 {
                week = delta_weeks(start_of_first_week(y - 1, 0), today);
            }
            Frag::Num(week.floor())
        }
        'w' => {
            let sow1 = start_of_first_week(y, m - 1);
            let today = days_from_civil(y, m, d) * DAY;
            let mut week = delta_weeks(sow1, today);
            if week > 4.0 {
                if today >= start_of_first_week(y, m) {
                    week = 1.0;
                }
            } else if week < 1.0 {
                week = delta_weeks(start_of_first_week(y, m - 2), today);
            }
            Frag::Num(week.floor())
        }
        'X' => {
            let start = start_of_first_week(y, 0);
            let end = start_of_first_week(y + 1, 0);
            Frag::Num(if t < start {
                (y - 1) as f64
            } else if t >= end {
                (y + 1) as f64
            } else {
                y as f64
            })
        }
        'x' => {
            let start = start_of_first_week(y, m - 1);
            let end = start_of_first_week(y, m);
            let next_month = if m == 12 { 1 } else { m + 1 };
            let prev_month = if m == 1 { 12 } else { m - 1 };
            Frag::Num(if t < start {
                prev_month as f64
            } else if t >= end {
                next_month as f64
            } else {
                m as f64
            })
        }
        'H' => Frag::Num((ms / 3_600_000) as f64),
        'h' => {
            let h = (ms / 3_600_000) % 12;
            Frag::Num(if h == 0 { 12.0 } else { h as f64 })
        }
        'P' => Frag::Str(if ms / 3_600_000 >= 12 { "pm" } else { "am" }),
        'm' => Frag::Num(((ms / 60_000) % 60) as f64),
        's' => Frag::Num(((ms / 1000) % 60) as f64),
        'f' => Frag::Num((ms % 1000) as f64),
        'C' | 'E' => Frag::Str("ISO"),
        _ => Frag::Undef,
    }
}

// ---- formatting ------------------------------------------------------------------------------------

/// Milliseconds as an integer time value (`TimeClip`); `None` for an invalid date.
fn time_clip(x: f64) -> Option<i64> {
    if !x.is_finite() || x.abs() > 8.64e15 {
        None
    } else {
        Some(x.trunc() as i64)
    }
}

const ISO_PICTURE: &str = "[Y0001]-[M01]-[D01]T[H01]:[m01]:[s01].[f001][Z01:01t]";

/// `formatDateTime(millis, picture, timezone)`. `None` when the instant is not a valid date.
pub fn format_date_time(millis: f64, picture: Option<&str>, timezone: Option<&str>) -> Result<Option<String>> {
    // Deliberate details:
    // * the reference's offset split is kept as is, bug included: "-0530" gives
    //   hours = floor(-5.3) = -6 and minutes = -30, a shift of -6:30 printed as `-06:30`;
    // * an unparsable timezone ("Z") formats in UTC (the reference prints `NaN` fields), and an
    //   instant outside the JS date range gives undefined (the reference prints "NaN-NaN-...").
    let (mut offset_hours, mut offset_minutes) = (0.0f64, 0.0f64);
    if let Some(tz) = timezone {
        let offset = parse_int(tz);
        if offset.is_finite() {
            offset_hours = (offset / 100.0).floor();
            offset_minutes = offset % 100.0;
        }
    }
    let offset_millis = (60.0 * offset_hours + offset_minutes) * 60.0 * 1000.0;
    let t = match time_clip(millis + offset_millis) {
        Some(t) => t,
        None => return Ok(None),
    };
    // fast path: default ISO picture in UTC
    if picture.is_none() && timezone.is_none() {
        let days = t.div_euclid(DAY);
        let (y, m, d) = civil_from_days(days);
        if (0..=9999).contains(&y) {
            let ms = t.rem_euclid(DAY);
            return Ok(Some(format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
                y,
                m,
                d,
                ms / 3_600_000,
                (ms / 60_000) % 60,
                (ms / 1000) % 60,
                ms % 1000
            )));
        }
    }
    let spec = analyse_picture(picture.unwrap_or(ISO_PICTURE))?;
    let mut out = String::new();
    for part in &spec {
        match part {
            Part::Literal(l) => out.push_str(l),
            Part::Marker(m) => out.push_str(&format_component(t, m, offset_hours, offset_minutes)?),
        }
    }
    Ok(Some(out))
}

fn format_component(t: i64, m: &Marker, offset_hours: f64, offset_minutes: f64) -> Result<String> {
    let comp = match m.component {
        Some(c) => c,
        None => return Ok("undefined".into()),
    };
    let frag = fragment(t, comp);
    if "YMDdFWwXxHhms".contains(comp) {
        let mut v = match frag {
            Frag::Num(v) => v,
            _ => return Ok("undefined".into()),
        };
        if comp == 'Y' && m.n != -1 {
            v %= 10f64.powi(m.n as i32);
        }
        if let Some(names) = m.names {
            let mut s: String = if comp == 'M' || comp == 'x' {
                MONTHS.get((v as i64 - 1).max(0) as usize).copied().unwrap_or("").to_string()
            } else if comp == 'F' {
                DAYS.get(v as usize).copied().unwrap_or("").to_string()
            } else {
                return Err(err1("D3133", "value", comp.to_string()));
            };
            if names == Case::Upper {
                s = s.to_uppercase();
            } else if names == Case::Lower {
                s = s.to_lowercase();
            }
            if let Some(max) = m.width_max {
                let c = chars(&s);
                if c.len() as i64 > max {
                    s = to_string(&c[..max.max(0) as usize]);
                }
            }
            return Ok(s);
        }
        return match &m.int_format {
            Some(f) => format_integer_value(v, f),
            None => Ok("undefined".into()),
        };
    }
    if comp == 'f' {
        let v = match frag {
            Frag::Num(v) => v,
            _ => 0.0,
        };
        return match &m.int_format {
            Some(f) => format_integer_value(v, f),
            None => Ok("undefined".into()),
        };
    }
    if comp == 'Z' || comp == 'z' {
        let f = m.int_format.as_ref().expect("Z/z always has an integer format");
        let offset = offset_hours * 100.0 + offset_minutes;
        let mut s: String;
        if f.regular {
            s = format_integer_value(offset, f)?;
        } else {
            let nd = f.mandatory_digits;
            if nd == 1 || nd == 2 {
                s = format_integer_value(offset_hours, f)?;
                if offset_minutes != 0.0 {
                    s.push(':');
                    s.push_str(&format_integer(offset_minutes, "00")?);
                }
            } else if nd == 3 || nd == 4 {
                s = format_integer_value(offset, f)?;
            } else {
                return Err(err1("D3134", "value", nd.to_string()));
            }
        }
        if offset >= 0.0 {
            s.insert(0, '+');
        }
        if comp == 'z' {
            s.insert_str(0, "GMT");
        }
        if offset == 0.0 && m.presentation2 == Some('t') {
            s = "Z".into();
        }
        return Ok(s);
    }
    match frag {
        Frag::Str(s) => {
            if comp == 'P' && m.names == Some(Case::Upper) {
                Ok(s.to_uppercase())
            } else {
                Ok(s.to_string())
            }
        }
        Frag::Num(v) => Ok(js_num(v)),
        Frag::Undef => Ok("undefined".into()),
    }
}

fn js_num(v: f64) -> String {
    crate::runtime::number::js_number_to_string(v)
}

// ---- parsing ---------------------------------------------------------------------------------------

enum PartParse {
    None,
    Int(IntParse),
    Tz { is_z: bool, sep: Option<char> },
    Frac,
    Lookup(HashMap<String, f64>),
}

fn part_matcher(m: &Marker) -> Result<(String, PartParse)> {
    let comp = m.component.unwrap_or('\0');
    if comp == 'Z' || comp == 'z' {
        let f = m.int_format.as_ref().unwrap();
        let sep = if f.regular { Some(f.regular_char) } else { None };
        let mut r = String::new();
        if comp == 'z' {
            r.push_str("GMT");
        }
        r.push_str("[-+][0-9]+");
        if let Some(c) = sep {
            r.push(c);
            r.push_str("[0-9]+");
        }
        return Ok((r, PartParse::Tz { is_z: comp == 'z', sep }));
    }
    if comp == 'f' {
        return Ok(("[0-9]+".into(), PartParse::Frac));
    }
    if let Some(f) = &m.int_format {
        let (r, p) = integer_matcher(f)?;
        return Ok((r, PartParse::Int(p)));
    }
    let mut lookup: HashMap<String, f64> = HashMap::new();
    let trunc = |name: &str| -> String {
        match m.width_max {
            Some(max) if max > 0 => to_string(&substring(&chars(name), 0, max)),
            _ => name.to_string(),
        }
    };
    if comp == 'M' || comp == 'x' {
        for (i, n) in MONTHS.iter().enumerate() {
            lookup.insert(trunc(n), (i + 1) as f64);
        }
    } else if comp == 'F' {
        for (i, n) in DAYS.iter().enumerate().skip(1) {
            lookup.insert(trunc(n), i as f64);
        }
    } else if comp == 'P' {
        for (k, v) in [("am", 0.0), ("AM", 0.0), ("pm", 1.0), ("PM", 1.0)] {
            lookup.insert(k.into(), v);
        }
    } else {
        return Err(err1("D3133", "value", comp.to_string()));
    }
    Ok(("[a-zA-Z]+".into(), PartParse::Lookup(lookup)))
}

impl PartParse {
    /// `None` = JavaScript `undefined`.
    fn parse(&self, value: &str) -> Option<f64> {
        match self {
            PartParse::None => None,
            PartParse::Int(p) => Some(p.apply(value)),
            PartParse::Frac => {
                let head: String = value.chars().take(3).collect();
                let v: f64 = format!("0.{head}").parse().unwrap_or(f64::NAN);
                Some(v * 1000.0)
            }
            PartParse::Lookup(m) => m.get(value).copied(),
            PartParse::Tz { is_z, sep } => {
                let value = if *is_z { value.chars().skip(3).collect::<String>() } else { value.to_string() };
                let (hours, minutes) = match sep {
                    Some(c) => {
                        let i = value.find(*c).unwrap_or(value.len());
                        (parse_int(&value[..i]), parse_int(value.get(i + c.len_utf8()..).unwrap_or("")))
                    }
                    None => {
                        let numdigits = value.chars().count() as i64 - 1;
                        if numdigits <= 2 {
                            (parse_int(&value), 0.0)
                        } else {
                            let c = chars(&value);
                            (parse_int(&to_string(&substring(&c, 0, 3))), parse_int(&to_string(&substring_from(&c, 3))))
                        }
                    }
                };
                Some(hours * 60.0 + minutes)
            }
        }
    }
}

fn js_truthy(v: Option<f64>) -> bool {
    matches!(v, Some(x) if x != 0.0 && !x.is_nan())
}

/// `Date.UTC(y, m, d, h, mi, s, ms)` with JavaScript argument coercion.
fn date_utc(y: f64, mo: f64, d: f64, h: f64, mi: f64, s: f64, ms: f64) -> f64 {
    let args = [y, mo, d, h, mi, s, ms];
    if args.iter().any(|a| !a.is_finite()) {
        return f64::NAN;
    }
    let [y, mo, d, h, mi, s, ms] = args.map(|a| a.trunc());
    let y = if (0.0..=99.0).contains(&y) { 1900.0 + y } else { y };
    let ym = y + (mo / 12.0).floor();
    let mn = mo.rem_euclid(12.0);
    if ym.abs() > 400_000.0 {
        return f64::NAN;
    }
    let days = days_from_civil(ym as i64, mn as i64 + 1, 1) as f64 + d - 1.0;
    let t = days * DAY as f64 + (((h * 60.0 + mi) * 60.0 + s) * 1000.0 + ms);
    if t.abs() > 8.64e15 {
        f64::NAN
    } else {
        t
    }
}

/// A compiled `$toMillis` picture: the matching regex and how each group is read.
struct ParsePlan {
    re: regex::Regex,
    parses: Vec<(char, PartParse)>,
}

fn build_parse_plan(picture: &str) -> Result<ParsePlan> {
    let spec = analyse_picture(picture)?;
    let mut regex_src = String::from("^");
    let mut parses: Vec<(char, PartParse)> = Vec::new();
    for part in &spec {
        match part {
            Part::Literal(l) => {
                regex_src.push('(');
                regex_src.push_str(&regex::escape(l));
                regex_src.push(')');
                parses.push(('\0', PartParse::None));
            }
            Part::Marker(m) => {
                let (r, p) = part_matcher(m)?;
                regex_src.push('(');
                regex_src.push_str(&r);
                regex_src.push(')');
                parses.push((m.component.unwrap_or('\0'), p));
            }
        }
    }
    regex_src.push('$');
    let re = match regex::RegexBuilder::new(&regex_src)
        .case_insensitive(true)
        .size_limit(1 << 20)
        .dfa_size_limit(1 << 20)
        .build()
    {
        Ok(r) => r,
        Err(_) => return Err(err_code("D3136")),
    };
    Ok(ParsePlan { re, parses })
}

/// Pictures compiled per thread, most recently used first (a picture is usually a literal used
/// for every row, so a few entries are enough; failures are not cached).
const PLAN_CACHE_SIZE: usize = 8;
/// Pictures longer than this are compiled every time (and not kept alive by the cache).
const PLAN_CACHE_MAX_PICTURE: usize = 256;

thread_local! {
    static PLANS: std::cell::RefCell<Vec<(Box<str>, std::rc::Rc<ParsePlan>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn parse_plan(picture: &str) -> Result<std::rc::Rc<ParsePlan>> {
    if picture.len() > PLAN_CACHE_MAX_PICTURE {
        return build_parse_plan(picture).map(std::rc::Rc::new);
    }
    let hit = PLANS.with(|c| {
        let mut c = c.borrow_mut();
        let i = c.iter().position(|(p, _)| &**p == picture)?;
        let e = c.remove(i);
        let plan = e.1.clone();
        c.insert(0, e);
        Some(plan)
    });
    if let Some(p) = hit {
        return Ok(p);
    }
    let plan = std::rc::Rc::new(build_parse_plan(picture)?);
    PLANS.with(|c| {
        let mut c = c.borrow_mut();
        c.truncate(PLAN_CACHE_SIZE - 1);
        c.insert(0, (picture.into(), plan.clone()));
    });
    Ok(plan)
}

/// `parseDateTime(timestamp, picture)`; `None` = undefined.
fn parse_date_time(timestamp: &str, picture: &str, now_ms: i64) -> Result<Option<f64>> {
    let plan = parse_plan(picture)?;
    let parses = &plan.parses;
    let caps = match plan.re.captures(timestamp) {
        Some(c) => c,
        None => return Ok(None),
    };
    // component -> value (None = undefined), keeping insertion semantics of the JS object
    let mut comps: HashMap<char, Option<f64>> = HashMap::new();
    for (i, (comp, p)) in parses.iter().enumerate() {
        if matches!(p, PartParse::None) {
            continue;
        }
        let text = caps.get(i + 1).map(|m| m.as_str()).unwrap_or("");
        comps.insert(*comp, p.parse(text));
    }
    if comps.is_empty() {
        return Ok(None);
    }
    let get = |c: &HashMap<char, Option<f64>>, k: char| -> Option<f64> { c.get(&k).copied().flatten() };

    let mut mask = 0u32;
    for k in "YXMxWwdD".chars() {
        mask = (mask << 1) + js_truthy(get(&comps, k)) as u32;
    }
    let is_type = |ty: u32, mask: u32| (!ty & mask) == 0 && (ty & mask) != 0;
    let date_a = is_type(161, mask);
    let date_b = !date_a && is_type(130, mask);
    let date_c = is_type(84, mask);
    let date_d = !date_c && is_type(72, mask);
    mask = 0;
    for k in "PHhmsf".chars() {
        mask = (mask << 1) + js_truthy(get(&comps, k)) as u32;
    }
    let time_a = is_type(23, mask);
    let time_b = !time_a && is_type(47, mask);

    let date_comps = if date_b {
        "YD"
    } else if date_c {
        "XxwF"
    } else if date_d {
        "XWF"
    } else {
        "YMD"
    };
    let time_comps = if time_b { "Phmsf" } else { "Hmsf" };
    let all = format!("{date_comps}{time_comps}");

    let mut start_specified = false;
    let mut end_specified = false;
    for part in all.chars() {
        if get(&comps, part).is_none() {
            if start_specified {
                comps.insert(part, Some(if "MDd".contains(part) { 1.0 } else { 0.0 }));
                end_specified = true;
            } else {
                let v = match fragment(now_ms, part) {
                    Frag::Num(v) => Some(v),
                    Frag::Str(_) => Some(f64::NAN), // `components.P === 1` is false for a string
                    Frag::Undef => None,
                };
                comps.insert(part, v);
            }
        } else {
            start_specified = true;
            if end_specified {
                return Err(err_code("D3136"));
            }
        }
    }

    let num = |c: &HashMap<char, Option<f64>>, k: char| -> f64 { get(c, k).unwrap_or(f64::NAN) };
    let mut month = num(&comps, 'M');
    if month > 0.0 {
        month -= 1.0;
    } else {
        month = 0.0;
    }
    let mut year = num(&comps, 'Y');
    let mut day = num(&comps, 'D');
    if date_b {
        let first_jan = date_utc(year, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0);
        let derived = first_jan + (num(&comps, 'd') - 1.0) * DAY as f64;
        match time_clip(derived) {
            Some(t) => {
                let (y, m, d) = civil_from_days(t.div_euclid(DAY));
                let _ = y;
                month = (m - 1) as f64;
                day = d as f64;
            }
            None => {
                month = f64::NAN;
                day = f64::NAN;
            }
        }
    }
    if date_c || date_d {
        return Err(err_code("D3136"));
    }
    let mut hour = num(&comps, 'H');
    if time_b {
        let h = num(&comps, 'h');
        hour = if h == 12.0 { 0.0 } else { h };
        if get(&comps, 'P') == Some(1.0) {
            hour += 12.0;
        }
    }
    if date_b {
        // Y stays as parsed
        year = num(&comps, 'Y');
    }
    let mut millis = date_utc(year, month, day, hour, num(&comps, 'm'), num(&comps, 's'), num(&comps, 'f'));
    let tz = if js_truthy(get(&comps, 'Z')) { get(&comps, 'Z') } else { get(&comps, 'z') };
    if js_truthy(tz) {
        millis -= tz.unwrap() * 60.0 * 1000.0;
    }
    Ok(Some(millis))
}

/// ISO 8601 timestamp (as accepted by the reference regex) to epoch millis, as V8's `Date.parse`
/// gives it (NaN when it would reject it). Timestamps without an offset are taken as UTC.
fn parse_iso(ts: &str) -> Option<f64> {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"^([0-9]{4})(?:-([01][0-9]))?(?:-([0-3][0-9]))?(?:T([0-2][0-9]):([0-5][0-9]):([0-5][0-9]))?(?:\.([0-9]+))?([+-][0-2][0-9]:?[0-5][0-9]|Z)?$",
        )
        .unwrap()
    });
    let c = re.captures(ts)?;
    let n = |i: usize| c.get(i).map(|m| m.as_str().parse::<i64>().unwrap_or(0));
    let year = n(1)?;
    let month = n(2).unwrap_or(1);
    let day = n(3).unwrap_or(1);
    // V8's `Date.parse` accepts any day from 1 to 31 and rolls a day past the end of the month
    // over into the next one ("2018-02-30" is 2018-03-02; `days_from_civil` is linear in the day)
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Some(f64::NAN);
    }
    let (h, mi, s) = (n(4).unwrap_or(0), n(5).unwrap_or(0), n(6).unwrap_or(0));
    let frac: i64 = match c.get(7) {
        Some(m) => {
            let mut d: String = m.as_str().chars().take(3).collect();
            while d.len() < 3 {
                d.push('0');
            }
            d.parse().unwrap_or(0)
        }
        None => 0,
    };
    if h > 24 || (h == 24 && (mi != 0 || s != 0 || frac != 0)) {
        return Some(f64::NAN);
    }
    // V8's `Date.parse` (ES date-time string format): a fraction or a numeric offset needs a
    // time ("2018-01-01.5", "2018-01-01+05:00" are NaN; "2018-01-01Z" is valid), and offset
    // hours above 23 are NaN
    let has_time = c.get(4).is_some();
    if !has_time && (c.get(7).is_some() || c.get(8).is_some_and(|m| m.as_str() != "Z")) {
        return Some(f64::NAN);
    }
    let mut tz_min = 0i64;
    if let Some(m) = c.get(8) {
        let z = m.as_str();
        if z != "Z" && z[1..3].parse::<i64>().unwrap_or(0) > 23 {
            return Some(f64::NAN);
        }
        if z != "Z" {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let digits: String = z[1..].chars().filter(|c| *c != ':').collect();
            let hh: i64 = digits[..2].parse().unwrap_or(0);
            let mm: i64 = digits[2..].parse().unwrap_or(0);
            tz_min = sign * (hh * 60 + mm);
        }
    }
    let t = days_from_civil(year, month, day) * DAY + ((h * 60 + mi) * 60 + s) * 1000 + frac - tz_min * 60_000;
    Some(t as f64)
}

/// `toMillis(timestamp, picture)`. `Ok(None)` = undefined.
pub fn to_millis(timestamp: &str, picture: Option<&str>, now_ms: i64) -> Result<Option<f64>> {
    match picture {
        None => match parse_iso(timestamp) {
            Some(v) => Ok(Some(v)),
            None => Err(err1("D3110", "value", timestamp.to_string())),
        },
        Some(p) => parse_date_time(timestamp, p, now_ms),
    }
}
