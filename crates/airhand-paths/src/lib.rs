//! Application data locations. Resolving a path never creates files.

mod desktop;
#[cfg(windows)]
pub mod machine;
#[cfg(any(feature = "services", test))]
mod service;
mod storage;

pub use desktop::{DesktopPaths, runtime_dir, user_host_dir};
#[cfg(any(feature = "services", test))]
pub use service::{Service, ServicePaths};
pub use storage::{
    ensure_private_dir, is_link, lock_directory, read_regular, write_atomic, write_new,
};

// Keep the installed Mac application's identity across the native transition.
// The 0.6 controller and host stores remain separate from legacy config.toml.
#[cfg(target_os = "macos")]
pub const DESKTOP_ID: &str = "app.airhand.client";
#[cfg(not(target_os = "macos"))]
pub const DESKTOP_ID: &str = "app.airhand.desktop";
pub const AWDL_ID: &str = "app.airhand.awdl";
