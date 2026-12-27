use std::{net::Ipv4Addr, time::Duration};

use bytes::Bytes;
use iroh::SecretKey;
use malha_core::{
    engine::{self, Engine},
    ipc::{ChatTarget, NetCfg, ToUi},
    net::{NetSecret, ip_for},
    tun::PacketIo,
};
use tokio::{sync::mpsc, time::timeout};

struct Node {
    e: Engine,
    ip: Ipv4Addr,
    addr: iroh::EndpointAddr,
    os_in: mpsc::Sender<Bytes>,
    os_out: mpsc::Receiver<Bytes>,
    ui: mpsc::Receiver<ToUi>,
}

fn cfg(nets: &[u8]) -> Vec<NetCfg> {
    nets.iter()
        .map(|n| NetCfg { secret: NetSecret([*n; 32]).to_hex(), members: vec![], policy: None, book: None })
        .collect()
}

async fn node(seed: u8, nets: &[u8], dht: Option<mainline::async_dht::AsyncDht>) -> Node {
    let ep = engine::bind_local(SecretKey::from_bytes(&[seed; 32])).await.unwrap();
    let port = ep.bound_sockets().iter().find(|a| a.is_ipv4()).unwrap().port();
    let addr = iroh::EndpointAddr::new(ep.id()).with_ip_addr(([127, 0, 0, 1], port).into());
    let (os_in, from_os) = mpsc::channel(64);
    let (to_os, os_out) = mpsc::channel(64);
    let (ui_tx, ui) = mpsc::channel(64);
    let ip = ip_for(ep.id().as_bytes());
    let io = PacketIo { from_os, to_os, dev: None };
    let e = Engine::start(ep, io, dht, &format!("n{seed}"), &cfg(nets), ui_tx).unwrap();
    Node { e, ip, addr, os_in, os_out, ui }
}

fn packet(src: Ipv4Addr, dst: Ipv4Addr, len: usize) -> Bytes {
    let mut p = vec![0xab; len];
    p[0] = 0x45;
    p[12..16].copy_from_slice(&src.octets());
    p[16..20].copy_from_slice(&dst.octets());
    p.into()
}

async fn wait(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("não aconteceu: {what}");
}

async fn got(n: &mut Node) -> Option<Bytes> {
    timeout(Duration::from_millis(700), n.os_out.recv()).await.ok().flatten()
}

