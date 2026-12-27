#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod control;
mod discord;
mod dns;
mod proxy;
mod sysproxy;
mod tls;
mod tray;

use std::process::ExitCode;
use std::sync::mpsc;
use std::thread;

use proxy::Method;

const HELP: &str = "Köprü: Discord'u DPI engeline rağmen açar.

  kopru             menü çubuğu / sistem tepsisi simgesiyle çalışır
  kopru --no-tray   simgesiz çalışır ve Discord'u açar (Ctrl-C ile kapanır)
  kopru --check     bağlantıyı dener, sonuçları yazar ve çıkar
  kopru --reset     Köprü'nün sisteme eklediği proxy kuralını siler ve çıkar";

fn main() -> ExitCode {
    let arg = std::env::args().nth(1);
    match arg.as_deref() {
        None | Some("--no-tray" | "--check") => {}
        Some("--reset") => {
            sysproxy::clear();
            return ExitCode::SUCCESS;
        }
        Some(_) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
    }
    let port = match proxy::start() {
        Ok(Some(port)) => port,
        Ok(None) => {
            eprintln!("Köprü zaten çalışıyor.");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("Proxy başlatılamadı: {e}");
            return ExitCode::FAILURE;
        }
    };
    match arg.as_deref() {
        Some("--check") => check(port),
        Some(_) => {
            let (tx, rx) = mpsc::channel();
            let _ = tx.send(control::Cmd::OpenDiscord);
            control::run(port, rx, |s| println!("{}", s.text()));
            ExitCode::SUCCESS
        }
        None => {
            let (tx, rx) = mpsc::channel();
            let shown = tray::run(tx, move |report| {
                thread::spawn(move || control::run(port, rx, report));
            });
            if let Err(e) = shown {
                eprintln!("Simge gösterilemedi: {e}\n--no-tray ile simgesiz çalıştırabilirsiniz.");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
    }
}

fn check(port: u16) -> ExitCode {
    let mut works = false;
    for m in [Method::Off].into_iter().chain(Method::ALL) {
        proxy::set_method(m);
        let ok = proxy::reaches_discord(port);
        works |= ok && m != Method::Off;
        println!(
            "{:<18} {}",
            format!("{m:?}"),
            if ok { "çalışıyor" } else { "engelli" }
        );
    }
    if works {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
