//! Mensagens entre a interface e o motor: JSON com prefixo de tamanho.

use std::{collections::HashMap, net::Ipv4Addr};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    hub::{Reply, Request, ServerCfg, ServerView},
    policy::Signed,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct NetCfg {
    pub secret: String,
    pub members: Vec<String>,
    pub policy: Option<Signed>,
    /// Presente nas redes de um servidor, que decide quem entra e os IPs.
    #[serde(default)]
    pub book: Option<Book>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Book {
    pub ip: Ipv4Addr,
    pub prefix: u8,
    /// Identidade e IP dos outros membros autorizados.
    pub members: HashMap<String, Ipv4Addr>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ToEngine {
    /// Primeira mensagem. `tun: false` roda sem adaptador (testes de interface).
    Setup { key: String, tun: bool },
    Power(bool),
    Name(String),
    /// Somente as redes ativadas.
    Networks(Vec<NetCfg>),
    Firewall(bool),
    /// Só deixa entrar resposta ao que este dispositivo começou.
    Shield(bool),
    Chat { target: ChatTarget, text: String },
    /// Modo Radmin. Sem identidade, registra uma nova no serviço deles.
    /// `relay` proíbe canais P2P diretos entre os membros.
    Radmin { enabled: bool, relay: bool, identity: Option<String> },
    RadminNet { id: u64, request: RadminRequest },
    /// Celular: descritor do adaptador aberto pelo sistema, que passa a ser nosso.
    Tun(Option<i32>),
    /// Celular: trocou de Wi-Fi para dados, ou voltou da suspensão.
    NetworkChange,
    /// Servidores próprios em uso.
    Servers(Vec<ServerCfg>),
    /// Pedido a um servidor em uso.
    Hub { id: u64, server: String, request: Request },
    /// Pedido avulso a um servidor que ainda não está em uso (convites).
    HubOnce { id: u64, server: ServerCfg, request: Request },
    /// Não usa relays, DNS nem DHT públicos; só o que os servidores oferecem.
    Independent(bool),
}

#[derive(Clone, Serialize, Deserialize)]
pub enum RadminRequest {
    Join { name: String, password: String },
    Create { name: String, password: String },
    Leave(String),
    Delete(String),
    Kick { network: String, member: String },
}

// Escrito à mão para a senha nunca aparecer em registros.
impl std::fmt::Debug for RadminRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RadminRequest(..)")
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct RadminState {
    pub ip: String,
    pub online: bool,
    pub error: Option<String>,
    pub networks: Vec<RadminNet>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RadminNet {
    pub id: String,
    pub name: String,
    pub admin: bool,
    /// Aguardando aprovação do administrador.
    pub pending: bool,
    pub members: Vec<RadminMember>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RadminMember {
    pub id: String,
    pub name: String,
    pub ip: String,
    pub online: bool,
    pub admin: bool,
    /// Presente quando há um canal pronto para tráfego.
    pub link: Option<Link>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum ChatTarget {
    Network(String),
    Peer(String),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Link {
    Direct,
    Relay,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PeerView {
    pub id: String,
    pub name: String,
    pub ip: String,
    pub networks: Vec<String>,
    pub link: Link,
    pub rtt_ms: u32,
    pub rx: u64,
    pub tx: u64,
    /// Pacotes perdidos, em porcentagem.
    #[serde(default)]
    pub loss: f32,
    /// Outro membro já usa o mesmo IP virtual.
    pub conflict: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct State {
    pub id: String,
    pub ip: String,
    pub power: bool,
    /// Alcançou a infraestrutura de conexão (relay).
    pub online: bool,
    pub error: Option<String>,
    pub peers: Vec<PeerView>,
    /// Regras em vigor, por identificador de rede.
    pub policies: Vec<(String, Signed)>,
    pub radmin: Option<RadminState>,
    #[serde(default)]
    pub servers: Vec<ServerView>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ToUi {
    /// Celular: o sistema precisa abrir o adaptador com estes IPs e devolvê-lo em `Tun`.
    OpenTun(Vec<(Ipv4Addr, u8)>),
    HubReply { id: u64, reply: Reply },
    State(State),
    Chat { target: ChatTarget, from: String, name: String, text: String },
    /// Identidade recém-registrada, para a interface guardar.
    RadminIdentity(String),
    RadminResult { id: u64, message: String, error: bool },
}

pub const MAX_FRAME: usize = 32 << 20;

pub async fn send<T: Serialize>(w: &mut (impl AsyncWrite + Unpin), m: &T) -> Result<()> {
    let b = serde_json::to_vec(m)?;
    ensure!(b.len() <= MAX_FRAME, "mensagem grande demais");
    w.write_all(&(b.len() as u32).to_be_bytes()).await?;
    w.write_all(&b).await?;
    w.flush().await?;
    Ok(())
}

pub async fn recv<T: DeserializeOwned>(r: &mut (impl AsyncRead + Unpin), max: usize) -> Result<T> {
    let n = r.read_u32().await? as usize;
    ensure!(n <= max, "mensagem grande demais");
    let mut b = vec![0; n];
    r.read_exact(&mut b).await?;
    Ok(serde_json::from_slice(&b)?)
}

pub fn auth(token: &[u8], side: &str) -> [u8; 32] {
    let key = blake3::derive_key("malha 2026 ipc token", token);
    *blake3::keyed_hash(&key, side.as_bytes()).as_bytes()
}

/// Autenticação mútua: cada lado prova que leu o arquivo do token.
pub async fn handshake<S>(s: &mut S, token: &[u8], me: &str, other: &str) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    s.write_all(&auth(token, me)).await?;
    s.flush().await?;
    let mut got = [0; 32];
    s.read_exact(&mut got).await?;
    // blake3::Hash compara em tempo constante.
    ensure!(
        blake3::Hash::from_bytes(got) == blake3::Hash::from_bytes(auth(token, other)),
        "token de IPC inválido"
    );
    Ok(())
}
