//! macOS integration: displays, Accessibility windows, global hotkeys,
//! login item and settings links.
//!
//! All of this is plain C/Objective-C interop so the app stays a single small
//! binary. Nothing is copied from the original program.

#![cfg(target_os = "macos")]

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use objc::declare::ClassDecl;
use objc::runtime::{Class, Object, Sel};
use objc::{class, msg_send, sel, sel_impl};

use crate::model::{
    arrange_frame, display_for_window, move_to_display, next_display, target_display, Action,
    Display, Point, Rect, ResizeMode, Shortcut, Size,
};

// ---------------------------------------------------------------------------
// CoreFoundation
// ---------------------------------------------------------------------------

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

const BUNDLE_ID: &str = "com.qroma.windover";

const MENU_ACTION_BASE: isize = 100;
const MENU_OPEN_CONTROL: isize = 200;
const MENU_OPEN_SHORTCUTS: isize = 201;
const MENU_OPEN_SETTINGS: isize = 202;
const MENU_OPEN_ABOUT: isize = 203;
const MENU_QUIT: isize = 300;
const NS_COMMAND_MODIFIER: usize = 1 << 20;
const TAB_NONE: usize = usize::MAX;

/// Settings used by menu-bar actions, kept in sync by `WindOverApp`.
static MENUBAR_SETTINGS: Mutex<(ResizeMode, bool)> = Mutex::new((ResizeMode::Logical, true));
static MENU_LAST_FRAME: Mutex<Option<MenuRestore>> = Mutex::new(None);
static LAST_EXTERNAL_PID: AtomicI32 = AtomicI32::new(0);
static WINDOW_VISIBLE: AtomicBool = AtomicBool::new(true);
static REQUESTED_TAB: AtomicUsize = AtomicUsize::new(TAB_NONE);
static STATUS_ITEM_TARGET: AtomicUsize = AtomicUsize::new(0);
static STATUS_ITEM: AtomicUsize = AtomicUsize::new(0);
static MENUBAR_INSTALLED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
struct MenuRestore {
    pid: i32,
    cg_id: u32,
    frame: Rect,
}

/// Layout-compatible opaque mirrors of CoreFoundation's callback tables.
/// Only their addresses are ever passed to `CFDictionaryCreate`; the fields
/// are never read from Rust.
#[repr(C)]
struct CFDictionaryKeyCallBacks {
    version: isize,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
    equal: *const c_void,
    hash: *const c_void,
}

#[repr(C)]
struct CFDictionaryValueCallBacks {
    version: isize,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
    equal: *const c_void,
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFTypeDictionaryKeyCallBacks: CFDictionaryKeyCallBacks;
    static kCFTypeDictionaryValueCallBacks: CFDictionaryValueCallBacks;
    fn CFStringCreateWithCString(alloc: *const c_void, s: *const c_char, encoding: u32) -> CFStringRef;
    fn CFStringGetCString(s: CFStringRef, buf: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFStringGetLength(s: CFStringRef) -> isize;
    fn CFStringGetMaximumSizeForEncoding(len: isize, encoding: u32) -> isize;
    fn CFArrayGetCount(a: CFArrayRef) -> isize;
    fn CFArrayGetValueAtIndex(a: CFArrayRef, idx: isize) -> *const c_void;
    fn CFDictionaryGetValue(dict: CFTypeRef, key: *const c_void) -> CFTypeRef;
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFBooleanGetValue(b: CFTypeRef) -> u8;
    static kCFBooleanTrue: CFTypeRef;
    static kCFBooleanFalse: CFTypeRef;
}

fn cf_string(s: &str) -> CFStringRef {
    let c = CString::new(s).unwrap_or_default();
    unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), K_CF_STRING_ENCODING_UTF8) }
}

fn cf_string_to_string(s: CFStringRef) -> Option<String> {
    if s.is_null() {
        return None;
    }
    unsafe {
        let len = CFStringGetLength(s);
        let max = CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) + 1;
        if max <= 1 || max > 1 << 20 {
            return None;
        }
        let mut buf = vec![0 as c_char; max as usize];
        if CFStringGetCString(s, buf.as_mut_ptr(), max, K_CF_STRING_ENCODING_UTF8) == 0 {
            return None;
        }
        Some(CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
    }
}

fn ns_string(s: &str) -> *mut Object {
    let c = CString::new(s).unwrap_or_default();
    unsafe {
        let cls = class!(NSString);
        let alloc: *mut Object = msg_send![cls, alloc];
        msg_send![alloc, initWithBytes: c.as_ptr()
                              length: c.as_bytes().len()
                            encoding: 4usize]
    }
}

fn ns_string_to_string(s: *mut Object) -> Option<String> {
    if s.is_null() {
        return None;
    }
    unsafe {
        let p: *const c_char = msg_send![s, UTF8String];
        if p.is_null() {
            None
        } else {
            Some(CStr::from_ptr(p).to_string_lossy().into_owned())
        }
    }
}

// ---------------------------------------------------------------------------
// Accessibility
// ---------------------------------------------------------------------------

type AXUIElementRef = *const c_void;
type AXValueRef = *const c_void;

const AX_VALUE_CGPOINT: u32 = 1;
const AX_VALUE_CGSIZE: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    /// Physical panel size in millimetres (original: sub_10000417c).
    fn CGDisplayScreenSize(display: u32) -> CGSize;
    /// Rotation in degrees; 90/270 means the millimetre pair must be swapped.
    fn CGDisplayRotation(display: u32) -> f64;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> i32;
    fn AXUIElementIsAttributeSettable(
        element: AXUIElementRef,
        attribute: CFStringRef,
        settable: *mut u8,
    ) -> i32;
    fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut i32) -> i32;
    fn AXValueCreate(the_type: u32, value: *const c_void) -> AXValueRef;
    fn AXValueGetValue(value: AXValueRef, the_type: u32, out: *mut c_void) -> u8;
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> u8;
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    // Private but stable HIServices helper used by the original app too.
    fn _AXUIElementGetWindow(element: AXUIElementRef, window: *mut u32) -> i32;
}

