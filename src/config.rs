//! Settings kept between runs, as `key=value` lines in %APPDATA%\schrink\settings.txt,
//! and measurements of start time and memory for the ⚙ Settings window.
use std::{collections::BTreeMap, path::PathBuf, str::FromStr, time::Duration};

#[derive(Default)]
pub struct Stored(BTreeMap<String, String>);

/// The graphics APIs: the value in settings.txt ("graphics=") and the name shown.
pub const GRAPHICS: [(&str, &str); 3] = [("gl", "OpenGL"), ("dx12", "DX12"), ("vulkan", "Vulkan")];

/// Where the settings are kept, for messages that point to it.
pub fn settings_path() -> Option<PathBuf> {
    path()
}

fn path() -> Option<PathBuf> {
    let appdata = PathBuf::from(std::env::var_os("APPDATA")?);
    let dir = appdata.join("schrink");
    // Settings from before the app was renamed move over once.
    let old = appdata.join("imageconvert");
    if !dir.exists() && old.is_dir() {
        let _ = std::fs::rename(&old, &dir);
    }
    Some(dir.join("settings.txt"))
}

impl Stored {
    pub fn load() -> Self {
        let text = path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        let pairs = text.lines().filter_map(|line| {
            let (k, v) = line.split_once('=')?;
            Some((k.trim().to_owned(), v.trim().to_owned()))
        });
        Self(pairs.collect())
    }

    pub fn get<T: FromStr>(&self, key: &str) -> Option<T> {
        self.0.get(key)?.parse().ok()
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    /// Saves at once when the value changed.
    pub fn set(&mut self, key: &str, value: impl ToString) {
        let value = value.to_string();
        if self.0.get(key) != Some(&value) {
            self.0.insert(key.to_owned(), value);
            self.save();
        }
    }

    /// Forgets one value, saving at once when it was set.
    pub fn remove(&mut self, key: &str) {
        if self.0.remove(key).is_some() {
            self.save();
        }
    }

    fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Lines without "=" are skipped when loading, so this note survives as a comment.
        let mut text = String::from(
            "# Schrink settings. graphics: gl (OpenGL, the default), dx12 or vulkan\n",
        );
        text.extend(self.0.iter().map(|(k, v)| format!("{k}={v}\n")));
        let _ = std::fs::write(p, text);
    }

    /// Forgets everything, including the file.
    pub fn clear(&mut self) {
        self.0.clear();
        if let Some(p) = path() {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn GetProcessTimes(
        process: isize,
        creation: *mut u64,
        exit: *mut u64,
        kernel: *mut u64,
        user: *mut u64,
    ) -> i32;
    fn GetSystemTimeAsFileTime(now: *mut u64);
    fn GetCurrentThread() -> isize;
    fn SetThreadPriority(thread: isize, priority: i32) -> i32;
    fn K32GetProcessMemoryInfo(process: isize, counters: *mut MemoryCounters, size: u32) -> i32;
}

/// PROCESS_MEMORY_COUNTERS.
#[repr(C)]
#[derive(Default)]
struct MemoryCounters {
    cb: u32,
    page_faults: u32,
    peak_working_set: usize,
    working_set: usize,
    quota_peak_paged: usize,
    quota_paged: usize,
    quota_peak_non_paged: usize,
    quota_non_paged: usize,
    /// Private memory, what Task Manager shows as "Memory".
    private: usize,
    peak_private: usize,
}

/// How long ago Windows created this process: at the start of `main`, the time spent
/// loading the program and its DLLs.
pub fn process_age() -> Option<Duration> {
    let (mut creation, mut now, mut unused) = (0u64, 0u64, 0u64);
    // SAFETY: plain out-parameters of the right size (FILETIME is two u32s).
    let ok = unsafe {
        let ok = GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut unused,
            &mut unused,
            &mut unused,
        );
        GetSystemTimeAsFileTime(&mut now);
        ok
    };
    (ok != 0).then(|| Duration::from_nanos(now.saturating_sub(creation) * 100))
}

/// Puts the calling thread ahead of the encoders, which use every core, so the window
/// keeps up with the mouse while encoding.
pub fn prioritise_this_thread() {
    const THREAD_PRIORITY_ABOVE_NORMAL: i32 = 1;
    // SAFETY: changes only the priority of the calling thread.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
}

/// (private memory, working set) in bytes.
pub fn memory() -> Option<(usize, usize)> {
    let mut c = MemoryCounters {
        cb: size_of::<MemoryCounters>() as u32,
        ..Default::default()
    };
    // SAFETY: `c` is a PROCESS_MEMORY_COUNTERS with its size set.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    (ok != 0).then_some((c.private, c.working_set))
}

/// Where the time went before the window could be used.
#[derive(Clone, Copy, Default)]
pub struct Startup {
    /// Loading the program and its DLLs, before `main`.
    pub load: Option<Duration>,
    /// Creating the window and starting the GPU.
    pub window: Duration,
    /// Building and drawing the first frame.
    pub first_frame: Duration,
}
