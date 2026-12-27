use super::input::MappingSite;
use super::{Kind, SpacesSetting, Token};
use crate::directives::Directives;
use crate::rules::support::collection_style::RetainedContext;
use crate::rules::{comments::RetainedComments, hyphens};
use crate::text_version::model::Mapping;

pub(super) struct Candidate {
    recipe: Recipe,
    tight: bool,
}

#[derive(Clone)]
pub(super) struct Recipe {
    line: usize,
    split: Option<Split>,
    dash: usize,
}

#[derive(Clone, Copy)]
struct Split {
    column: usize,
    drift: isize,
}

impl Candidate {
    /// Puts the row a split adds at the column its mapping has in the source, which the
    /// lines below it are indented against.
    pub(super) fn measure_split(&mut self, source: &str, starts: &[usize], at: usize) {
        if let Some(split) = &mut self.recipe.split {
            let line = starts.partition_point(|&start| start <= at) - 1;
            let column = source[starts[line]..at].chars().count();
            split.drift = super::to_isize(column) - super::to_isize(split.column);
        }
    }
}

impl Recipe {
    pub(super) const fn line(&self) -> usize {
        self.line
    }

    pub(super) fn into_parts(self) -> (usize, Option<usize>, usize) {
        (self.line, self.split.map(|split| split.column), self.dash)
    }
}

pub(super) struct TightJoins<'a> {
    spaces: SpacesSetting,
    permissions: &'a Directives,
}

impl<'a> TightJoins<'a> {
    pub(super) const fn new(
        spaces: SpacesSetting,
        permissions: &'a Directives,
    ) -> Self {
        Self {
            spaces,
            permissions,
        }
    }

    pub(super) fn mapping_allowed(&self, at: usize) -> bool {
        !self.permissions.is_format_mapping_disabled(at)
    }

