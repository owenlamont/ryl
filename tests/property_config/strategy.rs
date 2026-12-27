//! Strategy for `property_config`: generate plausible-but-sometimes-invalid ryl
//! configurations and render them to YAML and TOML.
//!
//! Option values are drawn from curated pools that deliberately mix the valid with
//! the hostile (invalid regexes (`(`, `(a+)+$`), out-of-range and wrong-typed
//! scalars, bogus locales) so the parse -> validate -> rule-`resolve()` pipeline is
//! exercised with inputs that must produce an error or a clean config, never a
//! panic. The regex-bearing rules (`key-ordering`, `quoted-strings`) are generated
//! with their real option keys so generation reaches the `.expect()` calls in their
//! `resolve()` paths rather than bouncing off `deny_unknown_fields` at parse time.

use proptest::prelude::*;

/// A single option value, renderable to both YAML and TOML scalar/array syntax. The
/// string pools never contain quotes, backslashes, or newlines, so naive quoting is
/// valid in both formats.
#[derive(Debug, Clone)]
pub enum OptVal {
    Bool(bool, usize),
    Int(i64),
    Str(&'static str),
    List(Vec<&'static str>),
}

#[derive(Debug, Clone)]
pub enum Setting {
    Disable,
    Enable,
    Leveled {
        level: &'static str,
        options: Vec<(&'static str, OptVal)>,
    },
}

#[derive(Debug, Clone)]
pub struct RuleCfg {
    pub id: &'static str,
    pub setting: Setting,
}

/// A generated `[[per-line-ignores]]` entry (TOML-only). `regex`/`path` are drawn from
/// pools that mix valid with hostile (invalid regex/glob, empty), and `rules` may be
/// empty or omit both regex and path, so every `validate_per_line_ignores` branch is
/// reached and must error-or-succeed, never panic.
#[derive(Debug, Clone)]
pub struct PerLineModel {
    pub regex: Option<&'static str>,
    pub path: Option<String>,
    pub rules: Vec<&'static str>,
}

#[derive(Debug, Clone)]
pub struct ConfigModel {
    /// TOML-only `[rules] ALL` switch (`"enable"`/`"disable"`/a bogus value).
    pub all: Option<&'static str>,
    pub rules: Vec<RuleCfg>,
    pub ignore: Option<Vec<&'static str>>,
    pub locale: Option<&'static str>,
    pub per_line_ignores: Vec<PerLineModel>,
    pub per_file_ignores: Vec<(String, Vec<&'static str>)>,
    pub key_orders: Vec<KeyOrderModel>,
    pub sequence_orders: Vec<SequenceOrderModel>,
    pub schemas: Vec<(&'static str, Vec<String>)>,
    /// TOML-only top-level `line-length` and `indent-width`, as raw TOML values.
    pub shared: (Option<&'static str>, Option<&'static str>),
    pub schema_pin: Option<&'static str>,
}

/// A generated `[[rules.key-ordering.orders]]` entry (TOML-only), with hostile globs,
/// paths outside the supported subset, empty or duplicated keys, and a bogus `unlisted`.
#[derive(Debug, Clone)]
pub struct KeyOrderModel {
    pub files: Vec<String>,
    pub path: &'static str,
    pub keys: Vec<String>,
    pub unlisted: Option<&'static str>,
}

/// A generated `[[rules.sequence-ordering.orders]]` entry (TOML-only).
#[derive(Debug, Clone)]
pub struct SequenceOrderModel {
    pub files: Option<Vec<String>>,
    pub path: &'static str,
    pub by: Option<&'static str>,
}

const ORDER_PATHS: &[&str] = &[
    "$", "$.*", "$[*].b", "$['a.b']", "$[0]", "$..a", "a", "$['a", "$.1",
];

/// Regex strings spanning valid, invalid, and pathological-but-valid (the last to
/// confirm the linear `regex` engine, not catastrophic backtracking).
const REGEX_POOL: &[&str] = &["^ok$", "(", "[", "(a+)+$", ".*", "[0-9]+"];
const LEVELS: &[&str] = &["error", "warning", "bogus"];
const LOCALES: &[&str] = &["en_US.UTF-8", "C", "garbage", "xx_XX"];
const INTS: &[i64] = &[-1, 0, 1, 2, 80, 9999];
/// Globs for `per-line-ignores` `path`, mixing valid (incl. `!` negation) with the
/// invalid `[` so the glob-validation error branch is exercised.
const PER_LINE_PATHS: &[&str] = &["*.yaml", "vendor/**", "!src/**", "[", ""];
/// Valid globs whose groups may hold separators and `..`, as well as [`PER_LINE_PATHS`].
pub fn arb_glob() -> impl Strategy<Value = String> {
    let part = prop::sample::select(&["a", "*", "**", ".", "..", "[!a]"][..]);
    let nested = part
        .prop_map(str::to_owned)
        .prop_recursive(3, 12, 3, |inner| {
            let path =
                prop::collection::vec(inner, 1..4).prop_map(|parts| parts.join("/"));
            prop_oneof![
                path.clone(),
                prop::collection::vec(path, 1..3)
                    .prop_map(|paths| format!("{{{}}}", paths.join(","))),
            ]
        });
    prop_oneof![
        3 => prop::sample::select(PER_LINE_PATHS).prop_map(str::to_owned),
        1 => nested,
    ]
}

/// Real rule ids plus the `ALL` selector; an empty draw exercises the empty-`rules`
/// validation error. Names stay valid so generation reaches `validate_per_line_ignores`
/// rather than bouncing off `RuleSelector` deserialization.
const PER_LINE_RULES: &[&str] = &["comments", "line-length", "trailing-spaces", "ALL"];

/// What kind of value an option accepts; `arb` yields both well-typed and
/// deliberately ill-typed values so validation is stressed.
#[derive(Debug, Clone, Copy)]
pub enum OptValKind {
    Bool,
    Int,
    RegexList,
    StrEnum(&'static [&'static str]),
}

impl OptValKind {
    fn arb(self) -> BoxedStrategy<OptVal> {
        match self {
            Self::Bool => (any::<bool>(), 0..9usize)
                .prop_map(|(value, spelling)| OptVal::Bool(value, spelling))
                .boxed(),
            Self::Int => prop::sample::select(INTS).prop_map(OptVal::Int).boxed(),
            Self::RegexList => {
                prop::collection::vec(prop::sample::select(REGEX_POOL), 0..3)
                    .prop_map(OptVal::List)
                    .boxed()
            }
            Self::StrEnum(choices) => {
                prop::sample::select(choices).prop_map(OptVal::Str).boxed()
            }
        }
    }
}

/// Rules paired with a couple of their real option keys and the value kinds those
/// keys accept. Keeping keys real lets generation reach each rule's `resolve()`.
const CATALOG: &[(&str, &[(&str, OptValKind)])] = &[
    ("schema", &[("directives", OptValKind::Bool)]),
    ("key-ordering", &[("ignored-keys", OptValKind::RegexList)]),
    (
        "quoted-strings",
        &[
            ("extra-required", OptValKind::RegexList),
            ("extra-required-flow", OptValKind::RegexList),
            ("extra-allowed", OptValKind::RegexList),
            (
                "quote-type",
                OptValKind::StrEnum(&["single", "double", "any", "bogus"]),
            ),
        ],
    ),
    (
        "line-length",
        &[
            ("max", OptValKind::Int),
            ("allow-non-breakable-words", OptValKind::Bool),
        ],
    ),
    (
        "comments",
        &[
            ("min-spaces-from-content", OptValKind::Int),
            ("max-spaces-from-content", OptValKind::Int),
        ],
    ),
    ("braces", &[("max-spaces-inside", OptValKind::Int)]),
    ("truthy", &[("check-keys", OptValKind::Bool)]),
    (
        "anchors",
        &[
            ("forbid-unused-anchors", OptValKind::Bool),
            ("forbid-ambiguous-anchor-alias-names", OptValKind::Bool),
            ("forbid-anchors-and-aliases", OptValKind::Bool),
            ("forbid-aliases", OptValKind::Bool),
        ],
    ),
    ("document-start", &[("present", OptValKind::Bool)]),
    ("trailing-spaces", &[]),
    (
        "octal-values",
        &[("forbid-implicit-octal", OptValKind::Bool)],
    ),
    (
        "tags",
        &[
            ("forbid-unsafe-tags", OptValKind::Bool),
            ("forbid-removed-types", OptValKind::Bool),
            ("allowed-tags", OptValKind::RegexList),
        ],
    ),
];

fn arb_rule() -> impl Strategy<Value = RuleCfg> {
    prop::sample::select(CATALOG).prop_flat_map(|(id, opts)| {
        let options: BoxedStrategy<Vec<(&'static str, OptVal)>> = if opts.is_empty() {
            Just(Vec::new()).boxed()
        } else {
            prop::collection::vec(
                prop::sample::select(opts.to_vec())
                    .prop_flat_map(|(key, kind)| arb_optval_for(key, kind)),
                0..=opts.len(),
            )
            .boxed()
        };
        prop_oneof![
            Just(Setting::Disable),
            Just(Setting::Enable),
            (prop::sample::select(LEVELS), options)
                .prop_map(|(level, options)| Setting::Leveled { level, options }),
        ]
        .prop_map(move |setting| RuleCfg { id, setting })
    })
}

fn arb_optval_for(
    key: &'static str,
    kind: OptValKind,
) -> impl Strategy<Value = (&'static str, OptVal)> {
    kind.arb().prop_map(move |value| (key, value))
}

fn arb_per_line() -> impl Strategy<Value = PerLineModel> {
    (
        prop::option::of(prop::sample::select(REGEX_POOL)),
        prop::option::of(arb_glob()),
        prop::collection::vec(prop::sample::select(PER_LINE_RULES), 0..3),
    )
        .prop_map(|(regex, path, rules)| PerLineModel { regex, path, rules })
}

fn arb_key_order() -> impl Strategy<Value = KeyOrderModel> {
    (
        prop::collection::vec(arb_glob(), 0..3),
        prop::sample::select(ORDER_PATHS),
        prop::collection::vec(
            prop::sample::select(&["a", "b"][..]).prop_map(str::to_owned),
            0..3,
        ),
        prop::option::of(prop::sample::select(&["sort", "keep", "bogus"][..])),
    )
        .prop_map(|(files, path, keys, unlisted)| KeyOrderModel {
            files,
            path,
            keys,
            unlisted,
        })
}

fn arb_sequence_order() -> impl Strategy<Value = SequenceOrderModel> {
    (
        prop::option::of(prop::collection::vec(arb_glob(), 0..3)),
        prop::sample::select(ORDER_PATHS),
        prop::option::of(prop::sample::select(&["a", ""][..])),
    )
        .prop_map(|(files, path, by)| SequenceOrderModel { files, path, by })
}

pub fn arb_config() -> impl Strategy<Value = ConfigModel> {
    (
        prop::collection::vec(arb_rule(), 0..6),
        prop::option::of(prop::collection::vec(
            prop::sample::select(&["vendor/**", "*.gen.yaml", "[", ""][..]),
            0..3,
        )),
        prop::option::of(prop::sample::select(LOCALES)),
        prop::collection::vec(arb_per_line(), 0..3),
        prop::option::of(prop::sample::select(&["enable", "disable", "bogus"][..])),
        prop::collection::btree_map(
            arb_glob(),
            prop::collection::vec(prop::sample::select(PER_LINE_RULES), 0..3),
            0..3,
        ),
        (
            prop::collection::vec(arb_key_order(), 0..3),
            prop::collection::vec(arb_sequence_order(), 0..3),
        ),
        prop::collection::vec(
            (
                prop::sample::select(&["schema.json", "../escape.json", "", "https://schemas.example.org/root.json", "http://schemas.example.org/root.json"][..]),
                prop::collection::vec(arb_glob(), 0..3),
            ),
            0..3,
        ),
        (
            prop::option::of(prop::sample::select(
                &["1", "100", "65535", "0", "-1", "70000", "\"80\"", "2.5"][..],
            )),
            prop::option::of(prop::sample::select(
                &["1", "4", "255", "0", "-1", "256", "\"2\"", "2.5"][..],
            )),
        ),
        prop::option::of(prop::sample::select(&["sha256:0000000000000000000000000000000000000000000000000000000000000000", "sha256:bad", "bogus"][..])),
    )
        .prop_map(
            |(
                rules,
                ignore,
                locale,
                per_line_ignores,
                all,
                per_file,
                (key_orders, sequence_orders),
                schemas,
                shared,
                schema_pin,
            )| {
                ConfigModel {
                    all,
                    // Drop duplicate rule ids: rendering the same id twice produces a
                    // duplicate `[rules.<id>]` table (a hard TOML error) or a duplicate YAML
                    // key, which would bounce a chunk of generated configs off the parser
                    // before they reach validation/normalisation/linting.
                    rules: dedup_rules(rules),
                    ignore: ignore.map(|patterns| patterns.into_iter().collect()),
                    locale,
                    per_line_ignores,
                    per_file_ignores: per_file.into_iter().collect(),
                    key_orders,
                    sequence_orders,
                    schemas,
                    shared,
                    schema_pin,
                }
            },
        )
}

fn dedup_rules(rules: Vec<RuleCfg>) -> Vec<RuleCfg> {
    let mut seen: Vec<&'static str> = Vec::new();
    let mut deduped = Vec::new();
    for rule in rules {
        if !seen.contains(&rule.id) {
            seen.push(rule.id);
            deduped.push(rule);
        }
    }
    deduped
}

fn render_optval_yaml(value: &OptVal) -> String {
    match value {
        OptVal::Bool(value, spelling) => {
            let spellings = if *value {
                [
                    "true", "True", "TRUE", "yes", "Yes", "YES", "on", "On", "ON",
                ]
            } else {
                [
                    "false", "False", "FALSE", "no", "No", "NO", "off", "Off", "OFF",
                ]
            };
            spellings[*spelling].to_string()
        }
        OptVal::Int(i) => i.to_string(),
        OptVal::Str(s) => format!("\"{s}\""),
        OptVal::List(items) => {
            let inner: Vec<String> = items.iter().map(|s| format!("\"{s}\"")).collect();
            format!("[{}]", inner.join(", "))
        }
    }
}

fn render_optval_toml(value: &OptVal) -> String {
    match value {
        OptVal::Bool(value, _) => value.to_string(),
        _ => render_optval_yaml(value),
    }
}

pub fn render_yaml(model: &ConfigModel) -> String {
    let mut out = String::new();
    if let Some(patterns) = &model.ignore {
        out.push_str("ignore:\n");
        for pattern in patterns {
            out.push_str(&format!("  - \"{pattern}\"\n"));
        }
    }
    if let Some(locale) = model.locale {
        out.push_str(&format!("locale: \"{locale}\"\n"));
    }
    out.push_str("rules:\n");
    for rule in &model.rules {
        match &rule.setting {
            Setting::Disable => out.push_str(&format!("  {}: disable\n", rule.id)),
            Setting::Enable => out.push_str(&format!("  {}: enable\n", rule.id)),
            Setting::Leveled { level, options } => {
                out.push_str(&format!("  {}:\n", rule.id));
                out.push_str(&format!("    level: \"{level}\"\n"));
                for (key, value) in options {
                    out.push_str(&format!(
                        "    {key}: {}\n",
                        render_optval_yaml(value)
                    ));
                }
            }
        }
    }
    out
}

/// Renders the lint-owned tables under `prefix`: `""` for the deprecated top-level shape,
/// with `ignore` for `exclude`, and `"lint."` for the current one.
pub fn render_toml(model: &ConfigModel, prefix: &str) -> String {
    let mut out = String::new();
    if let Some(patterns) = &model.ignore {
        let inner: Vec<String> = patterns.iter().map(|p| format!("\"{p}\"")).collect();
        let key = if prefix.is_empty() {
            "ignore"
        } else {
            "exclude"
        };
        out.push_str(&format!("{key} = [{}]\n", inner.join(", ")));
    }
    if let Some(locale) = model.locale {
        out.push_str(&format!("locale = \"{locale}\"\n"));
    }
    if let Some(value) = model.shared.0 {
        out.push_str(&format!("line-length = {value}\n"));
    }
    if let Some(value) = model.shared.1 {
        out.push_str(&format!("indent-width = {value}\n"));
    }
    // Scalar toggles belong under the inline [rules] table; leveled rules each get
    // their own [rules.<id>] table emitted afterwards so TOML stays well-formed.
    out.push_str(&format!("[{prefix}rules]\n"));
    if let Some(all) = model.all {
        out.push_str(&format!("ALL = \"{all}\"\n"));
    }
    for rule in &model.rules {
        match &rule.setting {
            Setting::Disable => out.push_str(&format!("{} = \"disable\"\n", rule.id)),
            Setting::Enable => out.push_str(&format!("{} = \"enable\"\n", rule.id)),
            Setting::Leveled { .. } => {}
        }
    }
    for rule in &model.rules {
        if let Setting::Leveled { level, options } = &rule.setting {
            out.push_str(&format!("[{prefix}rules.{}]\n", rule.id));
            out.push_str(&format!("level = \"{level}\"\n"));
            for (key, value) in options {
                out.push_str(&format!("{key} = {}\n", render_optval_toml(value)));
            }
        }
    }
    let quoted = |items: &[String]| {
        let inner: Vec<String> =
            items.iter().map(|item| format!("\"{item}\"")).collect();
        format!("[{}]", inner.join(", "))
    };
    for entry in &model.key_orders {
        out.push_str(&format!("[[{prefix}rules.key-ordering.orders]]\n"));
        out.push_str(&format!("files = {}\n", quoted(&entry.files)));
        out.push_str(&format!("path = '{}'\n", entry.path));
        out.push_str(&format!("keys = {}\n", quoted(&entry.keys)));
        if let Some(unlisted) = entry.unlisted {
            out.push_str(&format!("unlisted = \"{unlisted}\"\n"));
        }
    }
    for entry in &model.sequence_orders {
        out.push_str(&format!("[[{prefix}rules.sequence-ordering.orders]]\n"));
        if let Some(files) = &entry.files {
            out.push_str(&format!("files = {}\n", quoted(files)));
        }
        out.push_str(&format!("path = '{}'\n", entry.path));
        if let Some(by) = entry.by {
            out.push_str(&format!("by = '{by}'\n"));
        }
    }
    for (path, files) in &model.schemas {
        let key = if path.contains("://") { "url" } else { "path" };
        out.push_str(&format!(
            "[[{prefix}rules.schema.schemas]]\n{key} = '{path}'\nfiles = {}\n",
            quoted(files)
        ));
    }
    if let Some(pin) = model.schema_pin {
        out.push_str(&format!("[{prefix}rules.schema.pins]\n'https://schemas.example.org/root.json' = '{pin}'\n"));
    }
    // `per-line-ignores` is a top-level array of tables, TOML-only (the YAML path
    // rejects it), so it is rendered here but not in `render_yaml`.
    for entry in &model.per_line_ignores {
        out.push_str(&format!("[[{prefix}per-line-ignores]]\n"));
        if let Some(regex) = entry.regex {
            out.push_str(&format!("regex = \"{regex}\"\n"));
        }
        if let Some(path) = &entry.path {
            out.push_str(&format!("path = \"{path}\"\n"));
        }
        let inner: Vec<String> =
            entry.rules.iter().map(|r| format!("\"{r}\"")).collect();
        out.push_str(&format!("rules = [{}]\n", inner.join(", ")));
    }
    if !model.per_file_ignores.is_empty() {
        out.push_str(&format!("[{prefix}per-file-ignores]\n"));
        for (path, rules) in &model.per_file_ignores {
            let inner: Vec<String> = rules.iter().map(|r| format!("\"{r}\"")).collect();
            out.push_str(&format!("\"{path}\" = [{}]\n", inner.join(", ")));
        }
    }
    out
}
