use rayc_type::ty::Mutability;
use rayc_typed_ast::{
    typed_expr::{LvalueClassification, LvalueRoot, TypedExprID},
    typed_function::{TypedFunctionID, TypedFunctionLocalID},
};

use crate::{
    diagnostic::{Diagnostic, ExpectedLvalue, ImmutableLvalue, LvalueOperation},
    tast_builder::TAstBuilder,
};

#[derive(Debug)]
pub(super) struct LvalueRequirements {
    queued: Vec<LvalueRequirement>,
}

impl LvalueRequirements {
    #[must_use]
    pub(super) const fn new() -> Self { Self { queued: Vec::new() } }

    fn push(&mut self, requirement: LvalueRequirement) { self.queued.push(requirement); }

    fn take(&mut self) -> Vec<LvalueRequirement> { std::mem::take(&mut self.queued) }
}

#[derive(Debug, Clone, Copy)]
struct LvalueRequirement {
    expression: TypedFunctionLocalID<TypedExprID>,
    operation: LvalueOperation,

    /// An rvalue is stored in a temporary instead of being rejected.
    temporary_allowed: bool,
}

impl TAstBuilder {
    pub fn require_lvalue(&mut self, expression: TypedExprID, operation: LvalueOperation) {
        self.lvalue_requirements.push(LvalueRequirement {
            expression: TypedFunctionLocalID::new(self.current_typed_function_id(), expression),
            operation,
            temporary_allowed: false,
        });
    }

    /// Requires `expression` to be a place, mutable if `mutable`, unless it
    /// is an rvalue, which is borrowed from a temporary.
    pub fn require_lvalue_or_temporary(
        &mut self,
        expression: TypedExprID,
        operation: LvalueOperation,
    ) {
        self.lvalue_requirements.push(LvalueRequirement {
            expression: TypedFunctionLocalID::new(self.current_typed_function_id(), expression),
            operation,
            temporary_allowed: true,
        });
    }

    pub(super) async fn validate_lvalue_requirements(&mut self) {
        for requirement in self.lvalue_requirements.take() {
            match self.function_map.classify_lvalue(
                requirement.expression.function_id(),
                requirement.expression.local_id(),
            ) {
                LvalueClassification::Lvalue(root) => {
                    if requirement.operation.is_mutable()
                        && self
                            .lvalue_root_is_mutable(requirement.expression.function_id(), root)
                            .await
                            == Some(false)
                    {
                        self.push_diagnostic(Diagnostic::ImmutableLvalue(
                            ImmutableLvalue::builder()
                                .operation(requirement.operation)
                                .span(self.span_of_local_expression(requirement.expression))
                                .build(),
                        ));
                    }
                }
                LvalueClassification::NotLvalue if requirement.temporary_allowed => {}
                LvalueClassification::NotLvalue => {
                    self.push_diagnostic(Diagnostic::ExpectedLvalue(
                        ExpectedLvalue::builder()
                            .operation(requirement.operation)
                            .span(self.span_of_local_expression(requirement.expression))
                            .build(),
                    ));
                }
                LvalueClassification::Errored => {}
            }
        }
    }

    async fn lvalue_root_is_mutable(
        &self,
        function_id: TypedFunctionID,
        root: LvalueRoot,
    ) -> Option<bool> {
        match root {
            LvalueRoot::NameBinding(name_binding) => {
                Some(self.function_map.get_name_binding(name_binding).is_mutable())
            }
            LvalueRoot::Dereference(pointer) => {
                let ty = self
                    .latest_type(
                        &self.type_of_local_expression(TypedFunctionLocalID::new(
                            function_id,
                            pointer,
                        )),
                    )
                    .await;

                ty.as_dereferenceable().map(|target| target.mutability() == Mutability::Mutable)
            }
        }
    }
}
