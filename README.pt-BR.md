# GitAuto

[English](README.md)

**GitAuto** é uma ferramenta CLI rápida e segura feita em Rust que gera mensagens de Conventional Commit automaticamente usando modelos de IA locais.

![Status do Projeto: Beta](https://img.shields.io/badge/Status-Beta-yellow)
![Feito com Rust](https://img.shields.io/badge/Made%20with-Rust-orange)

# 🎥 Preview em vídeo

![Preview em vídeo](docs/demo_generated.gif)

## 🚀 Como compilar

### Pré-requisitos

Para compilar o projeto a partir do código-fonte, você precisa do [Rust toolchain e do Cargo](https://doc.rust-lang.org/cargo) instalados no seu sistema.

## 📥 Instalação

Você pode baixar e instalar pela página de releases [aqui](https://github.com/Darkx32/GitAuto/releases).

## 🔄 Atualização

Se você instalou o GitAuto pelo instalador oficial dos releases, pode atualizar para a versão mais recente direto pelo terminal:

```bash
GitAuto update
```

### Compilando a partir do código-fonte

Clone o repositório e compile o projeto em modo release:

```bash
git clone https://github.com/Darkx32/GitAuto.git
cd GitAuto
cargo build --release
```

### Arquitetura

```mermaid
flowchart TD
    Repo[("Git Repository<br/>(.git / diff)")]

    subgraph Core["GitAuto Core (Rust)"]
        GitReader["git2-rs<br/>Diff & Repo Reader"]
        GitController["Git Controller<br/>Stage & Commit Writer"]
    end

    subgraph LocalInference["Local Inference"]
        Burn["Burn (wgpu / flex)"]
        Backends["Backends<br/>Vulkan · Metal · DirectX · OpenGL · CPU"]
    end

    RemoteAPI["Remote LLM API<br/>(planned)"]
    Commit["Generated Commit Message"]
    Manual["Manual Commit"]

    Repo -->|"read diff / status"| GitReader
    GitReader -->|"local mode"| Burn
    GitReader -.->|"API mode"| RemoteAPI

    Burn --> Backends
    Backends -->|"draft message"| Commit
    RemoteAPI -.->|"draft message"| Commit

    Commit -->|"review / confirm"| GitController
    Repo -.->|"bypass AI"| Manual
    Manual -->|"apply commit"| GitController
    GitController -->|"git commit"| Repo
```

# 📝 TO-DO

- [X] Totalmente configurável e com instalação automática de modelos
- [X] Ferramentas visuais para controlar o fluxo Git (`status`, `log`, `branch`, `commit`)
- [X] Geração de commits usando IA local
- [X] Aceleração por GPU via Vulkan | Metal | DirectX | OpenGL (com fallback para CPU)
- [ ] Adicionar suporte a API de LLM remota
- [ ] Adicionar mais modelos prontos para uso rápido
