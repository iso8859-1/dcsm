//! Compact, readable layout for files stored in a mission repository.
//!
//! Differences to the DCS layout:
//! - identifier keys are written bare (`name = "x"` instead of `["name"] = "x"`);
//! - the array part `1..n` is written without keys;
//! - opening braces stay on the key's line, no `-- end of` comments;
//! - empty tables are written as `{}`.
//!
//! One value per line, keys in canonical order: diffs and merges stay local.

use std::fmt::{self, Write};

use crate::write::{write_scalar, write_string};
use crate::{Key, Table, Value};

const INDENT: &str = "    ";

const KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in",
    "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];

/// True if `s` can be written as a bare Lua name.
pub fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !KEYWORDS.contains(&s)
}

/// Writes `name = value` assignments in repository layout.
pub fn write_chunk_repo<'a>(assignments: impl IntoIterator<Item = (&'a str, &'a Value)>) -> String {
    let mut out = String::new();
    for (name, value) in assignments {
        write!(out, "{name} = ").unwrap();
        write_value_repo(&mut out, value, 0).unwrap();
        out.push('\n');
    }
    out
}

fn write_value_repo(out: &mut String, value: &Value, depth: usize) -> fmt::Result {
    match value {
        Value::Table(t) => write_table(out, t, depth),
        scalar => write_scalar(out, scalar),
    }
}

fn write_table(out: &mut String, t: &Table, depth: usize) -> fmt::Result {
    if t.is_empty() {
        out.push_str("{}");
        return Ok(());
    }
    let inner = INDENT.repeat(depth + 1);
    out.push_str("{\n");
    // Contiguous array part 1..n is written positionally.
    let mut next_positional = 1;
    for (key, value) in t {
        out.push_str(&inner);
        match key {
            Key::Int(i) if *i == next_positional => next_positional += 1,
            Key::Int(i) => write!(out, "[{i}] = ")?,
            Key::Str(s) if is_identifier(s) => write!(out, "{s} = ")?,
            Key::Str(s) => {
                out.push('[');
                write_string(out, s)?;
                out.push_str("] = ");
            }
        }
        write_value_repo(out, value, depth + 1)?;
        out.push_str(",\n");
    }
    out.push_str(&INDENT.repeat(depth));
    out.push('}');
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_chunk, parse_value};

    #[test]
    fn layout() {
        let v = parse_value(
            r#"{ ["name"] = "Viper-1", ["units"] = { [1] = { ["x"] = 1.5 }, [2] = {} }, ["end"] = true, [5] = 0, ["00_a"] = 1 }"#,
        )
        .unwrap();
        let text = write_chunk_repo([("group", &v)]);
        assert_eq!(
            text,
            "group = {\n    [5] = 0,\n    [\"00_a\"] = 1,\n    [\"end\"] = true,\n    name = \"Viper-1\",\n    units = {\n        {\n            x = 1.5,\n        },\n        {},\n    },\n}\n"
        );
        let back = parse_chunk(&text).unwrap();
        assert_eq!(back[0].1, v);
    }

    #[test]
    fn mixed_array_and_holes() {
        let v = parse_value(r#"{ [1] = "a", [2] = "b", [4] = "d", x = 1 }"#).unwrap();
        let text = write_chunk_repo([("t", &v)]);
        assert!(
            text.contains("    \"a\",\n    \"b\",\n    [4] = \"d\",\n"),
            "{text}"
        );
        assert_eq!(parse_chunk(&text).unwrap()[0].1, v);
    }

    #[test]
    fn identifiers() {
        assert!(is_identifier("groupId"));
        assert!(is_identifier("_x1"));
        assert!(!is_identifier("1x"));
        assert!(!is_identifier("end"));
        assert!(!is_identifier("a-b"));
        assert!(!is_identifier(""));
    }
}
