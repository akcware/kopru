//! Finding, opening and watching the Discord app.
//!
//! Discord needs the proxy twice: `--proxy-server` for its Chromium part and `HTTPS_PROXY` for
//! its updater, which ignores the flag. After updating itself Discord restarts without either.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, Signal, System, UpdateKind};

pub struct Running {
    pub pid: Pid,
    pub proxied: bool,
    /// The native client, which follows the system's proxy rules by itself.
    pub phoenix: bool,
    /// Unix time in seconds.
    pub started: u64,
}

fn proxy_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// Discord's main processes (not its renderer, GPU… helpers).
pub fn running(sys: &mut System, port: u16) -> Vec<Running> {
    let kind = ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet);
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    let mains: Vec<Pid> = sys
        .processes()
        .iter()
        .filter(|(_, p)| p.thread_kind().is_none() && is_main(p.name().to_str(), p.cmd()))
        .map(|(pid, _)| *pid)
        .collect();
    if mains.is_empty() {
        return Vec::new();
    }
    // The environment is only read for Discord itself.
    let kind = ProcessRefreshKind::nothing().with_environ(UpdateKind::OnlyIfNotSet);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&mains), false, kind);
    let flag = format!("--proxy-server={}", proxy_url(port));
    let env = format!("HTTPS_PROXY={}", proxy_url(port));
    mains
        .into_iter()
        .filter_map(|pid| {
            let p = sys.process(pid)?;
            Some(Running {
                pid,
                proxied: p.cmd().iter().any(|a| *a == *flag)
                    || p.environ().iter().any(|e| *e == *env),
                phoenix: p.cmd().first().is_some_and(|exe| is_phoenix(exe)),
                started: p.start_time(),
            })
        })
        .collect()
}

fn is_main(name: Option<&str>, cmd: &[OsString]) -> bool {
    let name = name.unwrap_or_default();
    let name = name.strip_suffix(".exe").unwrap_or(name);
    matches!(
        name,
        "Discord" | "DiscordPTB" | "DiscordCanary" | "Discord PTB" | "Discord Canary"
    ) && !cmd.iter().any(|a| {
        let a = a.to_string_lossy();
        // Helpers, and the short-lived runs of the Windows installer.
        a.starts_with("--type=") || a.starts_with("--squirrel")
    })
}

/// Discord keeps each client in a folder like `phoenix-2.0.102170` or `app-0.0.429`.
fn is_phoenix(exe: &std::ffi::OsStr) -> bool {
    exe.to_string_lossy()
        .split(['/', '\\'])
        .any(|dir| dir.starts_with("phoenix-"))
}

/// Closes the given processes: politely first, then by force.
pub fn close(sys: &mut System, port: u16, pids: &[Pid]) {
    let signal = |sys: &System, force: bool| {
        for p in pids.iter().filter_map(|pid| sys.process(*pid)) {
            if force || p.kill_with(Signal::Term).is_none() {
                p.kill();
            }
        }
    };
    signal(sys, false);
    let start = Instant::now();
    while running(sys, port).iter().any(|r| pids.contains(&r.pid)) {
        if start.elapsed() > Duration::from_secs(6) {
            signal(sys, true);
            thread::sleep(Duration::from_millis(500));
            return;
        }
        thread::sleep(Duration::from_millis(250));
    }
}

/// Opens Discord through the proxy.
pub fn open(port: u16) -> Result<(), String> {
    let mut cmd = command(port).ok_or("Discord bu bilgisayarda bulunamadı")?;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("Discord açılamadı: {e}"))?;
    // Reap it whenever it ends, so it does not stay behind as a zombie.
    thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(target_os = "macos")]
fn command(port: u16) -> Option<Command> {
    let home = std::env::home_dir().unwrap_or_default();
    let app = ["Discord", "Discord PTB", "Discord Canary"]
        .iter()
        .find_map(|name| {
            [PathBuf::from("/Applications"), home.join("Applications")]
                .into_iter()
                .map(|dir| dir.join(format!("{name}.app")))
                .find(|p| p.is_dir())
        })?;
    let url = proxy_url(port);
    let mut cmd = Command::new("/usr/bin/open");
    for var in ["HTTPS_PROXY", "HTTP_PROXY"] {
        cmd.arg("--env").arg(format!("{var}={url}"));
    }
    cmd.arg("-a")
        .arg(app)
        .arg("--args")
        .arg(format!("--proxy-server={url}"));
    Some(cmd)
}

