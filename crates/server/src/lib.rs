//! Servidor da Malha: coordena redes, valida convites e retransmite tráfego cifrado.

pub mod cli;
pub mod service;
pub mod state;
mod web;

use std::{
    collections::HashMap,
    fs,
    io::Write,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use argon2::{
    Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier,
    password_hash::SaltString,
};
use iroh::{
    Endpoint, EndpointId, RelayMode, SecretKey, TransportAddr,
    endpoint::{Connection, IncomingAddr, SendStream, presets},
};
use iroh_relay::server::{Access, AccessControl, ClientRequest, RelayConfig, ServerConfig};
use malha_core::{
    gate::{Gate, Pass},
    hub::{
        ALPN, LinkReport, MAX_REPLY, MAX_REQUEST, MemberView, NetworkView, PROTOCOL, Preview,
        Reply, Request, Role, ServerInfo, Settings, Snapshot, Status, Token, UserView,
    },
    ipc,
};
use tokio::{
    sync::{Semaphore, watch},
    task::JoinSet,
    time::{sleep, timeout},
};

use crate::state::State;

const MAX_CONNECTIONS: usize = 4096;
const MAX_STREAMS: usize = 16;
/// Conexões ainda sem apresentação, por endereço e somando as que vêm por relay.
const MAX_STRANGERS: usize = 32;
const MAX_RELAYED_STRANGERS: usize = 512;
/// Um dispositivo só precisa de uma; sobra para trocas de rede.
const MAX_PER_DEVICE: usize = 8;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Grava por inteiro ou não grava, e só o dono do processo lê.
pub fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp).with_context(|| format!("não foi possível gravar em {}", tmp.display()))?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn load_key(path: &Path) -> Result<SecretKey> {
    if let Ok(b) = fs::read(path) {
        let b: [u8; 32] = b.try_into().map_err(|_| anyhow!("chave estragada: {}", path.display()))?;
        return Ok(SecretKey::from_bytes(&b));
    }
    let mut b = [0; 32];
    getrandom::fill(&mut b).map_err(|e| anyhow!("{e}"))?;
    write_private(path, &b)?;
    Ok(SecretKey::from_bytes(&b))
}

/// Pasta de dados: `estado.json`, `servidor.key` e `admin.key`.
#[derive(Clone)]
pub struct Data(pub PathBuf);

impl Data {
    pub fn load(&self) -> Result<State> {
        fs::create_dir_all(&self.0)
            .with_context(|| format!("não foi possível criar {}", self.0.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
        }
        let path = self.0.join("estado.json");
        let mut s: State = match fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b)
                .with_context(|| format!("arquivo estragado: {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e).with_context(|| format!("não foi possível ler {}", path.display())),
        };
        // A linha de comando desta máquina administra o servidor com chave própria.
        let admin = s.users.entry(self.admin_key()?.public().to_string()).or_default();
        (admin.admin, admin.banned) = (true, false);
        if admin.name.is_empty() {
            admin.name = "linha de comando".into();
        }
        self.save(&s)?;
        Ok(s)
    }

    pub fn save(&self, s: &State) -> Result<()> {
        write_private(&self.0.join("estado.json"), &serde_json::to_vec(s)?)
    }

    pub fn server_key(&self) -> Result<SecretKey> {
        load_key(&self.0.join("servidor.key"))
    }

    pub fn admin_key(&self) -> Result<SecretKey> {
        load_key(&self.0.join("admin.key"))
    }
}

#[derive(Default)]
struct Live {
    conns: Vec<Connection>,
    relays: Vec<String>,
    addrs: Vec<SocketAddr>,
    links: LinkReport,
}

struct Shared {
    data: Data,
    ep: Endpoint,
    state: Mutex<State>,
    live: Mutex<HashMap<String, Live>>,
    /// Como este processo alcança o próprio relay; não serve para os outros.
    own_relay: String,
    /// Sobe a cada mudança; acorda quem acompanha.
    revision: watch::Sender<u64>,
    restart: watch::Sender<bool>,
    limits: Mutex<HashMap<String, (Instant, u32)>>,
    /// Conferir senha gasta memória de propósito; poucas por vez.
    hashing: Semaphore,
    relay: Mutex<Option<Arc<iroh_relay::server::RelayMetrics>>>,
    /// Quem está ligado ao relay agora, para tirar os banidos.
    relay_service: Mutex<Option<iroh_relay::server::http_server::RelayService>>,
    relay_clients: Arc<AtomicU64>,
    system: Mutex<sysinfo::System>,
    started: Instant,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Shared")
    }
}

