//! Processo com privilégio de administrador. Vive enquanto a interface que o
//! criou estiver aberta e não lê nem grava nada do usuário além do token.

use std::{net::Ipv4Addr, path::Path, sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};
use iroh::{SecretKey, address_lookup::memory::MemoryLookup};
use tokio::{net::TcpStream, sync::mpsc, time::timeout};

use crate::{
    engine::{self, Engine},
    hub::{self, Hub, LinkReport, Reply, ServerCfg},
    ipc::{self, Link, NetCfg, State, ToEngine, ToUi},
    net::{self, ip_for},
    radmin::Radmin,
    tun::{self, PacketIo},
};

/// Registros em stderr, filtrados por `MALHA_LOG`.
pub fn init_log() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("MALHA_LOG")
                .unwrap_or_else(|_| "malha_core=info".into()),
        )
        .with_writer(std::io::stderr)
        .try_init();
}

pub fn main(port: u16, token: &Path) -> Result<()> {
    init_log();
    let secret = std::fs::read(token).context("token de IPC")?;
    #[cfg(target_os = "linux")]
    drop_privileges(token).context("não foi possível largar o root")?;
    tokio::runtime::Runtime::new()?.block_on(run(port, secret))
}

/// Troca o root pelo usuário dono do token, guardando só a permissão de mexer em
/// interfaces de rede. Uma falha no motor, que lê dados da internet, não vira
/// controle da máquina. Precisa rodar antes de existir qualquer outra thread.
#[cfg(target_os = "linux")]
fn drop_privileges(token: &Path) -> Result<()> {
    use std::{io::Error, os::unix::fs::MetadataExt};
    const CAP_NET_ADMIN: u32 = 12;
    const VERSION_3: u32 = 0x2008_0522;
    #[repr(C)]
    struct Header { version: u32, pid: i32 }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Caps { effective: u32, permitted: u32, inheritable: u32 }

    let owner = std::fs::metadata(token)?;
    let (uid, gid) = (owner.uid(), owner.gid());
    // SAFETY: chamadas sem ponteiros, ou com ponteiros a valores vivos na pilha.
    unsafe {
        if libc::geteuid() != 0 || uid == 0 {
            return Ok(());
        }
        let ok = |r: libc::c_long| if r == 0 { Ok(()) } else { Err(Error::last_os_error()) };
        ok(libc::prctl(libc::PR_SET_KEEPCAPS, 1, 0, 0, 0) as _)?;
        ok(libc::setgroups(0, std::ptr::null()) as _)?;
        ok(libc::setresgid(gid, gid, gid) as _)?;
        ok(libc::setresuid(uid, uid, uid) as _)?;
        let bit = 1 << CAP_NET_ADMIN;
        let caps = [Caps { effective: bit, permitted: bit, inheritable: 0 }, Caps::default()];
        let header = Header { version: VERSION_3, pid: 0 };
        ok(libc::syscall(libc::SYS_capset, &header, caps.as_ptr()))?;
        ok(libc::prctl(libc::PR_SET_KEEPCAPS, 0, 0, 0, 0) as _)?;
        ok(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) as _)?;
        // Outros programas do usuário não podem ler nem controlar este processo.
        ok(libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) as _)?;
        anyhow::ensure!(libc::setresuid(0, 0, 0) != 0, "o root continuou acessível");
    }
    Ok(())
}

/// Quem abre o adaptador de rede.
#[derive(Clone, Copy, PartialEq)]
pub enum Adapter {
    /// Ninguém: os pacotes são descartados.
    None,
    /// Este processo, com privilégio de administrador.
    System,
    /// O sistema do celular, a pedido (`ToUi::OpenTun`).
    External,
}

struct Daemon {
    key: SecretKey,
    adapter: Adapter,
    #[cfg(unix)]
    switch: Option<tun::Switch>,
    /// IPs pedidos por último ao sistema do celular.
    asked: Vec<(Ipv4Addr, u8)>,
    power: bool,
    name: String,
    nets: Vec<NetCfg>,
    firewall: bool,
    radmin_firewall: bool,
    radmin_on: bool,
    radmin_relay: bool,
    radmin_identity: Option<String>,
    radmin: Option<Radmin>,
    engine: Option<Engine>,
    servers: Vec<ServerCfg>,
    hubs: Vec<Hub>,
    independent: bool,
    dev: Option<Arc<tun_rs::AsyncDevice>>,
    lookup: MemoryLookup,
    /// IPs extras no adaptador e redes de servidor já entregues ao motor.
    extra: Vec<(Ipv4Addr, u8)>,
    applied: Vec<NetCfg>,
    hub_error: Option<String>,
    error: Option<String>,
    ui: mpsc::Sender<ToUi>,
}

