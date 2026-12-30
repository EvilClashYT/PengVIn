#[path = "../../crates/pengvin-gui/build/catalogs.rs"]
mod catalogs;

use std::path::Path;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    // The launcher's translations, which hold the installer's text too.
    catalogs::write(&root.join("crates/pengvin-gui/translations"), &out);
    slint_build::compile_with_config(
        "installer.slint",
        slint_build::CompilerConfiguration::new()
            .with_style("fluent-dark".into())
            .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles),
    )
    .expect("compile the installer");
}
