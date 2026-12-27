//! Núcleo dos aplicativos Android e iOS: o mesmo motor do desktop, dentro do
//! serviço de VPN do sistema.
//!
//! A conversa com a interface é em JSON: pedidos entram por `Session::send` e
//! acontecimentos saem por `Session::next`. O aplicativo guarda a configuração, que
//! contém as chaves, cifrada pelo sistema (Android Keystore ou iOS Keychain).

#[cfg(target_os = "android")]
mod android;
mod capi;
mod view;

use std::{
    path::Path,
    sync::{Mutex, mpsc as std_mpsc},
    thread::JoinHandle,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use malha_core::{
    config::{self, Config},
    daemon::{self, Adapter},
    engine,
    hub::{InviteSpec, Reply, Request, Role, Token},
    ipc::{ChatTarget, RadminRequest, State, ToEngine, ToUi},
    look::{Colors, Look},
    net::{MIN_NEW_PASSWORD, MIN_PASSWORD, NetSecret},
    profile::{fingerprint, parse_duration, parse_server, parse_subnet},
};
use malha_script::Script;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// Pedidos da interface. Cada um recebe uma resposta com o mesmo `id`.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Cmd {
    Power { on: bool },
    Name { name: String },
    Create { name: String, password: String },
    Join { name: String, password: String },
    /// Rede com o segredo já derivado: a extensão do iOS não tem memória para derivar.
    Add { name: String, secret: String, create: bool },
    Leave { tag: String },
    Toggle { tag: String },
    Delete { tag: String },
    Forget { tag: String, id: String },
    Close { tag: String, closed: bool },
    Kick { tag: String, id: String },
    Readmit { tag: String },
    Chat { network: Option<String>, peer: Option<String>, text: String },
    /// Mostra um convite. Não entra em nada.
    Preview { link: String },
    /// Só depois de a pessoa confirmar a prévia.
    Redeem { link: String, password: Option<String> },
    Hub { server: String, request: Request },
    CreateOn { server: String, name: String, description: String, subnet: String },
    Invite {
        server: String,
        network: String,
        validity: String,
        max_uses: Option<u32>,
        password: Option<String>,
        approval: bool,
        role: Role,
    },
    AddServer { address: String, password: Option<String> },
    RemoveServer { id: String },
    ToggleServer { id: String },
    Options { independent: Option<bool>, shield: Option<bool>, notifications: Option<bool>, english: Option<bool> },
    Radmin { on: bool, relay: bool },
    RadminNet { request: RadminRequest },
    ImportTheme { text: String },
    Theme { look: Look },
    ResetTheme { light: bool },
    Script { text: String, on: bool },
    #[cfg_attr(target_os = "ios", allow(dead_code))]
    Host { on: bool },
    /// Descritor aberto pelo sistema em resposta a um evento `tun`.
    Tun { fd: Option<i32> },
    NetworkChange,
    /// Com a tela apagada, só saem as mudanças que importam.
    Visible { on: bool },
}

#[derive(Deserialize)]
struct Envelope {
    id: u64,
    #[serde(rename = "do")]
    cmd: Cmd,
}

pub struct Session {
    cmd: Option<mpsc::UnboundedSender<Envelope>>,
    events: Mutex<std_mpsc::Receiver<String>>,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    /// `config` vazio cria um dispositivo novo. `dir` recebe só o script e os dados do
    /// servidor local, se houver.
    pub fn start(config: &str, dir: &Path, device: &str) -> Result<Self> {
        config::set_dir(dir.to_path_buf());
        // Uma configuração ilegível não pode virar, calada, uma identidade nova.
        let config: Config = if config.is_empty() {
            Config { name: device.into(), power: false, ..Default::default() }
        } else {
            serde_json::from_str(config).context("a configuração guardada está estragada")?
        };
        config.secret_key()?;
        engine::set_keep_alive(12);
        let (cmd, rx) = mpsc::unbounded_channel();
        let (tx, events) = std_mpsc::channel();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
        let thread = std::thread::spawn(move || {
            // O script não troca de thread, por isso o laço fica nesta.
            let r = rt.block_on(App::new(config, tx.clone()).run(rx));
            let why = r.err().map(|e| format!("{e:#}")).unwrap_or_default();
            let _ = tx.send(json!({ "closed": why }).to_string());
            rt.shutdown_timeout(Duration::from_secs(3));
        });
        Ok(Self { cmd: Some(cmd), events: Mutex::new(events), thread: Some(thread) })
    }

