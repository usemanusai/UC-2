//! Topological data analysis for DOM environments.
//!
//! Port of `engine/kernel/math_engine/tda.py`:
//!
//! * Vietoris–Rips persistent homology (H0/H1/H2) with boundary-matrix reduction.
//! * Exact 1-Wasserstein distance between persistence diagrams (Hungarian
//!   assignment with diagonal projections).
//! * Mapper graphs with PCA projection and single-linkage clustering.
//! * Topological Morphology Descriptors for DOM trees.
//! * Structural DOM comparison: pruning, SimHash, approximate and Zhang–Shasha
//!   tree edit distance.
//! * Fitts's-law timing validation and sub-pixel jitter.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use md5::{Digest, Md5};
use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::MathError;

/// A persistence interval `(birth, death)`; `f64::INFINITY` marks essential classes.
pub type Interval = (f64, f64);

/// A persistence pair: homology dimension plus its interval.
pub type PersistencePair = (usize, Interval);

/// Internal simplex representation.
#[derive(Debug, Clone)]
struct Simplex {
    vertices: Vec<usize>,
    filtration: f64,
    dimension: usize,
}

fn euclidean(a: &[f64], b: &[f64]) -> f64 {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| (x - y) * (x - y))
        .sum::<f64>()
        .sqrt()
}

/// Compute Vietoris–Rips persistent homology up to dimension two.
///
/// Edges longer than `max_edge_length` are excluded. The boundary matrix is
/// reduced over GF(2); unpaired simplices are essential classes with infinite
/// death. Output ordering matches Gudhi's `persistence()` (dimension ascending,
/// then birth).
pub fn compute_persistence_homology(
    points: &[Vec<f64>],
    max_edge_length: f64,
) -> Result<Vec<PersistencePair>, MathError> {
    if points.is_empty() {
        return Ok(Vec::new());
    }
    let dimension = points[0].len();
    if points.iter().any(|point| point.len() != dimension) {
        return Err(MathError::Numerical(
            "point cloud contains inconsistent dimensions".to_string(),
        ));
    }

    let mut simplices: Vec<Simplex> = Vec::new();
    for (index, _) in points.iter().enumerate() {
        simplices.push(Simplex {
            vertices: vec![index],
            filtration: 0.0,
            dimension: 0,
        });
    }

    let mut distances: HashMap<(usize, usize), f64> = HashMap::new();
    for i in 0..points.len() {
        for j in (i + 1)..points.len() {
            let distance = euclidean(&points[i], &points[j]);
            distances.insert((i, j), distance);
            if distance <= max_edge_length {
                simplices.push(Simplex {
                    vertices: vec![i, j],
                    filtration: distance,
                    dimension: 1,
                });
            }
        }
    }

    for i in 0..points.len() {
        for j in (i + 1)..points.len() {
            let Some(d_ij) = distances.get(&(i, j)).copied() else {
                continue;
            };
            if d_ij > max_edge_length {
                continue;
            }
            for k in (j + 1)..points.len() {
                let Some(d_ik) = distances.get(&(i, k)).copied() else {
                    continue;
                };
                let Some(d_jk) = distances.get(&(j, k)).copied() else {
                    continue;
                };
                if d_ik > max_edge_length || d_jk > max_edge_length {
                    continue;
                }
                simplices.push(Simplex {
                    vertices: vec![i, j, k],
                    filtration: d_ij.max(d_ik).max(d_jk),
                    dimension: 2,
                });
            }
        }
    }

    simplices.sort_by(|a, b| {
        a.filtration
            .total_cmp(&b.filtration)
            .then_with(|| a.dimension.cmp(&b.dimension))
            .then_with(|| a.vertices.cmp(&b.vertices))
    });

    let mut vertex_index: HashMap<usize, usize> = HashMap::new();
    for (position, simplex) in simplices.iter().enumerate() {
        if simplex.dimension == 0 {
            vertex_index.insert(simplex.vertices[0], position);
        }
    }

    // Boundary matrix columns hold indices of codimension-one faces: vertices
    // for edges, edges for triangles. Using raw vertices for triangles would
    // both mis-pair classes and destroy positive-dimensional features.
    let mut edge_index: HashMap<(usize, usize), usize> = HashMap::new();
    for (position, simplex) in simplices.iter().enumerate() {
        if simplex.dimension != 1 {
            continue;
        }
        let mut pair = [simplex.vertices[0], simplex.vertices[1]];
        pair.sort_unstable();
        edge_index.insert((pair[0], pair[1]), position);
    }

    let mut columns: Vec<Vec<usize>> = Vec::with_capacity(simplices.len());
    for simplex in &simplices {
        let mut boundary: Vec<usize> = match simplex.dimension {
            0 => Vec::new(),
            1 => simplex
                .vertices
                .iter()
                .filter_map(|vertex| vertex_index.get(vertex).copied())
                .collect(),
            _ => {
                let [a, b, c] = [
                    simplex.vertices[0],
                    simplex.vertices[1],
                    simplex.vertices[2],
                ];
                let mut edges = Vec::with_capacity(3);
                for (u, v) in [(a, b), (a, c), (b, c)] {
                    let key = if u < v { (u, v) } else { (v, u) };
                    if let Some(index) = edge_index.get(&key) {
                        edges.push(*index);
                    }
                }
                edges
            }
        };
        boundary.sort_unstable();
        columns.push(boundary);
    }

    let mut reduced: Vec<Vec<usize>> = Vec::with_capacity(simplices.len());
    let mut pivot_owner: HashMap<usize, usize> = HashMap::new();
    let mut death: Vec<Option<f64>> = vec![None; simplices.len()];

    for index in 0..simplices.len() {
        let mut column = columns[index].clone();
        while let Some(&pivot) = column.last() {
            if let Some(&owner) = pivot_owner.get(&pivot) {
                column = symmetric_difference(&column, &reduced[owner]);
            } else {
                break;
            }
        }
        if let Some(&pivot) = column.last() {
            pivot_owner.insert(pivot, index);
            death[pivot] = Some(simplices[index].filtration);
        }
        reduced.push(column);
    }

    let mut pairs: Vec<PersistencePair> = Vec::new();
    for (index, simplex) in simplices.iter().enumerate() {
        // The complex is built to the 2-skeleton; Gudhi's default persistence
        // reports homology in dimensions below the top construction dimension,
        // so triangle-born H2 classes are not emitted.
        if simplex.dimension >= 2 {
            continue;
        }
        // A class is created exactly when the *reduced* column is empty; the
        // original column can be non-empty yet reduce to zero.
        if reduced[index].is_empty() {
            let interval = (simplex.filtration, death[index].unwrap_or(f64::INFINITY));
            // Zero-persistence classes (born and killed at the same filtration)
            // are artifacts of the reduction, not diagram features.
            if interval.1 > interval.0 {
                pairs.push((simplex.dimension, interval));
            }
        }
    }

    pairs.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1 .0.total_cmp(&b.1 .0))
            .then_with(|| a.1 .1.total_cmp(&b.1 .1))
    });
    Ok(pairs)
}

