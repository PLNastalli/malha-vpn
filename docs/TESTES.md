# O que foi testado

Resultados da versão 0.2.0. O que não está aqui como testado não foi testado.

## Automático, a cada mudança

| O quê | Onde |
|---|---|
| Motor, Radmin, scripts e servidor (198 testes) | Linux; motor, Radmin e servidor também em Windows e macOS |
| Adaptador de rede real: criar, trocar IP, passar pacotes | Linux, Windows, macOS |
| Convites: válido, expirado, revogado, esgotado, com senha, aprovação e tentativas em massa | servidor e clientes reais no mesmo computador |
| Dois clientes disputando a última vaga de um convite | idem |
| Ligação direta, só pelo relay do servidor, e servidor atrás de CGNAT com relay de apoio | idem |
| Isolamento entre redes, broadcast, banimento e dados após reiniciar | idem |
| Núcleo do celular: convite, adaptador aberto por fora, duas redes, troca de adaptador, volta com a mesma identidade, banimento | Linux, com adaptador real |
| Servidor como serviço: instala, volta depois de ser morto, remove | Linux (systemd) |
| Imagem Docker: sobe, cria rede, mantém os dados | Linux |
| Janela do aplicativo abre | Linux |
| Aplicativo Android abre, liga a VPN e cria o adaptador | emulador, Android 14 |
| Aplicativo iOS compila para aparelho e abre | simulador |

## Desempenho

Dois motores no mesmo computador, num espaço de rede isolado, três medições de 4 s cada,
alternando a versão anterior (`main` antes da 0.2.0) e esta. O "jogo" são pacotes pequenos
enviados junto com a carga.

| Situação | Versão | Vazão (Mbit/s) | Jogo, mediana | Jogo, p95 | Perda do jogo |
|---|---|---|---|---|---|
| Sem limite, 2000 Mbit/s oferecidos | anterior | 1999 | 0,1 ms | 0,2 a 0,7 ms | 0% |
| | 0.2.0 | 1999 | 0,1 ms | 0,4 a 0,7 ms | 0% |
| Linha de 20 Mbit/s e 15 ms, 40 oferecidos | anterior | 18,0 | 145 a 152 ms | 355 a 372 ms | 8 a 13% |
| | 0.2.0 | 18,0 | 147 a 152 ms | 367 a 376 ms | 10 a 13% |
| Mesma linha, sem carga | as duas | — | 15,1 ms | 15,2 ms | 0% |

A diferença entre as versões está dentro da variação das medições. Numa linha totalmente ocupada
por mais dados do que ela suporta, o jogo ainda sofre atraso e perda.

Repetir: `cargo run --release -p malha-core --example medir -- <Mbit/s> <segundos>`.

## Não testado

- Android e iPhone físicos; consumo de bateria; troca real entre Wi-Fi e 4G/5G; leitura do QR Code
  pela câmera (o decodificador foi testado com imagens).
- A VPN no iOS: o simulador não a suporta, e um aparelho exige conta paga da Apple.
- Conexão entre sistemas diferentes, como Windows com Android. O protocolo e o núcleo são os
  mesmos, mas a matriz completa pede vários aparelhos.
- NATs e CGNAT de operadoras reais. O CGNAT foi simulado bloqueando a entrada.
- Minecraft Java e Bedrock, e outros jogos.
- Serviço do servidor no Windows e no macOS; HTTPS automático com um domínio real.
- Auditoria de segurança externa.
