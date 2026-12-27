//! Núcleo da Malha: redes privadas ponto a ponto sem servidor central.

pub mod config;
pub mod daemon;
pub mod discovery;
pub mod engine;
pub mod frag;
pub mod gate;
pub mod hub;
pub mod ipc;
pub mod look;
pub mod net;
pub mod pace;
pub mod policy;
pub mod profile;
pub mod queue;
pub mod radmin;
pub mod shield;
pub mod tun;

pub use iroh::{EndpointId, SecretKey};

/// Chave do dispositivo a partir do texto guardado na configuração.
pub fn secret_key(hex: &str) -> anyhow::Result<SecretKey> {
    Ok(SecretKey::from_bytes(blake3::Hash::from_hex(hex)?.as_bytes()))
}
