//! Parser and serializer for the *data subset* of Lua that DCS uses in mission files
//! (`mission`, `options`, `warehouses`, `l10n/*/dictionary`, `l10n/*/mapResource`).
//!
//! These files are a sequence of global assignments whose right-hand sides are
//! literals and table constructors:
//!
//! ```lua
//! mission =
//! {
//!     ["date"] = { ["Day"] = 1, ["Month"] = 6, ["Year"] = 2016 },
//!     [1] = "positional values are allowed too",
//! } -- end of mission
//! ```
//!
//! Nothing is ever executed: function calls, operators (other than unary minus on
//! numbers) and identifiers as values are rejected. This keeps loading untrusted
//! `.miz` files safe.
//!
//! Lua tables are unordered, so [`Table`] stores its entries in a `BTreeMap`. That
//! gives a canonical order (integer keys ascending, then string keys) for free.

mod parse;
mod repo_style;
mod value;
mod write;

pub use parse::{ParseError, parse_chunk, parse_value};
pub use repo_style::{is_identifier, write_chunk_repo};
pub use value::{Key, Table, Value};
pub use write::{write_chunk, write_value};

/// One `name = value` statement of a chunk.
pub type Assignment = (String, Value);
