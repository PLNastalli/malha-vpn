//! Instala o servidor para iniciar com o sistema e voltar se cair.

use std::{path::Path, process::Command};

use anyhow::{Context, Result, ensure};

fn run(cmd: &str, args: &[&str]) -> Result<()> {
    let s = Command::new(cmd).args(args).status().with_context(|| format!("não foi possível rodar {cmd}"))?;
    ensure!(s.success(), "{cmd} {} falhou", args.join(" "));
    Ok(())
}

/// O programa da interface também é o servidor, mas atrás de uma palavra a mais.
fn is_app(exe: &Path) -> bool {
    exe.file_stem().is_none_or(|n| n != "malha-server")
}

/// Unidade do systemd: usuário próprio, sem root e sem acesso ao resto do sistema.
pub fn unit(exe: &Path, app: bool) -> String {
    format!(
        "[Unit]\nDescription=Servidor Malha VPN\nAfter=network-online.target\nWants=network-online.target\n\n\
         [Service]\nExecStart={}{} --dados /var/lib/malha-server run\nRestart=always\nRestartSec=3\n\
         DynamicUser=yes\nStateDirectory=malha-server\nStateDirectoryMode=0700\nNoNewPrivileges=yes\n\
         ProtectSystem=strict\nProtectHome=yes\nPrivateTmp=yes\nPrivateDevices=yes\n\
         ProtectKernelTunables=yes\nProtectControlGroups=yes\nRestrictAddressFamilies=AF_INET AF_INET6 AF_NETLINK AF_UNIX\n\
         LockPersonality=yes\nLimitNOFILE=65536\n\n[Install]\nWantedBy=multi-user.target\n",
        exe.display(),
        if app { " servidor" } else { "" }
    )
}

const UNIT: &str = "/etc/systemd/system/malha-server.service";
const PLIST: &str = "/Library/LaunchDaemons/com.malha.server.plist";

pub fn install() -> Result<()> {
    let exe = std::env::current_exe()?;
    let app = is_app(&exe);
    if cfg!(target_os = "linux") {
        // ProtectHome esconde a pasta do usuário: o programa precisa morar fora dela.
        let to = Path::new("/usr/local/bin/malha-server");
        if exe != to {
            // Troca por inteiro: gravar por cima falharia com o serviço ligado.
            let tmp = to.with_extension("novo");
            std::fs::copy(&exe, &tmp).context("rode com sudo")?;
            std::fs::rename(&tmp, to)?;
        }
        std::fs::write(UNIT, unit(to, app)).context("rode com sudo")?;
        run("systemctl", &["daemon-reload"])?;
        run("systemctl", &["enable", "malha-server"])?;
        run("systemctl", &["restart", "malha-server"])
    } else if cfg!(target_os = "macos") {
        let text = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
             <key>Label</key><string>com.malha.server</string><key>ProgramArguments</key><array>\
             <string>{}</string>{}<string>--dados</string><string>/var/db/malha-server</string>\
             <string>run</string></array><key>RunAtLoad</key><true/><key>KeepAlive</key><true/></dict></plist>\n",
            exe.display(),
            if app { "<string>servidor</string>" } else { "" }
        );
        std::fs::write(PLIST, text).context("rode com sudo")?;
        run("launchctl", &["load", "-w", PLIST])
    } else {
        // Sem gerenciador de serviços: uma tarefa que inicia com o Windows.
        let cmd = format!(
            "\"{}\"{} --dados \"C:\\ProgramData\\malha-server\" run",
            exe.display(),
            if app { " servidor" } else { "" }
        );
        run("schtasks", &["/Create", "/F", "/TN", "MalhaServer", "/SC", "ONSTART", "/RU", "SYSTEM", "/TR", &cmd])?;
        run("schtasks", &["/Run", "/TN", "MalhaServer"])
    }
}

/// Tira o serviço. Os dados ficam.
pub fn uninstall() -> Result<()> {
    if cfg!(target_os = "linux") {
        run("systemctl", &["disable", "--now", "malha-server"])?;
        std::fs::remove_file(UNIT)?;
        run("systemctl", &["daemon-reload"])
    } else if cfg!(target_os = "macos") {
        run("launchctl", &["unload", "-w", PLIST])?;
        Ok(std::fs::remove_file(PLIST)?)
    } else {
        run("schtasks", &["/End", "/TN", "MalhaServer"]).ok();
        run("schtasks", &["/Delete", "/F", "/TN", "MalhaServer"])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_runs_as_a_server_too() {
        assert!(is_app(Path::new("/opt/malha")) && !is_app(Path::new("/opt/malha-server")));
        assert!(unit(Path::new("/x"), true).contains("ExecStart=/x servidor --dados"));
        assert!(unit(Path::new("/x"), false).contains("ExecStart=/x --dados"));
    }
}
