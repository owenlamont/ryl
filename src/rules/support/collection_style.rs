//! `ryl format`'s `[format] sequence-style` and `mapping-style`: flow collections
//! rewritten in block style and leaf block ones in flow style, each entry's text copied
//! as written; and `sequence-expand` / `mapping-expand`: flow collections respelled on
//! one line or one entry per line.

mod context;
mod input;
mod spelling;
mod target;
pub(crate) use context::RetainedContext;
pub(crate) use spelling::{Form, FragmentPart, Selected, Structure};

use ryl_yaml_parser::{Event, StructureStyle};

use crate::config_schema::{CollectionStyleTarget, ExpandTarget};
use crate::directives::disables_file;
use crate::lint::{LintProblem, Severity};
use crate::rules::support::span_utils::BytePos;
use crate::rules::{braces, brackets, indentation, quoted_strings};
use crate::text_version::Analysis;
use crate::text_version::model::NodeKind as Kind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub sequences: CollectionStyleTarget,
    pub mappings: CollectionStyleTarget,
    pub shape: Shape,
    pub indent: u8,
    pub width: u16,
    pub require_consistent_indent: bool,
}

/// The `[format]` settings that shape a respelled collection: the line-break targets for
/// flow sequences and mappings, brace padding, and the block layout settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub sequences: ExpandTarget,
    pub mappings: ExpandTarget,
    pub padding: usize,
    pub indent_sequences: bool,
    pub dash_on_own_line: bool,
}

/// Each scalar's width, by start, as the quote pass spells it once every collection is
/// in block style, for the keys a conversion to block moves out of flow context.
#[derive(Default)]
pub(crate) struct BlockSpellings(Vec<(usize, usize)>);

impl BlockSpellings {
    pub(crate) fn new(mut widths: Vec<(usize, usize)>) -> Self {
        widths.sort_unstable();
        Self(widths)
    }

    fn width(&self, start: usize) -> Option<usize> {
        self.0
            .binary_search_by_key(&start, |&(at, _)| at)
            .ok()
            .map(|index| self.0[index].1)
    }
}

/// Every collection in the proposed style, for quote planning before style selection.
pub(crate) struct UniformLayout {
    forms: Forms,
    root_keys: Vec<usize>,
}

impl crate::rules::quoted_strings::ConvertedLayout for UniformLayout {
    fn forms(&self) -> &Forms {
        &self.forms
    }

    fn generated_key(&self, _end: usize) -> bool {
        true
    }

    fn column(&self, start: usize) -> usize {
        // A key of the root mapping lands at column 0 in block style.
        usize::from(self.root_keys.binary_search(&start).is_err())
    }
}

impl Config {
    /// Whether any collection could change style or line breaks.
    #[must_use]
    pub fn restyles(&self) -> bool {
        self.sequences != CollectionStyleTarget::Preserve
            || self.mappings != CollectionStyleTarget::Preserve
            || self.shape.sequences != ExpandTarget::Preserve
            || self.shape.mappings != ExpandTarget::Preserve
    }
}

/// A collection the pass rewrites, or leaves alone for `refused`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub line: usize,
    pub column: usize,
    pub rule: &'static str,
    pub refused: Option<&'static str>,
    pub to_flow: bool,
}

impl Finding {
    /// Whether `recipe` puts text on other lines than it found it on.
    fn moves(&self, recipe: &Selected) -> bool {
        !self.to_flow || recipe.breaks()
    }

    fn restyled(site: &input::Site, rule: &'static str, to_flow: bool) -> Self {
        Self {
            line: site.line,
            column: site.column + 1,
            rule,
            refused: None,
            to_flow,
        }
    }

    #[must_use]
    pub fn into_problem(self) -> LintProblem {
        let reason = self
            .refused
            .expect("only a refused conversion becomes a problem");
        let change = if self.to_flow {
            "change line breaks"
        } else {
            "convert to block"
        };
        LintProblem {
            line: self.line,
            column: self.column,
            level: Severity::Error,
            message: format!("cannot {change} safely: {reason}"),
            rule: Some(self.rule),
            hidden_unsafe_fix: false,
        }
    }
}

