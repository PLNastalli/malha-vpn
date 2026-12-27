//! Fila de envio de cada membro, justa entre fluxos (na linha do `fq_codel`).
//!
//! Um download não pode atrasar um jogo: cada fluxo tem a sua fila, quem manda
//! pouco passa na frente e pacote velho é descartado em vez de entregue tarde.
//! Dentro de um mesmo fluxo a ordem nunca muda.

use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};

use bytes::Bytes;
use tokio::sync::Notify;

const FLOWS: usize = 256;
const QUANTUM: isize = 1514;
/// Teto de memória por membro; o que limita na prática é a idade.
const MAX_BYTES: usize = 4 << 20;
const MAX_AGE: Duration = Duration::from_millis(150);

#[derive(Default)]
struct Flow {
    q: VecDeque<(Instant, Bytes)>,
    bytes: usize,
    credit: isize,
    active: bool,
}

struct Inner {
    flows: Vec<Flow>,
    /// Fluxos que acabaram de voltar a enviar: têm preferência uma vez.
    fresh: VecDeque<usize>,
    busy: VecDeque<usize>,
    bytes: usize,
}

pub struct Queue {
    inner: Mutex<Inner>,
    ready: Notify,
}

impl Default for Queue {
    fn default() -> Self {
        let flows = (0..FLOWS).map(|_| Flow::default()).collect();
        let inner = Inner { flows, fresh: VecDeque::new(), busy: VecDeque::new(), bytes: 0 };
        Self { inner: Mutex::new(inner), ready: Notify::new() }
    }
}

/// Endereços, protocolo e portas de um pacote IPv4, reduzidos a uma das filas.
fn flow_of(p: &[u8]) -> usize {
    if p.len() < 20 {
        return 0;
    }
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |b: &[u8]| b.iter().for_each(|x| h = (h ^ *x as u64).wrapping_mul(0x100_0000_01b3));
    mix(&p[9..10]);
    mix(&p[12..20]);
    // Fragmentos não trazem as portas; todos os de um par andam juntos.
    let fragment = u16::from_be_bytes([p[6], p[7]]) & 0x3fff != 0;
    let at = (p[0] & 15) as usize * 4;
    if !fragment && matches!(p[9], 6 | 17) && p.len() >= at + 4 {
        mix(&p[at..at + 4]);
    }
    (h ^ h >> 32) as usize % FLOWS
}

impl Inner {
    fn push(&mut self, now: Instant, p: Bytes) {
        while self.bytes + p.len() > MAX_BYTES {
            let Some(fat) = self.flows.iter_mut().max_by_key(|f| f.bytes) else { return };
            let Some((_, old)) = fat.q.pop_front() else { return };
            fat.bytes -= old.len();
            self.bytes -= old.len();
        }
        let i = flow_of(&p);
        let f = &mut self.flows[i];
        self.bytes += p.len();
        f.bytes += p.len();
        f.q.push_back((now, p));
        if !f.active {
            f.active = true;
            f.credit = QUANTUM;
            self.fresh.push_back(i);
        }
    }

    fn pop(&mut self, now: Instant) -> Option<Bytes> {
        loop {
            let (i, fresh) = match self.fresh.front() {
                Some(i) => (*i, true),
                None => (*self.busy.front()?, false),
            };
            let f = &mut self.flows[i];
            let next = if f.credit > 0 { f.q.pop_front() } else { None };
            if let Some((at, p)) = next {
                f.bytes -= p.len();
                self.bytes -= p.len();
                if now.duration_since(at) > MAX_AGE {
                    continue;
                }
                f.credit -= p.len() as isize;
                return Some(p);
            }
            let list = if fresh { &mut self.fresh } else { &mut self.busy };
            list.pop_front();
            if f.credit <= 0 {
                f.credit += QUANTUM;
                self.busy.push_back(i);
            } else if fresh {
                // Passa uma vez pela fila comum, para não furar a vez para sempre.
                self.busy.push_back(i);
            } else {
                f.active = false;
            }
        }
    }
}

impl Queue {
    pub fn push(&self, p: Bytes) {
        self.inner.lock().unwrap().push(Instant::now(), p);
        self.ready.notify_one();
    }

    pub async fn pop(&self) -> Bytes {
        loop {
            if let Some(p) = self.inner.lock().unwrap().pop(Instant::now()) {
                return p;
            }
            self.ready.notified().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(port: u16, n: u8, len: usize) -> Bytes {
        let mut p = vec![0; len];
        (p[0], p[9]) = (0x45, 17);
        p[20..22].copy_from_slice(&port.to_be_bytes());
        p[24] = n;
        p.into()
    }

    fn queue() -> Inner {
        Queue::default().inner.into_inner().unwrap()
    }

    #[test]
    fn a_game_does_not_wait_behind_a_download() {
        let (mut q, t) = (queue(), Instant::now());
        (0..200).for_each(|i| q.push(t, packet(1, i, 1400)));
        for _ in 0..5 {
            q.pop(t).unwrap();
        }
        q.push(t, packet(2, 7, 100));
        let first: Vec<_> = (0..3).map(|_| q.pop(t).unwrap()[24]).collect();
        assert!(first.contains(&7), "{first:?}");
    }

    #[test]
    fn order_is_kept_inside_a_flow_and_flows_share_the_link() {
        let (mut q, t) = (queue(), Instant::now());
        for i in 0..60 {
            q.push(t, packet(1, i, 1400));
            q.push(t, packet(2, i, 1400));
        }
        let got: Vec<_> = (0..60).map(|_| q.pop(t).unwrap()).collect();
        for port in [1, 2] {
            let n: Vec<u8> = got.iter().filter(|p| p[21] == port).map(|p| p[24]).collect();
            assert!(n.is_sorted() && (25..=35).contains(&n.len()), "{n:?}");
        }
        while q.pop(t).is_some() {}
        assert!(q.bytes == 0 && q.fresh.is_empty() && q.busy.is_empty());
        assert!(q.flows.iter().all(|f| !f.active && f.bytes == 0));
    }

    #[test]
    fn stale_packets_and_memory_are_bounded() {
        let (mut q, t) = (queue(), Instant::now());
        q.push(t, packet(1, 1, 1400));
        q.push(t + MAX_AGE, packet(1, 2, 1400));
        assert_eq!(q.pop(t + MAX_AGE * 2).unwrap()[24], 2);
        assert!(q.pop(t + MAX_AGE * 2).is_none());
        (0..10_000u16).for_each(|i| q.push(t, packet(i, 0, 1400)));
        assert!(q.bytes <= MAX_BYTES);
        for bad in [&[][..], &[0x4f; 21]] {
            q.push(t, Bytes::copy_from_slice(bad));
        }
    }
}
