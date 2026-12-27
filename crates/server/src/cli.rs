//! Linha de comando. O aplicativo também a usa, em `malha servidor ...`.

use std::{
    ffi::OsString,
    io::Read,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand, ValueEnum};
use iroh::{Endpoint, RelayMode, endpoint::presets};
use malha_core::hub::{
    Hub, InviteSpec, MemberAction, NetworkView, Reply, Request, Role, ServerCfg, Settings,
    Token, UserAction,
};
use crate::{Data, Server, service};

/// Servidor da Malha VPN: redes, membros, convites e relay na sua máquina.
#[derive(Parser)]
#[command(name = "malha-server", version)]
struct Cli {
    /// Pasta com os dados e as chaves.
    #[arg(long, global = true, env = "MALHA_SERVER_DADOS", default_value = "malha-server")]
    dados: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Roda o servidor até receber Ctrl+C.
    Run {
        /// Para também quando a entrada fechar (quem abriu o programa saiu).
        #[arg(long)]
        com_pai: bool,
    },
    /// Mostra ou muda as configurações (portas e relay valem ao reiniciar).
    Config(Config),
    /// Dá poderes de administrador a um dispositivo, pelo ID em Ajuda > Sobre.
    Admin { id: String },
    /// Estado do servidor ligado.
    Status,
    Usuarios,
    /// admin, sem-admin, banir, perdoar ou remover.
    Usuario { acao: Acao, id: String },
    #[command(subcommand)]
    Rede(Rede),
    #[command(subcommand)]
    Convite(Convite),
    /// Histórico do que os administradores fizeram.
    Eventos,
    /// Grava uma cópia das redes, membros e convites. Guarde em lugar seguro.
    Exportar { arquivo: PathBuf },
    Importar { arquivo: PathBuf },
    /// Lê da entrada a senha para entrar sem convite; vazia, tira a senha.
    Senha,
    Reiniciar,
    /// Instala, ou tira, o serviço que inicia com o sistema.
    Servico { acao: Servico },
    /// Confere se o servidor desta máquina responde (para o Docker).
    Saude,
}

#[derive(Clone, Copy, ValueEnum)]
enum Servico { Instalar, Remover }

#[derive(Clone, Copy, ValueEnum)]
enum Acao { Admin, SemAdmin, Banir, Perdoar, Remover }

#[derive(Clone, Copy, ValueEnum)]
enum Papel { Membro, Admin, Dono }

impl From<Papel> for Role {
    fn from(p: Papel) -> Self {
        match p { Papel::Membro => Role::Member, Papel::Admin => Role::Admin, Papel::Dono => Role::Owner }
    }
}

#[derive(Args)]
struct Config {
    #[arg(long)]
    nome: Option<String>,
    #[arg(long)]
    descricao: Option<String>,
    /// Endereço público, `host` ou `host:porta`. Pode repetir.
    #[arg(long)]
    endereco: Vec<String>,
    #[arg(long)]
    publico: Option<bool>,
    /// Só administradores do servidor criam redes.
    #[arg(long)]
    so_admins_criam: Option<bool>,
    /// URL pública do relay, se houver um proxy com HTTPS na frente.
    #[arg(long)]
    relay_url: Option<String>,
    /// Início dos links web, como https://vpn.exemplo.com
    #[arg(long)]
    web_url: Option<String>,
    #[arg(long)]
    porta: Option<u16>,
    #[arg(long)]
    porta_relay: Option<u16>,
    #[arg(long)]
    porta_web: Option<u16>,
    /// Para servidor sem porta aberta (CGNAT): URL de um relay, `publico` ou `nenhum`.
    #[arg(long)]
    relay_apoio: Option<String>,
    #[arg(long)]
    max_usuarios: Option<u32>,
    #[arg(long)]
    max_redes: Option<u32>,
    /// Limite do relay por membro, em KB/s; 0 não limita.
    #[arg(long)]
    limite_relay: Option<u32>,
    /// O relay atende qualquer um, para apoiar outro servidor sem porta aberta.
    #[arg(long)]
    relay_aberto: Option<bool>,
}

