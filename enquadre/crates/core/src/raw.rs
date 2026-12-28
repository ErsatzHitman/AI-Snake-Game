//! The pieces every binding uses: trap checks, the byte sink and slices.

use std::{cell::Cell, ffi::{CStr, c_char, c_void}, fmt, marker::PhantomData};

/// Lets a value move to another thread but not be shared: the core refuses a handle in use, so two
/// threads that read through `&self` would get in each other's way.
pub type OneAtATime = PhantomData<Cell<()>>;

pub type Sink = extern "C" fn(*mut c_void, *const u8, usize);

unsafe extern "C" {
    fn blood_last_trap_code() -> i32;
    fn blood_last_trap_msg() -> *const c_char;
}

/// The Blood code stopped at a failed check: an index, an overflow, an assertion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trap {
    pub code: i32,
    pub message: String,
}

impl fmt::Display for Trap {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "core trap {}: {}", self.code, self.message)
    }
}

impl std::error::Error for Trap {}

/// Runs one call into Blood and turns a trap into an error. The code belongs to this thread's
/// last call, so nothing may run between the call and the check.
pub fn call<T>(f: impl FnOnce() -> T) -> Result<T, Trap> {
    let value = f();
    let code = unsafe { blood_last_trap_code() };
    if code == 0 {
        return Ok(value);
    }
    let message = unsafe { blood_last_trap_msg() };
    let message = if message.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned()
    };
    Err(Trap { code, message })
}

extern "C" fn collect(context: *mut c_void, bytes: *const u8, len: usize) {
    let out = unsafe { &mut *context.cast::<Vec<u8>>() };
    if len > 0 {
        out.extend_from_slice(unsafe { std::slice::from_raw_parts(bytes, len) });
    }
}

/// Runs a call that emits its result through a sink. Returns the call's own value and the bytes.
pub fn collected<T>(f: impl FnOnce(Sink, *mut c_void) -> T) -> Result<(T, Vec<u8>), Trap> {
    let mut out = Vec::new();
    let value = call(|| f(collect, (&raw mut out).cast()))?;
    Ok((value, out))
}
