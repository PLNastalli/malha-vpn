//! Mede o túnel entre dois motores nesta máquina: vazão, atraso e perda.
//!
//! `cargo run --release -p malha-core --example medir -- <Mbit/s oferecidos> [segundos]`
//! Com `tc qdisc add dev lo root netem ...` a rede local imita uma conexão real.

use std::time::{Duration, Instant};

use bytes::Bytes;
use iroh::SecretKey;
use malha_core::{
    engine::{self, Engine},
    ipc::NetCfg,
    net::{NetSecret, ip_for},
    tun::PacketIo,
};
use tokio::sync::mpsc;

type Io = (mpsc::Sender<Bytes>, mpsc::Receiver<Bytes>);

async fn node(seed: u8) -> anyhow::Result<(Engine, iroh::EndpointAddr, Io)> {
    let ep = engine::bind_local(SecretKey::from_bytes(&[seed; 32])).await?;
    let port = ep.bound_sockets().iter().find(|a| a.is_ipv4()).unwrap().port();
    let addr = iroh::EndpointAddr::new(ep.id()).with_ip_addr(([127, 0, 0, 1], port).into());
    let (tx, from_os) = mpsc::channel(1024);
    let (to_os, rx) = mpsc::channel(4096);
    let (ui, mut events) = mpsc::channel(64);
    tokio::spawn(async move { while events.recv().await.is_some() {} });
    let secret = NetSecret([1; 32]).to_hex();
    let net = NetCfg { secret, members: vec![], policy: None, book: None };
    let e = Engine::start(ep, PacketIo { from_os, to_os, dev: None }, None, "n", &[net], ui)?;
    Ok((e, addr, (tx, rx)))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let arg = |i: usize, d: f64| {
        std::env::args().nth(i).and_then(|a| a.parse().ok()).unwrap_or(d)
    };
    let (rate, secs) = (arg(1, 40.), arg(2, 8.));
    let (a, _, (tx, _keep)) = node(1).await?;
    let (_b, addr, (_keep2, mut rx)) = node(2).await?;
    let (src, dst) = (ip_for(a_id(1).as_bytes()), ip_for(a_id(2).as_bytes()));
    a.connect_to(addr).await?;
    tokio::time::sleep(Duration::from_secs(1)).await;

    let start = Instant::now();
    let packet = move |kind: u8, len: usize| {
        let mut p = vec![0; len];
        p[0] = 0x45;
        p[12..16].copy_from_slice(&src.octets());
        p[16..20].copy_from_slice(&dst.octets());
        // UDP com portas diferentes: dois fluxos, como dois programas.
        (p[9], p[20]) = (17, kind);
        p[24..32].copy_from_slice(&(start.elapsed().as_micros() as u64).to_le_bytes());
        Bytes::from(p)
    };
    // Dados em volume, no ritmo pedido.
    let bulk = tx.clone();
    let sender = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(1));
        let mut sent = 0f64;
        while start.elapsed().as_secs_f64() < secs {
            tick.tick().await;
            while sent < start.elapsed().as_secs_f64() * rate * 1e6 / 8. {
                let _ = bulk.try_send(packet(1, 1400));
                sent += 1400.;
            }
        }
    });
    // Um "jogo" ao mesmo tempo: pacotes pequenos a cada 15 ms.
    let probes = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(15));
        let mut n = 0u32;
        while start.elapsed().as_secs_f64() < secs {
            tick.tick().await;
            let _ = tx.send(packet(2, 100)).await;
            n += 1;
        }
        n
    });
    let (mut bytes, mut late) = (0usize, vec![]);
    let end = Duration::from_secs_f64(secs + 1.5);
    while let Some(left) = end.checked_sub(start.elapsed()) {
        let Ok(Some(p)) = tokio::time::timeout(left, rx.recv()).await else { break };
        if p[20] == 2 {
            let t = u64::from_le_bytes(p[24..32].try_into()?);
            late.push((start.elapsed().as_micros() as u64 - t) as f64 / 1e3);
        } else if start.elapsed().as_secs_f64() < secs {
            bytes += p.len();
        }
    }
    sender.await?;
    let sent = probes.await?;
    late.sort_by(f64::total_cmp);
    let at = |q: f64| late.get((late.len() as f64 * q) as usize).copied().unwrap_or(f64::NAN);
    println!(
        "vazao {:7.1} Mbit/s | jogo: mediana {:6.1} ms, p95 {:6.1} ms, perda {:4.1}%",
        bytes as f64 * 8. / secs / 1e6,
        at(0.5),
        at(0.95),
        100. * (1. - late.len() as f64 / sent as f64),
    );
    Ok(())
}

fn a_id(seed: u8) -> iroh::EndpointId {
    SecretKey::from_bytes(&[seed; 32]).public()
}
