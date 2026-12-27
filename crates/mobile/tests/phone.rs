//! O núcleo do celular contra um servidor e um desktop reais, com um adaptador de
//! rede de verdade aberto por fora, como fazem o Android e o iOS.
//!
//! Precisa criar adaptadores: `cargo test -p malha-mobile --test phone -- --ignored`
#![cfg(target_os = "linux")]

use std::{
    net::Ipv4Addr,
    os::fd::IntoRawFd,
    time::{Duration, Instant},
};

use bytes::Bytes;
use iroh::address_lookup::memory::MemoryLookup;
use malha_core::{
    engine::{self, Engine},
    hub::{Hub, InviteSpec, MemberAction, Reply, Request, ServerCfg, Token},
    tun::PacketIo,
};
use malha_mobile::Session;
use malha_server::{Data, Server, configure};
use serde_json::{Value, json};
use tokio::{sync::mpsc, time::timeout};

struct Phone {
    s: Session,
    id: u64,
    view: Value,
    config: String,
    tun: Option<Value>,
}

impl Phone {
    fn start(config: &str, dir: &std::path::Path) -> Self {
        let s = Session::start(config, dir, "Celular").unwrap();
        Self { s, id: 0, view: Value::Null, config: config.into(), tun: None }
    }

    fn pump(&mut self, wait: Duration) -> Option<Value> {
        let v: Value = serde_json::from_str(&self.s.next(wait)?).unwrap();
        if let Some(x) = v.get("view") {
            self.view = x.clone();
        }
        if let Some(c) = v["save"].as_str() {
            self.config = c.into();
        }
        if let Some(t) = v.get("tun") {
            self.tun = Some(t.clone());
        }
        Some(v)
    }

    fn ask(&mut self, cmd: Value) -> Result<Value, String> {
        self.id += 1;
        self.s.send(&json!({ "id": self.id, "do": cmd }).to_string()).unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end {
            let Some(v) = self.pump(Duration::from_millis(200)) else { continue };
            if v["reply"]["id"] == self.id {
                return match v["reply"]["error"].as_str() {
                    Some(e) => Err(e.into()),
                    None => Ok(v["reply"]["ok"].clone()),
                };
            }
        }
        panic!("sem resposta para {cmd}");
    }

    fn until(&mut self, what: &str, mut f: impl FnMut(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(25);
        while !f(self) {
            assert!(Instant::now() < end, "não aconteceu: {what}\n{}", self.view);
            self.pump(Duration::from_millis(200));
        }
    }

    /// O papel do VpnService: abre o adaptador com os IPs pedidos e entrega o descritor.
    fn open_tun(&mut self, name: &str) {
        let ips: Vec<(Ipv4Addr, u8)> = serde_json::from_value(self.tun.take().unwrap()).unwrap();
        let dev = tun_rs::DeviceBuilder::new().name(name).ipv4(ips[0].0, ips[0].1, None).mtu(1400)
            .build_sync().unwrap();
        for (ip, prefix) in &ips[1..] {
            dev.add_address_v4(*ip, *prefix).unwrap();
        }
        self.ask(json!({ "tun": { "fd": dev.into_raw_fd() } })).unwrap();
    }
}

fn udp(src: Ipv4Addr, sport: u16, dst: Ipv4Addr, dport: u16, data: &[u8]) -> Bytes {
    let len = 28 + data.len();
    let mut p = vec![0u8; 28];
    p[0] = 0x45;
    p[2..4].copy_from_slice(&(len as u16).to_be_bytes());
    (p[8], p[9]) = (64, 17);
    p[12..16].copy_from_slice(&src.octets());
    p[16..20].copy_from_slice(&dst.octets());
    let mut sum: u32 = p[..20].chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]]) as u32).sum();
    sum = (sum & 0xffff) + (sum >> 16);
    p[10..12].copy_from_slice(&(!(sum as u16)).to_be_bytes());
    p[20..22].copy_from_slice(&sport.to_be_bytes());
    p[22..24].copy_from_slice(&dport.to_be_bytes());
    p[24..26].copy_from_slice(&((8 + data.len()) as u16).to_be_bytes());
    p.extend(data);
    p.into()
}

