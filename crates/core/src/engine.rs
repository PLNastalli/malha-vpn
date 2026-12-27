//! Motor da VPN: mantém as conexões entre membros e roteia pacotes.

use std::{
    collections::{HashMap, HashSet},
    net::Ipv4Addr,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU16, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, ensure};
use bytes::Bytes;
use iroh::{
    Endpoint, EndpointAddr, EndpointId, SecretKey,
    endpoint::{
        Connection, IncomingAddr, QuicTransportConfig, RecvStream, SendDatagramError, SendStream, presets,
    },
};
use mainline::async_dht::AsyncDht;
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Notify, mpsc},
    task::JoinSet,
    time::{sleep, timeout},
};

use crate::{
    discovery, frag,
    gate::{Gate, Pass},
    ipc,
    ipc::{ChatTarget, Link, PeerView, ToUi},
    net::{self, NetSecret},
    pace::LowDelay,
    policy::{self, Policy, Signed},
    queue::Queue,
    tun::PacketIo,
};

const ALPN: &[u8] = b"malha/1";
const MAX_CTL: usize = 256 * 1024;
const MAX_CANDIDATES: usize = 512;
/// Buscas simultâneas na DHT.
const MAX_SEARCHES: usize = 8;
/// Conexões que ainda não provaram nada, por endereço e somando as que vêm por relay.
const MAX_STRANGERS: usize = 16;
const MAX_RELAYED_STRANGERS: usize = 128;
const MAX_TEXT: usize = 4000;
const MAX_NAME: usize = 64;

#[derive(Debug, Serialize, Deserialize)]
enum Ctl {
    /// Quem discou envia provas de todas as suas redes; quem atendeu responde
    /// só com as que reconheceu.
    Hello { name: String, proofs: Vec<String> },
    /// Pede um novo Hello a quem discou (as redes de quem atendeu mudaram).
    Refresh,
    Members { network: String, ids: Vec<String> },
    Chat { network: Option<String>, text: String },
    /// Regras do dono da rede; quem recebe confere e repassa.
    Policy { network: String, policy: Signed },
}

struct Peer {
    id: EndpointId,
    ip: Ipv4Addr,
    conn: Connection,
    dialer: bool,
    ctl: mpsc::Sender<Ctl>,
    queue: Queue,
    info: Mutex<PeerInfo>,
    next_id: AtomicU16,
    rx: AtomicU64,
    tx: AtomicU64,
}

#[derive(Default)]
struct PeerInfo {
    name: String,
    shared: Vec<String>,
}

impl Peer {
    /// Tira da fila no ritmo que a conexão aceita. Só um pouco fica no QUIC, que
    /// não sabe distinguir um jogo de um download.
    async fn pump(&self) -> Result<()> {
        loop {
            let p = self.queue.pop().await;
            let Some(max) = self.conn.max_datagram_size() else { continue };
            for d in frag::split(&p, self.next_id.fetch_add(1, Relaxed), max) {
                match self.conn.send_datagram_wait(d).await {
                    Ok(()) => {}
                    // O limite pode encolher no meio, ao trocar de caminho.
                    Err(SendDatagramError::TooLarge) => break,
                    Err(e) => return Err(e.into()),
                }
            }
            self.tx.fetch_add(p.len() as u64, Relaxed);
        }
    }

    fn shared(&self) -> Vec<String> {
        self.info.lock().unwrap().shared.clone()
    }
}

struct Net {
    tag: String,
    secret: NetSecret,
    policy: Option<(Policy, Signed)>,
    book: Option<ipc::Book>,
}

/// Para quem vai um IP, e com qual IP nosso se fala com ele.
#[derive(Clone)]
struct Route {
    peer: Arc<Peer>,
    mine: Ipv4Addr,
}

impl Net {
    /// O servidor só entrega a rede a quem pode participar dela.
    fn permits_me(&self, id: &str) -> bool {
        self.book.is_some() || self.permits(id)
    }

    fn permits(&self, id: &str) -> bool {
        self.policy.as_ref().is_none_or(|p| p.0.permits(id))
            && self.book.as_ref().is_none_or(|b| b.members.contains_key(id))
    }
}

