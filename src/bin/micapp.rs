//! `micapp`: graphical interface of the WO Mic client.
//! The window runs on the main thread; network and audio run on a worker thread.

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
use mic::i18n::{self, LanguageSetting, pick, t};
use mic::{audio, autostart, discover, net, update};

slint::include_modules!();

/// Connection in progress: the stop signal and the thread running it.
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
        // A failure to save must not bring down the interface.
        let _ = self.config.save(&self.config_path);
    }

    /// Asks the current session to stop. Does not wait: whoever connects again (or quits) waits.
    fn request_stop(&mut self) -> Option<JoinHandle<()>> {
        self.session.take().map(|s| {
            s.stop.store(true, Ordering::Relaxed);
            s.thread
        })
    }
}

fn main() -> Result<()> {
    // Single instance: if one is already running, it shows its window and this one exits.
    let instance = match claim_instance() {
        Instance::AlreadyRunning => return Ok(()),
        Instance::First(listener) => listener,
    };

    let ui = AppWindow::new()?;
    if let Some(listener) = instance {
        serve_show_requests(listener, ui.as_weak());
    }

    // Windows language first, so a warning about a broken mic.toml comes out in it too.
    i18n::set(i18n::system_language());
    let config_path = Config::default_path()?;
    let (config, config_warning) = Config::load_or_recover(&config_path);
    apply_language(config.language);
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

    // Updates: the Release found waits here until the user clicks "Update now".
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
            // The thread ends by itself shortly; it is awaited on the next connection or on quit.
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
            ui.set_detail(t("Looking for the phone on the network...", "Procurando o celular na rede...").into());

            let weak = ui.as_weak();
            thread::spawn(move || {
                let default_port = Config::default().control_port;
                let mut found = discover::find_phones(port, preferred);
                // Nothing on the configured port: try the default port of the app (8125).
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
                        [] => pick(
                            format!(
                                "No phone found. Is WO Mic started, on the same Wi-Fi? \
                                 Also check that the control port in Advanced ({port}) matches the app's."
                            ),
                            format!(
                                "Nenhum celular encontrado. O WO Mic está em Start, no mesmo Wi-Fi? \
                                 Confira também se a porta de controle em Avançado ({port}) é a mesma do app."
                            ),
                        ),
                        [ip] => pick(format!("Phone found: {ip}"), format!("Celular encontrado: {ip}")),
                        [first, ..] => {
                            let all = found.iter().map(|ip| ip.to_string()).collect::<Vec<_>>().join(", ");
                            pick(format!("Found: {all}. Using {first}."), format!("Encontrados: {all}. Usando {first}."))
                        }
                    };
                    if let Some(ip) = found.first() {
                        ui.set_phone_ip(ip.to_string().into());
                    }
                    if let Some(new_port) = port_fixed {
                        // Saved on the window thread, where the settings live.
                        ui.invoke_control_port_found(new_port.into());
                        detail.push_str(&pick(
                            format!(" Control port changed to {new_port}."),
                            format!(" Porta de controle ajustada para {new_port}."),
                        ));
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
            ui.set_adv_language_index(c.language.index() as i32);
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
            ui.set_adv_language_index(d.language.index() as i32);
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
            // The SpinBoxes already limit the values; the clamp only guards against surprises.
            app.config.control_port = ui.get_adv_control_port().clamp(1, 65535) as u16;
            app.config.udp_port = ui.get_adv_udp_port().clamp(1, 65535) as u16;
            app.config.max_buffer_ms = ui.get_adv_max_buffer().clamp(100, 1000) as u32;
            app.config.check_updates = ui.get_adv_check_updates();
            app.config.language = LanguageSetting::from_index(usize::try_from(ui.get_adv_language_index()).unwrap_or(0));
            apply_language(app.config.language);
            if let Some(name) = usize::try_from(ui.get_adv_output_index())
                .ok()
                .and_then(|i| ui.get_outputs().row_data(i))
            {
                app.config.output = name.to_string();
            }
            app.save();
            // Shows the reason if the registry refuses.
            if let Err(e) = autostart::set_enabled(ui.get_adv_autostart()) {
                ui.set_detail(format!("{e:#}").into());
            }
            ui.set_page(0);
        });
    }

    // Tray: closing the window with X only hides it; the microphone keeps working.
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

    // Meter and tray icon: read the state published by the network thread.
    let meter = Timer::default();
    {
        let app = app.clone();
        let weak = ui.as_weak();
        let tray_weak = tray.as_weak();
        let mut shown = (ConnState::Disconnected, i18n::current());
        meter.start(TimerMode::Repeated, Duration::from_millis(50), move || {
            let Some(ui) = weak.upgrade() else { return };
            let state = ui.get_state();
            let level = if state == ConnState::Connected {
                meter_level(app.borrow().controls.level_rms())
            } else {
                0.0
            };
            ui.set_level(level);

            if (state, i18n::current()) != shown
                && let Some(tray) = tray_weak.upgrade()
            {
                tray.set_status_icon(status_icon(state));
                tray.set_status_text(state_text(state).into());
                shown = (state, i18n::current());
            }
        });
    }

    // Started by Windows at sign-in (--tray): stays in the tray and connects to the last phone.
    let started_by_windows = std::env::args().any(|a| a == autostart::TRAY_ARG);
    if started_by_windows {
        if is_valid_ip(&ui.get_phone_ip()) {
            connect(&mut app.borrow_mut(), &ui);
        }
    } else {
        ui.show()?;
    }
    tray.show()?;

    // Automatic update check: at most once a day.
    {
        let mut app = app.borrow_mut();
        let due = now_secs().saturating_sub(app.config.last_update_check) >= UPDATE_INTERVAL_SECS;
        if app.config.check_updates && due {
            start_update_check(&mut app, &ui, &pending_update, false);
        }
    }
    // Keeps running with the window hidden while the icon is in the tray; "Quit" ends it.
    slint::run_event_loop()?;
    drop(tray);

    // Quitting: closes the connection to the phone and saves the preferences.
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
        // The previous session must release the UDP port before we open another.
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
    ui.set_detail(phone_text(&ui.get_phone_ip()).into());
}

