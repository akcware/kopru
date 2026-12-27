//! The menu bar / system tray icon.

use std::sync::Arc;
use std::sync::mpsc::Sender;

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::control::{Cmd, Status};

pub enum Event {
    Status(Status),
    Menu(MenuId),
}

struct Tray {
    icon: TrayIcon,
    status: MenuItem,
    on: CheckMenuItem,
    open: MenuItem,
    retest: MenuItem,
    quit: MenuItem,
    commands: Sender<Cmd>,
}

impl Tray {
    fn new(commands: Sender<Cmd>) -> Result<Tray, Box<dyn std::error::Error>> {
        let status = MenuItem::new(Status::Checking.text(), false, None);
        let on = CheckMenuItem::new("Açık", true, true, None);
        let open = MenuItem::new("Discord'u aç", true, None);
        let retest = MenuItem::new("Bağlantıyı yeniden dene", true, None);
        let quit = MenuItem::new("Çıkış", true, None);
        let menu = Menu::with_items(&[
            &status,
            &PredefinedMenuItem::separator(),
            &open,
            &on,
            &retest,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Köprü");
        let image = draw(&Status::Checking)?;
        #[cfg(target_os = "macos")] // template: tinted to match the menu bar
        let icon = icon.with_icon_templated(image);
        #[cfg(not(target_os = "macos"))]
        let icon = icon.with_icon(image);
        let icon = icon.build()?;
        Ok(Tray {
            icon,
            status,
            on,
            open,
            retest,
            quit,
            commands,
        })
    }

    /// Returns `false` when the app should end.
    fn handle(&self, event: Event) -> bool {
        match event {
            Event::Status(s) => {
                self.status.set_text(s.text());
                self.on.set_checked(s != Status::Off);
                self.retest
                    .set_enabled(!matches!(s, Status::Off | Status::Checking));
                let _ = self.icon.set_tooltip(Some(format!("Köprü: {}", s.text())));
                if let Ok(icon) = draw(&s) {
                    #[cfg(target_os = "macos")]
                    let _ = self.icon.set_icon_templated(Some(icon));
                    #[cfg(not(target_os = "macos"))]
                    let _ = self.icon.set_icon(Some(icon));
                }
            }
            Event::Menu(id) if id == *self.quit.id() => {
                crate::sysproxy::clear();
                return false;
            }
            Event::Menu(id) => {
                let cmd = if id == *self.open.id() {
                    Cmd::OpenDiscord
                } else if id == *self.retest.id() {
                    Cmd::Retest
                } else if id == *self.on.id() {
                    Cmd::SetOn(self.on.is_checked())
                } else {
                    return true;
                };
                let _ = self.commands.send(cmd);
            }
        }
        true
    }
}

/// A bridge: solid when Discord is reachable, faint otherwise. macOS tints it by itself.
fn draw(status: &Status) -> Result<Icon, tray_icon::BadIcon> {
    const N: usize = 44;
    const FINE: usize = 4; // samples per pixel side, for smooth edges
    let (rgb, strength) = match status {
        _ if cfg!(target_os = "macos") => {
            ([0; 3], if *status == Status::Ready { 1.0 } else { 0.45 })
        }
        Status::Ready => ([88, 201, 130], 1.0),
        Status::Checking | Status::Off => ([150, 152, 157], 1.0),
        Status::Unreachable | Status::Problem(_) => ([240, 170, 50], 1.0),
    };
    let inside = |x: f32, y: f32| {
        let deck = (0.04..0.96).contains(&x) && (0.60..0.70).contains(&y);
        let towers = [0.24, 0.76].iter().any(|t| (x - t).abs() < 0.05) && (0.18..0.86).contains(&y);
        // The cable hangs between the towers and runs down to the deck outside them.
        let d = if (0.24..0.76).contains(&x) {
            (x - 0.5) / 0.26
        } else {
            1.0
        };
        let cable_y = if d.abs() < 1.0 {
            0.50 - 0.28 * (1.0 - d * d).mul_add(-1.0, 1.0)
        } else {
            0.22 + 0.38 * (((x - 0.5).abs() - 0.26) / 0.20)
        };
        let cable = (0.04..0.96).contains(&x) && (y - cable_y).abs() < 0.045 && y < 0.65;
        deck || towers || cable
    };
    let mut rgba = Vec::with_capacity(N * N * 4);
    for py in 0..N {
        for px in 0..N {
            let hits = (0..FINE * FINE)
                .filter(|i| {
                    let at =
                        |p: usize, s: usize| (p as f32 + (s as f32 + 0.5) / FINE as f32) / N as f32;
                    inside(at(px, i % FINE), at(py, i / FINE))
                })
                .count();
            let alpha = 255.0 * strength * hits as f32 / (FINE * FINE) as f32;
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], alpha as u8]);
        }
    }
    Icon::from_rgba(rgba, N as u32, N as u32)
}

/// Shows the icon and runs until the user quits. `start` gets the function that reports
/// status changes, from any thread.
#[cfg(target_os = "linux")]
pub fn run(
    commands: Sender<Cmd>,
    start: impl FnOnce(Box<dyn Fn(Status) + Send>),
) -> Result<(), Box<dyn std::error::Error>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let menu_tx = tx.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
        let _ = menu_tx.send(Event::Menu(e.id));
    })));
    let tray = Tray::new(commands)?;
    start(Box::new(move |s| {
        let _ = tx.send(Event::Status(s));
    }));
    while rx.recv().is_ok_and(|e| tray.handle(e)) {}
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn run(
    commands: Sender<Cmd>,
    start: impl FnOnce(Box<dyn Fn(Status) + Send>) + 'static,
) -> Result<(), Box<dyn std::error::Error>> {
    use tao::event::{Event as Tao, StartCause};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};

    #[allow(unused_mut)]
    let mut events = EventLoopBuilder::<Event>::with_user_event().build();
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        events.set_activation_policy(ActivationPolicy::Accessory); // no Dock icon
    }
    let to_loop = events.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
        let _ = to_loop.send_event(Event::Menu(e.id));
    })));
    let to_loop = events.create_proxy();
    let mut start = Some((commands, start));
    let mut tray = None;
    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            // The icon may only be made once the loop runs.
            Tao::NewEvents(StartCause::Init) => {
                let Some((commands, start)) = start.take() else {
                    return;
                };
                match Tray::new(commands) {
                    Ok(t) => tray = Some(t),
                    Err(e) => {
                        eprintln!("Simge gösterilemedi: {e}");
                        *flow = ControlFlow::ExitWithCode(1);
                        return;
                    }
                }
                let to_loop = to_loop.clone();
                start(Box::new(move |s| {
                    let _ = to_loop.send_event(Event::Status(s));
                }));
            }
            Tao::UserEvent(e) => {
                if tray.as_ref().is_some_and(|t| !t.handle(e)) {
                    tray.take();
                    *flow = ControlFlow::Exit;
                }
            }
            _ => {}
        }
    })
}
