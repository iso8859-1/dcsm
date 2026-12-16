//! Serializer that mimics the layout the DCS mission editor writes, with one
//! difference: keys are always in canonical order (see [`Table`]), so the same
//! data always produces the same bytes.

use std::fmt::{self, Write};

use crate::{Table, Value};

const INDENT: &str = "    ";

/// Writes a chunk of `name = value` assignments in DCS layout.
pub fn write_chunk<'a>(assignments: impl IntoIterator<Item = (&'a str, &'a Value)>) -> String {
    let mut out = String::new();
    for (name, value) in assignments {
        out.push_str(name);
        out.push_str(" = ");
        write_inner(&mut out, value, 0, &format!("-- end of {name}")).unwrap();
        out.push('\n');
    }
    out
}

/// Writes a single value in DCS layout (no trailing newline).
pub fn write_value(value: &Value) -> String {
    let mut out = String::new();
    write_inner(&mut out, value, 0, "").unwrap();
    out
}

fn write_inner(out: &mut String, value: &Value, depth: usize, end_comment: &str) -> fmt::Result {
    match value {
        Value::Table(t) => write_table(out, t, depth, end_comment),
        scalar => write_scalar(out, scalar),
    }
}

fn write_table(out: &mut String, t: &Table, depth: usize, end_comment: &str) -> fmt::Result {
    let indent = INDENT.repeat(depth);
    out.push('\n');
    out.push_str(&indent);
    out.push_str("{\n");
    for (key, value) in t {
        out.push_str(&indent);
        out.push_str(INDENT);
        write!(out, "{key} = ")?;
        match value {
            Value::Table(inner) => {
                write_table(out, inner, depth + 1, &format!("-- end of {key}"))?;
                out.push(',');
                if !end_comment.is_empty() {
                    write!(out, " -- end of {key}")?;
                }
                out.push('\n');
            }
            scalar => {
                write_scalar(out, scalar)?;
                out.push_str(",\n");
            }
        }
    }
    out.push_str(&indent);
    out.push('}');
    // Nested tables get their "-- end of" comment after the comma, see above.
    if depth == 0 && !end_comment.is_empty() {
        out.push(' ');
        out.push_str(end_comment);
    }
    Ok(())
}

pub(crate) fn write_scalar(out: &mut String, value: &Value) -> fmt::Result {
    match value {
        Value::Nil => out.push_str("nil"),
        Value::Bool(b) => write!(out, "{b}")?,
        Value::Int(i) => write!(out, "{i}")?,
        Value::Float(f) => write_float(out, *f)?,
        Value::Str(s) => write_string(out, s)?,
        Value::Table(_) => unreachable!("tables are handled by write_table"),
    }
    Ok(())
}

fn write_float(out: &mut String, f: f64) -> fmt::Result {
    if f.is_nan() {
        out.push_str("(0/0)");
    } else if f.is_infinite() {
        out.push_str(if f > 0.0 { "math.huge" } else { "-math.huge" });
    } else {
        // `{:?}` is the shortest representation that round-trips and always
        // marks floats (`3.0`, `1e-5`), so they re-parse as floats.
        write!(out, "{f:?}")?;
    }
    Ok(())
}

/// Writes a double-quoted Lua string literal, escaping like the DCS editor
/// (line breaks become backslash + line break).
pub(crate) fn write_string(out: &mut impl Write, s: &str) -> fmt::Result {
    out.write_char('"')?;
    for c in s.chars() {
        match c {
            '"' => out.write_str("\\\"")?,
            '\\' => out.write_str("\\\\")?,
            '\n' => out.write_str("\\\n")?,
            '\r' => out.write_str("\\r")?,
            '\t' => out.write_str("\\t")?,
            c if (c as u32) < 0x20 || c == '\u{7f}' => write!(out, "\\{:03}", c as u32)?,
            c => out.write_char(c)?,
        }
    }
    out.write_char('"')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_chunk, parse_value};

    #[test]
    fn dcs_layout() {
        let v = parse_value(r#"{ ["b"] = { [1] = 1 }, ["a"] = "x\ny", [2] = 3.0 }"#).unwrap();
        let text = write_chunk([("mission", &v)]);
        assert_eq!(
            text,
            "mission = \n{\n    [2] = 3.0,\n    [\"a\"] = \"x\\\ny\",\n    [\"b\"] = \n    {\n        [1] = 1,\n    }, -- end of [\"b\"]\n} -- end of mission\n"
        );
    }

    #[test]
    fn round_trip() {
        let src = r#"t = { "a\tb\"c\\", -0.5, 1e-05, 123456789012, true, { x = { } } }"#;
        let a = parse_chunk(src).unwrap();
        let text = write_chunk(a.iter().map(|(n, v)| (n.as_str(), v)));
        let b = parse_chunk(&text).unwrap();
        assert_eq!(a, b);
        // Writing is deterministic.
        assert_eq!(text, write_chunk(b.iter().map(|(n, v)| (n.as_str(), v))));
    }
}