#[derive(Default)]
struct Candidate {
    fails: u32,
    next: Option<Instant>,
    dialing: bool,
}

struct Shared {
    endpoint: Endpoint,
    me: EndpointId,
    ip: Ipv4Addr,
    name: Mutex<String>,
    nets: RwLock<Vec<Net>>,
    peers: RwLock<HashMap<EndpointId, Arc<Peer>>>,
    /// Só membros verificados entram aqui.
    routes: RwLock<HashMap<Ipv4Addr, Route>>,
    candidates: Mutex<HashMap<EndpointId, Candidate>>,
    to_os: mpsc::Sender<Bytes>,
    ui: mpsc::Sender<ToUi>,
    wake: Notify,
}

/// Uma sessão ligada. Ao ser descartada, encerra todas as tarefas.
pub struct Engine {
    s: Arc<Shared>,
    _tasks: JoinSet<()>,
}

/// Endpoint com os relays públicos da n0 e ping periódico para manter o NAT aberto.
pub async fn bind(key: SecretKey) -> Result<Endpoint> {
    Ok(Endpoint::builder(presets::N0).secret_key(key).alpns(vec![ALPN.to_vec()])
        .transport_config(transport()).bind().await?)
}

/// Endpoint que só usa o que os servidores próprios oferecem.
pub async fn bind_independent(key: SecretKey) -> Result<Endpoint> {
    Ok(Endpoint::builder(presets::Minimal).secret_key(key).alpns(vec![ALPN.to_vec()])
        .relay_mode(iroh::RelayMode::Custom(iroh::RelayMap::empty()))
        .transport_config(transport()).bind().await?)
}

/// Endpoint sem relay nem DNS, só para testes locais.
pub async fn bind_local(key: SecretKey) -> Result<Endpoint> {
    Ok(Endpoint::builder(presets::Minimal).secret_key(key).alpns(vec![ALPN.to_vec()])
        .relay_mode(iroh::RelayMode::Disabled).transport_config(transport()).bind().await?)
}

/// Endpoint sem UDP nem relays públicos, como numa rede que bloqueia tudo menos TCP.
/// Só alcança os outros pelo relay de um servidor.
pub async fn bind_relay_only(key: SecretKey) -> Result<Endpoint> {
    Ok(Endpoint::builder(presets::Minimal).secret_key(key).alpns(vec![ALPN.to_vec()])
        .relay_mode(iroh::RelayMode::Custom(iroh::RelayMap::empty()))
        .clear_ip_transports()
        .transport_config(transport()).bind().await?)
}

static KEEP_ALIVE: AtomicU64 = AtomicU64::new(5);

/// No celular, menos sinais por minuto poupam o rádio. Vale para conexões novas.
pub fn set_keep_alive(seconds: u64) {
    KEEP_ALIVE.store(seconds.clamp(5, 15), Relaxed);
}

fn transport() -> QuicTransportConfig {
    QuicTransportConfig::builder()
        .keep_alive_interval(Duration::from_secs(KEEP_ALIVE.load(Relaxed)))
        .max_idle_timeout(Some(Duration::from_secs(20).try_into().expect("prazo válido")))
        // O padrão (Cubic) toma qualquer perda por rede cheia e quase para no Wi-Fi.
        // O BBR não, mas enche a fila do roteador: `LowDelay` põe um teto nele.
        .congestion_controller_factory(Arc::new(LowDelay::default()))
        .datagram_receive_buffer_size(Some(4 << 20))
        // Curto de propósito: quem espera, espera na nossa fila, que separa os fluxos.
        .datagram_send_buffer_size(16 << 10)
        .build()
}

fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control() || *c == '\n').take(max).collect()
}

fn clean_name(s: &str) -> String {
    clean(s, MAX_NAME).replace('\n', " ").trim().to_string()
}

