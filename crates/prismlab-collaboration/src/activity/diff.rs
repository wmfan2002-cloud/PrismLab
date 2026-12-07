//! Bounded line diff for display only. When a changed region is too large for
//! the quadratic table, every old line is shown removed and every new line
//! added: verbose, but still an exact description of the change.

use std::fmt::Write as _;

const CONTEXT: usize = 3;
const MAX_CELLS: usize = 1 << 20;

/// Unified hunks without file headers, plus exact added/removed line counts.
pub(crate) struct LineDiff {
    pub(crate) hunks: String,
    pub(crate) additions: u32,
    pub(crate) deletions: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Keep,
    Remove,
    Add,
}

pub(crate) fn line_diff(old: &str, new: &str) -> LineDiff {
    let old = old.lines().collect::<Vec<_>>();
    let new = new.lines().collect::<Vec<_>>();
    render(&operations(&old, &new))
}

/// Counts of a native unified diff, which is displayed as given.
pub(crate) fn count_unified(diff: &str) -> (u32, u32) {
    diff.lines().fold((0, 0), |(added, removed), line| {
        if line.starts_with('+') && !line.starts_with("+++") {
            (added.saturating_add(1), removed)
        } else if line.starts_with('-') && !line.starts_with("---") {
            (added, removed.saturating_add(1))
        } else {
            (added, removed)
        }
    })
}

fn operations<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<(Op, &'a str)> {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let removed = &old[prefix..old.len() - suffix];
    let added = &new[prefix..new.len() - suffix];
    let mut ops = Vec::with_capacity(old.len() + new.len());
    ops.extend(old[..prefix].iter().map(|line| (Op::Keep, *line)));
    if removed.len().saturating_mul(added.len()) <= MAX_CELLS {
        common_subsequence(removed, added, &mut ops);
    } else {
        ops.extend(removed.iter().map(|line| (Op::Remove, *line)));
        ops.extend(added.iter().map(|line| (Op::Add, *line)));
    }
    ops.extend(
        old[old.len() - suffix..]
            .iter()
            .map(|line| (Op::Keep, *line)),
    );
    ops
}

fn common_subsequence<'a>(old: &[&'a str], new: &[&'a str], ops: &mut Vec<(Op, &'a str)>) {
    let width = new.len() + 1;
    let mut table = vec![0u32; (old.len() + 1) * width];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            table[i * width + j] = if old[i] == new[j] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            ops.push((Op::Keep, old[i]));
            i += 1;
            j += 1;
        } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
            ops.push((Op::Remove, old[i]));
            i += 1;
        } else {
            ops.push((Op::Add, new[j]));
            j += 1;
        }
    }
    ops.extend(old[i..].iter().map(|line| (Op::Remove, *line)));
    ops.extend(new[j..].iter().map(|line| (Op::Add, *line)));
}

fn render(ops: &[(Op, &str)]) -> LineDiff {
    let mut old_before = Vec::with_capacity(ops.len() + 1);
    let mut new_before = Vec::with_capacity(ops.len() + 1);
    let (mut old, mut new) = (0usize, 0usize);
    for (op, _) in ops {
        old_before.push(old);
        new_before.push(new);
        old += usize::from(*op != Op::Add);
        new += usize::from(*op != Op::Remove);
    }
    let changed = ops
        .iter()
        .enumerate()
        .filter(|(_, (op, _))| *op != Op::Keep)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let mut hunks = String::new();
    let mut next = 0;
    while next < changed.len() {
        let first = changed[next];
        let mut last = first;
        while next + 1 < changed.len() && changed[next + 1] - last <= 2 * CONTEXT + 1 {
            next += 1;
            last = changed[next];
        }
        next += 1;
        let start = first.saturating_sub(CONTEXT);
        let end = (last + CONTEXT + 1).min(ops.len());
        let span = &ops[start..end];
        let old_len = span.iter().filter(|(op, _)| *op != Op::Add).count();
        let new_len = span.iter().filter(|(op, _)| *op != Op::Remove).count();
        writeln!(
            hunks,
            "@@ -{},{old_len} +{},{new_len} @@",
            old_before[start] + usize::from(old_len > 0),
            new_before[start] + usize::from(new_len > 0)
        )
        .expect("String formatting is infallible");
        for (op, line) in span {
            hunks.push(match op {
                Op::Keep => ' ',
                Op::Remove => '-',
                Op::Add => '+',
            });
            hunks.push_str(line);
            hunks.push('\n');
        }
    }
    let count = |kind: Op| {
        u32::try_from(ops.iter().filter(|(op, _)| *op == kind).count()).unwrap_or(u32::MAX)
    };
    LineDiff {
        hunks,
        additions: count(Op::Add),
        deletions: count(Op::Remove),
    }
}
