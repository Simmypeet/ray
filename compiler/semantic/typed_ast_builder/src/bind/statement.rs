use rayc_lexical::tree::RelativeSpan;
use rayc_source_file::SourceElement;
use rayc_symbol::core_item::{CoreItem, get_core_item};
use rayc_syntax::{
    Passable,
    expression::{Arm as ArmSyntax, Expression},
    statement::{Block, Statement as StatementSyntax},
};
use rayc_type::{
    trait_ref::TraitRef,
    ty::{Ty, TyKind, args::Args},
};
use rayc_typed_ast::{
    name_binding::Source,
    statement::{ExpressionStatement, Let, Statement},
    typed_expr::{TypedExprID, statement_block::StatementBlock},
    typed_variable::TypedVariable,
};

use crate::{
    bind::Bind,
    tast_builder::{Position, TAstBuilder},
};

const fn tail_expression(statement: &StatementSyntax) -> Option<&Expression> {
    match statement {
        // these are "terminator" expressions, classify them being a tail
        // expression would be useless
        StatementSyntax::Expression(
            Expression::Return(_) | Expression::Break(_) | Expression::Continue(_),
        )
        | StatementSyntax::Let(_) => None,
        StatementSyntax::Expression(
            expression @ (Expression::RunWith(_)
            | Expression::Handle(_)
            | Expression::Closure(_)
            | Expression::IfElse(_)
            | Expression::While(_)
            | Expression::Unsafe(_)
            | Expression::Binary(_)
            | Expression::Match(_)),
        ) => Some(expression),
    }
}

/// The statements of a bound block, and its tail in value position.
#[derive(Debug, Default)]
pub(crate) struct BoundBlock {
    statements: Vec<Statement>,
    tail: Option<TypedExprID>,
}

impl BoundBlock {
    /// A block with no statements whose value is `tail`.
    pub(crate) const fn of_tail(tail: TypedExprID) -> Self {
        Self { statements: Vec::new(), tail: Some(tail) }
    }
}

impl TAstBuilder {
    pub async fn bind_statement(&mut self, statement: &StatementSyntax) -> Statement {
        match statement {
            StatementSyntax::Let(l) => {
                let pattern = l.pattern();

                // The parser has already reported a malformed initializer, so
                // it is bound as an errored expression of the error type.
                let mut expr_id = match l.assignment().map(|a| (a.expression(), a.span())) {
                    Some((Some(expr), _)) => Some(self.bind(expr).await),
                    Some((None, span)) => Some(self.push_syntax_error_expression(span)),
                    None => None,
                };

                // Only an annotated `let` is a coercion site. The parser has
                // already reported a malformed annotation, so its type is the
                // error type rather than an inference.
                let (var_ty, ty_anno) = match l.type_annotation().map(|a| a.r#type()) {
                    Some(Some(annotation)) => {
                        let (var_ty, ty_anno) =
                            self.resolve_local_type_annotation(&annotation).await;

                        if let Some(id) = expr_id {
                            expr_id = Some(self.coerce(id, &var_ty).await);
                        }

                        (var_ty, Some(ty_anno))
                    }
                    Some(None) => (Ty::new_error(TyKind::Star, self.engine()), None),
                    None => (self.new_type_inference(), None),
                };

                let var_id = self.insert_variable(TypedVariable::new(
                    var_ty.clone(),
                    pattern.as_ref().map_or_else(|| l.span(), SourceElement::span),
                    ty_anno,
                ));

                if let Some(expr_id) = expr_id {
                    self.push_variable_assignment_constraint(&var_ty, expr_id).await;
                }

                // the initializer is bound before the pattern, so the pattern
                // is visible only after the statement
                let name_binding_group_id = self.push_new_name_binding_group(l.span().end);

                if let Some(pat) = pattern {
                    let scrutinee_span = l
                        .assignment()
                        .and_then(|x| x.expression())
                        .map_or_else(|| pat.span(), |x| x.span());

                    self.insert_name_binding_to_group_from_irrefutable_pattern(
                        name_binding_group_id,
                        &pat,
                        &var_ty,
                        Source::Variable(var_id),
                        scrutinee_span,
                    )
                    .await;
                }

                Statement::Let(
                    Let::builder()
                        .variable_id(var_id)
                        .name_binding_group_id(name_binding_group_id)
                        .maybe_expression(expr_id)
                        .span(l.span())
                        .build(),
                )
            }

            StatementSyntax::Expression(expression) => {
                let expr = self.bind_in_position(expression.clone(), Position::Discard).await;
                self.expression_statement(expr).await
            }
        }
    }

