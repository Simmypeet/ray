use qbice::{Decode, Encode, Identifiable, StableHash, storage::intern::Interned};
use rayc_extend::extend;
use rayc_qbice::TrackedEngine;
use rayc_symbol::{GlobalSymbolID, linear_effect::get_effect_linearity};
use rayc_type::{
    fold::TyFoldable,
    poly_var::build_subst_from_args,
    refined::{Concrete, LifetimeErased, Refined, RefinedSubst, RefinedTy, Witness},
    subst::{MutSubstitutable, Subst, Substitutable},
    ty::{
        Integer, Mutability, Primitive, Ty, application::View as ApplicationView,
        effect_row::EffectLabel,
    },
};

use crate::{
    instance::{
        MonoBodyInstance, MonoCoroutineInstance, MonoEffectInstance, MonoEnumInstance,
        MonoEnvironmentInstance, MonoRunWithInstance, MonoStructInstance,
    },
    layout::TagType,
    operand::Constant,
};

/// What a value ready for lowering has: concrete, with its lifetimes erased.
pub type ConcreteProperties = (LifetimeErased, Concrete);

/// A type ready for lowering.
pub type ConcreteTy = RefinedTy<ConcreteProperties>;

/// A borrowed [`ConcreteTy`], or a part of one.
pub type ConcreteTyRef<'a> = Refined<&'a Interned<Ty>, ConcreteProperties>;

/// A substitution that maps only to [`ConcreteTy`]s.
pub type ConcreteSubst = RefinedSubst<ConcreteProperties>;

pub type ConreteWitness<'a> = Witness<'a, ConcreteProperties>;

/// Erases the lifetimes of `value`, which must be concrete.
///
/// Lifetimes never affect code generation, so values that differ only in
/// lifetimes share one instance.
pub async fn concretize<T: TyFoldable + std::fmt::Debug>(
    value: T,
    engine: &TrackedEngine,
) -> Refined<T, ConcreteProperties> {
    Refined::new(value).erase_lifetimes(engine).await.into_concrete(engine).await.unwrap_or_else(
        |value| {
            panic!(
                "compiler-internal invariant violation: non-concrete value reached MonoIR: \
                 {value:?}"
            )
        },
    )
}

/// A fully concrete type with a direct runtime representation.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub enum MonoType {
    Bool,
    Int8,
    Int16,
    Int32,
    Int64,
    Isize,
    Uint8,
    Uint16,
    Uint32,
    Uint64,
    Usize,
    Float32,
    CInt,
    CStr,
    OpaquePointer(PointerMutability),
    Pointer(PointerType),
    Aggregate(AggregateType),
    FunctionPointer(FunctionSignature),
}

impl MonoType {
    /// Returns the runtime representation of the given primitive type.
    #[must_use]
    pub const fn from_primitive(primitive: Primitive) -> Self {
        match primitive {
            Primitive::Integer(integer) => Self::from_integer(integer),
            Primitive::Float32 => Self::Float32,
            Primitive::Bool => Self::Bool,
            Primitive::CStr => Self::CStr,
        }
    }

    /// Returns the runtime representation of the given integer type.
    #[must_use]
    pub const fn from_integer(integer: Integer) -> Self {
        match integer {
            Integer::Int8 => Self::Int8,
            Integer::Int16 => Self::Int16,
            Integer::Int32 => Self::Int32,
            Integer::Int64 => Self::Int64,
            Integer::Isize => Self::Isize,
            Integer::Uint8 => Self::Uint8,
            Integer::Uint16 => Self::Uint16,
            Integer::Uint32 => Self::Uint32,
            Integer::Uint64 => Self::Uint64,
            Integer::Usize => Self::Usize,
            Integer::CInt => Self::CInt,
        }
    }

    #[must_use]
    pub const fn is_opauque_mut_pointer(&self) -> bool {
        matches!(self, Self::OpaquePointer(PointerMutability::Mut))
    }

    #[must_use]
    pub fn is_unit(&self) -> bool {
        matches!(self, Self::Aggregate(AggregateType::Tuple(tuple)) if tuple.is_empty())
    }

