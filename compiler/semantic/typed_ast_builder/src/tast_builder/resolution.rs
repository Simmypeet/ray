use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_resolution::{
    GenInferWithSpan, Obligation,
    environment::Environment,
    lifetime::LifetimeElision,
    path::{Def, Effect, ImplMember, PathResolution, PathResolutionError},
    resolver::Resolver,
};
use rayc_symbol::GlobalSymbolID;
use rayc_syntax::{
    path::{NameWithArguments, Path},
    r#type::Type as TypeSyntax,
};
use rayc_type::{
    poly_var::get_enclosing_poly_var_maps, refined::LifetimeErasable, trait_ref::TraitRef, ty::Ty,
};
use rayc_typed_ast::typed_variable::ExplicitTypeAnnotation;

use crate::{
    diagnostic::Diagnostic,
    tast_builder::{TAstBuilder, constraint_solver::ResolutionInference},
};

impl TAstBuilder {
    pub(crate) async fn infer_trait_instance(
        &mut self,
        trait_ref: &TraitRef,
        span: RelativeSpan,
    ) -> Interned<Ty> {
        let mut inference = ResolutionInference::new(&mut self.constraint_solver);
        let instance = inference.gen_instance_infer(trait_ref, span);
        let constraints = inference.into_constraints();
        self.push_constraints(constraints).await;
        self.engine().intern(Ty::Inference(instance))
    }

    pub(crate) async fn resolve_local_type_annotation(
        &mut self,
        syntax: &TypeSyntax,
    ) -> (Interned<Ty>, ExplicitTypeAnnotation) {
        let poly_vars = self.engine().get_enclosing_poly_var_maps(self.current_def_id()).await;
        let mut diagnostics = Vec::<Diagnostic>::new();
        let mut obligations = Vec::<rayc_resolution::Obligation>::new();

        let env = Environment::builder()
            .engine(&self.engine)
            .poly_var_stack(&poly_vars)
            .site(self.current_def_id())
            .build();

        let mut inference = ResolutionInference::new(&mut self.constraint_solver);

        let mut resolver = Resolver::builder()
            .handler(&mut diagnostics)
            .obligation_handler(&mut obligations)
            .lifetime_elision(LifetimeElision::Inference)
            .infer_gen(&mut inference)
            .build();

        let ty = resolver.resolve_type(&env, syntax).await;

        let (erased_ty, erased_obligations) =
            self.erase_lifetime_in_result(&ty, &obligations).await;

        self.push_resolution_obligations(erased_obligations).await;
        self.extend_diagnostics(diagnostics);

        (erased_ty, ExplicitTypeAnnotation::new(ty, obligations))
    }

    async fn erase_lifetime_in_result(
        &self,
        ty: &Interned<Ty>,
        obligations: &[Obligation],
    ) -> (Interned<Ty>, Vec<Obligation>) {
        let mut erased_obligs = Vec::with_capacity(obligations.len());

        for obligation in obligations {
            let obligation = obligation.erase_lifetime(self.engine()).await;
            erased_obligs.push(obligation.into_inner());
        }

        let erased_ty = ty.erase_lifetime(self.engine()).await;
        (erased_ty.into_inner(), erased_obligs)
    }

    pub(crate) async fn resolve_effect_path(
        &mut self,
        path: &Path,
    ) -> Result<Effect, PathResolutionError> {
        let poly_vars = self.engine.get_enclosing_poly_var_maps(self.current_def_id).await;
        let mut diagnostics = Vec::<rayc_resolution::Diagnostic>::new();
        let mut obligations = Vec::<rayc_resolution::Obligation>::new();
        let mut inference = ResolutionInference::new(&mut self.constraint_solver);

        let resolution = {
            let env = Environment::builder()
                .engine(&self.engine)
                .poly_var_stack(&poly_vars)
                .site(self.current_def_id)
                .build();
            let mut resolver = Resolver::builder()
                .handler(&mut diagnostics)
                .obligation_handler(&mut obligations)
                .infer_gen(&mut inference)
                .lifetime_elision(LifetimeElision::Erased)
                .build();
            resolver.resolve_effect_path(&env, path).await
        };

        let constraints = inference.into_constraints();
        self.push_constraints(constraints).await;
        self.push_resolution_obligations(obligations).await;
        self.diagnostics.extend(diagnostics.into_iter().map(crate::diagnostic::Diagnostic::from));
        resolution
    }

