//! The `ryl server` language server: a synchronous protocol adapter over ryl's lint/fix
//! engine, built on `lsp-server` + `lsp-types`. Malformed client input (a bad
//! `initialize`, an unknown request) is handled gracefully rather than panicking; the two
//! `expect`s are on serialising ryl's own capabilities and on a channel whose sender the
//! receiving loop owns, neither of which can fail.

pub mod actions;
pub mod analysis;
mod capabilities;
mod completion;
mod config_errors;
pub mod encoding;
pub mod hover;
pub mod rename;
mod requests;
mod schema_position;
#[doc(hidden)]
pub mod schema_preparation;
mod settings;
mod target;
mod workspace_diagnostic;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crossbeam_channel::{Receiver, Sender, select, unbounded};
use lsp_server::{
    Connection, ErrorCode, Message, Notification, Request, RequestId, Response,
};
use lsp_types::{
    CancelParams, Diagnostic, DiagnosticRegistrationOptions,
    DidChangeConfigurationParams, DidChangeTextDocumentParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, InitializeParams,
    InitializeResult, MessageType, NumberOrString, PublishDiagnosticsParams,
    Registration, RegistrationParams, ServerInfo, ShowMessageParams, Unregistration,
    UnregistrationParams, Uri,
};

use crate::config::ConfigContext;
use crate::lsp::capabilities::{
    Delivery, WATCHED_CONFIG_NAMES, client_supports_diagnostic_refresh,
    client_supports_watch_registration, config_watchers, diagnostic_delivery,
    diagnostic_options, server_capabilities, workspace_roots,
};
use crate::lsp::config_errors::{config_error_diagnostics, config_error_text};
use crate::lsp::encoding::{PositionEncoding, negotiate, offset_at, uri_to_path};
use crate::lsp::target::Target;
use crate::lsp::workspace_diagnostic::{Pull, ScanResult, Worker};

pub use settings::Settings;
pub use workspace_diagnostic::{
    OpenText, PreviousIds, ReportSink, ScanOutcome, previous_by_path, workspace_scan,
};

/// How a session ended, mapped to a process exit code by [`run`]. Per the LSP spec an
/// `exit` without a prior `shutdown` is abnormal (exit 1); every other ending is exit 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionOutcome {
    Clean,
    Abnormal,
}

/// Run the language server over stdio, returning the process exit code.
///
/// # Panics
/// Only if the stdio reader/writer threads fail to join, which a working transport never
/// triggers.
pub fn run() -> ExitCode {
    let (connection, io_threads) = Connection::stdio();
    let outcome = serve(&connection);
    // Drop the connection so the outgoing channel closes; else the stdio writer thread
    // never finishes and `io_threads.join()` hangs.
    drop(connection);
    io_threads
        .join()
        .expect("LSP stdio reader/writer threads should join cleanly");
    match outcome {
        SessionOutcome::Clean => ExitCode::SUCCESS,
        SessionOutcome::Abnormal => ExitCode::from(1),
    }
}

/// Drive the protocol over an established connection: the `initialize` handshake then the
/// message loop. Works over any [`Connection`] (`run` wires stdio, tests use
/// `Connection::memory()`); the caller must drop the connection after this returns so the
/// stdio writer thread can finish (see [`run`]).
///
/// # Panics
/// Only if serialising ryl's own server capabilities fails, which cannot happen.
#[must_use]
pub fn serve(connection: &Connection) -> SessionOutcome {
    serve_with_schema_env(
        connection,
        Arc::new(crate::config::SystemEnv),
        schema_preparation::Limits::default(),
    )
}