fn ax_copy(element: AXUIElementRef, attribute: &str) -> Option<CFTypeRef> {
    if element.is_null() {
        return None;
    }
    let name = cf_string(attribute);
    let mut value: CFTypeRef = std::ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(element, name, &mut value) };
    unsafe { CFRelease(name) };
    if err == 0 && !value.is_null() {
        Some(value)
    } else {
        None
    }
}

fn ax_string(element: AXUIElementRef, attribute: &str) -> Option<String> {
    let v = ax_copy(element, attribute)?;
    let s = cf_string_to_string(v);
    unsafe { CFRelease(v) };
    s
}

fn ax_bool(element: AXUIElementRef, attribute: &str) -> Option<bool> {
    let v = ax_copy(element, attribute)?;
    let b = unsafe { CFBooleanGetValue(v) != 0 };
    unsafe { CFRelease(v) };
    Some(b)
}

fn ax_point(element: AXUIElementRef, attribute: &str) -> Option<Point> {
    let v = ax_copy(element, attribute)?;
    let mut p = CGPoint::default();
    let ok = unsafe { AXValueGetValue(v, AX_VALUE_CGPOINT, &mut p as *mut _ as *mut c_void) };
    unsafe { CFRelease(v) };
    if ok == 0 {
        None
    } else {
        Some(Point { x: p.x, y: p.y })
    }
}

fn ax_size(element: AXUIElementRef, attribute: &str) -> Option<Size> {
    let v = ax_copy(element, attribute)?;
    let mut s = CGSize::default();
    let ok = unsafe { AXValueGetValue(v, AX_VALUE_CGSIZE, &mut s as *mut _ as *mut c_void) };
    unsafe { CFRelease(v) };
    if ok == 0 {
        None
    } else {
        Some(Size { w: s.width, h: s.height })
    }
}

fn ax_set_point(element: AXUIElementRef, attribute: &str, p: Point) -> Result<(), String> {
    let name = cf_string(attribute);
    let cg = CGPoint { x: p.x, y: p.y };
    let value = unsafe { AXValueCreate(AX_VALUE_CGPOINT, &cg as *const _ as *const c_void) };
    if value.is_null() {
        unsafe { CFRelease(name) };
        return Err("Could not build a position value".into());
    }
    let err = unsafe { AXUIElementSetAttributeValue(element, name, value) };
    unsafe {
        CFRelease(value);
        CFRelease(name);
    }
    if err == 0 {
        Ok(())
    } else {
        Err(format!("macOS refused the window position (AX error {err})"))
    }
}

fn ax_set_size(element: AXUIElementRef, attribute: &str, s: Size) -> Result<(), String> {
    let name = cf_string(attribute);
    let cg = CGSize { width: s.w, height: s.h };
    let value = unsafe { AXValueCreate(AX_VALUE_CGSIZE, &cg as *const _ as *const c_void) };
    if value.is_null() {
        unsafe { CFRelease(name) };
        return Err("Could not build a size value".into());
    }
    let err = unsafe { AXUIElementSetAttributeValue(element, name, value) };
    unsafe {
        CFRelease(value);
        CFRelease(name);
    }
    if err == 0 {
        Ok(())
    } else {
        Err(format!("macOS refused the window size (AX error {err})"))
    }
}

fn ax_set_bool(element: AXUIElementRef, attribute: &str, value: bool) -> Result<(), String> {
    let name = cf_string(attribute);
    let v = unsafe {
        if value {
            kCFBooleanTrue
        } else {
            kCFBooleanFalse
        }
    };
    let err = unsafe { AXUIElementSetAttributeValue(element, name, v) };
    unsafe { CFRelease(name) };
    if err == 0 {
        Ok(())
    } else {
        Err(format!("macOS refused the setting (AX error {err})"))
    }
}

fn ax_size_settable(element: AXUIElementRef) -> bool {
    let name = cf_string("AXSize");
    let mut ok: u8 = 0;
    let err = unsafe { AXUIElementIsAttributeSettable(element, name, &mut ok) };
    unsafe { CFRelease(name) };
    err == 0 && ok != 0
}

pub struct ManagedWindow {
    pub pid: i32,
    pub cg_id: u32,
    pub app: String,
    pub title: String,
    pub frame: Rect,
    ax: AXUIElementRef,
}

impl Drop for ManagedWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.ax.is_null() {
                CFRelease(self.ax);
            }
        }
    }
}

fn frame_of(element: AXUIElementRef) -> Option<Rect> {
    let p = ax_point(element, "AXPosition")?;
    let s = ax_size(element, "AXSize")?;
    if s.w < 1.0 || s.h < 1.0 {
        return None;
    }
    Some(Rect::new(p.x, p.y, s.w, s.h))
}

fn window_from_element(
    _app_ax: AXUIElementRef,
    element: AXUIElementRef,
    app: &str,
    retain: bool,
) -> Option<ManagedWindow> {
    let role = ax_string(element, "AXRole").unwrap_or_default();
    if role != "AXWindow" {
        return None;
    }
    let subrole = ax_string(element, "AXSubrole").unwrap_or_default();
    if matches!(
        subrole.as_str(),
        "AXDialog" | "AXSystemDialog" | "AXSheet" | "AXHelpTag" | "AXFloatingWindow"
    ) {
        return None;
    }
    if ax_bool(element, "AXMinimized").unwrap_or(false) {
        return None;
    }
    let frame = frame_of(element)?;
    let title = ax_string(element, "AXTitle").filter(|s| !s.is_empty());
    let mut cg_id = 0u32;
    let err = unsafe { _AXUIElementGetWindow(element, &mut cg_id) };
    if err != 0 {
        cg_id = 0;
    }
    if retain {
        unsafe { CFRetain(element) };
    }
    Some(ManagedWindow {
        pid: {
            let mut pid = 0;
            unsafe { AXUIElementGetPid(element, &mut pid) };
            pid
        },
        cg_id,
        app: app.to_string(),
        title: title.unwrap_or_else(|| format!("{app} window")),
        frame,
        ax: element,
    })
}

impl ManagedWindow {
    pub fn can_resize(&self) -> bool {
        ax_size_settable(self.ax)
    }

