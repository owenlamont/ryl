//! Each labelled example on a rule page does what its heading says: Allowed draws no
//! finding, Reported draws one or more from that rule alone, and After is what the
//! heading's command makes of the last Reported example. A console block that starts with
//! `$ cat` is a Reported example too.
//!
//! The config is the options in the heading's code spans, else the closest TOML block
//! above; After without options takes its Reported example's config.

use std::fs;
use std::path::Path;

use tempfile::tempdir;

use crate::common::cli::{run, ryl};
use crate::docs_config_examples::{Block, Marker, collect_markdown, extract_blocks};

const MINIMUM_EXAMPLES: usize = 108;
/// The file `sequence-ordering`'s example config selects.
const FILE_NAME: &str = "cspell.yaml";

fn heading_config(rule: &str, heading: &str) -> Result<Option<String>, String> {
    let spans = heading.split('`').skip(1).step_by(2);
    let options: Vec<_> = spans
        .filter(|span| !span.starts_with("ryl "))
        .map(|option| match option.starts_with("target-version") {
            true => format!("{option}\n"),
            false => format!("lint.rules.{rule}.{option}\n"),
        })
        .collect();
    if options.is_empty() && heading.contains([':', '=']) {
        return Err("cannot read the options in the heading".to_string());
    }
    Ok((!options.is_empty()).then(|| options.concat()))
}

/// Run `ryl <command>`: the findings it prints, and the file's text after it.
fn run_on(source: &str, config: &str, command: &str) -> (String, String) {
    let dir = tempdir().unwrap();
    let file = dir.path().join(FILE_NAME);
    fs::write(dir.path().join(".ryl.toml"), config).unwrap();
    fs::write(&file, source).unwrap();
    let mut cmd = ryl(dir.path());
    cmd.current_dir(dir.path()).args(command.split(' '));
    let (_, _, stderr) = run(cmd.args(["--no-cache", FILE_NAME]));
    (stderr, fs::read_to_string(&file).unwrap())
}

/// Check one example; `reported` holds the last Reported example's source and config.
fn check(
    rule: &str,
    block: &Block,
    page_config: &str,
    reported: &mut (String, String),
) -> Result<(), String> {
    let mut text = block.content.replace('·', " ").replace("<LS>", "\u{2028}");
    let mut heading = block.heading.splitn(3, ' ').last().unwrap_or_default();
    if let Some((_, shown)) =
        text.strip_prefix("$ cat ").and_then(|s| s.split_once('\n'))
    {
        text = shown.split("$ ryl ").next().unwrap().to_string();
        heading = "Reported";
    }
    let (label, command) = match heading.split_once(" `ryl ") {
        Some((label, rest)) => (label, rest.split('`').next().unwrap()),
        None => (
            heading.split(' ').next().unwrap(),
            "check --output-format parsable",
        ),
    };
    let (source, config) = match label {
        "After" => reported.clone(),
        _ => (text.clone(), page_config.to_string()),
    };
    let config = heading_config(rule, heading)?.unwrap_or(config);
    let (stderr, written) = run_on(&source, &config, command);
    let suffix = format!("({rule})");
    let passed = match label {
        "Allowed" => stderr.is_empty(),
        "Reported" => {
            *reported = (source, config);
            !stderr.is_empty() && stderr.lines().all(|line| line.ends_with(&suffix))
        }
        "After" => written == text,
        _ => return Err("the label is not Allowed, Reported or After".to_string()),
    };
    passed.ok_or(format!("ryl left {written:?} and printed {stderr:?}"))
}

#[test]
fn rule_page_examples_do_what_their_headings_say() {
    let rules = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/rules");
    // docs/ is excluded from the packaged crate; skip there rather than fail.
    if !rules.is_dir() {
        return;
    }
    let (mut pages, mut count, mut failures) = (Vec::new(), 0, Vec::new());
    collect_markdown(&rules, &mut pages);
    for page in pages {
        let rule = page.file_stem().unwrap().to_str().unwrap();
        let mut config = format!("[lint.rules.{rule}]\n");
        let mut reported = (String::new(), String::new());
        for block in extract_blocks(&fs::read_to_string(&page).unwrap()) {
            let example = block.lang == "yaml" && block.heading.starts_with("###")
                || block.content.starts_with("$ cat ");
            if block.lang == "toml" {
                config = block.content;
            } else if example && block.marker != Marker::Skip {
                count += 1;
                if let Err(error) = check(rule, &block, &config, &mut reported) {
                    let (line, heading) = (block.line, block.heading);
                    failures.push(format!("{rule}.md:{line}: {heading}: {error}"));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(count >= MINIMUM_EXAMPLES, "found only {count} examples");
}
