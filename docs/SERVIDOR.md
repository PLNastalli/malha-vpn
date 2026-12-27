# Servidor próprio e convites

O servidor da Malha guarda as redes, os membros, os IPs e os convites, e diz a cada
membro onde encontrar os outros. O tráfego vai direto entre os membros. Quando a
ligação direta não é possível, passa pelo relay do servidor, sempre cifrado de ponta
a ponta: o servidor não tem as chaves dos dispositivos e não consegue ler nada.

Com um servidor próprio alcançável, nada depende dos servidores públicos. Para
garantir isso no aplicativo, ligue **Configurações > Só meus servidores**.

## Três formas de hospedar

**1. No aplicativo.** Rede > Hospedar servidor > Ligar servidor. Fica no ar enquanto
a Malha estiver aberta e volta sozinho se cair.

**2. Como serviço do sistema**, para iniciar com o computador:

    sudo malha-server servico instalar      # ou: sudo malha servidor servico instalar
    sudo malha-server --dados /var/lib/malha-server config --endereco vpn.exemplo.com

No Linux usa systemd, com usuário próprio e sem root. Para tirar: `servico remover`
(os dados ficam).

**3. Com Docker:**

    docker compose run --rm malha config --nome "Minha VPN" --endereco vpn.exemplo.com
    docker compose up -d
    docker compose exec malha malha-server rede criar Jogos
    docker compose exec malha malha-server convite criar Jogos --validade 7d

Com HTTPS automático (relay e links web), aponte o domínio para a máquina e use:

    DOMINIO=vpn.exemplo.com docker compose --profile https up -d
    docker compose exec malha malha-server config \
        --relay-url https://vpn.exemplo.com --web-url https://vpn.exemplo.com

## Portas

| Porta | Uso | Precisa abrir? |
|---|---|---|
| 7878/UDP | coordenação e descoberta de endereço | sim |
| 7879/TCP | relay | sim, para quem não consegue ligação direta |
| 7880/TCP | página dos convites | só se usar links web |

O relay em `http://` é seguro para o conteúdo, que já vai cifrado, mas quem observa a
rede vê quais dispositivos usam o relay. Com HTTPS isso também some.

**Atrás de CGNAT**, sem porta aberta, o servidor precisa de um ponto de encontro
alcançável: `config --relay-apoio publico` usa os relays do projeto iroh;
`--relay-apoio http://outro.exemplo.com:7879` usa o relay de um servidor Malha seu
que tenha porta aberta. Nesse outro, ligue `config --relay-aberto true`, porque ele
precisa atender quem ainda não é usuário dele. O relay de apoio só vê tráfego cifrado.

## Administrar

Tudo pode ser feito na janela **Servidores** do aplicativo ou no terminal:

    malha-server status | usuarios | eventos
    malha-server usuario banir <id>
    malha-server rede listar | criar | excluir | membro | papel | ip | pedidos | aprovar
    malha-server convite criar <rede> --validade 12h --usos 5 --senha --aprovar
    malha-server convite listar <rede> ; malha-server convite revogar <rede> [id]
    malha-server exportar copia.json ; malha-server importar copia.json

A linha de comando só funciona na máquina do servidor, com a chave `admin.key`. Para
administrar de outro dispositivo, dê poder ao ID dele (Ajuda > Sobre):
`malha-server usuario admin <id>`.

## Convites

O link leva a identidade do servidor, onde achá-lo e um segredo aleatório de 128 bits.
Nunca leva senha nem chave. O servidor guarda só o hash do segredo, por isso o link
completo aparece uma única vez.

- Quem confere validade, usos, senha e banimento é o servidor, num passo só: duas
  pessoas não conseguem usar a última vaga ao mesmo tempo.
- O link só abre se o servidor provar a identidade que está nele.
- Abrir um link mostra a prévia e pede confirmação. Um servidor desconhecido nem é
  consultado antes disso.
- Só o dono (ou quem administra o servidor) faz convites que dão o papel de administrador. O
  convite para de valer se quem o criou perder o direito de convidar.
- Expulsar ou banir troca a chave da rede para os que ficam. Banir do servidor também desliga
  a pessoa do relay na hora.
- O aplicativo confere a faixa de IP que o servidor pede: só faixas privadas, e nunca a da sua
  rede local.
- Cada endereço de origem pode manter até 32 conexões sem se apresentar, e a senha do servidor
  aceita 30 tentativas por minuto, somando todo mundo.

Redes P2P comuns (nome e senha, sem servidor) não têm convites: sem um servidor não
há quem conte usos, revogue ou valide, e um link precisaria carregar a senha.

## O que guardar

`estado.json`, `servidor.key` e `admin.key`, na pasta de dados. Sem a mesma
`servidor.key`, os convites e clientes antigos não reconhecem o servidor. A cópia de
`exportar` tem os segredos das redes, mas não as chaves.

## Limites conhecidos

- Banir vale para a identidade do dispositivo. Quem apagar os dados ganha outra e pode
  usar um convite aberto; para barrar, use aprovação manual ou convites de uso único.
- Quem administra o servidor escolhe quem participa: pode incluir um dispositivo seu
  numa rede. Use servidores em que você confia.
- Os IPs virtuais são IPv4. O transporte usa IPv4 e IPv6.
