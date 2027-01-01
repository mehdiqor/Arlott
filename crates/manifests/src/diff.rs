//! Minimal line diffs for reviewed manifest edits.

const CONTEXT: usize = 3;

enum Op {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

fn lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.split_inclusive('\n').collect()
    }
}

fn display(line: &str) -> &str {
    match line.strip_suffix('\n') {
        Some(rest) => rest.strip_suffix('\r').unwrap_or(rest),
        None => line,
    }
}

fn operations(old: &[&str], new: &[&str]) -> Vec<Op> {
    let (n, m) = (old.len(), new.len());
    if n.saturating_mul(m) > 1_000_000 {
        let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let suffix = old[prefix..]
            .iter()
            .rev()
            .zip(new[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let mut ops = Vec::with_capacity(n + m);
        for index in 0..prefix {
            ops.push(Op::Equal(index, index));
        }
        for index in prefix..n - suffix {
            ops.push(Op::Delete(index));
        }
        for index in prefix..m - suffix {
            ops.push(Op::Insert(index));
        }
        for offset in 0..suffix {
            ops.push(Op::Equal(n - suffix + offset, m - suffix + offset));
        }
        return ops;
    }
    let width = m + 1;
    let mut table = vec![0u32; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i * width + j] = if old[i] == new[j] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let mut ops = Vec::with_capacity(n + m);
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && old[i] == new[j] {
            ops.push(Op::Equal(i, j));
            i += 1;
            j += 1;
        } else if i < n && (j == m || table[(i + 1) * width + j] >= table[i * width + j + 1]) {
            ops.push(Op::Delete(i));
            i += 1;
        } else {
            ops.push(Op::Insert(j));
            j += 1;
        }
    }
    ops
}

/// Render a line diff with three lines of context around each change.
pub fn unified(path: &str, before: &str, after: &str) -> String {
    if before == after {
        return String::new();
    }
    let old = lines(before);
    let new = lines(after);
    let ops = operations(&old, &new);
    let mut old_before = Vec::with_capacity(ops.len() + 1);
    let mut new_before = Vec::with_capacity(ops.len() + 1);
    let (mut old_seen, mut new_seen) = (0, 0);
    for op in &ops {
        old_before.push(old_seen);
        new_before.push(new_seen);
        match op {
            Op::Equal(_, _) => {
                old_seen += 1;
                new_seen += 1;
            }
            Op::Delete(_) => old_seen += 1,
            Op::Insert(_) => new_seen += 1,
        }
    }
    old_before.push(old_seen);
    new_before.push(new_seen);

    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter_map(|(index, op)| (!matches!(op, Op::Equal(_, _))).then_some(index))
        .collect();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for index in changed {
        let start = index.saturating_sub(CONTEXT);
        let end = (index + CONTEXT + 1).min(ops.len());
        if let Some(last) = ranges.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            ranges.push((start, end));
        }
    }

    let mut output = format!("--- a/{path}\n+++ b/{path}\n");
    for (start, end) in ranges {
        let old_start = old_before[start];
        let new_start = new_before[start];
        let old_count = ops[start..end]
            .iter()
            .filter(|op| matches!(op, Op::Equal(_, _) | Op::Delete(_)))
            .count();
        let new_count = ops[start..end]
            .iter()
            .filter(|op| matches!(op, Op::Equal(_, _) | Op::Insert(_)))
            .count();
        output.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            if old_count == 0 {
                old_start
            } else {
                old_start + 1
            },
            old_count,
            if new_count == 0 {
                new_start
            } else {
                new_start + 1
            },
            new_count
        ));
        for op in &ops[start..end] {
            match op {
                Op::Equal(old_index, new_index) => {
                    output.push(' ');
                    output.push_str(display(old[*old_index]));
                    output.push('\n');
                    debug_assert_eq!(old[*old_index], new[*new_index]);
                }
                Op::Delete(index) => {
                    output.push('-');
                    output.push_str(display(old[*index]));
                    output.push('\n');
                }
                Op::Insert(index) => {
                    output.push('+');
                    output.push_str(display(new[*index]));
                    output.push('\n');
                }
            }
        }
    }
    output
}
