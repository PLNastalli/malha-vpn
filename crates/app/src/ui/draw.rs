//! Desenha as peças que o script pediu e executa os cliques delas.

use gpui::{AlignItems, FontWeight, JustifyContent};
use malha_core::look::{local_image, parse_hex};
use rhai::{Array, Dynamic, Map};

use super::*;
use malha_script::{Action, flag, number, text};

use crate::{
    code,
};

const MAX_DEPTH: usize = 24;
const MAX_NODES: usize = 1500;

fn color(m: &Map, k: &str) -> Option<Hsla> {
    text(m, k).and_then(|c| parse_hex(&c)).map(hsla)
}

fn align(m: &Map) -> Option<AlignItems> {
    Some(match text(m, "alinhar")?.as_str() {
        "inicio" => AlignItems::FlexStart,
        "centro" => AlignItems::Center,
        "fim" => AlignItems::FlexEnd,
        _ => return None,
    })
}

fn justify(m: &Map) -> Option<JustifyContent> {
    Some(match text(m, "distribuir")?.as_str() {
        "inicio" => JustifyContent::FlexStart,
        "centro" => JustifyContent::Center,
        "fim" => JustifyContent::FlexEnd,
        "entre" => JustifyContent::SpaceBetween,
        _ => return None,
    })
}

/// Propriedades comuns a todas as peças.
fn dress(mut d: Stateful<Div>, m: &Map, p: Palette) -> Stateful<Div> {
    let size = |k: &str| number(m, k).map(|n| px(n.max(0.)));
    if let Some(c) = color(m, "cor") {
        d = d.text_color(c);
    }
    match (color(m, "fundo"), color(m, "fundo2")) {
        (Some(a), Some(b)) => {
            d = d.bg(linear_gradient(180., linear_color_stop(a, 0.), linear_color_stop(b, 1.)))
        }
        (Some(a), None) => d = d.bg(a),
        _ => {}
    }
    if let Some(c) = color(m, "borda") {
        d = d.border_1().border_color(c);
    }
    if let Some(n) = number(m, "tamanho") {
        d = d.text_size(p.fs(n.clamp(4., 200.)));
    }
    if flag(m, "negrito") {
        d = d.font_weight(FontWeight::BOLD);
    }
    if let Some(f) = text(m, "fonte") {
        d = d.font_family(f);
    }
    if let Some(n) = size("largura") {
        d = d.w(n).flex_none();
    }
    if let Some(n) = size("altura") {
        d = d.h(n).flex_none();
    }
    if flag(m, "cresce") {
        d = d.flex_1().min_w_0().min_h_0();
    }
    if let Some(n) = size("padding") {
        d = d.p(n);
    }
    if let Some(n) = size("margem") {
        d = d.m(n);
    }
    if let Some(n) = size("vao") {
        d = d.gap(n);
    }
    if let Some(n) = size("canto") {
        d = d.rounded(n);
    }
    if let Some(n) = number(m, "opacidade") {
        d = d.opacity(n.clamp(0., 1.));
    }
    if flag(m, "rolar") {
        d = d.min_h_0().overflow_y_scroll();
    }
    if m.contains_key("x") || m.contains_key("y") {
        d = d.absolute().left(px(number(m, "x").unwrap_or(0.)))
            .top(px(number(m, "y").unwrap_or(0.)));
    }
    if let Some(a) = align(m) {
        d.style().align_items = Some(a);
    }
    if let Some(j) = justify(m) {
        d.style().justify_content = Some(j);
    }
    d
}

impl Main {
    pub(super) fn draw_all(&self, list: &Array, p: Palette, cx: &mut Cx) -> Vec<AnyElement> {
        let mut count = 0;
        list.iter().filter_map(|v| self.draw(v, &mut count, 0, p, cx)).collect()
    }

