//! Whether bytes are one JSON value, with the message Go gives when not.

pub fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// How deep arrays and objects may nest.
const MAX_DEPTH: usize = 10_000;

/// What the next byte may be.
enum Expect {
    Value,
    ValueOrEnd,
    Key,
    KeyOrEnd,
    /// The end of a value: a separator, or the end of what holds it.
    After,
}

/// What a nested value is being read as part of.
#[derive(Clone, Copy, PartialEq)]
enum Within {
    Key,
    Member,
    List,
}

/// Whether bytes are one JSON value, with the message Go gives when they are
/// not. The end of the input reads as one space before it is the end.
pub fn check(raw: &[u8]) -> Result<(), String> {
    let mut stack: Vec<Within> = Vec::new();
    let mut expect = Expect::Value;
    let mut i = 0;
    loop {
        let after = matches!(expect, Expect::After);
        if after && stack.is_empty() {
            return match raw[i.min(raw.len())..].iter().find(|b| !is_space(**b)) {
                Some(b) => Err(bad(*b, "after top-level value")),
                None => Ok(()),
            };
        }
        let c = at(raw, i)?;
        i += 1;
        if is_space(c) {
            continue;
        }
        expect = match (expect, c) {
            (Expect::KeyOrEnd, b'}') => {
                stack.pop();
                Expect::After
            }
            (Expect::ValueOrEnd, b']') => {
                stack.pop();
                Expect::After
            }
            (Expect::Key | Expect::KeyOrEnd, b'"') => {
                i = string(raw, i)?;
                Expect::After
            }
            (Expect::Key | Expect::KeyOrEnd, _) => {
                return Err(bad(c, "looking for beginning of object key string"));
            }
            (Expect::Value | Expect::ValueOrEnd, _) => match c {
                b'{' | b'[' => {
                    let object = c == b'{';
                    stack.push(if object { Within::Key } else { Within::List });
                    if stack.len() > MAX_DEPTH {
                        return Err(bad(c, "exceeded max depth"));
                    }
                    if object {
                        Expect::KeyOrEnd
                    } else {
                        Expect::ValueOrEnd
                    }
                }
                _ => {
                    i = match c {
                        b'"' => string(raw, i)?,
                        b'-' | b'0'..=b'9' => number(raw, i - 1)?,
                        b't' => word(raw, i, "true")?,
                        b'f' => word(raw, i, "false")?,
                        b'n' => word(raw, i, "null")?,
                        _ => return Err(bad(c, "looking for beginning of value")),
                    };
                    Expect::After
                }
            },
            (Expect::After, _) => {
                let top = stack.len() - 1;
                match (stack[top], c) {
                    (Within::Key, b':') => {
                        stack[top] = Within::Member;
                        Expect::Value
                    }
                    (Within::Key, _) => return Err(bad(c, "after object key")),
                    (Within::Member, b',') => {
                        stack[top] = Within::Key;
                        Expect::Key
                    }
                    (Within::List, b',') => Expect::Value,
                    (Within::Member, b'}') | (Within::List, b']') => {
                        stack.pop();
                        Expect::After
                    }
                    (Within::Member, _) => return Err(bad(c, "after object key:value pair")),
                    (Within::List, _) => return Err(bad(c, "after array element")),
                }
            }
        };
    }
}

fn at(raw: &[u8], i: usize) -> Result<u8, String> {
    match raw.get(i) {
        Some(b) => Ok(*b),
        None if i == raw.len() => Ok(b' '),
        None => Err("unexpected end of JSON input".to_owned()),
    }
}

/// Reads a string from after its opening quote to after its closing one.
fn string(raw: &[u8], mut i: usize) -> Result<usize, String> {
    loop {
        let c = at(raw, i)?;
        i += 1;
        match c {
            b'"' => return Ok(i),
            b'\\' => {
                let c = at(raw, i)?;
                i += 1;
                match c {
                    b'b' | b'f' | b'n' | b'r' | b't' | b'\\' | b'/' | b'"' => {}
                    b'u' => {
                        for _ in 0..4 {
                            let c = at(raw, i)?;
                            i += 1;
                            if !c.is_ascii_hexdigit() {
                                return Err(bad(c, "in \\u hexadecimal character escape"));
                            }
                        }
                    }
                    _ => return Err(bad(c, "in string escape code")),
                }
            }
            0..0x20 => return Err(bad(c, "in string literal")),
            _ => {}
        }
    }
}

fn number(raw: &[u8], mut i: usize) -> Result<usize, String> {
    let digits = |mut i: usize, context: &str| {
        let c = at(raw, i)?;
        if !c.is_ascii_digit() {
            return Err(bad(c, context));
        }
        while raw.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        Ok(i)
    };
    if raw[i] == b'-' {
        i += 1;
    }
    i = if raw.get(i) == Some(&b'0') {
        i + 1
    } else {
        digits(i, "in numeric literal")?
    };
    if raw.get(i) == Some(&b'.') {
        i = digits(i + 1, "after decimal point in numeric literal")?;
    }
    if matches!(raw.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(raw.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        i = digits(i, "in exponent of numeric literal")?;
    }
    Ok(i)
}

/// Reads the rest of a word whose first letter was read.
fn word(raw: &[u8], mut i: usize, word: &str) -> Result<usize, String> {
    for want in word.bytes().skip(1) {
        let c = at(raw, i)?;
        if c != want {
            let context = format!("in literal {word} (expecting '{}')", char::from(want));
            return Err(bad(c, &context));
        }
        i += 1;
    }
    Ok(i)
}

fn bad(c: u8, context: &str) -> String {
    let quoted = match c {
        b'\'' => "\\'".to_owned(),
        b'"' => "\"".to_owned(),
        c => {
            let quoted = crate::quote(&char::from(c).to_string());
            quoted[1..quoted.len() - 1].to_owned()
        }
    };
    format!("invalid character '{quoted}' {context}")
}
