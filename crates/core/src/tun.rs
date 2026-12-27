//! Adaptador de rede virtual: Wintun (Windows), utun (macOS), /dev/net/tun (Linux).

use std::{net::Ipv4Addr, sync::Arc};

use anyhow::{Context, Result};
use bytes::Bytes;
use tokio::sync::mpsc;

use crate::{
    net::PREFIX,
    shield::{self, Shield},
};

/// Um adaptador por modo de rede.
pub struct Spec {
    pub name: &'static str,
    pub linux: &'static str,
    pub prefix: u8,
    pub mtu: u16,
}

pub const P2P: Spec = Spec { name: "Malha VPN", linux: "malha0", prefix: PREFIX, mtu: 1400 };
pub const RADMIN: Spec = Spec { name: "Malha Radmin", linux: "malha1", prefix: 8, mtu: 1500 };

/// Pontas do adaptador. Os testes criam uma igual sem privilégio de administrador.
pub struct PacketIo {
    pub from_os: mpsc::Receiver<Bytes>,
    pub to_os: mpsc::Sender<Bytes>,
    /// Para acrescentar os IPs das redes de servidores.
    pub dev: Option<Arc<tun_rs::AsyncDevice>>,
}

/// Deixa no adaptador exatamente estes IPs além do principal.
pub fn sync_addresses(
    dev: &tun_rs::AsyncDevice,
    have: &mut Vec<(Ipv4Addr, u8)>,
    want: &[(Ipv4Addr, u8)],
) -> Result<()> {
    for a in have.iter().filter(|a| !want.contains(a)) {
        dev.remove_address(a.0.into()).with_context(|| format!("não foi possível tirar o IP {}", a.0))?;
    }
    have.retain(|a| want.contains(a));
    for a in want {
        if !have.contains(a) {
            dev.add_address_v4(a.0, a.1).with_context(|| format!("não foi possível usar o IP {}", a.0))?;
            have.push(*a);
        }
    }
    Ok(())
}

pub fn open(ip: Ipv4Addr, spec: &Spec) -> Result<PacketIo> {
    let b = tun_rs::DeviceBuilder::new().ipv4(ip, spec.prefix, None).mtu(spec.mtu);
    // Métrica 1: jogos enviam a busca de partidas LAN (255.255.255.255) pela
    // interface de menor métrica.
    #[cfg(windows)]
    let b = b.name(spec.name).description(spec.name).metric(1);
    #[cfg(target_os = "linux")]
    let b = b.name(spec.linux);
    let dev = Arc::new(b.build_async().context("não foi possível criar o adaptador virtual")?);
    let (in_tx, from_os) = mpsc::channel(1024);
    let (to_os, mut out_rx) = mpsc::channel::<Bytes>(1024);
    let guard = Arc::new(Shield::default());
    let handle = dev.clone();
    let (reader, watch) = (dev.clone(), guard.clone());
    tokio::spawn(async move {
        let mut buf = vec![0; 65536];
        loop {
            tokio::select! {
                _ = in_tx.closed() => break,
                r = reader.recv(&mut buf) => match r {
                    Ok(n) => {
                        watch.sent(&buf[..n]);
                        let _ = in_tx.try_send(Bytes::copy_from_slice(&buf[..n]));
                    }
                    Err(e) => { tracing::error!("leitura do adaptador: {e}"); break; }
                }
            }
        }
    });
    tokio::spawn(async move {
        while let Some(p) = out_rx.recv().await {
            if shield::enabled() && !guard.allows(&p) {
                continue;
            }
            if let Err(e) = dev.send(&p).await {
                tracing::debug!("escrita no adaptador: {e}");
            }
        }
    });
    Ok(PacketIo { from_os, to_os, dev: Some(handle) })
}

/// Libera (ou bloqueia de novo) conexões de entrada vindas só da rede virtual.
/// Nos outros sistemas o firewall padrão não filtra o adaptador.
pub async fn firewall(rule: &'static str, ip: Ipv4Addr, prefix: u8, allow: bool) -> Result<()> {
    #[cfg(windows)]
    {
        let run = |args: Vec<String>| async move {
            tokio::process::Command::new("netsh")
                .args(["advfirewall", "firewall"])
                .args(args)
                .creation_flags(0x0800_0000) // sem janela de console
                .output()
                .await
        };
        run(vec!["delete".into(), "rule".into(), format!("name={rule}")]).await?;
        if allow {
            let out = run(vec![
                "add".into(),
                "rule".into(),
                format!("name={rule}"),
                "dir=in".into(),
                "action=allow".into(),
                format!("localip={ip}"),
                {
                    let mask = u32::MAX << (32 - prefix);
                    format!("remoteip={}/{prefix}", Ipv4Addr::from(u32::from(ip) & mask))
                },
            ])
            .await?;
            anyhow::ensure!(out.status.success(), "o Windows recusou a regra de firewall");
        }
    }
    let _ = (rule, ip, prefix, allow);
    Ok(())
}
