//! Compatible implementation of the Go `base/database` package.
//!
//! The crate provides a database system (`Databases`) with a registry of
//! databases, a [`Controller`] per database that runs hooks and subscriptions,
//! and an [`Interface`] that carries permissions and defaults.
//!
//! # Compatibility notes
//!
//! * The SQLite layout is shared with Go: same schema, same record encoding,
//!   same `gorp_migrations` bookkeeping. Files can be opened by either side.
//! * `Query::limit`, `Query::offset` and `Query::orderby` are parsed and
//!   printed, but — exactly like the Go SQLite storage — they are not applied
//!   to query results yet.
//! * The Go interface cache (including delayed cached writes) is not
//!   implemented; reads always go to the storage.
//! * Batch writes (`PutMany`) and purge helpers are not implemented.
//! * Queries return a `Vec` instead of Go's channel iterator.

pub mod controller;
pub mod error;
pub mod interface;
pub mod sqlite;
pub mod storage;
mod time;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

pub use controller::{Controller, Hook, HookHandle};
pub use error::{Error, Result};
pub use interface::{Interface, Options, Subscription};
pub use sqlite::SqliteStorage;
pub use storage::{InjectBase, MemoryStorage, Storage};
pub use time::now;

pub use pm_query::Query;
pub use pm_record::{Key, Meta, Record};

/// Storage type of injected databases.
pub const STORAGE_TYPE_INJECTED: &str = "injected";

/// Information about a registered database.
#[derive(Debug, Clone)]
pub struct DatabaseInfo {
    pub name: String,
    pub description: String,
    pub storage_type: String,
    /// Whether deleted records are kept until purged.
    pub shadow_delete: bool,
}

fn valid_name(name: &str) -> bool {
    name.len() >= 3
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The database system: registry, open controllers and shutdown state.
pub struct Databases {
    root: Option<PathBuf>,
    registry: RwLock<HashMap<String, DatabaseInfo>>,
    controllers: RwLock<HashMap<String, Arc<Controller>>>,
    shutting_down: Arc<AtomicBool>,
    next_id: Arc<AtomicU64>,
}

/// Ensures that a directory exists at `path`, mirroring Go's `base/utils/fs.go:EnsureDirectory`.
///
/// - If the directory already exists, succeeds without error.
/// - If a file exists at the path, safely attempts to remove it to place the directory,
///   or returns an informative error naming the file if removal fails.
/// - If directory creation fails with AlreadyExists (e.g. Windows os error 183), verifies if it is a directory.
/// - Returns clear error messages including the path on failure.
pub fn ensure_directory(path: impl AsRef<Path>) -> Result<()> {
    let path = path.as_ref();
    match std::fs::metadata(path) {
        Ok(meta) => {
            if meta.is_dir() {
                return Ok(());
            }
            // A non-directory file exists at this path. Like Go's EnsureDirectory, try to remove it.
            if let Err(err) = std::fs::remove_file(path) {
                return Err(Error::Other(format!(
                    "could not remove conflicting file '{}' to place directory: {err}",
                    path.display()
                )));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Path does not exist yet; proceed to create.
        }
        Err(err) => {
            return Err(Error::Other(format!(
                "could not inspect directory path '{}': {err}",
                path.display()
            )));
        }
    }

    if let Err(err) = std::fs::create_dir_all(path) {
        if path.is_dir() {
            // Created concurrently by another process: leave its permissions
            // alone, they were set intentionally by whoever created it.
            return Ok(());
        }
        if err.kind() == std::io::ErrorKind::AlreadyExists {
            if path.is_dir() {
                return Ok(());
            }
            return Err(Error::Other(format!(
                "cannot create directory '{}': path already exists and is not a directory",
                path.display()
            )));
        }
        return Err(Error::Other(format!(
            "could not create directory '{}': {err}",
            path.display()
        )));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)) {
            tracing::warn!(%error, path = %path.display(), "database: failed to set 0700 permissions on directory");
        }
    }

    Ok(())
}

