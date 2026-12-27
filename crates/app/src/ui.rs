//! Janela principal: barra de título, menus, cartão de estado e redes.

use std::collections::HashSet;

use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, ClipboardItem, Context, Div, Entity, Global, Hsla,
    MouseButton, MouseDownEvent, Pixels, Point, SharedString, Stateful, Subscription,
    TitlebarOptions, Window, WindowBounds, WindowControlArea, WindowDecorations, WindowOptions,
    anchored, deferred, div, point, prelude::*, px, rgb, size, svg,
};
use gpui_component::{
    Root, Sizable, Theme, ThemeMode,
    input::{Input, InputEvent, InputState},
};
use malha_core::{
    config::Network,
    ipc::{ChatTarget, Link, RadminNet, RadminRequest},
    net::MIN_PASSWORD,
};

use crate::{
    chat,
    model::{Model, tag_of},

};

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Hsla,
    pub card: Hsla,
    pub header: Hsla,
    pub popup: Hsla,
    pub hover: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub dim: Hsla,
    pub accent: Hsla,
    pub icon: Hsla,
}

pub fn palette(light: bool) -> Palette {
    let c = |h: u32| -> Hsla { rgb(h).into() };
    if light {
        Palette {
            bg: c(0xeef2f6), card: c(0xffffff), header: c(0xcfe1f1), popup: c(0xffffff),
            hover: c(0xdbe8f3), border: c(0xb9c6d2), text: c(0x17212b), dim: c(0x66747f),
            accent: c(0x1b7f93), icon: c(0x5b86ad),
        }
    } else {
        Palette {
            bg: c(0x0c131b), card: c(0x232c39), header: c(0x2a5178), popup: c(0x1b2430),
            hover: c(0x33445a), border: c(0x3a4656), text: c(0xffffff), dim: c(0x93a0ae),
            accent: c(0x45a3b5), icon: c(0x4f7ea8),
        }
    }
}

pub fn apply_theme(light: bool, cx: &mut App) {
    Theme::change(if light { ThemeMode::Light } else { ThemeMode::Dark }, None, cx);
}

#[derive(Default)]
struct MainWindow(Option<AnyWindowHandle>);
impl Global for MainWindow {}

pub fn window_options(title: &str, w: f32, h: f32, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(w), px(h)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(title.to_string().into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(9.), px(9.))),
        }),
        window_decorations: Some(WindowDecorations::Client),
        window_min_size: Some(size(px(300.), px(320.))),
        app_id: Some("malha".into()),
        ..Default::default()
    }
}

