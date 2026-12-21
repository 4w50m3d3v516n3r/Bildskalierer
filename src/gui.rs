//! Das kleine Fenster zur Eingabe der Prozentzahl – und die Logik, die eine
//! Mehrfachauswahl im Explorer in *einem* Fenster zusammenführt.
//!
//! Der Explorer startet bei einer Mehrfachauswahl für jede Datei einen eigenen
//! Prozess. Die erste Instanz legt ein benanntes Mutex an und öffnet (zunächst
//! unsichtbar) das Fenster; alle weiteren Instanzen schicken ihren Dateipfad
//! per WM_COPYDATA an dieses Fenster und beenden sich sofort wieder. Kommt
//! einen Moment lang kein weiterer Pfad, wird das Fenster angezeigt.

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::{mem, ptr, thread};

use windows_sys::core::{w, PCWSTR};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT,
    WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, GetMonitorInfoW, MonitorFromPoint, COLOR_BTNFACE, HBRUSH,
    HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{CreateMutexW, Sleep};
use windows_sys::Win32::UI::Controls::{
    CheckDlgButton, InitCommonControlsEx, IsDlgButtonChecked, BST_CHECKED, BST_UNCHECKED,
    EM_LIMITTEXT, EM_SETSEL, ICC_PROGRESS_CLASS, ICC_STANDARD_CLASSES, ICC_UPDOWN_CLASS,
    INITCOMMONCONTROLSEX, PBM_SETPOS, PBM_SETRANGE32, PROGRESS_CLASSW, UDM_SETBUDDY,
    UDM_SETRANGE32, UDS_ALIGNRIGHT, UDS_ARROWKEYS, UDS_NOTHOUSANDS, UDS_SETBUDDYINT, UPDOWN_CLASSW,
};
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, SystemParametersInfoForDpi,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::resize::{self, MAX_PERCENT, MIN_PERCENT};
use crate::win::{load_icon, message_box, wide, wide_os, APP_NAME, SETTINGS_KEY};

const CLASS_NAME: PCWSTR = w!("Bildskalierer.MainWindow.v1");
const MUTEX_NAME: &str = "Local\\Bildskalierer.Collector.v1";

/// Kennung unserer WM_COPYDATA-Nachrichten und die Antwort „Pfad angenommen“.
const COPYDATA_MAGIC: usize = 0x4253_4B31;
const COPYDATA_ACCEPTED: LRESULT = 0x4253;

/// So lange (ms) wird nach dem letzten eingegangenen Pfad gewartet, bevor das
/// Fenster erscheint. Später eintreffende Pfade werden trotzdem noch ergänzt.
const COLLECT_QUIET_MS: u32 = 250;
const TIMER_COLLECT: usize = 1;

const WM_APP_PROGRESS: u32 = WM_APP + 1;
const WM_APP_DONE: u32 = WM_APP + 2;

const ID_OK: i32 = 1; // IDOK
const ID_CANCEL: i32 = 2; // IDCANCEL
const ID_COUNT: i32 = 100;
const ID_SIZE_LABEL: i32 = 101;
const ID_EDIT: i32 = 102;
const ID_SPIN: i32 = 103;
const ID_PERCENT_LABEL: i32 = 104;
const ID_OVERWRITE: i32 = 105;
const ID_HINT: i32 = 106;
const ID_PROGRESS: i32 = 107;
const ID_PRESET_BASE: i32 = 200;
const PRESETS: [u32; 5] = [25, 50, 75, 150, 200];

// Stile für STATIC-Controls (in windows-sys nur über ein weiteres Feature erreichbar).
const SS_NOPREFIX: u32 = 0x0080;
const SS_ENDELLIPSIS: u32 = 0x4000;

const DEFAULT_PERCENT: u32 = 50;
/// Mehr parallele Bilder bringen kaum noch etwas, kosten aber viel Speicher.
const MAX_WORKERS: usize = 4;

const WINDOW_STYLE_MAIN: WINDOW_STYLE = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
const WINDOW_EX_STYLE_MAIN: WINDOW_EX_STYLE = 0;

