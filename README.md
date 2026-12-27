<p align="center"><img src="packaging/linux/malha.svg" width="88" alt=""></p>
<h1 align="center">Malha VPN</h1>
<p align="center">
  Rede local virtual para jogar, compartilhar arquivos e acessar seus aparelhos de qualquer lugar.<br>
  Ponto a ponto, cifrada, em Rust. Hospede o seu próprio servidor ou use sem servidor nenhum.
</p>
<p align="center">
  <a href="https://github.com/PLNastalli/malha-vpn/actions/workflows/build.yml"><img src="https://github.com/PLNastalli/malha-vpn/actions/workflows/build.yml/badge.svg?branch=main" alt="Compilação"></a>
  <a href="https://github.com/PLNastalli/malha-vpn/releases"><img src="https://img.shields.io/github/v/release/PLNastalli/malha-vpn?include_prereleases&label=vers%C3%A3o" alt="Versão"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/PLNastalli/malha-vpn?label=licen%C3%A7a" alt="Licença"></a>
</p>
<p align="center">
  <a href="#baixar">Baixar</a> · <a href="#começar">Começar</a> · <a href="docs/SERVIDOR.md">Hospedar</a> ·
  <a href="docs/CELULAR.md">Celular</a> · <a href="docs/CODIGO.md">Interface por código</a> · <a href="docs/TESTES.md">Testes</a>
</p>

![Malha VPN com quatro pessoas conectadas na rede Minecraft](docs/imagens/capa.png)

> [!WARNING]
> Software novo, sem auditoria de segurança externa. Projeto independente, sem vínculo com a
> Famatech nem com o Radmin VPN.

## O que faz

- **Conexão direta.** Os aparelhos se ligam entre si, com QUIC cifrado de ponta a ponta. Quando o
  roteador não deixa, um relay repassa os dados sem conseguir lê-los.
