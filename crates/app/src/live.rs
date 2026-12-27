//! Liga o script ao estado do programa: dados, eventos, relógio e ações.

use std::time::{Duration, Instant};

use chrono::Timelike;
use gpui::{Context, SystemNotification};
use malha_core::{hub::Role, ipc::Link, look::Look};
use rhai::{Array, Dynamic, Map};

use malha_script::Action;

use crate::{
    model::{Model, tag_of, tag_of_secret},
    ui::apply_theme,
};

/// O que saiu da última execução do script.
#[derive(Default)]
pub struct Live {
    pub window: Option<Array>,
    look: Option<Look>,
    /// Tema já levado às peças prontas.
    applied: Option<Look>,
    /// Resumo da última janela, para só redesenhar quando algo muda.
    signature: String,
    fresh: bool,
    rest: Option<Instant>,
    notified: Option<Instant>,
}

/// `MALHA_SEGURO=1` abre sem o script.
fn safe_mode() -> bool {
    std::env::var_os("MALHA_SEGURO").is_some_and(|v| v != "0")
}

fn map<const N: usize>(items: [(&str, Dynamic); N]) -> Map {
    items.into_iter().map(|(k, v)| (k.into(), v)).collect()
}

fn channel(l: Option<Link>) -> &'static str {
    match l {
        Some(Link::Direct) => "direto",
        Some(Link::Relay) => "relay",
        None => "",
    }
}

impl Model {
    pub fn script_on(&self) -> bool {
        self.config.script && !safe_mode()
    }

    /// Tema em vigor: o do script, se houver, ou o escolhido em Personalizar.
    pub fn look(&self) -> &Look {
        self.live.look.as_ref().unwrap_or(&self.config.look)
    }

