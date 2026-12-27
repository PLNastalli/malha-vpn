//! Servidores próprios: protocolo, convites e o lado do cliente.
//!
//! O servidor diz quem participa de cada rede, com que IP e onde encontrar cada
//! um. O tráfego não passa por ele, a não ser cifrado, quando ele é o relay.

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use data_encoding::BASE64URL_NOPAD;
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayUrl,
    address_lookup::memory::MemoryLookup,
    endpoint::Connection,
};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Notify, watch},
    time::{sleep, timeout},
};

use crate::{
    ipc::{self, Book, NetCfg},
    net,
};

pub const ALPN: &[u8] = b"malha-server/1";
pub const PROTOCOL: u32 = 1;
pub const DEFAULT_PORT: u16 = 7878;
pub const MAX_REQUEST: usize = 256 * 1024;
/// Respostas levam a lista de membros e a cópia de segurança.
pub const MAX_REPLY: usize = 32 << 20;
pub const SCHEME: &str = "malhavpn";

#[derive(
    Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
pub enum Role {
    #[default]
    Member,
    Admin,
    Owner,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ServerInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Aceita qualquer pessoa, sem convite nem senha.
    pub public: bool,
    /// Onde os membros encontram o relay deste servidor.
    pub relay: Option<String>,
    /// Endereços para os convites: `host:porta`.
    pub addrs: Vec<String>,
    /// Início dos links de convite na web, se houver.
    pub web: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MemberView {
    pub id: String,
    pub name: String,
    pub ip: Ipv4Addr,
    pub role: Role,
    pub online: bool,
    pub suspended: bool,
    pub joined: u64,
    /// Convite usado; só os administradores recebem.
    pub invite: Option<String>,
    pub relays: Vec<String>,
    pub addrs: Vec<SocketAddr>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct NetworkView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub secret: String,
    pub ip: Ipv4Addr,
    pub subnet: Ipv4Addr,
    pub prefix: u8,
    pub role: Role,
    /// Menor papel que pode criar convites.
    pub invite_role: Role,
    pub max_members: u32,
    pub pending: u32,
    pub members: Vec<MemberView>,
}

/// O segredo da rede nunca aparece em registros.
impl std::fmt::Debug for NetworkView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NetworkView({}, {} membros)", self.id, self.members.len())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Snapshot {
    pub info: ServerInfo,
    pub admin: bool,
    pub can_create: bool,
    pub networks: Vec<NetworkView>,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct InviteSpec {
    /// Segundos a partir de agora; vazio não expira.
    pub ttl: Option<u64>,
    pub max_uses: Option<u32>,
    pub password: Option<String>,
    pub approval: bool,
    pub role: Role,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub enum InviteState {
    Active,
    Expired,
    Exhausted,
    Revoked,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct InviteView {
    pub id: String,
    pub creator: String,
    pub creator_name: String,
    pub created: u64,
    pub expires: Option<u64>,
    pub uses: u32,
    pub max_uses: Option<u32>,
    pub password: bool,
    pub approval: bool,
    pub role: Role,
    pub state: InviteState,
    /// Quem entrou por ele; só para administradores.
    pub joined: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Preview {
    pub server: ServerInfo,
    pub network: String,
    pub description: String,
    pub members: u32,
    pub online: u32,
    pub password: bool,
    pub approval: bool,
    pub role: Role,
    pub expires: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum MemberAction {
    Kick,
    Ban,
    Unban,
    Suspend(bool),
    Role(Role),
    Ip(Ipv4Addr),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum UserAction {
    Admin(bool),
    Ban(bool),
    Remove,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Banned {
    pub id: String,
    pub name: String,
    pub at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UserView {
    pub id: String,
    pub name: String,
    pub admin: bool,
    pub banned: bool,
    pub online: bool,
    pub networks: u32,
    pub seen: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub name: String,
    pub description: String,
    pub public: bool,
    /// Só administradores do servidor criam redes.
    pub admins_create: bool,
    /// Nomes ou IPs públicos com que os outros chegam aqui, com porta.
    pub addrs: Vec<String>,
    /// Endereço público do relay. Vazio usa o primeiro de `addrs`.
    pub relay: Option<String>,
    /// Início dos links web, como `https://vpn.exemplo.com`.
    pub web: Option<String>,
    pub max_users: u32,
    pub max_networks: u32,
    /// Limite por membro no relay, em KB/s; 0 não limita. Vale ao reiniciar.
    pub relay_kbps: u32,
    /// O relay atende qualquer dispositivo, para servir de apoio a outros servidores.
    pub relay_open: bool,
    /// Portas: servidor (UDP), relay e página de convites (TCP). Zero desliga
    /// as duas últimas. Valem ao reiniciar.
    pub port: u16,
    pub relay_port: u16,
    pub web_port: u16,
    /// Relay de apoio para um servidor sem porta aberta (CGNAT): a URL de um
    /// relay, ou `publico` para os relays do projeto iroh.
    pub aux_relay: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            name: "Servidor Malha".into(),
            description: String::new(),
            public: false,
            admins_create: true,
            addrs: vec![],
            relay: None,
            web: None,
            max_users: 1000,
            max_networks: 200,
            relay_kbps: 0,
            relay_open: false,
            port: DEFAULT_PORT,
            relay_port: 7879,
            web_port: 7880,
            aux_relay: None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Status {
    pub version: String,
    pub uptime: u64,
    pub cpu: f32,
    pub memory: u64,
    /// Bytes retransmitidos pelo relay.
    pub relay_rx: u64,
    pub relay_tx: u64,
    pub relay_clients: u64,
    pub online: u32,
    pub users: u32,
    pub networks: u32,
    pub direct: u32,
    pub relayed: u32,
    /// Médias do que os membros medem entre si.
    pub rtt_ms: u32,
    pub loss: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AdminEvent {
    pub at: u64,
    pub actor: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct LinkReport {
    pub direct: u32,
    pub relayed: u32,
    pub rtt_ms: u32,
    pub loss: f32,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum Request {
    /// Primeiro pedido de cada conexão, exceto para ver ou usar um convite.
    Hello { protocol: u32, name: String, password: Option<String> },
    /// O servidor responde um `Snapshot` a cada mudança, no mesmo fluxo.
    Watch,
    Report { relays: Vec<String>, addrs: Vec<SocketAddr>, links: LinkReport },
    Create { name: String, description: String, subnet: Option<(Ipv4Addr, u8)> },
    Edit { network: String, name: String, description: String, invite_role: Role, max_members: u32 },
    Delete { network: String },
    Leave { network: String },
    Member { network: String, id: String, action: MemberAction },
    Bans { network: String },
    Pending { network: String },
    Decide { network: String, id: String, accept: bool },
    InviteCreate { network: String, spec: InviteSpec },
    Invites { network: String },
    InviteEdit { network: String, invite: String, ttl: Option<u64>, max_uses: Option<u32> },
    /// Sem `invite`, revoga todos.
    InviteRevoke { network: String, invite: Option<String> },
    Preview { secret: String },
    Redeem { secret: String, password: Option<String>, name: String },
    Status,
    Users,
    User { id: String, action: UserAction },
    Settings,
    SetSettings(Settings),
    Events,
    /// Cópia completa. Contém os segredos das redes, mas não a chave do servidor.
    Export,
    Import(String),
    /// Todas as redes, para quem administra o servidor; sem os segredos.
    Networks,
    /// Senha para entrar no servidor sem convite; vazia, tira.
    ServerPassword(Option<String>),
    Restart,
}

/// Senhas, segredos e cópias não podem ir parar em registros.
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Request(..)")
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub enum Reply {
    Ok,
    Error(String),
    Snapshot(Snapshot),
    Network(String),
    /// Identificador e link do convite novo. O link só aparece esta vez.
    Invite { id: String, token: String },
    Invites(Vec<InviteView>),
    Preview(Preview),
    /// `pending`: falta um administrador aprovar.
    Joined { network: String, pending: bool },
    Bans(Vec<Banned>),
    Status(Status),
    Users(Vec<UserView>),
    Settings(Settings),
    Events(Vec<AdminEvent>),
    Export(String),
    Networks(Vec<NetworkView>),
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Error(e) => write!(f, "Error({e})"),
            Self::Ok => f.write_str("Ok"),
            _ => f.write_str("Reply(..)"),
        }
    }
}

// ---- convites

/// O que vai no link: identidade do servidor, onde achá-lo e um segredo de uso
/// restrito. Nenhuma senha ou chave de rede.
#[derive(Clone, PartialEq)]
pub struct Token {
    pub server: EndpointId,
    pub secret: [u8; 16],
    pub addrs: Vec<String>,
    pub relay: Option<String>,
}

impl Token {
    pub fn encode(&self) -> String {
        let mut b = vec![1];
        b.extend(self.server.as_bytes());
        b.extend(self.secret);
        let mut text = self.addrs.join(",");
        if let Some(r) = &self.relay {
            text = format!("{text}|{r}");
        }
        b.extend(text.as_bytes());
        BASE64URL_NOPAD.encode(&b)
    }

    /// Aceita o token puro, `malhavpn://join/...` ou `https://.../join/...`.
    pub fn parse(text: &str) -> Result<Self> {
        let t = text.trim();
        ensure!(t.len() <= 2048, "convite inválido");
        let t = t.rsplit_once("join/").map_or(t, |x| x.1);
        let t = t.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/');
        let b = BASE64URL_NOPAD.decode(t.as_bytes()).map_err(|_| anyhow!("convite inválido"))?;
        ensure!(b.len() >= 49, "convite inválido");
        ensure!(b[0] == 1, "este convite precisa de uma versão mais nova da Malha");
        let server = EndpointId::from_bytes(b[1..33].try_into()?).context("convite inválido")?;
        let text = std::str::from_utf8(&b[49..]).context("convite inválido")?;
        let (addrs, relay) = text.split_once('|').map_or((text, None), |(a, r)| (a, Some(r)));
        Ok(Self {
            server,
            secret: b[33..49].try_into()?,
            addrs: addrs.split(',').filter(|a| !a.is_empty()).take(8).map(Into::into).collect(),
            relay: relay.map(Into::into),
        })
    }

    pub fn link(&self) -> String {
        format!("{SCHEME}://join/{}", self.encode())
    }

    pub fn secret_hex(&self) -> String {
        data_encoding::HEXLOWER.encode(&self.secret)
    }

    pub fn server_cfg(&self) -> ServerCfg {
        ServerCfg {
            id: self.server.to_string(),
            addrs: self.addrs.clone(),
            relay: self.relay.clone(),
            password: None,
        }
    }
}

// ---- cliente

/// Um servidor salvo. O endereço pode mudar; a identidade, não.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ServerCfg {
    pub id: String,
    pub addrs: Vec<String>,
    #[serde(default)]
    pub relay: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

impl std::fmt::Debug for ServerCfg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ServerCfg({})", self.id)
    }
}

impl ServerCfg {
    async fn resolve(&self) -> Result<EndpointAddr> {
        let mut addr = EndpointAddr::new(self.id.parse().context("identidade do servidor inválida")?);
        for a in &self.addrs {
            let a = if a.parse::<SocketAddr>().is_ok() || a.rsplit_once(':').is_some_and(|x| x.1.parse::<u16>().is_ok()) {
                a.clone()
            } else {
                format!("{a}:{DEFAULT_PORT}")
            };
            if let Ok(Ok(list)) = timeout(Duration::from_secs(5), tokio::net::lookup_host(a)).await {
                for ip in list {
                    addr = addr.with_ip_addr(ip);
                }
            }
        }
        if let Some(r) = self.relay.as_ref().and_then(|r| r.parse::<RelayUrl>().ok()) {
            addr = addr.with_relay_url(r);
        }
        ensure!(!addr.is_empty(), "endereço do servidor não encontrado");
        Ok(addr)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ServerView {
    pub id: String,
    pub online: bool,
    pub error: Option<String>,
    pub snapshot: Snapshot,
}

async fn ask(conn: &Connection, r: &Request) -> Result<Reply> {
    let work = async {
        let (mut tx, mut rx) = conn.open_bi().await?;
        ipc::send(&mut tx, r).await?;
        tx.finish()?;
        anyhow::Ok(ipc::recv(&mut rx, MAX_REPLY).await?)
    };
    match timeout(Duration::from_secs(20), work).await.context("o servidor não respondeu")?? {
        Reply::Error(e) => bail!(e),
        r => Ok(r),
    }
}

/// Conecta e confere a identidade: o TLS só fecha com a chave que está em `cfg.id`.
async fn connect(ep: &Endpoint, cfg: &ServerCfg) -> Result<Connection> {
    let addr = cfg.resolve().await?;
    if let Some(r) = addr.relay_urls().next() {
        add_relay(ep, r).await;
    }
    timeout(Duration::from_secs(20), ep.connect(addr, ALPN)).await
        .context("o servidor não respondeu")?.context("não foi possível conectar ao servidor")
}

async fn add_relay(ep: &Endpoint, url: &RelayUrl) {
    // Sem QUIC à parte: quem conta o endereço público é o próprio servidor.
    ep.insert_relay(url.clone(), Arc::new(iroh::RelayConfig::new(url.clone(), None))).await;
}

/// Um pedido avulso, para ver ou usar um convite de um servidor ainda não salvo.
pub async fn once(ep: &Endpoint, cfg: &ServerCfg, r: &Request) -> Result<Reply> {
    let conn = connect(ep, cfg).await?;
    let reply = ask(&conn, r).await;
    conn.close(0u32.into(), b"fim");
    reply
}

struct Inner {
    ep: Endpoint,
    cfg: ServerCfg,
    lookup: MemoryLookup,
    name: Mutex<String>,
    links: Mutex<LinkReport>,
    conn: Mutex<Option<Connection>>,
    view: watch::Sender<ServerView>,
    kick: Notify,
}

/// Ligação permanente com um servidor. Encerra ao ser descartada.
pub struct Hub {
    inner: Arc<Inner>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.task.abort();
        if let Some(c) = self.inner.conn.lock().unwrap().take() {
            c.close(0u32.into(), b"fim");
        }
    }
}

impl Hub {
    pub fn start(ep: Endpoint, cfg: ServerCfg, lookup: MemoryLookup, name: &str) -> Self {
        let view = ServerView { id: cfg.id.clone(), ..Default::default() };
        let inner = Arc::new(Inner {
            ep,
            cfg,
            lookup,
            name: Mutex::new(name.into()),
            links: Default::default(),
            conn: Default::default(),
            view: watch::Sender::new(view),
            kick: Notify::new(),
        });
        Self { task: tokio::spawn(run(inner.clone())), inner }
    }

    pub fn cfg(&self) -> &ServerCfg {
        &self.inner.cfg
    }

    pub fn view(&self) -> ServerView {
        self.inner.view.borrow().clone()
    }

    pub fn watch(&self) -> watch::Receiver<ServerView> {
        self.inner.view.subscribe()
    }

    pub fn set_name(&self, name: &str) {
        *self.inner.name.lock().unwrap() = name.into();
        // O nome vai no Hello: reconecta.
        if let Some(c) = &*self.inner.conn.lock().unwrap() {
            c.close(0u32.into(), b"nome");
        }
    }

    pub fn set_links(&self, l: LinkReport) {
        *self.inner.links.lock().unwrap() = l;
    }

    /// Fica pronta mesmo que o `Hub` seja descartado no meio.
    pub fn call(&self, r: Request) -> impl Future<Output = Result<Reply>> + Send + use<> {
        let conn = self.inner.conn.lock().unwrap().clone();
        async move { ask(&conn.context("sem conexão com o servidor")?, &r).await }
    }

    /// Redes prontas para o motor.
    pub fn networks(&self) -> Vec<NetCfg> {
        let me = self.inner.ep.id().to_string();
        let networks = &self.inner.view.borrow().snapshot.networks;
        networks.iter().map(|n| n.cfg(&me)).collect()
    }

    /// Tenta de novo agora, sem esperar o intervalo.
    pub fn retry(&self) {
        self.inner.kick.notify_one();
    }
}

impl NetworkView {
    pub fn cfg(&self, me: &str) -> NetCfg {
        let others = || self.members.iter().filter(|m| m.id != me && !m.suspended);
        NetCfg {
            secret: self.secret.clone(),
            // Só tenta quem está no ar; os outros nos procuram quando voltarem.
            members: others().filter(|m| m.online).map(|m| m.id.clone()).collect(),
            policy: None,
            book: Some(Book {
                ip: self.ip,
                prefix: self.prefix,
                // Um IP fora da faixa não tem o que fazer aqui.
                members: others().filter(|m| net::overlap((m.ip, 32), (self.ip, self.prefix)))
                    .map(|m| (m.id.clone(), m.ip)).collect(),
            }),
        }
    }
}

async fn run(s: Arc<Inner>) {
    let mut fails = 0u32;
    loop {
        let started = tokio::time::Instant::now();
        let error = match session(&s).await {
            Ok(()) => "a conexão com o servidor caiu".to_string(),
            Err(e) => format!("{e:#}"),
        };
        *s.conn.lock().unwrap() = None;
        // As redes continuam: os membros já conectados não dependem do servidor.
        s.view.send_modify(|v| (v.online, v.error) = (false, Some(error)));
        fails = if started.elapsed().as_secs() > 60 { 0 } else { fails + 1 };
        let mut noise = [0; 2];
        let _ = getrandom::fill(&mut noise);
        // Espera variada, para todos não voltarem juntos quando o servidor reinicia.
        let wait = (1000u64 << fails.min(5)) + u16::from_le_bytes(noise) as u64 % 1000;
        tokio::select! {
            _ = sleep(Duration::from_millis(wait)) => {}
            _ = s.kick.notified() => {}
        }
    }
}

async fn session(s: &Arc<Inner>) -> Result<()> {
    let conn = connect(&s.ep, &s.cfg).await?;
    let name = s.name.lock().unwrap().clone();
    let hello = Request::Hello { protocol: PROTOCOL, name, password: s.cfg.password.clone() };
    ask(&conn, &hello).await?;
    let (mut tx, mut rx) = conn.open_bi().await?;
    ipc::send(&mut tx, &Request::Watch).await?;
    tx.finish()?;
    *s.conn.lock().unwrap() = Some(conn.clone());
    let watch = async {
        loop {
            match ipc::recv(&mut rx, MAX_REPLY).await? {
                Reply::Snapshot(snap) => {
                    learn(s, &snap).await;
                    s.view.send_modify(|v| {
                        (v.online, v.error) = (true, None);
                        v.snapshot = snap;
                    });
                }
                Reply::Error(e) => bail!(e),
                _ => bail!("resposta inesperada"),
            }
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };
    let report = async {
        let mut last = None;
        loop {
            let a = s.ep.addr();
            let now = (
                a.relay_urls().map(|r| r.to_string()).collect::<Vec<_>>(),
                a.ip_addrs().copied().collect::<Vec<_>>(),
                s.links.lock().unwrap().clone(),
            );
            if last.as_ref() != Some(&now) {
                let (relays, addrs, links) = now.clone();
                ask(&conn, &Request::Report { relays, addrs, links }).await?;
                last = Some(now);
            }
            sleep(Duration::from_secs(5)).await;
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };
    tokio::select! {
        r = watch => r,
        r = report => r,
        e = conn.closed() => Err(e.into()),
    }
}

/// Ensina ao motor onde encontrar os membros, sem DNS nem DHT.
async fn learn(s: &Inner, snap: &Snapshot) {
    if let Some(r) = snap.info.relay.as_ref().and_then(|r| r.parse().ok()) {
        add_relay(&s.ep, &r).await;
    }
    let me = s.ep.id();
    for m in snap.networks.iter().flat_map(|n| &n.members).filter(|m| m.online) {
        let Ok(id) = m.id.parse::<EndpointId>() else { continue };
        if id == me {
            continue;
        }
        let mut a = EndpointAddr::new(id);
        for r in m.relays.iter().take(4).filter_map(|r| r.parse().ok()) {
            a = a.with_relay_url(r);
        }
        for ip in m.addrs.iter().take(16) {
            a = a.with_ip_addr(*ip);
        }
        s.lookup.set_endpoint_info(a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_survive_every_kind_of_link() {
        let t = Token {
            server: iroh::SecretKey::from_bytes(&[3; 32]).public(),
            secret: [9; 16],
            addrs: vec!["vpn.exemplo.com:7878".into(), "[2001:db8::1]:7878".into()],
            relay: Some("https://vpn.exemplo.com/".into()),
        };
        let raw = t.encode();
        for text in [
            raw.clone(),
            t.link(),
            format!(" https://vpn.exemplo.com/join/{raw}?x=1 \n"),
            format!("malhavpn://join/{raw}/"),
        ] {
            assert!(Token::parse(&text).unwrap() == t, "{text}");
        }
        for bad in ["", "malhavpn://join/", "abc", "malhavpn://join/!!", &raw[..40], &"A".repeat(5000)] {
            assert!(Token::parse(bad).is_err(), "{bad}");
        }
    }
}
