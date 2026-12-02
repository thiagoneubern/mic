//! `micapp`: interface grafica do cliente WO Mic.
//! A janela roda na thread principal; a rede e o audio rodam numa thread de trabalho.

#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::Result;
use slint::{ComponentHandle, Model, Timer, TimerMode, Weak};

use mic::config::Config;
use mic::{audio, autostart, discover, net, update};

slint::include_modules!();

/// Conexao em andamento: sinal de parada e a thread que a executa.
struct Session {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

struct App {
    config_path: PathBuf,
    config: Config,
    controls: Arc<net::Controls>,
    session: Option<Session>,
}

impl App {
    fn save(&self) {
        // Falha ao salvar nao deve derrubar a interface.
        let _ = self.config.save(&self.config_path);
    }

    /// Pede para a sessao atual parar. Nao espera: quem conectar de novo (ou sair) espera.
    fn request_stop(&mut self) -> Option<JoinHandle<()>> {
        self.session.take().map(|s| {
            s.stop.store(true, Ordering::Relaxed);
            s.thread
        })
    }
}

fn main() -> Result<()> {
    // Uma copia so: se ja houver uma rodando, ela mostra a janela e esta termina.
    let instance = match claim_instance() {
        Instance::AlreadyRunning => return Ok(()),
        Instance::First(listener) => listener,
    };

    let ui = AppWindow::new()?;
    if let Some(listener) = instance {
        serve_show_requests(listener, ui.as_weak());
    }

    let config_path = Config::default_path()?;
    let (config, config_warning) = Config::load_or_recover(&config_path);
    if let Some(warning) = config_warning {
        ui.set_detail(warning.into());
    }
    ui.set_phone_ip(config.phone_ip.as_str().into());
    ui.set_gain_db(config.gain_db.clamp(-12.0, 12.0));
    ui.set_monitor(config.monitor);
    ui.set_enhance(config.enhance_voice);
    ui.set_noise_index(config.noise_reduction.index() as i32);
    let controls = net::Controls::new(config.gain_db, config.monitor);
    controls.set_enhance(config.enhance_voice);
    controls.set_noise_reduction(config.noise_reduction);

    let app = Rc::new(RefCell::new(App {
        controls: Arc::new(controls),
        config_path,
        config,
        session: None,
    }));

    // Atualizacao: a Release encontrada fica aqui ate o usuario clicar em "Atualizar agora".
    ui.set_app_version(update::CURRENT.into());
    let pending_update: Arc<Mutex<Option<update::Release>>> = Arc::default();
    {
        let app = app.clone();
        let pending = pending_update.clone();
        let weak = ui.as_weak();
        ui.on_check_updates_clicked(move || {
            if let Some(ui) = weak.upgrade() {
                start_update_check(&mut app.borrow_mut(), &ui, &pending, true);
            }
        });
    }
    {
        let pending = pending_update.clone();
        let weak = ui.as_weak();
        ui.on_update_now_clicked(move || {
            if let Some(ui) = weak.upgrade() {
                start_update_install(&ui, &pending);
            }
        });
    }
    {
        let pending = pending_update.clone();
        let weak = ui.as_weak();
        ui.on_update_notes_clicked(move || {
            let release = pending.lock().ok().and_then(|p| p.clone());
            if let (Some(release), Some(ui)) = (release, weak.upgrade())
                && let Err(e) = update::open_page(&release)
            {
                ui.set_update_progress(format!("{e:#}").into());
            }
        });
    }

    ui.on_sanitize_ip(|typed| sanitize_ip(&typed).into());
    ui.on_is_valid_ip(|ip| is_valid_ip(&ip));

    {
        let app = app.clone();
        let weak = ui.as_weak();
        ui.on_connect_clicked(move || {
            let Some(ui) = weak.upgrade() else { return };
            connect(&mut app.borrow_mut(), &ui);
        });
    }
    {
        let app = app.clone();
        let weak = ui.as_weak();
        ui.on_disconnect_clicked(move || {
            // A thread termina sozinha em instantes; sera aguardada na proxima conexao ou ao sair.
            let _ = app.borrow_mut().request_stop();
            if let Some(ui) = weak.upgrade() {
                ui.set_running(false);
                ui.set_state(ConnState::Disconnected);
                ui.set_detail("".into());
                ui.set_level(0.0);
            }
        });
    }
    {
        let app = app.clone();
        ui.on_gain_changed(move |db| app.borrow().controls.set_gain_db(db));
    }
    {
        let app = app.clone();
        ui.on_gain_released(move |db| {
            let mut app = app.borrow_mut();
            app.controls.set_gain_db(db);
            app.config.gain_db = db.round();
            app.save();
        });
    }
    {
        let app = app.clone();
        ui.on_monitor_toggled(move |on| {
            let mut app = app.borrow_mut();
            app.controls.set_monitor(on);
            app.config.monitor = on;
            app.save();
        });
    }
    {
        let app = app.clone();
        ui.on_enhance_toggled(move |on| {
            let mut app = app.borrow_mut();
            app.controls.set_enhance(on);
            app.config.enhance_voice = on;
            app.save();
        });
    }
    {
        let app = app.clone();
        ui.on_noise_changed(move |index| {
            let level = mic::dsp::NoiseReduction::from_index(usize::try_from(index).unwrap_or(2));
            let mut app = app.borrow_mut();
            app.controls.set_noise_reduction(level);
            app.config.noise_reduction = level;
            app.save();
        });
    }
    {
        let app = app.clone();
        ui.on_control_port_found(move |port| {
            let mut app = app.borrow_mut();
            app.config.control_port = port.clamp(1, 65535) as u16;
            app.save();
        });
    }
    {
        let app = app.clone();
        let weak = ui.as_weak();
        ui.on_search_clicked(move || {
            let Some(ui) = weak.upgrade() else { return };
            let port = app.borrow().config.control_port;
            let preferred = ui.get_phone_ip().parse().ok();
            ui.set_searching(true);
            ui.set_state(ConnState::Disconnected);
            ui.set_detail("Procurando o celular na rede...".into());

            let weak = ui.as_weak();
            thread::spawn(move || {
                let default_port = Config::default().control_port;
                let mut found = discover::find_phones(port, preferred);
                // Nada na porta configurada: tenta a padrao do app (8125).
                let mut port_fixed = None;
                if found.is_empty() && port != default_port {
                    found = discover::find_phones(default_port, preferred);
                    if !found.is_empty() {
                        port_fixed = Some(default_port);
                    }
                }
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_searching(false);
                    let mut detail = match found.as_slice() {
                        [] => format!(
                            "Nenhum celular encontrado. O WO Mic está em Start, no mesmo Wi-Fi? \
                             Confira também se a porta de controle em Avançado ({port}) é a mesma do app."
                        ),
                        [ip] => format!("Celular encontrado: {ip}"),
                        [first, ..] => format!(
                            "Encontrados: {}. Usando {first}.",
                            found.iter().map(|ip| ip.to_string()).collect::<Vec<_>>().join(", ")
                        ),
                    };
                    if let Some(ip) = found.first() {
                        ui.set_phone_ip(ip.to_string().into());
                    }
                    if let Some(new_port) = port_fixed {
                        // Salva na thread da janela, onde fica a configuracao.
                        ui.invoke_control_port_found(new_port.into());
                        detail.push_str(&format!(" Porta de controle ajustada para {new_port}."));
                    }
                    ui.set_detail(detail.into());
                });
            });
        });
    }
    {
        let app = app.clone();
        let weak = ui.as_weak();
        ui.on_advanced_clicked(move || {
            let Some(ui) = weak.upgrade() else { return };
            let app = app.borrow();
            let c = &app.config;
            ui.set_adv_control_port(c.control_port.into());
            ui.set_adv_udp_port(c.udp_port.into());
            ui.set_adv_max_buffer(c.max_buffer_ms as i32);
            ui.set_adv_autostart(autostart::is_enabled());
            ui.set_adv_check_updates(c.check_updates);
            let names = audio::output_device_names();
            ui.set_adv_output_index(index_of_output(&names, &c.output));
            ui.set_outputs(model(names));
            ui.set_page(1);
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_advanced_defaults(move || {
            let Some(ui) = weak.upgrade() else { return };
            let d = Config::default();
            ui.set_adv_control_port(d.control_port.into());
            ui.set_adv_udp_port(d.udp_port.into());
            ui.set_adv_max_buffer(d.max_buffer_ms as i32);
            ui.set_adv_autostart(false);
            ui.set_adv_check_updates(d.check_updates);
            let names: Vec<String> = ui.get_outputs().iter().map(|s| s.to_string()).collect();
            ui.set_adv_output_index(index_of_output(&names, &d.output));
        });
    }
    {
        let app = app.clone();
        let weak = ui.as_weak();
        ui.on_advanced_save(move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut app = app.borrow_mut();
            // Os SpinBox ja limitam os valores; o clamp so protege contra surpresas.
            app.config.control_port = ui.get_adv_control_port().clamp(1, 65535) as u16;
            app.config.udp_port = ui.get_adv_udp_port().clamp(1, 65535) as u16;
            app.config.max_buffer_ms = ui.get_adv_max_buffer().clamp(100, 1000) as u32;
            app.config.check_updates = ui.get_adv_check_updates();
            if let Some(name) = usize::try_from(ui.get_adv_output_index())
                .ok()
                .and_then(|i| ui.get_outputs().row_data(i))
            {
                app.config.output = name.to_string();
            }
            app.save();
            // Mantem a tela aberta se o registro recusar, mostrando o motivo.
            if let Err(e) = autostart::set_enabled(ui.get_adv_autostart()) {
                ui.set_detail(format!("{e:#}").into());
            }
            ui.set_page(0);
        });
    }

    // Bandeja: fechar a janela no X so a esconde; o microfone continua funcionando.
    let tray = AppTray::new()?;
    tray.set_status_icon(status_icon(ConnState::Disconnected));
    tray.set_status_text(state_text(ConnState::Disconnected).into());
    {
        let weak = ui.as_weak();
        tray.on_open(move || {
            if let Some(ui) = weak.upgrade() {
                let _ = ui.show();
            }
        });
    }
    tray.on_quit(|| {
        let _ = slint::quit_event_loop();
    });

    // Medidor e icone da bandeja: leem o estado publicado pela thread de rede.
    let meter = Timer::default();
    {
        let app = app.clone();
        let weak = ui.as_weak();
        let tray_weak = tray.as_weak();
        let mut shown_state = ConnState::Disconnected;
        meter.start(TimerMode::Repeated, Duration::from_millis(50), move || {
            let Some(ui) = weak.upgrade() else { return };
            let state = ui.get_state();
            let level = if state == ConnState::Connected {
                meter_level(app.borrow().controls.level_rms())
            } else {
                0.0
            };
            ui.set_level(level);

            if state != shown_state
                && let Some(tray) = tray_weak.upgrade()
            {
                tray.set_status_icon(status_icon(state));
                tray.set_status_text(state_text(state).into());
                shown_state = state;
            }
        });
    }

    // Aberto pelo Windows ao entrar (--tray): fica so na bandeja e conecta ao ultimo celular.
    let started_by_windows = std::env::args().any(|a| a == autostart::TRAY_ARG);
    if started_by_windows {
        if is_valid_ip(&ui.get_phone_ip()) {
            connect(&mut app.borrow_mut(), &ui);
        }
    } else {
        ui.show()?;
    }
    tray.show()?;

    // Verificacao automatica de atualizacao: no maximo uma vez por dia.
    {
        let mut app = app.borrow_mut();
        let due = now_secs().saturating_sub(app.config.last_update_check) >= UPDATE_INTERVAL_SECS;
        if app.config.check_updates && due {
            start_update_check(&mut app, &ui, &pending_update, false);
        }
    }
    // Continua rodando com a janela escondida enquanto o icone estiver na bandeja; "Sair" encerra.
    slint::run_event_loop()?;
    drop(tray);

    // Saindo: encerra a conexao com o celular e salva as preferencias.
    let mut app = app.borrow_mut();
    if let Some(thread) = app.request_stop() {
        let _ = thread.join();
    }
    app.save();
    Ok(())
}

