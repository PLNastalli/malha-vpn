//! Escudo: com ele ligado, os membros das redes só respondem ao que este
//! dispositivo começou. Vale para os dois adaptadores (P2P e Radmin).

use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

static ON: AtomicBool = AtomicBool::new(false);

pub fn set(on: bool) {
    ON.store(on, Relaxed);
}

pub fn enabled() -> bool {
    ON.load(Relaxed)
}

const TCP: u8 = 6;
const UDP: u8 = 17;
const ICMP: u8 = 1;
const MAX_FLOWS: usize = 8192;

/// Protocolo, outro lado, porta dele e porta nossa.
type Key = (u8, [u8; 4], u16, u16);

#[derive(Default)]
pub struct Shield(Mutex<HashMap<Key, Instant>>);

fn ttl(proto: u8) -> Duration {
    // Conexões TCP podem ficar horas quietas; o kernel já recusa as que não conhece.
    Duration::from_secs(if proto == TCP { 7200 } else { 120 })
}

/// Chave do fluxo e início do conteúdo; `None` para fragmentos e protocolos sem porta.
fn key(p: &[u8], out: bool) -> Option<(Key, usize)> {
    if p.len() < 20 || p[0] >> 4 != 4 {
        return None;
    }
    let at = (p[0] & 15) as usize * 4;
    if at < 20 || p.len() < at + 8 || u16::from_be_bytes([p[6], p[7]]) & 0x1fff != 0 {
        return None;
    }
    let word = |i: usize| u16::from_be_bytes([p[i], p[i + 1]]);
    let ip = |i: usize| [p[i], p[i + 1], p[i + 2], p[i + 3]];
    let (src, dst) = (word(at), word(at + 2));
    let k = match (p[9], out) {
        (TCP | UDP, true) => (p[9], ip(16), dst, src),
        (TCP | UDP, false) => (p[9], ip(12), src, dst),
        (ICMP, true) => (ICMP, ip(16), word(at + 4), 0),
        (ICMP, false) => (ICMP, ip(12), word(at + 4), 0),
        _ => return None,
    };
    Some((k, at))
}

impl Shield {
    /// Anota o que saiu, para reconhecer a resposta. Roda mesmo com o escudo
    /// desligado, para ligá-lo não derrubar o que já está em uso.
    pub fn sent(&self, p: &[u8]) {
        let Some((k, at)) = key(p, true) else { return };
        if k.0 == ICMP && p[at] != 8 {
            return;
        }
        let now = Instant::now();
        let mut flows = self.0.lock().unwrap();
        if flows.len() >= MAX_FLOWS && !flows.contains_key(&k) {
            flows.retain(|k, t| now.duration_since(*t) < ttl(k.0));
            if flows.len() >= MAX_FLOWS
                && let Some(old) = flows.iter().min_by_key(|f| *f.1).map(|f| *f.0)
            {
                flows.remove(&old);
            }
        }
        flows.insert(k, now);
    }

    pub fn allows(&self, p: &[u8]) -> bool {
        // Pedaços seguintes de um pacote não servem para nada sem o primeiro.
        if p.len() >= 20 && p[0] >> 4 == 4 && u16::from_be_bytes([p[6], p[7]]) & 0x1fff != 0 {
            return true;
        }
        let Some((k, at)) = key(p, false) else { return false };
        // Aviso de destino inalcançável ou de tempo esgotado, e ping.
        if k.0 == ICMP && matches!(p[at], 3 | 8 | 11) {
            return true;
        }
        self.0.lock().unwrap().get(&k).is_some_and(|t| t.elapsed() < ttl(k.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(proto: u8, src: u8, dst: u8, sport: u16, dport: u16) -> Vec<u8> {
        let mut p = vec![0; 40];
        (p[0], p[9], p[15], p[19]) = (0x45, proto, src, dst);
        p[20..22].copy_from_slice(&sport.to_be_bytes());
        p[22..24].copy_from_slice(&dport.to_be_bytes());
        p
    }

    #[test]
    fn only_replies_come_in() {
        let s = Shield::default();
        for proto in [TCP, UDP] {
            assert!(!s.allows(&packet(proto, 2, 1, 80, 5000)));
            s.sent(&packet(proto, 1, 2, 5000, 80));
            assert!(s.allows(&packet(proto, 2, 1, 80, 5000)));
            // Outra porta ou outro membro continuam de fora.
            assert!(!s.allows(&packet(proto, 2, 1, 81, 5000)));
            assert!(!s.allows(&packet(proto, 2, 1, 80, 22)));
            assert!(!s.allows(&packet(proto, 3, 1, 80, 5000)));
        }
        assert!(s.allows(&packet(ICMP, 2, 1, 0x0800, 0)));
        assert!(!s.allows(&packet(ICMP, 2, 1, 0x0000, 0)));
        let short = [&[0x4f][..], &[0; 23]].concat();
        for bad in [&[][..], &[0x45; 10], &short, &[0x60; 60]] {
            assert!(!s.allows(bad));
            s.sent(bad);
        }
    }

    #[test]
    fn memory_is_bounded() {
        let s = Shield::default();
        (0..MAX_FLOWS as u16 + 50).for_each(|i| s.sent(&packet(UDP, 1, 2, i, 9)));
        assert!(s.0.lock().unwrap().len() <= MAX_FLOWS);
    }
}
