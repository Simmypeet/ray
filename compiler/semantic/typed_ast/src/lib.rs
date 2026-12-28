#![feature(coroutines, iter_from_coroutine)]

use bon::Builder;
use qbice::{Decode, Encode, Identifiable, Query, StableHash, storage::intern::Interned};
use rayc_qbice::TrackedEngine;
use rayc_semantic_element::coroutine_marker::CoroutineMarker;
use rayc_symbol::GlobalSymbolID;
use rayc_type::{
    subst::{MutSubstitutable, Subst},
    ty::application::ClosureID,
};

use crate::{capture_plan::CapturePlan, typed_function::TypedFunctionMap};

pub mod block;
pub mod body_dependency_graph;
pub mod capture_plan;
pub mod capture_plan2;
pub mod irrefutable_pattern;
mod is_solved;
pub mod member_access;
pub mod name_binding;
pub mod statement;
pub mod typed_closure;
pub mod typed_expr;
pub mod typed_function;
pub mod typed_operation_handler;
pub mod typed_thunk;
pub mod typed_variable;

/// A typed AST and the capture layouts inferred for its nested functions.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable, Builder)]
pub struct TypedAst {
    functions: TypedFunctionMap,
    captures: CapturePlan,
    /// Whether building this typed AST reported no error.
    #[builder(default = false)]
    no_error: bool,
    #[builder(default = Vec::new())]
    coroutine_markers: Vec<CoroutineMarker>,
}

impl TypedAst {
    pub fn extend_coroutine_markers(&mut self, markers: impl IntoIterator<Item = CoroutineMarker>) {
        self.coroutine_markers.extend(markers);
    }

    #[must_use]
    pub fn coroutine_markers(&self) -> &[CoroutineMarker] { &self.coroutine_markers }

    /// Returns whether building this typed AST reported no error.
    ///
    /// A later phase reads this to skip the checks that are only meaningful
    /// on a well-typed definition, without asking for the diagnostics.
    #[must_use]
    pub const fn no_error(&self) -> bool { self.no_error }

    /// Records whether building this typed AST reported no error.
    pub const fn set_no_error(&mut self, no_error: bool) { self.no_error = no_error; }

    #[must_use]
    pub const fn functions(&self) -> &TypedFunctionMap { &self.functions }

    #[must_use]
    pub const fn captures(&self) -> &CapturePlan { &self.captures }

    #[must_use]
    pub fn closure_function(
        &self,
        closure_id: ClosureID,
    ) -> Option<typed_function::TypedFunctionID> {
        self.functions.closure_function(closure_id)
    }
}

impl MutSubstitutable for TypedAst {
    async fn apply_mut_subst(&mut self, subst: &Subst, engine: &TrackedEngine) {
        self.functions.apply_mut_subst(subst, engine).await;
        self.captures.apply_mut_subst(subst, engine).await;
    }
}

/// Retrieves the typed AST for a given def ID.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<TypedAst>)]
#[extend(by_val, name = get_typed_ast)]
pub struct Key {
    pub def_id: GlobalSymbolID,
}
