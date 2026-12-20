//! Music library scanner module.

pub mod cue;
pub mod engine;
pub mod state;
pub mod types;
mod watcher;

// Re-export core types for backward compatibility
#[doc(inline)]
pub use engine::Scanner;
#[doc(inline)]
pub use state::{ScanPhase, ScanState, ScanStateHandle};
#[doc(inline)]
pub use types::{ScanError, ScanMode, ScanResult, ScanTarget, ScannedTrack};
#[doc(inline)]
pub use watcher::{AutoScanHandle, AutoScanner};
