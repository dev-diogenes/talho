# Talho

Divide um modelo 3D em peças para imprimir: por cor, por borda ou com um plano. Roda no
computador, sem internet. Abre STL, OBJ e 3MF; exporta STL (um por peça) e 3MF (um arquivo,
peças separadas e coloridas).

Para usar: abra o `Talho.exe` e arraste o modelo para a janela.

## Na tela

| Ação | Como |
| --- | --- |
| Girar, mover, aproximar | botão direito, Shift + arrastar, roda |
| Ver as linhas de todas as peças | segurar Ctrl |
| Ver só uma peça, com as linhas dela | Ctrl com o mouse em cima (na tela ou na lista) |
| Pegar a cor de uma peça | Ctrl + clique |
| Afastar as partes e continuar pintando | Explodir (tecla E) |
| Girar, balde, pincel | teclas 1, 2, 3 |
| Desfazer, refazer | Ctrl+Z, Ctrl+Y |
| Sair da prévia ou do corte | Esc |

## Etapas

1. **Cores e regiões**: da maior para a menor. "Pintar também por dentro" leva a cor às dobras
   escondidas e ao verso de paredes finas.
2. **Achar bordas**: separa a figura nos vales. "Só dentro de…" mostra ao vivo como a cor
   escolhida ficaria dividida. "Juntar pequenas" junta às vizinhas tudo o que for menor que a
   parte mínima.
3. **Suavizar a fronteira** entre as cores.
4. **Dividir pela cor**: cada região vira uma peça fechada.
5. **Cortar com plano**: deitado, de lado, de frente ou riscando uma linha na tela. Com uma peça
   escolhida, corta só ela.
6. **Pinos**: pino e furo, ou pino solto com furo nos dois lados. Automático em todas as juntas
   ou um por clique na face de corte.
7. **Peças**: marcar, conferir e exportar.

## Para mexer no código

Rust, com as ferramentas em `E:\Claude\_rust`.

    sh compilar.sh build --release      # gera target/release/talho.exe
    sh compilar.sh test --lib           # testes
    sh compilar.sh run --release --example medir -- modelo.stl

`src/*.rs` é a parte de geometria, sem janela; `src/janela/` e `src/gpu.rs` são a tela.
Programa próprio, escrito do zero. Não usa código nem arquivos do Rivlo3D.
