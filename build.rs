fn main() {
    // "fluent" style = the Windows 11 look (follows the system's light/dark theme).
    // Interface texts are written in English with `@tr`; the Portuguese translation lives in
    // ui/translations/pt/LC_MESSAGES/mic.po and is bundled into the executable. No default
    // context: each English text is translated the same way wherever it appears.
    println!("cargo:rerun-if-changed=ui/translations");
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_bundled_translations("ui/translations")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("could not compile ui/app.slint");

    // Icon and version info inside the .exe files (Explorer, Start menu, taskbar).
    // CARGO_CFG_TARGET_OS is the target system (build.rs runs on the build system).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/icon/mic.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon/mic.ico")
            .set("FileDescription", "mic - Phone microphone")
            .set("ProductName", "mic")
            .set("LegalCopyright", "Copyright (c) 2026 Thiago Neubern. MIT License.");
        res.compile().expect("could not embed the icon (Windows SDK rc.exe)");
    }
}
