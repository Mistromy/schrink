//! The splash: a screenshot of the window, shown by Windows itself a few milliseconds after
//! the start, while the graphics driver starts in the background. It covers the exact spot
//! where the window's contents will appear and closes once the window has drawn itself.
//!
//! The picture is assets/splash.png, turned into raw pixels by build.rs. Make a new one with
//! `SCHRINK_CAPTURE_SPLASH=assets\splash.png` (see `ui::App`), using fresh settings.
use std::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicBool, AtomicIsize, Ordering},
};

include!(concat!(env!("OUT_DIR"), "/splash_size.rs"));
/// Top-down BGRA rows, SPLASH_WIDTH x SPLASH_HEIGHT.
static PIXELS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/splash.bgra"));

/// The window's size in points; main.rs opens it at this size.
pub const WINDOW: [f32; 2] = [1280.0, 800.0];

static WINDOW_HANDLE: AtomicIsize = AtomicIsize::new(0);
static CLOSED: AtomicBool = AtomicBool::new(false);

type Hwnd = isize;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct WndClassExW {
    size: u32,
    style: u32,
    proc_: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
    cls_extra: i32,
    wnd_extra: i32,
    instance: isize,
    icon: isize,
    cursor: isize,
    background: isize,
    menu_name: *const u16,
    class_name: *const u16,
    icon_small: isize,
}

#[repr(C)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: [i32; 2],
    private: u32,
}

#[repr(C)]
struct PaintStruct {
    hdc: isize,
    erase: i32,
    paint: Rect,
    restore: i32,
    inc_update: i32,
    reserved: [u8; 32],
}

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_ppm: i32,
    y_ppm: i32,
    clr_used: u32,
    clr_important: u32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SetProcessDpiAwarenessContext(context: isize) -> i32;
    fn GetDpiForSystem() -> u32;
    fn SystemParametersInfoW(action: u32, param: u32, out: *mut c_void, ini: u32) -> i32;
    fn AdjustWindowRectExForDpi(rect: *mut Rect, style: u32, menu: i32, ex: u32, dpi: u32) -> i32;
    fn RegisterClassExW(class: *const WndClassExW) -> u16;
    fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: Hwnd,
        menu: isize,
        instance: isize,
        param: *const c_void,
    ) -> Hwnd;
    fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn PostMessageW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn PostQuitMessage(code: i32);
    fn SetTimer(hwnd: Hwnd, id: usize, ms: u32, func: *const c_void) -> usize;
    fn DestroyWindow(hwnd: Hwnd) -> i32;
    fn ShowWindow(hwnd: Hwnd, cmd: i32) -> i32;
    fn UpdateWindow(hwnd: Hwnd) -> i32;
    fn GetClientRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
    fn BeginPaint(hwnd: Hwnd, ps: *mut PaintStruct) -> isize;
    fn EndPaint(hwnd: Hwnd, ps: *const PaintStruct) -> i32;
    fn LoadCursorW(instance: isize, name: *const u16) -> isize;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn SetStretchBltMode(hdc: isize, mode: i32) -> i32;
    fn StretchDIBits(
        hdc: isize,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        sx: i32,
        sy: i32,
        sw: i32,
        sh: i32,
        bits: *const c_void,
        info: *const BitmapInfoHeader,
        usage: u32,
        rop: u32,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> isize;
}

const WM_DESTROY: u32 = 0x0002;
const WM_CLOSE: u32 = 0x0010;
const WM_PAINT: u32 = 0x000F;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_TIMER: u32 = 0x0113;
const WS_POPUP: u32 = 0x8000_0000;
const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
/// The splash closes itself after this long, in case the window never draws.
const GIVE_UP_MS: u32 = 15_000;
const SW_SHOWNOACTIVATE: i32 = 4;
const SPI_GETWORKAREA: u32 = 0x0030;
const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: isize = -4;
const IDC_APPSTARTING: usize = 32650;

/// Shows the splash on its own thread. Returns where the window must open (its outer
/// top-left corner, in points) so its contents land exactly on the splash, or None when
/// there is no splash.
pub fn show() -> Option<[f32; 2]> {
    if PIXELS.is_empty() {
        return None;
    }
    // SAFETY: plain Win32 calls with valid out-parameters.
    let (client, outer, scale) = unsafe {
        // What winit sets too; done first so the sizes below are in real pixels.
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let dpi = GetDpiForSystem().max(96);
        let scale = dpi as f32 / 96.0;
        let mut work = Rect::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut work).cast(), 0);
        let w = (WINDOW[0] * scale).round() as i32;
        let h = (WINDOW[1] * scale).round() as i32;
        let mut frame = Rect {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        AdjustWindowRectExForDpi(&mut frame, WS_OVERLAPPEDWINDOW, 0, 0, dpi);
        // The whole window, frame included, centred in the work area.
        let (outer_w, outer_h) = (frame.right - frame.left, frame.bottom - frame.top);
        let x = work.left + (work.right - work.left - outer_w) / 2;
        let y = (work.top + (work.bottom - work.top - outer_h) / 2).max(work.top);
        let client = Rect {
            left: x - frame.left,
            top: y - frame.top,
            right: x - frame.left + w,
            bottom: y - frame.top + h,
        };
        (client, [x, y], scale)
    };
    std::thread::Builder::new()
        .name("splash".into())
        .spawn(move || run(client))
        .ok()?;
    Some([outer[0] as f32 / scale, outer[1] as f32 / scale])
}

