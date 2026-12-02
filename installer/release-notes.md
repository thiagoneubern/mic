**mic** {{VERSION}}: use your phone as a microphone on your Windows PC with the **WO Mic** app, through a simple, modern interface.

*Versão em português mais abaixo.*

## How to install

1. Download **`mic-setup-{{VERSION}}.exe`** below, under *Assets*, and run it.
2. If Windows shows "Windows protected your PC", click **More info → Run anyway**. The installer has no paid digital signature.
3. If the PC does not have **VB-CABLE** yet (the virtual microphone by [VB-Audio](https://vb-cable.com)), its window will open: click **Install Driver** and restart the computer at the end.

## How to use

1. On the phone, open **WO Mic**, choose **Wi-Fi** and tap **Start**.
2. Open **mic - Phone microphone** from the Start menu (type "mic"), click **Search** (or type the IP address shown on the phone) and then **Connect**.
3. In Discord, OBS, Meet etc., choose the **CABLE Output** microphone.

## What's new

- **English and Portuguese:** the app follows the Windows language, and you can change it in **Advanced → Language**. The installer is in both languages too.
- The project (code, docs and README) is now in English, with a Portuguese README as well

> Updating from 0.4.x: the **Update now** button installs this version. If you had customized `mic.toml` by hand, the noise reduction values are now written as `light`, `medium` and `strong` (the old names still work).

## Features

- **Search:** finds the phone on the network by itself, without typing the IP address
- **Enhance voice:** 3-level noise reduction (Light, Medium, Strong) and a steady voice volume, measured the way the ear perceives it (ITU-R BS.1770), with a limiter against clipping
- **Start with Windows:** opens in the tray and connects to the last phone by itself
- **Updates from the app**, with a notice and a button; version on the **About** page
- Steady latency even in long sessions, and automatic reconnection showing the reason when the connection drops
- Large colored status, level meter and live volume
- Option to hear yourself on the speakers
- Stays in the Windows tray when the window is closed; lets the PC sleep while disconnected
- Advanced page: ports, audio output, latency and language

## Requirements

- Windows 10 or 11 (64-bit)
- WO Mic app on the phone, on the same Wi-Fi network as the PC (tested with iPhone; Android not tested yet)

---

## Português

Versão {{VERSION}} do **mic**: use o celular como microfone no PC com o app **WO Mic**, por uma interface simples e moderna.

### Como instalar

1. Baixe o **`mic-setup-{{VERSION}}.exe`** abaixo, em *Assets*, e execute.
2. Se o Windows mostrar "O Windows protegeu o computador", clique em **Mais informações → Executar assim mesmo**. O instalador não tem assinatura digital paga.
3. Se o PC ainda não tiver o **VB-CABLE** (o microfone virtual da [VB-Audio](https://vb-cable.com)), a janela dele vai abrir: clique em **Install Driver** e reinicie o computador no final.

### Como usar

1. No celular, abra o **WO Mic**, escolha **Wi-Fi** e toque em **Start**.
2. Abra o **mic - Microfone do celular** pelo menu Iniciar (digite "mic" ou "microfone"), clique em **Procurar** (ou digite o IP que aparece no celular) e depois em **Conectar**.
3. No Discord, OBS, Meet etc., escolha o microfone **CABLE Output**.

### Novidades

- **Inglês e português:** o app segue o idioma do Windows, e dá para trocar em **Avançado → Idioma**. O instalador também está nos dois idiomas.
- O projeto (código, documentação e README) agora está em inglês, com um README em português também

> Atualizando da 0.4.x: o botão **Atualizar agora** instala esta versão. Se você editou o `mic.toml` à mão, a redução de ruído agora é gravada como `light`, `medium` e `strong` (os nomes antigos continuam funcionando).

### Requisitos

- Windows 10 ou 11 (64 bits)
- App WO Mic no celular, na mesma rede Wi-Fi do PC (testado com iPhone; Android ainda não testado)

---

## Verification / Verificação

SHA-256 of / do `mic-setup-{{VERSION}}.exe`:

```
{{SHA256}}
```

Independent project, not affiliated with the authors of WO Mic. VB-CABLE belongs to VB-Audio Software (donationware) and is included unmodified.

Projeto independente, sem relação com os autores do WO Mic. O VB-CABLE é da VB-Audio Software (donationware), incluído sem alterações.
