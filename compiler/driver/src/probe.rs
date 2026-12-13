//! Finds the symbol a probe reads and runs it; see [`rayc_probe`].

use std::{fmt, ops::Range, path::Path};

use rayc_hash::FxHashSet;
use rayc_probe::{Probe, Value};
use rayc_symbol::{
    GlobalSymbolID, get_target_root_module_id,
    member::{get_member_by_name, try_get_members},
    name::get_qualified_name,
    source_map::to_absolute_span,
    span::get_span,
    symbol_kind::get_symbol_kind,
};
use rayc_target::TargetID;

use crate::Session;

/// Names the symbol a probe reads.
#[derive(Debug, Clone)]
pub enum ProbeTarget<'a> {
    /// A qualified name, such as `main.Cell`.
    Path(&'a str),

    /// The symbol whose name lies in `range`, byte offsets into the file at
    /// `path`.
    Name { path: &'a Path, range: Range<usize> },
}

/// Why a probe couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeError {
    UnknownProbe(String),
    NoSymbol,

    /// More than one symbol's name lies in the range; their qualified names.
    Ambiguous(Vec<String>),

    NotApplicable {
        probe: &'static str,
        symbol: String,
        kind: &'static str,
    },
}

impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownProbe(name) => {
                let known: Vec<_> = Probe::all().map(Probe::name).collect();
                write!(f, "no probe is named `{name}`; the probes are {}", known.join(", "))
            }
            Self::NoSymbol => f.write_str("no symbol is declared there"),
            Self::Ambiguous(symbols) => {
                write!(f, "more than one symbol is declared there: {}", symbols.join(", "))
            }
            Self::NotApplicable { probe, symbol, kind } => {
                write!(f, "`{probe}` does not apply to `{symbol}`, a {kind}")
            }
        }
    }
}

impl std::error::Error for ProbeError {}

impl Session {
    pub async fn probe(&self, target: ProbeTarget<'_>, name: &str) -> Result<Value, ProbeError> {
        let probe = Probe::find(name).ok_or_else(|| ProbeError::UnknownProbe(name.to_owned()))?;
        let symbol_id = match target {
            ProbeTarget::Path(path) => self.symbol_at_path(path).await?,
            ProbeTarget::Name { path, range } => self.symbol_named_in(path, range).await?,
        };

        match probe.read(&self.engine, symbol_id).await {
            Some(value) => Ok(value),
            None => Err(ProbeError::NotApplicable {
                probe: probe.name(),
                symbol: self.engine.get_qualified_name(symbol_id).await,
                kind: self.engine.get_symbol_kind(symbol_id).await.str(),
            }),
        }
    }

    async fn symbol_at_path(&self, path: &str) -> Result<GlobalSymbolID, ProbeError> {
        let mut segments = path.split('.');

        // TODO: We should support probing symbols in other linked targets
        let target_id = match segments.next() {
            Some("core") => TargetID::CORE,
            Some(name) if name == self.invocation.target_name() => self.target_id,
            Some(_) | None => return Err(ProbeError::NoSymbol),
        };

        let root_id = self.engine.get_target_root_module_id(target_id).await;
        let mut symbol_id = target_id.make_global(root_id);
        for segment in segments {
            // TODO: This wouldn't support methods inside the `impl` of
            // struct/enum. We should support probing those too
            symbol_id = self
                .engine
                .get_member_by_name(symbol_id, segment)
                .await
                .ok_or(ProbeError::NoSymbol)?;
        }

        Ok(symbol_id)
    }

    async fn symbol_named_in(
        &self,
        path: &Path,
        range: Range<usize>,
    ) -> Result<GlobalSymbolID, ProbeError> {
        // the files at `path`, compared canonically
        let path = dunce::canonicalize(path).map_err(|_| ProbeError::NoSymbol)?;
        let source_ids: FxHashSet<_> = self
            .source_map()
            .await
            .0
            .into_iter()
            .filter(|(_, file)| dunce::canonicalize(file.path()).is_ok_and(|file| file == path))
            .map(|(source_id, _)| source_id)
            .collect();

        // every symbol of the target whose name lies in the range
        let root_id = self.engine.get_target_root_module_id(self.target_id).await;
        let mut pending = vec![self.target_id.make_global(root_id)];
        let mut found = Vec::new();
        while let Some(symbol_id) = pending.pop() {
            if let Some(span) = self.engine.get_span(symbol_id).await {
                let span = self.engine.to_absolute_span(&span).await;
                if source_ids.contains(&span.source_id)
                    && range.start <= span.start
                    && span.end <= range.end
                {
                    found.push(symbol_id);
                }
            }

            if let Some(members) = self.engine.try_get_members(symbol_id).await {
                pending.extend(members.all_ids().map(|id| symbol_id.target_id.make_global(id)));
            }
        }

        match found.as_slice() {
            [] => Err(ProbeError::NoSymbol),
            [symbol_id] => Ok(*symbol_id),
            symbols => {
                let mut names = Vec::with_capacity(symbols.len());
                for &symbol_id in symbols {
                    names.push(self.engine.get_qualified_name(symbol_id).await);
                }
                names.sort();
                Err(ProbeError::Ambiguous(names))
            }
        }
    }
}
