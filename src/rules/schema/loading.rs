use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use jsonschema::{Retrieve, Uri};
use serde_json::Value;
use url::Url;

use super::{Association, ID, MAX_SCHEMA_BYTES, MAX_SCHEMA_RESOURCES, Prepared};
use crate::config::{Env, PathGlob, YamlLintConfig};
use crate::yaml_dom::YamlOwned;

#[derive(Debug, thiserror::Error)]
enum ReadError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("{path}{detail}")]
    Yaml { path: PathBuf, detail: String },
    #[error("schema path escapes config base directory")]
    Escape,
    #[error("{}", super::net::RESOURCE_LIMIT)]
    ResourceLimit,
    #[error("{}", super::net::SIZE_LIMIT)]
    ByteLimit,
    #[error("{0}")]
    Remote(String),
    #[error(transparent)]
    Network(#[from] super::net::Error),
    #[error("{url}: invalid schema JSON; remote schemas must be JSON")]
    RemoteJson {
        url: String,
        #[source]
        source: serde_json::Error,
    },
}

struct Source {
    bytes: Vec<u8>,
    yaml: Option<Result<(Value, usize), String>>,
}

#[derive(Default)]
struct Files {
    bytes: usize,
    contents: BTreeMap<String, Source>,
    resources: usize,
}

impl Files {
    /// No files yet, but already charged for the `configured` schemas.
    fn beside(configured: Option<&Prepared>) -> Self {
        configured.map_or_else(Self::default, |configured| Self {
            bytes: configured.bytes,
            resources: configured.resources,
            ..Self::default()
        })
    }

    fn digest(&self, configured: Option<&Prepared>) -> blake3::Hash {
        let mut digest = blake3::Hasher::new();
        if let Some(configured) = configured {
            digest.update(configured.digest.as_bytes());
        }
        for (name, Source { bytes, .. }) in &self.contents {
            digest.update(&(name.len() as u64).to_le_bytes());
            digest.update(name.as_bytes());
            digest.update(&(bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        }
        digest.finalize()
    }
}

#[derive(Clone)]
struct LocalRetriever {
    base: PathBuf,
    files: Arc<Mutex<Files>>,
    network: Arc<OnceLock<super::net::Network>>,
    /// Addresses the built-in list approves for this schema.
    listed: &'static [&'static str],
    needs_network: Arc<Mutex<bool>>,
    failure: Arc<Mutex<Option<String>>>,
    allow_files: bool,
    dependencies: Option<Arc<Mutex<BTreeSet<PathBuf>>>>,
}

struct Length(usize);

impl std::fmt::Write for Length {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0 += text.len();
        Ok(())
    }
}

/// The schema and the bytes it charges: YAML aliases can outgrow their source.
fn yaml(bytes: &[u8]) -> Result<(Value, usize), String> {
    #[cfg(debug_assertions)]
    super::YAML_PROJECTIONS.set(super::YAML_PROJECTIONS.get() + 1);
    let text =
        crate::decoder::decode_bytes(bytes).map_err(|error| format!(": {error}"))?;
    let value = super::yaml_value(&text).map_err(|error| {
        format!(":{}:{}: {}", error.line, error.column, error.message)
    })?;
    let mut expanded = Length(0);
    write!(expanded, "{value}").expect("counting bytes cannot fail");
    Ok((value, bytes.len().max(expanded.0)))
}

fn local_path(path: &Path) -> PathBuf {
    Url::from_file_path(path)
        .expect("schema paths originate from file URIs")
        .to_file_path()
        .expect("schema file URI has a filesystem path")
}

impl LocalRetriever {
    fn track(&self, path: &Path) -> Result<(), ReadError> {
        let path = local_path(path);
        let mut ancestor = path.as_path();
        while let Err(source) = std::fs::symlink_metadata(ancestor) {
            if source.kind() != std::io::ErrorKind::NotFound {
                return Err(ReadError::Io {
                    path: ancestor.to_owned(),
                    source,
                });
            }
            ancestor = ancestor
                .parent()
                .expect("absolute candidates reach an existing filesystem root");
        }
        let canonical = ancestor.canonicalize().map_err(|source| ReadError::Io {
            path: ancestor.to_owned(),
            source,
        })?;
        if !canonical.starts_with(&self.base) {
            return Err(ReadError::Escape);
        }
        let normalized = crate::cli_support::lexical_abspath(&path);
        if !normalized.starts_with(local_path(&self.base)) {
            return Err(ReadError::Escape);
        }
        self.dependencies
            .as_ref()
            .expect("only dependency observers track missing paths")
            .lock()
            .expect("schema dependencies lock")
            .insert(normalized);
        Ok(())
    }

