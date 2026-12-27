# O que foi testado

Resultados da versão 0.2.0. O que não está aqui como testado não foi testado.

## Automático, a cada mudança

| O quê | Onde |
|---|---|
| Motor, Radmin, scripts e servidor (205 testes) | Linux; motor, Radmin e servidor também em Windows e macOS |
| Adaptador de rede real: criar, trocar IP, passar pacotes | Linux, Windows, macOS |
| Convites: válido, expirado, revogado, esgotado, com senha, aprovação e tentativas em massa | servidor e clientes reais no mesmo computador |
| Dois clientes disputando a última vaga de um convite | idem |
| Ligação direta, só pelo relay do servidor, e servidor atrás de CGNAT com relay de apoio | idem |
| Isolamento entre redes, broadcast, banimento (também no relay) e dados após reiniciar | idem |
| Um endereço com 40 conexões sem apresentação não tira a vaga dos outros | idem |
| Núcleo do celular: convite, adaptador aberto por fora, duas redes, troca de adaptador, volta com a mesma identidade, banimento | Linux, com adaptador real |
| Servidor como serviço: instala, volta depois de ser morto, remove | Linux (systemd) |
| Imagem Docker: sobe, cria rede, mantém os dados | Linux |
| Janela do aplicativo abre | Linux |
| Aplicativo Android abre, liga a VPN e cria o adaptador | emulador, Android 14 |
| Aplicativo iOS compila para aparelho e abre | simulador |

## Desempenho

Dois motores no mesmo computador, num espaço de rede isolado, com a linha imitada pelo `netem` do
Linux. Medições de 4 s, a versão anterior (`main` antes da 0.2.0) contra esta. O "jogo" são pacotes
pequenos enviados junto com a carga, que sempre pede mais do que a linha comporta.

| Situação | Versão | Vazão (Mbit/s) | Jogo, mediana | Jogo, p95 | Perda do jogo |
|---|---|---|---|---|---|
| Linha de 20 Mbit/s, 15 ms por sentido | anterior | 18 | 147 a 152 ms | 314 a 381 ms | 7 a 12% |
| | 0.2.0 | 17,2 a 17,5 | 25 a 26 ms | 44 a 45 ms | 0% |
| Linha de 100 Mbit/s, 10 ms | início da 0.2.0 | 91 | 31 ms | 50 ms | 0% |
| | 0.2.0 | 88 a 89 | 15 ms, e 60 ms numa de duas medições | 26 a 85 ms | 0% |
| Sem limite, 2000 Mbit/s oferecidos | anterior | 1501 a 1765 | 0,1 a 0,2 ms | 0,3 a 0,4 ms | 0% |
| | 0.2.0 | 1411 a 1553 | 0,2 ms | 0,3 a 0,5 ms | 0% |

A linha sem limite foi medida um pouco antes do último ajuste do controle de atraso.

O ganho vem de manter curta a fila do roteador: o que excede espera na fila da Malha, onde o jogo
passa na frente. **O custo:** uma transferência grande pela Malha cede espaço a outro programa que
encha a mesma linha. Numa linha de 40 Mbit/s dividida por 20 s com a versão anterior da Malha, a
nova ficou com 4 a 5 Mbit/s e a outra com 31; duas anteriores dividem por igual, 17 e 18. Duas novas
dividiram 14 a 21 para cada, com o jogo em 24 a 30 ms.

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
