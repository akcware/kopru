//! Discord's new native client (Phoenix) ignores `HTTPS_PROXY` for its gateway connection and
//! follows the system's proxy rules instead. So while Köprü is on, the system gets a rule file
//! (PAC) that sends Discord's names here and leaves everything else alone.
//!
//! Rules someone else has set are never replaced. If Köprü dies without cleaning up, its file
//! can no longer be read and the system simply connects directly.

use crate::proxy::PAC_PATH;

fn url(port: u16) -> String {
    format!("http://127.0.0.1:{port}{PAC_PATH}")
}

/// Whether a rule address is one of ours, also from an earlier run on another port.
#[cfg(any(not(target_os = "linux"), test))]
fn is_ours(url: &str) -> bool {
    url.strip_prefix("http://127.0.0.1:")
        .and_then(|rest| rest.strip_suffix(PAC_PATH))
        .is_some_and(|port| port.parse().is_ok_and(|p| crate::proxy::PORTS.contains(&p)))
}

pub use platform::{clear, set};

#[cfg(target_os = "macos")]
mod platform {
    use std::process::{Command, Stdio};
    use std::sync::Mutex;

    /// Rule addresses that were filled in but switched off, to put back afterwards.
    static UNUSED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

    fn networksetup(args: &[&str]) -> Option<String> {
        let out = Command::new("/usr/sbin/networksetup")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn services() -> Vec<String> {
        networksetup(&["-listallnetworkservices"])
            .unwrap_or_default()
            .lines()
            .skip(1) // an explanation of the asterisk, which marks disabled services
            .filter(|l| !l.is_empty() && !l.starts_with('*'))
            .map(str::to_owned)
            .collect()
    }

    /// The rule address of a network service and whether it is in use.
    pub(super) fn parse(out: &str) -> (Option<String>, bool) {
        let field = |name: &str| {
            out.lines()
                .find_map(|l| l.strip_prefix(name))
                .map(str::trim)
        };
        (
            field("URL:")
                .filter(|u| !u.is_empty() && *u != "(null)")
                .map(str::to_owned),
            field("Enabled:") == Some("Yes"),
        )
    }

    /// Returns whether at least one network service now uses our rules.
    pub fn set(port: u16) -> bool {
        let ours = super::url(port);
        let mut any = false;
        for service in services() {
            let Some(out) = networksetup(&["-getautoproxyurl", &service]) else {
                continue;
            };
            let (url, enabled) = parse(&out);
            if enabled && url.as_deref() == Some(&ours) {
                any = true;
                continue;
            }
            if let Some(url) = url.filter(|u| !super::is_ours(u)) {
                if enabled {
                    continue;
                }
                UNUSED.lock().unwrap().push((service.clone(), url));
            }
            any |= networksetup(&["-setautoproxyurl", &service, &ours]).is_some();
        }
        any
    }

    pub fn clear() {
        let mut unused = std::mem::take(&mut *UNUSED.lock().unwrap());
        for service in services() {
            let Some(out) = networksetup(&["-getautoproxyurl", &service]) else {
                continue;
            };
            if !parse(&out).0.is_some_and(|u| super::is_ours(&u)) {
                continue;
            }
            if let Some(i) = unused.iter().position(|(s, _)| *s == service) {
                networksetup(&["-setautoproxyurl", &service, &unused.swap_remove(i).1]);
            }
            networksetup(&["-setautoproxystate", &service, "off"]);
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    const VALUE: &str = "AutoConfigURL";
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[link(name = "wininet")]
    unsafe extern "system" {
        fn InternetSetOptionW(h: *mut c_void, option: u32, buf: *mut c_void, len: u32) -> i32;
    }

    fn reg(args: &[&str]) -> Option<String> {
        let out = Command::new("reg.exe")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn current() -> Option<String> {
        let out = reg(&["query", KEY, "/v", VALUE])?;
        Some(out.split("REG_SZ").nth(1)?.trim().to_owned()).filter(|u| !u.is_empty())
    }

    /// Tells running programs to read the settings again.
    fn announce() {
        const SETTINGS_CHANGED: u32 = 39;
        const REFRESH: u32 = 37;
        for option in [SETTINGS_CHANGED, REFRESH] {
            // SAFETY: both options take no handle and no buffer.
            unsafe { InternetSetOptionW(std::ptr::null_mut(), option, std::ptr::null_mut(), 0) };
        }
    }

    pub fn set(port: u16) -> bool {
        if current().is_some_and(|u| !super::is_ours(&u)) {
            return false;
        }
        let ok = reg(&[
            "add",
            KEY,
            "/v",
            VALUE,
            "/t",
            "REG_SZ",
            "/d",
            &super::url(port),
            "/f",
        ]);
        announce();
        ok.is_some()
    }

    pub fn clear() {
        if current().is_some_and(|u| super::is_ours(&u)) {
            reg(&["delete", KEY, "/v", VALUE, "/f"]);
            announce();
        }
    }
}

/// Linux has no single place for this; the environment has to do.
#[cfg(target_os = "linux")]
mod platform {
    pub fn set(port: u16) -> bool {
        let _ = super::url(port);
        false
    }
    pub fn clear() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_rules_are_ours() {
        assert!(is_ours(&url(17817)) && is_ours(&url(17826)));
        for other in [
            "http://127.0.0.1:1085/proxy.pac",
            "http://127.0.0.1:17817/other.pac",
            "http://wpad.firma.local/proxy.pac",
            "",
        ] {
            assert!(!is_ours(other), "{other}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reads_networksetup() {
        assert_eq!(platform::parse("URL: (null)\nEnabled: No\n"), (None, false));
        assert_eq!(
            platform::parse("URL: http://a/b.pac\nEnabled: Yes\n"),
            (Some("http://a/b.pac".into()), true)
        );
    }
}
