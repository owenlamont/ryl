use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

macro_rules! rule_ids {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $id:literal,)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
        pub enum $name {
            $(#[serde(rename = $id)] $variant,)*
        }

        impl $name {
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $id,)*
                }
            }
        }
    };
}

macro_rules! fixable_rules {
    ($($variant:ident = $id:literal,)*) => {
        /// A fixable rule name accepted by `lint.unfixable`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
        pub enum FixRuleName {
            $(#[serde(rename = $id)] $variant,)*
        }

        impl FixRuleName {
            pub(super) fn parse(id: &str) -> Option<Self> {
                match id {
                    $($id => Some(Self::$variant),)*
                    _ => None,
                }
            }
        }

        /// A rule selector accepted by `lint.fixable`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
        pub enum FixableRuleSelector {
            #[serde(rename = "ALL")]
            All,
            $(#[serde(rename = $id)] $variant,)*
        }

        impl FixableRuleSelector {
            pub(super) const fn selects(self, rule: FixRuleName) -> bool {
                matches!(
                    (self, rule),
                    (Self::All, _) $(| (Self::$variant, FixRuleName::$variant))*
                )
            }
        }
    };
}

rule_ids! {
    /// A rule with an unsafe fix, accepted by `lint.extend-safe-fixes`.
    UnsafeFixRule {
        OctalValues = "octal-values",
        SchemaDependentValues = "schema-dependent-values",
        Truthy = "truthy",
    }
}

fixable_rules! {
    Braces = "braces",
    Brackets = "brackets",
    Colons = "colons",
    Commas = "commas",
    Comments = "comments",
    CommentsIndentation = "comments-indentation",
    DocumentEnd = "document-end",
    DocumentStart = "document-start",
    EmptyLines = "empty-lines",
    Hyphens = "hyphens",
    KeyOrdering = "key-ordering",
    NewLineAtEndOfFile = "new-line-at-end-of-file",
    NewLines = "new-lines",
    OctalValues = "octal-values",
    QuotedStrings = "quoted-strings",
    SchemaDependentValues = "schema-dependent-values",
    SequenceOrdering = "sequence-ordering",
    TrailingSpaces = "trailing-spaces",
    Truthy = "truthy",
    YamlDirective = "yaml-directive",
}

rule_ids! {
    /// A rule id, or `ALL` for every rule.
    RuleSelector {
        All = "ALL",
        Anchors = "anchors",
        BlockScalarChomping = "block-scalar-chomping",
        Braces = "braces",
        Brackets = "brackets",
        Colons = "colons",
        Commas = "commas",
        Comments = "comments",
        CommentsIndentation = "comments-indentation",
        DocumentEnd = "document-end",
        DocumentStart = "document-start",
        EmptyLines = "empty-lines",
        EmptyValues = "empty-values",
        FloatValues = "float-values",
        Hyphens = "hyphens",
        Indentation = "indentation",
        KeyDuplicates = "key-duplicates",
        KeyOrdering = "key-ordering",
        LineLength = "line-length",
        MergeKeys = "merge-keys",
        NewLineAtEndOfFile = "new-line-at-end-of-file",
        NewLines = "new-lines",
        OctalValues = "octal-values",
        QuotedStrings = "quoted-strings",
        SchemaDependentValues = "schema-dependent-values",
        SequenceOrdering = "sequence-ordering",
        Tags = "tags",
        Schema = "schema",
        TrailingSpaces = "trailing-spaces",
        Truthy = "truthy",
        UnicodeLineBreaks = "unicode-line-breaks",
        YamlDirective = "yaml-directive",
    }
}
