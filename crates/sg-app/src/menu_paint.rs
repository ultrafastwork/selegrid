//! Draws the items of popup menus in the app's colors.
//!
//! The menus are Windows' own (it places them, moves through them and opens
//! submenus), and Windows paints them in its own gray, which no setting
//! changes for the column of ticks. So as a menu opens, its items are marked
//! as drawn by their owner; they keep their texts, for screen readers.
//!
//! Like `alt_key.rs`, which hands the window's messages on, this is unsafe
//! code: NSH has nothing for it.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use nsh_platform_windows::windows::Win32::Foundation::{
    COLORREF, HWND, LPARAM, RECT, SIZE, WPARAM,
};
use nsh_platform_windows::windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BITMAP, BLENDFUNCTION, CreateCompatibleDC,
    CreateFontIndirectW, CreatePen, CreateSolidBrush, DT_CALCRECT, DT_HIDEPREFIX, DT_LEFT,
    DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, ExcludeClipRect,
    FillRect, FrameRect, GetDC, GetObjectW, GetTextExtentPoint32W, GetWindowDC, HBITMAP, HBRUSH,
    HDC, HFONT, HGDIOBJ, LineTo, MoveToEx, PS_SOLID, ReleaseDC, RoundRect, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use nsh_platform_windows::windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_CHECKED, ODS_DISABLED, ODS_GRAYED, ODS_NOACCEL,
    ODS_SELECTED, ODT_MENU,
};
use nsh_platform_windows::windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SystemParametersInfoForDpi,
};
use nsh_platform_windows::windows::Win32::UI::WindowsAndMessaging::{
    GetMenuItemCount, GetMenuItemInfoW, GetWindowRect, HMENU, MENUINFO, MENUITEMINFOW,
    MFT_OWNERDRAW, MFT_SEPARATOR, MIIM_BITMAP, MIIM_DATA, MIIM_FTYPE, MIIM_STRING, MIIM_SUBMENU,
    MIM_BACKGROUND, MSGF_MENU, NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, SetMenuInfo,
    SetMenuItemInfoW,
};
use nsh_platform_windows::windows::core::PWSTR;

use nsh_platform_windows::windows::Win32::Foundation::LRESULT;
use nsh_platform_windows::windows::Win32::System::Threading::GetCurrentThreadId;
use nsh_platform_windows::windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass,
};
use nsh_platform_windows::windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetClassNameW, HCBT_CREATEWND, IsWindowVisible, MN_GETHMENU, PRF_NONCLIENT,
    SendMessageW, SetWindowsHookExW, WH_CBT, WM_NCDESTROY, WM_NCPAINT, WM_PRINT,
};

use crate::colors::{self, Pair};

/// 0: Windows draws the menus; 1: ours in light; 2: in dark.
static LOOK: AtomicU8 = AtomicU8::new(0);

/// Menus opened from now on are drawn for the light or dark appearance.
pub fn set_dark(dark: bool) {
    LOOK.store(1 + u8::from(dark), Ordering::Relaxed);
}

fn color(of: Pair) -> COLORREF {
    let rgb = if LOOK.load(Ordering::Relaxed) == 2 {
        of.dark
    } else {
        of.light
    };
    colorref(rgb)
}

fn colorref(rgb: u32) -> COLORREF {
    let [_, r, g, b] = rgb.to_be_bytes();
    COLORREF(u32::from_be_bytes([0, b, g, r]))
}

/// The color halfway between two.
fn halfway(a: Pair, b: Pair) -> Pair {
    let mix = |a: u32, b: u32| ((a & 0xFE_FEFE) >> 1) + ((b & 0xFE_FEFE) >> 1);
    Pair {
        light: mix(a.light, b.light),
        dark: mix(a.dark, b.dark),
    }
}

/// What an item shows.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Item {
    label: Vec<u16>,
    shortcut: Vec<u16>,
    separator: bool,
    submenu: bool,
    /// An `HBITMAP`, or 0.
    picture: isize,
}