#[must_use]
pub fn findings(
    input: Analysis<'_>,
    cfg: Config,
    indent: Option<&indentation::Config>,
) -> Vec<Finding> {
    settled(input, cfg, indent).findings
}

#[derive(Default)]
pub(crate) struct Forms(Vec<(usize, Form)>);

impl Forms {
    pub(crate) fn new(mut forms: Vec<(usize, Form)>) -> Self {
        forms.sort_unstable_by_key(|&(node, _)| node);
        Self(forms)
    }
    pub(crate) fn at(&self, node: usize) -> Option<Form> {
        self.0
            .binary_search_by_key(&node, |&(index, _)| index)
            .ok()
            .map(|index| self.0[index].1)
    }

    pub(crate) fn events<'a>(
        &'a self,
        input: Analysis<'a>,
    ) -> impl Iterator<Item = (Event<'a>, ryl_yaml_parser::Span)> + 'a {
        let mut node = 0;
        let mut selected = self.0.as_slice();
        input.event_iter().map(move |(event, span)| {
            let mut style = |retained| {
                selected
                    .first()
                    .copied()
                    .filter(|&(index, _)| index == node)
                    .map_or(retained, |(_, form)| {
                        selected = &selected[1..];
                        match form {
                            Form::Block => StructureStyle::Block,
                            Form::Flow => StructureStyle::Flow,
                        }
                    })
            };
            let event = match event {
                Event::SequenceStart(form, anchor, tag) => {
                    Event::SequenceStart(style(form), anchor, tag)
                }
                Event::MappingStart(form, anchor, tag) => {
                    Event::MappingStart(style(form), anchor, tag)
                }
                other => other,
            };
            node += usize::from(matches!(
                event,
                Event::Scalar(..)
                    | Event::Alias(..)
                    | Event::SequenceStart(..)
                    | Event::MappingStart(..)
            ));
            (event, span)
        })
    }
}

#[derive(Default)]
pub(crate) struct Plan {
    recipes: Vec<(Selected, usize)>,
    findings: Vec<Finding>,
    sites: Vec<input::Site>,
    nodes: Vec<crate::text_version::model::Node>,
    pending: Vec<usize>,
    /// Whether a recipe rewrote the line that set the file's width, so the sites
    /// after it wait for the layout that follows.
    pub(crate) resumes: bool,
    /// How many collections were pending when a refusal last made `reconsider`
    /// resume. It resumes again only for fewer, so each resume settles a collection.
    held_at: Option<usize>,
    comments: crate::rules::comments::Attachments,
    protected: Vec<bool>,
    retained_flow: Vec<bool>,
}

impl Plan {
    pub(crate) fn comment_spacing(
        &mut self,
        cfg: Option<&crate::rules::comments::Config>,
        permission: crate::format::layout::Permission<'_>,
    ) -> bool {
        self.recipes.iter_mut().fold(false, |changed, (recipe, _)| {
            recipe.comment_spacing(cfg, permission) || changed
        })
    }

    pub(crate) fn flow_spacing(
        &mut self,
        mappings: &crate::rules::support::flow_collection::ClosingPolicy<'_>,
        sequences: &crate::rules::support::flow_collection::ClosingPolicy<'_>,
    ) -> bool {
        let mut changed = false;
        for (recipe, _) in &mut self.recipes {
            changed |= recipe.flow_spacing(|node, kind, spaces| {
                let at = BytePos::new(self.sites[node].start);
                match kind {
                    crate::text_version::model::Container::Mapping => mappings,
                    crate::text_version::model::Container::Sequence => sequences,
                }
                .select((at, at, spaces))
                .unwrap_or(spaces)
            });
        }
        changed
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.recipes.is_empty()
    }

