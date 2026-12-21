//! Direct tests of the string / regex / codec built-ins (jsonata docs examples and the relevant
//! cases of the official test suite, evaluated by calling the functions directly).

use super::*;
use crate::api::{Engine, Scratch};
use crate::runtime::value::{FuncData, RegexData};
use crate::runtime::{Arena, Ctx};

fn rx(src: &str, flags: &str) -> Value<'static> {
    Value::Regex(Box::leak(Box::new(compile_regex(src, flags).unwrap_or_else(|e| panic!("{src}: {e}")))))
}

fn st<'a>(a: &'a Arena, s: &str) -> Value<'a> {
    a.str(s)
}

/// Render a result: JSON, "undefined", or "ERR <code>".
fn show(r: Result<Value<'_>>) -> String {
    match r {
        Ok(Value::Undefined) => "undefined".into(),
        Ok(v) => match v.collapse_sequence() {
            Value::Undefined => "undefined".into(),
            v => v.to_json_string().unwrap(),
        },
        Err(e) => format!("ERR {}", e.code),
    }
}

macro_rules! t {
    // t!(FN, [args...] => "expected")
    ($f:expr, [$($a:expr),*] => $exp:expr) => {{
        let e = Engine::new();
        let sc = Scratch::new();
        let ar = sc.arena();
        #[allow(unused_mut)]
        let mut ctx = Ctx::new(ar, e.inner());
        let args = [$($a(ar)),*];
        let got = show(($f.call)(&mut ctx, &args));
        assert_eq!(got, $exp, "args {:?}", args);
    }};
}

fn s(x: &'static str) -> impl for<'a> Fn(&'a Arena) -> Value<'a> {
    move |a| a.str(x)
}
fn n(x: f64) -> impl for<'a> Fn(&'a Arena) -> Value<'a> {
    move |_| Value::Number(x)
}
fn b(x: bool) -> impl for<'a> Fn(&'a Arena) -> Value<'a> {
    move |_| Value::Bool(x)
}
fn re(src: &'static str, flags: &'static str) -> impl for<'a> Fn(&'a Arena) -> Value<'a> {
    move |_| rx(src, flags)
}
fn u() -> impl for<'a> Fn(&'a Arena) -> Value<'a> {
    |_| Value::Undefined
}
fn nat(f: &'static NativeFn) -> impl for<'a> Fn(&'a Arena) -> Value<'a> {
    move |a| Value::Function(a.bump().alloc(FuncData::Native(f)))
}
fn nums(v: &'static [f64]) -> impl for<'a> Fn(&'a Arena) -> Value<'a> {
    move |a| {
        let items: Vec<Value> = v.iter().map(|x| Value::Number(*x)).collect();
        a.array(&items, 0)
    }
}
fn mixed() -> impl for<'a> Fn(&'a Arena) -> Value<'a> {
    |a| a.array(&[Value::Number(1.0), a.str("x"), Value::Number(2.5)], 0)
}
fn strs(v: &'static [&'static str]) -> impl for<'a> Fn(&'a Arena) -> Value<'a> {
    move |a| {
        let items: Vec<Value> = v.iter().map(|x| a.str(x)).collect();
        a.array(&items, 0)
    }
}

#[test]
fn string_fn() {
    t!(STRING, [s("abc")] => "\"abc\"");
    t!(STRING, [n(5.0)] => "\"5\"");
    t!(STRING, [n(1.0 / 3.0)] => "\"0.333333333333333\"");
    t!(STRING, [n(0.1 + 0.2)] => "\"0.3\"");
    t!(STRING, [n(f64::INFINITY)] => "ERR D3001");
    t!(STRING, [n(f64::NAN)] => "ERR D3001");
    t!(STRING, [u()] => "undefined");
    t!(STRING, [b(true)] => "\"true\"");
    t!(STRING, [|_| Value::Null] => "\"null\"");
    t!(STRING, [re("a", "")] => "\"\"");
    t!(STRING, [mixed()] => "\"[1,\\\"x\\\",2.5]\"");
    t!(STRING, [nums(&[1.0, 2.0]), b(true)] => "\"[\\n  1,\\n  2\\n]\"");
    t!(STRING, [nums(&[0.1 + 0.2])] => "\"[0.3]\"");
}

