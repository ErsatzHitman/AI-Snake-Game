//! Calls every export of the core with wrong, stale and foreign handles, odd lengths, odd numbers and
//! damaged JSON, from one thread and from many.

use enquadre_core::{capture, config, edit, media, probe, render, update};
use sha2::Digest;
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    ffi::{CStr, c_char, c_void},
    fmt,
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};
use tear_pbt::prelude::*;

type Sink = extern "C" fn(*mut c_void, *const u8, usize);

unsafe extern "C" {
    fn blood_last_trap_code() -> i32;
    fn blood_last_trap_msg() -> *const c_char;
}

const FONT: &[u8] = include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf");

// ---- the table of exports -----------------------------------------------------------------------

struct Export {
    name: &'static str,
    /// The letters of `table.rs`.
    args: &'static str,
    ret: &'static str,
    call: unsafe fn(&mut Frame) -> i128,
}

/// What an export returns, as one kind of number.
trait Number {
    fn number(self) -> i128;
}

macro_rules! numbers {
    ($($t:ty),*) => { $(impl Number for $t { fn number(self) -> i128 { self as i128 } })* };
}
numbers!(u64, i64, u32, i32, bool);

impl Number for () {
    fn number(self) -> i128 {
        1
    }
}

macro_rules! ret {
    (none) => { () };
    ($t:ident) => { $t };
}

/// Spells out one export: its declaration for the linker and a call that takes a frame's arguments.
macro_rules! export {
    ($name:ident $ret:ident [] [$($types:ty,)*] [$($take:ident)*]) => {{
        unsafe extern "C" { fn $name($(_: $types),*) -> ret!($ret); }
        unsafe fn call(frame: &mut Frame) -> i128 {
            let _ = &frame;
            unsafe { $name($(frame.$take()),*) }.number()
        }
        call
    }};
    ($name:ident $ret:ident [h $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* u64,] [$($take)* handle]) };
    ($name:ident $ret:ident [n $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* u64,] [$($take)* wide]) };
    ($name:ident $ret:ident [w $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* u32,] [$($take)* size]) };
    ($name:ident $ret:ident [i $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* i32,] [$($take)* signed]) };
    ($name:ident $ret:ident [l $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* i64,] [$($take)* long]) };
    ($name:ident $ret:ident [c $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* u8,] [$($take)* small]) };
    ($name:ident $ret:ident [f $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* f32,] [$($take)* float]) };
    ($name:ident $ret:ident [y $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* bool,] [$($take)* flag]) };
    ($name:ident $ret:ident [t $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* *mut u64,] [$($take)* number]) };
    ($name:ident $ret:ident [b $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* *const u8, usize,] [$($take)* bytes len]) };
    ($name:ident $ret:ident [o $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* *mut u8, usize,] [$($take)* room len]) };
    ($name:ident $ret:ident [p $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* *mut u32, usize,] [$($take)* pixels len]) };
    ($name:ident $ret:ident [s $($rest:ident)*] [$($t:tt)*] [$($take:ident)*]) => { export!($name $ret [$($rest)*] [$($t)* Sink, *mut c_void,] [$($take)* sink context]) };
}

macro_rules! exports {
    ($($name:ident($($arg:ident)*) $ret:ident;)*) => {
        static EXPORTS: &[Export] = &[$(Export {
            name: stringify!($name),
            args: concat!($(stringify!($arg)),*),
            ret: stringify!($ret),
            call: export!($name $ret [$($arg)*] [] []),
        }),*];
    };
}

include!("update_abi/table.rs");

fn export(name: &str) -> &'static Export {
    EXPORTS.iter().find(|export| export.name == name).unwrap()
}

/// `(export, which of its byte arguments) -> texts it is really called with`.
static ARGUMENTS: LazyLock<BTreeMap<(String, usize), Vec<String>>> = LazyLock::new(|| {
    let mut out = BTreeMap::<_, Vec<String>>::new();
    for line in include_str!("update_abi/arguments.jsonl").lines() {
        let (name, at, text): (String, usize, String) = serde_json::from_str(line).unwrap();
        out.entry((name, at)).or_default().push(text);
    }
    out
});

// ---- calls --------------------------------------------------------------------------------------

/// One argument to choose: how, and a number to choose with.
type Pick = (u8, u16);

#[derive(Clone)]
struct Call {
    export: usize,
    picks: Vec<Pick>,
}

impl fmt::Debug for Call {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let export = &EXPORTS[self.export];
        write!(f, "{}({}) {:?}", export.name, export.args, &self.picks[..export.args.len()])
    }
}

/// Calls that are mostly about one kind of handle, so that open, stale and foreign ones all come up.
fn calls(most: usize) -> Gen<Vec<Call>> {
    let of = |list: Vec<usize>| gens::usize_range(0..=list.len() - 1).map(move |at| list[at]);
    let all = || 0..EXPORTS.len();
    let kinds = ["capture", "config", "edit", "media", "render", "update_checker", "update_installer", "update_sha256", "probe"];
    gens::constant_from(kinds).flat_map(move |kind| {
        let makes: Vec<usize> = all().filter(|at| opens(EXPORTS[*at].name)).collect();
        let (own, takes): (Vec<usize>, Vec<usize>) = (
            makes.iter().copied().filter(|at| kind_of(EXPORTS[*at].name) == kind).collect(),
            all().filter(|at| kind_of(EXPORTS[*at].name) == kind && EXPORTS[*at].args.starts_with('h')).collect(),
        );
        let export = gens::frequency([(3, of(own.clone())), (1, of(makes)), (8, of(takes)), (3, of(all().collect()))]);
        let call = |export: Gen<usize>| {
            let picks = gens::vec(gens::tuple((u8::arbitrary(), u16::arbitrary())), 16..=16);
            gens::tuple((export, picks)).map(|(export, picks)| Call { export, picks })
        };
        gens::tuple((call(of(own.clone())), gens::vec(call(export), 0..=most - 1))).map(|(first, rest)| std::iter::once(first).chain(rest).collect())
    })
}

