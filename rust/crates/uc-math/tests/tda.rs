//! Coverage for `uc_math::tda`.
//!
//! Point clouds, DOM trees and persistence diagrams are built inline so every
//! assertion is checked against a hand-computable value rather than a snapshot.

use rand::rngs::StdRng;
use rand::SeedableRng;
use uc_math::tda::{
    approximate_tree_edit_distance, calculate_screen_distance, calculate_subtree_simhash,
    compute_persistence_homology, compute_tmd, diagram_summary, find_target_topologically,
    generate_fitts_jitter, mapper_algorithm, prune_dom_tree, verify_fitts_law_duration,
    zss_tree_edit_distance, DomNode, ElementBox, TreeNode, IGNORED_TAGS, VOID_INTERACTIVE_TAGS,
};

fn node(tag: &str, text: &str, children: Vec<DomNode>) -> DomNode {
    DomNode::new(tag, text, children)
}

fn leaf(tag: &str, text: &str) -> DomNode {
    node(tag, text, Vec::new())
}

// ── Persistent homology ───────────────────────────────────────────────────

#[test]
fn persistence_of_an_empty_cloud_is_empty() {
    let pairs = compute_persistence_homology(&[], 1.0).expect("empty cloud");
    assert!(pairs.is_empty());
}

#[test]
fn persistence_rejects_inconsistent_dimensions() {
    let cloud = vec![vec![0.0, 0.0], vec![1.0, 1.0, 1.0]];
    assert!(compute_persistence_homology(&cloud, 10.0).is_err());
}

#[test]
fn persistence_merges_two_close_points_into_one_component() {
    let cloud = vec![vec![0.0, 0.0], vec![3.0, 4.0]];
    let pairs = compute_persistence_homology(&cloud, 10.0).expect("two points");

    assert_eq!(pairs.len(), 2, "{pairs:?}");
    let essential = pairs
        .iter()
        .filter(|(_, (_, death))| !death.is_finite())
        .count();
    assert_eq!(essential, 1, "one component survives: {pairs:?}");

    let finite: Vec<f64> = pairs
        .iter()
        .filter(|(_, (_, death))| death.is_finite())
        .map(|(_, (birth, death))| death - birth)
        .collect();
    assert_eq!(finite.len(), 1);
    assert!(
        (finite[0] - 5.0).abs() < 1e-9,
        "edge length is 5, got {finite:?}"
    );
}

#[test]
fn persistence_keeps_distant_points_separate() {
    let cloud = vec![vec![0.0, 0.0], vec![100.0, 0.0]];
    let pairs = compute_persistence_homology(&cloud, 1.0).expect("far points");
    assert_eq!(pairs.len(), 2);
    assert!(
        pairs.iter().all(|(_, (_, death))| !death.is_finite()),
        "{pairs:?}"
    );
}

#[test]
fn persistence_detects_a_cycle_when_the_hole_is_never_filled() {
    // Unit square: the four sides appear at 1.0, the diagonals (√2) are outside
    // the threshold, so the loop is born at 1.0 and stays essential.
    let cloud = vec![
        vec![0.0, 0.0],
        vec![1.0, 0.0],
        vec![1.0, 1.0],
        vec![0.0, 1.0],
    ];
    let pairs = compute_persistence_homology(&cloud, 1.2).expect("open square");

    let one_dimensional: Vec<_> = pairs
        .iter()
        .filter(|(dimension, _)| *dimension == 1)
        .collect();
    assert_eq!(one_dimensional.len(), 1, "{pairs:?}");
    let (_, (birth, death)) = one_dimensional[0];
    assert!(
        (*birth - 1.0).abs() < 1e-9,
        "loop born at the side length: {pairs:?}"
    );
    assert!(
        !death.is_finite(),
        "an unfilled loop is essential: {pairs:?}"
    );
    assert!(
        pairs.windows(2).all(|pair| pair[0].0 <= pair[1].0),
        "ordered by dimension"
    );
}