    fn allowed(&self, line: usize) -> bool {
        match self.spaces {
            SpacesSetting::Fixed(1) => false,
            SpacesSetting::Fixed(2) => true,
            _ => [line, line + 1]
                .iter()
                .all(|&line| !self.permissions.is_disabled(hyphens::ID, line + 1)),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct MappingAdmission(());

impl MappingAdmission {
    pub(super) fn new(model: &Mapping, context: RetainedContext) -> Option<Self> {
        (model.in_sequence() && !model.has_properties() && !context.in_flow())
            .then_some(Self(()))
    }
}

pub(super) fn from_event(
    _admission: MappingAdmission,
    site: MappingSite,
    entry: &hyphens::EntrySite,
    own_line: bool,
) -> Option<Candidate> {
    let position = entry.inline().map(|dash| (site.line(), dash)).or_else(|| {
        let (dash, comment) = entry.above()?;
        (!comment.has_comment()).then_some((site.line() - 1, dash))
    });
    let (line, dash) = position?;
    if own_line && line == site.line() {
        Some(Candidate {
            recipe: Recipe {
                line,
                split: Some(Split {
                    column: site.column(),
                    drift: 0,
                }),
                dash,
            },
            tight: false,
        })
    } else if !own_line && line + 1 == site.line() && site.column() > dash {
        Some(Candidate {
            recipe: Recipe {
                line,
                split: None,
                dash,
            },
            tight: site.column() == dash + 1,
        })
    } else {
        None
    }
}

pub(super) fn from_tokens(
    entry: &Token,
    start: &Token,
    gap: &hyphens::DashGap<'_>,
    own_line: bool,
    permissions: &Directives,
    formatting: bool,
) -> Option<Candidate> {
    if entry.kind != Kind::BlockEntry
        || start.kind != Kind::BlockMappingStart
        || (!formatting
            && [entry.line, start.line]
                .iter()
                .any(|line| permissions.is_disabled(hyphens::ID, line + 1)))
        || permissions.is_format_mapping_disabled(start.start)
    {
        return None;
    }
    if own_line && start.line == entry.line {
        Some(Candidate {
            recipe: Recipe {
                line: entry.line,
                split: Some(Split {
                    column: start.column,
                    drift: 0,
                }),
                dash: entry.column,
            },
            tight: false,
        })
    } else if !own_line
        && start.line == entry.line + 1
        && (start.column > entry.column + 1
            || (formatting && start.column == entry.column + 1))
        && gap.ends_at(entry.column + 1)
    {
        Some(Candidate {
            recipe: Recipe {
                line: entry.line,
                split: None,
                dash: entry.column,
            },
            tight: start.column == entry.column + 1,
        })
    } else {
        None
    }
}

pub(super) fn settle(
    candidates: Vec<Candidate>,
    comments: &RetainedComments,
    joins: &TightJoins<'_>,
    starts: &[usize],
) -> (Vec<Recipe>, Vec<(usize, usize)>) {
    let document = |line| starts.partition_point(|&at| at <= line);
    let refused: Vec<_> = candidates
        .iter()
        .filter(|candidate| candidate.tight && !joins.allowed(candidate.recipe.line))
        .map(|candidate| document(candidate.recipe.line))
        .collect();
    let mut kept = Vec::new();
    let recipes = candidates
        .into_iter()
        .filter_map(|candidate| {
            let recipe = candidate.recipe;
            if recipe.split.is_some() && comments.line(recipe.line) {
                if !joins.permissions.is_disabled(hyphens::ID, recipe.line + 1) {
                    kept.push((recipe.line + 1, recipe.dash + 1));
                }
                None
            } else if candidate.tight && refused.contains(&document(recipe.line)) {
                None
            } else {
                Some(recipe)
            }
        })
        .collect();
    (recipes, kept)
}

pub(super) struct Rows(Vec<Row>);

struct Row {
    line: usize,
    delta: isize,
    split: Option<Split>,
}

impl Rows {
    pub(super) fn position(
        &self,
        mut position: crate::format::layout::frame::Position,
    ) -> crate::format::layout::frame::Position {
        let row = &self.0[position.line.min(self.0.len() - 1)];
        let below = row.split.filter(|split| position.column >= split.column);
        let delta = below.map_or(row.delta, |split| split.drift);
        position.line = row.line + usize::from(below.is_some());
        position.column = position.column.saturating_add_signed(delta);
        position.byte_column = position.byte_column.saturating_add_signed(delta);
        position
    }
}

pub(super) fn apply_projected<'a>(
    source: &'a str,
    lines: &mut Vec<crate::format::layout::VirtualLine<'a>>,
    recipes: impl Iterator<Item = Recipe>,
) -> Rows {
    let original = std::mem::take(lines);
    let mut rows = Vec::with_capacity(original.len() + 1);
    let mut physical = original.into_iter().enumerate();
    let mut recipes = recipes.peekable();
    while let Some((index, mut current)) = physical.next() {
        let output = lines.len();
        let recipe = recipes.next_if(|recipe| recipe.line == index);
        if let Some(recipe) = recipe {
            if let Some(split) = recipe.split {
                rows.push(Row {
                    line: output,
                    delta: 0,
                    split: Some(split),
                });
                let mut below = current.split_at(source, split.column);
                below.prefix = split.column.saturating_add_signed(split.drift);
                current.truncate_at(source, recipe.dash + 1);
                current.ending =
                    crate::format::layout::line_endings::split(source, current.ending)
                        .materialize();
                lines.push(current);
                lines.push(below);
            } else {
                rows.push(Row {
                    line: output,
                    delta: 0,
                    split: None,
                });
                let (_, below) = physical
                    .next()
                    .expect("a join has a following mapping line");
                let spaces = below.prefix.saturating_sub(recipe.dash + 1).max(1);
                rows.push(Row {
                    line: output,
                    delta: super::to_isize(recipe.dash + 1 + spaces)
                        - super::to_isize(below.prefix),
                    split: None,
                });
                current.truncate_at(source, recipe.dash + 1);
                current.append_parts(source, spaces, &below);
                lines.push(current);
            }
        } else {
            rows.push(Row {
                line: output,
                delta: 0,
                split: None,
            });
            lines.push(current);
        }
    }
    rows.push(Row {
        line: lines.len(),
        delta: 0,
        split: None,
    });
    Rows(rows)
}
