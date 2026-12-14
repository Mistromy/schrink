//! The "Schrink" entry in Windows 11's right-click menu.
//!
//! Windows 11 only lets signed, packaged apps into its new menu. Custom Context Menu (a small
//! Microsoft Store app by ikas-mc) is one, and adds an entry for each JSON file in its
//! `custom_commands` folder. Schrink writes `Schrink.json` there.
use std::path::{Path, PathBuf};

/// Custom Context Menu's page in the Microsoft Store app.
pub const STORE_URL: &str = "ms-windows-store://pdp/?ProductId=9PC7BZZ28G0X";
/// The Store version's folder under %LOCALAPPDATA%\Packages (the GitHub version isn't
/// looked for).
const STORE_FAMILY: &str = "7061touchwp.CustomContextMenu_m9vp3t2f55f5t";
const FILE: &str = "Schrink.json";
/// What Schrink opens (see pixels::open), in Custom Context Menu's "exact list" form.
const EXTS: &str = ".png|.jpg|.jpeg|.jfif|.webp|.avif|.jxl|.gif|.bmp|.tif|.tiff|.ico|.qoi|.tga|\
                    .pnm|.pbm|.pgm|.ppm|.hdr";

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Not Windows 11: there is no new menu to add to.
    Unsupported,
    /// Custom Context Menu isn't installed.
    Missing,
    /// Installed, without Schrink's entry. The folder the entry goes in.
    Ready(PathBuf),
    /// Schrink's entry is there. Its file.
    Added(PathBuf),
}

pub fn state() -> State {
    if !windows_11() {
        return State::Unsupported;
    }
    let Some(dir) = commands_dir() else {
        return State::Missing;
    };
    let file = dir.join(FILE);
    if file.is_file() {
        State::Added(file)
    } else {
        State::Ready(dir)
    }
}

/// Writes Schrink's entry, replacing one that is there.
pub fn add() -> Result<(), String> {
    let dir = commands_dir().ok_or("Custom Context Menu isn't installed")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::write(dir.join(FILE), entry(&exe)).map_err(|e| e.to_string())
}

pub fn remove() -> Result<(), String> {
    match state() {
        State::Added(file) => std::fs::remove_file(file).map_err(|e| e.to_string()),
        _ => Ok(()),
    }
}

/// When Schrink was moved or reinstalled elsewhere, points the entry at this exe. Only when
/// the entry's program is gone, so a second copy of Schrink never takes the entry over.
pub fn follow_moved_exe() {
    let State::Added(file) = state() else { return };
    let Ok(text) = std::fs::read_to_string(&file) else {
        return;
    };
    let Some(old) = exe_of(&text) else { return };
    if Path::new(&old).exists() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::write(&file, entry(&exe));
    }
}

/// Opens Custom Context Menu's page in the Microsoft Store, the way a clicked link does
/// (`explorer <link>` can open a folder instead).
pub fn open_store() {
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut std::ffi::c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (open, url) = (wide("open"), wide(STORE_URL));
    const SW_SHOWNORMAL: i32 = 1;
    // SAFETY: both strings are null-terminated and outlive the call; the rest may be null.
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            open.as_ptr(),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn commands_dir() -> Option<PathBuf> {
    let package = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
        .join("Packages")
        .join(STORE_FAMILY);
    let state = package.join("LocalState");
    state.is_dir().then(|| state.join("custom_commands"))
}

/// The JSON file: the title, Schrink's exe as program and icon, image files only, one file
/// at a time (several selected files would open several windows).
fn entry(exe: &Path) -> String {
    let exe = json_string(&exe.display().to_string());
    format!(
        "{{\n  \"title\": \"Schrink\",\n  \"index\": 0,\n  \"exe\": {exe},\n  \
         \"param\": \"\\\"{{path}}\\\"\",\n  \"icon\": {exe},\n  \"iconDark\": {exe},\n  \
         \"acceptDirectoryFlag\": 0,\n  \"acceptFileFlag\": 3,\n  \"acceptExts\": \"{EXTS}\",\n  \
         \"acceptMultipleFilesFlag\": 0,\n  \"showWindowFlag\": 0,\n  \"runAsFlag\": 0\n}}\n"
    )
}

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The "exe" value of an entry, unescaped, without quotes around the path.
fn exe_of(text: &str) -> Option<String> {
    let rest = &text[text.find("\"exe\"")? + 5..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut value = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => value.push(chars.next()?),
            c => value.push(c),
        }
    }
    // A path may be written with quotes inside, as in a hand-made entry.
    Some(value.trim_matches('"').to_owned())
}

fn windows_11() -> bool {
    #[repr(C)]
    struct OsVersion {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        service_pack: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OsVersion) -> i32;
    }
    let mut v = OsVersion {
        size: size_of::<OsVersion>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        service_pack: [0; 128],
    };
    // SAFETY: v is a valid OSVERSIONINFOW with its size set.
    let ok = unsafe { RtlGetVersion(&mut v) } == 0;
    ok && v.major >= 10 && v.build >= 22000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_round_trips_the_exe() {
        let exe = Path::new(r"C:\Program Files\Schrink\schrink.exe");
        let text = entry(exe);
        assert_eq!(exe_of(&text).as_deref(), Some(r"C:\Program Files\Schrink\schrink.exe"));
        assert!(text.contains(r#""param": "\"{path}\"""#));
        assert!(text.contains(r#""acceptExts": ".png|.jpg"#));
    }

    #[test]
    fn reads_a_hand_made_entry() {
        let text = r#"{ "title": "Schrink", "exe": "\"F:\\Schrink\\schrink.exe\"", "index": 0 }"#;
        assert_eq!(exe_of(text).as_deref(), Some(r"F:\Schrink\schrink.exe"));
    }

    #[test]
    fn extension_list_matches_the_format() {
        // Custom Context Menu's schema: ^\.[a-zA-Z0-9]+(\|\.[a-zA-Z0-9]+)*$
        assert!(EXTS.split('|').all(|e| e.len() > 1
            && e.starts_with('.')
            && e[1..].chars().all(|c| c.is_ascii_alphanumeric())));
    }
}
