use std::collections::{HashMap, HashSet};

use crate::config_schema::ExpandTarget;
use crate::fix::{PassTracking, Passes};
use crate::rules::support::collection_style;
use crate::rules::support::span_utils::BytePos;
use crate::rules::{
    braces, brackets, colons, commas, comments, comments_indentation, document_end,
    document_start, empty_lines, hyphens, indentation, quoted_strings, trailing_spaces,
};
use crate::text_version::Analysis;
use crate::text_version::TextVersion;
use crate::text_version::edits::Edit;

pub(crate) mod facts;
mod folding;
pub(crate) mod frame;
mod guard;
mod key_length;
pub(crate) mod line_endings;
use folding::FoldBreak;
use guard::Guard;
pub(crate) use guard::Permission;
mod pieces;
pub(crate) mod projection;
mod properties;
pub(crate) use key_length::{MAX_KEY_CHARACTERS, overlong_key_edits};
pub(crate) use pieces::Piece;
pub(crate) use pieces::PlanEdit;
pub(crate) use pieces::Replacement;
pub(crate) use pieces::RetainedPart;
use pieces::plan_edit;
pub(crate) mod stats;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Fallback {
    ScalarInteraction,
    Overlap,
    Refusal,
    Verification,
    DryEdits,
    /// The key at this byte would outgrow YAML's limit.
    OverlongKey(usize),
    Unsafe(crate::text_version::Refusal),
}

struct LayoutTargets<'a>(DocumentPlan<'a>);
struct LineTargets<'a>(DocumentPlan<'a>);
struct EmitPlan<'a>(DocumentPlan<'a>);

struct LayoutCandidates<'a> {
    input: Analysis<'a>,
    layout: indentation::Layout<'a>,
    targets: indentation::Candidates,
    presentation: Presentation,
    config: indentation::Config,
}

struct DocumentPlan<'a> {
    input: Analysis<'a>,
    layout: indentation::Layout<'a>,
    targets: indentation::Targets,
    edits: Vec<PlanEdit>,
    boundaries: Vec<Edit>,
    styles: quoted_strings::Styles,
    magic: comments::Magic,
    endings: line_endings::Target,
    dirty: bool,
    removed: Vec<std::ops::Range<usize>>,
    folds: Vec<FoldBreak>,
    refused: Vec<indentation::Refusal>,
    inconsistent: Vec<indentation::Violation>,
    guard: Option<Box<Guard>>,
    quotes_refused: bool,
}

struct FoldSite {
    full: std::ops::Range<usize>,
    quotes: usize,
    tail: folding::Tail,
    before_indent: bool,
}

pub(crate) fn format<'a>(
    source: &mut TextVersion<'a>,
    passes: &Passes<'_>,
    tracking: &mut PassTracking<'_>,
) -> Result<TextVersion<'a>, Fallback> {
    if passes.preserve_events {
        return format_document_refused(source, passes, tracking)
            .map(|(output, _)| output);
    }
    let mut current = None;
    (0..crate::fix::FIX_PIPELINE_MAX_PASSES)
        .find_map(|_| {
            let input = current.as_mut().unwrap_or(&mut *source);
            match format_document_refused(input, passes, tracking) {
                Ok((output, false)) => {
                    current = Some(output);
                    None
                }
                result => Some(result.map(|(output, _)| output)),
            }
        })
        .unwrap_or(Err(Fallback::Refusal))
}

/// What [`crate::format::unfixed`] reports, on the plan's output lines: each kept dash,
/// each refused document, each consistent-width violation, whether collections settled,
/// and whether quotes were refused.
type Kept = (
    Vec<indentation::KeptDash>,
    Vec<indentation::Refusal>,
    Vec<(usize, usize)>,
    bool,
    bool,
);

/// The emitted candidate, or `None` for a clean plan, with the layout facts to remember.
fn prepare_candidate(
    input: Analysis<'_>,
    passes: &Passes<'_>,
    quotes: &mut HashMap<String, bool>,
) -> Result<(Option<String>, Kept), Fallback> {
    let mut settled = true;
    if let Some(cfg) = passes.collection_style {
        let (mut collections, observed) = collection_style::settled_with_view(
            input,
            cfg,
            passes.indentation.as_ref(),
            passes.quoted_strings.as_ref(),
        );
        if collections.has_candidates() {
            return prepare_converted(
                input,
                passes,
                quotes,
                cfg,
                &mut collections,
                observed,
            );
        }
        settled = collections.settles(cfg)
            && crate::fix::non_ascii_marker(input.text()).is_none();
    }
    if blank_stream(input.text(), passes) {
        stats::count(stats::Counter::Plan);
        Ok((Some(String::new()), Kept::default()))
    } else {
        let EmitPlan(plan) = EmitPlan::new(input, passes, quotes)?;
        let consistent = plan.dirty
            || !passes.indentation.is_some_and(|cfg| {
                cfg.requires_consistency()
                    && !plan.layout.consistent_except(&cfg, &plan.refused)
            });
        consistent
            .then_some(())
            .ok_or(Fallback::Refusal)
            .and_then(|()| {
                let mut kept = plan.kept();
                kept.3 = settled;
                if !plan.dirty {
                    return Ok((None, kept));
                }
                plan.emit().map(|text| (Some(text), kept))
            })
    }
}

fn prepare_converted<'a>(
    input: Analysis<'a>,
    passes: &Passes<'_>,
    cache: &mut HashMap<String, bool>,
    config: collection_style::Config,
    collections: &mut collection_style::Plan,
    observed: Option<ConvertedLines<'a>>,
) -> Result<(Option<String>, Kept), Fallback> {
    if !collections.is_empty() {
        stats::count(stats::Counter::Plan);
        return prepare_selected(
            input,
            passes,
            cache,
            config,
            collections,
            true,
            observed,
        );
    }
    LayoutCandidates::observe(input, passes, cache)
        .and_then(|candidates| candidates.settle(passes))
        .and_then(|LayoutTargets(plan)| {
            let trailing = plan.settled_source_edits(passes);
            if collections.reconsider(
                input,
                config,
                (&plan.edits, &trailing),
                &plan.styles,
                (&plan.layout, plan.targets.candidates()),
                (
                    &block_spellings(input, passes, cache, collections),
                    flow_spellings(input, passes, cache, collections).as_ref(),
                ),
            ) {
                drop(plan);
                prepare_selected(input, passes, cache, config, collections, false, None)
            } else {
                finish_candidate(
                    LayoutTargets(plan),
                    passes,
                    std::mem::take(collections),
                )
            }
        })
}

fn prepare_selected<'a>(
    input: Analysis<'a>,
    passes: &Passes<'_>,
    cache: &mut HashMap<String, bool>,
    config: collection_style::Config,
    collections: &mut collection_style::Plan,
    initially_selected: bool,
    observed: Option<ConvertedLines<'a>>,
) -> Result<(Option<String>, Kept), Fallback> {
    converted_presentation(input, passes, cache, collections, observed).and_then(
        |(mut presentation, retained)| {
            let spellings = std::mem::take(&mut presentation.edits);
            let (frame, rows) = retained.unwrap_or_else(|| {
                frame::Frame::with_edits(
                    input,
                    input.byte_line_starts(),
                    collections,
                    &spellings,
                )
            });
            converted_targets(input, passes, frame, rows, presentation).and_then(
                |LayoutTargets(plan)| {
                    if plan.releases(collections) {
                        drop(plan);
                        return prepare_selected(
                            input,
                            passes,
                            cache,
                            config,
                            collections,
                            initially_selected,
                            None,
                        );
                    }
                    let trailing = plan.settled_source_edits(passes);
                    let flow = flow_spellings(input, passes, cache, collections);
                    let resumed = collections.resumes;
                    let native = (initially_selected || resumed)
                        && collections.reconsider(
                            input,
                            config,
                            (&spellings, &trailing),
                            &plan.styles,
                            (&plan.layout, plan.targets.candidates()),
                            (
                                &block_spellings(input, passes, cache, collections),
                                flow.as_ref(),
                            ),
                        );
                    if resumed && native {
                        drop(plan);
                        return prepare_selected(
                            input,
                            passes,
                            cache,
                            config,
                            collections,
                            false,
                            None,
                        );
                    }
                    let implicit = collections.close_implicit(
                        input,
                        config,
                        &spellings,
                        &plan.styles,
                        (&plan.layout, plan.targets.candidates()),
                        flow.as_ref(),
                    );
                    if native || implicit {
                        drop(plan);
                        finish_selected(input, passes, cache, collections)
                    } else {
                        finish_candidate(
                            LayoutTargets(plan),
                            passes,
                            std::mem::take(collections),
                        )
                    }
                },
            )
        },
    )
}

fn finish_selected(
    input: Analysis<'_>,
    passes: &Passes<'_>,
    cache: &mut HashMap<String, bool>,
    collections: &mut collection_style::Plan,
) -> Result<(Option<String>, Kept), Fallback> {
    converted_presentation(input, passes, cache, collections, None).and_then(
        |(mut presentation, retained)| {
            let spellings = std::mem::take(&mut presentation.edits);
            let (frame, rows) = retained.unwrap_or_else(|| {
                frame::Frame::with_edits(
                    input,
                    input.byte_line_starts(),
                    collections,
                    &spellings,
                )
            });
            // `close_implicit` already ran: a plan reconsidered after a select-time
            // conversion has no `flow` mapping target for it to act on.
            converted_targets(input, passes, frame, rows, presentation).and_then(
                |targets| {
                    if targets.0.releases(collections) {
                        drop(targets);
                        return finish_selected(input, passes, cache, collections);
                    }
                    finish_candidate(targets, passes, std::mem::take(collections))
                },
            )
        },
    )
}

type ConvertedLines<'a> = frame::FrameRows<'a>;

fn converted_presentation<'a>(
    input: Analysis<'a>,
    passes: &Passes<'_>,
    cache: &mut HashMap<String, bool>,
    collections: &mut collection_style::Plan,
    observed: Option<ConvertedLines<'a>>,
) -> Result<(Presentation, Option<ConvertedLines<'a>>), Fallback> {
    let view = frame::View::new(input, collections, &[], observed);
    let presentation = Presentation::pre_scan_view(input, passes, cache, Some(&view));
    let retained = view.into_lines();
    presentation.and_then(|mut presentation| {
        presentation.spacing(
            input,
            passes.colons,
            passes.hyphens,
            passes.property_order,
        );
        presentation.settle().map(|()| {
            let changed = presentation.collection_spacing(passes, collections);
            let retained =
                retained.filter(|_| presentation.edits.is_empty() && !changed);
            (presentation, retained)
        })
    })
}

