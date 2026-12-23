//! The Shell's `ITransferSource::RecycleItem`, which only recycles.
//!
//! Not `IFileOperation::DeleteItem`, nor `SHFileOperation`: those delete for
//! good what they can't recycle, on a network folder without asking. No flag
//! makes them fail instead (found out by the `trash` crate, whose 5.4.2 this
//! follows).
#![allow(unsafe_code)]

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::thread;

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{
    BHID_Transfer, COPYENGINE_E_ACCESS_DENIED_DEST, COPYENGINE_E_ACCESS_DENIED_SRC,
    COPYENGINE_E_RECYCLE_BIN_NOT_FOUND, COPYENGINE_E_RECYCLE_FORCE_NUKE,
    COPYENGINE_E_RECYCLE_PATH_TOO_LONG, COPYENGINE_E_RECYCLE_SIZE_TOO_BIG,
    COPYENGINE_E_REQUIRES_ELEVATION, COPYENGINE_E_SHARING_VIOLATION_DEST,
    COPYENGINE_E_SHARING_VIOLATION_SRC, FOLDERID_RecycleBinFolder, IShellItem, ITransferSource,
    KF_FLAG_DEFAULT, SHCreateItemFromParsingName, SHGetKnownFolderItem, TSF_NORMAL,
};
use windows::core::{Error, PCWSTR};

use crate::TrashError;

pub fn move_to_trash(path: &Path) -> Result<(), TrashError> {
    let shell_path = shell_path(path).map_err(|e| TrashError::Failed(e.to_string()))?;
    let wide: Vec<u16> = shell_path.as_os_str().encode_wide().chain([0]).collect();
    // The Shell wants a single-threaded apartment, and the calling thread may
    // already be in the other kind.
    thread::scope(|s| {
        s.spawn(|| in_apartment(|| recycle(&wide).map_err(|e| reason(&e))))
            .join()
            .expect("the Recycle Bin thread panicked")
    })?;
    // The Shell also has success codes for "skipped".
    if path.symlink_metadata().is_ok() {
        return Err(TrashError::Failed("Windows left it where it was".into()));
    }
    Ok(())
}

/// `work` drops its COM objects itself and gives none back.
fn in_apartment(work: impl FnOnce() -> Result<(), TrashError>) -> Result<(), TrashError> {
    // SAFETY: a new thread, so nothing else has chosen its apartment, and
    // `CoUninitialize` below pairs with it.
    let entered = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    entered.ok().map_err(|e| reason(&e))?;
    let result = work();
    // SAFETY: `CoInitializeEx` succeeded, and `work` has left no COM objects.
    unsafe { CoUninitialize() };
    result
}

/// `path` ends with a NUL.
fn recycle(path: &[u16]) -> windows::core::Result<()> {
    // SAFETY: `path` is NUL-terminated and outlives the call; the rest are
    // calls on COM objects that live until the end of this function, in the
    // apartment they were made in.
    unsafe {
        let bin: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)?;
        let source: ITransferSource = item.GetParent()?.BindToHandler(None, &BHID_Transfer)?;
        source.RecycleItem(&item, &bin, TSF_NORMAL.0 as u32)?;
    }
    Ok(())
}

fn reason(e: &Error) -> TrashError {
    let words = match e.code() {
        // The second one also means that the user turned the Recycle Bin off.
        COPYENGINE_E_RECYCLE_BIN_NOT_FOUND | COPYENGINE_E_RECYCLE_FORCE_NUKE => {
            return TrashError::NoTrash;
        }
        COPYENGINE_E_RECYCLE_SIZE_TOO_BIG | COPYENGINE_E_RECYCLE_PATH_TOO_LONG => {
            return TrashError::DoesNotFit;
        }
        // For an open file inside a folder Windows names the destination.
        COPYENGINE_E_SHARING_VIOLATION_SRC | COPYENGINE_E_SHARING_VIOLATION_DEST => {
            "another program is using it".into()
        }
        COPYENGINE_E_ACCESS_DENIED_SRC
        | COPYENGINE_E_ACCESS_DENIED_DEST
        | COPYENGINE_E_REQUIRES_ELEVATION => {
            "Windows doesn't allow it, or another program is using it".into()
        }
        // The Shell's own codes have no text, or that of another part of
        // Windows with the same number.
        code if (code.0 as u32) >> 16 == 0x8027 => "Windows could not do it".into(),
        _ => e.message(),
    };
    TrashError::Failed(format!("{words} ({:#010x})", e.code().0))
}

/// `path` the way the Shell takes it: it knows no `\\?\C:\...`, which is how
/// the library folder is saved. Without that prefix Windows drops a dot or a
/// space at the end of a name, so this checks that the result still leads to
/// the same place.
fn shell_path(path: &Path) -> io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    let plain = without_prefix(&path)
        .filter(|plain| {
            matches!(
                (fs::canonicalize(plain), fs::canonicalize(&path)),
                (Ok(a), Ok(b)) if a == b
            )
        })
        .ok_or_else(|| io::Error::other("Windows can't find it by its name"))?;
    Ok(plain)
}

fn without_prefix(path: &Path) -> Option<PathBuf> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return None;
    };
    let mut plain = OsString::new();
    match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            plain.push(format!("{}:", char::from(letter)));
        }
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
            for part in [server, share] {
                plain.push(if plain.is_empty() { r"\\" } else { r"\" });
                plain.push(part);
            }
        }
        _ => return None,
    }
    plain.push(parts.as_path());
    Some(plain.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_the_prefix_the_shell_does_not_know() {
        for (path, plain) in [
            (r"\\?\C:\Library\2026\call", Some(r"C:\Library\2026\call")),
            (r"C:\Library\call", Some(r"C:\Library\call")),
            (r"\\?\UNC\nas\share\call", Some(r"\\nas\share\call")),
            (r"\\nas\share\call", Some(r"\\nas\share\call")),
            (r"\\?\Volume{0}\call", None),
            (r"\\.\COM1", None),
            (r"2026\call", None),
        ] {
            assert_eq!(
                without_prefix(Path::new(path)).as_deref(),
                plain.map(Path::new),
                "{path}"
            );
        }
    }
}
