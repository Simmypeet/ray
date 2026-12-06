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
        effect_row::{EffectLabel, EffectRow2, ErasedLabel, LabelOrType},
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
    span: RelativeSpan,
    path: RowPath,
    exclusions: Vec<ErasedLabel>,
}

impl RowTerm {
    const fn new(span: RelativeSpan, path: RowPath) -> Self {
        Self { span, path, exclusions: Vec::new() }
    }

    /// This term with its exclusions, as `EffectRow2::new_effect_row` takes it.
    fn into_term(self) -> (LabelOrType, Vec<ErasedLabel>) {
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
    /// The row of `kind` this path stands for on its own.
    pub(super) async fn into_row(self, kind: TyKind, engine: &TrackedEngine) -> Interned<Ty> {
        match (self, kind) {
            (Self::Row(ty), _) => ty,
            (Self::Label(label), TyKind::EffectRow2) => {
                EffectRow2::new_effect_row(
                    [(LabelOrType::Label((*label).clone()), Vec::new())],
                    engine,
                )
                .await
            }
            (Self::Label(label), TyKind::EffectRow) => Ty::new_effect_row([label], None, engine),
            (Self::Label(_), TyKind::Star | TyKind::Instance | TyKind::Lifetime) => {
                unreachable!("{kind:?} is not an effect row kind")
            }
        }
    }
}

impl Environment<'_> {
    /// The row of `terms[index]` alone, built once.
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
        let row = EffectRow2::new_effect_row([term], self.engine()).await;
        rows[index] = Some(row.clone());
        row
    }
}

impl Resolver<'_> {
    /// Resolves effect-row syntax relative to this resolver's site.
    #[must_use]
    pub async fn resolve_effect_row(
        &mut self,
        env: &Environment<'_>,
        syntax: &EffectRowSyntax,
    ) -> Interned<Ty> {
        let kind = TyKind::of_effect_rows(env.engine()).await;

        // an incomplete row already has a parser diagnostic
        if syntax.term().is_none() {
            return env.new_error_type(kind);
        }

        let mut terms = Vec::new();
        let mut joins = Vec::new();
        self.collect_row_terms(env, syntax, kind, &mut terms, &mut joins).await;

        match kind {
            TyKind::EffectRow2 => {
                self.require_agreements(env, &terms, joins).await;
                let terms = terms.into_iter().map(RowTerm::into_term);
                EffectRow2::new_effect_row(terms, env.engine()).await
            }
            TyKind::EffectRow => self.new_legacy_effect_row(env, terms),
            TyKind::Star | TyKind::Instance | TyKind::Lifetime => {
                unreachable!("{kind:?} is not an effect row kind")
            }
        }
    }

    /// Appends the terms of `syntax`, read left to right at one precedence:
    /// `+` appends, and `- L` guards every term before it with `L`.
    async fn collect_row_terms(
        &mut self,
        env: &Environment<'_>,
        syntax: &EffectRowSyntax,
        kind: TyKind,
        terms: &mut Vec<RowTerm>,
        joins: &mut Vec<Join>,
    ) {
        let start = terms.len();
        self.collect_row_term(env, syntax.term(), syntax.span(), kind, terms, joins).await;

        for operation in syntax.operations() {
            match operation {
                EffectRowOperation::Union(union) => {
                    let middle = terms.len();
                    self.collect_row_term(env, union.term(), union.span(), kind, terms, joins)
                        .await;
                    joins.push(Join {
                        span: union.plus().map_or_else(|| union.span(), |plus| plus.span()),
                        left: start..middle,
                        right: middle..terms.len(),
                    });
                }
                EffectRowOperation::Exclusion(exclusion) if kind == TyKind::EffectRow => {
                    self.report_requires_new_effect_system(exclusion.span());
                }
                EffectRowOperation::Exclusion(exclusion) => {
                    let Some(path) = exclusion.label() else { continue };
                    let Some(label) = self.resolve_effect_label(env, &path).await else { continue };
                    let label = (*label).erase_lifetime(env.engine()).await;
                    for term in &mut terms[start..] {
                        term.exclusions.push(label.clone());
                    }
                }
            }
        }
    }

    async fn collect_row_term(
        &mut self,
        env: &Environment<'_>,
        term: Option<EffectRowTerm>,
        span: RelativeSpan,
        kind: TyKind,
        terms: &mut Vec<RowTerm>,
        joins: &mut Vec<Join>,
    ) {
        match term {
            Some(EffectRowTerm::Path(path)) => {
                let resolved = self.resolve_row_path(env, &path, kind).await;
                terms.push(RowTerm::new(path.span(), resolved));
            }
            Some(EffectRowTerm::Parenthesized(parenthesized)) => {
                if let Some(row) = parenthesized.effect_row() {
                    Box::pin(self.collect_row_terms(env, &row, kind, terms, joins)).await;
                } else {
                    let error = RowPath::Row(env.new_error_type(kind));
                    terms.push(RowTerm::new(parenthesized.span(), error));
                }
            }
            Some(EffectRowTerm::Empty(_)) => {}
            // an incomplete term already has a parser diagnostic
            None => terms.push(RowTerm::new(span, RowPath::Row(env.new_error_type(kind)))),
        }
    }

    /// Requires the agreement of each pair of entries a `+` joins that may
    /// disagree, once every term has its final guard.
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

    /// Builds a row of the old effect system, where only the last term may be
    /// opaque.
    fn new_legacy_effect_row(
        &mut self,
        env: &Environment<'_>,
        terms: Vec<RowTerm>,
    ) -> Interned<Ty> {
        let last = terms.len().checked_sub(1);
        let mut labels = Vec::new();
        let mut tail = None;

        for (index, term) in terms.into_iter().enumerate() {
            match term.path {
                RowPath::Label(label) => labels.push(label),
                RowPath::Row(ty) if Some(index) == last => tail = Some(ty),
                RowPath::Row(ty) => {
                    if !ty.is_error() {
                        self.report_opaque_effect_row_not_last(term.span);
                    }
                }
            }
        }

        Ty::new_effect_row(labels, tail, env.engine())
    }

    /// Resolves the label `path` names; a path that names no effect is
    /// reported.
    async fn resolve_effect_label(
        &mut self,
        env: &Environment<'_>,
        path: &Path,
    ) -> Option<Interned<EffectLabel>> {
        let resolution = self.resolve_effect_path(env, path).await.ok()?;
        Some(env.new_effect_label(resolution.symbol_id(), resolution.args().clone()))
    }

    /// Resolves a path in a row's term position, where an effect stands for
    /// its own label.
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
