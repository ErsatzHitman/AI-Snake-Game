//! The desktop's file dialogs. The toolkit has its own behind a feature that this build leaves off, and
//! those need a visible window, which `--open` and `--save` don't have.

use std::path::PathBuf;

pub enum Ask {
    /// An existing file.
    Open,
    /// A new file, starting from a name in a folder.
    Save { folder: Option<PathBuf>, name: String },
    /// The folder to save in.
    Folder,
}

/// `None` when the user closed the dialog.
pub type Answer = Result<Option<PathBuf>, String>;

/// Shows a dialog and returns at once. Call it on the thread of the event loop; `then` may run on another.
pub fn ask(ask: Ask, then: impl FnOnce(Answer) + Send + 'static) {
    os::ask(ask, then);
}

#[cfg(target_os = "linux")]
mod os {
    use super::{Answer, Ask};
    use ashpd::{
        Error,
        desktop::{ResponseError, file_chooser::SelectedFiles},
    };
    use percent_encoding::percent_decode_str;
    use std::{ffi::OsString, os::unix::ffi::OsStringExt, thread};

    pub fn ask(ask: Ask, then: impl FnOnce(Answer) + Send + 'static) {
        thread::spawn(move || {
            then(match pollster::block_on(files(ask)) {
                Ok(files) => Ok(files.uris().first().and_then(|uri| {
                    let path = percent_decode_str(uri.as_str().strip_prefix("file://")?).collect();
                    Some(OsString::from_vec(path).into())
                })),
                Err(Error::Response(ResponseError::Cancelled)) => Ok(None),
                Err(error) => Err(error.to_string()),
            });
        });
    }

    async fn files(ask: Ask) -> Result<SelectedFiles, Error> {
        match ask {
            Ask::Open => {
                let request = SelectedFiles::open_file().title("Open File").accept_label("Open").modal(true).multiple(false);
                request.send().await?.response()
            }
            Ask::Folder => {
                let request = SelectedFiles::open_file().title("Save folder").accept_label("Choose").modal(true).directory(true);
                request.send().await?.response()
            }
            Ask::Save { folder, name } => {
                let request = SelectedFiles::save_file().title("Save File").modal(true).current_name(&*name);
                request.current_folder::<std::path::PathBuf>(folder)?.send().await?.response()
            }
        }
    }
}

#[cfg(windows)]
mod os {
    use super::{Answer, Ask};
    use std::{path::PathBuf, thread};
    use windows::{
        Win32::{
            Foundation::{ERROR_CANCELLED, HWND},
            System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize},
            UI::Shell::{
                FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog, IShellItem, SHCreateItemFromParsingName,
                SIGDN_FILESYSPATH,
            },
        },
        core::{HRESULT, HSTRING, Result, w},
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

    pub fn ask(ask: Ask, then: impl FnOnce(Answer) + Send + 'static) {
        // SAFETY: it takes nothing, and is null without a window.
        let owner = unsafe { GetActiveWindow() } as isize;
        thread::spawn(move || {
            // SAFETY: paired with `CoUninitialize` on this thread, after `run` has dropped its interfaces.
            let answer = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().and_then(|()| {
                let answer = run(ask, HWND(owner as _));
                // SAFETY: see above.
                unsafe { CoUninitialize() };
                answer
            });
            then(answer.map_err(|error| error.message()));
        });
    }

    fn run(ask: Ask, owner: HWND) -> Result<Option<PathBuf>> {
        // SAFETY: plain COM calls on a thread that has COM, with pointers that live through each call.
        unsafe {
            let dialog: IFileDialog = match ask {
                Ask::Open | Ask::Folder => CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?,
                Ask::Save { .. } => CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL)?,
            };
            dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR)?;
            if let Ask::Folder = ask {
                dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS)?;
                dialog.SetTitle(w!("Save folder"))?;
                dialog.SetOkButtonLabel(w!("Choose"))?;
            }
            if let Ask::Save { folder, name } = ask {
                dialog.SetFileName(&HSTRING::from(&name))?;
                // Without the folder, the dialog starts where the last one was.
                let folder = folder.and_then(|folder| SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(&*folder), None).ok());
                if let Some(folder) = folder {
                    dialog.SetFolder(&folder)?;
                }
            }
            match dialog.Show((!owner.is_invalid()).then_some(owner)) {
                Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(None),
                shown => shown?,
            }
            let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = String::from_utf16_lossy(name.as_wide()).into();
            CoTaskMemFree(Some(name.as_ptr().cast()));
            Ok(Some(path))
        }
    }
}

#[cfg(target_os = "macos")]
mod os {
    use super::{Answer, Ask};
    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSModalResponseOK, NSOpenPanel, NSSavePanel};
    use objc2_foundation::{NSString, NSURL, ns_string};
    use std::cell::Cell;

    pub fn ask(ask: Ask, then: impl FnOnce(Answer) + Send + 'static) {
        let Some(main) = MainThreadMarker::new() else { return then(Err("Not on the main thread.".into())) };
        let panel = match ask {
            Ask::Open => {
                let panel = NSOpenPanel::openPanel(main);
                panel.setPrompt(Some(ns_string!("Open")));
                panel.into_super()
            }
            Ask::Folder => {
                let panel = NSOpenPanel::openPanel(main);
                panel.setCanChooseFiles(false);
                panel.setCanChooseDirectories(true);
                panel.setCanCreateDirectories(true);
                panel.setPrompt(Some(ns_string!("Choose")));
                panel.setMessage(Some(ns_string!("Save folder")));
                panel.into_super()
            }
            Ask::Save { folder, name } => {
                let panel = NSSavePanel::savePanel(main);
                panel.setNameFieldStringValue(&NSString::from_str(&name));
                if let Some(folder) = folder {
                    panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(&folder.to_string_lossy()))));
                }
                panel
            }
        };
        #[allow(deprecated, reason = "its replacement only asks the app in front to give way")]
        NSApplication::sharedApplication(main).activateIgnoringOtherApps(true);
        let (chosen, then) = (panel.clone(), Cell::new(Some(then)));
        let done = RcBlock::new(move |response| {
            let path = (response == NSModalResponseOK).then(|| chosen.URL()?.path()).flatten();
            if let Some(then) = then.take() {
                then(Ok(path.map(|path| path.to_string().into())));
            }
        });
        panel.beginWithCompletionHandler(&done);
    }
}