    /// The aggregate a value of this type holds inline, if the type is one.
    #[must_use]
    pub const fn as_aggregate(&self) -> Option<&AggregateType> {
        match self {
            Self::Aggregate(aggregate) => Some(aggregate),
            Self::Bool
            | Self::Int8
            | Self::Int16
            | Self::Int32
            | Self::Int64
            | Self::Isize
            | Self::Uint8
            | Self::Uint16
            | Self::Uint32
            | Self::Uint64
            | Self::Usize
            | Self::Float32
            | Self::CInt
            | Self::CStr
            | Self::OpaquePointer(_)
            | Self::Pointer(_)
            | Self::FunctionPointer(_) => None,
        }
    }

    #[must_use]
    pub fn assert_as_tuple(&self) -> &Tuple {
        match self {
            Self::Aggregate(AggregateType::Tuple(tuple)) => tuple,
            _ => panic!("compiler-internal invariant violation: expected tuple type, got {self:?}"),
        }
    }

    #[must_use]
    pub fn assert_as_pointer(&self) -> &PointerType {
        match self {
            Self::Pointer(pointer) => pointer,
            _ => {
                panic!("compiler-internal invariant violation: expected pointer type, got {self:?}")
            }
        }
    }

    #[must_use]
    pub fn assert_as_effect_handler(&self) -> &EffectHandlerCallback {
        match self {
            Self::Aggregate(AggregateType::EffectHandlerCallback(handler)) => handler,
            _ => panic!(
                "compiler-internal invariant violation: expected effect handler type, got {self:?}"
            ),
        }
    }

    #[must_use]
    pub fn assert_as_struct(&self) -> &MonoStructInstance {
        match self {
            Self::Aggregate(AggregateType::Struct(struct_)) => struct_,
            _ => {
                panic!("compiler-internal invariant violation: expected struct type, got {self:?}")
            }
        }
    }

    #[must_use]
    pub fn assert_as_enum(&self) -> &MonoEnumInstance {
        match self {
            Self::Aggregate(AggregateType::Enum(enum_)) => enum_,
            _ => {
                panic!("compiler-internal invariant violation: expected enum type, got {self:?}")
            }
        }
    }

    /// Returns the frame type of the coroutine this type is, or panics.
    #[must_use]
    pub fn assert_as_coroutine_frame(&self) -> &MonoCoroutineInstance {
        match self {
            Self::Aggregate(AggregateType::CoroutineFrame(instance)) => instance,
            _ => panic!(
                "compiler-internal invariant violation: expected coroutine frame, got {self:?}"
            ),
        }
    }

    #[must_use]
    pub fn new_aggregate(aggregate: AggregateType, engine: &TrackedEngine) -> Interned<Self> {
        engine.intern(Self::Aggregate(aggregate))
    }

    /// The empty tuple.
    #[must_use]
    pub fn new_unit(engine: &TrackedEngine) -> Interned<Self> {
        let fields = engine.intern_unsized(Vec::new());
        engine.intern(Self::Aggregate(AggregateType::Tuple(Tuple::new(fields))))
    }

    #[must_use]
    pub fn new_opaque_pointer(engine: &TrackedEngine) -> Interned<Self> {
        engine.intern(Self::OpaquePointer(PointerMutability::Mut))
    }

    #[must_use]
    pub fn new_pointer(
        pointee: Interned<Self>,
        mutability: PointerMutability,
        engine: &TrackedEngine,
    ) -> Interned<Self> {
        engine.intern(Self::Pointer(PointerType::new(pointee, mutability)))
    }

    /// A pointer that is never null, such as a reference.
    #[must_use]
    pub fn new_non_null_pointer(
        pointee: Interned<Self>,
        mutability: PointerMutability,
        engine: &TrackedEngine,
    ) -> Interned<Self> {
        engine.intern(Self::Pointer(PointerType::new_non_null(pointee, mutability)))
    }

    /// A pointer to the handler record of an effect, which always points to
    /// one.
    #[must_use]
    pub fn new_handler_pointer(
        instance: MonoEffectInstance,
        engine: &TrackedEngine,
    ) -> Interned<Self> {
        let handler = engine.intern(Self::Aggregate(AggregateType::EffectHandlerCallback(
            EffectHandlerCallback::new(instance),
        )));
        Self::new_non_null_pointer(handler, PointerMutability::Const, engine)
    }
}

/// Whether writes through a pointer are permitted by the `MonoIR` type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum PointerMutability {
    Const,
    Mut,
}

