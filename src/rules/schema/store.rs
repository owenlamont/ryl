//! The built-in list behind `--schema-store`, which picks a schema by file name.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

#[derive(Debug)]
pub struct Entry {
    pub name: &'static str,
    /// Every address the schema needs, its own first.
    pub addresses: Vec<&'static str>,
    pub patterns: Vec<&'static str>,
}

impl Entry {
    pub(crate) fn unusable(&self, reason: &str) -> String {
        format!(
            "cannot validate: the listed schema for {} is unusable: {reason}",
            self.name
        )
    }
}

struct Store {
    entries: Vec<Entry>,
    globs: GlobSet,
    /// Each glob's entry, and whether it excludes.
    owners: Vec<(usize, bool)>,
}

static STORE: LazyLock<Store> = LazyLock::new(|| {
    let entries: Vec<_> = include_str!("store.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let mut fields = line.split('\t');
            let mut field = || fields.next().expect("a list row has three fields");
            Entry {
                name: field(),
                addresses: field().split(' ').collect(),
                patterns: fields.collect(),
            }
        })
        .collect();
    let mut globs = GlobSetBuilder::new();
    let mut owners = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        for pattern in &entry.patterns {
            let glob = pattern.trim_prefix('!');
            globs.add(
                GlobBuilder::new(glob)
                    .literal_separator(true)
                    .build()
                    .expect("the list holds valid globs"),
            );
            owners.push((index, glob.len() < pattern.len()));
        }
    }
    Store {
        entries,
        globs: globs.build().expect("the listed globs compile"),
        owners,
    }
});

#[must_use]
pub fn entries() -> &'static [Entry] {
    &STORE.entries
}

/// The entries covering `path`, which must be absolute to match on its folders.
#[must_use]
pub fn matches(path: &Path) -> Vec<&'static Entry> {
    let mut found = BTreeMap::new();
    for glob in STORE.globs.matches(path) {
        let (entry, excludes) = STORE.owners[glob];
        *found.entry(entry).or_insert(false) |= excludes;
    }
    found
        .into_iter()
        .filter(|(_, excluded)| !excluded)
        .map(|(entry, _)| &STORE.entries[entry])
        .collect()
}
