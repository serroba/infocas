//! File dependency metrics. Vertices are dense production-file IDs. Adjacency
//! lists contain distinct dependencies, without self-edges.
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize)]
pub struct Network {
    pub clustering: f64,
    pub average_path: Option<f64>,
    pub path_sources: usize,
    pub reachable_pairs: usize,
    pub modularity: f64,
    pub communities: usize,
    pub membership: Vec<usize>,
    pub depth: usize,
    pub cyclic_files: usize,
    /// Size of the largest nontrivial strongly connected component.
    pub largest_cycle: usize,
    pub cyclic_groups: Vec<Vec<usize>>,
    pub box_dimension: Option<f64>,
    pub box_counts: Vec<(usize, usize)>,
}

pub fn analyze(adj: &[Vec<usize>], fractal: bool) -> Network {
    let mut undirected = transpose(adj);
    for (neighbors, outgoing) in undirected.iter_mut().zip(adj) {
        neighbors.extend_from_slice(outgoing);
        neighbors.sort_unstable();
        neighbors.dedup();
    }
    let (depth, cyclic_groups) = hierarchy(adj);
    let (average_path, path_sources, reachable_pairs) = paths(adj);
    let (modularity, communities, membership) = partition(&undirected);
    let (box_dimension, box_counts) = if fractal {
        box_cover(&undirected)
    } else {
        (None, vec![])
    };
    Network {
        clustering: clustering(&undirected),
        average_path,
        path_sources,
        reachable_pairs,
        modularity,
        communities,
        membership,
        depth,
        cyclic_files: cyclic_groups.iter().map(Vec::len).sum(),
        largest_cycle: cyclic_groups.iter().map(Vec::len).max().unwrap_or(0),
        cyclic_groups,
        box_dimension,
        box_counts,
    }
}

fn transpose(adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut incoming = vec![vec![]; adj.len()];
    for (u, edges) in adj.iter().enumerate() {
        for &v in edges {
            incoming[v].push(u);
        }
    }
    incoming
}

/// Grow a ball without crossing vertices already assigned to earlier balls.
fn flood(
    adj: &[Vec<usize>],
    seed: usize,
    radius: usize,
    seen: &mut [bool],
    queue: &mut Vec<usize>,
) {
    seen[seed] = true;
    queue.clear();
    queue.push(seed);
    let mut head = 0;
    for _ in 0..radius {
        let end = queue.len();
        if head == end {
            break;
        }
        while head < end {
            for &v in &adj[queue[head]] {
                if !seen[v] {
                    seen[v] = true;
                    queue.push(v);
                }
            }
            head += 1;
        }
    }
}

/// Number of other files that can reach this file, including indirect users.
pub fn impact(adj: &[Vec<usize>], node: usize) -> usize {
    let mut queue = vec![];
    flood(
        &transpose(adj),
        node,
        adj.len(),
        &mut vec![false; adj.len()],
        &mut queue,
    );
    queue.len() - 1
}

// Iterative Kosaraju. During the second pass all predecessors outside the
// current component have already been visited, so depth needs no separate DAG.
fn hierarchy(adj: &[Vec<usize>]) -> (usize, Vec<Vec<usize>>) {
    let n = adj.len();
    let mut seen = vec![false; n];
    let mut order = Vec::with_capacity(n);
    let mut stack = vec![];
    for start in 0..n {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push((start, 0));
        while let Some((u, i)) = stack.pop() {
            if let Some(&v) = adj[u].get(i) {
                stack.push((u, i + 1));
                if !seen[v] {
                    seen[v] = true;
                    stack.push((v, 0));
                }
            } else {
                order.push(u);
            }
        }
    }
    let incoming = transpose(adj);
    let mut depths = vec![0; n];
    let mut cycles = vec![];
    let mut group = vec![];
    seen.fill(false);
    for u in order.into_iter().rev() {
        if seen[u] {
            continue;
        }
        seen[u] = true;
        group.clear();
        group.push(u);
        let mut index = 0;
        let mut depth = 1;
        while index < group.len() {
            for &v in &incoming[group[index]] {
                if seen[v] {
                    depth = depth.max(depths[v] + 1);
                } else {
                    seen[v] = true;
                    group.push(v);
                }
            }
            index += 1;
        }
        for &v in &group {
            depths[v] = depth;
        }
        if group.len() > 1 {
            group.sort_unstable();
            cycles.push(group.clone());
        }
    }
    (depths.into_iter().max().unwrap_or(0), cycles)
}

