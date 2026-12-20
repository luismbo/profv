//! Lists as Lisp prints them, for .eprof files.

use anyhow::{Result, bail};

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Nil,
    True,
    Number(f64),
    String(String),
    /// In lower case, without the colon.
    Keyword(String),
    Symbol(String),
    List(Vec<Value>),
}

impl Value {
    pub fn list(&self) -> &[Value] {
        match self {
            Value::List(items) => items,
            _ => &[],
        }
    }

    pub fn number(&self) -> Option<f64> {
        if let Value::Number(n) = self { Some(*n) } else { None }
    }

    /// A number that is an index or a count.
    pub fn natural(&self) -> Option<usize> {
        self.number().filter(|n| *n >= 0.0 && n.fract() == 0.0).map(|n| n as usize)
    }

    pub fn string(&self) -> Option<&str> {
        if let Value::String(s) = self { Some(s) } else { None }
    }

    pub fn keyword(&self) -> Option<&str> {
        if let Value::Keyword(s) = self { Some(s) } else { None }
    }
}

/// The value of property `key` in `list`, of keywords followed by values.
/// Missing ones are nil.
pub fn property<'a>(list: &'a [Value], key: &str) -> &'a Value {
    has_property(list, key).unwrap_or(&Value::Nil)
}

pub fn has_property<'a>(list: &'a [Value], key: &str) -> Option<&'a Value> {
    list.as_chunks::<2>().0.iter().find(|pair| pair[0].keyword() == Some(key)).map(|pair| &pair[1])
}

const MAX_DEPTH: usize = 100;

/// Read the first value in `text`.
pub fn read(text: &str) -> Result<Value> {
    let mut reader = Reader { text, position: 0 };
    reader.value(0)
}

struct Reader<'a> {
    text: &'a str,
    position: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.position).copied()
    }

    fn skip_blanks(&mut self) {
        while let Some(c) = self.peek() {
            if c == b';' {
                let rest = &self.text[self.position..];
                self.position += rest.find('\n').unwrap_or(rest.len());
            } else if c.is_ascii_whitespace() {
                self.position += 1;
            } else {
                break;
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value> {
        self.skip_blanks();
        match self.peek() {
            None => bail!("it ends too soon"),
            Some(b'(') if depth >= MAX_DEPTH => bail!("its lists are too deep"),
            Some(b'(') => {
                self.position += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_blanks();
                    if self.peek() == Some(b')') {
                        self.position += 1;
                        return Ok(if items.is_empty() { Value::Nil } else { Value::List(items) });
                    }
                    items.push(self.value(depth + 1)?);
                }
            }
            Some(b'"') => self.string(),
            Some(c @ (b')' | b'#' | b'\'' | b'`' | b',')) => {
                bail!("unexpected {:?} at byte {}", c as char, self.position)
            }
            Some(_) => self.atom(),
        }
    }

    fn string(&mut self) -> Result<Value> {
        self.position += 1;
        let mut result = String::new();
        let mut chars = self.text[self.position..].char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    self.position += i + 1;
                    return Ok(Value::String(result));
                }
                '\\' => result.extend(chars.next().map(|(_, c)| c)),
                _ => result.push(c),
            }
        }
        bail!("a string has no end")
    }

    fn atom(&mut self) -> Result<Value> {
        let rest = &self.text[self.position..];
        let mut quoted = false;
        let end = rest.find(|c: char| {
            if c == '|' {
                quoted = !quoted;
            }
            !quoted && (c.is_ascii_whitespace() || matches!(c, '(' | ')' | '"' | ';'))
        });
        let token = &rest[..end.unwrap_or(rest.len())];
        self.position += token.len();
        let lower = token.to_lowercase();
        Ok(match lower.as_str() {
            "nil" => Value::Nil,
            "t" => Value::True,
            _ => match lower.strip_prefix(':') {
                Some(keyword) => Value::Keyword(keyword.to_owned()),
                None => number(&lower).map_or(Value::Symbol(token.to_owned()), Value::Number),
            },
        })
    }
}

/// The number that `token` is in Lisp, such as 12, 1.5d0 or 3/2.
fn number(token: &str) -> Option<f64> {
    if !token.starts_with(['-', '+', '.', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9'])
        || !token.contains(|c: char| c.is_ascii_digit())
    {
        return None;
    }
    if let Some((numerator, denominator)) = token.split_once('/') {
        let (a, b): (i64, i64) = (numerator.parse().ok()?, denominator.parse().ok()?);
        return (b > 0).then(|| a as f64 / b as f64);
    }
    token.replace(['d', 'f', 's', 'l'], "e").parse().ok().filter(|n: &f64| n.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        let value = read("; c\n(:A 1 -2.5 1.0d+1 1/5 3.0D-1 \"x\\\"\\\\;\" nil T |Two b| () foo)");
        let keyword = |s: &str| Value::Keyword(s.into());
        assert_eq!(
            value.unwrap().list(),
            [
                keyword("a"),
                Value::Number(1.0),
                Value::Number(-2.5),
                Value::Number(10.0),
                Value::Number(0.2),
                Value::Number(0.3),
                Value::String("x\"\\;".into()),
                Value::Nil,
                Value::True,
                Value::Symbol("|Two b|".into()),
                Value::Nil,
                Value::Symbol("foo".into()),
            ]
        );
        for text in ["(1", "\"a", ")", "#1=(1 . #1#)", "", &"(".repeat(1000)] {
            assert!(read(text).is_err(), "{text:?}");
        }
    }
}