/// A menu text's label and what follows its tab.
fn parts(text: &[u16]) -> (Vec<u16>, Vec<u16>) {
    let mut halves = text.splitn(2, |&c| c == u16::from(b'\t'));
    let mut half = || halves.next().unwrap_or_default().to_vec();
    (half(), half())
}

/// The items of the menus open now. An item's data is its place here,
/// counted from 1.
static ITEMS: Mutex<Vec<Item>> = Mutex::new(Vec::new());

/// The windows of those menus, as addresses: a submenu follows its menu.
static WINDOWS: Mutex<Vec<isize>> = Mutex::new(Vec::new());

fn item(data: usize) -> Option<Item> {
    let items = ITEMS.lock().unwrap_or_else(|p| p.into_inner());
    items.get(data.checked_sub(1)?).cloned()
}

/// A first menu is about to open: those before it are gone.
pub fn begin() {
    ITEMS.lock().unwrap_or_else(|p| p.into_inner()).clear();
    WINDOWS.lock().unwrap_or_else(|p| p.into_inner()).clear();
}

/// Takes over the items of `menu`, about to show, and the pictures of those
/// taken over before: NSH gives them some only once the menu is open.
pub fn take(menu: HMENU) {
    if LOOK.load(Ordering::Relaxed) == 0 {
        return;
    }
    // SAFETY: plain calls on an open menu; the buffer outlives them, and its
    // size is passed along. `ITEMS` is free when an item changes, as Windows
    // may ask for its size at once.
    unsafe {
        let count = u32::try_from(GetMenuItemCount(Some(menu))).unwrap_or(0);
        let mut buffer = [0u16; 512];
        for i in 0..count {
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_STRING | MIIM_SUBMENU | MIIM_BITMAP | MIIM_DATA,
                dwTypeData: PWSTR(buffer.as_mut_ptr()),
                cch: buffer.len() as u32,
                ..Default::default()
            };
            if GetMenuItemInfoW(menu, i, true, &mut info).is_err() {
                continue;
            }
            let picture = info.hbmpItem.0 as isize;
            let place = if !info.fType.contains(MFT_OWNERDRAW) {
                let separator = info.fType.contains(MFT_SEPARATOR);
                let length = if separator { 0 } else { info.cch as usize };
                let (label, shortcut) = parts(&buffer[..length.min(buffer.len())]);
                let mut items = ITEMS.lock().unwrap_or_else(|p| p.into_inner());
                items.push(Item {
                    label,
                    shortcut,
                    separator,
                    submenu: !info.hSubMenu.is_invalid(),
                    picture,
                });
                items.len()
            } else if picture != 0 {
                let mut items = ITEMS.lock().unwrap_or_else(|p| p.into_inner());
                let Some(item) = items.get_mut(info.dwItemData.wrapping_sub(1)) else {
                    continue;
                };
                item.picture = picture;
                info.dwItemData
            } else {
                continue;
            };
            let ours = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                // An item with a bitmap of its own gets its size from it.
                fMask: MIIM_FTYPE | MIIM_DATA | MIIM_BITMAP,
                hbmpItem: HBITMAP::default(),
                fType: info.fType | MFT_OWNERDRAW,
                dwItemData: place,
                ..Default::default()
            };
            if let Err(err) = SetMenuItemInfoW(menu, i, true, &ours) {
                log::warn!("could not take over a menu item: {err}");
            }
        }
    }
}
/// Answers `WM_ENTERIDLE`, which Windows sends once the menu whose window
/// comes with it is drawn, and after each change: late pictures are taken,
/// and the bright frame Windows gives a menu with items of ours is drawn over.
pub fn edge(wparam: WPARAM, lparam: LPARAM) {
    if wparam.0 != MSGF_MENU as usize || LOOK.load(Ordering::Relaxed) == 0 {
        return;
    }
    let menu = HWND(lparam.0 as *mut _);
    // SAFETY: a plain message to the menu's window, which is open.
    let items = unsafe { SendMessageW(menu, MN_GETHMENU, None, None) };
    if items.0 != 0 {
        take(HMENU(items.0 as *mut _));
    }
    let mut open = WINDOWS.lock().unwrap_or_else(|p| p.into_inner());
    if !open.contains(&lparam.0) {
        open.push(lparam.0);
    }
    // A menu gets its own frame back when a submenu of it opens.
    for &window in open.iter() {
        frame_window(HWND(window as *mut _));
    }
}