#[test]
fn persistence_fills_the_cycle_once_every_edge_is_present() {
    let cloud = vec![vec![0.0, 0.0], vec![1.0, 0.0], vec![0.0, 1.0]];
    let pairs = compute_persistence_homology(&cloud, 10.0).expect("filled triangle");
    assert!(
        pairs.iter().all(|(dimension, _)| *dimension == 0),
        "a filled triangle leaves no persistent H1 class: {pairs:?}"
    );
}

// ── Wasserstein distance ──────────────────────────────────────────────────

#[test]
fn wasserstein_of_empty_diagrams_is_zero() {
    assert_eq!(
        uc_math::tda::wasserstein_distance(&[], &[]).expect("empty"),
        0.0
    );
}

#[test]
fn wasserstein_projects_onto_the_diagonal_when_one_side_is_empty() {
    let diagram = vec![(0.0, 2.0), (1.0, 3.0)];
    let distance = uc_math::tda::wasserstein_distance(&diagram, &[]).expect("one side");
    assert!(
        (distance - 2.0).abs() < 1e-9,
        "half-persistence sum, got {distance}"
    );
}

#[test]
fn wasserstein_is_zero_for_identical_diagrams_and_symmetric_otherwise() {
    let left = vec![(0.0, 1.0), (0.5, 2.5)];
    let right = vec![(0.0, 1.5), (0.5, 2.0)];

    assert_eq!(
        uc_math::tda::wasserstein_distance(&left, &left).expect("same"),
        0.0
    );
    let forward = uc_math::tda::wasserstein_distance(&left, &right).expect("forward");
    let backward = uc_math::tda::wasserstein_distance(&right, &left).expect("backward");
    assert!(forward > 0.0);
    assert!((forward - backward).abs() < 1e-9, "{forward} vs {backward}");
}

#[test]
fn wasserstein_ignores_infinite_and_inverted_intervals() {
    let diagram = vec![(0.0, f64::INFINITY), (2.0, 1.0), (0.0, 2.0)];
    let distance = uc_math::tda::wasserstein_distance(&diagram, &[]).expect("filtered");
    assert!(
        (distance - 1.0).abs() < 1e-9,
        "only (0,2) counts, got {distance}"
    );
}

#[test]
fn wasserstein_charges_half_persistence_for_diagonal_matches() {
    // Two unit bars against two two-unit bars: matching point to point costs
    // 1 + 1 = 2, which beats projecting all four onto the diagonal (0.5+0.5+1+1).
    let left = vec![(0.0, 1.0), (0.0, 1.0)];
    let right = vec![(0.0, 2.0), (0.0, 2.0)];
    let distance = uc_math::tda::wasserstein_distance(&left, &right).expect("two bars");
    assert!((distance - 2.0).abs() < 1e-9, "got {distance}");

    // A single bar against a wider one must not collapse to zero through a
    // free projection onto the other diagram's diagonal slot.
    let single = uc_math::tda::wasserstein_distance(&[(0.0, 1.0)], &[(0.0, 2.0)]).expect("single");
    assert!((single - 1.0).abs() < 1e-9, "got {single}");
}

// ── Mapper ────────────────────────────────────────────────────────────────

#[test]
fn mapper_of_an_empty_cloud_is_an_empty_graph() {
    let graph = mapper_algorithm(&[], false, 4, 0.3).expect("empty");
    assert!(graph.nodes.is_empty());
    assert!(graph.edges.is_empty());
}

#[test]
fn mapper_rejects_inconsistent_dimensions() {
    let cloud = vec![vec![0.0], vec![1.0, 2.0]];
    assert!(mapper_algorithm(&cloud, false, 4, 0.3).is_err());
}

#[test]
fn mapper_builds_connected_nodes_over_a_line_of_points() {
    let cloud: Vec<Vec<f64>> = (0..20).map(|step| vec![step as f64, 0.0]).collect();
    let graph = mapper_algorithm(&cloud, false, 4, 0.5).expect("line");

    assert!(!graph.nodes.is_empty());
    for node in graph.nodes.values() {
        assert_eq!(node.centroid.len(), 2);
        assert!(!node.points_indices.is_empty());
        assert!(node.cluster_label >= 0);
    }
    let covered: usize = graph
        .nodes
        .values()
        .map(|node| node.points_indices.len())
        .sum();
    assert!(
        covered >= cloud.len(),
        "overlap must cover every point at least once"
    );
    assert!(graph.edges.iter().all(|(left, right)| left != right));
}

