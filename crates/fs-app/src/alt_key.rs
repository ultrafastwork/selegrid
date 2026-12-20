//! Hears the Alt key (or F10) tapped alone, for the ribbon's key tips, and
//! gives popup menus their underlined letters.
//!
//! Windows answers a lone Alt by entering its menu mode, which swallows the
//! next key and beeps at letters no menu bar has; NSH 0.10.1 has no way to
//! turn that off. So the window is subclassed, as NSH itself does for its
//! own messages: the request (`WM_SYSCOMMAND` with `SC_KEYMENU`) is taken
//! and handed to the ribbon. Alt+Space (the window's menu) still goes to
//! Windows.
//!
//! NSH also writes every `&` of a menu item as `&&`, so an item can't have
//! an access key. Labels carry [`ACCESS_KEY`] instead, which becomes the
//! `&` when Windows is about to show the menu.
//!
//! And Windows paints the menus in its own gray; it is given the app's color
//! for what lies behind the items at the same moment.
//!
//! This is the app's only unsafe code.

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::task::{Context, Poll, Waker};

use nsh_platform_windows::windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use nsh_platform_windows::windows::Win32::Graphics::Gdi::{CreateSolidBrush, HBRUSH};
use nsh_platform_windows::windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass,
};
use nsh_platform_windows::windows::Win32::UI::WindowsAndMessaging::{
    GetMenuItemCount, GetMenuStringW, HMENU, MENUINFO, MENUITEMINFOW, MF_BYPOSITION, MIIM_STRING,
    MIM_BACKGROUND, SC_KEYMENU, SetMenuInfo, SetMenuItemInfoW, WM_INITMENUPOPUP, WM_NCDESTROY,
    WM_SYSCOMMAND,
};
use nsh_platform_windows::windows::core::PWSTR;

use crate::colors::Pair;

/// Before a menu label's access key (a private-use character no label
/// has).
pub const ACCESS_KEY: char = '\u{E000}';

static LISTENING: AtomicBool = AtomicBool::new(false);

/// Whether menus may use [`ACCESS_KEY`]: nothing would replace it before
/// [`listen`] worked.
pub fn access_keys_work() -> bool {
    LISTENING.load(Ordering::Relaxed)
}

/// Our subclass's id on the window.
const SUBCLASS: usize = 0x4653; // "FS"

/// Taps not heard yet, and who waits for one. The window's thread writes,
/// the engine's reads.
static TAPS: Mutex<(u32, Option<Waker>)> = Mutex::new((0, None));

fn tapped() {
    let mut taps = TAPS.lock().unwrap_or_else(|p| p.into_inner());
    taps.0 += 1;
    if let Some(waker) = taps.1.take() {
        waker.wake();
    }
}

/// Resolves at the next tap (at once for one nobody heard yet).
pub struct Tap;