/// Closes the splash, from any thread.
pub fn close() {
    CLOSED.store(true, Ordering::SeqCst);
    let hwnd = WINDOW_HANDLE.load(Ordering::SeqCst);
    if hwnd != 0 {
        // SAFETY: posting to a window handle is safe even if it is already gone.
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn run(client: Rect) {
    let class_name = wide("SchrinkSplash");
    // SAFETY: Win32 window creation and a message loop on this thread; the class and title
    // strings outlive the calls that read them.
    unsafe {
        let instance = GetModuleHandleW(ptr::null());
        let class = WndClassExW {
            size: size_of::<WndClassExW>() as u32,
            style: 0,
            proc_: window_proc,
            cls_extra: 0,
            wnd_extra: 0,
            instance,
            icon: 0,
            cursor: LoadCursorW(0, IDC_APPSTARTING as *const u16),
            background: 0,
            menu_name: ptr::null(),
            class_name: class_name.as_ptr(),
            icon_small: 0,
        };
        if RegisterClassExW(&class) == 0 {
            return;
        }
        let title = wide("Schrink");
        let hwnd = CreateWindowExW(
            // On top, so the window appearing behind it stays hidden until it has drawn
            // itself properly (OpenGL shows a white window for a moment first).
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            client.left,
            client.top,
            client.right - client.left,
            client.bottom - client.top,
            0,
            0,
            instance,
            ptr::null(),
        );
        if hwnd == 0 {
            return;
        }
        WINDOW_HANDLE.store(hwnd, Ordering::SeqCst);
        // The window may have finished starting while this one was made.
        if CLOSED.load(Ordering::SeqCst) {
            DestroyWindow(hwnd);
            return;
        }
        // Without taking focus, so the real window gets it when it appears.
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, 1, GIVE_UP_MS, ptr::null());
        UpdateWindow(hwnd);
        let mut msg: Msg = std::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: called by Windows with a valid window handle, on the splash thread.
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps: PaintStruct = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut r = Rect::default();
                GetClientRect(hwnd, &mut r);
                let header = BitmapInfoHeader {
                    size: size_of::<BitmapInfoHeader>() as u32,
                    width: SPLASH_WIDTH as i32,
                    // Negative: rows from the top.
                    height: -(SPLASH_HEIGHT as i32),
                    planes: 1,
                    bit_count: 32,
                    compression: 0,
                    size_image: 0,
                    x_ppm: 0,
                    y_ppm: 0,
                    clr_used: 0,
                    clr_important: 0,
                };
                const HALFTONE: i32 = 4;
                const SRCCOPY: u32 = 0x00CC_0020;
                SetStretchBltMode(hdc, HALFTONE);
                StretchDIBits(
                    hdc,
                    0,
                    0,
                    r.right,
                    r.bottom,
                    0,
                    0,
                    SPLASH_WIDTH as i32,
                    SPLASH_HEIGHT as i32,
                    PIXELS.as_ptr().cast(),
                    &header,
                    0,
                    SRCCOPY,
                );
                EndPaint(hwnd, &ps);
                0
            }
            WM_ERASEBKGND => 1,
            WM_CLOSE | WM_TIMER => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                WINDOW_HANDLE.store(0, Ordering::SeqCst);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(hwnd: Hwnd, attribute: u32, value: *const c_void, size: u32) -> i32;
}

/// Turns Windows' open, close, minimise and maximise animations off or on for a window.
/// Off while the window first appears, so it shows at once on top of the splash instead of
/// fading and growing in over it.
pub fn animations(hwnd: isize, on: bool) {
    const DWMWA_TRANSITIONS_FORCEDISABLED: u32 = 3;
    let disabled: i32 = (!on).into();
    // SAFETY: a 4-byte BOOL for this attribute; an invalid handle only returns an error.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const disabled).cast(),
            size_of::<i32>() as u32,
        );
    }
}

/// The window handle behind eframe's window.
pub fn hwnd_of(window: &impl eframe::egui_wgpu::wgpu::rwh::HasWindowHandle) -> Option<isize> {
    use eframe::egui_wgpu::wgpu::rwh::RawWindowHandle;
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}
