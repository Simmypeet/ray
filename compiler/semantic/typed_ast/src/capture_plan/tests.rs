use qbice::storage::intern::Interned;
use rayc_lexical::tree::{OffsetMode, ROOT_BRANCH_ID, RelativeLocation, RelativeSpan};
use rayc_qbice::TrackedEngine;
use rayc_source_file::{GlobalSourceID, LocalSourceID};
use rayc_symbol::GlobalSymbolID;
use rayc_target::TargetID;
use rayc_type::{
    capture::{CaptureMode, LoadKind},
    ty::{Mutability, Ty, TyKind, inference::Inference},
};

use super::{CapturePlan, CopyOracle};
use crate::{
    name_binding::{NameBinding, NameBindingID, PatternBinding, Source},
    statement::{ExpressionStatement, Statement},
    typed_closure::TypedClosureParameter,
    typed_expr::{
        TypedExpr, TypedExprID, TypedExprKind,
        binary::{Binary, BinaryOp},
        closure::Closure,
        deref::Deref,
        identifier::Identifier,
        literal::Literal,
        r#move::Move,
        paren::Paren,
        ref_of::RefOf,
        tuple::Tuple,
        tuple_index::TupleIndex,
    },
    typed_function::{TypedFunctionID, TypedFunctionMap},
    typed_variable::TypedVariable,
};

pub(crate) struct TestMap {
    pub(crate) functions: TypedFunctionMap,
    ty: Interned<Ty>,
    effect: Interned<Ty>,
    next_span: usize,
}

impl TestMap {
    pub(crate) fn new(engine: &TrackedEngine) -> Self {
        let effect = Ty::new_empty_effect_row(engine);
        Self {
            // the first span is the body of the def
            functions: TypedFunctionMap::new(effect.clone(), Self::span_at(0)),
            ty: Interned::new_duplicating(Ty::Inference(Inference::new(TyKind::Star, 0))),
            effect,
            next_span: 1,
        }
    }

    pub(crate) fn span(&mut self) -> RelativeSpan {
        let offset = self.next_span;
        self.next_span += 1;
        Self::span_at(offset)
    }

    fn span_at(offset: usize) -> RelativeSpan {
        let source_id: GlobalSourceID = TargetID::TEST.make_global(LocalSourceID::new(0, 0));
        RelativeSpan {
            start: RelativeLocation {
                offset,
                mode: OffsetMode::Start,
                relative_to: ROOT_BRANCH_ID,
            },
            end: RelativeLocation {
                offset: offset + 1,
                mode: OffsetMode::End,
                relative_to: ROOT_BRANCH_ID,
            },
            source_id,
        }
    }

    pub(crate) fn variable(&mut self, owner: TypedFunctionID, name: &'static str) -> NameBindingID {
        let span = self.span();
        let variable =
            self.functions.insert_variable(owner, TypedVariable::new(self.ty.clone(), span, None));
        self.insert_binding(owner, Source::Variable(variable), name, span)
    }

    fn closure_parameter(&mut self, owner: TypedFunctionID, name: &'static str) -> NameBindingID {
        let span = self.span();
        let parameter = self
            .functions
            .insert_closure_parameter(owner, TypedClosureParameter::new(self.ty.clone(), span));
        self.insert_binding(owner, Source::ClosureParameter(parameter), name, span)
    }

    fn insert_binding(
        &mut self,
        owner: TypedFunctionID,
        source: Source,
        name: &'static str,
        span: RelativeSpan,
    ) -> NameBindingID {
        let binding = NameBinding::builder()
            .ty(self.ty.clone())
            .name(Interned::new_duplicating_unsized(name))
            .pattern_binding(PatternBinding::new_canonical(source))
            .mutability(Mutability::Mutable)
            .span(span)
            .declared_in(owner)
            .build();
        self.functions.insert_name_binding(binding)
    }

    pub(crate) fn identifier(
        &mut self,
        function: TypedFunctionID,
        binding: NameBindingID,
    ) -> TypedExprID {
        self.expression(function, TypedExprKind::Identifier(Identifier::new(binding)))
    }

    pub(crate) fn expression(
        &mut self,
        function: TypedFunctionID,
        kind: TypedExprKind,
    ) -> TypedExprID {
        self.expression_of_type(function, kind, self.ty.clone())
    }

    pub(crate) fn expression_of_type(
        &mut self,
        function: TypedFunctionID,
        kind: TypedExprKind,
        ty: Interned<Ty>,
    ) -> TypedExprID {
        let span = self.span();
        self.functions.insert_expression(function, TypedExpr::new(kind, span, ty))
    }

    pub(crate) fn thunk(&mut self) -> TypedFunctionID {
        let span = self.span();
        self.functions.insert_thunk(self.ty.clone(), self.effect.clone(), span)
    }

    pub(crate) fn operation_handler(&mut self, operation: GlobalSymbolID) -> TypedFunctionID {
        let span = self.span();
        self.functions.insert_operation_handler(
            operation,
            self.ty.clone(),
            self.effect.clone(),
            span,
            span,
        )
    }