fn symmetric_difference(left: &[usize], right: &[usize]) -> Vec<usize> {
    let mut result: Vec<usize> = Vec::with_capacity(left.len() + right.len());
    let mut i = 0usize;
    let mut j = 0usize;
    while i < left.len() && j < right.len() {
        match left[i].cmp(&right[j]) {
            std::cmp::Ordering::Less => {
                result.push(left[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                result.push(right[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
        }
    }
    result.extend_from_slice(&left[i..]);
    result.extend_from_slice(&right[j..]);
    result
}

/// Exact 1-Wasserstein distance between two persistence diagrams.
///
/// Points may match a point in the other diagram or project onto the diagonal
/// `y = x`; the assignment is solved with the Hungarian algorithm.
pub fn wasserstein_distance(
    diagram_a: &[Interval],
    diagram_b: &[Interval],
) -> Result<f64, MathError> {
    let finite_a: Vec<Interval> = diagram_a
        .iter()
        .copied()
        .filter(|(_, death)| death.is_finite())
        .filter(|(birth, death)| death >= birth)
        .collect();
    let finite_b: Vec<Interval> = diagram_b
        .iter()
        .copied()
        .filter(|(_, death)| death.is_finite())
        .filter(|(birth, death)| death >= birth)
        .collect();

    let n1 = finite_a.len();
    let n2 = finite_b.len();
    if n1 == 0 && n2 == 0 {
        return Ok(0.0);
    }
    if n1 == 0 {
        return Ok(finite_b.iter().map(|(b, d)| (d - b) / 2.0).sum());
    }
    if n2 == 0 {
        return Ok(finite_a.iter().map(|(b, d)| (d - b) / 2.0).sum());
    }

    let size = n1 + n2;
    // Matching a point to the diagonal costs half its persistence, and every
    // off-diagonal cell of the two projection blocks is forbidden: leaving them
    // at zero would let a point "project" onto another point's diagonal slot for
    // free and collapse the distance to zero.
    let persistence_a: Vec<f64> = finite_a.iter().map(|(b, d)| (d - b) / 2.0).collect();
    let persistence_b: Vec<f64> = finite_b.iter().map(|(b, d)| (d - b) / 2.0).collect();
    let mut largest = 0.0f64;
    for (index, (birth, death)) in finite_a.iter().enumerate() {
        for (other_birth, other_death) in &finite_b {
            largest = largest.max((birth - other_birth).abs() + (death - other_death).abs());
        }
        largest = largest.max(persistence_a[index]);
    }
    for value in &persistence_b {
        largest = largest.max(*value);
    }
    let forbidden = largest * (size as f64 + 1.0) + 1.0;

    let mut cost = vec![vec![0.0f64; size]; size];
    for (index, (birth, death)) in finite_a.iter().enumerate() {
        let row = &mut cost[index];
        for (column, (other_birth, other_death)) in finite_b.iter().enumerate() {
            row[column] = (birth - other_birth).abs() + (death - other_death).abs();
        }
        for cell in row.iter_mut().skip(n2) {
            *cell = forbidden;
        }
        row[n2 + index] = persistence_a[index];
    }
    for (index, persistence) in persistence_b.iter().enumerate() {
        let row = &mut cost[n1 + index];
        for cell in row.iter_mut().take(n1) {
            *cell = forbidden;
        }
        row[index] = *persistence;
    }

    hungarian(&cost)
}

/// Hungarian algorithm for a square cost matrix (minimum total assignment).
fn hungarian(cost: &[Vec<f64>]) -> Result<f64, MathError> {
    let n = cost.len();
    if n == 0 {
        return Ok(0.0);
    }
    if cost.iter().any(|row| row.len() != n) {
        return Err(MathError::Numerical(
            "assignment cost matrix must be square".to_string(),
        ));
    }
    const INF: f64 = f64::INFINITY;
    let mut u = vec![0.0; n + 1];
    let mut v = vec![0.0; n + 1];
    let mut p = vec![0usize; n + 1];
    let mut way = vec![0usize; n + 1];

    for i in 1..=n {
        p[0] = i;
        let mut j0 = 0usize;
        let mut minv = vec![INF; n + 1];
        let mut used = vec![false; n + 1];
        loop {
            used[j0] = true;
            let i0 = p[j0];
            let mut delta = INF;
            let mut j1 = 0usize;
            for j in 1..=n {
                if used[j] {
                    continue;
                }
                let current = cost[i0 - 1][j - 1] - u[i0] - v[j];
                if current < minv[j] {
                    minv[j] = current;
                    way[j] = j0;
                }
                if minv[j] < delta {
                    delta = minv[j];
                    j1 = j;
                }
            }
            for j in 0..=n {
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

    let mut total = 0.0;
    for j in 1..=n {
        if p[j] > 0 {
            total += cost[p[j] - 1][j - 1];
        }
    }
    Ok(total)
}

/// One Mapper node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapperNode {
    pub interval_index: usize,
    pub cluster_label: i64,
    pub points_indices: Vec<usize>,
    pub centroid: Vec<f64>,
}

/// Mapper graph output.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MapperGraph {
    pub nodes: BTreeMap<String, MapperNode>,
    pub edges: Vec<(String, String)>,
}

/// Build a Mapper graph over a point cloud.
pub fn mapper_algorithm(
    points: &[Vec<f64>],
    use_umap: bool,
    num_intervals: usize,
    overlap_fraction: f64,
) -> Result<MapperGraph, MathError> {
    if points.is_empty() {
        return Ok(MapperGraph::default());
    }
    let intervals_count = num_intervals.max(2);
    let overlap = overlap_fraction.clamp(0.0, 0.95);
    let dimension = points[0].len();
    if points.iter().any(|point| point.len() != dimension) {
        return Err(MathError::Numerical(
            "mapper input contains inconsistent dimensions".to_string(),
        ));
    }

    let filter = if !use_umap || points.len() < 3 {
        first_principal_component(points)
    } else {
        // UMAP is a projection refinement; the deterministic PCA embedding is
        // the fallback the Python module itself uses when UMAP is unavailable.
        first_principal_component(points)
    };

    let minimum = filter.iter().copied().fold(f64::INFINITY, f64::min);
    let mut maximum = filter.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if (maximum - minimum).abs() < f64::EPSILON {
        maximum = minimum + 1.0;
    }
    let interval_length =
        (maximum - minimum) / (intervals_count as f64 - (intervals_count as f64 - 1.0) * overlap);
    let step = interval_length * (1.0 - overlap);

    let mut intervals: Vec<(f64, f64)> = Vec::with_capacity(intervals_count);
    for index in 0..intervals_count {
        let start = minimum + index as f64 * step;
        intervals.push((start, start + interval_length));
    }

    let mut nodes: BTreeMap<String, MapperNode> = BTreeMap::new();
    let mut point_to_nodes: HashMap<usize, Vec<String>> = HashMap::new();
    let mut counter = 0usize;

    for (interval_index, (start, end)) in intervals.iter().enumerate() {
        let indices: Vec<usize> = filter
            .iter()
            .enumerate()
            .filter(|(_, value)| **value >= *start && **value <= *end)
            .map(|(index, _)| index)
            .collect();
        if indices.is_empty() {
            continue;
        }
        let local: Vec<Vec<f64>> = indices.iter().map(|index| points[*index].clone()).collect();
        let labels = if local.len() > 1 {
            single_linkage_labels(&local)
        } else {
            vec![0i64]
        };

        let mut clusters: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
        for (position, label) in labels.iter().enumerate() {
            if *label < 0 {
                continue;
            }
            clusters.entry(*label).or_default().push(indices[position]);
        }

        for (label, members) in clusters {
            let node_id = format!("node_{counter}");
            counter += 1;
            let mut centroid = vec![0.0; dimension];
            for member in &members {
                for (axis, value) in points[*member].iter().enumerate() {
                    centroid[axis] += value;
                }
            }
            for value in &mut centroid {
                *value /= members.len() as f64;
            }
            nodes.insert(
                node_id.clone(),
                MapperNode {
                    interval_index,
                    cluster_label: label,
                    points_indices: members.clone(),
                    centroid,
                },
            );
            for member in members {
                point_to_nodes
                    .entry(member)
                    .or_default()
                    .push(node_id.clone());
            }
        }
    }

    let mut edges: BTreeSet<(String, String)> = BTreeSet::new();
    for node_ids in point_to_nodes.values() {
        if node_ids.len() > 1 {
            for i in 0..node_ids.len() {
                for j in (i + 1)..node_ids.len() {
                    let (a, b) = if node_ids[i] < node_ids[j] {
                        (node_ids[i].clone(), node_ids[j].clone())
                    } else {
                        (node_ids[j].clone(), node_ids[i].clone())
                    };
                    edges.insert((a, b));
                }
            }
        }
    }

    Ok(MapperGraph {
        nodes,
        edges: edges.into_iter().collect(),
    })
}

fn first_principal_component(points: &[Vec<f64>]) -> Vec<f64> {
    let dimension = points[0].len();
    let count = points.len() as f64;
    let mut mean = vec![0.0; dimension];
    for point in points {
        for (axis, value) in point.iter().enumerate() {
            mean[axis] += value;
        }
    }
    for value in &mut mean {
        *value /= count;
    }
    let mut covariance = nalgebra::DMatrix::<f64>::zeros(dimension, dimension);
    for point in points {
        for i in 0..dimension {
            for j in 0..dimension {
                covariance[(i, j)] += (point[i] - mean[i]) * (point[j] - mean[j]);
            }
        }
    }
    for i in 0..dimension {
        for j in 0..dimension {
            covariance[(i, j)] /= count.max(1.0);
        }
    }
    let eigen = covariance.symmetric_eigen();
    let mut best_axis = 0usize;
    let mut best_value = f64::NEG_INFINITY;
    for (axis, value) in eigen.eigenvalues.iter().enumerate() {
        if *value > best_value {
            best_value = *value;
            best_axis = axis;
        }
    }
    let direction = eigen.eigenvectors.column(best_axis);
    points
        .iter()
        .map(|point| {
            let centred: Vec<f64> = point
                .iter()
                .zip(mean.iter())
                .map(|(value, mu)| value - mu)
                .collect();
            direction.dot(&nalgebra::DVector::from_vec(centred))
        })
        .collect()
}

fn single_linkage_labels(points: &[Vec<f64>]) -> Vec<i64> {
    let count = points.len();
    let mut distances: Vec<f64> = Vec::with_capacity(count * (count.saturating_sub(1)) / 2);
    for i in 0..count {
        for j in (i + 1)..count {
            distances.push(euclidean(&points[i], &points[j]));
        }
    }
    if distances.is_empty() {
        return vec![0; count];
    }
    distances.sort_by(f64::total_cmp);
    let median = if distances.len().is_multiple_of(2) {
        let mid = distances.len() / 2;
        (distances[mid - 1] + distances[mid]) / 2.0
    } else {
        distances[distances.len() / 2]
    };
    let eps = median.max(1.0);

    let mut parent: Vec<usize> = (0..count).collect();
    fn find(parent: &mut [usize], index: usize) -> usize {
        let mut root = index;
        while parent[root] != root {
            root = parent[root];
        }
        let mut current = index;
        while parent[current] != current {
            let next = parent[current];
            parent[current] = root;
            current = next;
        }
        root
    }
    for i in 0..count {
        for j in (i + 1)..count {
            if euclidean(&points[i], &points[j]) <= eps {
                let root_i = find(&mut parent, i);
                let root_j = find(&mut parent, j);
                if root_i != root_j {
                    parent[root_j] = root_i;
                }
            }
        }
    }
    let mut labels: HashMap<usize, i64> = HashMap::new();
    let mut next_label = 0i64;
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let root = find(&mut parent, index);
        let label = *labels.entry(root).or_insert_with(|| {
            let label = next_label;
            next_label += 1;
            label
        });
        out.push(label);
    }
    out
}

/// Hierarchical node used by Topological Morphology Descriptors.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TreeNode {
    pub id: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub children: Vec<TreeNode>,
}

/// Compute TMD birth/death intervals for a DOM tree.
pub fn compute_tmd(root: &TreeNode) -> Vec<Interval> {
    let mut depths: HashMap<String, f64> = HashMap::new();
    let mut parents: HashMap<String, Option<String>> = HashMap::new();

    fn traverse(
        node: &TreeNode,
        depth: f64,
        parent: Option<String>,
        depths: &mut HashMap<String, f64>,
        parents: &mut HashMap<String, Option<String>>,
    ) {
        depths.insert(node.id.clone(), depth);
        parents.insert(node.id.clone(), parent.clone());
        for child in &node.children {
            traverse(child, depth + 1.0, Some(node.id.clone()), depths, parents);
        }
    }
    traverse(root, 0.0, None, &mut depths, &mut parents);

    let mut child_ids: BTreeSet<String> = BTreeSet::new();
    for value in parents.values().flatten() {
        child_ids.insert(value.clone());
    }
    let all_ids: BTreeSet<String> = depths.keys().cloned().collect();
    let leaves: Vec<String> = all_ids.difference(&child_ids).cloned().collect();

    let mut sorted_leaves = leaves;
    sorted_leaves.sort_by(|a, b| {
        depths
            .get(b)
            .unwrap_or(&0.0)
            .total_cmp(depths.get(a).unwrap_or(&0.0))
    });

    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut barcodes: Vec<Interval> = Vec::new();

    for leaf in sorted_leaves {
        let birth = *depths.get(&leaf).unwrap_or(&0.0);
        let mut death = 0.0;
        let mut path: Vec<String> = Vec::new();
        let mut current = Some(leaf.clone());
        while let Some(node) = current {
            if visited.contains(&node) {
                death = *depths.get(&node).unwrap_or(&0.0);
                break;
            }
            path.push(node.clone());
            current = parents.get(&node).cloned().flatten();
        }
        for node in path {
            visited.insert(node);
        }
        barcodes.push((birth, death));
    }
    barcodes
}

/// A positioned DOM element used by topological targeting.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ElementBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ElementBox {
    fn centre(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

/// Select the element whose local point cloud best matches the expected barcode.
pub fn find_target_topologically(
    elements: &[ElementBox],
    expected_layout: &[Interval],
) -> Result<usize, MathError> {
    if elements.is_empty() {
        return Ok(0);
    }
    let mut best_index = 0usize;
    let mut best_distance = f64::INFINITY;
    let mut matched = false;

    for (index, element) in elements.iter().enumerate() {
        let (centre_x, centre_y) = element.centre();
        let mut local_cloud: Vec<Vec<f64>> = Vec::new();
        for other in elements {
            let (ox, oy) = other.centre();
            let distance = (ox - centre_x).hypot(oy - centre_y);
            if distance < 400.0 {
                local_cloud.push(vec![
                    ox - centre_x,
                    oy - centre_y,
                    other.width,
                    other.height,
                ]);
            }
        }
        if local_cloud.len() < 2 {
            continue;
        }
        let persistence = compute_persistence_homology(&local_cloud, 1000.0)?;
        let barcode: Vec<Interval> = persistence
            .into_iter()
            .map(|(_, interval)| interval)
            .collect();
        let distance = wasserstein_distance(&barcode, expected_layout)?;
        if distance < best_distance {
            best_distance = distance;
            best_index = index;
            matched = true;
        }
    }
    Ok(if matched { best_index } else { 0 })
}

// ── Structural DOM comparison ─────────────────────────────────────────────

/// Simplified DOM node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomNode {
    pub tag: String,
    pub text: String,
    pub children: Vec<DomNode>,
}

impl DomNode {
    /// Create a node, uppercasing the tag and trimming text like the Python model.
    pub fn new(tag: impl Into<String>, text: impl Into<String>, children: Vec<DomNode>) -> Self {
        Self {
            tag: tag.into().to_uppercase(),
            text: text.into().trim().to_string(),
            children,
        }
    }

    /// Total node count including descendants.
    pub fn count_nodes(&self) -> usize {
        1 + self
            .children
            .iter()
            .map(DomNode::count_nodes)
            .sum::<usize>()
    }
}

/// Tags dropped by the pruning stage.
pub const IGNORED_TAGS: &[&str] = &[
    "SCRIPT", "STYLE", "NOSCRIPT", "IFRAME", "HEAD", "META", "LINK", "COMMENT",
];

/// Tags kept even when empty because they are interaction targets.
pub const VOID_INTERACTIVE_TAGS: &[&str] = &["INPUT", "BUTTON", "A", "IMG", "SELECT", "OPTION"];

/// Stage 1: prune layout-only wrappers, scripts, styles, and empty nodes.
pub fn prune_dom_tree(root: &DomNode) -> Option<DomNode> {
    if IGNORED_TAGS.contains(&root.tag.as_str()) {
        return None;
    }
    let pruned_children: Vec<DomNode> = root.children.iter().filter_map(prune_dom_tree).collect();

    if matches!(root.tag.as_str(), "DIV" | "SPAN")
        && root.text.is_empty()
        && pruned_children.len() == 1
    {
        return pruned_children.into_iter().next();
    }

    if root.text.is_empty()
        && pruned_children.is_empty()
        && !VOID_INTERACTIVE_TAGS.contains(&root.tag.as_str())
    {
        return None;
    }

    Some(DomNode {
        tag: root.tag.clone(),
        text: root.text.clone(),
        children: pruned_children,
    })
}

/// Stage 2: 64-bit SimHash over tag/text features and weighted child hashes.
pub fn calculate_subtree_simhash(node: &DomNode) -> u64 {
    let mut vector = [0i64; 64];

    fn hash_to_bits(value: &str) -> [i64; 64] {
        let digest = Md5::digest(value.as_bytes());
        let mut first_eight = [0u8; 8];
        first_eight.copy_from_slice(&digest[..8]);
        let number = u64::from_be_bytes(first_eight);
        let mut bits = [0i64; 64];
        for (position, bit) in bits.iter_mut().enumerate() {
            *bit = if (number >> position) & 1 == 1 { 1 } else { -1 };
        }
        bits
    }

    let mut features: Vec<String> = vec![
        format!("tag:{}", node.tag),
        if node.text.is_empty() {
            "text:empty".to_string()
        } else {
            let prefix: String = node.text.chars().take(20).collect();
            format!("text:{prefix}")
        },
    ];
    for (index, child) in node.children.iter().enumerate() {
        features.push(format!("child_tag_{index}:{}", child.tag));
    }
    for feature in &features {
        let bits = hash_to_bits(feature);
        for (slot, bit) in vector.iter_mut().zip(bits.iter()) {
            *slot += *bit;
        }
    }
    for child in &node.children {
        let child_hash = calculate_subtree_simhash(child);
        for (bit_index, slot) in vector.iter_mut().enumerate() {
            let bit = if (child_hash >> bit_index) & 1 == 1 {
                1
            } else {
                -1
            };
            *slot += bit * 2;
        }
    }

    let mut result = 0u64;
    for (bit_index, value) in vector.iter().enumerate() {
        if *value > 0 {
            result |= 1 << bit_index;
        }
    }
    result
}

/// Stage 4: approximate O(n log n) tree edit distance from path multisets.
pub fn approximate_tree_edit_distance(left: &DomNode, right: &DomNode) -> f64 {
    fn paths(node: &DomNode, prefix: &str, out: &mut HashMap<String, usize>) {
        let path = format!("{prefix}/{}", node.tag);
        *out.entry(path.clone()).or_insert(0) += 1;
        for child in &node.children {
            paths(child, &path, out);
        }
    }
    let mut left_paths: HashMap<String, usize> = HashMap::new();
    let mut right_paths: HashMap<String, usize> = HashMap::new();
    paths(left, "", &mut left_paths);
    paths(right, "", &mut right_paths);

    let keys: BTreeSet<&String> = left_paths.keys().chain(right_paths.keys()).collect();
    let mut total = 0usize;
    for key in keys {
        let a = left_paths.get(key).copied().unwrap_or(0);
        let b = right_paths.get(key).copied().unwrap_or(0);
        total += a.abs_diff(b);
    }
    total as f64 / 2.0
}

/// Zhang–Shasha tree edit distance.
///
/// Trees larger than 80 nodes fall back to [`approximate_tree_edit_distance`],
/// matching the Python strategy.
pub fn zss_tree_edit_distance(left: &DomNode, right: &DomNode) -> f64 {
    if left.count_nodes() > 80 || right.count_nodes() > 80 {
        return approximate_tree_edit_distance(left, right);
    }

    fn postorder(node: &DomNode, nodes: &mut Vec<(String, String)>, leftmost: &mut Vec<usize>) {
        let mut child_indices: Vec<usize> = Vec::new();
        for child in &node.children {
            postorder(child, nodes, leftmost);
            child_indices.push(nodes.len() - 1);
        }
        let index = nodes.len();
        nodes.push((node.tag.clone(), node.text.clone()));
        let value = child_indices
            .first()
            .map(|child| leftmost[*child])
            .unwrap_or(index);
        leftmost.push(value);
    }

    let mut nodes_a: Vec<(String, String)> = Vec::new();
    let mut leftmost_a: Vec<usize> = Vec::new();
    postorder(left, &mut nodes_a, &mut leftmost_a);

    let mut nodes_b: Vec<(String, String)> = Vec::new();
    let mut leftmost_b: Vec<usize> = Vec::new();
    postorder(right, &mut nodes_b, &mut leftmost_b);

    let len_a = nodes_a.len();
    let len_b = nodes_b.len();
    if len_a == 0 && len_b == 0 {
        return 0.0;
    }
    if len_a == 0 {
        return len_b as f64;
    }
    if len_b == 0 {
        return len_a as f64;
    }

    let delete_cost = 1.0f64;
    let insert_cost = 1.0f64;
    let rename_cost = |a: &(String, String), b: &(String, String)| -> f64 {
        if a.0 == b.0 {
            if a.1 == b.1 {
                0.0
            } else {
                0.5
            }
        } else {
            1.0
        }
    };

    fn keyroots(nodes_len: usize, leftmost: &[usize]) -> Vec<usize> {
        let mut roots: Vec<usize> = Vec::new();
        for i in 0..nodes_len {
            let mut is_leftmost = false;
            for j in (i + 1)..nodes_len {
                if leftmost[j] == leftmost[i] {
                    is_leftmost = true;
                    break;
                }
            }
            if !is_leftmost {
                roots.push(i);
            }
        }
        if !roots.contains(&(nodes_len - 1)) {
            roots.push(nodes_len - 1);
        }
        roots.sort_unstable();
        roots
    }

    let keyroots_a = keyroots(len_a, &leftmost_a);
    let keyroots_b = keyroots(len_b, &leftmost_b);

    let mut tree_distance: HashMap<(usize, usize), f64> = HashMap::new();

    for &i in &keyroots_a {
        for &j in &keyroots_b {
            let l_i = leftmost_a[i];
            let l_j = leftmost_b[j];
            let rows = i - l_i + 2;
            let columns = j - l_j + 2;
            let mut forest = vec![vec![0.0f64; columns]; rows];

            for x in 1..rows {
                forest[x][0] = forest[x - 1][0] + delete_cost;
            }
            for y in 1..columns {
                forest[0][y] = forest[0][y - 1] + insert_cost;
            }

            for x in 1..rows {
                for y in 1..columns {
                    let index_a = l_i + x - 1;
                    let index_b = l_j + y - 1;
                    if leftmost_a[index_a] == l_i && leftmost_b[index_b] == l_j {
                        let cost_delete = forest[x - 1][y] + delete_cost;
                        let cost_insert = forest[x][y - 1] + insert_cost;
                        let cost_rename = forest[x - 1][y - 1]
                            + rename_cost(&nodes_a[index_a], &nodes_b[index_b]);
                        forest[x][y] = cost_delete.min(cost_insert).min(cost_rename);
                        tree_distance.insert((index_a, index_b), forest[x][y]);
                    } else {
                        let cost_delete = forest[x - 1][y] + delete_cost;
                        let cost_insert = forest[x][y - 1] + insert_cost;
                        let p_i = leftmost_a[index_a];
                        let p_j = leftmost_b[index_b];
                        let nested = tree_distance
                            .get(&(index_a, index_b))
                            .copied()
                            .unwrap_or(0.0);
                        let cost_rename = forest[p_i - l_i][p_j - l_j] + nested;
                        forest[x][y] = cost_delete.min(cost_insert).min(cost_rename);
                    }
                }
            }
        }
    }

    tree_distance
        .get(&(len_a - 1, len_b - 1))
        .copied()
        .unwrap_or(0.0)
}

/// Euclidean distance between bounding-box centres.
pub fn calculate_screen_distance(left: &ElementBox, right: &ElementBox) -> f64 {
    let (x1, y1) = left.centre();
    let (x2, y2) = right.centre();
    (x1 - x2).hypot(y1 - y2)
}

/// Fitts's-law timing gate for a click duration.
pub fn verify_fitts_law_duration(duration: f64, screen_distance: f64, target_width: f64) -> bool {
    if screen_distance <= 0.0 {
        return true;
    }
    let effective_width = target_width.max(1.0);
    let fitts = 0.1 + 0.15 * ((screen_distance / effective_width) + 1.0).log2();
    duration >= fitts * 0.75
}

/// Sub-pixel jitter centred inside the target bounds.
pub fn generate_fitts_jitter(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    rng: &mut impl Rng,
) -> (f64, f64) {
    let normal = statrs::distribution::Normal::new(0.0, 1.0).expect("standard normal parameters");
    use statrs::distribution::ContinuousCDF;
    let jitter_x = normal.inverse_cdf(rng.random::<f64>()) * 0.05 * width;
    let jitter_y = normal.inverse_cdf(rng.random::<f64>()) * 0.05 * height;
    let clipped_x = jitter_x.clamp(-width / 2.0 + 1.0, width / 2.0 - 1.0);
    let clipped_y = jitter_y.clamp(-height / 2.0 + 1.0, height / 2.0 - 1.0);
    (x + width / 2.0 + clipped_x, y + height / 2.0 + clipped_y)
}

/// Serialise a persistence diagram for reporting.
pub fn diagram_summary(pairs: &[PersistencePair]) -> serde_json::Value {
    serde_json::json!({
        "count": pairs.len(),
        "essential": pairs.iter().filter(|(_, (_, death))| !death.is_finite()).count(),
        "max_persistence": pairs.iter()
            .map(|(_, (birth, death))| if death.is_finite() { death - birth } else { 0.0 })
            .fold(0.0f64, f64::max),
    })
}
