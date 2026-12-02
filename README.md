# mic

Cliente de PC (Windows) para o app **WO Mic** do celular, escrito em Rust. Substitui o cliente
oficial: recebe o áudio do celular pela rede e o entrega num microfone virtual, que qualquer
programa (Discord, OBS, Meet…) pode usar. Testado com iPhone; Android ainda não foi testado.

Projeto pessoal, sem relação com o WO Mic. O protocolo foi obtido por engenharia reversa e está
documentado em [docs/protocolo-womic.md](docs/protocolo-womic.md).

## Baixar e instalar

1. Baixe o `mic-setup-<versão>.exe` na página de
   [Releases](https://github.com/thiagoneubern/mic/releases) e execute.
2. O instalador inclui o [VB-CABLE](https://vb-cable.com) (microfone virtual da VB-Audio). Se ele
   ainda não estiver no PC, a janela dele abre: clique em **Install Driver** e reinicie no final.
3. Como o instalador não tem assinatura digital paga, o Windows pode mostrar "O Windows protegeu o
   computador". Clique em **Mais informações → Executar assim mesmo**.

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

## Gerar o instalador

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

Gera `dist\mic-setup-<versão>.exe` (e o `.sha256`). Precisa do
[Inno Setup 7](https://jrsoftware.org/inno-setup) (`winget install --id JRSoftware.InnoSetup.7 -e`),
do `cargo-about` (`cargo install cargo-about --locked --features cli`) e do pacote oficial do
VB-CABLE na pasta `vendor\` (se faltar, o script baixa do site oficial e confere o SHA-256). A
versão vem do `Cargo.toml`.

## Publicar uma versão

O GitHub Actions ([release.yml](.github/workflows/release.yml)) gera o instalador sozinho:

1. Mude a `version` no `Cargo.toml` (ex.: `0.2.0`) e faça commit.
2. Crie e envie a tag: `git tag v0.2.0` e `git push origin main v0.2.0`.
3. Em ~15 minutos aparece um **rascunho** em Releases, com o instalador anexado. Revise as notas e
   clique em **Publish release**.

Para só testar o build, use **Actions → Release → Run workflow**: o instalador fica disponível
como artefato, sem criar Release.

## Instalar a partir do código (desenvolvimento)

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

Compila e copia os programas para `%LOCALAPPDATA%\Programs\mic`, com atalho **mic** no menu
Iniciar, sem administrador. Para remover, use `scripts\uninstall.ps1`. Não use junto com o
instalador oficial.

## Usar

1. No celular, abra o WO Mic, escolha Wi-Fi e toque em **Start**.
2. Abra o **mic - Microfone do celular** pelo menu Iniciar (digite "mic" ou "microfone"), clique em **Procurar** (ou digite o IP mostrado no celular) e
   depois em **Conectar**.
3. No programa que vai usar o microfone, escolha **CABLE Output (VB-Audio Virtual Cable)**.

Na tela **Avançado**, a opção **Iniciar com o Windows** faz o mic abrir na bandeja ao entrar no
Windows e conectar sozinho ao último celular.

A opção **Melhorar voz** (cartão Microfone) corta graves abaixo de 80 Hz, reduz o ruído de fundo
com o [RNNoise](https://gitlab.xiph.org/xiph/rnnoise) (via `nnnoiseless`), nivela o volume da voz
em -20 LUFS (medido pela ponderação K da [ITU-R BS.1770](https://www.itu.int/rec/R-REC-BS.1770))
e segura os picos em -1 dBFS com um limitador. Acrescenta cerca de 12 ms de atraso. A **Redução de ruído** tem três níveis: Leve (até 10 dB), Médio
(até 18 dB) e Forte (sem limite, o padrão); os níveis menores soam mais naturais em ambientes
muito barulhentos.

**Atualizações:** uma vez por dia o mic consulta as Releases deste repositório. Quando há versão
nova, a tela principal mostra um aviso com **Atualizar agora**: o mic baixa o instalador, confere o
SHA-256 publicado, abre o instalador (o Windows pede permissão de administrador) e reabre na versão
nova, com as configurações mantidas. A verificação pode ser desligada em **Avançado**, e a tela
**Sobre** mostra a versão instalada.

A latência fica estável mesmo em sessões longas: o mic ajusta a velocidade de reprodução em até
0,5% (imperceptível) para compensar a diferença entre o relógio do celular e o do PC.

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
| `mic connect [ip] [--port N] [--udp N] [--out NOME] [--max-buffer MS] [--gain DB] [--enhance on\|off] [--noise leve\|medio\|forte]` | Conecta sobrescrevendo valores do `mic.toml` |
| `mic find` | Procura o celular com o WO Mic na rede |
| `mic check-update [--download]` | Consulta a última versão no GitHub (e baixa e confere o instalador, sem instalar) |
| `mic list` | Lista os dispositivos de saída |
| `mic tone [s] [--speed F] [--max-buffer MS] [--out NOME]` | Toca 440 Hz; `--speed` simula a diferença de relógio do celular e mostra o buffer |
| `mic probe [s] [entrada]` | Mede o nível de uma entrada (padrão: CABLE Output) |
| `mic replay <pacotes.txt> [saída] [--enhance [--noise NÍVEL]]` | Toca uma captura do WO Mic exportada pelo TShark (opcionalmente com Melhorar voz) |

## Estrutura

| Caminho | Conteúdo |
|---|---|
| `src/net.rs` | Protocolo de controle, recepção UDP, perdas, latência, reconexão |
| `src/protocol.rs` | Formato dos pacotes de áudio |
| `src/audio.rs` | Saída de áudio e jitter buffer |
| `src/config.rs` | `mic.toml` |
| `src/discover.rs` | Procura o celular na rede |
| `src/dsp.rs` | Melhorar voz: filtro de graves, redução de ruído e nivelador |
| `src/autostart.rs` | Iniciar com o Windows |
| `src/update.rs` | Verificação, download e instalação de atualizações |
| `src/main.rs` | `mic.exe` |
| `src/bin/micapp.rs` | `micapp.exe` (janela e bandeja) |
| `ui/app.slint` | Interface (Slint, estilo Fluent) |
| `scripts/` | Instalação e remoção |
| `tools/pcap2opus` | Converte uma captura em arquivo `.opus` |
| `docs/` | Especificação do protocolo |

## Licença

Código sob a licença [MIT](LICENSE). Bibliotecas de terceiros mantêm as próprias licenças: a
interface usa o [Slint](https://slint.dev) (licença Royalty-free, com crédito na tela **Sobre**) e
o áudio usa a [libopus](https://opus-codec.org) (licença BSD).