//! Exige administrador/root: `cargo test --test adapter -- --ignored`.

use std::{net::Ipv4Addr, time::Duration};

use malha_core::{net, tun};
use tokio::{net::UdpSocket, time::timeout};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "cria um adaptador de rede; exige administrador"]
async fn real_adapter_carries_packets_both_ways() {
    let (me, other) = (net::ip_for(&[1; 32]), net::ip_for(&[2; 32]));
    let mut io = tun::open(me, &tun::P2P).unwrap();
    let mut sock = None;
    for _ in 0..50 {
        match UdpSocket::bind((me, 0)).await {
            Ok(s) => { sock = Some(s); break }
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
    let sock = sock.expect("o IP virtual não ficou ativo");

    // Sistema -> motor.
    let got = timeout(Duration::from_secs(15), async {
        loop {
            let _ = sock.send_to(b"malha", (other, 4242)).await;
            let wait = timeout(Duration::from_millis(500), io.from_os.recv()).await;
            if let Ok(Some(p)) = wait
                && net::ipv4_addrs(&p) == Some((me, other))
                && p.ends_with(b"malha")
            {
                break p;
            }
        }
    })
    .await
    .expect("nenhum pacote saiu pelo adaptador");

    // Motor -> sistema: devolve o mesmo pacote com origem e destino trocados.
    // As somas de verificação não mudam quando os endereços só trocam de lugar.
    let mut reply = got.to_vec();
    let ihl = (reply[0] & 15) as usize * 4;
    let swap = |b: &mut [u8], i: usize, j: usize, n: usize| (0..n).for_each(|k| b.swap(i + k, j + k));
    swap(&mut reply, 12, 16, 4);
    swap(&mut reply, ihl, ihl + 2, 2);
    // No Windows o firewall pode descartar a entrada; lá basta a ida.
    if cfg!(windows) {
        return;
    }
    io.to_os.send(reply.into()).await.unwrap();
    let mut buf = [0; 64];
    let (n, from) = timeout(Duration::from_secs(5), sock.recv_from(&mut buf)).await.unwrap().unwrap();
    assert_eq!((&buf[..n], from.ip()), (&b"malha"[..], Ipv4Addr::into(other)));
}