    fn read(&self, path: &Path) -> Result<Value, ReadError> {
        let candidate = local_path(path);
        let path = match candidate.canonicalize() {
            Ok(path) => path,
            Err(source) => {
                if self.dependencies.is_some() {
                    self.track(&candidate)?;
                }
                return Err(ReadError::Io {
                    path: candidate,
                    source,
                });
            }
        };
        if !path.starts_with(&self.base) {
            return Err(ReadError::Escape);
        }
        let mut files = self
            .files
            .lock()
            .expect("schema reader never panics while holding its lock");
        if files.resources >= MAX_SCHEMA_RESOURCES {
            return Err(ReadError::ResourceLimit);
        }
        let remaining = MAX_SCHEMA_BYTES - files.bytes;
        #[cfg(unix)]
        let identity = Url::from_file_path(&path)
            .expect("canonical schema path is absolute")
            .to_string();
        #[cfg(not(unix))]
        let identity = Url::from_file_path(&path)
            .map_err(|()| {
                ReadError::Remote(
                    "schema path cannot be represented as a file URI".to_owned(),
                )
            })?
            .to_string();
        let display_path = local_path(&path);
        if let Some(dependencies) = &self.dependencies {
            let mut dependencies =
                dependencies.lock().expect("schema dependencies lock");
            let candidate = crate::cli_support::lexical_abspath(&candidate);
            if candidate.starts_with(local_path(&self.base)) {
                dependencies.insert(candidate);
            }
            dependencies.insert(display_path.clone());
        }
        let source = if let Some(source) = files.contents.remove(&identity) {
            source
        } else {
            let bytes = crate::bounded_read::read_regular(&path, remaining + 1)
                .map_err(|source| ReadError::Io {
                    path: display_path.clone(),
                    source,
                })?;
            Source { bytes, yaml: None }
        };
        if source.bytes.len() > remaining {
            return Err(ReadError::ByteLimit);
        }
        let source = files.contents.entry(identity).or_insert(source);
        let (value, size) = if crate::discover::is_yaml_path(&candidate) {
            source
                .yaml
                .get_or_insert_with(|| yaml(&source.bytes))
                .clone()
                .map_err(|detail| ReadError::Yaml {
                    path: candidate,
                    detail,
                })?
        } else {
            let value = serde_json::from_slice(&source.bytes).map_err(|source| {
                ReadError::Json {
                    path: candidate,
                    source,
                }
            })?;
            (value, source.bytes.len())
        };
        if size > remaining {
            return Err(ReadError::ByteLimit);
        }
        files.bytes += size;
        files.resources += 1;
        Ok(value)
    }

    fn remote(&self, raw: &str) -> Result<Value, ReadError> {
        let Some(network) = self.network.get() else {
            *self.needs_network.lock().expect("schema network lock") = true;
            return Err(ReadError::Remote(
                "schema network preparation required".to_owned(),
            ));
        };
        let mut files = self.files.lock().expect("schema reader lock");
        if files.resources >= MAX_SCHEMA_RESOURCES {
            return Err(ReadError::ResourceLimit);
        }
        let bytes = network
            .fetch(raw, MAX_SCHEMA_BYTES - files.bytes)
            .map_err(ReadError::from)?;
        let value =
            serde_json::from_slice(&bytes).map_err(|source| ReadError::RemoteJson {
                url: super::net::display_url(raw),
                source,
            })?;
        files.bytes += bytes.len();
        files.resources += 1;
        let mut identity = Url::parse(raw).expect("validated URL");
        identity.set_fragment(None);
        files
            .contents
            .insert(identity.to_string(), Source { bytes, yaml: None });
        Ok(value)
    }

    fn resource(
        &self,
        uri: &Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let url = Url::parse(uri.as_str())?;
        if url.scheme() != "file" {
            return self.remote(uri.as_str()).map_err(Into::into);
        }
        if !self.allow_files {
            return Err("remote schema cannot read file references".into());
        }
        if url.host_str().is_some_and(|host| !host.is_empty()) {
            return Err("schema UNC references are not supported".into());
        }
        #[cfg(unix)]
        let path = url
            .to_file_path()
            .expect("a hostless file URL has a Unix filesystem path");
        #[cfg(not(unix))]
        let path = url
            .to_file_path()
            .map_err(|()| "invalid schema file reference")?;
        self.read(&path).map_err(Into::into)
    }
}

