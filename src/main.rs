use uni_recorder::a11y;
use uni_recorder::config::Config;
use uni_recorder::engine::Engine;
use uni_recorder::model::Point;
use anyhow::Context;
use std::env;
use std::sync::Arc;

mod motion;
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
            uni_recorder::browser::start();
            let config = Config::load();
            let engine = Arc::new(Engine::start(config)?);
            ui::run(engine).map_err(|err| anyhow::anyhow!("UI failed: {err}"))?;
            Ok(())
        }
    }
}

fn print_help() {
    println!(
        "Uni-Recorder — desktop operation recorder\n\n\
         Usage:\n  uni-recorder                 Start the recorder window\n  uni-recorder status          Print accessibility backend status\n  uni-recorder hit-test X Y    Identify the element at a screen point\n  uni-recorder resolve-dom F   Ask the extension to find a saved DOM selector again\n"
    );
}
