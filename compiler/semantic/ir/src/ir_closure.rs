use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_arena::{ID, OrderedArena};
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::TrackedEngine;
use rayc_type::{
    capture::LoadKind,
    ty::{Mutability, Ty},
};

use crate::{
    address::Local,
    ir_expr::IRExprID,
    visit::{
        TypeSite, TypeVisitor, TypeVisitorMut, TypeVisitorMutAsync, VisitType, VisitTypeMut,
        VisitTypeMutAsync,
    },
};

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct IRClosureContext {
    parameters: ClosureParameterMap,
    return_ty: Interned<Ty>,
    effect: Interned<Ty>,
    capture_map: CaptureMapID,
}

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct IRThunkContext {
    return_ty: Interned<Ty>,
    effect: Interned<Ty>,
    capture_map: CaptureMapID,
}

impl IRThunkContext {
    pub(crate) const fn new(
        return_ty: Interned<Ty>,
        effect: Interned<Ty>,
        capture_map: CaptureMapID,
    ) -> Self {
        Self { return_ty, effect, capture_map }
    }

    #[must_use]
    pub const fn return_ty(&self) -> &Interned<Ty> { &self.return_ty }

    #[must_use]
    pub const fn effect(&self) -> &Interned<Ty> { &self.effect }

    #[must_use]
    pub(crate) const fn capture_map_id(&self) -> CaptureMapID { self.capture_map }
}

impl IRClosureContext {
    pub(crate) fn new(
        return_ty: Interned<Ty>,
        effect: Interned<Ty>,
        capture_map: CaptureMapID,
    ) -> Self {
        Self { parameters: ClosureParameterMap::default(), return_ty, effect, capture_map }
    }

    #[must_use]
    pub fn parameters(
        &self,
    ) -> impl ExactSizeIterator<Item = (IRClosureParameterID, &IRClosureParameter)> {
        self.parameters.iter()
    }

    #[must_use]
    pub fn get_parameter(&self, id: IRClosureParameterID) -> &IRClosureParameter {
        self.parameters.get_parameter(id)
    }

    #[must_use]
    pub const fn return_ty(&self) -> &Interned<Ty> { &self.return_ty }

    #[must_use]
    pub const fn effect(&self) -> &Interned<Ty> { &self.effect }

    #[must_use]
    pub(crate) fn insert_parameter(
        &mut self,
        parameter: IRClosureParameter,
    ) -> IRClosureParameterID {
        self.parameters.insert_parameter(parameter)
    }

    #[must_use]
    pub(crate) const fn capture_map_id(&self) -> CaptureMapID { self.capture_map }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Identifiable,
)]
pub struct IRClosureParameter {
    ty: Interned<Ty>,
    span: RelativeSpan,
}

impl IRClosureParameter {
    #[must_use]
    pub const fn new(ty: Interned<Ty>, span: RelativeSpan) -> Self { Self { ty, span } }

    #[must_use]
    pub const fn ty(&self) -> &Interned<Ty> { &self.ty }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }
}

pub type IRClosureParameterID = ID<IRClosureParameter>;

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Default, Identifiable)]
pub struct ClosureParameterMap {
    parameters: OrderedArena<IRClosureParameter>,
}

impl ClosureParameterMap {
    #[must_use]
    pub fn get_parameter(&self, id: IRClosureParameterID) -> &IRClosureParameter {
        self.parameters.get(id).expect("Closure parameter should exist")
    }

    #[must_use]
    pub(crate) fn insert_parameter(
        &mut self,
        parameter: IRClosureParameter,
    ) -> IRClosureParameterID {
        self.parameters.insert(parameter)
    }

    #[must_use]
    pub fn iter(
        &self,
    ) -> impl ExactSizeIterator<Item = (IRClosureParameterID, &IRClosureParameter)> {
        self.parameters.iter()
    }
}

/// How a closure environment stores a captured binding.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Identifiable,
)]
pub enum CaptureMode {
    /// The binding is loaded into the environment with the given kind.
    Value(LoadKind),

    /// The environment stores a `&'lifetime` reference to the binding.
    Reference { mutability: Mutability, lifetime: Interned<Ty> },
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, StableHash, Encode, Decode, Identifiable,
)]
pub struct Capture {
    binding_ty: Interned<Ty>,
    mode: CaptureMode,
    span: RelativeSpan,
}

impl Capture {
    #[must_use]
    pub const fn new(binding_ty: Interned<Ty>, mode: CaptureMode, span: RelativeSpan) -> Self {
        Self { binding_ty, mode, span }
    }

    #[must_use]
    pub const fn binding_ty(&self) -> &Interned<Ty> { &self.binding_ty }

    #[must_use]
    pub const fn mode(&self) -> &CaptureMode { &self.mode }

    #[must_use]
    pub const fn span(&self) -> RelativeSpan { self.span }

    #[must_use]
    pub fn storage_ty(&self, engine: &TrackedEngine) -> Interned<Ty> {
        match &self.mode {
            CaptureMode::Value(_) => self.binding_ty.clone(),
            CaptureMode::Reference { mutability, lifetime } => {
                Ty::new_reference(lifetime.clone(), self.binding_ty.clone(), *mutability, engine)
            }
        }
    }
}

pub type CaptureID = ID<Capture>;

/// Identifies one arena-owned capture layout in an IR function map.
pub type CaptureMapID = ID<CaptureMap>;

#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Default, Identifiable)]
pub struct CaptureMap {
    captures: OrderedArena<Capture>,
}

impl CaptureMap {
    #[must_use]
    pub fn get_capture(&self, id: CaptureID) -> &Capture {
        self.captures.get(id).expect("Capture should exist")
    }

    #[must_use]
    pub(crate) fn insert_capture(&mut self, capture: Capture) -> CaptureID {
        self.captures.insert(capture)
    }