/// O relay só atende quem este servidor conhece.
#[derive(Debug)]
struct Members(Arc<Shared>);

impl AccessControl for Members {
    async fn on_connect(&self, r: &ClientRequest) -> Access {
        let id = r.endpoint_id().to_string();
        let ok = r.endpoint_id() == self.0.ep.id() || {
            let s = self.0.state.lock().unwrap();
            s.users.get(&id).map_or(s.settings.relay_open, |u| !u.banned)
        };
        if ok {
            self.0.relay_clients.fetch_add(1, Relaxed);
            Access::Allow
        } else {
            Access::Deny { reason: Some("só membros usam este relay".into()) }
        }
    }

    fn on_disconnect(&self, _: EndpointId, _: iroh_relay::server::ConnectionId) {
        self.0.relay_clients.fetch_sub(1, Relaxed);
    }
}

pub struct Server {
    s: Arc<Shared>,
    tasks: JoinSet<()>,
    relay: Option<iroh_relay::server::Server>,
}

impl Server {
    pub async fn start(dir: &Path) -> Result<Self> {
        let data = Data(dir.to_path_buf());
        let state = data.load()?;
        let set = state.settings.clone();
        let mut b = Endpoint::builder(presets::Minimal).secret_key(data.server_key()?)
            .alpns(vec![ALPN.to_vec()]).clear_ip_transports()
            .bind_addr(SocketAddr::from((Ipv4Addr::UNSPECIFIED, set.port)))?;
        // Sem IPv6 na máquina, segue só com IPv4.
        if std::net::UdpSocket::bind((Ipv6Addr::LOCALHOST, 0)).is_ok() {
            b = b.bind_addr(SocketAddr::from((Ipv6Addr::UNSPECIFIED, set.port)))?;
        }
        b = b.relay_mode(match set.aux_relay.as_deref() {
            // O próprio relay também leva até o servidor quem não consegue usar UDP.
            None | Some("") if set.relay_port != 0 => {
                let url: iroh::RelayUrl = format!("http://127.0.0.1:{}", set.relay_port).parse()?;
                RelayMode::Custom(iroh::RelayConfig::new(url, None).into())
            }
            None | Some("") => RelayMode::Disabled,
            Some("publico") => RelayMode::Default,
            Some(url) => {
                let url: iroh::RelayUrl = url.parse().context("relay de apoio inválido")?;
                RelayMode::Custom(iroh::RelayConfig::new(url, None).into())
            }
        });
        let ep = b.bind().await
            .with_context(|| format!("não foi possível usar a porta UDP {}", set.port))?;
        let s = Arc::new(Shared {
            data,
            ep,
            state: Mutex::new(state),
            live: Default::default(),
            own_relay: format!("http://127.0.0.1:{}", set.relay_port),
            revision: watch::Sender::new(0),
            restart: watch::Sender::new(false),
            limits: Default::default(),
            hashing: Semaphore::new(2),
            relay: Default::default(),
            relay_service: Default::default(),
            relay_clients: Default::default(),
            system: Default::default(),
            started: Instant::now(),
        });
        let mut relay = None;
        if set.relay_port != 0 {
            let addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, set.relay_port));
            let mut cfg = RelayConfig::new(addr);
            cfg.access = Arc::new(Members(s.clone()));
            if let Some(n) = std::num::NonZeroU32::new(set.relay_kbps.saturating_mul(1024)) {
                cfg.limits.client_rx = Some(iroh_relay::server::ClientRateLimit::new(n));
            }
            let mut c = ServerConfig::default();
            c.relay = Some(cfg);
            let r = iroh_relay::server::Server::spawn(c).await
                .with_context(|| format!("não foi possível abrir o relay na porta TCP {}", set.relay_port))?;
            *s.relay.lock().unwrap() = Some(Arc::new(r.metrics().clone()));
            *s.relay_service.lock().unwrap() = r.relay_service().cloned();
            relay = Some(r);
        }
        let mut tasks = JoinSet::new();
        tasks.spawn(accept(s.clone()));
        // Convites vencem sozinhos; quem está com o painel aberto precisa ver.
        let t = s.clone();
        tasks.spawn(async move {
            loop {
                sleep(Duration::from_secs(60)).await;
                let mut l = t.limits.lock().unwrap();
                l.retain(|_, x| x.0.elapsed() < Duration::from_secs(60));
            }
        });
        if set.web_port != 0 {
            let l = tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, set.web_port)).await
                .with_context(|| format!("não foi possível abrir a página na porta TCP {}", set.web_port))?;
            tasks.spawn(web::serve(l, set.name.clone()));
        }
        Ok(Self { s, tasks, relay })
    }

    pub fn info(&self) -> ServerInfo {
        self.s.info()
    }

    /// Endereço local, para testes e para a linha de comando.
    pub fn port(&self) -> u16 {
        self.s.ep.bound_sockets().iter().find(|a| a.is_ipv4()).map_or(0, |a| a.port())
    }

    /// Termina quando alguém pede para reiniciar.
    pub async fn restart_requested(&self) {
        let _ = self.s.restart.subscribe().wait_for(|r| *r).await;
    }

    pub async fn stop(mut self) {
        let _ = timeout(Duration::from_secs(3), self.s.ep.close()).await;
        self.tasks.shutdown().await;
        // O relay aponta para nós e nós para ele: sem soltar, a porta ficaria presa.
        self.s.relay_service.lock().unwrap().take();
        if let Some(r) = self.relay.take() {
            let _ = timeout(Duration::from_secs(3), r.shutdown()).await;
        }
    }
}

