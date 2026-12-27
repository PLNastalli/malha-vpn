//! Configuração do usuário. Pertence à interface; o motor só a recebe por IPC.

use std::{fs, io::Write, path::PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{hub::ServerCfg, look::Look, policy::Signed};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub ip: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Network {
    pub name: String,
    pub secret: String,
    pub enabled: bool,
    #[serde(default)]
    pub members: Vec<Member>,
    /// Regras assinadas pelo dono, se a rede tiver um.
    #[serde(default)]
    pub policy: Option<Signed>,
}

static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// No celular é o aplicativo que diz qual é a pasta dele.
pub fn set_dir(dir: PathBuf) {
    let _ = DIR.set(dir);
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedServer {
    pub name: String,
    pub enabled: bool,
    pub cfg: ServerCfg,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub key: String,
    pub name: String,
    pub power: bool,
    pub networks: Vec<Network>,
    /// Tema de versões antigas; só serve para migrar.
    #[serde(skip_serializing)]
    pub light: bool,
    #[serde(deserialize_with = "look_or_default")]
    pub look: Look,
    pub english: bool,
    pub firewall: bool,
    pub shield: bool,
    /// Usa a interface descrita em `interface.rhai`.
    pub script: bool,
    /// Servidores próprios em uso e guardados.
    pub servers: Vec<SavedServer>,
    /// Só usa os servidores acima: sem relays, DNS nem DHT públicos.
    pub independent: bool,
    /// Hospeda um servidor neste computador enquanto a Malha estiver aberta.
    pub host: bool,
    pub notifications: bool,
    /// Modo Radmin: desligado até a primeira rede desse tipo.
    pub radmin: bool,
    /// Só relay nas redes Radmin; o normal é P2P direto quando dá.
    pub radmin_relay: bool,
    pub radmin_identity: Option<String>,
}

/// Um tema estragado não pode impedir a abertura: a chave do dispositivo está aqui.
fn look_or_default<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Look, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

impl Default for Config {
    fn default() -> Self {
        let mut key = [0; 32];
        getrandom::fill(&mut key).expect("gerador aleatório do sistema");
        Self {
            key: blake3::Hash::from_bytes(key).to_hex().to_string(),
            name: ["COMPUTERNAME", "HOSTNAME", "USER"]
                .iter()
                .find_map(|v| std::env::var(v).ok())
                .unwrap_or_else(|| "Meu computador".into()),
            power: true,
            networks: vec![],
            light: false,
            look: Look::default(),
            english: false,
            firewall: false,
            shield: false,
            script: false,
            servers: vec![],
            independent: false,
            host: false,
            notifications: true,
            radmin: false,
            radmin_relay: false,
            radmin_identity: None,
        }
    }
}

impl Config {
    /// `MALHA_DIR` permite perfis separados (testes, várias instâncias).
    pub fn dir() -> Result<PathBuf> {
        if let Some(d) = DIR.get() {
            return Ok(d.clone());
        }
        if let Some(d) = std::env::var_os("MALHA_DIR") {
            return Ok(d.into());
        }
        let dirs = directories::ProjectDirs::from("", "", "malha").context("pasta do usuário")?;
        Ok(dirs.config_dir().to_path_buf())
    }

    pub fn load() -> Result<Self> {
        let path = Self::dir()?.join("config.json");
        match fs::read(&path) {
            Ok(b) => {
                let mut c: Self = serde_json::from_slice(&b)
                    .with_context(|| format!("configuração inválida em {}", path.display()))?;
                if std::mem::take(&mut c.light) {
                    c.look.preset(1);
                }
                c.look.clamp();
                Ok(c)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let c = Self::default();
                c.save()?;
                Ok(c)
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self) -> Result<()> {
        write_private("config.json", &serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
}

/// Grava de forma atômica um arquivo que só o usuário pode ler.
pub fn write_private(name: &str, data: &[u8]) -> Result<PathBuf> {
    let dir = Config::dir()?;
    fs::create_dir_all(&dir)?;
    let (path, tmp) = (dir.join(name), dir.join(format!("{name}.tmp")));
    let _ = fs::remove_file(&tmp);
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(&tmp, &path)?;
    Ok(path)
}
