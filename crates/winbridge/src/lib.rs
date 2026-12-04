//! WinBridge: runs Windows PE programs on Linux through Wine/Proton with
//! automatic analysis, runtime selection, isolated prefixes and supervision.

pub mod analyze;
pub mod config;
pub mod desktop;
pub mod kmod;
pub mod launch;
pub mod paths;
pub mod prefix;
pub mod profiles;
pub mod redist;
pub mod runtime;
pub mod sandbox;
pub mod system;
pub mod update;
pub mod util;
