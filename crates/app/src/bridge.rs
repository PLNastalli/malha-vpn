//! Inicia o motor com privilégio de administrador e conversa com ele.

use std::{path::Path, time::Duration};

use anyhow::{Context, Result, bail};
use malha_core::{
    config, ipc,
    ipc::{ToEngine, ToUi},
};
use tokio::{net::TcpListener, sync::mpsc, time::timeout};

pub enum Event {
    Up,
    Msg(ToUi),
    Down(String),
}

/// `MALHA_NO_TUN=1` roda o motor sem privilégio e sem adaptador (só para testes).
pub fn no_tun() -> bool {
    std::env::var_os("MALHA_NO_TUN").is_some()
}

pub fn start() -> (mpsc::UnboundedSender<ToEngine>, mpsc::UnboundedReceiver<Event>) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let r = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(anyhow::Error::from)
            .and_then(|rt| rt.block_on(run(cmd_rx, &ev_tx)));
        let why = r.err().map(|e| format!("{e:#}")).unwrap_or_default();
        let _ = ev_tx.send(Event::Down(why));
    });
    (cmd_tx, ev_rx)
}

async fn run(
    mut cmd: mpsc::UnboundedReceiver<ToEngine>,
    ev: &mpsc::UnboundedSender<Event>,
) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let token = config::Config::default().key.into_bytes(); // 32 bytes aleatórios
    let path = config::write_private("ipc-token", &token)?;
    let exe = std::env::current_exe()?;

    let p = path.clone();
    let launch = tokio::task::spawn_blocking(move || launch(&exe, port, &p));
    let connect = async {
        loop {
            let (mut s, _) = listener.accept().await?;
            let hs = ipc::handshake(&mut s, &token, "ui", "engine");
            if matches!(timeout(Duration::from_secs(5), hs).await, Ok(Ok(()))) {
                return anyhow::Ok(s);
            }
        }
    };
    tokio::pin!(connect);
    // No Linux e no macOS o lançador só termina junto com o motor.
    let stream = tokio::select! {
        s = &mut connect => s?,
        r = launch => {
            r??;
            timeout(Duration::from_secs(20), &mut connect).await
                .context("o serviço não respondeu")??
        }
    };
    let _ = std::fs::remove_file(&path);
    stream.set_nodelay(true)?;
    let (mut r, mut w) = stream.into_split();
    let _ = ev.send(Event::Up);
    let writer = async {
        while let Some(m) = cmd.recv().await {
            ipc::send(&mut w, &m).await?;
        }
        anyhow::Ok(())
    };
    let reader = async {
        loop {
            let m = ipc::recv(&mut r, ipc::MAX_FRAME).await.context("o serviço foi encerrado")?;
            if ev.send(Event::Msg(m)).is_err() {
                return anyhow::Ok(());
            }
        }
    };
    tokio::select! { r = writer => r, r = reader => r }
}

fn launch(exe: &Path, port: u16, token: &Path) -> Result<()> {
    if no_tun() {
        std::process::Command::new(exe).arg("daemon").arg(port.to_string()).arg(token).spawn()?;
        return Ok(());
    }
    elevated(exe, port, token)
}

#[cfg(windows)]
fn elevated(exe: &Path, port: u16, token: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_HIDE};
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("runas".as_ref()), wide(exe.as_os_str()));
    // Um caminho do Windows não pode conter aspas.
    let mut args = std::ffi::OsString::from(format!("daemon {port} \""));
    args.push(token);
    args.push("\"");
    let args = wide(&args);
    // SAFETY: todas as cadeias terminam em zero e vivem até o fim da chamada.
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            args.as_ptr(),
            std::ptr::null(),
            SW_HIDE,
        )
    };
    if r as isize <= 32 {
        bail!("permissão de administrador negada");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn elevated(exe: &Path, port: u16, token: &Path) -> Result<()> {
    let sh = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', r"'\''"));
    let cmd = format!("{} daemon {port} {}", sh(exe), sh(token));
    let cmd = cmd.replace('\\', r"\\").replace('"', "\\\"");
    let script = format!("do shell script \"{cmd}\" with administrator privileges");
    let st = std::process::Command::new("osascript").args(["-e", &script]).status()?;
    if !st.success() {
        bail!("permissão de administrador negada ou serviço com falha");
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn elevated(exe: &Path, port: u16, token: &Path) -> Result<()> {
    use std::process::Command;
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |k: &str| {
        status.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("").split_whitespace().nth(1)
    };
    let run = |mut c: Command| c.arg(exe).arg("daemon").arg(port.to_string()).arg(token).status();
    // Segundo campo de "Uid:" é o usuário efetivo.
    if field("Uid:") == Some("0") {
        let mut c = Command::new("env");
        c.arg("--");
        anyhow::ensure!(run(c)?.success(), "o serviço falhou");
        return Ok(());
    }
    // Em sandboxes e alguns terminais, `NoNewPrivs` impede qualquer setuid, como
    // o pkexec. O systemd inicia o motor por fora, também com senha via polkit.
    let blocked = status.lines().any(|l| l.split_whitespace().eq(["NoNewPrivs:", "1"]));
    if !blocked {
        match run(Command::new("pkexec")) {
            Ok(st) if st.success() => return Ok(()),
            // 126: a pessoa cancelou o pedido de senha.
            Ok(st) if st.code() == Some(126) => bail!("permissão de administrador negada"),
            Ok(st) => eprintln!("pkexec falhou ({st}); tentando o systemd"),
            Err(e) => eprintln!("pkexec: {e}; tentando o systemd"),
        }
    }
    let mut c = Command::new("systemd-run");
    c.args(["--quiet", "--collect", "--wait", "--description=Malha VPN", "--"]);
    if !run(c).is_ok_and(|st| st.success()) {
        if blocked {
            bail!(
                "este ambiente bloqueia privilégios de administrador (NoNewPrivs); \
                 abra a Malha pelo menu do sistema ou por um terminal comum"
            );
        }
        bail!("permissão de administrador negada ou serviço com falha");
    }
    Ok(())
}
