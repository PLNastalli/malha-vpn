//! Janela de chat: conversas à esquerda, mensagens à direita.

use gpui::{
    AnyWindowHandle, App, Context, Entity, Global, ScrollHandle, Subscription, WeakEntity, Window,
    div, prelude::*, px,
};
use gpui_component::{
    Root, Sizable,
    input::{Input, InputEvent, InputState},
};
use malha_core::ipc::ChatTarget;

use crate::{
    model::{Model, tag_of, tag_of_secret},
    ui::{bar_shadow, palette, titlebar, window_options},
};

#[derive(Default)]
struct ChatWindow(Option<(AnyWindowHandle, WeakEntity<Chat>)>);
impl Global for ChatWindow {}

pub fn open(model: Entity<Model>, target: Option<ChatTarget>, cx: &mut App) {
    if let Some((w, view)) = cx.default_global::<ChatWindow>().0.clone() {
        let t = target.clone();
        let ok = w.update(cx, |_, window, cx| {
            window.activate_window();
            if let Some(t) = t {
                let _ = view.update(cx, |c, cx| c.select(t, window, cx));
            }
        });
        if ok.is_ok() {
            return;
        }
    }
    let opts = window_options("Chat – Malha VPN", 560., 400., cx);
    cx.open_window(opts, move |window, cx| {
        let view = cx.new(|cx| Chat::new(model, target, window, cx));
        cx.default_global::<ChatWindow>().0 = Some((window.window_handle(), view.downgrade()));
        cx.new(|cx| Root::new(view, window, cx))
    })
    .detach_and_log_err(cx);
}

struct Chat {
    model: Entity<Model>,
    target: Option<ChatTarget>,
    input: Entity<InputState>,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl Chat {
    fn new(
        model: Entity<Model>,
        target: Option<ChatTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hint = model.read(cx).t("Escreva uma mensagem", "Write a message");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let _subs = vec![
            cx.observe(&model, |this, _, cx| {
                this.scroll.scroll_to_bottom();
                cx.notify();
            }),
            cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.send(window, cx);
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                this.sync_viewing(window.is_window_active(), cx)
            }),
            cx.on_release(|this, cx| this.model.update(cx, |m, _| m.viewing = None)),
        ];
        let mut c = Self { model, target: None, input, scroll: ScrollHandle::new(), _subs };
        if let Some(t) = target {
            c.select(t, window, cx);
        }
        c
    }

    fn select(&mut self, t: ChatTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.target = Some(t);
        self.sync_viewing(true, cx);
        self.input.update(cx, |s, cx| s.focus(window, cx));
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn sync_viewing(&mut self, active: bool, cx: &mut Context<Self>) {
        let t = self.target.clone().filter(|_| active);
        self.model.update(cx, |m, cx| {
            if let Some(t) = &t {
                m.unread.remove(t);
            }
            m.viewing = t;
            cx.notify();
        });
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_string();
        let Some(t) = self.target.clone() else { return };
        if text.is_empty() || !self.model.read(cx).can_chat(&t) {
            return;
        }
        self.model.update(cx, |m, cx| {
            m.send_chat(t, text);
            cx.notify();
        });
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
    }
}

impl Render for Chat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = palette(&m.look());
        let mut targets: Vec<ChatTarget> =
            m.config.networks.iter().map(|n| ChatTarget::Network(tag_of(n))).collect();
        targets.extend(m.hub_networks().map(|n| ChatTarget::Network(tag_of_secret(&n.1.secret))));
        targets.extend(m.state.peers.iter().map(|x| ChatTarget::Peer(x.id.clone())));
        // Conversas com quem saiu continuam acessíveis.
        for t in m.chats.keys().chain(&self.target) {
            if !targets.contains(t) {
                targets.push(t.clone());
            }
        }
        let side: Vec<_> = targets
            .into_iter()
            .map(|t| {
                let prefix = if matches!(t, ChatTarget::Network(_)) { "# " } else { "" };
                let label = format!("{prefix}{}", m.chat_title(&t));
                (label, m.unread.contains(&t), self.target.as_ref() == Some(&t), t)
            })
            .collect();
        let log: Vec<_> = self
            .target
            .as_ref()
            .and_then(|t| m.chats.get(t))
            .into_iter()
            .flatten()
            .map(|x| (x.mine, x.name.clone(), x.text.clone()))
            .collect();
        let reachable = self.target.as_ref().is_some_and(|t| m.can_chat(t));
        let note = match &self.target {
            None => Some(m.t("Selecione uma conversa", "Select a chat")),
            Some(_) if !reachable => {
                Some(m.t("Ninguém online nesta conversa", "Nobody is online in this chat"))
            }
            _ => None,
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(p.fs(12.))
            .when(!m.look().font.is_empty(), |d| d.font_family(m.look().font.clone()))
            .when(!cfg!(windows), |d| d.border_1().border_color(p.border))
            .child(titlebar("chatbar", div().child("Chat").into_any_element(), p))
            .child(bar_shadow())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div().id("side").w(px(160.)).flex_none().h_full().overflow_y_scroll()
                            .bg(p.card).children(side.into_iter().enumerate().map(
                                |(i, (label, unread, selected, t))| {
                                    div()
                                        .id(("chat", i))
                                        .px(px(10.))
                                        .py(px(6.))
                                        .cursor_pointer()
                                        .truncate()
                                        .when(selected, |d| d.bg(p.hover))
                                        .when(unread, |d| d.font_weight(gpui::FontWeight::BOLD))
                                        .hover(|s| s.bg(p.hover))
                                        .child(if unread { format!("● {label}") } else { label })
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            this.select(t.clone(), w, cx)
                                        }))
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .p(px(10.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div().id("log").flex_1().min_h_0().overflow_y_scroll()
                                    .track_scroll(&self.scroll).flex().flex_col().gap(px(6.))
                                    .children(log.into_iter().map(|(mine, name, text)| {
                                        div().flex().flex_none().when(mine, |d| d.justify_end())
                                            .child(
                                                div().max_w(px(280.)).px(px(9.)).py(px(5.))
                                                    .rounded(p.radius)
                                                    .bg(if mine { p.hover } else { p.card })
                                                    .when(!mine, |d| {
                                                        d.child(div().text_color(p.accent)
                                                            .child(name))
                                                    })
                                                    .child(text),
                                            )
                                    })),
                            )
                            .when_some(note, |d, n| {
                                d.child(div().text_center().text_color(p.dim).child(n))
                            })
                            .when(reachable, |d| d.child(Input::new(&self.input).small())),
                    ),
            )
    }
}
