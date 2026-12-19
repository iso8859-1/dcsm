use std::fmt;

use crate::{Assignment, Key, Table, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.column, self.message)
    }
}

impl std::error::Error for ParseError {}

type Result<T> = std::result::Result<T, ParseError>;

/// Parses a chunk of `name = value` statements (optionally separated by `;`).
///
/// Statement order is preserved. A leading UTF-8 BOM is ignored.
pub fn parse_chunk(src: &str) -> Result<Vec<Assignment>> {
    let mut p = Parser::new(src);
    let mut out = Vec::new();
    loop {
        p.skip_trivia()?;
        if p.eof() {
            return Ok(out);
        }
        let name = p.name()?;
        p.skip_trivia()?;
        p.expect(b'=')?;
        let value = p.value()?;
        out.push((name, value));
        p.skip_trivia()?;
        p.eat(b';');
    }
}

/// Parses a single value expression (e.g. `{ [1] = "a" }`), with nothing after it.
pub fn parse_value(src: &str) -> Result<Value> {
    let mut p = Parser::new(src);
    let v = p.value()?;
    p.skip_trivia()?;
    if !p.eof() {
        return Err(p.error("unexpected input after value"));
    }
    Ok(v)
}

struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        let src = src.strip_prefix('\u{feff}').unwrap_or(src);
        Parser {
            src: src.as_bytes(),
            pos: 0,
        }
    }

    fn eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.src.get(self.pos + offset).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: u8) -> Result<()> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(self.error(format!("expected '{}'", c as char)))
        }
    }

    fn error_at(&self, pos: usize, message: impl Into<String>) -> ParseError {
        let before = &self.src[..pos.min(self.src.len())];
        let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
        let line_start = before
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        ParseError {
            line,
            column: pos - line_start + 1,
            message: message.into(),
        }
    }

    fn error(&self, message: impl Into<String>) -> ParseError {
        self.error_at(self.pos, message)
    }

    /// Skips whitespace and comments (`-- line`, `--[[ block ]]`, `--[==[ block ]==]`).
    fn skip_trivia(&mut self) -> Result<()> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c) => self.pos += 1,
                Some(b'-') if self.peek_at(1) == Some(b'-') => {
                    self.pos += 2;
                    if let Some(level) = self.long_bracket_level() {
                        self.long_bracket_body(level)?;
                    } else {
                        while let Some(c) = self.peek() {
                            if c == b'\n' {
                                break;
                            }
                            self.pos += 1;
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn name(&mut self) -> Result<String> {
        let start = self.pos;
        match self.peek() {
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => {}
            _ => return Err(self.error("expected a name")),
        }
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == b'_') {
            self.pos += 1;
        }
        Ok(String::from_utf8_lossy(&self.src[start..self.pos]).into_owned())
    }

    fn value(&mut self) -> Result<Value> {
        self.skip_trivia()?;
        let start = self.pos;
        match self.peek() {
            None => Err(self.error("expected a value, found end of input")),
            Some(b'{') => self.table().map(Value::Table),
            Some(b'"' | b'\'') => self.quoted_string().map(Value::Str),
            Some(b'[') if self.long_bracket_level().is_some() => {
                let level = self.long_bracket_level().unwrap();
                self.long_bracket_body(level).map(Value::Str)
            }
            Some(b'-') => {
                self.pos += 1;
                self.skip_trivia()?;
                match self.number()? {
                    Value::Int(i) => Ok(i
                        .checked_neg()
                        .map_or(Value::Float(-(i as f64)), Value::Int)),
                    Value::Float(f) => Ok(Value::Float(-f)),
                    _ => unreachable!(),
                }
            }
            Some(c) if c.is_ascii_digit() || c == b'.' => self.number(),
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => match self.name()?.as_str() {
                // `null` is an undefined global in Lua, i.e. nil. Some third-party
                // mission generators write it for empty slots (e.g. pylons).
                "nil" | "null" => Ok(Value::Nil),
                "true" => Ok(Value::Bool(true)),
                "false" => Ok(Value::Bool(false)),
                other => Err(self.error_at(
                    start,
                    format!("'{other}' is not a literal; only data (no code) is supported"),
                )),
            },
            Some(c) => Err(self.error(format!("unexpected character '{}'", c as char))),
        }
    }

    fn number(&mut self) -> Result<Value> {
        let start = self.pos;
        if self.peek() == Some(b'0') && matches!(self.peek_at(1), Some(b'x' | b'X')) {
            self.pos += 2;
            let digits_start = self.pos;
            while matches!(self.peek(), Some(c) if c.is_ascii_hexdigit()) {
                self.pos += 1;
            }
            let digits = std::str::from_utf8(&self.src[digits_start..self.pos]).unwrap();
            return i64::from_str_radix(digits, 16)
                .map(Value::Int)
                .map_err(|_| self.error_at(start, "invalid hex number"));
        }
        let mut is_float = false;
        while let Some(c) = self.peek() {
            match c {
                b'0'..=b'9' => {}
                b'.' => is_float = true,
                b'e' | b'E' => {
                    is_float = true;
                    if matches!(self.peek_at(1), Some(b'+' | b'-')) {
                        self.pos += 1;
                    }
                }
                _ => break,
            }
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.src[start..self.pos]).unwrap();
        if !is_float && let Ok(i) = text.parse::<i64>() {
            return Ok(Value::Int(i));
        }
        text.parse::<f64>()
            .map(Value::Float)
            .map_err(|_| self.error_at(start, format!("invalid number '{text}'")))
    }

    /// If positioned on `[[` or `[=*[`, returns the number of `=` signs.
    fn long_bracket_level(&self) -> Option<usize> {
        if self.peek() != Some(b'[') {
            return None;
        }
        let mut level = 0;
        while self.peek_at(1 + level) == Some(b'=') {
            level += 1;
        }
        (self.peek_at(1 + level) == Some(b'[')).then_some(level)
    }

    /// Reads a long bracket string/comment starting at its opening bracket.
    fn long_bracket_body(&mut self, level: usize) -> Result<String> {
        let open = self.pos;
        self.pos += level + 2;
        // A newline directly after the opening bracket is skipped.
        if self.peek() == Some(b'\r') {
            self.pos += 1;
        }
        if self.peek() == Some(b'\n') {
            self.pos += 1;
        }
        let body_start = self.pos;
        while !self.eof() {
            if self.peek() == Some(b']')
                && (1..=level).all(|i| self.peek_at(i) == Some(b'='))
                && self.peek_at(level + 1) == Some(b']')
            {
                let body = &self.src[body_start..self.pos];
                self.pos += level + 2;
                return Ok(String::from_utf8_lossy(body).into_owned());
            }
            self.pos += 1;
        }
        Err(self.error_at(open, "unterminated long bracket"))
    }

    fn quoted_string(&mut self) -> Result<String> {
        let open = self.pos;
        let quote = self.src[self.pos];
        self.pos += 1;
        let mut buf = Vec::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(self.error_at(open, "unterminated string"));
            };
            self.pos += 1;
            match c {
                c if c == quote => break,
                b'\n' => return Err(self.error_at(open, "unescaped newline in string")),
                b'\\' => {
                    let Some(e) = self.peek() else {
                        return Err(self.error_at(open, "unterminated string"));
                    };
                    self.pos += 1;
                    match e {
                        b'n' => buf.push(b'\n'),
                        b't' => buf.push(b'\t'),
                        b'r' => buf.push(b'\r'),
                        b'a' => buf.push(0x07),
                        b'b' => buf.push(0x08),
                        b'f' => buf.push(0x0c),
                        b'v' => buf.push(0x0b),
                        b'\\' | b'"' | b'\'' => buf.push(e),
                        // Backslash + real line break = line break (DCS writes newlines this way).
                        b'\n' => {
                            buf.push(b'\n');
                            if self.peek() == Some(b'\r') {
                                self.pos += 1;
                            }
                        }
                        b'\r' => {
                            buf.push(b'\n');
                            if self.peek() == Some(b'\n') {
                                self.pos += 1;
                            }
                        }
                        b'0'..=b'9' => {
                            let mut n = u32::from(e - b'0');
                            for _ in 0..2 {
                                match self.peek() {
                                    Some(d @ b'0'..=b'9') => {
                                        n = n * 10 + u32::from(d - b'0');
                                        self.pos += 1;
                                    }
                                    _ => break,
                                }
                            }
                            let byte = u8::try_from(n)
                                .map_err(|_| self.error("decimal escape out of range"))?;
                            buf.push(byte);
                        }
                        other => {
                            return Err(self
                                .error(format!("invalid escape sequence '\\{}'", other as char)));
                        }
                    }
                }
                c => buf.push(c),
            }
        }
        Ok(String::from_utf8(buf)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
    }

    fn table(&mut self) -> Result<Table> {
        self.expect(b'{')?;
        let mut table = Table::new();
        let mut next_index: i64 = 1;
        loop {
            self.skip_trivia()?;
            if self.eat(b'}') {
                return Ok(table);
            }
            let field_start = self.pos;
            let key = if self.peek() == Some(b'[') && self.long_bracket_level().is_none() {
                // [expr] = value
                self.pos += 1;
                let key = self.value()?;
                self.skip_trivia()?;
                self.expect(b']')?;
                self.skip_trivia()?;
                self.expect(b'=')?;
                Some(self.to_key(key, field_start)?)
            } else if self.is_name_assignment() {
                // name = value
                let name = self.name()?;
                self.skip_trivia()?;
                self.expect(b'=')?;
                Some(Key::Str(name))
            } else {
                None
            };
            let value = self.value()?;
            let key = key.unwrap_or_else(|| {
                let k = Key::Int(next_index);
                next_index += 1;
                k
            });
            table.insert(key, value);
            self.skip_trivia()?;
            if !(self.eat(b',') || self.eat(b';')) {
                self.skip_trivia()?;
                self.expect(b'}')?;
                return Ok(table);
            }
        }
    }

    /// Looks ahead for `name =` (but not `name ==`), without consuming input.
    fn is_name_assignment(&mut self) -> bool {
        // Not via `name()`: its error (line and column, counted from the
        // start) would make every positional value cost O(position).
        if !matches!(self.peek(), Some(c) if c.is_ascii_alphabetic() || c == b'_') {
            return false;
        }
        let save = self.pos;
        let result = (|| {
            self.name().ok()?;
            self.skip_trivia().ok()?;
            (self.peek() == Some(b'=') && self.peek_at(1) != Some(b'=')).then_some(())
        })()
        .is_some();
        self.pos = save;
        result
    }

    fn to_key(&self, v: Value, pos: usize) -> Result<Key> {
        match v {
            Value::Int(i) => Ok(Key::Int(i)),
            Value::Float(f) if f.fract() == 0.0 && f.abs() < 9.0e15 => Ok(Key::Int(f as i64)),
            Value::Str(s) => Ok(Key::Str(s)),
            other => Err(self.error_at(
                pos,
                format!("unsupported table key type: {}", other.type_name()),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_positional_values_parse_in_linear_time() {
        // Each positional value used to build (and drop) an error with its
        // line number, counted from the start: quadratic, minutes for this.
        let mut src = String::from("t = {\n");
        for i in 0..200_000 {
            src += &format!("    {i},\n");
        }
        src += "}\n";
        let start = std::time::Instant::now();
        let chunk = parse_chunk(&src).unwrap();
        assert_eq!(chunk[0].1.as_table().unwrap().len(), 200_000);
        assert!(start.elapsed().as_secs() < 5, "took {:?}", start.elapsed());
    }

    #[test]
    fn parses_dcs_style_chunk() {
        let src = r#"mission =
{
    ["date"] =
    {
        ["Day"] = 1,
        ["Year"] = 2016,
    }, -- end of ["date"]
    ["descriptionText"] = "line one\
line two \"quoted\"",
    ["groundControl"] =
    {
        ["isPilotControlVehicles"] = false,
    }, -- end of ["groundControl"]
    [1] = -12.5,
    [2] = 1e-05,
} -- end of mission
"#;
        let chunk = parse_chunk(src).unwrap();
        assert_eq!(chunk.len(), 1);
        let (name, v) = &chunk[0];
        assert_eq!(name, "mission");
        let t = v.as_table().unwrap();
        assert_eq!(
            t.get("descriptionText").unwrap().as_str(),
            Some("line one\nline two \"quoted\"")
        );
        let date = t.get("date").unwrap().as_table().unwrap();
        assert_eq!(date.get("Year").unwrap(), &Value::Int(2016));
        assert_eq!(t.get(1).unwrap(), &Value::Float(-12.5));
        assert_eq!(t.get(2).unwrap(), &Value::Float(1e-5));
    }

    #[test]
    fn positional_and_named_fields() {
        let v = parse_value(r#"{ "a", "b", x = 1; [10] = true, [[long]] }"#).unwrap();
        let t = v.as_table().unwrap();
        assert_eq!(t.get(1).unwrap().as_str(), Some("a"));
        assert_eq!(t.get(2).unwrap().as_str(), Some("b"));
        assert_eq!(t.get(3).unwrap().as_str(), Some("long"));
        assert_eq!(t.get("x").unwrap(), &Value::Int(1));
        assert_eq!(t.get(10).unwrap(), &Value::Bool(true));
    }

    #[test]
    fn null_is_nil() {
        let v = parse_value("{ [1]={ x=1 }, [2]=null, [3]=nil, [4]={ x=2 } }").unwrap();
        let t = v.as_table().unwrap();
        assert_eq!(t.len(), 2);
        assert!(t.get(2).is_none());
        assert!(t.get(4).is_some());
    }

    #[test]
    fn rejects_code() {
        let err = parse_chunk("a = os.execute('x')").unwrap_err();
        assert!(err.message.contains("not a literal"), "{err}");
        assert!(parse_value("{ [1] = 1 + 2 }").is_err());
    }

    #[test]
    fn decimal_escapes_and_utf8() {
        let v = parse_value(r#""\65\066 Ünïcödé""#).unwrap();
        assert_eq!(v.as_str(), Some("AB Ünïcödé"));
    }

    #[test]
    fn reports_position() {
        let err = parse_chunk("a = {\n  [1] = ,\n}").unwrap_err();
        assert_eq!((err.line, err.column), (2, 9));
    }
}