fn converted_targets<'a>(
    input: Analysis<'a>,
    passes: &Passes<'_>,
    frame: frame::Frame,
    rows: Vec<VirtualLine<'a>>,
    mut presentation: Presentation,
) -> Result<LayoutTargets<'a>, Fallback> {
    let cfg = passes.indentation.unwrap_or_else(|| {
        indentation::Config::new(
            indentation::SpacesSetting::Consistent,
            indentation::IndentSequencesSetting::Whatever,
            false,
        )
    });
    let mut layout = indentation::Layout::converted(
        input,
        &cfg,
        frame,
        rows,
        passes.directive_scope,
    );
    layout.trimmed = passes.trailing_spaces;
    layout.place_comments(passes.comments_indentation);
    layout.restyle(presentation.restyled());
    presentation.comments(input, passes, &mut layout);
    presentation
        .settle()
        .and_then(|()| {
            layout.prepared_targets(
                &cfg,
                &presentation.edits,
                &presentation.styles,
                passes.line_length.is_some(),
            )
        })
        .and_then(|targets| {
            LayoutCandidates {
                input,
                layout,
                targets,
                presentation,
                config: cfg,
            }
            .settle(passes)
        })
}

fn finish_candidate(
    targets: LayoutTargets<'_>,
    passes: &Passes<'_>,
    collections: collection_style::Plan,
) -> Result<(Option<String>, Kept), Fallback> {
    let selected = !collections.is_empty();
    let settled = passes.collection_style.is_none_or(|cfg| {
        collections.settles(cfg)
            && crate::fix::non_ascii_marker(targets.0.input.text()).is_none()
    });
    drop(collections);
    targets
        .finish_lines(passes)
        .and_then(|targets| targets.fold(passes))
        .and_then(|EmitPlan(plan)| {
            let mut kept = plan.kept();
            kept.3 = settled;
            if !plan.dirty && !selected {
                return Ok((None, kept));
            }
            plan.emit().map(|text| (Some(text), kept))
        })
}

/// The plan of `source` emitted, and whether it settled: a format plan always does, while
/// a lint fix, whose rule options can contradict each other, settles once its output
/// replans clean.
fn format_document_refused<'a>(
    source: &mut TextVersion<'a>,
    passes: &Passes<'_>,
    tracking: &mut PassTracking<'_>,
) -> Result<(TextVersion<'a>, bool), Fallback> {
    let mut quotes = HashMap::new();
    let prepared = prepare_candidate(source.analysis(), passes, &mut quotes);
    let (prepared, kept) = match prepared {
        Err(Fallback::OverlongKey(start)) => {
            let refusal = source
                .analysis()
                .refusal_at(start, "this implicit key would exceed 1024 characters");
            source.refuse(refusal);
            (None, Kept::default())
        }
        prepared => prepared?,
    };
    let Some(text) = prepared else {
        remember(tracking, source, passes.indentation, kept);
        source.release_tokens();
        source.mark_strict_valid();
        return Ok((
            std::mem::replace(source, TextVersion::new(String::new())),
            true,
        ));
    };
    // The reference parser reads such a line as a marker where ryl's parser does not, so no
    // check of ours can vouch for the output.
    if crate::fix::non_ascii_marker(&text).is_some() {
        return Err(Fallback::Unsafe(crate::fix::marker_refusal(
            source.analysis(),
        )));
    }
    source.release_layout();
    let mut output = TextVersion::new(text);
    stats::count(stats::Counter::Emit);
    output.mark_strict_valid();
    if !passes.preserve_events
        && EmitPlan::new(output.analysis(), passes, &mut quotes)
            .is_ok_and(|replan| replan.0.dirty)
    {
        stats::count(stats::Counter::Rollback);
        return (output.analysis().text() != source.analysis().text())
            .then_some((output, false))
            .ok_or(Fallback::DryEdits);
    }
    remember(tracking, &output, passes.indentation, kept);
    output.release_tokens();
    *source = TextVersion::new(String::new());
    Ok((output, true))
}

/// Each scalar's width as the quote pass spells it with every collection in block style,
/// for the planner to measure the keys a conversion moves out of flow; one extra quote
/// pass, run only with collections left to reconsider.
fn block_spellings(
    input: Analysis<'_>,
    passes: &Passes<'_>,
    cache: &mut HashMap<String, bool>,
    collections: &collection_style::Plan,
) -> collection_style::BlockSpellings {
    collection_style::BlockSpellings::new(
        collection_spellings(
            input,
            passes,
            cache,
            collections,
            collection_style::Form::Block,
        )
        .into_iter()
        .map(|(start, _, spelling)| (start.get(), spelling.into_text().chars().count()))
        .collect(),
    )
}

fn flow_spellings(
    input: Analysis<'_>,
    passes: &Passes<'_>,
    cache: &mut HashMap<String, bool>,
    collections: &collection_style::Plan,
) -> Option<quoted_strings::FlowSpellings> {
    passes
        .quoted_strings
        .as_ref()
        .filter(|cfg| cfg.has_flow_requirements())?;
    Some(quoted_strings::FlowSpellings::new(collection_spellings(
        input,
        passes,
        cache,
        collections,
        collection_style::Form::Flow,
    )))
}

fn collection_spellings(
    input: Analysis<'_>,
    passes: &Passes<'_>,
    cache: &mut HashMap<String, bool>,
    collections: &collection_style::Plan,
    form: collection_style::Form,
) -> Vec<(BytePos, BytePos, quoted_strings::Spelling)> {
    let (Some(cfg), Some(layout)) = (
        passes.quoted_strings.as_ref(),
        collections.uniform_layout(form),
    ) else {
        return Vec::new();
    };
    let guard = Guard::new(input, passes);
    let spaced_colon = colon_guarantees(passes, guard.as_deref());
    quoted_strings::format_replacements(
        input,
        cfg,
        cache,
        passes.preserve_events,
        &spaced_colon,
        Some(&layout),
    )
    .0
    .into_iter()
    .filter(|(start, end, _)| {
        guard
            .as_ref()
            .is_none_or(|guard| guard.allows(quoted_strings::ID, *start, *end))
    })
    .collect()
}

/// The rule that owns a spacing `site`, and whether the site is the space a dash gains
/// when it joins the next line: `indentation` owns a join, so a refused document can drop
/// it again.
fn spacing_owner(
    site: &crate::rules::support::token_spacing::SpaceSite,
) -> (&'static str, bool) {
    let dash = site.indicator == crate::rules::support::token_spacing::Indicator::Dash;
    let rule = if dash { hyphens::ID } else { colons::ID };
    (rule, dash && site.edit.0 == site.edit.1)
}

fn colon_guarantees<'a>(
    passes: &Passes<'_>,
    guard: Option<&'a Guard>,
) -> colons::Guarantees<'a> {
    let ends = trailing_commas(passes).map(|keeps_comma| colons::Ends {
        padded: passes
            .braces
            .as_ref()
            .is_some_and(|cfg| cfg.min_spaces_inside() > 0),
        keeps_comma,
    });
    colons::Guarantees::new(passes.colons, ends, Guard::permission(guard, colons::ID))
}

/// Under `ryl format`, whether a trailing comma before an own-line `]` or `}` stays: a
/// `preserve` collection can be spread, with its commas, by a nested `always` one.
fn trailing_commas(passes: &Passes<'_>) -> Option<bool> {
    passes.preserve_events.then(|| {
        passes.collection_style.is_some_and(|cfg| {
            cfg.shape.sequences != ExpandTarget::Preserve
                || cfg.shape.mappings != ExpandTarget::Preserve
        })
    })
}

/// Whether `text` is a stream of LF-only blank lines that the resolved passes empty, so its
/// candidate needs no line records.
fn blank_stream(text: &str, passes: &Passes<'_>) -> bool {
    passes.collection_style.is_none()
        && passes.per_line.is_empty()
        && passes
            .empty_lines
            .is_some_and(|cfg| empty_lines::clears_stream(text, &cfg))
}

fn remember(
    tracking: &mut PassTracking<'_>,
    text: &TextVersion<'_>,
    target: Option<indentation::Config>,
    (kept_dash_lines, refused, inconsistent, settled, quotes_refused): Kept,
) {
    if let (Some(slot), Some(target)) = (tracking.reindented.as_deref_mut(), target) {
        *slot = Some(crate::fix::ReindentEvidence::new(
            text.analysis(),
            target,
            refused,
            kept_dash_lines,
            Some(inconsistent),
            settled,
        ));
        slot.as_mut()
            .expect("evidence was just stored")
            .quotes_refused = quotes_refused;
    }
}

struct Presentation {
    edits: Vec<PlanEdit>,
    styles: quoted_strings::Styles,
    magic: comments::Magic,
    dirty: bool,
    guard: Option<Box<Guard>>,
    /// Each removed comma that started its line, up to the comment it leaves there.
    bared: Vec<(BytePos, BytePos)>,
    retained: Option<frame::RetainedRanges>,
    quotes_refused: bool,
}

impl Presentation {
    fn collection_spacing(
        &mut self,
        passes: &Passes<'_>,
        collections: &mut collection_style::Plan,
    ) -> bool {
        let comments_changed = collections.comment_spacing(
            passes.comments.as_ref(),
            Guard::permission(self.guard.as_deref(), comments::ID),
        );
        self.dirty |= comments_changed;
        let flow_changed = collections.flow_spacing(
            &braces::closing_policy(
                passes.braces.as_ref(),
                Guard::permission(self.guard.as_deref(), braces::ID),
            ),
            &brackets::closing_policy(
                passes.brackets.as_ref(),
                Guard::permission(self.guard.as_deref(), brackets::ID),
            ),
        );
        comments_changed || flow_changed
    }

    fn restyled(&self) -> quoted_strings::Restyled {
        self.styles.restyled()
    }

    fn lint_spacing(&mut self, input: Analysis<'_>, passes: &Passes<'_>) {
        self.spacing(
            input,
            passes.colons.filter(|cfg| *cfg != colons::Config::format()),
            passes
                .hyphens
                .filter(|cfg| *cfg != hyphens::Config::format()),
            passes.property_order,
        );
    }

    fn spacing(
        &mut self,
        input: Analysis<'_>,
        colons: Option<colons::Config>,
        hyphens: Option<hyphens::Config>,
        order: Option<crate::config_schema::PropertyOrderTarget>,
    ) {
        if let Some(cfg) = colons {
            self.extend(colons::ID, colons::edits(input, &cfg));
        }
        if let Some(cfg) = hyphens {
            self.extend(hyphens::ID, hyphens::edits(input, &cfg));
        }
        if let Some(order) = order {
            self.extend(properties::ID, properties::edits(input, order));
        }
    }

