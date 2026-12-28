# Talho

Divide um modelo 3D em peças para imprimir: por cor, por borda ou com um plano.
Roda no computador, sem internet. Abre STL, OBJ e 3MF; exporta STL (um por peça)
e 3MF (um arquivo, peças separadas e coloridas).

Feito em Rust, com [egui](https://github.com/emilk/egui) na interface.

## Como funciona

1. Pinte as cores e regiões, por balde ou pincel.
2. Ache as bordas: o programa separa a figura nos vales.
3. Suavize a fronteira entre as cores.
4. Divida pela cor (cada região vira uma peça fechada) ou corte com um plano.
5. Coloque pinos e furos nas juntas.
6. Confira as peças e exporte.

Atalhos e detalhes em [LEIA-ME.md](LEIA-ME.md).

## Compilar

Com o Rust instalado:

    cargo build --release
    cargo test --release --lib

O executável sai em `target/release/`.
