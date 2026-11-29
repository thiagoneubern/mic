fn main() {
    // Estilo "fluent" = visual do Windows 11 (segue o tema claro/escuro do sistema).
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("falha ao compilar ui/app.slint");
}
