//! Janela "Servidores": convites, servidores salvos, painel e hospedagem.

use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{
    AnyElement, AnyWindowHandle, App, ClipboardItem, Context, Div, ElementId, Entity, Global,
    Image, ImageFormat, PathPromptOptions, SharedString, Stateful, Subscription, WeakEntity,
    Window, div, img, prelude::*, px,
};
use gpui_component::{
    Root, Sizable,
    input::{Input, InputEvent, InputState},
};
use malha_core::{
    hub::{
        AdminEvent, Banned, InviteSpec, InviteState, InviteView, MemberAction, NetworkView,
        Preview, Reply, Request, Role, Settings, Status, Token, UserAction, UserView,
    },
};

use super::{fingerprint, host_dir, is_invite, parse_server};
use crate::{
    model::Model,
    ui::{Palette, bar_shadow, button, bytes, palette, titlebar, window_options},
};

#[derive(Default)]
struct ServersWindow(Option<(AnyWindowHandle, WeakEntity<Servers>)>);
impl Global for ServersWindow {}

#[derive(Clone, PartialEq)]
pub enum Page {
    /// Link recebido, ou vazio para colar um.
    Invite(String),
    Host,
    Server(String),
    Net { server: String, id: String, tab: usize },
}

pub fn open(model: Entity<Model>, page: Option<Page>, cx: &mut App) {
    if let Some((w, view)) = cx.default_global::<ServersWindow>().0.clone() {
        let to = page.clone();
        let ok = w.update(cx, |_, window, cx| {
            window.activate_window();
            if let Some(to) = to {
                let _ = view.update(cx, |s, cx| s.go(to, window, cx));
            }
        });
        if ok.is_ok() {
            return;
        }
    }
    let title = model.read(cx).t("Servidores – Malha VPN", "Servers – Malha VPN");
    let opts = window_options(title, 720., 540., cx);
    cx.open_window(opts, move |window, cx| {
        let view = cx.new(|cx| Servers::new(model, window, cx));
        cx.default_global::<ServersWindow>().0 = Some((window.window_handle(), view.downgrade()));
        let first = view.read(cx).first_page(cx);
        view.update(cx, |s, cx| s.go(page.unwrap_or(first), window, cx));
        cx.new(|cx| Root::new(view, window, cx))
    })
    .detach_and_log_err(cx);
}

/// O que o servidor respondeu para a página aberta.
#[derive(Default)]
struct Data {
    status: Option<Status>,
    users: Option<Vec<UserView>>,
    events: Option<Vec<AdminEvent>>,
    networks: Option<Vec<NetworkView>>,
    invites: Option<Vec<InviteView>>,
    bans: Option<Vec<Banned>>,
    error: Option<String>,
}