/// Whether the export makes a handle.
fn opens(name: &str) -> bool {
    name.ends_with("_new") && !name.contains("document")
}

/// The arguments of one call as C sees them, taken from left to right.
#[derive(Default)]
struct Frame {
    handles: Vec<u64>,
    numbers: Vec<u64>,
    floats: Vec<f32>,
    slices: Vec<(*mut c_void, usize)>,
    told: Vec<Vec<u8>>,
    /// What the sink does with the handle it was called about, and whether that traps.
    meanwhile: Option<(&'static Export, u64, bool)>,
    at: [usize; 4],
    /// Keeps the slices alive.
    storage: Vec<Vec<u32>>,
    fenced: Vec<Fenced>,
    /// Whether some slice is null with a length, which must trap.
    is_broken: bool,
    text: Vec<String>,
}

/// The result of a call from a sink that trapped.
const TRAPPED: i128 = i128::MIN;

thread_local! {
    static REENTERED: Cell<Option<i128>> = const { Cell::new(None) };
}

extern "C" fn collect(context: *mut c_void, bytes: *const u8, len: usize) {
    let frame = unsafe { &mut *context.cast::<Frame>() };
    frame.told.push(if len == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec() });
    if let Some((export, handle, traps)) = frame.meanwhile.take() {
        let mut inner = Frame { handles: vec![handle], numbers: vec![0; 16], floats: vec![1.; 16], ..Frame::default() };
        for _ in 0..4 {
            inner.slice(b"{}".to_vec());
        }
        if traps {
            inner.slices.fill((std::ptr::null_mut(), 3));
        }
        let result = unsafe { (export.call)(&mut inner) };
        REENTERED.set(Some(if traps && trap().is_some() { TRAPPED } else { result }));
    }
}

impl Frame {
    fn next<T: Copy>(list: &[T], at: &mut usize) -> T {
        *at += 1;
        list[*at - 1]
    }
    fn handle(&mut self) -> u64 {
        Self::next(&self.handles, &mut self.at[0])
    }
    fn wide(&mut self) -> u64 {
        Self::next(&self.numbers, &mut self.at[1])
    }
    fn size(&mut self) -> u32 {
        self.wide() as u32
    }
    fn signed(&mut self) -> i32 {
        self.wide() as i32
    }
    fn long(&mut self) -> i64 {
        self.wide() as i64
    }
    fn small(&mut self) -> u8 {
        self.wide() as u8
    }
    fn flag(&mut self) -> bool {
        self.wide() & 1 == 1
    }
    fn float(&mut self) -> f32 {
        Self::next(&self.floats, &mut self.at[2])
    }
    fn bytes(&mut self) -> *const u8 {
        self.slices[self.at[3]].0.cast()
    }
    fn room(&mut self) -> *mut u8 {
        self.slices[self.at[3]].0.cast()
    }
    fn pixels(&mut self) -> *mut u32 {
        self.slices[self.at[3]].0.cast()
    }
    fn len(&mut self) -> usize {
        Self::next(&self.slices, &mut self.at[3]).1
    }
    fn number(&mut self) -> *mut u64 {
        self.storage.push(vec![0; 2]);
        self.storage.last_mut().unwrap().as_mut_ptr().cast()
    }
    fn sink(&mut self) -> Sink {
        collect
    }
    fn context(&mut self) -> *mut c_void {
        (&raw mut *self).cast()
    }

    fn slice(&mut self, bytes: Vec<u8>) {
        let fenced = Fenced::new(&bytes);
        self.slices.push((fenced.bytes.cast(), bytes.len()));
        self.fenced.push(fenced);
    }
}

/// A copy of some bytes that ends where memory ends: one byte read or written past it stops the process.
struct Fenced {
    bytes: *mut u8,
    all: *mut u8,
    size: usize,
}

const PAGE: usize = 1 << 16;

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn mmap(at: *mut c_void, len: usize, protection: i32, flags: i32, file: i32, offset: i64) -> *mut c_void;
    fn mprotect(at: *mut c_void, len: usize, protection: i32) -> i32;
    fn munmap(at: *mut c_void, len: usize) -> i32;
}

impl Fenced {
    fn new(bytes: &[u8]) -> Fenced {
        let room = bytes.len().next_multiple_of(PAGE);
        let size = room + PAGE;
        #[cfg(target_os = "linux")]
        let all = unsafe {
            // Readable and writable, private, no file.
            let all = mmap(std::ptr::null_mut(), size, 3, 0x22, -1, 0).cast::<u8>();
            assert!(all as isize != -1 && mprotect(all.add(room).cast(), PAGE, 0) == 0);
            all
        };
        #[cfg(not(target_os = "linux"))]
        let all = unsafe { std::alloc::alloc(std::alloc::Layout::from_size_align(size, PAGE).unwrap()) };
        unsafe {
            let at = all.add(room - bytes.len());
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len());
            Fenced { bytes: at, all, size }
        }
    }
}