    /// The plan's collections in one style, or `None` with nothing to reconsider.
    pub(crate) fn uniform_layout(&self, form: Form) -> Option<UniformLayout> {
        (!self.pending.is_empty()).then(|| UniformLayout {
            forms: Forms::new(
                self.nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, node)| {
                        matches!(node.kind(), Kind::Sequence | Kind::Mapping)
                    })
                    .map(|(index, _)| (index, form))
                    .collect(),
            ),
            root_keys: (0..self.nodes.len())
                .filter(|&index| {
                    matches!(form, Form::Block) && self.root_mapping(index).is_some()
                })
                .map(|index| self.sites[index].start)
                .collect(),
        })
    }

    /// The root mapping that the node at `index` is a key of.
    fn root_mapping(&self, index: usize) -> Option<usize> {
        let node = &self.nodes[index];
        node.parent().filter(|&parent| {
            node.position().is_multiple_of(2)
                && self.nodes[parent].kind() == Kind::Mapping
                && self.nodes[parent].parent().is_none()
        })
    }

    /// The root mapping that has a key starting at `start`, and that mapping's column.
    pub(crate) fn root_mapping_of_key_at(
        &self,
        start: usize,
    ) -> Option<(usize, usize)> {
        let first = self.sites.partition_point(|site| site.start < start);
        (first..self.sites.len())
            .take_while(|&index| self.sites[index].start == start)
            .find_map(|index| self.root_mapping(index))
            .map(|root| (root, self.sites[root].column))
    }
    pub(crate) fn has_candidates(&self) -> bool {
        !self.recipes.is_empty() || !self.pending.is_empty()
    }

    fn covers(&self, index: usize) -> bool {
        self.covering(index).is_some()
    }

    /// The finding of the recipe that rewrites the collection at `index`.
    fn covering(&self, index: usize) -> Option<usize> {
        let site = &self.sites[index];
        let covering = self
            .recipes
            .partition_point(|(recipe, _)| recipe.range().end.get() < site.start);
        self.recipes
            .get(covering)
            .filter(|(recipe, _)| {
                let range = recipe.range();
                range.start.get() <= site.start && site.end <= range.end.get()
            })
            .map(|&(_, finding)| finding)
    }

    /// Whether no collection ends in flow style where `cfg` asks for block, and none
    /// keeps line breaks its target rejects, the conversions a refusal can name.
    pub(crate) fn settles(&self, cfg: Config) -> bool {
        self.findings
            .iter()
            .all(|finding| finding.refused.is_none())
            && self.sites.iter().enumerate().all(|(index, site)| {
                if self.protected[index] || self.retained_flow[index] {
                    return true;
                }
                let target = match self.nodes[index].kind() {
                    Kind::Mapping => cfg.mappings,
                    Kind::Sequence => cfg.sequences,
                    Kind::Scalar | Kind::Alias => return true,
                };
                target != CollectionStyleTarget::Block
                    || !self
                        .covering(index)
                        .map_or(site.flow, |finding| self.findings[finding].to_flow)
            })
    }

    pub(crate) fn reconsider(
        &mut self,
        source: Analysis<'_>,
        cfg: Config,
        (edits, trailing): (
            &[crate::format::layout::PlanEdit],
            &[crate::format::layout::PlanEdit],
        ),
        styles: &crate::rules::quoted_strings::Styles,
        (layout, targets): (&indentation::Layout<'_>, &indentation::Candidates),
        (block, flow): (
            &BlockSpellings,
            Option<&crate::rules::quoted_strings::FlowSpellings>,
        ),
    ) -> bool {
        let pending: Vec<_> = self
            .pending
            .iter()
            .copied()
            .filter(|&index| !self.covers(index))
            .collect();
        if pending.is_empty() {
            return false;
        }
        let presentation = crate::format::layout::projection::Projection::selected(
            source, edits, trailing,
        );
        // Indentation targets apply their gaps after this source projection.
        let coordinates = crate::format::layout::projection::Projection::new(
            source,
            if layout.is_converted() { &[] } else { edits },
        );
        let mut sites = self.sites.clone();
        for index in self.coordinate_sites(&pending) {
            let site = &mut sites[index];
            let position =
                layout.collection_position(site.start, targets, &coordinates);
            site.line = position.line + 1;
        }
        let position = |byte| layout.collection_position(byte, targets, &coordinates);
        let positions = pending.iter().map(|&index| {
            let before = source.text()[..self.sites[index].start]
                .trim_end_matches(is_space)
                .len();
            (before, position(before).column)
        });
        let geometry = indentation::CollectionGeometry::selected(positions.collect());
        let directives = source.directives();
        let enabled = |target, rule| {
            (!directives.disables_any(rule) && !disables_file(source.text()))
                .then_some(target)
        };
        let initial = input::Initial::new(source, &sites, &self.comments).selected(
            edits,
            styles,
            &presentation,
        );
        let planner = target::Planner::new(
            &self.nodes,
            initial,
            &geometry,
            enabled(cfg.sequences, brackets::ID),
            enabled(cfg.mappings, braces::ID),
            (usize::from(cfg.indent), usize::from(cfg.width)),
            cfg.shape,
        )
        .with_protection(&self.protected)
        .with_retained_flow(&self.retained_flow)
        .with_spellings(block, flow);
        let column = |byte| position(byte).column;
        let line = |byte| position(byte).line;
        let inferred = targets.inferred;
        self.resumes = false;
        let mut more = Vec::new();
        // Whether a refusal held a collection back.
        let mut held = false;
        let waiting = pending.len();
        for index in pending {
            let site = &self.sites[index];
            planner.indent_by(
                inferred
                    .filter(|inferred| inferred.line <= line(site.start))
                    .map_or(usize::from(cfg.indent), |inferred| inferred.width),
            );
            let document = document_holding(source, site.line);
            let place = placement(&self.nodes, &initial, index, column);
            let restyled = if let Some(recipe) = planner.flowed(index, &place) {
                Some((recipe, true))
            } else if targets.refused.get(document).is_some_and(Option::is_some) {
                held = true;
                None
            } else {
                planner.placed(index, &place)
            };
            if let Some((recipe, to_flow)) = restyled {
                let finding = self.findings.len();
                let rule = match self.nodes[index].kind() {
                    Kind::Mapping => braces::ID,
                    _ => brackets::ID,
                };
                self.findings.push(Finding::restyled(site, rule, to_flow));
                self.resumes = !layout.is_converted()
                    && inferred.is_some_and(|first| sets_width(&recipe, first, line));
                more.push((recipe, finding));
                if self.resumes {
                    break;
                }
            }
        }
        // A recipe can take a refusal away, in its own document or by removing the line
        // another document's width clashed with, so the layout of the recipes chosen
        // here decides for the collections a refusal held back.
        if held && !more.is_empty() && self.held_at.is_none_or(|last| waiting < last) {
            self.held_at = Some(waiting);
            self.resumes = true;
        }
        let changed = !more.is_empty();
        self.recipes.extend(more);
        self.recipes.sort_by_key(|(recipe, _)| recipe.range().start);
        changed
    }

    fn coordinate_sites(&self, pending: &[usize]) -> std::collections::BTreeSet<usize> {
        let mut needed = std::collections::BTreeSet::new();
        for &index in pending {
            needed.insert(index);
            if let Some(parent) = self.nodes[index].parent() {
                needed.insert(parent);
                if self.nodes[parent].kind() == Kind::Mapping {
                    needed.insert(
                        self.nodes[parent].children()[self.nodes[index].position() - 1],
                    );
                }
            }
        }
        needed
    }

    pub(crate) fn close_implicit(
        &mut self,
        source: Analysis<'_>,
        cfg: Config,
        edits: &[crate::format::layout::PlanEdit],
        styles: &crate::rules::quoted_strings::Styles,
        (layout, targets): (&indentation::Layout<'_>, &indentation::Candidates),
        flow: Option<&crate::rules::quoted_strings::FlowSpellings>,
    ) -> bool {
        if cfg.mappings != CollectionStyleTarget::Flow
            || source.directives().disables_any(braces::ID)
        {
            return false;
        }
        let geometry = indentation::CollectionGeometry::default();
        let projection =
            crate::format::layout::projection::Projection::new(source, edits);
        let planner = target::Planner::new(
            &self.nodes,
            input::Initial::new(source, &self.sites, &self.comments).selected(
                edits,
                styles,
                &projection,
            ),
            &geometry,
            Some(cfg.sequences),
            Some(cfg.mappings),
            (usize::from(cfg.indent), usize::from(cfg.width)),
            cfg.shape,
        )
        .with_protection(&self.protected)
        .with_retained_flow(&self.retained_flow)
        .with_flow_spellings(flow);
        let initial = input::Initial::new(source, &self.sites, &self.comments);
        let mut replacements = std::collections::HashMap::new();
        for part in self.selections().flat_map(Selected::fragments) {
            let FragmentPart::Structure(Structure::Start {
                node,
                kind: crate::text_version::model::Container::Mapping,
                form: Form::Block,
            }) = part
            else {
                continue;
            };
            let site = &self.sites[node];
            if site.flow
                && !site.braced
                && layout
                    .collection_form(node)
                    .is_some_and(|form| matches!(form, Form::Block))
                && let Some(body) = planner.implicit_body(
                    node,
                    layout
                        .collection_position(
                            initial.properties_start(self.nodes[node].children()[0]),
                            targets,
                            &projection,
                        )
                        .column,
                )
            {
                replacements.insert(node, body);
            }
        }
        if replacements.is_empty() {
            return false;
        }
        for &node in replacements.keys() {
            let site = &self.sites[node];
            self.findings
                .push(Finding::restyled(site, braces::ID, true));
        }
        for (recipe, _) in &mut self.recipes {
            recipe.replace_bodies(&mut replacements);
        }
        true
    }

    /// Drops each recipe that moves lines in a document `refuses` names, and whether
    /// any went.
    pub(crate) fn release(
        &mut self,
        input: Analysis<'_>,
        refuses: impl Fn(usize) -> bool,
    ) -> bool {
        let source_starts = document_start_lines(input);
        let source_lines = input.byte_line_starts();
        let selected = self.recipes.len();
        self.recipes.retain(|(recipe, finding)| {
            let line = source_lines
                .partition_point(|start| *start <= recipe.range().start.get());
            let document = source_starts.partition_point(|start| *start <= line) - 1;
            let finding = &mut self.findings[*finding];
            let kept = !(finding.moves(recipe) && refuses(document));
            if !kept {
                finding.refused = Some(target::REINDENT_REFUSAL);
            }
            kept
        });
        self.recipes.len() != selected
    }

    pub(crate) fn selections(&self) -> impl Iterator<Item = &Selected> {
        self.recipes.iter().map(|(recipe, _)| recipe)
    }

    pub(crate) fn span(&self, node: usize) -> std::ops::Range<BytePos> {
        let site = &self.sites[node];
        BytePos::new(site.start)..BytePos::new(site.end)
    }

    pub(crate) fn scalar_style(
        &self,
        node: usize,
    ) -> Option<ryl_yaml_parser::ScalarStyle> {
        self.sites[node].scalar
    }
}

pub(crate) fn settled(
    input: Analysis<'_>,
    cfg: Config,
    indent: Option<&indentation::Config>,
) -> Plan {
    settled_with_view(input, cfg, indent, None).0
}

pub(crate) fn settled_with_view<'a>(
    input: Analysis<'a>,
    cfg: Config,
    indent: Option<&indentation::Config>,
    quotes: Option<&quoted_strings::Config>,
) -> (Plan, Option<crate::format::layout::frame::FrameRows<'a>>) {
    let mut plan = select(input, cfg, quotes);
    let view = skip_reindent_dependent(
        input,
        &mut plan,
        indent,
        cfg.require_consistent_indent,
    );
    (plan, view)
}