#[test]
fn length_fn() {
    t!(LENGTH, [s("Hello World")] => "11");
    t!(LENGTH, [s("")] => "0");
    t!(LENGTH, [s("h\u{e9}llo")] => "5");
    t!(LENGTH, [s("\u{1F600}x")] => "2");
    t!(LENGTH, [u()] => "undefined");
    t!(LENGTH, [n(1.0)] => "ERR T0410");
}

#[test]
fn substring_fn() {
    t!(SUBSTRING, [s("Hello World"), n(3.0)] => "\"lo World\"");
    t!(SUBSTRING, [s("Hello World"), n(3.0), n(5.0)] => "\"lo Wo\"");
    t!(SUBSTRING, [s("Hello World"), n(-4.0)] => "\"orld\"");
    t!(SUBSTRING, [s("Hello World"), n(-4.0), n(2.0)] => "\"or\"");
    t!(SUBSTRING, [s("Hello World"), n(-40.0), n(2.0)] => "\"He\"");
    t!(SUBSTRING, [s("Hello World"), n(0.0), n(0.0)] => "\"\"");
    t!(SUBSTRING, [s("Hello World"), n(0.0), n(-1.0)] => "\"\"");
    t!(SUBSTRING, [s("Hello World"), n(20.0)] => "\"\"");
    t!(SUBSTRING, [s("Hello World"), n(0.0), n(100.0)] => "\"Hello World\"");
    t!(SUBSTRING, [s("\u{1F600}a\u{e9}b"), n(1.0), n(2.0)] => "\"a\u{e9}\"");
    t!(SUBSTRING, [s("\u{1F600}a\u{e9}b"), n(-2.0)] => "\"\u{e9}b\"");
    t!(SUBSTRING, [s("abc"), n(1.7), n(1.2)] => "\"b\"");
    t!(SUBSTRING, [u(), n(1.0)] => "undefined");
}

#[test]
fn substring_before_after() {
    t!(SUBSTRING_BEFORE, [s("Hello World"), s(" ")] => "\"Hello\"");
    t!(SUBSTRING_BEFORE, [s("Hello World"), s("x")] => "\"Hello World\"");
    t!(SUBSTRING_BEFORE, [s("Hello World"), s("")] => "\"\"");
    t!(SUBSTRING_AFTER, [s("Hello World"), s(" ")] => "\"World\"");
    t!(SUBSTRING_AFTER, [s("Hello World"), s("x")] => "\"Hello World\"");
    t!(SUBSTRING_AFTER, [s("Hello World"), s("")] => "\"Hello World\"");
    t!(SUBSTRING_AFTER, [u(), s("")] => "undefined");
}

#[test]
fn case_trim_pad() {
    t!(UPPERCASE, [s("Hello World")] => "\"HELLO WORLD\"");
    t!(UPPERCASE, [s("stra\u{df}e")] => "\"STRASSE\"");
    t!(LOWERCASE, [s("Hello World")] => "\"hello world\"");
    t!(LOWERCASE, [u()] => "undefined");
    t!(TRIM, [s("   Hello \n  World   ")] => "\"Hello World\"");
    t!(TRIM, [s("")] => "\"\"");
    t!(TRIM, [s("  ")] => "\"\"");
    t!(PAD, [s("foo"), n(5.0)] => "\"foo  \"");
    t!(PAD, [s("foo"), n(-5.0)] => "\"  foo\"");
    t!(PAD, [s("foo"), n(-5.0), s("#")] => "\"##foo\"");
    t!(PAD, [s("foo"), n(5.0), s("ab")] => "\"fooab\"");
    t!(PAD, [s("foo"), n(10.0), s("ab")] => "\"fooabababa\"");
    t!(PAD, [s("foo"), n(2.0)] => "\"foo\"");
    t!(PAD, [s("foo"), n(5.0), s("")] => "\"foo  \"");
    t!(PAD, [s("\u{e9}"), n(3.0), s("\u{1F600}")] => "\"\u{e9}\u{1F600}\u{1F600}\"");
}

#[test]
fn join_fn() {
    t!(JOIN, [strs(&["a", "b", "c"])] => "\"abc\"");
    t!(JOIN, [strs(&["a", "b", "c"]), s(", ")] => "\"a, b, c\"");
    t!(JOIN, [strs(&[]), s(", ")] => "\"\"");
    t!(JOIN, [s("x")] => "\"x\"");
    t!(JOIN, [u()] => "undefined");
}