    fn pre_scan(
        input: Analysis<'_>,
        passes: &Passes<'_>,
        cache: &mut HashMap<String, bool>,
    ) -> Result<Self, Fallback> {
        Self::pre_scan_view(input, passes, cache, None)
    }

    fn marker_prefix(
        &mut self,
        input: Analysis<'_>,
        config: Option<document_start::Config>,
    ) {
        let Some(cfg) = config.filter(|cfg| !cfg.requires_marker()) else {
            return;
        };
        let edits = document_start::edits(input, cfg)
            .into_iter()
            .map(|(from, to, text)| {
                // The final line plan owns newline removal, so this projection retains it.
                let prefix =
                    input.text()[from.get()..to.get()].trim_end_matches(['\r', '\n']);
                (from, BytePos::new(from.get() + prefix.len()), text)
            })
            .collect();
        self.extend(document_start::ID, edits);
    }

    fn bared_comments(&self, text: &str) -> Vec<(BytePos, BytePos)> {
        self.edits
            .iter()
            .map(|&(from, to, _)| (from, to))
            .filter(|(from, to)| {
                text[from.get()..].starts_with(',')
                    && text[to.get()..].starts_with('#')
                    && text[..from.get()]
                        .trim_end_matches([' ', '\t'])
                        .ends_with(['\n', '\r'])
            })
            .collect()
    }

    fn pre_scan_view(
        input: Analysis<'_>,
        passes: &Passes<'_>,
        cache: &mut HashMap<String, bool>,
        projected: Option<&frame::View<'_, '_>>,
    ) -> Result<Self, Fallback> {
        let mut presentation = Self::quote_view(input, passes, cache, projected)?;
        presentation.marker_prefix(input, passes.document_start);
        let mut braces = passes
            .braces
            .as_ref()
            .and_then(|cfg| braces::format_sites(cfg, input));
        let mut brackets = passes
            .brackets
            .as_ref()
            .and_then(|cfg| brackets::format_sites(cfg, input));
        let mut comma_edits = Vec::new();
        let mut closing_edits = Vec::new();
        let trailing_commas = trailing_commas(passes);
        let mut depth = 0usize;
        for &(at, ch) in input.flow_sites() {
            if let Some(edits) = &mut braces {
                edits.push(at, ch);
            }
            if let Some(edits) = &mut brackets {
                edits.push(at, ch);
            }
            match ch {
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth = depth.saturating_sub(1),
                b',' if depth > 0 => {
                    let Some(cfg) = &passes.commas else { continue };
                    commas::collect_comma_fixes(
                        cfg,
                        input.text().as_bytes(),
                        at,
                        &mut comma_edits,
                    );
                    let closing = commas::Closing::new(
                        passes.commas,
                        trailing_commas,
                        braces::closing_policy(
                            passes.braces.as_ref(),
                            Guard::permission(
                                presentation.guard.as_deref(),
                                braces::ID,
                            ),
                        ),
                        brackets::closing_policy(
                            passes.brackets.as_ref(),
                            Guard::permission(
                                presentation.guard.as_deref(),
                                brackets::ID,
                            ),
                        ),
                        Guard::permission(presentation.guard.as_deref(), commas::ID),
                    );
                    if let Some((from, end)) =
                        closing.select(input, at, &mut comma_edits, &mut closing_edits)
                    {
                        comma_edits.retain(|edit| edit.0.get() != at + 1);
                        comma_edits.push((BytePos::new(from), BytePos::new(end), 0));
                    }
                }
                _ => {}
            }
        }
        presentation.extend_spaces(
            commas::ID,
            crate::rules::support::token_spacing::separate_keys(input, comma_edits),
        );
        presentation.bared = presentation.bared_comments(input.text());
        let close = |edits: Vec<crate::rules::support::token_spacing::SpaceEdit>| {
            crate::rules::support::token_spacing::separate_keys(
                input,
                edits
                    .into_iter()
                    .filter(|(from, to, _)| {
                        closing_edits.binary_search(&(*from, *to)).is_err()
                    })
                    .collect(),
            )
        };
        for (rule, edits) in [(braces::ID, braces), (brackets::ID, brackets)] {
            if let Some(edits) = edits {
                presentation.extend_spaces(rule, close(edits.finish()));
            }
        }
        presentation.settle().map(|()| presentation)
    }

    fn select_edits<T>(
        &mut self,
        rule: &'static str,
        edits: &mut Vec<(BytePos, BytePos, T)>,
    ) {
        if let Some(guard) = &self.guard {
            edits.retain(|(start, end, _)| guard.allows(rule, *start, *end));
        }
        if let Some(retained) = &self.retained {
            edits.retain(|(start, end, _)| retained.keeps(*start, *end));
        }
        self.dirty |= !edits.is_empty();
    }

    fn extend(&mut self, rule: &'static str, mut edits: Vec<Edit>) {
        self.select_edits(rule, &mut edits);
        self.edits.extend(edits.into_iter().map(plan_edit));
    }

    fn extend_spaces(
        &mut self,
        rule: &'static str,
        mut edits: Vec<crate::rules::support::token_spacing::SpaceEdit>,
    ) {
        self.select_edits(rule, &mut edits);
        self.edits.extend(
            edits.into_iter().map(|(from, to, spaces)| {
                (from, to, pieces::Replacement::Spaces(spaces))
            }),
        );
    }

    fn comments(
        &mut self,
        input: Analysis<'_>,
        passes: &Passes<'_>,
        layout: &mut indentation::Layout<'_>,
    ) {
        if let Some(cfg) = &passes.comments {
            let (mut edits, magic) = comments::edits_with_magic(
                input,
                cfg,
                Guard::permission(self.guard.as_deref(), comments::ID),
            );
            self.magic = magic;
            edits.retain(|&(_, end, _)| {
                self.bared
                    .binary_search_by_key(&end, |bared| bared.1)
                    .is_err()
            });
            self.extend(comments::ID, edits);
        }
        if !layout.is_converted() {
            self.align_comments(input, layout);
        }
    }

    fn align_comments(
        &mut self,
        input: Analysis<'_>,
        layout: &mut indentation::Layout<'_>,
    ) {
        let mut place = |start: BytePos, end: BytePos, width: usize| {
            let original = input
                .byte_line_starts()
                .partition_point(|&at| at <= start.get())
                - 1;
            let index = layout.project_line(original, start.get());
            let line = &mut layout.lines[index];
            let body = line.body.as_ptr() as usize - input.text().as_ptr() as usize;
            line.body = &line.body[end.get() - body..];
            line.prefix = width;
        };
        for &(start, end) in &self.bared {
            place(start, end, 0);
        }
    }

    /// Places every whole-line comment, once the refused documents are frozen.
    fn place_comments(
        &mut self,
        input: Analysis<'_>,
        passes: &Passes<'_>,
        layout: &mut indentation::Layout<'_>,
        targets: &mut indentation::Candidates,
    ) {
        layout.freeze_candidates(targets);
        self.dirty |= comments_indentation::place(
            input,
            passes.comments_indentation,
            layout,
            targets,
            Guard::permission(self.guard.as_deref(), comments_indentation::ID),
            passes.indentation.is_some(),
        );
    }

    fn retain_documents(
        &mut self,
        input: Analysis<'_>,
        passes: &Passes<'_>,
        layout: &mut indentation::Layout<'_>,
        targets: &mut indentation::Candidates,
        cfg: &indentation::Config,
    ) -> Result<Vec<indentation::Violation>, Fallback> {
        if passes.indentation.is_none() {
            targets.hold();
        }
        if passes.final_newline.is_some()
            && quoted_strings::protection::drops_final_break(input)
        {
            return Err(Fallback::Unsafe(input.refusal_at(
                input.text().len(),
                "a final line break would change the block scalar above it",
            )));
        }
        if !targets.refused.iter().any(Option::is_some) {
            return Ok(Vec::new());
        }
        let mut refused = targets.refused.clone();
        let mut reshaped = std::mem::take(&mut layout.reshaped);
        let mut violations = Vec::new();
        loop {
            reshaped.retain(|&(from, to, spaces)| {
                let line = input
                    .byte_line_starts()
                    .partition_point(|&at| at <= from.get())
                    - 1;
                if !layout.frozen(&refused, line) {
                    return true;
                }
                if from == to {
                    self.edits.retain(|edit| (edit.0, edit.1) != (from, to));
                } else if self
                    .guard
                    .as_ref()
                    .is_none_or(|guard| guard.allows(hyphens::ID, from, to))
                {
                    self.dirty = true;
                    self.edits
                        .push((from, to, pieces::Replacement::Spaces(spaces)));
                }
                false
            });
            self.edits.sort_by_key(|(from, to, _)| (*from, *to));
            layout.keep_refused(&refused, &self.edits);
            *targets = layout.targets(
                cfg,
                &self.edits,
                &self.styles,
                passes.line_length.is_some(),
            );
            targets.refused.clone_from(&refused);
            if !cfg.requires_consistency()
                && refused
                    .iter()
                    .all(|cause| cause.is_none_or(|cause| !cause.reported()))
            {
                break;
            }
            violations =
                layout.target_violations(cfg, targets, &self.edits, &self.styles);
            if !cfg.requires_consistency()
                || !layout.refuse_violated(&violations, &mut refused)
            {
                break;
            }
        }
        self.align_comments(input, layout);
        self.settle().map(|()| violations)
    }

    fn settle(&mut self) -> Result<(), Fallback> {
        self.edits
            .sort_by_key(|(start, end, _)| (start.get(), end.get()));
        let disjoint = !self
            .edits
            .windows(2)
            .any(|pair| pair[0].1 > pair[1].0 || pair[0].0 == pair[1].0)
            || {
                self.edits.dedup();
                !self.edits.windows(2).any(|pair| {
                    pair[0].1 > pair[1].0
                        || (pair[0].0 == pair[1].0 && pair[1].0 == pair[1].1)
                })
            };
        disjoint.then_some(()).ok_or(Fallback::Overlap)
    }

