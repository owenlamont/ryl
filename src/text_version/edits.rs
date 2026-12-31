use crate::format::layout::overlong_key_edits;
use crate::rules::support::span_utils::{BytePos, apply_replacements};
use crate::text_version::{Analysis, TextVersion};

pub(crate) type Edit = (BytePos, BytePos, String);

pub(crate) fn render(buffer: &str, edits: Vec<Edit>) -> Option<String> {
    (!edits.is_empty()).then(|| apply_replacements(buffer, edits))
}

/// Applies `edits`, except each one that would make an implicit key too long.
pub(crate) fn respell(input: Analysis<'_>, mut edits: Vec<Edit>) -> Option<String> {
    let refused = overlong_key_edits(input, edits.iter());
    edits.retain(|(start, _, _)| !refused.contains(start));
    render(input.text(), edits)
}

/// Applies the edits a rule plans for `buffer`; `None` when it plans none.
pub(crate) fn fix(
    buffer: &str,
    plan: impl FnOnce(Analysis<'_>) -> Vec<Edit>,
) -> Option<String> {
    let version = TextVersion::new(buffer);
    render(buffer, plan(version.analysis()))
}