/// Abre a janela principal ou traz para a frente a que já existe.
pub fn open(model: Entity<Model>, cx: &mut App) {
    if let Some(w) = cx.default_global::<MainWindow>().0
        && w.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let opts = window_options("Malha VPN", 324., 438., cx);
    let w = cx.open_window(opts, move |window, cx| {
        cx.default_global::<MainWindow>().0 = Some(window.window_handle());
        let view = cx.new(|cx| Main::new(model, cx));
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |cx| {
        let r = w.await;
        cx.update(|cx| match r {
            Ok(_) => cx.activate(true),
            Err(e) => {
                eprintln!("não foi possível abrir a janela: {e:#}");
                cx.quit();
            }
        });
    })
    .detach();
}

/// Barra de título própria. No macOS os botões nativos continuam visíveis.
pub fn titlebar(id: &'static str, title: AnyElement, p: Palette) -> impl IntoElement {
    let button = |id: &'static str, label: &'static str, area| {
        div()
            .id(id)
            .w(px(33.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(15.))
            .hover(|s| s.bg(p.hover))
            .window_control_area(area)
            .child(label)
    };
    div()
        .id(id)
        .h(px(32.))
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .child(
            div()
                .id("drag")
                .flex_1()
                .h_full()
                .pl(px(66.))
                .flex()
                .items_center()
                .justify_center()
                .window_control_area(WindowControlArea::Drag)
                .when(!cfg!(windows), |d| {
                    d.on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move())
                })
                .child(title),
        )
        .when(!cfg!(target_os = "macos"), |d| {
            // No Windows o próprio sistema executa a ação pela área de controle.
            d.child(button("min", "–", WindowControlArea::Min).when(!cfg!(windows), |b| {
                b.on_click(|_, w, _| w.minimize_window())
            }))
            .child(button("close", "✕", WindowControlArea::Close).when(!cfg!(windows), |b| {
                b.on_click(|_, w, _| w.remove_window())
            }))
        })
}

#[derive(Clone)]
enum Menu {
    System,
    Network,
    Help,
    Net(String),
    Member { network: String, id: String },
    RadminNet(String),
    RadminMember { network: String, id: String },
}

#[derive(Clone, PartialEq)]
enum Dialog {
    Name,
    Create,
    Join,
    Settings,
    About,
    Net(String),
    Member(String),
    Leave(String),
    Delete(String),
    Kick { network: String, id: String },
    RadminNet(String),
    RadminMember { network: String, id: String },
    RadminLeave(String),
    RadminDelete(String),
    RadminKick { network: String, id: String },
}

struct Form {
    /// Tipo de rede escolhido em Criar/Conectar; P2P é o padrão.
    radmin: bool,
    inputs: Vec<Entity<InputState>>,
    error: Option<SharedString>,
    busy: bool,
    _subs: Vec<Subscription>,
}

struct Main {
    model: Entity<Model>,
    menu: Option<(Menu, Point<Pixels>)>,
    dialog: Option<(Dialog, Form)>,
    collapsed: HashSet<String>,
    _obs: Subscription,
}

/// O que a lista precisa para desenhar uma rede de qualquer tipo.
struct NetView {
    key: String,
    name: String,
    enabled: bool,
    note: Option<&'static str>,
    menu: Menu,
    chat: Option<ChatTarget>,
    rows: Vec<Row>,
}

struct Row {
    link: Option<(Link, u32)>,
    unread: bool,
    owner: bool,
    name: String,
    ip: String,
    menu: Menu,
    chat: Option<ChatTarget>,
}

type Cx<'a> = Context<'a, Main>;

fn chat_icon(color: Hsla, s: f32) -> impl IntoElement {
    svg().path("malha/chat.svg").size(px(s)).text_color(color)
}

fn button(id: &'static str, label: &str, primary: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(14.))
        .py(px(4.))
        .rounded(px(5.))
        .cursor_pointer()
        .bg(if primary { p.accent } else { p.hover })
        .when(primary, |d| d.text_color(gpui::white()))
        .hover(|s| s.opacity(0.85))
        .child(label.to_string())
}

/// Barras de sinal: verde direto, amarelo por relay, × ausente.
fn signal(link: Option<(Link, u32)>, p: Palette) -> impl IntoElement {
    let (bars, color) = match link {
        None => (0, p.dim),
        Some((Link::Relay, _)) => (2, rgb(0xe0a526).into()),
        Some((_, rtt)) => (
            if rtt < 80 { 4 } else if rtt < 160 { 3 } else { 2 },
            rgb(0x2fb32f).into(),
        ),
    };
    div()
        .w(px(19.))
        .h(px(11.))
        .flex()
        .items_end()
        .gap(px(1.5))
        .when(link.is_none(), |d| {
            d.child(div().text_size(px(9.)).line_height(px(9.)).text_color(p.text).child("✕"))
        })
        .children((if link.is_none() { 1 } else { 0 }..4).map(move |i| {
            div()
                .w(px(2.5))
                .h(px(3. + 2.4 * i as f32))
                .bg(if i < bars { color } else { p.dim.opacity(0.4) })
        }))
}

impl Main {
    fn new(model: Entity<Model>, cx: &mut Cx) -> Self {
        let _obs = cx.observe(&model, |_, _, cx| cx.notify());
        Self { model, menu: None, dialog: None, collapsed: HashSet::new(), _obs }
    }

    fn t(&self, pt: &'static str, en: &'static str, cx: &App) -> &'static str {
        self.model.read(cx).t(pt, en)
    }

    fn open_menu(&mut self, menu: Menu, at: Point<Pixels>, cx: &mut Cx) {
        self.menu = Some((menu, at));
        cx.notify();
    }

    fn open_dialog(&mut self, d: Dialog, window: &mut Window, cx: &mut Cx) {
        let fields: Vec<(&str, bool, String)> = match d {
            Dialog::Name => {
                vec![(self.t("Nome", "Name", cx), false, self.model.read(cx).config.name.clone())]
            }
            Dialog::Create => vec![
                (self.t("Nome da rede", "Network name", cx), false, String::new()),
                (self.t("Senha", "Password", cx), true, String::new()),
                (self.t("Confirmar senha", "Confirm password", cx), true, String::new()),
            ],
            Dialog::Join => vec![
                (self.t("Nome da rede", "Network name", cx), false, String::new()),
                (self.t("Senha", "Password", cx), true, String::new()),
            ],
            _ => vec![],
        };
        let inputs: Vec<_> = fields
            .into_iter()
            .map(|(label, secret, value)| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(label)
                        .masked(secret)
                        .default_value(value)
                })
            })
            .collect();
        let _subs = inputs
            .iter()
            .map(|i| {
                cx.subscribe_in(i, window, |this, _, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        this.submit(window, cx);
                    }
                })
            })
            .collect();
        if let Some(first) = inputs.first() {
            first.update(cx, |s, cx| s.focus(window, cx));
        }
        self.dialog = Some((d, Form { radmin: false, inputs, error: None, busy: false, _subs }));
        cx.notify();
    }

    fn submit(&mut self, _: &mut Window, cx: &mut Cx) {
        let Some((dialog, form)) = &self.dialog else { return };
        if form.busy {
            return;
        }
        let dialog = dialog.clone();
        let v: Vec<String> =
            form.inputs.iter().map(|i| i.read(cx).value().to_string()).collect();
        let error = match dialog {
            _ if v.first().is_some_and(|n| n.trim().is_empty()) => {
                Some(self.t("Preencha o nome.", "Enter a name.", cx))
            }
            // Redes públicas do Radmin não têm senha.
            Dialog::Join if form.radmin && v[1].is_empty() => None,
            Dialog::Create | Dialog::Join if v[1].chars().count() < MIN_PASSWORD => Some(self.t(
                "A senha precisa de pelo menos 6 caracteres.",
                "The password needs at least 6 characters.",
                cx,
            )),
            Dialog::Create if v[1] != v[2] => {
                Some(self.t("As senhas não coincidem.", "The passwords do not match.", cx))
            }
            _ => None,
        };
        cx.notify();
        if let Some(e) = error {
            self.form().error = Some(e.into());
            return;
        }
        match dialog {
            Dialog::Name => {
                let name = v[0].trim().chars().take(64).collect();
                self.model.update(cx, |m, _| m.set_name(name));
                self.dialog = None;
            }
            Dialog::Create | Dialog::Join => {
                self.form().busy = true;
                self.form().error = None;
                let create = dialog == Dialog::Create;
                let radmin = self.form().radmin;
                let (name, password) = (v[0].trim().to_string(), v[1].clone());
                let task = self.model.update(cx, |m, cx| match (radmin, create) {
                    (true, true) => {
                        m.radmin_request(RadminRequest::Create { name, password }, cx)
                    }
                    (true, false) => m.radmin_request(RadminRequest::Join { name, password }, cx),
                    (false, _) => m.add_network(name, password, create, cx),
                });
                cx.spawn(async move |this, cx| {
                    let r = task.await;
                    let _ = this.update(cx, |this, cx| {
                        match r {
                            Ok(()) => this.dialog = None,
                            Err(e) if this.dialog.is_some() => {
                                this.form().busy = false;
                                this.form().error = Some(e.into());
                            }
                            Err(_) => {}
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => self.dialog = None,
        }
    }

    fn form(&mut self) -> &mut Form {
        &mut self.dialog.as_mut().expect("diálogo aberto").1
    }

    fn confirmed(&mut self, d: Dialog, cx: &mut Cx) {
        self.dialog = None;
        self.model.update(cx, |m, cx| {
            let request = match d {
                Dialog::Leave(t) => { m.leave(&t); None }
                Dialog::Delete(t) => { m.delete_network(&t); None }
                Dialog::Kick { network, id } => {
                    m.edit_policy(&network, |p, _| {
                        p.allowed.retain(|x| *x != id);
                        p.banned.push(id);
                    });
                    None
                }
                Dialog::RadminLeave(n) => Some(RadminRequest::Leave(n)),
                Dialog::RadminDelete(n) => Some(RadminRequest::Delete(n)),
                Dialog::RadminKick { network, id } => {
                    Some(RadminRequest::Kick { network, member: id })
                }
                _ => None,
            };
            if let Some(r) = request {
                let task = m.radmin_request(r, cx);
                cx.spawn(async move |this, cx| {
                    if let Err(e) = task.await {
                        let _ = this.update(cx, |m, cx| { m.notice = Some(e); cx.notify() });
                    }
                })
                .detach();
            }
            cx.notify();
        });
        cx.notify();
    }

    // ---- menus

    fn render_menu(&self, menu: &Menu, p: Palette, cx: &mut Cx) -> AnyElement {
        type Act = Box<dyn Fn(&mut Main, &mut Window, &mut Cx)>;
        let mut items: Vec<(&'static str, bool, Act)> = vec![];
        let dialog = |d: Dialog| -> Act { Box::new(move |t, w, cx| t.open_dialog(d.clone(), w, cx)) };
        match menu {
            Menu::System => {
                items.push((self.t("Alterar nome", "Change name", cx), true, dialog(Dialog::Name)));
                let s = self.t("Configurações", "Settings", cx);
                items.push((s, true, dialog(Dialog::Settings)));
                items.push((self.t("Sair", "Exit", cx), true, Box::new(|_, _, cx| cx.quit())));
            }
            Menu::Network => {
                let s = self.t("Criar rede", "Create network", cx);
                items.push((s, true, dialog(Dialog::Create)));
                let s = self.t("Conectar à rede", "Join network", cx);
                items.push((s, true, dialog(Dialog::Join)));
            }
            Menu::Help => {
                items.push((self.t("Sobre", "About", cx), true, dialog(Dialog::About)));
            }
            Menu::Net(tag) => {
                let enabled = self.model.read(cx).network(tag).is_some_and(|n| n.enabled);
                let target = ChatTarget::Network(tag.clone());
                let s = self.t("Chat da rede", "Network chat", cx);
                items.push((s, enabled, open_chat(target)));
                let s = if enabled {
                    self.t("Desativar", "Disable", cx)
                } else {
                    self.t("Ativar", "Enable", cx)
                };
                let t = tag.clone();
                items.push((s, true, Box::new(move |this, _, cx| {
                    this.model.update(cx, |m, cx| { m.toggle_network(&t); cx.notify() })
                })));
                let s = self.t("Propriedades", "Properties", cx);
                items.push((s, true, dialog(Dialog::Net(tag.clone()))));
                if self.model.read(cx).owns(tag) {
                    let policy = self.model.read(cx).policy(tag).unwrap_or_default();
                    let s = if policy.closed {
                        self.t("Permitir novos membros", "Allow new members", cx)
                    } else {
                        self.t("Impedir novos membros", "Block new members", cx)
                    };
                    let t = tag.clone();
                    items.push((s, true, Box::new(move |this, _, cx| {
                        this.model.update(cx, |m, cx| {
                            m.edit_policy(&t, |p, members| {
                                p.closed = !p.closed;
                                p.allowed = members.iter().map(|m| m.id.clone()).collect();
                            });
                            cx.notify();
                        })
                    })));
                    if !policy.banned.is_empty() {
                        let s = self.t("Readmitir expulsos", "Readmit removed members", cx);
                        let t = tag.clone();
                        items.push((s, true, Box::new(move |this, _, cx| {
                            this.model.update(cx, |m, cx| {
                                m.edit_policy(&t, |p, _| {
                                    let back = std::mem::take(&mut p.banned);
                                    p.allowed.extend(back);
                                });
                                cx.notify();
                            })
                        })));
                    }
                    let s = self.t("Excluir rede", "Delete network", cx);
                    items.push((s, true, dialog(Dialog::Delete(tag.clone()))));
                } else {
                    let s = self.t("Sair da rede", "Leave network", cx);
                    items.push((s, true, dialog(Dialog::Leave(tag.clone()))));
                }
            }
            Menu::Member { network, id } => {
                let m = self.model.read(cx);
                let online = m.peer(id).is_some();
                let ip = m.network(network)
                    .and_then(|n| n.members.iter().find(|x| x.id == *id))
                    .map(|x| x.ip.clone())
                    .unwrap_or_default();
                let s = self.t("Enviar mensagem", "Send message", cx);
                items.push((s, online, open_chat(ChatTarget::Peer(id.clone()))));
                let c = ip.clone();
                items.push((self.t("Copiar IP", "Copy IP", cx), true, Box::new(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(c.clone()))
                })));
                let s = self.t("Pastas compartilhadas", "Shared folders", cx);
                items.push((s, online, Box::new(move |_, _, cx| open_shares(&ip, cx))));
                let s = self.t("Propriedades e ping", "Properties and ping", cx);
                items.push((s, true, dialog(Dialog::Member(id.clone()))));
                if self.model.read(cx).owns(network) {
                    let d = Dialog::Kick { network: network.clone(), id: id.clone() };
                    items.push((self.t("Expulsar da rede", "Remove from network", cx), true, dialog(d)));
                }
                if !online {
                    let (n, i) = (network.clone(), id.clone());
                    let s = self.t("Remover da lista", "Remove from list", cx);
                    items.push((s, true, Box::new(move |this, _, cx| {
                        this.model.update(cx, |m, cx| { m.forget_member(&n, &i); cx.notify() })
                    })));
                }
            }
            Menu::RadminNet(id) => {
                let admin = self.model.read(cx).radmin_network(id).is_some_and(|n| n.admin);
                let s = self.t("Propriedades", "Properties", cx);
                items.push((s, true, dialog(Dialog::RadminNet(id.clone()))));
                let s = self.t("Sair da rede", "Leave network", cx);
                items.push((s, true, dialog(Dialog::RadminLeave(id.clone()))));
                if admin {
                    let s = self.t("Excluir rede", "Delete network", cx);
                    items.push((s, true, dialog(Dialog::RadminDelete(id.clone()))));
                }
            }
            Menu::RadminMember { network, id } => {
                let n = self.model.read(cx).radmin_network(network).cloned();
                let admin = n.as_ref().is_some_and(|n| n.admin);
                let m = n.and_then(|n| n.members.into_iter().find(|m| m.id == *id));
                let online = m.as_ref().is_some_and(|m| m.link.is_some());
                let ip = m.map(|m| m.ip).unwrap_or_default();
                let c = ip.clone();
                items.push((self.t("Copiar IP", "Copy IP", cx), true, Box::new(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(c.clone()))
                })));
                let s = self.t("Pastas compartilhadas", "Shared folders", cx);
                items.push((s, online, Box::new(move |_, _, cx| open_shares(&ip, cx))));
                let s = self.t("Propriedades", "Properties", cx);
                let (network, id) = (network.clone(), id.clone());
                let d = Dialog::RadminMember { network: network.clone(), id: id.clone() };
                items.push((s, true, dialog(d)));
                if admin {
                    let s = self.t("Expulsar da rede", "Remove from network", cx);
                    items.push((s, true, dialog(Dialog::RadminKick { network, id })));
                }
            }
        }
        div()
            .occlude()
            .min_w(px(150.))
            .py(px(4.))
            .rounded(px(5.))
            .border_1()
            .border_color(p.border)
            .bg(p.popup)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .children(items.into_iter().enumerate().map(|(i, (label, on, act))| {
                div()
                    .id(("item", i))
                    .px(px(12.))
                    .py(px(4.))
                    .child(label)
                    .when(!on, |d| d.text_color(p.dim.opacity(0.6)))
                    .when(on, |d| {
                        d.cursor_pointer().hover(|s| s.bg(p.hover)).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.menu = None;
                                act(this, window, cx);
                                cx.notify();
                            },
                        ))
                    })
            }))
            .into_any_element()
    }

    // ---- diálogos

    fn render_dialog(&self, d: &Dialog, form: &Form, p: Palette, cx: &mut Cx) -> AnyElement {
        let m = self.model.read(cx);
        let kinds = [m.t("P2P (padrão)", "P2P (default)"), "Radmin"];
        let kind_label = m.t("Tipo de rede", "Network type");
        let kind_note = m.t(
            "Compatível com o Radmin VPN oficial. Usa os servidores deles por um cliente não oficial e registra este dispositivo lá.",
            "Works with the official Radmin VPN. Uses their servers through an unofficial client and registers this device there.",
        );
        let row = |k: &str, v: String| {
            div()
                .flex()
                .gap(px(8.))
                .child(div().w(px(92.)).flex_none().text_color(p.dim).child(k.to_string()))
                .child(div().flex_1().min_w_0().child(v))
        };
        let mut body: Vec<AnyElement> = vec![];
        let mut confirm = Some("OK");
        let title = match d {
            Dialog::Name => m.t("Alterar nome", "Change name").to_string(),
            Dialog::Create => {
                confirm = Some(m.t("Criar", "Create"));
                m.t("Criar rede", "Create network").to_string()
            }
            Dialog::Join => {
                confirm = Some(m.t("Conectar", "Join"));
                body.push(div().text_color(p.dim).child(m.t(
                    "Use o mesmo nome e a mesma senha de quem criou a rede.",
                    "Use the same name and password as the network creator.",
                )).into_any_element());
                m.t("Conectar à rede", "Join network").to_string()
            }
            Dialog::About => {
                confirm = None;
                body.push(row(m.t("Versão", "Version"), env!("CARGO_PKG_VERSION").into())
                    .into_any_element());
                body.push(row("ID", m.state.id.clone()).into_any_element());
                body.push(div().child(m.t(
                    "VPN ponto a ponto com criptografia de ponta a ponta.",
                    "Peer-to-peer VPN with end-to-end encryption.",
                )).into_any_element());
                m.t("Sobre a Malha VPN", "About Malha VPN").to_string()
            }
            Dialog::Settings => {
                confirm = None;
                let (light, en) = (m.config.light, m.config.english);
                let (fw, no) = (m.config.firewall, m.config.notifications);
                let labels = [
                    m.t("Tema", "Theme"), m.t("Idioma", "Language"),
                    m.t("Notificações", "Notifications"),
                    m.t("Permitir todos os aplicativos no firewall", "Allow all apps in firewall"),
                ];
                let onoff = [m.t("Ativado", "On"), m.t("Desligado", "Off")];
                let theme = [m.t("Escuro", "Dark"), m.t("Claro", "Light")];
                body.push(self.choice(0, labels[0], theme, !light, p, cx, |m, v, cx| {
                    m.config.light = !v;
                    m.save();
                    apply_theme(!v, cx);
                }));
                body.push(self.choice(1, labels[1], ["Português", "English"], !en, p, cx,
                    |m, v, _| { m.config.english = !v; m.save() }));
                body.push(self.choice(2, labels[2], onoff, no, p, cx,
                    |m, v, _| { m.config.notifications = v; m.save() }));
                let label = self.t("Redes Radmin", "Radmin networks", cx);
                let on = self.model.read(cx).config.radmin;
                body.push(self.choice(4, label, onoff, on, p, cx, |m, v, _| m.set_radmin(v)));
                if on {
                    let label = self.t("Conexão nas redes Radmin", "Radmin connections", cx);
                    let names = [self.t("P2P", "P2P", cx), self.t("Só relay", "Relay only", cx)];
                    let direct = !self.model.read(cx).config.radmin_relay;
                    body.push(self.choice(5, label, names, direct, p, cx,
                        |m, v, _| m.set_radmin_relay(!v)));
                }
                if cfg!(windows) {
                    body.push(self.choice(3, labels[3], onoff, fw, p, cx,
                        |m, v, _| m.set_firewall(v)));
                }
                self.t("Configurações", "Settings", cx).to_string()
            }
            Dialog::Net(tag) => {
                confirm = None;
                if let Some(n) = m.network(tag) {
                    let on = m.state.peers.iter().filter(|x| x.networks.contains(tag)).count();
                    body.push(row(m.t("Nome", "Name"), n.name.clone()).into_any_element());
                    body.push(row(m.t("Membros", "Members"), (n.members.len() + 1).to_string())
                        .into_any_element());
                    body.push(row("Online", (on + m.state.power as usize).to_string())
                        .into_any_element());
                    let owner = match m.policy(tag) {
                        Some(x) if x.owner == m.my_id() => m.t("Você", "You").to_string(),
                        Some(x) => m.chat_title(&ChatTarget::Peer(x.owner)),
                        None => m.t("Sem dono", "None").to_string(),
                    };
                    body.push(row(m.t("Dono", "Owner"), owner).into_any_element());
                    if m.policy(tag).is_some_and(|x| x.closed) {
                        body.push(row(m.t("Entrada", "Joining"),
                            m.t("Fechada a novos membros", "Closed to new members").into())
                            .into_any_element());
                    }
                    body.push(row("Status", if n.enabled {
                        m.t("Ativada", "Enabled")
                    } else {
                        m.t("Desativada", "Disabled")
                    }.into()).into_any_element());
                }
                m.t("Propriedades da rede", "Network properties").to_string()
            }
            Dialog::Member(id) => {
                confirm = None;
                let mut all = m.config.networks.iter().flat_map(|n| &n.members);
                if let Some(x) = all.find(|x| x.id == *id) {
                    body.push(row(m.t("Nome", "Name"), x.name.clone()).into_any_element());
                    body.push(row("IPv4", x.ip.clone()).into_any_element());
                }
                match m.peer(id) {
                    Some(x) => {
                        let link = match x.link {
                            Link::Direct => m.t("Direto (UDP)", "Direct (UDP)"),
                            Link::Relay => m.t("Por relay", "Relayed"),
                        };
                        body.push(row("Status", "Online".into()).into_any_element());
                        body.push(row(m.t("Canal", "Channel"), link.into()).into_any_element());
                        body.push(row("Ping", format!("{} ms", x.rtt_ms)).into_any_element());
                        body.push(row(m.t("Recebido", "Received"), bytes(x.rx)).into_any_element());
                        body.push(row(m.t("Enviado", "Sent"), bytes(x.tx)).into_any_element());
                        if x.conflict {
                            body.push(div().text_color(rgb(0xe05555)).child(m.t(
                                "Outro membro já usa este IP virtual.",
                                "Another member already uses this virtual IP.",
                            )).into_any_element());
                        }
                    }
                    None => body.push(row("Status", "Offline".into()).into_any_element()),
                }
                body.push(row("ID", id.clone()).into_any_element());
                m.t("Propriedades", "Properties").to_string()
            }
            Dialog::RadminNet(id) => {
                confirm = None;
                if let Some(n) = m.radmin_network(id) {
                    let online = n.members.iter().filter(|x| x.online).count() + 1;
                    let role = if n.pending {
                        m.t("Aguardando aprovação", "Waiting for approval")
                    } else if n.admin {
                        m.t("Administrador", "Administrator")
                    } else {
                        m.t("Membro", "Member")
                    };
                    body.push(row(m.t("Nome", "Name"), n.name.clone()).into_any_element());
                    body.push(row(m.t("Tipo", "Type"), "Radmin".into()).into_any_element());
                    body.push(row(m.t("Função", "Role"), role.into()).into_any_element());
                    body.push(row(m.t("Membros", "Members"), (n.members.len() + 1).to_string())
                        .into_any_element());
                    body.push(row("Online", online.to_string()).into_any_element());
                }
                m.t("Propriedades da rede", "Network properties").to_string()
            }
            Dialog::RadminMember { network, id } => {
                confirm = None;
                let x = m.radmin_network(network)
                    .and_then(|n| n.members.iter().find(|x| x.id == *id));
                if let Some(x) = x {
                    let link = match x.link {
                        Some(Link::Direct) => m.t("Direto", "Direct"),
                        Some(Link::Relay) => m.t("Por relay", "Relayed"),
                        None if x.online => m.t("Conectando…", "Connecting…"),
                        None => "—",
                    };
                    let role = if x.admin {
                        m.t("Administrador", "Administrator")
                    } else {
                        m.t("Membro", "Member")
                    };
                    let status = if x.online { "Online" } else { "Offline" };
                    body.push(row(m.t("Nome", "Name"), x.name.clone()).into_any_element());
                    body.push(row("IPv4", x.ip.clone()).into_any_element());
                    body.push(row("Status", status.into()).into_any_element());
                    body.push(row(m.t("Canal", "Channel"), link.into()).into_any_element());
                    body.push(row(m.t("Função", "Role"), role.into()).into_any_element());
                    body.push(row("ID", x.id.clone()).into_any_element());
                }
                m.t("Propriedades", "Properties").to_string()
            }
            Dialog::Leave(_) | Dialog::Delete(_) | Dialog::Kick { .. }
            | Dialog::RadminLeave(_) | Dialog::RadminDelete(_) | Dialog::RadminKick { .. } => {
                confirm = None;
                let net = |t: &str| m.network(t).map(|n| n.name.clone())
                    .or_else(|| m.radmin_network(t).map(|n| n.name.clone())).unwrap_or_default();
                let (q, yes) = match d {
                    Dialog::Leave(t) | Dialog::RadminLeave(t) => (
                        format!("{} {}?", m.t("Sair da rede", "Leave network"), net(t)),
                        m.t("Sair da rede", "Leave"),
                    ),
                    Dialog::Delete(t) | Dialog::RadminDelete(t) => (
                        format!("{} {}? {}", m.t("Excluir a rede", "Delete network"), net(t),
                            m.t("Todos os membros perdem o acesso.", "Every member loses access.")),
                        m.t("Excluir", "Delete"),
                    ),
                    Dialog::Kick { network, id } | Dialog::RadminKick { network, id } => {
                        let name = m.radmin_network(network)
                            .and_then(|n| n.members.iter().find(|x| x.id == *id))
                            .map(|x| x.name.clone())
                            .unwrap_or_else(|| m.chat_title(&ChatTarget::Peer(id.clone())));
                        let mut q = format!("{} {name}?", m.t("Expulsar", "Remove"));
                        if matches!(d, Dialog::Kick { .. }) {
                            q.push(' ');
                            q.push_str(m.t(
                                "Quem ainda sabe a senha pode voltar com outra identidade; use também “Impedir novos membros”.",
                                "Anyone who knows the password can return with a new identity; also use “Block new members”.",
                            ));
                        }
                        (q, m.t("Expulsar", "Remove"))
                    }
                    _ => unreachable!(),
                };
                let title = m.t("Confirmar", "Confirm").to_string();
                body.push(div().child(q).into_any_element());
                let d = d.clone();
                body.push(button("confirm", yes, true, p)
                    .on_click(cx.listener(move |this, _, _, cx| this.confirmed(d.clone(), cx)))
                    .into_any_element());
                title
            }
        };
        if matches!(d, Dialog::Create | Dialog::Join) {
            let radmin = form.radmin;
            body.push(
                div().flex().items_center().gap(px(8.))
                    .child(div().flex_1().child(kind_label))
                    .child(div().flex().rounded(px(5.)).overflow_hidden().bg(p.hover).children(
                        kinds.into_iter().enumerate().map(|(i, name)| {
                            div().id(("kind", i)).px(px(8.)).py(px(3.)).cursor_pointer()
                                .when((i == 1) == radmin, |d| {
                                    d.bg(p.accent).text_color(gpui::white())
                                })
                                .child(name)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.dialog.is_some() && !this.form().busy {
                                        this.form().radmin = i == 1;
                                        cx.notify();
                                    }
                                }))
                        }),
                    ))
                    .into_any_element(),
            );
            if radmin {
                body.push(div().text_color(p.dim).child(kind_note).into_any_element());
            }
        }
        let cancel = if confirm.is_some() {
            self.t("Cancelar", "Cancel", cx)
        } else {
            self.t("Fechar", "Close", cx)
        };
        let wait = self.t("Aguarde…", "Please wait…", cx);
        div()
            .id("backdrop")
            .occlude()
            .absolute()
            .top(px(32.))
            .left_0()
            .right_0()
            .bottom_0()
            .bg(gpui::black().opacity(0.55))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("dialog")
                    .w(px(288.))
                    .max_h_full()
                    .overflow_y_scroll()
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.card)
                    .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::BOLD)
                        .text_color(p.accent).child(title))
                    .children(body)
                    .children(form.inputs.iter().map(|i| Input::new(i).small()))
                    .when_some(form.error.clone(), |d, e| {
                        d.child(div().text_color(rgb(0xe05555)).child(e))
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(button("cancel", cancel, false, p).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.dialog = None;
                                    cx.notify();
                                },
                            )))
                            .when_some(confirm, |d, label| {
                                let label = if form.busy { wait } else { label };
                                d.child(button("ok", label, true, p).on_click(
                                    cx.listener(|this, _, w, cx| this.submit(w, cx)),
                                ))
                            }),
                    ),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn choice(
        &self,
        id: usize,
        label: &str,
        names: [&'static str; 2],
        first: bool,
        p: Palette,
        cx: &mut Cx,
        set: impl Fn(&mut Model, bool, &mut Context<Model>) + Copy + 'static,
    ) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(label.to_string()))
            .child(div().flex().rounded(px(5.)).overflow_hidden().bg(p.hover).children(
                names.into_iter().enumerate().map(|(i, name)| {
                    let value = i == 0;
                    div()
                        .id(("choice", id * 2 + i))
                        .px(px(8.))
                        .py(px(3.))
                        .cursor_pointer()
                        .when(value == first, |d| d.bg(p.accent).text_color(gpui::white()))
                        .child(name)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.model.update(cx, |m, cx| { set(m, value, cx); cx.notify() });
                        }))
                }),
            ))
            .into_any_element()
    }

    // ---- conteúdo

    fn render_status(&self, p: Palette, cx: &mut Cx) -> impl IntoElement {
        let m = self.model.read(cx);
        let on = m.state.power;
        let (label, color): (&str, Hsla) = if on && m.state.online {
            ("Online", p.accent)
        } else if on || m.starting {
            (m.t("Conectando…", "Connecting…"), rgb(0xb98a24).into())
        } else {
            ("Offline", rgb(0x8a4048).into())
        };
        let knob: Hsla = if on {
            rgb(0x25b3cb).into()
        } else if m.starting {
            rgb(0xb98a24).into()
        } else {
            rgb(0xb8434d).into()
        };
        let ip = m.state.ip.clone();
        div()
            .mx(px(11.))
            .p(px(8.))
            .flex_none()
            .rounded(px(8.))
            .bg(p.card)
            .child(
                div()
                    .flex()
                    .gap(px(7.))
                    .child(
                        div()
                            .id("power")
                            .size(px(62.))
                            .flex_none()
                            .rounded_full()
                            .border_3()
                            .border_color(p.text.opacity(0.35))
                            .bg(knob)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.88))
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .text_color(gpui::white())
                            .text_size(px(12.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(svg().path("malha/power.svg").size(px(20.))
                                .text_color(gpui::white()))
                            .child(if on { "ON" } else if m.starting { "…" } else { "OFF" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.model.update(cx, |m, cx| m.toggle_power(cx))
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_start()
                            .child(
                                div().w_full().truncate().text_size(px(16.)).text_color(p.accent)
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .child(m.config.name.clone()),
                            )
                            .child(
                                div()
                                    .id("ip")
                                    .cursor_pointer()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .child(if ip.is_empty() { "—".into() } else { ip.clone() })
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(ip.clone()))
                                    }),
                            )
                            .child(
                                div().mt(px(3.)).px(px(7.)).py(px(1.)).rounded(px(5.)).bg(color)
                                    .text_color(gpui::white())
                                    .font_weight(gpui::FontWeight::BOLD).child(label.to_string()),
                            ),
                    ),
            )
            .when_some(m.state.radmin.clone(), |d, r| {
                let text = match (r.error, r.online) {
                    (Some(e), _) => format!("Radmin: {e}"),
                    (None, true) => format!("Radmin: {}", r.ip),
                    (None, false) => format!("Radmin: {}", m.t("conectando…", "connecting…")),
                };
                d.child(div().mt(px(6.)).text_color(p.dim).child(text))
            })
            .when_some(m.notice.clone(), |d, n| {
                d.child(div().id("notice").mt(px(6.)).cursor_pointer().text_color(rgb(0xe0a526))
                    .child(format!("{n}  ✕"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |m, cx| { m.notice = None; cx.notify() })
                    })))
            })
            .when_some(m.error.clone(), |d, e| {
                d.child(div().mt(px(6.)).text_color(rgb(0xe05555)).child(e))
            })
    }

    fn p2p_view(&self, n: &Network, cx: &App) -> NetView {
        let m = self.model.read(cx);
        let tag = tag_of(n);
        let owner = m.policy(&tag).map(|p| p.owner).unwrap_or_default();
        let mut rows: Vec<Row> = n.members.iter()
            .map(|x| Row {
                link: m.peer(&x.id).filter(|v| v.networks.contains(&tag))
                    .map(|v| (v.link, v.rtt_ms)),
                unread: m.unread.contains(&ChatTarget::Peer(x.id.clone())),
                owner: x.id == owner,
                name: x.name.clone(),
                ip: x.ip.clone(),
                menu: Menu::Member { network: tag.clone(), id: x.id.clone() },
                chat: Some(ChatTarget::Peer(x.id.clone())),
            })
            .collect();
        rows.sort_by_key(|x| (x.link.is_none(), x.name.to_lowercase()));
        NetView {
            name: n.name.clone(),
            enabled: n.enabled,
            note: if !n.enabled {
                Some(m.t("desativada", "disabled"))
            } else if owner == m.my_id() {
                Some(m.t("dono", "owner"))
            } else {
                None
            },
            menu: Menu::Net(tag.clone()),
            chat: n.enabled.then(|| ChatTarget::Network(tag.clone())),
            key: tag,
            rows,
        }
    }

    fn radmin_view(&self, n: &RadminNet, cx: &App) -> NetView {
        let m = self.model.read(cx);
        let mut rows: Vec<Row> = n.members.iter()
            .map(|x| Row {
                link: x.link.map(|l| (l, 0)),
                unread: false,
                owner: x.admin,
                name: x.name.clone(),
                ip: x.ip.clone(),
                menu: Menu::RadminMember { network: n.id.clone(), id: x.id.clone() },
                chat: None,
            })
            .collect();
        rows.sort_by_key(|x| (x.link.is_none(), x.name.to_lowercase()));
        NetView {
            name: n.name.clone(),
            enabled: true,
            note: Some(if n.pending { m.t("aguardando", "pending") } else { "Radmin" }),
            menu: Menu::RadminNet(n.id.clone()),
            chat: None,
            key: n.id.clone(),
            rows,
        }
    }

    fn render_network(&self, i: usize, n: NetView, p: Palette, cx: &mut Cx) -> impl IntoElement {
        let NetView { key, name, enabled, note, menu, chat, rows } = n;
        let open = enabled && !self.collapsed.contains(&key);
        let m = self.model.read(cx);
        let unread = chat.as_ref().is_some_and(|c| m.unread.contains(c));
        let empty = m.t("Nenhum outro membro ainda", "No other members yet");
        div()
            .mb(px(6.))
            .rounded(px(8.))
            .bg(p.card)
            .child(
                div()
                    .id(("net", i))
                    .h(px(20.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .rounded(px(8.))
                    .bg(if enabled { p.header } else { p.hover.opacity(0.5) })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.collapsed.remove(&key) {
                            this.collapsed.insert(key.clone());
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(
                        move |this, e: &MouseDownEvent, _, cx| {
                            this.open_menu(menu.clone(), e.position, cx)
                        },
                    ))
                    .child(div().w(px(9.)).text_size(px(8.)).child(if open { "▼" } else { "▶" }))
                    .child(div().flex_1().min_w_0().truncate()
                        .font_weight(gpui::FontWeight::BOLD).child(name))
                    .when_some(note, |d, n| d.child(div().text_color(p.dim).child(n)))
                    .when_some(chat, |d, t| {
                        d.child(
                            div()
                                .id("netchat")
                                .child(chat_icon(
                                    if unread { rgb(0xf0a030).into() } else { p.icon }, 15.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    chat::open(this.model.clone(), Some(t.clone()), cx);
                                })),
                        )
                    }),
            )
            .when(open, |d| {
                d.child(
                    div()
                        .py(px(4.))
                        .when(rows.is_empty(), |d| {
                            d.child(div().px(px(18.)).text_color(p.dim).child(empty))
                        })
                        .children(rows.into_iter().enumerate().map(|(j, x)| {
                            let Row { link, unread, owner, name, ip, menu, chat } = x;
                            let color = if link.is_some() { p.text } else { p.dim };
                            div()
                                .id(("member", i * 10_000 + j))
                                .h(px(20.))
                                .pl(px(18.))
                                .pr(px(8.))
                                .flex()
                                .items_center()
                                .text_color(color)
                                .hover(|s| s.bg(p.hover))
                                .on_mouse_down(MouseButton::Right, cx.listener(
                                    move |this, e: &MouseDownEvent, _, cx| {
                                        this.open_menu(menu.clone(), e.position, cx)
                                    },
                                ))
                                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                                    if e.click_count() == 2 && chat.is_some() {
                                        chat::open(this.model.clone(), chat.clone(), cx);
                                    }
                                }))
                                .child(signal(link, p))
                                .child(div().flex_1().min_w_0().truncate().child(name))
                                .when(owner, |d| {
                                    d.child(div().mr(px(4.)).text_color(rgb(0xe0b03a)).child("★"))
                                })
                                .when(unread, |d| {
                                    d.child(chat_icon(rgb(0xf0a030).into(), 12.))
                                })
                                .child(div().w(px(100.)).flex_none().text_right().child(ip))
                        })),
                )
            })
    }
}