impl LocalRetriever {
    fn compile(
        &self,
        path: &str,
        remote: bool,
        files: Vec<PathGlob>,
        resolution_base: &Path,
        fragment: Option<&str>,
    ) -> Result<Association, String> {
        let (schema, uri) = if remote {
            let schema = self.remote(path).map_err(|error| error.to_string())?;
            let mut url = Url::parse(path).expect("retrieved schema URL is valid");
            url.set_fragment(None);
            let uri = jsonschema::uri::from_str(url.as_str())
                .map_err(|_| "invalid schema URI".to_owned())?;
            (schema, uri)
        } else {
            let (root, uri) = root_location(resolution_base, path)?;
            (self.read(&root).map_err(|error| error.to_string())?, uri)
        };
        let schema = Arc::new(schema);
        let registry = referencing::SPECIFICATIONS
            .add(uri.as_str(), Arc::clone(&schema))
            .map(|builder| builder.retriever(self.clone()))
            .and_then(jsonschema::RegistryBuilder::prepare)
            .map_err(|error| error.to_string())?;
        super::complexity::check(&registry, &uri)?;
        let (schema, base) = if let Some(fragment) = fragment {
            let target = format!("{uri}#{fragment}");
            super::complexity::check(
                &registry,
                &jsonschema::uri::from_str(&target)
                    .map_err(|error| error.to_string())?,
            )?;
            // An unused wrapper URI retains the subschema's dialect and reference scope.
            let mut base = "urn:ryl:schema-selection:0".to_owned();
            while registry.contains_resource(&base) {
                base.push(':');
            }
            (
                Arc::new(serde_json::json!({"$ref":target})),
                std::borrow::Cow::Owned(base),
            )
        } else {
            (schema, std::borrow::Cow::Borrowed(uri.as_str()))
        };
        let validator = jsonschema::options()
            .with_base_uri(base)
            .with_registry(&registry)
            .with_retriever(self.clone())
            .with_pattern_options(
                jsonschema::PatternOptions::fancy_regex()
                    .backtrack_limit(100_000)
                    .size_limit(1_048_576)
                    .dfa_size_limit(1_048_576),
            )
            .build(&schema)
            .map_err(|error| error.to_string())?;
        Ok(Association {
            files,
            validator: Arc::new(validator),
            registry: Arc::new(registry),
            root_uri: uri,
            #[cfg(feature = "lsp")]
            fragment: fragment.unwrap_or_default().to_owned(),
        })
    }
}

impl Retrieve for LocalRetriever {
    fn retrieve(
        &self,
        uri: &Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let result = self.resource(uri);
        if let Err(error) = &result {
            *self.failure.lock().expect("schema error lock") = Some(error.to_string());
        }
        result
    }
}

fn root_location(base: &Path, path: &str) -> Result<(PathBuf, Uri<String>), String> {
    if !Path::new(path).components().all(|part| {
        matches!(
            part,
            Component::Normal(_) | Component::CurDir | Component::ParentDir
        )
    }) || path.starts_with('\\')
        || path.as_bytes().get(1) == Some(&b':')
    {
        return Err(
            "schema root path must be relative to config base directory".to_owned()
        );
    }
    let root = base.join(path);
    #[cfg(unix)]
    let uri = Url::from_file_path(&root).expect("schema path is absolute");
    #[cfg(not(unix))]
    let uri = Url::from_file_path(&root)
        .map_err(|()| "schema path cannot be represented as a file URI")?;
    let uri = Url::parse(uri.as_str()).expect("file URL normalizes dot segments");
    // WHATWG file paths leave these characters unescaped, unlike RFC 3986 URI paths.
    let uri = uri
        .as_str()
        .replace('[', "%5B")
        .replace(']', "%5D")
        .replace('^', "%5E")
        .replace('|', "%7C");
    Ok((
        root,
        jsonschema::uri::from_str(&uri)
            .expect("percent-encoded file URL is an RFC 3986 URI"),
    ))
}

fn enable_network(
    network: &OnceLock<super::net::Network>,
    cfg: &YamlLintConfig,
    envx: &dyn Env,
    listed: &'static [&'static str],
) -> Result<Option<super::net::progress::Progress>, String> {
    let pins = cfg
        .rule_option(ID, "pins")
        .and_then(YamlOwned::as_mapping)
        .into_iter()
        .flatten()
        .map(|(url, pin)| {
            (
                url.as_str().expect("typed pin URL").to_owned(),
                pin.as_str().expect("typed pin digest").to_ascii_lowercase(),
            )
        })
        .collect();
    let value = super::net::Network::from_env(envx, pins)
        .map_err(|e| e.to_string())?
        .listing(listed);
    network
        .set(value)
        .expect("network initialized only once during preparation");
    Ok(super::net::progress::terminal())
}

