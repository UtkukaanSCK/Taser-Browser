//! The system's Open and Save file dialogs, for bookmark import and export
//! (`bookmarks::transfer`). wry and tao have none.
//!
//! The dialog runs on a thread of its own, in its own COM apartment, owned
//! by the browser window (which it disables while it is open), the way
//! Chromium shows its file dialogs: the event loop keeps running and is
//! never re-entered from a nested modal loop.
//!
//! Manual checklist: the dialog is a system window no script answers, and
//! no unit test may risk opening one. The self-test gives import and export
//! a preset file instead (`bookmarks::transfer`); both dialogs are opened by
//! hand in `docs/v0.3-manual-checklist.md`, "Bookmark import and export
//! (real dialogs)".

use std::path::PathBuf;

/// Which dialog to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileDialog {
    /// Pick an existing `.html` file to import.
    OpenBookmarks,
    /// Pick where to write the exported `.html` file.
    SaveBookmarks,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::i18n;
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST,
        FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog, SIGDN_FILESYSPATH,
    };
    use windows::core::{HRESULT, HSTRING, Interface, PCWSTR, w};

    /// The window's handle as a number, for `pick_file` on another thread.
    pub fn owner_handle(window: &tao::window::Window) -> isize {
        use tao::platform::windows::WindowExtWindows;
        window.hwnd()
    }

    /// Shows `kind` owned by the window `owner` (an `HWND` as a number, so it
    /// can cross to this thread) and waits for it to close. The picked file,
    /// or None when the user cancelled or the dialog failed. Call it on a
    /// thread of its own: it sets up and tears down that thread's COM.
    pub fn pick_file(owner: isize, kind: FileDialog) -> Option<PathBuf> {
        // SAFETY: no reserved pointer; joins this thread to an apartment,
        // left below only if this call joined it.
        let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        let picked = match show(owner, kind) {
            Ok(p) => p,
            Err(e) => {
                log!("file dialog failed: {e}");
                None
            }
        };
        if init.is_ok() {
            // SAFETY: balances the CoInitializeEx above (S_FALSE included);
            // `show` has released every COM object it made by now.
            unsafe { CoUninitialize() };
        }
        picked
    }

    /// The dialog itself, on a thread `pick_file` set up. (Without COM it
    /// fails with an error.)
    fn show(owner: isize, kind: FileDialog) -> windows::core::Result<Option<PathBuf>> {
        // The title and the filter's name are the language's (`i18n`): kept
        // in bindings of this function, so they outlive every call below.
        let title = HSTRING::from(match kind {
            FileDialog::OpenBookmarks => i18n::t("dialog.import-bookmarks"),
            FileDialog::SaveBookmarks => i18n::t("dialog.export-bookmarks"),
        });
        let filter_name = HSTRING::from(i18n::t("dialog.bookmark-file"));
        // SAFETY: the dialog is an owned interface on this thread; the `w!`
        // strings are static and NUL-terminated, `filter_name` is a NUL-
        // terminated HSTRING that outlives SetFileTypes, and the filter array
        // does too (SetFileTypes takes its length from the slice).
        // `owner` goes by value: a handle that is no longer a window fails
        // Show. GetDisplayName's string is the caller's, read once to a
        // String and then freed with CoTaskMemFree.
        unsafe {
            let (dialog, extra): (IFileDialog, _) = match kind {
                FileDialog::OpenBookmarks => (
                    CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?.cast()?,
                    FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST,
                ),
                FileDialog::SaveBookmarks => (
                    CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?.cast()?,
                    FOS_OVERWRITEPROMPT | FOS_PATHMUSTEXIST,
                ),
            };
            let filters = [COMDLG_FILTERSPEC { pszName: PCWSTR(filter_name.as_ptr()), pszSpec: w!("*.html;*.htm") }];
            dialog.SetFileTypes(&filters)?;
            dialog.SetFileTypeIndex(1)?;
            dialog.SetDefaultExtension(w!("html"))?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | extra)?;
            dialog.SetTitle(&title)?;
            if kind == FileDialog::SaveBookmarks {
                dialog.SetFileName(w!("bookmarks.html"))?;
            }
            match dialog.Show(Some(HWND(owner as _))) {
                Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(None),
                shown => shown?,
            }
            let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = name.to_string();
            CoTaskMemFree(Some(name.0 as _));
            Ok(Some(PathBuf::from(path?)))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn owner_handle(_: &tao::window::Window) -> isize {
        0
    }

    pub fn pick_file(_: isize, _: FileDialog) -> Option<PathBuf> {
        None
    }
}

pub use imp::*;
