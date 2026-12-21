# Bildskalierer

*[English version](README.md)*

Kleines Windows-Tool für das Explorer-Kontextmenü: Rechtsklick auf ein oder
mehrere Bilder → **Bildgröße ändern …** → Prozentwert eingeben → die skalierten
Bilder landen im Unterordner `resized` neben den Originalen. Die Originale
bleiben unverändert.

## Installation

1. `bildskalierer.exe` doppelklicken und die Frage mit **Ja** bestätigen.
2. Fertig. Das Programm kopiert sich nach `%LOCALAPPDATA%\Bildskalierer` und
   trägt sich für den aktuellen Benutzer ins Kontextmenü ein
   (keine Administratorrechte nötig). Die heruntergeladene Datei kann danach weg.

Unter Windows 11 steht der Eintrag unter **Weitere Optionen anzeigen**
(oder direkt per Umschalt + Rechtsklick).

Deinstallieren: Windows-Einstellungen → Apps → Installierte Apps →
Bildskalierer, oder `bildskalierer.exe` erneut starten und **Nein** wählen.
Ohne Rückfragen geht es mit `bildskalierer.exe --install` bzw. `--uninstall`.

## Bedienung

- Prozentwert eintippen (1–1000) oder eine der Schnellwahl-Tasten anklicken,
  dann **Enter**. 50 = halbe Kantenlänge, 200 = doppelte. **Esc** bricht ab.
- Der zuletzt verwendete Wert wird gemerkt.
- Gibt es im Ordner `resized` schon eine Datei gleichen Namens, wird
  `name (2).jpg`, `name (3).jpg` … angelegt. Mit dem Häkchen
  „Vorhandene Dateien überschreiben“ wird stattdessen ersetzt.
- Bei einer Mehrfachauswahl erscheint ein einziges Fenster für alle Bilder.

## Formate und Qualität

Unterstützt: JPEG (`.jpg .jpeg .jpe .jfif`), PNG, BMP, TIFF, WebP.
Das Dateiformat bleibt jeweils erhalten.

- Resampling mit **Lanczos3** – scharf und arm an Artefakten, beim Verkleinern
  wie beim Vergrößern.
- PNG, BMP, TIFF und WebP werden **verlustfrei** gespeichert.
- JPEG wird mit Qualität 95 und ohne Farbunterabtastung (4:4:4) gespeichert.
  JPEG lässt sich prinzipiell nicht verlustfrei neu kodieren; der Wert steht
  als Konstante `JPEG_QUALITY` in `src/resize.rs`.
- Transparenz wird korrekt behandelt (vormultipliziertes Alpha, keine dunklen
  Säume), 16-Bit-Bilder bleiben 16 Bit, Graustufen bleiben Graustufen.
- ICC-Farbprofil und EXIF-Daten werden übernommen (JPEG, PNG, WebP). Bei TIFF
  wird eine EXIF-Drehung in die Pixel eingerechnet.
- 100 % kopiert die Datei unverändert.

## Selbst bauen

Unter Windows mit installiertem Rust:

```
cargo build --release
```

Die EXE liegt danach in `target\release\bildskalierer.exe`.
`cargo test` prüft den Skalier-Kern (läuft auch unter Linux/macOS).

## Aufbau

| Datei            | Inhalt                                                        |
|------------------|---------------------------------------------------------------|
| `src/resize.rs`  | Laden, Skalieren, Speichern – plattformunabhängig, mit Tests  |
| `src/gui.rs`     | Fenster (reines Win32) und Zusammenführen der Mehrfachauswahl |
| `src/install.rs` | Kontextmenü-Eintrag an- und abmelden (HKCU)                   |
| `src/win.rs`     | kleine Win32-Helfer, eingebettetes Icon                       |
| `build.rs`       | bettet das Windows-Manifest ein (Common Controls 6, High-DPI) |