    fn stream<'a>(
        input: Analysis<'a>,
        passes: &Passes<'_>,
        cache: &mut HashMap<String, bool>,
        cfg: &indentation::Config,
    ) -> Result<(indentation::Layout<'a>, indentation::Candidates, Self), Fallback>
    {
        let mut presentation = Self::pre_scan(input, passes, cache)?;
        let mut layout =
            indentation::Layout::format(input, cfg, passes.directive_scope);
        layout.trimmed = passes.trailing_spaces;
        layout.place_comments(passes.comments_indentation);
        layout.restyle(presentation.restyled());
        layout.collapse_scalars(&presentation.edits);
        layout
            .stream_targets(
                cfg,
                &presentation.edits,
                &presentation.styles,
                passes,
                &|site| {
                    let (rule, join) = spacing_owner(site);
                    let (from, to, _) = site.edit;
                    !join
                        && presentation
                            .guard
                            .as_deref()
                            .is_some_and(|guard| !guard.allows(rule, from, to))
                },
            )
            .and_then(|(targets, spacing)| {
                for site in spacing {
                    let (from, to, spaces) = site.edit;
                    presentation.dirty |= !spacing_owner(&site).1;
                    presentation.edits.push((
                        from,
                        to,
                        pieces::Replacement::Spaces(spaces),
                    ));
                }
                presentation.lint_spacing(input, passes);
                presentation.comments(input, passes, &mut layout);
                presentation.settle().map(|()| {
                    let targets = targets.finish(&layout, &presentation.edits);
                    (layout, targets, presentation)
                })
            })
    }

    fn quote_view(
        input: Analysis<'_>,
        passes: &Passes<'_>,
        quotes: &mut HashMap<String, bool>,
        projected: Option<&frame::View<'_, '_>>,
    ) -> Result<Self, Fallback> {
        let mut edits = Vec::new();
        let mut styles = quoted_strings::Styles::default();
        let guard = projected.map_or_else(
            || Guard::new(input, passes),
            |view| Guard::projected(input, passes, view),
        );
        let spaced_colon = colon_guarantees(passes, guard.as_deref());
        let mut quotes_refused = false;
        let result = passes.quoted_strings.as_ref().map_or(Ok(()), |cfg| {
            let (mut next, refused) = quoted_strings::format_replacements(
                input,
                cfg,
                quotes,
                passes.preserve_events,
                &spaced_colon,
                projected.map(|view| view as &dyn quoted_strings::ConvertedLayout),
            );
            quotes_refused = refused;
            if let Some(guard) = &guard {
                let mut partial = None;
                next.retain(|(start, end, _)| {
                    let allowed = guard.allows(quoted_strings::ID, *start, *end);
                    let partly =
                        !allowed && guard.allows_any(quoted_strings::ID, *start, *end);
                    partial = partial.or(partly.then_some(start.get()));
                    allowed
                });
                if let Some(at) = partial {
                    stats::count(stats::Counter::Rollback);
                    return Err(Fallback::Unsafe(input.refusal_at(
                        at,
                        "a directive covers only part of this string's quotes",
                    )));
                }
            }
            styles = quoted_strings::Styles::selected(&next);
            next.into_iter().try_for_each(|(start, end, text)| {
                let text = text.into_text();
                if text.contains(['\n', '\r']) {
                    multiline_edits(input.text(), start, end, &text)
                        .map(|next| edits.extend(next))
                        .ok_or(Fallback::ScalarInteraction)
                } else {
                    edits.push((start, end, text));
                    Ok(())
                }
            })
        });
        result.map(|()| Self {
            dirty: !edits.is_empty(),
            edits: edits.into_iter().map(plan_edit).collect(),
            styles,
            magic: comments::Magic::default(),
            guard,
            bared: Vec::new(),
            retained: projected.map(frame::View::retained_ranges),
            quotes_refused,
        })
    }
}

impl<'a> LayoutCandidates<'a> {
    fn observe(
        input: Analysis<'a>,
        passes: &Passes<'_>,
        quotes: &mut HashMap<String, bool>,
    ) -> Result<Self, Fallback> {
        stats::count(stats::Counter::Plan);
        let cfg = passes.indentation.unwrap_or_else(|| {
            indentation::Config::new(
                indentation::SpacesSetting::Consistent,
                indentation::IndentSequencesSetting::Whatever,
                false,
            )
        });
        Presentation::stream(input, passes, quotes, &cfg).map(
            |(layout, targets, presentation)| Self {
                input,
                layout,
                targets,
                presentation,
                config: cfg,
            },
        )
    }

    fn settle(self, passes: &Passes<'_>) -> Result<LayoutTargets<'a>, Fallback> {
        let Self {
            input,
            mut layout,
            mut targets,
            mut presentation,
            config,
        } = self;
        let violations = presentation.retain_documents(
            input,
            passes,
            &mut layout,
            &mut targets,
            &config,
        )?;
        presentation.place_comments(input, passes, &mut layout, &mut targets);
        let (targets, refused) = targets.settle(&layout);
        Ok(DocumentPlan::assemble(
            input,
            passes,
            layout,
            targets,
            presentation,
            (refused, violations),
        ))
    }
}

impl<'a> EmitPlan<'a> {
    fn new(
        input: Analysis<'a>,
        passes: &Passes<'_>,
        quotes: &mut HashMap<String, bool>,
    ) -> Result<Self, Fallback> {
        LayoutCandidates::observe(input, passes, quotes)
            .and_then(|candidates| candidates.settle(passes))
            .and_then(|targets| targets.finish_lines(passes))
            .and_then(|lines| lines.fold(passes))
    }
}

impl<'a> DocumentPlan<'a> {
    /// Drops each recipe that moves lines in a document this layout refuses, and
    /// whether any went.
    fn releases(&self, collections: &mut collection_style::Plan) -> bool {
        let refused = self.targets.refused();
        collections.release(self.input, |document| {
            refused.get(document).is_some_and(Option::is_some)
        })
    }

    fn assemble(
        input: Analysis<'a>,
        passes: &Passes<'_>,
        layout: indentation::Layout<'a>,
        targets: indentation::Targets,
        presentation: Presentation,
        (refused, inconsistent): (
            Vec<indentation::Refusal>,
            Vec<indentation::Violation>,
        ),
    ) -> LayoutTargets<'a> {
        let Presentation {
            edits,
            styles,
            magic,
            mut dirty,
            guard,
            quotes_refused,
            ..
        } = presentation;
        dirty |= targets.deltas().iter().any(|&delta| delta != 0)
            || !targets.gaps().is_empty()
            || layout.shaped;
        let keeps_endings = guard.as_ref().is_some_and(|guard| guard.keeps_endings);
        let endings = match passes.new_lines.filter(|_| !keeps_endings) {
            Some(cfg) => line_endings::Candidate::Configured(cfg),
            None => line_endings::Candidate::Retained(
                crate::rules::support::line_syntax::buffer_newline(input.text()),
            ),
        }
        .resolve();
        let plan = Self {
            input,
            layout,
            targets,
            edits,
            boundaries: Vec::new(),
            styles,
            magic,
            endings,
            dirty,
            removed: Vec::new(),
            folds: Vec::new(),
            refused,
            inconsistent,
            guard,
            quotes_refused,
        };
        LayoutTargets(plan)
    }

    fn settled_source_edits(&self, passes: &Passes<'_>) -> Vec<PlanEdit> {
        let mut edits = self.layout.closed_source_gaps(&self.targets);
        if passes.trailing_spaces {
            edits.extend(
                trailing_spaces::edits_protected(
                    self.input,
                    self.layout.protection(),
                    self.endings.line("\r") == "\r",
                    clears_scalar(
                        self.input,
                        &self.layout,
                        &self.targets,
                        blank_limits(passes, self.guard.as_deref()),
                        passes.document_end.is_some_and(|cfg| cfg.requires_marker()),
                    ),
                )
                .into_iter()
                .filter(|(start, end, _)| {
                    start < end
                        && self.layout.keeps_source_edit(*start, *end)
                        && self.guard.as_ref().is_none_or(|guard| {
                            guard.allows(trailing_spaces::ID, *start, *end)
                        })
                })
                .map(plan_edit),
            );
        }
        edits.sort_unstable_by_key(|(from, to, _)| (*from, *to));
        let mut merged: Vec<PlanEdit> = Vec::new();
        for (from, to, replacement) in edits {
            if let Some((_, end, _)) = merged.last_mut()
                && from <= *end
            {
                *end = (*end).max(to);
            } else {
                merged.push((from, to, replacement));
            }
        }
        merged
    }

    fn trim(&mut self, passes: &Passes<'_>) {
        let input = self.input;
        let layout = &mut self.layout;
        let edits = &mut self.edits;
        let boundaries = &mut self.boundaries;
        let scalar_owners: Vec<_> = layout
            .lines
            .iter()
            .filter_map(|line| {
                line.bridge
                    .as_ref()
                    .map(|bridge| (bridge.start, bridge.end))
            })
            .collect();
        if passes.trailing_spaces {
            let mut next = trailing_spaces::edits_protected(
                input,
                layout.protection(),
                self.endings.line("\r") == "\r",
                clears_scalar(
                    input,
                    layout,
                    &self.targets,
                    blank_limits(passes, self.guard.as_deref()),
                    passes.document_end.is_some_and(|cfg| cfg.requires_marker()),
                ),
            );
            next.retain(|(start, end, _)| layout.keeps_source_edit(*start, *end));
            if let Some(guard) = &self.guard {
                next.retain(|(start, end, _)| {
                    guard.allows(trailing_spaces::ID, *start, *end)
                });
            }
            self.dirty |= !next.is_empty();
            for edit in next {
                let owner = scalar_owners
                    .get(scalar_owners.partition_point(|(_, end)| *end < edit.0.get()));
                if owner.is_some_and(|(start, end)| {
                    *start <= edit.0.get() && edit.1.get() <= *end
                }) {
                    continue;
                }
                if edit.0 == edit.1
                    && edit.0.get() == input.text().len()
                    && layout
                        .lines
                        .last()
                        .is_some_and(|line| !line.ending.is_empty())
                {
                    continue;
                }
                if edit.0 == edit.1 {
                    boundaries.push(edit);
                    continue;
                }
                if !blank_whitespace_line(input, layout, &self.targets, edit.0) {
                    edits.push(plan_edit(edit));
                }
            }
        }
    }