/// Fensterinhalt in „96-dpi-Pixeln“; wird für den jeweiligen Monitor skaliert.
const CLIENT_WIDTH: i32 = 380;
const CLIENT_HEIGHT: i32 = 220;
/// (Control-ID, x, y, Breite, Höhe)
const LAYOUT: &[(i32, i32, i32, i32, i32)] = &[
    (ID_COUNT, 16, 14, 348, 18),
    (ID_SIZE_LABEL, 16, 46, 84, 18),
    (ID_EDIT, 104, 42, 76, 24),
    (ID_PERCENT_LABEL, 186, 46, 24, 18),
    (ID_PRESET_BASE, 16, 78, 64, 26),
    (ID_PRESET_BASE + 1, 87, 78, 64, 26),
    (ID_PRESET_BASE + 2, 158, 78, 64, 26),
    (ID_PRESET_BASE + 3, 229, 78, 64, 26),
    (ID_PRESET_BASE + 4, 300, 78, 64, 26),
    (ID_OVERWRITE, 16, 116, 348, 20),
    (ID_HINT, 16, 144, 348, 18),
    (ID_PROGRESS, 16, 145, 348, 16),
    (ID_OK, 172, 176, 92, 28),
    (ID_CANCEL, 272, 176, 92, 28),
];

struct State {
    files: Vec<PathBuf>,
    seen: HashSet<String>,
    /// Nimmt das Fenster noch Pfade weiterer Instanzen an?
    accepting: bool,
    processing: bool,
    visible: bool,
    mutex: HANDLE,
    font: HFONT,
    total: usize,
    cancel: Arc<AtomicBool>,
    errors: Arc<Mutex<Vec<(PathBuf, String)>>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        files: Vec::new(),
        seen: HashSet::new(),
        accepting: false,
        processing: false,
        visible: false,
        mutex: ptr::null_mut(),
        font: ptr::null_mut(),
        total: 0,
        cancel: Arc::new(AtomicBool::new(false)),
        errors: Arc::new(Mutex::new(Vec::new())),
    });
}

