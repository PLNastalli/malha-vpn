//! Processo com privilégio de administrador. Vive enquanto a interface que o
//! criou estiver aberta e não lê nem grava nada do usuário além do token.

use std::{path::Path, time::Duration};

use anyhow::{Context, Result, bail};
use iroh::SecretKey;
use tokio::{net::TcpStream, sync::mpsc, time::timeout};

use crate::{
    engine::{self, Engine},
    ipc::{self, NetCfg, State, ToEngine, ToUi},
    net::ip_for,
    tun::{self, PacketIo},
};

pub fn main(port: u16, token: &Path) -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("MALHA_LOG")
                .unwrap_or_else(|_| "malha_core=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let token = std::fs::read(token).context("token de IPC")?;
    tokio::runtime::Runtime::new()?.block_on(run(port, token))
}

struct Daemon {
    key: SecretKey,
    tun: bool,
    power: bool,
    name: String,
    nets: Vec<NetCfg>,
    firewall: bool,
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
        firewall: false, engine: None, error: None,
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
                if ipc::send(&mut w, &m).await.is_err() { break }
                continue;
            }
            _ = tick.tick() => {}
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
            ToEngine::Chat { target, text } => {
                if let Some(e) = &self.engine {
                    e.chat(&target, &text);
                }
            }
        }
    }

    async fn apply_firewall(&mut self, on: bool) {
        if self.tun
            && let Err(e) = tun::firewall(ip_for(self.key.public().as_bytes()), on).await
        {
            self.error = Some(format!("{e:#}"));
        }
    }

    async fn set_power(&mut self, on: bool) {
        if on == self.engine.is_some() {
            self.power = on;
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
    }

    async fn start(&self) -> Result<Engine> {
        let io = if self.tun {
            tun::open(ip_for(self.key.public().as_bytes()))?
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
    PacketIo { from_os, to_os }
}