    /// Returns the effect row that every function of the map performs in.
    pub(crate) const fn effect(&self) -> &Interned<Ty> { &self.effect }

    pub(crate) fn closure(&mut self) -> TypedFunctionID {
        let body = self.span();
        self.functions.insert_closure(self.ty.clone(), self.effect.clone(), body, body)
    }

    pub(crate) fn statement(&mut self, function: TypedFunctionID, expression: TypedExprID) {
        // Capture analysis never inspects the discard's Drop dictionary.
        let drop_instance =
            Interned::new_duplicating(Ty::Inference(Inference::new(TyKind::Instance, 1)));
        self.functions.extend_statements(function, [Statement::Expression(
            ExpressionStatement::new(expression, drop_instance),
        )]);
    }

    pub(crate) fn closure_expression(
        &mut self,
        parent: TypedFunctionID,
        child: TypedFunctionID,
    ) -> TypedExprID {
        self.expression(parent, TypedExprKind::Closure(Closure::new(child)))
    }
}

/// Treats every test value as `Copy`, so plain reads only borrow.
struct AllCopy;

impl CopyOracle for AllCopy {
    async fn is_copy(&mut self, _: &Interned<Ty>) -> bool { true }
}

/// Treats every test value as not `Copy`, so plain reads move.
struct NoneCopy;

impl CopyOracle for NoneCopy {
    async fn is_copy(&mut self, _: &Interned<Ty>) -> bool { false }
}

#[tokio::test]
async fn bindings_owned_by_the_current_function_are_not_captured() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let child = map.closure();
    let local = map.variable(child, "local");
    let parameter = map.closure_parameter(child, "parameter");
    let local = map.identifier(child, local);
    let parameter = map.identifier(child, parameter);
    let tuple = map.expression(child, TypedExprKind::Tuple(Tuple::new(vec![local, parameter])));
    map.statement(child, tuple);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let analysis = CapturePlan::analyze(&map.functions, &mut AllCopy).await;

    assert_eq!(analysis.plan(child).captures().len(), 0);
    assert_eq!(analysis.plan(root).captures().len(), 0);
}

#[tokio::test]
async fn repeated_uses_keep_first_encounter_order_and_upgrade_mutability_in_place() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let first = map.variable(root, "first");
    let second = map.variable(root, "second");
    let child = map.closure();

    let first_read = map.identifier(child, first);
    map.statement(child, first_read);
    let second_read = map.identifier(child, second);
    map.statement(child, second_read);
    let first_write = map.identifier(child, first);
    let value = map.expression(child, TypedExprKind::Literal(Literal::Numeric(1)));
    let assignment = map.expression(
        child,
        TypedExprKind::Binary(Binary::new(first_write, BinaryOp::Assign, value)),
    );
    map.statement(child, assignment);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let analysis = CapturePlan::analyze(&map.functions, &mut AllCopy).await;
    let captures: Vec<_> = analysis.plan(child).captures().collect();

    assert_eq!(captures.len(), 2);
    assert_eq!(captures[0].1.name_binding_id(), first);
    assert_eq!(captures[0].1.binding_ty(), &map.ty);
    assert_eq!(captures[0].1.span(), *map.functions.get_name_binding(first).span());
    assert_eq!(captures[0].1.mode(), CaptureMode::Reference(Mutability::Mutable));
    assert_eq!(captures[1].1.name_binding_id(), second);
    assert_eq!(captures[1].1.mode(), CaptureMode::Reference(Mutability::Immutable));
}

#[tokio::test]
async fn address_modes_follow_projections_references_and_dereferences() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let projected = map.variable(root, "projected");
    let referenced = map.variable(root, "referenced");
    let pointer = map.variable(root, "pointer");
    let child = map.closure();

    let projected_id = map.identifier(child, projected);
    let parenthesized = map.expression(child, TypedExprKind::Paren(Paren::new(projected_id)));
    let projection =
        map.expression(child, TypedExprKind::TupleIndex(TupleIndex::new(parenthesized, 0)));
    let value = map.expression(child, TypedExprKind::Literal(Literal::Numeric(1)));
    let projection_assignment = map
        .expression(child, TypedExprKind::Binary(Binary::new(projection, BinaryOp::Assign, value)));
    map.statement(child, projection_assignment);

    let referenced_id = map.identifier(child, referenced);
    let mutable_reference =
        map.expression(child, TypedExprKind::RefOf(RefOf::new(referenced_id, Mutability::Mutable)));
    map.statement(child, mutable_reference);

    let pointer_id = map.identifier(child, pointer);
    let dereference = map.expression(child, TypedExprKind::Deref(Deref::new(pointer_id)));
    let value = map.expression(child, TypedExprKind::Literal(Literal::Numeric(2)));
    let dereference_assignment = map.expression(
        child,
        TypedExprKind::Binary(Binary::new(dereference, BinaryOp::Assign, value)),
    );
    map.statement(child, dereference_assignment);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let analysis = CapturePlan::analyze(&map.functions, &mut AllCopy).await;
    let captures: Vec<_> = analysis
        .plan(child)
        .captures()
        .map(|(_, capture)| (capture.name_binding_id(), capture.mode()))
        .collect();

    assert_eq!(captures, vec![
        (projected, CaptureMode::Reference(Mutability::Mutable)),
        (referenced, CaptureMode::Reference(Mutability::Mutable)),
        (pointer, CaptureMode::Reference(Mutability::Immutable)),
    ]);
}

