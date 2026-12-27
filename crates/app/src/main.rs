#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod bridge;
mod chat;
mod code;
mod live;
mod model;
mod script;
mod servers;
mod style;
mod tray;
mod ui;

use std::borrow::Cow;

use gpui::{App, AssetSource, QuitMode, SharedString, prelude::*};

struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(match path {
            "malha/power.svg" => Some(Cow::Borrowed(include_bytes!("../assets/power.svg"))),
            "malha/chat.svg" => Some(Cow::Borrowed(include_bytes!("../assets/chat.svg"))),
            "malha/shield.svg" => {
                Some(Cow::Borrowed(include_bytes!("../assets/shield.svg")))
            }
            "malha/mesh.svg" => Some(Cow::Borrowed(include_bytes!("../assets/mesh.svg"))),
            _ => return gpui_kit_assets::AllAssets.load(path),
        })
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        gpui_kit_assets::AllAssets.list(path)
    }
}

fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == "daemon") {
        let port = args.get(2).and_then(|p| p.to_str()).unwrap_or_default().parse()?;
        let token = args.get(3).ok_or_else(|| anyhow::anyhow!("falta o arquivo do token"))?;
        return malha_core::daemon::main(port, token.as_ref());
    }
    // O mesmo programa também é o servidor: `malha servidor --help`.
    if args.get(1).is_some_and(|a| a == "servidor") {
        return malha_server::cli::main(args.into_iter().skip(1));
    }
    let link = args.get(1).and_then(|a| a.to_str()).map(String::from)
        .filter(|a| a.starts_with(malha_core::hub::SCHEME));

    malha_core::daemon::init_log();
    let config = malha_core::config::Config::load()?;
    // Uma instância por perfil: duas disputariam a mesma identidade.
    let lock = std::fs::File::create(malha_core::config::Config::dir()?.join("lock"))?;
    if lock.try_lock().is_err() {
        // Entrega o convite a quem já está aberto.
        match link {
            Some(l) => {
                malha_core::config::write_private(servers::INBOX, l.as_bytes())?;
            }
            None => eprintln!("a Malha já está aberta"),
        }
        return Ok(());
    }

    // Sem tela o GPUI rodaria invisível, sem avisar.
    #[cfg(target_os = "linux")]
    if ["DISPLAY", "WAYLAND_DISPLAY"].iter().all(|v| std::env::var_os(v).is_none()) {
        anyhow::bail!("nenhuma tela encontrada (DISPLAY ou WAYLAND_DISPLAY)");
    }

    let quit = if tray::AVAILABLE { QuitMode::Explicit } else { QuitMode::LastWindowClosed };
    let app = gpui_platform::application().with_assets(Assets).with_quit_mode(quit);
    // No macOS o link não vem como argumento.
    app.on_open_urls(|urls| {
        if let Some(u) = urls.first() {
            let _ = malha_core::config::write_private(servers::INBOX, u.as_bytes());
        }
    });
    app.run(
        move |cx: &mut App| {
            gpui_component::init(cx);
            let model = cx.new(|cx| model::Model::new(config, cx));
            model.update(cx, |m, cx| {
                m.refresh(cx);
            });
            tray::install(model.clone(), cx);
            servers::register_links();
            ui::open(model.clone(), cx);
            if let Some(l) = link {
                servers::open(model, Some(servers::Page::Invite(l)), cx);
            }
        },
    );
    drop(lock);
    Ok(())
}