impl Shared {
    /// O relay de apoio em uso, se houver.
    fn helper(&self) -> Option<String> {
        self.ep.addr().relay_urls().map(|r| r.to_string())
            .find(|r| r.trim_end_matches('/') != self.own_relay)
    }

    fn info(&self) -> ServerInfo {
        let set = self.state.lock().unwrap().settings.clone();
        let mut addrs = set.addrs.clone();
        if addrs.is_empty() {
            // Sem endereço configurado, vale o que o sistema mostra: serve na mesma casa.
            let mut all: Vec<_> = self.ep.addr().ip_addrs().copied().filter(|a| !virtual_ip(a.ip())).collect();
            all.sort_by_key(|a| a.is_ipv6());
            addrs = all.iter().take(4).map(|a| a.to_string()).collect();
        }
        let host = |a: &String| a.rsplit_once(':').map(|x| x.0.to_string());
        let relay = set.relay.clone().or_else(|| self.helper()).or_else(|| {
            let h = addrs.first().and_then(host).filter(|_| set.relay_port != 0)?;
            Some(format!("http://{h}:{}", set.relay_port))
        });
        ServerInfo {
            id: self.ep.id().to_string(),
            name: set.name,
            description: set.description,
            public: set.public,
            relay,
            addrs,
            web: set.web,
        }
    }

    /// Muda uma cópia, grava e só então troca: um disco cheio não deixa o servidor
    /// funcionando com algo que sumiria ao reiniciar.
    fn change<T>(&self, f: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let mut cur = self.state.lock().unwrap();
        let mut new = cur.clone();
        let r = f(&mut new)?;
        self.data.save(&new)?;
        let stays = |s: &State, id: &str| s.users.get(id).map_or(s.settings.relay_open, |u| !u.banned);
        let gone: Vec<String> =
            cur.users.keys().filter(|id| stays(&cur, id) && !stays(&new, id)).cloned().collect();
        *cur = new;
        drop(cur);
        self.revision.send_modify(|r| *r += 1);
        self.drop_banned();
        self.drop_from_relay(gone);
        Ok(r)
    }

