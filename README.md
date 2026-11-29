# mic

Cliente de PC (Windows) para o app **WO Mic** do iPhone, escrito em Rust. Substitui o cliente
oficial: recebe o áudio do iPhone pela rede e o entrega num microfone virtual, que qualquer
programa (Discord, OBS, Meet…) pode usar.

Projeto pessoal, sem relação com o WO Mic. O protocolo foi obtido por engenharia reversa e está
documentado em [docs/protocolo-womic.md](docs/protocolo-womic.md).

## Como funciona

```
iPhone (app WO Mic) ──TCP 8125: controle──► mic ──► "CABLE Input" ──► "CABLE Output" ◄── Discord, OBS...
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

Gera `target\release\mic.exe` (terminal) e `target\release\mictray.exe` (ícone na bandeja).

## Usar

1. No iPhone, abra o WO Mic, escolha Wi-Fi e toque em **Start**. Anote o IP mostrado.
2. Rode `mic.exe` uma vez: ele cria o `mic.toml` ao lado do executável. Preencha `phone_ip`.
3. Rode `mictray.exe` (ou `mic.exe`). Na primeira vez, permita o acesso no Firewall do Windows.
4. No programa que vai usar o microfone, escolha **CABLE Output (VB-Audio Virtual Cable)**.

Ícone da bandeja: amarelo = conectando, verde = conectado, vermelho = erro (passe o mouse para ver
o motivo). O log fica em `mic.log`, ao lado do executável.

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
| `src/bin/mictray.rs` | `mictray.exe` |
| `tools/pcap2opus` | Converte uma captura em arquivo `.opus` |
| `docs/` | Especificação do protocolo |
