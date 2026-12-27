//! Servidor de verdade em portas locais, com clientes e motores de verdade.
//! Nada aqui usa a internet nem os relays públicos.

use std::{net::Ipv4Addr, path::PathBuf, time::Duration};

use bytes::Bytes;
use iroh::{SecretKey, address_lookup::memory::MemoryLookup};
use malha_core::{
    engine::{self, Engine},
    hub::{self, Hub, InviteSpec, MemberAction, Reply, Request, Role, ServerCfg, Token, UserAction},
    ipc::{Link, ToUi},
    tun::PacketIo,
};
use malha_server::{Data, Server, configure};
use tokio::{sync::mpsc, time::{sleep, timeout}};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("malha-server-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn server(d: &PathBuf) -> Server {
    let (p, r) = (port(), port());
    configure(d, |s| {
        (s.port, s.relay_port, s.web_port) = (p, r, 0);
        s.addrs = vec![format!("127.0.0.1:{p}")];
    })
    .unwrap();
    Server::start(d).await.unwrap()
}

struct Node {
    hub: Hub,
    e: Engine,
    id: String,
    os_in: mpsc::Sender<Bytes>,
    os_out: mpsc::Receiver<Bytes>,
    _ui: mpsc::Receiver<ToUi>,
}

async fn node(key: SecretKey, cfg: ServerCfg, name: &str, direct: bool) -> Node {
    let id = key.public().to_string();
    let ep = if direct {
        engine::bind_local(key).await.unwrap()
    } else {
        engine::bind_relay_only(key).await.unwrap()
    };
    let lookup = MemoryLookup::new();
    ep.address_lookup().unwrap().add(lookup.clone());
    let (os_in, from_os) = mpsc::channel(256);
    let (to_os, os_out) = mpsc::channel(256);
    let (ui, _ui) = mpsc::channel(64);
    let io = PacketIo { from_os, to_os, dev: None };
    let e = Engine::start(ep.clone(), io, None, name, &[], ui).unwrap();
    let hub = Hub::start(ep, cfg, lookup, name);
    Node { hub, e, id, os_in, os_out, _ui }
}

impl Node {
    async fn online(&self) {
        timeout(Duration::from_secs(20), self.hub.watch().wait_for(|v| v.online)).await.unwrap().unwrap();
    }

    fn sync(&self) {
        self.e.set_networks(&self.hub.networks()).unwrap();
    }

    fn ip(&self, network: &str) -> Ipv4Addr {
        self.hub.view().snapshot.networks.iter().find(|n| n.id == network).unwrap().ip
    }
}

fn admin_cfg(d: &PathBuf, s: &Server) -> (SecretKey, ServerCfg) {
    let data = Data(d.clone());
    let cfg = ServerCfg { id: s.info().id, addrs: s.info().addrs, ..Default::default() };
    (data.admin_key().unwrap(), cfg)
}

async fn create(n: &Node, name: &str) -> String {
    let r = Request::Create { name: name.into(), description: "teste".into(), subnet: None };
    let Reply::Network(id) = n.hub.call(r).await.unwrap() else { panic!() };
    id
}

async fn invite(n: &Node, network: &str, spec: InviteSpec) -> Token {
    let r = Request::InviteCreate { network: network.into(), spec };
    let Reply::Invite { token, .. } = n.hub.call(r).await.unwrap() else { panic!() };
    Token::parse(&token).unwrap()
}

async fn redeem(key: &SecretKey, t: &Token, name: &str, password: Option<&str>) -> anyhow::Result<Reply> {
    let ep = engine::bind_independent(key.clone()).await?;
    let r = Request::Redeem { secret: t.secret_hex(), password: password.map(Into::into), name: name.into() };
    let r = hub::once(&ep, &t.server_cfg(), &r).await;
    ep.close().await;
    r
}

fn key(n: u8) -> SecretKey {
    SecretKey::from_bytes(&[n; 32])
}

