use std::collections::BTreeMap;
use std::fmt;

/// A Lua data value.
///
/// Lua 5.1 only has doubles; `Int` vs `Float` records how the literal was written
/// so that `1` stays `1` and `1.5` stays `1.5` when written back.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Table(Table),
}

impl Value {
    /// A number value: `Int` if `f` is integral (and exactly representable),
    /// else `Float`. This matches how the DCS editor writes numbers.
    pub fn number(f: f64) -> Value {
        if f.fract() == 0.0 && f.abs() < 9.0e15 && !(f == 0.0 && f.is_sign_negative()) {
            Value::Int(f as i64)
        } else {
            Value::Float(f)
        }
    }

    /// Equality as Lua sees it: `1` and `1.0` are the same number.
    pub fn semantic_eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Int(_) | Value::Float(_), Value::Int(_) | Value::Float(_)) => {
                self.as_f64() == other.as_f64()
            }
            (Value::Table(a), Value::Table(b)) => a.semantic_eq(b),
            (a, b) => a == b,
        }
    }

    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Value::Table(t) => Some(t),
            _ => None,
        }
    }

    pub fn as_table_mut(&mut self) -> Option<&mut Table> {
        match self {
            Value::Table(t) => Some(t),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Value::Int(i) => Some(i),
            Value::Float(f) if f.fract() == 0.0 && f.abs() < 9.0e15 => Some(f as i64),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Value::Int(i) => Some(i as f64),
            Value::Float(f) => Some(f),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match *self {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    /// Short type name, for diagnostics and key catalogues.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Str(_) => "string",
            Value::Table(_) => "table",
        }
    }
}

/// A table key. DCS files only use integer and string keys; float keys with an
/// integral value are normalised to `Int`, other key types are rejected by the parser.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    Int(i64),
    Str(String),
}

impl From<i64> for Key {
    fn from(i: i64) -> Self {
        Key::Int(i)
    }
}

impl From<&str> for Key {
    fn from(s: &str) -> Self {
        Key::Str(s.to_owned())
    }
}

impl From<String> for Key {
    fn from(s: String) -> Self {
        Key::Str(s)
    }
}

impl fmt::Display for Key {
    /// Formats the key the way it appears in a Lua table constructor: `[1]` / `["name"]`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::Int(i) => write!(f, "[{i}]"),
            Key::Str(s) => {
                f.write_str("[")?;
                crate::write::write_string(f, s)?;
                f.write_str("]")
            }
        }
    }
}

/// A Lua table with integer and/or string keys, kept in canonical key order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Table(BTreeMap<Key, Value>);

impl Table {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, key: impl Into<Key>) -> Option<&Value> {
        self.0.get(&key.into())
    }

    pub fn get_mut(&mut self, key: impl Into<Key>) -> Option<&mut Value> {
        self.0.get_mut(&key.into())
    }

    /// Inserts a value. Inserting `Nil` removes the key, as in Lua.
    pub fn insert(&mut self, key: impl Into<Key>, value: Value) -> Option<Value> {
        let key = key.into();
        if value == Value::Nil {
            self.0.remove(&key)
        } else {
            self.0.insert(key, value)
        }
    }

    pub fn remove(&mut self, key: impl Into<Key>) -> Option<Value> {
        self.0.remove(&key.into())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Key, &Value)> {
        self.0.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&Key, &mut Value)> {
        self.0.iter_mut()
    }

    /// True if the keys are exactly `1..=len` (a Lua "array"). Empty tables count.
    pub fn is_sequence(&self) -> bool {
        self.0
            .keys()
            .enumerate()
            .all(|(i, k)| *k == Key::Int(i as i64 + 1))
    }

    /// Values of the array part `1..=n`, stopping at the first gap.
    pub fn sequence(&self) -> impl Iterator<Item = &Value> {
        (1..).map_while(|i| self.0.get(&Key::Int(i)))
    }

    /// Builds a table whose keys are `1..=n`.
    pub fn from_sequence(values: impl IntoIterator<Item = Value>) -> Table {
        values
            .into_iter()
            .enumerate()
            .map(|(i, v)| (Key::Int(i as i64 + 1), v))
            .collect()
    }

    /// See [`Value::semantic_eq`].
    pub fn semantic_eq(&self, other: &Table) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .zip(other.iter())
                .all(|((ka, va), (kb, vb))| ka == kb && va.semantic_eq(vb))
    }

    /// Path of the first difference (`.key` / `[i]`), or `None` if semantically equal.
    pub fn first_difference(&self, other: &Table) -> Option<String> {
        for (k, va) in self {
            let label = match k {
                Key::Int(i) => format!("[{i}]"),
                Key::Str(s) => format!(".{s}"),
            };
            match (va, other.0.get(k)) {
                (_, None) => return Some(format!("{label} (missing on right)")),
                (Value::Table(a), Some(Value::Table(b))) => {
                    if let Some(rest) = a.first_difference(b) {
                        return Some(format!("{label}{rest}"));
                    }
                }
                (a, Some(b)) if !a.semantic_eq(b) => {
                    return Some(format!("{label}: {a:?} != {b:?}"));
                }
                _ => {}
            }
        }
        other
            .0
            .keys()
            .find(|k| !self.0.contains_key(k))
            .map(|k| format!("{k} (missing on left)"))
    }
}

impl FromIterator<(Key, Value)> for Table {
    fn from_iter<I: IntoIterator<Item = (Key, Value)>>(iter: I) -> Self {
        let mut t = Table::new();
        for (k, v) in iter {
            t.insert(k, v);
        }
        t
    }
}

impl<'a> IntoIterator for &'a Table {
    type Item = (&'a Key, &'a Value);
    type IntoIter = std::collections::btree_map::Iter<'a, Key, Value>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}