    #[must_use]
    pub fn ordered_captures(&self) -> impl ExactSizeIterator<Item = (CaptureID, &Capture)> {
        self.captures.iter()
    }

    /// Returns the local of each capture, in capture-layout order.
    #[must_use]
    pub fn locals(&self) -> impl ExactSizeIterator<Item = Local> + '_ {
        self.captures.iter().map(|(capture_id, _)| Local::Capture(capture_id))
    }
}

/// The operand stored in each capture of a capture map, when a closure or the
/// functions of a `run ... with` are created.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Default)]
pub struct CaptureOperands {
    operands: FxHashMap<CaptureID, IRExprID>,
}

impl CaptureOperands {
    /// The operand stored in `capture`.
    ///
    /// # Panics
    ///
    /// Panics if `capture` is not a capture of the capture map.
    #[must_use]
    pub fn get_operand_of(&self, capture: CaptureID) -> IRExprID {
        *self.operands.get(&capture).expect("every capture should have an operand")
    }

    /// The operand of each capture, in no particular order.
    #[must_use]
    pub fn operands(&self) -> impl ExactSizeIterator<Item = IRExprID> + '_ {
        self.operands.values().copied()
    }

    /// The captures that have an operand, in no particular order.
    #[must_use]
    pub fn captures(&self) -> impl ExactSizeIterator<Item = CaptureID> + '_ {
        self.operands.keys().copied()
    }

    #[must_use]
    pub fn len(&self) -> usize { self.operands.len() }

    #[must_use]
    pub fn is_empty(&self) -> bool { self.operands.is_empty() }
}

impl FromIterator<(CaptureID, IRExprID)> for CaptureOperands {
    fn from_iter<T: IntoIterator<Item = (CaptureID, IRExprID)>>(iter: T) -> Self {
        Self { operands: iter.into_iter().collect() }
    }
}

impl VisitType for IRClosureContext {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        for (_, parameter) in self.parameters() {
            parameter.visit_types(site, visitor);
        }
        visitor.visit_type(self.return_ty(), site);
        visitor.visit_type(self.effect(), site);
    }
}

impl VisitTypeMut for IRClosureContext {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        for (_, parameter) in self.parameters.parameters.iter_mut_unordered() {
            parameter.visit_types_mut(site, visitor);
        }
        visitor.visit_type_mut(&mut self.return_ty, site);
        visitor.visit_type_mut(&mut self.effect, site);
    }
}

impl VisitTypeMutAsync for IRClosureContext {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        for (_, parameter) in self.parameters.parameters.iter_mut_unordered() {
            parameter.visit_types_mut_async(site, visitor).await;
        }
        visitor.visit_type_mut_async(&mut self.return_ty, site).await;
        visitor.visit_type_mut_async(&mut self.effect, site).await;
    }
}

impl VisitType for IRThunkContext {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        visitor.visit_type(self.return_ty(), site);
        visitor.visit_type(self.effect(), site);
    }
}

impl VisitTypeMut for IRThunkContext {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        visitor.visit_type_mut(&mut self.return_ty, site);
        visitor.visit_type_mut(&mut self.effect, site);
    }
}

impl VisitTypeMutAsync for IRThunkContext {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        visitor.visit_type_mut_async(&mut self.return_ty, site).await;
        visitor.visit_type_mut_async(&mut self.effect, site).await;
    }
}

impl VisitType for IRClosureParameter {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        visitor.visit_type(self.ty(), site);
    }
}

impl VisitTypeMut for IRClosureParameter {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        visitor.visit_type_mut(&mut self.ty, site);
    }
}

impl VisitTypeMutAsync for IRClosureParameter {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        visitor.visit_type_mut_async(&mut self.ty, site).await;
    }
}

impl VisitType for CaptureMode {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::Value(_) => {}
            Self::Reference { lifetime, .. } => visitor.visit_type(lifetime, site),
        }
    }
}

impl VisitTypeMut for CaptureMode {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        match self {
            Self::Value(_) => {}
            Self::Reference { lifetime, .. } => visitor.visit_type_mut(lifetime, site),
        }
    }
}

impl VisitTypeMutAsync for CaptureMode {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        match self {
            Self::Value(_) => {}
            Self::Reference { lifetime, .. } => visitor.visit_type_mut_async(lifetime, site).await,
        }
    }
}

impl VisitType for Capture {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        visitor.visit_type(self.binding_ty(), site);
        self.mode().visit_types(site, visitor);
    }
}

impl VisitTypeMut for Capture {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        visitor.visit_type_mut(&mut self.binding_ty, site);
        self.mode.visit_types_mut(site, visitor);
    }
}

impl VisitTypeMutAsync for Capture {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        visitor.visit_type_mut_async(&mut self.binding_ty, site).await;
        self.mode.visit_types_mut_async(site, visitor).await;
    }
}

impl VisitType for CaptureMap {
    fn visit_types<V: TypeVisitor>(&self, site: TypeSite, visitor: &mut V) {
        for (_, capture) in self.ordered_captures() {
            capture.visit_types(site, visitor);
        }
    }
}

impl VisitTypeMut for CaptureMap {
    fn visit_types_mut<V: TypeVisitorMut>(&mut self, site: TypeSite, visitor: &mut V) {
        for (_, capture) in self.captures.iter_mut_unordered() {
            capture.visit_types_mut(site, visitor);
        }
    }
}

impl VisitTypeMutAsync for CaptureMap {
    async fn visit_types_mut_async<V: TypeVisitorMutAsync>(
        &mut self,
        site: TypeSite,
        visitor: &mut V,
    ) {
        for (_, capture) in self.captures.iter_mut_unordered() {
            capture.visit_types_mut_async(site, visitor).await;
        }
    }
}
