//! Helpers to move typed fields out of a Lua table, leaving the rest as `extra`.

use dcs_lua::{Key, Table, Value};

use crate::{ModelError, Result};

/// A table being taken apart. Whatever is not taken remains in `rest`.
pub(crate) struct Fields {
    pub rest: Table,
}

impl Fields {
    pub fn new(table: Table) -> Self {
        Fields { rest: table }
    }

    /// Removes and returns `key` if `convert` accepts its value; otherwise the
    /// value stays in `rest`.
    fn take_if<T>(&mut self, key: &str, convert: impl Fn(&Value) -> Option<T>) -> Option<T> {
        let v = convert(self.rest.get(key)?)?;
        self.rest.remove(key);
        Some(v)
    }

    pub fn f64(&mut self, key: &str) -> Option<f64> {
        self.take_if(key, Value::as_f64)
    }

    pub fn i64(&mut self, key: &str) -> Option<i64> {
        self.take_if(key, Value::as_i64)
    }

    pub fn string(&mut self, key: &str) -> Option<String> {
        self.take_if(key, |v| v.as_str().map(str::to_owned))
    }

    pub fn req_f64(&mut self, key: &str) -> Result<f64> {
        self.f64(key).ok_or_else(|| self.missing(key, "a number"))
    }

    pub fn req_i64(&mut self, key: &str) -> Result<i64> {
        self.i64(key).ok_or_else(|| self.missing(key, "an integer"))
    }

    pub fn req_string(&mut self, key: &str) -> Result<String> {
        self.string(key)
            .ok_or_else(|| self.missing(key, "a string"))
    }

    fn missing(&self, key: &str, expected: &str) -> ModelError {
        let found = self
            .rest
            .get(key)
            .map_or("nothing".to_owned(), |v| v.type_name().to_owned());
        ModelError::new("", format!("'{key}' must be {expected}, found {found}"))
    }

    /// Takes `key` as an array (keys `1..=n`) of tables, converting each.
    pub fn table_seq<T>(
        &mut self,
        key: &str,
        label: &str,
        convert: impl Fn(Table) -> Result<T>,
    ) -> Result<Option<Vec<T>>> {
        let Some(t) = self.rest.get(key).and_then(Value::as_table) else {
            return Ok(None);
        };
        if !t.is_sequence() || t.iter().any(|(_, v)| v.as_table().is_none()) {
            // Not a plain array of tables: keep it verbatim.
            return Ok(None);
        }
        let Some(Value::Table(t)) = self.rest.remove(key) else {
            unreachable!()
        };
        t.sequence()
            .enumerate()
            .map(|(i, v)| {
                convert(v.as_table().unwrap().clone())
                    .map_err(|e| e.within(format_args!("{label}[{}]", i + 1)))
            })
            .collect::<Result<Vec<T>>>()
            .map(Some)
    }
}

/// Builds a table: `extra` first, typed fields on top.
pub(crate) struct Builder {
    pub table: Table,
}

impl Builder {
    pub fn new(extra: &Table) -> Self {
        Builder {
            table: extra.clone(),
        }
    }

    pub fn num(&mut self, key: &str, v: f64) -> &mut Self {
        self.table.insert(key, Value::number(v));
        self
    }

    pub fn opt_num(&mut self, key: &str, v: Option<f64>) -> &mut Self {
        if let Some(v) = v {
            self.num(key, v);
        }
        self
    }

    pub fn int(&mut self, key: &str, v: i64) -> &mut Self {
        self.table.insert(key, Value::Int(v));
        self
    }

    pub fn string(&mut self, key: &str, v: &str) -> &mut Self {
        self.table.insert(key, Value::Str(v.to_owned()));
        self
    }

    pub fn opt_string(&mut self, key: &str, v: Option<&str>) -> &mut Self {
        if let Some(v) = v {
            self.string(key, v);
        }
        self
    }

    pub fn table(&mut self, key: &str, t: Table) -> &mut Self {
        self.table.insert(key, Value::Table(t));
        self
    }

    pub fn seq<T>(&mut self, key: &str, items: Option<&[T]>, f: impl Fn(&T) -> Table) -> &mut Self {
        if let Some(items) = items {
            let seq = Table::from_sequence(items.iter().map(|i| Value::Table(f(i))));
            self.table.insert(Key::from(key), Value::Table(seq));
        }
        self
    }
}
