# Malha VPN

Rede local virtual ponto a ponto para Windows, Linux e macOS, escrita em Rust com
interface em [GPUI](https://gpui.rs). Crie uma rede com nome e senha, passe os dois
para seus amigos e todos se enxergam como se estivessem na mesma LAN.

> Software novo, ainda sem auditoria de segurança. Projeto independente, sem
> compatibilidade ou vínculo com outros produtos de VPN.

## Usar

Baixe em **Releases**. No Linux: `sudo ./instalar.sh` e abra `malha` (sem sudo).
O programa pede permissão de administrador para criar o adaptador de rede.

- **Rede > Criar rede** e **Rede > Conectar à rede** usam o mesmo nome e senha.
- Clique com o botão direito numa rede ou num membro para ver as ações.
- No Windows, para hospedar jogos ou compartilhar pastas, ative
  **Configurações > Permitir todos os aplicativos no firewall**.

## Como funciona

| Parte | Escolha |
|---|---|
| Conexão | [iroh](https://iroh.computer): QUIC cifrado, travessia de NAT, relay público como reserva |
| Encontro | registro cifrado na DHT do BitTorrent, com chave derivada de nome + senha (Argon2id) |
| Participação | prova de conhecimento do segredo, presa a cada sessão TLS |
| Endereços | `100.64.0.0/10`, calculado da chave pública de cada dispositivo |
| Privilégio | só o motor roda como administrador; a interface, não |

## Limites conhecidos

- Não há dono nem moderador: quem tem a senha entra, e não dá para expulsar.
  Para trocar a senha, crie outra rede. Use senhas longas.
- Só IPv4 (camada 3). Usa a mesma faixa de IP do Tailscale; não ligue os dois juntos.
- Descobrir membros exige internet, mesmo na mesma LAN.
- No Linux e no macOS, buscas de partida enviadas a `255.255.255.255` podem sair pela
  placa física; nesse caso, conecte pelo IP do amigo.
- No Linux não há ícone na bandeja: fechar a janela desliga a VPN.

## Compilar

`cargo build --release`. Testes: `cargo test -p malha-core`.

Licença MIT.
