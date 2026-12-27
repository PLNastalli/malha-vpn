//! Estado compartilhado entre as janelas.

use std::collections::{HashMap, HashSet};

use gpui::{AppContext as _, Context, SystemNotification};
use malha_core::{
    hub::Reply,
    config::{Config, Member, Network},
    ipc::{
        ChatTarget, NetCfg, PeerView, RadminNet, RadminRequest, State, ToEngine, ToUi,
    },
    net::NetSecret,
    policy::Policy,
};
use tokio::sync::{mpsc, oneshot};

use crate::{
    bridge::{self, Event},
    live::Live,
    script::Script,
    servers::Host,
};

pub struct Message {
    pub mine: bool,
    pub name: String,
    pub text: String,
}

pub struct Model {
    pub config: Config,
    pub state: State,
    pub starting: bool,
    pub error: Option<String>,
    /// Aviso que fica até ser clicado.
    pub notice: Option<String>,
    pub chats: HashMap<ChatTarget, Vec<Message>>,
    pub unread: HashSet<ChatTarget>,
    /// Conversa visível na janela de chat ativa.
    pub viewing: Option<ChatTarget>,
    pub host: Host,
    pub(crate) hub_requests: HashMap<u64, oneshot::Sender<Result<Reply, String>>>,
    pub script: Script,
    pub script_error: Option<String>,
    pub live: Live,
    pub(crate) engine: Option<mpsc::UnboundedSender<ToEngine>>,
    pub(crate) next_request: u64,
    requests: HashMap<u64, oneshot::Sender<Result<(), String>>>,
}

pub fn tag_of(n: &Network) -> String {
    tag_of_secret(&n.secret)
}

pub fn tag_of_secret(secret: &str) -> String {
    NetSecret::from_hex(secret).map(|s| s.tag()).unwrap_or_default()
}

impl Model {
    pub fn new(config: Config, cx: &mut Context<Self>) -> Self {
        let mut m = Self {
            state: State::default(),
            starting: false,
            error: None,
            notice: None,
            chats: HashMap::new(),
            unread: HashSet::new(),
            viewing: None,
            host: Host::default(),
            hub_requests: HashMap::new(),
            script: Script::default(),
            script_error: None,
            live: Live::default(),
            engine: None,
            next_request: 1,
            requests: HashMap::new(),
            config,
        };
        if m.script_on() {
            m.script.reload();
        }
        Self::start_live(cx);
        if m.config.host {
            m.start_host();
        }
        if m.config.power {
            m.start_engine(cx);
        }
        m
    }

