//! Página dos convites: abre o aplicativo ou mostra onde baixar.
//!
//! Não consulta nem revela a rede. Para `https://`, ponha um proxy na frente.

use std::time::Duration;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    time::timeout,
};

const DOWNLOAD: &str = "https://github.com/PLNastalli/malha-vpn/releases";

pub async fn serve(l: TcpListener, name: String) {
    let slots = std::sync::Arc::new(Semaphore::new(128));
    loop {
        let Ok((s, _)) = l.accept().await else {
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
        let name = name.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let _ = timeout(Duration::from_secs(10), answer(s, &name)).await;
        });
    }
}

async fn answer(mut s: TcpStream, name: &str) -> std::io::Result<()> {
    let mut buf = Vec::new();
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 8192 {
        if s.read_buf(&mut buf).await? == 0 {
            break;
        }
    }
    let line = String::from_utf8_lossy(&buf);
    let (status, body) = page(line.lines().next().unwrap_or_default(), name);
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).await?;
    s.write_all(body.as_bytes()).await?;
    s.shutdown().await
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn page(request: &str, name: &str) -> (&'static str, String) {
    let mut parts = request.split(' ');
    let (method, path) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    if method != "GET" {
        return ("405 Method Not Allowed", String::new());
    }
    if path == "/saude" {
        return ("200 OK", "ok".into());
    }
    let token = path.strip_prefix("/join/").map(|t| t.split(['?', '/']).next().unwrap_or_default());
    let valid = |t: &&str| {
        (60..2000).contains(&t.len())
            && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    let Some(token) = token.filter(valid) else {
        return ("404 Not Found", "<!doctype html><meta charset=utf-8><p>Convite inválido.".into());
    };
    let name = escape(name);
    let body = format!(
        "<!doctype html><html lang=pt-BR><meta charset=utf-8>\
         <meta name=viewport content='width=device-width,initial-scale=1'>\
         <title>Convite para {name}</title><style>\
         body{{margin:0;min-height:100vh;display:grid;place-items:center;background:#0e1621;\
         color:#fff;font:16px system-ui,sans-serif}}main{{max-width:22rem;padding:2rem;text-align:center}}\
         a{{display:block;padding:.9rem;margin-top:1rem;border-radius:.6rem;color:#fff;\
         text-decoration:none;background:#3a6ea5;font-weight:600}}a+a{{background:#252f3d}}\
         p{{color:#93a0ae}}</style><main><h1>Você recebeu um convite</h1>\
         <p>Servidor {name}. A Malha mostra a rede e pede confirmação antes de entrar.</p>\
         <a href='malhavpn://join/{token}'>Abrir na Malha VPN</a>\
         <a href='{DOWNLOAD}'>Baixar a Malha VPN</a></main></html>"
    );
    ("200 OK", body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_clean_tokens_reach_the_page() {
        let t = "A".repeat(80);
        let (s, b) = page(&format!("GET /join/{t}?x HTTP/1.1"), "<b>Casa</b>");
        assert!(s.starts_with("200") && b.contains(&format!("malhavpn://join/{t}'")) && !b.contains("<b>"));
        for bad in ["GET /join/ HTTP/1.1", "GET /join/<script> HTTP/1.1", "GET / HTTP/1.1", "", "POST /join/x"] {
            assert!(!page(bad, "x").0.starts_with("200"), "{bad}");
        }
        assert!(page(&format!("GET /join/{t}'onclick=x HTTP/1.1"), "x").0.starts_with("404"));
    }
}
