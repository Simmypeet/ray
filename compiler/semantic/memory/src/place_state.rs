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

    #[must_use]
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
    Enum(BTreeMap<GlobalSymbolID, Self>),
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

    /// Expands `state` to an enum whose payloads are `variants`.
    #[must_use]
    pub fn new_enum(
        state: &PossibleStates,
        variants: impl IntoIterator<Item = GlobalSymbolID>,
    ) -> Self {
        Self::Enum(variants.into_iter().map(|id| (id, Self::Uniform(state.clone()))).collect())
    }

    #[must_use]
    pub fn is_initialized(&self) -> bool {
        match self {
            Self::Uniform(state) => state.is_initialized(),
            Self::Partial(components) => components.values().all(Self::is_initialized),
            Self::Enum(payloads) => payloads.values().all(Self::is_initialized),
        }
    }

    /// Returns whether only some parts of the value were moved.
    #[must_use]
    pub fn is_partially_moved(&self) -> bool {
        match self {
            Self::Uniform(_) => false,
            Self::Partial(_) | Self::Enum(_) => !self.is_initialized(),
        }
    }

    pub(crate) fn component(&self, projection: Projection) -> &Self {
        match self {
            Self::Uniform(_) => self,
            Self::Partial(components) => components
                .get(&projection)
                .expect("the type-checked projection must exist in the place state"),
            Self::Enum(payloads) => payloads
                .get(&projection.unwrap_as_variant_payload())
                .expect("the type-checked variant must have a payload state"),
        }
    }

    /// Iterates over the tracked components; a uniform place has none.
    pub(crate) fn components(&self) -> impl Iterator<Item = (Projection, &Self)> {
        let (components, payloads) = match self {
            Self::Uniform(_) => (None, None),
            Self::Partial(components) => (Some(components), None),
            Self::Enum(payloads) => (None, Some(payloads)),
        };

        let components =
            components.into_iter().flatten().map(|(projection, state)| (*projection, state));
        let payloads = payloads
            .into_iter()
            .flatten()
            .map(|(variant_id, state)| (Projection::VariantPayload(*variant_id), state));
        components.chain(payloads)
    }

    fn component_mut(&mut self, projection: Projection) -> &mut Self {
        match self {
            Self::Uniform(_) => unreachable!("a uniform place has no tracked component"),
            Self::Partial(components) => components
                .get_mut(&projection)
                .expect("the type-checked projection must exist in the place state"),
            Self::Enum(payloads) => payloads
                .get_mut(&projection.unwrap_as_variant_payload())
                .expect("the type-checked variant must have a payload state"),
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
            Self::Enum(payloads) => {
                for payload in payloads.values() {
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
        let Some(selected) =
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
        let Some(selected) =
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

    async fn projected_mut<'a>(
        &'a mut self,
        projections: &[Projection],
        mut ty: Interned<Ty>,
        update: PlaceUpdate,
        dataflow_problem_ctx: &StackStateProblem<'_>,
    ) -> Option<&'a mut Self> {
        let mut selected = self;

        for projection in projections {
            if !update.can_traverse(selected) {
                return None;
            }

            let uniform = match &*selected {
                Self::Uniform(state) => Some(state),
                Self::Partial(_) | Self::Enum(_) => None,
            };
            let (expanded, projected_ty) =
                dataflow_problem_ctx.projection_layer(&ty, *projection, uniform).await;
            if let Some(expanded) = expanded {
                *selected = expanded;
            }

            selected = selected.component_mut(*projection);
            ty = projected_ty;
        }

        Some(selected)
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
            Self::Enum(payloads) => {
                for payload in payloads.values_mut() {
                    payload.collapse_initialized();
                }
                payloads.values().all(Self::is_uniformly_initialized)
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

            // expand the uniform state to the incoming shape, then join it
            (Self::Uniform(uniform), incoming) => {
                let mut expanded = incoming.expand_uniform_to_join(uniform);
                let _ = expanded.join_in_place(incoming);
                *self = expanded;
                true
            }

            (Self::Partial(current), incoming @ Self::Uniform(_)) => current
                .values_mut()
                .fold(false, |changed, state| state.join_in_place(incoming) || changed),
            (Self::Enum(current), incoming @ Self::Uniform(_)) => current
                .values_mut()
                .fold(false, |changed, state| state.join_in_place(incoming) || changed),

            (Self::Partial(current), Self::Partial(incoming)) => join_components(current, incoming),
            (Self::Enum(current), Self::Enum(incoming)) => join_components(current, incoming),

            (Self::Partial(_), Self::Enum(_)) | (Self::Enum(_), Self::Partial(_)) => {
                panic!("a place is either an enum or a tuple or struct")
            }
        }
    }

    fn expand_uniform_to_join(&self, uniform: &PossibleStates) -> Self {
        match self {
            Self::Uniform(_) => Self::Uniform(uniform.clone()),
            Self::Partial(components) => Self::Partial(
                components.keys().map(|key| (*key, Self::Uniform(uniform.clone()))).collect(),
            ),
            Self::Enum(payloads) => Self::new_enum(uniform, payloads.keys().copied()),
        }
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
