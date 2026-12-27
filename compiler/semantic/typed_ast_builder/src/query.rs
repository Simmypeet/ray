use linkme::distributed_slice;
use qbice::{
    Decode, Encode, Query, StableHash, executor, program::Registration, storage::intern::Interned,
};
use rayc_diagnostic::{ByteIndex, Rendered, Report};
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine, unordered::query_all};
use rayc_source_file::SourceElement;
use rayc_symbol::{GlobalSymbolID, symbol_kind::get_all_def_with_body_ids};
use rayc_syntax::def::ParameterEntry;
use rayc_target::TargetID;
use rayc_type::{signature::get_return_type, ty::Mutability};
use rayc_typed_ast::{
    TypedAst,
    name_binding::{NameBinding, PatternBinding, Source},
};

use crate::{
    diagnostic::Diagnostic,
    tast_builder::{Position, TAstBuilder},
};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash, Query,
)]
#[value((Interned<TypedAst>, Interned<[Diagnostic]>))]
pub struct BuildTAst {
    pub def_id: GlobalSymbolID,
}

#[executor(config = Config)]
pub async fn build_tast_executor(
    &BuildTAst { def_id }: &BuildTAst,
    engine: &TrackedEngine,
) -> (Interned<TypedAst>, Interned<[Diagnostic]>) {
    let mut tast_builder = TAstBuilder::new(engine.clone(), def_id).await;

    tast_builder.build_parameter_pattern().await;
    tast_builder.build_body().await;

    let (func, diags) = tast_builder.finish().await;

    (engine.intern(func), engine.intern_unsized(diags))
}

impl TAstBuilder {
    #[must_use]
    pub async fn build(engine: &TrackedEngine, def_id: GlobalSymbolID) -> Self {
        let mut builder = Self::new(engine.clone(), def_id).await;

        builder.build_parameter_pattern().await;
        builder.build_body().await;

        builder
    }

    async fn build_parameter_pattern(&mut self) {
        let parameter_name_binding_group = self.parameter_name_binding_group();
        let parameter_map = self.parameter_map_of_current_function().await;

        if let Some(parameter_syn) = self.parameter_list_syntax_of_current_function().await {
            for ((param_id, parameter), syn) in
                parameter_map.iter().zip(parameter_syn.value_parameters())
            {
                let source = Source::Parameter(param_id);
                match syn {
                    ParameterEntry::Parameter(syn) => {
                        let Some(pat) = syn.pattern() else {
                            continue;
                        };
                        self.insert_name_binding_to_group_from_irrefutable_pattern(
                            parameter_name_binding_group,
                            &pat,
                            parameter.ty(),
                            source,
                            syn.r#type().map_or_else(|| pat.span(), |x| x.span()),
                        )
                        .await;
                    }
                    ParameterEntry::SelfParameter(syn) => {
                        let Some(name) = syn.self_name() else { continue };
                        let name_binding = NameBinding::builder()
                            .ty(parameter.ty().clone())
                            .span(name.span())
                            .name(name.kind.0)
                            .pattern_binding(PatternBinding::new_canonical(source))
                            .mutability(Mutability::Immutable)
                            .declared_in(self.current_typed_function_id())
                            .build();

                        self.insert_name_binding_to_group(
                            parameter_name_binding_group,
                            name_binding,
                        );
                    }
                    ParameterEntry::Ellipsis(_) => {}
                }
            }
        }
    }

    async fn build_body(&mut self) {
        let Some(body_syn) = self.def_body_syntax_of_current_function().await else {
            return;
        };
        let return_type = self.engine().get_return_type(self.current_def_id()).await;
        self.bind_function_body(&body_syn, Position::of_body_returning(&return_type)).await;
    }
}

#[distributed_slice(RAY_PROGRAM)]
static BUILD_TAST_EXECUTOR: Registration<Config> =
    Registration::new::<BuildTAst, BuildTastExecutor>();

#[executor(config = Config)]
async fn typed_ast_executor(
    &rayc_typed_ast::Key { def_id }: &rayc_typed_ast::Key,
    engine: &TrackedEngine,
) -> Interned<TypedAst> {
    engine.query(&BuildTAst { def_id }).await.0
}

#[distributed_slice(RAY_PROGRAM)]
static TYPED_AST_EXECUTOR: Registration<Config> =
    Registration::new::<rayc_typed_ast::Key, TypedAstExecutor>();

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash, Query,
)]
#[value(Interned<[Rendered<ByteIndex>]>)]
pub struct SingleRenderedKey {
    pub def_id: GlobalSymbolID,
}

#[executor(config = Config)]
pub async fn single_rendered_executor(
    &SingleRenderedKey { def_id }: &SingleRenderedKey,
    engine: &TrackedEngine,
) -> Interned<[Rendered<ByteIndex>]> {
    let (_, diags) = engine.query(&BuildTAst { def_id }).await;
    let mut rendered = Vec::new();

    for diag in diags.iter() {
        rendered.push(diag.report(engine).await);
    }

    engine.intern_unsized(rendered)
}

#[distributed_slice(RAY_PROGRAM)]
static SINGLE_RENDERED_EXECUTOR: Registration<Config> =
    Registration::new::<SingleRenderedKey, SingleRenderedExecutor>();

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, StableHash, Query,
)]
#[value(Interned<[Interned<[Rendered<ByteIndex>]>]>)]
pub struct RenderedKey {
    pub target_id: TargetID,
}

#[executor(config = Config)]
pub async fn rendered_executor(
    &RenderedKey { target_id }: &RenderedKey,
    engine: &TrackedEngine,
) -> Interned<[Interned<[Rendered<ByteIndex>]>]> {
    let def_ids = engine.get_all_def_with_body_ids(target_id).await;

    // the diagnostics of each definition are independent from the others
    let rendered = engine
        .query_all(
            def_ids
                .iter()
                .map(|&def_id| SingleRenderedKey { def_id: target_id.make_global(def_id) }),
        )
        .await;

    engine.intern_unsized(rendered)
}

#[distributed_slice(RAY_PROGRAM)]
static RENDERED_EXECUTOR: Registration<Config> =
    Registration::new::<RenderedKey, RenderedExecutor>();
