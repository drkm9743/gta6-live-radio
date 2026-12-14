//! The Windows side: `DllMain`, finding the title's image, swapping its import slots, the log file.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::apu::{self, ApuResult, ConnectInput};
use crate::live_radio;
use crate::pe::{self, Image};

type Handle = isize;

#[repr(C)]
struct ModuleInfo {
    base: *mut c_void,
    size: u32,
    entry: *mut c_void,
}

#[cfg_attr(windows, link(name = "kernel32"))]
unsafe extern "system" {
    fn GetCurrentProcess() -> Handle;
    fn K32EnumProcessModules(process: Handle, modules: *mut Handle, bytes: u32, needed: *mut u32) -> i32;
    fn K32GetModuleInformation(process: Handle, module: Handle, info: *mut ModuleInfo, bytes: u32) -> i32;
    fn GetModuleFileNameW(module: Handle, name: *mut u16, size: u32) -> u32;
    fn WriteProcessMemory(
        process: Handle,
        at: *mut c_void,
        from: *const c_void,
        size: usize,
        written: *mut usize,
    ) -> i32;
    fn DisableThreadLibraryCalls(module: Handle) -> i32;
    fn VirtualProtect(address: *const c_void, size: usize, protect: u32, old: *mut u32) -> i32;
    fn GetLastError() -> u32;
}

const DLL_PROCESS_ATTACH: u32 = 1;
const PAGE_READWRITE: u32 = 0x04;

type ConnectFn = unsafe extern "system" fn(*const ConnectInput, *mut c_void, *mut *mut c_void) -> i32;
type DequeueFn = unsafe extern "system" fn(*mut c_void, *mut ApuResult) -> i32;
type DisconnectFn = unsafe extern "system" fn(*mut c_void) -> i32;

/// VODKA's functions, the slots held before the swap.
static CONNECT: AtomicUsize = AtomicUsize::new(0);
static DEQUEUE: AtomicUsize = AtomicUsize::new(0);
static DISCONNECT: AtomicUsize = AtomicUsize::new(0);

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(module: Handle, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        // SAFETY: our own module handle.
        unsafe { DisableThreadLibraryCalls(module) };
        // The thread starts once the loader is done with us; it never calls back into the loader's lock.
        let _ = std::thread::Builder::new().name("kultura-breakz".into()).spawn(|| {
            let _ = std::panic::catch_unwind(watch);
        });
    }
    1
}

fn module_path(module: Handle) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32_768];
    // SAFETY: a buffer of the size given.
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

fn modules() -> Vec<Handle> {
    let mut list = vec![0 as Handle; 1024];
    let mut needed = 0u32;
    loop {
        let bytes = (list.len() * size_of::<Handle>()) as u32;
        // SAFETY: a buffer of `bytes` bytes.
        if unsafe { K32EnumProcessModules(GetCurrentProcess(), list.as_mut_ptr(), bytes, &mut needed) } == 0 {
            return Vec::new();
        }
        let count = needed as usize / size_of::<Handle>();
        if count <= list.len() {
            list.truncate(count);
            return list;
        }
        list.resize(count, 0);
    }
}

/// A module mapped in this process, read in place.
struct Mapped {
    base: usize,
    size: u32,
}

impl Mapped {
    fn of(module: Handle) -> Option<Mapped> {
        let mut info = ModuleInfo {
            base: std::ptr::null_mut(),
            size: 0,
            entry: std::ptr::null_mut(),
        };
        // SAFETY: plain query into a struct of the size given.
        let ok =
            unsafe { K32GetModuleInformation(GetCurrentProcess(), module, &mut info, size_of::<ModuleInfo>() as u32) };
        (ok != 0 && !info.base.is_null()).then_some(Mapped {
            base: info.base as usize,
            size: info.size,
        })
    }
}

impl Image for Mapped {
    fn size(&self) -> u32 {
        self.size
    }
    fn read(&self, rva: u32, out: &mut [u8]) -> bool {
        let Some(end) = (rva as usize).checked_add(out.len()) else {
            return false;
        };
        if end > self.size as usize {
            return false;
        }
        // SAFETY: inside the mapped image, whose pages stay mapped while the process runs.
        unsafe { std::ptr::copy_nonoverlapping((self.base + rva as usize) as *const u8, out.as_mut_ptr(), out.len()) };
        true
    }
}