/// Time between attempts to reopen the audio output.
const OUTPUT_RETRY: Duration = Duration::from_secs(3);

/// Runs on the worker thread: opens the audio and keeps the connection until `stop`. If the audio
/// output fails or disappears (VB-CABLE disabled or removed), says so in the window and retries.
fn worker(s: &net::Settings, output: &str, stop: &AtomicBool, weak: &Weak<AppWindow>, ip: &str) -> Result<()> {
    let emit = event_handler(stop, weak, ip);
    // The audio outputs stay open only while connected (lets the PC sleep).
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

/// Takes the network client events to the window.
fn event_handler<'a>(stop: &'a AtomicBool, weak: &Weak<AppWindow>, ip: &str) -> impl Fn(net::Event) + 'a {
    let ip = ip.to_string();
    let weak = weak.clone();
    move |event| {
        if stop.load(Ordering::Relaxed) {
            return; // the user already disconnected: do not overwrite the window state
        }
        let ip = ip.clone();
        let _ = weak.upgrade_in_event_loop(move |ui| match event {
            net::Event::Log(_) => {}
            net::Event::Connecting => {
                ui.set_state(ConnState::Connecting);
                // After an error, keep the reason visible while retrying.
                if ui.get_detail().is_empty() {
                    ui.set_detail(phone_text(&ip).into());
                }
            }
            net::Event::Connected => {
                ui.set_state(ConnState::Connected);
                ui.set_detail(phone_text(&ip).into());
            }
            net::Event::Disconnected(why) => {
                ui.set_state(ConnState::Error);
                ui.set_detail(
                    pick(
                        format!("{}. Trying again...", capitalize(&why)),
                        format!("{}. Tentando de novo...", capitalize(&why)),
                    )
                    .into(),
                );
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

/// Asks GitHub on a thread. `manual` = a click on "Check for updates" (shows the result on the
/// About page even when there is nothing new or it fails).
fn start_update_check(app: &mut App, ui: &AppWindow, pending: &Arc<Mutex<Option<update::Release>>>, manual: bool) {
    app.config.last_update_check = now_secs();
    app.save();
    ui.set_update_busy(true);
    if manual {
        ui.set_update_message(t("Checking...", "Verificando...").into());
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
                    ui.set_update_message(
                        pick(
                            format!("New version {version} available. See the notice on the main page."),
                            format!("Nova versão {version} disponível. Veja o aviso na tela principal."),
                        )
                        .into(),
                    );
                    ui.set_update_version(version.into());
                    ui.set_update_progress("".into());
                    if let Ok(mut p) = pending.lock() {
                        *p = Some(release);
                    }
                }
                Ok(None) if manual => {
                    let current = update::CURRENT;
                    ui.set_update_message(
                        pick(
                            format!("You already have the latest version ({current})."),
                            format!("Você já tem a versão mais recente ({current})."),
                        )
                        .into(),
                    );
                }
                Err(e) if manual => ui.set_update_message(
                    pick(format!("Could not check: {e:#}"), format!("Não foi possível verificar: {e:#}")).into(),
                ),
                // Automatic check: failures and "nothing new" do not bother the user.
                _ => {}
            }
        });
    });
}

