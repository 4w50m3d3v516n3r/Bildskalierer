fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        // Manifest: moderne Steuerelemente (Common Controls 6), scharfe
        // Darstellung auf High-DPI-Monitoren, lange Pfade.
        embed_manifest::embed_manifest(embed_manifest::new_manifest("Bildskalierer"))
            .expect("Windows-Manifest konnte nicht eingebettet werden");
    }
}