/// Kurzer Zugriff auf den Fensterzustand. Im Closure dürfen keine Win32-Aufrufe
/// stehen, die wieder in die Fensterprozedur führen könnten.
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn add_files(files: impl IntoIterator<Item = PathBuf>) {
    with_state(|s| {
        for file in files {
            if s.seen.insert(file.to_string_lossy().to_lowercase()) {
                s.files.push(file);
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Einstieg: erste Instanz werden oder Pfade an die erste Instanz weiterreichen
// ---------------------------------------------------------------------------

pub fn run(files: Vec<PathBuf>) {
    let mutex_name = wide(MUTEX_NAME);
    unsafe {
        for _ in 0..80 {
            let mutex = CreateMutexW(ptr::null(), 0, mutex_name.as_ptr());
            let already_exists = GetLastError() == ERROR_ALREADY_EXISTS;
            if !mutex.is_null() && !already_exists {
                run_primary(files, mutex);
                return;
            }
            if !mutex.is_null() {
                CloseHandle(mutex);
            }
            if send_to_primary(&files) {
                return;
            }
            // Die erste Instanz baut ihr Fenster vielleicht gerade erst auf
            // (oder beendet sich gerade) – gleich noch einmal versuchen.
            Sleep(40);
        }
        // Niemand hat die Pfade angenommen: eigenes Fenster öffnen.
        run_primary(files, ptr::null_mut());
    }
}

unsafe fn send_to_primary(files: &[PathBuf]) -> bool {
    let mut hwnd: HWND = ptr::null_mut();
    loop {
        hwnd = FindWindowExW(ptr::null_mut(), hwnd, CLASS_NAME, ptr::null());
        if hwnd.is_null() {
            return false;
        }
        // Der ersten Instanz erlauben, ihr Fenster in den Vordergrund zu holen.
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != 0 {
            AllowSetForegroundWindow(pid);
        }

        let mut delivered = false;
        for (index, file) in files.iter().enumerate() {
            let path = wide_os(file.as_os_str());
            let data = COPYDATASTRUCT {
                dwData: COPYDATA_MAGIC,
                cbData: (path.len() * mem::size_of::<u16>()) as u32,
                lpData: path.as_ptr() as *mut c_void,
            };
            let mut answer: usize = 0;
            let sent = SendMessageTimeoutW(
                hwnd,
                WM_COPYDATA,
                0,
                &data as *const COPYDATASTRUCT as LPARAM,
                SMTO_ABORTIFHUNG,
                3000,
                &mut answer,
            );
            if sent != 0 && answer == COPYDATA_ACCEPTED as usize {
                delivered = true;
            } else if index == 0 {
                // Dieses Fenster nimmt nichts (mehr) an – nächstes probieren.
                break;
            }
        }
        if delivered {
            return true;
        }
    }
}

unsafe fn run_primary(files: Vec<PathBuf>, mutex: HANDLE) {
    let controls = INITCOMMONCONTROLSEX {
        dwSize: mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_STANDARD_CLASSES | ICC_UPDOWN_CLASS | ICC_PROGRESS_CLASS,
    };
    InitCommonControlsEx(&controls);

    let instance = GetModuleHandleW(ptr::null());
    let class = WNDCLASSEXW {
        cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: load_icon(GetSystemMetrics(SM_CXICON)),
        hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
        hbrBackground: (COLOR_BTNFACE + 1) as usize as HBRUSH,
        lpszMenuName: ptr::null(),
        lpszClassName: CLASS_NAME,
        hIconSm: load_icon(GetSystemMetrics(SM_CXSMICON)),
    };
    RegisterClassExW(&class);

    with_state(|s| {
        s.mutex = mutex;
        s.accepting = true;
    });
    add_files(files);

    // Das Fenster auf dem Monitor öffnen, auf dem gerade der Mauszeiger ist.
    let mut cursor = POINT { x: 0, y: 0 };
    GetCursorPos(&mut cursor);
    let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
    let mut info: MONITORINFO = mem::zeroed();
    info.cbSize = mem::size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(monitor, &mut info);
    let work = info.rcWork;

    let title = wide(APP_NAME);
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE_MAIN,
        CLASS_NAME,
        title.as_ptr(),
        WINDOW_STYLE_MAIN,
        work.left,
        work.top,
        300,
        200,
        ptr::null_mut(),
        ptr::null_mut(),
        instance,
        ptr::null(),
    );
    if hwnd.is_null() {
        message_box(
            ptr::null_mut(),
            "Das Fenster konnte nicht geöffnet werden.",
            MB_OK | MB_ICONERROR,
        );
        return;
    }

    let dpi = GetDpiForWindow(hwnd).max(96);
    apply_layout(hwnd, dpi);
    let (width, height) = window_size(dpi);
    let x = work.left + ((work.right - work.left) - width) / 2;
    let y = work.top + ((work.bottom - work.top) - height) * 2 / 5;
    SetWindowPos(
        hwnd,
        ptr::null_mut(),
        x,
        y,
        width,
        height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    update_count_label(hwnd);

    // Noch unsichtbar bleiben, bis alle Instanzen ihre Pfade abgeliefert haben.
    SetTimer(hwnd, TIMER_COLLECT, COLLECT_QUIET_MS, None);

    let mut msg: MSG = mem::zeroed();
    while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
        // IsDialogMessage sorgt für Tab, Enter (= OK) und Esc (= Abbrechen).
        if IsDialogMessageW(hwnd, &msg) == 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    release_mutex();
}

unsafe fn release_mutex() {
    let mutex = with_state(|s| mem::replace(&mut s.mutex, ptr::null_mut()));
    if !mutex.is_null() {
        CloseHandle(mutex);
    }
}

// ---------------------------------------------------------------------------
// Fensteraufbau
// ---------------------------------------------------------------------------

fn scale(value: i32, dpi: u32) -> i32 {
    (value as i64 * dpi as i64 / 96) as i32
}

unsafe fn window_size(dpi: u32) -> (i32, i32) {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: scale(CLIENT_WIDTH, dpi),
        bottom: scale(CLIENT_HEIGHT, dpi),
    };
    AdjustWindowRectExForDpi(&mut rect, WINDOW_STYLE_MAIN, 0, WINDOW_EX_STYLE_MAIN, dpi);
    (rect.right - rect.left, rect.bottom - rect.top)
}

unsafe fn create_controls(hwnd: HWND) {
    let instance = GetModuleHandleW(ptr::null());
    let create = |class: PCWSTR, text: &str, style: u32, ex_style: u32, id: i32| -> HWND {
        let text = wide(text);
        CreateWindowExW(
            ex_style,
            class,
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            0,
            0,
            0,
            0,
            hwnd,
            id as usize as HMENU,
            instance,
            ptr::null(),
        )
    };
    let static_class = w!("STATIC");
    let button_class = w!("BUTTON");

    // Die Reihenfolge hier ist zugleich die Tab-Reihenfolge.
    create(static_class, "", SS_NOPREFIX | SS_ENDELLIPSIS, 0, ID_COUNT);
    create(static_class, "Neue &Größe:", 0, 0, ID_SIZE_LABEL);
    let edit = create(
        w!("EDIT"),
        "",
        WS_TABSTOP | (ES_NUMBER | ES_AUTOHSCROLL) as u32,
        WS_EX_CLIENTEDGE,
        ID_EDIT,
    );
    let spin = create(
        UPDOWN_CLASSW,
        "",
        UDS_SETBUDDYINT | UDS_ALIGNRIGHT | UDS_ARROWKEYS | UDS_NOTHOUSANDS,
        0,
        ID_SPIN,
    );
    create(static_class, "%", 0, 0, ID_PERCENT_LABEL);
    for (index, percent) in PRESETS.iter().enumerate() {
        create(
            button_class,
            &format!("{percent} %"),
            WS_TABSTOP | BS_PUSHBUTTON as u32,
            0,
            ID_PRESET_BASE + index as i32,
        );
    }
    create(
        button_class,
        "Vorhandene Dateien in „resized“ ü&berschreiben",
        WS_TABSTOP | BS_AUTOCHECKBOX as u32,
        0,
        ID_OVERWRITE,
    );
    create(
        static_class,
        "Die Bilder werden im Unterordner „resized“ gespeichert.",
        SS_NOPREFIX,
        0,
        ID_HINT,
    );
    let progress = create(PROGRESS_CLASSW, "", 0, 0, ID_PROGRESS);
    ShowWindow(progress, SW_HIDE);
    create(
        button_class,
        "OK",
        WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        0,
        ID_OK,
    );
    create(
        button_class,
        "Abbrechen",
        WS_TABSTOP | BS_PUSHBUTTON as u32,
        0,
        ID_CANCEL,
    );

    // Zuletzt verwendete Werte vorbelegen.
    let (percent, overwrite) = load_settings();
    SendMessageW(edit, EM_LIMITTEXT, 4, 0);
    SendMessageW(
        spin,
        UDM_SETRANGE32,
        MIN_PERCENT as WPARAM,
        MAX_PERCENT as LPARAM,
    );
    set_text(edit, &percent.to_string());
    CheckDlgButton(
        hwnd,
        ID_OVERWRITE,
        if overwrite {
            BST_CHECKED
        } else {
            BST_UNCHECKED
        },
    );
}

/// Positioniert alle Controls für die angegebene DPI-Zahl und setzt die Schrift.
unsafe fn apply_layout(hwnd: HWND, dpi: u32) {
    let mut metrics: NONCLIENTMETRICSW = mem::zeroed();
    metrics.cbSize = mem::size_of::<NONCLIENTMETRICSW>() as u32;
    let font = if SystemParametersInfoForDpi(
        SPI_GETNONCLIENTMETRICS,
        metrics.cbSize,
        &mut metrics as *mut NONCLIENTMETRICSW as *mut c_void,
        0,
        dpi,
    ) != 0
    {
        CreateFontIndirectW(&metrics.lfMessageFont)
    } else {
        ptr::null_mut()
    };

    for &(id, x, y, width, height) in LAYOUT {
        let control = GetDlgItem(hwnd, id);
        if control.is_null() {
            continue;
        }
        MoveWindow(
            control,
            scale(x, dpi),
            scale(y, dpi),
            scale(width, dpi),
            scale(height, dpi),
            1,
        );
        if !font.is_null() {
            SendMessageW(control, WM_SETFONT, font as WPARAM, 1);
        }
    }
    // Die Pfeiltasten (neu) an das Eingabefeld andocken. Der eingetragene Wert
    // darf sich dadurch nicht ändern, deshalb vorher merken.
    let edit = GetDlgItem(hwnd, ID_EDIT);
    let before = get_text(edit);
    SendMessageW(GetDlgItem(hwnd, ID_SPIN), UDM_SETBUDDY, edit as WPARAM, 0);
    if get_text(edit) != before {
        set_text(edit, &before);
    }

    let old_font = with_state(|s| mem::replace(&mut s.font, font));
    if !old_font.is_null() {
        DeleteObject(old_font);
    }
}

// ---------------------------------------------------------------------------
// Hilfsfunktionen rund um die Controls
// ---------------------------------------------------------------------------

unsafe fn set_text(control: HWND, text: &str) {
    let text = wide(text);
    SetWindowTextW(control, text.as_ptr());
}

unsafe fn get_text(control: HWND) -> String {
    let mut buffer = [0u16; 32];
    let len = GetWindowTextW(control, buffer.as_mut_ptr(), buffer.len() as i32);
    String::from_utf16_lossy(&buffer[..(len.max(0) as usize).min(buffer.len())])
}

unsafe fn read_percent(hwnd: HWND) -> Option<u32> {
    get_text(GetDlgItem(hwnd, ID_EDIT))
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|p| (MIN_PERCENT..=MAX_PERCENT).contains(p))
}

unsafe fn update_count_label(hwnd: HWND) {
    let text = with_state(|s| match s.files.as_slice() {
        [single] => single
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "1 Bild ausgewählt".to_string()),
        files => format!("{} Bilder ausgewählt", files.len()),
    });
    set_text(GetDlgItem(hwnd, ID_COUNT), &text);
}

unsafe fn focus_edit(hwnd: HWND) {
    let edit = GetDlgItem(hwnd, ID_EDIT);
    SetFocus(edit);
    SendMessageW(edit, EM_SETSEL, 0, -1);
}

unsafe fn bring_to_front(hwnd: HWND) {
    if IsIconic(hwnd) != 0 {
        ShowWindow(hwnd, SW_RESTORE);
    }
    // Kurz „immer im Vordergrund“ setzen: holt das Fenster auch dann nach
    // oben, wenn Windows den Fokuswechsel nicht erlaubt.
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
    SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
    SetForegroundWindow(hwnd);
}

fn load_settings() -> (u32, bool) {
    let key = winreg::HKCU.open_subkey(SETTINGS_KEY).ok();
    let read = |name: &str| key.as_ref().and_then(|k| k.get_value::<u32, _>(name).ok());
    let percent = read("LastPercent")
        .filter(|p| (MIN_PERCENT..=MAX_PERCENT).contains(p))
        .unwrap_or(DEFAULT_PERCENT);
    let overwrite = read("Overwrite").unwrap_or(0) != 0;
    (percent, overwrite)
}

fn save_settings(percent: u32, overwrite: bool) {
    if let Ok((key, _)) = winreg::HKCU.create_subkey(SETTINGS_KEY) {
        let _ = key.set_value("LastPercent", &percent);
        let _ = key.set_value("Overwrite", &(overwrite as u32));
    }
}

// ---------------------------------------------------------------------------
// Verarbeitung
// ---------------------------------------------------------------------------

unsafe fn start_processing(hwnd: HWND) {
    if with_state(|s| s.processing) {
        return;
    }
    let Some(percent) = read_percent(hwnd) else {
        MessageBeep(MB_ICONWARNING);
        focus_edit(hwnd);
        return;
    };
    let overwrite = IsDlgButtonChecked(hwnd, ID_OVERWRITE) == BST_CHECKED;
    save_settings(percent, overwrite);

    let (files, cancel, errors) = with_state(|s| {
        s.processing = true;
        s.accepting = false;
        s.total = s.files.len();
        (mem::take(&mut s.files), s.cancel.clone(), s.errors.clone())
    });
    // Ab jetzt bekommt eine neue Auswahl im Explorer ihr eigenes Fenster.
    release_mutex();

    let total = files.len();
    for id in [ID_EDIT, ID_SPIN, ID_OVERWRITE, ID_OK]
        .into_iter()
        .chain((0..PRESETS.len() as i32).map(|i| ID_PRESET_BASE + i))
    {
        EnableWindow(GetDlgItem(hwnd, id), 0);
    }
    ShowWindow(GetDlgItem(hwnd, ID_HINT), SW_HIDE);
    let progress = GetDlgItem(hwnd, ID_PROGRESS);
    SendMessageW(progress, PBM_SETRANGE32, 0, total as LPARAM);
    SendMessageW(progress, PBM_SETPOS, 0, 0);
    ShowWindow(progress, SW_SHOW);
    set_text(GetDlgItem(hwnd, ID_COUNT), &progress_text(0, total));
    SetFocus(GetDlgItem(hwnd, ID_CANCEL));

    // HWND ist ein Zeiger und damit nicht `Send`; als Zahl weiterreichen.
    let target = hwnd as usize;
    thread::spawn(move || {
        let next = AtomicUsize::new(0);
        let done = AtomicUsize::new(0);
        let workers = thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .clamp(1, MAX_WORKERS)
            .min(files.len().max(1));
        thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(file) = files.get(index) else { break };
                    // Ein defektes Bild darf nicht das ganze Programm mitreißen.
                    let result =
                        std::panic::catch_unwind(|| resize::resize_file(file, percent, overwrite))
                            .unwrap_or_else(
                                |_| Err("Interner Fehler beim Verarbeiten".to_string()),
                            );
                    if let Err(message) = result {
                        errors
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .push((file.clone(), message));
                    }
                    let finished = done.fetch_add(1, Ordering::Relaxed) + 1;
                    unsafe { PostMessageW(target as HWND, WM_APP_PROGRESS, finished, 0) };
                });
            }
        });
        unsafe { PostMessageW(target as HWND, WM_APP_DONE, done.load(Ordering::Relaxed), 0) };
    });
}