fn slot(image: &Mapped, rva: u32) -> &'static AtomicU64 {
    // SAFETY: an import slot inside the image: 8 bytes, 8-byte aligned (checked by `pe`), mapped for the run.
    unsafe { &*((image.base + rva as usize) as *const AtomicU64) }
}

/// Puts `ours` in the slot if it still holds `theirs`: as VODKA writes its own import hooks (the page made writable
/// for the write, then put back), else through `WriteProcessMemory`.
fn swap(image: &Mapped, rva: u32, theirs: u64, ours: usize) -> Result<(), String> {
    let at = slot(image, rva);
    let address = (image.base + rva as usize) as *mut c_void;
    let mut old = 0;
    // SAFETY: the slot's 8 bytes, inside the image.
    if unsafe { VirtualProtect(address, 8, PAGE_READWRITE, &mut old) } != 0 {
        let done = at.compare_exchange(theirs, ours as u64, Ordering::AcqRel, Ordering::Acquire);
        let mut ignored = 0;
        // SAFETY: putting back the protection we changed.
        unsafe { VirtualProtect(address, 8, old, &mut ignored) };
        return done
            .map(|_| ())
            .map_err(|now| format!("the slot changed meanwhile ({now:#x})"));
    }
    // SAFETY: plain query of this thread's last error.
    let protect_error = unsafe { GetLastError() };
    let value = ours as u64;
    let mut written = 0usize;
    // SAFETY: 8 bytes of our own process, inside the image; `value` lives across the call.
    let ok = unsafe { WriteProcessMemory(GetCurrentProcess(), address, (&raw const value).cast(), 8, &mut written) };
    if ok != 0 && written == 8 && at.load(Ordering::Acquire) == value {
        return Ok(());
    }
    // SAFETY: as above.
    let write_error = unsafe { GetLastError() };
    Err(format!(
        "VirtualProtect error {protect_error}, WriteProcessMemory error {write_error}"
    ))
}

/// Bytes of the image's import slots, around `slots`: to see VODKA done with them.
fn slot_pages(image: &Mapped, slots: &[pe::Slot]) -> Vec<u8> {
    let lo = slots.iter().map(|s| s.rva).min().unwrap_or(0) & !0xfff;
    let hi = slots
        .iter()
        .map(|s| s.rva + 8)
        .max()
        .unwrap_or(0)
        .next_multiple_of(0x1000)
        .min(image.size);
    let mut out = vec![0; hi.saturating_sub(lo) as usize];
    image.read(lo, &mut out);
    out
}

fn log_file() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("gta6-live-radio");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("kultura-breakz.log"))
}

fn start_log() {
    let Some(path) = log_file() else { return };
    let Ok(file) = std::fs::File::create(&path) else { return };
    let _ = tracing_subscriber::fmt()
        .with_writer(std::sync::Mutex::new(file))
        .with_ansi(false)
        .with_target(false)
        .with_max_level(tracing::Level::INFO)
        .try_init();
}

const WANTED: [&str; 3] = ["XApuConnect", "XApuDequeueResult", "XApuDisconnect"];