fn connect(app: &mut App, ui: &AppWindow) {
    let ip = ui.get_phone_ip().to_string();
    let Ok(phone) = ip.parse() else { return };
    app.config.phone_ip = ip.clone();
    app.save();

    let previous = app.request_stop();
    let stop = Arc::new(AtomicBool::new(false));
    let settings = net::Settings {
        phone,
        control_port: app.config.control_port,
        udp_port: app.config.udp_port,
        max_buffer_ms: app.config.max_buffer_ms,
        controls: app.controls.clone(),
    };
    let output = app.config.output.clone();
    let weak = ui.as_weak();
    let thread_stop = stop.clone();

    let thread = thread::spawn(move || {
        // A sessao anterior precisa liberar a porta UDP antes de abrirmos outra.
        if let Some(prev) = previous {
            let _ = prev.join();
        }
        if let Err(e) = worker(&settings, &output, &thread_stop, &weak, &ip) {
            let msg = format!("{e}");
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_running(false);
                ui.set_state(ConnState::Error);
                ui.set_detail(msg.into());
                ui.set_level(0.0);
            });
        }
    });
    app.session = Some(Session { stop, thread });

    ui.set_running(true);
    ui.set_state(ConnState::Connecting);
    ui.set_detail(format!("Celular {}", ui.get_phone_ip()).into());
}

