use qbice::storage::intern::Interned;
use rayc_lexical::tree::{OffsetMode, ROOT_BRANCH_ID, RelativeLocation, RelativeSpan};
use rayc_qbice::TrackedEngine;
use rayc_source_file::{GlobalSourceID, LocalSourceID};
use rayc_symbol::GlobalSymbolID;
use rayc_target::TargetID;
use rayc_type::ty::{Mutability, Ty, TyKind, inference::Inference};

use crate::{
    name_binding::{NameBinding, NameBindingID, PatternBinding, Source},
    statement::{ExpressionStatement, Statement},
    typed_closure::TypedClosureParameter,
    typed_expr::{TypedExpr, TypedExprID, TypedExprKind, closure::Closure, identifier::Identifier},
    typed_function::{TypedFunctionID, TypedFunctionMap},
    typed_variable::TypedVariable,
};

/// Builds a small typed AST by hand.
pub(crate) struct TestMap {
    pub(crate) functions: TypedFunctionMap,
    pub(crate) ty: Interned<Ty>,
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

    pub(crate) fn closure_parameter(
        &mut self,
        owner: TypedFunctionID,
        name: &'static str,
    ) -> NameBindingID {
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