fn directive_base(
    raw: &str,
    remote: bool,
    path: Option<&Path>,
    env: &dyn Env,
    base: &Path,
) -> Result<PathBuf, String> {
    if remote {
        if !raw
            .get(..6)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https:"))
        {
            return Err(
                "schema directive root must be a relative path or HTTPS URL".to_owned()
            );
        }
        return Ok(base.to_owned());
    }
    let path =
        path.ok_or("local schema directive requires a filename; use --stdin-filename")?;
    Ok(env
        .current_dir()
        .join(path)
        .parent()
        .expect("absolute input has a parent")
        .to_owned())
}

impl LocalRetriever {
    fn prepare_root(
        &self,
        remote: bool,
        build: impl Fn() -> Result<Association, String>,
        cfg: &YamlLintConfig,
        env: &dyn Env,
        progress: &mut Option<super::net::progress::Progress>,
    ) -> Result<Option<Association>, String> {
        if remote && !env.remote_schemas() {
            return Ok(None);
        }
        if remote && self.network.get().is_none() {
            *progress = enable_network(&self.network, cfg, env, self.listed)?;
        }
        let charged = {
            let files = self.files.lock().expect("schema reader lock");
            (files.bytes, files.resources)
        };
        let mut result = build();
        if *self.needs_network.lock().expect("schema network lock") {
            if !env.remote_schemas() {
                return Ok(None);
            }
            let mut files = self.files.lock().expect("schema reader lock");
            (files.bytes, files.resources) = charged;
            drop(files);
            *progress = enable_network(&self.network, cfg, env, self.listed)?;
            *self.needs_network.lock().expect("schema network lock") = false;
            self.failure.lock().expect("schema error lock").take();
            result = build();
        }
        if let Some(error) = self.failure.lock().expect("schema error lock").take() {
            result = Err(error);
        }
        result.map(Some)
    }
}

pub(crate) fn prepare(
    cfg: &YamlLintConfig,
    base: &Path,
    envx: &dyn Env,
) -> Result<super::Preparation, super::PreparationError> {
    let location = std::cell::Cell::new((1, 1));
    prepare_inner(cfg, base, envx, &location).map_err(|message| {
        super::PreparationError {
            line: location.get().0,
            column: location.get().1,
            message,
        }
    })
}

/// The schema `entry` names, or `None` where fetching has to wait for a worker.
pub(crate) fn look_up(
    cfg: &YamlLintConfig,
    entry: &'static super::store::Entry,
    env: &dyn Env,
) -> Option<super::LookedUp> {
    let reader = LocalRetriever {
        base: PathBuf::new(),
        files: Arc::default(),
        network: Arc::default(),
        listed: &entry.addresses,
        needs_network: Arc::default(),
        failure: Arc::default(),
        allow_files: false,
        dependencies: None,
    };
    let address = entry.addresses[0];
    let build = || reader.compile(address, true, Vec::new(), Path::new(""), None);
    let association = reader
        .prepare_root(true, build, cfg, env, &mut None)
        .map_err(|error| entry.unusable(&super::net::redact_message(&error)))
        .transpose()?;
    let usage = reader.files.lock().expect("schema reader lock");
    Some(super::LookedUp {
        association,
        digest: usage.digest(None),
        #[cfg(feature = "lsp")]
        bytes: usage.bytes,
        #[cfg(feature = "lsp")]
        resources: usage.resources,
    })
}

fn sources(
    cfg: &YamlLintConfig,
) -> impl Iterator<
    Item = (
        &str,
        bool,
        Option<&YamlOwned>,
        Option<&super::directives::Declaration>,
    ),
> {
    let configured = cfg
        .rule_option(ID, "schemas")
        .filter(|_| cfg.configured_schemas().is_none())
        .and_then(YamlOwned::as_sequence)
        .into_iter()
        .flatten()
        .map(|entry| {
            let remote = entry.as_mapping_get("url").and_then(YamlOwned::as_str);
            let path = remote
                .or_else(|| entry.as_mapping_get("path").and_then(YamlOwned::as_str))
                .expect("typed schema location");
            (path, remote.is_some(), Some(entry), None)
        });
    let declared = cfg
        .schema_request()
        .into_iter()
        .flat_map(|request| request.declarations.iter())
        .filter_map(|declaration| {
            declaration
                .value
                .as_deref()
                .filter(|value| !value.eq_ignore_ascii_case("none"))
                .map(|value| {
                    (value, Url::parse(value).is_ok(), None, Some(declaration))
                })
        });
    configured.chain(declared)
}