async fn run(port: u16, token: Vec<u8>) -> Result<()> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await?;
    s.set_nodelay(true)?;
    timeout(Duration::from_secs(10), ipc::handshake(&mut s, &token, "engine", "ui")).await??;
    let (mut r, mut w) = s.into_split();
    let ToEngine::Setup { key, tun } = ipc::recv(&mut r, ipc::MAX_FRAME).await? else {
        bail!("esperava Setup");
    };
    // recv não pode ser cancelado no meio de uma mensagem; por isso a tarefa própria.
    let (cmd_tx, cmd) = mpsc::channel::<ToEngine>(64);
    tokio::spawn(async move {
        while let Ok(m) = ipc::recv(&mut r, ipc::MAX_FRAME).await {
            if cmd_tx.send(m).await.is_err() {
                break;
            }
        }
    });
    let (out, mut out_rx) = mpsc::channel(256);
    let adapter = if tun { Adapter::System } else { Adapter::None };
    let work = serve(&key, adapter, cmd, out);
    let write = async {
        while let Some(m) = out_rx.recv().await {
            if ipc::send(&mut w, &m).await.is_err() {
                break;
            }
        }
    };
    tokio::pin!(work);
    tokio::select! {
        r = &mut work => r,
        // A interface parou de ler: encerra a sessão com calma.
        _ = write => work.await,
    }
}

/// Uma sessão inteira. Termina quando `cmd` fecha. O desktop a roda num processo
/// separado; o celular, dentro do serviço de VPN.
pub async fn serve(
    key: &str,
    adapter: Adapter,
    mut cmd: mpsc::Receiver<ToEngine>,
    out: mpsc::Sender<ToUi>,
) -> Result<()> {
    let key = SecretKey::from_bytes(blake3::Hash::from_hex(key)?.as_bytes());
    let (ui, mut ui_rx) = mpsc::channel(256);
    let mut d = Daemon {
        key, adapter, ui, power: false,
        #[cfg(unix)]
        switch: None,
        asked: vec![], name: String::new(), nets: vec![],
        firewall: false, radmin_firewall: false, radmin_on: false, radmin_relay: false, radmin_identity: None, radmin: None, engine: None, error: None,
        servers: vec![], hubs: vec![], independent: false, dev: None, lookup: MemoryLookup::new(),
        extra: vec![], applied: vec![], hub_error: None,
    };
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut last = None;
    loop {
        tokio::select! {
            m = cmd.recv() => match m {
                Some(m) => d.handle(m).await,
                None => break, // a interface fechou
            },
            Some(m) = ui_rx.recv() => {
                if let ToUi::RadminIdentity(i) = &m {
                    d.radmin_identity = Some(i.clone());
                }
                if out.send(m).await.is_err() { break }
                continue;
            }
            _ = tick.tick() => {
                // A regra do adaptador Radmin espera o IP dele.
                let ready = d.radmin.as_ref().is_some_and(|r| r.ip().is_some());
                if d.firewall && !d.radmin_firewall && ready {
                    d.apply_firewall(true).await;
                }
                d.sync_hubs();
                d.ask_tun();
            }
        }
        let st = d.state();
        if last.as_ref() != Some(&st) {
            if out.send(ToUi::State(st.clone())).await.is_err() {
                break;
            }
            last = Some(st);
        }
    }
    d.set_power(false).await;
    Ok(())
}

