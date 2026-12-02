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

- **Ícone próprio** e atalho **"mic - Microfone do celular"**: agora o menu Iniciar encontra o programa digitando "mic" ou "microfone"
- **O PC volta a poder suspender:** o mic só mantém o áudio aberto enquanto o celular está conectado
- **Aviso quando a saída de áudio falha:** se o VB-CABLE for desativado ou removido, o mic avisa e reconecta sozinho quando ele voltar, sem ficar conectando e desconectando o celular
- **Procurar** passa a olhar todas as redes do PC (por exemplo, com VPN ligado)
- Um `mic.toml` com erro é guardado como `mic.toml.erro`, com aviso, em vez de ser sobrescrito

> Quem tem a 0.3.0 ou anterior precisa instalar esta versão manualmente uma vez. A partir da 0.4.0, as atualizações chegam pelo botão **Atualizar agora**.

## Recursos

- **Atualização pelo próprio app**, com aviso e botão; versão na tela **Sobre**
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