fn file_globs(entry: Option<&YamlOwned>, base: &Path, env: &dyn Env) -> Vec<PathGlob> {
    entry
        .and_then(|entry| entry.as_mapping_get("files"))
        .and_then(YamlOwned::as_sequence)
        .into_iter()
        .flatten()
        .filter_map(YamlOwned::as_str)
        .map(|glob| PathGlob::new(glob, base, env.case_insensitive_paths()))
        .collect()
}

/// The folder local schemas must stay in, empty for a remote one, which reads no files.
fn local_base(base: &Path, remote: bool) -> Result<PathBuf, String> {
    if remote {
        return Ok(PathBuf::new());
    }
    base.canonicalize().map_err(|error| {
        format!("invalid config: schema base {}: {error}", base.display())
    })
}

fn prepare_inner(
    cfg: &YamlLintConfig,
    base: &Path,
    envx: &dyn Env,
    location: &std::cell::Cell<(usize, usize)>,
) -> Result<super::Preparation, String> {
    let mut sources = sources(cfg).peekable();
    if sources.peek().is_none() && cfg.schema_request().is_none() {
        return Ok(super::Preparation::Ready(None));
    }
    let absolute_base = envx.current_dir().join(base);
    let dependencies = envx.local_schema_dependencies();
    let configured = cfg.configured_schemas();
    let mut associations =
        configured.map_or_else(Vec::new, |configured| configured.associations.clone());
    let mut directives = BTreeMap::new();
    let loaded = Arc::new(Mutex::new(Files::beside(configured)));
    if let (Some(dependencies), Some(configured)) = (&dependencies, configured) {
        dependencies
            .lock()
            .expect("schema dependencies lock")
            .extend(configured.dependencies.iter().cloned());
    }
    let network = Arc::new(OnceLock::new());
    let mut progress = None;
    let mut needs_remote = false;
    for (raw, remote, entry, declaration) in sources {
        if declaration.is_some() && directives.contains_key(raw) {
            continue;
        }
        location.set(
            declaration
                .map_or((1, 1), |declaration| (declaration.line, declaration.column)),
        );
        let label = remote.then(|| super::net::display_url(raw));
        let canonical_base = local_base(&absolute_base, remote)?;
        let resolution_base = if declaration.is_some() {
            directive_base(
                raw,
                remote,
                cfg.schema_request()
                    .and_then(|request| request.path.as_deref()),
                envx,
                &absolute_base,
            )?
        } else {
            canonical_base.clone()
        };
        let reader = LocalRetriever {
            base: canonical_base.clone(),
            files: Arc::clone(&loaded),
            network: Arc::clone(&network),
            listed: &[],
            needs_network: Arc::default(),
            failure: Arc::default(),
            allow_files: !remote,
            dependencies: dependencies.clone(),
        };
        let files = file_globs(entry, &absolute_base, envx);
        let (path, fragment) = if remote || declaration.is_some() {
            raw.split_once('#')
                .map_or((raw, None), |(path, fragment)| (path, Some(fragment)))
        } else {
            (raw, None)
        };
        let build =
            || reader.compile(path, remote, files.clone(), &resolution_base, fragment);
        let association = reader
            .prepare_root(remote, build, cfg, envx, &mut progress)
            .map_err(|error| {
                format!(
                    "invalid config: schema '{}': {}",
                    label.as_deref().unwrap_or(raw),
                    super::net::redact_message(&error)
                )
            })?;
        let Some(association) = association else {
            needs_remote = true;
            continue;
        };
        if declaration.is_some() {
            directives.insert(raw.to_owned(), association);
        } else {
            associations.push(association);
        }
    }
    if needs_remote {
        return Ok(super::Preparation::NeedsRemotePreparation);
    }
    let usage = loaded.lock().expect("schema reader lock");
    Ok(super::Preparation::Ready(Some(Arc::new(Prepared {
        associations,
        directives,
        digest: usage.digest(configured),
        bytes: usage.bytes,
        resources: usage.resources,
        dependencies: dependencies.map_or_else(BTreeSet::new, |paths| {
            paths.lock().expect("schema dependencies lock").clone()
        }),
    }))))
}