    /// O relay só confere quem entra; quem já estava ligado precisa ser desligado.
    fn drop_from_relay(&self, gone: Vec<String>) {
        if let Some(r) = &*self.relay_service.lock().unwrap() {
            for id in gone.iter().filter_map(|id| id.parse().ok()) {
                r.clients().disconnect(id, None);
            }
        }
    }

    fn drop_banned(&self) {
        let state = self.state.lock().unwrap();
        for (id, l) in self.live.lock().unwrap().iter() {
            if state.users.get(id).is_none_or(|u| u.banned) {
                l.conns.iter().for_each(|c| c.close(3u32.into(), b"banido"));
            }
        }
    }

    /// Até `max` pedidos por minuto para cada chave.
    fn limit(&self, key: String, max: u32) -> Result<()> {
        let mut l = self.limits.lock().unwrap();
        // Memória limitada mesmo com muitas identidades inventadas.
        ensure!(l.len() < 50_000 || l.contains_key(&key), "muitas tentativas: espere um minuto");
        let e = l.entry(key).or_insert((Instant::now(), 0));
        if e.0.elapsed() >= Duration::from_secs(60) {
            *e = (Instant::now(), 0);
        }
        e.1 += 1;
        ensure!(e.1 <= max, "muitas tentativas: espere um minuto");
        Ok(())
    }

    async fn hash(&self, password: String) -> Result<String> {
        ensure!((4..=128).contains(&password.chars().count()), "a senha precisa ter de 4 a 128 caracteres");
        let _p = self.hashing.acquire().await?;
        tokio::task::spawn_blocking(move || {
            let mut salt = [0; 16];
            getrandom::fill(&mut salt).map_err(|e| anyhow!("{e}"))?;
            let salt = SaltString::encode_b64(&salt).map_err(|e| anyhow!("{e}"))?;
            Ok(argon().hash_password(password.as_bytes(), &salt).map_err(|e| anyhow!("{e}"))?.to_string())
        })
        .await?
    }

    async fn verify(&self, password: String, hash: String) -> Result<bool> {
        let _p = self.hashing.acquire().await?;
        Ok(tokio::task::spawn_blocking(move || {
            PasswordHash::new(&hash)
                .is_ok_and(|h| argon().verify_password(password.as_bytes(), &h).is_ok())
        })
        .await?)
    }

    fn members(&self, state: &State, n: &state::Network, admin: bool) -> Vec<MemberView> {
        let live = self.live.lock().unwrap();
        n.members.iter()
            .map(|(id, m)| {
                let l = live.get(id);
                MemberView {
                    id: id.clone(),
                    name: state.users.get(id).map_or_else(|| id.clone(), |u| u.name.clone()),
                    ip: m.ip,
                    role: m.role,
                    online: l.is_some() && !m.suspended,
                    suspended: m.suspended,
                    joined: m.joined,
                    invite: m.invite.clone().filter(|_| admin),
                    relays: l.map(|l| l.relays.clone()).unwrap_or_default(),
                    addrs: l.map(|l| l.addrs.clone()).unwrap_or_default(),
                }
            })
            .collect()
    }

    fn network(&self, state: &State, id: &str, n: &state::Network, me: Option<&state::Member>) -> NetworkView {
        let role = me.map_or(Role::Owner, |m| m.role);
        let admin = role >= Role::Admin;
        NetworkView {
            id: id.into(),
            name: n.name.clone(),
            description: n.description.clone(),
            secret: me.map(|_| n.secret.clone()).unwrap_or_default(),
            ip: me.map_or(Ipv4Addr::UNSPECIFIED, |m| m.ip),
            subnet: n.subnet,
            prefix: n.prefix,
            role,
            invite_role: n.invite_role,
            max_members: n.max_members,
            pending: if admin { n.pending.len() as u32 } else { 0 },
            members: self.members(state, n, admin),
        }
    }

