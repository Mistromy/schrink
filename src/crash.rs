//! When Schrink fails, it says so in a message box and writes the details to
//! %APPDATA%\schrink\crash.log, which can be sent along with a bug report.
//! Covers Rust errors (panics), crashes inside the C codec libraries, a codec DLL that is
//! missing, and the window or GPU failing to start.
use std::{
    ffi::c_void,
    fmt::Write as _,
    io::Write as _,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetUnhandledExceptionFilter(filter: Option<ExceptionFilter>) -> Option<ExceptionFilter>;
    fn GetModuleHandleExW(flags: u32, address: *const c_void, module: *mut *mut c_void) -> i32;
    fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
    fn GetLocalTime(time: *mut [u16; 8]);
    fn RtlCaptureStackBackTrace(
        skip: u32,
        count: u32,
        frames: *mut *mut c_void,
        hash: *mut u32,
    ) -> u16;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(window: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

type ExceptionFilter = unsafe extern "system" fn(*const ExceptionPointers) -> i32;

/// EXCEPTION_POINTERS; only the record is read.
#[repr(C)]
struct ExceptionPointers {
    record: *const ExceptionRecord,
    context: *const c_void,
}

/// The start of EXCEPTION_RECORD.
#[repr(C)]
struct ExceptionRecord {
    code: u32,
    flags: u32,
    next: *const ExceptionRecord,
    address: *const c_void,
}

/// Only the first failure is reported; what follows is usually a consequence.
static REPORTED: AtomicBool = AtomicBool::new(false);

pub fn log_path() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("schrink");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("crash.log"))
}

/// Starts watching for failures. Call first thing in `main`.
pub fn install() {
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        let thread = thread.name().unwrap_or("unnamed").to_owned();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".into());
        let place = info.location().map_or("unknown place".into(), |l| {
            format!("{}:{}", l.file(), l.line())
        });
        let details = format!(
            "Panic in thread '{thread}' at {place}:\n{message}\n\nStack:\n{}",
            stack()
        );
        // Panics while encoding are caught and shown in the window as an error, so they are
        // only logged. One on the main thread ends the program.
        if thread == "main" {
            report(
                &format!("Schrink stopped because of an error:\n\n{message}"),
                &details,
            );
        } else {
            write_log(&details);
        }
    }));
    // SAFETY: registers a function that only reads the exception record it is given.
    unsafe {
        SetUnhandledExceptionFilter(Some(on_crash));
    }
}

/// A crash outside Rust's control, for example inside a codec DLL.
unsafe extern "system" fn on_crash(pointers: *const ExceptionPointers) -> i32 {
    const CONTINUE_SEARCH: i32 = 0;
    // SAFETY: Windows passes valid pointers to the filter.
    let record = unsafe { pointers.as_ref().and_then(|p| p.record.as_ref()) };
    let Some(record) = record else {
        return CONTINUE_SEARCH;
    };
    let what = match record.code {
        0xC000_0005 => "it accessed memory it should not (access violation)",
        0xC000_00FD => "it ran out of stack space",
        0xC000_001D => "the processor does not support an instruction it uses",
        0xC06D_007E => "a DLL it needs is missing from the Schrink folder",
        0xC06D_007F => "a DLL in the Schrink folder is the wrong version",
        _ => "of an unexpected error",
    };
    let module = module_of(record.address);
    let text = format!("Schrink stopped because {what}.\n\nIn: {module}");
    let details = format!(
        "Crash: exception 0x{:08X} in {module}\n\nStack:\n{}",
        record.code,
        stack()
    );
    report(&text, &details);
    // Windows then ends the program as usual.
    CONTINUE_SEARCH
}

