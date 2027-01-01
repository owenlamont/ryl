pub mod cli;
pub mod encoding;
pub mod fake_env;
pub mod format_config;
pub mod yaml_canonical;
pub mod yaml_suite;

pub const REFUSED: &str = "b: word\n  \tx\nc:\n    d: 1\n";
