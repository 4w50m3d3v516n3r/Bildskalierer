//! Installation und Deinstallation des Explorer-Kontextmenü-Eintrags.
//!
//! Alles passiert im Benutzerprofil (HKEY_CURRENT_USER und %LOCALAPPDATA%),
//! Administratorrechte sind nicht nötig.

use std::env;
use std::fs;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;

use windows_sys::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDNO, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MB_YESNOCANCEL,
};
use winreg::HKCU;

use crate::resize::SUPPORTED_EXTENSIONS;
use crate::win::{message_box, APP_NAME, ICON_ICO, SETTINGS_KEY};

/// Name des Verbs unter `shell\`.
const VERB: &str = "Bildskalierer";
/// Text im Kontextmenü.
const MENU_TEXT: &str = "Bildgröße ändern …";
const EXE_NAME: &str = "bildskalierer.exe";
const ICON_NAME: &str = "bildskalierer.ico";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Bildskalierer";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn verb_parent(ext: &str) -> String {
    format!(r"Software\Classes\SystemFileAssociations\.{ext}\shell")
}

fn install_dir() -> io::Result<PathBuf> {
    env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join(APP_NAME))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "%LOCALAPPDATA% ist nicht gesetzt"))
}

fn is_installed() -> bool {
    SUPPORTED_EXTENSIONS.iter().any(|ext| {
        HKCU.open_subkey(format!(r"{}\{VERB}", verb_parent(ext)))
            .is_ok()
    })
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn notify_shell() {
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            ptr::null(),
            ptr::null(),
        )
    };
}

/// Start ohne Argumente (Doppelklick auf die EXE): nachfragen, was zu tun ist.
pub fn interactive() {
    if is_installed() {
        let answer = message_box(
            ptr::null_mut(),
            "Bildskalierer ist bereits im Explorer-Kontextmenü eingetragen.\n\n\
             Ja – neu installieren bzw. aktualisieren\n\
             Nein – deinstallieren\n\
             Abbrechen – nichts ändern",
            MB_YESNOCANCEL | MB_ICONQUESTION,
        );
        if answer == IDYES {
            run_install(false);
        } else if answer == IDNO {
            run_uninstall(false);
        }
    } else {
        let answer = message_box(
            ptr::null_mut(),
            "Bildskalierer in das Explorer-Kontextmenü eintragen?\n\n\
             Danach genügt ein Rechtsklick auf ein oder mehrere Bilder und \
             „Bildgröße ändern …“. Die skalierten Bilder landen im Unterordner \
             „resized“ neben den Originalen.\n\n\
             Es werden keine Administratorrechte benötigt.",
            MB_YESNO | MB_ICONQUESTION,
        );
        if answer == IDYES {
            run_install(false);
        }
    }
}

pub fn run_install(quiet: bool) {
    match install() {
        Ok(exe) => {
            if !quiet {
                message_box(
                    ptr::null_mut(),
                    &format!(
                        "Fertig – der Eintrag „{MENU_TEXT}“ steht jetzt im Kontextmenü von Bilddateien.\n\n\
                         Unter Windows 11 findest du ihn unter „Weitere Optionen anzeigen“ \
                         (oder direkt mit Umschalt + Rechtsklick).\n\n\
                         Installiert nach:\n{}\n\n\
                         Diese Datei hier wird nicht mehr gebraucht. Deinstallieren kannst du \
                         über „Installierte Apps“ in den Windows-Einstellungen.",
                        exe.display()
                    ),
                    MB_OK | MB_ICONINFORMATION,
                );
            }
        }
        Err(e) => {
            message_box(
                ptr::null_mut(),
                &format!("Die Installation ist fehlgeschlagen:\n\n{e}"),
                MB_OK | MB_ICONERROR,
            );
            std::process::exit(1);
        }
    }
}

pub fn run_uninstall(quiet: bool) {
    match uninstall() {
        Ok(()) => {
            if !quiet {
                message_box(
                    ptr::null_mut(),
                    "Bildskalierer wurde deinstalliert. Der Kontextmenü-Eintrag ist entfernt.",
                    MB_OK | MB_ICONINFORMATION,
                );
            }
        }
        Err(e) => {
            message_box(
                ptr::null_mut(),
                &format!("Die Deinstallation ist fehlgeschlagen:\n\n{e}"),
                MB_OK | MB_ICONERROR,
            );
            std::process::exit(1);
        }
    }
}

