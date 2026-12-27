# Progresso: servidor próprio, convites e celular

Registro para retomar o trabalho. Marque só o que está testado.

## Arquitetura

- **Servidor** (`crates/server`, binário `malha-server`): guarda redes, membros, IPs e convites, e
  roda um relay. Não vê o tráfego: os membros se conectam direto, com QUIC cifrado ponta a ponta.
- **Identidade**: a chave do dispositivo, provada pelo TLS. O servidor também tem uma; ela vai
  dentro do convite, e o cliente recusa outro servidor no mesmo endereço.
- **Protocolo** (`crates/core/src/hub.rs`): ALPN `malha-server/1`, um pedido por fluxo QUIC.
- **Rede do servidor**: segredo aleatório entregue só aos membros e trocado quando alguém é
  removido. O motor usa o mesmo protocolo `malha/1` das redes P2P.

## Etapas

- [x] 1. Servidor, CLI, relay e convites
- [x] 2. Aplicativo: servidores, painel, convites, QR e `malhavpn://`
- [x] 3. Android: compila e abre no emulador (veja `docs/TESTES.md`)
- [x] 4. iOS: compila e abre no simulador; a VPN falta testar num aparelho
- [ ] 5. Matriz de testes entre plataformas, em aparelhos reais