- **Convites.** Um link ou QR Code com validade, limite de usos, senha e aprovação. Dá para revogar na hora.
- **Servidor seu.** No seu PC, numa VPS ou com Docker, com painel de administração no próprio aplicativo.
- **Ou sem servidor.** Uma rede com nome e senha funciona só entre os membros.
- **Jogo não espera download.** Cada programa tem a sua fila e a Malha não enche a do roteador: com uma
  linha de 20 Mbit/s lotada, o atraso caiu de 147 para 25 ms ([medições e custo](docs/TESTES.md#desempenho)).
- **Várias redes ao mesmo tempo**, cada uma com seus IPs e isolada das outras. Só elas passam pela VPN.
- **Redes do Radmin VPN**, por um cliente não oficial e opcional.
- **Sua cara.** Temas, cores, fontes e até a janela inteira redesenhada por código.

<table>
  <tr>
    <td width="50%"><img src="docs/imagens/convite.png" alt="Prévia de um convite antes de entrar"><br><sub><b>Convite.</b> Mostra a rede e o servidor antes de você confirmar.</sub></td>
    <td width="50%"><img src="docs/imagens/qr.png" alt="Convite com QR Code"><br><sub><b>QR Code.</b> Aponte a câmera do celular e entre.</sub></td>
  </tr>
  <tr>
    <td><img src="docs/imagens/painel.png" alt="Painel do servidor"><br><sub><b>Painel.</b> Uso, ligações, usuários e histórico.</sub></td>
    <td align="center"><img src="docs/imagens/personalizar.png" width="78%" alt="Janela de temas"><br><sub><b>Personalizar.</b> Temas prontos ou o seu.</sub></td>
  </tr>
</table>
<p align="center"><img src="docs/imagens/celular.png" width="62%" alt="Malha no Android: VPN ligada e tela de convite"><br><sub><b>No Android.</b> Telas do emulador.</sub></p>

## Baixar

Tudo fica em [**Releases**](https://github.com/PLNastalli/malha-vpn/releases).

| Sistema | Arquivo | Como instalar |
|---|---|---|
| Windows 10/11 | `malha-windows-x86_64.zip` | extraia e abra `malha.exe` |
| Linux | `malha-linux-x86_64.tar.gz` | `sudo ./instalar.sh`, depois abra `malha` (sem sudo) |
| macOS (Apple Silicon) | `malha-macos-arm64.tar.gz` | arraste para Aplicativos; na primeira vez, botão direito > Abrir |
| Android 8+ | `malha-android.apk` | permita instalar de fontes externas |
| iPhone e iPad | `malha-ios-sem-assinatura.ipa` | precisa ser assinado com a sua conta de desenvolvedor: [como](docs/CELULAR.md) |
| Servidor | `malha-server`, em cada pacote de PC | [guia](docs/SERVIDOR.md) |

No computador, o programa pede permissão de administrador para criar o adaptador de rede.

## Começar

**Recebeu um convite?** Clique no link, confira a rede e o servidor e confirme.

**Quer criar a sua rede com convites?**

1. Em **Rede > Hospedar servidor**, ligue o servidor neste PC.
2. Clique em **Nova rede** e depois em **Convidar**.
3. Mande o link ou mostre o QR Code.

Para funcionar fora da sua casa, abra a porta 7878/UDP no roteador ou use um relay de apoio:
[como hospedar](docs/SERVIDOR.md).

**Só quer uma rede rápida, sem servidor?** **Rede > Criar rede**, com nome e senha. Seus amigos usam
**Conectar à rede** com os mesmos dados.

<details>
<summary><b>Mais dicas de uso</b></summary>

- Botão direito numa rede ou num membro mostra as ações. ★ marca o dono.
- **Escudo** (Configurações): os membros só respondem ao que este computador começou.
- **Só meus servidores** (Configurações): não usa relays nem descoberta públicos.
- No Windows, para hospedar jogos ou compartilhar pastas, ative
  **Configurações > Permitir todos os aplicativos no firewall**.
- **Sistema > Código** roda um script [Rhai](docs/CODIGO.md) isolado, sem acesso a arquivos, rede ou chaves.

</details>

## Hospedar numa VPS

```bash
docker compose run --rm malha config --nome "Minha VPN" --endereco vpn.exemplo.com
docker compose up -d
docker compose exec malha malha-server rede criar Jogos
docker compose exec malha malha-server convite criar Jogos --validade 7d
```

Serviço do sistema, HTTPS, CGNAT, cópias de segurança e linha de comando: [docs/SERVIDOR.md](docs/SERVIDOR.md).

## Como funciona

```mermaid
flowchart LR
  A[Seu PC] <-->|dados cifrados, direto| B[Amigo]
  A -.->|quem está na rede, onde| S[Servidor Malha]
  B -.-> S
  A <-.->|só se o direto falhar| R[Relay]
  R <-.-> B
```

| Parte | Escolha |
|---|---|
| Transporte | [iroh](https://iroh.computer): QUIC com TLS 1.3, IPv4 e IPv6, travessia de NAT |
| Identidade | a chave de cada aparelho; a do servidor vai dentro do convite |
| Convites | segredo aleatório de 128 bits; o servidor guarda só o hash |
| Redes sem servidor | encontro pela DHT do BitTorrent, com chave derivada da senha por Argon2id |
| Interface | [GPUI](https://gpui.rs) no PC, Views nativas no Android, SwiftUI no iOS |
| Privilégio | no PC, só o motor roda como administrador |

O núcleo em Rust (`crates/core`) é o mesmo em todos os sistemas.

## Limites conhecidos

- Os IPs virtuais são só IPv4. A conexão entre os aparelhos usa IPv4 e IPv6.
- Usa a faixa `100.64.0.0/10`, a mesma do Tailscale: não ligue os dois juntos.
- Quem administra um servidor pode incluir aparelhos nas redes dele. Use servidores de quem você confia.
- Um banido pode voltar com outra identidade se receber um convite novo; use **aprovação** nos convites.
- Redes com senha não têm convites. Um expulso que saiba a senha pode voltar: feche a entrada.
- No Linux e no macOS, buscas de partida enviadas a `255.255.255.255` podem sair pela placa física;
  nesse caso, conecte pelo IP do amigo. No iPhone, dependem de uma autorização da Apple.
- No Linux não há ícone na bandeja: fechar a janela desliga a VPN.

O que foi testado, e o que não foi: [docs/TESTES.md](docs/TESTES.md).

<details>
<summary><b>Sobre o modo Radmin</b></summary>

Usa o núcleo do [OpenRad](https://github.com/gringoestrangeiro/openrad) (MIT, cópia em `crates/openrad`).

- Registra um dispositivo novo nos servidores da Famatech, que veem seu IP e as redes em que você
  entra. Confira os termos deles.
- Desligue o Radmin VPN oficial antes: os dois disputam a faixa `26.0.0.0/8`.
- Sem chat, busca de redes públicas ou aprovação de pedidos.

</details>

## Compilar

```bash
cargo build --release -p malha -p malha-server
cargo test --workspace
```

Android e iOS: [docs/CELULAR.md](docs/CELULAR.md). As dependências de cada sistema estão em
[build.yml](.github/workflows/build.yml).

## Licença

[MIT](LICENSE).
