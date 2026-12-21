//! Number formatting that matches JavaScript.
//!
//! * [`js_number_to_string`] is `Number.prototype.toString()` (shortest round-trip digits, JS
//!   exponent thresholds, `-0` -> `0`).
//! * [`normalise_15`] is jsonata's `Number(val.toPrecision(15))` applied by `$string` to
//!   non-integer numbers (see `functions.js`, `string()`).
//!
//! Safe code only.

use std::fmt::{self, Write};

/// Small fixed buffer implementing `fmt::Write`; large enough for any JS number string.
pub struct NumBuf {
    buf: [u8; 48],
    len: usize,
}

impl NumBuf {
    pub fn new() -> Self {
        NumBuf { buf: [0; 48], len: 0 }
    }
    /// The formatted bytes (ASCII).
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
    /// The formatted text.
    pub fn as_str(&self) -> &str {
        // Only ASCII is ever written.
        std::str::from_utf8(self.as_bytes()).unwrap_or("")
    }
    fn push(&mut self, b: u8) {
        if self.len < self.buf.len() {
            self.buf[self.len] = b;
            self.len += 1;
        }
    }
    fn push_all(&mut self, s: &[u8]) {
        for &b in s {
            self.push(b);
        }
    }
}

impl Default for NumBuf {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Write for NumBuf {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.push_all(s.as_bytes());
        Ok(())
    }
}