fn paths(adj: &[Vec<usize>]) -> (Option<f64>, usize, usize) {
    let n = adj.len();
    let mut sources: Vec<_> = (0..n).collect();
    // Partial Fisher-Yates with a fixed seed avoids bias toward early paths.
    if n > 512 {
        let mut state = 42_u64;
        for i in 0..512 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            sources.swap(i, i + state as usize % (n - i));
        }
        sources.truncate(512);
    }
    let (mut pairs, mut sum) = (0, 0_u64);
    let mut distances = vec![usize::MAX; n];
    let mut queue = Vec::with_capacity(n);
    for &source in &sources {
        distances[source] = 0;
        queue.push(source);
        let mut i = 0;
        while i < queue.len() {
            let u = queue[i];
            for &v in &adj[u] {
                if distances[v] == usize::MAX {
                    distances[v] = distances[u] + 1;
                    sum += distances[v] as u64;
                    queue.push(v);
                }
            }
            i += 1;
        }
        pairs += queue.len() - 1;
        for v in queue.drain(..) {
            distances[v] = usize::MAX;
        }
    }
    (
        if pairs == 0 {
            None
        } else {
            Some(sum as f64 / pairs as f64)
        },
        sources.len(),
        pairs,
    )
}

// Orient each edge in increasing (degree, ID) order. Every triangle has one
// minimum vertex and we only scan forward neighbors, even for high-degree hubs.
fn clustering(graph: &[Vec<usize>]) -> f64 {
    let n = graph.len();
    let rank = |u: usize| (graph[u].len(), u);
    let forward: Vec<Vec<_>> = graph
        .iter()
        .enumerate()
        .map(|(u, edges)| {
            edges
                .iter()
                .copied()
                .filter(|&v| rank(u) < rank(v))
                .collect()
        })
        .collect();
    let mut counts = vec![0_usize; n];
    let mut mark = vec![n; n];
    for (u, edges) in forward.iter().enumerate() {
        for &v in edges {
            mark[v] = u;
        }
        for &v in edges {
            for &w in &forward[v] {
                if mark[w] == u {
                    counts[u] += 1;
                    counts[v] += 1;
                    counts[w] += 1;
                }
            }
        }
    }
    counts
        .iter()
        .zip(graph)
        .filter(|(_, edges)| edges.len() >= 2)
        .map(|(&count, edges)| {
            let k = edges.len() as f64;
            2. * count as f64 / (k * (k - 1.))
        })
        .sum::<f64>()
        / n.max(1) as f64
}

type Weighted = Vec<Vec<(usize, usize)>>;

// One Louvain local-moving phase. Self-loop weight from contracted edges is
// invariant under moves. Compare gains after removing u from its old group.
fn local_moves(graph: &Weighted, total: usize) -> (Vec<usize>, usize) {
    let n = graph.len();
    let mut group: Vec<_> = (0..n).collect();
    let degree: Vec<usize> = graph
        .iter()
        .map(|edges| edges.iter().map(|e| e.1).sum())
        .collect();
    let mut volume = degree.clone();
    let mut weights = vec![0; n];
    let mut candidates = vec![];
    for _ in 0..30 {
        let mut changed = false;
        for (u, edges) in graph.iter().enumerate() {
            let old = group[u];
            volume[old] -= degree[u];
            for &(v, w) in edges {
                if v != u {
                    let g = group[v];
                    if weights[g] == 0 {
                        candidates.push(g);
                    }
                    weights[g] += w;
                }
            }
            let score = |g: usize| {
                weights[g] as i128 * total as i128 - degree[u] as i128 * volume[g] as i128
            };
            let mut best = old;
            for &g in &candidates {
                if score(g) > score(best) {
                    best = g;
                }
            }
            for g in candidates.drain(..) {
                weights[g] = 0;
            }
            volume[best] += degree[u];
            group[u] = best;
            changed |= old != best;
        }
        if !changed {
            break;
        }
    }
    let mut next = 0;
    let mut ids = vec![n; n];
    for g in &mut group {
        if ids[*g] == n {
            ids[*g] = next;
            next += 1;
        }
        *g = ids[*g];
    }
    (group, next)
}

fn partition(adj: &[Vec<usize>]) -> (f64, usize, Vec<usize>) {
    let mut membership: Vec<_> = (0..adj.len()).collect();
    let total: usize = adj.iter().map(Vec::len).sum();
    if total == 0 {
        return (0., adj.len(), membership);
    }
    let mut graph: Weighted = adj
        .iter()
        .map(|row| row.iter().map(|&v| (v, 1)).collect())
        .collect();
    loop {
        let (group, count) = local_moves(&graph, total);
        if count == graph.len() {
            break;
        }
        for id in &mut membership {
            *id = group[*id];
        }
        let mut contracted = vec![BTreeMap::new(); count];
        for (u, edges) in graph.iter().enumerate() {
            for &(v, weight) in edges {
                *contracted[group[u]].entry(group[v]).or_default() += weight;
            }
        }
        graph = contracted
            .into_iter()
            .map(|row| row.into_iter().collect())
            .collect();
    }
    let mut modularity = 0.;
    for (g, edges) in graph.iter().enumerate() {
        let volume = edges.iter().map(|e| e.1).sum::<usize>();
        let internal = edges.iter().find(|e| e.0 == g).map_or(0, |e| e.1);
        modularity += internal as f64 / total as f64 - (volume as f64 / total as f64).powi(2);
    }
    (modularity, graph.len(), membership)
}

