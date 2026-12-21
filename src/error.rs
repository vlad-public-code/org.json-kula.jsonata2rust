//! Error type shared by every stage. The catalogue of codes and message texts is
//! translated from jsonata's `errorCodes` table (`jsonata.js`, 2.2.x, MIT, © IBM Corp.;
//! see `LICENSE`) together with the message templating of `populateMessage`.
//!
//! Code families: `S01xx` lexer, `S02xx` parser, `S03xx` regex literal,
//! `S04xx` function signature, `S05xx` evaluation of a broken expression,
//! `T04xx` signature validation (runtime), `T1xxx`/`T2xxx` type errors,
//! `D1xxx`/`D2xxx`/`D3xxx` dynamic errors, `U1xxx` resource limits.
//!
//! Codes of this crate that the reference does not have: `S0218` (expression nested too
//! deeply), `D1014` (arena limit), `D1015` (a built-in's string result would exceed
//! `MAX_STRING_BYTES`, or a date/time picture width is too large), `D1016` (Roman numeral of
//! a number of 1e7 or more, where the reference overflows its stack), `D1040` (document from
//! another engine), `S0219` (expression longer than `CompileOptions::max_source_bytes`) and
//! `D1017` (picture string longer than 4 KiB). The reference code `D3120` is also raised when
//! the text passed to `$eval` is longer than `Limits::max_eval_source_bytes`, and `D1011` when
//! `$eval` calls nest more than 256 deep.
use std::fmt;

/// A JSONata error: the exact code of the reference implementation plus position, token and
/// the rendered message. Used for compile-time and run-time errors alike; `Display` prints
/// `CODE: message`.
///
/// `#[non_exhaustive]`: read the fields; build one with [`JsonataError::new`],
/// [`JsonataError::with_args`] or [`JsonataError::custom`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct JsonataError {
    /// e.g. "S0201", "T2001", "D3030"
    pub code: String,
    /// Where the error happened, `0` when unknown or not applicable. The unit depends on the
    /// error family:
    /// * syntax and static errors (`S0xxx`) and run-time errors raised at an expression node:
    ///   offset in **characters** (Unicode scalar values) into the expression source, as the
    ///   reference implementation reports it (usually just after the offending token);
    /// * `J0001` (invalid JSON input to [`Engine::parse_json`](crate::Engine::parse_json)):
    ///   offset in **bytes** into the JSON input;
    /// * many run-time errors raised inside built-ins and resource limits (`D1011`, `D1012`,
    ///   `D1014`, `U1001`) carry `0`.
    pub position: usize,
    /// offending token text, if any
    pub token: Option<String>,
    /// extra value shown in the message (e.g. the second `{{value}}`), if any
    pub value: Option<String>,
    pub message: String,
}

/// Success path stays two machine words; error is boxed (SPEC D13).
pub type Result<T> = std::result::Result<T, Box<JsonataError>>;

impl fmt::Display for JsonataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for JsonataError {}

/// A typed placeholder value for message templates.
///
/// jsonata renders `{{name}}` as `JSON.stringify(err.name)` and `{{{name}}}` as the plain
/// string value, so the *type* of each argument matters (a string token is quoted, a
/// number is not). `Json` carries text that is already JSON (e.g. a serialised value).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Arg {
    /// A string; rendered quoted by `{{x}}`, plain by `{{{x}}}`.
    Str(String),
    /// A number.
    Num(f64),
    /// A boolean.
    Bool(bool),
    /// JSON `null`.
    Null,
    /// Already JSON-encoded text, inserted verbatim by both `{{x}}` and `{{{x}}}`.
    Json(String),
    /// JS `undefined`: rendered as the word `undefined`.
    Undefined,
}

impl From<&str> for Arg {
    fn from(s: &str) -> Self {
        Arg::Str(s.to_string())
    }
}
impl From<String> for Arg {
    fn from(s: String) -> Self {
        Arg::Str(s)
    }
}
impl From<f64> for Arg {
    fn from(n: f64) -> Self {
        Arg::Num(n)
    }
}
impl From<usize> for Arg {
    fn from(n: usize) -> Self {
        Arg::Num(n as f64)
    }
}
impl From<i64> for Arg {
    fn from(n: i64) -> Self {
        Arg::Num(n as f64)
    }
}
impl From<bool> for Arg {
    fn from(b: bool) -> Self {
        Arg::Bool(b)
    }
}

