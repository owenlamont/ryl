use std::collections::HashMap;

pub(super) use super::input::Initial;
use crate::rules::support::collection_style::RetainedContext;
use crate::rules::support::line_syntax::starts_with_document_marker;
use crate::text_version::model::Scalar;
use ryl_yaml_parser::ScalarStyle;

use super::{
    Config, QuoteRetention, QuoteStyle, QuoteType, RequiredMode, Spelling,
    contains_non_printable, contains_plain_indicator_token, plain_scalar_equivalent,
    value_needs_double_quotes_for_content,
};

#[derive(Clone, Copy)]
pub(super) struct Placement {
    pub(super) context: RetainedContext,
    pub(super) column: crate::rules::indentation::RetainedColumn,
    pub(super) colon: crate::rules::colons::Context,
}

pub(super) enum Verdict {
    /// Plain where the rule asks for quotes.
    Unquoted,
    /// Quoted where a plain scalar reads the same.
    Redundant,
    /// Redundant, but allowed; `check` accepts either quote character here.
    Allowed,
    WrongQuotes,
}

/// One scalar the rule covers. `check` reports its verdict and a fix writes its spelling.
pub(super) struct Candidate<'a> {
    pub(super) config: &'a Config,
    pub(super) model: &'a Scalar<'a>,
    pub(super) initial: Initial<'a>,
    pub(super) placement: Placement,
    /// The file's quotes under `quote-type = "consistent"`, once a scalar has set them.
    pub(super) consistent: &'a mut Option<QuoteStyle>,
    pub(super) cache: &'a mut HashMap<String, bool>,
}

impl Candidate<'_> {
    pub(super) fn verdict(&mut self) -> Option<Verdict> {
        let Some(quotes) = self.initial.quotes() else {
            return self
                .config
                .requirements
                .requires(self.model, self.placement.context)
                .then_some(Verdict::Unquoted);
        };
        if self.config.required == RequiredMode::OnlyWhenNeeded
            && !self.model.value().is_empty()
            && !self.needs_quotes()
            && self.model.plain_is_string()
        {
            let allowed = self.config.retention == QuoteRetention::Existing
                || self
                    .config
                    .requirements
                    .requires(self.model, self.placement.context)
                || self.config.requirements.allows(self.model)
                || self.initial.escape_exempt(self.config);
            return Some(if allowed {
                Verdict::Allowed
            } else {
                Verdict::Redundant
            });
        }
        (self.expected(quotes) != quotes).then_some(Verdict::WrongQuotes)
    }

    pub(super) fn spelling(mut self) -> Option<Spelling> {
        let value = self.model.value();
        let current = self.initial.quotes();
        let target = match (self.verdict(), current, self.config.avoid_escapes) {
            (Some(Verdict::Redundant), ..) => return Some(Spelling::plain(value)),
            (None, None, _) => return None,
            (_, _, Some(preferred)) => self.ladder(preferred),
            (_, Some(quotes), None) => self.expected(quotes),
            (_, None, None) => self.preferred(QuoteStyle::Single),
        };
        if current == Some(target) {
            return None;
        }
        if self.config.avoid_escapes.is_some()
            && self.initial.multiline()
            && (current.is_none()
                || target == QuoteStyle::Single
                || self.config.retention == QuoteRetention::Existing)
        {
            return Some(self.initial.requoted(target));
        }
        (target == QuoteStyle::Double || !value_needs_double_quotes_for_content(value))
            .then(|| Spelling::quoted(value, target))
    }

    /// The configured quotes, or `current` where the configuration leaves the choice open.
    fn preferred(&mut self, current: QuoteStyle) -> QuoteStyle {
        match self.config.quote_type {
            QuoteType::Any => current,
            QuoteType::Single => QuoteStyle::Single,
            QuoteType::Double => QuoteStyle::Double,
            QuoteType::Consistent => *self.consistent.get_or_insert(current),
        }
    }

    /// The quotes a scalar in `current` quotes should have, exceptions included.
    fn expected(&mut self, current: QuoteStyle) -> QuoteStyle {
        if self.initial.escape_exempt(self.config) {
            return current;
        }
        let preferred = self.preferred(current);
        if self.config.allow_quoted_quotes && self.holds_other_quote(current) {
            current
        } else {
            preferred
        }
    }

    fn holds_other_quote(&self, current: QuoteStyle) -> bool {
        self.model.value().contains(match current {
            QuoteStyle::Single => '"',
            QuoteStyle::Double => '\'',
        })
    }

    /// The quotes the formatter writes, after prettier's YAML rule.
    fn ladder(&self, preferred: QuoteStyle) -> QuoteStyle {
        let value = self.model.value();
        if self.initial.escapes(self.config) {
            QuoteStyle::Double
        } else if value.contains('"') {
            QuoteStyle::Single
        } else if value.contains('\'')
            && !value.contains('\\')
            && !value_needs_double_quotes_for_content(value)
        {
            QuoteStyle::Double
        } else {
            preferred
        }
    }

    fn needs_quotes(&mut self) -> bool {
        let value = self.model.value();
        let double = self.initial.style == ScalarStyle::DoubleQuoted;
        self.placement.colon.adjacent()
            || value.contains('\u{feff}')
            || marker_needs_quotes(value, self.placement.column, self.placement.colon)
            || (self.placement.context.in_flow()
                && (marker_needs_column(value)
                    || value.contains([',', '[', ']', '{', '}'])))
            || contains_plain_indicator_token(value)
            || (double
                && (value.contains('\t')
                    || contains_non_printable(value)
                    || self.initial.escaped_line_ending()))
            || !self.cache.get(value).copied().unwrap_or_else(|| {
                let equivalent = plain_scalar_equivalent(value);
                self.cache.insert(value.to_owned(), equivalent);
                equivalent
            })
    }
}

pub(super) fn skip_scalar(
    config: &Config,
    style: ScalarStyle,
    model: &Scalar<'_>,
    context: RetainedContext,
) -> bool {
    let flow_required = || config.requirements.requires_in_flow(model.value(), context);
    matches!(style, ScalarStyle::Literal | ScalarStyle::Folded)
        || (style == ScalarStyle::Plain
            && !config.requirements.may_quote_plain(context))
        || (model.is_key() && !config.check_keys && !flow_required())
        || (model.has_core_tag()
            && !(model.has_string_tag()
                && !model.value().is_empty()
                && flow_required()))
        || (style == ScalarStyle::Plain
            && !model.plain_is_string()
            && !model.has_string_tag())
}

pub(super) fn marker_needs_column(value: &str) -> bool {
    starts_with_document_marker(value)
}

pub(super) fn marker_needs_quotes(
    value: &str,
    column: crate::rules::indentation::RetainedColumn,
    colon: crate::rules::colons::Context,
) -> bool {
    column.at_zero()
        && marker_needs_column(value)
        && (value.len() != 3 || !colon.follows())
}
