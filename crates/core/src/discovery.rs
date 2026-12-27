//! Encontro de membros pela DHT pública do BitTorrent (BEP 44).
//!
//! Cada rede tem um registro assinado e cifrado com chaves derivadas do seu
//! segredo. Quem não o conhece não localiza, não lê e não altera o registro.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce, aead::Aead};
use futures_lite::StreamExt;
use iroh::EndpointId;
use mainline::{MutableItem, SigningKey, async_dht::AsyncDht};

use crate::net::NetSecret;

const MAX_ENTRIES: usize = 24;
const EXPIRES_MIN: u32 = 24 * 60;
const REFRESH_MIN: u32 = 30;

type Entry = ([u8; 32], u32);

fn now_min() -> u32 {
    (SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() / 60) as u32
}

fn encode(s: &NetSecret, entries: &[Entry]) -> Result<Vec<u8>> {
    let mut plain = Vec::with_capacity(entries.len() * 36);
    for (id, t) in entries {
        plain.extend_from_slice(id);
        plain.extend_from_slice(&t.to_be_bytes());
    }
    let mut nonce = [0; 24];
    getrandom::fill(&mut nonce).map_err(|e| anyhow::anyhow!("{e}"))?;
    let sealed = XChaCha20Poly1305::new(&s.record_key().into())
        .encrypt(XNonce::from_slice(&nonce), &plain[..])
        .map_err(|_| anyhow::anyhow!("falha ao cifrar"))?;
    Ok([&nonce[..], &sealed].concat())
}

fn decode(s: &NetSecret, data: &[u8]) -> Vec<Entry> {
    if data.len() < 24 {
        return vec![];
    }
    let (nonce, sealed) = data.split_at(24);
    let Ok(plain) = XChaCha20Poly1305::new(&s.record_key().into())
        .decrypt(XNonce::from_slice(nonce), sealed)
    else {
        return vec![];
    };
    plain
        .as_chunks::<36>().0.iter()
        .map(|c| {
            (c[..32].try_into().unwrap(), u32::from_be_bytes(c[32..].try_into().unwrap()))
        })
        .collect()
}

/// Junta as versões do registro vistas na DHT. Devolve a lista e se é preciso
/// republicar. Gravações simultâneas deixam versões diferentes com o mesmo `seq`
/// em nós diferentes; por isso todas contam, e basta uma atual sem nós.
fn merge(versions: &[(i64, Vec<Entry>)], live: &[[u8; 32]], now: u32) -> (Vec<Entry>, bool) {
    let me = live[0];
    let newest = versions.iter().map(|v| v.0).max();
    let fresh = |v: &(i64, Vec<Entry>)| {
        v.1.iter().any(|e| e.0 == me && now.saturating_sub(e.1) < REFRESH_MIN)
    };
    let stale = versions.is_empty()
        || versions.iter().filter(|v| Some(v.0) == newest).any(|v| !fresh(v));
    let mut old: Vec<Entry> = versions.iter().flat_map(|v| v.1.iter().copied()).collect();
    old.sort_by_key(|e| std::cmp::Reverse(e.1));
    let mut all: Vec<Entry> = live.iter().map(|id| (*id, now)).collect();
    for e in &old {
        if now.saturating_sub(e.1) < EXPIRES_MIN && !all.iter().any(|x| x.0 == e.0) {
            all.push((e.0, e.1.min(now)));
        }
    }
    // `me` fica sempre; os demais, do mais recente ao mais antigo.
    all[1..].sort_by_key(|e| std::cmp::Reverse(e.1));
    all.truncate(MAX_ENTRIES);
    (all, stale)
}

/// Lê os membros da rede e, se preciso, publica a nossa presença.
pub async fn sync(
    dht: &AsyncDht,
    s: &NetSecret,
    me: EndpointId,
    connected: &[EndpointId],
) -> Result<Vec<EndpointId>> {
    let key = SigningKey::from_bytes(&s.dht_key());
    let public = key.verifying_key().to_bytes();
    let mut versions: Vec<(i64, Vec<Entry>)> = vec![];
    let mut found = dht.get_mutable(&public, None, None);
    while let Some(i) = found.next().await {
        let v = (i.seq(), decode(s, i.value()));
        if !versions.contains(&v) {
            versions.push(v);
        }
    }
    let live: Vec<[u8; 32]> =
        std::iter::once(&me).chain(connected).map(|id| *id.as_bytes()).collect();
    let (all, publish) = merge(&versions, &live, now_min());
    if publish {
        let seq = versions.iter().map(|v| v.0).max();
        let next = MutableItem::new(key, &encode(s, &all)?, seq.unwrap_or(0) + 1, None);
        dht.put_mutable(next, seq).await.map_err(|e| anyhow::anyhow!("DHT: {e}"))?;
    }
    Ok(all
        .iter()
        .filter_map(|e| EndpointId::from_bytes(&e.0).ok())
        .filter(|id| *id != me)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_is_sealed_and_fits_the_dht() {
        let s = NetSecret([1; 32]);
        let e: Vec<Entry> = (0..MAX_ENTRIES as u8).map(|i| ([i; 32], 5)).collect();
        let b = encode(&s, &e).unwrap();
        assert!(b.len() <= 1000, "{}", b.len());
        assert_eq!(decode(&s, &b), e);
        assert!(decode(&NetSecret([2; 32]), &b).is_empty());
    }

    #[test]
    fn merge_keeps_me_and_drops_expired() {
        let now = 100_000;
        let old: Vec<Entry> = (1..60u8).map(|i| ([i; 32], now - i as u32)).collect();
        let (all, publish) = merge(&[(1, old)], &[[200; 32]], now);
        assert!(publish);
        assert_eq!(all.len(), MAX_ENTRIES);
        assert_eq!(all[0].0, [200; 32]);
        assert_eq!(all[1].0, [1; 32]);
        assert!(!merge(&[(2, all.clone())], &[[200; 32]], now + 1).1);
        assert_eq!(merge(&[(2, all)], &[[200; 32]], now + EXPIRES_MIN + 50).0.len(), 1);
    }

    #[test]
    fn concurrent_writes_are_reconciled() {
        let (a, b) = ([1; 32], [2; 32]);
        let seen = [(1, vec![(a, 50)]), (1, vec![(b, 50)])];
        let (all, publish) = merge(&seen, &[a], 50);
        assert!(publish);
        assert_eq!(all, [(a, 50), (b, 50)]);
        // Uma cópia antiga perdida em algum nó não provoca nova gravação.
        assert!(!merge(&[(2, all), (1, vec![(b, 50)])], &[a], 50).1);
    }
}
