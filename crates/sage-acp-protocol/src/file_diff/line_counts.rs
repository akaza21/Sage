/// Work bound for the shortest-edit search (Myers, O((N+M)·D)). A small edit
/// to a large file stays cheap; a pair too different to settle within it has
/// unknown counts rather than an estimate.
const MAX_SEARCH_STEPS: usize = 1_000_000;
/// Edit depth past which the step bound is always exceeded anyway; it sizes
/// the per-diagonal row.
const MAX_EDIT_DEPTH: usize = 2_048;

/// Returns `(additions, deletions)`, or `None` when the bound is reached
/// before the shortest edit is known. A changed trailing newline changes the
/// last line, as it does in a unified diff.
pub fn line_change_counts(old_text: &str, new_text: &str) -> Option<(u64, u64)> {
    let old: Vec<&str> = old_text.split_inclusive('\n').collect();
    let new: Vec<&str> = new_text.split_inclusive('\n').collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[prefix..], &new[prefix..]);
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old, new) = (&old[..old.len() - suffix], &new[..new.len() - suffix]);
    let distance = edit_distance(old, new)?;
    // distance = additions + deletions and additions - deletions = M - N.
    let additions = (distance + new.len() - old.len()) / 2;
    Some((additions as u64, (distance - additions) as u64))
}

/// Myers' greedy shortest edit script length, keeping only the furthest
/// reaching path per diagonal.
fn edit_distance(old: &[&str], new: &[&str]) -> Option<usize> {
    let (n, m) = (old.len(), new.len());
    if n == 0 || m == 0 {
        return Some(n + m);
    }
    let max = (n + m).min(MAX_EDIT_DEPTH);
    let offset = max + 1;
    let mut furthest = vec![0_usize; 2 * max + 3];
    let mut steps = 0_usize;
    for depth in 0..=max {
        for diagonal in (0..=2 * depth).step_by(2) {
            // k = diagonal - depth, stored at index k + offset.
            let index = offset + diagonal - depth;
            let down = diagonal == 0
                || (diagonal != 2 * depth && furthest[index - 1] < furthest[index + 1]);
            let mut x = if down {
                furthest[index + 1]
            } else {
                furthest[index - 1] + 1
            };
            // y = x - k, never negative on a reachable diagonal.
            let mut y = (x + depth).checked_sub(diagonal)?;
            while x < n && y < m && old[x] == new[y] {
                x += 1;
                y += 1;
                steps += 1;
            }
            steps += 1;
            if steps > MAX_SEARCH_STEPS {
                return None;
            }
            furthest[index] = x;
            if x >= n && y >= m {
                return Some(depth);
            }
        }
    }
    None
}