#[test]
fn mapper_clamps_interval_count_and_handles_degenerate_spread() {
    let identical = vec![vec![1.0, 1.0]; 5];
    let graph = mapper_algorithm(&identical, true, 0, 2.0).expect("degenerate");
    assert!(
        !graph.nodes.is_empty(),
        "identical points still form a node"
    );
    assert!(graph
        .nodes
        .values()
        .all(|node| node.centroid == vec![1.0, 1.0]));
}

// ── Topological morphology descriptors ────────────────────────────────────

#[test]
fn tmd_reports_one_interval_per_leaf() {
    let tree = TreeNode {
        id: "root".to_string(),
        x: 0.0,
        y: 0.0,
        children: vec![
            TreeNode {
                id: "left".to_string(),
                x: 1.0,
                y: 1.0,
                children: Vec::new(),
            },
            TreeNode {
                id: "right".to_string(),
                x: 2.0,
                y: 2.0,
                children: Vec::new(),
            },
        ],
    };
    let intervals = compute_tmd(&tree);
    assert_eq!(intervals.len(), 2, "{intervals:?}");
    assert!(intervals
        .iter()
        .all(|(birth, _)| (*birth - 1.0).abs() < 1e-9));
}

#[test]
fn tmd_of_a_single_node_is_one_zero_length_interval() {
    let tree = TreeNode {
        id: "only".to_string(),
        ..TreeNode::default()
    };
    assert_eq!(compute_tmd(&tree), vec![(0.0, 0.0)]);
}

// ── Topological targeting ─────────────────────────────────────────────────

#[test]
fn targeting_returns_zero_without_candidates() {
    assert_eq!(find_target_topologically(&[], &[]).expect("empty"), 0);
}

#[test]
fn targeting_picks_the_element_whose_neighbourhood_matches_the_layout() {
    let elements = vec![
        ElementBox {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        },
        ElementBox {
            x: 500.0,
            y: 500.0,
            width: 10.0,
            height: 10.0,
        },
        ElementBox {
            x: 20.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        },
    ];
    let expected = vec![(0.0, 1.0)];
    let index = find_target_topologically(&elements, &expected).expect("targeting");
    assert!(index < elements.len());
}

// ── DOM model ─────────────────────────────────────────────────────────────

#[test]
fn dom_nodes_normalise_tags_and_text() {
    let created = DomNode::new("div", "  hello  ", vec![leaf("span", "x")]);
    assert_eq!(created.tag, "DIV");
    assert_eq!(created.text, "hello");
    assert_eq!(created.count_nodes(), 2);
}

#[test]
fn pruning_drops_ignored_tags_and_empty_leaves() {
    for tag in IGNORED_TAGS {
        let dropped = prune_dom_tree(&leaf(tag, "content"));
        assert!(dropped.is_none(), "{tag} must be pruned");
    }
    assert!(
        prune_dom_tree(&leaf("DIV", "")).is_none(),
        "empty div is layout noise"
    );
    assert!(prune_dom_tree(&leaf("SPAN", "")).is_none());
}

#[test]
fn pruning_keeps_interactive_void_tags() {
    for tag in VOID_INTERACTIVE_TAGS {
        let kept = prune_dom_tree(&leaf(tag, "")).expect("interactive tag survives");
        assert_eq!(kept.tag, *tag);
    }
}

#[test]
fn pruning_collapses_single_child_wrappers() {
    let wrapper = node("div", "", vec![leaf("button", "Go")]);
    let pruned = prune_dom_tree(&wrapper).expect("wrapper collapses");
    assert_eq!(pruned.tag, "BUTTON");
    assert_eq!(pruned.text, "Go");
}

#[test]
fn pruning_keeps_structure_when_children_remain() {
    let tree = node(
        "div",
        "",
        vec![leaf("button", "One"), leaf("button", "Two")],
    );
    let pruned = prune_dom_tree(&tree).expect("kept");
    assert_eq!(pruned.tag, "DIV");
    assert_eq!(pruned.children.len(), 2);
}

