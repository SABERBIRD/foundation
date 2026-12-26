//! One label per group, most shared pictures overall (Python `events._match_groups`, which used scipy's
//! `min_weight_full_bipartite_matching`). The sparse graph is split into connected parts and each part
//! is solved exactly with the Hungarian method; a private dummy column per group lets it stay unmatched.

use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Match `groups` (sets of pictures) to `history` (label → pictures). A pair is eligible when the
/// Jaccard overlap is at least 30%; among eligible pairs the total of shared pictures is maximised.
/// Returns group index → label.
pub fn match_groups(
    groups: &[BTreeSet<String>],
    history: &BTreeMap<String, BTreeSet<String>>,
) -> HashMap<usize, String> {
    let mut out = HashMap::new();
    if groups.is_empty() || history.is_empty() {
        return out;
    }
    let mut owners: HashMap<&str, Vec<&str>> = HashMap::new();
    for (lid, pictures) in history {
        for p in pictures {
            owners.entry(p.as_str()).or_default().push(lid.as_str());
        }
    }
    // eligible edges: (group, label, shared)
    let mut edges: Vec<Vec<(&str, usize)>> = vec![Vec::new(); groups.len()];
    for (g, pictures) in groups.iter().enumerate() {
        let mut overlaps: BTreeMap<&str, usize> = BTreeMap::new();
        for p in pictures {
            for lid in owners.get(p.as_str()).into_iter().flatten() {
                *overlaps.entry(lid).or_default() += 1;
            }
        }
        for (lid, shared) in overlaps {
            let union = pictures.len() + history[lid].len() - shared;
            if shared as f64 / union as f64 >= 0.3 {
                edges[g].push((lid, shared));
            }
        }
    }
    // connected parts (union-find over groups and labels)
    let labels: Vec<&str> = history.keys().map(String::as_str).collect();
    let col: HashMap<&str, usize> = labels.iter().enumerate().map(|(i, l)| (*l, i)).collect();
    let n = groups.len() + labels.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for (g, es) in edges.iter().enumerate() {
        for (lid, _) in es {
            let (a, b) = (
                find(&mut parent, g),
                find(&mut parent, groups.len() + col[lid]),
            );
            parent[a] = b;
        }
    }
    let mut parts: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (g, es) in edges.iter().enumerate() {
        if !es.is_empty() {
            let root = find(&mut parent, g);
            parts.entry(root).or_default().push(g);
        }
    }
    for rows in parts.values() {
        let cols: Vec<&str> = rows
            .iter()
            .flat_map(|g| edges[*g].iter().map(|e| e.0))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let at: HashMap<&str, usize> = cols.iter().enumerate().map(|(i, l)| (*l, i)).collect();
        let width = cols.len() + rows.len();
        let big = 1e12;
        let mut cost = vec![vec![big; width]; rows.len()];
        for (r, g) in rows.iter().enumerate() {
            for (lid, shared) in &edges[*g] {
                cost[r][at[lid]] = -(*shared as f64);
            }
            cost[r][cols.len() + r] = 1.0;
        }
        for (r, c) in hungarian(&cost).into_iter().enumerate() {
            if c < cols.len() {
                out.insert(rows[r], cols[c].to_owned());
            }
        }
    }
    out
}

/// Minimum-cost assignment of every row to a distinct column (rows ≤ columns). Returns the column of
/// each row. O(rows² · columns).
pub fn hungarian(cost: &[Vec<f64>]) -> Vec<usize> {
    let n = cost.len();
    if n == 0 {
        return Vec::new();
    }
    let m = cost[0].len();
    let inf = f64::INFINITY;
    let mut u = vec![0.0; n + 1];
    let mut v = vec![0.0; m + 1];
    let mut p = vec![0usize; m + 1];
    let mut way = vec![0usize; m + 1];
    for i in 1..=n {
        p[0] = i;
        let mut j0 = 0;
        let mut minv = vec![inf; m + 1];
        let mut used = vec![false; m + 1];
        loop {
            used[j0] = true;
            let i0 = p[j0];
            let mut delta = inf;
            let mut j1 = 0;
            for j in 1..=m {
                if !used[j] {
                    let cur = cost[i0 - 1][j - 1] - u[i0] - v[j];
                    if cur < minv[j] {
                        minv[j] = cur;
                        way[j] = j0;
                    }
                    if minv[j] < delta {
                        delta = minv[j];
                        j1 = j;
                    }
                }
            }
            for j in 0..=m {
                if used[j] {
                    u[p[j]] += delta;
                    v[j] -= delta;
                } else {
                    minv[j] -= delta;
                }
            }
            j0 = j1;
            if p[j0] == 0 {
                break;
            }
        }
        loop {
            let j1 = way[j0];
            p[j0] = p[j1];
            j0 = j1;
            if j0 == 0 {
                break;
            }
        }
    }
    let mut out = vec![0; n];
    for j in 1..=m {
        if p[j] > 0 {
            out[p[j] - 1] = j - 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(xs: &[&str]) -> BTreeSet<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn competing_groups_do_not_steal() {
        // label A shares 3 with group 0 and 2 with group 1; label B shares 2 with group 1 only
        let groups = vec![set(&["1", "2", "3"]), set(&["4", "5", "6"])];
        let history: BTreeMap<String, BTreeSet<String>> = [
            ("A".to_string(), set(&["1", "2", "3", "4", "5"])),
            ("B".to_string(), set(&["4", "5"])),
        ]
        .into();
        let m = match_groups(&groups, &history);
        assert_eq!(m.get(&0).map(String::as_str), Some("A"));
        assert_eq!(m.get(&1).map(String::as_str), Some("B"));
        let few: BTreeMap<String, BTreeSet<String>> =
            [("C".to_string(), set(&["1", "x", "y", "z"]))].into();
        assert!(match_groups(&groups, &few).is_empty(), "under 30% overlap");
    }

    #[test]
    fn hungarian_small() {
        let c = vec![
            vec![4.0, 1.0, 3.0],
            vec![2.0, 0.0, 5.0],
            vec![3.0, 2.0, 2.0],
        ];
        let a = hungarian(&c);
        let total: f64 = a.iter().enumerate().map(|(r, c_)| c[r][*c_]).sum();
        assert_eq!(total, 5.0);
    }
}
