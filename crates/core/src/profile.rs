//! O que o perfil faz com redes, donos e servidores. Serve ao desktop e ao celular.

use std::net::Ipv4Addr;

use anyhow::{Context, Result, ensure};

use crate::{
    config::{Config, Member, Network, SavedServer},
    hub::ServerCfg,
    ipc::{NetCfg, State},
    net::NetSecret,
    policy::{Policy, supersedes},
};

pub fn tag_of(n: &Network) -> String {
    tag_of_secret(&n.secret)
}

pub fn tag_of_secret(secret: &str) -> String {
    NetSecret::from_hex(secret).map(|s| s.tag()).unwrap_or_default()
}

/// Rede da qual o dono nos tirou.
pub struct Gone {
    pub tag: String,
    pub name: String,
    pub deleted: bool,
}

impl Config {
    pub fn secret_key(&self) -> Result<crate::SecretKey> {
        crate::secret_key(&self.key)
    }

    pub fn my_id(&self) -> String {
        self.secret_key().map(|k| k.public().to_string()).unwrap_or_default()
    }

    pub fn network(&self, tag: &str) -> Option<&Network> {
        self.networks.iter().find(|n| tag_of(n) == tag)
    }

    fn network_mut(&mut self, tag: &str) -> Option<&mut Network> {
        self.networks.iter_mut().find(|n| tag_of(n) == tag)
    }

    pub fn engine_networks(&self) -> Vec<NetCfg> {
        self.networks.iter().filter(|n| n.enabled)
            .map(|n| NetCfg {
                secret: n.secret.clone(),
                members: n.members.iter().map(|m| m.id.clone()).collect(),
                policy: n.policy.clone(),
                book: None,
            })
            .collect()
    }

    pub fn engine_servers(&self) -> Vec<ServerCfg> {
        self.servers.iter().filter(|s| s.enabled).map(|s| s.cfg.clone()).collect()
    }

    /// Acrescenta uma rede cuja chave já foi derivada. Falso se já estava aqui.
    pub fn add_network(&mut self, name: String, secret: &NetSecret, create: bool) -> Result<bool> {
        let (secret, tag) = (secret.to_hex(), secret.tag());
        if self.networks.iter().any(|n| n.secret == secret) {
            return Ok(false);
        }
        // Quem cria a rede vira o dono e assina as regras dela.
        let policy = if create {
            let key = self.secret_key()?;
            Some(Policy::new(tag, &key).sign(&key)?)
        } else {
            None
        };
        self.networks.push(Network { name, secret, enabled: true, members: vec![], policy });
        Ok(true)
    }

    pub fn leave(&mut self, tag: &str) {
        self.networks.retain(|n| tag_of(n) != tag);
    }

    pub fn toggle_network(&mut self, tag: &str) {
        if let Some(n) = self.network_mut(tag) {
            n.enabled = !n.enabled;
        }
    }

    pub fn forget_member(&mut self, tag: &str, id: &str) {
        if let Some(n) = self.network_mut(tag) {
            n.members.retain(|m| m.id != id);
        }
    }

    pub fn policy(&self, tag: &str) -> Option<Policy> {
        self.network(tag)?.policy.as_ref()?.open(tag)
    }

    pub fn owns(&self, tag: &str) -> bool {
        self.policy(tag).is_some_and(|p| p.owner == self.my_id())
    }

    /// Altera as regras de uma rede nossa. Falso se ela não for nossa.
    pub fn edit_policy(&mut self, tag: &str, edit: impl FnOnce(&mut Policy, &[Member])) -> Result<bool> {
        let Some(mut p) = self.policy(tag).filter(|_| self.owns(tag)) else { return Ok(false) };
        let members = self.network(tag).map(|n| n.members.clone()).unwrap_or_default();
        edit(&mut p, &members);
        p.seq += 1;
        let signed = p.sign(&self.secret_key()?)?;
        if let Some(n) = self.network_mut(tag) {
            n.members.retain(|m| !p.banned.contains(&m.id));
            n.policy = Some(signed);
        }
        Ok(true)
    }

    /// Fecha ou reabre a rede. Fechada, só entra quem já é membro.
    pub fn set_closed(&mut self, tag: &str, closed: bool) -> Result<bool> {
        self.edit_policy(tag, |p, members| {
            p.closed = closed;
            p.allowed = members.iter().map(|m| m.id.clone()).collect();
        })
    }

    pub fn kick(&mut self, tag: &str, id: String) -> Result<bool> {
        self.edit_policy(tag, |p, _| {
            p.allowed.retain(|x| *x != id);
            p.banned.push(id);
        })
    }

    pub fn readmit(&mut self, tag: &str) -> Result<bool> {
        self.edit_policy(tag, |p, _| {
            let back = std::mem::take(&mut p.banned);
            p.allowed.extend(back);
        })
    }

    /// Guarda as regras que chegaram. Devolve se algo mudou e as redes que perdemos.
    pub fn apply_policies(&mut self, state: &State) -> (bool, Vec<Gone>) {
        let me = self.my_id();
        let (mut changed, mut gone) = (false, vec![]);
        for (tag, signed) in &state.policies {
            let Some(new) = signed.open(tag) else { continue };
            for n in self.networks.iter_mut().filter(|n| tag_of(n) == *tag) {
                let old = n.policy.as_ref().and_then(|p| p.open(tag));
                if supersedes(old.as_ref(), &new) {
                    n.policy = Some(signed.clone());
                    changed = true;
                    if !new.permits(&me) {
                        gone.push(Gone { tag: tag.clone(), name: n.name.clone(), deleted: new.deleted });
                    }
                }
            }
        }
        (changed, gone)
    }