impl Databases {
    /// Creates a database system that stores databases under `root`.
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        ensure_directory(root)?;
        Ok(Databases {
            root: Some(root.to_path_buf()),
            ..Databases::empty()
        })
    }

    /// Creates a database system without a storage location; only injected
    /// databases can be used.
    pub fn without_disk() -> Self {
        Databases::empty()
    }

    fn empty() -> Self {
        Databases {
            root: None,
            registry: RwLock::new(HashMap::new()),
            controllers: RwLock::new(HashMap::new()),
            shutting_down: Arc::new(AtomicBool::new(false)),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Registers a database; existing registrations only update the
    /// description and the shadow-delete flag, like in Go.
    pub fn register(&self, info: DatabaseInfo) -> Result<()> {
        if !valid_name(&info.name) {
            return Err(Error::InvalidName(info.name));
        }

        let mut registry = self.registry.write().unwrap_or_else(|error| error.into_inner());
        match registry.get_mut(&info.name) {
            Some(existing) => {
                existing.description = info.description;
                existing.shadow_delete = info.shadow_delete;
            }
            None => {
                registry.insert(info.name.clone(), info);
            }
        }
        Ok(())
    }

    /// Registers a database of the `injected` storage type.
    pub fn register_injected(&self, name: &str, description: &str) -> Result<()> {
        self.register(DatabaseInfo {
            name: name.to_string(),
            description: description.to_string(),
            storage_type: STORAGE_TYPE_INJECTED.to_string(),
            shadow_delete: false,
        })
    }

    /// Returns information about all registered databases, sorted by name.
    pub fn databases(&self) -> Vec<DatabaseInfo> {
        let registry = self.registry.read().unwrap_or_else(|error| error.into_inner());
        let mut all: Vec<DatabaseInfo> = registry.values().cloned().collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        all
    }

    pub fn is_registered(&self, name: &str) -> bool {
        self.registry
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .contains_key(name)
    }

    /// Returns the controller of a database, opening the storage on first use.
    pub fn controller(&self, name: &str) -> Result<Arc<Controller>> {
        if let Some(controller) = self.controllers.read().unwrap_or_else(|error| error.into_inner()).get(name) {
            return Ok(Arc::clone(controller));
        }

        let mut controllers = self.controllers.write().unwrap_or_else(|error| error.into_inner());
        if let Some(controller) = controllers.get(name) {
            return Ok(Arc::clone(controller));
        }
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(Error::ShuttingDown);
        }

        let info = self
            .registry
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .get(name)
            .cloned()
            .ok_or_else(|| Error::NotRegistered(name.to_string()))?;

        if info.storage_type == STORAGE_TYPE_INJECTED {
            return Err(Error::NotInjected);
        }

        let location = self.location(&info.name, &info.storage_type)?;
        let storage: Box<dyn Storage> = match info.storage_type.as_str() {
            "sqlite" => Box::new(SqliteStorage::open(&info.name, location)?),
            other => {
                return Err(Error::Other(format!("storage type {other} not registered")));
            }
        };

        let controller = Arc::new(Controller::new(
            info,
            storage,
            Arc::clone(&self.shutting_down),
            Arc::clone(&self.next_id),
        ));
        controllers.insert(name.to_string(), Arc::clone(&controller));
        Ok(controller)
    }

    /// Injects an already running storage as a database.
    pub fn inject(&self, name: &str, storage: Box<dyn Storage>) -> Result<Arc<Controller>> {
        let mut controllers = self.controllers.write().unwrap_or_else(|error| error.into_inner());
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(Error::ShuttingDown);
        }
        if controllers.contains_key(name) {
            return Err(Error::AlreadyLoaded(name.to_string()));
        }

        let mut info = self
            .registry
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .get(name)
            .cloned()
            .ok_or_else(|| Error::NotRegistered(name.to_string()))?;
        if info.storage_type != STORAGE_TYPE_INJECTED {
            return Err(Error::NotInjectedType);
        }
        info.shadow_delete = false;

        let controller = Arc::new(Controller::new(
            info,
            storage,
            Arc::clone(&self.shutting_down),
            Arc::clone(&self.next_id),
        ));
        controllers.insert(name.to_string(), Arc::clone(&controller));
        Ok(controller)
    }

    /// Withdraws an injected database, keeping it registered.
    pub fn withdraw(&self, name: &str) {
        let injected = self
            .controllers
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .get(name)
            .map(|controller| controller.injected())
            .unwrap_or(false);
        if injected {
            self.controllers
                .write()
                .unwrap_or_else(|error| error.into_inner())
                .remove(name);
        }
    }

    /// Returns an interface to the database system with the given options.
    pub fn interface(self: &Arc<Self>, options: Options) -> Interface {
        Interface::new(Arc::clone(self), options)
    }

    /// Returns an interface with all permissions, as used by internal modules.
    pub fn internal_interface(self: &Arc<Self>) -> Interface {
        self.interface(Options {
            local: true,
            internal: true,
            ..Options::default()
        })
    }

    /// Runs light maintenance on all open databases.
    pub fn maintain(&self) -> Result<()> {
        let mut first_err: Option<Error> = None;
        for controller in self.snapshot() {
            if let Err(err) = controller.maintain() {
                tracing::warn!(%err, "database: maintain failed");
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// Runs thorough maintenance on all open databases.
    pub fn maintain_thorough(&self) -> Result<()> {
        let mut first_err: Option<Error> = None;
        for controller in self.snapshot() {
            if let Err(err) = controller.maintain_thorough() {
                tracing::warn!(%err, "database: maintain_thorough failed");
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// Releases unused SQLite page-cache memory across all open databases.
    pub fn shrink_memory(&self) -> Result<()> {
        let mut first_err: Option<Error> = None;
        for controller in self.snapshot() {
            if let Err(err) = controller.shrink_memory() {
                tracing::debug!(%err, "database: shrink_memory failed");
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// Maintains record states on all open databases.
    pub fn maintain_record_states(&self) -> Result<()> {
        let purge_deleted_before = now();
        let mut first_err: Option<Error> = None;
        for controller in self.snapshot() {
            if let Err(err) = controller.maintain_record_states(purge_deleted_before) {
                tracing::warn!(%err, "database: maintain_record_states failed");
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// Shuts down all open databases.
    pub fn shutdown(&self) -> Result<()> {
        if self.shutting_down.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let mut first_err: Option<Error> = None;
        for controller in self.snapshot() {
            if let Err(err) = controller.shutdown() {
                tracing::warn!(%err, "database: controller shutdown failed");
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn snapshot(&self) -> Vec<Arc<Controller>> {
        self.controllers
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .values()
            .cloned()
            .collect()
    }

    fn location(&self, name: &str, storage_type: &str) -> Result<PathBuf> {
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| Error::Other("database has no storage location".to_string()))?;
        let location = root.join(name).join(storage_type);
        ensure_directory(&location)?;
        Ok(location)
    }
}
