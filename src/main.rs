//! Antigravity Proxy (macOS) entrypoint.

mod cli;
mod config;
mod gui;
mod launcher;
mod macos;
mod ops;
mod patch;
mod paths;
mod proxy;
mod service;
mod upstream;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == macos::SERVICE_FLAG) {
        if let Err(err) = service::run() {
            paths::log_line(&format!("фатальная ошибка службы: {err}"));
            eprintln!("{err}");
            std::process::exit(1);
        }
        return;
    }

    if !args.is_empty() && args[0] != "--gui" {
        let code = cli::run(&args);
        std::process::exit(code);
    }

    if let Err(err) = gui::run() {
        eprintln!("Не удалось запустить GUI: {err}");
        std::process::exit(1);
    }
}