enum Value {
    Text(Entity<InputState>),
    Choice(Vec<&'static str>, usize),
}

struct Form {
    kind: Kind,
    title: String,
    text: Option<String>,
    fields: Vec<(&'static str, Value)>,
    error: Option<String>,
    busy: bool,
    _subs: Vec<Subscription>,
}

#[derive(Clone)]
enum Kind {
    AddServer,
    RemoveServer(String),
    Create(String),
    Edit { server: String, id: String },
    Invite { server: String, id: String },
    InviteEdit { server: String, id: String, invite: String },
    Ip { server: String, network: String, id: String },
    Settings { server: String },
    Password(String),
    Confirm { server: String, request: Request },
}

/// Convite recém-criado. O link só existe aqui: o servidor guarda apenas o hash.
struct Shown {
    link: String,
    web: Option<String>,
    qr: Option<Arc<Image>>,
}

struct Servers {
    model: Entity<Model>,
    page: Page,
    tab: usize,
    link: Entity<InputState>,
    password: Entity<InputState>,
    preview: Option<(Token, Preview)>,
    selected: Option<String>,
    form: Option<Form>,
    shown: Option<Shown>,
    data: Data,
    busy: bool,
    note: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

type Cx<'a> = Context<'a, Servers>;

fn when(at: u64) -> String {
    chrono::DateTime::from_timestamp(at as i64, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%d/%m/%y %H:%M").to_string())
        .unwrap_or_default()
}

/// Dois endereços bastam para reconhecer; o convite leva todos.
fn addrs(t: &Token) -> String {
    t.addrs.iter().take(2).cloned().collect::<Vec<_>>().join("\n")
}

fn uptime(s: u64) -> String {
    match (s / 86400, s / 3600 % 24, s / 60 % 60) {
        (0, 0, m) => format!("{m} min"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

fn mini(id: impl Into<ElementId>, label: &str, p: Palette) -> Stateful<Div> {
    div().id(id).px(px(8.)).py(px(2.)).rounded(p.radius.min(px(8.))).cursor_pointer()
        .bg(p.button).text_color(p.button_text).hover(|s| s.opacity(0.85)).flex_none()
        .child(label.to_string())
}

fn line(k: &str, v: String, p: Palette) -> Div {
    div().flex().gap(px(8.))
        .child(div().w(px(150.)).flex_none().text_color(p.dim).child(k.to_string()))
        .child(div().flex_1().min_w_0().child(v))
}

fn qr(text: &str) -> Option<Arc<Image>> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let w = code.width();
    let path: String = code.to_colors().iter().enumerate()
        .filter(|(_, c)| **c == qrcode::Color::Dark)
        .map(|(i, _)| format!("M{} {}h1v1h-1z", i % w + 4, i / w + 4))
        .collect();
    let side = w + 8;
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{0}' height='{0}' viewBox='0 0 {side} {side}' \
         shape-rendering='crispEdges'><rect width='{side}' height='{side}' fill='#fff'/><path d='{path}' fill='#000'/></svg>",
        side * 6
    );
    Some(Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())))
}

fn parse_subnet(s: &str) -> Option<(std::net::Ipv4Addr, u8)> {
    let (ip, p) = s.split_once('/')?;
    Some((ip.trim().parse().ok()?, p.trim().parse().ok()?))
}

impl Servers {
    fn new(model: Entity<Model>, window: &mut Window, cx: &mut Cx) -> Self {
        let m = model.read(cx);
        let hints = [
            m.t("Cole aqui o link do convite", "Paste the invite link here"),
            m.t("Senha do convite", "Invite password"),
        ];
        let link = cx.new(|cx| InputState::new(window, cx).placeholder(hints[0]));
        let password = cx.new(|cx| InputState::new(window, cx).placeholder(hints[1]).masked(true));
        let _subs = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe_in(&link, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } => this.check(cx),
                // A prévia é do link antigo.
                InputEvent::Change => { this.preview = None; cx.notify() }
                _ => {}
            }),
            cx.subscribe_in(&password, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.redeem(cx);
                }
            }),
        ];
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                if this.update(cx, |s: &mut Self, cx| s.load(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            model, page: Page::Host, tab: 0, link, password, preview: None, selected: None,
            form: None, shown: None, data: Data::default(), busy: false, note: None, _subs,
        }
    }

    fn first_page(&self, cx: &App) -> Page {
        self.model.read(cx).config.servers.first()
            .map_or(Page::Invite(String::new()), |s| Page::Server(s.cfg.id.clone()))
    }

    fn t(&self, pt: &'static str, en: &'static str, cx: &App) -> &'static str {
        self.model.read(cx).t(pt, en)
    }

    fn go(&mut self, page: Page, window: &mut Window, cx: &mut Cx) {
        if let Page::Invite(l) = &page {
            self.preview = None;
            self.link.update(cx, |s, cx| s.set_value(l.clone(), window, cx));
            self.password.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.tab = if let Page::Net { tab, .. } = &page { *tab } else { 0 };
        self.page = page;
        (self.form, self.shown, self.selected, self.note) = (None, None, None, None);
        self.data = Data::default();
        self.load(cx);
        // Um servidor que já usamos não aprende nada novo com a consulta.
        if let Page::Invite(l) = &self.page
            && let Ok(t) = Token::parse(l)
            && self.known(&t, cx)
        {
            self.check(cx);
        }
        cx.notify();
    }

    fn known(&self, t: &Token, cx: &App) -> bool {
        let id = t.server.to_string();
        self.model.read(cx).config.servers.iter().any(|s| s.cfg.id == id)
    }

    // ---- pedidos

    fn load(&mut self, cx: &mut Cx) {
        let (server, requests) = match &self.page {
            Page::Server(s) => {
                let admin = self.model.read(cx).hub(s).is_some_and(|h| h.online && h.snapshot.admin);
                let r = match (admin, self.tab) {
                    (true, 0) => vec![Request::Networks],
                    (true, 1) => vec![Request::Status],
                    (true, 2) => vec![Request::Users],
                    (true, 3) => vec![Request::Events],
                    _ => vec![],
                };
                (s.clone(), r)
            }
            Page::Net { server, id, .. } => {
                let m = self.model.read(cx);
                let online = m.hub(server).is_some_and(|h| h.online);
                let admin = m.hub(server).is_some_and(|h| h.snapshot.admin);
                let network = id.clone();
                let mut r = match self.tab {
                    1 => vec![Request::Invites { network }],
                    2 => vec![Request::Pending { network }],
                    3 => vec![Request::Bans { network }],
                    _ => vec![],
                };
                if admin {
                    r.push(Request::Networks);
                }
                (server.clone(), if online { r } else { vec![] })
            }
            _ => return,
        };
        for r in requests {
            let at = (self.page.clone(), self.tab);
            let task = self.model.update(cx, |m, cx| m.hub_request(&server, r, cx));
            cx.spawn(async move |this, cx| {
                let r = task.await;
                let _ = this.update(cx, |this, cx| {
                    // A pessoa já pode ter mudado de página.
                    if (this.page.clone(), this.tab) != at {
                        return;
                    }
                    let d = &mut this.data;
                    d.error = None;
                    match r {
                        Ok(Reply::Status(x)) => d.status = Some(x),
                        Ok(Reply::Users(x)) => d.users = Some(x),
                        Ok(Reply::Events(x)) => d.events = Some(x),
                        Ok(Reply::Networks(x)) => d.networks = Some(x),
                        Ok(Reply::Invites(x)) => d.invites = Some(x),
                        Ok(Reply::Bans(x)) => d.bans = Some(x),
                        Ok(_) => {}
                        Err(e) => d.error = Some(e),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Faz um pedido e mostra o resultado. Fecha o formulário se deu certo.
    fn act(&mut self, server: &str, r: Request, cx: &mut Cx) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.note = None;
        if let Some(f) = &mut self.form {
            (f.busy, f.error) = (true, None);
        }
        let leaving = matches!(r, Request::Delete { .. } | Request::Leave { .. });
        let server = server.to_string();
        let task = self.model.update(cx, |m, cx| m.hub_request(&server, r, cx));
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(reply) => {
                        this.form = None;
                        this.note = Some((true, this.t("Pronto.", "Done.", cx).into()));
                        if leaving {
                            (this.page, this.tab) = (Page::Server(server), 0);
                            this.data = Data::default();
                        }
                        this.answered(reply, cx);
                        this.load(cx);
                    }
                    Err(e) => match &mut this.form {
                        Some(f) => (f.busy, f.error) = (false, Some(e)),
                        None => this.note = Some((false, e)),
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn answered(&mut self, reply: Reply, cx: &mut Cx) {
        match reply {
            Reply::Invite { token, .. } => {
                let Ok(t) = Token::parse(&token) else { return };
                let base = match &self.page {
                    Page::Net { server, .. } => {
                        self.model.read(cx).hub(server).and_then(|h| h.snapshot.info.web.clone())
                    }
                    _ => None,
                };
                let web = base.map(|b| format!("{b}/join/{token}"));
                let link = t.link();
                self.note = None;
                self.shown = Some(Shown { qr: qr(web.as_ref().unwrap_or(&link)), link, web });
            }
            Reply::Export(text) => {
                self.note = None;
                let dir = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
                let path = cx.prompt_for_new_path(&dir, Some("malha-servidor.json"));
                cx.spawn(async move |this, cx| {
                    let Ok(Ok(Some(path))) = path.await else { return };
                    let r = malha_server::write_private(&path, text.as_bytes());
                    let _ = this.update(cx, |this, cx| {
                        this.note = Some(match r {
                            Ok(()) => (true, this.t(
                                "Cópia gravada. Ela dá acesso às redes: guarde em lugar seguro.",
                                "Backup saved. It grants access to the networks: keep it safe.", cx).into()),
                            Err(e) => (false, format!("{e:#}")),
                        });
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => {}
        }
    }

    fn import(&mut self, server: String, window: &mut Window, cx: &mut Cx) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false, prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(text) = paths.first().map(std::fs::read_to_string) else { return };
            let _ = this.update_in(cx, |this, window, cx| match text {
                Ok(text) => {
                    let q = this.t(
                        "Restaurar esta cópia? As redes, os membros e os convites atuais serão substituídos.",
                        "Restore this backup? Current networks, members and invites are replaced.", cx);
                    this.confirm(server, Request::Import(text), q.into(), window, cx);
                }
                Err(e) => { this.note = Some((false, e.to_string())); cx.notify() }
            });
        })
        .detach();
    }

    // ---- convite recebido

    fn check(&mut self, cx: &mut Cx) {
        if self.busy {
            return;
        }
        let t = match Token::parse(&self.link.read(cx).value()) {
            Ok(t) => t,
            Err(e) => {
                self.note = Some((false, format!("{e:#}")));
                return cx.notify();
            }
        };
        (self.busy, self.note, self.preview) = (true, None, None);
        let r = Request::Preview { secret: t.secret_hex() };
        let task = self.model.update(cx, |m, cx| m.hub_once(t.server_cfg(), r, cx));
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(Reply::Preview(p)) => this.preview = Some((t, p)),
                    Ok(_) => {}
                    Err(e) => this.note = Some((false, e)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn redeem(&mut self, cx: &mut Cx) {
        let Some((t, p)) = self.preview.clone().filter(|_| !self.busy) else { return };
        let password = Some(self.password.read(cx).value().to_string()).filter(|s| !s.is_empty());
        (self.busy, self.note) = (true, None);
        let task = self.model.update(cx, |m, cx| {
            let name = m.config.name.clone();
            m.hub_once(t.server_cfg(), Request::Redeem { secret: t.secret_hex(), password, name }, cx)
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(Reply::Joined { pending, .. }) => {
                        this.model.update(cx, |m, cx| {
                            m.add_server(&p.server.name, t.server_cfg());
                            cx.notify();
                        });
                        let on = this.model.read(cx).state.power;
                        let text = if pending {
                            this.t("Pedido enviado. Um administrador precisa aprovar.",
                                "Request sent. An administrator must approve it.", cx)
                        } else if on {
                            this.t("Você entrou na rede.", "You joined the network.", cx)
                        } else {
                            this.t("Você entrou na rede. Ligue a VPN para se conectar.",
                                "You joined the network. Turn the VPN on to connect.", cx)
                        };
                        this.preview = None;
                        this.page = Page::Server(t.server.to_string());
                        this.note = Some((true, text.into()));
                    }
                    Ok(_) => {}
                    Err(e) => this.note = Some((false, e)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ---- formulários

    fn show(
        &mut self,
        kind: Kind,
        title: String,
        text: Option<String>,
        fields: Vec<(&'static str, Field)>,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        let mut _subs = vec![];
        let mut focused = false;
        let fields = fields.into_iter()
            .map(|(label, f)| {
                let secret = matches!(f, Field::Secret(_));
                let v = match f {
                    Field::Choice(names, i) => Value::Choice(names, i),
                    Field::Text(value) | Field::Secret(value) => {
                        let i = cx.new(|cx| InputState::new(window, cx).masked(secret).default_value(value));
                        _subs.push(cx.subscribe_in(&i, window, |this, _, ev: &InputEvent, _, cx| {
                            if matches!(ev, InputEvent::PressEnter { .. }) {
                                this.submit(cx);
                            }
                        }));
                        if !std::mem::replace(&mut focused, true) {
                            i.update(cx, |s, cx| s.focus(window, cx));
                        }
                        Value::Text(i)
                    }
                };
                (label, v)
            })
            .collect();
        self.form = Some(Form { kind, title, text, fields, error: None, busy: false, _subs });
        cx.notify();
    }

    fn confirm(&mut self, server: String, request: Request, q: String, w: &mut Window, cx: &mut Cx) {
        let title = self.t("Confirmar", "Confirm", cx).into();
        self.show(Kind::Confirm { server, request }, title, Some(q), vec![], w, cx);
    }

    fn submit(&mut self, cx: &mut Cx) {
        let Some(f) = self.form.as_ref().filter(|f| !f.busy) else { return };
        let v: Vec<String> = f.fields.iter()
            .map(|(_, v)| match v {
                Value::Text(i) => i.read(cx).value().trim().to_string(),
                Value::Choice(_, i) => i.to_string(),
            })
            .collect();
        let some = |i: usize| Some(v[i].clone()).filter(|s| !s.is_empty());
        let yes = |i: usize| v[i] == "0";
        let role = |i: usize| match v[i].as_str() {
            "0" => Role::Member,
            "1" => Role::Admin,
            _ => Role::Owner,
        };
        let bad = self.t("Confira os campos numéricos.", "Check the numeric fields.", cx);
        let bad_ttl = self.t("Validade: use 30m, 12h ou 7d.", "Expiry: use 30m, 12h or 7d.", cx);
        let num = |i: usize| v[i].parse::<u32>().map_err(|_| bad.to_string());
        let limit = |i: usize| some(i).map(|x| x.parse::<u32>().map_err(|_| bad.to_string())).transpose();
        let ttl = |i: usize| some(i)
            .map(|x| malha_server::cli::duration(&x).map_err(|_| bad_ttl.to_string())).transpose();
        let built: Result<(String, Request), String> = match f.kind.clone() {
            Kind::AddServer => {
                match parse_server(&v[0]) {
                    Some(mut cfg) => {
                        cfg.password = some(1);
                        let page = Page::Server(cfg.id.clone());
                        let name = cfg.addrs[0].clone();
                        self.model.update(cx, |m, cx| { m.add_server(&name, cfg); cx.notify() });
                        (self.form, self.page, self.tab) = (None, page, 0);
                        return cx.notify();
                    }
                    None => Err(self.t("Use o formato identidade@endereço:porta.",
                        "Use the format identity@address:port.", cx).into()),
                }
            }
            Kind::RemoveServer(id) => {
                self.model.update(cx, |m, cx| {
                    if host_dir().and_then(|d| malha_server::Data(d).server_key())
                        .is_ok_and(|k| k.public().to_string() == id) && m.config.host
                    {
                        m.set_host(false);
                    }
                    m.remove_server(&id);
                    cx.notify();
                });
                self.form = None;
                self.page = self.first_page(cx);
                return cx.notify();
            }
            Kind::Create(server) => {
                let subnet = some(2).map(|s| parse_subnet(&s).ok_or_else(|| self.t(
                    "Faixa de IPs: use o formato 10.50.0.0/24.", "IP range: use 10.50.0.0/24.", cx)
                    .to_string())).transpose();
                subnet.map(|subnet| (server, Request::Create {
                    name: v[0].clone(), description: v[1].clone(), subnet,
                }))
            }
            Kind::Edit { server, id } => num(3).map(|max_members| (server, Request::Edit {
                network: id, name: v[0].clone(), description: v[1].clone(),
                invite_role: role(2), max_members,
            })),
            Kind::Invite { server, id } => ttl(0).and_then(|ttl| Ok((server, Request::InviteCreate {
                network: id,
                spec: InviteSpec {
                    ttl, max_uses: limit(1)?, password: some(2), approval: yes(3), role: role(4),
                },
            }))),
            Kind::InviteEdit { server, id, invite } => ttl(0).and_then(|ttl| {
                Ok((server, Request::InviteEdit { network: id, invite, ttl, max_uses: limit(1)? }))
            }),
            Kind::Ip { server, network, id } => v[0].parse()
                .map(|ip| (server, Request::Member { network, id, action: MemberAction::Ip(ip) }))
                .map_err(|_| self.t("IP inválido.", "Invalid IP.", cx).into()),
            Kind::Password(server) => Ok((server, Request::ServerPassword(some(0)))),
            Kind::Confirm { server, request } => Ok((server, request)),
            Kind::Settings { server } => (|| {
                let port = |i: usize| v[i].parse::<u16>().map_err(|_| bad.to_string());
                Ok((server, Request::SetSettings(Settings {
                    name: v[0].clone(),
                    description: v[1].clone(),
                    public: yes(2),
                    admins_create: yes(3),
                    addrs: v[4].split(',').map(|a| a.trim().into()).filter(|a: &String| !a.is_empty()).collect(),
                    web: some(5),
                    relay: some(6),
                    aux_relay: some(7),
                    port: port(8)?,
                    relay_port: port(9)?,
                    web_port: port(10)?,
                    max_users: num(11)?,
                    max_networks: num(12)?,
                    relay_kbps: num(13)?,
                    relay_open: yes(14),
                })))
            })(),
        };
        match built {
            Ok((server, r)) => self.act(&server, r, cx),
            Err(e) => self.form.as_mut().expect("formulário aberto").error = Some(e),
        }
        cx.notify();
    }

    fn settings_form(&mut self, server: String, window: &mut Window, cx: &mut Cx) {
        let task = self.model.update(cx, |m, cx| m.hub_request(&server, Request::Settings, cx));
        cx.spawn_in(window, async move |this, cx| {
            let r = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let s = match r {
                    Ok(Reply::Settings(s)) => s,
                    Ok(_) => return,
                    Err(e) => { this.note = Some((false, e)); return cx.notify() }
                };
                let t = |pt, en| this.t(pt, en, cx);
                let yes = || vec![t("Sim", "Yes"), t("Não", "No")];
                let fields = vec![
                    (t("Nome", "Name"), Field::Text(s.name.clone())),
                    (t("Descrição", "Description"), Field::Text(s.description.clone())),
                    (t("Aberto a qualquer pessoa", "Open to anyone"), Field::Choice(yes(), !s.public as usize)),
                    (t("Só admins criam redes", "Only admins create networks"),
                        Field::Choice(yes(), !s.admins_create as usize)),
                    (t("Domínio ou IP público", "Domain or public IP"), Field::Text(s.addrs.join(", "))),
                    (t("Site dos convites (https)", "Invite site (https)"), Field::Text(s.web.clone().unwrap_or_default())),
                    (t("URL pública do relay", "Public relay URL"), Field::Text(s.relay.clone().unwrap_or_default())),
                    (t("Relay de apoio (CGNAT)", "Helper relay (CGNAT)"), Field::Text(s.aux_relay.clone().unwrap_or_default())),
                    (t("Porta do servidor (UDP)", "Server port (UDP)"), Field::Text(s.port.to_string())),
                    (t("Porta do relay (TCP)", "Relay port (TCP)"), Field::Text(s.relay_port.to_string())),
                    (t("Porta da página (TCP)", "Page port (TCP)"), Field::Text(s.web_port.to_string())),
                    (t("Máximo de usuários", "Max users"), Field::Text(s.max_users.to_string())),
                    (t("Máximo de redes", "Max networks"), Field::Text(s.max_networks.to_string())),
                    (t("Relay por membro (KB/s)", "Relay per member (KB/s)"), Field::Text(s.relay_kbps.to_string())),
                    (t("Relay aberto a todos", "Relay open to everyone"), Field::Choice(yes(), !s.relay_open as usize)),
                ];
                let title = t("Configurações do servidor", "Server settings").into();
                let text = t(
                    "Portas, relay de apoio e limite de banda valem depois de reiniciar o servidor. Sem porta aberta no roteador (CGNAT), use “publico” ou a URL de outro relay em Relay de apoio. Zero desliga o relay, a página ou o limite.",
                    "Ports, helper relay and bandwidth limit apply after restarting the server. Without an open router port (CGNAT), use “publico” or another relay URL as helper relay. Zero turns the relay, page or limit off.").into();
                this.show(Kind::Settings { server }, title, Some(text), fields, window, cx);
            });
        })
        .detach();
    }

    // ---- páginas

    fn network(&self, server: &str, id: &str, cx: &App) -> Option<NetworkView> {
        // A lista de administrador vale mais: mostra poderes de quem não é membro.
        let list = self.data.networks.iter().flatten().find(|n| n.id == id);
        list.or_else(|| self.model.read(cx).hub_network(server, id)).cloned()
    }

    fn role_name(&self, r: Role, cx: &App) -> &'static str {
        match r {
            Role::Member => self.t("Membro", "Member", cx),
            Role::Admin => self.t("Administrador", "Administrator", cx),
            Role::Owner => self.t("Dono", "Owner", cx),
        }
    }

    fn roles(&self, cx: &App) -> Vec<&'static str> {
        [Role::Member, Role::Admin, Role::Owner].map(|r| self.role_name(r, cx)).to_vec()
    }

    fn invite_page(&self, p: Palette, cx: &mut Cx) -> AnyElement {
        let t = |pt, en| self.t(pt, en, cx);
        let text = self.link.read(cx).value().to_string();
        let token = Token::parse(&text).ok();
        let known = token.as_ref().is_some_and(|k| self.known(k, cx));
        let check = if self.busy { t("Aguarde…", "Please wait…") } else { t("Ver convite", "View invite") };
        let labels = [
            t("Servidor", "Server"), t("Endereço", "Address"), t("Identidade", "Identity"),
            t("Rede", "Network"), t("Descrição", "Description"), t("Membros", "Members"),
            t("Você entra como", "You join as"), t("Vale até", "Valid until"),
        ];
        let intro = t(
            "O convite só é usado depois que você confirmar. Nada se conecta sozinho.",
            "The invite is only used after you confirm. Nothing connects by itself.");
        let unknown = t(
            "Você ainda não usa este servidor. Continue só se confia em quem mandou o convite: o servidor verá seu IP e coordenará seus acessos.",
            "You don't use this server yet. Continue only if you trust whoever sent the invite: the server will see your IP and coordinate your access.");
        let approval = t("Um administrador precisa aprovar sua entrada.", "An administrator must approve you.");
        let join = if self.busy { check } else if known { t("Entrar na rede", "Join network") }
            else { t("Confiar e entrar", "Trust and join") };
        div().flex().flex_col().gap(px(9.))
            .child(div().text_color(p.dim).child(intro))
            .child(div().flex().items_center().gap(px(8.))
                .child(div().flex_1().min_w_0().child(Input::new(&self.link).small()))
                .when(is_invite(&text) && self.preview.is_none(), |d| {
                    d.child(button("check", check, true, p).on_click(cx.listener(|this, _, _, cx| this.check(cx))))
                }))
            .when_some(token.filter(|_| self.preview.is_none()), |d, k| {
                d.child(line(labels[1], addrs(&k), p))
                    .child(line(labels[2], fingerprint(&k.server.to_string()), p))
                    .when(!known, |d| d.child(div().text_color(p.warn).child(unknown)))
            })
            .when_some(self.preview.as_ref(), |d, (k, v)| {
                let expires = v.expires.map(when);
                d.child(div().text_size(p.fs(20.)).font_weight(gpui::FontWeight::BOLD).child(v.network.clone()))
                    .when(!known, |d| d.child(div().text_color(p.warn).child(unknown)))
                    .when(v.password, |d| d.child(div().w(px(260.)).child(Input::new(&self.password).small())))
                    .child(div().flex().child(button("join", join, true, p)
                        .on_click(cx.listener(|this, _, _, cx| this.redeem(cx)))))
                    .when(!v.description.is_empty(), |d| d.child(line(labels[4], v.description.clone(), p)))
                    .child(line(labels[5], format!("{} ({} online)", v.members, v.online), p))
                    .child(line(labels[6], self.role_name(v.role, cx).into(), p))
                    .when_some(expires, |d, e| d.child(line(labels[7], e, p)))
                    .child(line(labels[0], v.server.name.clone(), p))
                    .child(line(labels[1], addrs(&k), p))
                    .child(line(labels[2], fingerprint(&k.server.to_string()), p))
                    .when(v.approval, |d| d.child(div().text_color(p.dim).child(approval)))
            })
            .into_any_element()
    }

    fn host_page(&self, p: Palette, cx: &mut Cx) -> AnyElement {
        let m = self.model.read(cx);
        let t = |pt, en| self.t(pt, en, cx);
        let (on, running) = (m.config.host, m.host.running());
        let id = host_dir().ok().filter(|d| d.join("estado.json").exists())
            .and_then(|d| malha_server::Data(d).server_key().ok()).map(|k| k.public().to_string());
        let state = match (on, running) {
            (_, true) => t("Ligado", "Running"),
            (true, false) => t("Tentando de novo…", "Retrying…"),
            _ => t("Desligado", "Stopped"),
        };
        let intro = t(
            "Seu computador coordena as redes, valida os convites e serve de relay. Os dados das conversas e jogos vão direto entre os membros; quando passam pelo relay, seguem cifrados e ele não consegue ler.",
            "Your computer coordinates networks, validates invites and acts as relay. Traffic goes directly between members; through the relay it stays encrypted and unreadable.");
        let ports = t(
            "Para receber gente de fora da sua casa, libere no roteador as portas UDP 7878 e TCP 7879 e informe seu domínio ou IP público nas configurações. Se o provedor usa CGNAT, preencha “Relay de apoio”.",
            "To accept people from outside, forward UDP 7878 and TCP 7879 on your router and set your domain or public IP in the settings. Behind CGNAT, fill in “Helper relay”.");
        let always = t(
            "O servidor fica ligado enquanto a Malha estiver aberta. Para iniciar com o sistema, use no terminal: sudo malha servidor servico instalar",
            "The server runs while Malha is open. To start with the system, run: sudo malha servidor servico instalar");
        let toggle = if on { t("Desligar", "Stop") } else { t("Ligar servidor", "Start server") };
        let manage = t("Gerenciar", "Manage");
        let labels = [t("Estado", "State"), t("Identidade", "Identity")];
        div().flex().flex_col().gap(px(10.))
            .child(div().child(intro))
            .child(line(labels[0], state.into(), p))
            .when_some(id.clone(), |d, id| d.child(line(labels[1], fingerprint(&id), p)))
            .when_some(m.host.error.clone(), |d, e| d.child(div().text_color(p.off).child(e)))
            .child(div().flex().gap(px(8.))
                .child(button("host", toggle, true, p).on_click(cx.listener(move |this, _, _, cx| {
                    this.model.update(cx, |m, cx| { m.set_host(!on); cx.notify() })
                })))
                .when_some(id.filter(|_| running), |d, id| {
                    d.child(button("manage", manage, false, p).on_click(cx.listener(
                        move |this, _, w, cx| this.go(Page::Server(id.clone()), w, cx))))
                }))
            .child(div().text_color(p.dim).child(ports))
            .child(div().text_color(p.dim).child(always))
            .into_any_element()
    }

    fn server_page(&self, id: &str, p: Palette, cx: &mut Cx) -> AnyElement {
        let t = |pt, en| self.t(pt, en, cx);
        let m = self.model.read(cx);
        let Some(saved) = m.config.servers.iter().find(|s| s.cfg.id == id).cloned() else {
            return div().into_any_element();
        };
        let view = m.hub(id).cloned();
        let online = view.as_ref().is_some_and(|v| v.online);
        let (admin, can_create) =
            view.as_ref().map_or((false, false), |v| (v.snapshot.admin, v.snapshot.can_create));
        let info = view.as_ref().map(|v| v.snapshot.info.clone()).unwrap_or_default();
        let status = if online { "Online".to_string() }
            else if !saved.enabled { t("Desativado", "Disabled").into() }
            else if !m.state.power { t("Ligue a VPN para se conectar", "Turn the VPN on to connect").into() }
            else { view.as_ref().and_then(|v| v.error.clone()).unwrap_or_else(|| t("Conectando…", "Connecting…").into()) };
        let tabs = [t("Redes", "Networks"), t("Painel", "Dashboard"), t("Usuários", "Users"), t("Histórico", "History")];
        let labels = [
            t("Nova rede", "New network"), if saved.enabled { t("Desativar", "Disable") } else { t("Ativar", "Enable") },
            t("Remover", "Remove"), t("Copiar endereço", "Copy address"),
        ];
        let page = match self.tab {
            0 => self.networks(id, p, cx),
            1 => self.dashboard(id, p, cx),
            2 => self.users(id, p, cx),
            _ => self.events(p),
        };
        let addr = format!("{id}@{}", if info.addrs.is_empty() { &saved.cfg.addrs } else { &info.addrs }.join(","));
        let (s1, s2, s3) = (id.to_string(), id.to_string(), id.to_string());
        div().flex().flex_col().gap(px(8.))
            .child(div().text_color(if online { p.status } else { p.warn }).child(status))
            .when(!info.description.is_empty(), |d| d.child(div().text_color(p.dim).child(info.description.clone())))
            .child(div().flex().flex_wrap().gap(px(6.))
                .when(online && can_create, |d| d.child(mini("new", labels[0], p).on_click(cx.listener(
                    move |this, _, w, cx| {
                        let f = vec![
                            (this.t("Nome", "Name", cx), Field::Text(String::new())),
                            (this.t("Descrição", "Description", cx), Field::Text(String::new())),
                            (this.t("Faixa de IPs (opcional)", "IP range (optional)", cx), Field::Text(String::new())),
                        ];
                        let title = this.t("Nova rede", "New network", cx).into();
                        this.show(Kind::Create(s1.clone()), title, None, f, w, cx);
                    }))))
                .child(mini("toggle", labels[1], p).on_click(cx.listener(move |this, _, _, cx| {
                    this.model.update(cx, |m, cx| { m.toggle_server(&s2); cx.notify() })
                })))
                .child(mini("copy-addr", labels[3], p).on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(addr.clone()))
                }))
                .child(mini("remove", labels[2], p).on_click(cx.listener(move |this, _, w, cx| {
                    let title = this.t("Confirmar", "Confirm", cx).into();
                    let q = this.t(
                        "Remover este servidor da lista? Você continua membro das redes dele e pode adicioná-lo de novo.",
                        "Remove this server from the list? You stay a member of its networks and can add it back.", cx);
                    this.show(Kind::RemoveServer(s3.clone()), title, Some(q.into()), vec![], w, cx);
                }))))
            .when(admin && online, |d| d.child(self.tabs(&tabs, p, cx)))
            .child(page)
            .into_any_element()
    }

    fn tabs(&self, names: &[&'static str], p: Palette, cx: &mut Cx) -> AnyElement {
        div().flex().gap(px(4.)).children(names.iter().enumerate().map(|(i, name)| {
            div().id(("tab", i)).px(px(10.)).py(px(3.)).rounded(p.radius.min(px(8.))).cursor_pointer()
                .when(self.tab == i, |d| d.bg(p.header).font_weight(gpui::FontWeight::BOLD))
                .hover(|s| s.bg(p.hover)).child(*name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = i;
                    this.selected = None;
                    this.data = Data { networks: this.data.networks.take(), ..Default::default() };
                    this.load(cx);
                    cx.notify();
                }))
        })).into_any_element()
    }

    fn networks(&self, server: &str, p: Palette, cx: &mut Cx) -> AnyElement {
        let mine: Vec<NetworkView> =
            self.model.read(cx).hub(server).map(|s| s.snapshot.networks.clone()).unwrap_or_default();
        let others = self.data.networks.iter().flatten()
            .filter(|n| !mine.iter().any(|x| x.id == n.id)).cloned();
        let all: Vec<(bool, NetworkView)> =
            mine.iter().map(|n| (true, n.clone())).chain(others.map(|n| (false, n))).collect();
        let empty = self.t("Nenhuma rede ainda.", "No networks yet.", cx);
        let not_in = self.t("você não participa", "not a member", cx);
        div().flex().flex_col().gap(px(5.))
            .when(all.is_empty(), |d| d.child(div().text_color(p.dim).child(empty)))
            .children(all.into_iter().enumerate().map(|(i, (joined, n))| {
                let to = Page::Net { server: server.into(), id: n.id.clone(), tab: 0 };
                let on = n.members.iter().filter(|m| m.online).count();
                div().id(("network", i)).p(px(8.)).rounded(p.radius.min(px(10.))).bg(p.header).cursor_pointer()
                    .hover(|s| s.bg(p.hover)).flex().items_center().gap(px(8.))
                    .child(div().flex_1().min_w_0().truncate().font_weight(gpui::FontWeight::BOLD).child(n.name))
                    .when(!joined, |d| d.child(div().text_color(p.dim).child(not_in)))
                    .child(div().text_color(p.dim).child(format!("{}/{}", n.subnet, n.prefix)))
                    .child(format!("{on}/{}", n.members.len()))
                    .on_click(cx.listener(move |this, _, w, cx| this.go(to.clone(), w, cx)))
            }))
            .into_any_element()
    }

    fn dashboard(&self, server: &str, p: Palette, cx: &mut Cx) -> AnyElement {
        let t = |pt, en| self.t(pt, en, cx);
        let rows: Vec<(&str, String)> = self.data.status.as_ref().map(|s| vec![
            (t("Versão", "Version"), s.version.clone()),
            (t("No ar há", "Uptime"), uptime(s.uptime)),
            ("CPU", format!("{:.1} %", s.cpu)),
            (t("Memória", "Memory"), bytes(s.memory)),
            (t("Conectados", "Connected"), format!("{} / {}", s.online, s.users)),
            (t("Redes", "Networks"), s.networks.to_string()),
            (t("Ligações diretas", "Direct links"), s.direct.to_string()),
            (t("Ligações por relay", "Relayed links"), s.relayed.to_string()),
            (t("Ping médio", "Average ping"), format!("{} ms", s.rtt_ms)),
            (t("Perda média", "Average loss"), format!("{:.2} %", s.loss)),
            (t("Clientes no relay", "Relay clients"), s.relay_clients.to_string()),
            (t("Relay recebeu", "Relay received"), bytes(s.relay_rx)),
            (t("Relay enviou", "Relay sent"), bytes(s.relay_tx)),
        ]).unwrap_or_default();
        let labels = [
            t("Configurações", "Settings"), t("Senha de entrada", "Entry password"),
            t("Salvar cópia", "Save backup"), t("Restaurar cópia", "Restore backup"), t("Reiniciar", "Restart"),
        ];
        let s = |_: usize| server.to_string();
        let (s0, s1, s2, s3, s4) = (s(0), s(1), s(2), s(3), s(4));
        div().flex().flex_col().gap(px(5.))
            .child(div().flex().flex_wrap().gap(px(6.)).pb(px(4.))
                .child(mini("settings", labels[0], p).on_click(cx.listener(
                    move |this, _, w, cx| this.settings_form(s0.clone(), w, cx))))
                .child(mini("password", labels[1], p).on_click(cx.listener(move |this, _, w, cx| {
                    let title = this.t("Senha de entrada", "Entry password", cx).into();
                    let text = this.t(
                        "Quem souber a senha entra no servidor sem convite, mas não nas redes. Deixe vazia para tirar a senha.",
                        "Anyone with the password can enter the server without an invite, but not its networks. Leave empty to remove it.", cx).into();
                    let f = vec![(this.t("Nova senha", "New password", cx), Field::Secret(String::new()))];
                    this.show(Kind::Password(s1.clone()), title, Some(text), f, w, cx);
                })))
                .child(mini("export", labels[2], p).on_click(cx.listener(
                    move |this, _, _, cx| this.act(&s2, Request::Export, cx))))
                .child(mini("import", labels[3], p).on_click(cx.listener(
                    move |this, _, w, cx| this.import(s3.clone(), w, cx))))
                .child(mini("restart", labels[4], p).on_click(cx.listener(move |this, _, w, cx| {
                    let q = this.t("Reiniciar o servidor? Quem já está conectado direto continua conectado.",
                        "Restart the server? Members connected directly stay connected.", cx);
                    this.confirm(s4.clone(), Request::Restart, q.into(), w, cx);
                }))))
            .children(rows.into_iter().map(|(k, v)| line(k, v, p)))
            .into_any_element()
    }

    fn users(&self, server: &str, p: Palette, cx: &mut Cx) -> AnyElement {
        let t = |pt, en| self.t(pt, en, cx);
        let labels = [t("Tornar admin", "Make admin"), t("Tirar admin", "Remove admin"), t("Banir", "Ban"),
            t("Perdoar", "Unban"), t("Excluir", "Delete"), t("banido", "banned"), t("visto em", "seen")];
        let me = self.model.read(cx).my_id();
        div().flex().flex_col().gap(px(4.))
            .children(self.data.users.iter().flatten().enumerate().map(|(i, u)| {
                let act = |k: usize, label: &str, action: UserAction, ask: Option<String>, cx: &mut Cx| {
                    let (server, id) = (server.to_string(), u.id.clone());
                    mini(("user-act", i * 10 + k), label, p).on_click(cx.listener(move |this, _, w, cx| {
                        let r = Request::User { id: id.clone(), action: action.clone() };
                        match &ask {
                            Some(q) => this.confirm(server.clone(), r, q.clone(), w, cx),
                            None => this.act(&server, r, cx),
                        }
                    }))
                };
                let ask = |label: &str| Some(format!("{label} {}?", u.name));
                let open = self.selected.as_ref() == Some(&u.id);
                let id = u.id.clone();
                let tag = if u.banned { labels[5] } else if u.admin { "admin" } else { "" };
                div().rounded(p.radius.min(px(10.))).bg(p.header).p(px(6.))
                    .child(div().id(("user", i)).flex().gap(px(8.)).cursor_pointer()
                        .child(div().flex_1().min_w_0().truncate().child(u.name.clone()))
                        .child(div().text_color(p.dim).child(tag))
                        .child(div().text_color(if u.online { p.status } else { p.dim })
                            .child(if u.online { "online".into() } else { format!("{} {}", labels[6], when(u.seen)) }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected = (this.selected.as_ref() != Some(&id)).then(|| id.clone());
                            cx.notify();
                        })))
                    .when(open, |d| {
                        d.child(div().pt(px(4.)).text_color(p.dim).child(fingerprint(&u.id)))
                            .when(u.id != me, |d| d.child(div().pt(px(4.)).flex().gap(px(5.))
                                .child(act(0, labels[u.admin as usize], UserAction::Admin(!u.admin),
                                    ask(labels[u.admin as usize]), cx))
                                .child(act(1, labels[2 + u.banned as usize], UserAction::Ban(!u.banned),
                                    if u.banned { None } else { ask(labels[2]) }, cx))
                                .child(act(2, labels[4], UserAction::Remove, ask(labels[4]), cx))))
                    })
            }))
            .into_any_element()
    }

    fn events(&self, p: Palette) -> AnyElement {
        div().flex().flex_col().gap(px(3.))
            .children(self.data.events.iter().flatten().take(300).map(|e| {
                div().flex().gap(px(8.))
                    .child(div().flex_none().text_color(p.dim).child(when(e.at)))
                    .child(div().flex_none().max_w(px(130.)).truncate().child(e.actor.clone()))
                    .child(div().flex_1().min_w_0().child(e.text.clone()))
            }))
            .into_any_element()
    }

    fn net_page(&self, server: &str, id: &str, p: Palette, cx: &mut Cx) -> AnyElement {
        let t = |pt, en| self.t(pt, en, cx);
        let Some(n) = self.network(server, id, cx) else {
            return div().child(t("Carregando…", "Loading…")).into_any_element();
        };
        let admin = n.role >= Role::Admin;
        let joined = self.model.read(cx).hub_network(server, id).is_some();
        let requests = if n.pending > 0 { t("Pedidos ●", "Requests ●") } else { t("Pedidos", "Requests") };
        let mut tabs = vec![t("Membros", "Members"), t("Convites", "Invites")];
        if admin {
            tabs.extend([requests, t("Banidos", "Banned")]);
        }
        let labels = [t("Convidar", "Invite"), t("Editar", "Edit"), t("Sair da rede", "Leave network"),
            t("Excluir rede", "Delete network"), t("Seu IP", "Your IP"), t("Faixa", "Range")];
        let key = |_: usize| (server.to_string(), id.to_string());
        let (k0, k1, k2, k3) = (key(0), key(1), key(2), key(3));
        let (edit, name, name2) = (n.clone(), n.name.clone(), n.name.clone());
        let page = match self.tab {
            0 => self.members(server, &n, p, cx),
            1 => self.invites(server, &n, p, cx),
            _ => self.bans(server, id, p, cx),
        };
        div().flex().flex_col().gap(px(8.))
            .when(!n.description.is_empty(), |d| d.child(div().text_color(p.dim).child(n.description.clone())))
            .child(div().flex().gap(px(14.)).text_color(p.dim)
                .when(joined, |d| d.child(format!("{}: {}", labels[4], n.ip)))
                .child(format!("{}: {}/{}", labels[5], n.subnet, n.prefix))
                .child(self.role_name(n.role, cx)))
            .child(div().flex().flex_wrap().gap(px(6.))
                .when(n.role >= n.invite_role, |d| d.child(mini("invite", labels[0], p).on_click(cx.listener(
                    move |this, _, w, cx| this.invite_form(k0.0.clone(), k0.1.clone(), w, cx)))))
                .when(admin, |d| d.child(mini("edit", labels[1], p).on_click(cx.listener(move |this, _, w, cx| {
                    let i = match edit.invite_role { Role::Member => 0, Role::Admin => 1, Role::Owner => 2 };
                    let f = vec![
                        (this.t("Nome", "Name", cx), Field::Text(edit.name.clone())),
                        (this.t("Descrição", "Description", cx), Field::Text(edit.description.clone())),
                        (this.t("Quem pode convidar", "Who can invite", cx), Field::Choice(this.roles(cx), i)),
                        (this.t("Máximo de membros", "Max members", cx), Field::Text(edit.max_members.to_string())),
                    ];
                    let title = this.t("Editar rede", "Edit network", cx).into();
                    this.show(Kind::Edit { server: k1.0.clone(), id: k1.1.clone() }, title, None, f, w, cx);
                }))))
                .when(joined, |d| d.child(mini("leave", labels[2], p).on_click(cx.listener(move |this, _, w, cx| {
                    let q = format!("{} {name}?", this.t("Sair da rede", "Leave network", cx));
                    this.confirm(k2.0.clone(), Request::Leave { network: k2.1.clone() }, q, w, cx);
                }))))
                .when(n.role == Role::Owner, |d| d.child(mini("delete", labels[3], p).on_click(cx.listener(
                    move |this, _, w, cx| {
                        let q = format!("{} {name2}? {}", this.t("Excluir a rede", "Delete network", cx),
                            this.t("Todos os membros perdem o acesso.", "Every member loses access.", cx));
                        this.confirm(k3.0.clone(), Request::Delete { network: k3.1.clone() }, q, w, cx);
                    })))))
            .child(self.tabs(&tabs, p, cx))
            .child(page)
            .into_any_element()
    }

    fn invite_form(&mut self, server: String, id: String, window: &mut Window, cx: &mut Cx) {
        let role = self.network(&server, &id, cx).map_or(Role::Member, |n| n.role);
        // Ninguém convida para um papel acima do seu.
        let roles = self.roles(cx).into_iter().take(role as usize + 1).collect();
        let t = |pt, en| self.t(pt, en, cx);
        let f = vec![
            (t("Validade (30m, 12h, 7d)", "Expiry (30m, 12h, 7d)"), Field::Text("7d".into())),
            (t("Máximo de usos", "Max uses"), Field::Text(String::new())),
            (t("Senha (opcional)", "Password (optional)"), Field::Secret(String::new())),
            (t("Aprovar cada entrada", "Approve each entry"), Field::Choice(vec![t("Sim", "Yes"), t("Não", "No")], 1)),
            (t("Entra como", "Joins as"), Field::Choice(roles, 0)),
        ];
        let text = t("Deixe a validade ou os usos em branco para não ter limite.",
            "Leave expiry or uses empty for no limit.").into();
        let title = t("Novo convite", "New invite").into();
        self.show(Kind::Invite { server, id }, title, Some(text), f, window, cx);
    }

    fn members(&self, server: &str, n: &NetworkView, p: Palette, cx: &mut Cx) -> AnyElement {
        let t = |pt, en| self.t(pt, en, cx);
        let labels = [t("Copiar IP", "Copy IP"), t("Mudar IP", "Change IP"), t("Suspender", "Suspend"),
            t("Liberar", "Restore"), t("Expulsar", "Kick"), t("Banir", "Ban"), t("suspenso", "suspended"),
            t("Entrou em", "Joined"), t("Convite", "Invite")];
        let roles = self.roles(cx);
        let me = self.model.read(cx).my_id();
        let mut list = n.members.clone();
        list.sort_by_key(|m| (!m.online, m.name.to_lowercase()));
        div().flex().flex_col().gap(px(4.))
            .children(list.into_iter().enumerate().map(|(i, m)| {
                let open = self.selected.as_ref() == Some(&m.id);
                // Administradores mexem em membros; o dono, em todos.
                let can = m.id != me && (n.role == Role::Owner || (n.role == Role::Admin && m.role == Role::Member));
                let act = |k: usize, label: &str, action: MemberAction, ask: bool, cx: &mut Cx| {
                    let r = Request::Member { network: n.id.clone(), id: m.id.clone(), action };
                    let (server, q) = (server.to_string(), format!("{label}: {}?", m.name));
                    mini(("member-act", i * 20 + k), label, p).on_click(cx.listener(move |this, _, w, cx| {
                        if ask {
                            this.confirm(server.clone(), r.clone(), q.clone(), w, cx);
                        } else {
                            this.act(&server, r.clone(), cx);
                        }
                    }))
                };
                let (id, ip) = (m.id.clone(), m.ip);
                let set_ip = Kind::Ip { server: server.into(), network: n.id.clone(), id: m.id.clone() };
                div().rounded(p.radius.min(px(10.))).bg(p.header).p(px(6.))
                    .child(div().id(("member", i)).flex().items_center().gap(px(8.)).cursor_pointer()
                        .child(div().size(px(8.)).rounded_full().bg(if m.online { p.status } else { p.dim }))
                        .child(div().flex_1().min_w_0().truncate().child(m.name.clone()))
                        .when(m.suspended, |d| d.child(div().text_color(p.warn).child(labels[6])))
                        .child(div().text_color(p.dim).child(self.role_name(m.role, cx)))
                        .child(m.ip.to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected = (this.selected.as_ref() != Some(&id)).then(|| id.clone());
                            cx.notify();
                        })))
                    .when(open, |d| {
                        d.child(div().pt(px(4.)).text_color(p.dim).child(format!("{} {}{}", labels[7], when(m.joined),
                            m.invite.as_ref().map(|x| format!(" · {} {x}", labels[8])).unwrap_or_default())))
                            .child(div().pt(px(4.)).flex().flex_wrap().gap(px(5.))
                                .child(mini(("copy-ip", i), labels[0], p).on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(ip.to_string()))
                                }))
                                .when(n.role >= Role::Admin && (can || m.id == me), |d| {
                                    d.child(mini(("set-ip", i), labels[1], p).on_click(cx.listener(move |this, _, w, cx| {
                                        let f = vec![("IPv4", Field::Text(ip.to_string()))];
                                        let title = this.t("Mudar IP", "Change IP", cx).into();
                                        this.show(set_ip.clone(), title, None, f, w, cx);
                                    })))
                                })
                                .when(can, |d| d
                                    .child(act(0, labels[2 + m.suspended as usize],
                                        MemberAction::Suspend(!m.suspended), false, cx))
                                    .child(act(1, labels[4], MemberAction::Kick, true, cx))
                                    .child(act(2, labels[5], MemberAction::Ban, true, cx)))
                                .when(can && n.role == Role::Owner, |d| {
                                    d.children([Role::Member, Role::Admin, Role::Owner].into_iter().enumerate()
                                        .filter(|(_, r)| *r != m.role)
                                        .map(|(k, r)| act(3 + k, &format!("→ {}", roles[k]), MemberAction::Role(r), true, cx)))
                                }))
                    })
            }))
            .into_any_element()
    }

    fn invites(&self, server: &str, n: &NetworkView, p: Palette, cx: &mut Cx) -> AnyElement {
        let t = |pt, en| self.t(pt, en, cx);
        let labels = [t("Editar", "Edit"), t("Revogar", "Revoke"), t("Revogar todos", "Revoke all"),
            t("Nenhum convite.", "No invites."), t("por", "by"), t("usos", "uses"), t("até", "until"),
            t("não expira", "never expires"), t("com senha", "password"), t("com aprovação", "approval"),
            t("Entraram", "Joined"),
            t("O link completo só aparece ao criar o convite. Perdeu? Revogue e crie outro.",
              "The full link is only shown when the invite is created. Lost it? Revoke it and create another.")];
        let state = |s| match s {
            InviteState::Active => (t("Ativo", "Active"), p.status),
            InviteState::Expired => (t("Expirado", "Expired"), p.dim),
            InviteState::Exhausted => (t("Esgotado", "Used up"), p.dim),
            InviteState::Revoked => (t("Revogado", "Revoked"), p.off),
        };
        let states = [InviteState::Active, InviteState::Expired, InviteState::Exhausted, InviteState::Revoked].map(state);
        let list = self.data.invites.clone();
        let any = list.iter().flatten().any(|i| i.state == InviteState::Active);
        let all = (server.to_string(), Request::InviteRevoke { network: n.id.clone(), invite: None });
        div().flex().flex_col().gap(px(5.))
            .child(div().text_color(p.dim).child(labels[11]))
            .when(any && n.role >= Role::Admin, |d| d.child(div().flex().child(
                mini("revoke-all", labels[2], p).on_click(cx.listener(move |this, _, w, cx| {
                    let q = this.t("Revogar todos os convites desta rede?", "Revoke every invite of this network?", cx);
                    this.confirm(all.0.clone(), all.1.clone(), q.into(), w, cx);
                })))))
            .when(list.as_ref().is_some_and(|l| l.is_empty()), |d| d.child(div().text_color(p.dim).child(labels[3])))
            .children(list.into_iter().flatten().enumerate().map(|(i, v)| {
                let (name, color) = states[v.state as usize];
                let max = v.max_uses.map_or("∞".into(), |m| m.to_string());
                let until = v.expires.map_or(labels[7].into(), |e| format!("{} {}", labels[6], when(e)));
                let mut detail = format!("{} · {}/{max} {} · {until}", self.role_name(v.role, cx), v.uses, labels[5]);
                for (on, l) in [(v.password, labels[8]), (v.approval, labels[9])] {
                    if on {
                        detail += &format!(" · {l}");
                    }
                }
                let revoke = Request::InviteRevoke { network: n.id.clone(), invite: Some(v.id.clone()) };
                let edit = Kind::InviteEdit { server: server.into(), id: n.id.clone(), invite: v.id.clone() };
                let (server, uses) = (server.to_string(), v.max_uses);
                div().rounded(p.radius.min(px(10.))).bg(p.header).p(px(7.)).flex().items_center().gap(px(8.))
                    .child(div().flex_1().min_w_0()
                        .child(div().flex().gap(px(8.)).child(v.id.clone()).child(div().text_color(color).child(name)))
                        .child(div().text_color(p.dim).child(format!("{} {} · {}", labels[4], v.creator_name, when(v.created))))
                        .child(div().text_color(p.dim).child(detail))
                        .when(!v.joined.is_empty(), |d| d.child(div().text_color(p.dim)
                            .child(format!("{}: {}", labels[10], v.joined.join(", "))))))
                    .when(v.state != InviteState::Revoked, |d| d
                        .child(mini(("inv-edit", i), labels[0], p).on_click(cx.listener(move |this, _, w, cx| {
                            let f = vec![
                                (this.t("Nova validade (30m, 12h, 7d)", "New expiry (30m, 12h, 7d)", cx), Field::Text(String::new())),
                                (this.t("Máximo de usos", "Max uses", cx), Field::Text(uses.map(|u| u.to_string()).unwrap_or_default())),
                            ];
                            let title = this.t("Editar convite", "Edit invite", cx).into();
                            let text = this.t("A validade conta a partir de agora. Em branco, não há limite.",
                                "Expiry counts from now. Empty means no limit.", cx).into();
                            this.show(edit.clone(), title, Some(text), f, w, cx);
                        })))
                        .child(mini(("inv-revoke", i), labels[1], p).on_click(cx.listener(
                            move |this, _, _, cx| this.act(&server, revoke.clone(), cx)))))
            }))
            .into_any_element()
    }

    /// Pedidos à espera (aba 2) e banidos (aba 3) têm o mesmo formato.
    fn bans(&self, server: &str, id: &str, p: Palette, cx: &mut Cx) -> AnyElement {
        let t = |pt, en| self.t(pt, en, cx);
        let pending = self.tab == 2;
        let labels = [t("Aprovar", "Approve"), t("Recusar", "Decline"), t("Perdoar", "Unban"), t("Ninguém aqui.", "Nobody here.")];
        let list = self.data.bans.clone();
        div().flex().flex_col().gap(px(4.))
            .when(list.as_ref().is_some_and(|l| l.is_empty()), |d| d.child(div().text_color(p.dim).child(labels[3])))
            .children(list.into_iter().flatten().enumerate().map(|(i, b)| {
                let (network, who) = (id.to_string(), b.id.clone());
                let act = |k: usize, label: &str, r: Request, cx: &mut Cx| {
                    let server = server.to_string();
                    mini(("ban-act", i * 10 + k), label, p)
                        .on_click(cx.listener(move |this, _, _, cx| this.act(&server, r.clone(), cx)))
                };
                let decide = |accept| Request::Decide { network: network.clone(), id: who.clone(), accept };
                let row = div().rounded(p.radius.min(px(10.))).bg(p.header).p(px(6.)).flex().items_center().gap(px(8.))
                    .child(div().flex_1().min_w_0()
                        .child(div().truncate().child(b.name.clone()))
                        .child(div().text_color(p.dim).child(format!("{} · {}", fingerprint(&b.id), when(b.at)))));
                if pending {
                    row.child(act(0, labels[0], decide(true), cx)).child(act(1, labels[1], decide(false), cx))
                } else {
                    let r = Request::Member { network: network.clone(), id: who.clone(), action: MemberAction::Unban };
                    row.child(act(2, labels[2], r, cx))
                }
            }))
            .into_any_element()
    }

    // ---- moldura

    fn render_form(&self, f: &Form, p: Palette, cx: &mut Cx) -> AnyElement {
        let wait = self.t("Aguarde…", "Please wait…", cx);
        let cancel = self.t("Cancelar", "Cancel", cx);
        let fields: Vec<_> = f.fields.iter().enumerate().map(|(i, (label, v))| {
            let value = match v {
                Value::Text(s) => div().flex_1().min_w_0().child(Input::new(s).small()).into_any_element(),
                Value::Choice(names, on) => div().flex_1().flex().gap(px(4.)).children(
                    names.iter().enumerate().map(|(k, name)| {
                        div().id(("opt", i * 10 + k)).px(px(8.)).py(px(3.)).rounded(px(6.)).cursor_pointer()
                            .bg(if k == *on { p.button } else { p.field })
                            .when(k == *on, |d| d.text_color(p.button_text)).child(*name)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(Value::Choice(_, on)) =
                                    this.form.as_mut().and_then(|f| f.fields.get_mut(i)).map(|f| &mut f.1)
                                {
                                    *on = k;
                                }
                                cx.notify();
                            }))
                    })).into_any_element(),
            };
            div().flex().items_center().gap(px(8.))
                .child(div().w(px(180.)).flex_none().child(*label)).child(value)
        }).collect();
        self.modal(f.title.clone(), p, cx,
            div().flex().flex_col().gap(px(8.))
                .when_some(f.text.clone(), |d, t| d.child(div().text_color(p.dim).child(t)))
                .children(fields)
                .when_some(f.error.clone(), |d, e| d.child(div().text_color(p.off).child(e)))
                .child(div().flex().justify_end().gap(px(6.))
                    .child(button("form-ok", if f.busy { wait } else { "OK" }, true, p)
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))))
                    .child(button("form-cancel", cancel, false, p).on_click(cx.listener(|this, _, _, cx| {
                        this.form = None;
                        cx.notify();
                    }))))
                .into_any_element())
    }

    fn render_shown(&self, s: &Shown, p: Palette, cx: &mut Cx) -> AnyElement {
        let t = |pt, en| self.t(pt, en, cx);
        let copy = t("Copiar", "Copy");
        let labels = [t("Convite pronto", "Invite ready"),
            t("Mostre o QR Code ou envie o link. Ele não aparece de novo.", "Show the QR code or send the link. It is not shown again."),
            t("Fechar", "Close"), t("Link do aplicativo", "App link"), t("Link web", "Web link")];
        let row = |i: usize, label: &str, text: &str| {
            let full = text.to_string();
            div().flex().items_center().gap(px(8.))
                .child(div().w(px(110.)).flex_none().text_color(p.dim).child(label.to_string()))
                .child(div().flex_1().min_w_0().truncate().child(full.clone()))
                .child(mini(("copy-link", i), copy, p).on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(full.clone()))
                }))
        };
        self.modal(labels[0].into(), p, cx,
            div().flex().flex_col().gap(px(8.))
                .child(div().text_color(p.dim).child(labels[1]))
                .when_some(s.qr.clone(), |d, q| d.child(div().flex().justify_center().child(img(q).size(px(230.)))))
                .when_some(s.web.as_ref(), |d, w| d.child(row(0, labels[4], w)))
                .child(row(1, labels[3], &s.link))
                .child(div().flex().justify_end().child(button("shown-close", labels[2], true, p)
                    .on_click(cx.listener(|this, _, _, cx| { this.shown = None; cx.notify() }))))
                .into_any_element())
    }

    fn modal(&self, title: String, p: Palette, _: &mut Cx, body: AnyElement) -> AnyElement {
        div().id("modal").occlude().absolute().top(px(40.)).left_0().right_0().bottom_0()
            .bg(gpui::black().opacity(0.45)).flex().items_center().justify_center()
            .child(div().w(px(500.)).max_h_full().flex().flex_col().border_1().border_color(p.accent)
                .bg(p.bg).shadow_lg()
                .child(div().px(px(12.)).py(px(8.)).flex_none().bg(p.bar).text_size(p.fs(14.)).child(title))
                .child(div().id("modal-body").flex_1().min_h_0().overflow_y_scroll().p(px(12.)).child(body)))
            .into_any_element()
    }
}