#[tokio::test]
async fn nested_children_propagate_only_ancestor_captures_with_joined_mutability() {
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let ancestor = map.variable(root, "ancestor");
    let outer = map.closure();
    let parent_local = map.variable(outer, "parent_local");
    let reader = map.closure();
    let writer = map.closure();

    let ancestor_read = map.identifier(reader, ancestor);
    map.statement(reader, ancestor_read);
    let parent_local_write = map.identifier(reader, parent_local);
    let value = map.expression(reader, TypedExprKind::Literal(Literal::Numeric(1)));
    let assignment = map.expression(
        reader,
        TypedExprKind::Binary(Binary::new(parent_local_write, BinaryOp::Assign, value)),
    );
    map.statement(reader, assignment);

    let ancestor_write = map.identifier(writer, ancestor);
    let value = map.expression(writer, TypedExprKind::Literal(Literal::Numeric(2)));
    let assignment = map.expression(
        writer,
        TypedExprKind::Binary(Binary::new(ancestor_write, BinaryOp::Assign, value)),
    );
    map.statement(writer, assignment);

    let reader_closure = map.closure_expression(outer, reader);
    map.statement(outer, reader_closure);
    let writer_closure = map.closure_expression(outer, writer);
    map.statement(outer, writer_closure);
    let outer_closure = map.closure_expression(root, outer);
    map.statement(root, outer_closure);

    let analysis = CapturePlan::analyze(&map.functions, &mut AllCopy).await;
    let reader_captures: Vec<_> = analysis
        .plan(reader)
        .captures()
        .map(|(_, capture)| (capture.name_binding_id(), capture.mode()))
        .collect();
    let writer_captures: Vec<_> = analysis
        .plan(writer)
        .captures()
        .map(|(_, capture)| (capture.name_binding_id(), capture.mode()))
        .collect();
    let outer_captures: Vec<_> = analysis
        .plan(outer)
        .captures()
        .map(|(_, capture)| (capture.name_binding_id(), capture.mode()))
        .collect();

    assert_eq!(reader_captures, vec![
        (ancestor, CaptureMode::Reference(Mutability::Immutable)),
        (parent_local, CaptureMode::Reference(Mutability::Mutable))
    ]);
    assert_eq!(writer_captures, vec![(ancestor, CaptureMode::Reference(Mutability::Mutable))]);
    assert_eq!(outer_captures, vec![(ancestor, CaptureMode::Reference(Mutability::Mutable))]);
    assert_eq!(analysis.plan(root).captures().len(), 0);
}

#[tokio::test]
async fn moving_a_value_wins_over_borrowing_it() {
    // Input: a closure reads a non-`Copy` binding, then assigns to it.
    // Output: the read moves the binding, so it is captured by value, and the
    // assignment writes the closure's own copy.
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let owned = map.variable(root, "owned");
    let child = map.closure();

    let read = map.identifier(child, owned);
    map.statement(child, read);
    let write = map.identifier(child, owned);
    let value = map.expression(child, TypedExprKind::Literal(Literal::Numeric(1)));
    let assignment =
        map.expression(child, TypedExprKind::Binary(Binary::new(write, BinaryOp::Assign, value)));
    map.statement(child, assignment);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let analysis = CapturePlan::analyze(&map.functions, &mut NoneCopy).await;
    let captures: Vec<_> = analysis
        .plan(child)
        .captures()
        .map(|(_, capture)| (capture.name_binding_id(), capture.mode()))
        .collect();

    assert_eq!(captures, vec![(owned, CaptureMode::Value(LoadKind::Implicit))]);
}

#[tokio::test]
async fn explicit_move_captures_a_copy_value_by_value() {
    // Input: a closure applies `move` to a `Copy` binding.
    // Output: the binding is moved into the closure rather than borrowed.
    let engine = rayc_qbice::create_minimal_engine().await;
    let mut map = TestMap::new(&engine);
    let root = map.functions.root_id();
    let copied = map.variable(root, "copied");
    let child = map.closure();

    let operand = map.identifier(child, copied);
    let moved = map.expression(child, TypedExprKind::Move(Move::new(operand)));
    map.statement(child, moved);
    let closure = map.closure_expression(root, child);
    map.statement(root, closure);

    let analysis = CapturePlan::analyze(&map.functions, &mut AllCopy).await;
    let captures: Vec<_> = analysis
        .plan(child)
        .captures()
        .map(|(_, capture)| (capture.name_binding_id(), capture.mode()))
        .collect();

    assert_eq!(captures, vec![(copied, CaptureMode::Value(LoadKind::Move))]);
}
