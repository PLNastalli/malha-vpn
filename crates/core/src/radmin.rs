//! Modo Radmin: participa de redes do Radmin VPN pelo núcleo do OpenRad.
//!
//! Não é um cliente oficial. O motor deles troca quadros Ethernet; aqui eles
//! viram pacotes IP para o mesmo tipo de adaptador usado no modo P2P.

use std::{
    net::{Ipv4Addr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc as std_mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use bytes::Bytes;
use openrad::{
    network::{MemberAction, NetworkPassword, NetworkRequest},
    output::ReportDirectory,
    peer::TransportPath,
    protocol::Identity,
    runtime::{self, Command, PeerState, Snapshot, Update},
    session::Session,
    tap::{Injector, Interface},
    tunnel,
};
use tokio::sync::mpsc;

use crate::{
    ipc::{Link, RadminMember, RadminNet, RadminRequest, RadminState, ToUi},
    net::ipv4_addrs,
    tun::PacketIo,
};

const BROADCAST: Ipv4Addr = Ipv4Addr::new(26, 255, 255, 255);

pub type OpenIo = Box<dyn FnOnce(Ipv4Addr) -> Result<PacketIo> + Send>;

static ACTIVE: Mutex<()> = Mutex::new(());

pub struct Radmin(Arc<Shared>);

struct Shared {
    stop: AtomicBool,
    relay: AtomicBool,
    /// O modo parou de vez (falha que não se resolve tentando de novo).
    dead: AtomicBool,
    state: Mutex<RadminState>,
    ip: Mutex<Option<Ipv4Addr>>,
    /// Comandos aguardando uma sessão.
    pending: Mutex<Vec<Command>>,
    session: Mutex<Option<SessionHandle>>,
    ui: mpsc::Sender<ToUi>,
}

struct SessionHandle {
    commands: std_mpsc::SyncSender<Command>,
    stop: Arc<AtomicBool>,
}

impl Radmin {
    /// Precisa ser chamado dentro do runtime do tokio.
    pub fn start(
        identity: Option<String>,
        relay: bool,
        name: String,
        open: OpenIo,
        ui: mpsc::Sender<ToUi>,
    ) -> Self {
        let s = Arc::new(Shared {
            stop: AtomicBool::new(false),
            relay: AtomicBool::new(relay),
            dead: AtomicBool::new(false),
            state: Default::default(),
            ip: Default::default(),
            pending: Default::default(),
            session: Default::default(),
            ui,
        });
        let (t, rt) = (s.clone(), tokio::runtime::Handle::current());
        std::thread::spawn(move || {
            // Um por vez: ao religar, o anterior ainda pode estar fechando o adaptador.
            let _one = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
            let _rt = rt.enter();
            if let Err(e) = run(&t, identity, name, open) {
                tracing::error!("Radmin: {e:#}");
                t.fail(format!("{e:#}"));
                t.dead.store(true, Relaxed);
                for c in std::mem::take(&mut *t.pending.lock().unwrap()) {
                    if let Command::Tagged { id, .. } = c {
                        let message = format!("{e:#}");
                        let _ = t.ui.try_send(ToUi::RadminResult { id, message, error: true });
                    }
                }
            }
        });
        Self(s)
    }

    pub fn state(&self) -> RadminState {
        self.0.state.lock().unwrap().clone()
    }

    /// Troca entre P2P direto e só relay, refazendo a sessão se preciso.
    pub fn set_relay(&self, relay: bool) {
        if self.0.relay.swap(relay, Relaxed) != relay {
            if let Some(h) = &*self.0.session.lock().unwrap() {
                h.stop.store(true, Relaxed);
            }
        }
    }

    pub fn ip(&self) -> Option<Ipv4Addr> {
        *self.0.ip.lock().unwrap()
    }

    pub fn request(&self, id: u64, r: RadminRequest) {
        let dead = self.0.dead.load(Relaxed);
        let r = if dead {
            Err(anyhow!(self.state().error.unwrap_or_default()))
        } else {
            convert(r)
        };
        let command = match r {
            Ok(r) => Command::Tagged { id, command: Box::new(Command::Network(r)) },
            Err(e) => {
                let m = ToUi::RadminResult { id, message: format!("{e:#}"), error: true };
                let _ = self.0.ui.try_send(m);
                return;
            }
        };
        let online = self.0.state.lock().unwrap().online;
        match &*self.0.session.lock().unwrap() {
            Some(h) if online => drop(h.commands.try_send(command)),
            _ => self.0.pending.lock().unwrap().push(command),
        }
    }
}

impl Drop for Radmin {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
        if let Some(h) = &*self.0.session.lock().unwrap() {
            h.stop.store(true, Relaxed);
        }
    }
}

fn convert(r: RadminRequest) -> Result<NetworkRequest> {
    Ok(match r {
        RadminRequest::Join { name, password } => NetworkRequest::Join {
            name,
            password: (!password.is_empty()).then(|| NetworkPassword::new(password)).transpose()?,
        },
        RadminRequest::Create { name, password } => {
            NetworkRequest::Create { name, password: NetworkPassword::new(password)? }
        }
        RadminRequest::Leave(network) => NetworkRequest::Leave { network },
        RadminRequest::Delete(network) => NetworkRequest::Delete { network },
        RadminRequest::Kick { network, member } => NetworkRequest::Member {
            network,
            member: member.parse()?,
            action: MemberAction::Kick,
        },
    })
}

/// Outro programa já responde por 26.0.0.0/8? Conectar um UDP não envia nada,
/// só revela por qual endereço local o sistema sairia.
fn subnet_taken() -> bool {
    let probe = || -> std::io::Result<bool> {
        let s = UdpSocket::bind("0.0.0.0:0")?;
        s.connect((Ipv4Addr::new(26, 1, 2, 3), 9))?;
        Ok(matches!(s.local_addr()?.ip(), std::net::IpAddr::V4(ip) if ip.octets()[0] == 26))
    };
    probe().unwrap_or(false)
}

fn run(s: &Arc<Shared>, identity: Option<String>, name: String, open: OpenIo) -> Result<()> {
    // Tolera o nosso próprio adaptador anterior, que some em instantes.
    let until = Instant::now() + Duration::from_secs(5);
    while subnet_taken() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(200));
    }
    if subnet_taken() {
        bail!("o Radmin VPN oficial está ligado neste computador; desligue-o para usar este modo");
    }
    let name: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
    let mut identity = match identity {
        Some(i) => Identity::from_secret(i.as_bytes()).context("identidade Radmin inválida")?,
        None => {
            let i = Session::provision(
                openrad::SERVER_MODULUS,
                &name,
                openrad::DEFAULT_BOOTSTRAP_HOST,
                &ReportDirectory::disabled(),
            )
            .context("não foi possível registrar no serviço do Radmin")?;
            // Guardar antes de usar: cada registro cria um dispositivo novo lá.
            let json = serde_json::to_string(&i)?;
            s.ui.blocking_send(ToUi::RadminIdentity(json)).context("interface encerrada")?;
            i
        }
    };
    identity.node_name = name;
    let vip = identity.vip;
    if s.stop.load(Relaxed) {
        return Ok(());
    }
    let io = open(vip)?;
    *s.ip.lock().unwrap() = Some(vip);
    s.state.lock().unwrap().ip = vip.to_string();
    let injector: Arc<Mutex<Option<Injector>>> = Default::default();
    let (to_net, mut from_os) = (injector.clone(), io.from_os);
    let outbound = tokio::spawn(async move {
        while let Some(p) = from_os.recv().await {
            if let (Some(f), Some(i)) = (to_frame(&p, vip), &*to_net.lock().unwrap()) {
                i.send(f);
            }
        }
    });

    let mut failures = 0u32;
    while !s.stop.load(Relaxed) {
        let started = Instant::now();
        let relay = s.relay.load(Relaxed);
        let r = session(s, relay, &identity, vip, &injector, &io.to_os);
        *injector.lock().unwrap() = None;
        *s.session.lock().unwrap() = None;
        if s.stop.load(Relaxed) {
            break;
        }
        if s.relay.load(Relaxed) != relay {
            s.state.lock().unwrap().online = false;
            continue;
        }
        s.fail(r.err().map_or_else(|| "conexão encerrada".into(), |e| format!("{e:#}")));
        failures = if started.elapsed() > Duration::from_secs(60) { 0 } else { failures + 1 };
        let until = Instant::now() + Duration::from_secs(2 << failures.min(5));
        while Instant::now() < until && !s.stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    outbound.abort();
    Ok(())
}

