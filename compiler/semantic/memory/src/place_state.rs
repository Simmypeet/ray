use std::collections::{BTreeMap, BTreeSet};

use qbice::storage::intern::Interned;
use rayc_ir::{address::Projection, cfg::Point};
use rayc_symbol::GlobalSymbolID;
use rayc_type::ty::Ty;

use crate::StackStateProblem;

/// CFG locations which may be the most recent move of a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveHistory {
    may_be_uninitialized_without_move: bool,
    points: BTreeSet<Point>,
}

impl MoveHistory {
    #[must_use]
    pub const fn uninitialized() -> Self {
        Self { may_be_uninitialized_without_move: true, points: BTreeSet::new() }
    }

    #[must_use]
    pub fn moved_at(point: Point) -> Self {
        Self { may_be_uninitialized_without_move: false, points: BTreeSet::from([point]) }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool { self.points.is_empty() }

    #[must_use]
    pub const fn may_be_uninitialized_without_move(&self) -> bool {
        self.may_be_uninitialized_without_move
    }

    pub fn points(&self) -> impl ExactSizeIterator<Item = Point> + '_ {
        self.points.iter().copied()
    }

    fn join_in_place(&mut self, other: &Self) -> bool {
        let previous_len = self.points.len();
        self.points.extend(other.points.iter().copied());

        let was_uninitialized_without_move = self.may_be_uninitialized_without_move;
        self.may_be_uninitialized_without_move |= other.may_be_uninitialized_without_move;

        previous_len != self.points.len()
            || was_uninitialized_without_move != self.may_be_uninitialized_without_move
    }
}

impl Default for MoveHistory {
    fn default() -> Self { Self::uninitialized() }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PossibleStates {
    Initialized,
    Uninitialized(MoveHistory),
}

impl PossibleStates {
    #[must_use]
    pub const fn uninitialized() -> Self { Self::Uninitialized(MoveHistory::uninitialized()) }

    #[must_use]
    pub fn moved_at(point: Point) -> Self { Self::Uninitialized(MoveHistory::moved_at(point)) }

    #[must_use]
    pub const fn is_initialized(&self) -> bool {
        match self {
            Self::Initialized => true,
            Self::Uninitialized(_) => false,
        }
    }

    #[must_use]
    pub const fn move_history(&self) -> Option<&MoveHistory> {
        match self {
            Self::Initialized => None,
            Self::Uninitialized(history) => Some(history),
        }
    }