#[test]
fn contains_fn() {
    t!(CONTAINS, [s("abracadabra"), s("bra")] => "true");
    t!(CONTAINS, [s("abracadabra"), s("xx")] => "false");
    t!(CONTAINS, [s("abracadabra"), re("a.*a", "")] => "true");
    t!(CONTAINS, [s("abracadabra"), re("z", "")] => "false");
    t!(CONTAINS, [s("Hello"), re("hello", "i")] => "true");
    t!(CONTAINS, [u(), s("a")] => "undefined");
    t!(CONTAINS, [s("a"), u()] => "undefined");
}

#[test]
fn split_fn() {
    t!(SPLIT, [s("so many words"), s(" ")] => "[\"so\",\"many\",\"words\"]");
    t!(SPLIT, [s("so many words"), s(" "), n(2.0)] => "[\"so\",\"many\"]");
    t!(SPLIT, [s("too much, punctuation. hard; to; read"), re(", |\\. |; ", "")] =>
        "[\"too much\",\"punctuation\",\"hard\",\"to\",\"read\"]");
    t!(SPLIT, [s("a1b22c"), re("\\d+", "")] => "[\"a\",\"b\",\"c\"]");
    t!(SPLIT, [s("a1b22c"), re("\\d+", ""), n(1.0)] => "[\"a\"]");
    t!(SPLIT, [s("a1b22c"), re("\\d+", ""), n(0.0)] => "[]");
    t!(SPLIT, [s("abc"), s("")] => "[\"a\",\"b\",\"c\"]");
    t!(SPLIT, [s(""), s("")] => "[]");
    t!(SPLIT, [s(""), s("x")] => "[\"\"]");
    t!(SPLIT, [s("abc"), re("z", "")] => "[\"abc\"]");
    t!(SPLIT, [s("a,b"), s(","), n(-1.0)] => "ERR D3020");
    t!(SPLIT, [s("a,b,"), s(",")] => "[\"a\",\"b\",\"\"]");
    t!(SPLIT, [s("a1"), re("\\d", "")] => "[\"a\",\"\"]");
    t!(SPLIT, [u(), s(",")] => "undefined");
}

#[test]
fn match_fn() {
    t!(MATCH, [s("ababbabbcc"), re("ab", "")] =>
        "[{\"match\":\"ab\",\"index\":0,\"groups\":[]},{\"match\":\"ab\",\"index\":2,\"groups\":[]},{\"match\":\"ab\",\"index\":5,\"groups\":[]}]");
    t!(MATCH, [s("ababbabbcc"), re("a(b+)", ""), n(2.0)] =>
        "[{\"match\":\"ab\",\"index\":0,\"groups\":[\"b\"]},{\"match\":\"abb\",\"index\":2,\"groups\":[\"bb\"]}]");
    t!(MATCH, [s("abc"), re("z", "")] => "undefined");
    t!(MATCH, [s("abc"), re("b", "")] => "{\"match\":\"b\",\"index\":1,\"groups\":[]}");
    t!(MATCH, [s("abc"), re("b", ""), n(0.0)] => "undefined");
    t!(MATCH, [s("abc"), re("b", ""), n(-1.0)] => "ERR D3040");
    t!(MATCH, [s("abc"), re("(x)?b", "")] => "{\"match\":\"b\",\"index\":1,\"groups\":[null]}");
    t!(MATCH, [s("aBc"), re("b", "i")] => "{\"match\":\"B\",\"index\":1,\"groups\":[]}");
    // UTF-16 index
    t!(MATCH, [s("\u{1F600}b"), re("b", "")] => "{\"match\":\"b\",\"index\":2,\"groups\":[]}");
    // zero-length matches
    t!(MATCH, [s("abc"), re("x*", "")] => "ERR D1004");
    t!(MATCH, [s(""), re("x*", "")] => "{\"match\":\"\",\"index\":0,\"groups\":[]}");
    t!(MATCH, [s("abc"), re("a*", "")] => "ERR D1004");
    t!(MATCH, [u(), re("a", "")] => "undefined");
    t!(MATCH, [s("2020-01-02"), re("(?<y>\\d{4})-(\\d\\d)", "")] =>
        "{\"match\":\"2020-01\",\"index\":0,\"groups\":[\"2020\",\"01\"]}");
}