/// Downloads, verifies and opens the installer; if all goes well, closes the app so it can update.
fn start_update_install(ui: &AppWindow, pending: &Arc<Mutex<Option<update::Release>>>) {
    let Some(release) = pending.lock().ok().and_then(|p| p.clone()) else { return };
    ui.set_update_busy(true);
    ui.set_update_progress(t("Downloading...", "Baixando...").into());
    let weak = ui.as_weak();
    thread::spawn(move || {
        let mut shown = u64::MAX;
        let downloaded = update::download(&release, |done, total| {
            let percent = (done * 100).checked_div(total);
            if percent.unwrap_or(0) != shown {
                shown = percent.unwrap_or(0);
                let base = t("Downloading...", "Baixando...");
                let text = percent.map_or_else(|| base.to_string(), |p| format!("{base} {p}%"));
                let _ = weak.upgrade_in_event_loop(move |ui| ui.set_update_progress(text.into()));
            }
        });
        let outcome = downloaded.and_then(|path| {
            let _ = weak.upgrade_in_event_loop(|ui| {
                ui.set_update_progress(
                    t(
                        "Opening the installer (Windows will ask for permission)...",
                        "Abrindo o instalador (o Windows vai pedir permissão)...",
                    )
                    .into(),
                )
            });
            update::launch_installer(&path)
        });
        let _ = weak.upgrade_in_event_loop(move |ui| match outcome {
            // The installer closes the app anyway; quitting first closes the connection to the phone
            // properly and keeps the preferences saved.
            Ok(()) => {
                let _ = slint::quit_event_loop();
            }
            Err(e) => {
                ui.set_update_busy(false);
                ui.set_update_progress(
                    pick(format!("The update was not done: {e:#}"), format!("A atualização não foi feita: {e:#}"))
                        .into(),
                );
            }
        });
    });
}

/// Local port (127.0.0.1 only) used to detect another copy of micapp.
const INSTANCE_PORT: u16 = 47_821;
const SHOW_REQUEST: &[u8] = b"mic:show";

enum Instance {
    /// This is the first copy. The listener is `None` if another program holds the port.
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
            // Port held by something else: carry on, just without the protection.
            Err(_) => Instance::First(None),
        },
    }
}

/// Serves "show the window" requests from a second copy.
/// Switches the interface language: Slint texts (`@tr`, updated live in open windows) and the
/// messages built in Rust (`i18n::t`).
fn apply_language(setting: LanguageSetting) {
    let language = setting.resolve();
    i18n::set(language);
    // Only fails if the translations were not bundled; the window then stays in English.
    let _ = slint::select_bundled_translation(language.code());
}

fn phone_text(ip: &str) -> String {
    pick(format!("Phone {ip}"), format!("Celular {ip}"))
}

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
        ConnState::Connected => t("Connected", "Conectado"),
        ConnState::Connecting => t("Connecting...", "Conectando..."),
        ConnState::Error => t("No connection", "Sem conexão"),
        ConnState::Disconnected => t("Disconnected", "Desconectado"),
    }
}

/// Tray icon: grey, yellow, green or red circle (same colors as the window).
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
        let alpha = (c + 0.5 - d).clamp(0.0, 1.0); // 1 px anti-aliased edge
        *px = slint::Rgba8Pixel { r, g, b, a: (alpha * 255.0) as u8 };
    }
    slint::Image::from_rgba8(buf)
}

/// Position in the list of the configured output (matches part of the name, like `find_output_device`).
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

/// Converts the RMS level (0..1) into a 0..1 bar on a dB scale (-60 dB to 0 dB).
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

/// Keeps only digits and dots, at most 15 characters ("255.255.255.255").
fn sanitize_ip(typed: &str) -> String {
    typed.chars().filter(|c| c.is_ascii_digit() || *c == '.').take(15).collect()
}

/// Valid IPv4 address for a phone on the local network (rejects 0.0.0.0, broadcast and multicast).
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
            assert!(!is_valid_ip(bad), "{bad} should be invalid");
        }
    }

    #[test]
    fn finds_configured_output() {
        let names = vec![
            "Speakers (Realtek(R) Audio)".to_string(),
            "CABLE In 16ch (VB-Audio Virtual Cable)".to_string(),
            "CABLE Input (VB-Audio Virtual Cable) [Speaker] via S/PDIF".to_string(),
        ];
        assert_eq!(index_of_output(&names, "CABLE Input"), 2);
        assert_eq!(index_of_output(&names, "cable input"), 2);
        assert_eq!(index_of_output(&names, "does not exist"), 0);
    }

    #[test]
    fn meter_scale() {
        assert_eq!(meter_level(0.0), 0.0);
        assert_eq!(meter_level(1.0), 1.0);
        assert!((meter_level(0.001) - 0.0).abs() < 1e-6); // -60 dB
        assert!((meter_level(0.0316) - 0.5).abs() < 0.01); // ~-30 dB
    }
}
