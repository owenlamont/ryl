use lsp_server::{Connection, ErrorCode, Message, Request, RequestId, Response};
use lsp_types::{
    CodeActionParams, CodeActionResponse, DocumentDiagnosticParams,
    DocumentDiagnosticReport, DocumentFormattingParams, FullDocumentDiagnosticReport,
    Hover, HoverParams, PrepareRenameResponse, RelatedFullDocumentDiagnosticReport,
    RelatedUnchangedDocumentDiagnosticReport, RenameParams, TextDocumentPositionParams,
    TextEdit, UnchangedDocumentDiagnosticReport, WorkspaceEdit,
};

use crate::config::SourceKind;
use crate::fix::Rewrite;
use crate::lsp::config_errors::config_error_diagnostics;
use crate::lsp::encoding::uri_to_path;
use crate::lsp::{Server, actions, analysis, hover, parse, rename, respond, send};

impl Server {
    pub(super) fn handle_request(&mut self, connection: &Connection, request: Request) {
        let Request { id, method, params } = request;
        match method.as_str() {
            "textDocument/completion" => {
                let result = parse::<lsp_types::CompletionParams>(&params)
                    .and_then(|params| self.completion(&params.text_document_position));
                respond(connection, id, result.unwrap_or_default());
            }
            "workspace/executeCommand" => {
                let result = self.schema_command(&params);
                respond(connection, id, result);
            }
            "textDocument/codeAction" => {
                let result = parse::<CodeActionParams>(&params)
                    .and_then(|params| self.code_action(connection, &params));
                respond(connection, id, result);
            }
            "textDocument/formatting" => {
                let result = parse::<DocumentFormattingParams>(&params)
                    .and_then(|params| self.formatting(connection, &params));
                respond(connection, id, result);
            }
            "textDocument/hover" => {
                let result = parse::<HoverParams>(&params)
                    .and_then(|params| self.hover(&params));
                respond(connection, id, result);
            }
            "textDocument/prepareRename" => {
                let result = parse::<TextDocumentPositionParams>(&params)
                    .and_then(|params| self.prepare_rename(&params));
                respond(connection, id, result);
            }
            "textDocument/rename" => self.rename(connection, id, &params),
            "textDocument/diagnostic" => {
                let result = parse::<DocumentDiagnosticParams>(&params)
                    .map(|params| self.document_diagnostic(connection, &params));
                respond(connection, id, result);
            }
            "workspace/diagnostic" => {
                self.start_workspace_diagnostic(connection, id, &params);
            }
            other => {
                send(
                    connection,
                    Message::Response(Response::new_err(
                        id,
                        ErrorCode::MethodNotFound as i32,
                        format!("unhandled request: {other}"),
                    )),
                );
            }
        }
    }

    fn code_action(
        &mut self,
        connection: &Connection,
        params: &CodeActionParams,
    ) -> Option<CodeActionResponse> {
        let uri = &params.text_document.uri;
        let approval = self.schema_actions(params);
        if !approval.is_empty() {
            return Some(approval);
        }
        let target = self.resolve(uri.as_str()).ok().flatten()?;
        self.report_config_notices(connection, &target.context.notices);
        let document = self.documents.get(uri.as_str())?;
        let input = actions::Input {
            uri,
            text: &document.text,
            version: document.version,
            path: &target.path,
            cfg: &target.context.config,
            base_dir: &target.context.base_dir,
            kind: target.kind,
            enc: self.encoding,
            supports_document_changes: self.supports_document_changes,
        };
        let (result, notices) = actions::build_with_notices(&input, &params.context);
        self.report_config_notices(connection, &notices);
        if params.context.only.as_deref().is_some_and(|only| {
            crate::fix::SAFE_FIX_RULE_IDS.iter().any(|rule| {
                actions::admits(Some(only), &format!("source.fixAll.ryl.{rule}"))
            })
        }) {
            self.report_format_conflicts(connection, &target.context);
        }
        result
    }

    /// `ryl format` on the document. Like the CLI, it needs no enabled rule.
    fn formatting(
        &mut self,
        connection: &Connection,
        params: &DocumentFormattingParams,
    ) -> Option<Vec<TextEdit>> {
        let uri = params.text_document.uri.as_str();
        let (path, is_file) = self.uri_path(uri);
        let target = self.resolve_path(path, is_file, false).ok().flatten()?;
        self.report_config_notices(connection, &target.context.notices);
        self.report_format_conflicts(connection, &target.context);
        let document = self.documents.get(uri)?;
        let (edit, notices) = analysis::rewrite_edit_with_notices(
            &document.text,
            &target.path,
            &target.context.config,
            &target.context.base_dir,
            target.kind,
            self.encoding,
            Rewrite::Format,
        );
        self.report_config_notices(connection, &notices);
        Some(vec![edit?])
    }

