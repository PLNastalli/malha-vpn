//! Processo com privilégio de administrador. Vive enquanto a interface que o
//! criou estiver aberta e não lê nem grava nada do usuário além do token.

use std::{path::Path, time::Duration};

use anyhow::{Context, Result, bail};
use iroh::SecretKey;
use tokio::{net::TcpStream, sync::mpsc, time::timeout};

use crate::{
    engine::{self, Engine},
    ipc::{self, NetCfg, State, ToEngine, ToUi},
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

struct Daemon {
    key: SecretKey,
    tun: bool,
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
    let key = SecretKey::from_bytes(blake3::Hash::from_hex(&key)?.as_bytes());

    // recv não pode ser cancelado no meio de uma mensagem; por isso a tarefa própria.
    let (cmd_tx, mut cmd) = mpsc::channel::<ToEngine>(64);
    tokio::spawn(async move {
        while let Ok(m) = ipc::recv(&mut r, ipc::MAX_FRAME).await {
            if cmd_tx.send(m).await.is_err() {
                break;
            }
        }
    });
    let (ui, mut ui_rx) = mpsc::channel(256);
    let mut d = Daemon {
        key, tun, ui, power: false, name: String::new(), nets: vec![],
        firewall: false, radmin_firewall: false, radmin_on: false, radmin_relay: false, radmin_identity: None, radmin: None, engine: None, error: None,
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
                if ipc::send(&mut w, &m).await.is_err() { break }
                continue;
            }
            _ = tick.tick() => {
                // A regra do adaptador Radmin espera o IP dele.
                let ready = d.radmin.as_ref().is_some_and(|r| r.ip().is_some());
                if d.firewall && !d.radmin_firewall && ready {
                    d.apply_firewall(true).await;
                }
            }
        }
        let st = d.state();
        if last.as_ref() != Some(&st) {
            if ipc::send(&mut w, &ToUi::State(st.clone())).await.is_err() {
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
            }
            ToEngine::Networks(n) => {
                self.nets = n;
                if let Some(e) = &self.engine
                    && let Err(e) = e.set_networks(&self.nets)
                {
                    self.error = Some(format!("{e:#}"));
                }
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
            ToEngine::Chat { target, text } => {
                if let Some(e) = &self.engine {
                    e.chat(&target, &text);
                }
            }
        }
    }

    async fn apply_firewall(&mut self, on: bool) {
        if !self.tun {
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
            let tun = self.tun;
            self.radmin = Some(Radmin::start(
                self.radmin_identity.clone(),
                self.radmin_relay,
                self.name.clone(),
                Box::new(move |ip| if tun { tun::open(ip, &tun::RADMIN) } else { Ok(idle_io()) }),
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
            e.stop().await;
            if self.firewall {
                self.apply_firewall(false).await;
            }
        }
        if on {
            match self.start().await {
                Ok(e) => self.engine = Some(e),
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

    async fn start(&self) -> Result<Engine> {
        let io = if self.tun {
            tun::open(ip_for(self.key.public().as_bytes()), &tun::P2P)?
        } else {
            idle_io()
        };
        let endpoint = engine::bind(self.key.clone()).await?;
        let dht = mainline::Dht::client().context("DHT")?.as_async();
        Engine::start(endpoint, io, Some(dht), &self.name, &self.nets, self.ui.clone())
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
        s.error = self.error.clone();
        s.radmin = self.radmin.as_ref().map(Radmin::state);
        s
    }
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
