//! `$base64encode/decode` and the URI functions.
//!
//! base64 follows jsonata on Node: `Buffer.from(str, 'binary')` (each UTF-16 code unit
//! contributes its low byte) and `Buffer.from(s, 'base64').toString('binary')` (every decoded
//! byte becomes the code point of the same value). Decoding is lenient like Node: characters
//! outside the alphabet are skipped, `-`/`_` are accepted, `=` ends the data.
//! URI functions follow ECMAScript `encodeURI`/`decodeURI` and the `Component` variants;
//! malformed input yields `D3140`.

use crate::error::Result;
use crate::runtime::ctx::Ctx;
use crate::runtime::value::Value;

use super::{mkerr, str_box_arg};

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(s: &str) -> String {
    let bytes: Vec<u8> = if s.is_ascii() { s.as_bytes().to_vec() } else { s.encode_utf16().map(|u| u as u8).collect() };
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for ch in bytes.chunks(3) {
        let n = (ch[0] as u32) << 16 | (*ch.get(1).unwrap_or(&0) as u32) << 8 | *ch.get(2).unwrap_or(&0) as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if ch.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if ch.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn base64_decode(s: &str) -> String {
    let mut out = String::new();
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for c in s.chars() {
        let v = match c {
            'A'..='Z' => c as u32 - 'A' as u32,
            'a'..='z' => c as u32 - 'a' as u32 + 26,
            '0'..='9' => c as u32 - '0' as u32 + 52,
            '+' | '-' => 62,
            '/' | '_' => 63,
            '=' => break,
            _ => continue,
        };
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8 as char);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

macro_rules! simple {
    ($name:ident, $js:expr, $f:expr) => {
        pub fn $name<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
            match str_box_arg(args, 0, $js)? {
                None => Ok(Value::Undefined),
                Some(s) => {
                    let f: fn(&str) -> Option<String> = $f;
                    match f(s.as_str()) {
                        Some(r) => Ok(ctx.arena.str(&r)),
                        None => Err(mkerr(
                            "D3140",
                            format!("Malformed URL passed to ${}(): {}", $js, s.as_str()),
                            Some($js),
                            Some(s.as_str().to_string()),
                        )),
                    }
                }
            }
        }
    };
}

simple!(fn_base64encode, "base64encode", |s| Some(base64_encode(s)));
simple!(fn_base64decode, "base64decode", |s| Some(base64_decode(s)));
simple!(fn_encode_url_component, "encodeUrlComponent", |s| Some(encode(s, false)));
simple!(fn_encode_url, "encodeUrl", |s| Some(encode(s, true)));
simple!(fn_decode_url_component, "decodeUrlComponent", |s| decode(s, false));
simple!(fn_decode_url, "decodeUrl", |s| decode(s, true));

const RESERVED: &[u8] = b";/?:@&=+$,#";

fn is_unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')')
}

pub fn encode(s: &str, uri: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if is_unreserved(b) || (uri && RESERVED.contains(&b)) {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(char::from_digit((b >> 4) as u32, 16).unwrap().to_ascii_uppercase());
            out.push(char::from_digit((b & 15) as u32, 16).unwrap().to_ascii_uppercase());
        }
    }
    out
}

fn hex_at(b: &[u8], i: usize) -> Option<u8> {
    if b.get(i) != Some(&b'%') {
        return None;
    }
    let h = (*b.get(i + 1)? as char).to_digit(16)?;
    let l = (*b.get(i + 2)? as char).to_digit(16)?;
    Some((h * 16 + l) as u8)
}

/// `None` on a malformed sequence (URIError).
pub fn decode(s: &str, uri: bool) -> Option<String> {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'%' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let first = hex_at(b, i)?;
        if first < 0x80 {
            if uri && RESERVED.contains(&first) {
                out.extend_from_slice(&b[i..i + 3]);
            } else {
                out.push(first);
            }
            i += 3;
            continue;
        }
        let n = if first & 0xE0 == 0xC0 {
            2
        } else if first & 0xF0 == 0xE0 {
            3
        } else if first & 0xF8 == 0xF0 {
            4
        } else {
            return None;
        };
        let mut seq = [first, 0, 0, 0];
        for k in 1..n {
            let c = hex_at(b, i + 3 * k)?;
            if c & 0xC0 != 0x80 {
                return None;
            }
            seq[k] = c;
        }
        std::str::from_utf8(&seq[..n]).ok()?;
        out.extend_from_slice(&seq[..n]);
        i += 3 * n;
    }
    String::from_utf8(out).ok()
}
