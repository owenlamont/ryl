use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use lsp_types::Diagnostic;

use crate::config::{ConfigContext, LocalSchemasEnv, SourceKind, discover_config_with};
use crate::lsp::config_errors::schema_error_diagnostics;
use crate::lsp::encoding::uri_to_path;
use crate::lsp::settings::Settings;
use crate::lsp::{Server, analysis, schema_preparation};

impl Server {
    /// Diagnostics for `text` against `uri`'s config, plus the prepared target; `Err` on
    /// a config failure (callers decide whether to surface it).
    pub(super) fn diagnostics_for(
        &self,
        uri: &str,
        text: &str,
    ) -> Result<(Vec<Diagnostic>, Option<Target>), schema_preparation::ConfigError>
    {
        Ok(match self.resolve(uri)? {
            Some(mut target) => {
                let revision = self
                    .documents
                    .get(uri)
                    .map(|document| i64::from(document.version));
                if target.context.config.selects_document_schemas_for(
                    self.uri_path(uri).1.then_some(target.path.as_path()),
                    &target.context.base_dir,
                ) {
                    self.settings
                        .schema
                        .as_ref()
                        .expect("schema session")
                        .register_revision(
                            if self.uri_path(uri).1 {
                                target.path.as_path()
                            } else {
                                Path::new(uri)
                            },
                            revision,
                            text,
                        );
                }
                let diagnostics = if let Err(error) = prepare_target(
                    &mut target,
                    text,
                    self.uri_path(uri).1,
                    (Path::new(uri), revision),
                    &self.settings,
                ) {
                    schema_error_diagnostics(
                        text,
                        &error,
                        &target.context.config,
                        self.encoding,
                    )
                } else {
                    analysis::diagnostics(
                        text,
                        &target.path,
                        &target.context.config,
                        &target.context.base_dir,
                        target.kind,
                        self.encoding,
                    )
                };
                (diagnostics, Some(target))
            }
            None => Default::default(),
        })
    }

    /// Resolve the path, config, and source kind for a URI. `Ok(None)` means nothing to lint
    /// (disabled, no config, no rules, ignored, or not a linted kind); `Err` is a config
    /// failure the caller surfaces.
    pub(super) fn resolve(
        &self,
        uri: &str,
    ) -> Result<Option<Target>, schema_preparation::ConfigError> {
        let (path, is_file) = self.uri_path(uri);
        self.resolve_path(path, is_file, true)
    }

    /// As [`Self::resolve`] but from an already-decoded path. `require_rules` gates on the
    /// config enabling at least one rule (true for linting/fixing; false for rename and
    /// formatting, which work regardless of lint config).
    pub(super) fn resolve_path(
        &self,
        path: PathBuf,
        is_file: bool,
        require_rules: bool,
    ) -> Result<Option<Target>, schema_preparation::ConfigError> {
        resolve_for_path(path, is_file, require_rules, &self.settings)
    }

    /// Decode a URI to `(path, is_file)`. A non-file URI is an untitled buffer with no real
    /// path, anchored at the workspace fallback and linted as YAML.
    pub(super) fn uri_path(&self, uri: &str) -> (PathBuf, bool) {
        match uri_to_path(uri) {
            Some(path) => (path, true),
            None => (self.fallback_base().join("untitled.yaml"), false),
        }
    }

    fn fallback_base(&self) -> PathBuf {
        // Anchor untitled buffers at the first workspace root, else the process cwd.
        self.roots
            .first()
            .cloned()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
    }
}

pub(super) struct Target {
    pub(super) path: PathBuf,
    pub(super) context: ConfigContext,
    pub(super) kind: SourceKind,
}

pub(super) fn prepare_target(
    target: &mut Target,
    text: &str,
    is_file: bool,
    (owner, revision): (&Path, Option<i64>),
    settings: &Settings,
) -> Result<(), schema_preparation::ConfigError> {
    let path = is_file.then_some(target.path.as_path());
    if !target
        .context
        .config
        .selects_document_schemas_for(path, &target.context.base_dir)
    {
        return Ok(());
    }
    let session = settings.schema.as_ref().expect("schema session");
    let owner = if is_file {
        target.path.as_path()
    } else {
        owner
    };
    let env = schema_preparation::SchemaEnv::discovery(session.env.as_ref(), true);
    let lookups = Arc::clone(&session.lookups.lock().expect("schema lookup lock"));
    let generation = session.generation.load(Ordering::Relaxed);
    target.context.config.share_lookups(&lookups);
    let result = target.context.config.prepare_document_schemas(
        text.trim_prefix('\u{feff}'),
        path,
        &target.context.base_dir,
        target.kind,
        &env,
    );
    // A document holding a replaced map would keep its schemas from being released.
    target.context.config.share_lookups(&Arc::default());
    target
        .context
        .config
        .identify_schema_document(owner, revision, text);
    if let Some(context) =
        session.finish_document(&target.context, &env, generation, result)?
    {
        target.context = context;
        target.context.config.retain_lookup(
            &lookups,
            session.limits.retained_bytes,
            session.limits.retained_resources,
        );
    }
    Ok(())
}

/// Resolve config + source kind for an already-decoded path, layering `settings` onto
/// CLI-precedence discovery. `require_rules` gates on the config enabling at least one rule
/// (true for linting/fixing; false for rename and formatting). Free (no `&self`) so a
/// worker thread can call it too.
pub(super) fn resolve_for_path(
    path: PathBuf,
    is_file: bool,
    require_rules: bool,
    settings: &Settings,
) -> Result<Option<Target>, schema_preparation::ConfigError> {
    if !settings.enable {
        return Ok(None);
    }
    let env = schema_preparation::SchemaEnv::discovery(
        settings
            .schema
            .as_ref()
            .map_or(&LocalSchemasEnv as &dyn crate::config::Env, |session| {
                session.env.as_ref()
            }),
        require_rules,
    );
    let generation = settings
        .schema
        .as_ref()
        .map_or(0, |session| session.generation.load(Ordering::Relaxed));
    let context =
        discover_config_with(std::slice::from_ref(&path), &settings.overrides(), &env);
    if require_rules
        && let Some(session) = &settings.schema
        && !context
            .as_ref()
            .is_ok_and(|context| context.config.schema_directives())
    {
        session.record_dependencies(
            path.clone(),
            &env,
            generation,
            context.as_ref().ok(),
        );
    }
    let mut context = context?;
    if context.config.needs_remote_preparation() {
        context = settings
            .schema
            .as_ref()
            .ok_or("schema remote preparation unavailable".to_owned())?
            .request(context)?;
    }
    if require_rules && !context.config.enables_any_rule() {
        return Ok(None);
    }
    let kind = if is_file {
        if context.config.is_file_ignored(&path, &context.base_dir) {
            return Ok(None);
        }
        match context.config.source_kind(&path, &context.base_dir)? {
            Some(kind) => kind,
            None => return Ok(None),
        }
    } else {
        // A non-file buffer has no real path: like stdin without `--stdin-filename`, disable
        // every path-based filter and lint it as YAML.
        context.config.disable_path_based_rule_ignores();
        SourceKind::Yaml
    };
    Ok(Some(Target {
        path,
        context,
        kind,
    }))
}