/// The calls that led here, one "file + offset" per line. With the matching schrink.pdb,
/// the offsets in schrink.exe can be turned into function names and lines.
fn stack() -> String {
    let mut frames = [std::ptr::null_mut(); 48];
    // SAFETY: the buffer's length is passed along.
    let count = unsafe {
        RtlCaptureStackBackTrace(
            1,
            frames.len() as u32,
            frames.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    };
    let mut text = String::new();
    for frame in &frames[..count as usize] {
        let _ = writeln!(text, "  {}", module_of(*frame));
    }
    text
}

/// "name.dll + 0x1234" for a code address.
fn module_of(address: *const c_void) -> String {
    const FROM_ADDRESS: u32 = 0x4;
    const UNCHANGED_REFCOUNT: u32 = 0x2;
    let mut module = std::ptr::null_mut();
    // SAFETY: plain out-parameters.
    let found =
        unsafe { GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, address, &mut module) };
    if found == 0 {
        return format!("{address:?}");
    }
    let mut name = [0u16; 260];
    // SAFETY: the buffer's length is passed along.
    let len = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) };
    let path = String::from_utf16_lossy(&name[..len as usize]);
    let file = path.rsplit('\\').next().unwrap_or(&path).to_owned();
    let offset = address as usize - module as usize;
    format!("{file} + 0x{offset:X}")
}

/// The graphics API in use, while starting: errors before the first frame are most likely
/// the graphics driver, so their message says how to switch.
static GRAPHICS: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn set_graphics(name: &str) {
    *GRAPHICS.lock().unwrap_or_else(|e| e.into_inner()) = Some(name.to_owned());
}

/// The first frame was drawn: the graphics API works.
pub fn started() {
    GRAPHICS.lock().unwrap_or_else(|e| e.into_inner()).take();
}

/// How to switch to another graphics API, while still starting.
fn graphics_hint() -> Option<String> {
    let current = GRAPHICS.lock().ok()?.clone()?;
    let others: Vec<String> = crate::config::GRAPHICS
        .iter()
        .filter(|g| g.0 != current)
        .map(|g| format!("graphics={} ({})", g.0, g.1))
        .collect();
    let file = crate::config::settings_path()
        .map_or("settings.txt in %APPDATA%\\schrink".to_owned(), |p| {
            p.display().to_string()
        });
    Some(format!(
        "This is often the graphics driver. Schrink can use another graphics API: open\n{file}\n\
         in a text editor, change the line graphics={current} to {}, save it and start \
         Schrink again.",
        others.join(" or ")
    ))
}

/// The window or GPU could not start.
pub fn startup_failed(error: &dyn std::fmt::Display) {
    report(
        &format!("Schrink could not start:\n\n{error}"),
        &format!("Startup failed: {error}"),
    );
}

/// Writes the log and shows a message box, once.
fn report(text: &str, details: &str) {
    if REPORTED.swap(true, Ordering::SeqCst) {
        return;
    }
    write_log(details);
    // The message box must not sit behind the splash.
    crate::splash::close();
    let mut text = text.to_owned();
    if let Some(hint) = graphics_hint() {
        let _ = write!(text, "\n\n{hint}");
    }
    if let Some(path) = log_path() {
        let _ = write!(text, "\n\nDetails were saved to:\n{}", path.display());
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    const MB_ICONERROR: u32 = 0x10;
    // SAFETY: both strings are null-terminated and live through the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(&text).as_ptr(),
            wide("Schrink").as_ptr(),
            MB_ICONERROR,
        );
    }
}

/// Appends an entry with the time, version and Windows build.
fn write_log(details: &str) {
    let Some(path) = log_path() else {
        return;
    };
    let mut t = [0u16; 8];
    // SAFETY: SYSTEMTIME is eight u16 values.
    unsafe { GetLocalTime(&mut t) };
    let entry = format!(
        "==== {:04}-{:02}-{:02} {:02}:{:02}:{:02}, Schrink {}, {} ====\n{details}\n\n",
        t[0],
        t[1],
        t[3],
        t[4],
        t[5],
        t[6],
        env!("CARGO_PKG_VERSION"),
        windows_version()
    );
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = f.write_all(entry.as_bytes());
    }
}

/// For example "Windows 10.0.26200".
fn windows_version() -> String {
    #[repr(C)]
    struct Version {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        service_pack: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut Version) -> i32;
    }
    let mut v = Version {
        size: size_of::<Version>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        service_pack: [0; 128],
    };
    // SAFETY: the struct is OSVERSIONINFOW with its size set.
    unsafe { RtlGetVersion(&mut v) };
    format!("Windows {}.{}.{}", v.major, v.minor, v.build)
}
