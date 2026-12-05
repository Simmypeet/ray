//! Resolves and validates executable entry points.

use rayc_diagnostic::{ByteIndex, Codable, Explain, Explanation, Highlight};
use rayc_qbice::TrackedEngine;
use rayc_semantic_element::parameter::get_parameter_map;
use rayc_symbol::{
    GlobalSymbolID, get_target_root_module_id,
    member::get_member_by_name,
    source_map::to_absolute_span,
    span::get_span,
    symbol_kind::{SymbolKind, get_symbol_kind},
};
use rayc_target::TargetID;
use rayc_type::signature::get_return_type;

/// An error encountered while validating an executable entry point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Codable)]
pub(super) enum EntryPointError {
    /// The root module does not contain a member named `main`.
    #[code(missing_entry_point)]
    Missing,

    /// The root member named `main` is not a function definition.
    #[code(entry_point_not_definition)]
    NotDefinition { symbol_id: GlobalSymbolID },

    /// The root `main` definition does not have the required signature.
    #[code(invalid_entry_point_signature)]
    InvalidSignature { symbol_id: GlobalSymbolID },
}

impl Explain for EntryPointError {
    async fn explain(&self, engine: &TrackedEngine) -> Explanation<ByteIndex> {
        match *self {
            Self::Missing => Explanation::builder()
                .message("main function not found; expected def main() -> int32")
                .help_message("add `def main() -> int32` to the root module")
                .build(),
            Self::NotDefinition { symbol_id } => Explanation::builder()
                .message("invalid main entry point; expected a function definition")
                .maybe_primary_highlight(
                    entry_point_highlight(engine, symbol_id, "`main` is declared here").await,
                )
                .help_message("declare the entry point as `def main() -> int32`")
                .build(),
            Self::InvalidSignature { symbol_id } => Explanation::builder()
                .message("invalid main function signature; expected def main() -> int32")
                .maybe_primary_highlight(
                    entry_point_highlight(engine, symbol_id, "invalid entry point signature").await,
                )
                .help_message("change the entry point signature to `def main() -> int32`")
                .build(),
        }
    }
}

/// Resolves and validates the root entry point for the given target.
pub(super) async fn validate_entry_point(
    engine: &TrackedEngine,
    target_id: TargetID,
) -> Result<GlobalSymbolID, EntryPointError> {
    let root_module_id = engine.get_target_root_module_id(target_id).await;
    let root_module_id = target_id.make_global(root_module_id);
    let Some(entry_point_id) = engine.get_member_by_name(root_module_id, "main").await else {
        return Err(EntryPointError::Missing);
    };

    match engine.get_symbol_kind(entry_point_id).await {
        SymbolKind::Def => {}
        SymbolKind::Effect
        | SymbolKind::EffectOperation
        | SymbolKind::Enum
        | SymbolKind::ExternDef
        | SymbolKind::Impl
        | SymbolKind::ImplDef
        | SymbolKind::Instance
        | SymbolKind::InstanceDef
        | SymbolKind::Marker
        | SymbolKind::MarkerImplementation
        | SymbolKind::Module
        | SymbolKind::Struct
        | SymbolKind::Trait
        | SymbolKind::TraitType
        | SymbolKind::InstanceType
        | SymbolKind::TraitDef
        | SymbolKind::Variant => {
            return Err(EntryPointError::NotDefinition { symbol_id: entry_point_id });
        }
    }

    if !engine.get_parameter_map(entry_point_id).await.is_empty() {
        return Err(EntryPointError::InvalidSignature { symbol_id: entry_point_id });
    }

    let return_type = engine.get_return_type(entry_point_id).await;
    if !return_type.is_int32() {
        return Err(EntryPointError::InvalidSignature { symbol_id: entry_point_id });
    }

    Ok(entry_point_id)
}

async fn entry_point_highlight(
    engine: &TrackedEngine,
    symbol_id: GlobalSymbolID,
    message: &str,
) -> Option<Highlight<ByteIndex>> {
    let span = engine.get_span(symbol_id).await?;
    Some(Highlight::new(engine.to_absolute_span(&span).await, Some(message.to_owned())))
}
