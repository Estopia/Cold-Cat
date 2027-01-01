pub mod apps;
pub mod client;
pub mod duration;
pub mod error;
pub mod hosts;
#[cfg(target_os = "linux")]
pub mod ipc;
pub mod protocol;
pub mod session;
pub mod state;

pub use error::{ColdCatError, Result};

#[cfg(not(target_os = "linux"))]
pub const DEFAULT_DAEMON_ADDR: &str = "127.0.0.1:47842";
#[cfg(target_os = "linux")]
pub const DEFAULT_DAEMON_ADDR: &str = "/run/cold-cat/daemon.sock";
