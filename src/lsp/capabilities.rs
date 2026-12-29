use std::path::{Path, PathBuf};

use lsp_types::{
    CodeActionProviderCapability, DiagnosticOptions, DiagnosticServerCapabilities,
    DidChangeWatchedFilesRegistrationOptions, FileSystemWatcher, GlobPattern,
    HoverProviderCapability, InitializeParams, OneOf, Registration, RegistrationParams,
    RenameOptions, ServerCapabilities, TextDocumentSyncCapability,
    TextDocumentSyncKind, WorkDoneProgressOptions,
};

use crate::lsp::encoding::{PositionEncoding, uri_to_path};

pub(super) fn server_capabilities(
    encoding: PositionEncoding,
    delivery: Delivery,
) -> ServerCapabilities {
    ServerCapabilities {
        position_encoding: Some(encoding.kind()),
        // INCREMENTAL: a change carries only the edited range; ryl re-lints the whole
        // reconstructed document regardless.
        text_document_sync: Some(TextDocumentSyncCapability::Kind(
            TextDocumentSyncKind::INCREMENTAL,
        )),
        code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
        execute_command_provider: Some(lsp_types::ExecuteCommandOptions {
            commands: vec!["ryl.allowSchemaOrigin".to_owned()],
            ..Default::default()
        }),
        document_formatting_provider: Some(OneOf::Left(true)),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        completion_provider: Some(lsp_types::CompletionOptions::default()),
        rename_provider: Some(OneOf::Right(RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        })),
        // Registered after `initialized` instead when the client allows, so the
        // workspace pull can follow `diagnosticMode` (see `Server::register_diagnostics`).
        diagnostic_provider: (delivery != Delivery::RegisteredPull)
            .then(|| DiagnosticServerCapabilities::Options(diagnostic_options(true))),
        ..Default::default()
    }
}

pub(super) fn diagnostic_options(workspace_diagnostics: bool) -> DiagnosticOptions {
    DiagnosticOptions {
        identifier: Some("ryl".to_string()),
        // Each YAML file is linted independently.
        inter_file_dependencies: false,
        workspace_diagnostics,
        ..Default::default()
    }
}

pub(super) fn client_supports_watch_registration(params: &InitializeParams) -> bool {
    params
        .capabilities
        .workspace
        .as_ref()
        .and_then(|workspace| workspace.did_change_watched_files.as_ref())
        .and_then(|watched| watched.dynamic_registration)
        .unwrap_or(false)
}

/// How diagnostics reach a client: one model only, never both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Delivery {
    Push,
    /// Pull, advertised at initialize.
    Pull,
    /// Pull, registered by `Server::register_diagnostics`.
    RegisteredPull,
}

/// A client using the LSP 3.17 pull model must *not* also get `publishDiagnostics`: a
/// client keeping the two channels in separate collections (e.g. VS Code) would list
/// every diagnostic twice.
pub(super) fn diagnostic_delivery(params: &InitializeParams) -> Delivery {
    match params
        .capabilities
        .text_document
        .as_ref()
        .and_then(|text_document| text_document.diagnostic.as_ref())
    {
        None => Delivery::Push,
        Some(diagnostic) if diagnostic.dynamic_registration == Some(true) => {
            Delivery::RegisteredPull
        }
        Some(_) => Delivery::Pull,
    }
}

/// Whether the client accepts a server-initiated `workspace/diagnostic/refresh`. Only a
/// pull client needs it: its results are gated off, so without a refresh a config change
/// would leave it showing diagnostics computed under the old config.
///
/// Read from the *raw* JSON: the spec key is the plural
/// `workspace.diagnostics.refreshSupport`, but `lsp-types` 0.97 deserializes its
/// `WorkspaceClientCapabilities::diagnostic` from the singular `workspace.diagnostic` key
/// (a known bug: tower-lsp-community/tower-lsp-server#50), so the typed field is always
/// `None` for a conforming client. The textDocument pull capability above is genuinely
/// singular per spec, so it stays on the typed path.
pub(super) fn client_supports_diagnostic_refresh(
    raw_params: &serde_json::Value,
) -> bool {
    raw_params
        .pointer("/capabilities/workspace/diagnostics/refreshSupport")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// The client's workspace roots: every `workspace_folders` path, falling back to the
/// deprecated `root_uri` (hence the scoped allow) for an older client that sends only it.
pub(super) fn workspace_roots(params: &InitializeParams) -> Vec<PathBuf> {
    if let Some(folders) = params.workspace_folders.as_ref()
        && !folders.is_empty()
    {
        return folders
            .iter()
            .filter_map(|folder| uri_to_path(folder.uri.as_str()))
            .collect();
    }
    #[allow(deprecated)]
    params
        .root_uri
        .as_ref()
        .and_then(|uri| uri_to_path(uri.as_str()))
        .into_iter()
        .collect()
}

/// The config file names ryl discovers: watched so an out-of-editor edit re-lints, and
/// reused by `Server::is_config_uri` to tell a config change from a source one.
pub(super) const WATCHED_CONFIG_NAMES: [&str; 6] = [
    "ryl.toml",
    ".ryl.toml",
    "pyproject.toml",
    ".yamllint",
    ".yamllint.yaml",
    ".yamllint.yml",
];

/// Config and YAML source edits refresh diagnostics and wake long-polling pulls.
///
/// Files pulled in via a config's `extends:` require reopening a document to refresh.
pub(super) fn config_watchers(config_file: Option<&Path>) -> RegistrationParams {
    let mut watchers = vec![
        FileSystemWatcher {
            glob_pattern: GlobPattern::String(format!(
                "**/{{{}}}",
                WATCHED_CONFIG_NAMES.join(",")
            )),
            kind: None,
        },
        // Else a pull suspended for long polling never learns of a `git checkout`.
        FileSystemWatcher {
            glob_pattern: GlobPattern::String("**/*.{yaml,yml}".to_string()),
            kind: None,
        },
    ];
    // An explicit config path may live outside the roots or use a non-standard name, which
    // the `**/` glob above would miss, so watch it directly.
    if let Some(path) = config_file.and_then(Path::to_str) {
        watchers.push(FileSystemWatcher {
            glob_pattern: GlobPattern::String(path.replace('\\', "/")),
            kind: None,
        });
    }
    let options = DidChangeWatchedFilesRegistrationOptions { watchers };
    let registration = Registration {
        id: "ryl-watch-config".to_string(),
        method: "workspace/didChangeWatchedFiles".to_string(),
        register_options: serde_json::to_value(options).ok(),
    };
    RegistrationParams {
        registrations: vec![registration],
    }
}
