use lsp_types::{Diagnostic, DiagnosticSeverity, Position, Range};

use crate::lsp::encoding::{self, PositionEncoding};
use crate::lsp::schema_preparation;

pub(super) fn schema_error_diagnostics(
    text: &str,
    error: &schema_preparation::ConfigError,
    config: &crate::config::YamlLintConfig,
    encoding: PositionEncoding,
) -> Vec<Diagnostic> {
    let lines = crate::rules::support::line_syntax::line_contents(text);
    config_error_diagnostics_with_origins(error)
        .into_iter()
        .map(|(mut diagnostic, origin)| {
            let declaration =
                origin
                    .zip(config.schema_request())
                    .and_then(|(origin, request)| {
                        request.declarations.iter().find(|declaration| {
                            declaration
                                .value
                                .as_deref()
                                .and_then(|value| url::Url::parse(value).ok())
                                .is_some_and(|url| {
                                    url.origin().ascii_serialization() == origin
                                })
                        })
                    });
            let (line, column) =
                declaration.map_or(error.position, |d| (d.line, d.column));
            diagnostic.range = encoding::problem_range(
                &lines,
                line,
                column + usize::from(line == 1 && text.starts_with('\u{feff}')),
                encoding,
            );
            diagnostic
        })
        .collect()
}

/// The user-facing message for a config-discovery failure (push and pull paths share it).
pub(super) fn config_error_text(error: &str) -> String {
    format!(
        "ryl: configuration error, linting is off: {}",
        crate::rules::schema::net::redact_message(error)
    )
}

pub(super) fn config_error_diagnostics(
    error: &schema_preparation::ConfigError,
) -> Vec<Diagnostic> {
    config_error_diagnostics_with_origins(error)
        .into_iter()
        .map(|(diagnostic, _)| diagnostic)
        .collect()
}

fn config_error_diagnostics_with_origins(
    error: &schema_preparation::ConfigError,
) -> Vec<(Diagnostic, Option<&str>)> {
    use schema_preparation::{ErrorDetail, origin_message};
    match &error.detail {
        ErrorDetail::Message(message) => vec![(config_error_diagnostic(message), None)],
        ErrorDetail::Ungranted {
            origins,
            offline_allowlist,
        } => origins
            .iter()
            .map(|origin| {
                (
                    config_error_diagnostic(&origin_message(
                        origin,
                        offline_allowlist.as_deref(),
                    )),
                    Some(origin.as_str()),
                )
            })
            .collect(),
    }
}

pub(super) fn config_error_diagnostic(error: &str) -> Diagnostic {
    Diagnostic {
        range: Range {
            start: Position::new(0, 0),
            end: Position::new(0, 0),
        },
        severity: Some(DiagnosticSeverity::ERROR),
        source: Some("ryl".to_string()),
        message: config_error_text(error),
        ..Default::default()
    }
}