fn session(
    s: &Arc<Shared>,
    relay: bool,
    identity: &Identity,
    vip: Ipv4Addr,
    injector: &Arc<Mutex<Option<Injector>>>,
    to_os: &mpsc::Sender<Bytes>,
) -> Result<()> {
    let (to_os, arp) = (to_os.clone(), injector.clone());
    let (interface, inject) = Interface::new(move |frame| {
        if let Some(reply) = arp_reply(frame, vip) {
            if let Some(i) = &*arp.lock().unwrap() {
                i.send(reply);
            }
        } else if tunnel::ipv4_endpoints(frame).is_some() {
            let _ = to_os.try_send(Bytes::copy_from_slice(&frame[14..]));
        }
    });
    *injector.lock().unwrap() = Some(inject);
    let (commands, rx) = std_mpsc::sync_channel(128);
    let stop = Arc::new(AtomicBool::new(false));
    *s.session.lock().unwrap() = Some(SessionHandle { commands, stop: stop.clone() });
    if s.stop.load(Relaxed) {
        return Ok(());
    }
    let options = runtime::Options { interface: Some(interface), force_relay: relay, ..Default::default() };
    let report = s.clone();
    let own = identity.rid;
    runtime::run(
        identity.clone(),
        openrad::SERVER_MODULUS.to_vec(),
        options,
        rx,
        stop,
        move |u| report.update(u, own, vip),
    )
}

