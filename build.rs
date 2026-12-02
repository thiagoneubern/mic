fn main() {
    // Estilo "fluent" = visual do Windows 11 (segue o tema claro/escuro do sistema).
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("falha ao compilar ui/app.slint");

    // Icone e informacoes de versao dentro dos .exe (Explorer, menu Iniciar, barra de tarefas).
    // CARGO_CFG_TARGET_OS e o sistema de destino (o build.rs roda no sistema de compilacao).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/icon/mic.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon/mic.ico")
            .set("FileDescription", "mic - Microfone do celular")
            .set("ProductName", "mic")
            .set("LegalCopyright", "Copyright (c) 2026 Thiago Neubern. Licença MIT.");
        res.compile().expect("falha ao embutir o icone (rc.exe do Windows SDK)");
    }
}