/// Whether a pointer may be null.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode)]
pub enum Nullability {
    /// The pointer may be null, as a raw pointer may: an `extern def` can
    /// return one.
    Nullable,
    /// The pointer always points to a value, as a reference does, so null is
    /// free to mean something else, such as a variant of an enclosing enum.
    NonNull,
}

/// A pointer to a value of the pointee type. Whether it may be null does not
/// change how it is spelled, only which values it can hold.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct PointerType {
    pointee: Interned<MonoType>,
    mutability: PointerMutability,
    nullability: Nullability,
}

impl PointerType {
    /// A pointer that may be null.
    #[must_use]
    pub const fn new(pointee: Interned<MonoType>, mutability: PointerMutability) -> Self {
        Self { pointee, mutability, nullability: Nullability::Nullable }
    }

    /// A pointer that is never null.
    #[must_use]
    pub const fn new_non_null(pointee: Interned<MonoType>, mutability: PointerMutability) -> Self {
        Self { pointee, mutability, nullability: Nullability::NonNull }
    }

    #[must_use]
    pub const fn nullability(&self) -> Nullability { self.nullability }

    #[must_use]
    pub const fn pointee(&self) -> &Interned<MonoType> { &self.pointee }

    #[must_use]
    pub const fn mutability(&self) -> PointerMutability { self.mutability }
}

/// The nominal record type for one concrete effect instantiation.
///
/// Its fields are described by a corresponding [`EffectHandlerCallbackLayout`],
/// which can be derived from the concrete effect instance when needed. C code
/// generation can emit that layout as a struct of callback closures and pass a
/// pointer to the struct as a hidden parameter to effectful functions. The type
/// is nominal so a callback that itself uses effects does not create a
/// recursively expanded structural type.
///
/// [`EffectHandlerCallbackLayout`]: crate::layout::EffectHandlerCallbackLayout
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct EffectHandlerCallback {
    mono_effect_instance: MonoEffectInstance,
}

impl EffectHandlerCallback {
    #[must_use]
    pub const fn new(mono_effect_instance: MonoEffectInstance) -> Self {
        Self { mono_effect_instance }
    }

    #[must_use]
    pub const fn mono_effect_instance(&self) -> &MonoEffectInstance { &self.mono_effect_instance }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct Tuple {
    fields: Interned<[Interned<MonoType>]>,
}

impl Tuple {
    #[must_use]
    pub const fn new(fields: Interned<[Interned<MonoType>]>) -> Self { Self { fields } }

    #[must_use]
    pub fn fields(&self) -> &[Interned<MonoType>] { &self.fields }

    #[must_use]
    pub fn len(&self) -> usize { self.fields.len() }

