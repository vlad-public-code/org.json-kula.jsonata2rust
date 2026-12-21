//! Function signature parsing and argument validation: a port of jsonata's `signature.js`.
//!
//! A signature such as `<s-nn?:s>` becomes a regular expression over one-letter *type symbols* of
//! the supplied arguments (`s` string, `n` number, `b` boolean, `l` null, `a` array, `o` object,
//! `f` function, `m` missing). Validation matches the supplied symbols and fixes the arguments up
//! (context substitution for `-`, singleton wrapping for array parameters).

use regex::Regex;

use crate::error::{Arg, JsonataError, Result};
use crate::runtime::ctx::Ctx;
use crate::runtime::value::Value;

#[derive(Debug)]
struct Param {
    /// regex source of this parameter (without the surrounding group)
    regex: String,
    /// `a`, `s`, ... or `(choice)`
    ty: String,
    subtype: Option<String>,
    context: bool,
    ctx_regex: Option<Regex>,
    /// symbols accepted (bit per `sym_bit`), the quantifier, and whether it is lazy (`-` then `?`)
    mask: u16,
    min: u8,
    max: u8,
    lazy: bool,
}

#[inline]
fn sym_bit(c: char) -> u16 {
    match c {
        'a' => 1,
        's' => 2,
        'n' => 4,
        'b' => 8,
        'l' => 16,
        'f' => 32,
        'o' => 64,
        'm' => 128,
        _ => 0,
    }
}

fn param(regex: &str, ty: &str) -> Param {
    // the regex is `[classchars]` or `f`; derive the symbol mask from it
    let mask = regex.chars().filter(|c| !matches!(c, '[' | ']')).fold(0u16, |m, c| m | sym_bit(c));
    Param {
        regex: regex.to_string(),
        ty: ty.to_string(),
        subtype: None,
        context: false,
        ctx_regex: None,
        mask,
        min: 1,
        max: 1,
        lazy: false,
    }
}

/// A parsed signature.
#[derive(Debug)]
pub struct Signature {
    pub definition: String,
    params: Vec<Param>,
    regex: Regex,
    /// the hand-written matcher is equivalent to `regex` for this signature
    fast: bool,
    /// every parameter takes at most one argument and none is lazy: when exactly one argument
    /// is supplied per parameter, that assignment is the one the matcher would pick
    simple: bool,
}

/// Maximum number of supplied arguments / output slots handled without the heap.
const SMALL: usize = 8;

/// Validated arguments: a stack buffer, spilling to a `Vec` for unusually long argument lists.
pub struct SmallArgs<'a> {
    buf: [Value<'a>; SMALL],
    len: usize,
    spill: Vec<Value<'a>>,
}

impl<'a> SmallArgs<'a> {
    #[inline]
    fn new() -> Self {
        SmallArgs { buf: [Value::Undefined; SMALL], len: 0, spill: Vec::new() }
    }
    #[inline]
    fn push(&mut self, v: Value<'a>) {
        if self.len < SMALL && self.spill.is_empty() {
            self.buf[self.len] = v;
            self.len += 1;
        } else {
            if self.spill.is_empty() {
                self.spill.extend_from_slice(&self.buf[..self.len]);
            }
            self.spill.push(v);
        }
    }
    #[inline]
    pub fn as_slice(&self) -> &[Value<'a>] {
        if self.spill.is_empty() {
            &self.buf[..self.len]
        } else {
            &self.spill
        }
    }
}

