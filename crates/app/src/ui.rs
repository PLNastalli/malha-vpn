//! Janela principal: barra de título, menus, cartão de estado e redes.

use std::collections::HashSet;

use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, ClipboardItem, Context, Div, Entity, Global, Hsla,
    MouseButton, MouseDownEvent, ObjectFit, Pixels, Point, ResizeEdge, SharedString, Stateful,
    Subscription, TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds,
    WindowControlArea, WindowDecorations, WindowOptions, anchored, deferred, div, img,
    linear_color_stop, linear_gradient, point, prelude::*, px, rgb, size, svg,
};
use gpui_component::{
    Root, Sizable, Theme, ThemeMode,
    input::{Input, InputEvent, InputState},
};
use malha_core::{
    config::Network,
    hub::{NetworkView, Role},
    ipc::{ChatTarget, Link, RadminNet, RadminRequest},
    look::Look,
    net::{MIN_NEW_PASSWORD, MIN_PASSWORD},
};

mod draw;

use crate::{
    chat, code,
    model::{Model, tag_of, tag_of_secret},
    servers::{self, Page},
    style,
};

/// Cores e medidas do tema, prontas para desenhar.
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Hsla,
    pub bar: Hsla,
    pub card: Hsla,
    pub header: Hsla,
    pub popup: Hsla,
    pub hover: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub dim: Hsla,
    pub accent: Hsla,
    pub logo: Hsla,
    pub status: Hsla,
    pub power: Hsla,
    pub ring: Hsla,
    pub off: Hsla,
    pub warn: Hsla,
    pub button: Hsla,
    pub button_text: Hsla,
    pub field: Hsla,
    pub signal: Hsla,
    pub relay: Hsla,
    pub icon: Hsla,
    pub star: Hsla,
    scale: f32,
    pub radius: Pixels,
    pub row: Pixels,
    pub gap: Pixels,
}

impl Palette {
    /// Tamanho de letra (e do que acompanha a letra) na escala escolhida.
    pub fn fs(&self, size: f32) -> Pixels {
        px(size * self.scale)
    }
}

pub fn hsla(c: u32) -> Hsla {
    rgb(c).into()
}

pub fn palette(l: &Look) -> Palette {
    let c = &l.colors;
    Palette {
        bg: hsla(c.bg),
        bar: hsla(c.bar),
        card: hsla(c.card),
        header: hsla(c.header),
        popup: hsla(c.popup),
        hover: hsla(c.hover),
        border: hsla(c.border),
        text: hsla(c.text),
        dim: hsla(c.dim),
        accent: hsla(c.accent),
        logo: hsla(c.logo),
        status: hsla(c.status),
        power: hsla(c.power),
        ring: hsla(c.ring),
        off: hsla(c.off),
        warn: hsla(c.warn),
        button: hsla(c.button),
        button_text: hsla(c.button_text),
        field: hsla(c.field),
        signal: hsla(c.signal),
        relay: hsla(c.relay),
        icon: hsla(c.chat),
        star: hsla(c.star),
        scale: l.text as f32 / 100.,
        radius: px(l.radius as f32),
        row: px(l.row as f32),
        gap: px(l.gap as f32),
    }
}