    #[must_use]
    pub fn is_empty(&self) -> bool { self.fields.is_empty() }
}

/// An aggregate with a layout determined by its semantic role.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub enum AggregateType {
    EffectHandlerCallback(EffectHandlerCallback),
    Tuple(Tuple),
    /// A capture environment. It is nominal, so an environment type is
    /// lowered without lowering its captures, which an [`EnvironmentLayout`]
    /// tells.
    ///
    /// [`EnvironmentLayout`]: crate::layout::EnvironmentLayout
    Environment(MonoEnvironmentInstance),
    /// A concrete struct. It is nominal, so a struct type is lowered without
    /// lowering its fields, which a [`StructLayout`] tells.
    ///
    /// [`StructLayout`]: crate::layout::StructLayout
    Struct(MonoStructInstance),
    /// A concrete enum. It is nominal, so an enum type is lowered without
    /// lowering its payloads, which an [`EnumLayout`] tells.
    ///
    /// A value is one of the variants: which one is its discriminant, and
    /// what it carries is the payload of that variant. Neither is a member of
    /// its own; they are reached through [`Projection::VariantPayload`],
    /// [`Instruction::SetDiscriminant`] and [`Rvalue::Discriminant`], so a
    /// backend chooses how to store them.
    ///
    /// [`EnumLayout`]: crate::layout::EnumLayout
    /// [`Projection::VariantPayload`]: crate::place::Projection::VariantPayload
    /// [`Instruction::SetDiscriminant`]: crate::instruction::Instruction::SetDiscriminant
    /// [`Rvalue::Discriminant`]: crate::rvalue::Rvalue::Discriminant
    Enum(MonoEnumInstance),
    /// The `coroutine_frame_t` of a coroutine. It is nominal, so a frame type
    /// is lowered without reading the body of the suspended function; a
    ///
    /// The shape is roughly like:
    ///
    /// ```c
    /// typedef struct {
    ///     tag_t tag;
    ///     ...; // the prefix
    ///     union {
    ///         struct { ... }; // the start fields
    ///         struct { ... }; // suspension 0
    ///         struct { ... }; // suspension 1
    ///         ...
    ///     };
    /// }
    /// ```
    ///
    /// A `coroutine_resume` moves the start fields to its locals as soon as it
    /// starts, so a value of a suspension variant cannot overwrite them.
    CoroutineFrame(MonoCoroutineInstance),
    /// See [`CoroutineResume`] for details.
    CoroutineResume(CoroutineResume),
    /// See [`CoroutineYield`] for details.
    CoroutineYield(CoroutineYield),
    /// See [`CoroutineProgress`] for details.
    CoroutineProgress(CoroutineProgress),
    /// What a `coroutine_resume` holds while it is suspended at a `run ...
    /// with`: the environment the clauses share, the frame of the handled
    /// body, which of them runs, and the frame of the clause that runs. It is
    /// nominal; a [`RunWithLayout`] tells its members.
    ///
    /// ```c
    /// typedef struct {
    ///     handler_env_t handler_env;  // only if the clauses have captures
    ///     body_frame_t  body;
    ///     // only if the clauses are coroutines:
    ///     tag_t         phase;        // the body, or the clause that runs
    ///     union {
    ///         clause_a_frame_t clause_a;
    ///         ...
    ///     };
    /// } run_with_frames_t;
    /// ```
    ///
    /// [`RunWithLayout`]: crate::layout::run_with::RunWithLayout
    RunWithFrames(MonoRunWithInstance),
}

/// A closed effect row in its canonical order, which is that of
/// [`lower_effects`].
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct EffectRow {
    effects: Interned<[MonoEffectInstance]>,
}

impl EffectRow {
    /// Lowers a concrete, closed effect row using the supplied substitution.
    #[must_use]
    pub async fn new(engine: &TrackedEngine, effect: &Interned<Ty>, substitution: &Subst) -> Self {
        let effects = lower_effects(engine, effect, substitution).await;
        Self { effects: engine.intern_unsized(effects) }
    }

    #[must_use]
    pub fn new_empty(engine: &TrackedEngine) -> Self {
        Self { effects: engine.intern_unsized(Vec::new()) }
    }

    /// The linear effects of the row, which a coroutine performs by calling a
    /// handler record.
    #[must_use]
    pub async fn linear_part(&self, engine: &TrackedEngine) -> Self {
        self.part_of_linearity(true, engine).await
    }

    /// The other effects of the row, which a coroutine yields.
    #[must_use]
    pub async fn non_linear_part(&self, engine: &TrackedEngine) -> Self {
        self.part_of_linearity(false, engine).await
    }

    async fn part_of_linearity(&self, is_linear: bool, engine: &TrackedEngine) -> Self {
        let mut effects = Vec::new();
        for effect in self.effects() {
            if engine.get_effect_linearity(effect.effect_id()).await == is_linear {
                effects.push(effect.clone());
            }
        }

        Self { effects: engine.intern_unsized(effects) }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool { self.effects.is_empty() }

    #[must_use]
    pub fn effects(&self) -> &[MonoEffectInstance] { &self.effects }
}

/// The `coroutine_resume_t` of an effect row.
///
/// The shape looks roughly like:
///
/// ```c
/// typedef union {
///     variant_0_t variant_0;
///     variant_1_t variant_1;
///     ...
/// } coroutine_resume_t;
/// ```
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct CoroutineResume(EffectRow);

impl CoroutineResume {
    #[must_use]
    pub const fn new(row: EffectRow) -> Self { Self(row) }

