use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use lsp_server::{Connection, ErrorCode, Message, Notification, RequestId, Response};
use lsp_types::{
    Diagnostic, FullDocumentDiagnosticReport, PreviousResultId, ProgressToken,
    UnchangedDocumentDiagnosticReport, Uri, WorkspaceDiagnosticParams,
    WorkspaceDiagnosticReport, WorkspaceDiagnosticReportPartialResult,
    WorkspaceDocumentDiagnosticReport, WorkspaceFullDocumentDiagnosticReport,
    WorkspaceUnchangedDocumentDiagnosticReport,
};
use rayon::prelude::*;

use crate::discover::gather_yaml_from_dir_cancellable;
use crate::lsp::config_errors::{config_error_diagnostics, schema_error_diagnostics};
use crate::lsp::encoding::{PositionEncoding, path_to_uri, uri_to_path};
use crate::lsp::settings::Settings;
use crate::lsp::target::{prepare_target, resolve_for_path};
use crate::lsp::{Event, Server, analysis, parse, respond, send};

pub(super) struct Worker {
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) handle: JoinHandle<()>,
}

/// A `workspace/diagnostic` request, being scanned or held open (LSP long polling).
pub(super) struct Pull {
    pub(super) id: RequestId,
    /// Replayed on every retry: the client's knowledge cannot move on while unanswered.
    previous: Vec<PreviousResultId>,
    /// Present when the client offered to receive results as they are produced.
    token: Option<ProgressToken>,
}

pub(super) struct ScanResult {
    id: RequestId,
    revision: u64,
    /// `None` when the scan was cancelled.
    scan: Option<ScanOutcome>,
}

/// Open-document text/version snapshot, keyed by path, handed to a worker so it can prefer
/// unsaved buffer content over on-disk without sharing the live document store.
pub type OpenText = HashMap<PathBuf, (String, i32)>;

impl Server {
    /// Snapshot open documents by path, so a worker can prefer unsaved buffer content over
    /// on-disk without sharing the live document store.
    fn open_snapshot(&self) -> OpenText {
        self.documents
            .iter()
            .filter_map(|(uri, document)| {
                uri_to_path(uri)
                    .map(|path| (path, (document.text.clone(), document.version)))
            })
            .collect()
    }

    /// Begin a `workspace/diagnostic` pull, closing one still outstanding (a client that
    /// did not wait) with an empty report: it was told nothing, and this supersedes it.
    pub(super) fn start_workspace_diagnostic(
        &mut self,
        connection: &Connection,
        id: RequestId,
        params: &serde_json::Value,
    ) {
        if let Some(superseded) = self.pull.take() {
            self.cancel_workers();
            let empty = WorkspaceDiagnosticReport { items: Vec::new() };
            respond(connection, superseded.id, empty);
        }
        let params = parse::<WorkspaceDiagnosticParams>(params);
        let token = params.as_ref().and_then(|params| {
            params.partial_result_params.partial_result_token.clone()
        });
        let previous = params.map_or_default(|params| params.previous_result_ids);
        let by_path = previous_by_path(&previous);
        self.pull = Some(Pull {
            id: id.clone(),
            previous,
            token: token.clone(),
        });
        self.spawn_scan(connection, id, by_path, token);
    }

    fn spawn_scan(
        &mut self,
        connection: &Connection,
        id: RequestId,
        mut previous: PreviousIds,
        token: Option<ProgressToken>,
    ) {
        // Reported as uncovered, so the walk clears each one.
        for path in &self.closed {
            previous
                .entry(path.clone())
                .or_insert_with(|| (path_to_uri(path), String::new()));
        }
        // A superseded scan's result is dropped as stale by `finish_scan`.
        self.cancel_workers();
        self.workers.retain(|worker| !worker.handle.is_finished());
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let sink = ReportSink::new(connection.sender.clone(), token);
        let results = self.scan_tx.clone();
        // Walking no roots still clears every file reported before a switch away from
        // `workspace` mode, then leaves the pull held open.
        let roots = if self.settings.reports_workspace() {
            self.roots.clone()
        } else {
            Vec::new()
        };
        let settings = self.settings.clone();
        let encoding = self.encoding;
        let open = self.open_snapshot();
        let revision = self.revision;
        let handle = thread::spawn(move || {
            let scan = workspace_scan(
                &roots, &open, &settings, encoding, &previous, &flag, sink,
            );
            let _ = results.send(Event::Scan(ScanResult { id, revision, scan }));
        });
        self.workers.push(Worker { cancel, handle });
    }

