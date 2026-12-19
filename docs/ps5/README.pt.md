# FasterMP no PS5

*[English](README.md) | [Español](README.es.md) | Português (Brasil)*

Um PS5 com jailbreak pode entrar nos mesmos servidores do FasterMP que os jogadores de PC. Você envia **um único arquivo**, `sixm-bridge-ps5.elf`. Ele leva junto a parte do jogo (Leonida Duo) e a instala sozinho. **Você não precisa procurar nem enviar um payload do Leonida Duo separado.**

## O que você precisa

- Um PS5 com jailbreak, com um carregador de ELF ouvindo na porta 9021 e o ps5debug-NG carregado. Qual firmware serve depende do seu jailbreak; o repositório não lista versões, então pergunte no canal de ajuda do PS5 no [Fluxer](https://fluxer.gg/5G405E0X).
- Sua própria cópia do jogo, versão PPSA38500 01.002.001 exata.
- Um enviador de payloads (qualquer ferramenta que envie um arquivo para a porta 9021).
- Nenhum outro menu de mods do GTA carregado. A parte do jogo não entra se houver um.
- Um jeito de colocar um arquivo de texto na pasta `/data` do console (por exemplo, FTP).

## Pegue o arquivo

1. Abra a [última versão](https://github.com/traidy2222/FasterMP/releases/latest).
2. Baixe `sixm-bridge-ps5.elf` e `sixm-bridge-ps5.elf.sha256`.
3. Confira o arquivo com o `.sha256`.

Versões de teste de um pull request vêm do CI: o artefato `sixm-bridge-ps5` do workflow `ps5`, guardado por 7 dias. Use a versão publicada, a menos que peçam para testar outra.

## Envie

1. Crie `/data/sixm-bridge/args.txt` no console, uma configuração por linha (`#` começa um comentário):
   ```
   # o servidor: endereço[:porta]
   203.0.113.5:30120
   # a impressão digital do certificado do servidor (aparece na lista de servidores)
   --fp
   0123abcd...64 caracteres hex...
   --name
   PS5 Player
   --key
   ps5.key
   ```
2. Inicie o jogo e entre no mundo.
3. Envie `sixm-bridge-ps5.elf` para a porta 9021 com seu enviador de payloads.
4. Espere alguns segundos. A ponte instala a parte do jogo e entra no servidor. Se você enviou antes de o jogo estar pronto, ela tenta de novo a cada 30 segundos.

Você envia uma vez. Quando um servidor passa para uma versão mais nova, a ponte se atualiza sozinha.

## Escolher e entrar em um servidor

O servidor e seu nome vêm do `args.txt`. A lista de servidores é uma página web: em um celular na mesma rede abra `http://<IP-do-PS5>:30182/?t=<token>`. O token está em `/data/sixm-bridge/bridge.log`. Seu nome sempre termina em ` [PS5]`.

Teste primeiro no seu próprio servidor. Não use duas pontes com a mesma chave: elas se expulsam.

## O que funciona e o que ainda não

- Funciona: andar, dirigir, outros jogadores e suas roupas, chat com o teclado do PS5 (L1 + Direita; Círculo fecha), painéis e avisos dos scripts do servidor, menus web mostrados como listas para o controle.
- Voz: só se `--ps5-voice` estiver no `args.txt`. Segure o touchpad para falar.
- Ainda não: bater em jogadores de PC, agachar e a lista de servidores na TV (use a página do celular).
- Ainda não testado em console: os menus web.

## Erros comuns

Leia `/data/sixm-bridge/bridge.log` (por FTP). Também `/data/leonida_loader.log`.

| Você vê | O que significa |
|---|---|
| `unknown option ... one item per line` | Uma opção e seu valor estão na mesma linha do `args.txt`. Coloque cada um na sua própria linha, como acima. |
| `game side: installed` | Deu certo. |
| `game side: GTA isn't running yet; sending it again in 30 s` | Entre no mundo. Ela tenta de novo sozinha. |
| `game side: no answer ... is ps5debug-NG loaded?` | Carregue o ps5debug-NG e envie o arquivo de novo. |
| `game side: the ELF loader ... didn't take it` | O carregador da porta 9021 não aceita o arquivo. Verifique-o ou envie o arquivo à mão. |
| `watchdog: main loop stuck` | A ponte para de andar. Após 60 segundos ela se encerra sozinha. O repositório não tem correção para isso: mande o `bridge.log` para o canal de ajuda do PS5. |

## Como reportar um bug

1. Diga o que você fez, o que esperava e o que aconteceu. Inclua a versão do jogo e qual enviador de payloads você usa.
2. Anexe o `bridge.log` (e `/data/leonida_loader.log` se a parte do jogo falhou).
3. Tire antes seu endereço IP, nomes e chaves do texto.
4. Poste no canal bug-reports do Fluxer, ou abra uma [issue no GitHub](https://github.com/traidy2222/FasterMP/issues).

Mais detalhes (em inglês): [README da ponte](../../apps/ps5-bridge/README.md).