#[cfg(windows)]
fn command(port: u16) -> Option<Command> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let exe = ["Discord", "DiscordPTB", "DiscordCanary"]
        .iter()
        .find_map(|name| {
            // Each update gets its own app-<version> folder; the newest one counts.
            std::fs::read_dir(local.join(name))
                .ok()?
                .flatten()
                .filter_map(|e| {
                    let version = app_version(e.file_name().to_str()?)?;
                    let exe = e.path().join(format!("{name}.exe"));
                    exe.is_file().then_some((version, exe))
                })
                .max()
                .map(|(_, exe)| exe)
        })?;
    let mut cmd = Command::new(&exe);
    cmd.current_dir(exe.parent()?);
    with_proxy(&mut cmd, port);
    Some(cmd)
}

#[cfg(any(windows, test))]
fn app_version(folder: &str) -> Option<Vec<u32>> {
    folder
        .strip_prefix("app-")?
        .split('.')
        .map(|n| n.parse().ok())
        .collect()
}

#[cfg(target_os = "linux")]
fn command(port: u16) -> Option<Command> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut native: Vec<PathBuf> = std::env::split_paths(&path)
        .flat_map(|d| ["discord", "Discord", "discord-ptb", "discord-canary"].map(|n| d.join(n)))
        .collect();
    native.extend(["/usr/share/discord/Discord", "/opt/discord/Discord"].map(PathBuf::from));
    if let Some(exe) = native.into_iter().find(|p| p.is_file()) {
        let mut cmd = Command::new(exe);
        with_proxy(&mut cmd, port);
        return Some(cmd);
    }

    const ID: &str = "com.discordapp.Discord";
    let home = std::env::home_dir().unwrap_or_default();
    [
        PathBuf::from("/var/lib/flatpak/app"),
        home.join(".local/share/flatpak/app"),
    ]
    .iter()
    .any(|d| d.join(ID).is_dir())
    .then(|| {
        // The sandbox does not inherit our environment.
        let url = proxy_url(port);
        let mut cmd = Command::new("flatpak");
        cmd.arg("run")
            .arg(format!("--env=HTTPS_PROXY={url}"))
            .arg(format!("--env=HTTP_PROXY={url}"))
            .arg(ID)
            .arg(format!("--proxy-server={url}"));
        cmd
    })
}

#[cfg(not(target_os = "macos"))]
fn with_proxy(cmd: &mut Command, port: u16) {
    let url = proxy_url(port);
    cmd.env("HTTPS_PROXY", &url)
        .env("HTTP_PROXY", &url)
        .arg(format!("--proxy-server={url}"));
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Allows a few automatic restarts per window, so a Discord that never keeps the proxy
/// is not closed over and over.
#[derive(Default)]
pub struct RestartLimit(Vec<Instant>);

impl RestartLimit {
    pub fn allow(&mut self) -> bool {
        self.0.retain(|t| t.elapsed() < Duration::from_secs(180));
        let ok = self.0.len() < 3;
        if ok {
            self.0.push(Instant::now());
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main_proc(name: &str, args: &[&str]) -> bool {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        is_main(Some(name), &args)
    }

    #[test]
    fn tells_the_app_from_its_helpers() {
        assert!(main_proc(
            "Discord",
            &["/Applications/Discord.app/Contents/MacOS/Discord"]
        ));
        assert!(main_proc(
            "Discord.exe",
            &["Discord.exe", "--proxy-server=x"]
        ));
        assert!(!main_proc(
            "Discord.exe",
            &["Discord.exe", "--type=renderer"]
        ));
        assert!(!main_proc(
            "Discord.exe",
            &["Discord.exe", "--squirrel-updated", "1.0"]
        ));
        assert!(!main_proc("Discord Helper", &[]));
        assert!(!main_proc("DiscordPhoenixPatcher", &[]));
    }

    #[test]
    fn tells_the_clients_apart() {
        let phoenix = |p: &str| is_phoenix(p.as_ref());
        assert!(phoenix(
            "/a b/discord/phoenix-2.0.102170/Discord.app/Contents/MacOS/Discord"
        ));
        assert!(phoenix(
            r"C:\Users\a\AppData\Local\Discord\phoenix-2.0.1\Discord.exe"
        ));
        assert!(!phoenix(
            "/a/discord/app-0.0.429/Discord.app/Contents/MacOS/Discord"
        ));
    }

    #[test]
    fn newest_version_wins_numerically() {
        assert!(app_version("app-1.0.10000") > app_version("app-1.0.9273"));
        assert_eq!(app_version("packages"), None);
        assert_eq!(app_version("app-x"), None);
    }

    #[test]
    fn restarts_are_limited() {
        let mut limit = RestartLimit::default();
        assert!(limit.allow() && limit.allow() && limit.allow());
        assert!(!limit.allow());
    }
}