fn progress_text(done: usize, total: usize) -> String {
    if total == 1 {
        "Bild wird verarbeitet …".to_string()
    } else {
        format!("Bild {done} von {total} verarbeitet …")
    }
}

unsafe fn finish_processing(hwnd: HWND, processed: usize) {
    let (errors, total, cancelled) = with_state(|s| {
        let errors = mem::take(&mut *s.errors.lock().unwrap_or_else(|p| p.into_inner()));
        (errors, s.total, s.cancel.load(Ordering::Relaxed))
    });
    if !errors.is_empty() {
        let succeeded = processed.saturating_sub(errors.len());
        let mut text = if cancelled {
            format!("Abgebrochen. {succeeded} von {total} Bildern wurden gespeichert.")
        } else {
            format!("{succeeded} von {total} Bildern wurden gespeichert.")
        };
        text.push_str("\n\nNicht verarbeitet:");
        const MAX_LISTED: usize = 10;
        for (file, message) in errors.iter().take(MAX_LISTED) {
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.display().to_string());
            text.push_str(&format!("\n• {name}: {message}"));
        }
        if errors.len() > MAX_LISTED {
            text.push_str(&format!("\n… und {} weitere", errors.len() - MAX_LISTED));
        }
        message_box(hwnd, &text, MB_OK | MB_ICONWARNING);
    }
    DestroyWindow(hwnd);
}

