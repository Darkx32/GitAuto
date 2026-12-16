# AGENTS.md

Diretrizes obrigatórias e arquitetura do repositório **`GitAuto`**.

## 0. Premissa e Arquitetura Geral
- **Premissa**: Melhoria do fluxo Git por meio de uma UI de terminal leve e minimalista, integrando IA local para geração de mensagens de commit sob demanda.
- **Inferência Local**: Utiliza **`burn` + `wgpu`** (Vulkan/Metal/DX12, com fallback automático para CPU via `flex`). Os pesos são baixados, quantizados localmente (`.bpk`) e armazenados no computador do usuário para reuso rápido nas próximas execuções.
- **Estilo Monolítico Segmentado**: Binário único com responsabilidades isoladas por pasta:
  - `src/main.rs` / `src/arg.rs`: Ponto de entrada e roteamento de CLI (`clap`).
  - `src/ui/`: Camada de interação com o usuário (`commit.rs`, `config.rs`, `model.rs`).
  - `src/core/model/`: Ciclo de vida dos modelos (`controller.rs`, `helper.rs` e `models/` com trait `ModelBase` + arquiteturas em `burn`).
  - `src/core/git/`: Operações Git via `git2` (`check.rs`, `controller.rs`, `helper.rs`, `see.rs`).
  - `src/core/config/`: Persistência de configurações locais (`confy`).
  - `prompts/`: Templates de prompt por modelo.

## 1. Separação de Responsabilidades
- **`src/ui/`**: Tudo o que interage diretamente com o usuário (menus, confirmações com `inquire`, renderização de mensagens no terminal).
- **`src/core/model/`**: Tudo o que controla modelos de IA (download, quantização, seleção de backend/dispositivo, carregamento e inferência via `burn`).
- **`src/core/git/`**: Tudo o que controla operações Git via `git2` (status, diff, stage, branch, commit, amend).
- **`src/core/config/`**: Persistência e leitura de configurações (`confy`).
- Nunca misture lógica de UI dentro de `src/core/` nem lógica de `git2`/`burn` diretamente dentro de `src/ui/`.

## 2. Tratamento de Erros e Logs
- Use **`color_eyre::Result`** em toda função falível e propague erros com `?`, `Context`, `map_err` ou `ok_or_else`.
- Mantenha o log/backtrace de debug ativo via `color_eyre`.
- **Evite `.unwrap()` e `.expect()`** em código de produção; se algum caso realmente exigir, trate ou emita aviso claro antes.

## 3. Prints Coloridos
- Use **`owo-colors`** para manter prints sempre coloridos e legíveis (sucesso em verde, avisos em amarelo, erros em vermelho, destaques em azul/negrito).

## 4. Uso de `.clone()`
- **Evite a todo custo** adicionar `.clone()` repetitivo apenas para contornar erros de borrow checker no `cargo check`. Prefira referências (`&T`), slices ou ajuste de ownership.
- **Regra obrigatória**: se um `.clone()` for realmente necessário, **avise o usuário imediatamente antes de escrevê-lo** explicando o motivo.

## 5. Prompts Protegidos
- **Não mexa nos arquivos da pasta `prompts/`** (como `prompts/qwen.txt`) a menos que o usuário peça explicitamente.

## 6. Dependências e Tamanho do Binário
- **Evite manter muita coisa "na mão"**: para problemas de infraestrutura, sistema ou hardware, o uso de **bibliotecas consolidadas e muito usadas na comunidade** deve ser sempre a primeira opção.
- **Apresente as opções ao usuário**: antes de adotar uma nova dependência, informe sempre quais opções existem como base (com prós, contras e impacto esperado).
- **Atenção ao tamanho do binário final**: avalie o impacto no build `--release`, dê preferência a crates enxutas e utilize *feature flags* para evitar código desnecessário.
- **Manter `hf-hub` fixado na versão `0.5.0`**: essa crate é usada exclusivamente para download de modelos; **não atualize** nem sugira atualizar a versão do `hf-hub`, a menos que o Hugging Face altere algum endpoint/autenticação que quebre a `0.5.0` ou surja alguma correção crítica de segurança nela ou no `ureq` que afete o download.