impl Engine {
    pub fn start(
        endpoint: Endpoint,
        io: PacketIo,
        dht: Option<AsyncDht>,
        name: &str,
        nets: &[ipc::NetCfg],
        ui: mpsc::Sender<ToUi>,
    ) -> Result<Self> {
        let me = endpoint.id();
        let s = Arc::new(Shared {
            ip: net::ip_for(me.as_bytes()),
            endpoint,
            me,
            name: Mutex::new(clean_name(name)),
            nets: Default::default(),
            peers: Default::default(),
            routes: Default::default(),
            candidates: Default::default(),
            to_os: io.to_os,
            ui,
            wake: Notify::new(),
        });
        let e = Self { s: s.clone(), _tasks: JoinSet::new() };
        e.set_networks(nets)?;
        let mut e = e;
        e._tasks.spawn(accept_loop(s.clone()));
        e._tasks.spawn(dial_loop(s.clone()));
        e._tasks.spawn(outbound(s.clone(), io.from_os));
        if let Some(dht) = dht {
            e._tasks.spawn(discover_loop(s, dht));
        }
        Ok(e)
    }

    pub fn set_name(&self, name: &str) {
        *self.s.name.lock().unwrap() = clean_name(name);
        self.s.rehello();
    }

    pub fn set_networks(&self, cfg: &[ipc::NetCfg]) -> Result<()> {
        let mut nets = vec![];
        let mut updated = vec![];
        {
            let current = self.s.nets.read().unwrap();
            for c in cfg {
                let secret = NetSecret::from_hex(&c.secret)?;
                let tag = secret.tag();
                let had = current.iter().find(|n| n.tag == tag).and_then(|n| n.policy.clone());
                let given = c.policy.clone().and_then(|s| Some((s.open(&tag)?, s)));
                // A interface pode estar atrasada em relação ao que chegou da rede.
                let policy = match given {
                    Some(g) if policy::supersedes(had.as_ref().map(|h| &h.0), &g.0) => {
                        updated.push((tag.clone(), g.1.clone()));
                        Some(g)
                    }
                    g => had.or(g),
                };
                nets.push(Net { tag, secret, policy, book: c.book.clone() });
            }
        }
        // Avisa antes de cortar: quem foi expulso também precisa saber.
        for (tag, signed) in updated {
            self.s.send_policy(&tag, &signed);
        }
        *self.s.nets.write().unwrap() = nets;
        // Corta na hora o acesso pelas redes desativadas, abandonadas ou proibidas.
        self.s.enforce();
        self.s.rebuild_routes();
        self.s.candidates.lock().unwrap().clear();
        for id in cfg.iter().flat_map(|c| &c.members) {
            if let Ok(id) = id.parse() {
                self.s.add_candidate(id);
            }
        }
        self.s.rehello();
        self.s.wake.notify_waiters();
        Ok(())
    }

    /// Tenta conectar a um endereço conhecido (testes e LAN).
    pub async fn connect_to(&self, addr: EndpointAddr) -> Result<()> {
        dial(&self.s, addr).await
    }

    pub fn chat(&self, target: &ChatTarget, text: &str) {
        let text = clean(text, MAX_TEXT);
        for p in self.s.peers.read().unwrap().values() {
            let shared = p.shared();
            let network = match target {
                ChatTarget::Network(t) if shared.contains(t) => Some(t.clone()),
                ChatTarget::Peer(id) if *id == p.id.to_string() && !shared.is_empty() => None,
                _ => continue,
            };
            let _ = p.ctl.try_send(Ctl::Chat { network, text: text.clone() });
        }
    }

