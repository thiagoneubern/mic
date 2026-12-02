Versão {{VERSION}} do **mic**: use o celular como microfone no PC com o app **WO Mic**, por uma interface simples e moderna.

## Como instalar

1. Baixe o **`mic-setup-{{VERSION}}.exe`** abaixo, em *Assets*, e execute.
2. Se o Windows mostrar "O Windows protegeu o computador", clique em **Mais informações → Executar assim mesmo**. O instalador não tem assinatura digital paga.
3. Se o PC ainda não tiver o **VB-CABLE** (o microfone virtual da [VB-Audio](https://vb-cable.com)), a janela dele vai abrir: clique em **Install Driver** e reinicie o computador no final.

## Como usar

1. No celular, abra o **WO Mic**, escolha **Wi-Fi** e toque em **Start**.
2. Abra o **mic - Microfone do celular** pelo menu Iniciar (digite "mic" ou "microfone"), clique em **Procurar** (ou digite o IP que aparece no celular) e depois em **Conectar**.
3. No Discord, OBS, Meet etc., escolha o microfone **CABLE Output**.

## Novidades

- **Atualização pelo próprio app:** quando sair uma versão nova, aparece um aviso com o botão **Atualizar agora**. O mic baixa, confere e instala sozinho, e reabre já atualizado, com as suas configurações. Dá para desligar em **Avançado**
- **Versão na tela Sobre**, com o botão **Verificar atualizações**
- O instalador não acumula mais regras repetidas no Firewall do Windows a cada atualização

> Quem tem a 0.3.0 ou anterior precisa instalar esta versão manualmente uma vez. A partir dela, as próximas chegam pelo botão.

## Recursos

- **Redução de ruído em 3 níveis** (Leve, Médio, Forte) e **volume da voz constante**, medido como o ouvido percebe (ITU-R BS.1770), com limitador contra estouros

- **Procurar:** acha o celular na rede sozinho, sem digitar o IP
- **Melhorar voz:** reduz o ruído de fundo e deixa o volume da voz constante
- **Iniciar com o Windows:** abre na bandeja e conecta sozinho ao último celular
- Latência estável mesmo em sessões longas, e reconexão automática com o motivo quando a conexão cai
- Status grande e colorido, medidor de nível e volume ao vivo
- Opção de se ouvir no alto-falante
- Fica na bandeja do Windows ao fechar a janela
- Tela Avançado: portas, saída de áudio e latência
- Configurações salvas automaticamente

## Requisitos

- Windows 10 ou 11 (64 bits)
- App WO Mic no celular, na mesma rede Wi-Fi do PC (testado com iPhone; Android ainda não testado)

## Verificação

SHA-256 do `mic-setup-{{VERSION}}.exe`:

```
{{SHA256}}
```

---

Projeto independente, sem relação com os autores do WO Mic. O VB-CABLE é da VB-Audio Software (donationware), incluído sem alterações.
