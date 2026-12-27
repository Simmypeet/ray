use rayc_arena::{ID, VecArena};
use rayc_hash::FxHashMap;

use crate::{
    typed_expr::{SubExpr, SubExprs, TypedExprID, TypedExprKind},
    typed_function::{TypedFunctionID, TypedFunctionLocalID, TypedFunctionMap},
};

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

    /// The expression that creates this body, `None` for the root.
    created_by: Option<TypedFunctionLocalID<TypedExprID>>,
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
        let function = f.get_function(function_id);
        let mut pending = function
            .statements()
            .flat_map(SubExprs::sub_exprs)
            .map(SubExpr::id)
            .collect::<Vec<_>>();

        while let Some(expression_id) = pending.pop() {
            let expression = function.get_expression(expression_id);
            if matches!(expression.kind(), TypedExprKind::Errored(_)) {
                continue;
            }

            for child in expression.created_typed_function_id() {
                self.add_node(child, Some(TypedFunctionLocalID::new(function_id, expression_id)));
                self.walk(f, child);
            }
            pending.extend(expression.kind().sub_exprs().map(SubExpr::id));
        }
    }

    /// Returns the expression of the parent that creates `function_id`, or
    /// `None` for the root.
    #[must_use]
    pub fn created_by(
        &self,
        function_id: TypedFunctionID,
    ) -> Option<TypedFunctionLocalID<TypedExprID>> {
        self.nodes[self.nodes_by_function_id[&function_id]].created_by
    }

    /// Returns every body after the bodies nested in it.
    pub fn innermost_first(&self) -> impl Iterator<Item = TypedFunctionID> + '_ {
        // `walk` adds a parent before its children
        self.nodes.iter().rev().map(|(_, node)| node.typed_function_id)
    }

    pub fn leaves(&self) -> impl Iterator<Item = TypedFunctionID> + '_ {
        self.nodes
            .iter()
            .filter(|node| node.1.children.is_empty())
            .map(|node| node.1.typed_function_id)
    }

    fn add_node(
        &mut self,
        function_id: TypedFunctionID,
        created_by: Option<TypedFunctionLocalID<TypedExprID>>,
    ) {
        let id = self.nodes.insert(Node {
            parent: None, /* Will be properly linked later */
            typed_function_id: function_id,
            children: Vec::new(),
            created_by,
        });

        // duplicated function IDs are not allowed
        assert!(self.nodes_by_function_id.insert(function_id, id).is_none());

        let Some(parent) = created_by.map(|expression| expression.function_id()) else {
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
