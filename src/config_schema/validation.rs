use super::{
    KeyOrderEntry, KeyOrderingOptions, PerLineIgnore, QuotedStringsOptions,
    QuotedStringsRequired, QuotedStringsRequiredMode, RuleEntry, RuleOptions,
    RulesTable, SequenceOrderingOptions, TomlCommentsOptions, TomlKeyOrderingOptions,
    TomlQuotedStringsOptions,
};
use crate::config::validate_glob;
use crate::rules::support::key_path;

pub(super) fn validate_prose(entries: &[super::ProseEntry]) -> Result<(), String> {
    for entry in entries {
        let invalid = |problem| format!("invalid config: format.prose {problem}");
        if entry.files.is_empty() || entry.break_before.is_empty() {
            return Err(invalid(
                "requires non-empty files and break-before lists".to_owned(),
            ));
        }
        for glob in &entry.files {
            validate_glob(glob)
                .map_err(|err| invalid(format!("invalid files glob: {err}")))?;
        }
        key_path::parse(&entry.path).map_err(invalid)?;
        if entry
            .break_before
            .iter()
            .any(|token| token.is_empty() || token.chars().any(char::is_whitespace))
        {
            return Err(invalid(
                "break-before tokens must be non-empty and contain no whitespace"
                    .to_owned(),
            ));
        }
        for pattern in &entry.protected_patterns {
            crate::user_regex::compile(pattern).map_err(|err| {
                invalid(format!("invalid protected-patterns regex: {err}"))
            })?;
        }
    }
    Ok(())
}

/// Validate `per-line-ignores` entries: each needs at least one of `regex`/`path`, a
/// non-empty `rules` list, and valid `regex`/`path` patterns. Validating the patterns here
/// (the single fallible step) lets the runtime matcher build infallibly.
///
/// # Errors
/// Returns an error describing the first invalid entry.
pub fn validate_per_line_ignores(entries: &[PerLineIgnore]) -> Result<(), String> {
    for entry in entries {
        if entry.regex.is_none() && entry.path.is_none() {
            return Err(
                "invalid config: each per-line-ignores entry needs at least one of \
                 `regex` or `path`"
                    .to_string(),
            );
        }
        if entry.rules.is_empty() {
            return Err(
                "invalid config: per-line-ignores entry has an empty `rules` list"
                    .to_string(),
            );
        }
        if let Some(pattern) = entry.regex.as_deref() {
            crate::user_regex::compile(pattern).map_err(|err| {
                format!(
                    "invalid config: per-line-ignores `regex` '{pattern}' is invalid: {err}"
                )
            })?;
        }
        if let Some(pattern) = entry.path.as_deref() {
            validate_glob(pattern).map_err(|err| {
                format!(
                    "invalid config: per-line-ignores `path` '{pattern}' is invalid: {err}"
                )
            })?;
        }
    }
    Ok(())
}

pub trait QuotedStringsOptionSet {
    fn required(&self) -> Option<&QuotedStringsRequired>;
    fn extra_required(&self) -> Option<&[String]>;
    fn extra_allowed(&self) -> Option<&[String]>;
    fn extra_required_flow(&self) -> Option<&[String]> {
        None
    }
}

impl QuotedStringsOptionSet for QuotedStringsOptions {
    fn required(&self) -> Option<&QuotedStringsRequired> {
        self.required.as_ref()
    }

    fn extra_required(&self) -> Option<&[String]> {
        self.extra_required.as_deref()
    }

    fn extra_allowed(&self) -> Option<&[String]> {
        self.extra_allowed.as_deref()
    }
}

impl QuotedStringsOptionSet for TomlQuotedStringsOptions {
    fn extra_required_flow(&self) -> Option<&[String]> {
        self.extra_required_flow.as_deref()
    }
    fn required(&self) -> Option<&QuotedStringsRequired> {
        self.required.as_ref()
    }

    fn extra_required(&self) -> Option<&[String]> {
        self.extra_required.as_deref()
    }

    fn extra_allowed(&self) -> Option<&[String]> {
        self.extra_allowed.as_deref()
    }
}

pub trait KeyOrderingOptionSet {
    fn ignored_keys(&self) -> Option<&[String]>;
    fn orders(&self) -> &[KeyOrderEntry];
}

impl KeyOrderingOptionSet for KeyOrderingOptions {
    fn ignored_keys(&self) -> Option<&[String]> {
        self.ignored_keys.as_deref()
    }

    fn orders(&self) -> &[KeyOrderEntry] {
        &[]
    }
}

impl KeyOrderingOptionSet for TomlKeyOrderingOptions {
    fn ignored_keys(&self) -> Option<&[String]> {
        self.ignored_keys.as_deref()
    }