#[test]
fn replace_fn() {
    t!(REPLACE, [s("Hello World"), s("World"), s("Everyone")] => "\"Hello Everyone\"");
    t!(REPLACE, [s("the cat sat on the mat"), s("at"), s("it")] => "\"the cit sit on the mit\"");
    t!(REPLACE, [s("the cat sat on the mat"), s("at"), s("it"), n(2.0)] => "\"the cit sit on the mat\"");
    t!(REPLACE, [s("aaa"), s("a"), s("b"), n(0.0)] => "\"aaa\"");
    t!(REPLACE, [s("a"), s(""), s("b")] => "ERR D3010");
    t!(REPLACE, [s("a"), s("a"), s("b"), n(-1.0)] => "ERR D3011");
    t!(REPLACE, [s("abracadabra"), re("bra", ""), s("*")] => "\"a*cada*\"");
    t!(REPLACE, [s("abracadabra"), re("a.*?a", ""), s("*")] => "\"*c*bra\"");
    t!(REPLACE, [s("abracadabra"), re("a", ""), s("")] => "\"brcdbr\"");
    t!(REPLACE, [s("abracadabra"), re("(a)(b)?", ""), s("[$1|$2]")] => "\"[a|b]r[a|]c[a|]d[a|b]r[a|]\"");
    t!(REPLACE, [s("John Smith"), re("(\\w+)\\s(\\w+)", ""), s("$2, $1")] => "\"Smith, John\"");
    t!(REPLACE, [s("abc"), re("b", ""), s("$0$0")] => "\"abbc\"");
    t!(REPLACE, [s("abc"), re("b", ""), s("$$")] => "\"a$c\"");
    t!(REPLACE, [s("abc"), re("b", ""), s("$1")] => "\"ac\"");
    t!(REPLACE, [s("abc"), re("b", ""), s("x$")] => "\"ax$c\"");
    t!(REPLACE, [s("abc"), re("(b)", ""), s("$x")] => "\"a$xc\"");
    t!(REPLACE, [s("abcdefghijkl"), re("(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)", ""), s("$11-$10-$1-$12")] => "\"k-j-a-a2l\"");
    t!(REPLACE, [s("abc"), re("b", ""), s("x"), n(0.0)] => "\"abc\"");
    t!(REPLACE, [s("abc"), re("z", ""), s("x")] => "\"abc\"");
    t!(REPLACE, [s("a.b"), s("."), s("$0")] => "\"a$0b\"");
    t!(REPLACE, [s("abc"), re("x*", ""), s("-")] => "ERR D1004");
    t!(REPLACE, [u(), s("a"), s("b")] => "undefined");
    t!(REPLACE, [s("a\u{1F600}b"), re("b", ""), s("c")] => "\"a\u{1F600}c\"");
}

// ---- function replacers ----------------------------------------------------------------

fn upper_replacer<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let m = args[0].object_get("match", ctx.arena);
    Ok(ctx.arena.str(&m.as_str().unwrap().to_uppercase()))
}
static UPPER_REPL: NativeFn = NativeFn { name: "up", min_args: 1, max_args: 1, call: upper_replacer };

fn num_replacer<'a>(_ctx: &mut Ctx<'a>, _args: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::Number(1.0))
}
static NUM_REPL: NativeFn = NativeFn { name: "num", min_args: 1, max_args: 1, call: num_replacer };

fn next_chain_replacer<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    // exercises the lambda-backed `next` of matcher objects: replaces by "start-end"
    let o = args[0];
    let a = o.object_get("start", ctx.arena).as_f64().unwrap();
    let b = o.object_get("end", ctx.arena).as_f64().unwrap();
    Ok(ctx.arena.str(&format!("{a}-{b}")))
}
static RANGE_REPL: NativeFn = NativeFn { name: "range", min_args: 1, max_args: 1, call: next_chain_replacer };

#[test]
fn replace_with_function() {
    t!(REPLACE, [s("abcabc"), re("b", ""), nat(&UPPER_REPL)] =>
        "\"aBcaBc\"");
    t!(REPLACE, [s("abcabc"), re("b", ""), nat(&UPPER_REPL), n(1.0)] =>
        "\"aBcabc\"");
    t!(REPLACE, [s("abcabc"), s("b"), nat(&UPPER_REPL)] =>
        "\"aBcaBc\"");
    t!(REPLACE, [s("abc"), re("b", ""), nat(&NUM_REPL)] =>
        "ERR D3012");
    t!(REPLACE, [s("\u{1F600}abc"), re("b", ""), nat(&RANGE_REPL)] =>
        "\"\u{1F600}a3-4c\"");
}

