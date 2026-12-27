//! O que a tela mostra. Nenhum segredo de rede ou de servidor sai daqui.

use malha_core::{
    hub::Role,
    ipc::Link,
    profile::{fingerprint, tag_of, tag_of_secret},
};
use serde_json::{Value, json};

use crate::App;

fn link(l: Option<Link>) -> &'static str {
    match l {
        Some(Link::Direct) => "direct",
        Some(Link::Relay) => "relay",
        None => "",
    }
}

impl App {
    /// Manda a tela nova, se mudou. Com a tela apagada, só o que vai na notificação.
    pub(crate) fn show(&mut self) {
        let s = &self.state;
        let error = s.error.clone();
        let brief = format!("{} {} {error:?} {}", s.power, s.online, s.peers.len());
        if !self.visible && brief == self.last.0 {
            return;
        }
        let v = self.view().to_string();
        if v != self.last.1 {
            self.emit(json!({ "view": self.view() }));
        }
        self.last = (brief, v);
        self.notice = None;
    }

    fn view(&self) -> Value {
        let (c, s, me) = (&self.config, &self.state, self.config.my_id());
        let peer = |id: &str, tag: &str| {
            s.peers.iter().find(|p| p.id == id && p.networks.iter().any(|t| t == tag))
        };
        let member = |id: &str, name: &str, ip: String, tag: &str| {
            let p = peer(id, tag);
            json!({
                "id": id, "name": name, "ip": ip, "online": p.is_some(),
                "link": link(p.map(|p| p.link)), "ping": p.map(|p| p.rtt_ms), "loss": p.map(|p| p.loss),
                "rx": p.map(|p| p.rx), "tx": p.map(|p| p.tx),
            })
        };
        let mut networks: Vec<Value> = c.networks.iter().map(|n| {
            let tag = tag_of(n);
            let policy = c.policy(&tag);
            let members: Vec<_> = n.members.iter().map(|m| {
                let mut v = member(&m.id, &m.name, m.ip.clone(), &tag);
                v["owner"] = json!(policy.as_ref().is_some_and(|p| p.owner == m.id));
                v
            }).collect();
            json!({
                "kind": "p2p", "tag": tag, "name": n.name, "enabled": n.enabled,
                "owner": policy.as_ref().is_some_and(|p| p.owner == me),
                "closed": policy.as_ref().is_some_and(|p| p.closed),
                "banned": policy.as_ref().map_or(0, |p| p.banned.len()),
                "ip": s.ip, "members": members,
            })
        }).collect();
        for (server, n) in s.servers.iter().flat_map(|h| h.snapshot.networks.iter().map(move |n| (h, n))) {
            let tag = tag_of_secret(&n.secret);
            let members: Vec<_> = n.members.iter().filter(|m| m.id != me).map(|m| {
                let mut v = member(&m.id, &m.name, m.ip.to_string(), &tag);
                v["owner"] = json!(m.role == Role::Owner);
                v["role"] = json!(m.role);
                v["suspended"] = json!(m.suspended);
                v
            }).collect();
            networks.push(json!({
                "kind": "server", "tag": tag, "id": n.id, "server": server.id,
                "server_online": server.online, "name": n.name, "description": n.description,
                "enabled": true, "owner": n.role == Role::Owner, "admin": n.role >= Role::Admin,
                "role": n.role, "can_invite": n.role >= n.invite_role, "invite_role": n.invite_role,
                "max_members": n.max_members, "pending": n.pending,
                "ip": n.ip, "range": format!("{}/{}", n.subnet, n.prefix), "members": members,
            }));
        }
        for n in s.radmin.iter().flat_map(|r| &r.networks) {
            let members: Vec<_> = n.members.iter().map(|m| json!({
                "id": m.id, "name": m.name, "ip": m.ip, "online": m.online,
                "link": link(m.link), "owner": m.admin,
            })).collect();
            networks.push(json!({
                "kind": "radmin", "tag": n.id, "name": n.name, "enabled": !n.pending,
                "owner": n.admin, "members": members,
            }));
        }
        let servers: Vec<_> = c.servers.iter().map(|x| {
            let live = s.servers.iter().find(|h| h.id == x.cfg.id);
            let snap = live.map(|h| &h.snapshot);
            let name = snap.map(|s| s.info.name.clone()).filter(|n| !n.is_empty());
            json!({
                "id": x.cfg.id, "name": name.unwrap_or_else(|| x.name.clone()),
                "fingerprint": fingerprint(&x.cfg.id), "enabled": x.enabled,
                "online": live.is_some_and(|h| h.online), "error": live.and_then(|h| h.error.clone()),
                "description": snap.map(|s| s.info.description.clone()),
                "admin": snap.is_some_and(|s| s.admin), "can_create": snap.is_some_and(|s| s.can_create),
            })
        }).collect();
        let (mut look, mut script_error) = (None, self.script.error.clone());
        if c.script {
            let app = malha_script::app_data(c, s, false, &self.script.vars);
            match self.script.look(&app, &c.look) {
                Ok(l) => look = l,
                Err(e) => script_error = Some(e),
            }
        }
        json!({
            "id": me, "name": c.name, "ip": s.ip, "power": s.power, "wanted": c.power,
            "online": s.online, "error": s.error, "notice": self.notice,
            "networks": networks, "servers": servers,
            "look": look.as_ref().unwrap_or(&c.look),
            "options": {
                "independent": c.independent, "shield": c.shield,
                "notifications": c.notifications, "english": c.english,
                "radmin": c.radmin, "radmin_relay": c.radmin_relay, "host": c.host,
                "script": c.script,
            },
            "radmin": s.radmin.as_ref().map(|r| json!({ "online": r.online, "ip": r.ip, "error": r.error })),
            "script_text": self.script.text, "script_error": script_error,
            "host_error": self.host_error.lock().unwrap().clone(),
        })
    }
}
