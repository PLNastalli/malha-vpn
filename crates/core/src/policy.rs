//! Regras de uma rede P2P, assinadas pelo dono (quem a criou).
//!
//! Cada membro fixa o primeiro dono que conhece e só aceita versões mais novas
//! assinadas por ele. Todos aplicam as regras; não há servidor.

use anyhow::{Result, ensure};
use iroh::{EndpointId, SecretKey, Signature};
use serde::{Deserialize, Serialize};

pub const MAX_LISTED: usize = 512;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Policy {
    /// Impede aplicar as regras de uma rede em outra.
    pub network: String,
    pub owner: String,
    pub seq: u64,
    /// Só entram os dispositivos em `allowed`.
    pub closed: bool,
    pub deleted: bool,
    pub allowed: Vec<String>,
    pub banned: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Signed {
    body: String,
    sig: String,
}

fn message(body: &str) -> Vec<u8> {
    [b"malha 2026 network policy\0", body.as_bytes()].concat()
}

impl Policy {
    pub fn new(network: String, key: &SecretKey) -> Self {
        Self { network, owner: key.public().to_string(), seq: 1, ..Default::default() }
    }

    pub fn permits(&self, id: &str) -> bool {
        !self.deleted
            && (id == self.owner
                || !self.banned.iter().any(|b| b == id)
                    && (!self.closed || self.allowed.iter().any(|a| a == id)))
    }

    pub fn sign(&self, key: &SecretKey) -> Result<Signed> {
        ensure!(
            self.allowed.len() <= MAX_LISTED && self.banned.len() <= MAX_LISTED,
            "listas de membros grandes demais"
        );
        let body = serde_json::to_string(self)?;
        let sig = key.sign(&message(&body)).to_bytes();
        let sig = sig.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Signed { body, sig })
    }
}

impl Signed {
    /// Confere a assinatura e a rede. Só então o conteúdo é confiável.
    pub fn open(&self, network: &str) -> Option<Policy> {
        let p: Policy = serde_json::from_str(&self.body).ok()?;
        if p.network != network || !self.sig.is_ascii() || self.sig.len() != 128 {
            return None;
        }
        let mut sig = [0; 64];
        for (i, b) in sig.iter_mut().enumerate() {
            *b = u8::from_str_radix(&self.sig[i * 2..i * 2 + 2], 16).ok()?;
        }
        let owner: EndpointId = p.owner.parse().ok()?;
        owner.verify(&message(&self.body), &Signature::from_bytes(&sig)).ok()?;
        Some(p)
    }
}

/// `new` substitui `old`? O dono fica fixo e a sequência só cresce.
pub fn supersedes(old: Option<&Policy>, new: &Policy) -> bool {
    old.is_none_or(|o| o.owner == new.owner && new.seq > o.seq)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owner_can_change_rules() {
        let (owner, other) = (SecretKey::from_bytes(&[1; 32]), SecretKey::from_bytes(&[2; 32]));
        let mut p = Policy::new("rede".into(), &owner);
        let first = p.sign(&owner).unwrap();
        assert_eq!(first.open("rede"), Some(p.clone()));
        assert_eq!(first.open("outra"), None);
        // Assinada por outra pessoa em nome do dono.
        assert_eq!(p.sign(&other).unwrap().open("rede"), None);
        let mut tampered = first.clone();
        tampered.body = tampered.body.replace("\"closed\":false", "\"closed\":true");
        assert_eq!(tampered.open("rede"), None);

        let old = p.clone();
        assert!(!supersedes(Some(&old), &p));
        p.seq += 1;
        assert!(supersedes(Some(&old), &p));
        // Outro "dono" com sequência maior não toma a rede.
        let mut usurper = Policy::new("rede".into(), &other);
        usurper.seq = 99;
        assert!(!supersedes(Some(&old), &usurper));
    }

    #[test]
    fn rules() {
        let owner = SecretKey::from_bytes(&[1; 32]);
        let mut p = Policy::new("r".into(), &owner);
        p.banned = vec!["mau".into(), p.owner.clone()];
        assert!(p.permits("a") && !p.permits("mau") && p.permits(&p.owner));
        p.closed = true;
        p.allowed = vec!["a".into(), "mau".into()];
        assert!(p.permits("a") && !p.permits("b") && !p.permits("mau"));
        p.deleted = true;
        assert!(!p.permits("a"));
    }
}
