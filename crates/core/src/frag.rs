//! Encaixa pacotes IP de até MTU bytes em datagramas QUIC menores.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use bytes::{BufMut, Bytes, BytesMut};

const WHOLE: u8 = 0;
const PART: u8 = 1;
const HEADER: usize = 5;
const MAX_PENDING: usize = 256;
/// Um pacote cabe em poucos pedaços; mais que isso é tentativa de gastar memória.
const MAX_PARTS: usize = 16;
const TTL: Duration = Duration::from_secs(3);

pub fn split(packet: &[u8], id: u16, max: usize) -> Vec<Bytes> {
    if packet.len() < max {
        let mut b = BytesMut::with_capacity(packet.len() + 1);
        b.put_u8(WHOLE);
        b.put_slice(packet);
        return vec![b.freeze()];
    }
    if max <= HEADER {
        return vec![];
    }
    let chunks: Vec<_> = packet.chunks(max - HEADER).collect();
    if chunks.len() > MAX_PARTS {
        return vec![];
    }
    let count = chunks.len() as u8;
    chunks
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let mut b = BytesMut::with_capacity(HEADER + c.len());
            b.put_u8(PART);
            b.put_u16(id);
            b.put_u8(i as u8);
            b.put_u8(count);
            b.put_slice(c);
            b.freeze()
        })
        .collect()
}

struct Pending {
    since: Instant,
    parts: Vec<Option<Bytes>>,
}

#[derive(Default)]
pub struct Reassembler {
    pending: HashMap<u16, Pending>,
}

impl Reassembler {
    pub fn push(&mut self, d: Bytes) -> Option<Bytes> {
        match *d.first()? {
            WHOLE => Some(d.slice(1..)),
            PART if d.len() > HEADER => {
                let id = u16::from_be_bytes([d[1], d[2]]);
                let (idx, count) = (d[3] as usize, d[4] as usize);
                if idx >= count || count > MAX_PARTS {
                    return None;
                }
                if self.pending.len() >= MAX_PENDING {
                    self.pending.retain(|_, p| p.since.elapsed() < TTL);
                    if self.pending.len() >= MAX_PENDING {
                        self.pending.clear();
                    }
                }
                let fresh = || Pending { since: Instant::now(), parts: vec![None; count] };
                let p = self.pending.entry(id).or_insert_with(fresh);
                if p.parts.len() != count || p.since.elapsed() > TTL {
                    *p = fresh();
                }
                p.parts[idx] = Some(d.slice(HEADER..));
                if p.parts.iter().any(Option::is_none) {
                    return None;
                }
                let p = self.pending.remove(&id)?;
                let mut out = BytesMut::new();
                p.parts.into_iter().flatten().for_each(|c| out.extend_from_slice(&c));
                Some(out.freeze())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_any_size_and_order() {
        let mut r = Reassembler::default();
        for len in [0, 1, 99, 100, 101, 1400] {
            let p: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let mut parts = split(&p, len as u16, 100);
            assert!(parts.iter().all(|x| x.len() <= 100));
            parts.reverse();
            let last = parts.pop().unwrap();
            for x in parts {
                assert!(r.push(x).is_none());
            }
            assert_eq!(&r.push(last).unwrap()[..], &p[..]);
        }
        assert!(r.pending.is_empty());
    }

    #[test]
    fn garbage_is_ignored_and_memory_bounded() {
        let mut r = Reassembler::default();
        for bad in [&[][..], &[9, 1], &[1, 0, 0, 5, 2, 1], &[1, 0, 0]] {
            assert!(r.push(Bytes::copy_from_slice(bad)).is_none());
        }
        for i in 0..5000u16 {
            let [a, b] = i.to_be_bytes();
            r.push(Bytes::copy_from_slice(&[1, a, b, 0, 2, 7]));
        }
        assert!(r.pending.len() <= MAX_PENDING);
    }
}
