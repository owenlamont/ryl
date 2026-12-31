pub mod cli;
pub mod encoding;
pub mod fake_env;
pub mod format_config;
pub mod yaml_canonical;
pub mod yaml_suite;

/// A document no run re-indents: a tab indents the scalar's text, which is its value,
/// and `c` is over-indented, so the document has a line to move.
pub const REFUSED: &str = "b: |\n  \tx\nc:\n    d: 1\n";
