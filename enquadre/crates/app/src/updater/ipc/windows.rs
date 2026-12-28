//! A hidden window of the tray takes the request as `WM_COPYDATA`; the answer comes as a file, announced
//! by an event, because an update takes longer than a message may.

use super::{
    super::{config, updates_folder},
    Request, trouble,
};
use crate::log;
use enquadre_core::update::{
    self, COPYDATA_ACCEPTED, MAX_IPC_BYTES, Platform, Release, TrayDispatch, TrayRequest, TraySight, UPDATE_COPYDATA_TAG, tray_dispatch,
};
use std::{
    cell::RefCell,
    fs,
    io::Write,
    path::PathBuf,
    ptr::{null, null_mut},
    sync::atomic::{AtomicIsize, AtomicU64, Ordering},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WPARAM},
        System::{
            DataExchange::COPYDATASTRUCT,
            LibraryLoader::GetModuleHandleW,
            Threading::{CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, OpenEventW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE, SetEvent, WaitForSingleObject},
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetMessageW, MSG, PostMessageW, RegisterClassW, SMTO_ABORTIFHUNG,
            SendMessageTimeoutW, WM_CLOSE, WM_COPYDATA, WNDCLASSW, WS_POPUP,
        },
    },
    core::PCWSTR,
    w,
};

const CLASS: PCWSTR = w!("Enquadre.Updates");
/// Every tray holds it.
const MUTEX: PCWSTR = w!("Local\\Enquadre.Tray");

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle this module opened, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

fn reply_file(id: &str) -> PathBuf {
    updates_folder().join(format!("reply-{id}.json"))
}

fn event_name(id: &str) -> Vec<u16> {
    format!("Local\\Enquadre.Update.{id}").encode_utf16().chain([0]).collect()
}

/// The id of the request, which the core checked.
pub struct Answer(String);

impl Answer {
    pub fn send(self, reply: &[u8]) {
        let folder = updates_folder();
        let _ = fs::create_dir_all(&folder);
        if let Ok(mut file) = tempfile::NamedTempFile::new_in(&folder)
            && file.write_all(reply).is_ok()
        {
            let _ = file.persist(reply_file(&self.0));
        }
        // SAFETY: the name ends in NUL and outlives the call.
        let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, event_name(&self.0).as_ptr()) };
        if !event.is_null() {
            let event = Handle(event);
            // SAFETY: an open event.
            unsafe { SetEvent(event.0) };
        }
    }
}

// ---- The tray's side

static WINDOW: AtomicIsize = AtomicIsize::new(0);

type Take = Box<dyn Fn(Request) + Send>;

thread_local! {
    static TAKE: RefCell<Option<Take>> = const { RefCell::new(None) };
}

pub fn serve(take: Take) {
    std::thread::spawn(move || {
        TAKE.set(Some(take));
        // SAFETY: the class, its procedure and every string are static. The mutex stays open until the
        // process ends, which is what it tells.
        unsafe {
            CreateMutexW(null(), 0, MUTEX);
            let instance = GetModuleHandleW(null());
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(procedure), hInstance: instance, lpszClassName: CLASS, ..Default::default() });
            // Never shown. Not a message-only window, which `FindWindowW` doesn't see.
            let window = CreateWindowExW(0, CLASS, w!("Enquadre"), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), instance, null());
            WINDOW.store(window as isize, Ordering::SeqCst);
            let mut message = MSG::default();
            while !window.is_null() && GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
    });
}

pub fn stop() {
    let window = WINDOW.swap(0, Ordering::SeqCst) as HWND;
    if !window.is_null() {
        // SAFETY: posting to a window, even one that is gone, is always allowed.
        unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_COPYDATA {
        return request(l).map_or(0, |()| COPYDATA_ACCEPTED as LRESULT);
    }
    // SAFETY: the system's own arguments.
    unsafe { DefWindowProcW(window, message, w, l) }
}

fn request(l: LPARAM) -> Option<()> {
    if l == 0 {
        return None;
    }
    // SAFETY: with `WM_COPYDATA`, `l` points to this structure and it to `cbData` bytes, until we return.
    let bytes = unsafe {
        let data = &*(l as *const COPYDATASTRUCT);
        if data.dwData != UPDATE_COPYDATA_TAG || data.lpData.is_null() || data.cbData as usize > MAX_IPC_BYTES {
            return None;
        }
        std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize)
    };
    let request = log::answer(config().read_tray_request(bytes)).flatten()?;
    TAKE.with_borrow(|take| take.as_ref().map(|take| take(Request { release: request.release, answer: Answer(request.reply_id) })))
}

// ---- Settings' side

pub fn ask(release: &Release) -> TrayDispatch {
    let start = Instant::now();
    loop {
        // SAFETY: static strings; the mutex handle is closed at once.
        let (window, is_running) = unsafe {
            let mutex = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, MUTEX);
            let is_running = !mutex.is_null();
            if is_running {
                drop(Handle(mutex));
            }
            (FindWindowW(CLASS, null()), is_running)
        };
        let sight = if window.is_null() { TraySight::NotYet } else { TraySight::Reached };
        match tray_dispatch(is_running, sight, start.elapsed()) {
            Ok(TrayDispatch::Send) => return send(window, release),
            Ok(TrayDispatch::Retry) => std::thread::sleep(Duration::from_millis(50)),
            Ok(answer) => return answer,
            Err(trap) => return trouble(trap),
        }
    }
}

fn send(window: HWND, release: &Release) -> TrayDispatch {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    // SAFETY: the name ends in NUL and outlives the call.
    let event = unsafe { CreateEventW(null(), 1, 0, event_name(&id).as_ptr()) };
    if event.is_null() {
        return trouble("Could not coordinate update with the Enquadre tray.");
    }
    let event = Handle(event);
    let payload = match (TrayRequest { reply_id: id.clone(), release: release.clone() }).encode() {
        Ok(payload) => payload,
        Err(trap) => return trouble(trap),
    };
    let Ok(length) = u32::try_from(payload.len()) else { return trouble("Update request payload is too large.") };
    let data = COPYDATASTRUCT { dwData: UPDATE_COPYDATA_TAG, cbData: length, lpData: payload.as_ptr().cast_mut().cast() };
    let mut result = 0;
    // SAFETY: `data` and the payload it points to outlive the call, which the receiver only reads.
    let sent = unsafe { SendMessageTimeoutW(window, WM_COPYDATA, 0, (&raw const data) as LPARAM, SMTO_ABORTIFHUNG, 5_000, &mut result) };
    if let Err(error) = update::copydata_result((sent != 0).then_some(result)) {
        return trouble(error);
    }
    // SAFETY: an open event.
    unsafe { WaitForSingleObject(event.0, super::super::ANSWER_LIMIT.as_millis() as u32) };
    let reply = fs::read_to_string(reply_file(&id)).ok();
    let _ = fs::remove_file(reply_file(&id));
    update::read_tray_reply(Platform::current(), reply.as_deref()).unwrap_or_else(trouble)
}
