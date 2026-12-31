use ryl::rules::document_end::{self, Config, FORBIDDEN_MESSAGE, MISSING_MESSAGE};

#[test]
fn malformed_next_document_keeps_partial_marker_findings_and_fixes() {
    let input = "first: value\n---\n[";
    let cfg = Config::new(true);
    let hits = document_end::check(input, &cfg);
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].line, hits[0].column), (2, 1));
    assert_eq!(
        document_end::fix(input, &cfg),
        Some("first: value\n...\n---\n[".to_string())
    );
    let start = ryl::rules::document_start::Config::new(true);
    let hits = ryl::rules::document_start::check(input, &start);
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].line, hits[0].column), (1, 1));
    assert_eq!(
        ryl::rules::document_start::fix(input, &start),
        Some("---\nfirst: value\n---\n[".to_string())
    );
}

#[test]
fn detects_end_marker_after_multibyte_comment() {
    let cfg = Config::new(true);
    let input = "# —\n---\nfoo: bar\n...\n";
    let hits = document_end::check(input, &cfg);
    assert!(
        hits.is_empty(),
        "end marker after a multibyte comment must be detected: {hits:?}"
    );
}

#[test]
fn reports_missing_marker_at_stream_end() {
    let cfg = Config::new(true);
    let input = "---\nwithout:\n  document: end\n";
    let hits = document_end::check(input, &cfg);
    assert_eq!(hits.len(), 1, "expected a violation: {hits:?}");
    let hit = &hits[0];
    assert_eq!(hit.line, 3);
    assert_eq!(hit.column, 1);
    assert_eq!(hit.message, MISSING_MESSAGE);
}

#[test]
fn reports_missing_marker_between_documents() {
    let cfg = Config::new(true);
    let input = "---\nfirst: document\n---\nsecond: document\n";
    let hits = document_end::check(input, &cfg);
    assert_eq!(hits.len(), 2, "expected two violations: {hits:?}");
    assert_eq!(hits[0].line, 3);
    assert_eq!(hits[0].column, 1);
    assert_eq!(hits[0].message, MISSING_MESSAGE);
    assert_eq!(hits[1].line, 4);
    assert_eq!(hits[1].column, 1);
    assert_eq!(hits[1].message, MISSING_MESSAGE);
}

#[test]
fn explicit_marker_satisfies_requirement() {
    let cfg = Config::new(true);
    let input = "---\nwith:\n  document: end\n...\n";
    let hits = document_end::check(input, &cfg);
    assert!(hits.is_empty(), "explicit marker should pass: {hits:?}");
}

#[test]
fn forbidding_marker_flags_explicit_marker() {
    let cfg = Config::new(false);
    let input = "---\nwith:\n  document: end\n...\n";
    let hits = document_end::check(input, &cfg);
    assert_eq!(hits.len(), 1, "expected a violation: {hits:?}");
    let hit = &hits[0];
    assert_eq!(hit.line, 4);
    assert_eq!(hit.column, 1);
    assert_eq!(hit.message, FORBIDDEN_MESSAGE);
}

#[test]
fn forbidding_marker_flags_a_marker_that_ends_no_document() {
    let cfg = Config::new(false);
    for (input, lines) in [
        ("a: 1\n...\n\n...\n", vec![2, 4]),
        ("...\na: 1\n", vec![1]),
        ("# note\n...\n---\na: 1\n", vec![2]),
    ] {
        let hits: Vec<_> = document_end::check(input, &cfg)
            .into_iter()
            .map(|hit| (hit.line, hit.column, hit.message))
            .collect();
        let expected: Vec<_> = lines
            .into_iter()
            .map(|line| (line, 1, FORBIDDEN_MESSAGE.to_string()))
            .collect();
        assert_eq!(hits, expected, "{input:?}");
    }
}

#[test]
fn forbidding_marker_allows_absent_marker() {
    let cfg = Config::new(false);
    let input = "---\nwith:\n  document: end\n";
    let hits = document_end::check(input, &cfg);
    assert!(
        hits.is_empty(),
        "missing marker allowed when forbidden: {hits:?}"
    );
}

#[test]
fn empty_stream_has_no_diagnostics() {
    let cfg = Config::new(true);
    let hits = document_end::check("", &cfg);
    assert!(hits.is_empty(), "empty stream should not warn: {hits:?}");
}

#[test]
fn explicit_marker_with_trailing_spaces_is_still_detected() {
    let cfg = Config::new(false);
    let input = "---\nwith:\n  document: end\n...   \n";
    let hits = document_end::check(input, &cfg);
    assert_eq!(
        hits.len(),
        1,
        "expected forbidden marker violation: {hits:?}"
    );
    let hit = &hits[0];
    assert_eq!(hit.line, 4);
    assert_eq!(hit.column, 1);
    assert_eq!(hit.message, FORBIDDEN_MESSAGE);
}

#[test]
fn marker_with_leading_indent_is_allowed() {
    let cfg = Config::new(true);
    let input = "---\nwith:\n  document: end\n  ...\n";
    let hits = document_end::check(input, &cfg);
    assert!(
        hits.is_empty(),
        "indented marker should satisfy requirement: {hits:?}"
    );
}

#[test]
fn marker_with_inline_comment_is_allowed() {
    let cfg = Config::new(true);
    let input = "---\nwith:\n  document: end\n... # done\n";
    let hits = document_end::check(input, &cfg);
    assert!(
        hits.is_empty(),
        "marker followed by comment should satisfy requirement: {hits:?}"
    );
}
