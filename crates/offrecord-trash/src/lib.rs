//! Moves recordings to the system Trash: `NSFileManager` on macOS, GIO on
//! Linux, the Shell's Recycle Bin on Windows.
//!
//! Nothing here ever deletes. What the Trash doesn't take stays where it is,
//! and the error tells whether trying again can help ([`TrashError::Failed`])
//! or whether the only way to get rid of it is to delete it for good. That
//! is the user's decision, so the app asks.

use std::path::Path;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

/// Why something is still where it was.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TrashError {
    /// The disk has no Trash. Most network folders have none.
    #[error("there is no Trash on that disk")]
    NoTrash,
    /// The Trash has limits (on Windows): this is too big for it, or its path
    /// is too long.
    #[error("it doesn't fit in the Trash")]
    DoesNotFit,
    /// Anything else, such as a file in use or a missing permission.
    #[error("{0}")]
    Failed(String),
}

/// Moves a file or a folder with all it holds to the Trash. `path` is
/// absolute. A link goes there itself, not what it points to.
pub fn move_to_trash(path: &Path) -> Result<(), TrashError> {
    platform::move_to_trash(path)
}