    #[must_use]
    pub const fn row(&self) -> &EffectRow { &self.0 }
}

/// The `coroutine_yield_t` of an effect row.
///
/// The shape looks roughly like:
///
/// ```c
/// typedef struct {
///     tag_t tag;
///     union {
///         tuple_args_0_t args_0;
///         tuple_args_1_t args_1;
///         ...
///     } payload;
/// } coroutine_yield_t;
/// ```
///
/// Here the `tag_t` type depends on the number of operations in the row.
/// Mostly, it is `uint8_t` for up to 256 operations.
///
/// For each effect operation in the row, the `coroutine_yield_t` has one
/// corresponding variant of the payload union, which is a tuple of the
/// operation's arguments.
///
/// The exact layout and information can be derived from [`EffectRowLayout`].
///
/// [`EffectRowLayout`]: crate::layout::coroutine::EffectRowLayout
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct CoroutineYield(EffectRow);

impl CoroutineYield {
    #[must_use]
    pub const fn new(row: EffectRow) -> Self { Self(row) }

    #[must_use]
    pub const fn row(&self) -> &EffectRow { &self.0 }
}

/// What resuming a coroutine with the given effect row and return type gives.
///
/// The resulting aggregate of resuming a coroutine. The shape looks roughly
/// like:
///
/// ```c
/// typedef struct {
///     uint8_t tag;
///     union {
///         coroutine_yield_t yield;
///         return_t ret;
///     } payload;
/// }
/// ```
///
/// The exact layout and information can be derived from [`EffectRowLayout`].
///
/// [`EffectRowLayout`]: crate::layout::coroutine::EffectRowLayout
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct CoroutineProgress {
    row: EffectRow,
    return_type: Interned<MonoType>,
}

impl CoroutineProgress {
    /// The type of the tag, which tells a return from a yield.
    pub const TAG_TYPE: TagType = TagType::Uint8;

    /// The coroutine completed; the progress holds its return value.
    #[must_use]
    pub fn return_tag() -> Constant { Self::TAG_TYPE.constant(0) }

    /// The coroutine suspended; the progress holds its `coroutine_yield_t`.
    #[must_use]
    pub fn yield_tag() -> Constant { Self::TAG_TYPE.constant(1) }

    #[must_use]
    pub const fn new(row: EffectRow, return_type: Interned<MonoType>) -> Self {
        Self { row, return_type }
    }

    #[must_use]
    pub const fn row(&self) -> &EffectRow { &self.row }

    #[must_use]
    pub const fn return_type(&self) -> &Interned<MonoType> { &self.return_type }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub enum ReturnType {
    Void,
    Value(Interned<MonoType>),
}

impl ReturnType {
    /// Whether the function returns no value at all, as C `void`.
    #[must_use]
    pub const fn is_void(&self) -> bool {
        match self {
            Self::Void => true,
            Self::Value(_) => false,
        }
    }
}

/// How a function receives the environment that holds its captures.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub enum EnvironmentSlot {
    /// As `void *`: an operation handler, and the callback slots of a handler
    /// record, which are called without knowing the environment of the
    /// callback.
    Opaque,

    /// The environment itself, by value: the body of a closure, whose value
    /// is its environment, and the body of a `run ... with`, which only the
    /// function that runs it calls.
    ByValue(MonoEnvironmentInstance),
}

impl EnvironmentSlot {
    /// The type of the parameter that receives the environment.
    #[must_use]
    pub fn ty(&self) -> MonoType {
        match self {
            Self::Opaque => MonoType::OpaquePointer(PointerMutability::Mut),
            Self::ByValue(environment) => {
                MonoType::Aggregate(AggregateType::Environment(environment.clone()))
            }
        }
    }
}

/// A concrete calling signature shared by direct and indirect calls.
///
/// Besides its source parameters, a function may receive an environment and a
/// handler record per effect it performs. In C they are passed in this order:
///
/// ```c
/// return_t f(environment, parameter..., const EffectHandler_E *handler_E...);
/// ```
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable,
)]
pub struct FunctionSignature {
    environment_slot: Option<EnvironmentSlot>,
    parameter_types: Interned<[Interned<MonoType>]>,
    handler_record_slots: EffectRow,
    return_type: ReturnType,
    variadic: bool,
}

#[bon::bon]
impl FunctionSignature {
    #[builder]
    pub fn builder(
        parameter_types: Interned<[Interned<MonoType>]>,
        return_type: ReturnType,
        engine: &TrackedEngine,
        environment_slot: Option<EnvironmentSlot>,
        handler_record_slots: Option<EffectRow>,
        #[builder(default = false)] variadic: bool,
    ) -> Self {
        let handler_record_slots =
            handler_record_slots.unwrap_or_else(|| EffectRow::new_empty(engine));

        Self { environment_slot, parameter_types, handler_record_slots, return_type, variadic }
    }
}