fn js_number(n: f64) -> String {
    if n.is_nan() || n.is_infinite() {
        return "null".to_string(); // JSON.stringify(NaN) === "null"
    }
    if n == n.trunc() && n.abs() < 1e21 {
        format!("{}", n as i128)
    } else {
        format!("{}", n)
    }
}

fn json_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl Arg {
    /// Text for `{{{x}}}` (and for the `token` / `value` fields).
    pub fn plain(&self) -> String {
        match self {
            Arg::Str(s) => s.clone(),
            Arg::Num(n) => js_number(*n),
            Arg::Bool(b) => b.to_string(),
            Arg::Null => "null".to_string(),
            Arg::Json(j) => j.clone(),
            Arg::Undefined => "undefined".to_string(),
        }
    }
    /// Text for `{{x}}`: `JSON.stringify(value)`.
    pub fn json(&self) -> String {
        match self {
            Arg::Str(s) => json_quote(s),
            other => other.plain(),
        }
    }
}

/// Renders a message template, replacing `{{{name}}}` with the plain argument and
/// `{{name}}` with its JSON form. Unknown names render as `undefined`.
pub fn render_template(template: &str, args: &[(&str, Arg)]) -> String {
    let lookup = |name: &str, raw: bool| -> String {
        match args.iter().find(|(n, _)| *n == name) {
            Some((_, a)) => {
                if raw {
                    a.plain()
                } else {
                    a.json()
                }
            }
            None => "undefined".to_string(),
        }
    };
    let b = template.as_bytes();
    let mut out = String::with_capacity(template.len() + 16);
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(b"{{{") {
            if let Some(end) = template[i + 3..].find("}}}") {
                out.push_str(&lookup(&template[i + 3..i + 3 + end], true));
                i += 3 + end + 3;
                continue;
            }
        }
        if b[i..].starts_with(b"{{") {
            if let Some(end) = template[i + 2..].find("}}") {
                out.push_str(&lookup(&template[i + 2..i + 2 + end], false));
                i += 2 + end + 2;
                continue;
            }
        }
        let ch = template[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Longest text of one argument (a quoted value, a token, an inner message) that an error
/// message embeds; longer arguments are cut and end in `…`.
pub const MAX_ARG_BYTES: usize = 1024;

/// `s` cut to at most [`MAX_ARG_BYTES`] bytes (at a character boundary) plus `…`.
pub(crate) fn snippet(s: &str) -> String {
    if s.len() <= MAX_ARG_BYTES {
        return s.to_string();
    }
    let mut end = MAX_ARG_BYTES;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + 3);
    out.push_str(&s[..end]);
    out.push('…');
    out
}

/// Message for the two `U1001` resource-limit variants used by the reference test runner.
pub const U1001_STACK: &str =
    "Stack overflow error: Check for non-terminating recursive function.  Consider rewriting as tail-recursive.";
/// Message for the timeout flavour of `U1001`.
pub const U1001_TIMEOUT: &str = "Expression evaluation timeout: Check for infinite loop";

/// Looks up the message template of an error code.
pub fn message_template(code: &str) -> Option<&'static str> {
    if code == "U1001" {
        return Some(U1001_STACK);
    }
    ERROR_CATALOGUE.iter().find(|(c, _)| *c == code).map(|(_, t)| *t)
}

impl JsonataError {
    /// Builds an error, filling `message` from the catalogue template. `token` / `value` are
    /// plain strings and are rendered as JSON strings (quoted) in `{{token}}` / `{{value}}`
    /// placeholders. Use [`JsonataError::with_args`] for numbers or extra placeholders.
    pub fn new(code: &str, position: usize, token: Option<&str>, value: Option<&str>) -> Self {
        let mut args: Vec<(&str, Arg)> = Vec::new();
        if let Some(t) = token {
            args.push(("token", Arg::Str(t.to_string())));
        }
        if let Some(v) = value {
            args.push(("value", Arg::Str(v.to_string())));
        }
        Self::with_args(code, position, &args)
    }

