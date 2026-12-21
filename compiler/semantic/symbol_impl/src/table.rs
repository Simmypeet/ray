use std::{collections::hash_map::Entry, path::Path, sync::Arc};

use bon::Builder;
use linkme::distributed_slice;
use qbice::{
    Decode, Encode, Identifiable, Query, StableHash, executor, program::Registration,
    storage::intern::Interned,
};
use rayc_extend::extend;
use rayc_hash::FxHashMap;
use rayc_lexical::tree::RelativeSpan;
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_source_file::{LocalSourceID, SOURCE_FILE_EXTENSION, SourceElement, get_stable_path_id};
use rayc_symbol::{
    GlobalSymbolID, SymbolID,
    accessibility::{Accessibility, DeclaredAccessibility},
    calculate_implements_id, calculate_qualified_name_id, get_target_root_module_id,
    member::{Insertion, Member},
    symbol_kind::SymbolKind,
};
use rayc_syntax::{
    access_modifier::AccessModifier,
    def::{ParameterList, ReturnType},
    effect_row::EffectRowAnnotation,
    given::GivenParameterList,
    import::Import,
    kind::KindAscription,
    module::ModuleContent,
    path::Path as SyntaxPath,
    statement::Block,
    r#struct::StructBody,
    r#type::Type,
    type_parameter::TypeParameterList,
    where_clause::WhereClause,
};
use rayc_target::{TargetID, get_target_name, get_target_root_file_path};

use crate::diagnostic::{Diagnostic, ItemRedefinition, SourceFileLoadFail};

type Map<V> = FxHashMap<SymbolID, V>;

#[derive(Debug, Builder)]
#[allow(clippy::option_option)]
pub struct Infos {
    name: Interned<str>,
    span: Option<RelativeSpan>,

    /// The span of the whole definition of the symbol.
    definition_span: Option<RelativeSpan>,

    symbol_kind: SymbolKind,
    accessibility: DeclaredAccessibility,
    parameter_list: Option<Option<ParameterList>>,
    return_type: Option<Option<ReturnType>>,
    effect_row: Option<Option<EffectRowAnnotation>>,
    member: Option<MemberBuilder>,
    def_body: Option<Option<Block>>,
    struct_body: Option<Option<StructBody>>,
    linear_type: Option<bool>,
    variadic: Option<bool>,
    unsafe_def: Option<bool>,
    type_parameters: Option<Option<TypeParameterList>>,
    where_clause: Option<Option<WhereClause>>,
    instance_trait: Option<Option<SyntaxPath>>,
    negative_marker_implementation: Option<bool>,
    marker_implementation_marker: Option<Option<SyntaxPath>>,
    marker_implementation_type: Option<Option<Type>>,
    impl_type: Option<Option<Type>>,
    type_definition: Option<Option<Type>>,
    kind_ascription: Option<Option<KindAscription>>,
    variant_payload: Option<Option<Type>>,
    linear_eff: Option<bool>,

    /// The imports written at the top of a module.
    imports: Option<Vec<Import>>,
}

#[derive(Debug, Default, StableHash, Encode, Decode)]
struct SyntaxTable {
    parameter_lists: Map<Option<ParameterList>>,
    return_types: Map<Option<ReturnType>>,
    effect_rows: Map<Option<EffectRowAnnotation>>,
    def_bodies: Map<Option<Block>>,
    struct_bodies: Map<Option<StructBody>>,
    linear_types: Map<bool>,
    variadic_defs: Map<bool>,
    unsafe_defs: Map<bool>,
    linear_effs: Map<bool>,
    type_parameters: Map<Option<TypeParameterList>>,
    given_parameter_lists: Map<Option<GivenParameterList>>,
    where_clauses: Map<Option<WhereClause>>,
    instance_traits: Map<Option<SyntaxPath>>,
    negative_marker_implementations: Map<bool>,
    marker_implementation_markers: Map<Option<SyntaxPath>>,
    marker_implementation_types: Map<Option<Type>>,
    impl_types: Map<Option<Type>>,
    type_definitions: Map<Option<Type>>,
    kind_ascriptions: Map<Option<KindAscription>>,
    variant_payloads: Map<Option<Type>>,
    /// The variants of each enum, in declaration order.
    enum_variants: Map<Interned<[SymbolID]>>,
    imports: Map<Interned<[Import]>>,
}