impl Daemon {
    async fn handle(&mut self, m: ToEngine) {
        match m {
            ToEngine::Setup { .. } => {}
            ToEngine::Power(on) => self.set_power(on).await,
            ToEngine::Name(n) => {
                self.name = n;
                if let Some(e) = &self.engine {
                    e.set_name(&self.name);
                }
                self.hubs.iter().for_each(|h| h.set_name(&self.name));
            }
            ToEngine::Networks(n) => {
                self.nets = n;
                self.push_networks();
            }
            ToEngine::Firewall(on) => {
                self.firewall = on;
                if self.engine.is_some() {
                    self.apply_firewall(on).await;
                }
            }
            ToEngine::Shield(on) => crate::shield::set(on),
            ToEngine::Radmin { enabled, relay, identity } => {
                self.radmin_relay = relay;
                if let Some(r) = &self.radmin {
                    r.set_relay(relay);
                }
                self.radmin_on = enabled;
                self.radmin_identity = identity.or(self.radmin_identity.take());
                self.sync_radmin(self.power).await;
            }
            ToEngine::RadminNet { id, request } => match &self.radmin {
                Some(r) => r.request(id, request),
                None => {
                    let message = "ligue a VPN para usar redes Radmin".into();
                    let _ = self.ui.try_send(ToUi::RadminResult { id, message, error: true });
                }
            },
            ToEngine::Servers(list) => {
                self.servers = list;
                self.start_hubs();
            }
            ToEngine::Independent(on) if on != self.independent => {
                self.independent = on;
                // As portas e os relays só mudam abrindo a sessão de novo.
                if self.power {
                    self.set_power(false).await;
                    self.set_power(true).await;
                }
            }
            ToEngine::Independent(_) => {}
            ToEngine::Tun(fd) => {
                #[cfg(unix)]
                if let Some(s) = &self.switch
                    && let Err(e) = s.set(fd)
                {
                    self.error = Some(format!("{e:#}"));
                }
                let _ = fd;
            }
            ToEngine::NetworkChange => {
                if let Some(e) = &self.engine {
                    let ep = e.endpoint().clone();
                    tokio::spawn(async move { ep.network_change().await });
                    self.hubs.iter().for_each(Hub::retry);
                }
            }
            ToEngine::Hub { id, server, request } => {
                let call = self.hubs.iter().find(|h| h.cfg().id == server).map(|h| h.call(request));
                let ui = self.ui.clone();
                tokio::spawn(async move {
                    let r = match call {
                        Some(c) => c.await,
                        None => Err(anyhow::anyhow!("ligue a VPN para usar este servidor")),
                    };
                    let reply = r.unwrap_or_else(|e| Reply::Error(format!("{e:#}")));
                    let _ = ui.send(ToUi::HubReply { id, reply }).await;
                });
            }
            ToEngine::HubOnce { id, server, request } => {
                let ep = self.engine.as_ref().map(|e| e.endpoint().clone());
                let (ui, key, independent) = (self.ui.clone(), self.key.clone(), self.independent);
                tokio::spawn(async move {
                    let work = async {
                        // Com a VPN desligada, só este pedido usa a rede.
                        let (ep, temp) = match ep {
                            Some(ep) => (ep, false),
                            None => (bind(key, independent).await?, true),
                        };
                        let r = hub::once(&ep, &server, &request).await;
                        if temp {
                            let _ = timeout(Duration::from_secs(3), ep.close()).await;
                        }
                        r
                    };
                    let reply = work.await.unwrap_or_else(|e| Reply::Error(format!("{e:#}")));
                    let _ = ui.send(ToUi::HubReply { id, reply }).await;
                });
            }
            ToEngine::Chat { target, text } => {
                if let Some(e) = &self.engine {
                    e.chat(&target, &text);
                }
            }
        }
    }

    /// Redes P2P e de servidores, num motor só.
    fn push_networks(&mut self) {
        let Some(e) = &self.engine else { return };
        let all: Vec<_> = self.nets.iter().chain(&self.applied).cloned().collect();
        if let Err(e) = e.set_networks(&all) {
            self.error = Some(format!("{e:#}"));
        }
    }

    fn start_hubs(&mut self) {
        let Some(e) = &self.engine else {
            self.hubs.clear();
            return;
        };
        self.hubs.retain(|h| self.servers.contains(h.cfg()));
        for s in &self.servers {
            if !self.hubs.iter().any(|h| h.cfg() == s) {
                let h = Hub::start(e.endpoint().clone(), s.clone(), self.lookup.clone(), &self.name);
                self.hubs.push(h);
            }
        }
    }

