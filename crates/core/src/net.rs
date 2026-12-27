//! Identidade das redes e endereçamento virtual.

use std::net::Ipv4Addr;

use anyhow::{Result, anyhow, ensure};
use argon2::{Algorithm, Argon2, Params, Version};

pub const SUBNET: Ipv4Addr = Ipv4Addr::new(100, 64, 0, 0);
pub const PREFIX: u8 = 10;
pub const BROADCAST: Ipv4Addr = Ipv4Addr::new(100, 127, 255, 255);
pub const MIN_PASSWORD: usize = 6;
/// Para redes novas: quem adivinha a senha entra, e a tentativa pode ser feita
/// longe daqui, contra o registro na DHT. Entrar em redes antigas aceita 6.
pub const MIN_NEW_PASSWORD: usize = 10;

/// Segredo de uma rede, derivado do nome e da senha.
#[derive(Clone, PartialEq, Eq)]
pub struct NetSecret(pub [u8; 32]);

impl NetSecret {
    /// Derivação lenta de propósito (Argon2id, 64 MiB): encarece adivinhar a senha.
    pub fn derive(name: &str, password: &str) -> Result<Self> {
        let name = name.trim();
        ensure!(!name.is_empty(), "o nome da rede está vazio");
        ensure!(
            password.chars().count() >= MIN_PASSWORD,
            "a senha precisa de pelo menos {MIN_PASSWORD} caracteres"
        );
        let salt = blake3::derive_key("malha 2026 network salt", name.to_lowercase().as_bytes());
        let params = Params::new(64 * 1024, 3, 1, Some(32)).map_err(|e| anyhow!("{e}"))?;
        let mut out = [0; 32];
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(password.as_bytes(), &salt, &mut out)
            .map_err(|e| anyhow!("{e}"))?;
        Ok(Self(out))
    }

    pub fn to_hex(&self) -> String {
        blake3::Hash::from_bytes(self.0).to_hex().to_string()
    }

    pub fn from_hex(s: &str) -> Result<Self> {
        Ok(Self(*blake3::Hash::from_hex(s)?.as_bytes()))
    }

    /// Identificador da rede. Só é revelado a quem já provou conhecer o segredo.
    pub fn tag(&self) -> String {
        let t = blake3::derive_key("malha 2026 network tag", &self.0);
        blake3::Hash::from_bytes(t).to_hex()[..16].to_string()
    }

    pub fn dht_key(&self) -> [u8; 32] {
        blake3::derive_key("malha 2026 dht signing key", &self.0)
    }

    pub fn record_key(&self) -> [u8; 32] {
        blake3::derive_key("malha 2026 dht record key", &self.0)
    }

    /// Prova de conhecimento do segredo, presa a esta conexão TLS e ao papel do lado.
    pub fn proof(&self, session: &[u8; 32], dialer: bool) -> blake3::Hash {
        let key = blake3::derive_key("malha 2026 membership proof", &self.0);
        let mut h = blake3::Hasher::new_keyed(&key);
        h.update(&[dialer as u8]);
        h.update(session);
        h.finalize()
    }
}

/// IP virtual estável, calculado a partir da chave pública do dispositivo.
pub fn ip_for(id: &[u8; 32]) -> Ipv4Addr {
    let h = blake3::derive_key("malha 2026 virtual ip", id);
    let n = u32::from_le_bytes([h[0], h[1], h[2], h[3]]);
    let host = 1 + n % ((1 << (32 - PREFIX as u32)) - 2);
    Ipv4Addr::from(u32::from(SUBNET) | host)
}

/// (origem, destino) de um pacote IPv4.
pub fn ipv4_addrs(p: &[u8]) -> Option<(Ipv4Addr, Ipv4Addr)> {
    if p.len() < 20 || p[0] >> 4 != 4 {
        return None;
    }
    let at = |i: usize| Ipv4Addr::new(p[i], p[i + 1], p[i + 2], p[i + 3]);
    Some((at(12), at(16)))
}

pub fn is_flood(ip: Ipv4Addr) -> bool {
    ip == BROADCAST || ip.is_broadcast() || ip.is_multicast()
}

/// Faixa de uma rede: primeiro e último endereço.
pub fn range(ip: Ipv4Addr, prefix: u8) -> (u32, u32) {
    let mask = u32::MAX.checked_shl(32 - prefix.min(32) as u32).unwrap_or(0);
    (u32::from(ip) & mask, u32::from(ip) | !mask)
}

pub fn overlap(a: (Ipv4Addr, u8), b: (Ipv4Addr, u8)) -> bool {
    let (a, b) = (range(a.0, a.1), range(b.0, b.1));
    a.0 <= b.1 && b.0 <= a.1
}

/// Só faixas privadas: uma faixa pública tiraria sites do ar para os membros, ou
/// deixaria um servidor mal-intencionado desviar a internet deles.
pub fn valid_subnet(ip: Ipv4Addr, prefix: u8) -> bool {
    let inside = |b: [u8; 4], p: u8| {
        let (b, n) = (range(b.into(), p), range(ip, prefix));
        n.0 >= b.0 && n.1 <= b.1
    };
    (8..=29).contains(&prefix)
        && (inside([10, 0, 0, 0], 8) || inside([172, 16, 0, 0], 12) || inside([192, 168, 0, 0], 16))
}