    pub fn apply_frame(&self, new_frame: Rect) -> Result<bool, String> {
        // Leave full screen first, as the original does (sub_1000050a8 calls
        // sub_100017ca8). The original polls up to 1.0 s in 0.05 s steps
        // (20 checks), using the constants at 0x10001ea48 and 0x10001ea50.
        if ax_bool(self.ax, "AXFullScreen").unwrap_or(false) {
            let _ = ax_set_bool(self.ax, "AXFullScreen", false);
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(50));
                if !ax_bool(self.ax, "AXFullScreen").unwrap_or(false) {
                    break;
                }
            }
        }
        let old = frame_of(self.ax).unwrap_or(self.frame);
        let can_resize = ax_size_settable(self.ax);
        // The original passes the computed size through unchanged when
        // "keep fully visible" is off (no hidden 1-point floor).
        let frame = Rect::new(new_frame.x, new_frame.y, new_frame.w, new_frame.h);

        // Original order: when the window gets shorter, set the size once
        // before the position so the bottom edge does not push it around,
        // then set the position, then set the size. Otherwise position first.
        if can_resize && frame.h < old.h {
            let _ = ax_set_size(self.ax, "AXSize", Size { w: frame.w, h: frame.h });
        }
        ax_set_point(self.ax, "AXPosition", Point { x: frame.x, y: frame.y })?;
        if can_resize {
            ax_set_size(
                self.ax,
                "AXSize",
                Size {
                    w: frame.w,
                    h: frame.h,
                },
            )?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn activate(&self) {
        unsafe {
            let cls = class!(NSRunningApplication);
            let app: *mut Object = msg_send![cls, runningApplicationWithProcessIdentifier: self.pid];
            if !app.is_null() {
                let _: bool = msg_send![app, activateWithOptions: 1usize];
            }
        }
    }
}

pub fn is_trusted() -> bool {
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Build the options dictionary for `AXIsProcessTrustedWithOptions`.
///
/// The dictionary must use the standard type callbacks. With NULL callbacks,
/// key lookup falls back to pointer identity, so HIServices cannot find
/// `AXTrustedCheckOptionPrompt`, reads a NULL value and crashes in
/// `CFGetTypeID`. The callbacks also retain the key and the boolean for the
/// lifetime of the dictionary.
fn accessibility_options() -> CFTypeRef {
    unsafe {
        let key = cf_string("AXTrustedCheckOptionPrompt");
        if key.is_null() {
            return std::ptr::null();
        }
        let keys = [key as CFTypeRef];
        let values = [kCFBooleanTrue];
        let dict = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks as *const _ as *const c_void,
            &kCFTypeDictionaryValueCallBacks as *const _ as *const c_void,
        );
        CFRelease(key);
        dict
    }
}

/// Ask macOS to show the Accessibility permission prompt.
pub fn request_accessibility() {
    unsafe {
        let dict = accessibility_options();
        if !dict.is_null() {
            let _ = AXIsProcessTrustedWithOptions(dict);
            CFRelease(dict);
        }
    }
}

/// Remove the saved TCC decision for this bundle.
///
/// An ad-hoc signature without a custom designated requirement is pinned to
/// the Mach-O cdhash. Rebuilding or re-signing then leaves a grant in System
/// Settings that belongs to the old binary, so `AXIsProcessTrusted()` stays
/// false even though the toggle looks on. Clearing that record and asking
/// again lets the user grant the current build.
pub fn reset_accessibility() -> Result<(), String> {
    let output = std::process::Command::new("/usr/bin/tccutil")
        .args(["reset", "Accessibility", BUNDLE_ID])
        .output()
        .map_err(|e| format!("Cannot run tccutil: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let message = if stderr.trim().is_empty() {
        stdout.trim().to_string()
    } else {
        stderr.trim().to_string()
    };
    // No record at all is the desired end state.
    if message.contains("No such bundle identifier") {
        Ok(())
    } else {
        Err(format!("macOS could not reset the permission: {message}"))
    }
}

pub fn our_pid() -> i32 {
    std::process::id() as i32
}

fn app_name_of_pid(pid: i32) -> String {
    unsafe {
        let cls = class!(NSRunningApplication);
        let app: *mut Object = msg_send![cls, runningApplicationWithProcessIdentifier: pid];
        if app.is_null() {
            return "Application".to_string();
        }
        let name: *mut Object = msg_send![app, localizedName];
        ns_string_to_string(name).unwrap_or_else(|| "Application".to_string())
    }
}

/// Frontmost process, or None when WindOver itself is frontmost.
pub fn frontmost_external_app() -> Option<(i32, String)> {
    unsafe {
        let ws: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        let front: *mut Object = msg_send![ws, frontmostApplication];
        if front.is_null() {
            return None;
        }
        let pid: i32 = msg_send![front, processIdentifier];
        if pid == our_pid() || pid <= 0 {
            return None;
        }
        LAST_EXTERNAL_PID.store(pid, Ordering::Relaxed);
        let name: *mut Object = msg_send![front, localizedName];
        Some((pid, ns_string_to_string(name).unwrap_or_else(|| "Application".to_string())))
    }
}

#[allow(dead_code)]
pub fn app_name(pid: i32) -> String {
    app_name_of_pid(pid)
}

pub fn list_windows() -> Vec<ManagedWindow> {
    if !is_trusted() {
        return Vec::new();
    }
    let mut out = Vec::new();
    unsafe {
        let ws: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        let apps: *mut Object = msg_send![ws, runningApplications];
        if apps.is_null() {
            return out;
        }
        let count: usize = msg_send![apps, count];
        let me = our_pid();
        for i in 0..count.min(80) {
            let app: *mut Object = msg_send![apps, objectAtIndex: i];
            if app.is_null() {
                continue;
            }
            let pid: i32 = msg_send![app, processIdentifier];
            if pid <= 0 || pid == me {
                continue;
            }
            let policy: i64 = msg_send![app, activationPolicy];
            let terminated: bool = msg_send![app, isTerminated];
            let hidden: bool = msg_send![app, isHidden];
            if policy != 0 || terminated || hidden {
                continue;
            }
            let name: *mut Object = msg_send![app, localizedName];
            let name = ns_string_to_string(name).unwrap_or_else(|| "Application".to_string());

            let app_ax = AXUIElementCreateApplication(pid);
            if app_ax.is_null() {
                continue;
            }
            if let Some(windows) = ax_copy(app_ax, "AXWindows") {
                let arr = windows as CFArrayRef;
                let n = CFArrayGetCount(arr);
                for j in 0..n.min(40) {
                    let el = CFArrayGetValueAtIndex(arr, j) as AXUIElementRef;
                    if el.is_null() {
                        continue;
                    }
                    if let Some(w) = window_from_element(app_ax, el, &name, true) {
                        out.push(w);
                    }
                }
                CFRelease(windows);
            }
            CFRelease(app_ax);
            if out.len() >= 80 {
                break;
            }
        }
    }
    out.sort_by(|a, b| {
        a.app
            .to_lowercase()
            .cmp(&b.app.to_lowercase())
            .then(a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    out
}

/// Focused window of an application, used as the "current window".
pub fn active_window(pid: i32) -> Option<ManagedWindow> {
    if !is_trusted() || pid <= 0 {
        return None;
    }
    let app_name = app_name_of_pid(pid);
    unsafe {
        let app_ax = AXUIElementCreateApplication(pid);
        if app_ax.is_null() {
            return None;
        }
        if let Some(v) = ax_copy(app_ax, "AXFocusedWindow") {
            if let Some(w) = window_from_element(app_ax, v as AXUIElementRef, &app_name, false) {
                CFRelease(app_ax);
                return Some(w);
            }
            CFRelease(v);
        }
        if let Some(v) = ax_copy(app_ax, "AXWindows") {
            let arr = v as CFArrayRef;
            let n = CFArrayGetCount(arr);
            for j in 0..n {
                let el = CFArrayGetValueAtIndex(arr, j) as AXUIElementRef;
                if let Some(w) = window_from_element(app_ax, el, &app_name, true) {
                    CFRelease(v);
                    CFRelease(app_ax);
                    return Some(w);
                }
            }
            CFRelease(v);
        }
        CFRelease(app_ax);
    }
    None
}

// ---------------------------------------------------------------------------
// Displays
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {
    fn objc_msgSend();
    fn NSBeep();
}

fn msg_send_rect(obj: *mut Object, sel: Sel) -> CGRect {
    let f: unsafe extern "C" fn(*mut Object, Sel) -> CGRect =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, sel) }
}

fn msg_send_f64(obj: *mut Object, sel: Sel) -> f64 {
    let f: unsafe extern "C" fn(*mut Object, Sel) -> f64 =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, sel) }
}

