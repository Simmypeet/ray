use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_resolution::{path::find_inherent_member, resolver::find_path_symbol};
use rayc_semantic_element::{
    implementation::{ImplHead, extends, get_inherent_impls, is_inherent_method},
    parameter::get_parameter_map,
    struct_body::get_struct_body,
};
use rayc_source_file::SourceElement;
use rayc_symbol::{GlobalSymbolID, member::get_member_by_name, symbol_kind::SymbolKind};
use rayc_syntax::{
    Identifier,
    expression::{Call as CallSyn, MethodCall as MethodCallSyn},
    path::{NameWithArguments, Path},
};
use rayc_type::{accessibility::is_symbol_accessible_from, ty::Ty};
use rayc_typed_ast::typed_expr::TypedExprID;

use crate::{
    bind::Bind,
    diagnostic::{
        AmbiguousMethodCall, Diagnostic, InaccessibleMethod, MethodNameUse, NoSuchMethod,
        TypeMustBeKnownAtThisPoint,
    },
    expression::call::{Invocation, ResolvedCallTarget},
    tast_builder::TAstBuilder,
};

/// A method a call may dispatch to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Candidate {
    /// A method of an inherent implementation of the receiver's type.
    Inherent(GlobalSymbolID),

    /// A `def` with a receiver, found by its name in scope.
    Extension(GlobalSymbolID),
}

impl Candidate {
    const fn symbol_id(self) -> GlobalSymbolID {
        match self {
            Self::Inherent(symbol_id) | Self::Extension(symbol_id) => symbol_id,
        }
    }
}

/// The method name of a call, with the arguments written after it.
struct MethodName {
    name: NameWithArguments,

    /// The `.` and the name, where the member access is recorded.
    member_span: RelativeSpan,
}

impl MethodName {
    const fn new(name: NameWithArguments, member_span: RelativeSpan) -> Self {
        Self { name, member_span }
    }

    /// Returns the name of the method call `syntax`, unless it is malformed.
    fn of_postfix(syntax: &MethodCallSyn) -> Option<Self> {
        let segment = syntax.segment()?;
        let member_span = syntax.dot()?.span().join(&segment.span());
        Some(Self::new(segment.name_with_arguments()?, member_span))
    }

    const fn identifier(&self) -> &Identifier { self.name.identifier() }
}

impl TAstBuilder {
    /// Binds the method call `syntax` on `receiver` as `invocation`.
    pub(super) async fn build_postfix_method_call(
        &mut self,
        receiver: TypedExprID,
        syntax: &MethodCallSyn,
        invocation: Invocation,
    ) -> TypedExprID {
        let span = self.span_of_expression(receiver).join(&syntax.span());
        let (Some(name), Some(call)) = (MethodName::of_postfix(syntax), syntax.call()) else {
            return self.push_error_expression_with_expression_children(span, vec![receiver]);
        };

        self.build_method_call(receiver, &name, &call, invocation, span).await
    }

    /// Binds `receiver.name(call)` as `invocation`, where `span` is the whole
    /// call.
    async fn build_method_call(
        &mut self,
        receiver: TypedExprID,
        name: &MethodName,
        call: &CallSyn,
        invocation: Invocation,
        span: RelativeSpan,
    ) -> TypedExprID {
        let base = self.member_receiver_at(receiver, name.member_span).await;
        let ty = self.force_latest_head(&self.type_of_expression(base)).await;

        // like a field, a method is looked up through the receiver's type
        if matches!(&*ty, Ty::Inference(_)) {
            self.push_diagnostic(Diagnostic::TypeMustBeKnownAtThisPoint(
                TypeMustBeKnownAtThisPoint::builder().span(self.span_of_expression(base)).build(),
            ));
            return self.push_method_call_error(base, call, span).await;
        }

        let (candidates, inaccessible) =
            self.method_candidates(&ty, &name.identifier().kind.0).await;

        match (candidates.as_slice(), inaccessible) {
            ([], Some(method_id)) => {
                self.push_diagnostic(Diagnostic::InaccessibleMethod(
                    InaccessibleMethod::builder()
                        .method_id(method_id)
                        .span(name.identifier().span)
                        .build(),
                ));
                self.push_method_call_error(base, call, span).await
            }
            ([], None) => {
                self.report_no_such_method(&ty, name).await;
                self.push_method_call_error(base, call, span).await
            }
            ([candidate], _) => {
                self.build_candidate_call(*candidate, base, ty, name, call, invocation, span).await
            }
            _ => {
                self.push_diagnostic(Diagnostic::AmbiguousMethodCall(
                    AmbiguousMethodCall::builder()
                        .name(name.identifier().kind.0.clone())
                        .span(name.identifier().span)
                        .candidates(candidates.iter().map(|c| c.symbol_id()).collect())
                        .build(),
                ));
                self.push_method_call_error(base, call, span).await
            }
        }
    }

    /// Binds `path(call)`, a path rooted at a local whose last segment names
    /// a method: `p.a.f(x)` calls `f` on the field `p.a`.
    pub(super) async fn build_local_path_method_call(
        &mut self,
        path: &Path,
        call: &CallSyn,
        invocation: Invocation,
        span: RelativeSpan,
    ) -> Option<TypedExprID> {
        let continuations = path.rest().collect::<Vec<_>>();
        let (last, fields) = continuations.split_last()?;
        let name = last.segment()?.name_with_arguments()?;

        let root = path.root_name()?;
        let mut receiver = self.bind(root).await;
        for continuation in fields {
            receiver = match self.build_path_field_access(receiver, continuation).await {
                Ok(bound) => bound,
                Err(operand) => {
                    return Some(self.push_method_call_error(operand, call, span).await);
                }
            };
        }

        let name = MethodName::new(name, last.span());
        Some(self.build_method_call(receiver, &name, call, invocation, span).await)
    }