    fn markers(&mut self, passes: &Passes<'_>) {
        let final_newline = self.final_newline_enabled(passes)
            || empty_lines::retains_final_blank(
                (0..self.layout.lines.len())
                    .map(|index| self.layout.geometry(index, &self.targets)),
            );
        let keep_magic = !self.magic.changed();
        let input = self.input;

        for (rule, mut next) in [
            (
                document_start::ID,
                passes.document_start.map_or_else(Vec::new, |cfg| {
                    document_start::edits_keeping_magic(input, cfg, keep_magic)
                }),
            ),
            (
                document_end::ID,
                passes.document_end.map_or_else(Vec::new, |cfg| {
                    document_end::edits(input, cfg, self.endings.line("\r") == "\r")
                }),
            ),
        ] {
            if let Some(guard) = &self.guard {
                let eof = BytePos::new(input.text().len());
                let tail_edit =
                    |start: BytePos, end: BytePos| start != end || start == eof;
                let blocked_tail = rule == document_end::ID
                    && next.iter().any(|(start, end, _)| start != end)
                    && next.iter().any(|&(start, end, _)| {
                        tail_edit(start, end) && !guard.allows(rule, start, end)
                    });
                next.retain(|&(start, end, _)| {
                    !(blocked_tail && tail_edit(start, end))
                        && guard.allows(rule, start, end)
                });
            }
            self.dirty |= !next.is_empty();
            for mut edit in next {
                match (edit.0 != edit.1, rule) {
                    (true, document_start::ID) => {
                        self.remove_marker(edit);
                        continue;
                    }
                    (true, _) => {
                        blank_whitespace_line(
                            input,
                            &mut self.layout,
                            &self.targets,
                            edit.0,
                        );
                        continue;
                    }
                    (false, _) => {}
                }
                if rule == document_start::ID {
                    attach_marker_bom(input, &mut self.layout, &self.targets, edit.0);
                }
                if rule == document_end::ID {
                    edit = document_end::finalize_boundary(input, edit, final_newline);
                }
                self.boundaries.push(edit);
            }
        }
    }

    fn remove_marker(&mut self, edit: Edit) {
        self.edits
            .retain(|(from, to, _)| *from < edit.0 || *to > edit.1);
        let starts = self.input.byte_line_starts();
        let line = starts.partition_point(|&at| at <= edit.0.get()) - 1;
        let end = starts
            .get(line + 1)
            .copied()
            .unwrap_or(self.input.text().len());
        let index = self.layout.project_line(line, edit.0.get());
        let marker = &mut self.layout.lines[index];
        if edit.1.get() == end {
            self.removed.push(starts[line]..end);
        } else if marker.body == "---" {
            // A conversion moved the root below its marker.
            marker.body = &marker.body[..0];
            marker.ending = &marker.ending[..0];
        } else {
            self.edits.push(plan_edit(edit));
        }
    }

    fn final_newline_enabled(&self, passes: &Passes<'_>) -> bool {
        crate::rules::new_line_at_end_of_file::requirement(
            self.input.text(),
            passes.final_newline.as_ref(),
            Guard::permission(
                self.guard.as_deref(),
                crate::rules::new_line_at_end_of_file::ID,
            ),
        )
        .enabled()
    }

    fn empty_lines(&mut self, cfg: &empty_lines::Config) {
        let removed = std::mem::take(&mut self.removed);
        let mut empty: Vec<_> = self
            .input
            .lines()
            .map(|(_, text, _)| text.is_empty())
            .collect();
        for line in &self.layout.lines {
            empty[line.origin] = line.is_empty();
        }
        let protected = empty_lines::preserved_scalar_lines_with_empty(
            self.input,
            &empty_lines::BlankLines::selected(&empty),
        )
        .expect("layout input has a complete parse");
        let mut runs = empty_lines::Runs::new(*cfg, &protected);
        let mut boundary = 0;
        for (index, line) in self.layout.lines.iter().enumerate() {
            let at =
                self.input.byte_line_starts()[line.origin] + usize::from(line.bom) * 3;
            if removed.iter().any(|range| range.contains(&at)) {
                continue;
            }
            let marker = self
                .boundaries
                .get(boundary)
                .is_some_and(|(start, _, _)| start.get() <= at);
            if marker {
                remove_blanks(
                    self.input,
                    &self.layout.lines,
                    &mut self.removed,
                    runs.marker(),
                    self.guard.as_deref(),
                );
                while self
                    .boundaries
                    .get(boundary)
                    .is_some_and(|(start, _, _)| start.get() <= at)
                {
                    boundary += 1;
                }
            }
            let initial = empty_lines::projected(
                &self.layout.geometry(index, &self.targets),
                marker,
            );
            remove_blanks(
                self.input,
                &self.layout.lines,
                &mut self.removed,
                runs.line(index, initial),
                self.guard.as_deref(),
            );
        }
        remove_blanks(
            self.input,
            &self.layout.lines,
            &mut self.removed,
            runs.finish(boundary < self.boundaries.len()),
            self.guard.as_deref(),
        );
        self.dirty |= !self.removed.is_empty();
        self.removed.extend(removed);
    }
}

impl DocumentPlan<'_> {
    fn removed(&self, line_start: usize) -> bool {
        self.removed
            .get(
                self.removed
                    .partition_point(|range| range.end <= line_start),
            )
            .is_some_and(|range| range.start <= line_start)
    }
}

impl DocumentPlan<'_> {
    fn kept(&self) -> Kept {
        let refused = &self.targets.refused();
        if self.layout.kept_dash_lines.is_empty()
            && !refused.iter().any(Option::is_some)
        {
            return (
                Vec::new(),
                Vec::new(),
                Vec::new(),
                false,
                self.quotes_refused,
            );
        }
        let starts = self.input.byte_line_starts();
        let mut lines = Vec::with_capacity(self.layout.lines.len());
        let mut markers = Vec::new();
        let (mut line, mut boundary) = (0, 0);
        for (index, virtual_line) in self.layout.lines.iter().enumerate() {
            let at = starts[virtual_line.origin];
            while let Some((from, _, text)) = self
                .boundaries
                .get(boundary)
                .filter(|edit| edit.0.get() <= at + usize::from(virtual_line.bom) * 3)
            {
                if text.starts_with("---") {
                    markers.push((
                        starts.partition_point(|&start| start <= from.get()) - 1,
                        line,
                    ));
                }
                line += text.matches('\n').count() + text.matches('\r').count()
                    - text.matches("\r\n").count();
                boundary += 1;
            }
            lines.push(line);
            if !self.removed(at) {
                line += self.folds
                    [self.folds.partition_point(|fold| fold.line < index)..]
                    .iter()
                    .take_while(|fold| fold.line == index)
                    .count()
                    + usize::from(!virtual_line.ending.is_empty());
            }
        }
        let document_starts = &self.input.parsed().document_starts;
        let start = |document: usize| {
            if document == 0 {
                return 0;
            }
            let owner = |marked: usize| {
                document_starts.partition_point(|&start| start < marked)
            };
            markers
                .get(markers.partition_point(|&(marked, _)| owner(marked) < document))
                .filter(|&&(marked, _)| owner(marked) == document)
                .map_or_else(
                    || {
                        let source = document_starts[document];
                        lines[self.layout.project_line(source, starts[source])]
                    },
                    |&(_, line)| line,
                )
        };
        let placed = |line: usize| {
            lines[self.layout.project_line(line - 1, starts[line - 1])] + 1
        };
        let refusals = refused
            .iter()
            .enumerate()
            .filter_map(|(document, cause)| {
                cause.map(|cause| indentation::Refusal {
                    lines: start(document) + 1..=if document + 1 < refused.len() {
                        start(document + 1)
                    } else {
                        line + 1
                    },
                    cause: cause.placed(placed),
                })
            })
            .collect();
        let place = |(line, column): (usize, usize)| (lines[line - 1] + 1, column);
        (
            self.layout
                .kept_dash_targets(&self.targets, &self.edits, &self.styles)
                .into_iter()
                .map(|(line, column, reason)| (lines[line - 1] + 1, column, reason))
                .collect(),
            refusals,
            self.inconsistent
                .iter()
                .map(|violation| place((violation.line, violation.column)))
                .collect(),
            false,
            self.quotes_refused,
        )
    }
}

impl DocumentPlan<'_> {
    fn finish_endings(&mut self) {
        let source = self.input.text();
        let mut above = "";
        for index in 0..self.layout.lines.len() {
            let line = &self.layout.lines[index];
            if self.removed(self.input.byte_line_starts()[line.origin]) {
                continue;
            }
            let mut target = match &self.guard {
                Some(guard) if guard.pins_ending(line, source) => line.ending,
                _ => self.endings.line(line.ending),
            };
            // A lone CR and an empty line's LF would read as one CRLF.
            if above == "\r"
                && target == "\n"
                && self.layout.geometry(index, &self.targets).renders_empty()
            {
                target = above;
            }
            above = target;
            if target != line.ending {
                self.layout.lines[index].ending = target;
                self.dirty = true;
            }
        }
        for (_, _, text) in &mut self.boundaries {
            *text = self.endings.boundary(std::mem::take(text));
        }
    }
}

impl DocumentPlan<'_> {
    fn emit(&self) -> Result<String, Fallback> {
        let len = self.input.text().len();
        // Indentation often grows the text a little, which would double an exact buffer.
        let mut output = String::with_capacity(len + len / 16);
        self.visit(|piece| piece.append(&mut output))
            .and_then(|()| self.overlong_key())
            .and_then(|key| {
                key.map_or(Ok(output), |start| Err(Fallback::OverlongKey(start)))
            })
    }

    /// The start of the first implicit key that this plan takes past YAML's limit.
    fn overlong_key(&self) -> Result<Option<usize>, Fallback> {
        let mut widths = key_length::Widths::new(self.input, &self.edits);
        let measured = if widths.is_empty() {
            Ok(())
        } else {
            self.visit(|piece| widths.write(piece))
        };
        measured.map(|()| widths.overlong())
    }

    fn visit<'s>(&'s self, mut write: impl FnMut(Piece<'s>)) -> Result<(), Fallback> {
        let fold_newline = self.endings.folding();
        let mut boundary = 0;
        let emitted =
            self.layout
                .lines
                .iter()
                .enumerate()
                .try_for_each(|(index, line)| {
                    let line_start = self.input.byte_line_starts()[line.origin];
                    if line.bom {
                        write(Piece::Text("\u{feff}"));
                    }
                    while self.boundaries.get(boundary).is_some_and(|edit| {
                        edit.0.get() <= line_start + usize::from(line.bom) * 3
                    }) {
                        let (_, _, text) = &self.boundaries[boundary];
                        write(Piece::Text(text));
                        boundary += 1;
                    }
                    if self.removed(line_start) {
                        return Ok(());
                    }
                    let prefix = line
                        .prefix
                        .saturating_add_signed(self.targets.deltas()[index]);
                    write(Piece::Spaces(prefix * usize::from(!line.is_empty())));
                    let first = self.folds.partition_point(|site| site.line < index);
                    let last = self.folds.partition_point(|site| site.line <= index);
                    let mut fold = first;
                    let mut position = prefix + usize::from(line.bom) * 3;
                    self.visit_body(index, |text| {
                        let mut from = 0;
                        while fold < last
                            && self.folds[fold].byte < position + text.len()
                        {
                            let site = &self.folds[fold];
                            let at = site.byte - position;
                            write(text.slice(from..at));
                            write(Piece::Text(fold_newline));
                            write(Piece::Spaces(site.indent));
                            from = at + 1;
                            fold += 1;
                        }
                        write(text.slice(from..text.len()));
                        position += text.len();
                    })
                    .map(|()| {
                        write(Piece::Text(line.ending));
                    })
                });
        emitted.map(|()| {
            for (_, _, text) in &self.boundaries[boundary..] {
                write(Piece::Text(text));
            }
        })
    }
}