pub fn displays() -> Vec<Display> {
    let mut out = Vec::new();
    unsafe {
        let cls: *const Class = class!(NSScreen);
        let screens: *mut Object = msg_send![cls, screens];
        if screens.is_null() {
            return out;
        }
        let count: usize = msg_send![screens, count];
        if count == 0 {
            return out;
        }
        let primary: *mut Object = msg_send![screens, objectAtIndex: 0usize];
        let primary_frame = msg_send_rect(primary, sel!(frame));
        let primary_h = primary_frame.h;

        for i in 0..count {
            let screen: *mut Object = msg_send![screens, objectAtIndex: i];
            if screen.is_null() {
                continue;
            }
            let f = msg_send_rect(screen, sel!(frame));
            let v = msg_send_rect(screen, sel!(visibleFrame));
            let scale = msg_send_f64(screen, sel!(backingScaleFactor));
            let name: *mut Object = msg_send![screen, localizedName];
            let name = ns_string_to_string(name).unwrap_or_else(|| format!("Display {}", i + 1));
            let builtin = name.to_lowercase().contains("built-in") || name.contains("内建");

            // Original Display.physicalSize (sub_10000417c): the panel's
            // millimetre size from CGDisplayScreenSize, swapped when
            // CGDisplayRotation says the display is portrait. This is what
            // the "keep physical size" mode divides by the frame in points.
            let desc: *mut Object = msg_send![screen, deviceDescription];
            let key = ns_string("NSScreenNumber");
            let number: *mut Object = if desc.is_null() {
                std::ptr::null_mut()
            } else {
                msg_send![desc, objectForKey: key]
            };
            let display_id: u32 = if number.is_null() {
                0
            } else {
                msg_send![number, unsignedIntValue]
            };
            let _: () = msg_send![key, release];
            let physical = if display_id != 0 {
                let mm: CGSize = CGDisplayScreenSize(display_id);
                let rotation = CGDisplayRotation(display_id);
                let degrees = ((rotation.trunc() as i64) % 360 + 360) % 360;
                if degrees == 90 || degrees == 270 {
                    Size {
                        w: mm.height,
                        h: mm.width,
                    }
                } else {
                    Size {
                        w: mm.width,
                        h: mm.height,
                    }
                }
            } else {
                Size { w: 0.0, h: 0.0 }
            };

            // AppKit uses a bottom-left origin. Accessibility and the original
            // app work in a top-left origin, so flip both rectangles.
            let frame = Rect::new(f.x, primary_h - (f.y + f.h), f.w, f.h);
            let visible = Rect::new(v.x, primary_h - (v.y + v.h), v.w, v.h);
            out.push(Display {
                index: i,
                id: display_id,
                name,
                frame,
                visible,
                scale: if scale > 0.0 { scale } else { 1.0 },
                physical,
                primary: i == 0,
                builtin,
            });
        }
    }
    // Keep NSScreen.screens order. The original's source-display rule takes
    // the first display in system order whose frame contains the probe, so
    // sorting here would change which display is treated as the source.
    out
}

// ---------------------------------------------------------------------------
// Settings / login item
// ---------------------------------------------------------------------------

pub fn open_url(url: &str) {
    unsafe {
        let ns = ns_string(url);
        if ns.is_null() {
            return;
        }
        let nsurl: *mut Object = msg_send![class!(NSURL), URLWithString: ns];
        if !nsurl.is_null() {
            let ws: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
            let _: bool = msg_send![ws, openURL: nsurl];
        }
        let _: () = msg_send![ns, release];
    }
}

pub fn open_accessibility_settings() {
    open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility");
}

pub fn open_display_settings() {
    open_url("x-apple.systempreferences:com.apple.Displays-Settings.extension?arrangementSection");
}

fn login_plist_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
        .join("Library/LaunchAgents")
        .join(format!("{BUNDLE_ID}.plist"))
}