impl Shared {
    fn fail(&self, error: String) {
        let mut st = self.state.lock().unwrap();
        st.online = false;
        st.error = Some(error);
        for m in st.networks.iter_mut().flat_map(|n| &mut n.members) {
            m.online = false;
            m.link = None;
        }
    }

    fn update(&self, u: Update, own: u64, vip: Ipv4Addr) {
        match u {
            Update::State(snap) => {
                let ok = snap.vip == Some(vip);
                *self.state.lock().unwrap() = view(&snap, own, vip);
                if !ok {
                    return;
                }
                let pending = std::mem::take(&mut *self.pending.lock().unwrap());
                if let Some(h) = &*self.session.lock().unwrap() {
                    pending.into_iter().for_each(|c| drop(h.commands.try_send(c)));
                }
            }
            Update::CommandResult { id, message, error, .. } => {
                let _ = self.ui.try_send(ToUi::RadminResult { id, message, error });
            }
            _ => {}
        }
    }
}

/// Papéis no serviço: 0 aguardando aprovação, 1 membro, 2 ou mais administrador.
fn view(s: &Snapshot, own: u64, vip: Ipv4Addr) -> RadminState {
    let networks = s.networks.iter()
        .map(|n| {
            let roles = s.roles.get(&n.network_id);
            let role = |rid: u64| roles.and_then(|r| r.get(&rid)).copied();
            RadminNet {
                id: n.network_id.clone(),
                name: n.name.clone(),
                admin: role(own).is_some_and(|r| r >= 2),
                pending: role(own) == Some(0),
                members: s.peers.values()
                    .filter(|p| p.peer.network_ids.contains(&n.network_id))
                    .map(|p| RadminMember {
                        id: p.peer.rid.to_string(),
                        name: p.peer.name.clone(),
                        ip: p.peer.vip.to_string(),
                        online: p.status != PeerState::Offline,
                        admin: role(p.peer.rid).is_some_and(|r| r >= 2),
                        link: (p.status == PeerState::Connected).then_some(match p.transport {
                            Some(TransportPath::DirectTcp | TransportPath::DirectUdp) => {
                                Link::Direct
                            }
                            _ => Link::Relay,
                        }),
                    })
                    .collect(),
            }
        })
        .collect();
    let error = if s.vip != Some(vip) {
        Some("o serviço do Radmin atribuiu outro IP; religue a VPN".into())
    } else {
        s.interface_error.clone()
    };
    RadminState { ip: vip.to_string(), online: true, error, networks }
}

