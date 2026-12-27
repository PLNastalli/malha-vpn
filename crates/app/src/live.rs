//! Liga o script ao estado do programa: dados, eventos, relógio e ações.

use std::time::{Duration, Instant};

use gpui::{Context, SystemNotification};
use malha_core::look::Look;
use rhai::{Array, Map};

use malha_script::{Action, app_data, map};

use crate::{
    model::Model,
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
        app_data(&self.config, &self.state, self.starting, &self.script.vars)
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