/// # Panics
/// Only if server capabilities cannot serialize.
#[doc(hidden)]
#[must_use]
pub fn serve_with_schema_env(
    connection: &Connection,
    env: Arc<dyn crate::config::Env + Send + Sync>,
    limits: schema_preparation::Limits,
) -> SessionOutcome {
    // The initialize request is client-controlled, so a malformed one ends the session
    // cleanly rather than panicking.
    let Ok((id, raw_params)) = connection.initialize_start() else {
        return SessionOutcome::Clean;
    };
    // Read before `from_value` consumes `raw_params`: this capability lives at a JSON key
    // `lsp-types` cannot reach (see `client_supports_diagnostic_refresh`).
    let supports_diagnostic_refresh = client_supports_diagnostic_refresh(&raw_params);
    let params: InitializeParams = match serde_json::from_value(raw_params) {
        Ok(params) => params,
        Err(error) => {
            // Reject the handshake, then drain until the client ends the session: returning
            // here would leave a stdio client's reader thread blocked, hanging the join.
            send(
                connection,
                Message::Response(Response::new_err(
                    id,
                    ErrorCode::InvalidParams as i32,
                    format!("invalid initialize params: {error}"),
                )),
            );
            return drain_until_session_end(connection);
        }
    };
    let encoding = negotiate(
        params
            .capabilities
            .general
            .as_ref()
            .and_then(|general| general.position_encodings.as_deref()),
    );
    let delivery = diagnostic_delivery(&params);
    let result = InitializeResult {
        capabilities: server_capabilities(encoding, delivery),
        server_info: Some(ServerInfo {
            name: "ryl".to_string(),
            version: Some(env!("CARGO_PKG_VERSION").to_string()),
        }),
    };
    // `to_value` of our own capabilities cannot fail; a transport error finishing the
    // handshake just means the client is gone, so the loop below ends at once.
    let result =
        serde_json::to_value(result).expect("server capabilities always serialize");
    let _ = connection.initialize_finish(id, result);

    let (mut settings, settings_warnings) =
        Settings::from_options(params.initialization_options.as_ref());

    // `initialize_finish` blocks until the client's `initialized` arrives, so registering a
    // capability now respects the LSP ordering (not sent before `initialized`). Only when
    // the client supports dynamic registration; older clients get no auto-reload.
    if client_supports_watch_registration(&params) {
        send(
            connection,
            Message::Request(Request::new(
                RequestId::from("ryl-register-watchers".to_owned()),
                "client/registerCapability".to_owned(),
                config_watchers(settings.config_file.as_deref()),
            )),
        );
    }

    let (scan_tx, scan_rx) = unbounded();
    settings.schema = Some(Arc::new(schema_preparation::Session {
        generation: std::sync::atomic::AtomicU64::new(0),
        env,
        limits,
        events: scan_tx.clone(),
        service: std::sync::OnceLock::new(),
        dependencies: std::sync::OnceLock::new(),
        revisions: std::sync::OnceLock::new(),
        lookups: std::sync::Mutex::default(),
    }));
    let mut server = Server {
        encoding,
        roots: workspace_roots(&params),
        supports_document_changes: params
            .capabilities
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.workspace_edit.as_ref())
            .and_then(|workspace_edit| workspace_edit.document_changes)
            .unwrap_or(false),
        delivery,
        supports_diagnostic_refresh,
        next_request_id: 0,
        settings,
        documents: HashMap::new(),
        reported_messages: HashSet::new(),
        workers: Vec::new(),
        pull: None,
        closed: HashSet::new(),
        revision: 0,
        schema_config_diagnostics: HashMap::new(),
        supports_watch_registration: client_supports_watch_registration(&params),
        schema_watches: BTreeSet::new(),
        scan_tx,
        scan_rx,
    };
    if delivery == Delivery::RegisteredPull {
        server.register_diagnostics(connection);
    }
    server.report_config_notices(connection, &settings_warnings);
    server.message_loop(connection)
}

const DIAGNOSTIC_REGISTRATION_ID: &str = "ryl-diagnostics";

/// An open document. `version` is stamped into edits so a client can drop one whose buffer
/// moved on before it was applied.
struct Document {
    uri: Uri,
    version: i32,
    text: String,
    schema_target: Option<Target>,
    diagnostics: Vec<Diagnostic>,
}

