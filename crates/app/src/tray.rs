//! Ícone na bandeja: fechar a janela mantém a VPN ligada.

use gpui::{App, Entity};

use crate::model::Model;

#[cfg(not(any(windows, target_os = "macos")))]
pub const AVAILABLE: bool = false;
#[cfg(any(windows, target_os = "macos"))]
pub const AVAILABLE: bool = true;

#[cfg(not(any(windows, target_os = "macos")))]
pub fn install(_: Entity<Model>, _: &mut App) {}

#[cfg(any(windows, target_os = "macos"))]
pub fn install(model: Entity<Model>, cx: &mut App) {
    use tray_icon::{
        Icon, MouseButton, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem},
    };

    enum Ev {
        Open,
        Power,
        Quit,
    }

    let m = model.read(cx);
    let menu = Menu::new();
    let open = MenuItem::new(m.t("Abrir", "Open"), true, None);
    let power = MenuItem::new(m.t("Ligar/Desligar", "Turn on/off"), true, None);
    let quit = MenuItem::new(m.t("Sair", "Exit"), true, None);
    let _ = menu.append_items(&[&open, &power, &quit]);
    let tray = Icon::from_rgba(pixels(), SIZE, SIZE).ok().and_then(|icon| {
        TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Malha VPN")
            .with_icon(icon)
            .build()
            .ok()
    });
    let Some(tray) = tray else {
        // Sem bandeja, fechar a janela precisa encerrar o programa.
        cx.set_quit_mode(gpui::QuitMode::LastWindowClosed);
        return;
    };

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (power, quit) = (power.id().clone(), quit.id().clone());
    let t = tx.clone();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
        let ev = if e.id == quit {
            Ev::Quit
        } else if e.id == power {
            Ev::Power
        } else {
            Ev::Open
        };
        let _ = t.send(ev);
    })));
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if matches!(e, TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }) {
            let _ = tx.send(Ev::Open);
        }
    }));
    cx.spawn(async move |cx| {
        let _tray = tray; // removido da bandeja quando descartado
        while let Some(ev) = rx.recv().await {
            cx.update(|cx| match ev {
                Ev::Open => crate::ui::open(model.clone(), cx),
                Ev::Power => model.update(cx, |m, cx| m.toggle_power(cx)),
                Ev::Quit => cx.quit(),
            });
        }
    })
    .detach();
}

#[cfg(any(windows, target_os = "macos"))]
const SIZE: u32 = 32;

/// Desenha o ícone: quatro nós ligados entre si sobre um disco.
#[cfg(any(windows, target_os = "macos"))]
fn pixels() -> Vec<u8> {
    let nodes = [(10.0, 10.0), (22.0, 10.0), (10.0, 22.0), (22.0, 22.0f32)];
    let mut out = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            let dist = |a: f32, b: f32| ((x - a).powi(2) + (y - b).powi(2)).sqrt();
            let inside = (9.0..=23.0).contains(&x) && (9.0..=23.0).contains(&y);
            let line = inside && ((x - y).abs() < 1.2 || (x + y - 32.0).abs() < 1.2);
            let node = nodes.iter().any(|n| dist(n.0, n.1) < 3.2);
            out.extend(match dist(16.0, 16.0) {
                d if d > 15.5 => [0, 0, 0, 0],
                _ if node || line => [255, 255, 255, 255],
                _ => [0x1f, 0xa9, 0xb8, 255],
            });
        }
    }
    out
}