impl<'a> std::ops::Deref for SmallArgs<'a> {
    type Target = [Value<'a>];
    #[inline]
    fn deref(&self) -> &[Value<'a>] {
        self.as_slice()
    }
}

/// Backtracking matcher equivalent to the anchored regex over parameter classes: greedy
/// quantifiers (lazy for `-` followed by `?`), first successful assignment wins.
fn match_params(params: &[Param], sup: &[u8], pi: usize, si: usize, counts: &mut [u8; 16]) -> bool {
    if pi == params.len() {
        return si == sup.len();
    }
    let p = &params[pi];
    // longest run of acceptable symbols from si, capped at max
    let mut avail = 0usize;
    while si + avail < sup.len() && avail < p.max as usize && p.mask & sym_bit(sup[si + avail] as char) != 0 {
        avail += 1;
    }
    if avail < p.min as usize {
        return false;
    }
    if p.lazy {
        for k in p.min as usize..=avail {
            counts[pi] = k as u8;
            if match_params(params, sup, pi + 1, si + k, counts) {
                return true;
            }
        }
    } else {
        for k in (p.min as usize..=avail).rev() {
            counts[pi] = k as u8;
            if match_params(params, sup, pi + 1, si + k, counts) {
                return true;
            }
        }
    }
    false
}

fn find_closing(s: &[char], start: usize, open: char, close: char) -> usize {
    let mut depth = 1;
    let mut pos = start;
    while pos < s.len() {
        pos += 1;
        match s.get(pos) {
            Some(&c) if c == close => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Some(&c) if c == open => depth += 1,
            _ => {}
        }
    }
    pos
}

/// Type symbol of a value (`m` = missing).
#[inline]
pub fn symbol(v: Value<'_>) -> char {
    match v {
        Value::Function(_) | Value::Regex(_) => 'f',
        Value::String(_) => 's',
        Value::Number(_) => 'n',
        Value::Bool(_) => 'b',
        Value::Null => 'l',
        Value::Undefined => 'm',
        _ if v.is_array() => 'a',
        _ => 'o',
    }
}

fn array_mapping(sub: &str) -> Option<&'static str> {
    Some(match sub {
        "a" => "arrays",
        "b" => "booleans",
        "f" => "functions",
        "n" => "numbers",
        "o" => "objects",
        "s" => "strings",
        _ => return None,
    })
}

impl Signature {
    /// Parse a signature including its angle brackets. Errors are `S0401`/`S0402`.
    pub fn parse(sig: &str) -> std::result::Result<Signature, Box<JsonataError>> {
        let chars: Vec<char> = sig.chars().collect();
        let mut pos = 1usize;
        let mut params: Vec<Param> = Vec::new();
        while pos < chars.len() {
            let symbol = chars[pos];
            if symbol == ':' {
                break;
            }
            match symbol {
                's' | 'n' | 'b' | 'l' | 'o' => params.push(param(&format!("[{symbol}m]"), &symbol.to_string())),
                'a' => params.push(param("[asnblfom]", "a")),
                'f' => params.push(param("f", "f")),
                'j' => params.push(param("[asnblom]", "j")),
                'x' => params.push(param("[asnblfom]", "x")),
                '-' => {
                    if let Some(p) = params.last_mut() {
                        p.context = true;
                        p.ctx_regex = Regex::new(&p.regex).ok();
                        p.regex.push('?');
                        p.min = 0;
                        p.max = 1;
                    }
                }
                '?' | '+' => {
                    if let Some(p) = params.last_mut() {
                        // `x?` after `x-` makes the regex `x??` (lazy); `+` after `?` is not produced
                        // by any signature and is treated as the regex engine would (`?+` invalid).
                        let after_q = p.regex.ends_with('?');
                        p.regex.push(symbol);
                        if symbol == '?' {
                            if after_q {
                                p.lazy = true;
                            }
                            p.min = 0;
                            p.max = 1;
                        } else {
                            p.max = u8::MAX;
                        }
                    }
                }
                '(' => {
                    let end = find_closing(&chars, pos, '(', ')');
                    let choice: String = chars[pos + 1..end.min(chars.len())].iter().collect();
                    if choice.contains('<') {
                        return Err(JsonataError::with_args("S0402", pos, &[("value", Arg::Str(choice))]).boxed());
                    }
                    params.push(param(&format!("[{choice}m]"), &format!("({choice})")));
                    pos = end;
                }
                '<' => {
                    let ok = matches!(params.last(), Some(p) if p.ty == "a" || p.ty == "f");
                    if ok {
                        let end = find_closing(&chars, pos, '<', '>');
                        let sub: String = chars[pos + 1..end.min(chars.len())].iter().collect();
                        params.last_mut().unwrap().subtype = Some(sub);
                        pos = end;
                    } else {
                        let ty = params.last().map(|p| p.ty.clone()).unwrap_or_default();
                        return Err(JsonataError::with_args("S0401", pos, &[("value", Arg::Str(ty))]).boxed());
                    }
                }
                _ => {}
            }
            pos += 1;
        }
        let mut re = String::from("^");
        for p in &params {
            re.push('(');
            re.push_str(&p.regex);
            re.push(')');
        }
        re.push('$');
        let regex = regex::RegexBuilder::new(&re)
            .size_limit(1 << 20)
            .dfa_size_limit(256 << 10)
            .build()
            .map_err(|e| JsonataError::custom("S0401", 0, &format!("invalid signature {sig}: {e}")).boxed())?;
        let fast = params.len() <= 16
            && sig.is_ascii()
            && params.iter().all(|p| {
                !(p.regex.ends_with("+?")
                    || p.regex.ends_with("?+")
                    || p.regex.ends_with("++")
                    || p.regex.ends_with("???"))
            });
        let simple = fast && params.len() <= SMALL && params.iter().all(|p| !p.lazy && p.max == 1 && p.min <= 1);
        Ok(Signature { definition: sig.to_string(), params, regex, fast, simple })
    }