pub fn login_item_enabled() -> bool {
    login_plist_path().exists()
}

pub fn set_login_item(enabled: bool) -> Result<(), String> {
    let path = login_plist_path();
    if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("Cannot find this app: {e}"))?;
        let exe = exe.display().to_string();
        let parent = path
            .parent()
            .ok_or_else(|| "Cannot find the LaunchAgents folder".to_string())?;
        std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create LaunchAgents: {e}"))?;
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{BUNDLE_ID}</string>
  <key>ProgramArguments</key><array><string>{}</string><string>--background</string></array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
</dict>
</plist>
"#,
            exe.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        );
        std::fs::write(&path, plist).map_err(|e| format!("Cannot write login item: {e}"))?;
        let _ = std::process::Command::new("launchctl")
            .arg("load")
            .arg("-w")
            .arg(&path)
            .output();
        Ok(())
    } else {
        if path.exists() {
            let _ = std::process::Command::new("launchctl")
                .arg("unload")
                .arg("-w")
                .arg(&path)
                .output();
            std::fs::remove_file(&path).map_err(|e| format!("Cannot remove login item: {e}"))?;
        }
        Ok(())
    }
}

pub fn config_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
        .join("Library/Application Support/WindOver")
        .join("config.json")
}

// ---------------------------------------------------------------------------
// Menu bar
// ---------------------------------------------------------------------------

pub fn set_menubar_settings(mode: ResizeMode, keep_visible: bool) {
    if let Ok(mut settings) = MENUBAR_SETTINGS.lock() {
        *settings = (mode, keep_visible);
    }
}

pub fn set_window_visible(visible: bool) {
    WINDOW_VISIBLE.store(visible, Ordering::SeqCst);
}

pub fn take_requested_tab() -> Option<usize> {
    let tab = REQUESTED_TAB.swap(TAB_NONE, Ordering::SeqCst);
    if tab == TAB_NONE {
        None
    } else {
        Some(tab)
    }
}

fn menu_target_pid() -> Option<i32> {
    if let Some((pid, _)) = frontmost_external_app() {
        return Some(pid);
    }
    let pid = LAST_EXTERNAL_PID.load(Ordering::Relaxed);
    if pid > 0 {
        Some(pid)
    } else {
        None
    }
}

fn action_tag(action: Action) -> isize {
    let index = Action::ALL
        .iter()
        .position(|candidate| *candidate == action)
        .unwrap_or(0);
    MENU_ACTION_BASE + index as isize
}

fn restore_background_frame() -> Result<(), String> {
    let saved = {
        let guard = MENU_LAST_FRAME
            .lock()
            .map_err(|_| "Cannot read the restore frame".to_string())?;
        (*guard).ok_or_else(|| "Nothing to restore yet".to_string())?
    };

    let window = active_window(saved.pid)
        .filter(|window| saved.cg_id == 0 || window.cg_id == saved.cg_id)
        .or_else(|| {
            list_windows().into_iter().find(|window| {
                window.pid == saved.pid && (saved.cg_id == 0 || window.cg_id == saved.cg_id)
            })
        });
    let Some(window) = window else {
        return Err("That window is no longer open".to_string());
    };

    window.apply_frame(saved.frame)?;
    if let Ok(mut guard) = MENU_LAST_FRAME.lock() {
        *guard = None;
    }
    Ok(())
}

/// Run an action without depending on the egui window being visible. Used by
/// the status-bar menu and by global shortcuts while the panel is hidden.
fn perform_background_action(action: Action) -> Result<(), String> {
    if action == Action::Restore {
        return restore_background_frame();
    }

    let pid = menu_target_pid().ok_or_else(|| "No active application".to_string())?;
    let window = active_window(pid).ok_or_else(|| "No active window".to_string())?;
    let displays = displays();
    if displays.is_empty() {
        return Err("No displays were found".to_string());
    }
    let source = display_for_window(window.frame, &displays)
        .ok_or_else(|| "That window is not on a known display".to_string())?;

    let (mode, keep_visible) = *MENUBAR_SETTINGS
        .lock()
        .map_err(|_| "Cannot read the menu settings".to_string())?;
    let effective_mode = if window.can_resize() {
        mode
    } else {
        ResizeMode::Logical
    };

    let new_frame = if let Some(direction) = action.direction() {
        let target = target_display(source, direction, &displays)
            .ok_or_else(|| "No display in that direction".to_string())?;
        move_to_display(
            window.frame,
            &displays[source],
            &displays[target],
            effective_mode,
            keep_visible,
        )
    } else if matches!(action, Action::NextDisplay | Action::PreviousDisplay) {
        let target = next_display(source, &displays, action == Action::NextDisplay)
            .ok_or_else(|| "No other display is available".to_string())?;
        move_to_display(
            window.frame,
            &displays[source],
            &displays[target],
            ResizeMode::Logical,
            keep_visible,
        )
    } else {
        arrange_frame(action, window.frame, &displays[source])
            .ok_or_else(|| "That action does not apply to a window".to_string())?
    };

    let restore = MenuRestore {
        pid: window.pid,
        cg_id: window.cg_id,
        frame: window.frame,
    };
    window.apply_frame(new_frame)?;
    if let Ok(mut guard) = MENU_LAST_FRAME.lock() {
        *guard = Some(restore);
    }
    Ok(())
}

pub fn set_activation_policy(regular: bool) {
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        if !app.is_null() {
            // 0 = regular (Dock icon + focus), 1 = accessory (menu bar only).
            let policy = if regular { 0usize } else { 1usize };
            let _: bool = msg_send![app, setActivationPolicy: policy];
        }
    }
}

pub fn hide_main_window() {
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        if app.is_null() {
            return;
        }
        let windows: *mut Object = msg_send![app, windows];
        if windows.is_null() {
            return;
        }
        let count: usize = msg_send![windows, count];
        for index in 0..count {
            let window: *mut Object = msg_send![windows, objectAtIndex: index];
            if window.is_null() {
                continue;
            }
            let title: *mut Object = msg_send![window, title];
            if ns_string_to_string(title).as_deref() == Some("WindOver") {
                let _: () = msg_send![window, orderOut: std::ptr::null_mut::<Object>()];
                return;
            }
        }
    }
}

