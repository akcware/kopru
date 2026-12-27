//! The background worker: tests the connection, opens Discord and brings it back through the
//! proxy when it restarts itself without one.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use sysinfo::System;

use crate::discord::{self, RestartLimit};
use crate::proxy::{self, Method};
use crate::sysproxy;

const WATCH_EVERY: Duration = Duration::from_secs(3);
const RETEST_EVERY: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq)]
pub enum Cmd {
    SetOn(bool),
    OpenDiscord,
    Retest,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Checking,
    Ready,
    Unreachable,
    Off,
    Problem(String),
}

impl Status {
    pub fn text(&self) -> String {
        match self {
            Status::Checking => "Bağlantı deneniyor…".into(),
            Status::Ready => "Discord'a ulaşılıyor".into(),
            Status::Unreachable => "Discord'a ulaşılamıyor".into(),
            Status::Off => "Kapalı".into(),
            Status::Problem(p) => p.clone(),
        }
    }
}

pub fn run(port: u16, commands: Receiver<Cmd>, report: impl Fn(Status)) {
    let mut sys = match System::new() {
        Ok(sys) => sys,
        Err(e) => return report(Status::Problem(format!("İşlemler okunamıyor: {e}"))),
    };
    let mut limit = RestartLimit::default();
    let mut on = true;
    // Only a Discord started after this moment is restarted without being asked.
    let mut since = discord::now();
    let mut rules = sysproxy::set(port);
    let mut reachable = test(port, &report);
    let mut tested = Instant::now();

    loop {
        match commands.recv_timeout(WATCH_EVERY) {
            Ok(Cmd::SetOn(false)) => {
                on = false;
                sysproxy::clear();
                rules = false;
                proxy::set_method(Method::Off);
                report(Status::Off);
            }
            Ok(cmd) => {
                if !on {
                    on = true;
                    since = discord::now();
                    rules = sysproxy::set(port);
                }
                if cmd != Cmd::OpenDiscord || !reachable || proxy::method() == Method::Off {
                    reachable = test(port, &report);
                    tested = Instant::now();
                }
                if cmd == Cmd::OpenDiscord {
                    open(&mut sys, port, reachable, rules, &report);
                }
            }
            Err(RecvTimeoutError::Timeout) if on && reachable => {
                let stray: Vec<_> = discord::running(&mut sys, port)
                    .into_iter()
                    .filter(|r| !r.proxied && !(r.phoenix && rules) && r.started >= since)
                    .map(|r| r.pid)
                    .collect();
                if stray.is_empty() {
                    continue;
                }
                if limit.allow() {
                    discord::close(&mut sys, port, &stray);
                    open(&mut sys, port, true, rules, &report);
                } else {
                    since = discord::now() + 1; // leave this one alone
                    report(Status::Problem("Discord proxy'siz açılıyor".into()));
                }
            }
            Err(RecvTimeoutError::Timeout) if on && tested.elapsed() > RETEST_EVERY => {
                reachable = test(port, &report);
                tested = Instant::now();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn test(port: u16, report: &impl Fn(Status)) -> bool {
    report(Status::Checking);
    let found = proxy::find_method(port).is_some();
    report(if found {
        Status::Ready
    } else {
        Status::Unreachable
    });
    found
}

fn open(sys: &mut System, port: u16, reachable: bool, rules: bool, report: &impl Fn(Status)) {
    let direct: Vec<_> = discord::running(sys, port)
        .into_iter()
        .filter(|r| !r.proxied && !(r.phoenix && rules))
        .map(|r| r.pid)
        .collect();
    if !direct.is_empty() {
        discord::close(sys, port, &direct);
    }
    match discord::open(port) {
        Ok(()) if reachable => report(Status::Ready),
        Ok(()) => {}
        Err(e) => report(Status::Problem(e)),
    }
}