impl Drop for Fenced {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        unsafe { munmap(self.all.cast(), self.size) };
        #[cfg(not(target_os = "linux"))]
        unsafe { std::alloc::dealloc(self.all, std::alloc::Layout::from_size_align(self.size, PAGE).unwrap()) };
    }
}

/// The number of a trap in the call just made, and its message.
fn trap() -> Option<String> {
    let code = unsafe { blood_last_trap_code() };
    (code != 0).then(|| {
        let message = unsafe { blood_last_trap_msg() };
        let message = if message.is_null() { String::new() } else { unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned() };
        format!("trap {code}: {message}")
    })
}

/// The kind of handle an export is about: `edit`, `update_checker`.
fn kind_of(name: &str) -> String {
    let name = name.strip_prefix("enq_").unwrap();
    for kind in ["update_checker", "update_installer", "update_sha256"] {
        if name.starts_with(kind) {
            return kind.into();
        }
    }
    name.split('_').next().unwrap().into()
}

/// The handles so far, as a model of the core's table.
#[derive(Default)]
struct Table {
    open: BTreeMap<u64, String>,
    closed: BTreeSet<u64>,
    /// What the core said last, to be fed back.
    said: Vec<Vec<u8>>,
}

impl Table {
    fn handle(&self, kind: &str, (how, n): Pick) -> u64 {
        let n = usize::from(n);
        let same: Vec<u64> = self.open.iter().filter(|(_, own)| *own == kind).map(|(handle, _)| *handle).collect();
        let foreign: Vec<u64> = self.open.keys().copied().collect();
        let closed: Vec<u64> = self.closed.iter().copied().collect();
        let odd = [0, 1, 2, 12_345, u64::MAX, u64::MAX - 1, 1 << 32, 1 << 63];
        let from = |list: &[u64]| if list.is_empty() { odd[n % odd.len()] } else { list[n % list.len()] };
        match how % 16 {
            0..=10 => from(&same),
            11 | 12 => from(&foreign),
            13 => from(&closed),
            14 => from(&foreign) ^ 1 << (n / 64 % 64),
            _ => odd[n % odd.len()],
        }
    }

    fn bytes(&self, name: &str, at: usize, (how, n): Pick, area: Option<usize>) -> Option<Vec<u8>> {
        let n = usize::from(n);
        if name == "enq_render_new" && how % 8 != 0 {
            return Some(if how % 8 == 1 { FONT[..n * 7 % FONT.len()].to_vec() } else { FONT.to_vec() });
        }
        if let Some(area) = area && how % 16 < 14 {
            // Pixels that fit the size before them, or nearly.
            let off = [0, 0, 0, 0, 1, usize::MAX, 4, 64][usize::from(how) % 8];
            return Some((0..area.wrapping_add(off).min(1 << 20)).map(|i| (i * n) as u8).collect());
        }
        let known = ARGUMENTS.get(&(name.to_owned(), at));
        let own = || known.map_or(&b"{}"[..], |list| list[n % list.len()].as_bytes()).to_vec();
        let any = || {
            let lists: Vec<&String> = ARGUMENTS.values().flatten().collect();
            lists[n % lists.len()].as_bytes().to_vec()
        };
        // Damaged arguments seldom open anything.
        let how = if opens(name) && how % 4 > 0 { 0 } else { how };
        Some(match how % 16 {
            0..=6 => own(),
            7..=9 => damaged(own(), usize::from(how) / 16, n),
            10 => any(),
            11 => self.said.get(n % self.said.len().max(1)).cloned().unwrap_or_default(),
            12 => own().repeat(2),
            13 => {
                let odd = ["", " ", "null", "[]", "{}", "0", "\"\"", "\u{0}", "é漢👩‍👩‍👧e\u{301}", "{\"", "\u{feff}", "1e999", "[[[[", "NaN"];
                odd[n % odd.len()].into()
            }
            14 => [&b"\xff\xfe"[..], b"\xc3", b"\xed\xa0\x80", b"\xf5\x80", &[0; 64], b"\x00\x00\x01\x00"][n % 6].to_vec(),
            _ => return None,
        })
    }
}

/// `text` with a number, a letter or a piece changed.
fn damaged(mut text: Vec<u8>, how: usize, n: usize) -> Vec<u8> {
    if text.is_empty() {
        return text;
    }
    let at = n % text.len();
    let digits: Vec<usize> = (0..text.len()).filter(|i| text[*i].is_ascii_digit() && (*i == 0 || !text[i - 1].is_ascii_digit())).collect();
    match how % 8 {
        0..=4 if !digits.is_empty() => {
            let from = digits[n % digits.len()];
            let to = (from..text.len()).find(|i| !matches!(text[*i], b'0'..=b'9' | b'.' | b'e')).unwrap_or(text.len());
            let odd = [
                "0", "-1", "1", "2147483647", "2147483648", "-2147483649", "4294967295", "4294967296", "9223372036854775807", "-9223372036854775808", "18446744073709551615",
                "18446744073709551616", "1e308", "-1e308", "3.5e38", "1e-45", "0.5", "-0.0", "1e999", "null", "99999", "65536",
            ];
            text.splice(from..to, odd[n / digits.len() % odd.len()].bytes());
        }
        5 => text.truncate(at),
        6 => drop(text.remove(at)),
        _ => text[at] = (n / 256) as u8,
    }
    text
}

