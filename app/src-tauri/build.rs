fn main() {
    for file in ["theme.css", "dom.js", "inter-latin.woff2", "inter-latin-ext.woff2"] {
        let source = format!("../../shared-ui/{file}");
        println!("cargo:rerun-if-changed={source}");
        std::fs::copy(&source, format!("../ui/{file}")).expect("copy the shared interface files");
    }
    tauri_build::build()
}
