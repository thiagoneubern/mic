Versão {{VERSION}} do **mic**: use o celular como microfone no PC com o app **WO Mic**, por uma interface simples e moderna.

## Como instalar

1. Baixe o **`mic-setup-{{VERSION}}.exe`** abaixo, em *Assets*, e execute.
2. Se o Windows mostrar "O Windows protegeu o computador", clique em **Mais informações → Executar assim mesmo**. O instalador não tem assinatura digital paga.
3. Se o PC ainda não tiver o **VB-CABLE** (o microfone virtual da [VB-Audio](https://vb-cable.com)), a janela dele vai abrir: clique em **Install Driver** e reinicie o computador no final.

## Como usar

1. No celular, abra o **WO Mic**, escolha **Wi-Fi** e toque em **Start**.
2. Abra o **mic** pelo menu Iniciar, clique em **Procurar** (ou digite o IP que aparece no celular) e depois em **Conectar**.
3. No Discord, OBS, Meet etc., escolha o microfone **CABLE Output**.

## Novidades

- **Procurar:** acha o celular na rede sozinho, sem digitar o IP (e corrige a porta se estiver diferente da padrão)
- **Melhorar voz:** reduz o ruído de fundo e deixa o volume da voz constante
- **Iniciar com o Windows:** abre na bandeja e conecta sozinho ao último celular
- **Latência estável:** compensa a diferença de relógio entre o celular e o PC, sem estalos em sessões longas

## Correções

- Pacotes perdidos no Wi-Fi agora são recriados com a duração certa (antes, cada perda podia acrescentar ~100 ms de atraso)
- Um pacote de áudio corrompido não derruba mais a conexão
- Pacotes de rede grandes demais, vindos de qualquer aparelho da rede, não derrubam mais a conexão
- Corrigidos acentos na mensagem de saída de áudio não encontrada

## Recursos

- Status grande e colorido, medidor de nível e volume ao vivo
- Reconexão automática, com o motivo quando a conexão cai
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
