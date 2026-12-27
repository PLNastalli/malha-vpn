//! Servidores próprios no aplicativo: os salvos, o hospedado neste computador e
//! os links de convite.

mod window;

use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use gpui::{AppContext as _, Context, Task};
use malha_core::{
    config::{Config, SavedServer},
    engine,
    hub::{self, NetworkView, Reply, Request, SCHEME, ServerCfg, ServerView, Token},
    ipc::ToEngine,
};
use tokio::sync::oneshot;

use crate::model::Model;
pub use window::{Page, open};

/// Onde um segundo processo deixa o convite para quem já está aberto.
pub const INBOX: &str = "abrir-convite";

/// O servidor que roda neste computador, como processo à parte e sem privilégio.
#[derive(Default)]
pub struct Host {
    child: Option<Child>,
    pub error: Option<String>,
    /// Quedas seguidas e quando tentar de novo.
    fails: u32,
    again: Option<Instant>,
    since: Option<Instant>,
}

impl Host {
    pub fn running(&self) -> bool {
        self.child.is_some()
    }
}

pub fn host_dir() -> Result<PathBuf> {
    Ok(Config::dir()?.join("servidor"))
}

pub type Answer = Task<Result<Reply, String>>;

impl Model {
    pub fn push_servers(&self) {
        self.send(ToEngine::Independent(self.config.independent));
        let on = self.config.servers.iter().filter(|s| s.enabled).map(|s| s.cfg.clone()).collect();
        self.send(ToEngine::Servers(on));
    }

    pub fn hub(&self, id: &str) -> Option<&ServerView> {
        self.state.servers.iter().find(|s| s.id == id)
    }

    /// Redes de servidores em que estamos, com a identidade do servidor.
    pub fn hub_networks(&self) -> impl Iterator<Item = (&str, &NetworkView)> {
        self.state.servers.iter()
            .flat_map(|s| s.snapshot.networks.iter().map(move |n| (s.id.as_str(), n)))
    }

    pub fn hub_network(&self, server: &str, id: &str) -> Option<&NetworkView> {
        self.hub(server)?.snapshot.networks.iter().find(|n| n.id == id)
    }

    pub fn server_name(&self, id: &str) -> String {
        self.hub(id).map(|s| s.snapshot.info.name.clone()).filter(|n| !n.is_empty())
            .or_else(|| self.config.servers.iter().find(|s| s.cfg.id == id).map(|s| s.name.clone()))
            .unwrap_or_default()
    }

    fn wait_reply(
        &mut self,
        make: impl FnOnce(u64) -> ToEngine,
        cx: &mut Context<Self>,
    ) -> Answer {
        let (tx, rx) = oneshot::channel();
        let id = self.next_request;
        self.next_request += 1;
        self.hub_requests.insert(id, tx);
        self.send(make(id));
        let lost = self.t("O serviço foi encerrado.", "The service stopped.");
        cx.background_spawn(async move { rx.await.unwrap_or_else(|_| Err(lost.into())) })
    }

    /// Pedido a um servidor salvo.
    pub fn hub_request(&mut self, server: &str, request: Request, cx: &mut Context<Self>) -> Answer {
        if self.engine.is_none() {
            let e = self.t("Ligue a VPN para usar este servidor.", "Turn the VPN on to use this server.");
            return Task::ready(Err(e.into()));
        }
        let server = server.to_string();
        self.wait_reply(|id| ToEngine::Hub { id, server, request }, cx)
    }

    /// Pedido avulso, para convites. Com a VPN desligada roda aqui mesmo, sem
    /// criar adaptador nem pedir senha de administrador.
    pub fn hub_once(&mut self, server: ServerCfg, request: Request, cx: &mut Context<Self>) -> Answer {
        if self.engine.is_some() {
            return self.wait_reply(|id| ToEngine::HubOnce { id, server, request }, cx);
        }
        let (tx, rx) = oneshot::channel();
        let (key, independent) = (self.config.key.clone(), self.config.independent);
        std::thread::spawn(move || {
            let work = async {
                let key = malha_core::secret_key(&key)?;
                let ep = if independent {
                    engine::bind_independent(key).await?
                } else {
                    engine::bind(key).await?
                };
                let r = hub::once(&ep, &server, &request).await;
                let _ = tokio::time::timeout(Duration::from_secs(3), ep.close()).await;
                r
            };
            let r = tokio::runtime::Builder::new_current_thread().enable_all().build()
                .map_err(anyhow::Error::from).and_then(|rt| rt.block_on(work));
            let _ = tx.send(r.map_err(|e| format!("{e:#}")));
        });
        cx.background_spawn(async move { rx.await.unwrap_or_else(|_| Err("falha interna".into())) })
    }