enum Field {
    Text(String),
    Secret(String),
    Choice(Vec<&'static str>, usize),
}

impl Render for Servers {
    fn render(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let look = self.model.read(cx).look().clone();
        let p = palette(&look);
        let m = self.model.read(cx);
        let title = m.t("Servidores", "Servers");
        let servers: Vec<(String, String, bool)> = m.config.servers.iter()
            .map(|s| (s.cfg.id.clone(), m.server_name(&s.cfg.id), m.hub(&s.cfg.id).is_some_and(|h| h.online)))
            .collect();
        let fixed = [
            (m.t("Usar convite", "Use invite"), Page::Invite(String::new())),
            (m.t("Hospedar neste PC", "Host on this PC"), Page::Host),
        ];
        let add = m.t("Adicionar servidor", "Add server");
        let (heading, page): (SharedString, _) = match self.page.clone() {
            Page::Invite(_) => (fixed[0].0.into(), self.invite_page(p, cx)),
            Page::Host => (fixed[1].0.into(), self.host_page(p, cx)),
            Page::Server(id) => (m.server_name(&id).into(), self.server_page(&id, p, cx)),
            Page::Net { server, id, .. } => (
                self.network(&server, &id, cx).map(|n| n.name).unwrap_or_default().into(),
                self.net_page(&server, &id, p, cx),
            ),
        };
        let current = match &self.page {
            Page::Net { server, .. } => Page::Server(server.clone()),
            Page::Invite(_) => Page::Invite(String::new()),
            x => x.clone(),
        };
        let back = matches!(self.page, Page::Net { .. }).then(|| current.clone());
        let entry = |id: ElementId, on: bool| {
            div().id(id).px(px(10.)).py(px(6.)).rounded(p.radius.min(px(8.))).cursor_pointer()
                .when(on, |d| d.bg(p.header)).hover(|s| s.bg(p.hover))
        };
        let error = self.data.error.clone();
        let modal = match (&self.form, &self.shown) {
            (Some(f), _) => Some(self.render_form(f, p, cx)),
            (None, Some(s)) => Some(self.render_shown(s, p, cx)),
            _ => None,
        };
        div().size_full().relative().flex().flex_col().bg(p.bg).text_color(p.text).text_size(p.fs(13.))
            .when(!look.font.is_empty(), |d| d.font_family(look.font.clone()))
            .when(!cfg!(windows), |d| d.border_1().border_color(p.border))
            .child(titlebar("serversbar", div().child(title).into_any_element(), p))
            .child(bar_shadow())
            .child(div().flex_1().min_h_0().flex().gap(px(8.)).p(px(8.))
                .child(div().id("side").w(px(190.)).flex_none().overflow_y_scroll().p(px(6.)).rounded(p.radius)
                    .bg(p.card).flex().flex_col().gap(px(3.))
                    .children(servers.into_iter().enumerate().map(|(i, (id, name, online))| {
                        let to = Page::Server(id);
                        entry(("server", i).into(), current == to).flex().items_center().gap(px(7.))
                            .child(div().size(px(8.)).flex_none().rounded_full().bg(if online { p.status } else { p.dim }))
                            .child(div().flex_1().min_w_0().truncate().child(name))
                            .on_click(cx.listener(move |this, _, w, cx| this.go(to.clone(), w, cx)))
                    }))
                    .children(fixed.into_iter().enumerate().map(|(i, (name, to))| {
                        entry(("fixed", i).into(), current == to).child(name)
                            .on_click(cx.listener(move |this, _, w, cx| this.go(to.clone(), w, cx)))
                    }))
                    .child(entry("add".into(), false).child(add).on_click(cx.listener(|this, _, w, cx| {
                        let f = vec![
                            (this.t("Endereço", "Address", cx), Field::Text(String::new())),
                            (this.t("Senha (se houver)", "Password (if any)", cx), Field::Secret(String::new())),
                        ];
                        let title = this.t("Adicionar servidor", "Add server", cx).into();
                        let text = this.t(
                            "Cole o endereço completo, no formato identidade@endereço:porta. A identidade garante que ninguém se passe pelo servidor.",
                            "Paste the full address as identity@address:port. The identity ensures nobody can impersonate the server.", cx).into();
                        this.show(Kind::AddServer, title, Some(text), f, w, cx);
                    }))))
                .child(div().id("main").flex_1().min_w_0().overflow_y_scroll().p(px(12.)).rounded(p.radius)
                    .bg(p.card).flex().flex_col().gap(px(8.))
                    .child(div().flex().items_center().gap(px(8.))
                        .when_some(back, |d, to| d.child(mini("back", "←", p).on_click(cx.listener(
                            move |this, _, w, cx| this.go(to.clone(), w, cx)))))
                        .child(div().text_size(p.fs(17.)).font_weight(gpui::FontWeight::BOLD).child(heading)))
                    .when_some(self.note.clone(), |d, (ok, n)| {
                        d.child(div().text_color(if ok { p.accent } else { p.off }).child(n))
                    })
                    .when_some(error, |d, e| d.child(div().text_color(p.off).child(e)))
                    .child(page)))
            .children(modal)
    }
}