    fn snapshot(&self, who: &str) -> Snapshot {
        let info = self.info();
        let state = self.state.lock().unwrap();
        let admin = state.is_admin(who);
        Snapshot {
            info,
            admin,
            can_create: admin || !state.settings.admins_create,
            networks: state.networks.iter()
                .filter_map(|(id, n)| Some((id, n, n.members.get(who).filter(|m| !m.suspended)?)))
                .map(|(id, n, m)| self.network(&state, id, n, Some(m)))
                .collect(),
        }
    }

    fn status(&self) -> Status {
        let (cpu, memory) = {
            let mut sys = self.system.lock().unwrap();
            let pid = sysinfo::Pid::from_u32(std::process::id());
            sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]));
            sys.process(pid).map_or((0., 0), |p| (p.cpu_usage(), p.memory()))
        };
        let (users, networks) = {
            let s = self.state.lock().unwrap();
            (s.users.len() as u32, s.networks.len() as u32)
        };
        let relay = self.relay.lock().unwrap().clone();
        let live = self.live.lock().unwrap();
        let links: Vec<_> = live.values().map(|l| &l.links).filter(|l| l.direct + l.relayed > 0).collect();
        let n = links.len().max(1) as f32;
        Status {
            version: env!("CARGO_PKG_VERSION").into(),
            uptime: self.started.elapsed().as_secs(),
            cpu,
            memory,
            relay_rx: relay.as_ref().map_or(0, |r| r.server.bytes_recv.get()),
            relay_tx: relay.as_ref().map_or(0, |r| r.server.bytes_sent.get()),
            relay_clients: self.relay_clients.load(Relaxed),
            online: live.len() as u32,
            users,
            networks,
            // Cada ligação é contada pelos dois lados.
            direct: links.iter().map(|l| l.direct).sum::<u32>().div_ceil(2),
            relayed: links.iter().map(|l| l.relayed).sum::<u32>().div_ceil(2),
            rtt_ms: (links.iter().map(|l| l.rtt_ms as f32).sum::<f32>() / n) as u32,
            // A soma de nada, em f32, é -0.
            loss: links.iter().map(|l| l.loss).sum::<f32>().max(0.) / n,
        }
    }
}

/// Adaptadores de VPN (Malha, Tailscale e Radmin): quem está de fora não chega por eles.
fn virtual_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let o = ip.octets();
            o[0] == 26 || (o[0] == 100 && (64..128).contains(&o[1])) || ip.is_link_local()
        }
        IpAddr::V6(ip) => ip.is_unicast_link_local(),
    }
}

fn argon() -> Argon2<'static> {
    let p = Params::new(19 * 1024, 2, 1, None).expect("parâmetros válidos");
    Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, p)
}

async fn accept(s: Arc<Shared>) {
    let mut tasks = JoinSet::new();
    let gate = Gate::default();
    loop {
        tokio::select! {
            inc = s.ep.accept() => {
                let Some(inc) = inc else { break };
                if tasks.len() >= MAX_CONNECTIONS {
                    inc.refuse();
                    continue;
                }
                let pass = match inc.remote_addr() {
                    IncomingAddr::Ip(a) => gate.enter(Some(a.ip()), MAX_STRANGERS),
                    _ => gate.enter(None, MAX_RELAYED_STRANGERS),
                };
                let Some(pass) = pass else {
                    inc.refuse();
                    continue;
                };
                let s = s.clone();
                tasks.spawn(async move {
                    let Ok(Ok(conn)) = timeout(Duration::from_secs(15), inc.into_future()).await else { return };
                    let id = conn.remote_id().to_string();
                    let r = serve(&s, &conn, &id, pass).await;
                    if let Err(e) = r {
                        tracing::debug!("conexão de {}: {e:#}", &id[..10]);
                    }
                    let mut live = s.live.lock().unwrap();
                    if let Some(l) = live.get_mut(&id) {
                        l.conns.retain(|c| c.stable_id() != conn.stable_id());
                        if l.conns.is_empty() {
                            live.remove(&id);
                            drop(live);
                            s.revision.send_modify(|r| *r += 1);
                        }
                    }
                });
            }
            Some(_) = tasks.join_next() => {}
        }
    }
}