    /// Guarda quem já foi visto, para listar os ausentes e reconectar mais rápido.
    pub fn remember_members(&mut self, state: &State) -> bool {
        let mut changed = false;
        for n in &mut self.networks {
            let tag = tag_of(n);
            let policy = n.policy.as_ref().and_then(|p| p.open(&tag));
            if let Some(p) = &policy {
                let before = n.members.len();
                n.members.retain(|m| !p.banned.contains(&m.id));
                changed |= n.members.len() != before;
            }
            for p in state.peers.iter().filter(|p| p.networks.contains(&tag)) {
                let m = Member { id: p.id.clone(), name: p.name.clone(), ip: p.ip.clone() };
                match n.members.iter_mut().find(|x| x.id == m.id) {
                    Some(x) if *x == m => {}
                    Some(x) => { *x = m; changed = true; }
                    None => { n.members.push(m); changed = true; }
                }
            }
        }
        changed
    }

    /// Guarda um servidor; se já existe, soma os endereços novos.
    pub fn add_server(&mut self, name: &str, cfg: ServerCfg) {
        match self.servers.iter_mut().find(|s| s.cfg.id == cfg.id) {
            Some(s) => {
                s.enabled = true;
                for a in cfg.addrs {
                    if !s.cfg.addrs.contains(&a) {
                        s.cfg.addrs.push(a);
                    }
                }
                s.cfg.relay = cfg.relay.or(s.cfg.relay.take());
                s.cfg.password = cfg.password.or(s.cfg.password.take());
            }
            None => self.servers.push(SavedServer { name: name.into(), enabled: true, cfg }),
        }
    }

    pub fn remove_server(&mut self, id: &str) {
        self.servers.retain(|s| s.cfg.id != id);
    }

    pub fn toggle_server(&mut self, id: &str) {
        for s in self.servers.iter_mut().filter(|s| s.cfg.id == id) {
            s.enabled = !s.enabled;
        }
    }
}

/// Endereço de servidor digitado à mão: `identidade@host:porta`.
pub fn parse_server(text: &str) -> Result<ServerCfg> {
    let (id, addrs) = text.trim().split_once('@')
        .context("use o formato identidade@endereço:porta")?;
    let id: crate::EndpointId = id.trim().parse().context("identidade do servidor inválida")?;
    let addrs: Vec<String> =
        addrs.split(',').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
    ensure!(!addrs.is_empty(), "falta o endereço do servidor");
    Ok(ServerCfg { id: id.to_string(), addrs, ..Default::default() })
}

/// `10.50.0.0/24`
pub fn parse_subnet(s: &str) -> Result<(Ipv4Addr, u8)> {
    let (ip, p) = s.split_once('/').context("faixa de IPs: use o formato 10.50.0.0/24")?;
    Ok((ip.trim().parse().context("IP inválido")?, p.trim().parse().context("prefixo inválido")?))
}

/// `30m`, `12h` ou `7d` em segundos.
pub fn parse_duration(s: &str) -> Result<u64> {
    let help = "validade: use 30m, 12h ou 7d";
    let (n, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).context(help)?);
    let mult = match unit { "m" => 60, "h" => 3600, "d" => 86400, _ => anyhow::bail!(help) };
    n.parse::<u64>().ok().and_then(|n| n.checked_mul(mult)).filter(|v| *v > 0).context(help)
}

/// Identidade em pedaços, para comparar a olho.
pub fn fingerprint(id: &str) -> String {
    let short: Vec<char> = id.chars().take(24).collect();
    short.chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_rules_travel_between_profiles() {
        let secret = NetSecret::derive("Jogos", "senha bem longa").unwrap();
        let (mut ana, mut bia) = (Config::default(), Config::default());
        assert!(ana.add_network("Jogos".into(), &secret, true).unwrap());
        assert!(!ana.add_network("Jogos".into(), &secret, true).unwrap());
        assert!(bia.add_network("Jogos".into(), &secret, false).unwrap());
        let tag = secret.tag();
        assert!(ana.owns(&tag) && !bia.owns(&tag));
        assert!(!bia.kick(&tag, ana.my_id()).unwrap());
        assert!(ana.kick(&tag, bia.my_id()).unwrap());
        let policies = [(tag.clone(), ana.networks[0].policy.clone().unwrap())].into_iter().collect();
        let (changed, gone) = bia.apply_policies(&State { policies, ..Default::default() });
        assert!(changed && gone.len() == 1 && !gone[0].deleted);
    }

    #[test]
    fn typed_values() {
        let id = Config::default().my_id();
        let s = parse_server(&format!(" {id}@vpn.exemplo.com, 10.0.0.1:99 ")).unwrap();
        assert_eq!((s.id.as_str(), s.addrs.len()), (id.as_str(), 2));
        for bad in ["", "vpn.exemplo.com", "abc@host", &format!("{id}@"), &id] {
            assert!(parse_server(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_duration("7d").unwrap(), 604_800);
        for bad in ["", "7", "d", "0h", "-1d", "7 d", "99999999999999999999d"] {
            assert!(parse_duration(bad).is_err(), "{bad}");
        }
        assert!(parse_subnet("10.50.0.0/24").is_ok() && parse_subnet("10.50.0.0").is_err());
        assert_eq!(fingerprint("abcdef0123"), "abcd ef01 23");
    }
}
