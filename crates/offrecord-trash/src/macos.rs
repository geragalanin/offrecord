//! `NSFileManager`, not Finder: asking Finder takes Apple Events, which a
//! notarized app (hardened runtime) may not send without another entitlement
//! and an "Offrecord wants to control Finder" prompt. The price: Finder offers
//! no Put Back for what came this way.

use std::path::Path;

use objc2_foundation::{NSFeatureUnsupportedError, NSFileManager, NSURL};

use crate::TrashError;

pub fn move_to_trash(path: &Path) -> Result<(), TrashError> {
    // Not `is_dir()`: for a link to a folder that would name the folder.
    let url = if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        NSURL::from_directory_path(path)
    } else {
        NSURL::from_file_path(path)
    }
    .ok_or_else(|| TrashError::Failed("the path can't be used".into()))?;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| {
            // Said of a network folder without a Trash, and of a read-only disk.
            let cocoa = e.domain().to_string() == "NSCocoaErrorDomain";
            if cocoa && e.code() == NSFeatureUnsupportedError {
                TrashError::NoTrash
            } else {
                TrashError::Failed(e.localizedDescription().to_string())
            }
        })
}