/// De onde o outro lado fala agora; nada, se vem por um relay.
fn origin(conn: &Connection) -> Option<SocketAddr> {
    let paths = conn.paths();
    paths.iter().filter(|p| p.is_selected()).find_map(|p| match p.remote_addr() {
        TransportAddr::Ip(a) => Some(*a),
        _ => None,
    })
}

async fn serve(s: &Arc<Shared>, conn: &Connection, id: &str, pass: Pass) -> Result<()> {
    let mut streams = JoinSet::new();
    let mut pass = Some(pass);
    let mut known = false;
    loop {
        // Quem ainda não se apresentou não segura a conexão aberta.
        let wait = Duration::from_secs(if known { 86400 * 365 } else { 30 });
        let (mut tx, mut rx) = tokio::select! {
            r = timeout(wait, conn.accept_bi()) => r.context("ninguém se apresentou")??,
            Some(_) = streams.join_next() => continue,
        };
        ensure!(streams.len() < MAX_STREAMS, "pedidos demais ao mesmo tempo");
        let req: Request = timeout(Duration::from_secs(15), ipc::recv(&mut rx, request_size(s, id))).await??;
        if let Request::Hello { protocol, name, password } = req {
            let r = hello(s, id, origin(conn), protocol, &name, password).await;
            if r.is_ok() && !known {
                known = true;
                pass.take();
                {
                    let mut live = s.live.lock().unwrap();
                    let conns = &mut live.entry(id.into()).or_default().conns;
                    conns.push(conn.clone());
                    if conns.len() > MAX_PER_DEVICE {
                        conns.remove(0).close(4u32.into(), b"conexoes demais");
                    }
                }
                s.revision.send_modify(|r| *r += 1);
            }
            let reply = r.map_or_else(|e| Reply::Error(format!("{e:#}")), |_| Reply::Ok);
            send(&mut tx, &reply).await?;
            continue;
        }
        let (s, id, from) = (s.clone(), id.to_string(), origin(conn));
        streams.spawn(async move {
            if matches!(req, Request::Watch) && known {
                let _ = follow(&s, &id, &mut tx).await;
                return;
            }
            let r = handle(&s, &id, from, known, req).await;
            let reply = r.unwrap_or_else(|e| Reply::Error(format!("{e:#}")));
            let _ = send(&mut tx, &reply).await;
        });
    }
}

/// Só quem administra pode mandar algo grande: a restauração de uma cópia.
fn request_size(s: &Shared, id: &str) -> usize {
    if s.state.lock().unwrap().is_admin(id) { MAX_REPLY } else { MAX_REQUEST }
}

async fn send(tx: &mut SendStream, r: &Reply) -> Result<()> {
    timeout(Duration::from_secs(30), ipc::send(tx, r)).await??;
    tx.finish()?;
    Ok(())
}

async fn follow(s: &Shared, id: &str, tx: &mut SendStream) -> Result<()> {
    let mut rev = s.revision.subscribe();
    let mut last = None;
    loop {
        rev.borrow_and_update();
        let snap = s.snapshot(id);
        if last.as_ref() != Some(&snap) {
            timeout(Duration::from_secs(30), ipc::send(tx, &Reply::Snapshot(snap.clone()))).await??;
            last = Some(snap);
        }
        rev.changed().await?;
        // Junta mudanças seguidas num aviso só.
        sleep(Duration::from_millis(100)).await;
    }
}

fn guard(s: &Shared, id: &str, from: Option<SocketAddr>, what: &str) -> Result<()> {
    s.limit(format!("{what} {id}"), 20)?;
    // Identidades são de graça; o endereço, não. Em IPv6 vale o bloco /64.
    let ip = match from.map(|a| a.ip().to_canonical()) {
        Some(IpAddr::V6(ip)) => format!("{:?}", &ip.segments()[..4]),
        Some(ip) => ip.to_string(),
        None => return s.limit(format!("{what} relay"), 300),
    };
    s.limit(format!("{what} {ip}"), 60)
}