/// Tempo entre tentativas de reabrir a saida de audio.
const OUTPUT_RETRY: Duration = Duration::from_secs(3);

/// Roda na thread de trabalho: abre o audio e mantem a conexao ate `stop`. Se a saida de audio
/// falhar ou sumir (VB-CABLE desativado ou removido), avisa na janela e tenta reabri-la.
fn worker(s: &net::Settings, output: &str, stop: &AtomicBool, weak: &Weak<AppWindow>, ip: &str) -> Result<()> {
    let emit = event_handler(stop, weak, ip);
    // As saidas de audio so ficam abertas durante a conexao (deixa o PC suspender).
    let mut opener = net::DeviceOpener::new(output);
    loop {
        match net::run(s, &mut opener, stop, &emit) {
            Err(e) if e.is::<net::OutputFailed>() => {
                emit(net::Event::Disconnected(format!("{e}")));
                net::sleep_unless_stopped(OUTPUT_RETRY, stop);
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
            }
            other => return other,
        }
    }
}

/// Leva os eventos do cliente de rede para a janela.
fn event_handler<'a>(stop: &'a AtomicBool, weak: &Weak<AppWindow>, ip: &str) -> impl Fn(net::Event) + 'a {
    let ip = ip.to_string();
    let weak = weak.clone();
    move |event| {
        if stop.load(Ordering::Relaxed) {
            return; // usuario ja desconectou: nao sobrescrever o estado da janela
        }
        let ip = ip.clone();
        let _ = weak.upgrade_in_event_loop(move |ui| match event {
            net::Event::Log(_) => {}
            net::Event::Connecting => {
                ui.set_state(ConnState::Connecting);
                // Depois de um erro, mantem o motivo visivel enquanto tenta de novo.
                if ui.get_detail().is_empty() {
                    ui.set_detail(format!("Celular {ip}").into());
                }
            }
            net::Event::Connected => {
                ui.set_state(ConnState::Connected);
                ui.set_detail(format!("Celular {ip}").into());
            }
            net::Event::Disconnected(why) => {
                ui.set_state(ConnState::Error);
                ui.set_detail(format!("{}. Tentando de novo...", capitalize(&why)).into());
            }
        });
    }
}