fn show_main_window() {
    unsafe {
        set_activation_policy(true);
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        if app.is_null() {
            return;
        }
        let _: () = msg_send![app, activateIgnoringOtherApps: true];

        let windows: *mut Object = msg_send![app, windows];
        if windows.is_null() {
            return;
        }

        let count: usize = msg_send![windows, count];
        let mut window: *mut Object = std::ptr::null_mut();
        for index in 0..count {
            let candidate: *mut Object = msg_send![windows, objectAtIndex: index];
            if candidate.is_null() {
                continue;
            }
            let title: *mut Object = msg_send![candidate, title];
            if ns_string_to_string(title).as_deref() == Some("WindOver") {
                window = candidate;
                break;
            }
        }
        if window.is_null() {
            window = msg_send![app, mainWindow];
        }
        if window.is_null() {
            window = msg_send![app, keyWindow];
        }
        if window.is_null() && count > 0 {
            window = msg_send![windows, objectAtIndex: 0usize];
        }
        if !window.is_null() {
            let _: () = msg_send![window, deminiaturize: std::ptr::null_mut::<Object>()];
            let _: () =
                msg_send![window, makeKeyAndOrderFront: std::ptr::null_mut::<Object>()];
        }
        activate_application();
    }
}

fn request_tab(tab: usize) {
    REQUESTED_TAB.store(tab, Ordering::SeqCst);
    WINDOW_VISIBLE.store(true, Ordering::SeqCst);
    show_main_window();

    // Let the status menu finish closing before asking for focus again.
    unsafe {
        let target = STATUS_ITEM_TARGET.load(Ordering::SeqCst) as *mut Object;
        if !target.is_null() {
            let _: () = msg_send![class!(NSTimer),
                scheduledTimerWithTimeInterval: 0.15f64
                target: target
                selector: sel!(activateApp:)
                userInfo: std::ptr::null_mut::<Object>()
                repeats: false];
        }
    }
}

fn quit_app() {
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        if !app.is_null() {
            let _: () = msg_send![app, terminate: std::ptr::null_mut::<Object>()];
        }
    }
}

fn beep() {
    unsafe { NSBeep() };
}

fn activate_application() {
    unsafe {
        let running: *mut Object = msg_send![class!(NSRunningApplication),
            runningApplicationWithProcessIdentifier: our_pid()];
        if !running.is_null() {
            // NSApplicationActivateAllWindows | NSApplicationActivateIgnoringOtherApps
            let _: bool = msg_send![running, activateWithOptions: 3usize];
        }
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        if !app.is_null() {
            let _: () = msg_send![app, activateIgnoringOtherApps: true];
        }
    }
}

extern "C" fn activate_app(_this: &Object, _cmd: Sel, _timer: *mut Object) {
    activate_application();
}

extern "C" fn menu_action(_this: &Object, _cmd: Sel, sender: *mut Object) {
    let tag: isize = unsafe { msg_send![sender, tag] };
    if (MENU_ACTION_BASE..MENU_ACTION_BASE + Action::ALL.len() as isize).contains(&tag) {
        let action = Action::ALL[(tag - MENU_ACTION_BASE) as usize];
        if let Err(error) = perform_background_action(action) {
            eprintln!("WindOver menu: {error}");
            beep();
        }
        return;
    }

    match tag {
        MENU_OPEN_CONTROL => request_tab(0),
        MENU_OPEN_SHORTCUTS => request_tab(1),
        MENU_OPEN_SETTINGS => request_tab(2),
        MENU_OPEN_ABOUT => request_tab(3),
        MENU_QUIT => quit_app(),
        _ => {}
    }
}

fn menu_target_class() -> &'static Class {
    if let Some(class) = Class::get("WindOverMenuTarget") {
        return class;
    }
    let superclass = class!(NSObject);
    let mut declaration = ClassDecl::new("WindOverMenuTarget", superclass)
        .expect("WindOverMenuTarget could not be declared");
    unsafe {
        declaration.add_method(
            sel!(handleMenu:),
            menu_action as extern "C" fn(&Object, Sel, *mut Object),
        );
        declaration.add_method(
            sel!(activateApp:),
            activate_app as extern "C" fn(&Object, Sel, *mut Object),
        );
        declaration.add_method(
            sel!(installStatus:),
            install_status as extern "C" fn(&Object, Sel, *mut Object),
        );
    }
    declaration.register()
}

unsafe fn new_menu(title: &str) -> *mut Object {
    let title = ns_string(title);
    let menu: *mut Object = msg_send![class!(NSMenu), alloc];
    let menu: *mut Object = msg_send![menu, initWithTitle: title];
    let _: () = msg_send![title, release];
    menu
}

unsafe fn add_action_item(menu: *mut Object, title: &str, action: Action, target: *mut Object) {
    let title = ns_string(title);
    let empty = ns_string("");
    let item: *mut Object = msg_send![class!(NSMenuItem), alloc];
    let item: *mut Object = msg_send![item,
        initWithTitle: title
        action: sel!(handleMenu:)
        keyEquivalent: empty];
    let _: () = msg_send![item, setTarget: target];
    let _: () = msg_send![item, setTag: action_tag(action)];
    let _: () = msg_send![menu, addItem: item];
    let _: () = msg_send![item, release];
    let _: () = msg_send![title, release];
    let _: () = msg_send![empty, release];
}

unsafe fn add_command_item(
    menu: *mut Object,
    title: &str,
    command: isize,
    key: &str,
    modifiers: usize,
    target: *mut Object,
) {
    let title = ns_string(title);
    let key = ns_string(key);
    let item: *mut Object = msg_send![class!(NSMenuItem), alloc];
    let item: *mut Object = msg_send![item,
        initWithTitle: title
        action: sel!(handleMenu:)
        keyEquivalent: key];
    let _: () = msg_send![item, setTarget: target];
    let _: () = msg_send![item, setTag: command];
    if !key.is_null() {
        let length: usize = msg_send![key, length];
        if length > 0 {
            let _: () = msg_send![item, setKeyEquivalentModifierMask: modifiers];
        }
    }
    let _: () = msg_send![menu, addItem: item];
    let _: () = msg_send![item, release];
    let _: () = msg_send![title, release];
    let _: () = msg_send![key, release];
}