fn open_chat(t: ChatTarget) -> Box<dyn Fn(&mut Main, &mut Window, &mut Cx)> {
    Box::new(move |this, _, cx| chat::open(this.model.clone(), Some(t.clone()), cx))
}

fn open_shares(ip: &str, cx: &App) {
    if cfg!(windows) {
        let _ = std::process::Command::new("explorer.exe").arg(format!(r"\\{ip}")).spawn();
    } else {
        cx.open_url(&format!("smb://{ip}"));
    }
}

fn bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.),
        1_048_576..1_073_741_824 => format!("{:.1} MB", n as f64 / 1_048_576.),
        _ => format!("{:.2} GB", n as f64 / 1_073_741_824.),
    }
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = palette(m.config.light);
        let networks = m.config.networks.clone();
        let unread = !m.unread.is_empty();
        let hint = m.t(
            "Crie uma rede ou conecte-se a uma existente.",
            "Create a network or join an existing one.",
        );
        let menus = [
            (m.t("Sistema", "System"), Menu::System),
            (m.t("Rede", "Network"), Menu::Network),
            (m.t("Ajuda", "Help"), Menu::Help),
        ];
        let title = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(svg().path("malha/mesh.svg").size(px(20.)).text_color(p.accent))
            .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD)
                .text_color(p.accent).child("MALHA"))
            .child(div().text_size(px(16.)).text_color(p.dim).child("VPN"));
        let radmin = self.model.read(cx).state.radmin.clone();
        let mut views: Vec<NetView> = networks.iter().map(|n| self.p2p_view(n, cx)).collect();
        views.extend(radmin.iter().flat_map(|r| &r.networks).map(|n| self.radmin_view(n, cx)));
        let list: Vec<_> = views.into_iter().enumerate()
            .map(|(i, n)| self.render_network(i, n, p, cx).into_any_element())
            .collect();
        let menu = self.menu.clone().map(|(menu, at)| {
            deferred(anchored().position(at).snap_to_window_with_margin(px(4.))
                .child(self.render_menu(&menu, p, cx))).with_priority(2)
        });
        let dialog = self.dialog.as_ref().map(|(d, f)| self.render_dialog(d, f, p, cx));

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(12.))
            .when(!cfg!(windows), |d| d.border_1().border_color(p.border))
            .child(titlebar("titlebar", title.into_any_element(), p))
            .child(
                div()
                    .h(px(32.))
                    .flex_none()
                    .px(px(11.))
                    .flex()
                    .items_center()
                    .children(menus.into_iter().enumerate().map(|(i, (label, menu))| {
                        div()
                            .id(("menu", i))
                            .px(px(4.))
                            .py(px(1.))
                            .rounded(px(3.))
                            .cursor_pointer()
                            .hover(|s| s.bg(p.hover))
                            .child(label)
                            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                                let at = point(e.position().x - px(12.), px(58.));
                                this.open_menu(menu.clone(), at, cx)
                            }))
                    }))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("chats")
                            .cursor_pointer()
                            .child(chat_icon(
                                if unread { rgb(0xf0a030).into() } else { p.icon }, 18.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                chat::open(this.model.clone(), None, cx)
                            })),
                    ),
            )
            .child(self.render_status(p, cx))
            .child(
                div()
                    .id("networks")
                    .flex_1()
                    .min_h_0()
                    .mt(px(7.))
                    .px(px(11.))
                    .overflow_y_scroll()
                    .when(list.is_empty(), |d| {
                        d.child(div().mt(px(20.)).text_center().text_color(p.dim).child(hint))
                    })
                    .children(list),
            )
            .children(dialog)
            .children(menu)
    }
}

