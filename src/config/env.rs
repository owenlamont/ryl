use std::env;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::bounded_read::{is_special, read_config};
use crate::config::paths::CASE_INSENSITIVE_PATHS;
use crate::decoder;

pub trait Env {
    fn local_schema_dependencies(
        &self,
    ) -> Option<std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<PathBuf>>>>
    {
        None
    }
    fn schema_policy(
        &self,
    ) -> Option<std::sync::Arc<dyn crate::rules::schema::net::Policy>> {
        None
    }
    fn session_schema_origins(&self) -> Vec<String> {
        Vec::new()
    }
    fn schema_dependencies(&self) -> Option<crate::rules::schema::net::Dependencies> {
        None
    }
    fn remote_schemas(&self) -> bool {
        true
    }
    fn prepare_lint_schemas(&self) -> bool {
        true
    }
    fn case_insensitive_paths(&self) -> bool {
        CASE_INSENSITIVE_PATHS
    }
    fn current_dir(&self) -> PathBuf {
        process_cwd().to_path_buf()
    }
    fn config_dir(&self) -> Option<PathBuf> {
        env::var("XDG_CONFIG_HOME")
            .ok()
            .map(PathBuf::from)
            .or_else(dirs_next::config_dir)
    }
    fn home_dir(&self) -> Option<PathBuf> {
        dirs_next::home_dir()
    }
    /// # Errors
    /// Returns an error string when the file cannot be read.
    fn read_to_string(&self, p: &Path) -> Result<String, String> {
        let bytes = read_config(p).map_err(|err| {
            format!("failed to read config file {}: {err}", p.display())
        })?;
        decoder::decode_bytes(&bytes)
            .map_err(|err| format!("failed to read config file {}: {err}", p.display()))
    }
    fn path_exists(&self, p: &Path) -> bool {
        p.exists()
    }
    fn env_var(&self, key: &str) -> Option<String> {
        env::var(key).ok()
    }
}

/// Read a config-side file that the user did not name directly.
pub(crate) fn read_unnamed(envx: &dyn Env, p: &Path) -> Result<String, String> {
    if is_special(p) {
        return Err(format!(
            "failed to read config file {}: not a regular file",
            p.display()
        ));
    }
    envx.read_to_string(p)
}

/// Read once: ryl never changes directory, and matching runs once per file.
pub(super) fn process_cwd() -> &'static Path {
    static CWD: OnceLock<PathBuf> = OnceLock::new();
    CWD.get_or_init(|| env::current_dir().unwrap_or_default())
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemEnv;

#[derive(Debug, Default, Clone, Copy)]
pub struct FormatEnv;

/// Loads local schemas and leaves remote ones unfetched.
pub struct LocalSchemasEnv;

impl Env for LocalSchemasEnv {
    fn remote_schemas(&self) -> bool {
        false
    }
}

impl Env for FormatEnv {
    fn prepare_lint_schemas(&self) -> bool {
        false
    }
}

impl Env for SystemEnv {}

pub(super) struct ClosureEnv<'a> {
    pub(super) get: &'a dyn Fn(&str) -> Option<String>,
}

impl Env for ClosureEnv<'_> {
    fn config_dir(&self) -> Option<PathBuf> {
        // Resolve purely from the injected XDG_CONFIG_HOME so this test env stays hermetic
        // and never reads the real config dir (SystemEnv adds the platform-native fallback).
        (self.get)("XDG_CONFIG_HOME").map(PathBuf::from)
    }

    fn home_dir(&self) -> Option<PathBuf> {
        (self.get)("HOME")
            .or_else(|| (self.get)("USERPROFILE"))
            .map(PathBuf::from)
            .or_else(|| SystemEnv.home_dir())
    }

    fn env_var(&self, key: &str) -> Option<String> {
        (self.get)(key)
    }
}