/// Stores the information of the symbols declared in a single source file. It
/// maps the symbol ID to its related information.
///
/// A file module is declared in one file and defines its members in another:
/// its information and members are stored in the table of its own file, which
/// the table of the declaring file links to.
#[derive(Debug, Default, StableHash, Encode, Decode)]
pub struct Table {
    symbol_kinds: Map<SymbolKind>,
    members: Map<Interned<Member>>,
    parents: Map<Option<SymbolID>>,
    spans: Map<Option<RelativeSpan>>,
    definition_spans: Map<Option<RelativeSpan>>,
    names: Map<Interned<str>>,
    accessibilities: Map<DeclaredAccessibility>,

    syntaxes: SyntaxTable,

    /// The ID of the source file of this table, or `None` if the file could
    /// not be loaded.
    source_id: Option<LocalSourceID>,

    /// The tables of the file modules declared in this file, in declaration
    /// order.
    next_tables: Vec<Interned<TableKey>>,

    diagnostics: Vec<Diagnostic>,
}

impl Table {
    #[must_use]
    pub fn diagnostics(&self) -> &[Diagnostic] { &self.diagnostics }

    pub(crate) fn push_diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }
}

#[derive(Debug, Default)]
pub struct MemberBuilder {
    current_id: GlobalSymbolID,
    current_qualified_name: Vec<Interned<str>>,

    /// The closest module enclosing the members, which is the symbol itself
    /// when it is a module.
    module_id: SymbolID,

    member: Member,
    occurrences: FxHashMap<Interned<str>, usize>,

    redef_errors: Vec<ItemRedefinition>,
}

impl MemberBuilder {
    #[must_use]
    pub fn new(current_id: GlobalSymbolID, current_qualified_name: Vec<Interned<str>>) -> Self {
        Self {
            current_id,
            current_qualified_name,
            module_id: current_id.id,
            member: Member::default(),
            occurrences: FxHashMap::default(),
            redef_errors: Vec::new(),
        }
    }

    /// Checks whether a member with the given name has already been
    /// registered.
    #[must_use]
    pub(crate) fn has_member(&self, name: &str) -> bool { self.member.get_by_name(name).is_some() }

    /// Declares a member named `name` at `span` and returns its ID, without
    /// storing any of its information.
    ///
    /// A member with an already declared name is still given a distinct ID,
    /// and the redefinition is reported.
    pub(crate) async fn declare(
        &mut self,
        name: Interned<str>,
        span: RelativeSpan,
        engine: &TrackedEngine,
    ) -> GlobalSymbolID {
        // retrieves the occurrence count of the member name. normally,
        // this `count` should be 0 if no redefinition has been encountered.
        let count = match self.occurrences.entry(name.clone()) {
            Entry::Occupied(mut occupied_entry) => {
                let result = *occupied_entry.get();
                *occupied_entry.get_mut() += 1;
                result + 1
            }
            Entry::Vacant(vacant_entry) => {
                vacant_entry.insert(0);
                0
            }
        };

        // generating the symbol ID for the member
        let id = engine
            .calculate_qualified_name_id(
                self.current_qualified_name.iter().map(|x| &**x).chain(std::iter::once(&*name)),
                self.current_id.target_id,
                Some(self.current_id.id),
                count,
            )
            .await;

        match self.member.insert(name, id) {
            // cool
            Insertion::Inserted => {}

            // a redefinition has been encountered
            Insertion::Conflicted(symbol_id) => {
                self.redef_errors.push(
                    ItemRedefinition::builder()
                        .existing_id(self.current_id.target_id.make_global(symbol_id))
                        .redefinition_span(span)
                        .in_id(self.current_id)
                        .build(),
                );
            }
        }

        self.current_id.target_id.make_global(id)
    }

    /// Creates the builder of the members of `current_id`, a member named
    /// `name` that is not a module.
    #[must_use]
    pub(crate) fn child(&self, current_id: GlobalSymbolID, name: Interned<str>) -> Self {
        Self { module_id: self.module_id, ..self.child_module(current_id, name) }
    }

    /// Creates the builder of the members of the module `current_id`, a
    /// member named `name`.
    #[must_use]
    pub(crate) fn child_module(&self, current_id: GlobalSymbolID, name: Interned<str>) -> Self {
        let mut qualified_name = self.current_qualified_name.clone();
        qualified_name.push(name);
        Self::new(current_id, qualified_name)
    }

