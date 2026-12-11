//! Effect rows, as written in signatures and type arguments.

use std::ops::Range;

use qbice::storage::intern::Interned;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_source_file::SourceElement;
use rayc_syntax::{
    effect_row::{EffectRow as EffectRowSyntax, EffectRowOperation, EffectRowTerm},
    path::Path,
};
use rayc_type::{
    refined::LifetimeErasable,
    ty::{
        Ty, TyKind,
        effect_row::{EffectLabel, EffectRow, Guard, LabelOrType},
    },
    where_clause::AgreementPredicate,
};

use crate::{environment::Environment, path::PathResolution, resolver::Resolver};

/// What a path in a row's term position names.
#[derive(Clone)]
pub(super) enum RowPath {
    Label(Interned<EffectLabel>),
    Row(Interned<Ty>),
}

/// A term of a row as written, with the labels it excludes.
#[derive(Clone)]
struct RowTerm {
    path: RowPath,
    exclusions: Guard,
}

impl RowTerm {
    const fn new(path: RowPath) -> Self { Self { path, exclusions: Guard::new() } }

    /// This term with its exclusions, as `EffectRow::new_effect_row` takes it.
    fn into_term(self) -> (LabelOrType, Guard) {
        let term = match self.path {
            RowPath::Label(label) => LabelOrType::Label((*label).clone()),
            RowPath::Row(ty) => LabelOrType::Type(ty),
        };
        (term, self.exclusions)
    }
}

/// The runs of terms that a written `+` joins.
struct Join {
    span: RelativeSpan,
    left: Range<usize>,
    right: Range<usize>,
}

impl RowPath {
    pub(super) async fn into_row(self, engine: &TrackedEngine) -> Interned<Ty> {
        match self {
            Self::Row(ty) => ty,
            Self::Label(label) => {
                EffectRow::new_effect_row(
                    [(LabelOrType::Label((*label).clone()), Guard::new())],
                    engine,
                )
                .await
            }
        }
    }
}

impl Environment<'_> {
    async fn term_row(
        &self,
        terms: &[RowTerm],
        rows: &mut [Option<Interned<Ty>>],
        index: usize,
    ) -> Interned<Ty> {
        if let Some(row) = &rows[index] {
            return row.clone();
        }

        let term = terms[index].clone().into_term();
        let row = EffectRow::new_effect_row([term], self.engine()).await;
        rows[index] = Some(row.clone());
        row
    }
}

impl Resolver<'_> {
    #[must_use]
    pub async fn resolve_effect_row(
        &mut self,
        env: &Environment<'_>,
        syntax: &EffectRowSyntax,
    ) -> Interned<Ty> {
        // an incomplete row already has a parser diagnostic
        if syntax.term().is_none() {
            return env.new_error_type(TyKind::EffectRow);
        }

        let mut terms = Vec::new();
        let mut joins = Vec::new();
        self.collect_row_terms(env, syntax, &mut terms, &mut joins).await;

        self.require_agreements(env, &terms, joins).await;
        let terms = terms.into_iter().map(RowTerm::into_term);
        EffectRow::new_effect_row(terms, env.engine()).await
    }

    async fn collect_row_terms(
        &mut self,
        env: &Environment<'_>,
        syntax: &EffectRowSyntax,
        terms: &mut Vec<RowTerm>,
        joins: &mut Vec<Join>,
    ) {
        let start = terms.len();
        self.collect_row_term(env, syntax.term(), terms, joins).await;

        for operation in syntax.operations() {
            match operation {
                EffectRowOperation::Union(union) => {
                    let middle = terms.len();
                    self.collect_row_term(env, union.term(), terms, joins).await;
                    joins.push(Join {
                        span: union.plus().map_or_else(|| union.span(), |plus| plus.span()),
                        left: start..middle,
                        right: middle..terms.len(),
                    });
                }
                EffectRowOperation::Exclusion(exclusion) => {
                    let Some(path) = exclusion.label() else { continue };
                    let Some(label) = self.resolve_effect_label(env, &path).await else { continue };
                    let label = (*label).erase_lifetime(env.engine()).await;
                    for term in &mut terms[start..] {
                        term.exclusions.insert(label.clone());
                    }
                }
            }
        }
    }

    async fn collect_row_term(
        &mut self,
        env: &Environment<'_>,
        term: Option<EffectRowTerm>,
        terms: &mut Vec<RowTerm>,
        joins: &mut Vec<Join>,
    ) {
        match term {
            Some(EffectRowTerm::Path(path)) => {
                let resolved = self.resolve_row_path(env, &path, TyKind::EffectRow).await;
                terms.push(RowTerm::new(resolved));
            }
            Some(EffectRowTerm::Parenthesized(parenthesized)) => {
                if let Some(row) = parenthesized.effect_row() {
                    Box::pin(self.collect_row_terms(env, &row, terms, joins)).await;
                } else {
                    let error = RowPath::Row(env.new_error_type(TyKind::EffectRow));
                    terms.push(RowTerm::new(error));
                }
            }
            Some(EffectRowTerm::Empty(_)) => {}
            // an incomplete term already has a parser diagnostic
            None => terms.push(RowTerm::new(RowPath::Row(env.new_error_type(TyKind::EffectRow)))),
        }
    }

    async fn require_agreements(
        &mut self,
        env: &Environment<'_>,
        terms: &[RowTerm],
        joins: Vec<Join>,
    ) {
        let mut rows = vec![None; terms.len()];

        for join in joins {
            for left in join.left.clone() {
                for right in join.right.clone() {
                    let left = env.term_row(terms, &mut rows, left).await;
                    let right = env.term_row(terms, &mut rows, right).await;

                    // a bad name inside a row is already reported
                    if left.contains_error() || right.contains_error() {
                        continue;
                    }

                    let joined = AgreementPredicate::new(left, right);
                    for pair in joined.entry_pairs(env.engine()).await {
                        self.require_agreement(pair, join.span);
                    }
                }
            }
        }
    }

    async fn resolve_effect_label(
        &mut self,
        env: &Environment<'_>,
        path: &Path,
    ) -> Option<Interned<EffectLabel>> {
        let resolution = self.resolve_effect_path(env, path).await.ok()?;
        Some(env.new_effect_label(resolution.symbol_id(), resolution.args().clone()))
    }

    pub(super) async fn resolve_row_path(
        &mut self,
        env: &Environment<'_>,
        path: &Path,
        kind: TyKind,
    ) -> RowPath {
        let ty = if let Some(ty) = env.poly_var_path_type(path) {
            ty
        } else {
            match Box::pin(self.resolve_path(env, path)).await {
                Ok(PathResolution::Effect(effect)) => {
                    return RowPath::Label(
                        env.new_effect_label(effect.symbol_id(), effect.args().clone()),
                    );
                }
                Ok(resolution) => self.type_of_path_resolution(env, path, &resolution, kind).await,
                Err(_) => env.new_error_type(kind),
            }
        };
        RowPath::Row(self.check_type_kind(env, ty, path.span(), kind).await)
    }
}