    fn orders(&self) -> &[KeyOrderEntry] {
        self.orders.as_deref().unwrap_or_default()
    }
}

impl<Q: QuotedStringsOptionSet, K, A, C, H, M, O: KeyOrderingOptionSet, E>
    RulesTable<Q, K, A, C, H, M, O, E>
{
    pub(super) fn validate(&self) -> Result<(), String> {
        validate_schema_rule(self.schema.as_ref())?;
        validate_key_ordering_rule(self.key_ordering.as_ref())?;
        validate_sequence_ordering_rule(self.sequence_ordering.as_ref())?;
        validate_quoted_strings_rule(self.quoted_strings.as_ref())?;
        Ok(())
    }

    pub(super) fn regex_count(&self) -> usize {
        let ignored_keys = rule_options(self.key_ordering.as_ref())
            .and_then(|options| options.specific.ignored_keys());
        let quoted = rule_options(self.quoted_strings.as_ref()).map(|o| &o.specific);
        [
            ignored_keys,
            quoted.and_then(Q::extra_required),
            quoted.and_then(Q::extra_required_flow),
            quoted.and_then(Q::extra_allowed),
        ]
        .into_iter()
        .flatten()
        .map(<[String]>::len)
        .sum()
    }
}

fn validate_schema_rule(
    entry: Option<&RuleEntry<super::SchemaOptions>>,
) -> Result<(), String> {
    let Some(options) = rule_options(entry) else {
        return Ok(());
    };
    for association in options.specific.schemas.iter().flatten() {
        if association.path.is_some() == association.url.is_some() {
            return Err("invalid config: schema association requires exactly one of path or url".to_owned());
        }
        #[cfg(not(feature = "schema-network"))]
        if association.url.is_some() {
            return Err("invalid config: schema: this build lacks network support (enable schema-network)".to_owned());
        }
    }
    for pin in options.specific.pins.iter().flat_map(|pins| pins.values()) {
        if !pin.strip_prefix("sha256:").is_some_and(|hex| {
            hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            return Err(
                "invalid config: schema pins require sha256:<64 hex>".to_owned()
            );
        }
    }
    for pattern in options
        .specific
        .schemas
        .iter()
        .flatten()
        .flat_map(|entry| &entry.files)
    {
        validate_glob(pattern).map_err(|err| {
            format!("invalid config: schema files glob '{pattern}': {err}")
        })?;
    }
    Ok(())
}

pub(super) fn validate_comments_rule(
    entry: Option<&RuleEntry<TomlCommentsOptions>>,
) -> Result<(), String> {
    let Some(options) = rule_options(entry) else {
        return Ok(());
    };
    let Some(max) = options.specific.max_spaces_from_content else {
        return Ok(());
    };
    let min = options.specific.min_spaces_from_content.unwrap_or(2);
    if max == 0 {
        return Err("invalid config: comments: \"max-spaces-from-content\" must be at least 1 (a comment needs whitespace before its \"#\")".to_string());
    }
    if max > 0 && min > max {
        return Err(format!(
            "invalid config: comments: \"max-spaces-from-content\" ({max}) is below \"min-spaces-from-content\" ({min}; it defaults to 2 when unset)"
        ));
    }
    Ok(())
}

fn validate_key_ordering_rule(
    entry: Option<&RuleEntry<impl KeyOrderingOptionSet>>,
) -> Result<(), String> {
    let Some(options) = rule_options(entry) else {
        return Ok(());
    };
    validate_orders(
        "key-ordering",
        options.specific.orders(),
        validate_key_order,
    )?;
    options
        .specific
        .ignored_keys()
        .map_or(Ok(()), validate_key_ordering_patterns)
}

fn validate_sequence_ordering_rule(
    entry: Option<&RuleEntry<SequenceOrderingOptions>>,
) -> Result<(), String> {
    let orders =
        rule_options(entry).and_then(|options| options.specific.orders.as_ref());
    validate_orders(
        "sequence-ordering",
        orders.map_or(&[], Vec::as_slice),
        |order| validate_selection(order.files.as_deref(), &order.path),
    )
}

fn validate_orders<T>(
    rule: &str,
    orders: &[T],
    validate: impl Fn(&T) -> Result<(), String>,
) -> Result<(), String> {
    for (index, order) in orders.iter().enumerate() {
        validate(order).map_err(|problem| {
            format!(
                "invalid config: entry {} of option \"orders\" of \"{rule}\" {problem}",
                index + 1
            )
        })?;
    }
    Ok(())
}

fn validate_selection(files: Option<&[String]>, path: &str) -> Result<(), String> {
    if files.is_some_and(<[String]>::is_empty) {
        return Err("has an empty `files` list".to_owned());
    }
    for pattern in files.into_iter().flatten() {
        validate_glob(pattern)
            .map_err(|err| format!("has an invalid `files` glob '{pattern}': {err}"))?;
    }
    key_path::parse(path)
        .map_err(|err| format!("has an invalid `path` '{path}': {err}"))?;
    Ok(())
}

fn validate_key_order(order: &KeyOrderEntry) -> Result<(), String> {
    validate_selection(Some(&order.files), &order.path)?;
    if order.keys.is_empty() {
        return Err("has an empty `keys` list".to_owned());
    }
    let mut seen = std::collections::HashSet::new();
    match order.keys.iter().find(|key| !seen.insert(*key)) {
        Some(key) => Err(format!("lists key '{key}' twice in `keys`")),
        None => Ok(()),
    }
}

fn validate_quoted_strings_rule(
    entry: Option<&RuleEntry<impl QuotedStringsOptionSet>>,
) -> Result<(), String> {
    let Some(options) = rule_options(entry) else {
        return Ok(());
    };
    let specific = &options.specific;
    validate_quoted_strings_semantics(
        quoted_strings_required_mode(specific.required()),
        specific.extra_required(),
        specific.extra_allowed(),
    )?;
    validate_regex_list(specific.extra_required_flow(), |text, err| {
        format!(
            "invalid config: regex \"{text}\" in option \"extra-required-flow\" of \"quoted-strings\" is invalid: {err}"
        )
    })
}

fn rule_options<T>(entry: Option<&RuleEntry<T>>) -> Option<&RuleOptions<T>> {
    match entry {
        Some(RuleEntry::Options(options)) => Some(options),
        Some(RuleEntry::Bool(_) | RuleEntry::Switch(_)) | None => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuotedStringsRequiredModeForValidation {
    True,
    False,
    OnlyWhenNeeded,
}

fn quoted_strings_required_mode(
    required: Option<&QuotedStringsRequired>,
) -> QuotedStringsRequiredModeForValidation {
    match required {
        None => QuotedStringsRequiredModeForValidation::True,
        Some(QuotedStringsRequired::Bool(true)) => {
            QuotedStringsRequiredModeForValidation::True
        }
        Some(QuotedStringsRequired::Bool(false)) => {
            QuotedStringsRequiredModeForValidation::False
        }
        Some(QuotedStringsRequired::Mode(
            QuotedStringsRequiredMode::OnlyWhenNeeded,
        )) => QuotedStringsRequiredModeForValidation::OnlyWhenNeeded,
    }
}

fn validate_key_ordering_patterns(patterns: &[String]) -> Result<(), String> {
    validate_regex_list(Some(patterns), |text, err| {
        format!(
            "invalid config: option \"ignored-keys\" of \"key-ordering\" contains invalid regex '{text}': {err}"
        )
    })
}

fn validate_quoted_strings_semantics(
    required: QuotedStringsRequiredModeForValidation,
    extra_required: Option<&[String]>,
    extra_allowed: Option<&[String]>,
) -> Result<(), String> {
    let extra_required_count = extra_required.map_or(0, <[String]>::len);
    let extra_allowed_count = extra_allowed.map_or(0, <[String]>::len);

    if matches!(required, QuotedStringsRequiredModeForValidation::True)
        && extra_allowed_count > 0
    {
        return Err(
            "invalid config: quoted-strings: cannot use both \"required: true\" and \"extra-allowed\""
                .to_string(),
        );
    }
    if matches!(required, QuotedStringsRequiredModeForValidation::True)
        && extra_required_count > 0
    {
        return Err(
            "invalid config: quoted-strings: cannot use both \"required: true\" and \"extra-required\""
                .to_string(),
        );
    }
    if matches!(required, QuotedStringsRequiredModeForValidation::False)
        && extra_allowed_count > 0
    {
        return Err(
            "invalid config: quoted-strings: cannot use both \"required: false\" and \"extra-allowed\""
                .to_string(),
        );
    }

    validate_regex_list(extra_required, |text, err| {
        format!(
            "invalid config: regex \"{text}\" in option \"extra-required\" of \"quoted-strings\" is invalid: {err}"
        )
    })?;
    validate_regex_list(extra_allowed, |text, err| {
        format!(
            "invalid config: regex \"{text}\" in option \"extra-allowed\" of \"quoted-strings\" is invalid: {err}"
        )
    })?;

    Ok(())
}

fn validate_regex_list(
    patterns: Option<&[String]>,
    invalid_regex: impl Fn(&str, regex::Error) -> String,
) -> Result<(), String> {
    let Some(patterns) = patterns else {
        return Ok(());
    };

    for text in patterns {
        crate::user_regex::compile(text).map_err(|err| invalid_regex(text, err))?;
    }

    Ok(())
}
