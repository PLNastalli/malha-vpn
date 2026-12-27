# Interface por código

Abra Sistema > Código. O que você digita vale na hora e fica em `interface.rhai`, na pasta de
configuração; dá para editar com qualquer programa. A linguagem é Rhai (https://rhai.rs/book).

Se algo quebrar, o último código que funcionou continua na tela. O botão direito na barra de
título sempre abre o menu Sistema. Para abrir sem o script: `MALHA_SEGURO=1 malha`.

## Funções que a Malha chama

    fn janela(app)               devolve a lista de peças da janela
    fn aparencia(app, tema)      muda o tema e devolve ele
    fn evento(app, nome, dados)  devolve ações: avisar, nota, guardar

Todas são opcionais. Eventos: `membro_entrou`, `membro_saiu` (dados: nome, ip, id),
`mensagem` (dados: nome, texto), `conectou`, `caiu`.

## Dados em `app`

    app.nome  app.ip  app.radmin_ip  app.idioma
    app.ligada  app.online  app.iniciando  app.escudo
    app.hora.h  app.hora.m  app.hora.s
    app.vars          o que você guardou com a ação guardar
    app.redes         lista: id, nome, tipo ("p2p" ou "radmin"), ativa, dono, membros
    membros           lista: id, nome, ip, online, ping, canal, dono, recebido, enviado

## Peças

    texto("oi")   botao("Ligar", "ligar")   imagem("/caminho/foto.png")
    icone("power")          também: chat, mesh, shield
    linha([...])   coluna([...])   caixa([...])
    espaco()   separador()
    menu()   estado()   energia()   redes()      as peças originais

Some propriedades com `+`:

    texto("oi") + #{ cor: "#ff8800", tamanho: 20, negrito: true }

## Propriedades

    cor  fundo  borda            cores "#rrggbb"
    fundo2                       segunda cor de um degradê
    tamanho  negrito  fonte      texto
    largura  altura  cresce      medidas em pixels; cresce ocupa o que sobra
    padding  margem  vao  canto  espaços e cantos
    alinhar  distribuir          "inicio", "centro", "fim" (distribuir: também "entre")
    x  y                         posição fixa dentro da caixa
    opacidade  rolar             0 a 1; true para ter rolagem
    clique  valor_clique         ação, ou nome de uma função sua

## Ações

    "ligar"  "criar_rede"  "conectar_rede"  "configuracoes"  "personalizar"
    "codigo"  "conversas"  "sobre"  "sair"
    acao("copiar", texto)        acao("conversar", id do membro ou da rede)
    acao("alternar_rede", id)    acao("escudo", true)
    acao("avisar", texto)        notificação do sistema
    acao("nota", texto)          aviso dentro da janela
    acao("guardar", #{ x: 1 })   guarda em app.vars

Exemplo de contador:

    fn janela(app) {
        let n = app.vars.n ?? 0;
        [ botao(`Cliques: ${n}`, "somar") + #{ valor_clique: n } ]
    }
    fn somar(app, n) { acao("guardar", #{ n: n + 1 }) }

## Tema

`tema.colors` aceita: bg, bar, card, header, hover, popup, border, text, dim, accent, logo,
status, power, ring, off, warn, button, button_text, field, signal, relay, chat, star.
E `tema` aceita: font, text, radius, row, knob, gap, opacity, card_opacity, image,
image_opacity, title, subtitle, show_logo, show_menu, show_ip, show_member_ip, show_signal,
show_star, show_chat, show_offline, gradient, light.

## Segurança

O script não lê arquivos, não acessa a internet e não vê chaves nem senhas. Ele vê nomes e IPs
da rede. Sem um clique seu, só pode avisar, mostrar nota e guardar valores.
`print("...")` aparece embaixo do editor.
