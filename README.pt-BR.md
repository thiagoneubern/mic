# mic

[English](README.md) | **Português**

Cliente de PC (Windows) para o app **WO Mic** do celular, escrito em Rust. Substitui o cliente
oficial: recebe o áudio do celular pela rede e o entrega num microfone virtual, que qualquer
programa (Discord, OBS, Meet…) pode usar. Testado com iPhone; Android ainda não foi testado.

Projeto pessoal, sem relação com o WO Mic. O protocolo foi obtido por engenharia reversa e está
documentado (em inglês) em [docs/womic-protocol.md](docs/womic-protocol.md).

## Baixar e instalar

1. Baixe o `mic-setup-<versão>.exe` na página de
   [Releases](https://github.com/thiagoneubern/mic/releases) e execute.
2. O instalador inclui o [VB-CABLE](https://vb-cable.com) (microfone virtual da VB-Audio). Se ele
   ainda não estiver no PC, a janela dele abre: clique em **Install Driver** e reinicie no final.
3. Como o instalador não tem assinatura digital paga, o Windows pode mostrar "O Windows protegeu o
   computador". Clique em **Mais informações → Executar assim mesmo**.

## Usar

1. No celular, abra o WO Mic, escolha Wi-Fi e toque em **Start**.
2. Abra o **mic - Microfone do celular** pelo menu Iniciar (digite "mic" ou "microfone"), clique em
   **Procurar** (ou digite o IP mostrado no celular) e depois em **Conectar**.
3. No programa que vai usar o microfone, escolha **CABLE Output (VB-Audio Virtual Cable)**.

O app segue o idioma do Windows (português ou inglês); dá para trocar em **Avançado**.

Na tela **Avançado**, a opção **Iniciar com o Windows** faz o mic abrir na bandeja ao entrar no
Windows e conectar sozinho ao último celular.

A opção **Melhorar voz** (cartão Microfone) corta graves abaixo de 80 Hz, reduz o ruído de fundo
com o [RNNoise](https://gitlab.xiph.org/xiph/rnnoise) (via `nnnoiseless`), nivela o volume da voz
em -20 LUFS (medido pela ponderação K da [ITU-R BS.1770](https://www.itu.int/rec/R-REC-BS.1770))
e segura os picos em -1 dBFS com um limitador. Acrescenta cerca de 12 ms de atraso. A **Redução de
ruído** tem três níveis: Leve (até 10 dB), Médio (até 18 dB) e Forte (sem limite, o padrão); os
níveis menores soam mais naturais em ambientes muito barulhentos.

**Atualizações:** uma vez por dia o mic consulta as Releases deste repositório. Quando há versão
nova, a tela principal mostra um aviso com **Atualizar agora**: o mic baixa o instalador, confere o
SHA-256 publicado, abre o instalador (o Windows pede permissão de administrador) e reabre na versão
nova, com as configurações mantidas. A verificação pode ser desligada em **Avançado**, e a tela
**Sobre** mostra a versão instalada.

A latência fica estável mesmo em sessões longas: o mic ajusta a velocidade de reprodução em até
0,5% (imperceptível) para compensar a diferença entre o relógio do celular e o do PC.

As saídas de áudio só ficam abertas enquanto o celular está conectado, então o PC pode suspender
enquanto o mic espera na bandeja. Se o microfone virtual parar de funcionar (VB-CABLE desativado ou
removido), o mic avisa e se reconecta sozinho quando ele voltar.

Só uma cópia do programa roda por vez: abrir de novo apenas mostra a janela que já existe.

Fechar a janela no X não encerra o programa: ele continua na bandeja (perto do relógio). Clique no
ícone para reabrir a janela; clique com o botão direito e escolha **Sair** para encerrar. A cor do
ícone mostra o status: cinza = desconectado, amarelo = conectando, verde = conectado, vermelho = erro.

As preferências (IP, volume, portas, saída) ficam em `%APPDATA%\mic\mic.toml`. A tela
**Avançado** edita as portas, a saída de áudio e a latência máxima.

## Para desenvolvedores

Compilação, geração do instalador, publicação de versões, comandos do `mic.exe` e a estrutura do
código estão descritos no [README em inglês](README.md).

## Licença

Código sob a licença [MIT](LICENSE). Bibliotecas de terceiros mantêm as próprias licenças: a
interface usa o [Slint](https://slint.dev) (licença Royalty-free, com crédito na tela **Sobre**) e
o áudio usa a [libopus](https://opus-codec.org) (licença BSD).
