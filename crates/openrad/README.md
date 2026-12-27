# openrad (cópia reduzida)

Núcleo do [OpenRad](https://github.com/gringoestrangeiro/openrad), revisão
`d4314faea60fb88d632e133e971edb01a630e039`, licença MIT (veja `LICENSE`).
Copyright (c) 2026 estrangeiro, asimplestray e colaboradores.

Mudanças em relação ao original:

- fica só a biblioteca de protocolo; saíram serviço, CLI, desktop e instalador;
- `tap.rs` foi reescrito: os quadros Ethernet passam por canais, sem driver TAP,
  o que também permite rodar no macOS;
- `runtime.rs` recebe esse canal em `Options::interface`.