    /// Leva ao motor e ao adaptador o que os servidores disseram.
    fn sync_hubs(&mut self) {
        let Some(e) = &self.engine else { return };
        let mut nets: Vec<NetCfg> = vec![];
        self.hub_error = None;
        // Os endereços desta máquina, menos os que nós mesmos pusemos no adaptador.
        let ours: Vec<_> = self.applied.iter().filter_map(|n| Some(n.book.as_ref()?.ip)).collect();
        let local: Vec<_> = e.endpoint().addr().ip_addrs()
            .filter_map(|a| match a.ip() {
                std::net::IpAddr::V4(ip) if !ours.contains(&ip) => Some(ip),
                _ => None,
            })
            .collect();
        for n in self.hubs.iter().flat_map(Hub::networks) {
            let Some(b) = &n.book else { continue };
            // O servidor escolhe a faixa; aqui se confere, para ele não desviar a internet
            // nem a rede da casa.
            if !net::valid_subnet(b.ip, b.prefix) {
                self.hub_error = Some(format!(
                    "o servidor pediu a faixa {}/{}, que não é privada: a rede ficou de fora", b.ip, b.prefix));
                continue;
            }
            if local.iter().any(|ip| *ip != b.ip && net::overlap((*ip, 32), (b.ip, b.prefix))) {
                self.hub_error = Some(format!(
                    "a faixa {}/{} é a mesma da sua rede local: a rede ficou de fora", b.ip, b.prefix));
                continue;
            }
            let mine = net::range(b.ip, b.prefix);
            let clash = nets.iter().filter_map(|x| x.book.as_ref()).any(|x| {
                let r = net::range(x.ip, x.prefix);
                r.0 <= mine.1 && mine.0 <= r.1
            });
            if clash {
                self.hub_error = Some(format!(
                    "duas redes usam a mesma faixa de IP ({}/{}): uma delas ficou de fora", b.ip, b.prefix));
            } else if !nets.iter().any(|x| x.secret == n.secret) {
                nets.push(n);
            }
        }
        let peers = e.state().peers;
        for h in &self.hubs {
            let tags: Vec<String> = h.networks().iter()
                .filter_map(|n| Some(net::NetSecret::from_hex(&n.secret).ok()?.tag())).collect();
            let mine: Vec<_> =
                peers.iter().filter(|p| p.networks.iter().any(|t| tags.contains(t))).collect();
            let n = mine.len().max(1) as f32;
            let direct = mine.iter().filter(|p| p.link == Link::Direct).count() as u32;
            h.set_links(LinkReport {
                direct,
                relayed: mine.len() as u32 - direct,
                rtt_ms: (mine.iter().map(|p| p.rtt_ms as f32).sum::<f32>() / n) as u32,
                loss: mine.iter().map(|p| p.loss).sum::<f32>().max(0.) / n,
            });
        }
        if nets == self.applied {
            return;
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Some(dev) = &self.dev {
            let want: Vec<_> =
                nets.iter().filter_map(|n| n.book.as_ref()).map(|b| (b.ip, b.prefix)).collect();
            if let Err(e) = tun::sync_addresses(dev, &mut self.extra, &want) {
                self.hub_error = Some(format!("{e:#}"));
            }
        }
        self.applied = nets;
        self.push_networks();
    }

    /// Pede ao sistema do celular um adaptador com os IPs de agora.
    fn ask_tun(&mut self) {
        if self.adapter != Adapter::External || self.engine.is_none() {
            return;
        }
        let mut want = vec![(ip_for(self.key.public().as_bytes()), net::PREFIX)];
        want.extend(self.applied.iter().filter_map(|n| n.book.as_ref()).map(|b| (b.ip, b.prefix)));
        want.extend(self.radmin.as_ref().and_then(Radmin::ip).map(|ip| (ip, tun::RADMIN.prefix)));
        if want != self.asked && self.ui.try_send(ToUi::OpenTun(want.clone())).is_ok() {
            self.asked = want;
        }
    }

    async fn apply_firewall(&mut self, on: bool) {
        if self.adapter != Adapter::System {
            return;
        }
        let ip = ip_for(self.key.public().as_bytes());
        let mut r = tun::firewall(tun::P2P.name, ip, net::PREFIX, on).await;
        // O IP do Radmin só é conhecido depois da conexão; a sub-rede basta.
        let ip = self.radmin.as_ref().and_then(|r| r.ip());
        if let Some(ip) = ip.or((!on).then_some(std::net::Ipv4Addr::new(26, 0, 0, 1))) {
            r = r.and(tun::firewall(tun::RADMIN.name, ip, tun::RADMIN.prefix, on).await);
        }
        self.radmin_firewall = on && ip.is_some();
        if let Err(e) = r {
            self.error = Some(format!("{e:#}"));
        }
    }

    async fn sync_radmin(&mut self, power: bool) {
        let want = power && self.radmin_on;
        if !want {
            self.radmin = None;
        } else if self.radmin.is_none() {
            let adapter = self.adapter;
            #[cfg(unix)]
            let switch = self.switch.clone();
            self.radmin = Some(Radmin::start(
                self.radmin_identity.clone(),
                self.radmin_relay,
                self.name.clone(),
                Box::new(move |ip| {
                    let _ = ip;
                    Ok(match adapter {
                        #[cfg(not(any(target_os = "android", target_os = "ios")))]
                        Adapter::System => tun::open(ip, &tun::RADMIN)?,
                        #[cfg(unix)]
                        Adapter::External => match &switch {
                            Some(s) => s.radmin(),
                            None => idle_io(),
                        },
                        _ => idle_io(),
                    })
                }),
                self.ui.clone(),
            ));
        }
        self.radmin_firewall = false;
    }

    async fn set_power(&mut self, on: bool) {
        if on == self.engine.is_some() {
            self.power = on;
            self.sync_radmin(on).await;
            return;
        }
        self.error = None;
        if let Some(e) = self.engine.take() {
            self.hubs.clear();
            self.applied.clear();
            self.extra.clear();
            self.dev = None;
            #[cfg(unix)]
            {
                self.switch = None;
            }
            e.stop().await;
            if self.firewall {
                self.apply_firewall(false).await;
            }
        }
        if on {
            match self.start().await {
                Ok(e) => {
                    self.engine = Some(e);
                    self.start_hubs();
                }
                Err(e) => {
                    tracing::error!("{e:#}");
                    self.error = Some(format!("{e:#}"));
                }
            }
            if self.engine.is_some() && self.firewall {
                self.apply_firewall(true).await;
            }
        }
        self.power = self.engine.is_some();
        self.sync_radmin(self.power).await;
    }

    async fn start(&mut self) -> Result<Engine> {
        let io = match self.adapter {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            Adapter::System => tun::open(ip_for(self.key.public().as_bytes()), &tun::P2P)?,
            #[cfg(unix)]
            Adapter::External => {
                let (io, switch) = tun::Switch::new();
                self.switch = Some(switch);
                self.asked.clear();
                io
            }
            _ => idle_io(),
        };
        let endpoint = bind(self.key.clone(), self.independent).await?;
        endpoint.address_lookup()?.add(self.lookup.clone());
        self.dev = io.dev.clone();
        let dht = if self.independent {
            None
        } else {
            Some(mainline::Dht::client().context("DHT")?.as_async())
        };
        Engine::start(endpoint, io, dht, &self.name, &self.nets, self.ui.clone())
    }

    fn state(&self) -> State {
        let mut s = match &self.engine {
            Some(e) => e.state(),
            None => State {
                id: self.key.public().to_string(),
                ip: ip_for(self.key.public().as_bytes()).to_string(),
                ..Default::default()
            },
        };
        s.power = self.power;
        s.error = self.error.clone().or(self.hub_error.clone());
        s.servers = self.hubs.iter().map(Hub::view).collect();
        s.radmin = self.radmin.as_ref().map(Radmin::state);
        s
    }
}

async fn bind(key: SecretKey, independent: bool) -> Result<iroh::Endpoint> {
    if independent { engine::bind_independent(key).await } else { engine::bind(key).await }
}

/// Adaptador que descarta tudo, para rodar a interface sem privilégio.
fn idle_io() -> PacketIo {
    let (keep, from_os) = mpsc::channel(1);
    let (to_os, mut rx) = mpsc::channel(64);
    tokio::spawn(async move {
        let _keep = keep;
        while rx.recv().await.is_some() {}
    });
    PacketIo { from_os, to_os, dev: None }
}