    /// General constructor: `args` may contain `token`, `value`, `value2`, `index`, `type`,
    /// `exp`, `message`, `functionName`... (any placeholder of the template). The `token` and
    /// `value` fields of the error are set from the arguments of those names (plain text).
    ///
    /// String and JSON arguments other than `message` longer than [`MAX_ARG_BYTES`] are cut
    /// there and end in `…`: they usually quote input data.
    pub fn with_args(code: &str, position: usize, args: &[(&str, Arg)]) -> Self {
        let long = |(n, a): &(&str, Arg)| {
            *n != "message" && matches!(a, Arg::Str(s) | Arg::Json(s) if s.len() > MAX_ARG_BYTES)
        };
        if args.iter().any(long) {
            let clipped: Vec<(&str, Arg)> = args
                .iter()
                .map(|(n, a)| match a {
                    Arg::Str(s) if *n != "message" => (*n, Arg::Str(snippet(s))),
                    Arg::Json(s) if *n != "message" => (*n, Arg::Json(snippet(s))),
                    _ => (*n, a.clone()),
                })
                .collect();
            return Self::with_args(code, position, &clipped);
        }
        let find = |n: &str| args.iter().find(|(k, _)| *k == n).map(|(_, a)| a.plain());
        let message = match message_template(code) {
            Some(t) => render_template(t, args),
            None => find("message").unwrap_or_default(),
        };
        JsonataError { code: code.to_string(), position, token: find("token"), value: find("value"), message }
    }

    /// Builds a `D3137` / `D3141` style error whose whole message is the given text
    /// (`$error()` / `$assert()`).
    pub fn custom(code: &str, position: usize, message: &str) -> Self {
        Self::with_args(code, position, &[("message", Arg::Str(message.to_string()))])
    }

    /// Convenience: box this error for use in [`Result`].
    pub fn boxed(self) -> Box<JsonataError> {
        Box::new(self)
    }

    /// True for lexer/parser/signature-syntax errors (`S0xxx`).
    pub fn is_syntax_error(&self) -> bool {
        self.code.starts_with('S')
    }
}

