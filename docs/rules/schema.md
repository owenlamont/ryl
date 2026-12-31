# schema

In `ryl server`, clients supporting dynamic file watching register exact local schema
root and `$ref` paths, including missing files and arbitrary extensions. Creating,
saving or deleting a dependency revalidates open documents and updates push diagnostics
or requests a pull refresh. Local-only configurations require no network worker.
Unsaved schema buffers are not read; clients without dynamic registration must restart
the server or reopen documents after schema edits.

Hovering a key or value shows the prepared schema's `title` and `description`, even
when the value is invalid. Keys use their value's schema. Schema text is escaped plain
text, limited to 4,096 characters per annotation. Hover follows explicit `properties`,
homogeneous `items` and static `$ref` paths, with a 128-step limit; branches, tuple items,
dynamic references and documents containing aliases or merge keys receive no schema
hover. Direct properties beside unrelated branches remain available. A refused document
does not suppress hover in later documents unless the shared projection budget is exhausted.
References honor the resolved resource's dialect, including embedded resources reached
by JSON Pointer; Draft 7 and earlier ignore annotations beside `$ref`.
Hover never reads schema files, fetches resources or starts preparation. Pending or
unapproved schemas retain diagnostic explanations only. Files without associations
require no schema projection. Markdown regions use the host file's association.

Completion suggests mapping keys with their schema title and description, and values
from `enum`, `const` and boolean types. It uses the prepared schema selected for the
YAML document or Markdown region. A pending or unavailable schema yields no suggestions.
Completion follows static references, `oneOf`, `anyOf`, `allOf` and `if`/`then`/`else`,
and leaves out a shape whose `const` or `enum` contradicts a value already in the
document. Keys the mapping already has are left out. A response holds at most 512
suggestions. A document that hover or validation cannot represent, such as one with a
custom tag, gets none.

## What this rule does