const UPDATE_INTERVAL_SECS: u64 = 24 * 60 * 60;

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Consulta o GitHub numa thread. `manual` = clique em "Verificar atualizacoes" (mostra o
/// resultado na tela Sobre mesmo quando nao ha nada novo ou da erro).
fn start_update_check(app: &mut App, ui: &AppWindow, pending: &Arc<Mutex<Option<update::Release>>>, manual: bool) {
    app.config.last_update_check = now_secs();
    app.save();
    ui.set_update_busy(true);
    if manual {
        ui.set_update_message("Verificando...".into());
    }
    let weak = ui.as_weak();
    let pending = pending.clone();
    thread::spawn(move || {
        let result = update::check();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_update_busy(false);
            match result {
                Ok(Some(release)) => {
                    let version = release.version.to_string();
                    ui.set_update_message(format!("Nova versão {version} disponível. Veja o aviso na tela principal.").into());
                    ui.set_update_version(version.into());
                    ui.set_update_progress("".into());
                    if let Ok(mut p) = pending.lock() {
                        *p = Some(release);
                    }
                }
                Ok(None) if manual => ui.set_update_message(
                    format!("Você já tem a versão mais recente ({}).", update::CURRENT).into(),
                ),
                Err(e) if manual => ui.set_update_message(format!("Não foi possível verificar: {e:#}").into()),
                // Verificacao automatica: falhas e "nada novo" nao incomodam o usuario.
                _ => {}
            }
        });
    });
}