fn number(letter: char, (how, n): Pick) -> u64 {
    let n = u64::from(n);
    let odd = match letter {
        'i' => [i32::MIN as u64, i32::MAX as u64, -1i64 as u64, 1 << 20],
        'l' => [i64::MIN as u64, i64::MAX as u64, -1i64 as u64, 1 << 40],
        'w' => [u64::from(u32::MAX), 1 << 31, 32_768, 65_535],
        _ => [u64::MAX, 1 << 63, u64::from(u32::MAX), 1 << 53],
    };
    match how % 16 {
        0..=8 => n % 24,
        9..=11 => n % 300,
        12 => (-((n % 300) as i64)) as u64 & if letter == 'i' || letter == 'l' { u64::MAX } else { 255 },
        _ => odd[(n % 4) as usize],
    }
}

fn float((how, n): Pick) -> f32 {
    let odd = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, f32::MIN, f32::MIN_POSITIVE, -0., 1e10, -1., f32::EPSILON];
    if how % 8 < 6 { f32::from(n % 400) / 8. } else { odd[usize::from(n) % odd.len()] }
}

fn frame(call: &Call, table: &Table) -> Frame {
    let export = &EXPORTS[call.export];
    let mut frame = Frame::default();
    let sizes: Vec<u64> = export.args.chars().zip(&call.picks).filter(|(letter, _)| matches!(letter, 'w' | 'i')).map(|(letter, pick)| number(letter, *pick)).collect();
    let area = |at: usize| {
        let pictures = [
            ("enq_edit_add_layer", 0), ("enq_edit_pixel", 0), ("enq_edit_loupe", 0), ("enq_render_add_layer", 0), ("enq_render_compose", 0), ("enq_render_unoriented", 0), ("enq_render_encode", 0),
            ("enq_render_resized", 0), ("enq_capture_orient", 0), ("enq_capture_orient", 1),
        ];
        pictures.contains(&(export.name, at)).then(|| {
            let side = |i: usize| sizes[i] as u32 as usize;
            side(0).saturating_mul(side(1)).saturating_mul(4).min(1 << 20)
        })
    };
    let mut slices = 0;
    for (letter, pick) in export.args.chars().zip(&call.picks) {
        match letter {
            'h' => {
                frame.handles.push(table.handle(&kind_of(export.name), *pick));
                frame.text.push(format!("handle {:#x}", frame.handles[0]));
            }
            'b' | 'o' | 'p' => {
                let bytes = match letter {
                    'b' => table.bytes(export.name, slices, *pick, area(slices)),
                    'p' => Some(vec![0; if pick.0 % 4 > 0 { 81 * 4 } else { usize::from(pick.1) % 400 * 4 }]),
                    _ => Some(vec![0; area(slices).unwrap_or(usize::from(pick.1) % 2 * 320 * 200 * 4)]),
                };
                match bytes {
                    Some(bytes) => {
                        frame.text.push(if bytes.len() > 3000 { format!("{} bytes", bytes.len()) } else { format!("{:?}", String::from_utf8_lossy(&bytes)) });
                        frame.slice(bytes);
                        if letter == 'p' {
                            frame.slices.last_mut().unwrap().1 /= 4;
                        }
                    }
                    None => {
                        let len = usize::from(pick.1 % 3);
                        frame.is_broken |= len > 0;
                        frame.slices.push((std::ptr::null_mut(), len));
                        frame.text.push(format!("null with {len} bytes"));
                    }
                }
                slices += 1;
            }
            's' | 't' => {}
            'f' => {
                frame.floats.push(float(*pick));
                frame.text.push(format!("{:?}", float(*pick)));
            }
            _ => {
                frame.numbers.push(number(letter, *pick));
                frame.text.push(format!("{}", number(letter, *pick) as i64));
            }
        }
    }
    frame
}

/// Whether the export uses its handle up.
fn closes(name: &str) -> bool {
    name.ends_with("_free") || name == "enq_update_sha256_finish"
}

