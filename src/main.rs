#![cfg_attr(windows, windows_subsystem = "windows")]

use uni_recorder::a11y;
use uni_recorder::config::Config;
use uni_recorder::engine::Engine;
use uni_recorder::model::Point;
use anyhow::Context;
use std::env;
use std::sync::Arc;

mod motion;
// The old local token table is kept only for its tests; the UI now reads
// egui-skin tokens.
#[cfg(test)]
#[allow(dead_code)]
mod tokens;
mod ui;

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,uni_recorder=info")).init();
    let argv: Vec<String> = env::args().skip(1).collect();
    if argv.iter().any(|arg| {
        arg.starts_with("chrome-extension://") || arg.starts_with("--parent-window=")
    }) {
        return uni_recorder::browser::run_native_host();
    }
    let mut args = argv.into_iter();
    match args.next().as_deref() {
        Some("hit-test") => {
            let x: i32 = args.next().unwrap_or_else(|| "0".into()).parse()?;
            let y: i32 = args.next().unwrap_or_else(|| "0".into()).parse()?;
            let point = Point { x, y };
            uni_recorder::browser::use_running_recorder_bridge();
            uni_recorder::browser::set_recorded_timeout_ms(Config::load().dom_timeout_ms);
            let mut target = a11y::hit_test(point);
            if uni_recorder::browser::is_chromium_browser(&target) {
                uni_recorder::browser::wait_for_extension(std::time::Duration::from_secs(8));
                uni_recorder::browser::enrich(&mut target, point);
            }
            println!("{}", serde_json::to_string_pretty(&target)?);
            Ok(())
        }
        Some("native-host") => uni_recorder::browser::run_native_host(),
        Some(origin) if origin.starts_with("chrome-extension://") => {
            uni_recorder::browser::run_native_host()
        }
        Some("resolve-dom") => {
            let path = args.next().context("resolve-dom needs a JSON file")?;
            uni_recorder::browser::use_running_recorder_bridge();
            let text = std::fs::read_to_string(&path)?;
            let dom: uni_recorder::model::DomIdentity = serde_json::from_str(&text)?;
            uni_recorder::browser::wait_for_extension(std::time::Duration::from_secs(8));
            let reply = uni_recorder::browser::resolve(&dom)?;
            println!("{}", serde_json::to_string_pretty(&reply)?);
            Ok(())
        }
        Some("status") => {
            let backend = a11y::platform_backend();
            println!("{}", backend.status());
            Ok(())
        }
        Some("--help") | Some("-h") => {
            print_help();
            Ok(())
        }
        Some(other) => {
            eprintln!("unknown argument: {other}");
            print_help();
            std::process::exit(2);
        }
        None => {
            hide_owned_console();
            uni_recorder::browser::start();
            let config = Config::load();
            let engine = Arc::new(Engine::start(config)?);
            ui::run(engine).map_err(|err| anyhow::anyhow!("UI failed: {err}"))?;
            // Background hook, bridge, and accessibility threads must not keep
            // the process alive after the window is closed.
            std::process::exit(0);
        }
    }
}

fn print_help() {
    println!(
        "Uni-Recorder — desktop operation recorder\n\n\
         Usage:\n  uni-recorder                 Start the recorder window\n  uni-recorder status          Print accessibility backend status\n  uni-recorder hit-test X Y    Identify the element at a screen point\n  uni-recorder resolve-dom F   Ask the extension to find a saved DOM selector again\n"
    );
}

/// Hide the console Windows creates when the GUI is started by double-click.
/// Leave it visible when the process shares a console with a terminal, and do
/// not touch native-messaging or command-line modes, which use standard I/O.
fn hide_owned_console() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};

        let mut pids = [0u32; 8];
        let count = GetConsoleProcessList(&mut pids);
        if count == 1 {
            let hwnd = GetConsoleWindow();
            if !hwnd.is_invalid() {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}