    pub(super) fn finish_scan(&mut self, connection: &Connection, result: ScanResult) {
        if let Some(scan) = &result.scan {
            let notices: Vec<String> = scan.notices.iter().cloned().collect();
            self.report_config_notices(connection, &notices);
        }
        let Some(pull) = self.pull.take() else {
            return;
        };
        match self.scan_answer(&pull, result) {
            Some(items) => {
                self.closed.clear();
                respond(connection, pull.id, WorkspaceDiagnosticReport { items });
            }
            None => self.pull = Some(pull),
        }
    }

    /// The report to answer `pull` with, or `None` to leave it outstanding. A cancelled or
    /// overtaken scan says nothing, and neither does an all-`Unchanged` report (an empty one
    /// included) — answering that would only invite the client's fixed 2 s re-pull, so it is
    /// held open and resumed by [`Self::wake`], the LSP's own suggestion for a request that
    /// "can be long running and is not bound to a specific workspace or document state".
    fn scan_answer(
        &self,
        pull: &Pull,
        result: ScanResult,
    ) -> Option<Vec<WorkspaceDocumentDiagnosticReport>> {
        if pull.id != result.id || result.revision != self.revision {
            return None;
        }
        result
            .scan
            .filter(|outcome| !outcome.says_nothing())
            .map(|outcome| outcome.items)
    }

    /// Note that something a lint depends on changed, and rescan for a pull being held
    /// open so the client hears about it now rather than on its own cadence.
    pub(super) fn wake(&mut self, connection: &Connection) {
        self.revision += 1;
        if let Some(pull) = &self.pull {
            let id = pull.id.clone();
            let previous = previous_by_path(&pull.previous);
            let token = pull.token.clone();
            self.spawn_scan(connection, id, previous, token);
        }
    }

    /// Answer the outstanding pull `RequestCancelled` and stop its scan; unanswered would
    /// hang a client that drains its outstanding requests before exiting.
    pub(super) fn cancel_pull(&mut self, connection: &Connection) {
        let Some(pull) = self.pull.take() else {
            return;
        };
        self.cancel_workers();
        self.cancel_unobserved_schemas();
        send(
            connection,
            Message::Response(Response::new_err(
                pull.id,
                ErrorCode::RequestCanceled as i32,
                "workspace diagnostic cancelled".to_string(),
            )),
        );
    }