/// Baixa, confere e abre o instalador; se tudo der certo, fecha o app para ele atualizar.
fn start_update_install(ui: &AppWindow, pending: &Arc<Mutex<Option<update::Release>>>) {
    let Some(release) = pending.lock().ok().and_then(|p| p.clone()) else { return };
    ui.set_update_busy(true);
    ui.set_update_progress("Baixando...".into());
    let weak = ui.as_weak();
    thread::spawn(move || {
        let mut shown = u64::MAX;
        let downloaded = update::download(&release, |done, total| {
            let percent = (done * 100).checked_div(total);
            if percent.unwrap_or(0) != shown {
                shown = percent.unwrap_or(0);
                let text = percent.map_or_else(|| "Baixando...".to_string(), |p| format!("Baixando... {p}%"));
                let _ = weak.upgrade_in_event_loop(move |ui| ui.set_update_progress(text.into()));
            }
        });
        let outcome = downloaded.and_then(|path| {
            let _ = weak.upgrade_in_event_loop(|ui| {
                ui.set_update_progress("Abrindo o instalador (o Windows vai pedir permissão)...".into())
            });
            update::launch_installer(&path)
        });
        let _ = weak.upgrade_in_event_loop(move |ui| match outcome {
            // O instalador fecha o app de qualquer jeito; saindo antes, a conexao com o celular
            // e encerrada direito e as preferencias ficam salvas.
            Ok(()) => {
                let _ = slint::quit_event_loop();
            }
            Err(e) => {
                ui.set_update_busy(false);
                ui.set_update_progress(format!("A atualização não foi feita: {e:#}").into());
            }
        });
    });
}

/// Porta local (so 127.0.0.1) usada para detectar outra copia do micapp.
const INSTANCE_PORT: u16 = 47_821;
const SHOW_REQUEST: &[u8] = b"mic:show";

enum Instance {
    /// Esta e a primeira copia. O listener e `None` se a porta estiver ocupada por outro programa.
    First(Option<TcpListener>),
    AlreadyRunning,
}

fn claim_instance() -> Instance {
    let addr = SocketAddr::from(([127, 0, 0, 1], INSTANCE_PORT));
    match TcpListener::bind(addr) {
        Ok(listener) => Instance::First(Some(listener)),
        Err(_) => match TcpStream::connect_timeout(&addr, Duration::from_millis(500)) {
            Ok(mut other) => {
                let _ = other.write_all(SHOW_REQUEST);
                Instance::AlreadyRunning
            }
            // Porta ocupada por outra coisa: segue normalmente, so sem a protecao.
            Err(_) => Instance::First(None),
        },
    }
}

/// Atende pedidos de "mostrar a janela" vindos de uma segunda copia.
fn serve_show_requests(listener: TcpListener, weak: Weak<AppWindow>) {
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let mut buf = [0u8; 16];
            let n = stream.read(&mut buf).unwrap_or(0);
            if &buf[..n] == SHOW_REQUEST {
                let _ = weak.upgrade_in_event_loop(|ui| {
                    let _ = ui.show();
                });
            }
        }
    });
}

fn state_text(state: ConnState) -> &'static str {
    match state {
        ConnState::Connected => "Conectado",
        ConnState::Connecting => "Conectando...",
        ConnState::Error => "Sem conexão",
        ConnState::Disconnected => "Desconectado",
    }
}

