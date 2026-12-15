//! CLI subcommands sharing `ops` with the GUI.

use crate::launcher::LaunchTarget;
use crate::ops;
use crate::patch::FlagState;

pub fn print_help() {
    println!(
        "Antigravity Proxy (macOS) v{}

Использование:
  ag_proxy                    Открыть графическое окно (GUI)
  ag_proxy --gui              Открыть графическое окно (GUI)
  ag_proxy set <proxy_url>    Сохранить апстрим-прокси (http://, socks5://, socks5h://)
  ag_proxy clear              Удалить апстрим-прокси
  ag_proxy test [proxy_url]   Проверить прокси, внешний IP/регион и CloudCode API
  ag_proxy on                 Включить службу, выставить AG_LS_PROXY и применить патчи
  ag_proxy off                Выключить службу и полностью откатить все патчи
  ag_proxy status             Показать текущее состояние и найденные установки
  ag_proxy patch [--ineligible]  Применить патчи вручную
  ag_proxy unpatch            Откатить патчи вручную
  ag_proxy launch [desktop|ide]  Запустить Antigravity 2.0 или IDE с прокси и блокировкой DNS/QUIC
  ag_proxy install-launcher   Создать ~/Applications/Antigravity (Proxied).app
  ag_proxy --version          Показать версию",
        env!("CARGO_PKG_VERSION")
    );
}

pub fn run(args: &[String]) -> i32 {
    let cmd = args[0].as_str();
    let rest = &args[1..];
    match cmd {
        "help" | "-h" | "--help" => {
            print_help();
            0
        }
        "-v" | "--version" => {
            println!("ag_proxy {}", env!("CARGO_PKG_VERSION"));
            0
        }
        "set" => {
            let Some(url) = rest.first() else {
                eprintln!("Укажите URL прокси, например: ag_proxy set socks5h://user:pass@host:port");
                return 2;
            };
            match ops::save_upstream(url) {
                Ok(masked) => {
                    println!("Сохранено: {masked}");
                    0
                }
                Err(err) => {
                    eprintln!("Ошибка: {err}");
                    1
                }
            }
        }
        "clear" => match ops::clear_upstream() {
            Ok(()) => {
                println!("Апстрим-прокси удалён.");
                0
            }
            Err(err) => {
                eprintln!("Ошибка: {err}");
                1
            }
        },
        "test" => {
            let arg = rest.first().map(String::as_str);
            match ops::test_upstream(arg) {
                Ok((masked, p)) => {
                    println!("Прокси:    {masked}");
                    println!("Выход IP:  {} (регион: {}, {} мс)", p.exit_ip, p.exit_loc, p.trace_ms);
                    println!(
                        "CloudCode: {} ({} мс){}",
                        p.cloudcode_status,
                        p.cloudcode_ms,
                        if p.cloudcode_region_blocked {
                            " [РЕГИОН ОТКЛОНЁН]"
                        } else {
                            ""
                        }
                    );
                    if p.cloudcode_region_blocked { 1 } else { 0 }
                }
                Err(err) => {
                    eprintln!("Ошибка проверки: {err}");
                    1
                }
            }
        }
        "on" => match ops::enable() {
            Ok(msg) => {
                println!("{msg}");
                0
            }
            Err(err) => {
                eprintln!("Ошибка: {err}");
                1
            }
        },
        "off" => match ops::disable() {
            Ok(msg) => {
                println!("{msg}");
                0
            }
            Err(err) => {
                eprintln!("Ошибка: {err}");
                1
            }
        },
        "status" => {
            let snap = ops::collect_status();
            println!(
                "Состояние:      {}",
                if snap.config.enabled { "включено" } else { "выключено" }
            );
            println!(
                "Апстрим:        {}",
                snap.upstream_masked.as_deref().unwrap_or("не задан")
            );
            println!(
                "Служба launchd: {} (enabled={}, running={})",
                if snap.service_running { "активна" } else { "не активна" },
                snap.service_enabled,
                snap.service_running
            );
            println!(
                "Локальный порт: {} ({})",
                snap.proxy_url,
                if snap.proxy_listening { "слушает" } else { "не слушает" }
            );
            println!(
                "AG_LS_PROXY:    {}",
                snap.launchctl_env.as_deref().unwrap_or("не задана")
            );
            println!(
                "Автопатч:       {}",
                if snap.config.auto_patch { "вкл" } else { "выкл" }
            );
            println!(
                "Патч ineligible:{}",
                if snap.config.patch_ineligible { " вкл" } else { " выкл" }
            );
            println!("Установки:");
            for inst in &snap.installs {
                println!("  - {} ({})", inst.label, inst.root.display());
                if inst.has_ide_main_js {
                    println!(
                        "      out/main.js: {}",
                        if inst.ide_bootstrap_installed { "bootstrap" } else { "сток" }
                    );
                }
                for bin in &inst.binaries {
                    let p = match bin.proxy_var {
                        FlagState::Patched => "AG_LS_PROXY",
                        FlagState::Original => "https_proxy",
                        FlagState::Missing => "missing",
                    };
                    let i = match bin.ineligible {
                        FlagState::Patched => ", inexigible",
                        FlagState::Original => ", ineligible",
                        FlagState::Missing => "",
                    };
                    println!("      {}: {p}{i}", bin.path.display());
                }
            }
            0
        }
        "patch" => {
            let inelig = rest.iter().any(|a| a == "--ineligible");
            match ops::patch_only(if inelig { Some(true) } else { None }) {
                Ok(msg) => {
                    println!("{msg}");
                    0
                }
                Err(err) => {
                    eprintln!("Ошибка: {err}");
                    1
                }
            }
        }
        "unpatch" => match ops::unpatch_only() {
            Ok(msg) => {
                println!("{msg}");
                0
            }
            Err(err) => {
                eprintln!("Ошибка: {err}");
                1
            }
        },
        "launch" => {
            let target = match rest.first().map(String::as_str) {
                None | Some("desktop") | Some("2.0") => LaunchTarget::Desktop,
                Some("ide") => LaunchTarget::Ide,
                Some(other) => {
                    eprintln!("Неизвестная цель '{other}'. Используйте desktop или ide.");
                    return 2;
                }
            };
            match ops::launch(target) {
                Ok(()) => {
                    println!("{} запущен.", target.label());
                    0
                }
                Err(err) => {
                    eprintln!("Ошибка: {err}");
                    1
                }
            }
        }
        "install-launcher" => match ops::install_launcher_app() {
            Ok(p) => {
                println!("Создан ярлык: {}", p.display());
                0
            }
            Err(err) => {
                eprintln!("Ошибка: {err}");
                1
            }
        },
        other => {
            eprintln!("Неизвестная команда: {other}\n");
            print_help();
            2
        }
    }
}
