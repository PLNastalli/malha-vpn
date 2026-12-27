// Tudo o que você escrever aqui aparece na janela da Malha na hora.
// Aperte "Ajuda" para ver todas as peças, propriedades e ações.

fn janela(app) {
    [
        menu(),
        estado(),
        linha([
            botao("Criar rede", "criar_rede") + #{ cresce: true },
            botao("Conectar", "conectar_rede") + #{ cresce: true },
        ]) + #{ vao: 8, padding: 10 },
        redes(),
    ]
}

// Avisa quando alguém entra. Apague se não quiser.
fn evento(app, nome, dados) {
    if nome == "membro_entrou" {
        return acao("avisar", `${dados.nome} entrou na rede`);
    }
}
