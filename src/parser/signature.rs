//! Syntax validation of function signatures (`<s-:s>` ...), ported from `signature.js`.
//!
//! The parser keeps the signature as text (the runtime/analyzer builds the validator), but must
//! reject malformed ones at parse time with the same codes: `S0401` (type parameter on
//! something other than `a`/`f`) and `S0402` (parameterised type inside a choice group).

/// Error raised by [`validate`]; `offset` is relative to the start of the signature text.
#[derive(Debug, Clone, PartialEq)]
pub struct SigError {
    pub code: &'static str,
    /// `value` placeholder of the message (S0401: previous param type, S0402: the choice text)
    pub value: Option<String>,
    pub offset: usize,
}

fn find_closing(chars: &[char], start: usize, open: char, close: char) -> usize {
    let mut depth = 1;
    let mut position = start;
    while position < chars.len() {
        position += 1;
        match chars.get(position) {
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
    position
}

fn substring(chars: &[char], a: usize, b: usize) -> String {
    let a = a.min(chars.len());
    let b = b.min(chars.len());
    if a >= b {
        String::new()
    } else {
        chars[a..b].iter().collect()
    }
}

/// Validates the syntax of a signature such as `<s-:s>`.
pub fn validate(signature: &str) -> Result<(), SigError> {
    let chars: Vec<char> = signature.chars().collect();
    let mut position = 1;
    let mut prev_type: Option<String> = None;
    while position < chars.len() {
        let symbol = chars[position];
        if symbol == ':' {
            break;
        }
        match symbol {
            's' | 'n' | 'b' | 'l' | 'o' | 'a' | 'f' | 'j' | 'x' => {
                prev_type = Some(symbol.to_string());
            }
            '(' => {
                let end = find_closing(&chars, position, '(', ')');
                let choice = substring(&chars, position + 1, end);
                if choice.contains('<') {
                    return Err(SigError { code: "S0402", value: Some(choice), offset: position });
                }
                prev_type = Some(format!("({})", choice));
                position = end;
            }
            '<' => {
                if matches!(prev_type.as_deref(), Some("a") | Some("f")) {
                    position = find_closing(&chars, position, '<', '>');
                } else {
                    return Err(SigError { code: "S0401", value: prev_type, offset: position });
                }
            }
            _ => {} // '-', '?', '+' modify the previous parameter; others are ignored
        }
        position += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_and_invalid() {
        assert!(validate("<s-:s>").is_ok());
        assert!(validate("<a<n>:n>").is_ok());
        assert!(validate("<(sn)s?:b>").is_ok());
        assert_eq!(validate("<n<n>:n>").unwrap_err().code, "S0401");
        assert_eq!(validate("<(a<n>s):n>").unwrap_err().code, "S0402");
    }
}
