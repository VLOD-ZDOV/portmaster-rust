//! Startup library of the Rust Portmaster core.

pub mod api_auth;
pub mod cli;
pub mod dns;
pub mod logging;
pub mod service;

pub mod firewall;

pub mod netenv_sink;

pub mod location;

pub mod core_api;

pub mod account_api;
pub mod features_api;

pub mod apprise;

pub mod control;

pub mod ui;
pub mod ui_metrics;
pub mod admin_lock;

pub mod broadcasts;
pub mod interop;
pub mod win_integration;

/// Configures glibc malloc to limit per-thread arenas and mmap large allocations
/// directly so peak memory spikes (e.g. filterlist updates) are returned to the OS.
pub fn configure_allocator_for_low_ram() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[allow(unsafe_code)]
    unsafe {
        unsafe extern "C" {
            fn mallopt(param: libc::c_int, value: libc::c_int) -> libc::c_int;
        }
        const M_MMAP_THRESHOLD: libc::c_int = -3;
        const M_ARENA_MAX: libc::c_int = -8;
        let _ = mallopt(M_ARENA_MAX, 2);
        let _ = mallopt(M_MMAP_THRESHOLD, 128 * 1024);
    }
}

/// Returns unused heap pages held by the process allocator back to the OS.
pub fn trim_process_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[allow(unsafe_code)]
    unsafe {
        unsafe extern "C" {
            fn malloc_trim(pad: libc::size_t) -> libc::c_int;
        }
        let _ = malloc_trim(0);
    }
}
