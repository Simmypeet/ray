use rayc_arena::{ID, VecArena};
use rayc_hash::FxHashMap;

use crate::typed_function::{TypedFunctionID, TypedFunctionMap};

#[derive(Debug)]
pub struct BodyDependencyGraph {
    nodes: VecArena<Node>,
    nodes_by_function_id: FxHashMap<TypedFunctionID, ID<Node>>,
}

#[derive(Debug)]
struct Node {
    typed_function_id: TypedFunctionID,
    parent: Option<ID<Self>>,
    children: Vec<ID<Self>>,
}

impl BodyDependencyGraph {
    #[must_use]
    pub fn new(f: &TypedFunctionMap) -> Self {
        let mut graph = Self { nodes: VecArena::new(), nodes_by_function_id: FxHashMap::default() };

        graph.add_node(f.root_id(), None);
        graph.walk(f, f.root_id());

        graph
    }

    pub fn children_of(
        &self,
        function_id: TypedFunctionID,
    ) -> impl Iterator<Item = TypedFunctionID> + '_ {
        let node_id = self.nodes_by_function_id[&function_id];
        self.nodes[node_id].children.iter().map(|&child_id| self.nodes[child_id].typed_function_id)
    }

    fn walk(&mut self, f: &TypedFunctionMap, function_id: TypedFunctionID) {
        let function_body = f.get_function(function_id);
        for child_function_id in
            function_body.expressions().flat_map(|(_, expr)| expr.created_typed_function_id())
        {
            self.add_node(child_function_id, Some(function_id));
            self.walk(f, child_function_id);
        }
    }

    pub fn leaves(&self) -> impl Iterator<Item = TypedFunctionID> + '_ {
        self.nodes
            .iter()
            .filter(|node| node.1.children.is_empty())
            .map(|node| node.1.typed_function_id)
    }

    fn add_node(&mut self, function_id: TypedFunctionID, parent: Option<TypedFunctionID>) {
        let id = self.nodes.insert(Node {
            parent: None, /* Will be properly linked later */
            typed_function_id: function_id,
            children: Vec::new(),
        });

        // duplicated function IDs are not allowed
        assert!(self.nodes_by_function_id.insert(function_id, id).is_none());

        let Some(parent) = parent else {
            return;
        };

        let parent_node_id = self
            .nodes_by_function_id
            .get(&parent)
            .copied()
            .expect("parent function not yet registered");

        // link the child to the parent
        self.nodes[id].parent = Some(parent_node_id);
        self.nodes[parent_node_id].children.push(id);
    }
}