    pub(crate) async fn resolve_path(
        &mut self,
        path: &Path,
    ) -> Result<PathResolution, PathResolutionError> {
        let poly_vars = self.engine.get_enclosing_poly_var_maps(self.current_def_id).await;
        let mut diagnostics = Vec::<rayc_resolution::Diagnostic>::new();
        let mut obligations = Vec::new();
        let mut inference = ResolutionInference::new(&mut self.constraint_solver);

        let resolution = {
            let env = Environment::builder()
                .engine(&self.engine)
                .poly_var_stack(&poly_vars)
                .site(self.current_def_id)
                .build();
            let mut resolver = Resolver::builder()
                .handler(&mut diagnostics)
                .obligation_handler(&mut obligations)
                .infer_gen(&mut inference)
                .lifetime_elision(LifetimeElision::Erased)
                .build();
            resolver.resolve_path(&env, path).await
        };

        // Submit even on resolution failure: earlier path segments may have
        // generated obligations.
        let constrs = inference.into_constraints();
        self.push_constraints(constrs).await;
        self.push_resolution_obligations(obligations).await;
        self.diagnostics.extend(diagnostics.into_iter().map(Diagnostic::from));
        resolution
    }

    /// Instantiates the inherent member `symbol_id` called through a value of
    /// type `self_ty`.
    pub(crate) async fn instantiate_impl_member(
        &mut self,
        self_ty: Interned<Ty>,
        symbol_id: GlobalSymbolID,
        name: &NameWithArguments,
    ) -> ImplMember {
        let poly_vars = self.engine.get_enclosing_poly_var_maps(self.current_def_id).await;
        let mut diagnostics = Vec::<rayc_resolution::Diagnostic>::new();
        let mut obligations = Vec::new();
        let mut inference = ResolutionInference::new(&mut self.constraint_solver);

        let member = {
            let env = Environment::builder()
                .engine(&self.engine)
                .poly_var_stack(&poly_vars)
                .site(self.current_def_id)
                .build();
            let mut resolver = Resolver::builder()
                .handler(&mut diagnostics)
                .obligation_handler(&mut obligations)
                .infer_gen(&mut inference)
                .lifetime_elision(LifetimeElision::Erased)
                .build();
            resolver.resolve_impl_member(&env, self_ty, symbol_id, name).await
        };

        let constraints = inference.into_constraints();
        self.push_constraints(constraints).await;
        self.push_resolution_obligations(obligations).await;
        self.diagnostics.extend(diagnostics.into_iter().map(Diagnostic::from));
        member
    }

    /// Instantiates the extension method `symbol_id` called at `name`.
    pub(crate) async fn instantiate_extension_method(
        &mut self,
        symbol_id: GlobalSymbolID,
        name: &NameWithArguments,
    ) -> Def {
        let poly_vars = self.engine.get_enclosing_poly_var_maps(self.current_def_id).await;
        let mut diagnostics = Vec::<rayc_resolution::Diagnostic>::new();
        let mut obligations = Vec::new();
        let mut inference = ResolutionInference::new(&mut self.constraint_solver);

        let def = {
            let env = Environment::builder()
                .engine(&self.engine)
                .poly_var_stack(&poly_vars)
                .site(self.current_def_id)
                .build();
            let mut resolver = Resolver::builder()
                .handler(&mut diagnostics)
                .obligation_handler(&mut obligations)
                .infer_gen(&mut inference)
                .lifetime_elision(LifetimeElision::Erased)
                .build();
            resolver.instantiate_def(&env, symbol_id, name).await
        };

        let constraints = inference.into_constraints();
        self.push_constraints(constraints).await;
        self.push_resolution_obligations(obligations).await;
        self.diagnostics.extend(diagnostics.into_iter().map(Diagnostic::from));
        def
    }
}