    fn cancel_workers(&self) {
        for worker in &self.workers {
            worker.cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// The result ids the client already holds, keyed by path (see [`previous_by_path`]).
pub type PreviousIds = HashMap<PathBuf, (Uri, String)>;

/// Index the client's result ids by path: the URI it echoes back need not be
/// byte-identical to ryl's (percent-encoding and drive-letter case vary), but the path it
/// decodes to is. The URI is kept to address a file the walk has lost.
#[must_use]
pub fn previous_by_path(previous: &[PreviousResultId]) -> PreviousIds {
    previous
        .iter()
        .filter_map(|entry| {
            uri_to_path(entry.uri.as_str())
                .map(|path| (path, (entry.uri.clone(), entry.value.clone())))
        })
        .collect()
}

/// Lint one workspace file for a pull report, preferring the open buffer's text, plus
/// its config's notices. `None` skips a non-linted/ignored/unreadable file; a config
/// failure becomes an error report, not a silent omit (a pull client would read absence
/// as clean).
fn file_report(
    path: &Path,
    settings: &Settings,
    encoding: PositionEncoding,
    open: &OpenText,
    previous: &PreviousIds,
) -> (Option<WorkspaceDocumentDiagnosticReport>, Vec<String>) {
    let previous_id = previous.get(path).map(|(_, id)| id.as_str());
    let mut target = match resolve_for_path(path.to_path_buf(), true, true, settings) {
        Ok(Some(target)) => target,
        Ok(None) => return (None, Vec::new()),
        Err(error) => {
            let items = config_error_diagnostics(&error);
            return (file_pull_report(path, None, items, previous_id), Vec::new());
        }
    };
    let text_and_version = match open.get(path) {
        Some((text, version)) => Some((text.clone(), Some(i64::from(*version)))),
        None => crate::decoder::read_file(path)
            .ok()
            .map(|text| (text, None)),
    };
    let report = text_and_version.and_then(|(text, version)| {
        let items = if let Err(error) =
            prepare_target(&mut target, &text, true, (path, version), settings)
        {
            schema_error_diagnostics(&text, &error, &target.context.config, encoding)
        } else {
            analysis::diagnostics(
                &text,
                &target.path,
                &target.context.config,
                &target.context.base_dir,
                target.kind,
                encoding,
            )
        };
        file_pull_report(path, version, items, previous_id)
    });
    (report, target.context.notices)
}

/// One file's entry in a workspace pull. `None` for an untracked clean file: nothing to
/// say about it, which is what lets an idle pull suspend.
fn file_pull_report(
    path: &Path,
    version: Option<i64>,
    items: Vec<Diagnostic>,
    previous_id: Option<&str>,
) -> Option<WorkspaceDocumentDiagnosticReport> {
    let uri = path_to_uri(path);
    match analysis::result_id(&items) {
        Some(id) if previous_id == Some(id.as_str()) => {
            Some(WorkspaceDocumentDiagnosticReport::Unchanged(
                WorkspaceUnchangedDocumentDiagnosticReport {
                    uri,
                    version,
                    unchanged_document_diagnostic_report:
                        UnchangedDocumentDiagnosticReport { result_id: id },
                },
            ))
        }
        None if previous_id.is_none() => None,
        result_id => Some(workspace_report(uri, version, result_id, items)),
    }
}

/// Files linted between two cancellation checks, and the granularity at which a streaming
/// scan hands results to the client; the per-batch [`rayon`] join costs nothing beside it.
const SCAN_BATCH: usize = 64;

/// At most one `$/progress` batch this often, so findings repaint steadily.
const STREAM_INTERVAL: Duration = Duration::from_millis(50);

/// What a completed scan has to say; `streamed` commits the request to being answered.
pub struct ScanOutcome {
    pub items: Vec<WorkspaceDocumentDiagnosticReport>,
    pub streamed: bool,
    pub notices: BTreeSet<String>,
}

impl ScanOutcome {
    /// Whether the report leaves the client exactly where it was, so the pull can be held.
    #[must_use]
    pub fn says_nothing(&self) -> bool {
        !self.streamed
            && self.items.iter().all(|item| {
                matches!(item, WorkspaceDocumentDiagnosticReport::Unchanged(_))
            })
    }
}

/// Where a scan's reports go: held for the response, or — given a partial-result token —
/// streamed as `$/progress` batches as they are produced, leaving only the `Unchanged`
/// remainder to answer with, as a streamed report must not be repeated.
pub struct ReportSink {
    stream: Option<Stream>,
    held: Vec<WorkspaceDocumentDiagnosticReport>,
    streamed: bool,
}

struct Stream {
    client: Sender<Message>,
    token: ProgressToken,
    /// `None` until the first batch, which goes out at once so something paints early.
    last_flush: Option<Instant>,
    pending: Vec<WorkspaceDocumentDiagnosticReport>,
}

impl ReportSink {
    #[must_use]
    pub fn bulk() -> Self {
        Self {
            stream: None,
            held: Vec::new(),
            streamed: false,
        }
    }

    fn new(client: Sender<Message>, token: Option<ProgressToken>) -> Self {
        Self {
            stream: token.map(|token| Stream {
                client,
                token,
                last_flush: None,
                pending: Vec::new(),
            }),
            held: Vec::new(),
            streamed: false,
        }
    }

    fn push(&mut self, report: WorkspaceDocumentDiagnosticReport) {
        match (&mut self.stream, &report) {
            (Some(stream), WorkspaceDocumentDiagnosticReport::Full(_)) => {
                stream.pending.push(report);
            }
            _ => self.held.push(report),
        }
    }

    fn flush_batch(&mut self) {
        if let Some(stream) = &mut self.stream
            && !stream.pending.is_empty()
            && stream
                .last_flush
                .is_none_or(|at| at.elapsed() >= STREAM_INTERVAL)
        {
            stream.send();
            self.streamed = true;
        }
    }

    fn finish(mut self) -> ScanOutcome {
        if let Some(stream) = &mut self.stream
            && !stream.pending.is_empty()
        {
            stream.send();
            self.streamed = true;
        }
        ScanOutcome {
            items: self.held,
            streamed: self.streamed,
            notices: BTreeSet::new(),
        }
    }
}

impl Stream {
    /// A `$/progress` carrying the batch. The spec asks for a `WorkspaceDiagnosticReport`
    /// first and partial results after, but the two share a wire shape, so one form serves.
    fn send(&mut self) {
        let partial = WorkspaceDiagnosticReportPartialResult {
            items: std::mem::take(&mut self.pending),
        };
        let params = serde_json::json!({ "token": self.token, "value": partial });
        let _ = self.client.send(Message::Notification(Notification::new(
            "$/progress".to_string(),
            params,
        )));
        self.last_flush = Some(Instant::now());
    }
}

/// The `workspace/diagnostic` scan: enumerate `*.yaml`/`*.yml` under each root (git-ignore
/// honoured), de-duplicate across roots, then lint them in [`rayon`]-parallel batches routed
/// through `sink`. `None` when `cancel` is set, answering the pull `RequestCancelled`.
pub fn workspace_scan(
    roots: &[PathBuf],
    open: &OpenText,
    settings: &Settings,
    encoding: PositionEncoding,
    previous: &PreviousIds,
    cancel: &AtomicBool,
    mut sink: ReportSink,
) -> Option<ScanOutcome> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for root in roots {
        for path in gather_yaml_from_dir_cancellable(root, cancel)? {
            // De-duplicate so a file reachable from two (e.g. nested) roots is linted once.
            if seen.insert(path.clone()) {
                files.push(path);
            }
        }
    }
    let mut covered: HashSet<&PathBuf> = HashSet::new();
    let mut notices = BTreeSet::new();
    for batch in files.chunks(SCAN_BATCH) {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let reports: Vec<_> = batch
            .par_iter()
            .map(|path| (path, file_report(path, settings, encoding, open, previous)))
            .collect();
        for (path, (report, file_notices)) in reports {
            notices.extend(file_notices);
            if let Some(report) = report {
                covered.insert(path);
                sink.push(report);
            }
        }
        sink.flush_batch();
    }
    // A tracked path the walk no longer reports was deleted, renamed or newly ignored.
    for (uri, _) in previous
        .iter()
        .filter(|(path, _)| !covered.contains(path))
        .map(|(_, entry)| entry)
    {
        sink.push(workspace_report(uri.clone(), None, None, Vec::new()));
    }
    Some(ScanOutcome {
        notices,
        ..sink.finish()
    })
}

fn workspace_report(
    uri: Uri,
    version: Option<i64>,
    result_id: Option<String>,
    items: Vec<Diagnostic>,
) -> WorkspaceDocumentDiagnosticReport {
    WorkspaceDocumentDiagnosticReport::Full(WorkspaceFullDocumentDiagnosticReport {
        uri,
        version,
        full_document_diagnostic_report: FullDocumentDiagnosticReport {
            result_id,
            items,
        },
    })
}
