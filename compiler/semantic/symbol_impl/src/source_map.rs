//! Contains the definition of the [`SourceMap`] type, which is a collection
//! of source files that can be used when reporting diagnostics.
use std::path::Path;

use linkme::distributed_slice;
use qbice::{
    Decode, Encode, Identifiable, Query, StableHash, executor, program::Registration,
    storage::intern::Interned,
};
use rayc_hash::FxHashMap;
use rayc_qbice::{Config, RAY_PROGRAM, TrackedEngine};
use rayc_source_file::{FilePathKey, GlobalSourceID, SourceFile};
use rayc_target::TargetID;

use crate::index::{get_table_index, try_get_source_file_path};

#[executor(config = Config)]
async fn file_path_executor(
    &FilePathKey { id }: &FilePathKey,
    engine: &TrackedEngine,
) -> Interned<Path> {
    engine
        .try_get_source_file_path(id)
        .await
        .expect("a source ID is only created for a source file loaded into its target")
}

#[distributed_slice(RAY_PROGRAM)]
static FILE_PATH_EXECUTOR: Registration<Config> =
    Registration::new::<FilePathKey, FilePathExecutor>();

/// A collection of source files that can be accessed by their global IDs.
///
/// This is used when reporting diagnostics to retrieve source file content.
#[derive(Debug, Clone, PartialEq, Eq, StableHash, Encode, Decode, Identifiable)]
pub struct SourceMap {
    files: FxHashMap<GlobalSourceID, SourceFile>,
}

impl SourceMap {
    /// Returns the source file with the given ID, if it was loaded.
    #[must_use]
    pub fn get(&self, id: GlobalSourceID) -> Option<&SourceFile> { self.files.get(&id) }

    /// Returns every loaded source file with its ID.
    pub fn iter(&self) -> impl Iterator<Item = (GlobalSourceID, &SourceFile)> {
        self.files.iter().map(|(id, file)| (*id, file))
    }
}

/// Builds the [`SourceMap`] of a target and the core library.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, StableHash, Encode, Decode, Query,
)]
#[value(Interned<SourceMap>)]
#[extend(name = get_source_map, by_val)]
pub struct Key {
    pub target_id: TargetID,
}

#[executor(config = Config)]
async fn source_map_executor(
    &Key { target_id }: &Key,
    engine: &TrackedEngine,
) -> Interned<SourceMap> {
    let mut files = FxHashMap::default();
    for target_id in [target_id, TargetID::CORE] {
        let index = engine.get_table_index(target_id).await;

        // every file loaded into the target has been read successfully
        for (id, path) in index.source_files() {
            if let Ok(file) =
                engine.query(&rayc_source_file::Key { path: path.clone(), target_id }).await
            {
                files.insert(target_id.make_global(id), file);
            }
        }
    }

    engine.intern(SourceMap { files })
}

#[distributed_slice(RAY_PROGRAM)]
static SOURCE_MAP_EXECUTOR: Registration<Config> = Registration::new::<Key, SourceMapExecutor>();