impl DocumentPlan<'_> {
    fn visit_body<'s>(
        &'s self,
        index: usize,
        emit: impl FnMut(Piece<'s>),
    ) -> Result<(), Fallback> {
        let first = self
            .targets
            .gaps()
            .partition_point(|gap| gap.line() < index);
        let last = self
            .targets
            .gaps()
            .partition_point(|gap| gap.line() <= index);
        visit_body(
            self.input.text(),
            &self.layout.lines[index],
            &self.targets.gaps()[first..last],
            &self.edits,
            emit,
        )
    }

    fn prefix(&self, index: usize) -> usize {
        self.layout.geometry(index, &self.targets).prefix()
    }

    fn byte_on_line(
        &self,
        index: usize,
        byte: usize,
        projection: &projection::Projection,
        end: bool,
    ) -> Option<usize> {
        if let Some(position) = self.layout.converted_position(byte, end) {
            return (position.line == index).then(|| {
                self.close_gaps(
                    index,
                    (position.byte_column
                        + usize::from(self.layout.lines[index].bom) * 3)
                        .saturating_add_signed(self.targets.deltas()[index]),
                )
            });
        }
        let line = &self.layout.lines[index];
        let source = self.input.text();
        let body = line.body.as_ptr() as usize - source.as_ptr() as usize;
        if byte <= body
            && body - byte <= line.prefix
            && (byte < body || line.body.is_empty())
        {
            return self.prefix(index).checked_sub(body - byte);
        }
        let mut position = self.prefix(index) + usize::from(line.bom) * 3;
        let mut valid = true;
        std::iter::once(line.body)
            .chain(line.middle.iter().copied())
            .chain(
                line.bridge
                    .as_ref()
                    .map(|bridge| &source[bridge.start..bridge.end]),
            )
            .chain([line.tail])
            .filter(|part| !part.is_empty())
            .find_map(|part| {
                let start = part.as_ptr() as usize - source.as_ptr() as usize;
                let end = start + part.len();
                valid &= byte >= start;
                valid
                    .then(|| {
                        position =
                            projection.byte_position(start, byte.min(end), position);
                        (byte <= end).then(|| self.close_gaps(index, position))
                    })
                    .flatten()
            })
    }

    fn close_gaps(&self, index: usize, mut position: usize) -> usize {
        let raw = position.saturating_add_signed(-self.targets.deltas()[index]);
        let first = self
            .targets
            .gaps()
            .partition_point(|gap| gap.line() < index);
        for gap in self.targets.gaps()[first..]
            .iter()
            .take_while(|gap| gap.line() == index)
        {
            position -= gap.removed().min(raw.saturating_sub(gap.column() + 2));
        }
        position
    }
}

impl DocumentPlan<'_> {
    /// Folds each long scalar; one whose line keeps its source indentation continues under
    /// its source owner rather than its target one.
    fn plan_folds(
        &mut self,
        cfg: crate::rules::line_length::Fold,
        reindents: bool,
        prose: &[std::sync::Arc<crate::format::expression::Preference>],
    ) -> Result<(), Fallback> {
        let selected = if prose.is_empty() {
            Vec::new()
        } else {
            crate::format::expression::select(self.input, prose)
        };
        let before_indent =
            folded_tail_interacts(self.input, &self.layout, &self.targets)
                .then(|| self.input.parsed().document_starts.len() - 1);
        let projection = projection::Projection::new(self.input, &self.edits);
        let kept_dash_lines: HashSet<usize> = if self.layout.kept_dash_lines.is_empty()
        {
            Vec::new()
        } else {
            self.layout
                .kept_dash_targets(&self.targets, &self.edits, &self.styles)
        }
        .into_iter()
        .map(|(line, _, _)| line)
        .collect();
        self.layout
            .converted_foldables()
            .unwrap_or_else(|| {
                crate::rules::line_length::fold::foldable_scalars(self.input)
            })
            .into_iter()
            .try_for_each(|scalar| {
                let line = self
                    .input
                    .byte_line_starts()
                    .partition_point(|&start| start <= scalar.content.start)
                    - 1;
                // A disable-line above the retained dash must keep covering the mapping.
                let projected = self.layout.project_line(line, scalar.content.start);
                if kept_dash_lines.contains(&(projected + 1)) {
                    return Ok(());
                }
                let frozen_owner = (!reindents
                    || (!self.targets.refused().is_empty()
                        && self.layout.frozen(self.targets.refused(), line)))
                .then(|| scalar.owner.map_or(0, |(_, column)| column));
                let preference = selected
                    .partition_point(|(range, _)| range.start <= scalar.content.start)
                    .checked_sub(1)
                    .and_then(|index| selected.get(index))
                    .filter(|(range, _)| range.contains(&scalar.content.start))
                    .map(|(_, entry)| entry.clone());
                self.plan_scalar_fold(
                    scalar,
                    frozen_owner,
                    cfg,
                    &projection,
                    before_indent.is_some_and(|document| {
                        self.input
                            .parsed()
                            .document_starts
                            .partition_point(|&start| start <= line)
                            - 1
                            == document
                    }),
                    preference,
                )
            })
            .map(|()| self.folds.sort_by_key(|site| (site.line, site.byte)))
    }

    fn plan_scalar_fold(
        &mut self,
        scalar: crate::rules::line_length::fold::FoldableScalar,
        frozen_owner: Option<usize>,
        cfg: crate::rules::line_length::Fold,
        projection: &projection::Projection,
        before_indent: bool,
        preference: Option<crate::format::expression::Selected>,
    ) -> Result<(), Fallback> {
        let range = scalar.content;
        let style = scalar.style;
        let starts = self.input.byte_line_starts();
        let line_of = |byte| {
            starts
                .partition_point(|&start| start <= byte)
                .saturating_sub(1)
        };
        let full = range.start - style.quote_width()..range.end + style.quote_width();
        if full.is_empty() {
            return Ok(());
        }
        let style = self.styles.layout_at(full.start).unwrap_or(style);
        let quotes = style.quote_width();
        let first = self.layout.project_line(line_of(full.start), full.start);
        let last = self
            .layout
            .project_line(line_of(full.end - 1), full.end - 1);
        self.byte_on_line(first, full.start, projection, false)
            .map(|at| at + quotes)
            .ok_or(Fallback::ScalarInteraction)
            .and_then(|content| {
                let content = if style.is_folded() {
                    let start = starts[line_of(full.start)];
                    let indent = self.input.text()[start..]
                        .bytes()
                        .take_while(|&byte| byte == b' ')
                        .count();
                    (self.input.text()[start..full.start].chars().count()
                        + self.prefix(first))
                    .saturating_sub(indent)
                } else {
                    content
                };
                let owner = frozen_owner.unwrap_or_else(|| {
                    self.targets
                        .scalar_owners()
                        .partition_point(|&(at, _)| at <= full.start)
                        .checked_sub(1)
                        .map_or(0, |index| self.targets.scalar_owners()[index].1)
                });
                let existing = (first + 1..=last)
                    .find(|&line| !self.layout.geometry(line, &self.targets).is_blank())
                    .map(|line| self.prefix(line))
                    .filter(|&prefix| prefix > 0);
                let candidate = folding::ScalarCandidate {
                    preference,
                    style,
                    first,
                    last,
                    content,
                    owner,
                    existing,
                };
                let Some(mut target) = candidate.settle(cfg) else {
                    return Ok(());
                };
                let directive = comments::directive_after(
                    self.input.text(),
                    BytePos::new(full.end),
                );
                let site = FoldSite {
                    quotes,
                    before_indent,
                    tail: folding::Tail {
                        ends_in_break: self.input.text()[..full.end]
                            .ends_with(['\n', '\r']),
                        directive: directive.is_some_and(|at| {
                            let at = at.get();
                            self.layout.project_line(line_of(at), at) == last
                        }),
                    },
                    full,
                };
                (first..=last).try_for_each(|index| {
                    self.plan_fold_line(index, &site, &mut target, projection)
                })
            })
    }

    fn plan_fold_line(
        &mut self,
        index: usize,
        site: &FoldSite,
        target: &mut folding::ScalarTarget,
        projection: &projection::Projection,
    ) -> Result<(), Fallback> {
        let line = self.layout.geometry(index, &self.targets);
        let geometry = folding::Geometry {
            index,
            prefix: line.prefix(),
            retained_prefix: if site.before_indent {
                line.retained_prefix()
            } else {
                line.prefix()
            },
            bom: line.bom(),
            text_column: line.text_column(),
            allowed: self.guard.as_ref().is_none_or(|guard| {
                // A converted line's anchor can sit in the indent an ignored sibling pins.
                let anchor = line.source_anchor().max(BytePos::new(site.full.start));
                guard.allows(crate::rules::line_length::ID, anchor, anchor)
            }),
        };
        let Some(geometry) = target.allow_line(geometry) else {
            return Ok(());
        };
        let mut parts = Vec::new();
        let result = self
            .visit_body(index, |part| parts.push(part))
            .and_then(|()| {
                let scalar_end = target
                    .needs_end(index)
                    .then(|| {
                        self.byte_on_line(index, site.full.end, projection, true)
                            .map(|end| end - site.quotes)
                    })
                    .flatten();
                let content = folding::selected_line(&geometry, parts);
                target.plan_line(folding::Line {
                    geometry,
                    content,
                    scalar_end,
                    ends_in_break: site.tail.ends_in_break,
                    directive_tail: site.tail.directive,
                })
            });
        result.map(|breaks| self.folds.extend(breaks))
    }
}

/// The `empty-lines` limits, and what lets that rule delete a line.
fn blank_limits<'a>(
    passes: &Passes<'a>,
    guard: Option<&'a Guard>,
) -> Option<(empty_lines::Config, Permission<'a>)> {
    passes
        .empty_lines
        .map(|cfg| (cfg, Guard::permission(guard, empty_lines::ID)))
}