    pub fn state(&self) -> ipc::State {
        let routes = self.s.routes.read().unwrap();
        let mut peers: Vec<_> = self.s.peers.read().unwrap().values()
            .filter_map(|p| {
                let info = p.info.lock().unwrap();
                if info.shared.is_empty() {
                    return None;
                }
                let paths = p.conn.paths();
                let path = paths.iter().find(|x| x.is_selected());
                Some(PeerView {
                    id: p.id.to_string(),
                    name: info.name.clone(),
                    ip: p.ip.to_string(),
                    networks: info.shared.clone(),
                    link: match &path {
                        Some(x) if x.is_ip() => Link::Direct,
                        _ => Link::Relay,
                    },
                    rtt_ms: path.as_ref().map_or(0, |x| x.rtt().as_millis() as u32),
                    rx: p.rx.load(Relaxed),
                    tx: p.tx.load(Relaxed),
                    conflict: !routes.values().any(|r| r.peer.id == p.id),
                    loss: path.as_ref().map(|x| x.stats()).map_or(0., |s| {
                        100. * s.lost_packets as f32 / s.sent_packets.max(1) as f32
                    }),
                })
            })
            .collect();
        peers.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        ipc::State {
            id: self.s.me.to_string(),
            ip: self.s.ip.to_string(),
            power: true,
            online: self.s.endpoint.addr().relay_urls().next().is_some(),
            error: None,
            peers,
            policies: self.s.nets.read().unwrap().iter()
                .filter_map(|n| Some((n.tag.clone(), n.policy.as_ref()?.1.clone())))
                .collect(),
            radmin: None,
            servers: vec![],
        }
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.s.endpoint
    }

    pub async fn stop(self) {
        let _ = timeout(Duration::from_secs(3), self.s.endpoint.close()).await;
    }
}

impl Shared {
    fn add_candidate(&self, id: EndpointId) {
        let mut c = self.candidates.lock().unwrap();
        if id == self.me || c.contains_key(&id) {
            return;
        }
        // Lista cheia: sai quem mais falhou, para um membro não a entupir com ids falsos.
        if c.len() >= MAX_CANDIDATES {
            let worst = c.iter().filter(|c| c.1.fails > 0 && !c.1.dialing).max_by_key(|c| c.1.fails);
            let Some(worst) = worst.map(|c| *c.0) else { return };
            c.remove(&worst);
        }
        c.insert(id, Candidate::default());
    }

    fn proofs(&self, session: &[u8; 32], dialer: bool, only: Option<&[String]>) -> Vec<String> {
        self.nets.read().unwrap().iter()
            .filter(|n| only.is_none_or(|o| o.contains(&n.tag)) && n.permits_me(&self.me.to_string()))
            .map(|n| n.secret.proof(session, dialer).to_hex().to_string())
            .collect()
    }

    /// Redes em comum provadas pelo outro lado.
    fn verify(
        &self,
        peer: EndpointId,
        session: &[u8; 32],
        from_dialer: bool,
        proofs: &[String],
    ) -> Vec<String> {
        let (me, peer) = (self.me.to_string(), peer.to_string());
        let got: Vec<_> =
            proofs.iter().take(256).filter_map(|p| blake3::Hash::from_hex(p).ok()).collect();
        self.nets.read().unwrap().iter()
            .filter(|n| {
                let want = n.secret.proof(session, from_dialer);
                got.contains(&want) && n.permits_me(&me) && n.permits(&peer)
            })
            .map(|n| n.tag.clone())
            .collect()
    }

    fn hello(&self, session: &[u8; 32], dialer: bool, only: Option<&[String]>) -> Ctl {
        Ctl::Hello {
            name: self.name.lock().unwrap().clone(),
            proofs: self.proofs(session, dialer, only),
        }
    }

    fn rehello(&self) {
        for p in self.peers.read().unwrap().values() {
            let msg = match (p.dialer, session_id(&p.conn)) {
                (true, Ok(sid)) => self.hello(&sid, true, None),
                _ => Ctl::Refresh,
            };
            let _ = p.ctl.try_send(msg);
        }
    }

    fn rebuild_routes(&self) {
        let nets = self.nets.read().unwrap();
        let peers = self.peers.read().unwrap();
        let mut routes: HashMap<Ipv4Addr, Route> = HashMap::new();
        let mut add = |ip: Ipv4Addr, mine: Ipv4Addr, p: &Arc<Peer>| {
            if ip == mine || ip == self.ip {
                return;
            }
            // IP repetido: vence o menor id, igual em todos os membros.
            match routes.get(&ip) {
                Some(o) if o.peer.id.as_bytes() < p.id.as_bytes() => {}
                _ => { routes.insert(ip, Route { peer: p.clone(), mine }); }
            }
        };
        for p in peers.values() {
            let (shared, id) = (p.shared(), p.id.to_string());
            for n in nets.iter().filter(|n| shared.contains(&n.tag)) {
                match &n.book {
                    None => add(p.ip, self.ip, p),
                    Some(b) => if let Some(ip) = b.members.get(&id) { add(*ip, b.ip, p) },
                }
            }
        }
        *self.routes.write().unwrap() = routes;
    }