/// Format a finite `f64` exactly as JavaScript's `Number.prototype.toString()`.
/// Non-finite input yields `NaN` / `Infinity` / `-Infinity` (callers normally reject these first).
pub fn js_number_to_buf(x: f64, out: &mut NumBuf) {
    if x.is_nan() {
        out.push_all(b"NaN");
        return;
    }
    if x == 0.0 {
        out.push(b'0');
        return;
    }
    if x < 0.0 {
        out.push(b'-');
    }
    if x.is_infinite() {
        out.push_all(b"Infinity");
        return;
    }
    let a = x.abs();
    if a < 1e15 && a.fract() == 0.0 {
        let _ = write!(out, "{}", a as u64);
        return;
    }
    // Shortest round-trip digits (ryu): "123.456", "1.5e-7", "1e21"; reduce to digits + exponent.
    let mut rb = ryu::Buffer::new();
    let s = rb.format_finite(a).as_bytes();
    let (mant, exp10) = match s.iter().position(|&c| c == b'e') {
        Some(e) => (&s[..e], std::str::from_utf8(&s[e + 1..]).ok().and_then(|t| t.parse::<i32>().ok()).unwrap_or(0)),
        None => (s, 0),
    };
    let mut digits = [0u8; 32];
    let mut k = 0usize;
    let mut int_digits = 0i32;
    let mut seen_point = false;
    for &c in mant {
        if c == b'.' {
            seen_point = true;
        } else if k < digits.len() {
            digits[k] = c;
            k += 1;
            if !seen_point {
                int_digits += 1;
            }
        }
    }
    // strip leading zeros (each one moves the point left of the first significant digit)
    let mut lead = 0usize;
    while lead + 1 < k && digits[lead] == b'0' {
        lead += 1;
    }
    let n = int_digits - lead as i32 + exp10;
    let mut end = k;
    while end > lead + 1 && digits[end - 1] == b'0' {
        end -= 1;
    }
    digits.copy_within(lead..end, 0);
    k = end - lead;
    let ds = &digits[..k];
    let ki = k as i32;
    if ki <= n && n <= 21 {
        out.push_all(ds);
        for _ in 0..(n - ki) {
            out.push(b'0');
        }
    } else if 0 < n && n <= 21 {
        out.push_all(&ds[..n as usize]);
        out.push(b'.');
        out.push_all(&ds[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_all(b"0.");
        for _ in 0..(-n) {
            out.push(b'0');
        }
        out.push_all(ds);
    } else {
        let e = n - 1;
        out.push(ds[0]);
        if k > 1 {
            out.push(b'.');
            out.push_all(&ds[1..]);
        }
        out.push(b'e');
        out.push(if e < 0 { b'-' } else { b'+' });
        let _ = write!(out, "{}", e.abs());
    }
}

/// `Number.prototype.toString()` as an owned `String`.
pub fn js_number_to_string(x: f64) -> String {
    let mut b = NumBuf::new();
    js_number_to_buf(x, &mut b);
    b.as_str().to_owned()
}

/// jsonata's `$string` normalisation: `Number(x.toPrecision(15))` for non-integers; integers and
/// non-finite values are returned unchanged. `toPrecision` rounds the exact binary value
/// half-up (larger magnitude on ties).
pub fn normalise_15(x: f64) -> f64 {
    if !x.is_finite() || x.fract() == 0.0 {
        return x;
    }
    if fast_exit(x) {
        return x;
    }
    normalise_15_slow(x)
}

/// True when `normalise_15(x) == x` is known from the shortest round-trip decimal alone.
fn fast_exit(x: f64) -> bool {
    // When the shortest round-trip decimal has at most 15 significant digits it lies
    // on the 15-digit grid, whose half-spacing (>= 5e-16 relative) exceeds half an ulp (<= 1.1e-16),
    // so rounding the exact value to 15 digits yields that decimal and `Number(..)` gives `x` back.
    {
        let mut b = ryu::Buffer::new();
        let s = b.format_finite(x.abs());
        let mant = s.split(['e', 'E']).next().unwrap_or(s);
        let digits = mant.bytes().filter(|c| c.is_ascii_digit()).count();
        let lead = mant.bytes().take_while(|c| *c == b'0' || *c == b'.').filter(|c| *c == b'0').count();
        let trail = if mant.contains('.') { 0 } else { mant.bytes().rev().take_while(|c| *c == b'0').count() };
        digits.saturating_sub(lead + trail) <= 15
    }
}

fn normalise_15_slow(x: f64) -> f64 {
    if !x.is_finite() || x.fract() == 0.0 {
        return x;
    }
    let a = x.abs();
    // 41 significant digits of the exact value: "d.dddd...e-5".
    let s = format!("{:.40e}", a);
    let (mant, exp) = match s.split_once('e') {
        Some(p) => p,
        None => return x,
    };
    let mut exp: i32 = exp.parse().unwrap_or(0);
    let all: Vec<u8> = mant.bytes().filter(|c| *c != b'.').map(|c| c - b'0').collect();
    if all.len() < 16 {
        return x;
    }
    let mut d: Vec<u8> = all[..15].to_vec();
    if all[15] >= 5 {
        let mut i = 14usize;
        loop {
            if d[i] == 9 {
                d[i] = 0;
                if i == 0 {
                    d.insert(0, 1);
                    d.truncate(15);
                    exp += 1;
                    break;
                }
                i -= 1;
            } else {
                d[i] += 1;
                break;
            }
        }
    }
    let mut t = String::with_capacity(24);
    t.push((b'0' + d[0]) as char);
    t.push('.');
    for &x in &d[1..] {
        t.push((b'0' + x) as char);
    }
    let _ = write!(t, "e{}", exp);
    let r: f64 = t.parse().unwrap_or(a);
    if x < 0.0 {
        -r
    } else {
        r
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn normalise_15_fast_exit_matches_slow() {
        let mut s = 0x9E3779B97F4A7C15u64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for i in 0..400_000u64 {
            let r = next();
            let x = match i % 4 {
                0 => f64::from_bits(r),
                1 => (r % 10_000_000) as f64 / 100.0,
                2 => (r % 1_000_000_000_000) as f64 / 1e9 * if r & 1 == 0 { 1.0 } else { -1.0 },
                _ => (r >> 11) as f64 / (1u64 << 53) as f64 * 10f64.powi((r % 40) as i32 - 20),
            };
            if !x.is_finite() {
                continue;
            }
            assert_eq!(super::normalise_15(x).to_bits(), super::normalise_15_slow(x).to_bits(), "{x:e}");
        }
    }
    /// The previous implementation (std `{:e}` digits), kept as the oracle for the ryu path.
    fn reference(x: f64) -> String {
        use std::fmt::Write;
        if x == 0.0 {
            return "0".into();
        }
        let mut out = String::new();
        if x < 0.0 {
            out.push('-');
        }
        let a = x.abs();
        if a < 1e15 && a.fract() == 0.0 {
            write!(out, "{}", a as u64).unwrap();
            return out;
        }
        let t = format!("{:e}", a);
        let epos = t.find('e').unwrap();
        let ds: String = t[..epos].chars().filter(|c| *c != '.').collect();
        let exp: i32 = t[epos + 1..].parse().unwrap();
        let n = exp + 1;
        let k = ds.len() as i32;
        if k <= n && n <= 21 {
            out.push_str(&ds);
            for _ in 0..(n - k) {
                out.push('0');
            }
        } else if 0 < n && n <= 21 {
            out.push_str(&ds[..n as usize]);
            out.push('.');
            out.push_str(&ds[n as usize..]);
        } else if -6 < n && n <= 0 {
            out.push_str("0.");
            for _ in 0..(-n) {
                out.push('0');
            }
            out.push_str(&ds);
        } else {
            let e = n - 1;
            out.push_str(&ds[..1]);
            if k > 1 {
                out.push('.');
                out.push_str(&ds[1..]);
            }
            write!(out, "e{}{}", if e < 0 { '-' } else { '+' }, e.abs()).unwrap();
        }
        out
    }

    #[test]
    fn ryu_path_matches_reference() {
        let mut x = 0x9E3779B97F4A7C15u64;
        let mut vals: Vec<f64> = vec![
            0.1,
            0.5,
            1e21,
            1e-7,
            1.5e-7,
            123456789012345680000.0,
            1e300,
            5e-324,
            f64::MAX,
            f64::MIN_POSITIVE,
            0.000001,
            0.0000001,
            1e15,
            1e16,
            123456.789,
            4.35,
            0.3,
            100.5,
            1e20,
            1.2345e25,
            2.5e-10,
        ];
        for _ in 0..200000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let bits = f64::from_bits(x);
            if bits.is_finite() {
                vals.push(bits);
            }
            vals.push(((x >> 11) as f64) / ((1u64 << 53) as f64) * 10f64.powi((x % 40) as i32 - 20));
        }
        for v in vals {
            for s in [v, -v] {
                let (a, b) = (js_number_to_string(s), reference(s));
                // identical, except exact ties between two shortest candidates (JS picks the even digit, like ryu; std does not)
                if a != b {
                    assert_eq!(a.len(), b.len(), "{s:e}: {a} vs {b}");
                    assert_eq!(a.parse::<f64>().unwrap(), s, "{a}");
                    assert_eq!(b.parse::<f64>().unwrap(), s, "{b}");
                }
            }
        }
    }

    use super::*;

    #[test]
    fn js_to_string() {
        let cases: &[(f64, &str)] = &[
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (-1.0, "-1"),
            (123.456, "123.456"),
            (0.1, "0.1"),
            (0.30000000000000004, "0.30000000000000004"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (123456789012345680000.0, "123456789012345680000"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (1e-7, "1e-7"),
            (-1.5e300, "-1.5e+300"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (4.35, "4.35"),
            (100.5, "100.5"),
            (1e15, "1000000000000000"),
            (123456789.123, "123456789.123"),
        ];
        for (x, s) in cases {
            assert_eq!(js_number_to_string(*x), *s, "{x:?}");
        }
    }

    #[test]
    fn precision_15() {
        assert_eq!(js_number_to_string(normalise_15(0.1 + 0.2)), "0.3");
        assert_eq!(js_number_to_string(normalise_15(1.0 / 3.0)), "0.333333333333333");
        assert_eq!(js_number_to_string(normalise_15(2.0 / 3.0)), "0.666666666666667");
        assert_eq!(js_number_to_string(normalise_15(-2.0 / 3.0)), "-0.666666666666667");
        assert_eq!(normalise_15(5.0), 5.0);
        assert_eq!(js_number_to_string(normalise_15(1234567890123.125)), "1234567890123.13");
        assert_eq!(js_number_to_string(normalise_15(0.99999999999999999)), "1");
        assert_eq!(js_number_to_string(normalise_15(9.9999999999999995)), "10");
        assert_eq!(js_number_to_string(normalise_15(1e-7 / 3.0)), "3.33333333333333e-8");
    }
}
