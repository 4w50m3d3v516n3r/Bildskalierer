//! Plattformunabhängiger Kern: ein Bild laden, prozentual skalieren und im
//! Unterordner `resized` neben dem Original speichern.
//!
//! Qualitätsentscheidungen:
//! * Resampling mit Lanczos3 (scharf, wenig Aliasing – für Verkleinern und Vergrößern).
//! * Transparenz wird vor dem Skalieren vormultipliziert (keine dunklen Säume).
//! * 16-Bit-Bilder bleiben 16 Bit, Graustufen bleiben Graustufen.
//! * Das Dateiformat bleibt erhalten. PNG, BMP, TIFF und WebP werden verlustfrei
//!   geschrieben, JPEG mit Qualität 95 und ohne Farbunterabtastung (4:4:4).
//! * ICC-Farbprofil und EXIF-Daten werden übernommen, soweit das Format es zulässt.
//! * 100 % kopiert die Datei unverändert (kein erneutes Kodieren).

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fast_image_resize as fir;
use image::codecs::bmp::BmpEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::codecs::tiff::TiffEncoder;
use image::codecs::webp::WebPEncoder;
use image::metadata::Orientation;
use image::{ColorType, DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader};

/// Name des Ausgabeordners (wird neben dem Originalbild angelegt).
pub const OUTPUT_DIR: &str = "resized";
/// JPEG-Qualität beim Speichern (1–100). 95 ist visuell praktisch verlustfrei.
pub const JPEG_QUALITY: u8 = 95;
/// Erlaubter Bereich für die Prozentangabe.
pub const MIN_PERCENT: u32 = 1;
pub const MAX_PERCENT: u32 = 1000;
/// Dateiendungen, für die der Kontextmenü-Eintrag registriert wird.
#[cfg_attr(not(windows), allow(dead_code))]
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "bmp", "tif", "tiff", "webp",
];

/// Schutz vor versehentlich riesigen Zielbildern (Speicherbedarf).
const MAX_OUTPUT_PIXELS: u64 = 600_000_000;
/// Maximale Kantenlänge, die JPEG speichern kann.
const JPEG_MAX_SIDE: u32 = 65_535;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Berechnet die Zielgröße für eine Prozentangabe (mindestens 1 Pixel pro Kante).
pub fn scaled_dimensions(width: u32, height: u32, percent: u32) -> (u64, u64) {
    let scale = |v: u32| ((v as u64 * percent as u64 + 50) / 100).max(1);
    (scale(width), scale(height))
}

/// Skaliert `src` auf `percent` Prozent und speichert das Ergebnis im Ordner
/// `resized` neben dem Original. Gibt den Pfad der neuen Datei zurück.
pub fn resize_file(src: &Path, percent: u32, overwrite: bool) -> Result<PathBuf, String> {
    if !(MIN_PERCENT..=MAX_PERCENT).contains(&percent) {
        return Err(format!(
            "Prozentwert {percent} liegt außerhalb von {MIN_PERCENT}–{MAX_PERCENT}"
        ));
    }
    let file_name = src
        .file_name()
        .ok_or_else(|| "Ungültiger Dateipfad".to_string())?;
    if !src.is_file() {
        return Err("Datei nicht gefunden".to_string());
    }
    let parent = match src.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let out_dir = parent.join(OUTPUT_DIR);
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("Ordner „{OUTPUT_DIR}“ konnte nicht angelegt werden: {e}"))?;

    // Erst in eine temporäre Datei schreiben und am Ende umbenennen, damit bei
    // Abbruch oder Fehler keine halbfertigen Bilder im Zielordner liegen.
    let temp = out_dir.join(format!(
        ".~{}-{}.tmp",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = write_resized(src, percent, &temp).and_then(|()| {
        let target = target_path(&out_dir, Path::new(file_name), overwrite);
        fs::rename(&temp, &target)
            .map(|()| target)
            .map_err(|e| format!("Zieldatei konnte nicht geschrieben werden: {e}"))
    });
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Bestimmt den Zielpfad. Ohne `overwrite` wird bei vorhandener Datei
/// „name (2).ext“, „name (3).ext“ … verwendet.
fn target_path(out_dir: &Path, file_name: &Path, overwrite: bool) -> PathBuf {
    let first = out_dir.join(file_name);
    if overwrite || !first.exists() {
        return first;
    }
    let stem = file_name
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = file_name
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2u32..)
        .map(|n| out_dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("freier Dateiname")
}

fn write_resized(src: &Path, percent: u32, out: &Path) -> Result<(), String> {
    if percent == 100 {
        // Originalgröße: verlustfreie 1:1-Kopie statt erneutem Kodieren.
        return fs::copy(src, out)
            .map(|_| ())
            .map_err(|e| format!("Kopieren fehlgeschlagen: {e}"));
    }

    let read_err = |e: &dyn std::fmt::Display| format!("Bild konnte nicht gelesen werden: {e}");

    let mut reader = ImageReader::open(src)
        .map_err(|e| read_err(&e))?
        .with_guessed_format()
        .map_err(|e| read_err(&e))?;
    reader.no_limits();
    let format = reader
        .format()
        .ok_or_else(|| "Unbekanntes oder nicht unterstütztes Bildformat".to_string())?;
    if !matches!(
        format,
        ImageFormat::Jpeg
            | ImageFormat::Png
            | ImageFormat::Bmp
            | ImageFormat::Tiff
            | ImageFormat::WebP
    ) {
        return Err(format!("Bildformat {format:?} wird nicht unterstützt"));
    }

    let mut decoder = reader.into_decoder().map_err(|e| read_err(&e))?;
    let (width, height) = decoder.dimensions();
    let (new_w, new_h) = scaled_dimensions(width, height, percent);
    if new_w.saturating_mul(new_h) > MAX_OUTPUT_PIXELS {
        return Err(format!("Zielbild wäre zu groß ({new_w} × {new_h} Pixel)"));
    }
    if format == ImageFormat::Jpeg && (new_w > JPEG_MAX_SIDE as u64 || new_h > JPEG_MAX_SIDE as u64)
    {
        return Err(format!(
            "Zielbild wäre für JPEG zu groß ({new_w} × {new_h} Pixel, maximal {JPEG_MAX_SIDE} pro Kante)"
        ));
    }
    let (new_w, new_h) = (new_w as u32, new_h as u32);

    let icc = decoder.icc_profile().ok().flatten();
    let exif = decoder.exif_metadata().ok().flatten();
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let img = DynamicImage::from_decoder(decoder).map_err(|e| read_err(&e))?;

    let resized = resample(&img, new_w, new_h);
    drop(img);

    encode(resized, format, icc, exif, orientation, out)
}

/// Hochwertiges Resampling mit Lanczos3. Alphakanäle werden von
/// `fast_image_resize` automatisch vormultipliziert.
fn resample(img: &DynamicImage, width: u32, height: u32) -> DynamicImage {
    let mut dst = DynamicImage::new(width, height, img.color());
    let options = fir::ResizeOptions::new()
        .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::Lanczos3));
    let mut resizer = fir::Resizer::new();
    match resizer.resize(img, &mut dst, &options) {
        Ok(()) => dst,
        // Sollte ein Pixelformat nicht unterstützt sein: Fallback auf die
        // (langsamere) Lanczos3-Implementierung der image-Crate.
        Err(_) => img.resize_exact(width, height, image::imageops::FilterType::Lanczos3),
    }
}