struct Server {
    supports_watch_registration: bool,
    schema_watches: BTreeSet<PathBuf>,
    encoding: PositionEncoding,
    /// All client folders, for anchoring config discovery of untitled URIs and enumerating
    /// files in a `workspace/diagnostic` pull. Empty when the client sent no folders.
    roots: Vec<PathBuf>,
    supports_document_changes: bool,
    /// Push or pull, so a pull client gets diagnostics once, not twice (see
    /// [`diagnostic_delivery`]).
    delivery: Delivery,
    supports_diagnostic_refresh: bool,
    /// Each server-to-client request needs a distinct id (JSON-RPC forbids reusing one for
    /// an outstanding request, and config changes can fire several in a row).
    next_request_id: i32,
    settings: Settings,
    documents: HashMap<String, Document>,
    /// Config errors and warnings already surfaced via `window/showMessage`, so each is
    /// reported once rather than on every file/keystroke.
    reported_messages: HashSet<String>,
    /// In-flight `workspace/diagnostic` scans, each on its own thread so the repo walk
    /// never blocks the message loop.
    workers: Vec<Worker>,
    /// The client's outstanding `workspace/diagnostic` pull; at most one, since the client
    /// sends the next only once this is answered.
    pull: Option<Pull>,
    /// Files a static pull client closed in `openFilesOnly` mode, cleared by the next
    /// answered workspace pull: `vscode-languageclient` makes its last document pull
    /// before `didClose` and then keeps that report until a workspace one replaces it.
    closed: HashSet<PathBuf>,
    /// Bumped by every notification that can change a lint, marking older scans stale.
    revision: u64,
    /// Scans report back here rather than answering, so the hold-or-respond decision is
    /// made where the session state lives.
    scan_tx: Sender<Event>,
    scan_rx: Receiver<Event>,
    schema_config_diagnostics: HashMap<String, lsp_types::Uri>,
}

enum Event {
    Scan(ScanResult),
    Schema,
    SchemaGrant {
        origin: String,
        result: Result<(), String>,
    },
}

impl Server {
    fn message_loop(mut self, connection: &Connection) -> SessionOutcome {
        let outcome = self.run_loop(connection);
        // Else a suspended pull is never answered, hanging a client that waits on it.
        self.cancel_pull(connection);
        if let Some(service) = self.schema_service() {
            service.shutdown();
        }
        // Cancel and join in-flight scans so no thread outlives the session (each checks its
        // flag between files, so this returns promptly).
        for worker in self.workers.drain(..) {
            worker.cancel.store(true, Ordering::Relaxed);
            let _ = worker.handle.join();
        }
        outcome
    }

    /// Wait on the client and on finished scans at once, so a report is decided on the
    /// thread that owns the session state.
    fn run_loop(&mut self, connection: &Connection) -> SessionOutcome {
        let scans = self.scan_rx.clone();
        loop {
            select! {
                recv(connection.receiver) -> message => {
                    // Connection dropped without a shutdown/exit: a normal end.
                    let Ok(message) = message else {
                        return SessionOutcome::Clean;
                    };
                    match message {
                        Message::Request(request) => {
                            // `Ok(true)` is a clean shutdown; an `Err` means the client
                            // vanished mid-handshake. Either way the session is over.
                            if connection.handle_shutdown(&request).unwrap_or(true) {
                                return SessionOutcome::Clean;
                            }
                            self.handle_request(connection, request);
                        }
                        Message::Notification(notification) => {
                            // A bare `exit` (spec-allowed without a prior `shutdown`) is an
                            // abnormal exit; the normal sequence is consumed above.
                            if notification.method == "exit" {
                                return SessionOutcome::Abnormal;
                            }
                            self.handle_notification(connection, notification);
                        }
                        Message::Response(_) => {},
                    }
                }
                recv(scans) -> result => {
                    // `scan_tx` is a field of `self`, so it outlives this loop.
                    let result = result.expect("the scan channel outlives the loop");
                    match result {
                        Event::Scan(result) => self.finish_scan(connection, result),
                        Event::Schema => self.schema_ready(connection),
                        Event::SchemaGrant { origin, result } => {
                            if let Err(error) = result {
                                self.report_config_error(connection, &error);
                            }
                            self.schema_service().expect("grant has a schema service").allow(&origin);
                        }
                    }
                }
            }
            self.sync_schema_watchers(connection);
        }
    }