#[derive(Subcommand)]
enum Rede {
    Listar,
    Criar {
        nome: String,
        #[arg(long, default_value = "")]
        descricao: String,
        /// Faixa de IPs, como 10.50.0.0/24. Sem ela, o servidor escolhe.
        #[arg(long)]
        faixa: Option<String>,
    },
    Excluir { rede: String },
    /// expulsar, banir, perdoar, suspender ou liberar.
    Membro { rede: String, acao: Moderar, id: String },
    Papel { rede: String, id: String, papel: Papel },
    Ip { rede: String, id: String, ip: Ipv4Addr },
    Banidos { rede: String },
    /// Quem espera aprovação.
    Pedidos { rede: String },
    Aprovar { rede: String, id: String },
    Recusar { rede: String, id: String },
}

#[derive(Clone, Copy, ValueEnum)]
enum Moderar { Expulsar, Banir, Perdoar, Suspender, Liberar }

#[derive(Subcommand)]
enum Convite {
    Criar {
        rede: String,
        /// Validade: 30m, 12h, 7d. Sem ela, não expira.
        #[arg(long)]
        validade: Option<String>,
        #[arg(long)]
        usos: Option<u32>,
        /// Lê da entrada uma senha para o convite.
        #[arg(long)]
        senha: bool,
        /// Um administrador precisa aprovar cada entrada.
        #[arg(long)]
        aprovar: bool,
        #[arg(long, value_enum, default_value = "membro")]
        papel: Papel,
    },
    Listar { rede: String },
    /// Sem o convite, revoga todos da rede.
    Revogar { rede: String, convite: Option<String> },
}

/// `30m`, `12h` ou `7d` em segundos.
pub fn duration(s: &str) -> Result<u64> {
    let (n, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).context("use 30m, 12h ou 7d")?);
    let mult = match unit { "m" => 60, "h" => 3600, "d" => 86400, _ => bail!("use 30m, 12h ou 7d") };
    n.parse::<u64>()?.checked_mul(mult).filter(|v| *v > 0).context("validade inválida")
}

fn subnet(s: &str) -> Result<(Ipv4Addr, u8)> {
    let (ip, p) = s.split_once('/').context("use o formato 10.50.0.0/24")?;
    Ok((ip.parse()?, p.parse()?))
}

fn read_password() -> Result<Option<String>> {
    eprintln!("Digite a senha e Enter:");
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    Ok(Some(s.trim_end_matches(['\r', '\n']).to_string()).filter(|s| !s.is_empty()))
}

pub fn main(args: impl IntoIterator<Item = OsString>) -> Result<()> {
    let cli = Cli::parse_from(args);
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(dispatch(cli))
}

async fn dispatch(cli: Cli) -> Result<()> {
    malha_core::daemon::init_log();
    let dir = cli.dados;
    match cli.cmd {
        Cmd::Run { com_pai } => run(&dir, com_pai).await,
        Cmd::Config(c) => config(&dir, c).await,
        Cmd::Admin { id } => {
            ensure!(!running(&dir).await, "pare o servidor antes, ou use: usuario admin <id>");
            crate::add_admin(&dir, &id, "administrador")?;
            println!("pronto");
            Ok(())
        }
        Cmd::Servico { acao: Servico::Instalar } => service::install(),
        Cmd::Servico { acao: Servico::Remover } => service::uninstall(),
        cmd => remote(&dir, cmd).await,
    }
}

async fn run(dir: &Path, com_pai: bool) -> Result<()> {
    let (gone, mut parent) = tokio::sync::oneshot::channel::<()>();
    // Uma thread comum: a leitura bloqueada não pode segurar o encerramento.
    std::thread::spawn(move || {
        if com_pai {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            drop(gone);
        } else {
            std::mem::forget(gone);
        }
    });
    loop {
        let s = Server::start(dir).await?;
        let i = s.info();
        println!("{} no ar\n  identidade: {}\n  endereços:  {}\n  relay:      {}",
            i.name, i.id, i.addrs.join(", "), i.relay.as_deref().unwrap_or("desligado"));
        let again = tokio::select! {
            _ = s.restart_requested() => true,
            _ = quit() => false,
            _ = &mut parent => false,
        };
        s.stop().await;
        if !again {
            return Ok(());
        }
    }
}

