```
               __
              / _)   treex
     _.----._/ /     short arms, parallel worktrees.
    /         /      let the AI do the heavy lifting.
 __/ (  | (  |
/__.-'|_|--|_|
```

# treex

> **Short arms, parallel worktrees.** Let AI agents do the heavy lifting inside tmux.

🇺🇸 [Read in English](README.md)

O T-Rex tem braço curto e não consegue digitar muito, então põe vários agentes para trabalhar por ele. O nome junta **tree** (git worktrees) com **x** (execução em paralelo, com o tmux multiplexando).

O `treex` mostra as worktrees do repositório numa lista à esquerda e um terminal de verdade à direita. Cada worktree tem o seu próprio `claude`, e todos continuam rodando em segundo plano enquanto você alterna entre eles.

```
┌ worktrees ───────────────────┬ feat-x · claude ────────────────────────┐
│ repo  3 wt 1! 1⠹             │                                         │
│ + nova worktree  n           │   claude rodando em ../repo-wt/feat-x   │
│ ! main                    2m │                                         │
│   pede permissão 1M          │                                         │
│   Bash: npm run migrate      │                                         │
│▌⠹ feat-x ◀               40s │                                         │
│   3M main↑2 $                │                                         │
│ ○ fix-bug                    │                                         │
│                              │                                         │
│enter claude  m menu  n nova  │                                         │
└──────────────────────────────┴─────────────────────────────────────────┘
 🦖 treex  main pede permissão · C-] vai                       C-q lista
```

## Instalação