/// Leva o tema às peças prontas (campos, controles deslizantes, seletor de cor).
pub fn apply_theme(l: &Look, cx: &mut App) {
    Theme::change(if l.light { ThemeMode::Light } else { ThemeMode::Dark }, None, cx);
    let p = palette(l);
    let t = Theme::global_mut(cx);
    t.radius = p.radius.min(px(8.));
    t.colors.foreground = p.text;
    t.colors.caret = p.text;
    t.colors.muted_foreground = p.dim;
    t.colors.border = p.border;
    t.colors.input = p.border;
    t.colors.ring = p.accent;
    t.colors.popover = p.popup;
    t.colors.popover_foreground = p.text;
    t.colors.primary = p.button;
    t.colors.primary_foreground = p.button_text;
    t.colors.slider_bar = p.accent;
    t.tokens.slider_bar = p.accent.into();
    t.tokens.popover = p.popup.into();
    // Cada janela pinta o próprio fundo, que pode ser translúcido.
    t.tokens.background = gpui::transparent_black().into();
    cx.refresh_windows();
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
        window_min_size: Some(size(px(280.), px(320.))),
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
    let opts = window_options("Malha VPN", 310., 436., cx);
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
            .w(px(40.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(17.))
            .hover(|s| s.bg(p.hover))
            .window_control_area(area)
            .child(label)
    };
    div()
        .id(id)
        .h(px(40.))
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .bg(p.bar)
        .child(
            div()
                .id("drag")
                .flex_1()
                .min_w_0()
                .h_full()
                .pl(px(if cfg!(target_os = "macos") { 66. } else { 30. }))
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

/// Sombra fina sob a barra de título.
pub fn bar_shadow() -> Div {
    div().h(px(5.)).w_full().flex_none().bg(linear_gradient(
        180.,
        linear_color_stop(gpui::black().opacity(0.35), 0.),
        linear_color_stop(gpui::black().opacity(0.), 1.),
    ))
}

#[derive(Clone)]
enum Menu {
    System,
    Network,
    Help,
    Net(String),
    Member { network: String, id: String },
    HubNet { server: String, id: String },
    HubMember { id: String, ip: String },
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
    labels: Vec<&'static str>,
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
    /// Transparência já pedida ao sistema para esta janela.
    translucent: bool,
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

pub fn button(id: &'static str, label: &str, primary: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .min_w(px(84.))
        .px(px(12.))
        .py(px(5.))
        .flex()
        .justify_center()
        .rounded(p.radius.min(px(12.)))
        .border_1()
        .border_color(if primary { p.button_text.opacity(0.8) } else { p.button })
        .cursor_pointer()
        .bg(p.button)
        .text_color(p.button_text)
        .font_weight(gpui::FontWeight::BOLD)
        .hover(|s| s.opacity(0.85))
        .child(label.to_string())
}

/// Barras de sinal: verde direto, amarelo por relay, × ausente.
fn signal(link: Option<(Link, u32)>, p: Palette) -> impl IntoElement {
    let (bars, color) = match link {
        None => (0, p.dim),
        Some((Link::Relay, _)) => (2, p.relay),
        Some((_, rtt)) => (
            if rtt < 80 { 4 } else if rtt < 160 { 3 } else { 2 },
            p.signal,
        ),
    };
    div()
        .w(px(26.))
        .flex_none()
        .h(px(13.))
        .flex()
        .items_end()
        .gap(px(1.5))
        .when(link.is_none(), |d| {
            d.child(div().text_size(px(9.)).line_height(px(9.)).text_color(p.text).child("✕"))
        })
        .children((if link.is_none() { 1 } else { 0 }..4).map(move |i| {
            div()
                .w(px(3.))
                .rounded(px(1.))
                .h(px(4. + 3. * i as f32))
                .bg(if i < bars { color } else { p.dim.opacity(0.4) })
        }))
}

/// Botão redondo. O GPUI não tem degradê radial; discos cada vez menores e mais
/// claros dão o mesmo volume.
fn knob(size: f32, color: Hsla, gradient: bool, p: Palette) -> Stateful<Div> {
    let disc = |d: f32, c: Hsla| {
        div().absolute().top(px((size - d) / 2.)).left(px((size - d) / 2.)).size(px(d))
            .rounded_full().bg(c)
    };
    let inner = size - 10.;
    let steps = if gradient { 14 } else { 1 };
    div()
        .id("power")
        .relative()
        .size(px(size))
        .flex_none()
        .cursor_pointer()
        .hover(|s| s.opacity(0.88))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .text_color(gpui::white())
        .font_weight(gpui::FontWeight::BOLD)
        .child(disc(size, p.ring))
        .child(disc(size - 7., gpui::white().opacity(0.9)))
        .children((0..steps).map(|i| {
            let c = Hsla { l: (color.l + 0.012 * i as f32).min(0.92), ..color };
            disc(inner * (1. - i as f32 / 16.), c)
        }))
}

impl Main {
    fn new(model: Entity<Model>, cx: &mut Cx) -> Self {
        let _obs = cx.observe(&model, |_, _, cx| cx.notify());
        Self { model, menu: None, dialog: None, collapsed: HashSet::new(), translucent: false, _obs }
    }

    fn t(&self, pt: &'static str, en: &'static str, cx: &App) -> &'static str {
        self.model.read(cx).t(pt, en)
    }

    fn open_menu(&mut self, menu: Menu, at: Point<Pixels>, cx: &mut Cx) {
        self.menu = Some((menu, at));
        cx.notify();
    }

    fn open_dialog(&mut self, d: Dialog, window: &mut Window, cx: &mut Cx) {
        let fields: Vec<(&'static str, bool, String)> = match d {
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
        let labels = fields.iter().map(|f| f.0).collect();
        let inputs: Vec<_> = fields
            .into_iter()
            .map(|(_, secret, value)| {
                cx.new(|cx| {
                    InputState::new(window, cx)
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
        self.dialog = Some((d, Form { labels, radmin: false, inputs, error: None, busy: false, _subs }));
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
            Dialog::Create if !form.radmin && v[1].chars().count() < MIN_NEW_PASSWORD => {
                Some(self.t(
                    "Use pelo menos 10 caracteres: quem descobrir a senha entra na rede.",
                    "Use at least 10 characters: anyone who guesses it can join.",
                    cx,
                ))
            }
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
        let line = || -> (&'static str, bool, Act) { ("", false, Box::new(|_, _, _| {})) };
        let dialog = |d: Dialog| -> Act { Box::new(move |t, w, cx| t.open_dialog(d.clone(), w, cx)) };
        match menu {
            Menu::System => {
                items.push((self.t("Alterar nome", "Change name", cx), true, dialog(Dialog::Name)));
                let s = self.t("Configurações", "Settings", cx);
                items.push((s, true, dialog(Dialog::Settings)));
                let s = self.t("Personalizar", "Customize", cx);
                items.push((s, true, Box::new(|this, _, cx| style::open(this.model.clone(), cx))));
                let s = self.t("Código", "Code", cx);
                items.push((s, true, Box::new(|this, _, cx| code::open(this.model.clone(), cx))));
                items.push(line());
                items.push((self.t("Sair", "Exit", cx), true, Box::new(|_, _, cx| cx.quit())));
            }
            Menu::Network => {
                let s = self.t("Criar rede", "Create network", cx);
                items.push((s, true, dialog(Dialog::Create)));
                let s = self.t("Conectar à rede", "Join network", cx);
                items.push((s, true, dialog(Dialog::Join)));
                items.push(line());
                let s = self.t("Usar convite", "Use invite", cx);
                items.push((s, true, open_servers(Some(Page::Invite(String::new())))));
                items.push((self.t("Servidores", "Servers", cx), true, open_servers(None)));
                let s = self.t("Hospedar servidor", "Host a server", cx);
                items.push((s, true, open_servers(Some(Page::Host))));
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
                items.push(line());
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
                items.push(line());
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
            Menu::HubNet { server, id } => {
                let n = self.model.read(cx).hub_network(server, id).cloned();
                let page = |tab| Page::Net { server: server.clone(), id: id.clone(), tab };
                let target = ChatTarget::Network(n.as_ref().map(|n| tag_of_secret(&n.secret)).unwrap_or_default());
                items.push((self.t("Chat da rede", "Network chat", cx), n.is_some(), open_chat(target)));
                let can = n.as_ref().is_some_and(|n| n.role >= n.invite_role);
                items.push((self.t("Convidar", "Invite", cx), can, open_servers(Some(page(1)))));
                items.push(line());
                let s = self.t("Membros e opções", "Members and options", cx);
                items.push((s, true, open_servers(Some(page(0)))));
                let s = self.t("Abrir servidor", "Open server", cx);
                items.push((s, true, open_servers(Some(Page::Server(server.clone())))));
            }
            Menu::HubMember { id, ip } => {
                let online = self.model.read(cx).peer(id).is_some();
                let s = self.t("Enviar mensagem", "Send message", cx);
                items.push((s, online, open_chat(ChatTarget::Peer(id.clone()))));
                let c = ip.clone();
                items.push((self.t("Copiar IP", "Copy IP", cx), true, Box::new(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(c.clone()))
                })));
                let c = ip.clone();
                let s = self.t("Pastas compartilhadas", "Shared folders", cx);
                items.push((s, online, Box::new(move |_, _, cx| open_shares(&c, cx))));
                items.push(line());
                let s = self.t("Propriedades e ping", "Properties and ping", cx);
                items.push((s, true, dialog(Dialog::Member(id.clone()))));
            }
            Menu::RadminNet(id) => {
                let admin = self.model.read(cx).radmin_network(id).is_some_and(|n| n.admin);
                let s = self.t("Propriedades", "Properties", cx);
                items.push((s, true, dialog(Dialog::RadminNet(id.clone()))));
                items.push(line());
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
                items.push(line());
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
            .min_w(px(170.))
            .p(px(2.))
            .text_color(p.text)
            .border_1()
            .border_color(p.border)
            .bg(p.popup)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .children(items.into_iter().enumerate().map(|(i, (label, on, act))| {
                if label.is_empty() {
                    return div().h(px(1.)).mx(px(2.)).my(px(3.)).bg(p.border).into_any_element();
                }
                div()
                    .id(("item", i))
                    .pl(px(26.))
                    .pr(px(16.))
                    .py(px(5.))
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
                    .into_any_element()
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
                let en = m.config.english;
                let (fw, no) = (m.config.firewall, m.config.notifications);
                let labels = [
                    m.t("Aparência", "Appearance"), m.t("Idioma", "Language"),
                    m.t("Notificações", "Notifications"),
                    m.t("Permitir todos os aplicativos no firewall", "Allow all apps in firewall"),
                ];
                let onoff = [m.t("Ativado", "On"), m.t("Desligado", "Off")];
                body.push(
                    div().flex().items_center().gap(px(8.))
                        .child(div().flex_1().child(labels[0]))
                        .child(button("customize", m.t("Personalizar", "Customize"), false, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dialog = None;
                                style::open(this.model.clone(), cx);
                                cx.notify();
                            })))
                        .child(button("code", m.t("Código", "Code"), false, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dialog = None;
                                code::open(this.model.clone(), cx);
                                cx.notify();
                            })))
                        .into_any_element(),
                );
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
                let label = self.t("Só meus servidores (sem relays públicos)", "Only my servers (no public relays)", cx);
                let on = self.model.read(cx).config.independent;
                body.push(self.choice(7, label, onoff, on, p, cx,
                    |m, v, _| { m.config.independent = v; m.save(); m.push_servers() }));
                let label = self.t("Escudo: ninguém acessa este PC", "Shield: block access to this PC", cx);
                let on = self.model.read(cx).config.shield;
                body.push(self.choice(6, label, onoff, on, p, cx, |m, v, _| m.set_shield(v)));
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
                for (server, n) in m.hub_networks() {
                    if let Some(x) = n.members.iter().find(|x| x.id == *id) {
                        body.push(row(m.t("Nome", "Name"), x.name.clone()).into_any_element());
                        let place = format!("{} ({}, {})", x.ip, n.name, m.server_name(server));
                        body.push(row("IPv4", place).into_any_element());
                    }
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
                            body.push(div().text_color(p.off).child(m.t(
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
                    .child(div().flex().rounded(p.radius.min(px(10.))).overflow_hidden().bg(p.field).children(
                        kinds.into_iter().enumerate().map(|(i, name)| {
                            div().id(("kind", i)).px(px(8.)).py(px(3.)).cursor_pointer()
                                .when((i == 1) == radmin, |d| {
                                    d.bg(p.button).text_color(p.button_text)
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
            .top(px(40.))
            .left_0()
            .right_0()
            .bottom_0()
            .bg(gpui::black().opacity(0.45))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(294.))
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(p.accent)
                    .bg(p.bg)
                    .shadow_lg()
                    .child(
                        div().h(px(34.)).flex_none().pl(px(10.)).flex().items_center().bg(p.bar)
                            .child(div().flex_1().min_w_0().truncate().text_size(p.fs(14.))
                                .child(title))
                            .child(div().id("dialog-x").w(px(34.)).h_full().flex().items_center()
                                .justify_center().text_size(px(15.)).cursor_pointer()
                                .hover(|s| s.bg(p.hover)).child("✕")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dialog = None;
                                    cx.notify();
                                }))),
                    )
                    .child(bar_shadow())
                    .child(
                        div()
                            .id("dialog")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(10.))
                            .pt(px(4.))
                            .pb(px(10.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .children(form.inputs.iter().zip(&form.labels).map(|(i, label)| {
                                div().flex().items_center().gap(px(6.))
                                    .child(div().w(px(96.)).flex_none().child(*label))
                                    .child(div().flex_1().min_w_0().rounded(px(5.)).bg(p.card)
                                        .child(Input::new(i).small()))
                            }))
                            .children(body)
                            .when_some(form.error.clone(), |d, e| {
                                d.child(div().text_color(p.off).child(e))
                            })
                            .child(
                                div()
                                    .mt(px(2.))
                                    .flex()
                                    .justify_end()
                                    .gap(px(6.))
                                    .when_some(confirm, |d, label| {
                                        let label = if form.busy { wait } else { label };
                                        d.child(button("ok", label, true, p).on_click(
                                            cx.listener(|this, _, w, cx| this.submit(w, cx)),
                                        ))
                                    })
                                    .child(button("cancel", cancel, false, p).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.dialog = None;
                                            cx.notify();
                                        }),
                                    )),
                            ),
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
            .child(div().flex().rounded(p.radius.min(px(10.))).overflow_hidden().bg(p.field).children(
                names.into_iter().enumerate().map(|(i, name)| {
                    let value = i == 0;
                    div()
                        .id(("choice", id * 2 + i))
                        .px(px(8.))
                        .py(px(3.))
                        .cursor_pointer()
                        .when(value == first, |d| d.bg(p.button).text_color(p.button_text))
                        .child(name)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.model.update(cx, |m, cx| { set(m, value, cx); cx.notify() });
                        }))
                }),
            ))
            .into_any_element()
    }

    // ---- conteúdo

    fn render_knob(&self, p: Palette, cx: &mut Cx) -> impl IntoElement + use<> {
        let m = self.model.read(cx);
        let (color, caption) = if m.state.power {
            (p.power, "ON")
        } else if m.starting {
            (p.warn, "…")
        } else {
            (p.off, "OFF")
        };
        let size = m.look().knob as f32;
        knob(size, color, m.look().gradient, p)
            .text_size(px(size * 0.17))
            .child(svg().path("malha/power.svg").size(px(size * 0.27)).text_color(gpui::white()))
            .child(caption)
            .on_click(cx.listener(|this, _, _, cx| {
                this.model.update(cx, |m, cx| m.toggle_power(cx))
            }))
    }

    fn render_status(&self, p: Palette, cx: &mut Cx) -> impl IntoElement + use<> {
        let knob = self.render_knob(p, cx).into_any_element();
        let m = self.model.read(cx);
        let on = m.state.power;
        let (label, color) = if on && m.state.online {
            ("Online", p.status)
        } else if on || m.starting {
            (m.t("Conectando…", "Connecting…"), p.warn)
        } else {
            ("Offline", p.off)
        };
        let show_ip = m.look().show_ip;
        let ip = m.state.ip.clone();
        div()
            .id("status")
            .mx(px(10.))
            .px(px(9.))
            .py(px(9.))
            .flex_none()
            .rounded(p.radius)
            .bg(p.card)
            // Caminho para "Personalizar" mesmo com a barra de menus escondida.
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                this.open_menu(Menu::System, e.position, cx)
            }))
            .child(
                div()
                    .flex()
                    .gap(px(7.))
                    .child(
                        knob,
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_start()
                            .child(
                                div().w_full().truncate().text_size(p.fs(17.)).text_color(p.accent)
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .child(m.config.name.clone()),
                            )
                            .when(show_ip, |d| d.child(
                                div()
                                    .id("ip")
                                    .cursor_pointer()
                                    .text_size(p.fs(15.))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .child(if ip.is_empty() { "—".into() } else { ip.clone() })
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(ip.clone()))
                                    }),
                            ))
                            .child(
                                div().mt(px(3.)).px(px(10.)).py(px(1.)).rounded_full().bg(color)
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
                d.child(div().id("notice").mt(px(6.)).cursor_pointer().text_color(p.warn)
                    .child(format!("{n}  ✕"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |m, cx| { m.notice = None; cx.notify() })
                    })))
            })
            .when_some(m.error.clone(), |d, e| {
                d.child(div().mt(px(6.)).text_color(p.off).child(e))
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

    fn hub_view(&self, server: &str, n: &NetworkView, cx: &App) -> NetView {
        let m = self.model.read(cx);
        let (tag, me) = (tag_of_secret(&n.secret), m.my_id());
        let mut rows: Vec<Row> = n.members.iter().filter(|x| x.id != me)
            .map(|x| Row {
                link: m.peer(&x.id).filter(|v| v.networks.contains(&tag)).map(|v| (v.link, v.rtt_ms)),
                unread: m.unread.contains(&ChatTarget::Peer(x.id.clone())),
                owner: x.role == Role::Owner,
                name: x.name.clone(),
                ip: x.ip.to_string(),
                menu: Menu::HubMember { id: x.id.clone(), ip: x.ip.to_string() },
                chat: Some(ChatTarget::Peer(x.id.clone())),
            })
            .collect();
        rows.sort_by_key(|x| (x.link.is_none(), x.name.to_lowercase()));
        let online = m.hub(server).is_some_and(|s| s.online);
        NetView {
            name: n.name.clone(),
            enabled: true,
            note: Some(if online { m.t("servidor", "server") } else { m.t("servidor fora do ar", "server offline") }),
            menu: Menu::HubNet { server: server.into(), id: n.id.clone() },
            chat: Some(ChatTarget::Network(tag)),
            key: format!("{server}/{}", n.id),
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
        let look = self.model.read(cx).look().clone();
        let hidden = |x: &Row| !look.show_offline && x.link.is_none();
        let rows: Vec<Row> = rows.into_iter().filter(|x| !hidden(x)).collect();
        let chat = chat.filter(|_| look.show_chat);
        let m = self.model.read(cx);
        let unread = chat.as_ref().is_some_and(|c| m.unread.contains(c));
        let empty = m.t("Nenhum outro membro ainda", "No other members yet");
        div()
            .mb(p.gap)
            .p(px(5.))
            .rounded(p.radius)
            .bg(p.card)
            .child(
                div()
                    .id(("net", i))
                    .h(p.row)
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .rounded(p.radius.max(px(4.)))
                    .bg(p.header)
                    .hover(|s| s.bg(p.hover))
                    .when(!enabled, |d| d.text_color(p.dim))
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
                    .child(div().flex_1().min_w_0().truncate().text_size(p.fs(13.))
                        .font_weight(gpui::FontWeight::BOLD).child(name))
                    .when_some(note, |d, n| d.child(div().text_color(p.dim).child(n)))
                    .when_some(chat, |d, t| {
                        d.child(
                            div()
                                .id("netchat")
                                .child(chat_icon(
                                    if unread { p.warn } else { p.icon }, 15.))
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
                        .pt(px(2.))
                        .when(rows.is_empty(), |d| {
                            d.child(div().px(px(24.)).pb(px(3.)).text_color(p.dim).child(empty))
                        })
                        .children(rows.into_iter().enumerate().map(|(j, x)| {
                            let Row { link, unread, owner, name, ip, menu, chat } = x;
                            let color = if link.is_some() { p.text } else { p.dim };
                            div()
                                .id(("member", i * 10_000 + j))
                                .h(p.row)
                                .pl(px(20.))
                                .pr(px(8.))
                                .rounded_full()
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
                                .when(look.show_signal, |d| d.child(signal(link, p)))
                                .child(div().flex_1().min_w_0().truncate().child(name))
                                .when(owner && look.show_star, |d| {
                                    d.child(div().mr(px(4.)).text_color(p.star).child("★"))
                                })
                                .when(unread, |d| {
                                    d.child(chat_icon(p.warn, 12.))
                                })
                                .when(look.show_member_ip, |d| {
                                    d.child(div().ml(px(4.)).flex_none().text_right().child(ip))
                                })
                        })),
                )
            })
    }

    fn render_menubar(&self, p: Palette, cx: &mut Cx) -> impl IntoElement + use<> {
        let m = self.model.read(cx);
        let look = m.look().clone();
        let unread = !m.unread.is_empty();
        let menus = [
            (m.t("Sistema", "System"), Menu::System),
            (m.t("Rede", "Network"), Menu::Network),
            (m.t("Ajuda", "Help"), Menu::Help),
        ];
        div()
            .flex_none()
            .when(look.show_menu, |d| {
                d.child(
                    div()
                        .h(px(29.))
                        .flex_none()
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .text_size(p.fs(13.))
                        .children(menus.into_iter().enumerate().map(|(i, (label, menu))| {
                            div()
                                .id(("menu", i))
                                .px(px(5.))
                                .py(px(1.))
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .child(label)
                                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                                    let at = point(e.position().x - px(12.), px(72.));
                                    this.open_menu(menu.clone(), at, cx)
                                }))
                        }))
                        .child(div().flex_1())
                        .when(look.show_chat, |d| {
                            d.child(
                                div()
                                    .id("chats")
                                    .cursor_pointer()
                                    .child(chat_icon(if unread { p.warn } else { p.icon }, 18.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        chat::open(this.model.clone(), None, cx)
                                    })),
                            )
                        }),
                )
            })
            .when(!look.show_menu, |d| d.child(div().h(px(5.)).flex_none()))
    }

    fn render_networks(&self, p: Palette, cx: &mut Cx) -> impl IntoElement + use<> {
        let m = self.model.read(cx);
        let networks = m.config.networks.clone();
        let labels = [
            m.t("Criar rede", "Create network"),
            m.t("Conectar à rede", "Join network"),
            m.t("Usar convite", "Use invite"),
        ];
        let radmin = m.state.radmin.clone();
        let mut views: Vec<NetView> = networks.iter().map(|n| self.p2p_view(n, cx)).collect();
        views.extend(self.model.read(cx).hub_networks().map(|(s, n)| self.hub_view(s, n, cx)));
        views.extend(radmin.iter().flat_map(|r| &r.networks).map(|n| self.radmin_view(n, cx)));
        let list: Vec<_> = views.into_iter().enumerate()
            .map(|(i, n)| self.render_network(i, n, p, cx).into_any_element())
            .collect();
        let start = list.is_empty().then(|| {
            div().h_full().flex().items_center().justify_center().child(
                div()
                    .w(px(222.))
                    .p(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .rounded(p.radius + px(6.))
                    .border_2()
                    .border_color(p.border)
                    .bg(p.field)
                    .child(button("start-create", labels[0], true, p).py(px(7.)).on_click(
                        cx.listener(|this, _, w, cx| this.open_dialog(Dialog::Create, w, cx)),
                    ))
                    .child(button("start-join", labels[1], false, p).py(px(7.)).on_click(
                        cx.listener(|this, _, w, cx| this.open_dialog(Dialog::Join, w, cx)),
                    ))
                    .child(button("start-invite", labels[2], false, p).py(px(7.)).on_click(
                        cx.listener(|this, _, w, cx| {
                            open_servers(Some(Page::Invite(String::new())))(this, w, cx)
                        }),
                    )),
            )
        });

        div()
            .id("networks")
            .flex_1()
            .min_h_0()
            .mt(p.gap)
            .px(px(10.))
            .overflow_y_scroll()
            .children(start)
            .children(list)
    }
}

fn open_chat(t: ChatTarget) -> Box<dyn Fn(&mut Main, &mut Window, &mut Cx)> {
    Box::new(move |this, _, cx| chat::open(this.model.clone(), Some(t.clone()), cx))
}

fn open_servers(page: Option<Page>) -> Box<dyn Fn(&mut Main, &mut Window, &mut Cx)> {
    Box::new(move |this, _, cx| servers::open(this.model.clone(), page.clone(), cx))
}

fn open_shares(ip: &str, cx: &App) {
    if cfg!(windows) {
        let _ = std::process::Command::new("explorer.exe").arg(format!(r"\\{ip}")).spawn();
    } else {
        cx.open_url(&format!("smb://{ip}"));
    }
}

pub fn bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.),
        1_048_576..1_073_741_824 => format!("{:.1} MB", n as f64 / 1_048_576.),
        _ => format!("{:.2} GB", n as f64 / 1_073_741_824.),
    }
}

/// Alça no canto para mudar o tamanho da janela.
fn grip(p: Palette) -> impl IntoElement {
    let dot = |x: f32, y: f32| {
        div().absolute().right(px(2. + x * 4.)).bottom(px(2. + y * 4.)).size(px(3.))
            .bg(p.dim.opacity(0.8))
    };
    div()
        .id("grip")
        .absolute()
        .right_0()
        .bottom_0()
        .size(px(16.))
        .cursor_nwse_resize()
        .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_resize(ResizeEdge::BottomRight))
        .children([(0., 0.), (1., 0.), (2., 0.), (0., 1.), (1., 1.), (0., 2.)]
            .map(|(x, y)| dot(x, y)))
}

impl Render for Main {
    fn render(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let m = self.model.read(cx);
        let look = m.look().clone();
        // Só com transparência pedida: compor a janela custa mais.
        let translucent = look.opacity < 100;
        if self.translucent != translucent {
            self.translucent = translucent;
            window.set_background_appearance(if translucent {
                WindowBackgroundAppearance::Transparent
            } else {
                WindowBackgroundAppearance::Opaque
            });
        }
        // Caixas de diálogo e menus usam `p`, sempre opacos; a janela usa `w`.
        let p = palette(&look);
        let (glass, cards) = (look.opacity as f32 / 100., look.card_opacity as f32 / 100.);
        let w = Palette {
            bg: p.bg.opacity(glass),
            bar: p.bar.opacity(glass),
            card: p.card.opacity(cards),
            header: if p.header == p.card {
                gpui::transparent_black()
            } else {
                p.header.opacity(cards)
            },
            ..p
        };
        let custom = m.live.window.clone();
        let title = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .font_weight(gpui::FontWeight::BOLD)
            .when(look.show_logo, |d| {
                d.child(svg().path("malha/shield.svg").size(px(30.)).flex_none()
                    .text_color(p.logo))
            })
            .child(small_caps(&look.title, p.logo, p))
            .child(small_caps(&look.subtitle, p.dim, p));
        let menu = self.menu.clone().map(|(menu, at)| {
            deferred(anchored().position(at).snap_to_window_with_margin(px(4.))
                .child(self.render_menu(&menu, p, cx))).with_priority(2)
        });
        let dialog = self.dialog.as_ref().map(|(d, f)| self.render_dialog(d, f, p, cx));
        // Janela do script, ou a original.
        let content = match custom {
            Some(list) => div().flex_1().min_h_0().flex().flex_col()
                .children(self.draw_all(&list, w, cx)),
            None => div().flex_1().min_h_0().flex().flex_col()
                .child(self.render_menubar(w, cx))
                .child(self.render_status(w, cx))
                .child(self.render_networks(w, cx)),
        };

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(w.bg)
            .text_color(p.text)
            .text_size(p.fs(12.))
            .when(!look.font.is_empty(), |d| d.font_family(look.font.clone()))
            .when(!cfg!(windows), |d| d.border_1().border_color(p.border))
            .when(!look.image.is_empty(), |d| {
                d.child(
                    img(std::path::PathBuf::from(&look.image))
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .opacity(look.image_opacity as f32 / 100.),
                )
            })
            .child(
                // Saída de emergência: funciona seja qual for a janela do script.
                div().flex_none().w_full()
                    .on_mouse_down(MouseButton::Right, cx.listener(
                        |this, e: &MouseDownEvent, _, cx| {
                            this.open_menu(Menu::System, e.position, cx)
                        },
                    ))
                    .child(titlebar("titlebar", title.into_any_element(), w)),
            )
            .child(bar_shadow())
            .child(content)
            .child(grip(p))
            .children(dialog)
            .children(menu)
    }
}

/// Maiúsculas com a primeira letra maior, como em letreiros.
fn small_caps(text: &str, color: Hsla, p: Palette) -> impl IntoElement {
    let mut chars = text.chars();
    let first: String = chars.next().into_iter().flat_map(char::to_uppercase).collect();
    let rest = chars.as_str().to_uppercase();
    // Siglas curtas ficam todas do mesmo tamanho.
    let small = if text.chars().count() <= 3 { 18. } else { 15. };
    div()
        .flex()
        .items_baseline()
        .text_color(color)
        .child(div().text_size(p.fs(18.)).child(first))
        .child(div().text_size(p.fs(small)).child(rest))
}