/// Whether the text below the tab-only source line `tab` ends up left of the content of
/// the block scalar that line ends: emptying the line then leaves the text outside. With
/// no text below, whether `empty-lines` drops the emptied lines that end the file, and
/// with blank lines before the text, whether it drops those too.
fn clears_scalar<'a>(
    input: Analysis<'a>,
    layout: &'a indentation::Layout<'a>,
    targets: &'a indentation::Targets,
    blank: Option<(empty_lines::Config, Permission<'a>)>,
    adds_end: bool,
) -> impl Fn(usize, trailing_spaces::Barrier) -> bool + 'a {
    let starts = input.byte_line_starts();
    let index = move |line: usize| layout.project_line(line - 1, starts[line - 1]);
    let column = move |index: usize| {
        targets
            .deltas()
            .get(index)
            .map(|delta| layout.lines[index].prefix.cast_signed() + delta)
    };
    let droppable_from = std::cell::OnceCell::new();
    move |tab, barrier| {
        if barrier.spaces.is_none() {
            let end = BytePos::new(input.text().len());
            // Every tab line that ends the file asks, and the answer only turns true.
            return !adds_end
                && blank.is_some_and(|(cfg, drops)| {
                    let from = droppable_from.get_or_init(|| {
                        starts
                            .partition_point(|&at| !drops.allows(BytePos::new(at), end))
                    });
                    cfg.max_end() <= 1 && *from < tab
                });
        }
        let deleted = |first: usize| {
            let gap =
                BytePos::new(starts[first - 1])..BytePos::new(starts[barrier.text - 1]);
            blank.is_some_and(|(cfg, drops)| {
                cfg.max() == 0 && drops.allows(gap.start, gap.end)
            })
        };
        if !barrier.gap.is_none_or(deleted) {
            return false;
        }
        let above = (0..index(tab))
            .rev()
            .find(|&at| !layout.lines[at].content().trim().is_empty());
        above.is_some_and(|above| {
            let line = &layout.lines[above];
            let written = input.text()[starts[line.origin]..]
                .bytes()
                .take_while(|&byte| byte == b' ')
                .count();
            line.bridge.is_none()
                && column(index(barrier.text)).zip(column(above)).is_some_and(
                    |(text, above)| {
                        text < barrier.from.cast_signed() + above
                            - written.cast_signed()
                    },
                )
        })
    }
}

/// Empties the whitespace-only line holding `at`, which a trailing-space edit clears.
fn blank_whitespace_line(
    input: Analysis<'_>,
    layout: &mut indentation::Layout<'_>,
    targets: &indentation::Targets,
    at: crate::rules::support::span_utils::BytePos,
) -> bool {
    let original = input
        .byte_line_starts()
        .partition_point(|&start| start <= at.get())
        - 1;
    let index = layout.project_line(original, at.get());
    let blank = trailing_spaces::clears_line(&layout.geometry(index, targets));
    let line = &mut layout.lines[index];
    if blank {
        line.prefix = 0;
        line.body = &line.body[..0];
    }
    blank
}

fn attach_marker_bom(
    input: Analysis<'_>,
    layout: &mut indentation::Layout<'_>,
    targets: &indentation::Targets,
    at: crate::rules::support::span_utils::BytePos,
) {
    let original = input
        .byte_line_starts()
        .partition_point(|&byte| byte <= at.get())
        - 1;
    let index = layout.project_line(original, at.get());
    let attach = document_start::attaches_bom(
        &layout.geometry(index, targets),
        at.get() - input.byte_line_starts()[original],
    );
    let line = &mut layout.lines[index];
    if attach {
        line.body = line
            .body
            .strip_prefix('\u{feff}')
            .expect("document marker follows a leading BOM");
        line.bom = true;
    }
}

fn folded_tail_interacts(
    input: Analysis<'_>,
    layout: &indentation::Layout<'_>,
    targets: &indentation::Targets,
) -> bool {
    quoted_strings::protection::folded_tail(input).is_some_and(|header| {
        let line = input
            .byte_line_starts()
            .partition_point(|&start| start <= header.get())
            - 1;
        targets.dedents_line(layout.project_line(line, header.get()))
    })
}

fn multiline_edits(
    source: &str,
    start: crate::rules::support::span_utils::BytePos,
    end: crate::rules::support::span_utils::BytePos,
    replacement: &str,
) -> Option<Vec<Edit>> {
    use crate::rules::support::{
        line_syntax::split_lines_preserve_endings, span_utils::BytePos,
    };
    let original = &source[start.get()..end.get()];
    let mut offset = start.get();
    let mut replacement_end = 0;
    let mut edits = Vec::new();
    for ((_, old, ending), (_, new, replacement_break)) in
        split_lines_preserve_endings(original)
            .zip(split_lines_preserve_endings(replacement))
    {
        if old != new {
            let prefix: usize = old
                .chars()
                .zip(new.chars())
                .take(old.chars().count().saturating_sub(1))
                .take_while(|(a, b)| a == b)
                .map(|(ch, _)| ch.len_utf8())
                .sum();
            // Source characters anchor quotes across dash gaps and converted collection boundaries.
            let suffix: usize = old[prefix..]
                .chars()
                .rev()
                .zip(new[prefix..].chars().rev())
                .take(old[prefix..].chars().count().saturating_sub(1))
                .take_while(|(a, b)| a == b)
                .map(|(ch, _)| ch.len_utf8())
                .sum();
            edits.push((
                BytePos::new(offset + prefix),
                BytePos::new(offset + old.len() - suffix),
                new[prefix..new.len() - suffix].to_string(),
            ));
        }
        offset += old.len() + ending.len();
        replacement_end += new.len() + replacement_break.len();
    }
    (offset == end.get() && replacement_end == replacement.len()).then_some(edits)
}

fn remove_blanks(
    input: Analysis<'_>,
    lines: &[VirtualLine<'_>],
    removed: &mut Vec<std::ops::Range<usize>>,
    run: &[usize],
    guard: Option<&Guard>,
) {
    if let Some(guard) = guard {
        for &index in run {
            let origin = lines[index].origin;
            if !guard.allows(
                empty_lines::ID,
                lines[index].source_anchor(input.text()),
                lines[index].source_anchor(input.text()),
            ) {
                continue;
            }
            let start = input.byte_line_starts()[origin];
            let end = input
                .byte_line_starts()
                .get(origin + 1)
                .copied()
                .unwrap_or(input.text().len());
            if let Some(previous) =
                removed.last_mut().filter(|range| range.end == start)
            {
                previous.end = end;
            } else {
                removed.push(start..end);
            }
        }
    } else if let Some(&first) = run.first() {
        let first = lines[first].origin;
        let last = lines[*run.last().expect("a removed blank run is nonempty")].origin;
        let start = input.byte_line_starts()[first];
        let end = input
            .byte_line_starts()
            .get(last + 1)
            .copied()
            .unwrap_or(input.text().len());
        removed.push(start..end);
    }
}

#[derive(Clone)]
pub(crate) struct Bridge<'a> {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) retained_characters: usize,
    pub(crate) prefix_column: usize,
    pub(crate) end_position: Option<(usize, usize)>,
    pub(crate) joined: bool,
    pub(crate) tight_join: bool,
    pub(crate) parts: Option<Vec<RetainedPart<'a>>>,
}

#[derive(Clone)]
pub(crate) struct VirtualLine<'a> {
    pub(crate) origin: usize,
    pub(crate) prefix: usize,
    pub(crate) body: &'a str,
    /// The rows between the first and the last of nested dashes joined into one line.
    pub(crate) middle: Vec<&'a str>,
    pub(crate) tail: &'a str,
    pub(crate) ending: &'a str,
    pub(crate) bom: bool,
    pub(crate) bridge: Option<Box<Bridge<'a>>>,
}

/// Each of `chars` with its byte, counted from `start` where the file holds them.
fn placed<'a>(
    chars: impl Iterator<Item = char> + 'a,
    start: Option<usize>,
) -> impl Iterator<Item = (char, Option<usize>)> + 'a {
    let mut offset = 0;
    chars.map(move |ch| {
        let byte = start.map(|start| start + offset);
        offset += ch.len_utf8();
        (ch, byte)
    })
}

impl<'a> VirtualLine<'a> {
    pub(crate) fn source_anchor(&self, source: &str) -> BytePos {
        BytePos::new(
            self.bridge
                .as_ref()
                .filter(|bridge| bridge.parts.is_some())
                .map_or_else(
                    || self.body.as_ptr() as usize - source.as_ptr() as usize,
                    |bridge| bridge.start,
                ),
        )
    }

