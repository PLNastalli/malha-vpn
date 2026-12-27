//! Interface programável: o arquivo `interface.rhai` redesenha a janela.
//!
//! O script roda isolado. Não lê nem grava arquivos, não acessa a rede, não vê
//! chaves nem senhas, e tem limite de tempo e de memória. O que ele quer fazer
//! volta como uma lista de ações, que o programa confere e executa.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant, SystemTime},
};

use chrono::Timelike;
use malha_core::{
    config::Config,
    hub::Role,
    ipc::{Link, State},
    look::Look,
    profile::{tag_of, tag_of_secret},
};
use rhai::{AST, Array, CallFnOptions, Dynamic, Engine, EvalAltResult, Map, Scope};

pub const HELP: &str = include_str!("../../../docs/CODIGO.md");
pub const EXAMPLES: [(&str, &str, &str); 3] = [
    ("Inicial", "Starter", include_str!("../../app/exemplos/inicial.rhai")),
    ("Painel", "Dashboard", include_str!("../../app/exemplos/painel.rhai")),
    ("Vivo", "Living theme", include_str!("../../app/exemplos/vivo.rhai")),
];

const BUDGET: Duration = Duration::from_millis(80);
const MAX_SOURCE: u64 = 512 * 1024;
const MAX_LOG: usize = 50;

pub struct Script {
    engine: Engine,
    ast: Option<AST>,
    deadline: Rc<Cell<Instant>>,
    log: Rc<RefCell<VecDeque<String>>>,
    pub text: String,
    pub error: Option<String>,
    /// O que o script guardou com a ação `guardar`; some ao fechar o programa.
    pub vars: Map,
    seen: Option<SystemTime>,
}

pub fn path() -> Option<PathBuf> {
    Some(Config::dir().ok()?.join("interface.rhai"))
}

/// Cria `nome(texto)`, `nome([filhos])` ou `nome()` conforme a peça.
fn widgets(e: &mut Engine) {
    let node = |kind: &str| {
        let mut m = Map::new();
        m.insert("tipo".into(), kind.to_string().into());
        m
    };
    for kind in ["texto", "icone", "imagem"] {
        e.register_fn(kind, move |v: Dynamic| {
            let mut m = node(kind);
            m.insert("valor".into(), v.to_string().into());
            m
        });
    }
    for kind in ["linha", "coluna", "caixa"] {
        e.register_fn(kind, move |children: Array| {
            let mut m = node(kind);
            m.insert("filhos".into(), children.into());
            m
        });
    }
    for kind in ["energia", "estado", "redes", "menu", "espaco", "separador"] {
        e.register_fn(kind, move || node(kind));
    }
    e.register_fn("botao", move |label: &str, click: Dynamic| {
        let mut m = node("botao");
        m.insert("valor".into(), label.to_string().into());
        m.insert("clique".into(), click);
        m
    });
    e.register_fn("acao", |name: &str, value: Dynamic| {
        let mut m = Map::new();
        m.insert("acao".into(), name.to_string().into());
        m.insert("valor".into(), value);
        m
    });
}

impl Default for Script {
    fn default() -> Self {
        let mut engine = Engine::new();
        engine.set_module_resolver(rhai::module_resolvers::DummyModuleResolver::new());
        engine.set_max_operations(2_000_000);
        engine.set_max_call_levels(32);
        engine.set_max_expr_depths(64, 48);
        engine.set_max_string_size(64 * 1024);
        engine.set_max_array_size(5000);
        engine.set_max_map_size(5000);
        engine.set_max_variables(500);
        engine.set_max_functions(500);
        engine.disable_symbol("eval");
        // `sleep` congelaria a janela sem contar no limite de tempo.
        type Stop = Result<(), Box<EvalAltResult>>;
        engine.register_fn("sleep", |_: i64| -> Stop { Err("sleep não existe aqui".into()) });
        engine.register_fn("sleep", |_: f64| -> Stop { Err("sleep não existe aqui".into()) });
        let deadline = Rc::new(Cell::new(Instant::now()));
        let d = deadline.clone();
        engine.on_progress(move |n| {
            (n % 256 == 0 && Instant::now() > d.get()).then(|| Dynamic::from("tempo esgotado"))
        });
        let log = Rc::new(RefCell::new(VecDeque::new()));
        let l = log.clone();
        engine.on_print(move |s| {
            let mut l = l.borrow_mut();
            if l.len() >= MAX_LOG {
                l.pop_front();
            }
            l.push_back(s.chars().take(300).collect());
        });
        engine.on_debug(|_, _, _| {});
        widgets(&mut engine);
        Self {
            engine, ast: None, deadline, log, text: String::new(), error: None,
            vars: Map::new(), seen: None,
        }
    }
}

