//! Kleine Win32-Hilfsfunktionen, die GUI und Installer gemeinsam nutzen.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, MessageBoxW, HICON, LR_DEFAULTCOLOR, MESSAGEBOX_STYLE,
};

pub const APP_NAME: &str = "Bildskalierer";

/// Registry-Schlüssel (HKCU) für die gemerkten Einstellungen.
pub const SETTINGS_KEY: &str = r"Software\Bildskalierer";

/// Das Programm-Icon; wird bei der Installation neben die EXE geschrieben
/// (für das Kontextmenü) und zur Laufzeit für das Fenster verwendet.
pub static ICON_ICO: &[u8] = include_bytes!("../assets/bildskalierer.ico");

/// UTF-16-String mit abschließender Null für die W-Funktionen der Win32-API.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn wide_os(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

pub fn message_box(owner: HWND, text: &str, style: MESSAGEBOX_STYLE) -> i32 {
    let text = wide(text);
    let title = wide(APP_NAME);
    unsafe { MessageBoxW(owner, text.as_ptr(), title.as_ptr(), style) }
}

/// Lädt das eingebettete Icon in der gewünschten Kantenlänge (Pixel).
/// Gibt bei Problemen ein Null-Handle zurück – dann bleibt es beim Standard-Icon.
pub fn load_icon(size: i32) -> HICON {
    let ico = ICON_ICO;
    if ico.len() < 6 {
        return ptr::null_mut();
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    // (Kantenlänge, Offset, Länge) des am besten passenden Eintrags
    let mut best: Option<(i32, usize, usize)> = None;
    for i in 0..count {
        let entry = 6 + i * 16;
        if entry + 16 > ico.len() {
            break;
        }
        let width = match ico[entry] {
            0 => 256,
            w => w as i32,
        };
        let len = u32::from_le_bytes([
            ico[entry + 8],
            ico[entry + 9],
            ico[entry + 10],
            ico[entry + 11],
        ]) as usize;
        let offset = u32::from_le_bytes([
            ico[entry + 12],
            ico[entry + 13],
            ico[entry + 14],
            ico[entry + 15],
        ]) as usize;
        if offset.checked_add(len).map_or(true, |end| end > ico.len()) {
            continue;
        }
        let better = match best {
            None => true,
            // bevorzugt: kleinster Eintrag, der mindestens so groß ist wie gewünscht
            Some((best_width, _, _)) => {
                if best_width >= size {
                    width >= size && width < best_width
                } else {
                    width > best_width
                }
            }
        };
        if better {
            best = Some((width, offset, len));
        }
    }
    match best {
        Some((_, offset, len)) => unsafe {
            CreateIconFromResourceEx(
                ico[offset..].as_ptr(),
                len as u32,
                1,
                0x0003_0000,
                size,
                size,
                LR_DEFAULTCOLOR,
            )
        },
        None => ptr::null_mut(),
    }
}
