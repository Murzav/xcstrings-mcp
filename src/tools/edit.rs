use std::path::{Path, PathBuf};

use tokio::sync::Mutex;

use super::{FileCache, mcp_log, parse::CachedFile, resolve_file};
use crate::workflow_operation::edit::{Change, edit_catalog};
use crate::{FileStore, XcStringsError, XcStringsFile};

/// Edit the requested or active catalog and keep the cache in step with it.
pub(crate) async fn edit_active_catalog<T>(
    store: &dyn FileStore,
    cache: &Mutex<FileCache>,
    write_lock: &Mutex<()>,
    file_path: Option<&str>,
    change: impl Fn(&mut XcStringsFile) -> Result<Change<T>, XcStringsError>,
) -> Result<T, XcStringsError> {
    let (path, _file) = resolve_file(store, cache, file_path).await?;
    let _write_guard = write_lock.lock().await;
    let outcome = edit_catalog(store, &path, change)?;
    if let Some(catalog) = outcome.written {
        refresh_cache(store, cache, &outcome.identity, &path, catalog).await;
    }
    Ok(outcome.value)
}

/// Cache a catalog that was just written. The write is already committed, so a
/// metadata failure drops the entry instead of reporting a false error.
pub(crate) async fn refresh_cache(
    store: &dyn FileStore,
    cache: &Mutex<FileCache>,
    identity: &Path,
    display_path: &Path,
    content: XcStringsFile,
) {
    let identity: PathBuf = identity.into();
    match store.modified_time(&identity) {
        Ok(modified) => cache.lock().await.insert(
            identity,
            CachedFile {
                path: display_path.into(),
                content: content.into(),
                modified,
            },
        ),
        Err(error) => {
            cache.lock().await.files.remove(&identity);
            mcp_log(&format!(
                "Catalog saved; invalidating cache after metadata failure: {error}"
            ));
        }
    }
}