#[tokio::test(flavor = "multi_thread")]
async fn routes_broadcasts_chats_and_blocks_spoofing() {
    let (mut a, mut b) = (node(1, &[1, 2], None).await, node(2, &[2, 3], None).await);
    a.e.connect_to(b.addr.clone()).await.unwrap();
    wait("conexão", || a.e.state().peers.len() == 1 && b.e.state().peers.len() == 1).await;
    // Só a rede em comum aparece.
    assert_eq!(b.e.state().peers[0].networks, [NetSecret([2; 32]).tag()]);
    assert_eq!(b.e.state().peers[0].name, "n1");

    for len in [20, 600, 1400] {
        let p = packet(a.ip, b.ip, len);
        a.os_in.send(p.clone()).await.unwrap();
        assert_eq!(got(&mut b).await.unwrap(), p);
    }
    let all = packet(b.ip, Ipv4Addr::BROADCAST, 100);
    b.os_in.send(all.clone()).await.unwrap();
    assert_eq!(got(&mut a).await.unwrap(), all);
    // Origem falsa e destino alheio não passam.
    a.os_in.send(packet(Ipv4Addr::new(100, 64, 9, 9), b.ip, 50)).await.unwrap();
    a.os_in.send(packet(a.ip, Ipv4Addr::new(8, 8, 8, 8), 50)).await.unwrap();
    assert!(got(&mut b).await.is_none());

    a.e.chat(&ChatTarget::Network(NetSecret([2; 32]).tag()), "oi");
    let m = timeout(Duration::from_secs(3), b.ui.recv()).await.unwrap().unwrap();
    assert!(matches!(m, ToUi::Chat { target: ChatTarget::Network(_), text, .. } if text == "oi"));

    // Desativar a rede em comum corta o tráfego; reativar restaura.
    b.e.set_networks(&cfg(&[3])).unwrap();
    wait("saída", || a.e.state().peers.is_empty()).await;
    a.os_in.send(packet(a.ip, b.ip, 50)).await.unwrap();
    assert!(got(&mut b).await.is_none());
    b.e.set_networks(&cfg(&[2])).unwrap();
    wait("volta", || a.e.state().peers.len() == 1 && b.e.state().peers.len() == 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_are_rejected() {
    let (a, b) = (node(3, &[1], None).await, node(4, &[2], None).await);
    assert!(a.e.connect_to(b.addr.clone()).await.is_err());
    assert!(a.e.state().peers.is_empty() && b.e.state().peers.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn simultaneous_dials_converge() {
    let (mut a, mut b) = (node(5, &[1], None).await, node(6, &[1], None).await);
    let _ = tokio::join!(a.e.connect_to(b.addr.clone()), b.e.connect_to(a.addr.clone()));
    tokio::time::sleep(Duration::from_millis(500)).await;
    wait("uma conexão", || a.e.state().peers.len() == 1 && b.e.state().peers.len() == 1).await;
    let p = packet(a.ip, b.ip, 80);
    a.os_in.send(p.clone()).await.unwrap();
    assert_eq!(got(&mut b).await.unwrap(), p);
    let p = packet(b.ip, a.ip, 80);
    b.os_in.send(p.clone()).await.unwrap();
    assert_eq!(got(&mut a).await.unwrap(), p);
}

#[tokio::test(flavor = "multi_thread")]
async fn members_find_each_other_in_a_dht() {
    let net = mainline::Testnet::builder(10).build().unwrap();
    let dht = || {
        let mut b = mainline::Dht::builder();
        b.bootstrap(&net.bootstrap).bind_address(Ipv4Addr::LOCALHOST);
        b.build().unwrap().as_async()
    };
    let s = NetSecret([9; 32]);
    let id = |n: u8| SecretKey::from_bytes(&[n; 32]).public();
    let (d1, d2) = (dht(), dht());
    use malha_core::discovery::sync;
    assert!(sync(&d1, &s, id(1), &[]).await.unwrap().is_empty());
    assert_eq!(sync(&d2, &s, id(2), &[]).await.unwrap(), [id(1)]);
    assert_eq!(sync(&d1, &s, id(1), &[]).await.unwrap(), [id(2)]);
    assert!(sync(&d1, &NetSecret([8; 32]), id(1), &[]).await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn owner_can_kick_close_and_delete() {
    use malha_core::policy::Policy;
    let key = SecretKey::from_bytes(&[11; 32]);
    let tag = NetSecret([1; 32]).tag();
    let (a, b, c) = (node(11, &[], None).await, node(12, &[1], None).await, node(13, &[1], None).await);
    let set = |p: &Policy| {
        let mut n = cfg(&[1]);
        n[0].policy = Some(p.sign(&key).unwrap());
        a.e.set_networks(&n).unwrap();
    };
    let mut p = Policy::new(tag.clone(), &key);
    set(&p);
    let seq = |n: &Node| {
        n.e.state().policies.iter().find_map(|(t, s)| Some(s.open(t)?.seq)).unwrap_or(0)
    };
    a.e.connect_to(b.addr.clone()).await.unwrap();
    // c só conhece b, e aprende o dono por ele.
    wait("regras em b", || seq(&b) == 1).await;
    b.e.connect_to(c.addr.clone()).await.unwrap();
    wait("regras em c", || seq(&c) == 1).await;
    a.e.connect_to(c.addr.clone()).await.unwrap();
    wait("três ligados", || [&a, &b, &c].iter().all(|n| n.e.state().peers.len() == 2)).await;

    // Expulso: todos cortam c, mesmo quem não é o dono.
    p.seq = 2;
    p.banned = vec![c.addr.id.to_string()];
    set(&p);
    wait("c expulso", || c.e.state().peers.is_empty() && seq(&c) == 2).await;
    wait("b cortou c", || b.e.state().peers.len() == 1).await;
    assert!(c.e.connect_to(b.addr.clone()).await.is_err());

    // Readmitido.
    p.seq = 3;
    p.banned.clear();
    set(&p);
    wait("b soube", || seq(&b) == 3).await;

    // Fechada: quem não está na lista não entra.
    p.seq = 4;
    p.closed = true;
    p.allowed = vec![b.addr.id.to_string()];
    set(&p);
    wait("fechada", || seq(&b) == 4).await;
    let d = node(14, &[1], None).await;
    assert!(d.e.connect_to(b.addr.clone()).await.is_err());

    p.seq = 5;
    p.deleted = true;
    set(&p);
    wait("excluída", || seq(&b) == 5 && b.e.state().peers.is_empty()).await;
}