    fn handle_notification(
        &mut self,
        connection: &Connection,
        notification: Notification,
    ) {
        let Notification { method, params } = notification;
        match method.as_str() {
            "textDocument/didOpen"
                if let Some(params) = parse::<DidOpenTextDocumentParams>(&params) =>
            {
                let document = params.text_document;
                if let Some(path) = uri_to_path(document.uri.as_str()) {
                    self.closed.remove(&path);
                }
                self.update(connection, document.uri, document.version, document.text);
                self.wake(connection);
            }
            "textDocument/didChange"
                if let Some(params) = parse::<DidChangeTextDocumentParams>(&params) =>
            {
                self.apply_changes(connection, params);
                self.wake(connection);
            }
            "textDocument/didClose"
                if let Some(params) = parse::<DidCloseTextDocumentParams>(&params) =>
            {
                let uri = params.text_document.uri;
                self.documents.remove(uri.as_str());
                self.close_schema_document(uri.as_str());
                if self.delivery == Delivery::Pull
                    && !self.settings.reports_workspace()
                    && let Some(path) = uri_to_path(uri.as_str())
                {
                    self.closed.insert(path);
                }
                self.push(connection, uri, None, Vec::new());
                self.wake(connection);
            }
            "workspace/didChangeWatchedFiles" => {
                self.watched_files_changed(connection, &params);
            }
            "workspace/didChangeConfiguration"
                if let Some(params) =
                    parse::<DidChangeConfigurationParams>(&params) =>
            {
                let (settings, warnings) =
                    Settings::from_options(Some(&params.settings));
                let mode_changed =
                    settings.diagnostic_mode != self.settings.diagnostic_mode;
                if self.supports_watch_registration
                    && settings.config_file != self.settings.config_file
                {
                    self.client_request(
                        connection,
                        "client/unregisterCapability",
                        UnregistrationParams {
                            unregisterations: vec![Unregistration {
                                id: "ryl-watch-config".to_owned(),
                                method: "workspace/didChangeWatchedFiles".to_owned(),
                            }],
                        },
                    );
                    self.client_request(
                        connection,
                        "client/registerCapability",
                        config_watchers(settings.config_file.as_deref()),
                    );
                }
                let schema = self.settings.schema.clone();
                self.settings = settings;
                self.settings.schema = schema;
                if self.delivery == Delivery::RegisteredPull && mode_changed {
                    self.client_request(
                        connection,
                        "client/unregisterCapability",
                        UnregistrationParams {
                            unregisterations: vec![Unregistration {
                                id: DIAGNOSTIC_REGISTRATION_ID.to_string(),
                                method: "textDocument/diagnostic".to_string(),
                            }],
                        },
                    );
                    self.register_diagnostics(connection);
                }
                self.invalidate_schemas(connection);
                self.handle_config_change(connection);
                self.report_config_notices(connection, &warnings);
                self.wake(connection);
            }
            "$/cancelRequest"
                if let Some(params) = parse::<CancelParams>(&params)
                    && self
                        .pull
                        .as_ref()
                        .is_some_and(|pull| pull.id == request_id(params.id)) =>
            {
                self.cancel_pull(connection);
            }
            _ => {}
        }
    }

    /// Reconstruct the document from incremental (or full-replace) changes, store it, and
    /// publish fresh diagnostics. A ranged change patches the text at that range; a
    /// range-less change replaces the whole document.
    fn apply_changes(
        &mut self,
        connection: &Connection,
        params: DidChangeTextDocumentParams,
    ) {
        let uri = params.text_document.uri;
        let version = params.text_document.version;
        let mut text = self
            .documents
            .get(uri.as_str())
            .map_or_else(String::new, |document| document.text.clone());
        for change in params.content_changes {
            match change.range {
                Some(range) => {
                    let start = offset_at(&text, range.start, self.encoding);
                    let end = offset_at(&text, range.end, self.encoding);
                    // Ignore a reversed range; offsets are clamped and land on char
                    // boundaries, so the splice itself is always valid.
                    if start <= end {
                        text.replace_range(start..end, &change.text);
                    }
                }
                None => text = change.text,
            }
        }
        self.update(connection, uri, version, text);
    }