/// Troca a origem de um pacote IPv4 e acerta as somas de verificação.
pub fn rewrite_src(p: &[u8], new: Ipv4Addr) -> Vec<u8> {
    let mut p = p.to_vec();
    if p.len() < 20 {
        return p;
    }
    let (old, new) = ([p[12], p[13], p[14], p[15]], new.octets());
    // RFC 1624: ajusta a soma só pela diferença.
    let fix = |sum: [u8; 2]| -> [u8; 2] {
        let mut s = !u16::from_be_bytes(sum) as u32;
        for i in [0, 2] {
            s += !u16::from_be_bytes([old[i], old[i + 1]]) as u32;
            s += u16::from_be_bytes([new[i], new[i + 1]]) as u32;
        }
        while s >> 16 != 0 {
            s = (s & 0xffff) + (s >> 16);
        }
        (!(s as u16)).to_be_bytes()
    };
    let sum = fix([p[10], p[11]]);
    p[10..12].copy_from_slice(&sum);
    p[12..16].copy_from_slice(&new);
    let at = (p[0] & 15) as usize * 4;
    // Só o primeiro fragmento traz o cabeçalho; em UDP, soma zero é "sem soma".
    let first = u16::from_be_bytes([p[6], p[7]]) & 0x1fff == 0;
    if p[9] == 17 && first && at >= 20 && p.len() >= at + 8 && p[at + 6..at + 8] != [0, 0] {
        let mut sum = fix([p[at + 6], p[at + 7]]);
        if sum == [0, 0] {
            sum = [0xff, 0xff];
        }
        p[at + 6..at + 8].copy_from_slice(&sum);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_depends_on_name_and_password() {
        let a = NetSecret::derive("Minha Rede", "senha123").unwrap();
        assert!(a == NetSecret::derive(" minha rede ", "senha123").unwrap());
        assert!(a != NetSecret::derive("Minha Rede", "senha124").unwrap());
        assert!(a != NetSecret::derive("Minha Rede2", "senha123").unwrap());
        assert!(a == NetSecret::from_hex(&a.to_hex()).unwrap());
        assert!(NetSecret::derive("x", "123").is_err());
    }

    #[test]
    fn proof_is_bound_to_role_and_session() {
        let s = NetSecret([7; 32]);
        assert_ne!(s.proof(&[1; 32], true), s.proof(&[1; 32], false));
        assert_ne!(s.proof(&[1; 32], true), s.proof(&[2; 32], true));
    }

    #[test]
    fn rewriting_the_source_keeps_checksums_valid() {
        let sum = |b: &[u8]| {
            let mut s: u32 = b.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]) as u32).sum();
            while s >> 16 != 0 {
                s = (s & 0xffff) + (s >> 16);
            }
            !(s as u16)
        };
        let pseudo = |p: &[u8]| {
            let mut b = p[12..20].to_vec();
            b.extend([0, 17]);
            b.extend(((p.len() - 20) as u16).to_be_bytes());
            b.extend(&p[20..]);
            sum(&b)
        };
        let mut p = vec![7; 61];
        (p[0], p[6], p[7], p[9]) = (0x45, 0, 0, 17);
        p[10..12].fill(0);
        p[26..28].fill(0);
        let c = sum(&p[..20]).to_be_bytes();
        p[10..12].copy_from_slice(&c);
        let c = pseudo(&p).to_be_bytes();
        p[26..28].copy_from_slice(&c);
        let q = rewrite_src(&p, Ipv4Addr::new(10, 200, 3, 9));
        assert_eq!((sum(&q[..20]), pseudo(&q)), (0, 0));
        assert_eq!(ipv4_addrs(&q).unwrap().0, Ipv4Addr::new(10, 200, 3, 9));
    }

    #[test]
    fn a_server_cannot_ask_for_public_ranges() {
        for (ip, p) in [([10, 5, 6, 7], 24), ([172, 31, 0, 1], 16), ([192, 168, 1, 1], 29)] {
            assert!(valid_subnet(ip.into(), p), "{ip:?}/{p}");
        }
        for (ip, p) in [([0, 0, 0, 0], 0), ([8, 8, 8, 8], 24), ([10, 0, 0, 1], 7), ([172, 16, 0, 1], 11),
            ([127, 0, 0, 1], 8), ([10, 0, 0, 1], 33), ([10, 0, 0, 1], 32)] {
            assert!(!valid_subnet(ip.into(), p), "{ip:?}/{p}");
        }
    }

    #[test]
    fn ips_stay_in_subnet() {
        for i in 0..5000u32 {
            let mut id = [0; 32];
            id[..4].copy_from_slice(&i.to_le_bytes());
            let ip = ip_for(&id);
            assert_eq!(u32::from(ip) >> 22, u32::from(SUBNET) >> 22);
            assert!(ip != SUBNET && ip != BROADCAST);
        }
    }
}