/// Übergibt ICC-Profil und EXIF an den Encoder. Kann das Zielformat kein EXIF
/// speichern, wird die EXIF-Drehung stattdessen in die Pixel eingerechnet,
/// damit das Bild nicht plötzlich auf der Seite liegt.
fn attach_metadata<E: ImageEncoder>(
    encoder: &mut E,
    mut img: DynamicImage,
    icc: Option<Vec<u8>>,
    exif: Option<Vec<u8>>,
    orientation: Orientation,
) -> DynamicImage {
    if let Some(icc) = icc {
        let _ = encoder.set_icc_profile(icc);
    }
    let exif_kept = match exif {
        Some(exif) => encoder.set_exif_metadata(exif).is_ok(),
        None => false,
    };
    if !exif_kept && orientation != Orientation::NoTransforms {
        img.apply_orientation(orientation);
    }
    img
}

/// Bringt das Bild in einen Pixeltyp, den der jeweilige Encoder schreiben kann,
/// ohne unnötig Information zu verwerfen.
fn normalize_for(format: ImageFormat, img: DynamicImage) -> DynamicImage {
    use ColorType::*;
    let color = img.color();
    match format {
        ImageFormat::Jpeg => match color {
            L8 | Rgb8 => img,
            L16 | La8 | La16 => DynamicImage::ImageLuma8(img.to_luma8()),
            _ => DynamicImage::ImageRgb8(img.to_rgb8()),
        },
        ImageFormat::Bmp | ImageFormat::WebP => match color {
            L8 | La8 | Rgb8 | Rgba8 => img,
            c if c.has_alpha() => DynamicImage::ImageRgba8(img.to_rgba8()),
            L16 => DynamicImage::ImageLuma8(img.to_luma8()),
            _ => DynamicImage::ImageRgb8(img.to_rgb8()),
        },
        ImageFormat::Tiff => match color {
            La8 => DynamicImage::ImageRgba8(img.to_rgba8()),
            La16 => DynamicImage::ImageRgba16(img.to_rgba16()),
            _ => img,
        },
        // PNG
        _ => match color {
            Rgb32F => DynamicImage::ImageRgb16(img.to_rgb16()),
            Rgba32F => DynamicImage::ImageRgba16(img.to_rgba16()),
            _ => img,
        },
    }
}