    /// Guarda um servidor; se já existe, soma os endereços novos.
    pub fn add_server(&mut self, name: &str, cfg: ServerCfg) {
        match self.config.servers.iter_mut().find(|s| s.cfg.id == cfg.id) {
            Some(s) => {
                s.enabled = true;
                for a in cfg.addrs {
                    if !s.cfg.addrs.contains(&a) {
                        s.cfg.addrs.push(a);
                    }
                }
                s.cfg.relay = cfg.relay.or(s.cfg.relay.take());
                s.cfg.password = cfg.password.or(s.cfg.password.take());
            }
            None => self.config.servers.push(SavedServer { name: name.into(), enabled: true, cfg }),
        }
        self.save();
        self.push_servers();
    }

    pub fn remove_server(&mut self, id: &str) {
        self.config.servers.retain(|s| s.cfg.id != id);
        self.save();
        self.push_servers();
    }

    pub fn toggle_server(&mut self, id: &str) {
        for s in self.config.servers.iter_mut().filter(|s| s.cfg.id == id) {
            s.enabled = !s.enabled;
        }
        self.save();
        self.push_servers();
    }

    // ---- hospedagem

    pub fn set_host(&mut self, on: bool) {
        self.config.host = on;
        self.save();
        self.stop_host();
        if on {
            self.start_host();
        }
    }

    pub fn start_host(&mut self) {
        self.host.again = None;
        match self.spawn_host() {
            Ok(child) => {
                (self.host.child, self.host.error) = (Some(child), None);
                self.host.since = Some(Instant::now());
            }
            Err(e) => self.host.error = Some(format!("{e:#}")),
        }
    }

    fn spawn_host(&mut self) -> Result<Child> {
        let dir = host_dir()?;
        // Quem hospeda administra o próprio servidor pelo aplicativo.
        malha_server::add_admin(&dir, &self.my_id(), &self.config.name)?;
        let cfg = local_cfg(&dir)?;
        self.config.servers.retain(|s| s.cfg.id != cfg.id);
        let name = malha_server::Data(dir.clone()).load()?.settings.name;
        self.add_server(&name, cfg);
        let log = std::fs::File::create(dir.join("servidor.log"))?;
        let mut c = Command::new(std::env::current_exe()?);
        c.arg("servidor").arg("--dados").arg(&dir).args(["run", "--com-pai"])
            .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(log);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // sem console
        c.spawn().context("não foi possível iniciar o servidor")
    }