/// The complete jsonata 2.2.x error catalogue: `(code, message template)`.
/// Placeholders: `{{x}}` = JSON-stringified argument `x`, `{{{x}}}` = plain argument `x`.
pub static ERROR_CATALOGUE: &[(&str, &str)] = &[
    ("S0101", "String literal must be terminated by a matching quote"),
    ("S0102", "Number out of range: {{token}}"),
    ("S0103", "Unsupported escape sequence: \\{{token}}"),
    ("S0104", "The escape sequence \\u must be followed by 4 hex digits"),
    ("S0105", "Quoted property name must be terminated with a backquote (`)"),
    ("S0106", "Comment has no closing tag"),
    ("S0201", "Syntax error: {{token}}"),
    ("S0202", "Expected {{value}}, got {{token}}"),
    ("S0203", "Expected {{value}} before end of expression"),
    ("S0204", "Unknown operator: {{token}}"),
    ("S0205", "Unexpected token: {{token}}"),
    ("S0206", "Unknown expression type: {{token}}"),
    ("S0207", "Unexpected end of expression"),
    ("S0208", "Parameter {{value}} of function definition must be a variable name (start with $)"),
    ("S0209", "A predicate cannot follow a grouping expression in a step"),
    ("S0210", "Each step can only have one grouping expression"),
    ("S0211", "The symbol {{token}} cannot be used as a unary operator"),
    ("S0212", "The left side of := must be a variable name (start with $)"),
    ("S0213", "The literal value {{value}} cannot be used as a step within a path expression"),
    ("S0214", "The right side of {{token}} must be a variable name (start with $)"),
    ("S0215", "A context variable binding must precede any predicates on a step"),
    ("S0216", "A context variable binding must precede the 'order-by' clause on a step"),
    ("S0217", "The object representing the 'parent' cannot be derived from this expression"),
    ("S0218", "Expression is nested too deeply"),
    ("S0301", "Empty regular expressions are not allowed"),
    ("S0302", "No terminating / in regular expression"),
    ("S0402", "Choice groups containing parameterized types are not supported"),
    ("S0401", "Type parameters can only be applied to functions and arrays"),
    ("S0500", "Attempted to evaluate an expression containing syntax error(s)"),
    ("T0410", "Argument {{index}} of function {{token}} does not match function signature"),
    ("T0411", "Context value is not a compatible type with argument {{index}} of function {{token}}"),
    ("T0412", "Argument {{index}} of function {{token}} must be an array of {{type}}"),
    ("D1001", "Number out of range: {{value}}"),
    ("D1002", "Cannot negate a non-numeric value: {{value}}"),
    ("T1003", "Key in object structure must evaluate to a string; got: {{value}}"),
    ("D1004", "Regular expression matches zero length string"),
    ("T1005", "Attempted to invoke a non-function. Did you mean ${{{token}}}?"),
    ("T1006", "Attempted to invoke a non-function"),
    ("T1007", "Attempted to partially apply a non-function. Did you mean ${{{token}}}?"),
    ("T1008", "Attempted to partially apply a non-function"),
    ("D1009", "Multiple key definitions evaluate to same key: {{value}}"),
    ("T1010", "The matcher function argument passed to function {{token}} does not return the correct object structure"),
    ("D1011", "Stack overflow. Check for non-terminating recursive function.  Consider rewriting as tail-recursive"),
    ("D1012", "Evaluation timeout after {{value}} milliseconds. Check for infinite loop"),
    ("D1014", "Evaluation exceeded the memory limit of {{value}} bytes"),
    ("D1013", "Object property names starting with _jsonata_ are reserved for internal use: {{value}}"),
    ("T2001", "The left side of the {{token}} operator must evaluate to a number"),
    ("T2002", "The right side of the {{token}} operator must evaluate to a number"),
    ("T2003", "The left side of the range operator (..) must evaluate to an integer"),
    ("T2004", "The right side of the range operator (..) must evaluate to an integer"),
    ("D2005", "The left side of := must be a variable name (start with $)"),
    ("T2006", "The right side of the function application operator ~> must be a function"),
    ("T2007", "Type mismatch when comparing values {{value}} and {{value2}} in order-by clause"),
    ("T2008", "The expressions within an order-by clause must evaluate to numeric or string values"),
    ("T2009", "The values {{value}} and {{value2}} either side of operator {{token}} must be of the same data type"),
    ("T2010", "The expressions either side of operator {{token}} must evaluate to numeric or string values"),
    ("T2011", "The insert/update clause of the transform expression must evaluate to an object: {{value}}"),
    ("T2012", "The delete clause of the transform expression must evaluate to a string or array of strings: {{value}}"),
    ("T2013", "The transform expression clones the input object using the $clone() function.  This has been overridden in the current scope by a non-function."),
    ("D2014", "The size of the sequence allocated by the range operator (..) must not exceed 1e7.  Attempted to allocate {{value}}."),
    ("D2015", "The maximum sequence length of {{value}} was exceeded."),
    ("D3001", "Attempting to invoke string function on Infinity or NaN"),
    ("D3010", "Second argument of replace function cannot be an empty string"),
    ("D3011", "Fourth argument of replace function must evaluate to a positive number"),
    ("D3012", "Attempted to replace a matched string with a non-string value"),
    ("D3020", "Third argument of split function must evaluate to a positive number"),
    ("D3030", "Unable to cast value to a number: {{value}}"),
    ("D3040", "Third argument of match function must evaluate to a positive number"),
    ("D3050", "The second argument of reduce function must be a function with at least two arguments"),
    ("D3060", "The sqrt function cannot be applied to a negative number: {{value}}"),
    ("D3061", "The power function has resulted in a value that cannot be represented as a JSON number: base={{value}}, exponent={{exp}}"),
    ("D3070", "The single argument form of the sort function can only be applied to an array of strings or an array of numbers.  Use the second argument to specify a comparison function"),
    ("D3080", "The picture string must only contain a maximum of two sub-pictures"),
    ("D3081", "The sub-picture must not contain more than one instance of the 'decimal-separator' character"),
    ("D3082", "The sub-picture must not contain more than one instance of the 'percent' character"),
    ("D3083", "The sub-picture must not contain more than one instance of the 'per-mille' character"),
    ("D3084", "The sub-picture must not contain both a 'percent' and a 'per-mille' character"),
    ("D3085", "The mantissa part of a sub-picture must contain at least one character that is either an 'optional digit character' or a member of the 'decimal digit family'"),
    ("D3086", "The sub-picture must not contain a passive character that is preceded by an active character and that is followed by another active character"),
    ("D3087", "The sub-picture must not contain a 'grouping-separator' character that appears adjacent to a 'decimal-separator' character"),
    ("D3088", "The sub-picture must not contain a 'grouping-separator' at the end of the integer part"),
    ("D3089", "The sub-picture must not contain two adjacent instances of the 'grouping-separator' character"),
    ("D3090", "The integer part of the sub-picture must not contain a member of the 'decimal digit family' that is followed by an instance of the 'optional digit character'"),
    ("D3091", "The fractional part of the sub-picture must not contain an instance of the 'optional digit character' that is followed by a member of the 'decimal digit family'"),
    ("D3092", "A sub-picture that contains a 'percent' or 'per-mille' character must not contain a character treated as an 'exponent-separator'"),
    ("D3093", "The exponent part of the sub-picture must comprise only of one or more characters that are members of the 'decimal digit family'"),
    ("D3100", "The radix of the formatBase function must be between 2 and 36.  It was given {{value}}"),
    ("D3110", "The argument of the toMillis function must be an ISO 8601 formatted timestamp. Given {{value}}"),
    ("D3120", "Syntax error in expression passed to function eval: {{value}}"),
    ("D3121", "Dynamic error evaluating the expression passed to function eval: {{value}}"),
    ("D3130", "Formatting or parsing an integer as a sequence starting with {{value}} is not supported by this implementation"),
    ("D3131", "In a decimal digit pattern, all digits must be from the same decimal group"),
    ("D3132", "Unknown component specifier {{value}} in date/time picture string"),
    ("D3133", "The 'name' modifier can only be applied to months and days in the date/time picture string, not {{value}}"),
    ("D3134", "The timezone integer format specifier cannot have more than four digits"),
    ("D3135", "No matching closing bracket ']' in date/time picture string"),
    ("D3136", "The date/time picture string is missing specifiers required to parse the timestamp"),
    ("D3137", "{{{message}}}"),
    ("D3138", "The $single() function expected exactly 1 matching result.  Instead it matched more."),
    ("D3139", "The $single() function expected exactly 1 matching result.  Instead it matched 0."),
    ("D3140", "Malformed URL passed to ${{{functionName}}}(): {{value}}"),
    ("D3141", "{{{message}}}"),
    // not in the reference implementation:
    ("D1040", "{{{message}}}"),
    ("D1015", "The result of ${{{token}}}() would exceed the maximum size of {{value}} bytes"),
    ("D1016", "The number {{value}} is too large to be formatted as a Roman numeral"),
    ("S0219", "The expression is longer than the maximum of {{value}} bytes"),
    ("D1017", "The picture string passed to ${{{token}}}() is longer than the maximum of {{value}} bytes"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_complete() {
        assert_eq!(ERROR_CATALOGUE.len(), 107);
        assert!(message_template("S0201").is_some());
        assert!(message_template("U1001").is_some());
        assert!(message_template("XXXX").is_none());
    }

    #[test]
    fn messages_render_like_jsonata() {
        let e = JsonataError::new("S0201", 3, Some(")"), None);
        assert_eq!(e.message, "Syntax error: \")\"");
        let e = JsonataError::new("S0202", 3, Some("x"), Some(")"));
        assert_eq!(e.message, "Expected \")\", got \"x\"");
        let e = JsonataError::with_args("S0208", 1, &[("token", "a".into()), ("value", 2usize.into())]);
        assert_eq!(e.message, "Parameter 2 of function definition must be a variable name (start with $)");
        let e = JsonataError::with_args("S0103", 1, &[("token", "x".into())]);
        assert_eq!(e.message, "Unsupported escape sequence: \\\"x\"");
        let e = JsonataError::with_args("T1005", 0, &[("token", "foo".into())]);
        assert_eq!(e.message, "Attempted to invoke a non-function. Did you mean $foo?");
        let e = JsonataError::custom("D3137", 0, "boom");
        assert_eq!(e.message, "boom");
    }
}