    #[expect(
        clippy::inline_always,
        reason = "Keep the streamed layout's per-line constructor inlined."
    )]
    #[inline(always)]
    pub(crate) fn new(
        origin: usize,
        content: &'a str,
        ending: &'a str,
        bom: bool,
    ) -> Self {
        let content = if bom {
            content
                .strip_prefix('\u{feff}')
                .expect("normalized line starts after the BOM")
        } else {
            content
        };
        let prefix = content.len() - content.trim_start_matches(' ').len();
        Self {
            origin,
            prefix,
            body: &content[prefix..],
            middle: Vec::new(),
            tail: "",
            ending,
            bom,
            bridge: None,
        }
    }

    /// Each character of the line at the column the layout gives it, with its byte in
    /// `source` where the file holds it. A row joined straight after its dash gains the
    /// space the join writes, and a collapsed scalar stands where its first line was.
    fn cells<'b>(
        &'b self,
        source: &'b str,
    ) -> impl Iterator<Item = (char, Option<usize>)> + 'b {
        let at = move |text: &str| source.substr_range(text).map(|held| held.start);
        let row = move |text: &'b str| placed(text.chars(), at(text));
        let joined = move |tight: bool, text: &'b str| {
            tight.then_some((' ', None)).into_iter().chain(row(text))
        };
        let tight = |text: &str| !text.is_empty() && !text.starts_with(' ');
        let parts = self.parts().into_iter().flatten().flat_map(move |part| {
            let start = match *part {
                RetainedPart::Source(text) => at(text),
                RetainedPart::Text(_) | RetainedPart::Spaces(_) => None,
            };
            placed(part.piece().chars(), start)
        });
        let collapsed = self
            .bridge
            .as_deref()
            .filter(|bridge| bridge.parts.is_none());
        std::iter::repeat_n((' ', None), self.prefix)
            .chain(row(self.body))
            .chain(parts)
            .chain(
                self.middle
                    .iter()
                    .flat_map(move |text| joined(tight(text), text)),
            )
            .chain(collapsed.into_iter().flat_map(move |bridge| {
                joined(bridge.tight_join, &source[bridge.start..bridge.end])
            }))
            .chain(joined(collapsed.is_none() && tight(self.tail), self.tail))
    }

    /// The bytes of `source` that hold `columns`, where the file writes them in one run.
    pub(crate) fn source_span(
        &self,
        source: &str,
        columns: std::ops::Range<usize>,
    ) -> Option<(BytePos, BytePos)> {
        let (start, end) = self
            .cells(source)
            .map(|(_, byte)| byte)
            .chain(std::iter::repeat(None))
            .skip(columns.start)
            .take(columns.len())
            .try_fold(None, |span: Option<(usize, usize)>, byte| {
                let byte = byte?;
                let (start, end) = span.unwrap_or((byte, byte));
                (source[end..byte].chars().count() <= 1).then_some(Some((start, byte)))
            })
            .flatten()?;
        let width = source[end..].chars().next().map_or(0, char::len_utf8);
        Some((BytePos::new(start), BytePos::new(end + width)))
    }

    fn retained_parts(&self) -> Vec<RetainedPart<'a>> {
        self.parts()
            .map_or_else(|| vec![RetainedPart::Source(self.body)], <[_]>::to_vec)
    }

    fn set_parts(&mut self, source: &'a str, parts: Vec<RetainedPart<'a>>) {
        let anchor = self.source_anchor(source).get();
        self.body = &source[anchor..anchor];
        self.tail = "";
        self.bridge = Some(Box::new(Bridge {
            start: anchor,
            end: anchor,
            retained_characters: 0,
            prefix_column: 0,
            end_position: None,
            joined: false,
            tight_join: false,
            parts: Some(parts),
        }));
    }

    pub(crate) fn split_at(&mut self, source: &'a str, column: usize) -> Self {
        let mut before = Vec::new();
        let mut after = Vec::new();
        let mut remaining = column.saturating_sub(self.prefix);
        for part in self.retained_parts() {
            let width = part.piece().chars().count();
            if width <= remaining {
                before.push(part);
                remaining -= width;
            } else {
                let (left, right) = part.split_at(remaining);
                if remaining > 0 {
                    before.push(left);
                }
                after.push(right);
                remaining = 0;
            }
        }
        let mut below = self.clone();
        below.bom = false;
        below.prefix = column;
        below.set_parts(source, after);
        self.set_parts(source, before);
        below
    }

    pub(crate) fn truncate_at(&mut self, source: &'a str, column: usize) {
        self.split_at(source, column);
    }

    pub(crate) fn append_parts(
        &mut self,
        source: &'a str,
        spaces: usize,
        below: &Self,
    ) {
        let mut parts = self.retained_parts();
        parts.push(RetainedPart::Spaces(spaces));
        parts.extend(below.retained_parts());
        self.ending = below.ending;
        self.set_parts(source, parts);
    }

    pub(crate) fn is_empty(&self) -> bool {
        !self.bom
            && self.prefix == 0
            && self.body.is_empty()
            && self.tail.is_empty()
            && self.bridge.is_none()
    }

    pub(crate) fn content_characters(&self) -> impl Iterator<Item = char> + '_ {
        self.body
            .chars()
            .chain(
                self.parts()
                    .into_iter()
                    .flatten()
                    .flat_map(|part| part.piece().chars()),
            )
            .chain(
                self.middle
                    .iter()
                    .copied()
                    .chain([self.tail])
                    .flat_map(str::chars),
            )
    }

    pub(crate) fn end_column(&self) -> usize {
        self.prefix
            + self
                .content_characters()
                .enumerate()
                .filter_map(|(column, ch)| (!ch.is_whitespace()).then_some(column + 1))
                .last()
                .unwrap_or(0)
    }

    pub(crate) fn spaces_after(&self, source: &str, column: usize) -> usize {
        self.cells(source)
            .skip(column + 1)
            .take_while(|&(ch, _)| ch == ' ')
            .count()
    }

    pub(crate) fn parts(&self) -> Option<&[RetainedPart<'a>]> {
        self.bridge
            .as_ref()
            .and_then(|bridge| bridge.parts.as_deref())
    }

    pub(crate) fn content(&self) -> &str {
        match (self.body.is_empty(), self.parts().and_then(<[_]>::first)) {
            (true, Some(RetainedPart::Source(text) | RetainedPart::Text(text))) => text,
            _ => self.body,
        }
    }
}

pub(crate) fn lines<'a>(input: Analysis<'a>, starts: &[usize]) -> Vec<VirtualLine<'a>> {
    input
        .lines()
        .map(|(line, content, ending)| {
            VirtualLine::new(
                line,
                content,
                ending,
                starts[line] > input.byte_line_starts()[line],
            )
        })
        .collect()
}

fn visit_body<'a>(
    source: &'a str,
    line: &VirtualLine<'a>,
    gaps: &[indentation::Gap],
    edits: &'a [PlanEdit],
    mut write: impl FnMut(Piece<'a>),
) -> Result<(), Fallback> {
    let mut gap = 0;
    let mut column = line.prefix;
    let mut append = |text: Piece<'a>| -> Result<(), Fallback> {
        let mut from = 0;
        let mut valid = true;
        let mut complete = true;
        while valid
            && complete
            && gap < gaps.len()
            && gaps[gap].column() + 2 < column + text.len()
        {
            let site = &gaps[gap];
            let start = (site.column() + 2).saturating_sub(column);
            let end = (site.column() + 2 + site.removed())
                .saturating_sub(column)
                .min(text.len());
            let slices = text.get(from..start).zip(text.get(end..text.len()));
            valid = slices
                .map(|(prefix, _)| {
                    write(prefix);
                    from = end;
                    complete = column + end == site.column() + 2 + site.removed();
                    gap += usize::from(complete);
                })
                .is_some();
        }
        text.get(from..text.len())
            .filter(|_| valid)
            .map(|tail| {
                write(tail);
                column += text.len();
            })
            .ok_or(Fallback::Overlap)
    };
    let selected = line.parts();
    let visit = |(piece, part): (usize, RetainedPart<'a>)| {
        let RetainedPart::Source(part) = part else {
            return append(part.piece());
        };
        if part.is_empty() {
            return Ok(());
        }
        let start = part.as_ptr() as usize - source.as_ptr() as usize;
        let end = start + part.len();
        let mut at = start;
        let bridged = line
            .bridge
            .as_ref()
            .is_some_and(|bridge| bridge.start == end);
        let first = edits.partition_point(|(from, end, _)| {
            end.get() < start || (end.get() == start && from < end)
        });
        edits[first..]
            .iter()
            .take_while(|(from, to, _)| {
                from.get() < end
                    || (piece != 1 && !bridged && from.get() == end && *to == *from)
            })
            .try_for_each(|(from, to, text)| {
                let result = (start <= from.get() && to.get() <= end)
                    .then_some(())
                    .ok_or(Fallback::Overlap)
                    .and_then(|()| append(Piece::Text(&source[at..from.get()])))
                    .and_then(|()| append(text.piece()));
                at = to.get();
                result
            })
            .and_then(|()| append(Piece::Text(&source[at..end])))
    };
    if let Some(parts) = selected {
        return parts.iter().map(|&part| (3, part)).try_for_each(visit);
    }
    let bridge = line
        .bridge
        .as_ref()
        .map(|bridge| &source[bridge.start..bridge.end]);
    std::iter::once(line.body)
        .chain(line.middle.iter().copied())
        .map(|part| (0, part))
        .chain(bridge.map(|part| (1, part)))
        .chain([(2, line.tail)])
        .map(|(piece, part)| (piece, RetainedPart::Source(part)))
        .try_for_each(visit)
}

pub(crate) fn emit_line(
    text: &mut String,
    source: &str,
    line: &VirtualLine<'_>,
    delta: isize,
    gaps: &[indentation::Gap],
) {
    if line.bom {
        text.push('\u{feff}');
    }
    let prefix =
        line.prefix.saturating_add_signed(delta) * usize::from(!line.is_empty());
    text.extend(std::iter::repeat_n(' ', prefix));
    visit_body(source, line, gaps, &[], |part| part.append(text))
        .expect("indentation gaps belong to their virtual line");
    text.push_str(line.ending);
}

impl<'a> LayoutTargets<'a> {
    fn finish_lines(
        mut self,
        passes: &Passes<'_>,
    ) -> Result<LineTargets<'a>, Fallback> {
        let policy = passes.final_newline.as_ref();
        let policy = match &self.0.guard {
            Some(guard) if guard.keeps_endings => {
                policy.and(Some(&crate::fix::NewlinePolicy::FirstBreak))
            }
            _ => policy,
        };
        let final_newline = crate::rules::new_line_at_end_of_file::requirement(
            self.0.input.text(),
            policy,
            Guard::permission(
                self.0.guard.as_deref(),
                crate::rules::new_line_at_end_of_file::ID,
            ),
        )
        .select(
            (0..self.0.layout.lines.len())
                .map(|index| self.0.layout.geometry(index, &self.0.targets)),
        );
        if let Some(final_newline) = final_newline {
            self.0
                .layout
                .lines
                .last_mut()
                .expect("nonempty input has a line")
                .ending = final_newline.materialize();
            self.0.dirty = true;
        }
        self.0.trim(passes);
        self.0.markers(passes);
        self.0.boundaries.sort_by_key(|(start, _, _)| start.get());
        if let Some(cfg) = passes.empty_lines {
            self.0.empty_lines(&cfg);
        }
        self.0.removed.sort_by_key(|range| range.start);
        // A run of blank lines spans the marker removed inside it.
        self.0
            .removed
            .dedup_by(|inner, outer| inner.end <= outer.end);
        let edits = &mut self.0.edits;
        let boundaries = &mut self.0.boundaries;
        edits.sort_by_key(|(start, end, _)| (start.get(), end.get()));
        edits.dedup();
        let disjoint = !edits.windows(2).any(|pair| {
            pair[0].1 > pair[1].0 || (pair[0].0 == pair[1].0 && pair[1].0 == pair[1].1)
        });
        boundaries.sort_by_key(|(start, _, _)| start.get());
        self.0.finish_endings();
        disjoint
            .then_some(LineTargets(self.0))
            .ok_or(Fallback::Overlap)
    }
}

impl<'a> LineTargets<'a> {
    fn fold(mut self, passes: &Passes<'_>) -> Result<EmitPlan<'a>, Fallback> {
        passes
            .line_length
            .map_or(Ok(()), |cfg| {
                self.0
                    .plan_folds(cfg, passes.indentation.is_some(), &passes.prose)
            })
            .map(|()| {
                self.0.dirty |= !self.0.folds.is_empty();
                EmitPlan(self.0)
            })
    }
}
