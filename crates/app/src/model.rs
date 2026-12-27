//! Estado compartilhado entre as janelas.

use std::collections::{HashMap, HashSet};

use gpui::{AppContext as _, Context, SystemNotification};
use malha_core::{
    config::{Config, Member, Network},
    ipc::{ChatTarget, NetCfg, PeerView, State, ToEngine, ToUi},
    net::NetSecret,
};
use tokio::sync::mpsc;

use crate::bridge::{self, Event};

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
    pub chats: HashMap<ChatTarget, Vec<Message>>,
    pub unread: HashSet<ChatTarget>,
    /// Conversa visível na janela de chat ativa.
    pub viewing: Option<ChatTarget>,
    engine: Option<mpsc::UnboundedSender<ToEngine>>,
}

pub fn tag_of(n: &Network) -> String {
    NetSecret::from_hex(&n.secret).map(|s| s.tag()).unwrap_or_default()
}

impl Model {
    pub fn new(config: Config, cx: &mut Context<Self>) -> Self {
        let mut m = Self {
            state: State::default(),
            starting: false,
            error: None,
            chats: HashMap::new(),
            unread: HashSet::new(),
            viewing: None,
            engine: None,
            config,
        };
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

    fn send(&self, m: ToEngine) {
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
                self.send(ToEngine::Firewall(self.config.firewall));
                self.send(ToEngine::Power(self.config.power));
            }
            Event::Down(why) => {
                self.engine = None;
                self.starting = false;
                self.state.power = false;
                self.state.online = false;
                self.state.peers.clear();
                self.config.power = false;
                self.error = (!why.is_empty()).then_some(why);
            }
            Event::Msg(ToUi::State(s)) => {
                if s.power || s.error.is_some() {
                    self.starting = false;
                }
                self.error = s.error.clone();
                self.state = s;
                self.remember_members();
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
        cx: &mut Context<Self>,
    ) -> gpui::Task<Result<(), String>> {
        let name = name.trim().to_string();
        let n = name.clone();
        let derive = cx.background_spawn(async move { NetSecret::derive(&n, &password) });
        cx.spawn(async move |this, cx| {
            let secret = derive.await.map_err(|e| e.to_string())?.to_hex();
            this.update(cx, |m, cx| {
                if m.config.networks.iter().any(|n| n.secret == secret) {
                    return Err(m.t("Você já está nesta rede.", "You already joined it.").into());
                }
                m.config.networks.push(Network { name, secret, enabled: true, members: vec![] });
                m.save();
                m.push_networks();
                cx.notify();
                Ok(())
            })
            .map_err(|e| e.to_string())?
        })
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
            ChatTarget::Network(t) => self.network(t).map(|n| n.name.clone()),
            ChatTarget::Peer(id) => self.peer(id).map(|p| p.name.clone()).or_else(|| {
                let all = self.config.networks.iter().flat_map(|n| &n.members);
                all.into_iter().find(|m| m.id == *id).map(|m| m.name.clone())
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
