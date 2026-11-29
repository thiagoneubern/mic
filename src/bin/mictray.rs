//! `mictray`: versao com icone na bandeja e sem janela de terminal.
//! Usa o `mic.toml` ao lado do executavel e grava o log em `mic.log`.

#![windows_subsystem = "windows"]

use std::fs::File;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::{Context, Result};
use ringbuf::HeapRb;
use ringbuf::traits::Split;
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder, TrayIconEvent};

use mic::config::Config;
use mic::{PREFILL_MS, audio, net};

#[derive(Debug, Clone)]
enum UserEvent {
    Net(net::Event),
    Menu(MenuEvent),
    Tray(TrayIconEvent),
    Fatal(String),
}

#[derive(Clone, Copy)]
enum State {
    Connecting,
    Connected,
    Error,
}

fn main() {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();

    let proxy = event_loop.create_proxy();
    let tray_proxy = Mutex::new(event_loop.create_proxy());
    TrayIconEvent::set_event_handler(Some(move |e| {
        if let Ok(p) = tray_proxy.lock() {
            let _ = p.send_event(UserEvent::Tray(e));
        }
    }));
    let proxy = Mutex::new(proxy);
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
        if let Ok(p) = proxy.lock() {
            let _ = p.send_event(UserEvent::Menu(e));
        }
    })));

    let status_item = MenuItem::new("Iniciando...", false, None);
    let quit_item = MenuItem::new("Sair", true, None);
    let menu = Menu::new();
    let _ = menu.append(&status_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&quit_item);

    let log = open_log();
    let worker_proxy = event_loop.create_proxy();
    let stop = Arc::new(AtomicBool::new(false));
    let mut worker: Option<thread::JoinHandle<()>> = None;
    let mut tray = None;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                // No Windows o icone precisa ser criado com o loop de eventos ja rodando.
                tray = TrayIconBuilder::new()
                    .with_menu(Box::new(menu.clone()))
                    .with_tooltip("mic: iniciando")
                    .with_icon(icon(State::Connecting))
                    .build()
                    .ok();
                worker = Some(spawn_worker(stop.clone(), log.clone(), worker_proxy.clone()));
            }
            Event::UserEvent(UserEvent::Net(e)) => {
                let (state, text) = match e {
                    net::Event::Log(line) => {
                        write_log(&log, &line);
                        return;
                    }
                    net::Event::Connecting => (State::Connecting, "Conectando...".to_string()),
                    net::Event::Connected => (State::Connected, "Conectado".to_string()),
                    net::Event::Disconnected(why) => (State::Error, format!("Desconectado: {why}")),
                };
                update(&tray, &status_item, state, &text);
            }
            Event::UserEvent(UserEvent::Fatal(msg)) => {
                write_log(&log, &format!("ERRO: {msg}"));
                update(&tray, &status_item, State::Error, &format!("Erro: {msg}"));
            }
            Event::UserEvent(UserEvent::Menu(ref e)) if e.id != *quit_item.id() => {
                write_log(&log, &format!("[ui] menu: {:?} (Sair = {:?})", e.id, quit_item.id()));
            }
            Event::UserEvent(UserEvent::Tray(e)) => {
                if matches!(e, TrayIconEvent::Click { .. }) {
                    write_log(&log, &format!("[ui] icone: {e:?}"));
                }
            }
            Event::UserEvent(UserEvent::Menu(_)) => {
                write_log(&log, "[ui] Sair");
                stop.store(true, Ordering::Relaxed);
                if let Some(w) = worker.take() {
                    let _ = w.join(); // fecha a conexao com o iPhone antes de sair
                }
                tray.take();
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}

fn spawn_worker(
    stop: Arc<AtomicBool>,
    log: Arc<Mutex<Option<File>>>,
    proxy: tao::event_loop::EventLoopProxy<UserEvent>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let emit = |e: net::Event| {
            let _ = proxy.send_event(UserEvent::Net(e));
        };
        if let Err(e) = worker(&stop, &emit, &log) {
            let _ = proxy.send_event(UserEvent::Fatal(format!("{e:#}")));
        }
    })
}

fn worker(stop: &AtomicBool, emit: &dyn Fn(net::Event), log: &Arc<Mutex<Option<File>>>) -> Result<()> {
    let path = Config::default_path()?;
    let cfg = Config::load_or_create(&path)?;
    let phone = cfg
        .validate()
        .with_context(|| format!("configuracao em {}", path.display()))?;

    let device = audio::find_output_device(&cfg.output)?;
    let (mut prod, cons) = HeapRb::<f32>::new(audio::SOURCE_RATE as usize).split();
    let out = audio::start(&device, cons, PREFILL_MS)?;
    write_log(log, &format!("Saida: {}", audio::device_name(&device)));

    let settings = net::Settings {
        phone,
        control_port: cfg.control_port,
        udp_port: cfg.udp_port,
        max_buffer_ms: cfg.max_buffer_ms,
        gain_db: cfg.gain_db,
    };
    net::run(&settings, &out, &mut prod, stop, emit)
}

fn update(tray: &Option<tray_icon::TrayIcon>, status: &MenuItem, state: State, text: &str) {
    // O tooltip do Windows tem limite de 127 caracteres.
    let short: String = text.chars().take(100).collect();
    status.set_text(&short);
    if let Some(t) = tray {
        let _ = t.set_tooltip(Some(format!("mic: {short}")));
        let _ = t.set_icon(Some(icon(state)));
    }
}

/// Icone gerado em codigo: circulo verde (conectado), amarelo (conectando) ou vermelho (erro).
fn icon(state: State) -> Icon {
    const N: u32 = 32;
    let (r, g, b) = match state {
        State::Connected => (0x2e, 0xb8, 0x4f),
        State::Connecting => (0xe6, 0xa8, 0x17),
        State::Error => (0xd9, 0x3a, 0x3a),
    };
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    let c = (N as f32 - 1.0) / 2.0;
    for y in 0..N {
        for x in 0..N {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            // Borda suavizada de 1 px.
            let alpha = (c + 0.5 - d).clamp(0.0, 1.0);
            rgba.extend_from_slice(&[r, g, b, (alpha * 255.0) as u8]);
        }
    }
    Icon::from_rgba(rgba, N, N).expect("icone valido")
}

fn open_log() -> Arc<Mutex<Option<File>>> {
    let file = std::env::current_exe()
        .ok()
        .and_then(|exe| File::create(exe.with_file_name("mic.log")).ok());
    Arc::new(Mutex::new(file))
}

fn write_log(log: &Mutex<Option<File>>, line: &str) {
    if let Ok(mut guard) = log.lock()
        && let Some(f) = guard.as_mut()
    {
        let _ = writeln!(f, "{line}");
    }
}
