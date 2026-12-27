// Mantém a janela original, mas o tema muda sozinho.

fn aparencia(app, tema) {
    // De noite escurece; de dia clareia o fundo.
    if app.hora.h >= 19 || app.hora.h < 6 {
        tema.colors.bg = "#05080d";
        tema.colors.card = "#141b26";
        tema.colors.header = "#141b26";
    }
    // O botão mostra a conexão: verde com amigos online, azul sozinho.
    let amigos = 0;
    for rede in app.redes {
        for m in rede.membros { if m.online { amigos += 1; } }
    }
    if amigos > 0 {
        tema.colors.power = "#23a55a";
        tema.colors.status = "#23a55a";
    }
    tema.subtitle = if amigos > 0 { `${amigos} on` } else { "VPN" };
    tema
}

fn evento(app, nome, dados) {
    if nome == "membro_entrou" { return acao("avisar", `${dados.nome} chegou!`); }
    if nome == "membro_saiu" { return acao("avisar", `${dados.nome} saiu`); }
}
