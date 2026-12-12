use std::{fmt, future::Future, pin::Pin};

use linkme::distributed_slice;
use rayc_qbice::TrackedEngine;
use rayc_symbol::GlobalSymbolID;
use serde::{Serialize, Serializer};

#[distributed_slice]
pub static PROBES: [Probe];

// TODO: Should we have some sort of derive macro so that we don't have to
// manually build the `Value` tree by hand?
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(String),
    List(Vec<Self>),
    Record(Vec<(String, Self)>),
}

impl Value {
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self { Self::Text(text.into()) }

    #[must_use]
    pub fn list(items: impl IntoIterator<Item = Self>) -> Self {
        Self::List(items.into_iter().collect())
    }

    #[must_use]
    pub fn record(entries: impl IntoIterator<Item = (String, Self)>) -> Self {
        Self::Record(entries.into_iter().collect())
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Text(text) => serializer.serialize_str(text),
            Self::List(items) => serializer.collect_seq(items),
            Self::Record(entries) => {
                serializer.collect_map(entries.iter().map(|(key, value)| (key, value)))
            }
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&serde_json::to_string(self).map_err(|_| fmt::Error)?)
    }
}

pub type Read = for<'a> fn(
    &'a TrackedEngine,
    GlobalSymbolID,
) -> Pin<Box<dyn Future<Output = Option<Value>> + Send + 'a>>;

#[derive(Debug, Clone, Copy)]
pub struct Probe {
    name: &'static str,
    read: Read,
}

impl Probe {
    #[must_use]
    pub const fn new(name: &'static str, read: Read) -> Self { Self { name, read } }

    #[must_use]
    pub const fn name(&self) -> &'static str { self.name }

    pub async fn read(&self, engine: &TrackedEngine, symbol_id: GlobalSymbolID) -> Option<Value> {
        (self.read)(engine, symbol_id).await
    }

    #[must_use]
    pub fn find(name: &str) -> Option<&'static Self> {
        PROBES.iter().find(|probe| probe.name == name)
    }

    pub fn all() -> impl Iterator<Item = &'static Self> { PROBES.iter() }
}