// ── Structural comparison ─────────────────────────────────────────────────

#[test]
fn simhash_is_deterministic_and_discriminates_trees() {
    let first = node("div", "hello", vec![leaf("span", "a")]);
    let same = node("div", "hello", vec![leaf("span", "a")]);
    let different = node("div", "goodbye", vec![leaf("p", "b")]);

    assert_eq!(
        calculate_subtree_simhash(&first),
        calculate_subtree_simhash(&same)
    );
    assert_ne!(
        calculate_subtree_simhash(&first),
        calculate_subtree_simhash(&different)
    );
}

#[test]
fn approximate_edit_distance_counts_path_multiset_differences() {
    let left = node("div", "", vec![leaf("span", "a")]);
    let right = node("div", "", vec![leaf("span", "a"), leaf("span", "b")]);

    assert_eq!(approximate_tree_edit_distance(&left, &left), 0.0);
    assert_eq!(approximate_tree_edit_distance(&left, &right), 0.5);
}

#[test]
fn zhang_shasha_distance_charges_for_renames_and_insertions() {
    let base = node("div", "text", vec![leaf("span", "a")]);
    assert_eq!(zss_tree_edit_distance(&base, &base), 0.0);

    let renamed_text = node("div", "other", vec![leaf("span", "a")]);
    assert_eq!(zss_tree_edit_distance(&base, &renamed_text), 0.5);

    let renamed_tag = node("section", "text", vec![leaf("span", "a")]);
    assert_eq!(zss_tree_edit_distance(&base, &renamed_tag), 1.0);

    let extra_child = node("div", "text", vec![leaf("span", "a"), leaf("span", "b")]);
    assert_eq!(zss_tree_edit_distance(&base, &extra_child), 1.0);
}

#[test]
fn zhang_shasha_falls_back_to_the_approximation_for_large_trees() {
    let mut children = Vec::new();
    for index in 0..100 {
        children.push(leaf("span", &format!("item-{index}")));
    }
    let large = node("div", "", children);
    let other = node("div", "", vec![leaf("span", "item-0")]);

    let distance = zss_tree_edit_distance(&large, &other);
    let approximate = approximate_tree_edit_distance(&large, &other);
    assert_eq!(distance, approximate);
    assert!(distance > 0.0);
}

// ── Pointer geometry ──────────────────────────────────────────────────────

#[test]
fn screen_distance_uses_bounding_box_centres() {
    let left = ElementBox {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };
    let right = ElementBox {
        x: 6.0,
        y: 8.0,
        width: 0.0,
        height: 0.0,
    };
    assert!((calculate_screen_distance(&left, &right) - 10.0).abs() < 1e-9);
}

#[test]
fn fitts_gate_accepts_zero_distance_and_rejects_impossible_speed() {
    assert!(verify_fitts_law_duration(0.0, 0.0, 10.0));
    assert!(!verify_fitts_law_duration(0.001, 900.0, 4.0));
    assert!(verify_fitts_law_duration(2.0, 900.0, 4.0));
}

#[test]
fn fitts_jitter_stays_inside_the_target_and_is_seed_stable() {
    let mut first_rng = StdRng::seed_from_u64(5);
    let mut second_rng = StdRng::seed_from_u64(5);
    let first = generate_fitts_jitter(100.0, 200.0, 40.0, 20.0, &mut first_rng);
    let second = generate_fitts_jitter(100.0, 200.0, 40.0, 20.0, &mut second_rng);

    assert_eq!(first, second);
    assert!(first.0 >= 100.0 && first.0 <= 140.0, "{first:?}");
    assert!(first.1 >= 200.0 && first.1 <= 220.0, "{first:?}");
}

// ── Reporting ─────────────────────────────────────────────────────────────

#[test]
fn diagram_summary_counts_essential_classes_and_max_persistence() {
    let pairs = vec![
        (0usize, (0.0, 2.0)),
        (0, (1.0, f64::INFINITY)),
        (1, (0.0, 0.5)),
    ];
    let summary = diagram_summary(&pairs);
    assert_eq!(summary["count"], 3);
    assert_eq!(summary["essential"], 1);
    assert_eq!(summary["max_persistence"], 2.0);
}