unsafe fn request_close(hwnd: HWND) {
    if with_state(|s| s.processing) {
        // Laufende Bilder noch fertig schreiben, dann beenden.
        with_state(|s| s.cancel.store(true, Ordering::Relaxed));
        EnableWindow(GetDlgItem(hwnd, ID_CANCEL), 0);
        set_text(GetDlgItem(hwnd, ID_COUNT), "Wird abgebrochen …");
    } else {
        DestroyWindow(hwnd);
    }
}

// ---------------------------------------------------------------------------
// Fensterprozedur
// ---------------------------------------------------------------------------

unsafe fn on_copydata(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    let data = lparam as *const COPYDATASTRUCT;
    if data.is_null() || (*data).dwData != COPYDATA_MAGIC || (*data).lpData.is_null() {
        return 0;
    }
    if !with_state(|s| s.accepting) {
        return 0;
    }
    let bytes = std::slice::from_raw_parts((*data).lpData as *const u8, (*data).cbData as usize);
    let path: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    if path.is_empty() {
        return 0;
    }
    add_files([PathBuf::from(OsString::from_wide(&path))]);
    update_count_label(hwnd);

    if with_state(|s| s.visible) {
        bring_to_front(hwnd);
    } else {
        // Wartezeit neu starten: es kommen offenbar noch Pfade.
        SetTimer(hwnd, TIMER_COLLECT, COLLECT_QUIET_MS, None);
    }
    COPYDATA_ACCEPTED
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            create_controls(hwnd);
            0
        }
        WM_TIMER if wparam == TIMER_COLLECT => {
            KillTimer(hwnd, TIMER_COLLECT);
            with_state(|s| s.visible = true);
            ShowWindow(hwnd, SW_SHOWNORMAL);
            bring_to_front(hwnd);
            focus_edit(hwnd);
            0
        }
        WM_COPYDATA => on_copydata(hwnd, lparam),
        // Sagt IsDialogMessage, welcher Button auf Enter reagiert.
        DM_GETDEFID => ((DC_HASDEFID as LRESULT) << 16) | ID_OK as LRESULT,
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as i32;
            let code = ((wparam >> 16) & 0xFFFF) as u32;
            match id {
                ID_OK => start_processing(hwnd),
                ID_CANCEL => request_close(hwnd),
                ID_EDIT if code == EN_CHANGE => {
                    if !with_state(|s| s.processing) {
                        let valid = read_percent(hwnd).is_some();
                        EnableWindow(GetDlgItem(hwnd, ID_OK), valid as i32);
                    }
                }
                _ if code == BN_CLICKED
                    && (ID_PRESET_BASE..ID_PRESET_BASE + PRESETS.len() as i32).contains(&id) =>
                {
                    let percent = PRESETS[(id - ID_PRESET_BASE) as usize];
                    set_text(GetDlgItem(hwnd, ID_EDIT), &percent.to_string());
                    focus_edit(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_APP_PROGRESS => {
            let total = with_state(|s| s.total);
            SendMessageW(GetDlgItem(hwnd, ID_PROGRESS), PBM_SETPOS, wparam, 0);
            if !with_state(|s| s.cancel.load(Ordering::Relaxed)) {
                set_text(GetDlgItem(hwnd, ID_COUNT), &progress_text(wparam, total));
            }
            0
        }
        WM_APP_DONE => {
            finish_processing(hwnd, wparam);
            0
        }
        WM_SETFOCUS => {
            // Ein normales Fenster merkt sich das fokussierte Control nicht
            // selbst – beim Aktivieren den Fokus wieder sinnvoll setzen.
            if with_state(|s| s.processing) {
                SetFocus(GetDlgItem(hwnd, ID_CANCEL));
            } else {
                focus_edit(hwnd);
            }
            0
        }
        WM_DPICHANGED => {
            let dpi = (wparam & 0xFFFF) as u32;
            apply_layout(hwnd, dpi.max(96));
            let suggested = lparam as *const RECT;
            if !suggested.is_null() {
                let rect = *suggested;
                SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            0
        }
        WM_CLOSE => {
            request_close(hwnd);
            0
        }
        WM_DESTROY => {
            let font = with_state(|s| mem::replace(&mut s.font, ptr::null_mut()));
            if !font.is_null() {
                DeleteObject(font);
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