// A greedy upper bound on covering number. Each ball has pair distances
// strictly below 2r + 1. Smaller components would add a spurious count floor.
fn box_cover(graph: &[Vec<usize>]) -> (Option<f64>, Vec<(usize, usize)>) {
    let n = graph.len();
    let mut seen = vec![false; n];
    let mut component = vec![];
    let mut queue = vec![];
    for u in 0..n {
        if !seen[u] {
            flood(graph, u, n, &mut seen, &mut queue);
            if queue.len() > component.len() {
                std::mem::swap(&mut component, &mut queue);
            }
        }
    }
    component.sort_unstable_by_key(|&u| (std::cmp::Reverse(graph[u].len()), u));
    let mut radius = 1;
    let mut counts = vec![];
    while !component.is_empty() {
        seen.fill(false);
        let mut boxes = 0;
        for &u in &component {
            if !seen[u] {
                flood(graph, u, radius, &mut seen, &mut queue);
                boxes += 1;
            }
        }
        counts.push((2 * radius + 1, boxes));
        if boxes <= 1 {
            break;
        }
        radius *= 2;
    }
    let mut values: Vec<_> = counts.iter().map(|&(_, k)| k).filter(|&k| k > 1).collect();
    values.sort_unstable();
    values.dedup();
    if values.len() < 4 {
        return (None, counts);
    }
    let points: Vec<_> = counts
        .iter()
        .filter(|&&(_, k)| k > 1)
        .map(|&(width, k)| ((width as f64).ln(), (k as f64).ln()))
        .collect();
    let mean = points.iter().map(|p| p.0).sum::<f64>() / points.len() as f64;
    let slope = points.iter().map(|&(x, y)| (x - mean) * y).sum::<f64>()
        / points.iter().map(|&(x, _)| (x - mean).powi(2)).sum::<f64>();
    (Some(-slope), counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_isolated_graphs_have_no_paths_or_exponent() {
        let empty = analyze(&[], true);
        assert_eq!((empty.depth, empty.communities), (0, 0));
        assert!(empty.average_path.is_none());
        assert!(empty.box_dimension.is_none());
        let sparse = analyze(&[vec![], vec![]], true);
        assert_eq!((sparse.depth, sparse.communities), (1, 2));
        assert_eq!(sparse.reachable_pairs, 0);
        assert_eq!(sparse.modularity, 0.);
        assert_eq!(sparse.clustering, 0.);
    }

    #[test]
    fn cycles_collapse_for_depth_but_paths_follow_directions() {
        let graph = vec![vec![1], vec![2], vec![1, 3], vec![], vec![]];
        let m = analyze(&graph, false);
        assert_eq!(m.cyclic_groups, [vec![1, 2]]);
        assert_eq!((m.depth, m.largest_cycle, m.cyclic_files), (3, 2, 2));
        assert_eq!(m.reachable_pairs, 7);
        // 0->1,2,3 costs 1+2+3, 1->2,3 costs 1+2, 2->1,3 costs 1+1.
        assert_eq!(m.average_path, Some(11. / 7.));
        assert_eq!(impact(&graph, 0), 0);
        assert_eq!(impact(&graph, 2), 2);
        assert_eq!(impact(&graph, 3), 3);
    }

    #[test]
    fn triangles_count_reciprocal_links_only_once() {
        let graph = vec![
            vec![1, 2],
            vec![0, 2],
            vec![],
            vec![4],
            vec![5],
            vec![3],
            vec![],
        ];
        let m = analyze(&graph, true);
        assert_eq!(m.clustering, 6. / 7.);
        assert_eq!(m.communities, 3);
        assert_eq!(m.modularity, 0.5);
        assert_eq!(m.membership, [0, 0, 0, 1, 1, 1, 2]);
        assert_eq!((m.cyclic_files, m.largest_cycle), (5, 3));
        assert!(m.box_dimension.is_none());
    }

    #[test]
    fn path_sampling_is_repeatable_and_line_dimension_is_near_one() {
        let graph: Vec<Vec<_>> = (0..1024)
            .map(|u| if u < 1023 { vec![u + 1] } else { vec![] })
            .collect();
        let m = analyze(&graph, true);
        assert_eq!(m.depth, graph.len());
        assert_eq!(m.path_sources, 512);
        assert_eq!(m.average_path, paths(&graph).0);
        assert!((0.8..1.2).contains(&m.box_dimension.unwrap()));
        assert_eq!(m.box_counts.last().unwrap().1, 1);
    }
}
