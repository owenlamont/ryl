use crate::rules::support::span_utils::{BytePos, apply_replacements};
use crate::text_version::{Analysis, TextVersion};

pub(crate) type Edit = (BytePos, BytePos, String);

pub(crate) fn render(buffer: &str, edits: Vec<Edit>) -> Option<String> {
    (!edits.is_empty()).then(|| apply_replacements(buffer, edits))
}

/// Applies the edits a rule plans for `buffer`; `None` when it plans none.
pub(crate) fn fix(
    buffer: &str,
    plan: impl FnOnce(Analysis<'_>) -> Vec<Edit>,
) -> Option<String> {
    let version = TextVersion::new(buffer);
    render(buffer, plan(version.analysis()))
}
