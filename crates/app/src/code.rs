//! Janela "Código": editor do `interface.rhai` com resultado imediato.

use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, Context, Entity, Global, Subscription, Task, Window, div, prelude::*, px,
};
use gpui_component::{
    Root,
    input::{Editor, EditorState, InputEvent},
};

use malha_script::{EXAMPLES, HELP};

use crate::{
    model::Model,
    ui::{bar_shadow, button, palette, titlebar, window_options},
};

#[derive(Default)]
struct CodeWindow(Option<AnyWindowHandle>);
impl Global for CodeWindow {}

pub fn open(model: Entity<Model>, cx: &mut App) {
    if let Some(w) = cx.default_global::<CodeWindow>().0
        && w.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let title = model.read(cx).t("Codigo - Malha VPN", "Code - Malha VPN");
    let opts = window_options(title, 720., 600., cx);
    cx.open_window(opts, move |window, cx| {
        cx.default_global::<CodeWindow>().0 = Some(window.window_handle());
        let view = cx.new(|cx| Code::new(model, window, cx));
        cx.new(|cx| Root::new(view, window, cx))
    })
    .detach_and_log_err(cx);
}

struct Code {
    model: Entity<Model>,
    editor: Entity<EditorState>,
    /// Último texto trocado com o arquivo, para notar mudança feita em outro editor.
    known: String,
    help: bool,
    saving: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl Code {
    fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        model.update(cx, |m, _| m.script.reload());
        let mut known = model.read(cx).script.text.clone();
        if known.trim().is_empty() {
            known = EXAMPLES[0].2.into();
        }
        let text = known.clone();
        let editor = cx.new(|cx| {
            let mut s = EditorState::new(window, cx).language("rust").line_number(true);
            s.set_value(text, window, cx);
            s
        });
        let _subs = vec![
            cx.subscribe(&editor, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.changed(cx);
                }
            }),
            cx.observe_in(&model, window, |this, m, window, cx| {
                let text = m.read(cx).script.text.clone();
                if this.saving.is_none() && !text.is_empty() && text != this.known {
                    this.known = text.clone();
                    this.editor.update(cx, |e, cx| e.set_value(text, window, cx));
                }
                cx.notify();
            }),
            cx.on_release(|this, cx| {
                if this.saving.take().is_some() {
                    this.save(cx);
                }
            }),
        ];
        Self { model, editor, known, help: false, saving: None, _subs }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        if self.editor.read(cx).value() == self.known.as_str() {
            return;
        }
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            let _ = this.update(cx, |this, cx| {
                this.save(cx);
                this.saving = None;
            });
        }));
    }

    fn save(&mut self, cx: &mut App) {
        let text = self.editor.read(cx).value().to_string();
        self.known = text.clone();
        self.model.update(cx, |m, cx| m.save_script(text, cx));
    }

    fn load(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.set_value(EXAMPLES[i].2, window, cx));
        self.save(cx);
        self.model.update(cx, |m, cx| m.enable_script(true, cx));
    }
}

impl Render for Code {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let look = m.look().clone();
        let p = palette(&look);
        let en = m.config.english;
        let t = |a: &'static str, b: &'static str| if en { b } else { a };
        let on = m.config.script;
        let error = m.script.error.clone().or_else(|| m.script_error.clone());
        let log = m.script.log();
        let mut last = log.iter().rev().take(4).cloned().collect::<Vec<_>>();
        last.reverse();
        let status = match (&error, on) {
            (Some(e), _) => (e.clone(), p.off),
            (None, true) => (t("Funcionando.", "Running.").into(), p.signal),
            (None, false) => (
                t("Desligado: a janela original está em uso.", "Off: using the original window.").into(),
                p.dim,
            ),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(13.))
            .when(!cfg!(windows), |d| d.border_1().border_color(p.border))
            .child(titlebar("codebar", div().child(t("Código", "Code")).into_any_element(), p))
            .child(bar_shadow())
            .child(
                div().flex_none().px(px(10.)).pb(px(8.)).pt(px(3.)).flex().items_center().gap(px(6.))
                    .child(
                        button("on", if on { t("Desligar", "Turn off") } else { t("Ligar", "Turn on") }, !on, p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !on {
                                    this.save(cx);
                                }
                                this.model.update(cx, |m, cx| m.enable_script(!on, cx))
                            })),
                    )
                    .child(div().flex_1())
                    .child(div().text_color(p.dim).child(t("Exemplos:", "Examples:")))
                    .children(EXAMPLES.iter().enumerate().map(|(i, (pt, name, _))| {
                        button(["ex0", "ex1", "ex2"][i], t(pt, name), false, p)
                            .on_click(cx.listener(move |this, _, w, cx| this.load(i, w, cx)))
                    }))
                    .child(button("help", t("Ajuda", "Help"), self.help, p).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.help = !this.help;
                            cx.notify();
                        },
                    ))),
            )
            .child(
                div().flex_1().min_h_0().mx(px(10.)).flex().gap(px(8.))
                    .child(div().flex_1().min_w_0().h_full().rounded(px(6.)).bg(p.card)
                        .child(Editor::new(&self.editor).h_full()))
                    .when(self.help, |d| {
                        d.child(
                            div().id("doc").w(px(330.)).flex_none().h_full().overflow_y_scroll()
                                .p(px(10.)).rounded(px(6.)).bg(p.card).text_size(px(12.))
                                .children(HELP.lines().map(|l| {
                                    let title = l.trim_start_matches('#');
                                    div().min_h(px(9.))
                                        .when(title.len() < l.len(), |d| {
                                            d.text_color(p.accent).text_size(px(14.))
                                                .font_weight(gpui::FontWeight::BOLD)
                                        })
                                        .when(l.starts_with("    "), |d| d.text_color(p.dim))
                                        .child(title.trim_start().to_string())
                                })),
                        )
                    }),
            )
            .child(
                div().flex_none().px(px(12.)).py(px(8.)).flex().flex_col().gap(px(2.))
                    .children(last.into_iter().map(|l| {
                        div().truncate().text_color(p.dim).text_size(px(12.)).child(format!("> {l}"))
                    }))
                    .child(div().text_color(status.1).child(status.0)),
            )
    }
}