    pub fn param_count(&self) -> usize {
        self.params.len()
    }

    fn fail(&self, sig: &str, token: &str) -> Box<JsonataError> {
        let mut pattern = String::from("^");
        let mut good = 0usize;
        for p in &self.params {
            pattern.push_str(&p.regex);
            let found = Regex::new(&pattern).ok().and_then(|r| r.find(sig).map(|m| m.end()));
            match found {
                None => break,
                Some(end) => good = end,
            }
        }
        JsonataError::with_args(
            "T0410",
            0,
            &[("token", Arg::Str(token.to_string())), ("index", Arg::Num((good + 1) as f64))],
        )
        .boxed()
    }

    /// Validate and fix up `args` (see module docs). `context` is the call-site context item used
    /// for `-` parameters; `token` names the function in error messages.
    pub fn validate<'a>(
        &self,
        ctx: &Ctx<'a>,
        args: &[Value<'a>],
        context: Value<'a>,
        token: &str,
    ) -> Result<Vec<Value<'a>>> {
        let mut supplied = String::with_capacity(args.len());
        for a in args {
            supplied.push(symbol(*a));
        }
        let caps = match self.regex.captures(&supplied) {
            Some(c) => c,
            None => return Err(self.fail(&supplied, token)),
        };
        let mut ms: Vec<&str> = Vec::with_capacity(self.params.len());
        for idx in 0..self.params.len() {
            ms.push(caps.get(idx + 1).map(|m| m.as_str()).unwrap_or(""));
        }
        let mut out = SmallArgs::new();
        self.fixup(ctx, args, context, token, &ms, &mut out)?;
        Ok(out.as_slice().to_vec())
    }

    /// Same result as [`validate`](Self::validate), without the regex engine and without heap
    /// allocation for short argument lists.
    pub fn validate_fast<'a>(
        &self,
        ctx: &Ctx<'a>,
        args: &[Value<'a>],
        context: Value<'a>,
        token: &str,
    ) -> Result<SmallArgs<'a>> {
        if self.simple && args.len() == self.params.len() {
            if let Some(out) = self.try_simple(ctx, args) {
                return Ok(out);
            }
        }
        if !self.fast || args.len() > 16 {
            let v = self.validate(ctx, args, context, token)?;
            let mut out = SmallArgs::new();
            for x in v {
                out.push(x);
            }
            return Ok(out);
        }
        let mut sup = [0u8; 16];
        for (i, a) in args.iter().enumerate() {
            sup[i] = symbol(*a) as u8;
        }
        let sup = &sup[..args.len()];
        let mut counts = [0u8; 16];
        if !match_params(&self.params, sup, 0, 0, &mut counts) {
            return Err(self.fail(std::str::from_utf8(sup).unwrap_or(""), token));
        }
        let mut ms: [&str; 16] = [""; 16];
        let mut at = 0usize;
        for i in 0..self.params.len() {
            let c = counts[i] as usize;
            // symbols are ASCII
            ms[i] = std::str::from_utf8(&sup[at..at + c]).unwrap_or("");
            at += c;
        }
        let mut out = SmallArgs::new();
        self.fixup(ctx, args, context, token, &ms[..self.params.len()], &mut out)?;
        Ok(out)
    }

    /// True when validation would hand the very same arguments back: one argument per
    /// parameter, each of an accepted type, and nothing to wrap or to substitute from the
    /// context. The caller may then pass `args` straight on, without building a fixed-up copy.
    #[inline]
    pub fn accepts_as_is<'a>(&self, ctx: &Ctx<'a>, args: &[Value<'a>]) -> bool {
        self.simple && args.len() == self.params.len() && self.prefix_ok(ctx, args)
    }

    /// Fewer arguments than parameters, the missing trailing parameters optional and not taken from
    /// the context, and the given ones as in [`accepts_as_is`](Self::accepts_as_is): validation would
    /// return the arguments followed by `Undefined` for each missing parameter. Returns the padded
    /// length (at most 8); the caller pads on the stack.
    #[inline]
    pub fn accepts_padded<'a>(&self, ctx: &Ctx<'a>, args: &[Value<'a>]) -> Option<usize> {
        let n = self.params.len();
        if !self.simple || args.len() >= n || !self.prefix_ok(ctx, args) {
            return None;
        }
        self.params[args.len()..].iter().all(|p| p.min == 0 && !p.context).then_some(n)
    }

    /// Every given argument (one per leading parameter) has an accepted type and needs no fix-up.
    #[inline]
    fn prefix_ok<'a>(&self, ctx: &Ctx<'a>, args: &[Value<'a>]) -> bool {
        for (p, &arg) in self.params.iter().zip(args) {
            let sym = symbol(arg);
            if p.mask & sym_bit(sym) == 0 {
                return false;
            }
            if p.ty != "a" || sym == 'm' {
                continue;
            }
            if sym != 'a' {
                return false; // a singleton is wrapped into an array
            }
            if let Some(sub) = &p.subtype {
                if arg.array_len() > 0 {
                    let item_type = symbol(arg.array_get(0, ctx.arena));
                    if Some(item_type) != sub.chars().next()
                        || !arg.array_iter(ctx.arena).all(|v| symbol(v) == item_type)
                    {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// One argument per parameter, each of an accepted type: the result is the arguments
    /// themselves, with a singleton wrapped for an array parameter. `None` for anything else
    /// (type errors, item-type mismatches), which the general path reports.
    #[inline]
    fn try_simple<'a>(&self, ctx: &Ctx<'a>, args: &[Value<'a>]) -> Option<SmallArgs<'a>> {
        let mut out = SmallArgs::new();
        for (p, &arg) in self.params.iter().zip(args) {
            let sym = symbol(arg);
            if p.mask & sym_bit(sym) == 0 {
                return None;
            }
            if p.ty != "a" || sym == 'm' {
                out.push(arg);
                continue;
            }
            match &p.subtype {
                None => out.push(if sym == 'a' { arg } else { ctx.arena.array(&[arg], 0) }),
                Some(sub) => {
                    if sym == 'a' {
                        if arg.array_len() > 0 {
                            let item_type = symbol(arg.array_get(0, ctx.arena));
                            if Some(item_type) != sub.chars().next()
                                || !arg.array_iter(ctx.arena).all(|v| symbol(v) == item_type)
                            {
                                return None;
                            }
                        }
                        out.push(arg);
                    } else {
                        let mut buf = [0u8; 4];
                        if sym.encode_utf8(&mut buf) != sub.as_str() {
                            return None;
                        }
                        out.push(ctx.arena.array(&[arg], 0));
                    }
                }
            }
        }
        Some(out)
    }

    fn fixup<'a>(
        &self,
        ctx: &Ctx<'a>,
        args: &[Value<'a>],
        context: Value<'a>,
        token: &str,
        ms: &[&str],
        out: &mut SmallArgs<'a>,
    ) -> Result<()> {
        let mut arg_index = 0usize;
        for (idx, p) in self.params.iter().enumerate() {
            let m = ms[idx];
            let get = |i: usize| args.get(i).copied().unwrap_or(Value::Undefined);
            if m.is_empty() {
                if p.context && p.ctx_regex.is_some() {
                    let csym = symbol(context);
                    let mut buf = [0u8; 4];
                    if p.ctx_regex.as_ref().unwrap().is_match(csym.encode_utf8(&mut buf)) {
                        out.push(context);
                    } else {
                        return Err(JsonataError::with_args(
                            "T0411",
                            0,
                            &[("token", Arg::Str(token.to_string())), ("index", Arg::Num((arg_index + 1) as f64))],
                        )
                        .boxed());
                    }
                } else {
                    out.push(get(arg_index));
                    arg_index += 1;
                }
            } else {
                for single in m.chars() {
                    let mut arg = get(arg_index);
                    if p.ty == "a" {
                        if single == 'm' {
                            arg = Value::Undefined;
                        } else {
                            let mut ok = true;
                            if let Some(sub) = &p.subtype {
                                if single != 'a' && m != sub {
                                    ok = false;
                                } else if single == 'a' && arg.array_len() > 0 {
                                    let first = arg.array_get(0, ctx.arena);
                                    let item_type = symbol(first);
                                    if Some(item_type) != sub.chars().next() {
                                        ok = false;
                                    } else {
                                        ok = arg.array_iter(ctx.arena).all(|v| symbol(v) == item_type);
                                    }
                                }
                            }
                            if !ok {
                                let ty = array_mapping(p.subtype.as_deref().unwrap_or(""));
                                return Err(JsonataError::with_args(
                                    "T0412",
                                    0,
                                    &[
                                        ("token", Arg::Str(token.to_string())),
                                        ("index", Arg::Num((arg_index + 1) as f64)),
                                        ("type", ty.map(Arg::from).unwrap_or(Arg::Undefined)),
                                    ],
                                )
                                .boxed());
                            }
                            if single != 'a' {
                                arg = ctx.arena.array(&[arg], 0);
                            }
                        }
                    }
                    out.push(arg);
                    arg_index += 1;
                }
            }
        }
        Ok(())
    }
}

/// Signatures of the built-in functions, verbatim from jsonata.js (`staticFrame` registrations).
/// The native function table does not carry signatures, so the compiler looks them up here by
/// name (a native registered through `Engine::register_function` carries its own).
pub static BUILTIN_SIGNATURES: &[(&str, &str)] = &[
    ("sum", "<a<n>:n>"),
    ("count", "<a:n>"),
    ("max", "<a<n>:n>"),
    ("min", "<a<n>:n>"),
    ("average", "<a<n>:n>"),
    ("string", "<x-b?:s>"),
    ("substring", "<s-nn?:s>"),
    ("substringBefore", "<s-s:s>"),
    ("substringAfter", "<s-s:s>"),
    ("lowercase", "<s-:s>"),
    ("uppercase", "<s-:s>"),
    ("length", "<s-:n>"),
    ("trim", "<s-:s>"),
    ("pad", "<s-ns?:s>"),
    ("match", "<s-f<s:o>n?:a<o>>"),
    ("contains", "<s-(sf):b>"),
    ("replace", "<s-(sf)(sf)n?:s>"),
    ("split", "<s-(sf)n?:a<s>>"),
    ("join", "<a<s>s?:s>"),
    ("formatNumber", "<n-so?:s>"),
    ("formatBase", "<n-n?:s>"),
    ("formatInteger", "<n-s:s>"),
    ("parseInteger", "<s-s:n>"),
    ("number", "<(nsb)-:n>"),
    ("floor", "<n-:n>"),
    ("ceil", "<n-:n>"),
    ("round", "<n-n?:n>"),
    ("abs", "<n-:n>"),
    ("sqrt", "<n-:n>"),
    ("power", "<n-n:n>"),
    ("random", "<:n>"),
    ("boolean", "<x-:b>"),
    ("not", "<x-:b>"),
    ("map", "<af>"),
    ("zip", "<a+>"),
    ("filter", "<af>"),
    ("single", "<af?>"),
    ("reduce", "<afj?:j>"),
    ("sift", "<o-f?:o>"),
    ("keys", "<x-:a<s>>"),
    ("lookup", "<x-s:x>"),
    ("append", "<xx:a>"),
    ("exists", "<x:b>"),
    ("spread", "<x-:a<o>>"),
    ("merge", "<a<o>:o>"),
    ("reverse", "<a:a>"),
    ("each", "<o-f:a>"),
    ("error", "<s?:x>"),
    ("assert", "<bs?:x>"),
    ("type", "<x:s>"),
    ("sort", "<af?:a>"),
    ("shuffle", "<a:a>"),
    ("distinct", "<x:x>"),
    ("base64encode", "<s-:s>"),
    ("base64decode", "<s-:s>"),
    ("encodeUrlComponent", "<s-:s>"),
    ("encodeUrl", "<s-:s>"),
    ("decodeUrlComponent", "<s-:s>"),
    ("decodeUrl", "<s-:s>"),
    ("eval", "<sx?:x>"),
    ("toMillis", "<s-s?:n>"),
    ("fromMillis", "<n-s?s?:s>"),
    ("clone", "<(oa)-:o>"),
    ("now", "<s?s?:s>"),
    ("millis", "<:n>"),
];

/// Signature text of a built-in by name.
pub fn builtin_signature(name: &str) -> Option<&'static str> {
    BUILTIN_SIGNATURES.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hand-written matcher agrees with the regex for every symbol string up to length 5.
    #[test]
    fn matcher_equals_regex() {
        let alphabet = ['a', 's', 'n', 'b', 'l', 'f', 'o', 'm'];
        let mut sigs: Vec<&str> = BUILTIN_SIGNATURES.iter().map(|(_, s)| *s).collect();
        sigs.extend(["<s-?:s>", "<a+:a>", "<x+s?>", "<(sn)+s>", "<s?n?s?>", "<n-n-:n>"]);
        for sg in sigs {
            let Ok(sig) = Signature::parse(sg) else { continue };
            assert!(sig.fast, "{sg}");
            let mut stack: Vec<Vec<char>> = vec![vec![]];
            while let Some(cur) = stack.pop() {
                let text: String = cur.iter().collect();
                let sup: Vec<u8> = text.bytes().collect();
                let mut counts = [0u8; 16];
                let ours = match_params(&sig.params, &sup, 0, 0, &mut counts);
                let theirs = sig.regex.captures(&text);
                assert_eq!(ours, theirs.is_some(), "{sg} {text}");
                if let Some(c) = theirs {
                    for (i, _) in sig.params.iter().enumerate() {
                        let m = c.get(i + 1).map(|m| m.as_str().len()).unwrap_or(0);
                        assert_eq!(counts[i] as usize, m, "{sg} {text} param {i}");
                    }
                }
                if cur.len() < 5 {
                    for ch in alphabet {
                        let mut n = cur.clone();
                        n.push(ch);
                        stack.push(n);
                    }
                }
            }
        }
    }

    /// `accepts_as_is` / `accepts_padded` never disagree with the real validation: whenever they say
    /// yes, validation returns the arguments unchanged (padded with `Undefined` for the latter), for
    /// every built-in signature and every combination of up to four argument types.
    #[test]
    fn as_is_and_padded_agree_with_validation() {
        use crate::runtime::shape::EngineInner;
        use crate::runtime::Arena;
        let engine = EngineInner::new();
        let arena = Arena::new();
        let ctx = Ctx::new(&arena, &engine);
        let sample = |c: char| match c {
            's' => arena.str("x"),
            'n' => Value::Number(1.0),
            'b' => Value::Bool(true),
            'l' => Value::Null,
            'a' => arena.array(&[Value::Number(1.0), Value::Number(2.0)], 0),
            'o' => arena.object_from_pairs(&engine, &[]),
            _ => Value::Undefined,
        };
        let alphabet = ['a', 's', 'n', 'b', 'l', 'o', 'm'];
        let mut sigs: Vec<&str> = BUILTIN_SIGNATURES.iter().map(|(_, s)| *s).collect();
        sigs.extend(["<s-?:s>", "<x+s?>", "<s?n?s?>", "<n-n-:n>", "<a<s>n?:a>", "<(sn)b?:s>"]);
        let (mut as_is, mut padded) = (0usize, 0usize);
        for sg in sigs {
            let Ok(sig) = Signature::parse(sg) else { continue };
            let mut stack: Vec<Vec<char>> = vec![vec![]];
            while let Some(cur) = stack.pop() {
                let args: Vec<Value> = cur.iter().map(|&c| sample(c)).collect();
                let expect = sig.validate(&ctx, &args, Value::Null, "t");
                if sig.accepts_as_is(&ctx, &args) {
                    as_is += 1;
                    let out = expect
                        .as_ref()
                        .unwrap_or_else(|e| panic!("{sg} {cur:?}: accepted but validation fails: {e:?}"));
                    assert_eq!(out.len(), args.len(), "{sg} {cur:?}");
                    for (o, a) in out.iter().zip(&args) {
                        assert!(o.deep_equal(*a) && (o.is_undefined() == a.is_undefined()), "{sg} {cur:?}");
                    }
                }
                if let Some(n) = sig.accepts_padded(&ctx, &args) {
                    padded += 1;
                    let out =
                        expect.as_ref().unwrap_or_else(|e| panic!("{sg} {cur:?}: padded but validation fails: {e:?}"));
                    assert_eq!(out.len(), n, "{sg} {cur:?}");
                    for (i, o) in out.iter().enumerate() {
                        if i < args.len() {
                            assert!(
                                o.deep_equal(args[i]) && (o.is_undefined() == args[i].is_undefined()),
                                "{sg} {cur:?}"
                            );
                        } else {
                            assert!(o.is_undefined(), "{sg} {cur:?} pad {i}");
                        }
                    }
                }
                if cur.len() < 4 {
                    for ch in alphabet {
                        let mut n = cur.clone();
                        n.push(ch);
                        stack.push(n);
                    }
                }
            }
        }
        assert!(as_is > 100 && padded > 30, "{as_is} {padded}");
    }
}