/// Makes the call and checks it against the table: open handles of the right kind work, others are
/// refused, and nothing but a null slice with a length traps.
fn make(call: &Call, table: &mut Table, meanwhile: Option<(&'static Export, bool)>) -> Result<&'static str, String> {
    let export = &EXPORTS[call.export];
    let kind = kind_of(export.name);
    let mut frame = frame(call, table);
    let handle = frame.handles.first().copied();
    let is_open = handle.is_some_and(|handle| table.open.get(&handle) == Some(&kind));
    frame.meanwhile = meanwhile.zip(handle).filter(|((inner, _), _)| kind_of(inner.name) == kind).map(|((inner, traps), handle)| (inner, handle, traps));
    REENTERED.set(None);
    let start = Instant::now();
    let result = unsafe { (export.call)(&mut frame) };
    let trap = trap();
    let fail = |what: &str| Err(format!("{what}: {}({}) gave {result}", export.name, frame.text.join(", ")));
    if start.elapsed() > Duration::from_secs(5) {
        return fail("the call takes too long");
    }
    if frame.is_broken {
        return if trap.is_some() || (handle.is_some() && !is_open) { Ok("null") } else { fail("a null slice with a length passed") };
    }
    // The number is that of the last call on this thread, which may be the one from the sink.
    if let Some(trap) = trap && REENTERED.get() != Some(TRAPPED) {
        return fail(&trap);
    }
    // The sink runs with the handle still in use or already given back, and may close it in the second case.
    let is_closed_inside = meanwhile.is_some_and(|(inner, _)| closes(inner.name)) && REENTERED.get() == Some(1);
    if frame.told.len() > 1 {
        return fail("the sink ran twice");
    }
    if opens(export.name) {
        if result != 0 {
            let handle = result as u64;
            if table.closed.contains(&handle) || table.open.insert(handle, kind).is_some() {
                return fail("a handle was given out twice");
            }
            return Ok("opened");
        }
        return Ok("not opened");
    }
    let Some(handle) = handle else {
        table.said.extend(frame.told.into_iter().filter(|said| said.len() < 20_000));
        return Ok("free call");
    };
    if !is_open {
        let refusal = match export.name {
            "enq_media_queue_is_idle" => 1,
            "enq_media_queue_next" => 0,
            _ if export.ret.starts_with('i') => -1,
            _ => 0,
        };
        // A lost queue is idle, or the app would wait for it.
        let refused = result == refusal || refusal != 1 && (result == 0 || export.ret.starts_with('i') && result < 0);
        if !frame.told.is_empty() || !refused {
            return fail("a handle that isn't open worked");
        }
        return Ok(if table.open.contains_key(&handle) { "foreign" } else if table.closed.contains(&handle) { "stale" } else { "unknown" });
    }
    if closes(export.name) || is_closed_inside {
        if result == 0 {
            return fail("an open handle can't be closed");
        }
        table.open.remove(&handle);
        table.closed.insert(handle);
        return Ok("closed");
    }
    table.said.extend(frame.told.into_iter().filter(|said| said.len() < 20_000));
    Ok("used")
}

/// Closes what is open, which must work once for each.
fn close(table: Table) {
    for (handle, kind) in table.open {
        let free = export(&format!("enq_{kind}{}_free", if kind == "media" { "_queue" } else if kind == "config" { "_journal" } else { "" }));
        for expected in [1, 0] {
            let mut frame = Frame { handles: vec![handle], ..Frame::default() };
            assert_eq!(unsafe { (free.call)(&mut frame) }, expected, "closing {kind} {handle:#x}");
        }
    }
}

#[test]
fn the_table_lists_every_export() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../core/pkg/enquadre");
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        for part in text.split("@export(\"").skip(1) {
            let (name, rest) = part.split_once("\")").unwrap();
            let sink = "std.ffi.CFn<fn(Option<std.ffi.MutPtr<()>>, [u8])>";
            let rest = rest.split_once("fn ").unwrap().1.replace(sink, "Sink").replace("Option<std.ffi.MutPtr<()>>", "Context");
            let args = rest.split_once('(').unwrap().1.split_once(')').unwrap().0;
            let letters: String = args.split(',').map(str::trim).filter(|arg| !arg.is_empty()).filter_map(|arg| {
                let (name, kind) = arg.split_once(':').unwrap();
                Some(match (name, kind.trim()) {
                    ("handle", _) => 'h',
                    (name, "[u8]") => if name.starts_with("mut ") { 'o' } else { 'b' },
                    (_, "[u32]") => 'p',
                    (name, "u64") => if name.starts_with("mut ") { 't' } else { 'n' },
                    (_, "u32") => 'w',
                    (_, "i32") => 'i',
                    (_, "i64") => 'l',
                    (_, "u8") => 'c',
                    (_, "f32") => 'f',
                    (_, "bool") => 'y',
                    (_, "Sink") => 's',
                    (_, "Context") => return None,
                    other => panic!("{other:?} in {arg}"),
                })
            }).collect();
            found.insert(name.to_owned(), letters);
        }
    }
    let table: BTreeMap<_, _> = EXPORTS.iter().map(|export| (export.name.to_owned(), export.args.to_owned())).collect();
    assert_eq!(table, found);
}

#[tear_pbt::test]
fn no_call_breaks_the_core_or_another_handle() {
    if !is_alone("no_call_breaks_the_core_or_another_handle") {
        return;
    }
    property(calls(25), |cx, calls| {
        let mut table = Table::default();
        // A handle nobody touches must come through everything.
        let mut hash = update::Sha256::new().unwrap();
        hash.push(b"before").unwrap();
        for call in &calls {
            match make(call, &mut table, None) {
                Ok(what) => cx.collect(what),
                Err(problem) => panic!("{problem}"),
            }
        }
        hash.push(b"after").unwrap();
        prop_assert_eq!(hash.finish().unwrap(), sha256(b"beforeafter"));
        close(table);
    })
    .cover("used", 40.)
    .cover("closed", 10.)
    .cover("foreign", 5.)
    .cover("stale", 5.)
    .cover("unknown", 5.)
    .cover("null", 5.)
    .runs(300)
    .check();
}

/// The core refuses a handle in use, so a binding that reads through `&self` must not be shared.
/// This compiles only while none of these is `Sync`.
#[test]
fn bindings_that_read_are_not_shared() {
    trait Shared<T> {
        fn never() {}
    }
    impl<T: ?Sized> Shared<()> for T {}
    impl<T: ?Sized + Sync> Shared<u8> for T {}
    <render::Renderer as Shared<_>>::never();
    <edit::Editor as Shared<_>>::never();
    <capture::Session as Shared<_>>::never();
}