    #[allow(clippy::match_same_arms)]
    fn join_in_place(&mut self, other: &Self) -> bool {
        match (&mut *self, other) {
            // already the same, so no change
            (Self::Initialized, Self::Initialized) => false,

            // prefer uninitialized over initialized, so no need to update the
            // current state
            (Self::Uninitialized(_), Self::Initialized) => false,

            // becomes uninitialized, so update the current state
            (current @ Self::Initialized, Self::Uninitialized(history)) => {
                *current = Self::Uninitialized(history.clone());
                true
            }

            // merge the histories of two uninitialized states
            (Self::Uninitialized(current), Self::Uninitialized(incoming)) => {
                current.join_in_place(incoming)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaceState {
    Uniform(PossibleStates),
    Partial(BTreeMap<Projection, Self>),

    /// An enum known to hold `variant`, with the state of its payload if the
    /// variant has one.
    Enum {
        variant: GlobalSymbolID,
        payload: Option<Box<Self>>,
    },
}

#[derive(Clone, Copy)]
enum PlaceUpdate {
    Move,
    Restore,
}

impl PlaceUpdate {
    fn can_traverse(self, state: &PlaceState) -> bool {
        match self {
            Self::Move => !matches!(state, PlaceState::Uniform(PossibleStates::Uninitialized(_))),
            Self::Restore => !state.is_initialized(),
        }
    }
}

impl PlaceState {
    #[must_use]
    pub const fn new_initialized() -> Self { Self::Uniform(PossibleStates::Initialized) }

    #[must_use]
    pub const fn new_uninitialized() -> Self { Self::Uniform(PossibleStates::uninitialized()) }

    #[must_use]
    pub fn new_moved_at(point: Point) -> Self { Self::Uniform(PossibleStates::moved_at(point)) }

    #[must_use]
    pub const fn new_partial(components: BTreeMap<Projection, Self>) -> Self {
        Self::Partial(components)
    }

    /// Creates an enum known to hold `variant`, whose payload, if any, is in
    /// `state`.
    #[must_use]
    pub fn new_enum(variant: GlobalSymbolID, payload: Option<&PossibleStates>) -> Self {
        let payload = payload.map(|state| Box::new(Self::Uniform(state.clone())));
        Self::Enum { variant, payload }
    }

    #[must_use]
    pub fn is_initialized(&self) -> bool {
        match self {
            Self::Uniform(state) => state.is_initialized(),
            Self::Partial(components) => components.values().all(Self::is_initialized),
            Self::Enum { payload, .. } => payload.as_deref().is_none_or(Self::is_initialized),
        }
    }

    /// Returns whether the place is an enum known to hold a variant without a
    /// payload, which has nothing to drop.
    #[must_use]
    pub const fn is_payloadless_variant(&self) -> bool {
        matches!(self, Self::Enum { payload: None, .. })
    }

    /// Returns whether only some parts of the value were moved.
    #[must_use]
    pub fn is_partially_moved(&self) -> bool {
        match self {
            Self::Uniform(_) => false,
            Self::Partial(_) | Self::Enum { .. } => !self.is_initialized(),
        }
    }

    /// Returns the state of the component at `projection`, or `None` for the
    /// payload of a variant the enum is not known to hold.
    pub(crate) fn component(&self, projection: Projection) -> Option<&Self> {
        match self {
            Self::Uniform(_) => Some(self),
            Self::Partial(components) => Some(
                components
                    .get(&projection)
                    .expect("the type-checked projection must exist in the place state"),
            ),
            Self::Enum { variant, payload } => (projection.unwrap_as_variant_payload() == *variant)
                .then_some(payload.as_deref())?,
        }
    }

    /// Iterates over the tracked components; a uniform place has none.
    pub(crate) fn components(&self) -> impl Iterator<Item = (Projection, &Self)> {
        let (components, payload) = match self {
            Self::Uniform(_) => (None, None),
            Self::Partial(components) => (Some(components), None),
            Self::Enum { variant, payload } => (None, payload.as_deref().map(|p| (*variant, p))),
        };

        let components =
            components.into_iter().flatten().map(|(projection, state)| (*projection, state));
        let payload = payload
            .into_iter()
            .map(|(variant_id, state)| (Projection::VariantPayload(variant_id), state));
        components.chain(payload)
    }

    /// Returns the state of the component at `projection`, or `None` for the
    /// payload of a variant the enum is not known to hold.
    fn component_mut(&mut self, projection: Projection) -> Option<&mut Self> {
        match self {
            Self::Uniform(_) => unreachable!("a uniform place has no tracked component"),
            Self::Partial(components) => Some(
                components
                    .get_mut(&projection)
                    .expect("the type-checked projection must exist in the place state"),
            ),
            Self::Enum { variant, payload } => {
                if projection.unwrap_as_variant_payload() != *variant {
                    return None;
                }
                payload.as_deref_mut()
            }
        }
    }

    pub(crate) fn visit_uninitialized(&self, visitor: &mut impl FnMut(&MoveHistory)) {
        match self {
            Self::Uniform(PossibleStates::Initialized) => {}
            Self::Uniform(PossibleStates::Uninitialized(history)) => visitor(history),
            Self::Partial(components) => {
                for component in components.values() {
                    component.visit_uninitialized(visitor);
                }
            }
            Self::Enum { payload, .. } => {
                if let Some(payload) = payload {
                    payload.visit_uninitialized(visitor);
                }
            }
        }
    }

    pub(crate) async fn move_at(
        &mut self,
        projections: &[Projection],
        ty: Interned<Ty>,
        point: Point,
        dataflow_problem_ctx: &StackStateProblem<'_>,
    ) -> bool {
        let Some((selected, _)) =
            self.projected_mut(projections, ty, PlaceUpdate::Move, dataflow_problem_ctx).await
        else {
            return false;
        };

        if !selected.is_initialized() {
            return false;
        }
        *selected = Self::new_moved_at(point);
        true
    }

    pub(crate) async fn restore_at(
        &mut self,
        projections: &[Projection],
        ty: Interned<Ty>,
        dataflow_problem_ctx: &StackStateProblem<'_>,
    ) -> bool {
        let Some((selected, _)) =
            self.projected_mut(projections, ty, PlaceUpdate::Restore, dataflow_problem_ctx).await
        else {
            return false;
        };

        if selected.is_initialized() {
            return false;
        }
        *selected = Self::new_initialized();

        self.collapse_initialized();
        true
    }

    /// Records which variant the enum at `projections` holds as control leaves
    /// a switch on it, where it may only hold a variant that `may_hold` allows.
    pub(crate) async fn refine_variant(
        &mut self,
        projections: &[Projection],
        ty: Interned<Ty>,
        may_hold: impl Fn(GlobalSymbolID) -> bool,
        dataflow_problem_ctx: &StackStateProblem<'_>,
    ) {
        let Some((selected, enum_ty)) =
            self.projected_mut(projections, ty, PlaceUpdate::Move, dataflow_problem_ctx).await
        else {
            return;
        };

        // Switching on an enum not wholly held is an error of its own.
        if !selected.is_initialized() {
            return;
        }

        // The switch, not an earlier one, tells the variant: a write through a
        // reference may have changed it since.
        let mut held = dataflow_problem_ctx
            .enum_variants(&enum_ty)
            .await
            .into_iter()
            .filter(|(variant_id, _)| may_hold(*variant_id));
        *selected = match (held.next(), held.next()) {
            (Some((variant, has_payload)), None) => {
                Self::new_enum(variant, has_payload.then_some(&PossibleStates::Initialized))
            }
            _ => Self::new_initialized(),
        };
    }

    async fn projected_mut<'a>(
        &'a mut self,
        projections: &[Projection],
        mut ty: Interned<Ty>,
        update: PlaceUpdate,
        dataflow_problem_ctx: &StackStateProblem<'_>,
    ) -> Option<(&'a mut Self, Interned<Ty>)> {
        let mut selected = self;

        for projection in projections {
            if !update.can_traverse(selected) {
                return None;
            }

            let uniform = match &*selected {
                Self::Uniform(state) => Some(state),
                Self::Partial(_) | Self::Enum { .. } => None,
            };
            let (expanded, projected_ty) =
                dataflow_problem_ctx.projection_layer(&ty, *projection, uniform).await;
            if let Some(expanded) = expanded {
                *selected = expanded;
            }

            // The payload of another variant is never reached at run time.
            selected = selected.component_mut(*projection)?;
            ty = projected_ty;
        }

        Some((selected, ty))
    }

    fn collapse_initialized(&mut self) {
        let all_initialized = match self {
            Self::Uniform(_) => return,
            Self::Partial(components) => {
                for component in components.values_mut() {
                    component.collapse_initialized();
                }
                components.values().all(Self::is_uniformly_initialized)
            }

            // Keep the variant, which a payload-less one needs to drop nothing.
            Self::Enum { payload, .. } => {
                if let Some(payload) = payload {
                    payload.collapse_initialized();
                }
                return;
            }
        };

        if all_initialized {
            *self = Self::new_initialized();
        }
    }

    const fn is_uniformly_initialized(&self) -> bool {
        matches!(self, Self::Uniform(PossibleStates::Initialized))
    }

    pub(crate) fn join_in_place(&mut self, other: &Self) -> bool {
        match (&mut *self, other) {
            (Self::Uniform(current), Self::Uniform(incoming)) => current.join_in_place(incoming),

            // A place moved whole on one path stays moved whole where another
            // path holds all of it.
            (Self::Uniform(PossibleStates::Uninitialized(_)), incoming)
                if incoming.is_initialized() =>
            {
                false
            }
            (current, incoming @ Self::Uniform(PossibleStates::Uninitialized(_)))
                if current.is_initialized() =>
            {
                *current = incoming.clone();
                true
            }

            (
                Self::Enum { variant: current_variant, payload: current },
                Self::Enum { variant, payload: incoming },
            ) if current_variant == variant => match (current, incoming) {
                (Some(current), Some(incoming)) => current.join_in_place(incoming),
                (None, None) => false,
                (Some(_), None) | (None, Some(_)) => {
                    unreachable!("a variant either has a payload or not")
                }
            },

            (Self::Partial(_), Self::Enum { .. }) | (Self::Enum { .. }, Self::Partial(_)) => {
                panic!("a place is either an enum or a tuple or struct")
            }

            (Self::Enum { .. }, _) | (_, Self::Enum { .. }) => self.join_variants(other),

            // expand the uniform state to the incoming shape, then join it
            (Self::Uniform(uniform), Self::Partial(components)) => {
                let mut expanded = Self::Partial(
                    components.keys().map(|key| (*key, Self::Uniform(uniform.clone()))).collect(),
                );
                let _ = expanded.join_in_place(other);
                *self = expanded;
                true
            }

            (Self::Partial(current), incoming @ Self::Uniform(_)) => {
                // every component must join, so this can't be a
                // short-circuiting `any`
                let mut changed = false;
                for state in current.values_mut() {
                    changed |= state.join_in_place(incoming);
                }
                changed
            }

            (Self::Partial(current), Self::Partial(incoming)) => join_components(current, incoming),
        }
    }

    /// Joins `other` into an enum when the paths disagree on its variant, or
    /// one does not know it: the place is held only where both hold it whole,
    /// since what is left of a payload depends on the variant.
    fn join_variants(&mut self, other: &Self) -> bool {
        let joined = if self.is_initialized() && other.is_initialized() {
            PossibleStates::Initialized
        } else {
            let mut history: Option<MoveHistory> = None;
            for state in [&*self, other] {
                state.visit_uninitialized(&mut |moved| match &mut history {
                    Some(history) => {
                        let _ = history.join_in_place(moved);
                    }
                    None => history = Some(moved.clone()),
                });
            }
            PossibleStates::Uninitialized(history.expect("a place not wholly held was moved"))
        };

        let joined = Self::Uniform(joined);
        let changed = *self != joined;
        *self = joined;
        changed
    }
}

/// Joins `incoming` into `current`, which track the same components.
fn join_components<K: Ord + std::fmt::Debug>(
    current: &mut BTreeMap<K, PlaceState>,
    incoming: &BTreeMap<K, PlaceState>,
) -> bool {
    assert_eq!(current.len(), incoming.len(), "joined places have different component counts");

    current.iter_mut().fold(false, |changed, (key, current)| {
        let incoming = incoming.get(key).expect("joined places have different components");
        current.join_in_place(incoming) || changed
    })
}