// ---- regex-as-function ---------------------------------------------------------------------

#[test]
fn regex_as_function() {
    let e = Engine::new();
    let sc = Scratch::new();
    let ar = sc.arena();
    let mut ctx = Ctx::new(ar, e.inner());
    let re: &'static RegexData = Box::leak(Box::new(compile_regex("a(b)?", "").unwrap()));
    let subj = st(ar, "xabyab");
    let m = regex_match(&mut ctx, re, subj).unwrap();
    assert_eq!(m.object_get("match", ar).as_str(), Some("ab"));
    assert_eq!(m.object_get("start", ar).as_f64(), Some(1.0));
    assert_eq!(m.object_get("end", ar).as_f64(), Some(3.0));
    assert_eq!(m.object_get("groups", ar).array_len(), 1);
    let next = m.object_get("next", ar);
    assert!(next.is_function());
    let m2 = ctx.call(next, &[]).unwrap();
    assert_eq!(m2.object_get("start", ar).as_f64(), Some(4.0));
    let end = m2.object_get("next", ar);
    assert!(ctx.call(end, &[]).unwrap().is_undefined());
    assert!(regex_match(&mut ctx, re, st(ar, "zzz")).unwrap().is_undefined());
    // custom matcher built from it works in the built-ins
    let f = regex_fn_value(ar, re);
    assert_eq!(
        show((MATCH.call)(&mut ctx, &[subj, f])),
        "[{\"match\":\"ab\",\"index\":1,\"groups\":[\"b\"]},{\"match\":\"ab\",\"index\":4,\"groups\":[\"b\"]}]"
    );
    assert_eq!(show((CONTAINS.call)(&mut ctx, &[subj, f])), "true");
}

fn matcher_native<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let re: &'static RegexData = Box::leak(Box::new(compile_regex("a(b)?", "").unwrap()));
    regex_match(ctx, re, args[0])
}
static MATCHER_NATIVE: NativeFn = NativeFn { name: "m", min_args: 1, max_args: 1, call: matcher_native };
fn regex_fn_value<'a>(ar: &'a Arena, _re: &'a RegexData) -> Value<'a> {
    Value::Function(ar.bump().alloc(FuncData::Native(&MATCHER_NATIVE)))
}

// ---- regex translation -------------------------------------------------------------------

#[test]
fn js_regex_semantics() {
    t!(MATCH, [s("a\u{661}1"), re("\\d", "")] => "{\"match\":\"1\",\"index\":2,\"groups\":[]}");
    t!(MATCH, [s("\u{e9}a"), re("\\w", "")] => "{\"match\":\"a\",\"index\":1,\"groups\":[]}");
    t!(MATCH, [s("a\nb"), re("a.b", "")] => "undefined");
    t!(MATCH, [s("a\nb"), re("a.b", "s")] => "{\"match\":\"a\\nb\",\"index\":0,\"groups\":[]}");
    t!(MATCH, [s("a\u{a0}b"), re("a\\sb", "")] => "{\"match\":\"a\u{a0}b\",\"index\":0,\"groups\":[]}");
    t!(MATCH, [s("x{y"), re("x{y", "")] => "{\"match\":\"x{y\",\"index\":0,\"groups\":[]}");
    t!(MATCH, [s("aaa"), re("a{2}", "")] => "{\"match\":\"aa\",\"index\":0,\"groups\":[]}");
    t!(MATCH, [s("a-b"), re("[\\w-]+", "")] => "{\"match\":\"a-b\",\"index\":0,\"groups\":[]}");
    t!(MATCH, [s("a[b"), re("[[]", "")] => "{\"match\":\"[\",\"index\":1,\"groups\":[]}");
    t!(MATCH, [s("a/b"), re("a\\/b", "")] => "{\"match\":\"a/b\",\"index\":0,\"groups\":[]}");
    t!(MATCH, [s("A"), re("\\u0041", "")] => "{\"match\":\"A\",\"index\":0,\"groups\":[]}");
    t!(MATCH, [s("\u{1F600}"), re("\\uD83D\\uDE00", "")] => "{\"match\":\"\u{1F600}\",\"index\":0,\"groups\":[]}");
    t!(MATCH, [s("foo bar"), re("\\bbar", "")] => "{\"match\":\"bar\",\"index\":4,\"groups\":[]}");
    t!(MATCH, [s("ab\ncd"), re("^c", "m")] => "{\"match\":\"c\",\"index\":3,\"groups\":[]}");
    t!(MATCH, [s("ab\ncd"), re("^c", "")] => "undefined");
    // fancy features: backreferences, look-around, named groups
    t!(MATCH, [s("abab"), re("(ab)\\1", "")] => "{\"match\":\"abab\",\"index\":0,\"groups\":[\"ab\"]}");
    t!(MATCH, [s("foobar"), re("foo(?=bar)", "")] => "{\"match\":\"foo\",\"index\":0,\"groups\":[]}");
    t!(MATCH, [s("foobaz"), re("foo(?!bar)", "")] => "{\"match\":\"foo\",\"index\":0,\"groups\":[]}");
    t!(MATCH, [s("xbar"), re("(?<=x)bar", "")] => "{\"match\":\"bar\",\"index\":1,\"groups\":[]}");
    t!(MATCH, [s("abab"), re("(?<p>ab)\\k<p>", "")] => "{\"match\":\"abab\",\"index\":0,\"groups\":[\"ab\"]}");
    t!(MATCH, [s("a b"), re("a\\b", "")] => "{\"match\":\"a\",\"index\":0,\"groups\":[]}");
    t!(MATCH, [s("ab"), re("(?<=a)\\b", "")] => "undefined");
}

