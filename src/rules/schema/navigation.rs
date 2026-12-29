use std::path::Path;

use jsonschema::Draft;
use referencing::Resolver;
use ryl_yaml_parser::Event;
use serde_json::Value;

use super::projection::{self, Projection};
use super::{Association, directives, selected_association};
use crate::config::YamlLintConfig;
use crate::text_version::TextVersion;

#[derive(Clone)]
pub(super) struct Schema<'a> {
    pub(super) value: &'a Value,
    pub(super) draft: Draft,
    resolver: Resolver<'a>,
}

impl<'a> Schema<'a> {
    pub(super) fn root(association: &'a Association) -> Self {
        let (value, resolver, draft) = association
            .registry
            .resolver(association.root_uri.clone())
            .lookup(&format!("#{}", association.fragment))
            .expect("prepared registry contains the root")
            .into_inner();
        Self {
            value,
            draft,
            resolver,
        }
    }

    pub(super) fn child(&self, value: &'a Value) -> Option<Self> {
        let draft = self.draft.detect(value);
        let subresource = draft.create_resource_ref(value);
        let resolver = self.resolver.in_subresource(subresource).ok();
        resolver.map(|resolver| Self {
            value,
            draft,
            resolver,
        })
    }

    pub(super) fn reference(&self) -> Option<&'a str> {
        self.value.get("$ref").and_then(Value::as_str)
    }

    pub(super) fn reference_replaces_schema(&self) -> bool {
        matches!(self.draft, Draft::Draft4 | Draft::Draft6 | Draft::Draft7)
            && self.value.get("$ref").is_some()
    }

    pub(super) fn resolve(
        &self,
        association: &'a Association,
        reference: &str,
    ) -> Option<Self> {
        let (resource, fragment) =
            reference.rsplit_once('#').unwrap_or((reference, ""));
        let registry = &association.registry;
        let base = registry.resolve_uri(&self.resolver.base_uri().borrow(), resource);
        let target = base.and_then(|base| {
            registry
                .resolver(base.as_ref().clone())
                .lookup(&format!("#{fragment}"))
        });
        target.ok().map(|target| {
            let (value, resolver, draft) = target.into_inner();
            Self {
                value,
                draft,
                resolver,
            }
        })
    }
}

pub(super) fn pointer_tokens(pointer: &str) -> Vec<String> {
    pointer
        .split('/')
        .skip(1)
        .map(|token| token.replace("~1", "/").replace("~0", "~"))
        .collect()
}

/// The first result of `find` over the documents that have a prepared schema.
pub(super) fn find_in_documents<'a, T>(
    config: &'a YamlLintConfig,
    path: &Path,
    version: &TextVersion<'_>,
    find: impl Fn(&'a Association, Projection) -> Option<T>,
) -> Option<T> {
    let fallback = config.schema_for(path);
    let headers = config
        .schema_directives()
        .then(|| directives::headers(version.analysis()));
    let mut events = version
        .analysis()
        .event_iter()
        .filter(|(event, _)| !matches!(event, Event::Comment(..)))
        .peekable();
    let mut budget = projection::Budget::default();
    let mut document = 0;
    while let Some((start, yaml_version)) = projection::next_document(&mut events) {
        let selected = headers
            .as_ref()
            .and_then(|headers| headers.get(document))
            .and_then(Option::as_ref)
            .and_then(|header| header.value.as_deref());
        document += 1;
        let Some(association) = selected_association(config, fallback, selected) else {
            continue;
        };
        match projection::document(&mut events, &mut budget, start, yaml_version) {
            Ok(projected) => {
                if let Some(found) = find(association, projected) {
                    return Some(found);
                }
            }
            Err(_) if budget.exhausted() => return None,
            Err(_) => {}
        }
    }
    None
}
