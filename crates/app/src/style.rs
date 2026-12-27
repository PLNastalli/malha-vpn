//! Janela "Personalizar": temas, cores, medidas e o que aparece na tela.

use std::time::Duration;

use gpui::{
    AnyElement, AnyWindowHandle, App, ClipboardItem, Context, Entity, Global, Hsla,
    PathPromptOptions, Rgba, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use gpui_component::{
    Root, Sizable,
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    input::{Input, InputEvent, InputState},
    slider::{Slider, SliderEvent, SliderState, SliderValue},
};
use malha_core::look::{Colors, Look, presets};

use crate::{
    model::Model,
    ui::{Palette, bar_shadow, button, hsla, palette, titlebar, window_options},
};

#[derive(Default)]
struct StyleWindow(Option<AnyWindowHandle>);
impl Global for StyleWindow {}

pub fn open(model: Entity<Model>, cx: &mut App) {
    if let Some(w) = cx.default_global::<StyleWindow>().0
        && w.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let title = model.read(cx).t("Personalizar – Malha VPN", "Customize – Malha VPN");
    let opts = window_options(title, 460., 560., cx);
    cx.open_window(opts, move |window, cx| {
        cx.default_global::<StyleWindow>().0 = Some(window.window_handle());
        let view = cx.new(|cx| Style::new(model, window, cx));
        cx.new(|cx| Root::new(view, window, cx))
    })
    .detach_and_log_err(cx);
}

/// Medidas ajustáveis: rótulos, limites, passo, unidade e campo.
type Measure = (&'static str, &'static str, [f32; 3], &'static str, fn(&mut Look) -> &mut u32);
const MEASURES: [Measure; 8] = [
    ("Tamanho do texto", "Text size", [75., 160., 5.], "%", |l| &mut l.text),
    ("Cantos arredondados", "Rounded corners", [0., 24., 1.], "px", |l| &mut l.radius),
    ("Altura das linhas", "Row height", [18., 44., 1.], "px", |l| &mut l.row),
    ("Espaço entre redes", "Network spacing", [0., 20., 1.], "px", |l| &mut l.gap),
    ("Botão de ligar", "Power button", [56., 110., 2.], "px", |l| &mut l.knob),
    ("Opacidade da janela", "Window opacity", [30., 100., 1.], "%", |l| &mut l.opacity),
    ("Opacidade dos cartões", "Card opacity", [10., 100., 1.], "%", |l| &mut l.card_opacity),
    ("Força da imagem", "Image strength", [0., 100., 1.], "%", |l| &mut l.image_opacity),
];

type Switch = (&'static str, &'static str, fn(&mut Look) -> &mut bool);
const SWITCHES: [Switch; 9] = [
    ("Logotipo", "Logo", |l| &mut l.show_logo),
    ("Barra de menus", "Menu bar", |l| &mut l.show_menu),
    ("Meu IP", "My IP", |l| &mut l.show_ip),
    ("IP dos membros", "Member IPs", |l| &mut l.show_member_ip),
    ("Barras de sinal", "Signal bars", |l| &mut l.show_signal),
    ("Estrela do dono", "Owner star", |l| &mut l.show_star),
    ("Ícones de chat", "Chat icons", |l| &mut l.show_chat),
    ("Membros offline", "Offline members", |l| &mut l.show_offline),
    ("Volume no botão de ligar", "Shaded power button", |l| &mut l.gradient),
];

struct Style {
    model: Entity<Model>,
    tab: usize,
    colors: Vec<Entity<ColorPickerState>>,
    sliders: Vec<Entity<SliderState>>,
    titles: [Entity<InputState>; 2],
    font_search: Entity<InputState>,
    fonts: Vec<SharedString>,
    note: Option<(bool, &'static str)>,
    saving: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

type Cx<'a> = Context<'a, Style>;

fn to_u32(c: Hsla) -> u32 {
    let c: Rgba = c.into();
    [c.r, c.g, c.b].iter().fold(0, |v, x| v << 8 | (x.clamp(0., 1.) * 255.).round() as u32)
}

impl Style {
    fn new(model: Entity<Model>, window: &mut Window, cx: &mut Cx) -> Self {
        let mut look = model.read(cx).config.look.clone();
        let mut _subs = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            // A gravação espera o fim do ajuste; fechar a janela não pode perdê-la.
            cx.on_release(|this, cx| {
                if this.saving.take().is_some() {
                    this.model.update(cx, |m, _| m.save());
                }
            }),
        ];
        let colors: Vec<_> = look.colors.all().into_iter()
            .map(|c| cx.new(|cx| ColorPickerState::new(window, cx).default_value(hsla(c))))
            .collect();
        for (i, c) in colors.iter().enumerate() {
            _subs.push(cx.subscribe(c, move |this, _, ev: &ColorPickerEvent, cx| {
                let ColorPickerEvent::Change(Some(c)) = ev else { return };
                let c = to_u32(*c);
                this.edit(cx, |l| if let Some(s) = l.colors.slot(i) { *s = c });
            }));
        }
        let sliders: Vec<_> = MEASURES.iter()
            .map(|(_, _, [min, max, step], _, field)| {
                let v = *field(&mut look) as f32;
                cx.new(|_| SliderState::new().min(*min).max(*max).step(*step).default_value(v))
            })
            .collect();
        for (i, s) in sliders.iter().enumerate() {
            _subs.push(cx.subscribe(s, move |this, _, ev: &SliderEvent, cx| {
                if let SliderEvent::Change(SliderValue::Single(v)) = ev {
                    let v = v.round() as u32;
                    this.edit(cx, |l| *MEASURES[i].4(l) = v);
                }
            }));
        }
        let titles = [look.title.clone(), look.subtitle.clone()]
            .map(|v| cx.new(|cx| InputState::new(window, cx).default_value(v)));
        for (i, t) in titles.iter().enumerate() {
            _subs.push(cx.subscribe(t, move |this, t, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v: String = t.read(cx).value().chars().take(24).collect();
                    this.edit(cx, |l| *(if i == 0 { &mut l.title } else { &mut l.subtitle }) = v);
                }
            }));
        }
        let hint = model.read(cx).t("Procurar fonte", "Search fonts");
        let font_search = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        _subs.push(cx.observe(&font_search, |_, _, cx| cx.notify()));
        let mut fonts: Vec<SharedString> = cx.text_system().all_font_names().into_iter()
            .filter(|f| !f.starts_with('.'))
            .map(Into::into)
            .collect();
        fonts.sort_by_key(|f| f.to_lowercase());
        fonts.dedup();
        Self { model, tab: 0, colors, sliders, titles, font_search, fonts, note: None,
            saving: None, _subs }
    }

    /// Aplica na hora e grava quando a pessoa para de mexer.
    fn edit(&mut self, cx: &mut Cx, f: impl FnOnce(&mut Look)) {
        self.note = None;
        let changed = self.model.update(cx, |m, cx| {
            let before = m.config.look.clone();
            f(&mut m.config.look);
            cx.notify();
            m.config.look != before
        });
        if !changed {
            return;
        }
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let _ = this.update(cx, |this, cx| {
                this.saving = None;
                this.model.update(cx, |m, _| m.save());
            });
        }));
    }

    /// Troca o tema inteiro e leva os valores novos aos controles.
    fn replace(&mut self, look: Look, window: &mut Window, cx: &mut Cx) {
        let mut l = look.clone();
        self.edit(cx, |x| *x = look);
        for (s, c) in self.colors.iter().zip(l.colors.all()) {
            s.update(cx, |s, cx| s.set_value(hsla(c), window, cx));
        }
        for (s, m) in self.sliders.iter().zip(&MEASURES) {
            let v = *m.4(&mut l) as f32;
            s.update(cx, |s, cx| s.set_value(v, window, cx));
        }
        for (s, v) in self.titles.iter().zip([l.title, l.subtitle]) {
            s.update(cx, |s, cx| s.set_value(v, window, cx));
        }
    }

    fn look(&self, cx: &App) -> Look {
        self.model.read(cx).config.look.clone()
    }

    fn pick_image(&mut self, cx: &mut Cx) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                let ok = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    ["png", "jpg", "jpeg", "webp", "gif", "bmp", "svg"]
                        .contains(&e.to_lowercase().as_str())
                });
                if ok {
                    this.edit(cx, |l| l.image = path.to_string_lossy().into_owned());
                } else {
                    let m = this.model.read(cx);
                    this.note = Some((false, m.t("Escolha uma imagem.", "Choose an image.")));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Cx) {
        let text = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
        match self.look(cx).import(&text) {
            Ok(l) => {
                self.replace(l, window, cx);
                self.note = Some((true, self.model.read(cx).t("Tema aplicado.", "Theme applied.")));
            }
            Err(_) => {
                self.note = Some((false, self.model.read(cx).t(
                    "O que está copiado não é um tema da Malha.",
                    "The clipboard does not hold a Malha theme.",
                )));
            }
        }
        cx.notify();
    }

    // ---- abas

    fn themes(&self, p: Palette, cx: &mut Cx) -> AnyElement {
        let now = self.look(cx);
        let en = self.model.read(cx).config.english;
        div().flex().flex_wrap().gap(px(10.))
            .children(presets().into_iter().enumerate().map(|(i, (pt, name, _, c))| {
                let selected = c == now.colors;
                let sample = Look { colors: c, ..Look::default() };
                let q = palette(&sample);
                let line = |w: f32, c: Hsla| div().h(px(5.)).w(px(w)).rounded_full().bg(c);
                div()
                    .id(("preset", i))
                    .w(px(130.))
                    .cursor_pointer()
                    .rounded(px(8.))
                    .border_2()
                    .border_color(if selected { p.accent } else { p.border })
                    .overflow_hidden()
                    .hover(|s| s.opacity(0.88))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        let mut l = this.look(cx);
                        l.preset(i);
                        this.replace(l, w, cx);
                    }))
                    .child(
                        div().h(px(76.)).bg(q.bg).child(div().h(px(14.)).bg(q.bar)).child(
                            div().m(px(7.)).p(px(6.)).flex().items_center().gap(px(7.))
                                .rounded(px(6.)).bg(q.card)
                                .child(div().size(px(26.)).rounded_full().border_2()
                                    .border_color(q.ring).bg(q.power))
                                .child(div().flex().flex_col().gap(px(4.))
                                    .child(line(46., q.accent)).child(line(60., q.text))
                                    .child(line(28., q.status))),
                        ),
                    )
                    .child(div().px(px(8.)).py(px(4.)).bg(p.card).child(if en { name } else { pt }))
            }))
            .into_any_element()
    }

    fn color_list(&self, p: Palette, cx: &mut Cx) -> AnyElement {
        let en = self.model.read(cx).config.english;
        let light = self.look(cx).light;
        let t = |a, b| if en { b } else { a };
        div().flex().flex_col().gap(px(8.))
            .child(self.toggle("light", t("Campos de texto claros", "Light text fields"), light, p, cx,
                |l| &mut l.light))
            .child(div().flex().flex_wrap().gap_x(px(12.)).gap_y(px(7.)).children(
                self.colors.iter().zip(Colors::LABELS).map(|(s, (pt, name))| {
                    div().w(px(200.)).flex().items_center().gap(px(8.))
                        .child(ColorPicker::new(s).small())
                        .child(div().flex_1().min_w_0().truncate().child(t(pt, name)))
                }),
            ))
            .into_any_element()
    }

    fn shape(&self, p: Palette, cx: &mut Cx) -> AnyElement {
        let en = self.model.read(cx).config.english;
        let t = |a, b| if en { b } else { a };
        let mut look = self.look(cx);
        let query = self.font_search.read(cx).value().to_lowercase();
        let system: SharedString = t("Fonte do sistema", "System font").into();
        let fonts: Vec<_> = std::iter::once((system, SharedString::default()))
            .chain(self.fonts.iter().map(|f| (f.clone(), f.clone())))
            .filter(|(label, _)| label.to_lowercase().contains(query.trim()))
            .take(60)
            .collect();
        let image = std::path::Path::new(&look.image).file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| t("Nenhuma", "None").into());
        let has_image = !look.image.is_empty();
        div().flex().flex_col().gap(px(9.))
            .children(self.sliders.iter().zip(&MEASURES).map(|(s, m)| {
                div().flex().items_center().gap(px(10.))
                    .child(div().w(px(150.)).flex_none().child(t(m.0, m.1)))
                    .child(div().flex_1().min_w_0().child(Slider::new(s)))
                    .child(div().w(px(44.)).flex_none().text_right().text_color(p.dim)
                        .child(format!("{} {}", m.4(&mut look), m.3)))
            }))
            .child(
                div().flex().items_center().gap(px(8.))
                    .child(div().w(px(150.)).flex_none().child(t("Imagem de fundo", "Background image")))
                    .child(div().flex_1().min_w_0().truncate().text_color(p.dim).child(image))
                    .when(has_image, |d| {
                        d.child(button("no-image", t("Remover", "Remove"), false, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.edit(cx, |l| l.image.clear())
                            })))
                    })
                    .child(button("image", t("Escolher", "Choose"), false, p)
                        .on_click(cx.listener(|this, _, _, cx| this.pick_image(cx)))),
            )
            .child(
                div().flex().items_center().gap(px(10.))
                    .child(div().w(px(150.)).flex_none().child(t("Fonte", "Font")))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.font_search).small())),
            )
            .child(
                div().id("fonts").h(px(130.)).flex_none().overflow_y_scroll().rounded(p.radius)
                    .bg(p.field).p(px(4.))
                    .children(fonts.into_iter().enumerate().map(|(i, (label, value))| {
                        let selected = look.font == value.as_ref();
                        div().id(("font", i)).px(px(8.)).py(px(3.)).rounded(px(4.)).cursor_pointer()
                            .when(selected, |d| d.bg(p.hover))
                            .hover(|s| s.bg(p.hover))
                            .when(!value.is_empty(), |d| d.font_family(value.clone()))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.edit(cx, |l| l.font = value.to_string())
                            }))
                    })),
            )
            .into_any_element()
    }

    fn elements(&self, p: Palette, cx: &mut Cx) -> AnyElement {
        let en = self.model.read(cx).config.english;
        let mut look = self.look(cx);
        let titles = if en { ["Title", "Subtitle"] } else { ["Título", "Complemento"] };
        let hint = self.model.read(cx).t(
            "Sem a barra de menus, clique com o botão direito no seu nome para abrir o menu.",
            "Without the menu bar, right-click your name to open the menu.",
        );
        div().flex().flex_col().gap(px(9.))
            .children(titles.into_iter().zip(&self.titles).map(|(label, s)| {
                div().flex().items_center().gap(px(10.))
                    .child(div().w(px(150.)).flex_none().child(label))
                    .child(div().flex_1().min_w_0().child(Input::new(s).small()))
            }))
            .children(SWITCHES.map(|(pt, name, field)| {
                let on = *field(&mut look);
                self.toggle(pt, if en { name } else { pt }, on, p, cx, field)
            }))
            .child(div().text_color(p.dim).child(hint))
            .into_any_element()
    }

    fn toggle(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        p: Palette,
        cx: &mut Cx,
        field: fn(&mut Look) -> &mut bool,
    ) -> AnyElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .cursor_pointer()
            .child(div().flex_1().child(label))
            .child(
                div().w(px(36.)).h(px(20.)).p(px(2.)).rounded_full().flex()
                    .bg(if on { p.status } else { p.border })
                    .when(on, |d| d.justify_end())
                    .child(div().size(px(16.)).rounded_full().bg(gpui::white())),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.edit(cx, |l| {
                    let v = field(l);
                    *v = !*v;
                })
            }))
            .into_any_element()
    }
}

