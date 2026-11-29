# mic

Cliente de PC (Windows) para o app **WO Mic** do celular, escrito em Rust. Substitui o cliente
oficial: recebe o áudio do celular pela rede e o entrega num microfone virtual, que qualquer
programa (Discord, OBS, Meet…) pode usar. Testado com iPhone; Android ainda não foi testado.

Projeto pessoal, sem relação com o WO Mic. O protocolo foi obtido por engenharia reversa e está
documentado em [docs/protocolo-womic.md](docs/protocolo-womic.md).

## Como funciona

```
Celular (app WO Mic) ──TCP 8125: controle──► mic ──► "CABLE Input" ──► "CABLE Output" ◄── Discord, OBS...
                     ──UDP: áudio Opus────►
```

- Controle por TCP (handshake e keepalive) e áudio Opus 48 kHz mono por UDP, um pacote a cada 20 ms.
- Decodificação com a libopus (crate `opus`), saída via WASAPI (crate `cpal`).
- Jitter buffer de 60 ms, ocultação de pacotes perdidos, limite de latência e reconexão automática.

## Requisitos

- Windows 10/11
- [VB-CABLE](https://vb-audio.com/Cable/) instalado (fornece o microfone virtual)
- Para compilar: Rust (rustup), Build Tools do Visual Studio e [CMake](https://cmake.org/) no PATH
  (necessário para compilar a libopus)

## Compilar

```powershell
cargo build --release
```

Gera `target\release\micapp.exe` (aplicativo com janela) e `target\release\mic.exe` (terminal).

## Instalar

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

Compila e copia os programas para `%LOCALAPPDATA%\Programs\mic`, com atalho **mic** no menu
Iniciar. Não precisa de administrador. Para atualizar, rode o mesmo comando de novo. Para remover,
use `scripts\uninstall.ps1`.

## Usar

1. No celular, abra o WO Mic, escolha Wi-Fi e toque em **Start**. Anote o IP mostrado.
2. Abra o **mic** pelo menu Iniciar, digite o IP e clique em **Conectar**. Na primeira vez,
   permita o acesso no Firewall do Windows (só redes privadas).
3. No programa que vai usar o microfone, escolha **CABLE Output (VB-Audio Virtual Cable)**.

Só uma cópia do programa roda por vez: abrir de novo apenas mostra a janela que já existe.

Fechar a janela no X não encerra o programa: ele continua na bandeja (perto do relógio). Clique no
ícone para reabrir a janela; clique com o botão direito e escolha **Sair** para encerrar. A cor do
ícone mostra o status: cinza = desconectado, amarelo = conectando, verde = conectado, vermelho = erro.

As preferências (IP, volume, portas, saída) ficam em `%APPDATA%\mic\mic.toml`. A tela
**Avançado** edita as portas, a saída de áudio e a latência máxima.

### Comandos do `mic.exe`

| Comando | O que faz |
|---|---|
| `mic` | Conecta usando o `mic.toml` |
| `mic connect [ip] [--port N] [--udp N] [--out NOME] [--max-buffer MS] [--gain DB]` | Conecta sobrescrevendo valores do `mic.toml` |
| `mic list` | Lista os dispositivos de saída |
| `mic tone [s] [saída]` | Toca 440 Hz (teste do áudio) |
| `mic probe [s] [entrada]` | Mede o nível de uma entrada (padrão: CABLE Output) |
| `mic replay <pacotes.txt> [saída]` | Toca uma captura do WO Mic exportada pelo TShark |

## Estrutura

| Caminho | Conteúdo |
|---|---|
| `src/net.rs` | Protocolo de controle, recepção UDP, perdas, latência, reconexão |
| `src/protocol.rs` | Formato dos pacotes de áudio |
| `src/audio.rs` | Saída de áudio e jitter buffer |
| `src/config.rs` | `mic.toml` |
| `src/main.rs` | `mic.exe` |
| `src/bin/micapp.rs` | `micapp.exe` (janela e bandeja) |
| `ui/app.slint` | Interface (Slint, estilo Fluent) |
| `scripts/` | Instalação e remoção |
| `tools/pcap2opus` | Converte uma captura em arquivo `.opus` |
| `docs/` | Especificação do protocolo |