async fn hello(
    s: &Shared,
    id: &str,
    from: Option<SocketAddr>,
    protocol: u32,
    name: &str,
    password: Option<String>,
) -> Result<()> {
    ensure!(protocol == PROTOCOL, "atualize a Malha: a versão do protocolo é outra");
    guard(s, id, from, "hello")?;
    let hash = {
        let st = s.state.lock().unwrap();
        st.password.clone().filter(|_| !st.users.contains_key(id))
    };
    let ok = match (password, hash) {
        (Some(p), Some(h)) => {
            // Muitas identidades contra a mesma senha também contam juntas.
            s.limit("senha do servidor".into(), 30)?;
            s.verify(p, h).await?
        }
        _ => false,
    };
    s.change(|st| st.hello(id, name, ok, now()))
}

async fn handle(
    s: &Shared,
    id: &str,
    from: Option<SocketAddr>,
    known: bool,
    mut r: Request,
) -> Result<Reply> {
    let admin = || {
        ensure!(s.state.lock().unwrap().is_admin(id), "você não tem permissão para isso");
        Ok(())
    };
    if let Request::Preview { secret } = &r {
        guard(s, id, from, "convite")?;
        let server = s.info();
        let st = s.state.lock().unwrap();
        let (_, n, _, i) = st.open_invite(secret, now())?;
        let live = s.live.lock().unwrap();
        return Ok(Reply::Preview(Preview {
            server,
            network: n.name.clone(),
            description: n.description.clone(),
            members: n.members.len() as u32,
            online: n.members.keys().filter(|k| live.contains_key(*k)).count() as u32,
            password: i.password.is_some(),
            approval: i.approval,
            role: i.role,
            expires: i.expires,
        }));
    }
    if let Request::Redeem { secret, password, .. } = &r {
        guard(s, id, from, "convite")?;
        let hash = s.state.lock().unwrap().open_invite(secret, now())?.3.password.clone();
        let verified = match (&hash, password) {
            (Some(h), Some(p)) => {
                // Muitas identidades contra a mesma senha também contam juntas.
                s.limit(format!("senha {h}"), 30)?;
                ensure!(s.verify(p.clone(), h.clone()).await?, "senha do convite incorreta");
                hash.clone()
            }
            (Some(_), None) => bail!("este convite pede uma senha"),
            _ => None,
        };
        // Confere tudo de novo e conta o uso num passo só.
        return s.change(|st| st.apply(id, r, verified.as_deref(), now()));
    }
    ensure!(known, "apresente-se antes");
    s.limit(format!("pedido {id}"), 600)?;
    match &mut r {
        Request::Report { relays, addrs, links } => {
            relays.truncate(4);
            relays.retain(|r| r.len() < 300);
            addrs.truncate(12);
            // O endereço visto daqui é o que o NAT dele mostra para fora.
            if let Some(a) = from {
                let a = SocketAddr::new(a.ip().to_canonical(), a.port());
                if !a.ip().is_loopback() && !addrs.contains(&a) {
                    addrs.push(a);
                }
            }
            links.loss = if links.loss.is_finite() { links.loss.clamp(0., 100.) } else { 0. };
            links.direct = links.direct.min(10_000);
            links.relayed = links.relayed.min(10_000);
            let mut live = s.live.lock().unwrap();
            let l = live.get_mut(id).context("apresente-se antes")?;
            let moved = l.relays != *relays || l.addrs != *addrs;
            (l.relays, l.addrs, l.links) =
                (std::mem::take(relays), std::mem::take(addrs), links.clone());
            drop(live);
            if moved {
                s.revision.send_modify(|r| *r += 1);
            }
            return Ok(Reply::Ok);
        }
        Request::Status => {
            admin()?;
            return Ok(Reply::Status(s.status()));
        }
        Request::Users => {
            admin()?;
            let st = s.state.lock().unwrap();
            let live = s.live.lock().unwrap();
            return Ok(Reply::Users(st.users.iter()
                .map(|(id, u)| UserView {
                    id: id.clone(),
                    name: u.name.clone(),
                    admin: u.admin,
                    banned: u.banned,
                    online: live.contains_key(id),
                    networks: st.networks.values().filter(|n| n.members.contains_key(id)).count() as u32,
                    seen: u.seen,
                })
                .collect()));
        }
        Request::Networks => {
            admin()?;
            let st = s.state.lock().unwrap();
            return Ok(Reply::Networks(
                st.networks.iter().map(|(k, n)| s.network(&st, k, n, None)).collect(),
            ));
        }
        Request::ServerPassword(p) => {
            admin()?;
            let hash = match p.take() {
                Some(p) => Some(s.hash(p).await?),
                None => None,
            };
            return s.change(|st| {
                ensure!(st.is_admin(id), "você não tem permissão para isso");
                st.password = hash;
                st.log(id, "mudou a senha do servidor".into(), now());
                Ok(Reply::Ok)
            });
        }
        Request::Restart => {
            admin()?;
            s.change(|st| { st.log(id, "reiniciou o servidor".into(), now()); Ok(()) })?;
            let restart = s.restart.clone();
            // Dá tempo de a resposta chegar.
            tokio::spawn(async move {
                sleep(Duration::from_millis(500)).await;
                restart.send_replace(true);
            });
            return Ok(Reply::Ok);
        }
        Request::InviteCreate { spec, .. } => {
            if let Some(p) = spec.password.take().filter(|p| !p.is_empty()) {
                spec.password = Some(s.hash(p).await?);
            }
        }
        // Consultas não gravam nada.
        Request::Invites { .. } | Request::Bans { .. } | Request::Pending { .. }
        | Request::Settings | Request::Events => {
            return s.state.lock().unwrap().apply(id, r, None, now());
        }
        _ => {}
    }
    let reply = s.change(|st| st.apply(id, r, None, now()))?;
    Ok(match reply {
        Reply::Invite { id, token } => {
            let info = s.info();
            let t = Token {
                server: s.ep.id(),
                secret: data_encoding::HEXLOWER.decode(token.as_bytes())?.try_into()
                    .map_err(|_| anyhow!("convite inválido"))?,
                addrs: info.addrs.into_iter().take(4).collect(),
                // Com relay de apoio, é por ele que se chega; sem, pelo do próprio servidor.
                relay: s.helper().or(info.relay),
            };
            Reply::Invite { id, token: t.encode() }
        }
        r => r,
    })
}