/// Whether `cfg` can move or restyle any collection in `input`; a document whose every flow
/// collection is empty has none to expand.
fn may_restyle(input: Analysis<'_>, cfg: Config) -> bool {
    let (mut governed, mut filled) = (false, false);
    let mut events = input.event_values().peekable();
    while let Some(event) = events.next() {
        let (target, expand, style) = match event {
            Event::SequenceStart(style, ..) => {
                (cfg.sequences, cfg.shape.sequences, style)
            }
            Event::MappingStart(style, ..) => (cfg.mappings, cfg.shape.mappings, style),
            _ => continue,
        };
        if style == StructureStyle::Flow {
            governed |= expand != ExpandTarget::Preserve;
            filled |=
                !matches!(events.peek(), Some(Event::SequenceEnd | Event::MappingEnd));
        }
        if governed && filled
            || target == CollectionStyleTarget::Flow
            || target == CollectionStyleTarget::Block && style == StructureStyle::Flow
        {
            return true;
        }
    }
    false
}

fn select(
    input: Analysis<'_>,
    cfg: Config,
    quotes: Option<&quoted_strings::Config>,
) -> Plan {
    let buffer = input.text();
    if !cfg.restyles() {
        return Plan::default();
    }
    if !may_restyle(input, cfg) {
        return Plan::default();
    }
    if crate::fix::non_ascii_marker(buffer) {
        return Plan::default();
    }
    let directives = input.directives();
    let style = |target, rule| {
        (!directives.disables_any(rule) && !disables_file(buffer)).then_some(target)
    };
    let input::Tree {
        nodes,
        sites,
        comments,
    } = input::observe(input);
    let protected = protected_nodes(input, &sites);
    let retained_flow = retained_flow_collections(input, quotes, &nodes, &sites);
    let geometry = indentation::CollectionGeometry::default();
    let planner = target::Planner::new(
        &nodes,
        input::Initial::new(input, &sites, &comments),
        &geometry,
        style(cfg.sequences, brackets::ID),
        style(cfg.mappings, braces::ID),
        (usize::from(cfg.indent), usize::from(cfg.width)),
        cfg.shape,
    )
    .with_protection(&protected)
    .with_retained_flow(&retained_flow);
    let mut recipes = Vec::new();
    let mut findings = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        if protected[index] {
            continue;
        }
        let site = &sites[index];
        let finding = |refused, to_flow| Finding {
            line: site.line,
            column: site.column + 1,
            rule: if node.kind() == Kind::Mapping {
                braces::ID
            } else {
                brackets::ID
            },
            refused,
            to_flow,
        };
        if planner.refuses_comment(index) {
            findings.push(finding(Some("a comment is in the way"), true));
        }
        if !planner.outermost_candidate(index) {
            continue;
        }
        let outcome = planner.outermost(index, None);
        // A nested `flow` or line-break target needs final columns and spellings, so
        // `reconsider` converts the collection; a refusal is reported either way.
        let deferred = cfg.sequences == CollectionStyleTarget::Flow
            || cfg.mappings == CollectionStyleTarget::Flow
            || cfg.shape.sequences != ExpandTarget::Preserve
            || cfg.shape.mappings != ExpandTarget::Preserve;
        if deferred && outcome.is_ok() {
            continue;
        }
        findings.push(finding(outcome.as_ref().err().copied(), false));
        if let Ok(edit) = outcome {
            recipes.push((edit, findings.len() - 1));
        }
    }
    let pending = (0..nodes.len())
        .filter(|&index| planner.pending(index))
        .collect();
    recipes.sort_by_key(|(recipe, _)| recipe.range().start);
    Plan {
        recipes,
        findings,
        sites,
        nodes,
        pending,
        resumes: false,
        held_at: None,
        comments,
        protected,
        retained_flow,
    }
}