    fn completion(
        &self,
        params: &TextDocumentPositionParams,
    ) -> Option<Vec<lsp_types::CompletionItem>> {
        let document = self.documents.get(params.text_document.uri.as_str())?;
        let target = document.schema_target.as_ref()?;
        super::completion::items(&document.text, target, params.position, self.encoding)
    }

    fn hover(&self, params: &HoverParams) -> Option<Hover> {
        let position = &params.text_document_position_params;
        let document = self.documents.get(position.text_document.uri.as_str())?;
        let schema = document.schema_target.as_ref().and_then(|target| {
            hover::schema(
                &document.text,
                &target.path,
                &target.context.config,
                target.kind,
                position.position,
                self.encoding,
            )
        });
        hover::with_schema(&document.diagnostics, position.position, schema)
    }

    fn prepare_rename(
        &self,
        params: &TextDocumentPositionParams,
    ) -> Option<PrepareRenameResponse> {
        let uri = params.text_document.uri.as_str();
        if !matches!(self.document_kind(uri), Some(SourceKind::Yaml)) {
            return None;
        }
        let document = self.documents.get(uri)?;
        rename::prepare_rename(&document.text, params.position, self.encoding)
    }

    fn rename(
        &self,
        connection: &Connection,
        id: RequestId,
        params: &serde_json::Value,
    ) {
        let null = || respond(connection, id.clone(), Option::<WorkspaceEdit>::None);
        let Some(params) = parse::<RenameParams>(params) else {
            null();
            return;
        };
        let uri = &params.text_document_position.text_document.uri;
        let Some(document) = self.documents.get(uri.as_str()) else {
            null();
            return;
        };
        if !matches!(self.document_kind(uri.as_str()), Some(SourceKind::Yaml)) {
            null();
            return;
        }
        match rename::rename_edits(
            &document.text,
            params.text_document_position.position,
            &params.new_name,
            self.encoding,
        ) {
            Ok(Some(edits)) => {
                let edit = actions::workspace_edit(
                    uri.clone(),
                    document.version,
                    edits,
                    self.supports_document_changes,
                );
                respond(connection, id, Some(edit));
            }
            Ok(None) => null(),
            // An illegal new name is a request error, per the LSP rename spec.
            Err(message) => send(
                connection,
                Message::Response(Response::new_err(
                    id,
                    ErrorCode::InvalidParams as i32,
                    message,
                )),
            ),
        }
    }

    /// The pull-diagnostic report for one document (open buffer if tracked, else disk).
    fn document_diagnostic(
        &mut self,
        connection: &Connection,
        params: &DocumentDiagnosticParams,
    ) -> DocumentDiagnosticReport {
        let uri = params.text_document.uri.as_str();
        let (items, notices) =
            self.document_text(uri)
                .map_or_else(Default::default, |text| {
                    // Surface a config failure as an error diagnostic, not an empty (clean)
                    // report, so a pull-only client is not misled into thinking the file is
                    // fine.
                    self.diagnostics_for(uri, &text).map_or_else(
                        |error| (config_error_diagnostics(&error), Vec::new()),
                        |(items, target)| {
                            (
                                items,
                                target.map_or_else(Vec::new, |target| {
                                    target.context.notices
                                }),
                            )
                        },
                    )
                });
        self.report_config_notices(connection, &notices);
        let result_id = analysis::result_id(&items);
        match &result_id {
            Some(id) if params.previous_result_id.as_ref() == Some(id) => {
                DocumentDiagnosticReport::Unchanged(
                    RelatedUnchangedDocumentDiagnosticReport {
                        related_documents: None,
                        unchanged_document_diagnostic_report:
                            UnchangedDocumentDiagnosticReport {
                                result_id: id.clone(),
                            },
                    },
                )
            }
            _ => DocumentDiagnosticReport::Full(RelatedFullDocumentDiagnosticReport {
                related_documents: None,
                full_document_diagnostic_report: FullDocumentDiagnosticReport {
                    result_id,
                    items,
                },
            }),
        }
    }

    fn document_text(&self, uri: &str) -> Option<String> {
        if let Some(document) = self.documents.get(uri) {
            return Some(document.text.clone());
        }
        let path = uri_to_path(uri)?;
        crate::decoder::read_file(&path).ok()
    }

    /// The source kind of `uri` ignoring whether any rule is enabled (rename works
    /// regardless of lint config). `None` when disabled, ignored, config fails, or the kind
    /// is not YAML/markdown.
    fn document_kind(&self, uri: &str) -> Option<SourceKind> {
        let (path, is_file) = self.uri_path(uri);
        self.resolve_path(path, is_file, false)
            .ok()
            .flatten()
            .map(|target| target.kind)
    }
}
