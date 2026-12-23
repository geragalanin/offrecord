//! GIO, which file managers use too: it knows the Trash of each disk and of a
//! sandbox. It never copies to the Trash of another disk, so a disk where it
//! can't make one counts as having none.

use std::path::Path;

use gio::prelude::FileExt;

use crate::TrashError;

pub fn move_to_trash(path: &Path) -> Result<(), TrashError> {
    gio::File::for_path(path)
        .trash(gio::Cancellable::NONE)
        .map_err(|e| {
            if e.matches(gio::IOErrorEnum::NotSupported) {
                TrashError::NoTrash
            } else {
                TrashError::Failed(e.message().to_string())
            }
        })
}