fn frame_window(menu: HWND) {
    // SAFETY: a plain call; it fails for a window that is gone.
    if unsafe { IsWindowVisible(menu) }.as_bool() {
        frame_now(menu);
    }
}

/// Draws the frame round a menu's window, shown or about to be.
fn frame_now(menu: HWND) {
    // SAFETY: plain calls on the window's own context, given back here;
    // they fail for a window that is gone.
    unsafe {
        let dc = GetWindowDC(Some(menu));
        if dc.is_invalid() {
            return;
        }
        frame_on(menu, dc);
        ReleaseDC(Some(menu), dc);
    }
}

/// Draws the frame of `menu` on `dc`, which covers the whole window.
fn frame_on(menu: HWND, dc: HDC) {
    let mut place = RECT::default();
    // SAFETY: plain calls; the context is the caller's, the brush ours.
    unsafe {
        if GetWindowRect(menu, &mut place).is_err() {
            return;
        }
        let around = RECT {
            left: 0,
            top: 0,
            right: place.right - place.left,
            bottom: place.bottom - place.top,
        };
        let brush = CreateSolidBrush(color(colors::HEADER_LINE));
        FrameRect(dc, &around, brush);
        let _ = DeleteObject(brush.into());
    }
}

/// Our subclass's id on a menu's window.
const MENU_SUBCLASS: usize = 0x5348;

/// Watches this thread's new windows, so that each menu's window draws our
/// frame whenever Windows draws its own. A menu that fades in gets no
/// `WM_NCPAINT` and no `WM_PAINT`: Windows asks it once for a picture of
/// itself (`WM_PRINT`, frame included), fades that in and keeps showing it.
/// The frame `edge` draws during the fade is lost, so without this the
/// bright frame stays until the next `WM_ENTERIDLE` after the fade, often a
/// second or two later (a mouse move). Run it on the window's thread, once.
pub fn watch() {
    static WATCHING: AtomicBool = AtomicBool::new(false);
    if WATCHING.swap(true, Ordering::Relaxed) {
        return;
    }
    // SAFETY: a hook on this thread only, for the life of the app; its
    // procedure hands every call on.
    let hooked = unsafe { SetWindowsHookExW(WH_CBT, Some(new_window), None, GetCurrentThreadId()) };
    if let Err(err) = hooked {
        log::warn!("could not watch for menus; their frames show late: {err}");
    }
}

/// Whether `window` is a popup menu's (class `#32768`).
fn is_menu(window: HWND) -> bool {
    let mut name = [0u16; 16];
    // SAFETY: a plain call with a buffer whose size is passed along.
    let length = unsafe { GetClassNameW(window, &mut name) };
    let length = usize::try_from(length).unwrap_or(0).min(name.len());
    String::from_utf16_lossy(&name[..length]) == "#32768"
}

unsafe extern "system" fn new_window(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HCBT_CREATEWND as i32 && LOOK.load(Ordering::Relaxed) != 0 {
        let window = HWND(wparam.0 as *mut _);
        if is_menu(window) {
            // SAFETY: a window of this thread, just made; `menu_proc`
            // removes itself when it goes.
            let _ = unsafe { SetWindowSubclass(window, Some(menu_proc), MENU_SUBCLASS, 0) };
        }
    }
    // SAFETY: the arguments the hook was called with.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn menu_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if msg == WM_NCDESTROY {
        // SAFETY: removes the subclass `new_window` installed; a failure
        // means it is gone already.
        let _ = unsafe { RemoveWindowSubclass(hwnd, Some(menu_proc), id) };
    }
    // SAFETY: the default handling of a subclassed window, with the
    // arguments Windows passed.
    let answer = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    if LOOK.load(Ordering::Relaxed) != 0 {
        if msg == WM_NCPAINT {
            frame_now(hwnd);
        } else if msg == WM_PRINT && lparam.0 & PRF_NONCLIENT as isize != 0 {
            // A picture of the window, as for its fade as it opens.
            frame_on(hwnd, HDC(wparam.0 as *mut _));
        }
    }
    answer
}