    /// Store the latest text/version for `uri`, publish fresh diagnostics, and surface a
    /// config error once if discovery fails.
    fn update(
        &mut self,
        connection: &Connection,
        uri: Uri,
        version: i32,
        text: String,
    ) {
        self.settings
            .schema
            .as_ref()
            .expect("schema session")
            .update_revision(uri.as_str(), version);
        self.documents.insert(
            uri.as_str().to_string(),
            Document {
                uri: uri.clone(),
                version,
                text,
                schema_target: None,
                diagnostics: Vec::new(),
            },
        );
        let text = &self.documents[uri.as_str()].text;
        let diagnostics = match self.diagnostics_for(uri.as_str(), text) {
            Ok((diagnostics, target)) => {
                if let Some(target) = &target {
                    self.report_config_notices(connection, &target.context.notices);
                }
                self.documents
                    .get_mut(uri.as_str())
                    .expect("stored document")
                    .schema_target = target.filter(|target| {
                    target.context.config.schema_for(&target.path).is_some()
                        || target.context.config.selects_document_schemas()
                });
                diagnostics
            }
            Err(error) => {
                let message = error.to_string();
                self.report_config_error(connection, &message);
                if message.contains("schema") {
                    config_error_diagnostics(&error)
                } else {
                    Vec::new()
                }
            }
        };

        self.documents
            .get_mut(uri.as_str())
            .expect("stored document")
            .diagnostics
            .clone_from(&diagnostics);
        self.push(connection, uri, Some(version), diagnostics);
    }

    /// Push diagnostics, unless the client uses the pull model (a second push would
    /// double-report). The single chokepoint for the push/pull policy.
    fn push(
        &self,
        connection: &Connection,
        uri: Uri,
        version: Option<i32>,
        diagnostics: Vec<Diagnostic>,
    ) {
        if self.delivery == Delivery::Push {
            publish(connection, uri, version, diagnostics);
        }
    }

    /// React to a config or watched-file change. A push client gets a re-push of every open
    /// document; a pull client is asked to re-pull via `workspace/diagnostic/refresh` so it
    /// does not keep showing diagnostics computed under the old config. A pull client without
    /// refresh support re-pulls only on its own cadence.
    fn handle_config_change(&mut self, connection: &Connection) {
        self.reported_messages.clear();
        self.relint_open_documents(connection);
        if self.delivery != Delivery::Push && self.supports_diagnostic_refresh {
            // `Value::Null` is the spec-correct no-params shape: `lsp_server::Request`
            // omits a null `params` from the wire entirely.
            self.client_request(
                connection,
                "workspace/diagnostic/refresh",
                serde_json::Value::Null,
            );
        }
    }

    /// Register pull diagnostics with `workspaceDiagnostics` following `diagnosticMode`,
    /// as ty does: without it a client like VS Code never sends `workspace/diagnostic`,
    /// and clears a file's diagnostics itself on close rather than waiting for a workspace
    /// report that `openFilesOnly` would never send.
    fn register_diagnostics(&mut self, connection: &Connection) {
        let options = DiagnosticRegistrationOptions {
            diagnostic_options: diagnostic_options(self.settings.reports_workspace()),
            ..Default::default()
        };
        self.client_request(
            connection,
            "client/registerCapability",
            RegistrationParams {
                registrations: vec![Registration {
                    id: DIAGNOSTIC_REGISTRATION_ID.to_string(),
                    method: "textDocument/diagnostic".to_string(),
                    register_options: serde_json::to_value(options).ok(),
                }],
            },
        );
    }

