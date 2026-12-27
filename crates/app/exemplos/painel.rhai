// Um painel feito do zero, sem usar as peças prontas da Malha.

fn janela(app) {
    let online = 0;
    let cartoes = [];
    for rede in app.redes {
        for m in rede.membros {
            if m.online { online += 1; }
            cartoes.push(membro(m, rede));
        }
    }
    [
        coluna([
            linha([
                texto(app.nome) + #{ tamanho: 22, negrito: true },
                espaco(),
                texto(relogio(app.hora)) + #{ tamanho: 22, cor: "#7fd4e4" },
            ]),
            linha([
                numero(online, "online"),
                numero(app.redes.len(), "redes"),
                numero(if app.online { "OK" } else { "--" }, "internet"),
            ]) + #{ vao: 8 },
            linha([
                botao(if app.ligada { "Desligar" } else { "Ligar" }, "ligar") + #{
                    cresce: true, fundo: if app.ligada { "#8a3b45" } else { "#2f8f5b" } },
                botao("Copiar IP", acao("copiar", app.ip)) + #{ cresce: true },
                botao("Rede +", "conectar_rede") + #{ cresce: true },
            ]) + #{ vao: 6 },
        ] + cartoes) + #{ vao: 10, padding: 12, rolar: true, cresce: true },
    ]
}

fn numero(valor, nome) {
    coluna([
        texto(valor) + #{ tamanho: 24, negrito: true, cor: "#7fd4e4" },
        texto(nome) + #{ cor: "#93a0ae" },
    ]) + #{ cresce: true, padding: 10, canto: 10, fundo: "#1b2838", alinhar: "centro" }
}

fn membro(m, rede) {
    let cor = if !m.online { "#5b6675" } else if m.ping < 60 { "#3ccf6e" } else { "#e0a526" };
    linha([
        caixa([]) + #{ largura: 10, altura: 10, canto: 5, fundo: cor },
        coluna([
            texto(m.nome) + #{ negrito: true },
            texto(`${rede.nome}  ${m.ip}`) + #{ cor: "#93a0ae", tamanho: 11 },
        ]) + #{ cresce: true },
        texto(if m.online { `${m.ping} ms` } else { "offline" }) + #{ cor: cor },
    ]) + #{
        vao: 10, padding: 10, canto: 10, fundo: "#16202c", alinhar: "centro",
        clique: acao("copiar", m.ip),
    }
}

fn relogio(h) {
    let dois = |n| if n < 10 { `0${n}` } else { `${n}` };
    dois.call(h.h) + ":" + dois.call(h.m)
}