impl Render for Style {
    fn render(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let look = self.look(cx);
        let p = palette(&look);
        let m = self.model.read(cx);
        let title = m.t("Personalizar", "Customize");
        let tabs = [
            m.t("Temas", "Themes"),
            m.t("Cores", "Colors"),
            m.t("Formato", "Shape"),
            m.t("Elementos", "Elements"),
        ];
        let actions = [
            m.t("Copiar tema", "Copy theme"),
            m.t("Colar tema", "Paste theme"),
            m.t("Restaurar", "Reset"),
        ];
        let copied = m.t("Tema copiado.", "Theme copied.");
        let page = match self.tab {
            0 => self.themes(p, cx),
            1 => self.color_list(p, cx),
            2 => self.shape(p, cx),
            _ => self.elements(p, cx),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(13.))
            .when(!look.font.is_empty(), |d| d.font_family(look.font.clone()))
            .when(!cfg!(windows), |d| d.border_1().border_color(p.border))
            .child(titlebar("stylebar", div().child(title).into_any_element(), p))
            .child(bar_shadow())
            .child(div().px(px(10.)).pt(px(3.)).flex_none().flex().gap(px(2.)).children(
                tabs.into_iter().enumerate().map(|(i, label)| {
                    div().id(("tab", i)).px(px(12.)).py(px(5.)).rounded_t(px(8.)).cursor_pointer()
                        .font_weight(gpui::FontWeight::BOLD)
                        .when(self.tab == i, |d| d.bg(p.card))
                        .when(self.tab != i, |d| d.text_color(p.dim).hover(|s| s.bg(p.hover)))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tab = i;
                            cx.notify();
                        }))
                }),
            ))
            .child(
                div().id("page").mx(px(10.)).p(px(12.)).flex_1().min_h_0().overflow_y_scroll()
                    .rounded_b(px(8.)).rounded_tr(px(8.)).bg(p.card).child(page),
            )
            .child(
                div().flex_none().p(px(10.)).flex().items_center().gap(px(6.))
                    .child(button("copy", actions[0], false, p).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let text = this.look(cx).export();
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            this.note = Some((true, copied));
                            cx.notify();
                        },
                    )))
                    .child(button("paste", actions[1], false, p)
                        .on_click(cx.listener(|this, _, w, cx| this.paste(w, cx))))
                    .child(button("reset", actions[2], false, p).on_click(cx.listener(
                        |this, _, w, cx| this.replace(Look::default(), w, cx),
                    )))
                    .when_some(self.note, |d, (ok, n)| {
                        d.child(div().flex_1().min_w_0().text_size(px(12.))
                            .text_color(if ok { p.accent } else { p.off }).child(n))
                    }),
            )
    }
}