fn watch() {
    start_log();
    tracing::info!("kultura-breakz {}: loaded", env!("CARGO_PKG_VERSION"));
    let exe = module_path(0).and_then(|p| std::fs::read(p).ok());
    if exe.as_deref().is_some_and(crate::has_live_radio_built_in) {
        tracing::warn!(
            "this vodka.exe has the live radio built in (the patch): the mod stays off; use one or the other"
        );
        return;
    }
    if !crate::configured() {
        tracing::warn!(
            "LARP_LIVE_RADIO_INDEX / LARP_LIVE_RADIO_URL are not set: the mod stays off (scripts/Set-LiveRadio.ps1 -Vodka)"
        );
        return;
    }
    // The index is some 10 MB: read now, on its own thread, while VODKA starts.
    live_radio::prepare();

    let started = Instant::now();
    let mut seen: Vec<Handle> = Vec::new();
    while started.elapsed() < Duration::from_secs(1800) {
        for module in modules() {
            if seen.contains(&module) {
                continue;
            }
            let Some(path) = module_path(module) else { continue };
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if !name.starts_with("larp-image-") {
                seen.push(module);
                continue;
            }
            let Some(image) = Mapped::of(module) else { continue };
            seen.push(module);
            match pe::import_slots(&image, "xapu", &WANTED) {
                Ok(slots) if slots.iter().any(|s| s.name == "XApuDequeueResult") => {
                    tracing::info!(image = %name, "the title's image: {} xapu.dll imports to take over", slots.len());
                    if hook(&image, &slots) {
                        return;
                    }
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(image = %name, "could not read its imports: {e}"),
            }
        }
        // Tight while VODKA starts (it binds the imports shortly before the title runs), then slower.
        std::thread::sleep(Duration::from_millis(if started.elapsed() < Duration::from_secs(120) {
            1
        } else {
            50
        }));
    }
    tracing::warn!("the title's image was not found: the radio plays as usual");
}

/// Waits for VODKA to bind the slots (it writes all of them in one go) and to be done changing the slots around them
/// (its own hooks, before it starts the title), then swaps them.
fn hook(image: &Mapped, slots: &[pe::Slot]) -> bool {
    let waited = Instant::now();
    while !slots
        .iter()
        .all(|s| pe::is_bound(slot(image, s.rva).load(Ordering::Acquire), image.size))
    {
        if waited.elapsed() > Duration::from_secs(600) {
            tracing::warn!("the title's xapu.dll imports were never bound: the radio plays as usual");
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    // Quiet for 150 ms: no slot nearby changing.
    let mut last = slot_pages(image, slots);
    let mut quiet = Instant::now();
    let settling = Instant::now();
    while quiet.elapsed() < Duration::from_millis(150) && settling.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
        let now = slot_pages(image, slots);
        if now != last {
            last = now;
            quiet = Instant::now();
        }
    }
    tracing::info!(
        ms = waited.elapsed().as_millis() as u64,
        "the title's imports are bound"
    );
    for s in slots {
        let theirs = slot(image, s.rva).load(Ordering::Acquire);
        let (store, ours) = match s.name.as_str() {
            "XApuConnect" => (&CONNECT, connect as ConnectFn as usize),
            "XApuDequeueResult" => (&DEQUEUE, dequeue as DequeueFn as usize),
            "XApuDisconnect" => (&DISCONNECT, disconnect as DisconnectFn as usize),
            _ => continue,
        };
        store.store(theirs as usize, Ordering::Release);
        match swap(image, s.rva, theirs, ours) {
            Ok(()) => tracing::info!(function = %s.name, "taken over"),
            Err(e) => {
                store.store(0, Ordering::Release);
                tracing::warn!(function = %s.name, "could not be taken over: {e}");
            }
        }
    }
    let ok = DEQUEUE.load(Ordering::Acquire) != 0 && CONNECT.load(Ordering::Acquire) != 0;
    if ok {
        tracing::info!("live radio: in place; decoded packets of the station take the stream's sound");
    } else {
        tracing::warn!("live radio: not in place; the radio plays as usual");
    }
    ok
}

unsafe extern "system" fn connect(input: *const ConnectInput, output: *mut c_void, handle: *mut *mut c_void) -> i32 {
    // SAFETY: VODKA's XApuConnect, stored before the swap.
    let theirs: ConnectFn = unsafe { std::mem::transmute(CONNECT.load(Ordering::Acquire)) };
    // SAFETY: the title's arguments, passed on.
    let hr = unsafe { theirs(input, output, handle) };
    if hr == 0 && !input.is_null() && !handle.is_null() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: checked non-null; written by XApuConnect.
            let (options, connection) = unsafe { ((*input).options, *handle as usize) };
            apu::connected(connection, options);
            tracing::info!(options, "the title connected to the decoder");
        }));
    }
    hr
}

unsafe extern "system" fn dequeue(handle: *mut c_void, out: *mut ApuResult) -> i32 {
    // SAFETY: VODKA's XApuDequeueResult, stored before the swap.
    let theirs: DequeueFn = unsafe { std::mem::transmute(DEQUEUE.load(Ordering::Acquire)) };
    // SAFETY: the title's arguments, passed on.
    let hr = unsafe { theirs(handle, out) };
    if hr == 0 && !out.is_null() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: the result just written (unaligned: packed); its pointers are the title's buffers.
            let result = unsafe { out.read_unaligned() };
            unsafe { apu::on_result(handle as usize, &result, live_radio::after_decode) };
        }));
    }
    hr
}

unsafe extern "system" fn disconnect(handle: *mut c_void) -> i32 {
    let _ = std::panic::catch_unwind(|| apu::disconnected(handle as usize));
    // SAFETY: VODKA's XApuDisconnect, stored before the swap.
    let theirs: DisconnectFn = unsafe { std::mem::transmute(DISCONNECT.load(Ordering::Acquire)) };
    // SAFETY: the title's argument, passed on.
    unsafe { theirs(handle) }
}
