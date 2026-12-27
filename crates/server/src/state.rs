//! O que o servidor guarda e as regras de quem pode fazer o quê.
//!
//! Tudo aqui é síncrono e roda sob uma trava só: usar um convite confere e conta
//! no mesmo passo, e dois usos simultâneos não passam do limite.

use std::{
    collections::{BTreeMap, VecDeque},
    net::Ipv4Addr,
};

use anyhow::{Context, Result, bail, ensure};
use malha_core::{
    hub::{
        AdminEvent, Banned, InviteSpec, InviteState, InviteView, MemberAction, Reply, Request,
        Role, Settings, UserAction,
    },
    net::{overlap, range, valid_subnet},
};
use serde::{Deserialize, Serialize};

const MAX_EVENTS: usize = 1000;
const MAX_INVITES: usize = 500;
const MAX_PENDING: usize = 200;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub settings: Settings,
    pub password: Option<String>,
    pub users: BTreeMap<String, User>,
    pub networks: BTreeMap<String, Network>,
    pub events: VecDeque<AdminEvent>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct User {
    pub name: String,
    pub admin: bool,
    pub banned: bool,
    pub seen: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Network {
    pub name: String,
    pub description: String,
    pub secret: String,
    pub subnet: Ipv4Addr,
    pub prefix: u8,
    pub invite_role: Role,
    pub max_members: u32,
    pub members: BTreeMap<String, Member>,
    #[serde(default)]
    pub banned: BTreeMap<String, Banned>,
    #[serde(default)]
    pub pending: BTreeMap<String, Pending>,
    #[serde(default)]
    pub invites: BTreeMap<String, Invite>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Member {
    pub ip: Ipv4Addr,
    pub role: Role,
    pub suspended: bool,
    pub joined: u64,
    pub invite: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Pending {
    pub name: String,
    pub invite: String,
    pub role: Role,
    pub at: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Invite {
    /// Só o resumo: quem copiar este arquivo não consegue montar o link.
    pub hash: String,
    pub creator: String,
    pub created: u64,
    pub expires: Option<u64>,
    pub uses: u32,
    pub max_uses: Option<u32>,
    pub password: Option<String>,
    pub approval: bool,
    pub role: Role,
    pub revoked: bool,
    pub joined: Vec<String>,
}

pub fn random_hex<const N: usize>() -> String {
    let mut b = [0; N];
    getrandom::fill(&mut b).expect("o sistema não forneceu números aleatórios");
    data_encoding::HEXLOWER.encode(&b)
}

pub fn invite_hash(secret: &str) -> String {
    let key = blake3::derive_key("malha 2026 invite token", secret.as_bytes());
    blake3::Hash::from_bytes(key).to_hex().to_string()
}

fn text(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
}

/// O mesmo que vale para promover alguém: só dá cargo quem está acima dele.
fn may_give(power: Role, role: Role) -> bool {
    role == Role::Member || role < power
}

impl Invite {
    fn state(&self, now: u64) -> InviteState {
        if self.revoked {
            InviteState::Revoked
        } else if self.expires.is_some_and(|t| t <= now) {
            InviteState::Expired
        } else if self.max_uses.is_some_and(|m| self.uses >= m) {
            InviteState::Exhausted
        } else {
            InviteState::Active
        }
    }
}

impl Network {
    fn role(&self, id: &str) -> Option<Role> {
        self.members.get(id).filter(|m| !m.suspended).map(|m| m.role)
    }

    fn free_ip(&self) -> Result<Ipv4Addr> {
        let (first, last) = range(self.subnet, self.prefix);
        let used: std::collections::HashSet<u32> =
            self.members.values().map(|m| m.ip.into()).collect();
        (first + 1..last).find(|i| !used.contains(i)).map(Into::into)
            .context("não há mais IPs livres nesta rede")
    }

    /// Quem sai leva o segredo antigo; os que ficam passam a usar outro.
    fn rotate(&mut self) {
        self.secret = random_hex::<32>();
    }

    /// O convite vale enquanto quem o criou ainda puder criá-lo.
    fn usable(&self, i: &Invite, now: u64) -> bool {
        i.state(now) == InviteState::Active
            && (i.creator == SERVER
                || self.role(&i.creator).is_some_and(|r| r >= self.invite_role && may_give(r, i.role)))
    }

    fn admit(&mut self, id: &str, role: Role, invite: Option<String>, now: u64) -> Result<()> {
        ensure!((self.members.len() as u32) < self.max_members, "a rede está cheia");
        let ip = self.free_ip()?;
        let m = Member { ip, role, suspended: false, joined: now, invite: invite.clone() };
        self.members.insert(id.into(), m);
        if let Some(i) = invite.and_then(|i| self.invites.get_mut(&i)) {
            i.joined.push(id.into());
        }
        Ok(())
    }
}

/// Criador dos convites feitos por quem administra o servidor sem ser membro.
const SERVER: &str = "servidor";

impl State {
    pub fn log(&mut self, actor: &str, text: String, now: u64) {
        let actor = self.users.get(actor).map_or(actor, |u| &u.name).to_string();
        self.events.push_back(AdminEvent { at: now, actor, text });
        while self.events.len() > MAX_EVENTS {
            self.events.pop_front();
        }
    }

    pub fn is_admin(&self, id: &str) -> bool {
        self.users.get(id).is_some_and(|u| u.admin && !u.banned)
    }

    pub fn find_invite(&self, secret: &str) -> Option<(&String, &Network, &String, &Invite)> {
        let hash = invite_hash(secret);
        self.networks.iter().find_map(|(nid, n)| {
            n.invites.iter().find(|(_, i)| i.hash == hash).map(|(iid, i)| (nid, n, iid, i))
        })
    }

    /// Um convite que não serve dá sempre a mesma resposta, sem dizer o motivo.
    pub fn open_invite(&self, secret: &str, now: u64) -> Result<(&String, &Network, &String, &Invite)> {
        self.find_invite(secret).filter(|x| x.1.usable(x.3, now))
            .context("este convite não existe ou não vale mais")
    }

    fn register(&mut self, id: &str, name: &str, now: u64) -> Result<()> {
        ensure!(!self.users.get(id).is_some_and(|u| u.banned), "você foi banido deste servidor");
        let full = self.users.len() as u32 >= self.settings.max_users;
        ensure!(self.users.contains_key(id) || !full, "o servidor está cheio");
        let u = self.users.entry(id.into()).or_default();
        let name = text(name, 64);
        u.name = if name.is_empty() { id.chars().take(8).collect() } else { name };
        u.seen = now;
        Ok(())
    }

    pub fn hello(&mut self, id: &str, name: &str, password_ok: bool, now: u64) -> Result<()> {
        let allowed = self.settings.public || password_ok || self.users.contains_key(id);
        ensure!(allowed, "este servidor é privado: peça um convite ou a senha");
        self.register(id, name, now)
    }

    /// Papel de alguém numa rede; quem administra o servidor vale como dono.
    fn power(&self, who: &str, network: &str) -> Result<Role> {
        let n = self.networks.get(network).context("rede não encontrada")?;
        if self.is_admin(who) {
            return Ok(Role::Owner);
        }
        n.role(who).context("rede não encontrada")
    }

    fn need(&mut self, who: &str, network: &str, min: Role) -> Result<(Role, &mut Network)> {
        let p = self.power(who, network)?;
        ensure!(p >= min, "você não tem permissão para isso");
        Ok((p, self.networks.get_mut(network).context("rede não encontrada")?))
    }

    fn pick_subnet(&self) -> Result<(Ipv4Addr, u8)> {
        let mut b = [0; 2];
        getrandom::fill(&mut b).expect("o sistema não forneceu números aleatórios");
        let start = u16::from_le_bytes(b);
        // Sorteia, para redes de servidores diferentes raramente coincidirem.
        (0..=u16::MAX).map(|i| start.wrapping_add(i).to_be_bytes())
            .filter(|b| b[0] >= 16)
            .map(|b| (Ipv4Addr::new(10, b[0], b[1], 0), 24))
            .find(|s| !self.networks.values().any(|n| overlap(*s, (n.subnet, n.prefix))))
            .context("não há faixa de IP livre")
    }

    fn remove_member(&mut self, network: &str, id: &str) {
        if let Some(n) = self.networks.get_mut(network) {
            n.members.remove(id);
            n.rotate();
        }
    }

    /// Executa um pedido de alguém já aceito. `verified` é o resumo de senha que
    /// a camada de cima acabou de conferir, fora da trava.
    pub fn apply(
        &mut self,
        who: &str,
        r: Request,
        verified: Option<&str>,
        now: u64,
    ) -> Result<Reply> {
        match r {
            Request::Create { name, description, subnet } => {
                ensure!(!self.settings.admins_create || self.is_admin(who),
                    "só administradores do servidor criam redes");
                ensure!((self.networks.len() as u32) < self.settings.max_networks,
                    "o servidor chegou ao limite de redes");
                let name = text(&name, 64);
                ensure!(!name.is_empty(), "dê um nome para a rede");
                let (subnet, prefix) = match subnet {
                    Some((ip, prefix)) => {
                        ensure!(valid_subnet(ip, prefix),
                            "use uma faixa privada, como 10.50.0.0/24, com prefixo de 8 a 29");
                        let s = (Ipv4Addr::from(range(ip, prefix).0), prefix);
                        ensure!(!self.networks.values().any(|n| overlap(s, (n.subnet, n.prefix))),
                            "essa faixa de IP já é usada por outra rede deste servidor");
                        s
                    }
                    None => self.pick_subnet()?,
                };
                let mut n = Network {
                    name: name.clone(),
                    description: text(&description, 500),
                    secret: random_hex::<32>(),
                    subnet,
                    prefix,
                    invite_role: Role::Admin,
                    max_members: 250,
                    members: Default::default(),
                    banned: Default::default(),
                    pending: Default::default(),
                    invites: Default::default(),
                };
                n.admit(who, Role::Owner, None, now)?;
                let id = random_hex::<8>();
                self.networks.insert(id.clone(), n);
                self.log(who, format!("criou a rede {name}"), now);
                Ok(Reply::Network(id))
            }
            Request::Edit { network, name, description, invite_role, max_members } => {
                let (_, n) = self.need(who, &network, Role::Admin)?;
                let name = text(&name, 64);
                ensure!(!name.is_empty(), "dê um nome para a rede");
                ensure!((1..=5000).contains(&max_members), "limite de membros inválido");
                n.description = text(&description, 500);
                (n.name, n.invite_role, n.max_members) = (name.clone(), invite_role, max_members);
                self.log(who, format!("editou a rede {name}"), now);
                Ok(Reply::Ok)
            }
            Request::Delete { network } => {
                self.need(who, &network, Role::Owner)?;
                let n = self.networks.remove(&network).context("rede não encontrada")?;
                self.log(who, format!("excluiu a rede {}", n.name), now);
                Ok(Reply::Ok)
            }
            Request::Leave { network } => {
                let n = self.networks.get(&network).context("rede não encontrada")?;
                let m = n.members.get(who).context("rede não encontrada")?;
                ensure!(m.role != Role::Owner, "passe a rede para outra pessoa ou exclua a rede");
                ensure!(!m.suspended, "você está suspenso nesta rede");
                let name = n.name.clone();
                self.remove_member(&network, who);
                self.log(who, format!("saiu da rede {name}"), now);
                Ok(Reply::Ok)
            }
            Request::Member { network, id, action } => self.member(who, &network, &id, action, now),
            Request::Bans { network } => {
                let (_, n) = self.need(who, &network, Role::Admin)?;
                Ok(Reply::Bans(n.banned.values().cloned().collect()))
            }
            Request::Pending { network } => {
                let (_, n) = self.need(who, &network, Role::Admin)?;
                Ok(Reply::Bans(n.pending.iter()
                    .map(|(id, p)| Banned { id: id.clone(), name: p.name.clone(), at: p.at })
                    .collect()))
            }
            Request::Decide { network, id, accept } => {
                let (power, n) = self.need(who, &network, Role::Admin)?;
                let p = n.pending.remove(&id).context("esse pedido não existe mais")?;
                if accept {
                    ensure!(may_give(power, p.role), "só o dono pode aprovar alguém com esse cargo");
                    n.admit(&id, p.role, Some(p.invite), now)?;
                } else if let Some(i) = n.invites.get_mut(&p.invite) {
                    i.uses = i.uses.saturating_sub(1);
                }
                let verb = if accept { "aprovou" } else { "recusou" };
                let text = format!("{verb} a entrada de {} em {}", p.name, n.name);
                self.log(who, text, now);
                Ok(Reply::Ok)
            }
            Request::InviteCreate { network, spec } => self.invite(who, &network, spec, now),
            Request::Invites { network } => {
                let power = self.power(who, &network)?;
                let n = &self.networks[&network];
                ensure!(power >= n.invite_role, "você não tem permissão para isso");
                let all = power >= Role::Admin;
                let name = |id: &str| self.users.get(id).map_or(id, |u| &u.name).to_string();
                Ok(Reply::Invites(n.invites.iter().filter(|(_, i)| all || i.creator == who)
                    .map(|(id, i)| InviteView {
                        id: id.clone(),
                        creator: i.creator.clone(),
                        creator_name: name(&i.creator),
                        created: i.created,
                        expires: i.expires,
                        uses: i.uses,
                        max_uses: i.max_uses,
                        password: i.password.is_some(),
                        approval: i.approval,
                        role: i.role,
                        state: match i.state(now) {
                            InviteState::Active if !n.usable(i, now) => InviteState::Revoked,
                            s => s,
                        },
                        joined: if all { i.joined.iter().map(|j| name(j)).collect() } else { vec![] },
                    })
                    .collect()))
            }
            Request::InviteEdit { network, invite, ttl, max_uses } => {
                let i = self.own_invite(who, &network, &invite)?;
                ensure!(!i.revoked, "este convite foi revogado");
                i.expires = ttl.map(|t| now.saturating_add(t));
                i.max_uses = max_uses;
                self.log(who, format!("editou o convite {invite}"), now);
                Ok(Reply::Ok)
            }
            Request::InviteRevoke { network, invite: Some(invite) } => {
                self.own_invite(who, &network, &invite)?.revoked = true;
                self.log(who, format!("revogou o convite {invite}"), now);
                Ok(Reply::Ok)
            }
            Request::InviteRevoke { network, invite: None } => {
                let (_, n) = self.need(who, &network, Role::Admin)?;
                n.invites.values_mut().for_each(|i| i.revoked = true);
                let text = format!("revogou todos os convites de {}", n.name);
                self.log(who, text, now);
                Ok(Reply::Ok)
            }
            Request::Redeem { secret, name, .. } => self.redeem(who, &secret, &name, verified, now),
            Request::User { id, action } => {
                ensure!(self.is_admin(who), "você não tem permissão para isso");
                ensure!(id != who, "não dá para fazer isso com você mesmo");
                let u = self.users.get_mut(&id).context("usuário não encontrado")?;
                let name = u.name.clone();
                let text = match action {
                    UserAction::Admin(on) => {
                        u.admin = on;
                        format!("{} {name} como administrador", if on { "pôs" } else { "tirou" })
                    }
                    UserAction::Ban(on) => {
                        u.banned = on;
                        u.admin &= !on;
                        if on {
                            self.drop_user(&id)?;
                        }
                        format!("{} {name} no servidor", if on { "baniu" } else { "perdoou" })
                    }
                    UserAction::Remove => {
                        ensure!(!u.banned, "tire o banimento antes de remover");
                        self.drop_user(&id)?;
                        self.users.remove(&id);
                        format!("removeu {name} do servidor")
                    }
                };
                self.log(who, text, now);
                Ok(Reply::Ok)
            }
            Request::Settings => {
                ensure!(self.is_admin(who), "você não tem permissão para isso");
                Ok(Reply::Settings(self.settings.clone()))
            }
            Request::SetSettings(s) => {
                ensure!(self.is_admin(who), "você não tem permissão para isso");
                self.settings = check_settings(s)?;
                self.log(who, "mudou as configurações do servidor".into(), now);
                Ok(Reply::Ok)
            }
            Request::Events => {
                ensure!(self.is_admin(who), "você não tem permissão para isso");
                Ok(Reply::Events(self.events.iter().rev().cloned().collect()))
            }
            Request::Export => {
                ensure!(self.is_admin(who), "você não tem permissão para isso");
                self.log(who, "exportou a cópia de segurança".into(), now);
                Ok(Reply::Export(serde_json::to_string_pretty(self)?))
            }
            Request::Import(data) => {
                ensure!(self.is_admin(who), "você não tem permissão para isso");
                let me = self.users.get(who).cloned().unwrap_or_default();
                let mut new: State = serde_json::from_str(&data)
                    .map_err(|_| anyhow::anyhow!("isto não é uma cópia de segurança da Malha"))?;
                new.settings = check_settings(new.settings)?;
                // Quem restaura não pode ficar trancado do lado de fora.
                new.users.insert(who.into(), me);
                *self = new;
                self.log(who, "restaurou uma cópia de segurança".into(), now);
                Ok(Reply::Ok)
            }
            _ => bail!("pedido inesperado"),
        }
    }

    /// Tira alguém de todas as redes; uma rede não pode ficar sem dono.
    fn drop_user(&mut self, id: &str) -> Result<()> {
        let owned = self.networks.values()
            .find(|n| n.members.get(id).is_some_and(|m| m.role == Role::Owner));
        if let Some(n) = owned {
            bail!("essa pessoa é dona da rede {}: troque o dono ou exclua a rede", n.name);
        }
        let list: Vec<String> = self.networks.iter()
            .filter(|(_, n)| n.members.contains_key(id)).map(|(k, _)| k.clone()).collect();
        list.iter().for_each(|n| self.remove_member(n, id));
        self.networks.values_mut().for_each(|n| { n.pending.remove(id); });
        Ok(())
    }

    fn member(&mut self, who: &str, network: &str, id: &str, a: MemberAction, now: u64) -> Result<Reply> {
        let label = self.users.get(id).map_or(id, |u| &u.name).to_string();
        let (power, n) = self.need(who, network, Role::Admin)?;
        let net = n.name.clone();
        if a == MemberAction::Unban {
            n.banned.remove(id).context("essa pessoa não está banida")?;
            self.log(who, format!("perdoou {label} em {net}"), now);
            return Ok(Reply::Ok);
        }
        let target = n.members.get(id).context("membro não encontrado")?.role;
        // Ninguém mexe em quem tem o mesmo papel ou maior; o dono só muda ao passar a rede.
        let transfer = a == MemberAction::Role(Role::Owner);
        let ip_only = matches!(a, MemberAction::Ip(_));
        ensure!(target < power || ip_only && target <= power, "você não tem permissão para isso");
        ensure!(target != Role::Owner || ip_only, "o dono só muda ao passar a rede para outra pessoa");
        let text = match a {
            MemberAction::Kick | MemberAction::Ban => {
                if a == MemberAction::Ban {
                    let b = Banned { id: id.into(), name: label.clone(), at: now };
                    n.banned.insert(id.into(), b);
                }
                n.members.remove(id);
                n.rotate();
                let verb = if a == MemberAction::Ban { "baniu" } else { "expulsou" };
                format!("{verb} {label} de {net}")
            }
            MemberAction::Suspend(on) => {
                n.members.get_mut(id).context("membro não encontrado")?.suspended = on;
                if on {
                    n.rotate();
                }
                format!("{} {label} em {net}", if on { "suspendeu" } else { "liberou" })
            }
            MemberAction::Role(role) => {
                ensure!(role < power || transfer && power == Role::Owner,
                    "você não tem permissão para isso");
                if transfer {
                    n.members.values_mut().filter(|m| m.role == Role::Owner)
                        .for_each(|m| m.role = Role::Admin);
                }
                n.members.get_mut(id).context("membro não encontrado")?.role = role;
                format!("mudou o papel de {label} em {net}")
            }
            MemberAction::Ip(ip) => {
                let (first, last) = range(n.subnet, n.prefix);
                let v = u32::from(ip);
                ensure!(v > first && v < last, "o IP está fora da faixa da rede");
                ensure!(!n.members.iter().any(|(k, m)| k != id && m.ip == ip),
                    "outro membro já usa esse IP");
                n.members.get_mut(id).context("membro não encontrado")?.ip = ip;
                format!("mudou o IP de {label} em {net} para {ip}")
            }
            MemberAction::Unban => unreachable!(),
        };
        self.log(who, text, now);
        Ok(Reply::Ok)
    }

    fn own_invite(&mut self, who: &str, network: &str, invite: &str) -> Result<&mut Invite> {
        let power = self.power(who, network)?;
        let n = self.networks.get_mut(network).context("rede não encontrada")?;
        ensure!(power >= n.invite_role, "você não tem permissão para isso");
        n.invites.get_mut(invite).filter(|i| power >= Role::Admin || i.creator == who)
            .context("convite não encontrado")
    }

    fn invite(&mut self, who: &str, network: &str, spec: InviteSpec, now: u64) -> Result<Reply> {
        let power = self.power(who, network)?;
        let n = self.networks.get_mut(network).context("rede não encontrada")?;
        ensure!(power >= n.invite_role, "você não tem permissão para criar convites");
        ensure!(may_give(power, spec.role),
            "um convite não pode dar mais permissão do que a sua");
        ensure!(spec.max_uses != Some(0) && spec.ttl != Some(0), "limite inválido");
        if n.invites.len() >= MAX_INVITES {
            n.invites.retain(|_, i| i.state(now) == InviteState::Active);
        }
        ensure!(n.invites.len() < MAX_INVITES, "convites demais: revogue alguns");
        let (id, secret) = (random_hex::<6>(), random_hex::<16>());
        let creator = if n.members.contains_key(who) { who } else { SERVER };
        n.invites.insert(id.clone(), Invite {
            hash: invite_hash(&secret),
            creator: creator.into(),
            created: now,
            expires: spec.ttl.map(|t| now.saturating_add(t)),
            uses: 0,
            max_uses: spec.max_uses,
            // Quem chama já trocou a senha pelo resumo dela.
            password: spec.password,
            approval: spec.approval,
            role: spec.role,
            revoked: false,
            joined: vec![],
        });
        let text = format!("criou o convite {id} para {}", n.name);
        self.log(who, text, now);
        Ok(Reply::Invite { id, token: secret })
    }

    fn redeem(&mut self, who: &str, secret: &str, name: &str, verified: Option<&str>, now: u64) -> Result<Reply> {
        let (nid, _, iid, i) = self.open_invite(secret, now)?;
        let (nid, iid, i) = (nid.clone(), iid.clone(), i.clone());
        ensure!(i.password.as_deref() == verified, "senha do convite incorreta");
        self.register(who, name, now)?;
        let user = self.users[who].name.clone();
        let n = self.networks.get_mut(&nid).context("rede não encontrada")?;
        ensure!(!n.banned.contains_key(who), "você foi banido desta rede");
        if n.members.contains_key(who) {
            return Ok(Reply::Joined { network: nid, pending: false });
        }
        if n.pending.contains_key(who) {
            return Ok(Reply::Joined { network: nid, pending: true });
        }
        if i.approval {
            ensure!(n.pending.len() < MAX_PENDING, "há pedidos demais esperando aprovação");
            let p = Pending { name: user.clone(), invite: iid.clone(), role: i.role, at: now };
            n.pending.insert(who.into(), p);
        } else {
            n.admit(who, i.role, Some(iid.clone()), now)?;
        }
        n.invites.get_mut(&iid).context("convite não encontrado")?.uses += 1;
        let verb = if i.approval { "pediu para entrar" } else { "entrou" };
        let text = format!("{verb} em {} pelo convite {iid}", n.name);
        self.log(who, text, now);
        Ok(Reply::Joined { network: nid, pending: i.approval })
    }
}

pub fn check_settings(mut s: Settings) -> Result<Settings> {
    s.name = text(&s.name, 64);
    s.description = text(&s.description, 500);
    ensure!(!s.name.is_empty(), "dê um nome para o servidor");
    ensure!(s.port != 0, "a porta do servidor não pode ser zero");
    ensure!(s.max_users > 0 && s.max_networks > 0, "os limites precisam ser maiores que zero");
    s.addrs.retain(|a| !a.trim().is_empty());
    for a in &mut s.addrs {
        *a = a.trim().to_string();
        let ok = a.len() <= 255
            && a.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c));
        ensure!(ok, "endereço inválido: use host ou host:porta");
        let has_port = a.rsplit_once(':').is_some_and(|x| x.1.parse::<u16>().is_ok())
            && (a.starts_with('[') || a.matches(':').count() == 1);
        if !has_port {
            *a = format!("{a}:{}", s.port);
        }
    }
    for (u, name) in [(&mut s.relay, "relay"), (&mut s.web, "página")] {
        *u = u.take().map(|u| u.trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty());
        if let Some(u) = u {
            let ok = (u.starts_with("https://") || u.starts_with("http://"))
                && !u.contains(['"', '<', '>', ' ', '|', ',']);
            ensure!(ok, "endereço do {name} inválido: comece com https://");
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> (State, String) {
        let mut s = State::default();
        s.users.insert("chefe".into(), User { admin: true, name: "chefe".into(), ..Default::default() });
        let r = Request::Create { name: "Casa".into(), description: String::new(), subnet: None };
        let Reply::Network(id) = s.apply("chefe", r, None, 10).unwrap() else { panic!() };
        (s, id)
    }

    fn invite(s: &mut State, who: &str, network: &str, spec: InviteSpec) -> Result<(String, String)> {
        let r = Request::InviteCreate { network: network.into(), spec };
        match s.apply(who, r, None, 10)? {
            Reply::Invite { id, token } => Ok((id, token)),
            _ => panic!(),
        }
    }

    fn redeem(s: &mut State, who: &str, secret: &str, now: u64) -> Result<Reply> {
        s.apply(who, Request::Redeem { secret: secret.into(), password: None, name: who.into() }, None, now)
    }

    #[test]
    fn invites_respect_uses_time_and_revocation() {
        let (mut s, n) = state();
        let (_, t) = invite(&mut s, "chefe", &n, InviteSpec { max_uses: Some(2), ..Default::default() }).unwrap();
        redeem(&mut s, "a", &t, 11).unwrap();
        // Entrar de novo não gasta outro uso.
        redeem(&mut s, "a", &t, 11).unwrap();
        redeem(&mut s, "b", &t, 11).unwrap();
        assert!(redeem(&mut s, "c", &t, 11).is_err());

        let (_, t) = invite(&mut s, "chefe", &n, InviteSpec { ttl: Some(60), ..Default::default() }).unwrap();
        assert!(redeem(&mut s, "c", &t, 70).is_err());
        redeem(&mut s, "c", &t, 69).unwrap();

        let (id, t) = invite(&mut s, "chefe", &n, InviteSpec::default()).unwrap();
        s.apply("chefe", Request::InviteRevoke { network: n.clone(), invite: Some(id) }, None, 12).unwrap();
        assert!(redeem(&mut s, "d", &t, 12).is_err());
        assert!(redeem(&mut s, "d", "inventado", 12).is_err());
        // O arquivo guarda só o resumo.
        assert!(!serde_json::to_string(&s).unwrap().contains(&t));
        let ips: std::collections::HashSet<_> = s.networks[&n].members.values().map(|m| m.ip).collect();
        assert_eq!(ips.len(), 4);
    }

    #[test]
    fn nobody_climbs_above_their_role() {
        let (mut s, n) = state();
        let (_, t) = invite(&mut s, "chefe", &n, InviteSpec::default()).unwrap();
        ["a", "b", "adm"].iter().for_each(|w| { redeem(&mut s, w, &t, 11).unwrap(); });
        let act = |id: &str, action| Request::Member { network: n.clone(), id: id.into(), action };
        s.apply("chefe", act("adm", MemberAction::Role(Role::Admin)), None, 12).unwrap();

        assert!(invite(&mut s, "a", &n, InviteSpec::default()).is_err());
        for (who, r) in [
            ("a", act("b", MemberAction::Kick)),
            ("adm", act("chefe", MemberAction::Kick)),
            ("adm", act("a", MemberAction::Role(Role::Owner))),
            ("adm", act("a", MemberAction::Role(Role::Admin))),
            ("adm", Request::Delete { network: n.clone() }),
            ("adm", Request::Settings),
            ("adm", Request::Export),
            ("a", Request::User { id: "a".into(), action: UserAction::Admin(true) }),
            ("de-fora", Request::Invites { network: n.clone() }),
        ] {
            assert!(s.apply(who, r, None, 12).is_err(), "{who}");
        }
        // Nem por convite se dá um cargo que não se pode dar diretamente.
        for role in [Role::Owner, Role::Admin] {
            assert!(invite(&mut s, "adm", &n, InviteSpec { role, ..Default::default() }).is_err());
        }
        let spec = InviteSpec { role: Role::Admin, approval: true, ..Default::default() };
        let (_, t) = invite(&mut s, "chefe", &n, spec).unwrap();
        redeem(&mut s, "quase", &t, 12).unwrap();
        let ok = Request::Decide { network: n.clone(), id: "quase".into(), accept: true };
        assert!(s.clone().apply("adm", ok.clone(), None, 12).is_err());
        s.apply("chefe", ok, None, 12).unwrap();

        // Convite de quem perdeu o cargo deixa de valer.
        let (_, t) = invite(&mut s, "adm", &n, InviteSpec::default()).unwrap();
        s.apply("chefe", act("adm", MemberAction::Role(Role::Member)), None, 13).unwrap();
        assert!(redeem(&mut s, "novo", &t, 13).is_err());
    }

    #[test]
    fn a_ban_holds_and_changes_the_secret() {
        let (mut s, n) = state();
        let (_, t) = invite(&mut s, "chefe", &n, InviteSpec::default()).unwrap();
        redeem(&mut s, "a", &t, 11).unwrap();
        let before = s.networks[&n].secret.clone();
        let act = |action| Request::Member { network: n.clone(), id: "a".into(), action };
        s.apply("chefe", act(MemberAction::Ban), None, 12).unwrap();
        assert_ne!(before, s.networks[&n].secret);
        assert!(redeem(&mut s, "a", &t, 12).is_err());
        s.apply("chefe", act(MemberAction::Unban), None, 13).unwrap();
        redeem(&mut s, "a", &t, 13).unwrap();
        let r = Request::User { id: "a".into(), action: UserAction::Ban(true) };
        s.apply("chefe", r, None, 14).unwrap();
        assert!(redeem(&mut s, "a", &t, 14).is_err() && !s.networks[&n].members.contains_key("a"));
    }

    #[test]
    fn approval_and_password() {
        let (mut s, n) = state();
        let spec = InviteSpec { approval: true, max_uses: Some(1), ..Default::default() };
        let (_, t) = invite(&mut s, "chefe", &n, spec).unwrap();
        assert!(matches!(redeem(&mut s, "a", &t, 11).unwrap(), Reply::Joined { pending: true, .. }));
        assert!(!s.networks[&n].members.contains_key("a") && redeem(&mut s, "b", &t, 11).is_err());
        let decide = |id: &str, accept| Request::Decide { network: n.clone(), id: id.into(), accept };
        s.apply("chefe", decide("a", false), None, 12).unwrap();
        // A recusa devolve o uso.
        redeem(&mut s, "b", &t, 12).unwrap();
        s.apply("chefe", decide("b", true), None, 12).unwrap();
        assert!(s.networks[&n].members.contains_key("b"));

        let spec = InviteSpec { password: Some("resumo".into()), ..Default::default() };
        let (_, t) = invite(&mut s, "chefe", &n, spec).unwrap();
        assert!(redeem(&mut s, "c", &t, 13).is_err());
        let r = Request::Redeem { secret: t, password: None, name: "c".into() };
        s.apply("c", r, Some("resumo"), 13).unwrap();
    }

    #[test]
    fn subnets_do_not_collide() {
        let (mut s, _) = state();
        let mut create = |ip: [u8; 4], p| {
            let r = Request::Create { name: "x".into(), description: String::new(), subnet: Some((ip.into(), p)) };
            s.apply("chefe", r, None, 10)
        };
        create([192, 168, 50, 7], 24).unwrap();
        for (ip, p) in [([192, 168, 0, 0], 16), ([192, 168, 50, 128], 25), ([8, 8, 8, 0], 24), ([10, 0, 0, 0], 31)] {
            assert!(create(ip, p).is_err(), "{ip:?}");
        }
        for _ in 0..50 {
            let r = Request::Create { name: "y".into(), description: String::new(), subnet: None };
            s.apply("chefe", r, None, 10).unwrap();
        }
    }
}