async fn quit() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut t) = signal(SignalKind::terminate()) {
            tokio::select! { _ = t.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

struct Client {
    hub: Hub,
    _ep: Endpoint,
}

impl Client {
    async fn open(dir: &Path) -> Result<Self> {
        ensure!(dir.join("estado.json").exists(), "não há servidor em {}", dir.display());
        let data = Data(dir.to_path_buf());
        let settings: Settings = serde_json::from_slice::<crate::state::State>(
            &std::fs::read(dir.join("estado.json"))?)?.settings;
        let ep = Endpoint::builder(presets::Minimal).secret_key(data.admin_key()?)
            .relay_mode(RelayMode::Disabled).bind().await?;
        let cfg = ServerCfg {
            id: data.server_key()?.public().to_string(),
            addrs: vec![format!("127.0.0.1:{}", settings.port)],
            ..Default::default()
        };
        let hub = Hub::start(ep.clone(), cfg, Default::default(), "linha de comando");
        let mut w = hub.watch();
        let ok = tokio::time::timeout(Duration::from_secs(6), w.wait_for(|v| v.online)).await;
        ensure!(matches!(ok, Ok(Ok(_))), "o servidor não está ligado");
        Ok(Self { hub, _ep: ep })
    }

    async fn ask(&self, r: Request) -> Result<Reply> {
        self.hub.call(r).await
    }

    async fn networks(&self) -> Result<Vec<NetworkView>> {
        match self.ask(Request::Networks).await? {
            Reply::Networks(n) => Ok(n),
            _ => bail!("resposta inesperada"),
        }
    }

    /// Aceita o identificador ou o nome da rede.
    async fn network(&self, key: &str) -> Result<String> {
        let all = self.networks().await?;
        let mut found = all.iter().filter(|n| n.id == key || n.name.eq_ignore_ascii_case(key));
        let n = found.next().context("rede não encontrada")?;
        ensure!(found.next().is_none(), "há mais de uma rede com esse nome: use o identificador");
        Ok(n.id.clone())
    }
}

async fn running(dir: &Path) -> bool {
    dir.join("estado.json").exists() && Client::open(dir).await.is_ok()
}

async fn config(dir: &Path, c: Config) -> Result<()> {
    let apply = |s: &mut Settings| {
        macro_rules! set { ($($from:ident => $to:ident),*) => {$( if let Some(v) = c.$from { s.$to = v; } )*} }
        set!(nome => name, descricao => description, publico => public, so_admins_criam => admins_create,
            porta => port, porta_relay => relay_port, porta_web => web_port,
            max_usuarios => max_users, max_redes => max_networks, limite_relay => relay_kbps, relay_aberto => relay_open);
        if !c.endereco.is_empty() { s.addrs = c.endereco; }
        if c.relay_url.is_some() { s.relay = c.relay_url; }
        if c.web_url.is_some() { s.web = c.web_url; }
        if let Some(r) = c.relay_apoio { s.aux_relay = Some(r).filter(|r| r != "nenhum"); }
    };
    // Com o servidor ligado a mudança passa por ele, que é quem grava.
    let s = match if dir.join("estado.json").exists() { Client::open(dir).await.ok() } else { None } {
        Some(cl) => {
            let Reply::Settings(mut s) = cl.ask(Request::Settings).await? else { bail!("resposta inesperada") };
            apply(&mut s);
            cl.ask(Request::SetSettings(s)).await?;
            let Reply::Settings(s) = cl.ask(Request::Settings).await? else { bail!("resposta inesperada") };
            s
        }
        None => crate::configure(dir, apply)?,
    };
    println!("{}", serde_json::to_string_pretty(&s)?);
    Ok(())
}

async fn remote(dir: &Path, cmd: Cmd) -> Result<()> {
    let c = Client::open(dir).await?;
    let reply = match cmd {
        Cmd::Saude => Reply::Ok,
        Cmd::Status => c.ask(Request::Status).await?,
        Cmd::Usuarios => c.ask(Request::Users).await?,
        Cmd::Usuario { acao, id } => {
            let action = match acao {
                Acao::Admin => UserAction::Admin(true),
                Acao::SemAdmin => UserAction::Admin(false),
                Acao::Banir => UserAction::Ban(true),
                Acao::Perdoar => UserAction::Ban(false),
                Acao::Remover => UserAction::Remove,
            };
            c.ask(Request::User { id, action }).await?
        }
        Cmd::Eventos => c.ask(Request::Events).await?,
        Cmd::Reiniciar => c.ask(Request::Restart).await?,
        Cmd::Senha => c.ask(Request::ServerPassword(read_password()?)).await?,
        Cmd::Exportar { arquivo } => {
            let Reply::Export(s) = c.ask(Request::Export).await? else { bail!("resposta inesperada") };
            crate::write_private(&arquivo, s.as_bytes())?;
            Reply::Ok
        }
        Cmd::Importar { arquivo } => {
            let mut s = String::new();
            std::fs::File::open(&arquivo)?.read_to_string(&mut s)?;
            c.ask(Request::Import(s)).await?
        }
        Cmd::Rede(r) => network(&c, r).await?,
        Cmd::Convite(i) => invite(&c, i).await?,
        Cmd::Run { .. } | Cmd::Config(_) | Cmd::Admin { .. } | Cmd::Servico { .. } => unreachable!(),
    };
    show(reply)
}

async fn network(c: &Client, r: Rede) -> Result<Reply> {
    let act = async |rede: String, id: String, action| {
        c.ask(Request::Member { network: c.network(&rede).await?, id, action }).await
    };
    match r {
        Rede::Listar => c.ask(Request::Networks).await,
        Rede::Criar { nome, descricao, faixa } => {
            let subnet = faixa.as_deref().map(subnet).transpose()?;
            c.ask(Request::Create { name: nome, description: descricao, subnet }).await
        }
        Rede::Excluir { rede } => c.ask(Request::Delete { network: c.network(&rede).await? }).await,
        Rede::Membro { rede, acao, id } => {
            let a = match acao {
                Moderar::Expulsar => MemberAction::Kick,
                Moderar::Banir => MemberAction::Ban,
                Moderar::Perdoar => MemberAction::Unban,
                Moderar::Suspender => MemberAction::Suspend(true),
                Moderar::Liberar => MemberAction::Suspend(false),
            };
            act(rede, id, a).await
        }
        Rede::Papel { rede, id, papel } => act(rede, id, MemberAction::Role(papel.into())).await,
        Rede::Ip { rede, id, ip } => act(rede, id, MemberAction::Ip(ip)).await,
        Rede::Banidos { rede } => c.ask(Request::Bans { network: c.network(&rede).await? }).await,
        Rede::Pedidos { rede } => c.ask(Request::Pending { network: c.network(&rede).await? }).await,
        Rede::Aprovar { rede, id } =>
            c.ask(Request::Decide { network: c.network(&rede).await?, id, accept: true }).await,
        Rede::Recusar { rede, id } =>
            c.ask(Request::Decide { network: c.network(&rede).await?, id, accept: false }).await,
    }
}

async fn invite(c: &Client, i: Convite) -> Result<Reply> {
    match i {
        Convite::Criar { rede, validade, usos, senha, aprovar, papel } => {
            let spec = InviteSpec {
                ttl: validade.as_deref().map(duration).transpose()?,
                max_uses: usos,
                password: if senha { read_password()? } else { None },
                approval: aprovar,
                role: papel.into(),
            };
            let r = c.ask(Request::InviteCreate { network: c.network(&rede).await?, spec }).await?;
            let Reply::Invite { id, token } = &r else { bail!("resposta inesperada") };
            println!("convite {id}\n{}", Token::parse(token)?.link());
            if let Some(w) = &c.hub.view().snapshot.info.web {
                println!("{w}/join/{token}");
            }
            Ok(Reply::Ok)
        }
        Convite::Listar { rede } => c.ask(Request::Invites { network: c.network(&rede).await? }).await,
        Convite::Revogar { rede, convite } =>
            c.ask(Request::InviteRevoke { network: c.network(&rede).await?, invite: convite }).await,
    }
}

fn show(r: Reply) -> Result<()> {
    let json = match &r {
        Reply::Status(x) => serde_json::to_string_pretty(x)?,
        Reply::Users(x) => serde_json::to_string_pretty(x)?,
        Reply::Events(x) => serde_json::to_string_pretty(x)?,
        Reply::Invites(x) => serde_json::to_string_pretty(x)?,
        Reply::Bans(x) => serde_json::to_string_pretty(x)?,
        Reply::Networks(list) => {
            for n in list {
                println!("{}  {}  {}/{}  {} membro(s)", n.id, n.name, n.subnet, n.prefix, n.members.len());
                for m in &n.members {
                    println!("  {}  {}  {:?}  {}{}", m.ip, m.name, m.role,
                        if m.online { "online  " } else { "" }, m.id);
                }
            }
            return Ok(());
        }
        Reply::Network(id) => id.clone(),
        _ => "pronto".into(),
    };
    println!("{json}");
    Ok(())
}