/// Every export in turn, so that none is missed by chance.
#[tear_pbt::test]
fn every_export_takes_any_argument() {
    if !is_alone("every_export_takes_any_argument") {
        return;
    }
    let picks = gens::vec(gens::tuple((u8::arbitrary(), u16::arbitrary())), 16..=16);
    property(picks, |_cx, picks| {
        let mut table = Table::default();
        for round in 0..2 {
            for (at, export) in EXPORTS.iter().enumerate() {
                let mut picks = picks.clone();
                picks.rotate_left(at * (round + 1) % 16);
                let is_new = opens(export.name);
                if round == 0 && is_new {
                    picks = vec![(2, picks[0].1 % 8); 16];
                } else if round == 0 && !export.args.starts_with('h') {
                    continue;
                }
                if round == 0 && export.name.ends_with("_free") {
                    continue;
                }
                if let Err(problem) = make(&Call { export: at, picks }, &mut table, None) {
                    panic!("{problem}");
                }
            }
        }
        close(table);
    })
    .runs(60)
    .check();
}

#[tear_pbt::test]
fn a_sink_that_calls_back_harms_nothing() {
    if !is_alone("a_sink_that_calls_back_harms_nothing") {
        return;
    }
    property(gens::tuple((calls(20), gens::vec(gens::tuple((gens::usize_range(0..=999), gens::u8_range(0..=2))), 20..=20))), |cx, (calls, inner)| {
        let mut table = Table::default();
        for (call, (inner, how)) in calls.iter().zip(inner) {
            let kind = kind_of(EXPORTS[call.export].name);
            let same: Vec<&Export> = EXPORTS.iter().filter(|export| export.args.starts_with('h') && kind_of(export.name) == kind).collect();
            let inner = (!same.is_empty()).then(|| same[inner % same.len()]);
            if let Err(problem) = make(call, &mut table, inner.map(|inner| (inner, how == 0))) {
                panic!("{:?} inside {problem}", inner.map(|inner| inner.name));
            }
            cx.collect(match REENTERED.get() { None => "no call", Some(TRAPPED) => "trapped", Some(0) => "refused", Some(_) => "worked" });
        }
        close(table);
    })
    .cover("refused", 3.)
    .cover("worked", 3.)
    .cover("trapped", 3.)
    .runs(200)
    .check();
}

fn sha256(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

// ---- threads ------------------------------------------------------------------------------------

unsafe extern "C" {
    fn enq_update_sha256_new() -> u64;
    fn enq_update_sha256_push(handle: u64, bytes: *const u8, len: usize) -> bool;
    fn enq_update_sha256_finish(handle: u64, sink: Sink, context: *mut c_void) -> bool;
}

/// Several threads on one handle: a call either has the handle to itself or is refused.
#[tear_pbt::test]
fn threads_take_turns_on_a_handle() {
    property(gens::tuple((gens::usize_range(2..=4), gens::vec(gens::usize_range(1..=3000), 1..=20))), |cx, (threads, sizes)| {
        let handle = unsafe { enq_update_sha256_new() };
        let total = AtomicU64::new(0);
        let refused = AtomicU64::new(0);
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    for size in &sizes {
                        let bytes = vec![b'x'; *size];
                        let worked = unsafe { enq_update_sha256_push(handle, bytes.as_ptr(), bytes.len()) };
                        assert_eq!(trap(), None);
                        if worked { &total } else { &refused }.fetch_add(if worked { *size as u64 } else { 1 }, SeqCst);
                    }
                });
            }
        });
        cx.collect(if refused.into_inner() > 0 { "met" } else { "missed each other" });
        // One of several closers wins.
        let digests: Vec<Vec<u8>> = std::thread::scope(|scope| {
            let closers: Vec<_> = (0..threads).map(|_| scope.spawn(|| {
                let mut frame = Frame::default();
                let worked = unsafe { enq_update_sha256_finish(handle, collect, (&raw mut frame).cast()) };
                assert_eq!(worked, !frame.told.is_empty());
                frame.told.pop()
            })).collect();
            closers.into_iter().filter_map(|closer| closer.join().unwrap()).collect()
        });
        prop_assert_eq!(digests, vec![sha256(&vec![b'x'; total.into_inner() as usize]).into_bytes()]);
    })
    .cover("met", 1.)
    .runs(100)
    .check();
}

fn settings() -> edit::Settings {
    edit::Settings { ask_save: false, confirm_discard: false, quality: 90, ocr_engine: None, paddle: None, exports: 0, star_answered: true }
}

fn editor() -> edit::Editor {
    edit::Editor::new(8, 8, "", &settings(), Duration::ZERO).unwrap().unwrap()
}