    /// Destino para todos: `Some(IP nosso)` limita à rede daquele IP.
    fn flood(&self, dst: Ipv4Addr) -> Option<Option<Ipv4Addr>> {
        if dst == net::BROADCAST {
            return Some(Some(self.ip));
        }
        if net::is_flood(dst) {
            return Some(None);
        }
        let nets = self.nets.read().unwrap();
        nets.iter().filter_map(|n| n.book.as_ref())
            .find(|b| net::range(b.ip, b.prefix).1 == u32::from(dst)).map(|b| Some(b.ip))
    }

    /// Retira de cada conexão as redes que não valem mais.
    fn enforce(&self) {
        let me = self.me.to_string();
        {
            let nets = self.nets.read().unwrap();
            for p in self.peers.read().unwrap().values() {
                let id = p.id.to_string();
                p.info.lock().unwrap().shared.retain(|t| {
                    nets.iter().any(|n| n.tag == *t && n.permits_me(&me) && n.permits(&id))
                });
            }
        }
        self.rebuild_routes();
    }

    fn send_policy(&self, tag: &str, policy: &Signed) {
        for p in self.peers.read().unwrap().values() {
            if p.shared().iter().any(|t| t == tag) {
                let m = Ctl::Policy { network: tag.into(), policy: policy.clone() };
                let _ = p.ctl.try_send(m);
            }
        }
    }

    fn receive_policy(&self, tag: &str, signed: Signed) {
        let Some(new) = signed.open(tag) else { return };
        {
            let mut nets = self.nets.write().unwrap();
            let Some(n) = nets.iter_mut().find(|n| n.tag == tag) else { return };
            if !policy::supersedes(n.policy.as_ref().map(|p| &p.0), &new) {
                return;
            }
            n.policy = Some((new, signed.clone()));
        }
        self.send_policy(tag, &signed);
        self.enforce();
        // Quem foi readmitido volta por uma nova troca de provas.
        self.rehello();
    }

    /// Conta os membros a todos que estão na mesma rede.
    fn gossip(&self) {
        let peers: Vec<_> = self.peers.read().unwrap().values().cloned().collect();
        let nets: Vec<String> = self.nets.read().unwrap().iter().map(|n| n.tag.clone()).collect();
        for tag in nets {
            let members: Vec<_> = peers.iter().filter(|p| p.shared().contains(&tag)).collect();
            let ids: Vec<String> = members.iter().map(|p| p.id.to_string()).collect();
            for p in members {
                let _ = p.ctl.try_send(Ctl::Members { network: tag.clone(), ids: ids.clone() });
            }
        }
    }

    /// Dois lados podem discar ao mesmo tempo; ambos mantêm a conexão aberta
    /// por quem tem o menor id.
    fn register(&self, p: &Arc<Peer>) -> bool {
        let preferred = p.dialer == (self.me.as_bytes() < p.id.as_bytes());
        let mut peers = self.peers.write().unwrap();
        if let Some(old) = peers.get(&p.id) {
            if old.conn.close_reason().is_none() && old.dialer != p.dialer && !preferred {
                return false;
            }
            old.conn.close(1u32.into(), b"substituida");
        }
        peers.insert(p.id, p.clone());
        true
    }

    fn unregister(&self, p: &Arc<Peer>) {
        let mut peers = self.peers.write().unwrap();
        if peers.get(&p.id).is_some_and(|c| Arc::ptr_eq(c, p)) {
            peers.remove(&p.id);
        }
        drop(peers);
        self.rebuild_routes();
    }
}

fn session_id(c: &Connection) -> Result<[u8; 32]> {
    let mut out = [0; 32];
    c.export_keying_material(&mut out, b"malha membership", b"")
        .map_err(|_| anyhow!("sessão TLS indisponível"))?;
    Ok(out)
}