    pub fn stop_host(&mut self) {
        self.host.again = None;
        self.host.fails = 0;
        let Some(mut c) = self.host.child.take() else { return };
        // Fechar a entrada pede o encerramento; a espera não pode travar a janela.
        drop(c.stdin.take());
        let wait = move || {
            for _ in 0..80 {
                if matches!(c.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = c.kill();
            let _ = c.wait();
        };
        std::thread::spawn(wait);
    }

    /// Uma vez por segundo: levanta o servidor que caiu e abre convites recebidos.
    pub fn watch_servers(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &mut self.host.child
            && let Ok(Some(status)) = c.try_wait()
        {
            self.host.child = None;
            if self.host.since.is_some_and(|t| t.elapsed() > Duration::from_secs(60)) {
                self.host.fails = 0;
            }
            let wait = Duration::from_secs(1 << self.host.fails.min(6));
            self.host.fails += 1;
            self.host.again = Some(Instant::now() + wait);
            let log = host_dir().ok().and_then(|d| std::fs::read_to_string(d.join("servidor.log")).ok());
            let last = log.as_deref().and_then(|l| l.lines().rfind(|l| !l.trim().is_empty()));
            self.host.error = Some(last.map_or_else(|| status.to_string(), Into::into));
            cx.notify();
        }
        if self.config.host && self.host.again.is_some_and(|t| t <= Instant::now()) {
            self.start_host();
            cx.notify();
        }
        // Uma porta trocada pelo painel vale ao reiniciar: segue o servidor.
        if self.config.host
            && let Ok(cfg) = host_dir().and_then(|d| local_cfg(&d))
            && self.hub(&cfg.id).is_some_and(|s| !s.online)
            && self.config.servers.iter().any(|s| s.cfg.id == cfg.id && s.cfg != cfg)
        {
            self.config.servers.iter_mut().filter(|s| s.cfg.id == cfg.id).for_each(|s| s.cfg = cfg.clone());
            self.save();
            self.push_servers();
        }
        let Ok(path) = Config::dir().map(|d| d.join(INBOX)) else { return };
        if let Ok(text) = std::fs::read_to_string(&path) {
            let _ = std::fs::remove_file(&path);
            if text.starts_with(SCHEME) {
                let model = cx.entity();
                cx.defer(move |cx| open(model, Some(Page::Invite(text)), cx));
            }
        }
    }
}

fn local_cfg(dir: &std::path::Path) -> Result<ServerCfg> {
    let data = malha_server::Data(dir.to_path_buf());
    let state: malha_server::state::State =
        serde_json::from_slice(&std::fs::read(dir.join("estado.json"))?)?;
    Ok(ServerCfg {
        id: data.server_key()?.public().to_string(),
        addrs: vec![format!("127.0.0.1:{}", state.settings.port)],
        relay: None,
        password: None,
    })
}

/// Endereço de servidor digitado à mão: `identidade@host:porta`.
pub fn parse_server(text: &str) -> Option<ServerCfg> {
    let (id, addrs) = text.trim().split_once('@')?;
    let id: malha_core::EndpointId = id.trim().parse().ok()?;
    let addrs: Vec<String> =
        addrs.split(',').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
    (!addrs.is_empty()).then(|| ServerCfg { id: id.to_string(), addrs, ..Default::default() })
}

/// Identidade do servidor em pedaços, para comparar a olho.
pub fn fingerprint(id: &str) -> String {
    let short: Vec<char> = id.chars().take(24).collect();
    short.chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

pub fn is_invite(text: &str) -> bool {
    Token::parse(text).is_ok()
}

/// Faz o sistema abrir `malhavpn://` com este programa, só para este usuário.
pub fn register_links() {
    // Um perfil descartável não mexe nas associações do usuário.
    if std::env::var_os("MALHA_DIR").is_some() {
        return;
    }
    std::thread::spawn(|| {
        if let Err(e) = register() {
            eprintln!("links {SCHEME}:// não registrados: {e:#}");
        }
    });
}

#[cfg(target_os = "linux")]
fn register() -> Result<()> {
    let exe = std::env::current_exe()?;
    let exe = exe.to_str().context("caminho do programa")?;
    // Aspas e barras têm significado próprio em arquivos .desktop.
    anyhow::ensure!(!exe.contains(['"', '\\', '`', '$', '%', '\n']), "caminho com caracteres especiais");
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=Malha VPN\nExec=\"{exe}\" %u\nNoDisplay=true\n\
         MimeType=x-scheme-handler/{SCHEME};\n"
    );
    let dirs = directories::BaseDirs::new().context("pasta do usuário")?;
    let dir = dirs.data_local_dir().join("applications");
    let path = dir.join("malhavpn-link.desktop");
    if std::fs::read_to_string(&path).is_ok_and(|t| t == text) {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(&path, text)?;
    let _ = Command::new("update-desktop-database").arg(&dir).stderr(Stdio::null()).status();
    let mime = format!("x-scheme-handler/{SCHEME}");
    Command::new("xdg-mime").args(["default", "malhavpn-link.desktop", &mime]).status()?;
    Ok(())
}

#[cfg(windows)]
fn register() -> Result<()> {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe()?;
    let key = format!("HKCU\\Software\\Classes\\{SCHEME}");
    let open = format!("\"{}\" \"%1\"", exe.display());
    let set = |args: &[&str]| -> Result<()> {
        let s = Command::new("reg").arg("add").args(args).arg("/f").creation_flags(0x0800_0000)
            .stdout(Stdio::null()).status()?;
        anyhow::ensure!(s.success(), "o registro recusou a mudança");
        Ok(())
    };
    set(&[&key, "/ve", "/d", "URL:Malha VPN"])?;
    set(&[&key, "/v", "URL Protocol", "/d", ""])?;
    set(&[&format!("{key}\\shell\\open\\command"), "/ve", "/d", &open])
}

/// No macOS quem declara o protocolo é o `Info.plist` do pacote.
#[cfg(target_os = "macos")]
fn register() -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_server_addresses() {
        let id = malha_core::secret_key(&"07".repeat(32)).unwrap().public().to_string();
        let s = parse_server(&format!(" {id}@vpn.exemplo.com, 10.0.0.1:99 ")).unwrap();
        assert_eq!((s.id.as_str(), s.addrs.len()), (id.as_str(), 2));
        for bad in ["", "vpn.exemplo.com", "abc@host", &format!("{id}@"), &id] {
            assert!(parse_server(bad).is_none(), "{bad}");
        }
        assert_eq!(fingerprint("abcdef0123").as_str(), "abcd ef01 23");
    }
}
