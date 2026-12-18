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
    Variant { variant_id: GlobalSymbolID, payload: Box<Self> },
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

    #[must_use]
    pub fn new_variant(variant_id: GlobalSymbolID, payload: Self) -> Self {
        Self::Variant { variant_id, payload: Box::new(payload) }
    }

    #[must_use]
    pub fn is_initialized(&self) -> bool {
        match self {
            Self::Uniform(state) => state.is_initialized(),
            Self::Partial(components) => components.values().all(Self::is_initialized),
            Self::Variant { payload, .. } => payload.is_initialized(),
        }
    }

    pub(crate) fn component(&self, projection: Projection) -> &Self {
        match self {
            Self::Uniform(_) => self,
            Self::Partial(components) => components
                .get(&projection)
                .expect("the type-checked projection must exist in the place state"),
            Self::Variant { variant_id, payload } => {
                assert_eq!(
                    projection,
                    Projection::VariantPayload(*variant_id),
                    "a payload of a variant other than the held one is unreachable",
                );
                payload
            }
        }
    }

    fn component_mut(&mut self, projection: Projection) -> &mut Self {
        match self {
            Self::Uniform(_) => unreachable!("a uniform place has no tracked component"),
            Self::Partial(components) => components
                .get_mut(&projection)
                .expect("the type-checked projection must exist in the place state"),
            Self::Variant { variant_id, payload } => {
                assert_eq!(
                    projection,
                    Projection::VariantPayload(*variant_id),
                    "a payload of a variant other than the held one is unreachable",
                );
                payload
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
            Self::Variant { payload, .. } => payload.visit_uninitialized(visitor),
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
                Self::Partial(_) | Self::Variant { .. } => None,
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
            Self::Variant { payload, .. } => {
                payload.collapse_initialized();
                payload.is_uniformly_initialized()
            }
        };

        if all_initialized {
            *self = Self::new_initialized();
        }
    }

    const fn is_uniformly_initialized(&self) -> bool {
        matches!(self, Self::Uniform(PossibleStates::Initialized))
    }

    pub(crate) const fn held_variant(&self) -> Option<GlobalSymbolID> {
        match self {
            Self::Uniform(_) | Self::Partial(_) => None,
            Self::Variant { variant_id, .. } => Some(*variant_id),
        }
    }

    pub(crate) fn join_in_place(&mut self, other: &Self) -> bool {
        match (&mut *self, other) {
            (
                Self::Variant { variant_id: current_id, payload: current },
                Self::Variant { variant_id: incoming_id, payload: incoming },
            ) if current_id == incoming_id => current.join_in_place(incoming),

            (Self::Variant { .. }, Self::Partial(_)) | (Self::Partial(_), Self::Variant { .. }) => {
                panic!("Variant and Partial places are mutually exclusive ")
            }

            (Self::Variant { .. }, _) | (_, Self::Variant { .. }) => {
                self.join_as_uniform_for_variant(other)
            }

            (Self::Uniform(current), Self::Uniform(incoming)) => current.join_in_place(incoming),
            (Self::Uniform(uniform), Self::Partial(incoming)) => {
                // Expand the uniform state to the incoming component shape,
                // then join each corresponding component in place.
                let mut components = BTreeMap::new();
                for (projection, incoming) in incoming {
                    let mut state = Self::Uniform(uniform.clone());
                    let _ = state.join_in_place(incoming);
                    components.insert(*projection, state);
                }
                *self = Self::Partial(components);
                true
            }
            (Self::Partial(current), incoming @ Self::Uniform(_)) => current
                .values_mut()
                .fold(false, |changed, state| state.join_in_place(incoming) || changed),

            (Self::Partial(current), Self::Partial(incoming)) => {
                assert_eq!(
                    current.len(),
                    incoming.len(),
                    "partial place states have different component counts",
                );

                current.iter_mut().fold(false, |changed, (projection, current)| {
                    let incoming = incoming
                        .get(projection)
                        .expect("partial place states have different component projections");
                    current.join_in_place(incoming) || changed
                })
            }
        }
    }

    fn join_as_uniform_for_variant(&mut self, other: &Self) -> bool {
        let mut history = None::<MoveHistory>;
        let mut visit = |incoming: &MoveHistory| match &mut history {
            Some(history) => {
                let _ = history.join_in_place(incoming);
            }
            None => history = Some(incoming.clone()),
        };
        self.visit_uninitialized(&mut visit);
        other.visit_uninitialized(&mut visit);

        let joined = history.map_or_else(Self::new_initialized, |history| {
            Self::Uniform(PossibleStates::Uninitialized(history))
        });
        let changed = *self != joined;
        *self = joined;
        changed
    }
}