unsafe fn add_submenu(menu: *mut Object, title: &str, submenu: *mut Object) {
    let item: *mut Object = msg_send![class!(NSMenuItem), alloc];
    let item: *mut Object = msg_send![item, init];
    let title = ns_string(title);
    let _: () = msg_send![item, setTitle: title];
    let _: () = msg_send![item, setSubmenu: submenu];
    let _: () = msg_send![menu, addItem: item];
    let _: () = msg_send![item, release];
    let _: () = msg_send![title, release];
}

unsafe fn add_separator(menu: *mut Object) {
    let item: *mut Object = msg_send![class!(NSMenuItem), separatorItem];
    let _: () = msg_send![menu, addItem: item];
}

fn menu_target() -> *mut Object {
    let existing = STATUS_ITEM_TARGET.load(Ordering::SeqCst) as *mut Object;
    if !existing.is_null() {
        return existing;
    }
    unsafe {
        let target: *mut Object = msg_send![menu_target_class(), new];
        if !target.is_null() {
            STATUS_ITEM_TARGET.store(target as usize, Ordering::SeqCst);
        }
        target
    }
}

fn create_status_item() {
    if MENUBAR_INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }

    unsafe {
        let target = STATUS_ITEM_TARGET.load(Ordering::SeqCst) as *mut Object;
        if target.is_null() {
            return;
        }

        let bar: *mut Object = msg_send![class!(NSStatusBar), systemStatusBar];
        if bar.is_null() {
            eprintln!("WindOver: NSStatusBar is unavailable");
            return;
        }
        let status: *mut Object = msg_send![bar, statusItemWithLength: -1.0f64];
        if status.is_null() {
            eprintln!("WindOver: could not create the status item");
            return;
        }
        let retained: *mut Object = msg_send![status, retain];
        STATUS_ITEM.store(retained as usize, Ordering::SeqCst);

        let button: *mut Object = msg_send![status, button];
        let symbol = ns_string("rectangle.on.rectangle");
        let description = ns_string("WindOver");
        let image: *mut Object = msg_send![class!(NSImage),
            imageWithSystemSymbolName: symbol
            accessibilityDescription: description];
        let _: () = msg_send![symbol, release];
        let _: () = msg_send![description, release];
        if !image.is_null() {
            let _: () = msg_send![image, setTemplate: true];
            let _: () = msg_send![button, setImage: image];
        } else {
            let title = ns_string("W");
            let _: () = msg_send![button, setTitle: title];
            let _: () = msg_send![title, release];
        }
        let tooltip = ns_string("WindOver — window control");
        let _: () = msg_send![button, setToolTip: tooltip];
        let _: () = msg_send![tooltip, release];

        let menu = new_menu("WindOver");
        let _: () = msg_send![menu, setAutoenablesItems: false];

        add_action_item(menu, "Left Half", Action::LeftHalf, target);
        add_action_item(menu, "Right Half", Action::RightHalf, target);
        add_action_item(menu, "Maximize", Action::Maximize, target);
        add_separator(menu);

        let send = new_menu("Send to Display");
        add_action_item(send, "Left Screen", Action::MoveLeft, target);
        add_action_item(send, "Right Screen", Action::MoveRight, target);
        add_action_item(send, "Upper Screen", Action::MoveUp, target);
        add_action_item(send, "Lower Screen", Action::MoveDown, target);
        add_separator(send);
        add_action_item(send, "Next Display", Action::NextDisplay, target);
        add_action_item(send, "Previous Display", Action::PreviousDisplay, target);
        add_submenu(menu, "Send to Display", send);
        let _: () = msg_send![send, release];

        let layouts = new_menu("More Layouts");
        add_action_item(layouts, "Top Half", Action::TopHalf, target);
        add_action_item(layouts, "Bottom Half", Action::BottomHalf, target);
        add_action_item(layouts, "Center", Action::Center, target);
        add_action_item(layouts, "Fill Screen", Action::FillScreen, target);
        add_submenu(menu, "More Layouts", layouts);
        let _: () = msg_send![layouts, release];

        add_action_item(menu, "Restore Last Frame", Action::Restore, target);
        add_separator(menu);

        add_command_item(menu, "Open WindOver", MENU_OPEN_CONTROL, "", 0, target);
        add_command_item(menu, "Shortcuts…", MENU_OPEN_SHORTCUTS, "", 0, target);
        add_command_item(
            menu,
            "Settings…",
            MENU_OPEN_SETTINGS,
            ",",
            NS_COMMAND_MODIFIER,
            target,
        );
        add_command_item(menu, "About WindOver", MENU_OPEN_ABOUT, "", 0, target);
        add_separator(menu);
        add_command_item(menu, "Quit WindOver", MENU_QUIT, "q", NS_COMMAND_MODIFIER, target);

        let _: () = msg_send![status, setMenu: menu];
        let _: () = msg_send![menu, release];
    }
}

/// Create the status-bar item once the application has finished launching.
/// Building it from `WindOverApp::new` is too early for AppKit to lay the item
/// out, which leaves an invisible zero-height status button.
pub fn install_status_item() {
    let target = menu_target();
    if target.is_null() {
        eprintln!("WindOver: could not create the status menu target");
        return;
    }
    unsafe {
        let _: () = msg_send![class!(NSTimer),
            scheduledTimerWithTimeInterval: 0.5f64
            target: target
            selector: sel!(installStatus:)
            userInfo: std::ptr::null_mut::<Object>()
            repeats: false];
    }
}

extern "C" fn install_status(_this: &Object, _cmd: Sel, _timer: *mut Object) {
    create_status_item();
}


// ---------------------------------------------------------------------------
// Carbon global hotkeys
// ---------------------------------------------------------------------------

type EventHotKeyRef = *mut c_void;
type EventHandlerRef = *mut c_void;
type EventRef = *mut c_void;
type EventTargetRef = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

