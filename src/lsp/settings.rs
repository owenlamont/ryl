use std::path::PathBuf;
use std::sync::Arc;

use serde::Deserialize;

use crate::config::Overrides;
use crate::lsp::schema_preparation;

/// Client-provided settings: a config-file path / inline data override (the CLI's
/// `-c`/`-d`), an on/off toggle (`ryl.enable`) and which files to report. `pub` only so
/// the free `workspace_scan` is unit-testable.
#[derive(Clone)]
pub struct Settings {
    pub(super) config_file: Option<PathBuf>,
    config_data: Option<String>,
    pub(super) enable: bool,
    pub(super) diagnostic_mode: DiagnosticMode,
    pub(super) schema: Option<Arc<schema_preparation::Session>>,
}

/// ty's `diagnosticMode`: whether pull diagnostics cover only open files, as in ruff,
/// rumdl and biome, or every YAML file in the workspace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum DiagnosticMode {
    #[default]
    OpenFilesOnly,
    Workspace,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("config_file", &self.config_file)
            .field("config_data", &self.config_data)
            .field("enable", &self.enable)
            .field("diagnostic_mode", &self.diagnostic_mode)
            .finish_non_exhaustive()
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            config_file: None,
            config_data: None,
            enable: true,
            diagnostic_mode: DiagnosticMode::default(),
            schema: None,
        }
    }
}

impl Settings {
    /// The settings, plus a warning for each one ignored as mistyped or unknown.
    pub(super) fn from_options(
        value: Option<&serde_json::Value>,
    ) -> (Self, Vec<String>) {
        let mut settings = Self::default();
        let mut warnings = Vec::new();
        // Accept either a bare settings object (`initializationOptions`) or one nested under
        // a `ryl` section (the `didChangeConfiguration` convention).
        if let Some(section) = value.map(|value| value.get("ryl").unwrap_or(value)) {
            let string = serde_json::Value::as_str;
            if let Some(path) =
                read_setting(section, "configPath", "a string", string, &mut warnings)
                && !path.is_empty()
            {
                settings.config_file = Some(PathBuf::from(path));
            }
            if let Some(data) =
                read_setting(section, "configData", "a string", string, &mut warnings)
                && !data.is_empty()
            {
                settings.config_data = Some(data.to_string());
            }
            if let Some(enable) = read_setting(
                section,
                "enable",
                "true or false",
                serde_json::Value::as_bool,
                &mut warnings,
            ) {
                settings.enable = enable;
            }
            if let Some(mode) = read_setting(
                section,
                "diagnosticMode",
                "\"openFilesOnly\" or \"workspace\"",
                |value| DiagnosticMode::deserialize(value).ok(),
                &mut warnings,
            ) {
                settings.diagnostic_mode = mode;
            }
        }
        (settings, warnings)
    }

    pub(super) fn reports_workspace(&self) -> bool {
        self.diagnostic_mode == DiagnosticMode::Workspace
    }

    pub(super) fn overrides(&self) -> Overrides {
        Overrides {
            config_file: self.config_file.clone(),
            config_data: self.config_data.clone(),
        }
    }
}

/// `key`'s value when `parse` accepts it. A null counts as unset; any other value `parse`
/// rejects is warned about rather than silently ignored.
fn read_setting<'a, T>(
    section: &'a serde_json::Value,
    key: &str,
    expected: &str,
    parse: impl FnOnce(&'a serde_json::Value) -> Option<T>,
    warnings: &mut Vec<String>,
) -> Option<T> {
    let value = section.get(key).filter(|value| !value.is_null())?;
    let parsed = parse(value);
    if parsed.is_none() {
        warnings.push(format!(
            "ryl: ignoring setting {key} = {value}; expected {expected}"
        ));
    }
    parsed
}
