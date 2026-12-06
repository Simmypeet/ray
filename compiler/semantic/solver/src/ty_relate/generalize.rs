//! Generalization of the type an inference variable is bound to in a
//! non-invariant relation.

use qbice::storage::intern::Interned;
use rayc_type::{
    ty::{
        Ty, TyKind,
        args::Args,
        effect_row::{EffectLabel, EffectRow2, LabelOrType},
        inference::Inference,
    },
    variance::Variance,
};

use super::Error;
use crate::solver::Solver;

impl Solver {
    /// Returns the generalization of `ty` for binding `var` under `ambient`
    /// variance (following rustc), failing the occurs check.
    pub(super) async fn generalize(
        &mut self,
        var: Inference,
        ty: &Interned<Ty>,
        ambient: Variance,
    ) -> Result<Interned<Ty>, Error> {
        Box::pin(async move {
            match &**ty {
                Ty::Inference(inference) => {
                    if *inference == var {
                        return Err(Error::OccursCheckFailed);
                    }

                    Ok(match ambient {
                        Variance::Invariant => ty.clone(),
                        Variance::Covariant | Variance::Contravariant | Variance::Bivariant => {
                            let fresh = self.new_inference_with_constraint(
                                inference.kind(),
                                inference.constraint(),
                            );
                            self.engine().intern(Ty::Inference(fresh))
                        }
                    })
                }

                Ty::Lifetime(_) => Ok(self.new_lifetime_inference()),

                Ty::PolyVar(_) => Ok(if ty.is_lifetime(self.engine()).await {
                    self.new_lifetime_inference()
                } else {
                    ty.clone()
                }),

                Ty::SelfInstance(_) => Ok(ty.clone()),

                Ty::Application(application) => {
                    // The arguments borrow the engine while `self` is borrowed
                    // mutably to generalize them.
                    let engine = self.engine().clone();
                    let mut arguments = Vec::new();
                    for (argument, variance) in
                        application.arguments_with_ambient_variance(ambient, &engine).await
                    {
                        arguments.push(self.generalize(var, argument, variance).await?);
                    }

                    let arguments = self.engine().intern_unsized(arguments);
                    Ok(application.with_arguments(arguments, &engine).await)
                }

                Ty::EffectRow(row) => {
                    let mut labels = Vec::with_capacity(row.labels().len());
                    for label in row.labels() {
                        labels.push(self.generalize_effect_label(var, label, ambient).await?);
                    }
                    let tail = match row.tail() {
                        Some(tail) => Some(self.generalize(var, tail, ambient).await?),
                        None => None,
                    };

                    Ok(Ty::new_effect_row(labels, tail, self.engine()))
                }

                Ty::EffectRow2(row) => {
                    let mut terms = Vec::new();
                    for (generator, guard) in row.entries() {
                        let term = match generator.clone().into_label_or_type() {
                            LabelOrType::Label(label) => LabelOrType::Label(
                                (*self
                                    .generalize_effect_label(
                                        var,
                                        &self.engine().intern(label),
                                        ambient,
                                    )
                                    .await?)
                                    .clone(),
                            ),
                            LabelOrType::Type(ty) => {
                                LabelOrType::Type(self.generalize(var, &ty, ambient).await?)
                            }
                        };
                        // guards are lifetime-erased already
                        terms.push((term, guard.iter().cloned().collect()));
                    }

                    Ok(EffectRow2::new_effect_row(terms, self.engine()).await)
                }
            }
        })
        .await
    }

    /// Creates a fresh lifetime inference variable.
    fn new_lifetime_inference(&mut self) -> Interned<Ty> {
        let fresh = self.new_inference(TyKind::Lifetime);
        self.engine().intern(Ty::Inference(fresh))
    }

    /// Generalizes the arguments of an effect label; see
    /// [`Self::generalize`].
    async fn generalize_effect_label(
        &mut self,
        var: Inference,
        label: &Interned<EffectLabel>,
        ambient: Variance,
    ) -> Result<Interned<EffectLabel>, Error> {
        // The arguments borrow the engine while `self` is borrowed mutably to
        // generalize them.
        let engine = self.engine().clone();
        let mut arguments = Vec::with_capacity(label.arguments().len());
        for (argument, variance) in label.arguments_with_ambient_variance(ambient, &engine).await {
            arguments.push(self.generalize(var, argument, variance).await?);
        }

        let arguments = Args::new(arguments, self.engine());
        Ok(self.engine().intern(EffectLabel::new(label.effect_symbol_id(), arguments)))
    }
}