/// Acrescenta o cabeçalho Ethernet. Os MACs do Radmin derivam do IP, sem ARP.
fn to_frame(p: &[u8], vip: Ipv4Addr) -> Option<Vec<u8>> {
    let (src, dst) = ipv4_addrs(p)?;
    if src != vip || p.len() + 14 > tunnel::MAX_FRAME {
        return None;
    }
    let mac = if dst == Ipv4Addr::BROADCAST || dst == BROADCAST {
        [255; 6]
    } else if dst.is_multicast() {
        let b = dst.octets();
        [1, 0, 0x5e, b[1] & 0x7f, b[2], b[3]]
    } else if dst.octets()[0] == 26 {
        tunnel::mac(dst)
    } else {
        return None;
    };
    Some([&mac[..], &tunnel::mac(vip), &[8, 0], p].concat())
}

/// O adaptador é de camada 3; perguntas ARP são respondidas aqui.
fn arp_reply(f: &[u8], vip: Ipv4Addr) -> Option<Vec<u8>> {
    let (src, dst) = tunnel::arp_endpoints(f)?;
    if f[21] != 1 || dst != vip || src == vip {
        return None;
    }
    let me = tunnel::mac(vip);
    let mut r = Vec::with_capacity(42);
    r.extend_from_slice(&f[22..28]);
    r.extend_from_slice(&me);
    r.extend_from_slice(&[8, 6, 0, 1, 8, 0, 6, 4, 0, 2]);
    r.extend_from_slice(&me);
    r.extend_from_slice(&vip.octets());
    r.extend_from_slice(&f[22..32]);
    Some(r)
}

/// Confere uma identidade salva sem expor o conteúdo.
pub fn check_identity(json: &str) -> Result<()> {
    ensure!(Identity::from_secret(json.as_bytes()).is_ok(), "identidade Radmin inválida");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Ipv4Addr = Ipv4Addr::new(26, 1, 2, 3);
    const B: Ipv4Addr = Ipv4Addr::new(26, 9, 8, 7);

    fn ip(src: Ipv4Addr, dst: Ipv4Addr) -> Vec<u8> {
        let mut p = vec![0; 40];
        p[0] = 0x45;
        p[3] = 40;
        p[12..16].copy_from_slice(&src.octets());
        p[16..20].copy_from_slice(&dst.octets());
        let sum = tunnel::checksum(&p[..20]).to_be_bytes();
        p[10..12].copy_from_slice(&sum);
        p
    }

    #[test]
    fn frames_are_accepted_by_the_protocol_rules() {
        let ok = |dst| {
            let f = to_frame(&ip(A, dst), A).unwrap();
            tunnel::deliver_to(&f, A, tunnel::mac(A), B, tunnel::mac(B))
        };
        assert!(ok(B) && ok(Ipv4Addr::BROADCAST) && ok(BROADCAST));
        assert!(ok(Ipv4Addr::new(239, 255, 255, 250)));
        assert!(!ok(Ipv4Addr::new(26, 5, 5, 5)));
        assert!(to_frame(&ip(B, A), A).is_none());
        assert!(to_frame(&ip(A, Ipv4Addr::new(8, 8, 8, 8)), A).is_none());
    }

    #[test]
    fn answers_arp_only_for_our_address() {
        let ask = |target: Ipv4Addr| {
            let mut f = vec![255; 6];
            f.extend(tunnel::mac(B));
            f.extend([8, 6, 0, 1, 8, 0, 6, 4, 0, 1]);
            f.extend(tunnel::mac(B));
            f.extend(B.octets());
            f.extend([0; 6]);
            f.extend(target.octets());
            f
        };
        let r = arp_reply(&ask(A), A).unwrap();
        assert_eq!(tunnel::arp_endpoints(&r), Some((A, B)));
        assert!(tunnel::deliver_to(&r, A, tunnel::mac(A), B, tunnel::mac(B)));
        assert!(arp_reply(&ask(B), A).is_none());
    }
}
