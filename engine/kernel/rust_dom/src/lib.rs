// engine/kernel/rust_dom/src/lib.rs
//! PyO3 extension: Zhang-Shasha Tree Edit Distance accelerator.
//!
//! Exposes zss_ted_rust(nodes1, nodes2) to Python.  Each node is a
//! (tag: str, text: str, leftmost_leaf: usize) tuple already in postorder.
//! The Python side does the tree traversal; Rust does the O(n^2) DP fill
//! with the GIL released so other Python threads can run concurrently.

use pyo3::prelude::*;
use pyo3::types::PyList;

/// A minimal DOM node representation passed from Python.
struct Node {
    tag: String,
    text: String,
}

#[inline]
fn delete_cost(_n: &Node) -> f64 {
    1.0
}

#[inline]
fn insert_cost(_n: &Node) -> f64 {
    1.0
}

#[inline]
fn rename_cost(a: &Node, b: &Node) -> f64 {
    if a.tag == b.tag {
        if a.text == b.text { 0.0 } else { 0.5 }
    } else {
        1.0
    }
}

/// Core Zhang-Shasha DP kernel.
/// 
odes{1,2} are postorder node lists.
/// ll{1,2}[i] is the leftmost-leaf index for postorder position i.
fn zss_dp(
    nodes1: &[Node],
    ll1: &[usize],
    nodes2: &[Node],
    ll2: &[usize],
) -> f64 {
    let len1 = nodes1.len();
    let len2 = nodes2.len();

    if len1 == 0 && len2 == 0 {
        return 0.0;
    }
    if len1 == 0 {
        return len2 as f64;
    }
    if len2 == 0 {
        return len1 as f64;
    }

    // Build keyroots
    let keyroots1 = build_keyroots(ll1, len1);
    let keyroots2 = build_keyroots(ll2, len2);

    // tree_dist[i][j] = TED between subtrees rooted at postorder i, j
    let mut tree_dist = vec![vec![0.0_f64; len2]; len1];

    for &i in &keyroots1 {
        for &j in &keyroots2 {
            let li = ll1[i];
            let lj = ll2[j];

            let rows = i - li + 2;
            let cols = j - lj + 2;
            let mut fd = vec![vec![0.0_f64; cols]; rows];

            for x in 1..rows {
                fd[x][0] = fd[x - 1][0] + delete_cost(&nodes1[li + x - 1]);
            }
            for y in 1..cols {
                fd[0][y] = fd[0][y - 1] + insert_cost(&nodes2[lj + y - 1]);
            }

            for x in 1..rows {
                for y in 1..cols {
                    let n1_idx = li + x - 1;
                    let n2_idx = lj + y - 1;

                    let del = fd[x - 1][y] + delete_cost(&nodes1[n1_idx]);
                    let ins = fd[x][y - 1] + insert_cost(&nodes2[n2_idx]);

                    if ll1[n1_idx] == li && ll2[n2_idx] == lj {
                        let ren = fd[x - 1][y - 1] + rename_cost(&nodes1[n1_idx], &nodes2[n2_idx]);
                        fd[x][y] = del.min(ins).min(ren);
                        tree_dist[n1_idx][n2_idx] = fd[x][y];
                    } else {
                        let p_i = ll1[n1_idx] - li;
                        let p_j = ll2[n2_idx] - lj;
                        let ren = fd[p_i][p_j] + tree_dist[n1_idx][n2_idx];
                        fd[x][y] = del.min(ins).min(ren);
                    }
                }
            }
        }
    }

    tree_dist[len1 - 1][len2 - 1]
}

fn build_keyroots(ll: &[usize], len: usize) -> Vec<usize> {
    let mut keyroots = Vec::new();
    for i in 0..len {
        let mut is_leftmost = false;
        for j in (i + 1)..len {
            if ll[j] == ll[i] {
                is_leftmost = true;
                break;
            }
        }
        if !is_leftmost {
            keyroots.push(i);
        }
    }
    if !keyroots.contains(&(len - 1)) {
        keyroots.push(len - 1);
    }
    keyroots.sort_unstable();
    keyroots
}

/// Python-facing function.
///
/// Arguments
/// ---------
/// nodes1, nodes2 : list[tuple[str, str, int]]
///     Each element is (tag, text, leftmost_leaf_index) in postorder.
///
/// Returns
/// -------
/// float — Zhang-Shasha tree edit distance.
#[pyfunction]
fn zss_ted_rust(
    py: Python<'_>,
    nodes1_py: &PyList,
    ll1_py: &PyList,
    nodes2_py: &PyList,
    ll2_py: &PyList,
) -> PyResult<f64> {
    // Parse inputs on the Python side (with GIL)
    let mut nodes1: Vec<Node> = Vec::with_capacity(nodes1_py.len());
    for item in nodes1_py.iter() {
        let tup: (String, String) = item.extract()?;
        nodes1.push(Node { tag: tup.0, text: tup.1 });
    }
    let ll1: Vec<usize> = ll1_py.extract()?;

    let mut nodes2: Vec<Node> = Vec::with_capacity(nodes2_py.len());
    for item in nodes2_py.iter() {
        let tup: (String, String) = item.extract()?;
        nodes2.push(Node { tag: tup.0, text: tup.1 });
    }
    let ll2: Vec<usize> = ll2_py.extract()?;

    // Release the GIL for the heavy DP computation
    let result = py.allow_threads(|| zss_dp(&nodes1, &ll1, &nodes2, &ll2));

    Ok(result)
}

/// Module registration
#[pymodule]
fn rust_dom(_py: Python<'_>, m: &PyModule) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(zss_ted_rust, m)?)?;
    Ok(())
}
