use ryl::bounded_read::read_regular;
use ryl::cli_support::is_symlink_or_junction;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use ryl::config::{SourceKind, YamlLintConfig};
use ryl::rules::ALL_RULE_IDS;
use ryl::{LintProblem, Severity};
use serde::{Deserialize, Serialize};

const CLEAN: &[u8] = b"clean\n";

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Far above a real batch of `CACHE_BATCH` files.
const MAX_BATCH_BYTES: usize = 64 * 1024 * 1024;

type LintEntries = HashMap<String, Vec<LintProblem>>;
/// Where a config's entries live, with the hash state every one of their names shares.
type Prefix = Option<(PathBuf, blake3::Hasher)>;

pub(crate) struct Settings {
    pub disabled: bool,
    pub directory: Option<PathBuf>,
    cwd: PathBuf,
    checked: Mutex<HashSet<PathBuf>>,
    lint_entries: Mutex<HashMap<PathBuf, Arc<LintEntries>>>,
    prefixes: Mutex<HashMap<(usize, bool, bool), Prefix>>,
    key: OnceLock<Option<[u8; 32]>>,
}

impl Settings {
    pub fn new(disabled: bool, directory: Option<PathBuf>) -> Self {
        let env_disabled = std::env::var_os("RYL_NO_CACHE")
            .is_some_and(|value| !value.is_empty() && value != "0");
        Self {
            disabled: disabled || env_disabled,
            directory: directory
                .or_else(|| std::env::var_os("RYL_CACHE_DIR").map(PathBuf::from)),
            cwd: std::env::current_dir().expect("cwd exists"),
            checked: Mutex::new(HashSet::new()),
            lint_entries: Mutex::new(HashMap::new()),
            prefixes: Mutex::new(HashMap::new()),
            key: OnceLock::new(),
        }
    }

    fn directory(
        &self,
        cfg: &YamlLintConfig,
        base_dir: &Path,
    ) -> Result<PathBuf, String> {
        let root = match (&self.directory, cfg.cache_dir()) {
            (Some(root), _) => self.cwd.join(root),
            (None, Some(root)) => cfg.writable_path(
                "cache-dir",
                self.cwd.join(base_dir).join(root),
                "`--cache-dir`",
            )?,
            (None, None) => self.cwd.join(".ryl_cache"),
        };
        Ok(root.components().collect())
    }

    fn prepare_directory(&self, root: &Path) -> Result<PathBuf, String> {
        let dir = root.join(env!("CARGO_PKG_VERSION"));
        let mut checked = self.checked.lock().expect("cache lock not poisoned");
        if checked.insert(dir.clone()) {
            for ancestor in root.ancestors().chain(std::iter::once(dir.as_path())) {
                refuse_symlink(ancestor)?;
            }
            fs::create_dir_all(&dir).map_err(|err| cache_error(&dir, &err))?;
            create_missing(&root.join(".gitignore"), b"*\n")?;
            create_missing(
                &root.join("CACHEDIR.TAG"),
                b"Signature: 8a477f597d28d172789f06886806bc55\n",
            )?;
            let probe = dir.join(format!(".probe-{}", std::process::id()));
            create_missing(&probe, b"")?;
            let _ = fs::remove_file(&probe);
        }
        Ok(dir)
    }

    /// The shared start of a config's entry names, or `None` when this user has no key to
    /// name them with.
    fn prefix(
        &self,
        cfg: &YamlLintConfig,
        base_dir: &Path,
        kind: SourceKind,
        mode: &str,
    ) -> Result<Prefix, String> {
        let root = self.directory(cfg, base_dir)?;
        let Some(key) = self.key.get_or_init(|| ryl::cache_key::load(&self.cwd)) else {
            return Ok(None);
        };
        let dir = self.prepare_directory(&root)?;
        let mut hash = blake3::Hasher::new_keyed(key);
        hash.update(env!("CARGO_PKG_VERSION").as_bytes());
        hash.update(&[0]);
        hash.update(mode.as_bytes());
        hash.update(&[0]);
        hash.update(format!("{kind:?}:{cfg:?}").as_bytes());
        hash.update(&[0]);
        hash.update(base_dir.as_os_str().as_encoded_bytes());
        hash.update(&[0]);
        if let Some(encoding) = std::env::var_os("YAMLLINT_FILE_ENCODING") {
            hash.update(&[1]);
            hash.update(encoding.as_encoded_bytes());
        } else {
            hash.update(&[0]);
        }
        Ok(Some((dir, hash)))
    }

    pub fn entry(
        &self,
        (path, resolved, kind): &ryl::cli_support::LintFile,
        mode: &str,
        document: Option<(Vec<u8>, String)>,
    ) -> Result<Option<(PathBuf, Vec<u8>)>, String> {
        if self.disabled {
            return Ok(None);
        }
        let (cfg, base_dir) = (&resolved.config, &resolved.base_dir);
        let key = (
            std::ptr::from_ref::<YamlLintConfig>(cfg) as usize,
            *kind == SourceKind::Markdown,
            mode == "format",
        );
        let mut prefixes = self.prefixes.lock().expect("cache lock not poisoned");
        let prefix = match prefixes.entry(key) {
            Entry::Occupied(entry) => entry.get().clone(),
            Entry::Vacant(entry) => entry
                .insert(self.prefix(cfg, base_dir, *kind, mode)?)
                .clone(),
        };
        drop(prefixes);
        let Some((dir, mut hash)) = prefix else {
            return Ok(None);
        };
        let (content, prepared) = match document {
            Some((bytes, prepared)) => (bytes, Some(prepared)),
            None => match fs::read(path) {
                Ok(bytes) => (bytes, None),
                Err(_) => return Ok(None),
            },
        };
        if mode == "format"
            && (path.as_os_str().to_str().is_none()
                || path.to_string_lossy().contains(char::is_control)
                || content.starts_with(&[0xef, 0xbb, 0xbf])
                || content.starts_with(&[0xff, 0xfe])
                || content.starts_with(&[0xfe, 0xff])
                || content.starts_with(&[0, 0, 0xfe, 0xff])
                || std::str::from_utf8(&content).is_err())
        {
            return Ok(None);
        }
        if let Some(prepared) = prepared {
            hash.update(prepared.as_bytes());
        }
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update(&[0]);
        hash.update(&content);
        Ok(Some((dir.join(hash.finalize().to_hex().as_str()), content)))
    }