fn encode(
    img: DynamicImage,
    format: ImageFormat,
    icc: Option<Vec<u8>>,
    exif: Option<Vec<u8>>,
    orientation: Orientation,
    out: &Path,
) -> Result<(), String> {
    let write_err =
        |e: &dyn std::fmt::Display| format!("Bild konnte nicht gespeichert werden: {e}");

    let img = normalize_for(format, img);
    let file = File::create(out).map_err(|e| write_err(&e))?;
    let mut writer = BufWriter::new(file);

    let result = match format {
        ImageFormat::Jpeg => {
            let mut enc = JpegEncoder::new_with_quality(&mut writer, JPEG_QUALITY);
            let img = attach_metadata(&mut enc, img, icc, exif, orientation);
            img.write_with_encoder(enc)
        }
        ImageFormat::Bmp => {
            let mut enc = BmpEncoder::new(&mut writer);
            let img = attach_metadata(&mut enc, img, icc, exif, orientation);
            img.write_with_encoder(enc)
        }
        ImageFormat::Tiff => {
            let mut enc = TiffEncoder::new(&mut writer);
            let img = attach_metadata(&mut enc, img, icc, exif, orientation);
            img.write_with_encoder(enc)
        }
        ImageFormat::WebP => {
            let mut enc = WebPEncoder::new_lossless(&mut writer);
            let img = attach_metadata(&mut enc, img, icc, exif, orientation);
            img.write_with_encoder(enc)
        }
        _ => {
            let mut enc = PngEncoder::new_with_quality(
                &mut writer,
                CompressionType::Default,
                PngFilter::Adaptive,
            );
            let img = attach_metadata(&mut enc, img, icc, exif, orientation);
            img.write_with_encoder(enc)
        }
    };
    result.map_err(|e| write_err(&e))?;
    writer.flush().map_err(|e| write_err(&e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GenericImageView, Rgb, RgbImage, Rgba, RgbaImage};

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("bildskalierer-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn gradient(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| {
            Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 128])
        })
    }

    #[test]
    fn rounds_dimensions() {
        assert_eq!(scaled_dimensions(400, 300, 50), (200, 150));
        assert_eq!(scaled_dimensions(3, 3, 50), (2, 2));
        assert_eq!(scaled_dimensions(1, 1, 1), (1, 1));
        assert_eq!(scaled_dimensions(100, 50, 250), (250, 125));
    }

    #[test]
    fn resizes_all_formats_into_resized_folder() {
        let dir = temp_dir("formats");
        for ext in ["jpg", "png", "bmp", "tif", "webp"] {
            let src = dir.join(format!("bild.{ext}"));
            gradient(400, 300).save(&src).unwrap();
            let down = resize_file(&src, 50, true).unwrap();
            assert_eq!(down, dir.join("resized").join(format!("bild.{ext}")));
            assert_eq!(image::open(&down).unwrap().dimensions(), (200, 150));
            let up = resize_file(&src, 200, true).unwrap();
            assert_eq!(image::open(&up).unwrap().dimensions(), (800, 600));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_existing_files_unless_overwrite() {
        let dir = temp_dir("collide");
        let src = dir.join("foto.png");
        gradient(100, 100).save(&src).unwrap();
        let a = resize_file(&src, 50, false).unwrap();
        let b = resize_file(&src, 25, false).unwrap();
        let c = resize_file(&src, 10, true).unwrap();
        assert_eq!(a.file_name().unwrap(), "foto.png");
        assert_eq!(b.file_name().unwrap(), "foto (2).png");
        assert_eq!(c, a);
        assert_eq!(image::open(&a).unwrap().dimensions(), (10, 10));
        assert_eq!(image::open(&b).unwrap().dimensions(), (25, 25));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hundred_percent_is_exact_copy() {
        let dir = temp_dir("copy");
        let src = dir.join("a.jpg");
        gradient(64, 64).save(&src).unwrap();
        let out = resize_file(&src, 100, false).unwrap();
        assert_eq!(fs::read(&src).unwrap(), fs::read(&out).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_alpha_and_bit_depth() {
        let dir = temp_dir("alpha");
        let src = dir.join("alpha.png");
        RgbaImage::from_fn(64, 64, |x, _| {
            Rgba([255, 0, 0, if x < 32 { 0 } else { 255 }])
        })
        .save(&src)
        .unwrap();
        let out = resize_file(&src, 50, false).unwrap();
        let img = image::open(&out).unwrap();
        assert_eq!(img.color(), ColorType::Rgba8);
        // Vollständig transparente Pixel dürfen die Farbe nicht abdunkeln.
        let edge = img.to_rgba8().get_pixel(16, 16).0;
        assert!(
            edge[0] >= 250 && edge[1] <= 5 && edge[2] <= 5,
            "Randpixel verfärbt: {edge:?}"
        );

        let src16 = dir.join("tief.png");
        DynamicImage::new(40, 40, ColorType::Rgb16)
            .save(&src16)
            .unwrap();
        let out16 = resize_file(&src16, 150, false).unwrap();
        assert_eq!(image::open(&out16).unwrap().color(), ColorType::Rgb16);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_broken_files() {
        let dir = temp_dir("broken");
        let src = dir.join("kaputt.jpg");
        fs::write(&src, b"das ist kein bild").unwrap();
        assert!(resize_file(&src, 50, false).is_err());
        assert!(fs::read_dir(dir.join("resized")).unwrap().next().is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