    /// Binds the statements of `block`, keeping its tail in value position.
    pub(crate) async fn bind_block_statements(
        &mut self,
        block: &Block,
        position: Position,
    ) -> BoundBlock {
        let mut bound = BoundBlock::default();
        let mut statements = block.statements().filter_map(Passable::into_option).peekable();
        while let Some(statement) = statements.next() {
            let is_last = statements.peek().is_none();

            if is_last
                && position == Position::Value
                && let Some(expression) = tail_expression(&statement)
            {
                bound.tail = Some(Box::pin(self.bind(expression.clone())).await);
                break;
            }

            bound.statements.push(Box::pin(self.bind_statement(&statement)).await);
        }

        bound
    }

    /// Binds the body of `arm`, keeping its tail in value position.
    pub(crate) async fn bind_arm_body(
        &mut self,
        arm: &ArmSyntax,
        position: Position,
    ) -> BoundBlock {
        let expression_arm = match arm {
            ArmSyntax::Expression(expression_arm) => expression_arm,
            ArmSyntax::Block(block) => return self.bind_block_statements(block, position).await,
        };

        // The parser has already reported a missing expression.
        let expression = match expression_arm.expression() {
            Some(expression) => Box::pin(self.bind_in_position(expression, position)).await,
            None => self.push_syntax_error_expression(expression_arm.span()),
        };
        match position {
            Position::Value => BoundBlock::of_tail(expression),
            Position::Discard => BoundBlock {
                statements: vec![self.expression_statement(expression).await],
                tail: None,
            },
        }
    }

    /// Inserts `block` as a statement block expression at `span`.
    pub(crate) fn bind_bound_block(
        &mut self,
        block: BoundBlock,
        span: RelativeSpan,
    ) -> TypedExprID {
        let BoundBlock { statements, tail } = block;
        let ty =
            tail.map_or_else(|| Ty::new_unit(self.engine()), |tail| self.type_of_expression(tail));
        self.insert_expression(StatementBlock::new(statements, tail), span, ty)
    }

    /// Binds `block` as the body of the function being built; returns whether
    /// its tail is returned.
    pub(crate) async fn bind_function_body(&mut self, block: &Block, position: Position) -> bool {
        let BoundBlock { mut statements, tail } = self.bind_block_statements(block, position).await;

        // A tail that leaves the function on its own has no value to return.
        let returns_tail = match tail {
            Some(tail) if self.expression_diverges(tail).await => {
                statements.push(self.expression_statement(tail).await);
                false
            }
            Some(tail) => {
                let span = self.span_of_expression(tail);
                let ret = self.insert_value_return(tail, span).await;
                statements.push(self.expression_statement(ret).await);
                true
            }
            None => false,
        };

        self.set_body(statements);
        returns_tail
    }

    /// Discards the value of `expr`, which is dropped, so its type must have a
    /// Drop dictionary; it is solved later, since the type may be inferred.
    pub(crate) async fn expression_statement(&mut self, expr: TypedExprID) -> Statement {
        let ty = self.type_of_expression(expr);

        // Already reported; requesting Drop would only add noise.
        if self.expression_contains_errored(expr) || self.latest_type(&ty).await.contains_error() {
            let drop_instance = Ty::new_error(TyKind::Instance, self.engine());
            return Statement::Expression(ExpressionStatement::new(expr, drop_instance));
        }

        let drop_trait = self.engine().get_core_item(CoreItem::DropTrait).await;
        let trait_ref = TraitRef::new(drop_trait, Args::new([ty], self.engine()));
        let drop_instance =
            self.infer_trait_instance(&trait_ref, self.span_of_expression(expr)).await;

        Statement::Expression(ExpressionStatement::new(expr, drop_instance))
    }
}
