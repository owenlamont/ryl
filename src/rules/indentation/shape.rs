use super::input::MappingSite;
use super::{Kind, SpacesSetting, Token};
use crate::directives::Directives;
use crate::format::layout::VirtualLine;
use crate::rules::{empty_lines, hyphens, trailing_spaces};

pub(super) struct Candidate {
    recipe: Recipe,
    tight: bool,
}

#[derive(Clone)]
pub(super) struct Recipe {
    line: usize,
    split: Option<Split>,
    dash: usize,
    /// The blank rows a join drops.
    blanks: usize,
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

    pub(super) fn into_parts(self) -> (Option<usize>, usize, usize) {
        (self.split.map(|split| split.column), self.dash, self.blanks)
    }
}

pub(super) struct TightJoins<'a> {
    spaces: SpacesSetting,
    drops_blank_lines: bool,
    permissions: &'a Directives,
}

impl<'a> TightJoins<'a> {
    pub(super) const fn new(cfg: &super::Config, permissions: &'a Directives) -> Self {
        Self {
            spaces: cfg.spaces,
            drops_blank_lines: cfg.drops_blank_lines,
            permissions,
        }
    }

    pub(super) fn mapping_allowed(&self, at: usize) -> bool {
        !self.permissions.is_format_mapping_disabled(at)
    }

    /// The blank rows between a dash and the mapping below it, if a join can drop them.
    fn blanks(
        &self,
        lines: &[VirtualLine<'_>],
        dash: usize,
        mapping: usize,
    ) -> Option<usize> {
        let between = lines.get(dash + 1..mapping)?;
        between
            .iter()
            .all(|line| {
                self.drops_blank_lines
                    && line.content().trim().is_empty()
                    && ![empty_lines::ID, trailing_spaces::ID]
                        .iter()
                        .any(|id| self.permissions.is_disabled(id, line.origin + 1))
            })
            .then_some(between.len())
    }

    fn split_barrier(&self, line: usize, split: bool) -> Option<&'static str> {
        if self.permissions.targets_from_above(line) {
            Some("the directive above it would cover only the dash")
        } else if split && self.permissions.is_rule_disabled(super::ID, line) {
            Some("an indentation directive keeps the mapping on this line")
        } else {
            None
        }
    }

    fn allowed(&self, line: usize) -> bool {
        match self.spaces {
            SpacesSetting::Fixed(1) => false,
            SpacesSetting::Fixed(2) => true,
            _ => !self.permissions.is_disabled(hyphens::ID, line + 1),
        }
    }
}

pub(super) fn from_event(
    site: MappingSite,
    entry: &hyphens::EntrySite,
    own_line: bool,
    lines: &[VirtualLine<'_>],
    joins: &TightJoins<'_>,
) -> Option<Candidate> {
    let position = entry.inline().map(|dash| (site.line(), dash)).or_else(|| {
        let (above, dash, comment) = entry.above()?;
        (!comment.has_comment()).then_some((above, dash))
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
                blanks: 0,
            },
            tight: false,
        })
    } else if !own_line
        && let Some(blanks) = joins.blanks(lines, line, site.line())
        && site.column() > dash
    {
        Some(Candidate {
            recipe: Recipe {
                line,
                split: None,
                dash,
                blanks,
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
    lines: &[VirtualLine<'_>],
    own_line: bool,
    joins: &TightJoins<'_>,
    formatting: bool,
) -> Option<Candidate> {
    let permissions = joins.permissions;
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
                blanks: 0,
            },
            tight: false,
        })
    } else if !own_line
        && let Some(blanks) = joins.blanks(lines, entry.line, start.line)
        && (start.column > entry.column + 1
            || (formatting && start.column == entry.column + 1))
        && hyphens::dash_gap(lines.get(entry.line)).ends_at(entry.column + 1)
    {
        Some(Candidate {
            recipe: Recipe {
                line: entry.line,
                split: None,
                dash: entry.column,
                blanks,
            },
            tight: start.column == entry.column + 1,
        })
    } else {
        None
    }
}

pub(super) fn settle(
    candidates: Vec<Candidate>,
    joins: &TightJoins<'_>,
    starts: &[usize],
) -> (Vec<Recipe>, Vec<super::rewrite::KeptDash>) {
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
            let line = recipe.line + 1;
            let split = recipe.split.is_some();
            if split && joins.permissions.is_disabled(hyphens::ID, line) {
                None
            } else if let Some(reason) = joins.split_barrier(line, split) {
                if split {
                    kept.push((line, recipe.dash + 1, reason));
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
    splits: Vec<Split>,
}

impl Rows {
    pub(super) fn position(
        &self,
        mut position: crate::format::layout::frame::Position,
    ) -> crate::format::layout::frame::Position {
        let row = &self.0[position.line.min(self.0.len() - 1)];
        let below = row
            .splits
            .partition_point(|split| split.column <= position.column);
        let delta = row.splits[..below]
            .last()
            .map_or(row.delta, |split| split.drift);
        position.line = row.line + below;
        position.column = position.column.saturating_add_signed(delta);
        position.byte_column = position.byte_column.saturating_add_signed(delta);
        position
    }
}

pub(super) fn apply_projected<'a>(
    source: &'a str,
    lines: &mut Vec<VirtualLine<'a>>,
    recipes: impl Iterator<Item = Recipe>,
) -> Rows {
    let original = std::mem::take(lines);
    let mut rows = Vec::with_capacity(original.len() + 1);
    let mut physical = original.into_iter().enumerate();
    let mut recipes = recipes.peekable();
    while let Some((index, mut current)) = physical.next() {
        let output = lines.len();
        let mut splits: Vec<Split> = Vec::new();
        let (mut row, mut moved) = (index, 0);
        while let Some(recipe) = recipes.next_if(|recipe| recipe.line == row) {
            if let Some(split) = recipe.split {
                let drift = splits.last().map_or(0, |split| split.drift);
                let mut below =
                    current.split_at(source, split.column.saturating_add_signed(drift));
                below.prefix = split.column.saturating_add_signed(split.drift);
                current.truncate_at(
                    source,
                    (recipe.dash + 1).saturating_add_signed(drift),
                );
                current.ending =
                    crate::format::layout::line_endings::split(source, current.ending)
                        .materialize();
                lines.push(std::mem::replace(&mut current, below));
                splits.push(split);
            } else {
                let (below_row, below) = physical
                    .nth(recipe.blanks)
                    .expect("a join has a following mapping line");
                let after = (recipe.dash + 1).saturating_add_signed(moved);
                let spaces = below.prefix.saturating_sub(after).max(1);
                row = below_row;
                moved = super::to_isize(after + spaces) - super::to_isize(below.prefix);
                rows.extend((0..=recipe.blanks).map(|_| Row {
                    line: output,
                    delta: moved,
                    splits: Vec::new(),
                }));
                current.truncate_at(source, after);
                current.append_parts(source, spaces, &below);
            }
        }
        rows.insert(
            index,
            Row {
                line: output,
                delta: 0,
                splits,
            },
        );
        lines.push(current);
    }
    debug_assert!(recipes.next().is_none(), "every shape is applied");
    rows.push(Row {
        line: lines.len(),
        delta: 0,
        splits: Vec::new(),
    });
    Rows(rows)
}