/// Icone da bandeja: circulo cinza, amarelo, verde ou vermelho (mesmas cores da janela).
fn status_icon(state: ConnState) -> slint::Image {
    let (r, g, b) = match state {
        ConnState::Connected => (0x2e, 0xb8, 0x4f),
        ConnState::Connecting => (0xe6, 0xa8, 0x17),
        ConnState::Error => (0xd9, 0x3a, 0x3a),
        ConnState::Disconnected => (0x8a, 0x8a, 0x8a),
    };
    const N: u32 = 32;
    let c = (N as f32 - 1.0) / 2.0;
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(N, N);
    for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % N) as f32, (i as u32 / N) as f32);
        let d = ((x - c).powi(2) + (y - c).powi(2)).sqrt();
        let alpha = (c + 0.5 - d).clamp(0.0, 1.0); // borda suavizada de 1 px
        *px = slint::Rgba8Pixel { r, g, b, a: (alpha * 255.0) as u8 };
    }
    slint::Image::from_rgba8(buf)
}

/// Posicao, na lista, da saida configurada (busca por trecho do nome, como `find_output_device`).
fn index_of_output(names: &[String], configured: &str) -> i32 {
    let needle = configured.to_lowercase();
    names
        .iter()
        .position(|n| n.to_lowercase().contains(&needle))
        .unwrap_or(0) as i32
}

fn model(names: Vec<String>) -> slint::ModelRc<slint::SharedString> {
    let items: Vec<slint::SharedString> = names.into_iter().map(Into::into).collect();
    slint::ModelRc::new(slint::VecModel::from(items))
}

/// Converte o nivel RMS (0..1) numa barra de 0..1 em escala de dB (-60 dB a 0 dB).
fn meter_level(rms: f32) -> f32 {
    if rms <= 0.0 {
        return 0.0;
    }
    ((20.0 * rms.log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Mantem so digitos e pontos, no maximo 15 caracteres ("255.255.255.255").
fn sanitize_ip(typed: &str) -> String {
    typed.chars().filter(|c| c.is_ascii_digit() || *c == '.').take(15).collect()
}

/// IPv4 valido para um celular na rede local (recusa 0.0.0.0, broadcast e multicast).
fn is_valid_ip(ip: &str) -> bool {
    ip.parse::<std::net::Ipv4Addr>()
        .is_ok_and(|a| !a.is_unspecified() && !a.is_broadcast() && !a.is_multicast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_keeps_digits_and_dots() {
        assert_eq!(sanitize_ip("192.168.0.246"), "192.168.0.246");
        assert_eq!(sanitize_ip("ip: 192,168 a.0"), "192168.0");
        assert_eq!(sanitize_ip("1234567890123456789"), "123456789012345");
    }

    #[test]
    fn validates_ipv4() {
        assert!(is_valid_ip("192.168.0.246"));
        assert!(is_valid_ip("10.0.0.5"));
        for bad in ["", "192.168.0", "192.168.0.256", "999.1.1.1", "192.168.01.5", "1..2.3", "0.0.0.0", "255.255.255.255", "224.0.0.1"] {
            assert!(!is_valid_ip(bad), "{bad} deveria ser invalido");
        }
    }

    #[test]
    fn finds_configured_output() {
        let names = vec![
            "Alto-falantes (Realtek(R) Audio)".to_string(),
            "CABLE In 16ch (VB-Audio Virtual Cable)".to_string(),
            "CABLE Input (VB-Audio Virtual Cable) [Speaker] via S/PDIF".to_string(),
        ];
        assert_eq!(index_of_output(&names, "CABLE Input"), 2);
        assert_eq!(index_of_output(&names, "cable input"), 2);
        assert_eq!(index_of_output(&names, "nao existe"), 0);
    }

    #[test]
    fn meter_scale() {
        assert_eq!(meter_level(0.0), 0.0);
        assert_eq!(meter_level(1.0), 1.0);
        assert!((meter_level(0.001) - 0.0).abs() < 1e-6); // -60 dB
        assert!((meter_level(0.0316) - 0.5).abs() < 0.01); // ~-30 dB
    }
}