    fn draw(
        &self,
        v: &Dynamic,
        count: &mut usize,
        depth: usize,
        p: Palette,
        cx: &mut Cx,
    ) -> Option<AnyElement> {
        *count += 1;
        if depth > MAX_DEPTH || *count > MAX_NODES || v.is_unit() {
            return None;
        }
        let id = ("peca", *count);
        let Some(m) = v.read_lock::<Map>() else {
            return Some(div().child(v.to_string()).into_any_element());
        };
        let value = text(&m, "valor").unwrap_or_default();
        let kind = text(&m, "tipo").unwrap_or_default();
        let mut d = div().id(id).relative();
        match kind.as_str() {
            "texto" => d = d.child(value),
            "linha" => d = d.flex().items_center(),
            "coluna" => d = d.flex().flex_col(),
            "caixa" => {}
            "espaco" => d = d.flex_1(),
            "separador" => d = d.h(px(1.)).w_full().flex_none().bg(p.border),
            "botao" => {
                d = d.flex().justify_center().items_center().px(px(12.)).py(px(5.))
                    .rounded(p.radius.min(px(12.))).bg(p.button).text_color(p.button_text)
                    .font_weight(FontWeight::BOLD).child(value)
            }
            "icone" => {
                let file = ["power", "chat", "mesh", "shield"].into_iter().find(|n| *n == value)?;
                let side = p.fs(number(&m, "tamanho").unwrap_or(18.).clamp(4., 200.));
                d = d.flex_none().child(
                    svg().path(format!("malha/{file}.svg")).size(side)
                        .text_color(color(&m, "cor").unwrap_or(p.text)),
                )
            }
            "imagem" => {
                if !local_image(&value) {
                    return None;
                }
                d = d.overflow_hidden().child(
                    img(std::path::PathBuf::from(value)).size_full().object_fit(ObjectFit::Cover),
                )
            }
            "menu" => d = d.flex_none().child(self.render_menubar(p, cx)),
            "estado" => d = d.flex_none().child(self.render_status(p, cx)),
            "energia" => d = d.flex_none().child(self.render_knob(p, cx)),
            "redes" => {
                d = d.flex_1().min_h_0().w_full().flex().flex_col()
                    .child(self.render_networks(p, cx))
            }
            _ => return None,
        }
        if let Some(children) = m.get("filhos").and_then(|c| c.read_lock::<Array>()) {
            for c in children.iter() {
                d = d.children(self.draw(c, count, depth + 1, p, cx));
            }
        }
        d = dress(d, &m, p);
        if let Some(click) = m.get("clique").filter(|c| !c.is_unit()).cloned() {
            let arg = m.get("valor_clique").cloned().unwrap_or(Dynamic::UNIT);
            d = d.cursor_pointer().hover(|s| s.opacity(0.85)).on_click(cx.listener(
                move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.clicked(click.clone(), arg.clone(), window, cx)
                },
            ));
        }
        Some(d.into_any_element())
    }

    fn clicked(&mut self, click: Dynamic, arg: Dynamic, window: &mut Window, cx: &mut Cx) {
        let result = self.model.update(cx, |m, cx| {
            let r = m.script.click(&m.app_data(), click, arg);
            r.map(|l| l.into_iter().filter_map(|a| m.simple_action(a, cx)).collect::<Vec<_>>())
        });
        match result {
            Ok(list) => list.into_iter().for_each(|a| self.act(a, window, cx)),
            Err(e) => self.model.update(cx, |m, cx| {
                m.error = Some(e);
                cx.notify();
            }),
        }
    }

    fn act(&mut self, a: Action, window: &mut Window, cx: &mut Cx) {
        let value = a.value.to_string();
        let model = self.model.clone();
        match a.name.as_str() {
            "ligar" => model.update(cx, |m, cx| m.toggle_power(cx)),
            "criar_rede" => self.open_dialog(Dialog::Create, window, cx),
            "conectar_rede" => self.open_dialog(Dialog::Join, window, cx),
            "configuracoes" => self.open_dialog(Dialog::Settings, window, cx),
            "sobre" => self.open_dialog(Dialog::About, window, cx),
            "personalizar" => style::open(model, cx),
            "codigo" => code::open(model, cx),
            "conversas" => chat::open(model, None, cx),
            "sair" => cx.quit(),
            "copiar" => cx.write_to_clipboard(ClipboardItem::new_string(value)),
            "conversar" => {
                let m = model.read(cx);
                let target = if m.network(&value).is_some() {
                    Some(ChatTarget::Network(value))
                } else {
                    m.peer(&value).map(|p| ChatTarget::Peer(p.id.clone()))
                };
                if target.is_some() {
                    chat::open(model, target, cx);
                }
            }
            "alternar_rede" => model.update(cx, |m, cx| {
                if m.network(&value).is_some() {
                    m.toggle_network(&value);
                    cx.notify();
                }
            }),
            "escudo" => {
                let on = a.value.as_bool().unwrap_or(true);
                model.update(cx, |m, cx| {
                    m.set_shield(on);
                    // Um script de outra pessoa não pode baixar a proteção em silêncio.
                    if !on {
                        let s = m.t("O escudo foi desligado.", "The shield was turned off.");
                        m.notice = Some(s.into());
                    }
                    cx.notify();
                })
            }
            _ => model.update(cx, |m, cx| {
                m.error = Some(format!("{}: {}", m.t("ação desconhecida", "unknown action"), a.name));
                cx.notify();
            }),
        }
    }
}
