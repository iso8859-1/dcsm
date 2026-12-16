//! Typed DCS mission model.
//!
//! Every struct converts losslessly from and to its Lua table: fields the model
//! knows are typed, everything else stays in `extra` and is written back
//! unchanged. A known field with an unexpected type (e.g. a string where a
//! number is expected) is also kept in `extra`, so odd missions never lose data.
//!
//! Coverage so far: groups, units, routes and waypoints.

mod fields;
mod group;

pub use group::{Category, Group, Route, Unit, Waypoint};

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub struct ModelError {
    /// Where in the data the problem is, e.g. `group "Viper-1" units[2]`.
    pub context: String,
    pub message: String,
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.context.is_empty() {
            f.write_str(&self.message)
        } else {
            write!(f, "{}: {}", self.context, self.message)
        }
    }
}

impl std::error::Error for ModelError {}

impl ModelError {
    pub(crate) fn new(context: impl Into<String>, message: impl Into<String>) -> Self {
        ModelError {
            context: context.into(),
            message: message.into(),
        }
    }

    pub(crate) fn within(mut self, outer: impl fmt::Display) -> Self {
        self.context = if self.context.is_empty() {
            outer.to_string()
        } else {
            format!("{outer} {}", self.context)
        };
        self
    }
}

pub type Result<T> = std::result::Result<T, ModelError>;