    /// Returns the accessibility of a member declared with the given access
    /// modifier.
    ///
    /// Like in Rust, a member without an access modifier is accessible only
    /// within the closest module enclosing it.
    #[must_use]
    pub(crate) const fn accessibility(
        &self,
        access_modifier: Option<&AccessModifier>,
    ) -> Accessibility {
        match access_modifier {
            Some(AccessModifier::Public(_)) => Accessibility::Public,
            None => Accessibility::Scoped(self.current_id.target_id.make_global(self.module_id)),
        }
    }
}

/// The getters of the information of a symbol give `None` for a symbol that
/// is not in the table: the projections of the table read them, and must
/// not panic.
#[allow(clippy::option_option)]
impl Table {
    #[must_use]
    pub fn new() -> Self { Self::default() }

    #[must_use]
    pub fn get_members(&self, symbol_id: SymbolID) -> Option<Interned<Member>> {
        self.members.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_symbol_kind(&self, symbol_id: SymbolID) -> Option<SymbolKind> {
        self.symbol_kinds.get(&symbol_id).copied()
    }

    #[must_use]
    pub fn get_span(&self, symbol_id: SymbolID) -> Option<Option<RelativeSpan>> {
        self.spans.get(&symbol_id).copied()
    }

    #[must_use]
    pub fn get_definition_span(&self, symbol_id: SymbolID) -> Option<Option<RelativeSpan>> {
        self.definition_spans.get(&symbol_id).copied()
    }

    #[must_use]
    pub fn get_name(&self, symbol_id: SymbolID) -> Option<Interned<str>> {
        self.names.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_declared_accessibility(&self, symbol_id: SymbolID) -> Option<DeclaredAccessibility> {
        self.accessibilities.get(&symbol_id).copied()
    }

    #[must_use]
    pub fn get_parent(&self, symbol_id: SymbolID) -> Option<Option<SymbolID>> {
        self.parents.get(&symbol_id).copied()
    }

    #[must_use]
    pub fn get_parameter_list_syntax(&self, symbol_id: SymbolID) -> Option<Option<ParameterList>> {
        self.syntaxes.parameter_lists.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_return_type_syntax(&self, symbol_id: SymbolID) -> Option<Option<ReturnType>> {
        self.syntaxes.return_types.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_effect_row_syntax(
        &self,
        symbol_id: SymbolID,
    ) -> Option<Option<EffectRowAnnotation>> {
        self.syntaxes.effect_rows.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_def_body_syntax(&self, symbol_id: SymbolID) -> Option<Option<Block>> {
        self.syntaxes.def_bodies.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_struct_body_syntax(&self, symbol_id: SymbolID) -> Option<Option<StructBody>> {
        self.syntaxes.struct_bodies.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn is_linear_type(&self, symbol_id: SymbolID) -> Option<bool> {
        self.syntaxes.linear_types.get(&symbol_id).copied()
    }

    #[must_use]
    pub fn is_linear_effect(&self, symbol_id: SymbolID) -> Option<bool> {
        self.syntaxes.linear_effs.get(&symbol_id).copied()
    }

    /// The variants of the enum `symbol_id`, in declaration order.
    #[must_use]
    pub fn get_enum_variants(&self, symbol_id: SymbolID) -> Option<Interned<[SymbolID]>> {
        self.syntaxes.enum_variants.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn is_variadic_def(&self, symbol_id: SymbolID) -> Option<bool> {
        self.syntaxes.variadic_defs.get(&symbol_id).copied()
    }

    #[must_use]
    pub fn get_unsafeness(&self, symbol_id: SymbolID) -> Option<bool> {
        self.syntaxes.unsafe_defs.get(&symbol_id).copied()
    }

    #[must_use]
    pub fn get_type_parameter_list_syntax(
        &self,
        symbol_id: SymbolID,
    ) -> Option<Option<TypeParameterList>> {
        self.syntaxes.type_parameters.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_given_parameter_list_syntax(
        &self,
        symbol_id: SymbolID,
    ) -> Option<Option<GivenParameterList>> {
        self.syntaxes.given_parameter_lists.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_where_clause_syntax(&self, symbol_id: SymbolID) -> Option<Option<WhereClause>> {
        self.syntaxes.where_clauses.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_instance_trait_syntax(&self, symbol_id: SymbolID) -> Option<Option<SyntaxPath>> {
        self.syntaxes.instance_traits.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_marker_implementation_marker_syntax(
        &self,
        symbol_id: SymbolID,
    ) -> Option<Option<SyntaxPath>> {
        self.syntaxes.marker_implementation_markers.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn is_negative_marker_implementation(&self, symbol_id: SymbolID) -> Option<bool> {
        self.syntaxes.negative_marker_implementations.get(&symbol_id).copied()
    }

    #[must_use]
    pub fn get_marker_implementation_type_syntax(
        &self,
        symbol_id: SymbolID,
    ) -> Option<Option<Type>> {
        self.syntaxes.marker_implementation_types.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_impl_type_syntax(&self, symbol_id: SymbolID) -> Option<Option<Type>> {
        self.syntaxes.impl_types.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_type_definition_syntax(&self, symbol_id: SymbolID) -> Option<Option<Type>> {
        self.syntaxes.type_definitions.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_kind_ascription_syntax(
        &self,
        symbol_id: SymbolID,
    ) -> Option<Option<KindAscription>> {
        self.syntaxes.kind_ascriptions.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_variant_payload_syntax(&self, symbol_id: SymbolID) -> Option<Option<Type>> {
        self.syntaxes.variant_payloads.get(&symbol_id).cloned()
    }

    #[must_use]
    pub fn get_imports_syntax(&self, symbol_id: SymbolID) -> Option<Interned<[Import]>> {
        self.syntaxes.imports.get(&symbol_id).cloned()
    }

    /// Records the table of a file module declared in this file, which stores
    /// the information of the module.
    pub(crate) fn push_next_table(&mut self, table_key: Interned<TableKey>) {
        self.next_tables.push(table_key);
    }

    /// Loads the module content of the source file of `key`.
    ///
    /// Loading failures are reported as diagnostics, pointing at the
    /// declaration of the file module when the file belongs to one.
    async fn load_source_file(
        &mut self,
        key: &TableKey,
        engine: &TrackedEngine,
    ) -> Option<ModuleContent> {
        let report_failure = |table: &mut Self, error_message: String| {
            table.diagnostics.push(Diagnostic::SourceFileLoadFail(SourceFileLoadFail {
                error_message,
                path: key.path.clone(),
                submodule_span: key.declaration.map(|declaration| declaration.span),
            }));
        };

        // read the file first so that a missing or unreadable file is reported
        // with its IO error
        if let Err(error) = engine
            .query(&rayc_source_file::Key { path: key.path.clone(), target_id: key.target_id })
            .await
        {
            report_failure(self, error.to_string());
            return None;
        }

        // the token tree requires the file to have a stable ID, which fails
        // when the file lies outside of the target directory
        match engine.get_stable_path_id(key.path.clone(), key.target_id).await {
            Ok(source_id) => self.source_id = Some(source_id),
            Err(error) => {
                report_failure(self, error.to_string());
                return None;
            }
        }

        engine
            .query(&rayc_syntax::Key { path: key.path.clone(), target_id: key.target_id })
            .await
            .expect("the source file has been loaded successfully")
            .0
    }

    /// Inserts the module whose members the file of `key` defines, with the
    /// span of the contents of the file as its definition, if it was loaded.
    fn insert_module(
        &mut self,
        key: &TableKey,
        member: MemberBuilder,
        imports: Vec<Import>,
        definition_span: Option<RelativeSpan>,
        engine: &TrackedEngine,
    ) {
        self.insert_info(
            key.module_id,
            key.declaration.map(|declaration| declaration.parent_id),
            Infos::builder()
                .symbol_kind(SymbolKind::Module)
                .accessibility(DeclaredAccessibility::Declared(
                    key.declaration
                        .map_or(Accessibility::Public, |declaration| declaration.accessibility),
                ))
                .name(key.qualified_name.last().expect("a module has a name").clone())
                .maybe_span(key.declaration.map(|declaration| declaration.span))
                .maybe_definition_span(definition_span)
                .member(member)
                .imports(imports)
                .build(),
            engine,
        );
    }

    fn insert_info(
        &mut self,
        symbol_id: SymbolID,
        parent: Option<SymbolID>,
        info: Infos,
        engine: &TrackedEngine,
    ) {
        self.spans.insert(symbol_id, info.span);
        self.definition_spans.insert(symbol_id, info.definition_span);
        self.names.insert(symbol_id, info.name);
        self.parents.insert(symbol_id, parent);
        self.symbol_kinds.insert(symbol_id, info.symbol_kind);
        self.accessibilities.insert(symbol_id, info.accessibility);

        if let Some(parameter_list) = info.parameter_list {
            self.syntaxes.parameter_lists.insert(symbol_id, parameter_list);
        }

        if let Some(return_type) = info.return_type {
            self.syntaxes.return_types.insert(symbol_id, return_type);
        }

        if let Some(effect_row) = info.effect_row {
            self.syntaxes.effect_rows.insert(symbol_id, effect_row);
        }

        if let Some(def_body) = info.def_body {
            self.syntaxes.def_bodies.insert(symbol_id, def_body);
        }

        if let Some(struct_body) = info.struct_body {
            self.syntaxes.struct_bodies.insert(symbol_id, struct_body);
        }

        if let Some(linear) = info.linear_type {
            self.syntaxes.linear_types.insert(symbol_id, linear);
        }

        if let Some(variadic) = info.variadic {
            self.syntaxes.variadic_defs.insert(symbol_id, variadic);
        }

        if let Some(unsafe_def) = info.unsafe_def {
            self.syntaxes.unsafe_defs.insert(symbol_id, unsafe_def);
        }

        if let Some(type_parameters) = info.type_parameters {
            let given_parameter_list =
                type_parameters.as_ref().and_then(TypeParameterList::given_parameter_list);
            self.syntaxes.given_parameter_lists.insert(symbol_id, given_parameter_list);
            self.syntaxes.type_parameters.insert(symbol_id, type_parameters);
        }

        if let Some(where_clause) = info.where_clause {
            self.syntaxes.where_clauses.insert(symbol_id, where_clause);
        }

        if let Some(instance_trait) = info.instance_trait {
            self.syntaxes.instance_traits.insert(symbol_id, instance_trait);
        }

        if let Some(negative) = info.negative_marker_implementation {
            self.syntaxes.negative_marker_implementations.insert(symbol_id, negative);
        }

        if let Some(marker) = info.marker_implementation_marker {
            self.syntaxes.marker_implementation_markers.insert(symbol_id, marker);
        }

        if let Some(implementor) = info.marker_implementation_type {
            self.syntaxes.marker_implementation_types.insert(symbol_id, implementor);
        }

        if let Some(self_type) = info.impl_type {
            self.syntaxes.impl_types.insert(symbol_id, self_type);
        }

        if let Some(type_definition) = info.type_definition {
            self.syntaxes.type_definitions.insert(symbol_id, type_definition);
        }

        if let Some(kind_ascription) = info.kind_ascription {
            self.syntaxes.kind_ascriptions.insert(symbol_id, kind_ascription);
        }

        if let Some(variant_payload) = info.variant_payload {
            self.syntaxes.variant_payloads.insert(symbol_id, variant_payload);
        }

        if let Some(imports) = info.imports {
            self.syntaxes.imports.insert(symbol_id, engine.intern_unsized(imports));
        }

        if let Some(linear_def) = info.linear_eff {
            self.syntaxes.linear_effs.insert(symbol_id, linear_def);
        }

        if let Some(member) = info.member {
            self.members.insert(symbol_id, engine.intern(member.member));
            self.diagnostics
                .extend(member.redef_errors.into_iter().map(Diagnostic::ItemRedefinition));
        }
    }

    pub async fn insert_symbol(
        &mut self,
        member_builder: &mut MemberBuilder,
        info: Infos,
        engine: &TrackedEngine,
    ) -> GlobalSymbolID {
        let id = member_builder
            .declare(info.name.clone(), info.span.expect("should have a span"), engine)
            .await;

        // finally, insert the symbol information into the table
        self.insert_info(id.id, Some(member_builder.current_id.id), info, engine);

        id
    }

    pub async fn insert_unnamed_symbol(
        &mut self,
        member_builder: &mut MemberBuilder,
        info: Infos,
        engine: &TrackedEngine,
    ) -> GlobalSymbolID {
        let span = info.span.expect("an unnamed symbol should have a span");
        let id = engine.calculate_implements_id(&span, member_builder.current_id.target_id).await;

        member_builder.member.insert_unnamed(id);
        self.insert_info(id, Some(member_builder.current_id.id), info, engine);

        member_builder.current_id.target_id.make_global(id)
    }

    pub fn insert_symbol_members(
        &mut self,
        symbol_id: SymbolID,
        member: MemberBuilder,
        engine: &TrackedEngine,
    ) {
        self.members.insert(symbol_id, engine.intern(member.member));
        self.diagnostics.extend(member.redef_errors.into_iter().map(Diagnostic::ItemRedefinition));
    }

    /// Stores the variants of the enum `symbol_id`, in declaration order.
    pub(crate) fn insert_enum_variants(
        &mut self,
        symbol_id: SymbolID,
        variants: Vec<SymbolID>,
        engine: &TrackedEngine,
    ) {
        self.syntaxes.enum_variants.insert(symbol_id, engine.intern_unsized(variants));
    }

    /// Stores the imports of the module `symbol_id`.
    pub(crate) fn insert_symbol_imports(
        &mut self,
        symbol_id: SymbolID,
        imports: Vec<Import>,
        engine: &TrackedEngine,
    ) {
        self.syntaxes.imports.insert(symbol_id, engine.intern_unsized(imports));
    }
}

/// What the index of a target and the symbols of a target by kind need from
/// the table of a source file: the symbols it stores, without their syntax,
/// which changes with any edit to the file, even inside a function body.
#[derive(Debug, StableHash, Encode, Decode)]
pub struct TableSummary {
    /// The symbols the table stores, with their kinds.
    symbols: Vec<(SymbolID, SymbolKind)>,

    /// The symbols declared with a parameter list.
    callable_def_ids: Vec<SymbolID>,

    /// The ID of the source file of the table, or `None` if the file could
    /// not be loaded.
    source_id: Option<LocalSourceID>,

    /// The tables of the file modules declared in the file, in declaration
    /// order.
    next_tables: Vec<Interned<TableKey>>,
}

impl Table {
    /// Summarizes the symbols this table stores.
    #[must_use]
    pub fn summary(&self) -> TableSummary {
        TableSummary {
            symbols: self.symbol_kinds.iter().map(|(id, kind)| (*id, *kind)).collect(),
            callable_def_ids: self.syntaxes.parameter_lists.keys().copied().collect(),
            source_id: self.source_id,
            next_tables: self.next_tables.clone(),
        }
    }
}

impl TableSummary {
    pub fn all_symbol_ids(&self) -> impl Iterator<Item = SymbolID> + '_ {
        self.symbols.iter().map(|(id, _)| *id)
    }

    /// Returns the IDs of the symbols of the given kind declared in this
    /// file.
    pub fn symbol_ids_of_kind(&self, kind: SymbolKind) -> impl Iterator<Item = SymbolID> + '_ {
        self.symbols
            .iter()
            .filter_map(move |(id, symbol_kind)| (*symbol_kind == kind).then_some(*id))
    }

    pub fn all_adt_ids(&self) -> impl Iterator<Item = SymbolID> + '_ {
        self.symbols.iter().filter_map(|(id, kind)| kind.is_adt().then_some(*id))
    }

    pub fn all_def_with_body_ids(&self) -> impl Iterator<Item = SymbolID> + '_ {
        self.symbols.iter().filter_map(|(id, kind)| kind.has_def_body().then_some(*id))
    }

    pub fn all_callable_def_ids(&self) -> impl Iterator<Item = SymbolID> + '_ {
        self.callable_def_ids.iter().copied()
    }

    /// Returns the ID of the source file of the table, or `None` if the file
    /// could not be loaded.
    #[must_use]
    pub const fn source_id(&self) -> Option<LocalSourceID> { self.source_id }

    /// Returns the keys of the tables of the file modules declared in the
    /// file.
    #[must_use]
    pub fn next_tables(&self) -> impl DoubleEndedIterator<Item = &Interned<TableKey>> {
        self.next_tables.iter()
    }
}

/// Identifies the table of a single source file: the root file of a target or
/// the file of a file module.
///
/// The key carries everything needed to build the table from its file alone,
/// so that the table of a file module does not depend on the table of the
/// file declaring the module. It is reused when the declaring file changes,
/// unless the edit moves the span of the module's declaration, which the key
/// carries.
///
/// It is always passed around interned, as cloning an [`Interned`] key bumps
/// a single reference count rather than one per field.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Identifiable)]
pub struct TableKey {
    target_id: TargetID,

    /// The path of the source file.
    path: Interned<Path>,

    /// The directory owned by the module, where its file modules are looked
    /// up.
    directory: Interned<Path>,

    /// The module whose members the file defines.
    module_id: SymbolID,

    /// The qualified name of the module, starting with the target name.
    qualified_name: Interned<[Interned<str>]>,

    /// Where the module is declared, or `None` for the root module of the
    /// target, which is not declared anywhere.
    declaration: Option<ModuleDeclaration>,
}

/// The declaration `module name` of a file module in another file.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    StableHash,
    Encode,
    Decode,
    Identifiable,
)]
struct ModuleDeclaration {
    /// The module in which the file module is declared.
    parent_id: SymbolID,

    /// The span of the name of the file module in its declaration.
    span: RelativeSpan,

    /// The accessibility the file module is declared with.
    accessibility: Accessibility,
}

impl TableKey {
    /// Creates the key of the table of the root file of the given target.
    ///
    /// Like in Rust, the root module owns the directory containing the root
    /// file.
    pub(crate) async fn new_target_root(target_id: TargetID, engine: &TrackedEngine) -> Self {
        let path = engine.get_target_root_file_path(target_id).await;
        let directory =
            engine.intern_unsized(path.parent().unwrap_or_else(|| Path::new("")).to_path_buf());

        Self {
            target_id,
            path,
            directory,
            module_id: engine.get_target_root_module_id(target_id).await,
            qualified_name: engine.intern_unsized(vec![engine.get_target_name(target_id).await]),
            declaration: None,
        }
    }

    /// Creates the key of the table of the file module `module_id`, declared
    /// as `name` at `span` with `accessibility` in the module of `parent`,
    /// which owns the directory `directory`.
    ///
    /// Like in Rust, the file module `name` declared in a module owning the
    /// directory `dir` is loaded from `dir/name.ray` and owns the directory
    /// `dir/name`.
    pub(crate) fn new_file_module(
        parent: &MemberBuilder,
        module_id: SymbolID,
        name: &Interned<str>,
        span: RelativeSpan,
        accessibility: Accessibility,
        directory: &Path,
        engine: &TrackedEngine,
    ) -> Self {
        let mut qualified_name = parent.current_qualified_name.clone();
        qualified_name.push(name.clone());

        Self {
            target_id: parent.current_id.target_id,
            path: engine.intern_unsized(
                directory.join(format!("{}.{SOURCE_FILE_EXTENSION}", name.as_ref())),
            ),
            directory: engine.intern_unsized(directory.join(name.as_ref())),
            module_id,
            qualified_name: engine.intern_unsized(qualified_name),
            declaration: Some(ModuleDeclaration {
                parent_id: parent.current_id.id,
                span,
                accessibility,
            }),
        }
    }

    /// Returns the target the file belongs to.
    #[must_use]
    pub const fn target_id(&self) -> TargetID { self.target_id }

    /// Returns the path of the source file.
    #[must_use]
    pub const fn path(&self) -> &Interned<Path> { &self.path }

    /// Returns the module whose members the file defines.
    #[must_use]
    pub const fn module_id(&self) -> SymbolID { self.module_id }
}

/// A query for the [`Table`] of the source file identified by a [`TableKey`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query)]
#[value(Arc<Table>)]
struct Key {
    table_key: Interned<TableKey>,
}

/// Returns the table of the source file identified by `table_key`.
#[extend]
pub async fn get_table(self: &TrackedEngine, table_key: &Interned<TableKey>) -> Arc<Table> {
    self.query(&Key { table_key: table_key.clone() }).await
}

#[executor(config = Config, style = qbice::ExecutionStyle::Firewall)]
async fn table_executor(Key { table_key: key }: &Key, engine: &TrackedEngine) -> Arc<Table> {
    let mut table = Table::default();
    let mut member =
        MemberBuilder::new(key.target_id.make_global(key.module_id), key.qualified_name.to_vec());

    // register the members the file defines for its module
    let module_content = table.load_source_file(key, engine).await;
    let mut imports = Vec::new();
    if let Some(module_content) = &module_content {
        table
            .register_module_members(&mut member, module_content.members(), &key.directory, engine)
            .await;
        imports.extend(module_content.imports());
    }

    // a file module is declared in another file, but its information is
    // stored here, alongside its members
    let definition_span = module_content.as_ref().map(SourceElement::span);
    table.insert_module(key, member, imports, definition_span, engine);

    Arc::new(table)
}

#[distributed_slice(RAY_PROGRAM)]
static TABLE_EXECUTOR: Registration<Config> = Registration::new::<Key, TableExecutor>();