impl Script {
    /// Lê de novo se o arquivo mudou, em qualquer editor. Devolve se houve mudança.
    pub fn reload(&mut self) -> bool {
        let Some(path) = path() else { return false };
        let meta = std::fs::metadata(&path).ok();
        let time = meta.as_ref().and_then(|m| m.modified().ok());
        if time == self.seen {
            return false;
        }
        self.seen = time;
        let text = match meta {
            Some(m) if m.len() > MAX_SOURCE => {
                self.error = Some("o arquivo passa de 512 KB".into());
                return true;
            }
            Some(_) => std::fs::read_to_string(&path).unwrap_or_default(),
            None => String::new(),
        };
        self.set_text(text);
        true
    }

    /// Com erro, o último código que funcionou continua valendo.
    pub fn set_text(&mut self, text: String) {
        match self.engine.compile(&text) {
            Ok(ast) => (self.ast, self.error) = (Some(ast), None),
            Err(e) => self.error = Some(e.to_string()),
        }
        self.text = text;
    }

    pub fn save(&mut self, text: String) -> anyhow::Result<()> {
        let path = malha_core::config::write_private("interface.rhai", text.as_bytes())?;
        self.seen = std::fs::metadata(path)?.modified().ok();
        self.set_text(text);
        Ok(())
    }

    pub fn log(&self) -> Vec<String> {
        self.log.borrow().iter().cloned().collect()
    }

    pub fn has(&self, name: &str, args: usize) -> bool {
        self.ast.as_ref()
            .is_some_and(|a| a.iter_functions().any(|f| f.name == name && f.params.len() == args))
    }

    fn call(&self, name: &str, args: Vec<Dynamic>) -> Result<Dynamic, String> {
        let Some(ast) = self.ast.as_ref().filter(|_| self.has(name, args.len())) else {
            return Ok(Dynamic::UNIT);
        };
        self.deadline.set(Instant::now() + BUDGET);
        let options = CallFnOptions::new().eval_ast(true);
        self.engine
            .call_fn_with_options(options, &mut Scope::new(), ast, name, args)
            .map_err(|e: Box<EvalAltResult>| format!("{name}: {e}"))
    }

    /// `aparencia(app, tema)`: tema calculado a cada instante.
    pub fn look(&self, app: &Map, base: &Look) -> Result<Option<Look>, String> {
        if !self.has("aparencia", 2) {
            return Ok(None);
        }
        let theme = rhai::serde::to_dynamic(base).map_err(|e| e.to_string())?;
        let r = self.call("aparencia", vec![app.clone().into(), theme])?;
        if r.is_unit() {
            return Ok(None);
        }
        let mut look: Look =
            rhai::serde::from_dynamic(&r).map_err(|e| format!("aparencia: {e}"))?;
        look.clamp();
        Ok(Some(look))
    }

    /// `janela(app)`: as peças da janela, ou nada para manter a original.
    pub fn window(&self, app: &Map) -> Result<Option<Array>, String> {
        let r = self.call("janela", vec![app.clone().into()])?;
        if r.is_unit() {
            return Ok(None);
        }
        if r.is_map() {
            return Ok(Some(vec![r]));
        }
        r.into_array().map(Some).map_err(|t| format!("janela: esperava uma lista, veio {t}"))
    }

    /// `evento(app, nome, dados)`.
    pub fn event(&self, app: &Map, name: &str, data: Map) -> Result<Vec<Action>, String> {
        let args = vec![app.clone().into(), name.to_string().into(), data.into()];
        Ok(actions(self.call("evento", args)?))
    }