    pub fn t(&self, pt: &'static str, en: &'static str) -> &'static str {
        if self.config.english { en } else { pt }
    }

    pub fn save(&mut self) {
        if let Err(e) = self.config.save() {
            self.error = Some(format!("{e:#}"));
        }
    }

    pub(crate) fn send(&self, m: ToEngine) {
        if let Some(e) = &self.engine {
            let _ = e.send(m);
        }
    }

    fn start_engine(&mut self, cx: &mut Context<Self>) {
        let (tx, mut rx) = bridge::start();
        self.engine = Some(tx);
        self.starting = true;
        self.error = None;
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.recv().await {
                let down = matches!(ev, Event::Down(_));
                if this.update(cx, |m, cx| m.on_event(ev, cx)).is_err() || down {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_event(&mut self, ev: Event, cx: &mut Context<Self>) {
        match ev {
            Event::Up => {
                self.send(ToEngine::Setup {
                    key: self.config.key.clone(),
                    tun: !bridge::no_tun(),
                });
                self.send(ToEngine::Name(self.config.name.clone()));
                self.push_networks();
                self.push_radmin();
                self.push_servers();
                self.send(ToEngine::Shield(self.config.shield));
                self.send(ToEngine::Firewall(self.config.firewall));
                self.send(ToEngine::Power(self.config.power));
            }
            Event::Down(why) => {
                self.engine = None;
                self.starting = false;
                self.state.power = false;
                self.state.online = false;
                self.state.peers.clear();
                self.state.radmin = None;
                self.requests.clear();
                self.hub_requests.clear();
                self.state.servers.clear();
                self.config.power = false;
                self.error = (!why.is_empty()).then_some(why);
            }
            Event::Msg(ToUi::State(s)) => {
                if s.power || s.error.is_some() {
                    self.starting = false;
                }
                self.error = s.error.clone();
                let before = std::mem::replace(&mut self.state, s);
                self.apply_policies();
                self.remember_members();
                self.emit_changes(&before, cx);
            }
            Event::Msg(ToUi::HubReply { id, reply }) => {
                if let Some(tx) = self.hub_requests.remove(&id) {
                    let _ = tx.send(match reply {
                        Reply::Error(e) => Err(e),
                        r => Ok(r),
                    });
                }
            }
            Event::Msg(ToUi::RadminIdentity(identity)) => {
                self.config.radmin_identity = Some(identity);
                self.save();
            }
            Event::Msg(ToUi::RadminResult { id, message, error }) => {
                let r = if error { Err(message) } else { Ok(()) };
                if let Some(tx) = self.requests.remove(&id) {
                    let _ = tx.send(r);
                } else if let Err(e) = r {
                    self.error = Some(e);
                }
            }
            Event::Msg(ToUi::Chat { target, name, text, .. }) => {
                if self.viewing.as_ref() != Some(&target) {
                    self.unread.insert(target.clone());
                    if self.config.notifications {
                        cx.show_system_notification(SystemNotification {
                            tag: "malha-chat".into(),
                            title: name.clone().into(),
                            body: text.chars().take(200).collect::<String>().into(),
                            actions: vec![],
                        });
                    }
                }
                let data = [("nome", &name), ("texto", &text)];
                let data = data.map(|(k, v)| (k.into(), v.clone().into())).into_iter().collect();
                self.emit("mensagem", data, cx);
                self.add_message(target, Message { mine: false, name, text });
            }
        }
        cx.notify();
    }

    fn add_message(&mut self, target: ChatTarget, m: Message) {
        let log = self.chats.entry(target).or_default();
        log.push(m);
        if log.len() > 500 {
            log.remove(0);
        }
    }

    /// Guarda quem já foi visto, para listar os ausentes e reconectar mais rápido.
    fn remember_members(&mut self) {
        let mut changed = false;
        for n in &mut self.config.networks {
            let tag = tag_of(n);
            let policy = n.policy.as_ref().and_then(|p| p.open(&tag));
            if let Some(p) = &policy {
                let before = n.members.len();
                n.members.retain(|m| !p.banned.contains(&m.id));
                changed |= n.members.len() != before;
            }
            for p in self.state.peers.iter().filter(|p| p.networks.contains(&tag)) {
                let m = Member { id: p.id.clone(), name: p.name.clone(), ip: p.ip.clone() };
                match n.members.iter_mut().find(|x| x.id == m.id) {
                    Some(x) if *x == m => {}
                    Some(x) => { *x = m; changed = true; }
                    None => { n.members.push(m); changed = true; }
                }
            }
        }
        if changed {
            self.save();
        }
    }

    fn push_networks(&self) {
        let nets = self.config.networks.iter().filter(|n| n.enabled)
            .map(|n| NetCfg {
                secret: n.secret.clone(),
                members: n.members.iter().map(|m| m.id.clone()).collect(),
                policy: n.policy.clone(),
                book: None,
            })
            .collect();
        self.send(ToEngine::Networks(nets));
    }

    pub fn toggle_power(&mut self, cx: &mut Context<Self>) {
        if self.starting {
            return;
        }
        let on = !self.state.power;
        self.config.power = on;
        self.save();
        if self.engine.is_none() {
            if on {
                self.start_engine(cx);
            }
        } else {
            self.starting = on;
            self.send(ToEngine::Power(on));
        }
        cx.notify();
    }

    pub fn set_name(&mut self, name: String) {
        self.send(ToEngine::Name(name.clone()));
        self.config.name = name;
        self.save();
    }

    pub fn set_shield(&mut self, on: bool) {
        self.config.shield = on;
        self.save();
        self.send(ToEngine::Shield(on));
    }

    pub fn set_firewall(&mut self, on: bool) {
        self.config.firewall = on;
        self.send(ToEngine::Firewall(on));
        self.save();
    }

    /// A derivação da chave leva cerca de meio segundo; roda fora da interface.
    pub fn add_network(
        &mut self,
        name: String,
        password: String,
        create: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Task<Result<(), String>> {
        let name = name.trim().to_string();
        let n = name.clone();
        let derive = cx.background_spawn(async move { NetSecret::derive(&n, &password) });
        cx.spawn(async move |this, cx| {
            let derived = derive.await.map_err(|e| e.to_string())?;
            let (secret, tag) = (derived.to_hex(), derived.tag());
            this.update(cx, |m, cx| {
                if m.config.networks.iter().any(|n| n.secret == secret) {
                    return Err(m.t("Você já está nesta rede.", "You already joined it.").into());
                }
                // Quem cria a rede vira o dono e assina as regras dela.
                let policy = if create {
                    let key = m.key().map_err(|e| e.to_string())?;
                    Some(Policy::new(tag, &key).sign(&key).map_err(|e| e.to_string())?)
                } else {
                    None
                };
                m.config.networks.push(Network {
                    name,
                    secret,
                    enabled: true,
                    members: vec![],
                    policy,
                });
                m.save();
                m.push_networks();
                cx.notify();
                Ok(())
            })
            .map_err(|e| e.to_string())?
        })
    }

    fn key(&self) -> anyhow::Result<malha_core::SecretKey> {
        malha_core::secret_key(&self.config.key)
    }

    pub fn my_id(&self) -> String {
        self.key().map(|k| k.public().to_string()).unwrap_or_default()
    }

    pub fn policy(&self, tag: &str) -> Option<Policy> {
        self.network(tag)?.policy.as_ref()?.open(tag)
    }

    pub fn owns(&self, tag: &str) -> bool {
        self.policy(tag).is_some_and(|p| p.owner == self.my_id())
    }

    /// Altera as regras de uma rede nossa e avisa os membros.
    pub fn edit_policy(&mut self, tag: &str, edit: impl FnOnce(&mut Policy, &[Member])) {
        let Some(mut p) = self.policy(tag).filter(|_| self.owns(tag)) else { return };
        let members = self.network(tag).map(|n| n.members.clone()).unwrap_or_default();
        edit(&mut p, &members);
        p.seq += 1;
        match self.key().and_then(|k| p.sign(&k)) {
            Ok(signed) => {
                for n in self.config.networks.iter_mut().filter(|n| tag_of(n) == tag) {
                    n.members.retain(|m| !p.banned.contains(&m.id));
                    n.policy = Some(signed.clone());
                }
                self.save();
                self.push_networks();
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    pub fn delete_network(&mut self, tag: &str) {
        // Primeiro anuncia a exclusão; `leave` então retira a rede daqui.
        self.edit_policy(tag, |p, _| p.deleted = true);
        self.leave(tag);
    }

    /// Guarda as regras que chegaram e sai das redes que nos excluíram.
    fn apply_policies(&mut self) {
        let me = self.my_id();
        let mut changed = false;
        let mut gone = vec![];
        for (tag, signed) in self.state.policies.clone() {
            let Some(new) = signed.open(&tag) else { continue };
            for n in self.config.networks.iter_mut().filter(|n| tag_of(n) == tag) {
                let old = n.policy.as_ref().and_then(|p| p.open(&tag));
                if malha_core::policy::supersedes(old.as_ref(), &new) {
                    n.policy = Some(signed.clone());
                    changed = true;
                    if !new.permits(&me) {
                        gone.push((tag.clone(), n.name.clone(), new.deleted));
                    }
                }
            }
        }
        if changed {
            self.save();
        }
        for (tag, name, deleted) in gone {
            self.leave(&tag);
            let what = if deleted {
                self.t("O dono excluiu a rede", "The owner deleted the network")
            } else {
                self.t("Você foi removido da rede", "You were removed from the network")
            };
            self.notice = Some(format!("{what} {name}."));
        }
    }

    // ---- modo Radmin

    fn push_radmin(&self) {
        self.send(ToEngine::Radmin {
            enabled: self.config.radmin,
            relay: self.config.radmin_relay,
            identity: self.config.radmin_identity.clone(),
        });
    }

    pub fn set_radmin(&mut self, on: bool) {
        self.config.radmin = on;
        self.save();
        self.push_radmin();
    }

    pub fn set_radmin_relay(&mut self, relay: bool) {
        self.config.radmin_relay = relay;
        self.save();
        self.push_radmin();
    }

    pub fn radmin_network(&self, id: &str) -> Option<&RadminNet> {
        self.state.radmin.as_ref()?.networks.iter().find(|n| n.id == id)
    }

    pub fn radmin_request(
        &mut self,
        request: RadminRequest,
        cx: &mut Context<Self>,
    ) -> gpui::Task<Result<(), String>> {
        if !self.state.power {
            let e = self.t("Ligue a VPN primeiro.", "Turn the VPN on first.");
            return gpui::Task::ready(Err(e.into()));
        }
        if !self.config.radmin {
            self.set_radmin(true);
        }
        let (tx, rx) = oneshot::channel();
        let id = self.next_request;
        self.next_request += 1;
        self.requests.insert(id, tx);
        self.send(ToEngine::RadminNet { id, request });
        let lost = self.t("O serviço foi encerrado.", "The service stopped.");
        cx.background_spawn(async move { rx.await.unwrap_or_else(|_| Err(lost.into())) })
    }

    pub fn network(&self, tag: &str) -> Option<&Network> {
        self.config.networks.iter().find(|n| tag_of(n) == tag)
    }

    pub fn leave(&mut self, tag: &str) {
        self.config.networks.retain(|n| tag_of(n) != tag);
        self.chats.remove(&ChatTarget::Network(tag.into()));
        self.unread.remove(&ChatTarget::Network(tag.into()));
        self.save();
        self.push_networks();
    }

    pub fn toggle_network(&mut self, tag: &str) {
        for n in self.config.networks.iter_mut().filter(|n| tag_of(n) == tag) {
            n.enabled = !n.enabled;
        }
        self.save();
        self.push_networks();
    }

    pub fn forget_member(&mut self, tag: &str, id: &str) {
        for n in self.config.networks.iter_mut().filter(|n| tag_of(n) == tag) {
            n.members.retain(|m| m.id != id);
        }
        self.save();
        self.push_networks();
    }

    pub fn peer(&self, id: &str) -> Option<&PeerView> {
        self.state.peers.iter().find(|p| p.id == id)
    }

    pub fn can_chat(&self, target: &ChatTarget) -> bool {
        match target {
            ChatTarget::Network(t) => self.state.peers.iter().any(|p| p.networks.contains(t)),
            ChatTarget::Peer(id) => self.peer(id).is_some(),
        }
    }

    pub fn chat_title(&self, target: &ChatTarget) -> String {
        match target {
            ChatTarget::Network(t) => self.network(t).map(|n| n.name.clone())
                .or_else(|| self.hub_networks().find(|n| tag_of_secret(&n.1.secret) == *t).map(|n| n.1.name.clone())),
            ChatTarget::Peer(id) => self.peer(id).map(|p| p.name.clone()).or_else(|| {
                let all = self.config.networks.iter().flat_map(|n| &n.members);
                all.into_iter().find(|m| m.id == *id).map(|m| m.name.clone()).or_else(|| {
                    let mut all = self.hub_networks().flat_map(|n| &n.1.members);
                    all.find(|m| m.id == *id).map(|m| m.name.clone())
                })
            }),
        }
        .unwrap_or_else(|| "?".into())
    }

    pub fn send_chat(&mut self, target: ChatTarget, text: String) {
        self.send(ToEngine::Chat { target: target.clone(), text: text.clone() });
        let name = self.config.name.clone();
        self.add_message(target, Message { mine: true, name, text });
    }
}