    pub fn start_live(cx: &mut Context<Self>) {
        cx.observe_self(|m, cx| {
            if !std::mem::take(&mut m.live.fresh) {
                m.refresh(cx);
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let tick = this.update(cx, |m, cx| {
                    m.watch_servers(cx);
                    if !m.script_on() {
                        return;
                    }
                    if m.script.reload() {
                        m.live.rest = None;
                    }
                    if m.refresh(cx) {
                        m.live.fresh = true;
                        cx.notify();
                    }
                });
                if tick.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Roda o script e guarda o resultado; desenhar a janela não executa nada.
    /// Devolve se há algo novo para mostrar.
    pub fn refresh(&mut self, cx: &mut Context<Self>) -> bool {
        let start = Instant::now();
        if self.live.rest.is_some_and(|t| start < t) {
            return false;
        }
        let mut look = None;
        if self.script_on() {
            let app = self.app_data();
            let mut error = None;
            match self.script.look(&app, &self.config.look) {
                Ok(l) => look = l,
                Err(e) => (look, error) = (self.live.look.clone(), Some(e)),
            }
            match self.script.window(&app) {
                Ok(w) => self.live.window = w,
                Err(e) => error = Some(e),
            }
            self.script_error = error;
        } else {
            self.live.window = None;
            self.script_error = None;
        }
        self.live.look = look;
        // Um script lento descansa, para a janela continuar respondendo.
        let took = start.elapsed();
        self.live.rest = (took > Duration::from_millis(30)).then(|| Instant::now() + took * 20);
        let look = self.look().clone();
        if self.live.applied.as_ref() != Some(&look) {
            apply_theme(&look, cx);
            self.live.applied = Some(look);
        }
        let now = format!("{:?}{:?}{:?}{:?}", self.live.window, self.live.look,
            self.script_error, self.script.log());
        let changed = now != self.live.signature;
        self.live.signature = now;
        changed
    }

    pub fn save_script(&mut self, text: String, cx: &mut Context<Self>) {
        if let Err(e) = self.script.save(text) {
            self.error = Some(format!("{e:#}"));
        }
        self.live.rest = None;
        cx.notify();
    }

    pub fn enable_script(&mut self, on: bool, cx: &mut Context<Self>) {
        self.config.script = on;
        self.save();
        if on {
            self.script.reload();
        }
        self.live.rest = None;
        cx.notify();
    }

    /// Só o que aparece na tela. Chaves, senhas e identificadores de acesso ficam fora.
    pub fn app_data(&self) -> Map {
        let s = &self.state;
        let mut nets = Array::new();
        for n in &self.config.networks {
            let tag = tag_of(n);
            let owner = self.policy(&tag).map(|p| p.owner).unwrap_or_default();
            let mut members: Vec<_> = n.members.iter()
                .map(|x| (x, self.peer(&x.id).filter(|v| v.networks.contains(&tag))))
                .collect();
            members.sort_by_key(|(x, v)| (v.is_none(), x.name.to_lowercase()));
            let members: Array = members.into_iter()
                .map(|(x, v)| map([
                    ("id", x.id.clone().into()),
                    ("nome", x.name.clone().into()),
                    ("ip", x.ip.clone().into()),
                    ("online", v.is_some().into()),
                    ("ping", v.map_or(0, |v| v.rtt_ms as i64).into()),
                    ("canal", channel(v.map(|v| v.link)).into()),
                    ("dono", (x.id == owner).into()),
                    ("recebido", v.map_or(0, |v| v.rx as i64).into()),
                    ("enviado", v.map_or(0, |v| v.tx as i64).into()),
                ]).into())
                .collect();
            nets.push(map([
                ("nome", n.name.clone().into()),
                ("tipo", "p2p".into()),
                ("ativa", n.enabled.into()),
                ("dono", (!owner.is_empty() && owner == self.my_id()).into()),
                ("membros", members.into()),
                ("id", tag.into()),
            ]).into());
        }
        let me = self.my_id();
        for (_, n) in self.hub_networks() {
            let tag = tag_of_secret(&n.secret);
            let members: Array = n.members.iter().filter(|x| x.id != me)
                .map(|x| (x, self.peer(&x.id).filter(|v| v.networks.contains(&tag))))
                .map(|(x, v)| map([
                    ("id", x.id.clone().into()),
                    ("nome", x.name.clone().into()),
                    ("ip", x.ip.to_string().into()),
                    ("online", x.online.into()),
                    ("ping", v.map_or(0, |v| v.rtt_ms as i64).into()),
                    ("canal", channel(v.map(|v| v.link)).into()),
                    ("dono", (x.role == Role::Owner).into()),
                    ("recebido", v.map_or(0, |v| v.rx as i64).into()),
                    ("enviado", v.map_or(0, |v| v.tx as i64).into()),
                ]).into())
                .collect();
            nets.push(map([
                ("id", tag.into()),
                ("nome", n.name.clone().into()),
                ("tipo", "servidor".into()),
                ("ativa", true.into()),
                ("dono", (n.role == Role::Owner).into()),
                ("membros", members.into()),
            ]).into());
        }
        for n in s.radmin.iter().flat_map(|r| &r.networks) {
            let members: Array = n.members.iter()
                .map(|x| map([
                    ("id", x.id.clone().into()),
                    ("nome", x.name.clone().into()),
                    ("ip", x.ip.clone().into()),
                    ("online", x.online.into()),
                    ("ping", 0_i64.into()),
                    ("canal", channel(x.link).into()),
                    ("dono", x.admin.into()),
                    ("recebido", 0_i64.into()),
                    ("enviado", 0_i64.into()),
                ]).into())
                .collect();
            nets.push(map([
                ("id", n.id.clone().into()),
                ("nome", n.name.clone().into()),
                ("tipo", "radmin".into()),
                ("ativa", (!n.pending).into()),
                ("dono", n.admin.into()),
                ("membros", members.into()),
            ]).into());
        }
        let now = chrono::Local::now();
        let clock = map([
            ("h", (now.hour() as i64).into()),
            ("m", (now.minute() as i64).into()),
            ("s", (now.second() as i64).into()),
        ]);
        map([
            ("nome", self.config.name.clone().into()),
            ("ip", s.ip.clone().into()),
            ("radmin_ip", s.radmin.as_ref().map(|r| r.ip.clone()).unwrap_or_default().into()),
            ("idioma", if self.config.english { "en" } else { "pt" }.into()),
            ("ligada", s.power.into()),
            ("online", (s.power && s.online).into()),
            ("iniciando", self.starting.into()),
            ("escudo", self.config.shield.into()),
            ("hora", clock.into()),
            ("vars", self.script.vars.clone().into()),
            ("redes", nets.into()),
        ])
    }

    /// Avisa o script. Sem clique ninguém autorizou nada: só valem as ações inofensivas.
    pub fn emit(&mut self, name: &str, data: Map, cx: &mut Context<Self>) {
        if !self.script_on() || !self.script.has("evento", 3) {
            return;
        }
        match self.script.event(&self.app_data(), name, data) {
            Ok(list) => {
                for a in list {
                    if let Some(a) = self.simple_action(a, cx) {
                        self.script_error = Some(format!("evento: \"{}\" precisa de um clique", a.name));
                    }
                }
            }
            Err(e) => self.script_error = Some(e),
        }
    }

    /// Eventos de quem entrou, saiu e da própria conexão.
    pub fn emit_changes(&mut self, before: &malha_core::ipc::State, cx: &mut Context<Self>) {
        if !self.script_on() {
            return;
        }
        let member = |p: &malha_core::ipc::PeerView| {
            map([
                ("nome", p.name.clone().into()),
                ("ip", p.ip.clone().into()),
                ("id", p.id.clone().into()),
            ])
        };
        let mut list = vec![];
        if before.online != self.state.online {
            list.push((if self.state.online { "conectou" } else { "caiu" }, Map::new()));
        }
        for (a, b, name) in [
            (&self.state.peers, &before.peers, "membro_entrou"),
            (&before.peers, &self.state.peers, "membro_saiu"),
        ] {
            let new = a.iter().filter(|p| !b.iter().any(|q| q.id == p.id));
            list.extend(new.take(8).map(|p| (name, member(p))));
        }
        for (name, data) in list {
            self.emit(name, data, cx);
        }
    }

    /// Executa as ações que não dependem da janela e devolve as outras.
    pub fn simple_action(&mut self, a: Action, cx: &mut Context<Self>) -> Option<Action> {
        let text = || a.value.to_string().chars().take(200).collect::<String>();
        match a.name.as_str() {
            "guardar" => {
                if let Some(m) = a.value.clone().try_cast::<Map>() {
                    self.script.vars.extend(m);
                    if self.script.vars.len() > 200 {
                        self.script.vars.clear();
                        self.script_error = Some("guardar: mais de 200 valores; apaguei todos".into());
                    }
                }
            }
            "nota" => self.notice = Some(text()),
            // No máximo um aviso por segundo.
            "avisar" if self.live.notified.is_none_or(|t| t.elapsed().as_secs() >= 1) => {
                self.live.notified = Some(Instant::now());
                if self.config.notifications {
                    cx.show_system_notification(SystemNotification {
                        tag: "malha-script".into(),
                        title: "Malha VPN".into(),
                        body: text().into(),
                        actions: vec![],
                    });
                }
            }
            "avisar" => {}
            _ => return Some(a),
        }
        cx.notify();
        None
    }
}
