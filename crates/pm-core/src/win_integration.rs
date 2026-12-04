//! Windows OS integration (ETW) glue for the core service.
//!
//! On Windows this loads `portmaster-core.dll` from the trusted binary
//! directory (`bin_dir`) and resolves its ETW entry points. On other platforms
//! the returned [`OsIntegration`] is a zero-sized no-op.

use std::path::Path;

pub use pm_winplatform::integration::{EtwFunctions, IntegrationError, OsIntegration};

/// Creates the OS integration and tries to load the ETW DLL from `bin_dir` on Windows.
pub fn initialize(bin_dir: &Path) -> OsIntegration {
    #[cfg(windows)]
    let mut integration = OsIntegration::new();
    #[cfg(not(windows))]
    let integration = OsIntegration::new();

    #[cfg(windows)]
    {
        let dll_path = bin_dir.join("portmaster-core.dll");
        if dll_path.is_file() {
            if let Err(error) = integration.initialize(&dll_path.to_string_lossy()) {
                tracing::warn!(%error, "integration: failed to load portmaster-core.dll");
            } else {
                tracing::info!("integration: initialize successful");
            }
        } else {
            tracing::debug!("integration: portmaster-core.dll not present in bin directory");
        }
    }
    #[cfg(not(windows))]
    let _ = bin_dir;

    integration
}