    pub fn lint_hit(&self, path: &Path) -> Option<Vec<LintProblem>> {
        let dir = path.parent().expect("cache entry has parent");
        let name = path
            .file_name()
            .expect("cache entry has name")
            .to_str()
            .expect("cache entry name is ASCII");
        let entries = {
            let mut loaded = self.lint_entries.lock().expect("cache lock not poisoned");
            Arc::clone(
                loaded
                    .entry(dir.to_path_buf())
                    .or_insert_with(|| Arc::new(self.load_lint_entries(dir))),
            )
        };
        entries.get(name).cloned()
    }

    /// A batch's file name proves this user wrote its bytes, so check it before decoding:
    /// a few stored bytes can decode to many in memory.
    fn batch_name(&self, bytes: &[u8]) -> String {
        let key = self.key.get().and_then(Option::as_ref);
        let mut hash = blake3::Hasher::new_keyed(key.expect("a batch needs a key"));
        hash.update(b"batch\0");
        hash.update(bytes);
        format!("lint-{}.postcard", hash.finalize().to_hex())
    }

    fn load_lint_entries(&self, dir: &Path) -> LintEntries {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|file| file.file_name().to_string_lossy().starts_with("lint-"))
            .filter_map(|file| {
                read_regular(&file.path(), MAX_BATCH_BYTES)
                    .ok()
                    .filter(|bytes| file.file_name() == self.batch_name(bytes).as_str())
            })
            .filter_map(|bytes| {
                postcard::from_bytes::<HashMap<String, Vec<CachedProblem>>>(&bytes).ok()
            })
            .flat_map(|batch| {
                batch.into_iter().filter_map(|(name, cached)| {
                    decode_problems(cached).map(|problems| (name, problems))
                })
            })
            .collect()
    }

    pub fn store_lint_batch<'a>(
        &self,
        entries: impl Iterator<Item = (&'a Path, &'a [LintProblem])>,
    ) -> Result<(), String> {
        let mut by_dir: HashMap<&Path, BTreeMap<&str, Vec<CachedProblemRef<'_>>>> =
            HashMap::new();
        for (path, problems) in entries {
            by_dir
                .entry(path.parent().expect("cache entry has parent"))
                .or_default()
                .insert(
                    path.file_name()
                        .expect("cache entry has name")
                        .to_str()
                        .expect("cache entry name is ASCII"),
                    encode_problems(problems),
                );
        }
        for (dir, batch) in by_dir {
            let bytes = postcard::to_allocvec(&batch).expect("cache entries serialize");
            atomic_write(&dir.join(self.batch_name(&bytes)), &bytes)?;
        }
        Ok(())
    }
}

fn refuse_symlink(path: &Path) -> Result<(), String> {
    if fs::symlink_metadata(path)
        .is_ok_and(|metadata| is_symlink_or_junction(&metadata))
    {
        return Err(format!(
            "error: cache {}: symlinked directory is refused",
            path.display()
        ));
    }
    Ok(())
}

fn cache_error(path: &Path, err: &std::io::Error) -> String {
    format!("error: cache {}: {err}", path.display())
}

fn create_missing(path: &Path, bytes: &[u8]) -> Result<(), String> {
    match create_new(path) {
        Ok(mut file) => file.write_all(bytes),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(err),
    }
    .map_err(|err| cache_error(path, &err))
}

fn create_new(path: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

pub fn clean_hit(path: &Path) -> bool {
    read_regular(path, CLEAN.len() + 1).is_ok_and(|bytes| bytes == CLEAN)
}

pub fn mark_clean(path: &Path) -> Result<(), String> {
    atomic_write(path, CLEAN)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temp = path.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let temp = std::mem::DropGuard::new(temp, |path| {
        let _ = fs::remove_file(path);
    });
    create_new(&temp)
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| fs::rename(temp.as_path(), path))
        .map_err(|err| cache_error(path, &err))
}

#[derive(Deserialize)]
struct CachedProblem(usize, usize, u8, String, Option<String>, bool);

#[derive(Serialize)]
struct CachedProblemRef<'a>(usize, usize, u8, &'a str, Option<&'a str>, bool);

fn decode_problems(cached: Vec<CachedProblem>) -> Option<Vec<LintProblem>> {
    cached
        .into_iter()
        .map(|problem| {
            let level = match problem.2 {
                0 => Severity::Error,
                1 => Severity::Warning,
                _ => return None,
            };
            let rule = match problem.4 {
                Some(name) => Some(*ALL_RULE_IDS.iter().find(|id| **id == name)?),
                None => None,
            };
            Some(LintProblem {
                line: problem.0,
                column: problem.1,
                level,
                message: problem.3,
                rule,
                hidden_unsafe_fix: problem.5,
            })
        })
        .collect()
}

fn encode_problems(problems: &[LintProblem]) -> Vec<CachedProblemRef<'_>> {
    problems
        .iter()
        .map(|problem| {
            CachedProblemRef(
                problem.line,
                problem.column,
                u8::from(problem.level != Severity::Error),
                &problem.message,
                problem.rule,
                problem.hidden_unsafe_fix,
            )
        })
        .collect()
}