    async fn push_method_call_error(
        &mut self,
        receiver: TypedExprID,
        call: &CallSyn,
        span: RelativeSpan,
    ) -> TypedExprID {
        let mut children = vec![receiver];
        children.extend(self.bind_call_arguments(call).await);
        self.push_error_expression_with_expression_children(span, children)
    }

    /// Gathers the methods named `name` that apply to a receiver of type `ty`,
    /// with an inherent method that would apply if it were accessible.
    async fn method_candidates(
        &self,
        ty: &Interned<Ty>,
        name: &str,
    ) -> (Vec<Candidate>, Option<GlobalSymbolID>) {
        let engine = self.engine();
        let site = self.current_def_id();
        let mut candidates = Vec::new();
        let mut inaccessible = None;

        if let Some(impl_head) = ImplHead::from_ty(ty) {
            for impl_id in engine.get_inherent_impls(impl_head).await.iter().copied() {
                let Some(member_id) = engine.get_member_by_name(impl_id, name).await else {
                    continue;
                };
                if !is_inherent_method(engine, member_id).await {
                    continue;
                }

                if engine.is_symbol_accessible_from(member_id, site).await {
                    candidates.push(Candidate::Inherent(member_id));
                } else {
                    inaccessible = Some(member_id);
                }
            }
        }

        // an extension method is only found when its name is in scope
        if let Some(symbol_id) = find_path_symbol(engine, site, None, name).await
            && extends(engine, symbol_id, ty).await
        {
            candidates.push(Candidate::Extension(symbol_id));
        }

        (candidates, inaccessible)
    }

    /// Reports that no method of `ty` is named `name`.
    async fn report_no_such_method(&mut self, ty: &Interned<Ty>, name: &MethodName) {
        let named = self.method_name_use(ty, name.identifier()).await;
        self.push_diagnostic(Diagnostic::NoSuchMethod(
            NoSuchMethod::builder()
                .ty(ty.clone())
                .name(name.identifier().kind.0.clone())
                .span(name.identifier().span)
                .named(named)
                .build(),
        ));
    }

    /// Finds what `name` names on `ty` other than a method, for the report.
    async fn method_name_use(&self, ty: &Interned<Ty>, name: &Identifier) -> MethodNameUse {
        let engine = self.engine();
        if let Some(impl_head) = ImplHead::from_ty(ty)
            && find_inherent_member(engine, impl_head, &name.kind.0).await.is_some()
        {
            return MethodNameUse::AssociatedFunction;
        }

        if let Some(st) = ty.as_struct_view()
            && engine.get_struct_body(st.symbol_id()).await.get_by_name(&name.kind).is_some()
        {
            return MethodNameUse::Field;
        }

        MethodNameUse::Nothing
    }

    /// Builds the call of `candidate` with `base`, the dereferenced receiver
    /// of type `ty`, borrowed as the method's receiver asks.
    #[allow(clippy::too_many_arguments)]
    async fn build_candidate_call(
        &mut self,
        candidate: Candidate,
        base: TypedExprID,
        ty: Interned<Ty>,
        name: &MethodName,
        call: &CallSyn,
        invocation: Invocation,
        span: RelativeSpan,
    ) -> TypedExprID {
        let (symbol_kind, call_subst) = match candidate {
            Candidate::Inherent(symbol_id) => {
                let member = self.instantiate_impl_member(ty, symbol_id, &name.name).await;
                (SymbolKind::ImplDef, member.substitution(self.engine()).await)
            }
            Candidate::Extension(symbol_id) => {
                let def = self.instantiate_extension_method(symbol_id, &name.name).await;
                (SymbolKind::Def, def.substitution(self.engine()).await)
            }
        };

        self.record_method_name(name.identifier().span, candidate.symbol_id());
        let receiver = self.adjust_receiver(candidate.symbol_id(), base, name.member_span).await;
        let mut arguments = vec![receiver];
        arguments.extend(self.bind_call_arguments(call).await);

        let target = ResolvedCallTarget::Direct {
            function_id: candidate.symbol_id(),
            symbol_kind,
            method: true,
        };
        match invocation {
            Invocation::Call => {
                self.build_resolved_direct_call(target, arguments, call_subst, span, None).await
            }
            Invocation::Coroutine { span: coro_span } => {
                self.build_resolved_coro(target, arguments, call_subst, span, coro_span).await
            }
        }
    }

    /// Borrows `base` when the receiver of `symbol_id` is a reference.
    async fn adjust_receiver(
        &mut self,
        symbol_id: GlobalSymbolID,
        base: TypedExprID,
        span: RelativeSpan,
    ) -> TypedExprID {
        let parameters = self.engine().get_parameter_map(symbol_id).await;
        let mutability = parameters
            .iter()
            .next()
            .and_then(|(_, receiver)| receiver.ty().as_reference_view())
            .map(|reference| reference.mutability());

        mutability.map_or(base, |mutability| self.build_auto_ref(base, mutability, span))
    }
}
