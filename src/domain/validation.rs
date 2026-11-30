use super::graph::INCLUDES_EDGE_TYPE;
use super::{Edge, EdgeTarget, KnowledgeId};
use std::collections::{BTreeSet, HashMap};

/// A current graph inconsistency derived from validated knowledge values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphProblem {
    /// An existing source declares a knowledge target absent from the graph.
    DanglingTarget {
        /// Existing knowledge element that owns the declaration.
        source: KnowledgeId,
        /// Knowledge identity that currently has no element.
        target: KnowledgeId,
    },
    /// A strongly connected includes component containing at least two elements.
    IncludesCycle {
        /// Component identities in lexicographic order.
        members: Vec<KnowledgeId>,
    },
}

/// Incrementally validates declarations against the pinned knowledge identities.
#[derive(Debug)]
pub(crate) struct GraphValidation<'a> {
    indices_by_id: HashMap<&'a str, usize>,
    graph: IncludesGraph<'a>,
    dangling_pairs: BTreeSet<(KnowledgeId, KnowledgeId)>,
}

#[derive(Debug)]
struct IncludesGraph<'a> {
    nodes: Vec<&'a KnowledgeId>,
    outgoing: Vec<Vec<usize>>,
    incoming: Vec<Vec<usize>>,
}

struct FinishingSearch<'a> {
    outgoing: &'a [Vec<usize>],
    visited: Vec<bool>,
    order: Vec<usize>,
    stack: Vec<(usize, usize)>,
}

struct ComponentSearch<'a> {
    incoming: &'a [Vec<usize>],
    visited: Vec<bool>,
    stack: Vec<usize>,
}

/// Returns current dangling targets and includes cycles without changing the inputs.
///
/// Dangling pairs are deduplicated across relation types and sorted by source/target,
/// followed by lexicographically sorted includes components. Only existing sources
/// participate; external source addresses are excluded. Cycles require existing
/// knowledge endpoints. Validated edges already exclude direct self-loops.
///
/// # Arguments
///
/// * `nodes` — the existing knowledge elements that may own or receive edges.
/// * `edges` — the declared edges to inspect.
///
/// # Returns
/// The dangling targets and includes cycles.
pub fn find_graph_problems(
    nodes: &BTreeSet<KnowledgeId>,
    edges: &BTreeSet<Edge>,
) -> Vec<GraphProblem> {
    let mut validation = GraphValidation::new(nodes);
    for edge in edges {
        validation.inspect_edge(edge);
    }
    validation.into_problems()
}

impl<'a> GraphValidation<'a> {
    /// Indexes the existing knowledge identities for incremental declaration checks.
    ///
    /// # Arguments
    ///
    /// * `nodes` — the existing knowledge elements that may own or receive edges.
    pub(crate) fn new(nodes: &'a BTreeSet<KnowledgeId>) -> Self {
        let indices_by_id = nodes
            .iter()
            .enumerate()
            .map(|(index, id)| (id.as_str(), index))
            .collect();
        Self {
            indices_by_id,
            graph: IncludesGraph {
                nodes: nodes.iter().collect(),
                outgoing: vec![Vec::new(); nodes.len()],
                incoming: vec![Vec::new(); nodes.len()],
            },
            dangling_pairs: BTreeSet::new(),
        }
    }

    /// Inspects one declaration, recording a missing endpoint or an includes adjacency.
    ///
    /// # Arguments
    ///
    /// * `edge` — the declaration to inspect against the indexed identities.
    pub(crate) fn inspect_edge(&mut self, edge: &Edge) {
        let EdgeTarget::Knowledge(target) = edge.get_target() else {
            return;
        };
        let Some(&source_index) = self.indices_by_id.get(edge.get_source().as_str()) else {
            return;
        };
        let Some(&target_index) = self.indices_by_id.get(target.as_str()) else {
            self.dangling_pairs
                .insert((edge.get_source().clone(), target.clone()));
            return;
        };
        if edge.get_edge_type().as_str() == INCLUDES_EDGE_TYPE {
            self.graph.outgoing[source_index].push(target_index);
            self.graph.incoming[target_index].push(source_index);
        }
    }

    /// Consumes the accumulated declarations and returns sorted dangling pairs and
    /// includes components.
    ///
    /// # Returns
    /// The dangling targets followed by the includes cycles.
    pub(crate) fn into_problems(self) -> Vec<GraphProblem> {
        let mut problems: Vec<_> = self
            .dangling_pairs
            .into_iter()
            .map(|(source, target)| GraphProblem::DanglingTarget { source, target })
            .collect();
        problems.extend(find_includes_cycles(&self.graph));
        problems
    }
}

fn find_includes_cycles(graph: &IncludesGraph<'_>) -> Vec<GraphProblem> {
    let order = get_finishing_order(&graph.outgoing);
    let mut search = ComponentSearch {
        incoming: &graph.incoming,
        visited: vec![false; graph.nodes.len()],
        stack: Vec::new(),
    };
    let mut components = Vec::new();
    for root in order.into_iter().rev() {
        if search.visited[root] {
            continue;
        }
        let component = search.collect_component(root);
        if component.len() < 2 {
            continue;
        }
        let mut members: Vec<KnowledgeId> = component
            .into_iter()
            .map(|index| graph.nodes[index].clone())
            .collect();
        members.sort_unstable();
        components.push(members);
    }
    components.sort_unstable();
    components
        .into_iter()
        .map(|members| GraphProblem::IncludesCycle { members })
        .collect()
}

fn get_finishing_order(outgoing: &[Vec<usize>]) -> Vec<usize> {
    FinishingSearch {
        outgoing,
        visited: vec![false; outgoing.len()],
        order: Vec::with_capacity(outgoing.len()),
        stack: Vec::new(),
    }
    .collect_order()
}

impl FinishingSearch<'_> {
    fn collect_order(mut self) -> Vec<usize> {
        for root in 0..self.outgoing.len() {
            self.visit_root(root);
        }
        self.order
    }

    fn visit_root(&mut self, root: usize) {
        if self.visited[root] {
            return;
        }
        self.visited[root] = true;
        self.stack.push((root, 0));
        while let Some((node, next_child)) = self.stack.pop() {
            let Some(&child) = self.outgoing[node].get(next_child) else {
                self.order.push(node);
                continue;
            };
            self.stack.push((node, next_child + 1));
            if !self.visited[child] {
                self.visited[child] = true;
                self.stack.push((child, 0));
            }
        }
    }
}

impl ComponentSearch<'_> {
    fn collect_component(&mut self, root: usize) -> Vec<usize> {
        let mut members = Vec::new();
        self.stack.push(root);
        self.visited[root] = true;
        while let Some(node) = self.stack.pop() {
            members.push(node);
            self.visit_parents(node);
        }
        members
    }

    fn visit_parents(&mut self, node: usize) {
        for &parent in &self.incoming[node] {
            if self.visited[parent] {
                continue;
            }
            self.visited[parent] = true;
            self.stack.push(parent);
        }
    }
}

#[cfg(test)]
#[path = "validation_test.rs"]
mod tests;