    /// Um clique: função do script, se existir com esse nome, ou ação pronta.
    pub fn click(&self, app: &Map, click: Dynamic, arg: Dynamic) -> Result<Vec<Action>, String> {
        if let Ok(name) = click.as_immutable_string_ref() {
            if self.has(&name, 2) {
                return Ok(actions(self.call(&name, vec![app.clone().into(), arg])?));
            }
            if self.has(&name, 1) {
                return Ok(actions(self.call(&name, vec![app.clone().into()])?));
            }
            return Ok(vec![Action { name: name.to_string(), value: arg }]);
        }
        Ok(actions(click))
    }
}

#[derive(Debug)]
pub struct Action {
    pub name: String,
    pub value: Dynamic,
}

/// Aceita `"nome"`, `acao("nome", valor)` ou uma lista dos dois.
fn actions(d: Dynamic) -> Vec<Action> {
    if d.is_array() {
        let list = d.into_array().unwrap_or_default();
        return list.into_iter().take(20).filter(|d| !d.is_array()).flat_map(actions).collect();
    }
    if let Some(mut m) = d.clone().try_cast::<Map>() {
        let Some(name) = m.remove("acao") else { return vec![] };
        let value = m.remove("valor").unwrap_or(Dynamic::UNIT);
        return vec![Action { name: name.to_string(), value }];
    }
    d.into_string().map(|name| vec![Action { name, value: Dynamic::UNIT }]).unwrap_or_default()
}

// ---- leitura das propriedades de uma peça

pub fn text(m: &Map, k: &str) -> Option<String> {
    m.get(k).filter(|v| !v.is_unit()).map(|v| v.to_string())
}

pub fn number(m: &Map, k: &str) -> Option<f32> {
    let v = m.get(k)?;
    let n = v.as_float().ok().or_else(|| v.as_int().ok().map(|i| i as f64))? as f32;
    n.is_finite().then(|| n.clamp(-4000., 4000.))
}

pub fn flag(m: &Map, k: &str) -> bool {
    m.get(k).and_then(|v| v.as_bool().ok()).unwrap_or(false)
}

pub fn map<const N: usize>(items: [(&str, Dynamic); N]) -> Map {
    items.into_iter().map(|(k, v)| (k.into(), v)).collect()
}

fn channel(l: Option<Link>) -> &'static str {
    match l {
        Some(Link::Direct) => "direto",
        Some(Link::Relay) => "relay",
        None => "",
    }
}