/// Paints what lies around the items of `menu`.
pub fn paint_behind(menu: HMENU) {
    if LOOK.load(Ordering::Relaxed) == 0 {
        return;
    }
    /// The brush of the last color, as an address. One lives on when the
    /// appearance changes: a menu still open may use it.
    static BRUSH: Mutex<(u32, usize)> = Mutex::new((0, 0));
    let back = color(colors::POPOVER);
    let mut brush = BRUSH.lock().unwrap_or_else(|p| p.into_inner());
    if brush.1 == 0 || brush.0 != back.0 {
        // SAFETY: a plain call; a failure gives a null brush.
        *brush = (back.0, unsafe { CreateSolidBrush(back) }.0 as usize);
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

/// Lengths of an item, in points: Windows' own menus' at 100%.
const HEIGHT: i32 = 22;
const SEPARATOR: i32 = 7;
/// Where the texts start: after the tick or the picture.
const GUTTER: i32 = 32;
/// Between a label and its shortcut.
const GAP: i32 = 28;
/// The end, with room for a submenu's arrow.
const END: i32 = 24;
/// How far the box under the pointer stays from the edges.
const INSET: i32 = 3;

struct Scale(i32);

impl Scale {
    fn of(window: HWND) -> Scale {
        // SAFETY: a plain call; 0 for a window that is gone.
        Scale(unsafe { GetDpiForWindow(window) }.max(96) as i32)
    }

    fn px(&self, points: i32) -> i32 {
        (points * self.0 + 48) / 96
    }
}

/// Windows' font for menus, for a resolution.
fn font(scale: &Scale) -> Option<HFONT> {
    /// The last one, with its resolution.
    static FONT: Mutex<(i32, usize)> = Mutex::new((0, 0));
    let mut kept = FONT.lock().unwrap_or_else(|p| p.into_inner());
    if kept.0 != scale.0 || kept.1 == 0 {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        // SAFETY: `metrics` has the size it says. The old font is ours and
        // selected nowhere: every drawing puts back what was there.
        unsafe {
            SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some((&raw mut metrics).cast::<c_void>()),
                0,
                scale.0 as u32,
            )
            .ok()?;
            let made = CreateFontIndirectW(&metrics.lfMenuFont);
            if made.is_invalid() {
                return None;
            }
            if kept.1 != 0 {
                let _ = DeleteObject(HGDIOBJ(kept.1 as *mut _));
            }
            *kept = (scale.0, made.0 as usize);
        }
    }
    Some(HFONT(kept.1 as *mut _))
}

/// Answers `WM_MEASUREITEM`. Whether the item is ours.
///
/// # Safety
/// `lparam` is the one that came with the message.
pub unsafe fn measure(window: HWND, lparam: LPARAM) -> bool {
    // SAFETY: Windows passes a valid structure for the time of the message.
    let Some(asked) = (unsafe { (lparam.0 as *mut MEASUREITEMSTRUCT).as_mut() }) else {
        return false;
    };
    if asked.CtlType != ODT_MENU {
        return false;
    }
    let Some(item) = item(asked.itemData) else {
        return false;
    };
    let scale = Scale::of(window);
    if item.separator {
        asked.itemWidth = 0;
        asked.itemHeight = scale.px(SEPARATOR) as u32;
        return true;
    }
    let mut texts = 0;
    // SAFETY: plain drawing calls on the window's own context, given back
    // with the font it had.
    unsafe {
        let dc = GetDC(Some(window));
        let before = font(&scale).map(|f| SelectObject(dc, f.into()));
        let mut label = item.label;
        if !label.is_empty() {
            let mut area = RECT::default();
            DrawTextW(dc, &mut label, &mut area, DT_SINGLELINE | DT_CALCRECT);
            texts += area.right;
        }
        if !item.shortcut.is_empty() {
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &item.shortcut, &mut size);
            texts += size.cx + scale.px(GAP);
        }
        if let Some(before) = before {
            SelectObject(dc, before);
        }
        ReleaseDC(Some(window), dc);
    }
    asked.itemWidth = (texts + scale.px(GUTTER + END)) as u32;
    asked.itemHeight = scale.px(HEIGHT) as u32;
    true
}