#[test]
fn class_translation_never_forms_unintended_ranges() {
    use super::regex::translate_js_pattern as tr;
    // a `-` next to a class escape is a literal (JS Annex B)
    assert_eq!(tr(r"[\w-.]", "", false), r"[[A-Za-z0-9_]\x{2D}\x{2E}]");
    assert_eq!(tr(r"[x-\d]", "", false), r"[x\x{2D}[0-9]]");
    // single characters still form ranges; specials are spelled as `\x{..}`
    assert_eq!(tr(r"[a-z0-9]", "", false), r"[a-z0-9]");
    assert_eq!(tr(r"[\[-\]]", "", false), r"[\x{5B}-\x{5D}]");
    assert_eq!(tr(r"[!--]", "", false), r"[\x{21}-\x{2D}]");
    assert_eq!(tr(r"[^-a]", "", false), r"[^\x{2D}a]");
    // every class-escape combination compiles, with and without `i`
    for esc in ["\\d", "\\D", "\\w", "\\W", "\\s", "\\S"] {
        for pat in [format!("[{esc}-x]"), format!("[x-{esc}]"), format!("[{esc}-{esc}]"), format!("[^{esc}-.]")] {
            for flags in ["", "i", "m"] {
                assert!(compile_regex(&pat, flags).is_ok(), "{pat} /{flags}");
            }
        }
    }
    // Annex B digits: back-reference only up to the group count
    assert_eq!(tr(r"(a)\1", "", false), r"(a)\1");
    assert_eq!(tr(r"\1", "", false), r"\x{1}");
    assert_eq!(tr(r"\8", "", false), "8");
    assert_eq!(tr(r"\k", "", false), "k");
    // multi-line anchors for fancy-regex
    assert!(tr("^a$", "m", true).contains("(?<=[\\n\\r\\x{2028}\\x{2029}])"));
    assert_eq!(tr("^a$", "m", false), "^a$");
}

#[test]
fn compile_errors() {
    assert!(compile_regex("(", "").is_err());
    assert!(compile_regex("a", "z").is_err());
}

// ---- codec -----------------------------------------------------------------------------------

#[test]
fn base64() {
    t!(BASE64ENCODE, [s("hello:world")] => "\"aGVsbG86d29ybGQ=\"");
    t!(BASE64ENCODE, [s("")] => "\"\"");
    t!(BASE64ENCODE, [s("a")] => "\"YQ==\"");
    t!(BASE64ENCODE, [s("ab")] => "\"YWI=\"");
    t!(BASE64ENCODE, [s("\u{e9}")] => "\"6Q==\"");
    t!(BASE64DECODE, [s("aGVsbG86d29ybGQ=")] => "\"hello:world\"");
    t!(BASE64DECODE, [s("YQ")] => "\"a\"");
    t!(BASE64DECODE, [s("YQ===")] => "\"a\"");
    t!(BASE64DECODE, [s("!!!!")] => "\"\"");
    t!(BASE64DECODE, [s("6Q==")] => "\"\u{e9}\"");
    t!(BASE64DECODE, [s("YW=J")] => "\"a\"");
    t!(BASE64ENCODE, [u()] => "undefined");
}