async fn accept_loop(s: Arc<Shared>) {
    let gate = Gate::default();
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            inc = s.endpoint.accept() => {
                let Some(inc) = inc else { break };
                if tasks.len() >= MAX_CANDIDATES {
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
                    if let Err(e) = answer(&s, inc, pass).await {
                        tracing::debug!("conexão recebida: {e:#}");
                    }
                });
            }
            Some(_) = tasks.join_next() => {}
        }
    }
}

async fn answer(s: &Arc<Shared>, inc: iroh::endpoint::Incoming, pass: Pass) -> Result<()> {
    let hs = async {
        let conn = inc.await?;
        let (tx, mut rx) = conn.accept_bi().await?;
        let first: Ctl = ipc::recv(&mut rx, MAX_CTL).await?;
        anyhow::Ok((conn, tx, rx, first))
    };
    let (conn, mut tx, rx, first) = timeout(Duration::from_secs(15), hs).await??;
    let sid = session_id(&conn)?;
    let Ctl::Hello { name, proofs } = first else { return Err(anyhow!("esperava Hello")) };
    let shared = s.verify(conn.remote_id(), &sid, true, &proofs);
    if shared.is_empty() {
        conn.close(2u32.into(), b"sem rede em comum");
        return Ok(());
    }
    ipc::send(&mut tx, &s.hello(&sid, false, Some(&shared))).await?;
    drop(pass);
    run_peer(s, conn, false, tx, rx, PeerInfo { name: clean_name(&name), shared }).await
}

async fn dial(s: &Arc<Shared>, addr: EndpointAddr) -> Result<()> {
    let hs = async {
        let conn = s.endpoint.connect(addr, ALPN).await?;
        let sid = session_id(&conn)?;
        let (mut tx, mut rx) = conn.open_bi().await?;
        ipc::send(&mut tx, &s.hello(&sid, true, None)).await?;
        let first: Ctl = ipc::recv(&mut rx, MAX_CTL).await?;
        anyhow::Ok((conn, sid, tx, rx, first))
    };
    let (conn, sid, tx, rx, first) =
        timeout(Duration::from_secs(25), hs).await.context("tempo esgotado")??;
    let Ctl::Hello { name, proofs } = first else { return Err(anyhow!("esperava Hello")) };
    let shared = s.verify(conn.remote_id(), &sid, false, &proofs);
    ensure!(!shared.is_empty(), "o outro lado não provou participar da rede");
    let s = s.clone();
    tokio::spawn(async move {
        let info = PeerInfo { name: clean_name(&name), shared };
        if let Err(e) = run_peer(&s, conn, true, tx, rx, info).await {
            tracing::debug!("conexão encerrada: {e:#}");
        }
    });
    Ok(())
}