/// Answers `WM_DRAWITEM`. Whether the item is ours.
///
/// # Safety
/// `lparam` is the one that came with the message.
pub unsafe fn draw(window: HWND, lparam: LPARAM) -> bool {
    // SAFETY: Windows passes a valid structure for the time of the message.
    let Some(asked) = (unsafe { (lparam.0 as *const DRAWITEMSTRUCT).as_ref() }) else {
        return false;
    };
    if asked.CtlType != ODT_MENU {
        return false;
    }
    let Some(item) = item(asked.itemData) else {
        return false;
    };
    let scale = Scale::of(window);
    let (dc, area) = (asked.hDC, asked.rcItem);
    let on = |state| asked.itemState.0 & state != 0;
    let off = on(ODS_DISABLED.0 | ODS_GRAYED.0);
    // SAFETY: plain drawing calls on the context Windows lends for this
    // message; what is made here is deleted here, after the context has its
    // own objects back.
    unsafe {
        fill(dc, &area, color(colors::POPOVER));
        let middle = (area.top + area.bottom) / 2;
        if item.separator {
            let line = RECT {
                left: area.left + scale.px(INSET + 5),
                right: area.right - scale.px(INSET + 5),
                top: middle,
                bottom: middle + scale.px(1),
            };
            fill(dc, &line, color(colors::LINE));
        } else {
            if on(ODS_SELECTED.0) {
                under_pointer(dc, &area, &scale);
            }
            let text = if off {
                color(halfway(colors::TEXT, colors::POPOVER))
            } else {
                color(colors::TEXT)
            };
            let sign = area.left + scale.px(16);
            if on(ODS_CHECKED.0) {
                // The tick of a picture's row is a frame round it.
                if item.picture == 0 {
                    let points = [(-5, 0), (-2, 3), (5, -4)];
                    strokes(dc, &points, (sign, middle), color(colors::GREEN), &scale);
                } else {
                    frame(dc, (sign, middle), &scale);
                }
            }
            if item.picture != 0 {
                picture(dc, HBITMAP(item.picture as *mut _), (sign, middle));
            }
            if item.submenu {
                let points = [(-2, -4), (2, 0), (-2, 4)];
                let at = (area.right - scale.px(14), middle);
                strokes(dc, &points, at, text, &scale);
            }
            let before = font(&scale).map(|f| SelectObject(dc, f.into()));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, text);
            let mut texts = RECT {
                left: area.left + scale.px(GUTTER),
                right: area.right - scale.px(END),
                ..area
            };
            let line = DT_SINGLELINE | DT_VCENTER;
            let mut label = item.label;
            if !label.is_empty() {
                let keys = if on(ODS_NOACCEL.0) {
                    line | DT_LEFT | DT_HIDEPREFIX
                } else {
                    line | DT_LEFT
                };
                DrawTextW(dc, &mut label, &mut texts, keys);
            }
            let mut shortcut = item.shortcut;
            if !shortcut.is_empty() {
                if !off {
                    SetTextColor(dc, color(colors::TEXT_MUTED));
                }
                DrawTextW(dc, &mut shortcut, &mut texts, line | DT_RIGHT);
            }
            if let Some(before) = before {
                SelectObject(dc, before);
            }
        }
        // Windows draws its own arrow on top otherwise.
        ExcludeClipRect(dc, area.left, area.top, area.right, area.bottom);
    }
    true
}

unsafe fn fill(dc: HDC, area: &RECT, color: COLORREF) {
    // SAFETY: the caller's context; the brush is ours.
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(dc, area, brush);
        let _ = DeleteObject(brush.into());
    }
}

/// A rounded box between `left`, `top`, `right` and `bottom`.
unsafe fn rounded(dc: HDC, b: &RECT, inside: COLORREF, edge: COLORREF, round: i32) {
    // SAFETY: the caller's context gets its objects back before ours go.
    unsafe {
        let brush = CreateSolidBrush(inside);
        let pen = CreatePen(PS_SOLID, 1, edge);
        let brush_before = SelectObject(dc, brush.into());
        let pen_before = SelectObject(dc, pen.into());
        let _ = RoundRect(dc, b.left, b.top, b.right, b.bottom, round, round);
        SelectObject(dc, pen_before);
        SelectObject(dc, brush_before);
        let _ = DeleteObject(pen.into());
        let _ = DeleteObject(brush.into());
    }
}

