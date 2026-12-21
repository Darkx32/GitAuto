# GitAuto

[Português (Brasil)](README.pt-BR.md)

**GitAuto** is a fast and secure CLI tool built in Rust that automatically generates Conventional Commit messages using local AI models.

![Project Status: Beta](https://img.shields.io/badge/Status-Beta-yellow)
![Made with Rust](https://img.shields.io/badge/Made%20with-Rust-orange)

# 🎥 Video preview

![Preview Video](docs/demo_generated.gif)

## 🚀 How to build

### Prerequisites

To compile the project, you will need the [Rust toolchain and Cargo package manager](https://doc.rust-lang.org/cargo) installed on your system.

## 📥 Installing

You can download and install from the releases page [here](https://github.com/Darkx32/GitAuto/releases).

## 🔄 Updating

If you installed GitAuto using the official release installer, you can update to the latest version directly from your terminal:

```bash
GitAuto update
```

### Building from Source

Clone the repository and build the project in release mode:

```bash
git clone https://github.com/Darkx32/GitAuto.git
cd GitAuto
cargo build --release
```

### Architecture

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

- [X] Fully configurable and auto install model to use
- [X] Various tools to control git flow
- [X] Generate commits using AI
- [X] Using Vulkan|Metal|DirectX|OpenGL for GPU acceleration
- [ ] Add Remote LLM API support
- [ ] Add some models to quick use