/// Troca as configurações com o servidor parado.
pub fn configure(dir: &Path, f: impl FnOnce(&mut Settings)) -> Result<Settings> {
    let data = Data(dir.to_path_buf());
    let mut s = data.load()?;
    let mut set = s.settings.clone();
    f(&mut set);
    s.settings = state::check_settings(set)?;
    data.save(&s)?;
    Ok(s.settings)
}

/// Quem administra pela rede, além da linha de comando local.
pub fn add_admin(dir: &Path, id: &str, name: &str) -> Result<()> {
    let id: EndpointId = id.parse().context("identidade inválida")?;
    let data = Data(dir.to_path_buf());
    let mut s = data.load()?;
    let u = s.users.entry(id.to_string()).or_default();
    (u.admin, u.banned) = (true, false);
    if u.name.is_empty() {
        u.name = name.into();
    }
    data.save(&s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invites_skip_vpn_adapters() {
        for ip in ["26.1.2.3", "100.64.0.1", "100.127.9.9", "169.254.1.1", "fe80::1"] {
            assert!(virtual_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["192.168.1.10", "100.63.0.1", "100.128.0.1", "203.0.113.5", "2804:d59::1"] {
            assert!(!virtual_ip(ip.parse().unwrap()), "{ip}");
        }
    }
}
