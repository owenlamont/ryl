use super::{MISSING_MESSAGE, Scan, Violation, input};

pub(super) fn scan(boundaries: impl Iterator<Item = input::Boundary>) -> Scan {
    let mut result = Scan::default();
    let mut pending = false;
    for boundary in boundaries {
        if pending {
            let line = if matches!(boundary.kind, input::Kind::StreamEnd) {
                result.unended_at_stream_end = true;
                boundary.line.saturating_sub(1).max(1)
            } else {
                result.unended_before.push(boundary.line);
                boundary.line
            };
            pending = false;
            result.violations.push(Violation {
                line,
                column: 1,
                message: MISSING_MESSAGE.to_string(),
            });
        } else if let input::Kind::End { explicit } = boundary.kind {
            pending = !explicit;
        }
    }
    result
}

pub(super) fn boundary(
    text: String,
    initial: &input::Eof<'_>,
    final_newline: bool,
) -> String {
    if final_newline && initial.unterminated() {
        text.trim_prefix(initial.ending()).to_string()
    } else {
        text
    }
}