impl FunctionSignature {
    #[must_use]
    pub const fn environment_slot(&self) -> Option<&EnvironmentSlot> {
        self.environment_slot.as_ref()
    }

    /// The types of the source parameters, without the environment and the
    /// handler records.
    #[must_use]
    pub fn parameter_types(&self) -> &[Interned<MonoType>] { &self.parameter_types }

    /// The effects whose handler records the function receives, in the order
    /// it receives them.
    #[must_use]
    pub fn handler_record_slots(&self) -> &[MonoEffectInstance] {
        self.handler_record_slots.effects()
    }

    /// The number of parameters in C: the environment, the source parameters
    /// and the handler records.
    #[must_use]
    pub fn abi_parameter_count(&self) -> usize {
        usize::from(self.environment_slot.is_some())
            + self.parameter_types.len()
            + self.handler_record_slots().len()
    }

    #[must_use]
    pub const fn return_type(&self) -> &ReturnType { &self.return_type }

    #[must_use]
    pub const fn is_variadic(&self) -> bool { self.variadic }
}

/// Lowers a type of kind star using the supplied concrete substitution.
pub async fn lower_type(
    engine: &TrackedEngine,
    ty: &Interned<Ty>,
    substitution: &Subst,
) -> Interned<MonoType> {
    let ty = engine.monomorphize_type(ty, substitution).await;
    lower_concrete_type(engine, ty.by_ref()).await
}

async fn lower_concrete_type(engine: &TrackedEngine, ty: ConcreteTyRef<'_>) -> Interned<MonoType> {
    ty.with_witness_async(async |witness| {
        let (value, witness) = witness.into_parts();

        match value.as_ref() {
            Ty::Application(application) => match application.view() {
                ApplicationView::Primitive(primitive) => {
                    engine.intern(MonoType::from_primitive(primitive))
                }

                // No value of `!` exists, so it takes no storage.
                ApplicationView::Never => MonoType::new_unit(engine),

                ApplicationView::Closure(closure) => {
                    let body = MonoBodyInstance::from_closure(engine, closure).await;
                    let environment = MonoEnvironmentInstance::of_body(&body, engine)
                        .await
                        .expect("a closure body has an environment");
                    engine.intern(MonoType::Aggregate(AggregateType::Environment(environment)))
                }

                ApplicationView::Tuple(tuple) => {
                    let args = witness.part(tuple.args());
                    let mut fields = Vec::with_capacity(args.len());
                    for arg in args.iter() {
                        fields.push(Box::pin(lower_concrete_type(engine, arg)).await);
                    }
                    let fields = engine.intern_unsized(fields);
                    engine.intern(MonoType::Aggregate(AggregateType::Tuple(Tuple::new(fields))))
                }

                ApplicationView::Pointer(pointer) => {
                    let target = witness.part(pointer.pointee());
                    let pointee_type = Box::pin(lower_concrete_type(engine, target)).await;
                    MonoType::new_pointer(
                        pointee_type,
                        lower_mutability(pointer.mutability()),
                        engine,
                    )
                }
                // A reference is spelled as a raw pointer, but is never null.
                ApplicationView::Reference(reference) => {
                    let target = witness.part(reference.pointee());
                    let pointee_type = Box::pin(lower_concrete_type(engine, target)).await;
                    MonoType::new_non_null_pointer(
                        pointee_type,
                        lower_mutability(reference.mutability()),
                        engine,
                    )
                }
                ApplicationView::Struct(struct_view) => {
                    let substitution = struct_view.create_refined_subst(witness, engine).await;
                    let instance = MonoStructInstance::new(struct_view.symbol_id(), substitution);
                    engine.intern(MonoType::Aggregate(AggregateType::Struct(instance)))
                }
                ApplicationView::InstanceAssociated(_) => {
                    panic!("unresolved associated type reached code generation")
                }
                ApplicationView::DefCoroutine(_) | ApplicationView::ClosureCoroutine(_) => {
                    let instance = MonoCoroutineInstance::from_type(ty, engine).await;
                    engine.intern(MonoType::Aggregate(AggregateType::CoroutineFrame(instance)))
                }
                // Only the coroutine of a declared instance's method or of a
                // closure has a body to suspend, and both have reduced by now.
                ApplicationView::TraitDefCoroutine(_) => {
                    panic!("a coroutine without a body to suspend reached MonoIR")
                }
                ApplicationView::Enum(enum_view) => {
                    let substitution = enum_view.create_refined_subst(witness, engine).await;
                    let instance = MonoEnumInstance::new(enum_view.symbol_id(), substitution);
                    engine.intern(MonoType::Aggregate(AggregateType::Enum(instance)))
                }
                ApplicationView::NoOpDropInstance(_)
                | ApplicationView::TupleDropInstance(_)
                | ApplicationView::ClosureDropInstance(_)
                | ApplicationView::ContinuationDefInstance(_)
                | ApplicationView::CoroutineInstance(_)
                | ApplicationView::CoroutineDropInstance(_)
                | ApplicationView::GeneratedAdtDropInstance(_)
                | ApplicationView::Instance(_)
                | ApplicationView::DefInstance(_) => {
                    panic!("compiler-internal invariant violation: instance used as a value type")
                }
                ApplicationView::Error => {
                    panic!("compiler-internal invariant violation: error type reached MonoIR")
                }
            },
            Ty::Inference(_) | Ty::PolyVar(_) | Ty::SelfInstance(_) => {
                panic!(
                    "compiler-internal invariant violation: non-concrete type reached MonoIR: \
                     {ty:?}"
                )
            }
            Ty::EffectRow(_) => {
                panic!("compiler-internal invariant violation: effect row used as a value type")
            }
            Ty::Lifetime(_) => {
                panic!("compiler-internal invariant violation: lifetime used as a value type")
            }
        }
    })
    .await
}