/// O que os scripts enxergam: nada de chaves nem senhas.
pub fn app_data(config: &Config, s: &State, starting: bool, vars: &Map) -> Map {
    let me = config.my_id();
    let peer = |id: &str| s.peers.iter().find(|p| p.id == id);
    let mut nets = Array::new();
    for n in &config.networks {
        let tag = tag_of(n);
        let owner = config.policy(&tag).map(|p| p.owner).unwrap_or_default();
        let mut members: Vec<_> = n.members.iter()
            .map(|x| (x, peer(&x.id).filter(|v| v.networks.contains(&tag))))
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
            ("dono", (!owner.is_empty() && owner == me).into()),
            ("membros", members.into()),
            ("id", tag.into()),
        ]).into());
    }
    for n in s.servers.iter().flat_map(|h| &h.snapshot.networks) {
        let tag = tag_of_secret(&n.secret);
        let members: Array = n.members.iter().filter(|x| x.id != me)
            .map(|x| (x, peer(&x.id).filter(|v| v.networks.contains(&tag))))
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
        ("nome", config.name.clone().into()),
        ("ip", s.ip.clone().into()),
        ("radmin_ip", s.radmin.as_ref().map(|r| r.ip.clone()).unwrap_or_default().into()),
        ("idioma", if config.english { "en" } else { "pt" }.into()),
        ("ligada", s.power.into()),
        ("online", (s.power && s.online).into()),
        ("iniciando", starting.into()),
        ("escudo", config.shield.into()),
        ("hora", clock.into()),
        ("vars", vars.clone().into()),
        ("redes", nets.into()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(s: &str) -> Script {
        let mut x = Script::default();
        x.set_text(s.into());
        assert_eq!(x.error, None, "{s}");
        x
    }

    #[test]
    fn examples_run() {
        let mut app = Map::new();
        for k in ["nome", "ip", "radmin_ip", "idioma"] {
            app.insert(k.into(), "x".into());
        }
        for k in ["ligada", "online", "iniciando"] {
            app.insert(k.into(), true.into());
        }
        app.insert("redes".into(), {
            let member = rhai::Engine::new().eval::<Dynamic>(
                r#"#{id:"a",nome:"b",ip:"1",online:true,ping:12,canal:"direto",dono:true,recebido:1,enviado:2}"#,
            ).unwrap();
            let mut n = Map::new();
            for k in ["id", "nome", "tipo"] {
                n.insert(k.into(), "r".into());
            }
            n.insert("ativa".into(), true.into());
            n.insert("dono".into(), false.into());
            n.insert("membros".into(), vec![member].into());
            Dynamic::from(vec![Dynamic::from(n)])
        });
        app.insert("vars".into(), Map::new().into());
        let clock = Engine::new().eval::<Dynamic>("#{h: 21, m: 5, s: 30}").unwrap();
        app.insert("hora".into(), clock);
        for (name, _, code) in EXAMPLES {
            let s = script(code);
            let look = s.look(&app, &Look::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
            let window = s.window(&app).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(look.is_some() || window.is_some(), "{name}");
            s.event(&app, "membro_entrou", Map::new()).unwrap();
        }
    }

    #[test]
    fn it_is_contained() {
        let app = Map::new();
        for bad in [
            "fn janela(a) { loop {} }",
            "fn janela(a) { janela(a) }",
            "fn janela(a) { let s = \"x\"; loop { s += s; } }",
            "fn janela(a) { let l = []; loop { l.push(l); } }",
            "fn janela(a) { let l = []; loop { l = [l]; } }",
            "fn janela(a) { let l = []; loop { l.push(l.len().to_string() + `${l}`); } }",
        ] {
            let start = Instant::now();
            assert!(script(bad).window(&app).is_err(), "{bad}");
            assert!(start.elapsed() < Duration::from_secs(2), "{bad}");
        }
        for forbidden in ["eval(\"1\")", "sleep(9)", "sleep(9.0)"] {
            let start = Instant::now();
            let mut s = Script::default();
            s.set_text(format!("fn janela(a) {{ {forbidden} }}"));
            assert!(s.error.is_some() || s.window(&app).is_err(), "{forbidden}");
            assert!(start.elapsed() < Duration::from_secs(1), "{forbidden}");
        }
        for missing in ["import \"/etc/passwd\" as x;", "open_file(\"/etc/passwd\")"] {
            let mut s = Script::default();
            s.set_text(format!("fn janela(a) {{ {missing} }}"));
            assert!(s.error.is_some() || s.window(&app).is_err(), "{missing}");
        }
    }

    #[test]
    fn a_broken_edit_keeps_the_last_good_code() {
        let mut s = script("fn janela(a) { [texto(\"oi\") + #{cor: \"#fff\"}] }");
        s.set_text("fn janela(a) { [".into());
        assert!(s.error.is_some());
        let w = s.window(&Map::new()).unwrap().unwrap();
        let m = w[0].clone().cast::<Map>();
        assert_eq!((text(&m, "tipo").unwrap(), text(&m, "valor").unwrap()), ("texto".into(), "oi".into()));
    }

    #[test]
    fn clicks_call_functions_or_name_actions() {
        let s = script("fn soma(a, n) { acao(\"guardar\", #{n: n + 1}) }");
        let a = s.click(&Map::new(), "soma".into(), Dynamic::from(2_i64)).unwrap();
        assert_eq!(a[0].name, "guardar");
        assert_eq!(a[0].value.clone().cast::<Map>()["n"].as_int().unwrap(), 3);
        assert_eq!(s.click(&Map::new(), "ligar".into(), Dynamic::UNIT).unwrap()[0].name, "ligar");
    }
}