fn retained_flow_collections(
    input: Analysis<'_>,
    quotes: Option<&quoted_strings::Config>,
    nodes: &[crate::text_version::model::Node],
    sites: &[input::Site],
) -> Vec<bool> {
    let mut collections = vec![false; nodes.len()];
    if let Some(quotes) = quotes {
        let retained = quoted_strings::retained_flow_scalars(input, quotes);
        for (node, site) in nodes.iter().zip(sites) {
            if node.kind() == Kind::Scalar
                && retained.binary_search(&site.start).is_ok()
            {
                let parent = node
                    .parent()
                    .expect("retained flow scalars have collection parents");
                collections[parent] = true;
            }
        }
    }
    collections
}

/// Whether `recipe` rewrites the `first` indented line or adds a line above it. Either
/// changes the file's width and so every column after it, and the sites not yet decided
/// wait for the layout that follows.
fn sets_width(
    recipe: &spelling::Selected,
    first: indentation::InferredWidth,
    line: impl Fn(usize) -> usize,
) -> bool {
    let range = recipe.range();
    line(range.start.get()) < first.line
        && (first.line <= line(range.end.get()) || recipe.breaks())
}

/// Where the outermost collection `index` sits, given each byte's final `column`.
fn placement(
    nodes: &[crate::text_version::model::Node],
    initial: &input::Initial<'_>,
    index: usize,
    column: impl Fn(usize) -> usize,
) -> input::Placement {
    let before = nodes[index].parent().map_or_else(
        || initial.properties_start(index),
        |_| initial.lead_start(index),
    );
    let base = match nodes[index].parent() {
        _ if before == initial.properties_start(index) => before,
        // A mapping's column: its `?` or its first key's properties, never properties
        // the mapping carries on the line above.
        Some(parent) if nodes[parent].kind() == Kind::Mapping => {
            let first = nodes[parent].children()[0];
            let line = initial.line_content(initial.start_of(first));
            initial
                .properties_start(first)
                .max(line)
                .min(initial.start_of(parent))
        }
        // The column of the `-` the collection follows.
        _ => before - 1,
    };
    let line = column(initial.line_content(before));
    let final_column = column(before);
    let inline_marker = nodes[index].parent().is_none() && final_column > line;
    initial.placement(
        index,
        before,
        final_column,
        (column(base), line),
        inline_marker,
    )
}

