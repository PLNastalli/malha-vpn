# Malha VPN

Rede local virtual ponto a ponto para Windows, Linux e macOS, escrita em Rust com
interface em [GPUI](https://gpui.rs). Crie uma rede com nome e senha, passe os dois
para seus amigos e todos se enxergam como se estivessem na mesma LAN.

Também entra em redes do **Radmin VPN**: escolha o tipo **Radmin** ao criar ou conectar.

> Software novo, ainda sem auditoria de segurança. Projeto independente, sem
> vínculo com a Famatech nem com o Radmin VPN.

## Usar

Baixe em **Releases**. No Linux: `sudo ./instalar.sh` e abra `malha` (sem sudo).
O programa pede permissão de administrador para criar o adaptador de rede.

- **Rede > Criar rede** e **Rede > Conectar à rede** usam o mesmo nome e senha.
- Quem cria uma rede é o **dono** (★): pode expulsar, impedir novos membros e excluir a rede.
- Clique com o botão direito numa rede ou num membro para ver as ações.
- **Sistema > Personalizar** muda temas, todas as cores, fonte, tamanhos, transparência, imagem
  de fundo, título e o que aparece na janela. **Copiar tema** e **Colar tema** servem para compartilhar.
- **Código**: em Sistema > Código, um script [Rhai](docs/CODIGO.md) redesenha a janela inteira, muda o
  tema sozinho e reage a eventos. Roda isolado: sem arquivos, sem rede e sem ver chaves ou senhas.
- **Escudo** (Configurações): os membros só conseguem responder ao que este computador começou.
- Download não atrasa jogo: cada programa tem a sua fila de envio.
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

## Modo Radmin

Opcional; o padrão é a rede P2P própria. Usa o núcleo do
[OpenRad](https://github.com/gringoestrangeiro/openrad) (MIT, cópia em `crates/openrad`).

- É um cliente **não oficial**: registra um dispositivo novo nos servidores da Famatech,
  que veem seu IP e as redes em que você entra. Confira os termos deles.
- Os membros se ligam por P2P quando possível. **Configurações > Conexão nas redes
  Radmin** permite usar só relay.
- Desligue o Radmin VPN oficial antes: os dois disputam a faixa `26.0.0.0/8`.
- Sem chat, busca de redes públicas ou aprovação de pedidos.

## Limites conhecidos

- As regras do dono são assinadas e aplicadas por cada membro, sem servidor. Um expulso
  que saiba a senha pode voltar com outra identidade; feche a entrada para impedir.
- A posse fica na configuração do dispositivo que criou a rede: sem ela, não há como
  recuperar. Não dá para trocar a senha; crie outra rede. Use senhas longas.
- Quem entra confia no primeiro dono que os outros membros apresentarem.
- Só IPv4 (camada 3). Usa a mesma faixa de IP do Tailscale; não ligue os dois juntos.
- Descobrir membros exige internet, mesmo na mesma LAN.
- No Linux e no macOS, buscas de partida enviadas a `255.255.255.255` podem sair pela
  placa física; nesse caso, conecte pelo IP do amigo.
- No Linux não há ícone na bandeja: fechar a janela desliga a VPN.

## Compilar

`cargo build --release`. Testes: `cargo test -p malha-core -p openrad`.

Licença MIT.
