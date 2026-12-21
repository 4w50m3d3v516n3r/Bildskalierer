//! Bildskalierer – kleines Explorer-Kontextmenü-Tool für Windows.
//!
//! * Start ohne Argumente: Installation/Deinstallation des Kontextmenü-Eintrags.
//! * Start mit Bilddateien (so ruft der Explorer das Programm auf): kleines
//!   Fenster zur Eingabe der Größe in Prozent; die skalierten Bilder landen im
//!   Unterordner `resized` neben den Originalen.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod resize;

#[cfg(windows)]
mod gui;
#[cfg(windows)]
mod install;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    use std::ffi::OsString;
    use std::path::PathBuf;

    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let Some(first) = args.first() else {
        // Doppelklick auf die EXE: Kontextmenü-Eintrag einrichten oder entfernen.
        install::interactive();
        return;
    };
    match first.to_str() {
        Some("--install") => install::run_install(true),
        Some("--uninstall") => install::run_uninstall(true),
        _ => gui::run(args.into_iter().map(PathBuf::from).collect()),
    }
}

/// Auf anderen Systemen gibt es nur eine einfache Kommandozeile – praktisch,
/// um den Skalier-Kern zu testen: `bildskalierer <prozent> <datei>...`
#[cfg(not(windows))]
fn main() {
    let mut args = std::env::args_os().skip(1);
    let percent = args
        .next()
        .and_then(|a| a.to_str().and_then(|s| s.parse::<u32>().ok()));
    let Some(percent) = percent else {
        eprintln!("Aufruf: bildskalierer <prozent> <datei>...");
        std::process::exit(2);
    };
    let mut failed = false;
    for file in args {
        let path = std::path::PathBuf::from(file);
        match resize::resize_file(&path, percent, false) {
            Ok(out) => println!("{} -> {}", path.display(), out.display()),
            Err(e) => {
                failed = true;
                eprintln!("{}: {e}", path.display());
            }
        }
    }
    if failed {
        std::process::exit(1);
    }
}