Validates YAML documents against user-supplied JSON Schemas, written in JSON or YAML.
The project supplies the schemas, or the user opts into
[lookup by file name](#lookup-by-file-name). No fix is available.

## Configuration

TOML only, in `.ryl.toml`, `ryl.toml`, or `[tool.ryl.lint.rules.schema]` in
`pyproject.toml`. YAML configuration rejects `schema`.

<!-- ryl-config-check: skip -->
```toml
[lint.rules.schema]
level = "error"

[[lint.rules.schema.schemas]]
path = "schemas/github-workflow.json"
files = [".github/workflows/*.yml", ".github/workflows/*.yaml"]
```

| Setting | Meaning |
| :--- | :--- |
| `path` | Relative schema path, anchored at the config base directory. A config under `.config/` uses the parent directory. Exactly one of `path` or `url` is required. |
| `url` | HTTPS schema URL on port 443. The user must independently grant the origin. |
| `pins` | Optional map of full resource URLs to `sha256:<64 hex>` content pins. |
| `directives` | Default `false`. Enable per-document schema comment selection; the rule must also be enabled. |
| `files` | Optional path globs with `!` exclusions, like `key-ordering.orders`. Empty or omitted matches every file. |
| Association order | The first matching entry wins. Unmatched files and an enabled rule without associations are no-ops. |

`--stdin-filename` supplies the matching path for stdin. Anonymous stdin matches
only associations with empty `files`. Markdown regions match the host filename.
Normal rule directives, per-file ignores and per-line ignores apply.

## Schemas written in YAML

A local schema whose filename ends in `.yaml` or `.yml` is read as YAML; any other name
is read as JSON. JSON Schema keywords and semantics are the same in either encoding, and
`$ref` can cross between local YAML and JSON files.

```yaml
# schemas/app.yaml
type: object
properties:
  name: &text {type: string}
  owner: *text
  replicas:
    type: integer
required: [name, replicas]
```

- Associate a YAML schema through `path`, a `$ref` or an
  [in-file directive](#in-file-directives), exactly like a JSON one.
- The file must hold exactly one YAML document.
- Values convert under the [rules below](#yaml-values-and-locations), so quote
  numeric property names: `"1":`, not `1:`.
- Syntax and conversion errors are config errors (exit 2) giving the schema's line and
  column.
- An association without `files` matches every YAML file, including the schema itself.
- Remote schemas must be JSON, whatever the URL's extension.

## In-file directives

Opt in through TOML; comments never enable rules or grant network access:

```toml
[lint.rules.schema]
directives = true
```

Each YAML document can override its configured association with either header form:

```yaml
# yaml-language-server: $schema=schemas/app.json
name: example
```

The short form is `# $schema: schemas/app.json`. Matching follows Red Hat's
yaml-language-server: prefixes are case-sensitive, whitespace after `#` is required,
and values end at whitespace. Quotes, percent signs and environment variables are
literal; paths containing spaces cannot be expressed. The first recognized modeline
wins, even when malformed: a missing value falls back to the configured association,
whereas an unloadable value is an error. `none`, case-insensitively, skips validation
for that document; `./none` names a file. Inline YAML `$schema` keys remain ordinary data.

Only header comments count, including comments around or on an opening `---`.
Root tags and anchors keep the header open until node content starts.
Leading `...` markers discard preceding headers without creating documents.
Comments after document content belong to that document; comments after `...` can
start the next header. Strings and block scalar bodies never select schemas.
Each enabled Markdown region has its own headers and uses the host filename.

Relative paths resolve beside the YAML or Markdown file but must remain inside the
canonical config root, including through symlinks. Absolute, drive, UNC and root `file:`
locations are refused. Anonymous stdin and untitled buffers need a filename for local
paths (`--stdin-filename` on the CLI); granted HTTPS URLs and `none` work without one.
Root fragments select JSON Pointers or anchors. HTTPS directives use the same grants,
pins, offline mode and retrieval limits as configured schemas.

Configured schemas still prepare eagerly, including overridden associations; a comment
cannot hide a broken configuration. Directive loading happens before lint-cache lookup.
Directive loading errors name the host file and the directive's line and column.
Configured and directive resources share one preparation budget across documents and
Markdown regions. With directives off, comments incur no discovery scan or loading.

With directives enabled, key-ordering declines sorts that would move modelines,
including body comments that could become headers, and reports an unfixed notice.
Comment-spacing fixes preserve active and near-modeline
spellings. Formatting keeps these text protections without loading schemas.

## Lookup by file name

ryl carries a list of schemas for well-known YAML files, such as GitHub workflows,
Compose files and Ansible playbooks, taken from
[SchemaStore](https://www.schemastore.org/). Lookup is off by default. Turn it on with
`--schema-store` on `ryl check` or `ryl server`, or with `RYL_SCHEMA_STORE=1`:

```console
ryl check --schema-store .
```

The `schema` rule must be enabled too, with `schema = "enable"` under `[lint.rules]` or
with `--enable schema`. While the rule is off, lookup does nothing and prints no
message. No configuration file or editor setting can turn lookup on.

**Before turning it on, consider that:**

- About 90 sites run by other people host the schemas. Each site sees the
  request, and the request shows that you have a file of that kind.
- A schema's owner can change it at any time, so results can change without a change to
  your files or to ryl.
- A file name can match the wrong schema. ryl cannot tell that a file named
  `plugin.yml` or `site.yml` belongs to some other tool.

**Which schema applies:**

- An [in-file directive](#in-file-directives) comes first, then the first matching
  association, then lookup.
- A listed bare name matches in any folder, including hidden ones, and `*` stays within
  one folder. Case counts on every platform. Markdown files are never looked up.
- When several listed schemas cover a file, ryl uses none. The finding names them, so
  you can add an association for the right one.

**What it may fetch:** for a matched file, only the exact addresses listed for its
schema. Lookup grants no origin, and every limit under [remote schemas](#remote-schemas)
still holds. With `--offline`, only cached schemas are used. Each looked-up schema has
its own [size and resource limits](#loading-and-limits), apart from the configured ones.
In `ryl server`, all looked-up schemas in use share one such limit, and a schema past it
gives the finding described next.

A listed schema that cannot be used gives one `cannot validate` finding on the file, at
the rule's level, and the other rules still run. The causes include a failed download
and a new reference that needs a grant. In `ryl server`, such a reference shows the usual
[approval diagnostic](../editor-integration.md#remote-schema-approval) instead. The
server tries again after an origin is approved, the configuration changes, or the server
restarts. After another file is closed, it tries again when the affected file is next
edited or reopened.

The list ships inside ryl and changes only with a ryl release. It leaves out schemas ryl
cannot load, so some well-known files, including `.pre-commit-config.yaml`, OpenAPI,
CircleCI, Azure Pipelines and Pulumi files, are not looked up.

## Loading and limits

Schemas compile during config resolution. Missing files, invalid schemas, unsupported
regex patterns, denied remote references and confinement failures are config errors (exit 2).
Both the root schema and referenced files must stay within the config base directory,
including after resolving symlinks. Absolute root paths and UNC references are refused.
Local roots retain confined `file:` references. Remote roots cannot read files.
Schema paths may contain spaces, brackets and other filename characters; `$ref`
URIs must percent-encode characters outside the URI path syntax.

Schema contents and local references contribute to the lint cache key. Schemas and
references share a 16 MiB byte limit and a 1,024-resource limit per config, bounding
what a large or hostile schema can cost. The limits are fixed. A YAML schema counts
its size as JSON with aliases expanded when that exceeds the file size, and each YAML
file must also fit the projection limits below.
Distinct URI aliases count separately toward both limits. Regex matching
uses a 100,000-step backtracking limit and 1 MiB compiled-pattern and DFA-cache limits. The draft
comes from `$schema`, defaulting to 2020-12.

## Remote schemas

Remote associations require a default-on `schema-network` build. A project requests
resources; grants come only from the launcher or user allowlist, including offline.
Every retrieved reference needs a grant for the resolved origin, even after `$id` rebasing.
`ryl server` prepares remote schemas in the background. Online, for an ungranted
origin, the server reports an approval diagnostic on the affected file and configuration.
Use **Always allow `<origin>`** or **Allow once `<origin>`** from the diagnostic's quick
fixes. Allow once lasts for the server session; Always allow atomically updates the user
allowlist, refusing symlinks and non-regular files. A failed save reports a configuration
error and still grants access for the session. Workspace settings and project
configuration cannot grant access.

`server --offline` and `RYL_OFFLINE=1` disable approval actions and all DNS/HTTP access.
For an ungranted origin, the server error shows the user allowlist path.
Restart the language server after editing the allowlist. Granted origins can still use
cached schemas. Formatting never retrieves schemas.

<!-- ryl-config-check: skip -->
```toml
[[lint.rules.schema.schemas]]
url = "https://schemas.example.org/app.json"
files = ["app.yaml"]

[lint.rules.schema.pins]
"https://schemas.example.org/app.json" = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
```

```console
ryl check --schema-allow-origin https://schemas.example.org app.yaml
```

| User control | Behaviour |
| :--- | :--- |
| `--schema-allow-origin ORIGIN` | Repeatable exact HTTPS origin; no wildcard, path, query or fragment. |
| `--schema-store` / `RYL_SCHEMA_STORE=1` | [Look up schemas by file name](#lookup-by-file-name), approving only the listed addresses. |
| `RYL_SCHEMA_ALLOWED_ORIGINS` | Comma-separated origins, unioned with CLI grants. |
| User allowlist | `<user-config-dir>/ryl/allowed-schema-origins`, one origin per line, unioned with grants. The config directory is `$XDG_CONFIG_HOME` when set or the platform's user config directory. |
| `--offline` / `RYL_OFFLINE=1` | No DNS or HTTP; cached full reference closure required. Stale entries are allowed. |
| `--no-cache` / `RYL_NO_CACHE=1` | Disable both lint and schema caches. Offline then cannot retrieve remote schemas. |
| `RYL_SCHEMA_CACHE_DIR` | Override the user schema cache (`<user-cache-dir>/ryl/schemas/v1`). |
| `--no-progress` | Suppress schema download messages on stderr. |

When `--disable schema`, or an `--enable` list without `schema`, turns the rule off, no
remote schema is fetched. Local schema files are still checked.

Offline failures distinguish a cache miss from disabled cache reads and suggest removing
`--offline` to fetch a missing schema or removing `--no-cache` to read a cached schema.

Only public destinations are accepted. Redirects, proxies, userinfo, encoded response
bodies and private/reserved IP addresses are refused. DNS checks the complete answer
before connecting, including mixed public/private answers. TLS uses bundled webpki roots.
Requests have a 5-second connect limit and a 30-second total limit; each process gets
64 requests and 60 seconds of network time. Query values are redacted in output.

Schema cache keys hash the complete canonical URL. Unpinned entries are fresh for
24 hours; stale entries refresh unconditionally. Pins are checked on every read and
permit indefinite reuse. Offline and pinned reads preserve fetch timestamps. Corrupt
entries are misses; symlinks are refused. Writes evict oldest entries above 256 MiB.

At load time, schemas with expanded weight above 1,000,000 are refused as
`schema too complex` (exit 2). The weight counts subschemas, declarations and
resolved references. Recursion without instance descent or with overlapping recursive
branches is also refused; distinct literal properties and disjoint object/array
paths are accepted. Repeated recursive tuple items are conservatively refused.
Drafts 04, 06 and 07 ignore keywords beside `$ref` during validation and complexity
screening. Unreferenced definitions are conservatively screened in newer drafts.
Bundled metaschemas for all supported drafts resolve offline and undergo the same
complexity screening as other referenced schemas, which refuses a `$ref` to the
2019-09 and 2020-12 metaschemas.
Draft 2019-09 `$recursiveRef` follows the validator's resource-root lookup even
when the reference contains a fragment. Dynamic references include all matching anchors as possible targets; this conservative
screen can refuse schemas whose runtime scopes would select fewer targets. Only
applicators and references active in the schema draft contribute to the screen.
More than 1,000,000 possible dynamic-reference edges are refused before expansion.

Projection is bounded to 1,000,000 nodes, 16 MiB of scalar and pointer storage, and
128 levels. Projection refusals name the exceeded budget and limit.
A file reports at most 100 validation diagnostics plus a truncation note.
With no schema associations, and directives and lookup off, ryl does no schema loading
or projection. `ryl format`
does not load lint schemas.

## YAML values and locations

- Plain scalars resolve under YAML 1.2 core; explicit `%YAML 1.1` uses the existing
  version-aware resolver. Unsupported 1.1 values, including timestamps, are refused.
- Explicit YAML 1.1 float tags parse decimal or sexagesimal values rather than
  implicitly resolving integers (`!!float 012` is 12.0; `!!int 012` is 10).
- Explicit core tags must match the scalar's type and spelling; invalid tagged
  values produce `cannot validate` findings. The non-specific `!` tag resolves
  sequences and mappings as ordinary collections.
- Integers in the combined i64/u64 range and finite floats are supported.
- Aliases expand within the projection budget. Findings blame the alias use site.
  A document with an alias to an undeclared anchor gets one `cannot validate` finding.
- Merge keys, including aliased merge keys, expand before validation; explicit keys override inherited keys, and
  earlier mappings in merge sequences win. Malformed merges are refused.
- Duplicate decoded keys, non-string or complex keys and custom tags produce
  `cannot validate` findings (exit 1), rather than misleading type errors.
- Every document in a stream is validated independently; an empty document is null.
- Unexpected properties and invalid property names blame the key. Missing properties
  blame the containing mapping's start. Additional and unevaluated items blame the
  first offending item. Other findings use the instance value's source location.
- `oneOf` and `anyOf` findings select the most relevant branch error using
  [Python jsonschema's `best_match` heuristic](https://github.com/python-jsonschema/jsonschema/blob/main/jsonschema/exceptions.py).
  Equally ranked branches retain the summary. Messages mask instance values.
- `contains`, `minContains` and `maxContains` failures report
  "array items do not satisfy the `contains` constraints" at the array's start.

Editor diagnostics use the same engine. Watched schema-file edits invalidate prepared
schemas and revalidate affected documents.

Sources: [JSON Schema](https://json-schema.org/specification),
[YAML 1.2.2](https://yaml.org/spec/1.2.2/).