Requer [tmux](https://github.com/tmux/tmux) 3.2+, git e o [Claude Code](https://claude.com/claude-code) (`claude`) no PATH.

| plataforma | binário | tmux |
|---|---|---|
| macOS (Apple Silicon e Intel) | sim | `brew install tmux` |
| Linux (x86_64 e arm64, qualquer distro) | sim, estático | `sudo apt install tmux` ou o gerenciador de pacotes da sua distro |
| Windows 10/11 | pelo [WSL](https://learn.microsoft.com/windows/wsl/install), com o binário de Linux | dentro do WSL: `sudo apt install tmux` |

Não há versão nativa para Windows, porque o tmux não roda nele. No WSL, instale também o git e o `claude` lá dentro.

Para instalar a última [release](https://github.com/antunius/treex/releases) em `~/.local/bin`:

```sh
curl -fsSL https://raw.githubusercontent.com/antunius/treex/main/install.sh | sh
```

Ou compile com Rust 1.85+:

```sh
cargo install --git https://github.com/antunius/treex
# ou, a partir de um clone:
cargo install --path .
```

Se quiser um comando ainda mais curto, crie um alias: `alias tx=treex`.

### Atualizações

Sempre que abre, o `treex` procura um [release](https://github.com/antunius/treex/releases) mais novo. Se houver, ele baixa, confere o checksum, troca o próprio binário e abre já na versão nova. Os claudes e shells em execução não são afetados; só a lista reinicia. Sem internet, ou se o GitHub demorar mais de 2 segundos para responder, ele simplesmente abre.

Para pular uma vez, rode `treex --no-update`. Para desligar, coloque `auto_update = false` na config. Builds dentro de `target/` nunca se atualizam.

## Uso

Dentro de qualquer repositório git, rode `treex` (ou `treex --repo <path>`).

Na primeira execução, o `treex` pergunta o idioma (English ou Português). Rode `treex --setup` para escolher de novo.

### Na lista (esquerda)

No topo da lista fica o item **`+ nova worktree`**: Enter ou clique nele cria uma worktree nova. Digite o nome da branch e depois escolha a base na lista de branches locais e remotas (`main` vem primeiro). Use ↑/↓ e Enter ou clique; digitar filtra a lista, e também dá para usar uma tag ou commit.

**Enter** entra direto no claude da worktree e o inicia se for preciso. Com o mouse, o primeiro clique seleciona e o segundo entra. Navegar pela lista nunca inicia um claude: o painel direito só acompanha worktrees que já têm um aberto.

**`m`** (ou clique direito) abre o **menu de ações**:

| tecla | ação |
|---|---|
| `c` | entrar no claude (numa linha de agente: nesse agente) |
| `s` | abrir o shell |
| `a` | iniciar outro agente claude nesta worktree, rodando em paralelo |
| `e` | renomear o agente; um nome vazio volta ao padrão |
| `x` | fechar o agente (pergunta antes se ele ainda estiver rodando) |
| `o` | abrir na IDE (padrão: IntelliJ) |
| `p` | pull (`--ff-only`; usa o upstream ou `origin <branch>`), roda em background |
| `f` | fetch do origin, também em background |
| `R` | reiniciar o agente do zero, sem mexer no shell nem nos outros agentes |
| `y` | copiar o caminho da worktree (veja [Notas por plataforma](#notas-por-plataforma)) |
| `F` | abrir no gerenciador de arquivos (Finder, Explorer no WSL ou `xdg-open`) |
| `d` | deletar a worktree (não aparece na principal); antes, lista o que seria perdido |

No menu: ↑/↓ e Enter, a letra do item, ou clique. Esc ou clique fora fecha. As letras do menu também funcionam direto da lista.

Outras teclas da lista:

| tecla | ação |
|---|---|
| `↑/↓` `j/k`, roda do mouse | seleciona; o painel da direita acompanha se a worktree já estiver aberta |
| `Enter` | entra no claude |
| `m` `Espaço`, clique direito | menu de ações |
| `Tab` `→` | entra no último terminal usado, claude ou shell |
| `t` | alterna claude ⇄ shell no painel direito |
| `n` | nova worktree |
| `w` | pula para o próximo agente que precisa de você (parado primeiro, depois terminado e ainda não visto; quem espera há mais tempo vem antes) |
| `/` | filtra por nome (Enter mantém o filtro, Esc limpa) |
| `?` | teclas e legenda |
| `r` | atualiza o status git |
| `q` | sai (detach); tudo continua rodando, e `treex` volta ao mesmo ponto |
| `Q` | encerra a sessão inteira, matando todos os claudes |

### No terminal (direita)

| tecla | ação |
|---|---|
| `Ctrl-q` | volta para a lista |
| `Ctrl-t` | alterna entre claude e shell |
| `Ctrl-]` | vai ao próximo agente que precisa de você, na mesma ordem do `w`; repita para passar por todos |

Quando um agente fora da vista passa a precisar de você, o terminal toca o bell uma vez e a barra inferior mostra o nome dele. As linhas nunca mudam de ordem.

O mouse funciona: clicar num lado muda o foco.

Cada worktree tem um Claude pequeno que encena o estado dele:
- correndo (laranja): trabalhando.
- pulando (vermelho), com `?`: faz uma pergunta; com `!`: pede permissão ou deu erro.
- de pé (verde), com `●`: terminou e você ainda não viu.
- dormindo (apagado), com um `z`: terminou ou ocioso, já visto.
- de pé (azul fraco): rodando sem status (aberto antes dos hooks).
- `○`: sem claude, ou o claude parou.

Com `mascot = false`, ou com a lista mais estreita que 26 colunas, as worktrees mostram os ícones pequenos abaixo. As linhas de agente sempre usam esses ícones.

Legenda da lista:
- `⠹` (girando, amarelo): o claude está trabalhando.
- `!` (vermelho): o claude está parado: pede permissão, faz uma pergunta ou deu erro.
- Abaixo de um agente que precisa de você: uma linha do que ele disse ou quer rodar.
- `●` verde forte: terminou e você ainda não viu; verde fraco: terminou ou ocioso, já visto.
- `●` azul fraco: claude rodando sem status (aberto antes dos hooks; `R` reinicia com eles).
- `○`: sem claude, ou o claude parou.
- `1m`, `23s`: há quanto tempo o claude está no estado atual.
- A linha da worktree mostra o agente que mais precisa de você; cada linha de agente mostra o próprio estado.
- `2/3 agentes`: a worktree tem vários agentes, 2 deles ainda rodando.
- `◀`: worktree que está no painel direito.
- `3M`: arquivos modificados.
- `main↑2↓1`: commits à frente / atrás da base de onde a worktree saiu (a branch padrão quando nenhuma foi guardada).
- `⇡2 ⇣1`: commits à frente / atrás do upstream.
- `$`: a worktree tem um shell aberto.

O cabeçalho conta os agentes esperando (`1!`), terminados sem ver (`1●`) e trabalhando (`1⠹`). Abaixo da lista, o status da worktree selecionada aparece por extenso.

### Agentes em paralelo

Uma worktree pode rodar mais de um `claude` ao mesmo tempo. Aperte `a` nela, ou escolha **Novo agente** no menu, e o treex inicia outro agente na mesma pasta e o mostra à direita. Os agentes são numerados: o primeiro é `claude`, os seguintes `claude 2`, `claude 3` e assim por diante. Um número não é reaproveitado enquanto houver um maior vivo.

Quando a worktree tem dois ou mais agentes, cada um ganha uma linha própria abaixo dela:

```
● main ◀
  3/3 agentes
  ├ ● 1 ✳ Refactor login
  ├ ● 2 ✳ Write the tests
  └ ○ 3 encerrado ◀
```

A linha mostra se o agente está rodando e o título que o claude deu ao terminal, que costuma ser a tarefa em andamento. Aperte `e` para dar um nome seu ao agente: ele aparece no lugar desse título e também no menu, nas confirmações, nos alertas e na barra de status. O nome continua depois de sair (detach) ou reiniciar o agente e some quando você o fecha. Selecione uma linha para colocar aquele agente à direita. `c`, `R`, `e` e `x` agem sobre o agente selecionado ou, a partir da linha da worktree, sobre o último agente que você viu. Todos os agentes compartilham os arquivos da worktree, então dê a eles tarefas que não mexam no mesmo código.

## Config — `~/.config/treex/config.toml`

```toml
lang = "en"              # en | pt-BR
ide = "intellij"         # intellij | vscode | cursor | "zed {path}"
claude_cmd = "claude"    # ex.: "claude --continue"
claude_hooks = true      # hooks de status no claude (via --settings)
worktrees_dir = ""       # vazio = <pai-do-repo>/<repo>-wt/<branch>
copy_files = [".env"]    # copiados do repo principal para cada nova worktree
sidebar_width = 30
mascot = true            # Claude animado em cada worktree; false = ícones pequenos
show_last_text = true    # a linha do que o claude disse ou pediu; false esconde
bell = true              # toca quando um agente passa a precisar de você
jump_key = "C-]"         # nome de tecla do tmux, ex.: "M-n"
auto_update = true       # instala novas versões quando o treex abre
```

### Idioma

A interface vem em inglês por padrão. Para usar em português:

- rode `treex --setup` e escolha Português,
- coloque `lang = "pt-BR"` na config, ou
- rode com `TREEX_LANG=pt-BR treex`. A variável de ambiente tem prioridade sobre a config.

A barra de status do tmux pega o idioma quando a sessão é criada.

### Notas por plataforma

- **Área de transferência:** `y` usa `pbcopy` no macOS, `clip.exe` no WSL e `wl-copy`, `xclip` ou `xsel` no Linux. Sem nenhum deles, por exemplo via SSH, o tmux pede ao seu terminal para copiar (OSC 52), e o terminal precisa ter suporte.
- **IntelliJ no Linux e no WSL:** o `treex` procura no PATH o `idea` (script do JetBrains Toolbox), os comandos dos snaps e o `idea.sh`. Para qualquer outro caso, coloque o seu comando em `ide`.

## Como funciona

- **Servidor tmux próprio:** o `treex` usa um socket só dele (`tmux -L treex`), então não interfere no seu tmux. Cada repositório tem uma sessão `treex-<repo>`.
- **Painéis por worktree:** cada worktree tem panes `claude` (um por agente) e um `shell`, todos em janelas escondidas. Ao selecionar uma worktree, o pane dela é trocado de lugar (`swap-pane`) com o que está no painel direito. Nenhum processo é reiniciado, só muda de lugar.
- **Rótulos nos panes:** cada pane é marcado com as opções `@treex_kind`, `@treex_path` e `@treex_wt`, mais `@treex_agent` nos agentes a partir do 2 e `@treex_name` nos renomeados. Por isso a TUI redescobre o estado ao ser reaberta.
- **Status do claude:** o `treex` inicia o claude com `--settings ~/.config/treex/claude-hooks.json`. Esse arquivo adiciona hooks (`UserPromptSubmit`, `PermissionRequest`, `Stop`…) que rodam `treex --hook <estado>`, o que marca o próprio pane do claude com `@treex_state`, `@treex_state_at` e `@treex_note`. Nada sai do tmux nem é salvo em disco. Seus hooks em `~/.claude` continuam valendo.
- **Base de cada worktree:** quando a worktree cria a branch, a base fica em `git config branch.<branch>.treexBase` e é usada no `↑↓`.
- **Quando o claude encerra:** o pane se marca com `@treex_exited` e fica com um shell no diretório da worktree. Rode `claude` de novo ali (ele volta a aparecer como rodando) ou aperte `R`.

Para debug, `tmux -L treex attach` acessa a sessão diretamente. As variáveis de ambiente `TREEX_SOCKET` e `TREEX_CONFIG` permitem isolar testes.

## Desenvolvimento

```sh
cargo test     # unit + integração (git em repositório temporário e tmux num socket isolado)
cargo clippy --all-targets -- -D warnings
scripts/dist.sh   # em um Mac: pacotes de release de todas as plataformas, em dist/ (precisa do cargo-about)
```

Para lançar uma versão, ajuste a versão no `Cargo.toml` e faça push de uma tag igual (`v0.2.0`). O GitHub Actions roda os testes no macOS e no Linux, gera os binários e os publica.

As traduções ficam em `src/i18n.rs`. O texto em inglês é a chave, e um teste falha se algum `tr!("…")` não tiver a versão pt-BR.

## Licença

[MIT](LICENSE). Os pacotes de release incluem as licenças das dependências em `THIRD-PARTY-LICENSES`.
