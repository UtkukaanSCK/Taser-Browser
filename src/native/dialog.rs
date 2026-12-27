//! The system's Open and Save file dialogs, for bookmark import and export
//! (`bookmarks::transfer`), the new tab page's picture (`newtab_look`) and
//! "Always ask where to save files" (`downloads::ask`). wry and tao have
//! none.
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
//! (real dialogs)". The download's Save dialog is the same: the self-test
//! answers the question itself, and `docs/v0.6-manual-checklist.md` opens
//! the real one.

use std::path::{Path, PathBuf};

/// Which dialog to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileDialog {
    /// Pick an existing `.html` file to import.
    OpenBookmarks,
    /// Pick where to write the exported `.html` file.
    SaveBookmarks,
    /// Pick the new tab page's picture (`newtab_look`).
    OpenPicture,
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
        FOS_DONTADDTORECENT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT,
        FOS_PATHMUSTEXIST, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog, IShellItem,
        SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, MB_ICONWARNING, MB_OK, MessageBoxW};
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
        in_apartment(|| show(owner, kind).inspect_err(|e| log!("file dialog failed: {e}")).ok().flatten())
    }

    /// The Save As dialog of a download, opened in `dir` with `name` filled
    /// in, as `pick_file` is called. `private`: the file is not added to
    /// Windows' recent documents. A dialog that cannot be shown says so in a
    /// message box, as the download is then cancelled like one the user
    /// refused.
    #[cfg_attr(feature = "selftest", expect(dead_code, reason = "the self-test opens no system dialog"))]
    pub fn pick_download(owner: isize, dir: &Path, name: &str, private: bool) -> Option<PathBuf> {
        in_apartment(|| {
            show_download(owner, dir, name, private).unwrap_or_else(|e| {
                log!("the Save dialog failed: {e}");
                tell(owner, i18n::t("dialog.save-download-failed"));
                None
            })
        })
    }

    /// Runs a dialog on this thread with COM set up around it.
    fn in_apartment(run: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
        // SAFETY: no reserved pointer; joins this thread to an apartment,
        // left below only if this call joined it.
        let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        let picked = run();
        if init.is_ok() {
            // SAFETY: balances the CoInitializeEx above (S_FALSE included);
            // `run` has released every COM object it made by now.
            unsafe { CoUninitialize() };
        }
        picked
    }

    /// A warning over the window `owner`, on this thread until it is closed. An
    /// owner that is gone gets none: its download went with it.
    fn tell(owner: isize, message: &str) {
        let owner = HWND(owner as _);
        let (message, title) = (HSTRING::from(message), HSTRING::from("Taser"));
        // SAFETY: the handle goes by value and either call fails for one that
        // is no longer a window; both HSTRINGs are NUL-terminated and live
        // until the call returns.
        unsafe {
            if IsWindow(Some(owner)).as_bool() {
                MessageBoxW(Some(owner), &message, &title, MB_OK | MB_ICONWARNING);
            }
        }
    }

    /// Shows `dialog` owned by `owner`: the file picked, None on cancel.
    fn picked(dialog: &IFileDialog, owner: isize) -> windows::core::Result<Option<PathBuf>> {
        // SAFETY: the dialog is an owned interface on this thread. `owner`
        // goes by value: a handle that is no longer a window fails Show.
        // GetDisplayName's string is the caller's, read once to a String and
        // then freed with CoTaskMemFree.
        unsafe {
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

    fn show_download(owner: isize, dir: &Path, name: &str, private: bool) -> windows::core::Result<Option<PathBuf>> {
        // Kept in bindings of this function, so they outlive every call below.
        let title = HSTRING::from(i18n::t("dialog.save-download"));
        let file_name = HSTRING::from(name);
        let folder = HSTRING::from(dir);
        // The type a name typed without one gets: the proposed name's, when
        // it is a plain one.
        let extension = Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| e.len() <= 16 && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .map(HSTRING::from);
        let recent = if private { FOS_DONTADDTORECENT } else { Default::default() };
        // SAFETY: the dialog is an owned interface on this thread; every
        // string is a NUL-terminated HSTRING that outlives the call it is
        // passed to (the dialog copies it); no bind context.
        unsafe {
            let dialog: IFileDialog =
                CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?.cast()?;
            dialog.SetOptions(
                dialog.GetOptions()?
                    | FOS_FORCEFILESYSTEM
                    | FOS_NOCHANGEDIR
                    | FOS_OVERWRITEPROMPT
                    | FOS_PATHMUSTEXIST
                    | recent,
            )?;
            dialog.SetTitle(&title)?;
            dialog.SetFileName(&file_name)?;
            if let Some(extension) = &extension {
                dialog.SetDefaultExtension(extension)?;
            }
            // A folder that cannot be opened leaves the dialog where Windows
            // puts it.
            let opened =
                SHCreateItemFromParsingName::<_, _, IShellItem>(&folder, None).and_then(|item| dialog.SetFolder(&item));
            if let Err(e) = opened {
                log!("the download folder cannot be shown: {e}");
            }
            picked(&dialog, owner)
        }
    }

    /// The dialog itself, on a thread `pick_file` set up. (Without COM it
    /// fails with an error.)
    fn show(owner: isize, kind: FileDialog) -> windows::core::Result<Option<PathBuf>> {
        // The title and the filter's name are the language's (`i18n`): kept
        // in bindings of this function, so they outlive every call below.
        let title = HSTRING::from(match kind {
            FileDialog::OpenBookmarks => i18n::t("dialog.import-bookmarks"),
            FileDialog::SaveBookmarks => i18n::t("dialog.export-bookmarks"),
            FileDialog::OpenPicture => i18n::t("dialog.choose-picture"),
        });
        let filter_name = HSTRING::from(match kind {
            FileDialog::OpenBookmarks | FileDialog::SaveBookmarks => i18n::t("dialog.bookmark-file"),
            FileDialog::OpenPicture => i18n::t("dialog.picture-file"),
        });
        // SAFETY: the dialog is an owned interface on this thread; the `w!`
        // strings are static and NUL-terminated, `filter_name` is a NUL-
        // terminated HSTRING that outlives SetFileTypes, and the filter array
        // does too (SetFileTypes takes its length from the slice).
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
                FileDialog::OpenPicture => (
                    CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?.cast()?,
                    // The picked file's name is nobody else's to see.
                    FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST | FOS_DONTADDTORECENT,
                ),
            };
            let (spec, extension) = match kind {
                FileDialog::OpenBookmarks | FileDialog::SaveBookmarks => (w!("*.html;*.htm"), Some(w!("html"))),
                FileDialog::OpenPicture => (w!("*.png;*.jpg;*.jpeg;*.webp"), None),
            };
            let filters = [COMDLG_FILTERSPEC { pszName: PCWSTR(filter_name.as_ptr()), pszSpec: spec }];
            dialog.SetFileTypes(&filters)?;
            dialog.SetFileTypeIndex(1)?;
            if let Some(extension) = extension {
                dialog.SetDefaultExtension(extension)?;
            }
            dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | extra)?;
            dialog.SetTitle(&title)?;
            if kind == FileDialog::SaveBookmarks {
                dialog.SetFileName(w!("bookmarks.html"))?;
            }
            picked(&dialog, owner)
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

    #[cfg_attr(feature = "selftest", expect(dead_code, reason = "the self-test opens no system dialog"))]
    pub fn pick_download(_: isize, _: &Path, _: &str, _: bool) -> Option<PathBuf> {
        None
    }
}

pub use imp::*;