/// Any calls from several threads on the same handles, closing included: no call traps, and each handle
/// is closed by one of them at most.
#[tear_pbt::test]
fn threads_share_all_handles_safely() {
    if !is_alone("threads_share_all_handles_safely") {
        return;
    }
    let threads = gens::vec(calls(12), 2..=4);
    property(gens::tuple((calls(10), threads)), |cx, (before, threads)| {
        let mut table = Table::default();
        for call in &before {
            make(call, &mut table, None).unwrap();
        }
        let start = std::sync::Barrier::new(threads.len());
        let (table_now, start) = (&table, &start);
        let closed: Vec<u64> = std::thread::scope(|scope| {
            let threads: Vec<_> = threads.iter().map(|calls| scope.spawn(move || {
                let mut closed = Vec::new();
                start.wait();
                for call in calls {
                    let export = &EXPORTS[call.export];
                    let mut frame = frame(call, table_now);
                    let result = unsafe { (export.call)(&mut frame) };
                    let trap = trap();
                    assert!(trap.is_none() || frame.is_broken, "{trap:?}: {}({})", export.name, frame.text.join(", "));
                    if opens(export.name) && result != 0 {
                        // Not known to the other threads.
                        close(Table { open: [(result as u64, kind_of(export.name))].into(), ..Table::default() });
                    } else if closes(export.name) && result == 1 {
                        closed.push(frame.handles[0]);
                    }
                }
                closed
            })).collect();
            threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
        });
        cx.collect(if closed.is_empty() { "none closed" } else { "closed" });
        for handle in closed {
            prop_assert!(table.open.remove(&handle).is_some(), "{handle:#x} was closed twice or was never open");
        }
        close(table);
    })
    .cover("closed", 5.)
    .runs(200)
    .check();
}

/// What Rust lets move to another thread must work there, and close there.
#[tear_pbt::test]
fn every_binding_works_on_another_thread() {
    property(gens::vec(gens::u8_range(0..=8), 1..=6), |_cx, kinds| {
        for kind in kinds {
            fn moved<T: Send + 'static>(mut value: T, mut use_it: impl FnMut(&mut T) + Send + Copy + 'static) {
                use_it(&mut value);
                let mut value = std::thread::spawn(move || {
                    use_it(&mut value);
                    value
                }).join().expect("it works on another thread");
                use_it(&mut value);
                std::thread::spawn(move || drop(value)).join().unwrap();
            }
            match kind {
                0 => moved(probe::Probe::new().unwrap(), |probe| drop(probe.push(probe::Pt { x: 1., y: 2. }).unwrap())),
                1 => moved(render::Renderer::new(FONT).unwrap().unwrap(), |renderer| assert!(renderer.text_size("a", 12.).unwrap().is_some())),
                2 => moved(editor(), |editor| drop(editor.view().unwrap())),
                3 => moved(capture::Session::new(capture::Options::default()).unwrap(), |session| assert!(!session.state().unwrap().selected)),
                4 => moved(config::Journal::new(1, "app", 10).unwrap(), |journal| drop(journal.write(config::Moment { ts_us: 1, mono_us: 1 }).unwrap())),
                5 => moved(media::Queue::new().unwrap(), |queue| assert!(queue.is_idle().unwrap())),
                6 => moved(update::Checker::new("").unwrap(), |checker| assert!(checker.poll(true, true, "", 5).is_ok())),
                7 => moved(update::Sha256::new().unwrap(), |hash| hash.push(b"x").unwrap()),
                _ => {
                    // Closing really closes, wherever that happens.
                    let handle = unsafe { enq_update_sha256_new() };
                    let free = export("enq_update_sha256_free");
                    let close = move || unsafe { (free.call)(&mut Frame { handles: vec![handle], ..Frame::default() }) };
                    prop_assert_eq!(std::thread::spawn(close).join().unwrap(), 1);
                    prop_assert_eq!(close(), 0);
                }
            }
        }
    })
    .runs(60)
    .check();
}

/// Whether this is the process of its own that `test` starts here, where no other test has handles. A
/// handle with one bit flipped can be one that another test has open.
fn is_alone(test: &str) -> bool {
    if std::env::var_os("TEST_ALONE").is_some() {
        return true;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap()).args([test, "--exact"]).env("TEST_ALONE", "1").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    false
}

/// More handles than the app ever has, opened and closed in bursts: none is given out twice, and those
/// that stay open keep what is theirs.
#[tear_pbt::test]
fn many_handles_at_once() {
    if !is_alone("many_handles_at_once") {
        return;
    }
    // Mostly large ones that mostly stay open, or 10000 at once are too rare.
    let count = gens::frequency([(2, gens::usize_range(6000..=8000)), (1, gens::usize_range(1..=8000))]);
    let keep = gens::frequency([(2, gens::constant(1)), (1, gens::usize_range(1..=9))]);
    let burst = gens::tuple((count, keep));
    property(gens::vec(burst, 1..=5), |cx, bursts| {
        let free = export("enq_update_sha256_free");
        let mut open: Vec<(u64, u32)> = Vec::new();
        let mut seen = BTreeSet::new();
        for (count, keep) in bursts {
            for _ in 0..count {
                let handle = unsafe { enq_update_sha256_new() };
                assert_eq!(trap(), None, "with {} open", open.len());
                prop_assert!(handle != 0, "no handle with {} open", open.len());
                prop_assert!(seen.insert(handle), "{handle:#x} was given out twice");
                let mark = seen.len() as u32;
                assert!(unsafe { enq_update_sha256_push(handle, mark.to_le_bytes().as_ptr(), 4) });
                open.push((handle, mark));
            }
            cx.collect(if open.len() > 10_000 { "over 10000" } else { "fewer" });
            let (stay, close): (Vec<_>, Vec<_>) = open.into_iter().partition(|(_, mark)| (*mark as usize).is_multiple_of(keep));
            for (handle, _) in close {
                let mut frame = Frame { handles: vec![handle], ..Frame::default() };
                assert_eq!(unsafe { (free.call)(&mut frame) }, 1);
            }
            open = stay;
        }
        for (handle, mark) in open {
            let mut frame = Frame::default();
            assert!(unsafe { enq_update_sha256_finish(handle, collect, (&raw mut frame).cast()) });
            prop_assert_eq!(frame.told.pop().unwrap(), sha256(&mark.to_le_bytes()).into_bytes());
        }
    })
    .cover("over 10000", 5.)
    .runs(12)
    .check();
}