fn packet(src: Ipv4Addr, dst: Ipv4Addr) -> Bytes {
    let mut p = vec![0xab; 300];
    (p[0], p[6], p[7], p[9]) = (0x45, 0, 0, 99);
    p[12..16].copy_from_slice(&src.octets());
    p[16..20].copy_from_slice(&dst.octets());
    p.into()
}

async fn got(n: &mut Node) -> Option<Bytes> {
    timeout(Duration::from_millis(700), n.os_out.recv()).await.ok().flatten()
}

async fn wait(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..300 {
        if f() {
            return;
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("não aconteceu: {what}");
}

/// Convite, ligação entre membros, isolamento, expulsão e reinício.
async fn whole_story(name: &str, direct: bool) {
    let d = dir(name);
    let s = server(&d).await;
    let (k, cfg) = admin_cfg(&d, &s);
    let cfg = ServerCfg { relay: s.info().relay, ..cfg };
    let mut a = node(k, cfg.clone(), "ana", direct).await;
    a.online().await;
    let (casa, jogos) = (create(&a, "Casa").await, create(&a, "Jogos").await);
    let t = invite(&a, &casa, InviteSpec::default()).await;

    // A prévia não exige entrar.
    let ep = engine::bind_local(key(50)).await.unwrap();
    let Reply::Preview(p) = hub::once(&ep, &t.server_cfg(), &Request::Preview { secret: t.secret_hex() }).await.unwrap() else { panic!() };
    assert_eq!((p.network.as_str(), p.members, p.server.id.as_str()), ("Casa", 1, cfg.id.as_str()));
    // Outro servidor no mesmo endereço é recusado pela identidade.
    let fake = ServerCfg { id: key(77).public().to_string(), ..t.server_cfg() };
    assert!(hub::once(&ep, &fake, &Request::Preview { secret: t.secret_hex() }).await.is_err());
    // Servidor privado: sem convite, nada feito.
    let r = Request::Hello { protocol: hub::PROTOCOL, name: "x".into(), password: None };
    assert!(hub::once(&ep, &t.server_cfg(), &r).await.is_err());

    redeem(&key(51), &t, "bia", None).await.unwrap();
    let mut b = node(key(51), t.server_cfg(), "bia", direct).await;
    b.online().await;
    wait("bia no ar", || a.hub.view().snapshot.networks.iter().any(|n| n.id == casa
        && n.members.iter().filter(|m| m.online && !(m.addrs.is_empty() && m.relays.is_empty())).count() == 2)).await;
    a.sync();
    b.sync();
    wait("membros conectados", || a.e.state().peers.len() == 1 && b.e.state().peers.len() == 1).await;
    let link = if direct { Link::Direct } else { Link::Relay };
    wait("tipo de ligação", || a.e.state().peers.first().is_some_and(|p| p.link == link)).await;

    let (ia, ib) = (a.ip(&casa), b.ip(&casa));
    for (x, y) in [(ia, ib), (ib, ia)] {
        let p = packet(x, y);
        let (from, to) = if x == ia { (&a.os_in, &mut b) } else { (&b.os_in, &mut a) };
        from.send(p.clone()).await.unwrap();
        assert_eq!(got(to).await.unwrap(), p);
    }
    // Bia não está em Jogos: nem o IP de Ana lá, nem a origem de lá funcionam.
    let ij = a.ip(&jogos);
    b.os_in.send(packet(ib, ij)).await.unwrap();
    assert!(got(&mut a).await.is_none());
    a.os_in.send(packet(ij, ib)).await.unwrap();
    assert!(got(&mut b).await.is_none());
    // A busca de partidas chega com o IP desta rede.
    let main: Ipv4Addr = a.e.state().ip.parse().unwrap();
    a.os_in.send(packet(main, Ipv4Addr::BROADCAST)).await.unwrap();
    assert_eq!(got(&mut b).await.unwrap()[12..16], ia.octets());

    // Reinício: tudo volta do disco, e a conversa entre membros nem para.
    s.stop().await;
    let p = packet(ia, ib);
    if direct {
        a.os_in.send(p.clone()).await.unwrap();
        assert_eq!(got(&mut b).await.unwrap(), p);
    }
    let s = Server::start(&d).await.unwrap();
    wait("volta do servidor", || a.hub.view().online && b.hub.view().online).await;
    assert_eq!((a.ip(&casa), b.ip(&casa)), (ia, ib));

    let ban = Request::Member { network: casa.clone(), id: b.id.clone(), action: MemberAction::Ban };
    a.hub.call(ban).await.unwrap();
    wait("bia sem a rede", || b.hub.view().snapshot.networks.is_empty()
        && a.hub.view().snapshot.networks.iter().any(|n| n.id == casa && n.members.len() == 1)).await;
    a.sync();
    wait("ligação cortada", || a.e.state().peers.is_empty()).await;
    b.os_in.send(packet(ib, ia)).await.unwrap();
    assert!(got(&mut a).await.is_none());
    assert!(redeem(&key(51), &t, "bia", None).await.is_err());
    s.stop().await;
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn members_talk_directly() {
    whole_story("direto", true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn members_talk_through_our_own_relay() {
    whole_story("relay", false).await;
}

/// Banir desliga do relay quem já estava nele, e ele não volta.
#[tokio::test(flavor = "multi_thread")]
async fn a_ban_reaches_the_relay() {
    let d = dir("relay-ban");
    let s = server(&d).await;
    let (k, cfg) = admin_cfg(&d, &s);
    let a = node(k, cfg, "ana", true).await;
    a.online().await;
    let casa = create(&a, "Casa").await;
    let t = invite(&a, &casa, InviteSpec::default()).await;
    let clients = async || {
        let Reply::Status(s) = a.hub.call(Request::Status).await.unwrap() else { panic!() };
        s.relay_clients
    };
    let reach = async |want: u64| {
        for _ in 0..100 {
            if clients().await == want {
                return;
            }
            sleep(Duration::from_millis(100)).await;
        }
        panic!("{} no relay, esperava {want}", clients().await);
    };
    // O próprio servidor também usa o relay.
    reach(1).await;
    redeem(&key(61), &t, "bia", None).await.unwrap();
    let b = node(key(61), t.server_cfg(), "bia", false).await;
    b.online().await;
    reach(2).await;
    let ban = Request::User { id: b.id.clone(), action: UserAction::Ban(true) };
    a.hub.call(ban).await.unwrap();
    reach(1).await;
    sleep(Duration::from_secs(2)).await;
    assert_eq!(clients().await, 1, "voltou ao relay depois do banimento");
    s.stop().await;
    let _ = std::fs::remove_dir_all(&d);
}

/// Um endereço cheio de conexões sem apresentação não impede quem já entrou.
#[tokio::test(flavor = "multi_thread")]
async fn strangers_cannot_fill_the_server() {
    let d = dir("vagas");
    let s = server(&d).await;
    let (k, cfg) = admin_cfg(&d, &s);
    let a = node(k, cfg.clone(), "ana", true).await;
    a.online().await;
    let to = iroh::EndpointAddr::new(cfg.id.parse().unwrap())
        .with_ip_addr(cfg.addrs[0].parse().unwrap());
    let mut held = vec![];
    for n in 0..40u8 {
        let ep = engine::bind_local(key(100 + n)).await.unwrap();
        if let Ok(Ok(c)) = timeout(Duration::from_secs(3), ep.connect(to.clone(), hub::ALPN)).await {
            held.push((ep, c));
        }
    }
    assert_eq!(held.len(), 32);
    a.hub.call(Request::Status).await.unwrap();
    // Quando os estranhos saem, a vaga volta.
    for (ep, _) in &held {
        ep.close().await;
    }
    sleep(Duration::from_millis(500)).await;
    let ep = engine::bind_local(key(200)).await.unwrap();
    timeout(Duration::from_secs(3), ep.connect(to, hub::ALPN)).await.unwrap().unwrap();
    s.stop().await;
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn simultaneous_uses_never_pass_the_limit() {
    let d = dir("corrida");
    let s = server(&d).await;
    let (k, cfg) = admin_cfg(&d, &s);
    let a = node(k, cfg, "ana", true).await;
    a.online().await;
    let n = create(&a, "Casa").await;
    let t = invite(&a, &n, InviteSpec { max_uses: Some(3), ..Default::default() }).await;
    let tasks: Vec<_> = (100..112).map(|i| {
        let t = t.clone();
        tokio::spawn(async move { redeem(&key(i), &t, "x", None).await.is_ok() })
    }).collect();
    let mut ok = 0;
    for t in tasks {
        ok += t.await.unwrap() as u32;
    }
    assert_eq!(ok, 3);
    wait("quatro membros", || a.hub.view().snapshot.networks.first().is_some_and(|n| n.members.len() == 4)).await;
    s.stop().await;
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn passwords_and_guessing() {
    let d = dir("senha");
    let s = server(&d).await;
    let (k, cfg) = admin_cfg(&d, &s);
    let a = node(k, cfg.clone(), "ana", true).await;
    a.online().await;
    let n = create(&a, "Casa").await;
    let spec = InviteSpec { password: Some("segredo".into()), role: Role::Admin, ..Default::default() };
    let t = invite(&a, &n, spec).await;
    assert!(redeem(&key(60), &t, "x", None).await.is_err());
    assert!(redeem(&key(60), &t, "x", Some("errada")).await.is_err());
    redeem(&key(60), &t, "x", Some("segredo")).await.unwrap();
    // Nem a senha nem o convite ficam legíveis no disco.
    let disk = std::fs::read_to_string(d.join("estado.json")).unwrap();
    assert!(!disk.contains("segredo") && !disk.contains(&t.secret_hex()));
    // Chutar senhas esbarra no limite, mesmo com identidades novas.
    let mut blocked = false;
    for i in 0..40 {
        let e = redeem(&key(120 + i), &t, "x", Some("chute")).await.unwrap_err().to_string();
        blocked |= e.contains("muitas tentativas");
    }
    assert!(blocked);
    s.stop().await;
    let _ = std::fs::remove_dir_all(&d);
}

/// Servidor atrás de CGNAT: ninguém chega às portas dele, só pelo relay de outro.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_without_open_ports_uses_a_helper_relay() {
    let (da, db) = (dir("apoio"), dir("cgnat"));
    let helper = server(&da).await;
    let url = helper.info().relay.unwrap();
    let start = async |open: bool| {
        let u = url.clone();
        configure(&da, |s| s.relay_open = open).unwrap();
        configure(&db, |s| {
            (s.port, s.relay_port, s.web_port) = (port(), 0, 0);
            // Endereço que não leva a lugar nenhum.
            s.addrs = vec!["127.0.0.1:9".into()];
            s.aux_relay = Some(u);
        })
        .unwrap();
        Server::start(&db).await.unwrap()
    };
    helper.stop().await;
    let hidden = start(true).await;
    let helper = Server::start(&da).await.unwrap();
    let (k, mut cfg) = admin_cfg(&db, &hidden);
    cfg.addrs = vec![format!("127.0.0.1:{}", hidden.port())];
    let a = node(k, cfg, "ana", true).await;
    a.online().await;
    let n = create(&a, "Casa").await;
    wait("relay de apoio", || hidden.info().relay.as_deref().map(|r| r.trim_end_matches('/')) == Some(&url)).await;
    let t = invite(&a, &n, InviteSpec::default()).await;
    assert_eq!(t.addrs, ["127.0.0.1:9"]);
    redeem(&key(90), &t, "bia", None).await.unwrap();
    let b = node(key(90), t.server_cfg(), "bia", false).await;
    b.online().await;
    assert_eq!(b.hub.view().snapshot.networks.len(), 1);
    hidden.stop().await;
    helper.stop().await;
    for d in [da, db] {
        let _ = std::fs::remove_dir_all(d);
    }
}