fn document_holding(source: Analysis<'_>, line: usize) -> usize {
    source
        .parsed()
        .document_starts
        .partition_point(|&start| start < line)
        .saturating_sub(1)
}

fn skip_reindent_dependent<'a>(
    input: Analysis<'a>,
    plan: &mut Plan,
    indent: Option<&indentation::Config>,
    require_consistent_indent: bool,
) -> Option<crate::format::layout::frame::FrameRows<'a>> {
    let indent = indent.filter(|_| {
        plan.recipes
            .iter()
            .any(|(recipe, finding)| plan.findings[*finding].moves(recipe))
    })?;
    let (feasibility, view) = indentation::CollectionFeasibility::observe(
        input,
        indent,
        require_consistent_indent,
        plan,
    );
    (!plan.release(input, |document| feasibility.refuses(document))).then_some(view)
}

fn document_start_lines(input: Analysis<'_>) -> Vec<usize> {
    let mut starts: Vec<usize> = input
        .parsed()
        .document_starts
        .iter()
        .map(|start| start + 1)
        .collect();
    *starts
        .first_mut()
        .expect("a restyled collection has a document") = 1;
    starts
}

fn is_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r')
}

fn protected_nodes(input: Analysis<'_>, sites: &[input::Site]) -> Vec<bool> {
    let suppression = input.format_suppression();
    let starts = input.byte_line_starts();
    sites
        .iter()
        .map(|site| {
            let last = starts.partition_point(|&at| at < site.end).max(site.line);
            suppression.intersects(site.line, last)
        })
        .collect()
}
