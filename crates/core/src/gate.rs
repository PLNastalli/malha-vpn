//! Limite de conexões por endereço antes de o outro lado provar quem é.
//!
//! Identidades são de graça; endereços, não. Sem isto, um computador sozinho ocupa
//! todas as vagas de espera.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
pub struct Gate(Arc<Mutex<HashMap<Option<u64>, usize>>>);

/// Ocupa uma vaga até ser descartado.
pub struct Pass(Gate, Option<u64>);

impl Gate {
    /// `None` é quem chega por um relay: não se sabe de onde, então dividem um limite.
    pub fn enter(&self, ip: Option<IpAddr>, max: usize) -> Option<Pass> {
        let key = ip.map(|ip| match ip.to_canonical() {
            IpAddr::V4(ip) => u32::from(ip) as u64,
            // Quem tem IPv6 tem o bloco /64 inteiro.
            IpAddr::V6(ip) => (u128::from(ip) >> 64) as u64 | 1 << 63,
        });
        let mut m = self.0.lock().unwrap();
        let n = m.entry(key).or_default();
        if *n >= max {
            return None;
        }
        *n += 1;
        Some(Pass(self.clone(), key))
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        let mut m = self.0.0.lock().unwrap();
        if let Some(n) = m.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_address_cannot_take_every_place() {
        let g = Gate::default();
        let ip = |s: &str| Some(s.parse().unwrap());
        let a: Vec<_> = (0..3).map_while(|_| g.enter(ip("203.0.113.5"), 2)).collect();
        assert_eq!(a.len(), 2);
        // O mesmo endereço, escrito como IPv6.
        assert!(g.enter(ip("::ffff:203.0.113.5"), 2).is_none());
        assert!(g.enter(ip("203.0.113.6"), 2).is_some());
        let _b = g.enter(ip("2001:db8::1"), 1).unwrap();
        assert!(g.enter(ip("2001:db8::2"), 1).is_none(), "mesmo /64");
        assert!(g.enter(ip("2001:db8:0:1::1"), 1).is_some());
        drop(a);
        assert!(g.enter(ip("203.0.113.5"), 2).is_some());
    }
}