fn install() -> io::Result<PathBuf> {
    let dir = install_dir()?;
    fs::create_dir_all(&dir)?;

    // Programm ins Benutzerprofil kopieren, damit der Menüeintrag nicht bricht,
    // wenn die heruntergeladene Datei verschoben oder gelöscht wird.
    let exe = dir.join(EXE_NAME);
    let current = env::current_exe()?;
    if !same_file(&current, &exe) {
        fs::copy(&current, &exe).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!(
                    "{} konnte nicht geschrieben werden ({e}). Läuft Bildskalierer gerade noch?",
                    exe.display()
                ),
            )
        })?;
    }
    let icon = dir.join(ICON_NAME);
    fs::write(&icon, ICON_ICO)?;

    let command = format!("\"{}\" \"%1\"", exe.display());
    let icon_value = icon.display().to_string();

    for ext in SUPPORTED_EXTENSIONS {
        let (key, _) = HKCU.create_subkey(format!(r"{}\{VERB}", verb_parent(ext)))?;
        key.set_value("", &MENU_TEXT)?;
        key.set_value("Icon", &icon_value)?;
        // Ohne „Player“ bietet der Explorer den Eintrag nur für bis zu 15 Dateien an.
        key.set_value("MultiSelectModel", &"Player")?;
        let (cmd, _) = key.create_subkey("command")?;
        cmd.set_value("", &command)?;
    }

    // Eintrag unter „Installierte Apps“.
    let (un, _) = HKCU.create_subkey(UNINSTALL_KEY)?;
    un.set_value("DisplayName", &APP_NAME)?;
    un.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"))?;
    un.set_value("DisplayIcon", &icon_value)?;
    un.set_value("InstallLocation", &dir.display().to_string())?;
    un.set_value(
        "UninstallString",
        &format!("\"{}\" --uninstall", exe.display()),
    )?;
    un.set_value("NoModify", &1u32)?;
    un.set_value("NoRepair", &1u32)?;
    if let Ok(meta) = fs::metadata(&exe) {
        un.set_value("EstimatedSize", &((meta.len() / 1024) as u32))?;
    }

    notify_shell();
    Ok(exe)
}

fn uninstall() -> io::Result<()> {
    for ext in SUPPORTED_EXTENSIONS {
        let parent = verb_parent(ext);
        ignore_missing(HKCU.delete_subkey_all(format!(r"{parent}\{VERB}")))?;
        // Leer gewordene Elternschlüssel wieder aufräumen.
        remove_key_if_empty(&parent);
        remove_key_if_empty(&format!(r"Software\Classes\SystemFileAssociations\.{ext}"));
    }
    ignore_missing(HKCU.delete_subkey_all(UNINSTALL_KEY))?;
    ignore_missing(HKCU.delete_subkey_all(SETTINGS_KEY))?;
    notify_shell();

    let dir = install_dir()?;
    if dir.is_dir() {
        let running_from_install_dir = env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|p| same_file(p, &dir)))
            .unwrap_or(false);
        if running_from_install_dir {
            // Eine laufende EXE kann sich nicht selbst löschen: kurz warten
            // lassen und den Ordner dann von cmd.exe entfernen lassen.
            let _ = Command::new("cmd.exe")
                .raw_arg(format!(
                    "/C ping -n 3 127.0.0.1 >nul & rmdir /S /Q \"{}\"",
                    dir.display()
                ))
                .current_dir(env::temp_dir())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        } else {
            fs::remove_dir_all(&dir)?;
        }
    }
    Ok(())
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn remove_key_if_empty(path: &str) {
    let empty = HKCU
        .open_subkey(path)
        .and_then(|key| key.query_info())
        .map(|info| info.sub_keys == 0 && info.values == 0)
        .unwrap_or(false);
    if empty {
        let _ = HKCU.delete_subkey(path);
    }
}