    pub fn send(&self, json: &str) -> Result<()> {
        let e: Envelope = serde_json::from_str(json).context("pedido inválido")?;
        self.cmd.as_ref().context("sessão encerrada")?.send(e).map_err(|_| anyhow!("sessão encerrada"))
    }

    /// Próximo acontecimento, ou nada se o prazo passar.
    pub fn next(&self, wait: Duration) -> Option<String> {
        self.events.lock().unwrap().recv_timeout(wait).ok()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cmd = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Resposta que ainda depende da rede, e o que fazer com ela.
enum Wait {
    Plain,
    Invite { web: Option<String> },
    Preview { token: Box<Token>, known: bool },
    Redeem { token: Box<Token> },
}

struct App {
    config: Config,
    state: State,
    script: Script,
    out: std_mpsc::Sender<String>,
    engine: mpsc::Sender<ToEngine>,
    engine_rx: Option<mpsc::Receiver<ToEngine>>,
    waits: std::collections::HashMap<u64, Wait>,
    visible: bool,
    last: (String, String),
    notice: Option<String>,
    #[cfg(not(target_os = "ios"))]
    host: Option<tokio::task::JoinHandle<()>>,
    host_error: std::sync::Arc<Mutex<Option<String>>>,
}

type Derived = (u64, String, bool, Result<NetSecret>);

impl App {
    fn new(config: Config, out: std_mpsc::Sender<String>) -> Self {
        let (engine, rx) = mpsc::channel(256);
        let mut script = Script::default();
        if config.script {
            script.reload();
        }
        Self {
            config, state: State::default(), script, out, engine, engine_rx: Some(rx),
            waits: Default::default(), visible: true, last: Default::default(), notice: None,
            #[cfg(not(target_os = "ios"))]
            host: None,
            host_error: Default::default(),
        }
    }

    fn emit(&self, v: Value) {
        let _ = self.out.send(v.to_string());
    }

    fn reply(&self, id: u64, r: Result<Value>) {
        self.emit(match r {
            Ok(v) => json!({ "reply": { "id": id, "ok": v } }),
            Err(e) => json!({ "reply": { "id": id, "error": format!("{e:#}") } }),
        });
    }

    fn save(&self) {
        match serde_json::to_string(&self.config) {
            Ok(c) => self.emit(json!({ "save": c })),
            Err(e) => self.emit(json!({ "notice": e.to_string() })),
        }
    }

    async fn push(&self) {
        let _ = self.engine.send(ToEngine::Networks(self.config.engine_networks())).await;
    }

    async fn push_servers(&self) {
        let _ = self.engine.send(ToEngine::Independent(self.config.independent)).await;
        let _ = self.engine.send(ToEngine::Servers(self.config.engine_servers())).await;
    }

    async fn push_radmin(&self) {
        let _ = self.engine.send(ToEngine::Radmin {
            enabled: self.config.radmin,
            relay: self.config.radmin_relay,
            identity: self.config.radmin_identity.clone(),
        }).await;
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Envelope>) -> Result<()> {
        let (ui, mut from_engine) = mpsc::channel(256);
        let key = self.config.key.clone();
        let commands = self.engine_rx.take().context("sessão já iniciada")?;
        let mut work = tokio::spawn(async move {
            daemon::serve(&key, Adapter::External, commands, ui).await
        });
        let (derived_tx, mut derived) = mpsc::unbounded_channel::<Derived>();
        self.save();
        let _ = self.engine.send(ToEngine::Name(self.config.name.clone())).await;
        self.push().await;
        self.push_radmin().await;
        self.push_servers().await;
        let _ = self.engine.send(ToEngine::Shield(self.config.shield)).await;
        #[cfg(not(target_os = "ios"))]
        if self.config.host {
            self.start_host().await;
        }
        let _ = self.engine.send(ToEngine::Power(self.config.power)).await;
        self.show();
        loop {
            tokio::select! {
                e = rx.recv() => match e {
                    Some(Envelope { id, cmd }) => match self.handle(id, cmd, &derived_tx).await {
                        Ok(Some(v)) => { self.reply(id, Ok(v)); self.show(); }
                        Ok(None) => {} // responde quando a rede responder
                        Err(e) => self.reply(id, Err(e)),
                    },
                    None => break,
                },
                Some((id, name, create, secret)) = derived.recv() => {
                    let r = secret.and_then(|s| self.config.add_network(name, &s, create));
                    let r = r.and_then(|new| {
                        ensure!(new, "você já está nesta rede");
                        Ok(json!(null))
                    });
                    if r.is_ok() {
                        self.save();
                        self.push().await;
                    }
                    self.reply(id, r);
                    self.show();
                }
                m = from_engine.recv() => match m {
                    Some(m) => self.heard(m).await,
                    None => break,
                },
            }
        }
        #[cfg(not(target_os = "ios"))]
        self.stop_host().await;
        // Fechar o canal pede à sessão que se despeça dos outros membros.
        let (closed, _) = mpsc::channel(1);
        self.engine = closed;
        match tokio::time::timeout(Duration::from_secs(5), &mut work).await {
            Ok(r) => r?,
            Err(_) => { work.abort(); Ok(()) }
        }
    }

    async fn heard(&mut self, m: ToUi) {
        match m {
            ToUi::State(s) => {
                self.state = s;
                let (mut changed, gone) = self.config.apply_policies(&self.state);
                changed |= self.config.remember_members(&self.state);
                for g in gone {
                    self.config.leave(&g.tag);
                    let what = if g.deleted { "O dono excluiu a rede" } else { "Você foi removido da rede" };
                    self.notice = Some(format!("{what} {}.", g.name));
                    self.push().await;
                }
                if changed {
                    self.save();
                }
                self.show();
            }
            ToUi::OpenTun(ips) => self.emit(json!({ "tun": ips })),
            ToUi::HubReply { id, reply } => {
                let r = self.answer(id, reply).await;
                self.reply(id, r);
            }
            ToUi::RadminIdentity(i) => {
                self.config.radmin_identity = Some(i);
                self.save();
            }
            ToUi::RadminResult { id, message, error } => {
                self.reply(id, if error { Err(anyhow!(message)) } else { Ok(json!(message)) });
            }
            ToUi::Chat { target, name, text, .. } => {
                let (network, peer) = match target {
                    ChatTarget::Network(t) => (Some(t), None),
                    ChatTarget::Peer(p) => (None, Some(p)),
                };
                self.emit(json!({ "chat": {
                    "network": network, "peer": peer, "name": name, "text": text,
                    "notify": self.config.notifications,
                }}));
            }
        }
    }

    async fn answer(&mut self, id: u64, reply: Reply) -> Result<Value> {
        let wait = self.waits.remove(&id).unwrap_or(Wait::Plain);
        match (wait, reply) {
            (_, Reply::Error(e)) => bail!(e),
            (Wait::Invite { web }, Reply::Invite { token, .. }) => {
                let link = Token::parse(&token)?.link();
                let web = web.map(|w| format!("{w}/join/{token}"));
                let qr = qr(web.as_ref().unwrap_or(&link))?;
                Ok(json!({ "link": link, "web": web, "qr": qr }))
            }
            (Wait::Preview { token, known }, Reply::Preview(p)) => Ok(json!({
                "preview": p, "known": known, "address": token.addrs,
                "fingerprint": fingerprint(&token.server.to_string()),
            })),
            (Wait::Redeem { token }, Reply::Joined { network, pending }) => {
                self.config.add_server(token.addrs.first().map_or("Servidor", |a| a), token.server_cfg());
                self.save();
                self.push_servers().await;
                Ok(json!({ "network": network, "pending": pending, "server": token.server.to_string() }))
            }
            (_, r) => Ok(serde_json::to_value(r)?),
        }
    }

    fn known(&self, t: &Token) -> bool {
        let id = t.server.to_string();
        self.config.servers.iter().any(|s| s.cfg.id == id)
    }

    /// Edita as regras de uma rede nossa.
    async fn owner(&mut self, f: impl FnOnce(&mut Config) -> Result<bool>) -> Result<Option<Value>> {
        ensure!(f(&mut self.config)?, "só o dono da rede pode fazer isso");
        self.changed().await
    }

    async fn changed(&mut self) -> Result<Option<Value>> {
        self.save();
        self.push().await;
        Ok(Some(json!(null)))
    }

    async fn handle(
        &mut self,
        id: u64,
        cmd: Cmd,
        derived: &mpsc::UnboundedSender<Derived>,
    ) -> Result<Option<Value>> {
        let done = || Ok(Some(json!(null)));
        match cmd {
            Cmd::Power { on } => {
                self.config.power = on;
                self.save();
                self.engine.send(ToEngine::Power(on)).await?;
                done()
            }
            Cmd::Name { name } => {
                let name: String = name.trim().chars().take(64).collect();
                ensure!(!name.is_empty(), "preencha o nome");
                self.config.name = name.clone();
                self.save();
                self.engine.send(ToEngine::Name(name)).await?;
                done()
            }
            Cmd::Create { name, password } => self.derive(id, name, password, true, derived),
            Cmd::Join { name, password } => self.derive(id, name, password, false, derived),
            Cmd::Add { name, secret, create } => {
                let secret = NetSecret::from_hex(&secret).map_err(|e| anyhow!("{e}"))?;
                ensure!(self.config.add_network(name.trim().into(), &secret, create)?, "você já está nesta rede");
                self.changed().await
            }
            Cmd::Leave { tag } => { self.config.leave(&tag); self.changed().await }
            Cmd::Toggle { tag } => { self.config.toggle_network(&tag); self.changed().await }
            Cmd::Forget { tag, id } => { self.config.forget_member(&tag, &id); self.changed().await }
            Cmd::Close { tag, closed } => self.owner(|c| c.set_closed(&tag, closed)).await,
            Cmd::Kick { tag, id } => self.owner(|c| c.kick(&tag, id)).await,
            Cmd::Readmit { tag } => self.owner(|c| c.readmit(&tag)).await,
            Cmd::Delete { tag } => {
                // Primeiro anuncia a exclusão; depois tira a rede daqui.
                self.owner(|c| c.edit_policy(&tag, |p, _| p.deleted = true)).await?;
                self.config.leave(&tag);
                self.changed().await
            }
            Cmd::Chat { network, peer, text } => {
                let target = match (network, peer) {
                    (Some(n), _) => ChatTarget::Network(n),
                    (_, Some(p)) => ChatTarget::Peer(p),
                    _ => bail!("falta o destino"),
                };
                ensure!(self.state.power, "ligue a VPN primeiro");
                self.engine.send(ToEngine::Chat { target, text }).await?;
                done()
            }
            Cmd::Preview { link } => {
                let token = Box::new(Token::parse(&link)?);
                let request = Request::Preview { secret: token.secret_hex() };
                let server = token.server_cfg();
                let known = self.known(&token);
                self.waits.insert(id, Wait::Preview { token, known });
                self.engine.send(ToEngine::HubOnce { id, server, request }).await?;
                Ok(None)
            }
            Cmd::Redeem { link, password } => {
                let token = Box::new(Token::parse(&link)?);
                let name = self.config.name.clone();
                let request = Request::Redeem {
                    secret: token.secret_hex(), password: password.filter(|p| !p.is_empty()), name,
                };
                let server = token.server_cfg();
                self.waits.insert(id, Wait::Redeem { token });
                self.engine.send(ToEngine::HubOnce { id, server, request }).await?;
                Ok(None)
            }
            Cmd::Hub { server, request } => self.hub(id, server, request, Wait::Plain).await,
            Cmd::CreateOn { server, name, description, subnet } => {
                let subnet = Some(subnet).filter(|s| !s.trim().is_empty())
                    .map(|s| parse_subnet(&s)).transpose()?;
                self.hub(id, server, Request::Create { name, description, subnet }, Wait::Plain).await
            }
            Cmd::Invite { server, network, validity, max_uses, password, approval, role } => {
                let ttl = Some(validity).filter(|v| !v.trim().is_empty())
                    .map(|v| parse_duration(v.trim())).transpose()?;
                let password = password.filter(|p| !p.is_empty());
                let spec = InviteSpec { ttl, max_uses, password, approval, role };
                let web = self.state.servers.iter().find(|s| s.id == server)
                    .and_then(|s| s.snapshot.info.web.clone());
                self.hub(id, server, Request::InviteCreate { network, spec }, Wait::Invite { web }).await
            }
            Cmd::AddServer { address, password } => {
                let mut cfg = parse_server(&address)?;
                cfg.password = password.filter(|p| !p.is_empty());
                let name = cfg.addrs[0].clone();
                self.config.add_server(&name, cfg);
                self.save();
                self.push_servers().await;
                done()
            }
            Cmd::RemoveServer { id } => {
                self.config.remove_server(&id);
                self.save();
                self.push_servers().await;
                done()
            }
            Cmd::ToggleServer { id } => {
                self.config.toggle_server(&id);
                self.save();
                self.push_servers().await;
                done()
            }
            Cmd::Options { independent, shield, notifications, english } => {
                if let Some(v) = shield {
                    self.config.shield = v;
                    self.engine.send(ToEngine::Shield(v)).await?;
                }
                if let Some(v) = independent {
                    self.config.independent = v;
                    self.push_servers().await;
                }
                self.config.notifications = notifications.unwrap_or(self.config.notifications);
                self.config.english = english.unwrap_or(self.config.english);
                self.save();
                done()
            }
            Cmd::Radmin { on, relay } => {
                (self.config.radmin, self.config.radmin_relay) = (on, relay);
                self.save();
                self.push_radmin().await;
                done()
            }
            Cmd::RadminNet { request } => {
                ensure!(self.state.power, "ligue a VPN primeiro");
                if !self.config.radmin {
                    self.config.radmin = true;
                    self.save();
                    self.push_radmin().await;
                }
                self.engine.send(ToEngine::RadminNet { id, request }).await?;
                Ok(None)
            }
            Cmd::ImportTheme { text } => {
                self.config.look = self.config.look.import(&text).context("isto não é um tema da Malha")?;
                self.save();
                done()
            }
            Cmd::Theme { mut look } => {
                look.clamp();
                self.config.look = look;
                self.save();
                done()
            }
            Cmd::ResetTheme { light } => {
                self.config.look = if light {
                    Look { light, colors: Colors::light(), ..Look::default() }
                } else {
                    Look::default()
                };
                self.save();
                done()
            }
            Cmd::Script { text, on } => {
                self.script.save(text)?;
                self.config.script = on;
                self.save();
                if let Some(e) = self.script.error.clone().filter(|_| on) {
                    bail!(e);
                }
                done()
            }
            #[cfg(not(target_os = "ios"))]
            Cmd::Host { on } => {
                self.config.host = on;
                self.stop_host().await;
                if on {
                    self.start_host().await;
                }
                self.save();
                done()
            }
            #[cfg(target_os = "ios")]
            Cmd::Host { .. } => bail!("o iOS não permite hospedar servidores"),
            Cmd::Tun { fd } => {
                self.engine.send(ToEngine::Tun(fd)).await?;
                done()
            }
            Cmd::NetworkChange => {
                self.engine.send(ToEngine::NetworkChange).await?;
                done()
            }
            Cmd::Visible { on } => {
                self.visible = on;
                self.last = Default::default();
                done()
            }
        }
    }

    async fn hub(&mut self, id: u64, server: String, request: Request, w: Wait) -> Result<Option<Value>> {
        ensure!(self.state.power, "ligue a VPN para usar este servidor");
        self.waits.insert(id, w);
        self.engine.send(ToEngine::Hub { id, server, request }).await?;
        Ok(None)
    }

    /// A derivação leva cerca de meio segundo e muita memória; roda à parte.
    fn derive(
        &self,
        id: u64,
        name: String,
        password: String,
        create: bool,
        out: &mpsc::UnboundedSender<Derived>,
    ) -> Result<Option<Value>> {
        let out = out.clone();
        tokio::task::spawn_blocking(move || {
            let secret = derive(&name, &password, create);
            let _ = out.send((id, name.trim().into(), create, secret));
        });
        Ok(None)
    }

    // ---- servidor neste aparelho

    #[cfg(not(target_os = "ios"))]
    async fn start_host(&mut self) {
        let error = self.host_error.clone();
        *error.lock().unwrap() = None;
        let setup = || -> Result<_> {
            let dir = Config::dir()?.join("servidor");
            malha_server::add_admin(&dir, &self.config.my_id(), &self.config.name)?;
            let data = malha_server::Data(dir.clone());
            let set = data.load()?.settings;
            let cfg = malha_core::hub::ServerCfg {
                id: data.server_key()?.public().to_string(),
                addrs: vec![format!("127.0.0.1:{}", set.port)],
                ..Default::default()
            };
            Ok((dir, set.name, cfg))
        };
        let (dir, name, cfg) = match setup() {
            Ok(x) => x,
            Err(e) => return *error.lock().unwrap() = Some(format!("{e:#}")),
        };
        self.config.remove_server(&cfg.id);
        self.config.add_server(&name, cfg);
        self.push_servers().await;
        self.host = Some(tokio::spawn(async move {
            loop {
                match malha_server::Server::start(&dir).await {
                    Ok(s) => {
                        *error.lock().unwrap() = None;
                        s.restart_requested().await;
                        s.stop().await;
                    }
                    Err(e) => {
                        *error.lock().unwrap() = Some(format!("{e:#}"));
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                }
            }
        }));
    }

    #[cfg(not(target_os = "ios"))]
    async fn stop_host(&mut self) {
        if let Some(h) = self.host.take() {
            h.abort();
            // Esperar garante as portas livres para a próxima vez.
            let _ = h.await;
        }
    }
}

/// Segredo de uma rede a partir do nome e da senha.
pub fn derive(name: &str, password: &str, create: bool) -> Result<NetSecret> {
    let name = name.trim();
    ensure!(!name.is_empty(), "preencha o nome");
    let min = if create { MIN_NEW_PASSWORD } else { MIN_PASSWORD };
    ensure!(password.chars().count() >= min, "a senha precisa de pelo menos {min} caracteres");
    NetSecret::derive(name, password).map_err(|e| anyhow!("{e}"))
}

/// QR Code como linhas de `0` e `1`.
fn qr(text: &str) -> Result<Vec<String>> {
    let code = qrcode::QrCode::new(text.as_bytes()).context("texto grande demais para um QR Code")?;
    let bits: Vec<char> = code.to_colors().iter()
        .map(|c| if *c == qrcode::Color::Dark { '1' } else { '0' }).collect();
    Ok(bits.chunks(code.width()).map(|r| r.iter().collect()).collect())
}

/// Procura um convite numa imagem da câmera em tons de cinza. Só devolve convites da
/// Malha: outro QR Code não abre nada.
pub fn scan(width: usize, height: usize, stride: usize, luma: &[u8]) -> Option<String> {
    if width == 0 || height == 0 || stride < width || luma.len() < stride * (height - 1) + width {
        return None;
    }
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(width, height, |x, y| luma[y * stride + x]);
    img.detect_grids().iter()
        .filter_map(|g| Some(g.decode().ok()?.1))
        .find(|t| Token::parse(t).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_reads_our_codes_and_nothing_else() {
        let id = malha_core::secret_key(&"07".repeat(32)).unwrap().public();
        let t = Token { server: id, secret: [9; 16], addrs: vec!["vpn.exemplo.com:7878".into()], relay: None };
        let shot = |text: &str| {
            let q = qr(text).unwrap();
            let (n, k, stride) = (q.len() + 8, 5, 1000);
            let mut img = vec![230u8; stride * n * k];
            for (y, row) in q.iter().enumerate() {
                for (x, c) in row.bytes().enumerate().filter(|c| c.1 == b'1') {
                    let _ = c;
                    for i in 0..k * k {
                        img[((y + 4) * k + i / k) * stride + (x + 4) * k + i % k] = 25;
                    }
                }
            }
            scan(n * k, n * k, stride, &img)
        };
        assert_eq!(shot(&t.link()), Some(t.link()));
        assert_eq!(shot("https://exemplo.com/outra-coisa"), None);
        assert_eq!(scan(100, 100, 100, &[0; 10]), None);
    }

    /// Os pedidos como as telas em Kotlin e Swift os escrevem.
    #[test]
    fn the_screens_and_the_core_agree() {
        let hub = [
            json!("Status"), json!("Users"), json!("Events"), json!("Networks"), json!("Settings"),
            json!("Export"), json!("Restart"),
            json!({ "Import": "{}" }), json!({ "ServerPassword": null }), json!({ "ServerPassword": "x" }),
            json!({ "User": { "id": "a", "action": { "Admin": true } } }),
            json!({ "User": { "id": "a", "action": { "Ban": false } } }),
            json!({ "User": { "id": "a", "action": "Remove" } }),
            json!({ "Edit": { "network": "n", "name": "a", "description": "", "invite_role": "Admin", "max_members": 9 } }),
            json!({ "Delete": { "network": "n" } }), json!({ "Leave": { "network": "n" } }),
            json!({ "Invites": { "network": "n" } }), json!({ "Pending": { "network": "n" } }),
            json!({ "Bans": { "network": "n" } }),
            json!({ "InviteEdit": { "network": "n", "invite": "i", "ttl": 3600, "max_uses": null } }),
            json!({ "InviteRevoke": { "network": "n", "invite": null } }),
            json!({ "Decide": { "network": "n", "id": "a", "accept": true } }),
            json!({ "Member": { "network": "n", "id": "a", "action": "Kick" } }),
            json!({ "Member": { "network": "n", "id": "a", "action": "Unban" } }),
            json!({ "Member": { "network": "n", "id": "a", "action": { "Suspend": true } } }),
            json!({ "Member": { "network": "n", "id": "a", "action": { "Role": "Owner" } } }),
            json!({ "Member": { "network": "n", "id": "a", "action": { "Ip": "10.1.2.3" } } }),
        ].map(|r| json!({ "hub": { "server": "s", "request": r } }));
        let own = [
            json!({ "power": { "on": true } }), json!({ "network_change": null }),
            json!({ "visible": { "on": false } }), json!({ "tun": { "fd": 7 } }), json!({ "tun": { "fd": null } }),
            json!({ "chat": { "network": "n", "text": "oi" } }), json!({ "chat": { "peer": "p", "text": "oi" } }),
            json!({ "options": { "shield": true } }), json!({ "reset_theme": { "light": true } }),
            json!({ "add": { "name": "a", "secret": "00", "create": true } }),
            json!({ "theme": { "look": Look::default() } }), json!({ "import_theme": { "text": "" } }),
            json!({ "script": { "text": "", "on": false } }), json!({ "host": { "on": true } }),
            json!({ "radmin": { "on": true, "relay": false } }),
            json!({ "radmin_net": { "request": { "Join": { "name": "a", "password": "b" } } } }),
            json!({ "radmin_net": { "request": { "Leave": "n" } } }),
            json!({ "radmin_net": { "request": { "Kick": { "network": "n", "member": "m" } } } }),
            json!({ "close": { "tag": "n", "closed": true } }), json!({ "readmit": { "tag": "n" } }),
            json!({ "invite": { "server": "s", "network": "n", "validity": "7d", "max_uses": null,
                "password": "", "approval": false, "role": "Member" } }),
            json!({ "create_on": { "server": "s", "name": "a", "description": "", "subnet": "" } }),
            json!({ "add_server": { "address": "x", "password": "" } }),
            json!({ "redeem": { "link": "x", "password": null } }),
        ];
        for cmd in hub.iter().chain(&own) {
            let e = serde_json::from_value::<Envelope>(json!({ "id": 1, "do": cmd })).err();
            assert!(e.is_none(), "{cmd}: {e:?}");
        }
    }
}
