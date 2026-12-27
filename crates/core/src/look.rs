//! Aparência da interface: tudo aqui pode ser mudado, salvo e compartilhado.

use serde::{Deserialize, Serialize};

/// Declara as cores uma única vez: campo, rótulos e valor nos temas escuro e claro.
macro_rules! colors {
    ($($field:ident, $pt:literal, $en:literal, $dark:literal, $light:literal;)*) => {
        #[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
        #[serde(default)]
        pub struct Colors { $(#[serde(with = "hex")] pub $field: u32,)* }

        impl Colors {
            pub const LABELS: &[(&str, &str)] = &[$(($pt, $en),)*];
            pub fn dark() -> Self { Self { $($field: $dark,)* } }
            pub fn light() -> Self { Self { $($field: $light,)* } }
            pub fn all(&self) -> Vec<u32> { vec![$(self.$field,)*] }
            /// Mesma ordem de `LABELS`.
            pub fn slot(&mut self, i: usize) -> Option<&mut u32> {
                [$(&mut self.$field,)*].into_iter().nth(i)
            }
        }
    };
}

colors! {
    bg, "Fundo", "Background", 0x0e1621, 0xd9eaf6;
    bar, "Barra de título", "Title bar", 0x252e3d, 0xffffff;
    card, "Cartões", "Cards", 0x252e3d, 0xffffff;
    header, "Cabeçalho da rede", "Network header", 0x252e3d, 0xffffff;
    hover, "Item destacado", "Highlighted item", 0x2f5580, 0xb7dcff;
    popup, "Menus", "Menus", 0x1b2430, 0xfcfcfc;
    border, "Bordas", "Borders", 0x3a4656, 0xb4c9da;
    text, "Texto", "Text", 0xffffff, 0x2c4a63;
    dim, "Texto secundário", "Secondary text", 0x93a0ae, 0x6b7f90;
    accent, "Nome e destaques", "Name and accents", 0x40a2b5, 0x40a2b5;
    logo, "Logotipo", "Logo", 0x1fb6dd, 0x18a9d8;
    status, "Etiqueta Online", "Online badge", 0x3992a2, 0x40c4dc;
    power, "Botão ligado", "Power on", 0x21a5be, 0x4ac9e1;
    ring, "Aro do botão", "Power ring", 0x6b7886, 0xd9eaf6;
    off, "Desligado e erros", "Off and errors", 0xb8434d, 0xd0505a;
    warn, "Avisos e espera", "Warnings and waiting", 0xc7922b, 0xc7922b;
    button, "Botões", "Buttons", 0x386fa7, 0xb0e8ff;
    button_text, "Texto dos botões", "Button text", 0xffffff, 0x2f4f6b;
    field, "Caixas", "Boxes", 0x182533, 0xcfe3f3;
    signal, "Sinal direto", "Direct signal", 0x2fb32f, 0x18a818;
    relay, "Sinal por relay", "Relay signal", 0xe0a526, 0xe0a526;
    chat, "Ícone de chat", "Chat icon", 0x4f7ea8, 0x5b86ad;
    star, "Estrela do dono", "Owner star", 0xe0b03a, 0xd99a1c;
}

impl Default for Colors {
    fn default() -> Self {
        Self::dark()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Look {
    /// Diz às peças prontas (campos de texto) se o tema é claro.
    pub light: bool,
    pub colors: Colors,
    /// Vazio usa a fonte do sistema.
    pub font: String,
    /// Tudo em porcentagem ou pixels inteiros, para o arquivo ficar legível.
    pub text: u32,
    pub radius: u32,
    pub row: u32,
    pub knob: u32,
    pub gap: u32,
    pub opacity: u32,
    pub card_opacity: u32,
    /// Caminho de uma imagem de fundo; vazio não usa.
    pub image: String,
    pub image_opacity: u32,
    pub title: String,
    pub subtitle: String,
    pub show_logo: bool,
    pub show_menu: bool,
    pub show_ip: bool,
    pub show_member_ip: bool,
    pub show_signal: bool,
    pub show_star: bool,
    pub show_chat: bool,
    pub show_offline: bool,
    pub gradient: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            light: false,
            colors: Colors::dark(),
            font: String::new(),
            text: 100,
            radius: 8,
            row: 24,
            knob: 78,
            gap: 8,
            opacity: 100,
            card_opacity: 100,
            image: String::new(),
            image_opacity: 40,
            title: "Malha".into(),
            subtitle: "VPN".into(),
            show_logo: true,
            show_menu: true,
            show_ip: true,
            show_member_ip: true,
            show_signal: true,
            show_star: true,
            show_chat: true,
            show_offline: true,
            gradient: true,
        }
    }
}

/// Temas prontos: nome e cores.
pub fn presets() -> Vec<(&'static str, &'static str, bool, Colors)> {
    let tint = |base: Colors, set: &dyn Fn(&mut Colors)| {
        let mut c = base;
        set(&mut c);
        c
    };
    vec![
        ("Escuro", "Dark", false, Colors::dark()),
        ("Claro", "Light", true, Colors::light()),
        ("Meia-noite", "Midnight", false, tint(Colors::dark(), &|c| {
            (c.bg, c.bar, c.card, c.header) = (0x000000, 0x0d0d10, 0x121217, 0x121217);
            (c.popup, c.field, c.border, c.hover) = (0x0d0d10, 0x0a0a0d, 0x2a2a33, 0x2b2b3d);
            (c.accent, c.logo, c.status, c.power) = (0x9d8cff, 0x9d8cff, 0x6a5acd, 0x7b68ee);
            (c.button, c.ring, c.chat) = (0x5a4bb8, 0x3a3a4a, 0x7f72cf);
        })),
        ("Floresta", "Forest", false, tint(Colors::dark(), &|c| {
            (c.bg, c.bar, c.card, c.header) = (0x0d1a14, 0x1b2f25, 0x1b2f25, 0x1b2f25);
            (c.popup, c.field, c.border, c.hover) = (0x14251d, 0x12221a, 0x35523f, 0x2f6045);
            (c.accent, c.logo, c.status, c.power) = (0x5fc28b, 0x5fc28b, 0x2f8f5b, 0x2fa568);
            (c.button, c.ring, c.chat) = (0x2d7a50, 0x5c7a69, 0x5f9f7d);
        })),
        ("Pôr do sol", "Sunset", false, tint(Colors::dark(), &|c| {
            (c.bg, c.bar, c.card, c.header) = (0x1d1118, 0x35202a, 0x35202a, 0x35202a);
            (c.popup, c.field, c.border, c.hover) = (0x2a1821, 0x26151d, 0x5b3a47, 0x7a3b4a);
            (c.accent, c.logo, c.status, c.power) = (0xff9a62, 0xff9a62, 0xc75f3a, 0xe8743b);
            (c.button, c.ring, c.chat) = (0xb04f3a, 0x86606c, 0xc98a72);
        })),
        ("Rosa", "Pink", true, tint(Colors::light(), &|c| {
            (c.bg, c.field, c.ring, c.border) = (0xfbe3ee, 0xf8d3e3, 0xfbe3ee, 0xe5b3c9);
            (c.hover, c.button, c.button_text, c.text) = (0xffc4dc, 0xffb8d5, 0x6b2f4b, 0x5a2b42);
            (c.accent, c.logo, c.status, c.power) = (0xc8508a, 0xe0529a, 0xe56aa3, 0xf07fb2);
            (c.chat, c.dim) = (0xc07a9d, 0x94697d);
        })),
    ]
}

impl Look {
    pub fn preset(&mut self, i: usize) {
        if let Some((_, _, light, colors)) = presets().into_iter().nth(i) {
            self.light = light;
            self.colors = colors;
        }
    }

    /// Mantém a janela utilizável mesmo com um arquivo editado à mão ou importado.
    pub fn clamp(&mut self) {
        self.text = self.text.clamp(75, 160);
        self.radius = self.radius.min(24);
        self.row = self.row.clamp(18, 44);
        self.knob = self.knob.clamp(56, 110);
        self.gap = self.gap.min(20);
        self.opacity = self.opacity.clamp(30, 100);
        self.card_opacity = self.card_opacity.clamp(10, 100);
        self.image_opacity = self.image_opacity.min(100);
        if !local_image(&self.image) {
            self.image.clear();
        }
        for s in [&mut self.title, &mut self.subtitle] {
            *s = s.chars().take(24).collect();
        }
    }

    pub fn export(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Lê um tema compartilhado. A imagem aponta para o disco de quem exportou,
    /// então fica a que já estava em uso.
    pub fn import(&self, text: &str) -> Result<Self, serde_json::Error> {
        let mut value: serde_json::Value = serde_json::from_str(text)?;
        let known = value.as_object_mut().is_some_and(|o| {
            o.remove("image");
            o.contains_key("colors")
        });
        if !known {
            return Err(serde::de::Error::custom("não é um tema"));
        }
        let mut look: Self = serde_json::from_value(value)?;
        look.image = self.image.clone();
        look.clamp();
        Ok(look)
    }
}

/// Imagem no disco. Um caminho de rede (`\\\\servidor`) faria o Windows se
/// identificar para o servidor de quem escreveu o tema.
pub fn local_image(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or_default().to_lowercase();
    !path.starts_with('\\')
        && !path.starts_with("//")
        && !path.starts_with("/\\")
        && ["png", "jpg", "jpeg", "webp", "gif", "bmp", "svg"].contains(&ext.as_str())
}

/// `#rrggbb`, com ou sem `#`; aceita também a forma curta `#rgb`.
pub fn parse_hex(s: &str) -> Option<u32> {
    let s = s.trim();
    let s = s.strip_prefix('#').unwrap_or(s);
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match s.len() {
        6 => u32::from_str_radix(s, 16).ok(),
        3 => {
            let v = u32::from_str_radix(s, 16).ok()?;
            let d = |shift: u32| ((v >> shift) & 0xf) * 0x11;
            Some(d(8) << 16 | d(4) << 8 | d(0))
        }
        _ => None,
    }
}

mod hex {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(v: &u32, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("#{v:06x}"))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        let s = String::deserialize(d)?;
        super::parse_hex(&s).ok_or_else(|| D::Error::custom(format!("cor inválida: {s}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_images_on_this_disk() {
        for ok in ["/home/a/b.png", r"C:\fotos\x.JPG"] {
            assert!(local_image(ok), "{ok}");
        }
        for bad in [r"\\host\x.png", "//host/x.png", r"/\host\x.png", "/dev/zero", ""] {
            assert!(!local_image(bad), "{bad}");
        }
    }

    #[test]
    fn colors_parse_and_every_slot_has_a_label() {
        assert_eq!(parse_hex("#1fA0b3"), Some(0x1fa0b3));
        assert_eq!(parse_hex("f0a"), Some(0xff00aa));
        assert_eq!([parse_hex("#12345"), parse_hex("ação"), parse_hex("+12345")], [None; 3]);
        let mut c = Colors::dark();
        let n = Colors::LABELS.len();
        assert_eq!(c.all().len(), n);
        *c.slot(n - 1).unwrap() = 1;
        assert_eq!(c.all()[n - 1], 1);
        assert!(c.slot(n).is_none());
    }

    #[test]
    fn themes_round_trip_and_imports_are_contained() {
        let mut a = Look { image: "/meu/fundo.png".into(), ..Look::default() };
        a.preset(3);
        a.radius = 2;
        let mine = Look { image: "/outro.png".into(), ..Look::default() };
        let b = mine.import(&a.export()).unwrap();
        assert_eq!(b.image, "/outro.png");
        assert_eq!((b.colors, b.radius), (a.colors, 2));
        let c = mine.import(r##"{"colors":{"bg":"#010203"},"opacity":0,"text":9999}"##).unwrap();
        assert_eq!((c.colors.bg, c.opacity, c.text), (0x010203, 30, 160));
        for bad in ["", "[]", "{}", r#"{"colors":{"bg":"azul"}}"#] {
            assert!(mine.import(bad).is_err(), "{bad}");
        }
    }
}