#[test]
#[ignore = "cria adaptadores de rede"]
fn a_phone_joins_by_invite_and_talks_to_a_desktop() {
    let base = std::env::temp_dir().join(format!("malha-celular-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (srv, app) = (base.join("servidor"), base.join("app"));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let port = || std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (p, r) = (port(), port());
    configure(&srv, |s| {
        (s.port, s.relay_port, s.web_port) = (p, r, 0);
        s.addrs = vec![format!("127.0.0.1:{p}")];
    }).unwrap();

    // Servidor e desktop.
    let (server, hub, e, to_net, mut from_net, _ui) = rt.block_on(async {
        let server = Server::start(&srv).await.unwrap();
        let key = Data(srv.clone()).admin_key().unwrap();
        let ep = engine::bind_local(key).await.unwrap();
        let lookup = MemoryLookup::new();
        ep.address_lookup().unwrap().add(lookup.clone());
        let (to_net, from_os) = mpsc::channel(64);
        let (to_os, from_net) = mpsc::channel(64);
        let (ui, _ui) = mpsc::channel(64);
        let io = PacketIo { from_os, to_os, dev: None };
        let e = Engine::start(ep.clone(), io, None, "Desktop", &[], ui).unwrap();
        let cfg = ServerCfg { id: server.info().id, addrs: server.info().addrs, ..Default::default() };
        let hub = Hub::start(ep, cfg, lookup, "Desktop");
        timeout(Duration::from_secs(10), hub.watch().wait_for(|v| v.online)).await.unwrap().unwrap();
        (server, hub, e, to_net, from_net, _ui)
    });
    let ask = |r| rt.block_on(hub.call(r)).unwrap();
    let invite = |name: &str| {
        let r = Request::Create { name: name.into(), description: String::new(), subnet: None };
        let Reply::Network(id) = ask(r) else { panic!() };
        let r = Request::InviteCreate { network: id.clone(), spec: InviteSpec::default() };
        let Reply::Invite { token, .. } = ask(r) else { panic!() };
        (id, Token::parse(&token).unwrap().link())
    };
    let (casa, link) = invite("Casa");

    // Celular novo: vê o convite e entra, ainda com a VPN desligada.
    let mut c = Phone::start("", &app);
    c.ask(json!({ "options": { "independent": true } })).unwrap();
    assert!(c.ask(json!({ "preview": { "link": "malhavpn://join/lixo" } })).is_err());
    let v = c.ask(json!({ "preview": { "link": link } })).unwrap();
    assert_eq!((v["preview"]["network"].as_str(), v["known"].as_bool()), (Some("Casa"), Some(false)));
    assert!(c.view["servers"].as_array().unwrap().is_empty(), "a prévia não pode salvar nada");
    c.ask(json!({ "redeem": { "link": link, "password": null } })).unwrap();
    assert_eq!(c.view["power"], false, "entrar não liga a VPN sozinho");

    c.ask(json!({ "power": { "on": true } })).unwrap();
    c.until("adaptador pedido com a rede", |c| c.tun.as_ref().is_some_and(|t| t.as_array().unwrap().len() == 2));
    c.open_tun("cel0");
    let mine: Ipv4Addr = c.view["networks"][0]["ip"].as_str().unwrap().parse().unwrap();
    let theirs = hub.view().snapshot.networks[0].ip;
    let sync = || e.set_networks(&hub.networks()).unwrap();
    c.until("desktop conectado", |c| { sync(); c.view["networks"][0]["members"][0]["link"] == "direct" });

    // Do sistema do celular para o desktop, e de volta, passando pelo adaptador real.
    let talk = |mine: Ipv4Addr, theirs: Ipv4Addr, from_net: &mut mpsc::Receiver<Bytes>| {
        let s = std::net::UdpSocket::bind((mine, 0)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.send_to(b"oi", (theirs, 7000)).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let got = loop {
            assert!(Instant::now() < end, "o pacote não chegou ao desktop");
            let p = rt.block_on(async { timeout(Duration::from_secs(5), from_net.recv()).await }).unwrap().unwrap();
            if p[9] == 17 && p.ends_with(b"oi") {
                break p;
            }
        };
        assert_eq!((&got[12..16], &got[16..20]), (&mine.octets()[..], &theirs.octets()[..]));
        to_net.blocking_send(udp(theirs, 7000, mine, s.local_addr().unwrap().port(), b"ola")).unwrap();
        let mut buf = [0; 64];
        let (n, from) = s.recv_from(&mut buf).unwrap();
        assert_eq!((&buf[..n], from.ip()), (&b"ola"[..], theirs.into()));
    };
    talk(mine, theirs, &mut from_net);

    // Outra rede com a VPN no ar: o sistema troca o adaptador e tudo continua.
    let (jogos, link) = invite("Jogos");
    c.ask(json!({ "redeem": { "link": link, "password": null } })).unwrap();
    c.until("adaptador com três IPs", |c| c.tun.as_ref().is_some_and(|t| t.as_array().unwrap().len() == 3));
    c.open_tun("cel1");
    // A lista vem na ordem dos ids, que são sorteados: a rede nova pode ser a primeira.
    c.until("as duas redes conectadas", |c| {
        sync();
        let n = c.view["networks"].as_array().unwrap();
        n.len() == 2 && n.iter().all(|n| n["members"][0]["link"] == "direct")
    });
    // Enquanto o adaptador antigo não fecha, o sistema ainda pode mandar pacotes por ele.
    c.until("adaptador antigo fechado", |_| !std::path::Path::new("/sys/class/net/cel0").exists());
    let other = hub.view().snapshot.networks.iter().find(|n| n.id == jogos).unwrap().ip;
    let second: Ipv4Addr = c.view["networks"].as_array().unwrap().iter()
        .map(|n| n["ip"].as_str().unwrap().parse().unwrap()).find(|ip| *ip != mine).unwrap();
    talk(second, other, &mut from_net);
    talk(mine, theirs, &mut from_net);
    c.ask(json!({ "network_change": null })).unwrap();

    // Nenhum segredo aparece no que a tela recebe.
    let secret = &hub.view().snapshot.networks[0].secret;
    let key: Value = serde_json::from_str(&c.config).unwrap();
    let shown = c.view.to_string();
    assert!(!shown.contains(secret) && !shown.contains(key["key"].as_str().unwrap()));

    // O sistema matou o aplicativo: volta com a mesma identidade e as mesmas redes.
    let (id, config) = (c.view["id"].clone(), c.config.clone());
    drop(c);
    let mut c = Phone::start(&config, &app);
    c.until("redes de volta", |c| c.view["networks"].as_array().is_some_and(|n| n.len() == 2));
    assert_eq!(c.view["id"], id);
    c.until("adaptador pedido de novo", |c| c.tun.as_ref().is_some_and(|t| t.as_array().unwrap().len() == 3));
    c.open_tun("cel2");
    c.until("reconexão", |c| {
        sync();
        let n = c.view["networks"].as_array().unwrap();
        n.iter().all(|n| n["members"][0]["link"] == "direct")
            && !std::path::Path::new("/sys/class/net/cel1").exists()
    });
    talk(mine, theirs, &mut from_net);

    ask(Request::Member { network: casa, id: id.as_str().unwrap().into(), action: MemberAction::Ban });
    c.until("banido de Casa", |c| c.view["networks"].as_array().unwrap().len() == 1);
    assert_eq!(c.view["networks"][0]["name"], "Jogos");
    drop(c);
    rt.block_on(async { e.stop().await; server.stop().await });
    let _ = std::fs::remove_dir_all(&base);
}