async fn run_peer(
    s: &Arc<Shared>,
    conn: Connection,
    dialer: bool,
    mut tx: SendStream,
    mut rx: RecvStream,
    info: PeerInfo,
) -> Result<()> {
    let sid = session_id(&conn)?;
    let id = conn.remote_id();
    let (ctl, mut ctl_rx) = mpsc::channel::<Ctl>(64);
    let peer = Arc::new(Peer {
        id,
        ip: net::ip_for(id.as_bytes()),
        conn: conn.clone(),
        dialer,
        ctl,
        queue: Queue::default(),
        info: Mutex::new(info),
        next_id: AtomicU16::new(0),
        rx: AtomicU64::new(0),
        tx: AtomicU64::new(0),
    });
    if !s.register(&peer) {
        conn.close(1u32.into(), b"duplicada");
        return Ok(());
    }
    // As regras podem ter mudado entre a verificação e o registro.
    s.enforce();
    share_policies(s, &peer);
    s.gossip();
    tracing::info!("conectado a {}", id.fmt_short());

    let writer = async {
        while let Some(m) = ctl_rx.recv().await {
            ipc::send(&mut tx, &m).await?;
        }
        anyhow::Ok(())
    };
    let reader = async {
        loop {
            let m: Ctl = ipc::recv(&mut rx, MAX_CTL).await?;
            handle_ctl(s, &peer, &sid, m)?;
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };
    let r = tokio::select! {
        r = writer => r,
        r = reader => r,
        r = inbound(s, &peer) => r,
        r = peer.pump() => r,
    };
    conn.close(0u32.into(), b"fim");
    s.unregister(&peer);
    s.wake.notify_waiters();
    r
}

fn share_policies(s: &Shared, p: &Peer) {
    let shared = p.shared();
    for n in s.nets.read().unwrap().iter().filter(|n| shared.contains(&n.tag)) {
        if let Some((_, policy)) = &n.policy {
            let m = Ctl::Policy { network: n.tag.clone(), policy: policy.clone() };
            let _ = p.ctl.try_send(m);
        }
    }
}

fn handle_ctl(s: &Arc<Shared>, p: &Arc<Peer>, sid: &[u8; 32], m: Ctl) -> Result<()> {
    match m {
        Ctl::Hello { name, proofs } => {
            // O papel nas provas é o do remetente: o oposto do nosso.
            let shared = s.verify(p.id, sid, !p.dialer, &proofs);
            if !p.dialer {
                let _ = p.ctl.try_send(s.hello(sid, false, Some(&shared)));
            }
            let changed = {
                let mut i = p.info.lock().unwrap();
                let changed = i.shared != shared;
                *i = PeerInfo { name: clean_name(&name), shared };
                changed
            };
            if changed {
                s.enforce();
                share_policies(s, p);
                s.gossip();
            }
        }
        Ctl::Refresh if p.dialer => {
            let _ = p.ctl.try_send(s.hello(sid, true, None));
        }
        Ctl::Refresh => {}
        Ctl::Members { network, ids } => {
            if p.shared().contains(&network) {
                ids.iter().filter_map(|i| i.parse().ok()).for_each(|i| s.add_candidate(i));
                s.wake.notify_waiters();
            }
        }
        Ctl::Policy { network, policy } => {
            if p.shared().contains(&network) {
                s.receive_policy(&network, policy);
            }
        }
        Ctl::Chat { network, text } => {
            let shared = p.shared();
            let target = match network {
                Some(t) if shared.contains(&t) => ChatTarget::Network(t),
                None if !shared.is_empty() => ChatTarget::Peer(p.id.to_string()),
                _ => return Ok(()),
            };
            let name = p.info.lock().unwrap().name.clone();
            let msg =
                ToUi::Chat { target, from: p.id.to_string(), name, text: clean(&text, MAX_TEXT) };
            let _ = s.ui.try_send(msg);
        }
    }
    Ok(())
}

/// Pacotes de um membro para o sistema.
async fn inbound(s: &Arc<Shared>, p: &Arc<Peer>) -> Result<()> {
    let mut asm = frag::Reassembler::default();
    loop {
        let d = p.conn.read_datagram().await?;
        let Some(packet) = asm.push(d) else { continue };
        let Some((src, dst)) = net::ipv4_addrs(&packet) else { continue };
        // A rota só existe para membro verificado e impede falsificar a origem.
        let mine = s.routes.read().unwrap().get(&src)
            .filter(|r| Arc::ptr_eq(&r.peer, p)).map(|r| r.mine);
        // Um pacote de uma rede não pode mirar o nosso IP em outra.
        if let Some(mine) = mine
            && (dst == mine || s.flood(dst).is_some_and(|f| f.is_none_or(|ip| ip == mine)))
        {
            p.rx.fetch_add(packet.len() as u64, Relaxed);
            let _ = s.to_os.try_send(packet);
        }
    }
}

/// Pacotes do sistema para os membros.
async fn outbound(s: Arc<Shared>, mut from_os: mpsc::Receiver<Bytes>) {
    while let Some(packet) = from_os.recv().await {
        let Some((src, dst)) = net::ipv4_addrs(&packet) else { continue };
        let flood = s.flood(dst);
        let routes = s.routes.read().unwrap();
        if let Some(only) = flood {
            for r in routes.values().filter(|r| only.is_none_or(|ip| ip == r.mine)) {
                // Buscas de partida saem com o IP principal; em cada rede, vão com o IP dela.
                if src == r.mine {
                    r.peer.queue.push(packet.clone());
                } else if src == s.ip {
                    r.peer.queue.push(net::rewrite_src(&packet, r.mine).into());
                }
            }
        } else if let Some(r) = routes.get(&dst).filter(|r| r.mine == src) {
            r.peer.queue.push(packet.clone());
        }
    }
}

async fn dial_loop(s: Arc<Shared>) {
    loop {
        let now = Instant::now();
        let due: Vec<EndpointId> = {
            let peers = s.peers.read().unwrap();
            let mut c = s.candidates.lock().unwrap();
            let mut due = vec![];
            for (id, c) in c.iter_mut() {
                if peers.contains_key(id) {
                    c.fails = 0;
                } else if !c.dialing && c.next.is_none_or(|t| t <= now) && due.len() < 32 {
                    c.dialing = true;
                    due.push(*id);
                }
            }
            due
        };
        for id in due {
            let s = s.clone();
            tokio::spawn(async move {
                let r = dial(&s, id.into()).await;
                if let Err(e) = &r {
                    tracing::debug!("discando {}: {e:#}", id.fmt_short());
                }
                if let Some(c) = s.candidates.lock().unwrap().get_mut(&id) {
                    c.dialing = false;
                    c.fails = if r.is_ok() { 0 } else { c.fails + 1 };
                    let wait = 5u64 << c.fails.min(5);
                    c.next = Some(Instant::now() + Duration::from_secs(wait));
                }
            });
        }
        tokio::select! {
            _ = s.wake.notified() => sleep(Duration::from_millis(200)).await,
            _ = sleep(Duration::from_secs(5)) => {}
        }
    }
}

async fn discover_loop(s: Arc<Shared>, dht: AsyncDht) {
    let mut last: HashMap<String, Instant> = HashMap::new();
    let mut running = JoinSet::new();
    let active = Arc::new(Mutex::new(HashSet::new()));
    loop {
        // Redes de servidor não usam a DHT: ele já conta quem participa.
        let nets: Vec<(String, NetSecret)> =
            s.nets.read().unwrap().iter().filter(|n| n.book.is_none()).map(|n| (n.tag.clone(), n.secret.clone())).collect();
        last.retain(|t, _| nets.iter().any(|n| n.0 == *t));
        // Todas ao mesmo tempo: uma rede difícil de achar não atrasa as outras.
        for (tag, secret) in nets {
            let connected: Vec<EndpointId> = s.peers.read().unwrap().values()
                .filter(|p| p.shared().contains(&tag)).map(|p| p.id).collect();
            // Sozinho na rede procura sempre; acompanhado, só mantém o registro vivo.
            let every = Duration::from_secs(if connected.is_empty() { 20 } else { 300 });
            let busy = running.len() >= MAX_SEARCHES || active.lock().unwrap().contains(&tag);
            if busy || last.get(&tag).is_some_and(|t| t.elapsed() < every) {
                continue;
            }
            last.insert(tag.clone(), Instant::now());
            active.lock().unwrap().insert(tag.clone());
            let (s, dht, active) = (s.clone(), dht.clone(), active.clone());
            running.spawn(async move {
                let sync = discovery::sync(&dht, &secret, s.me, &connected);
                match timeout(Duration::from_secs(30), sync).await {
                    Ok(Ok(ids)) => {
                        tracing::info!("DHT: {} membro(s) em {tag}", ids.len());
                        ids.into_iter().for_each(|id| s.add_candidate(id));
                        s.wake.notify_waiters();
                    }
                    Ok(Err(e)) => tracing::warn!("{e:#}"),
                    Err(_) => tracing::warn!("a DHT não respondeu"),
                }
                active.lock().unwrap().remove(&tag);
            });
        }
        tokio::select! {
            _ = s.wake.notified() => sleep(Duration::from_secs(1)).await,
            _ = sleep(Duration::from_secs(5)) => {}
        }
        while running.try_join_next().is_some() {}
    }
}