/// Substitutes into `ty`; smart constructors leave it in normal form.
#[extend]
pub async fn monomorphize_type(
    self: &TrackedEngine,
    ty: &Interned<Ty>,
    substitution: &Subst,
) -> ConcreteTy {
    let ty = ty.apply_subst_or_clone(substitution, self).await;
    concretize(ty, self).await
}

/// Lowers a concrete, closed effect row using the supplied substitution.
pub async fn lower_effects(
    engine: &TrackedEngine,
    effect: &Interned<Ty>,
    substitution: &Subst,
) -> Vec<MonoEffectInstance> {
    let effect = engine.monomorphize_type(effect, substitution).await;
    lower_concrete_effects(engine, &effect).await
}

async fn lower_concrete_effects(
    engine: &TrackedEngine,
    effect: &ConcreteTy,
) -> Vec<MonoEffectInstance> {
    let Ty::EffectRow(row) = effect.as_ref() else {
        panic!("compiler-internal invariant violation: function effect is not an effect row")
    };

    let mut effects = Vec::new();
    for (generator, guard) in row.entries() {
        let Some(label) = generator.as_label() else {
            panic!(
                "compiler-internal invariant violation: open effect row reached MonoIR: \
                 {generator:?}"
            )
        };
        // normalizing a concrete row decides every exclusion
        assert!(
            guard.is_empty(),
            "compiler-internal invariant violation: undecided guard reached MonoIR: {guard:?}"
        );

        effects.push(lower_label(engine, label).await);
    }

    effects.sort();
    effects.dedup();
    effects
}

async fn lower_label(engine: &TrackedEngine, label: &EffectLabel) -> MonoEffectInstance {
    let substitution =
        engine.build_subst_from_args(label.effect_symbol_id(), label.arguments()).await;
    MonoEffectInstance::new(label.effect_symbol_id(), substitution, engine).await
}

#[extend]
pub async fn instantiate_effect(
    self: &TrackedEngine,
    effect_id: GlobalSymbolID,
    substitution: &Subst,
    owner_substitution: &Subst,
) -> MonoEffectInstance {
    let mut substitution = substitution.clone();
    substitution.apply_mut_subst(owner_substitution, self).await;
    MonoEffectInstance::new(effect_id, substitution, self).await
}

const fn lower_mutability(mutability: Mutability) -> PointerMutability {
    match mutability {
        Mutability::Immutable => PointerMutability::Const,
        Mutability::Mutable => PointerMutability::Mut,
    }
}