/// A slot counts how often it was used and is given up when the count is full: an old handle never
/// means something new.
#[test]
fn a_worn_out_slot_is_given_up() {
    if !is_alone("a_worn_out_slot_is_given_up") {
        return;
    }
    let free = export("enq_update_sha256_free");
    let close = |handle| unsafe { (free.call)(&mut Frame { handles: vec![handle], ..Frame::default() }) };
    let first = unsafe { enq_update_sha256_new() };
    assert_eq!(close(first), 1);
    for n in 0..(1 << 20) + 9 {
        let handle = unsafe { enq_update_sha256_new() };
        assert!(handle != 0 && handle != first, "after {n}");
        assert_eq!(close(handle), 1);
    }
    assert_eq!(close(first), 0);
}

#[test]
fn a_tall_picture_turns_into_a_wide_one_at_once() {
    let image = render::Image { width: 5, height: 32_768, pixels: vec![200; 5 * 32_768 * 4] };
    let start = Instant::now();
    let out = render::resized(&image, 65_535, 1).unwrap().unwrap();
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!((out.width, out.height, out.pixels.iter().all(|value| *value == 200)), (65_535, 1, true));
}

/// The table holds some 65000. Then opening another is an error, and the rest goes on.
#[test]
fn a_full_table_is_an_error() {
    if !is_alone("a_full_table_is_an_error") {
        return;
    }
    let mut open = Vec::new();
    let refused = loop {
        match update::Sha256::new() {
            Ok(hash) => open.push(hash),
            Err(refused) => break refused,
        }
        assert!(open.len() < 1 << 20);
    };
    assert!(open.len() > 60_000 && !refused.to_string().is_empty());
    assert!(edit::Editor::new(8, 8, "", &settings(), Duration::ZERO).is_err());
    let mut hash = open.pop().unwrap();
    hash.push(b"x").unwrap();
    assert_eq!(hash.finish().unwrap(), sha256(b"x"));
    let editor = editor();
    drop(open);
    assert!(editor.view().is_ok() && update::Sha256::new().is_ok());
}

/// Runs in a process of its own, where nothing else takes memory. Only Linux tells how much in `/proc`.
#[cfg(target_os = "linux")]
#[test]
fn calls_keep_no_memory() {
    if !is_alone("calls_keep_no_memory") {
        return;
    }
    let taken = || std::fs::read_to_string("/proc/self/statm").unwrap().split(' ').nth(1).unwrap().parse::<usize>().unwrap() * 4096;
    // Opens what the export needs, calls it with good, damaged and missing arguments, and closes that.
    let round = |at: usize, n: u16| {
        let export = &EXPORTS[at];
        let mut table = Table::default();
        let kind = kind_of(export.name);
        if export.args.starts_with('h') {
            let new = EXPORTS.iter().position(|export| opens(export.name) && kind_of(export.name) == kind).unwrap();
            make(&Call { export: new, picks: vec![(2, 8); 16] }, &mut table, None).unwrap();
        }
        let how = [2, 2, 9, 15][usize::from(n) % 4];
        let mut picks = vec![(how, n / 4 % 16 + 8); 16];
        picks[0].0 = if export.args.starts_with('h') { 2 } else { how };
        make(&Call { export: at, picks }, &mut table, None).unwrap();
        close(table);
    };
    let mut leaks = Vec::new();
    for (at, export) in EXPORTS.iter().enumerate() {
        // As often as fits in the time, at most a thousand times.
        let start = Instant::now();
        let count = (0..500).take_while(|n| {
            round(at, *n);
            start.elapsed() < Duration::from_millis(30)
        }).count() as u16;
        // Caches and the allocator settle; a leak grows each time.
        let grown: Vec<_> = (0..4).map(|_| {
            let before = taken();
            (0..count).for_each(|n| round(at, n));
            taken().saturating_sub(before)
        }).collect();
        if grown.iter().skip(1).all(|bytes| *bytes > usize::from(count) * 32) {
            // On a busy computer the count is so small that a page or two looks like a leak.
            let steady: Vec<_> = (0..3).map(|_| {
                let before = taken();
                (0..1000).for_each(|n| round(at, n));
                taken().saturating_sub(before)
            }).collect();
            if steady.iter().all(|bytes| *bytes > 1000 * 32) { leaks.push((export.name, count, grown, steady)); }
        }
    }
    assert!(leaks.is_empty(), "{leaks:?}");
}

#[test]
fn a_renderer_and_a_probe_may_change_threads() {
    let renderer = render::Renderer::new(FONT).unwrap().unwrap();
    let size = renderer.text_size("a", 12.).unwrap();
    assert!(size.is_some());
    let mut probe = probe::Probe::new().unwrap();
    std::thread::spawn(move || {
        assert_eq!(renderer.text_size("a", 12.).unwrap(), size);
        probe.push(probe::Pt { x: 1., y: 2. }).unwrap();
    })
    .join()
    .unwrap();
}