#[test]
fn urls() {
    t!(ENCODE_URL_COMPONENT, [s("?x=test")] => "\"%3Fx%3Dtest\"");
    t!(ENCODE_URL_COMPONENT, [s("Hello World!~*'()")] => "\"Hello%20World!~*'()\"");
    t!(ENCODE_URL_COMPONENT, [s("\u{e9}\u{1F600}")] => "\"%C3%A9%F0%9F%98%80\"");
    t!(ENCODE_URL, [s("https://mozilla.org/?x=\u{448}\u{435}\u{43b}\u{43b}\u{44b}")] =>
        "\"https://mozilla.org/?x=%D1%88%D0%B5%D0%BB%D0%BB%D1%8B\"");
    t!(ENCODE_URL, [s("a b#c%")] => "\"a%20b#c%25\"");
    t!(DECODE_URL_COMPONENT, [s("%3Fx%3Dtest")] => "\"?x=test\"");
    t!(DECODE_URL_COMPONENT, [s("%C3%A9%F0%9F%98%80")] => "\"\u{e9}\u{1F600}\"");
    t!(DECODE_URL, [s("https://mozilla.org/?x=%D1%88%D0%B5")] => "\"https://mozilla.org/?x=\u{448}\u{435}\"");
    t!(DECODE_URL, [s("%3Fx%3D%41")] => "\"%3Fx%3DA\"");
    t!(DECODE_URL_COMPONENT, [s("%")] => "ERR D3140");
    t!(DECODE_URL_COMPONENT, [s("%E0%A4%A")] => "ERR D3140");
    t!(DECODE_URL_COMPONENT, [s("%C0%80")] => "ERR D3140");
    t!(DECODE_URL_COMPONENT, [s("%ED%A0%80")] => "ERR D3140");
    t!(DECODE_URL, [s("%FF")] => "ERR D3140");
    t!(DECODE_URL, [u()] => "undefined");
}

#[test]
fn format_base() {
    t!(FORMAT_BASE, [n(100.0)] => "\"100\"");
    t!(FORMAT_BASE, [n(100.0), n(2.0)] => "\"1100100\"");
    t!(FORMAT_BASE, [n(-255.0), n(16.0)] => "\"-ff\"");
    t!(FORMAT_BASE, [n(2.5), n(10.0)] => "\"2\"");
    t!(FORMAT_BASE, [n(3.5), n(10.0)] => "\"4\"");
    t!(FORMAT_BASE, [n(0.0), n(36.0)] => "\"0\"");
    t!(FORMAT_BASE, [n(35.0), n(36.0)] => "\"z\"");
    t!(FORMAT_BASE, [n(10.0), n(1.0)] => "ERR D3100");
    t!(FORMAT_BASE, [n(10.0), n(37.0)] => "ERR D3100");
    t!(FORMAT_BASE, [n(10.0), n(2.4)] => "\"1010\"");
    t!(FORMAT_BASE, [u(), n(2.0)] => "undefined");
}

#[test]
fn registration() {
    let mut v = Vec::new();
    register(&mut v);
    assert_eq!(v.len(), SIGNATURES.len());
    for (f, (name, _)) in v.iter().zip(SIGNATURES) {
        assert_eq!(f.name, *name);
    }
}

#[test]
fn test_suite_regex_cases() {
    t!(REPLACE, [s("abcd"), re("(ab)|(a)", ""), s("[1=$1][2=$2]")] => "\"[1=ab][2=]cd\"");
    t!(REPLACE, [s("abcd"), re(".*?", ""), s("x")] => "ERR D1004");
    t!(REPLACE, [s("32F 100F"), re("(-?\\d+(?:\\.\\d*)?)F\\b", ""), s("$1C")] => "\"32C 100C\"");
    t!(REPLACE, [s("abcdefghijklmnop"), re("(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)(m)", ""), s("$10$11$12$13$14")] => "\"jklma4nop\"");
    t!(REPLACE, [s("abcd"), re("^(.*?)d(.*)$", ""), s("[$1][$2]")] => "\"[abc][]\"");
    t!(MATCH, [s("AAA"), re("A+?", "")] => "[{\"match\":\"A\",\"index\":0,\"groups\":[]},{\"match\":\"A\",\"index\":1,\"groups\":[]},{\"match\":\"A\",\"index\":2,\"groups\":[]}]");
}