const K_EVENT_CLASS_KEYBOARD: u32 = 0x6b65_7962; // 'keyb'
const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
const K_EVENT_PARAM_DIRECT_OBJECT: u32 = 0x2d2d_2d2d; // '----'
const TYPE_EVENT_HOT_KEY_ID: u32 = 0x686b_6964; // 'hkid'
const HOTKEY_SIGNATURE: u32 = 0x574e_4457; // 'WNDW'

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn GetApplicationEventTarget() -> EventTargetRef;
    fn InstallEventHandler(
        target: EventTargetRef,
        handler: Option<unsafe extern "C" fn(*mut c_void, EventRef, *mut c_void) -> i32>,
        num_types: usize,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        out_ref: *mut EventHandlerRef,
    ) -> i32;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        hotkey_id: EventHotKeyID,
        target: EventTargetRef,
        options: u32,
        out_ref: *mut EventHotKeyRef,
    ) -> i32;
    fn UnregisterEventHotKey(ref_: EventHotKeyRef) -> i32;
    fn GetEventParameter(
        event: EventRef,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        buffer_size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> i32;
}

static HOTKEY_QUEUE: Mutex<Vec<Action>> = Mutex::new(Vec::new());
static HOTKEY_ACTIONS: Mutex<Vec<Option<Action>>> = Mutex::new(Vec::new());

unsafe extern "C" fn hotkey_handler(
    _call_ref: *mut c_void,
    event: EventRef,
    _user_data: *mut c_void,
) -> i32 {
    let mut hotkey = EventHotKeyID {
        signature: 0,
        id: 0,
    };
    let mut actual_type = 0u32;
    let mut actual_size = 0usize;
    let err = GetEventParameter(
        event,
        K_EVENT_PARAM_DIRECT_OBJECT,
        TYPE_EVENT_HOT_KEY_ID,
        &mut actual_type,
        std::mem::size_of::<EventHotKeyID>(),
        &mut actual_size,
        &mut hotkey as *mut _ as *mut c_void,
    );
    if err == 0 {
        if let Some(Some(action)) = HOTKEY_ACTIONS
            .lock()
            .ok()
            .and_then(|v| v.get(hotkey.id as usize).copied())
        {
            // With the panel open the UI polls this queue and can also update
            // its status line. With the panel closed there may be no egui
            // frames at all, so act immediately.
            if WINDOW_VISIBLE.load(Ordering::SeqCst) {
                if let Ok(mut q) = HOTKEY_QUEUE.lock() {
                    q.push(action);
                }
            } else if let Err(error) = perform_background_action(action) {
                eprintln!("WindOver hotkey: {error}");
                beep();
            }
        }
        0
    } else {
        -9874 // eventNotHandledErr
    }
}

pub struct HotkeyManager {
    refs: Vec<EventHotKeyRef>,
    installed: bool,
}

impl HotkeyManager {
    pub fn new() -> Self {
        let installed = unsafe {
            let spec = EventTypeSpec {
                event_class: K_EVENT_CLASS_KEYBOARD,
                event_kind: K_EVENT_HOT_KEY_PRESSED,
            };
            let mut handler: EventHandlerRef = std::ptr::null_mut();
            let err = InstallEventHandler(
                GetApplicationEventTarget(),
                Some(hotkey_handler),
                1,
                &spec,
                std::ptr::null_mut(),
                &mut handler,
            );
            err == 0
        };
        Self {
            refs: Vec::new(),
            installed,
        }
    }

    pub fn register(&mut self, bindings: &[(Action, Shortcut)]) -> Vec<String> {
        self.clear();
        let mut errors = Vec::new();
        if !self.installed {
            errors.push("Global shortcuts are unavailable on this system.".to_string());
            return errors;
        }
        if let Ok(mut actions) = HOTKEY_ACTIONS.lock() {
            actions.clear();
            actions.resize(bindings.len(), None);
        }
        for (i, (action, shortcut)) in bindings.iter().enumerate() {
            if !shortcut.is_set() || !shortcut.has_modifier() {
                continue;
            }
            if let Ok(mut actions) = HOTKEY_ACTIONS.lock() {
                if i < actions.len() {
                    actions[i] = Some(*action);
                }
            }
            let mut hotkey_ref: EventHotKeyRef = std::ptr::null_mut();
            let id = EventHotKeyID {
                signature: HOTKEY_SIGNATURE,
                id: i as u32,
            };
            let err = unsafe {
                RegisterEventHotKey(
                    shortcut.key_code,
                    shortcut.carbon_modifiers(),
                    id,
                    GetApplicationEventTarget(),
                    0,
                    &mut hotkey_ref,
                )
            };
            if err == 0 && !hotkey_ref.is_null() {
                self.refs.push(hotkey_ref);
            } else {
                if let Ok(mut actions) = HOTKEY_ACTIONS.lock() {
                    if i < actions.len() {
                        actions[i] = None;
                    }
                }
                errors.push(format!(
                    "{} is already used by another app.",
                    shortcut.display()
                ));
            }
        }
        errors
    }

    pub fn unregister_all(&mut self) {
        self.clear();
    }

    fn clear(&mut self) {
        for r in self.refs.drain(..) {
            unsafe {
                UnregisterEventHotKey(r);
            }
        }
    }

    pub fn poll(&self) -> Vec<Action> {
        let mut out = Vec::new();
        if let Ok(mut q) = HOTKEY_QUEUE.lock() {
            out.extend(q.drain(..));
        }
        out
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        self.clear();
    }
}

#[allow(dead_code)]
pub fn class_name(obj: *mut Object) -> String {
    if obj.is_null() {
        return "nil".to_string();
    }
    unsafe {
        let name: *const c_char = msg_send![obj, className];
        if name.is_null() {
            "nil".to_string()
        } else {
            CStr::from_ptr(name).to_string_lossy().into_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression test for the "Request access" crash. With a NULL-callback
    /// dictionary, looking up the prompt key by a fresh CFString returns NULL;
    /// the typed callbacks make the lookup work by string value.
    #[test]
    fn accessibility_options_use_typed_dictionary_callbacks() {
        unsafe {
            let dict = accessibility_options();
            assert!(!dict.is_null(), "options dictionary was not created");
            let key = cf_string("AXTrustedCheckOptionPrompt");
            assert!(!key.is_null());
            let value = CFDictionaryGetValue(dict, key as *const c_void);
            assert!(!value.is_null(), "prompt key was not found in options");
            assert_ne!(CFBooleanGetValue(value), 0, "prompt value was not true");
            CFRelease(key);
            CFRelease(dict);
        }
    }
}