impl Future for Tap {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut taps = TAPS.lock().unwrap_or_else(|p| p.into_inner());
        if taps.0 > 0 {
            taps.0 = 0;
            Poll::Ready(())
        } else {
            taps.1 = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

/// What to do with `WM_SYSCOMMAND`: `None` for Windows' own handling,
/// else whether it was a lone Alt (a letter held with Alt reaches the
/// ribbon as a key).
fn lone_alt(wparam: usize, lparam: isize) -> Option<bool> {
    let command = wparam & 0xFFF0;
    if command != SC_KEYMENU as usize || lparam == isize::from(b' ') {
        return None;
    }
    Some(lparam == 0)
}

/// Starts listening on the app's window. Run it on the window's thread
/// (`run_on_main_thread`) once the window shows. Whether it is listening.
pub fn listen() -> bool {
    let Some(window) = nsh_platform_windows::presenting_window() else {
        return false;
    };
    let works = subclass(window);
    LISTENING.store(works, Ordering::Relaxed);
    works
}

/// A menu text (without its NUL) with [`ACCESS_KEY`] as `&`, if it has one.
fn with_access_key(text: &[u16]) -> Option<Vec<u16>> {
    let marker = ACCESS_KEY as u16;
    text.contains(&marker).then(|| {
        text.iter()
            .map(|&c| if c == marker { u16::from(b'&') } else { c })
            .chain(Some(0))
            .collect()
    })
}

/// The background of menus, 0xRRGGBB, plus one; 0: Windows' own.
static MENU_COLOR: AtomicU32 = AtomicU32::new(0);

/// Makes menus take `color` for the light or dark appearance.
pub fn set_menu_color(color: Pair, dark: bool) {
    let rgb = if dark { color.dark } else { color.light };
    MENU_COLOR.store(rgb + 1, Ordering::Relaxed);
}

/// Paints the background of `menu`.
#[allow(unsafe_code)]
fn paint_behind(menu: HMENU) {
    /// The brush of the last color, as an address. One lives on when the
    /// appearance changes: a menu still open may use it.
    static BRUSH: Mutex<(u32, usize)> = Mutex::new((0, 0));
    let Some(rgb) = MENU_COLOR.load(Ordering::Relaxed).checked_sub(1) else {
        return;
    };
    let mut brush = BRUSH.lock().unwrap_or_else(|p| p.into_inner());
    if brush.1 == 0 || brush.0 != rgb {
        let [_, r, g, b] = rgb.to_be_bytes();
        // SAFETY: a plain call; a failure gives a null brush.
        let made = unsafe { CreateSolidBrush(COLORREF(u32::from_be_bytes([0, b, g, r]))) };
        *brush = (rgb, made.0 as usize);
    }
    if brush.1 == 0 {
        return;
    }
    let info = MENUINFO {
        cbSize: size_of::<MENUINFO>() as u32,
        fMask: MIM_BACKGROUND,
        hbrBack: HBRUSH(brush.1 as *mut _),
        ..Default::default()
    };
    // SAFETY: a plain call on the menu Windows is about to show; the brush
    // is never deleted.
    if let Err(err) = unsafe { SetMenuInfo(menu, &info) } {
        log::warn!("could not color a menu: {err}");
    }
}

/// Gives the items of `menu` their access keys.
#[allow(unsafe_code)]
fn underline(menu: HMENU) {
    // SAFETY: plain calls on the menu Windows is about to show, with
    // buffers that outlive them; `text` is NUL-terminated.
    unsafe {
        let count = u32::try_from(GetMenuItemCount(Some(menu))).unwrap_or(0);
        let mut buffer = [0u16; 512];
        for i in 0..count {
            let length = GetMenuStringW(menu, i, Some(&mut buffer), MF_BYPOSITION);
            let length = usize::try_from(length).unwrap_or(0).min(buffer.len());
            let Some(mut text) = with_access_key(&buffer[..length]) else {
                continue;
            };
            let info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_STRING,
                dwTypeData: PWSTR(text.as_mut_ptr()),
                ..Default::default()
            };
            if let Err(err) = SetMenuItemInfoW(menu, i, true, &info) {
                log::warn!("could not set a menu item's letter: {err}");
            }
        }
    }
}

#[allow(unsafe_code)]
fn subclass(window: HWND) -> bool {
    // SAFETY: a plain call on a live window of this thread;
    // `alt_proc` removes itself when the window goes.
    unsafe { SetWindowSubclass(window, Some(alt_proc), SUBCLASS, 0) }.as_bool()
}

#[allow(unsafe_code)]
unsafe extern "system" fn alt_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if msg == WM_SYSCOMMAND
        && let Some(alone) = lone_alt(wparam.0, lparam.0)
    {
        if alone {
            tapped();
        }
        return LRESULT(0);
    }
    if msg == WM_INITMENUPOPUP {
        let menu = HMENU(wparam.0 as *mut _);
        underline(menu);
        paint_behind(menu);
    }
    if msg == WM_NCDESTROY {
        // SAFETY: removes the subclass `subclass` installed; a failure
        // means it is gone already.
        let _ = unsafe { RemoveWindowSubclass(hwnd, Some(alt_proc), id) };
    }
    // SAFETY: the default handling of a subclassed window, with the
    // arguments Windows passed.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_key_markers_become_ampersands() {
        let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(
            with_access_key(&wide("Merge && \u{E000}Center\tX")),
            Some(wide("Merge && &Center\tX\0"))
        );
        assert_eq!(with_access_key(&wide("Plain")), None);
    }

    #[test]
    fn takes_alt_but_leaves_the_window_menu() {
        let keymenu = SC_KEYMENU as usize;
        assert_eq!(lone_alt(keymenu, 0), Some(true));
        assert_eq!(
            lone_alt(keymenu | 3, 0),
            Some(true),
            "low bits are Windows'"
        );
        assert_eq!(lone_alt(keymenu, isize::from(b'h')), Some(false));
        assert_eq!(lone_alt(keymenu, isize::from(b' ')), None, "Alt+Space");
        assert_eq!(lone_alt(0xF060, 0), None, "closing is not ours");
    }
}