unsafe fn under_pointer(dc: HDC, area: &RECT, scale: &Scale) {
    let inner = RECT {
        left: area.left + scale.px(INSET),
        right: area.right - scale.px(INSET),
        ..*area
    };
    let hover = color(colors::HOVER);
    // SAFETY: the caller's context.
    unsafe { rounded(dc, &inner, hover, hover, scale.px(6)) }
}

/// The frame round the picture of a chosen row.
unsafe fn frame(dc: HDC, (x, y): (i32, i32), scale: &Scale) {
    let half = scale.px(11);
    let around = RECT {
        left: x - half,
        top: y - half + scale.px(1),
        right: x + half,
        bottom: y + half - scale.px(1),
    };
    let (inside, edge) = (color(colors::PRESSED), color(colors::GREEN));
    // SAFETY: the caller's context.
    unsafe { rounded(dc, &around, inside, edge, scale.px(6)) }
}

/// Lines through `points`, in points from `at`.
unsafe fn strokes(
    dc: HDC,
    points: &[(i32, i32); 3],
    at: (i32, i32),
    color: COLORREF,
    scale: &Scale,
) {
    // SAFETY: the caller's context gets its pen back before ours goes.
    unsafe {
        let pen = CreatePen(PS_SOLID, scale.px(1).max(1), color);
        let before = SelectObject(dc, pen.into());
        let to = |(x, y): (i32, i32)| (at.0 + scale.px(x), at.1 + scale.px(y));
        let [a, b, c] = points.map(to);
        let _ = MoveToEx(dc, a.0, a.1, None);
        let _ = LineTo(dc, b.0, b.1);
        let _ = LineTo(dc, c.0, c.1);
        // A line leaves out its last pixel.
        let _ = LineTo(dc, c.0 + 1, c.1 + (c.1 - b.1).signum());
        SelectObject(dc, before);
        let _ = DeleteObject(pen.into());
    }
}

/// An item's picture (premultiplied, from NSH), its middle at `(x, y)`.
unsafe fn picture(dc: HDC, bitmap: HBITMAP, (x, y): (i32, i32)) {
    let mut about = BITMAP::default();
    // SAFETY: `about` has the size passed; the bitmap is the menu's, which
    // is open. The second context gets its own bitmap back and goes.
    unsafe {
        let size = size_of::<BITMAP>() as i32;
        if GetObjectW(bitmap.into(), size, Some((&raw mut about).cast())) == 0 {
            return;
        }
        let (w, h) = (about.bmWidth, about.bmHeight.abs());
        let from = CreateCompatibleDC(Some(dc));
        let before = SelectObject(from, bitmap.into());
        let over = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        let _ = AlphaBlend(dc, x - w / 2, y - h / 2, w, h, from, 0, 0, w, h, over);
        SelectObject(from, before);
        let _ = DeleteDC(from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_splits_at_its_tab() {
        let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(
            parts(&wide("&Copy\tCtrl+C")),
            (wide("&Copy"), wide("Ctrl+C"))
        );
        assert_eq!(parts(&wide("Delete...")), (wide("Delete..."), vec![]));
        assert_eq!(parts(&[]), (vec![], vec![]));
    }

    #[test]
    fn colors_and_lengths_for_windows() {
        assert_eq!(colorref(0x11_2233).0, 0x33_2211);
        let gray = halfway(
            Pair {
                light: 0,
                dark: 0xFF_FFFF,
            },
            Pair {
                light: 0xFF_FFFF,
                dark: 0,
            },
        );
        assert_eq!((gray.light, gray.dark), (0x7F_7F7F, 0x7F_7F7F));
        assert_eq!(
            [96, 120, 144, 192].map(|d| Scale(d).px(22)),
            [22, 28, 33, 44]
        );
    }
}
