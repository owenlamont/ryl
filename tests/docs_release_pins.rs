//! Every ryl-action, ryl-pre-commit and `uvx ryl@` example in the README, the docs and the
//! agent skill pins the release being built, since both repos' tags mirror ryl releases.

use std::fs;
use std::path::{Path, PathBuf};

const PINS: [&str; 4] = ["owenlamont/ryl-action@v", "rev: v", "rev = \"v", "uvx ryl@"];

fn markdown_and_text(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            markdown_and_text(&path, found);
        } else if path
            .extension()
            .is_some_and(|ext| ext == "md" || ext == "txt")
        {
            found.push(path);
        }
    }
}

#[test]
fn release_pins_match_the_crate_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // docs/ is not packaged in the published crate.
    if !root.join("docs").is_dir() {
        return;
    }
    let mut files = vec![root.join("README.md"), root.join("skills/ryl/SKILL.md")];
    markdown_and_text(&root.join("docs"), &mut files);
    let texts: Vec<_> = files
        .iter()
        .map(|file| (file, fs::read_to_string(file).unwrap()))
        .collect();
    for pin in PINS {
        let mut found = 0;
        for (file, text) in &texts {
            for (at, _) in text.match_indices(pin) {
                let version: String = text[at + pin.len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '.')
                    .collect();
                assert_eq!(
                    version.trim_end_matches('.'),
                    env!("CARGO_PKG_VERSION"),
                    "{} has a stale `{pin}{version}`",
                    file.display()
                );
                found += 1;
            }
        }
        assert!(found > 0, "no `{pin}` found to check");
    }
}