    /// Send a fire-and-forget request; the client's response is ignored.
    fn client_request<P: serde::Serialize>(
        &mut self,
        connection: &Connection,
        method: &str,
        params: P,
    ) {
        self.next_request_id += 1;
        send(
            connection,
            Message::Request(Request::new(
                RequestId::from(format!("ryl-request-{}", self.next_request_id)),
                method.to_string(),
                params,
            )),
        );
    }

    fn relint_open_documents(&mut self, connection: &Connection) {
        // Snapshot to avoid borrowing `documents` while `update` mutates it.
        let snapshot: Vec<(Uri, i32, String)> = self
            .documents
            .values()
            .map(|document| {
                (
                    document.uri.clone(),
                    document.version,
                    document.text.clone(),
                )
            })
            .collect();
        for (uri, version, text) in snapshot {
            self.update(connection, uri, version, text);
        }
    }

    /// Surface a config-discovery error to the user once (deduped by message).
    fn report_config_error(&mut self, connection: &Connection, error: &str) {
        self.show_message_once(
            connection,
            MessageType::ERROR,
            config_error_text(error),
        );
    }

    fn report_config_notices(&mut self, connection: &Connection, notices: &[String]) {
        for notice in notices {
            self.show_message_once(connection, MessageType::WARNING, notice.clone());
        }
    }

    fn show_message_once(
        &mut self,
        connection: &Connection,
        typ: MessageType,
        message: String,
    ) {
        if self.reported_messages.insert(message.clone()) {
            let params = ShowMessageParams {
                typ,
                message: crate::cli_support::sanitize_owned(message),
            };
            send(
                connection,
                Message::Notification(Notification::new(
                    "window/showMessage".to_string(),
                    params,
                )),
            );
        }
    }

    fn report_format_conflicts(
        &mut self,
        connection: &Connection,
        context: &ConfigContext,
    ) {
        self.report_config_notices(
            connection,
            &crate::format::conflicts(&context.config),
        );
    }

    fn is_config_uri(&self, uri: &str) -> bool {
        let Some(path) = uri_to_path(uri) else {
            return false;
        };
        self.settings.config_file.as_ref().is_some_and(|config| {
            crate::config::paths_equal(
                config,
                &path,
                crate::config::CASE_INSENSITIVE_PATHS,
            )
        }) || crate::config::path_has_name(
            &path,
            &WATCHED_CONFIG_NAMES,
            crate::config::CASE_INSENSITIVE_PATHS,
        )
    }
}

fn request_id(id: NumberOrString) -> RequestId {
    match id {
        NumberOrString::Number(number) => RequestId::from(number),
        NumberOrString::String(text) => RequestId::from(text),
    }
}

/// After a rejected handshake, ignore every message until the client ends the session,
/// keeping the stdio reader draining so `run`'s join unwinds instead of blocking.
fn drain_until_session_end(connection: &Connection) -> SessionOutcome {
    for message in &connection.receiver {
        if let Message::Notification(notification) = message
            && notification.method == "exit"
        {
            return SessionOutcome::Abnormal;
        }
    }
    SessionOutcome::Clean
}

fn parse<P: serde::de::DeserializeOwned>(params: &serde_json::Value) -> Option<P> {
    serde_json::from_value(params.clone()).ok()
}

fn publish(
    connection: &Connection,
    uri: Uri,
    version: Option<i32>,
    diagnostics: Vec<Diagnostic>,
) {
    let params = PublishDiagnosticsParams {
        uri,
        diagnostics,
        version,
    };
    send(
        connection,
        Message::Notification(Notification::new(
            "textDocument/publishDiagnostics".to_string(),
            params,
        )),
    );
}

fn respond<R: serde::Serialize>(connection: &Connection, id: RequestId, result: R) {
    send(connection, Message::Response(Response::new_ok(id, result)));
}

fn send(connection: &Connection, message: Message) {
    // A send only fails once the client has dropped the connection; nothing to do but let
    // the loop wind down.
    let _ = connection.sender.send(message);
}
