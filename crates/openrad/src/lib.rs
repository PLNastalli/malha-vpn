//! Núcleo de protocolo do OpenRad. Veja README.md para origem e mudanças.
#![allow(dead_code, clippy::all)]
mod config;
pub mod crypto;
pub mod diagnostics;
#[doc(hidden)]
pub mod early_log;
#[doc(hidden)]
pub mod file_io;
pub mod incoming;
pub mod network;
pub mod output;
pub mod peer;
pub mod protocol;
#[cfg(unix)]
#[doc(hidden)]
#[path = "platform/resource_limits.rs"]
pub mod resource_limits;
pub mod runtime;
mod scheduling;
pub mod session;
pub mod tap;
pub mod tunnel;
pub mod udp;
mod wake;
#[cfg(windows)]
#[path = "platform/windows_crash.rs"]
mod windows_crash;
#[cfg(windows)]
#[doc(hidden)]
#[path = "platform/windows_io.rs"]
pub mod windows_io;
#[cfg(windows)]
#[doc(hidden)]
#[path = "platform/windows_security.rs"]
pub mod windows_security;

pub use config::{control_port, DEFAULT_BOOTSTRAP_HOST, DEFAULT_CONTROL_PORT, SERVER_MODULUS};
