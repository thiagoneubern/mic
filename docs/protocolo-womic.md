# Protocolo WO Mic (Wi-Fi) — engenharia reversa

Fonte: captura `captures/womic_wifi_01.pcapng` (29/11/2026), cliente oficial do PC ↔ app WO Mic no iPhone 16.
Áudio confirmado decodificando os pacotes como Opus (fala de 0,5 s a 12 s, silêncio depois).

## Visão geral

| Canal | Transporte | Direção | Porta |
|---|---|---|---|
| Controle | TCP | PC conecta no iPhone | 8125 (configurável no app: "control port") |
| Áudio | UDP | iPhone envia para o PC | porta escolhida pelo PC no handshake (60000 na captura) |

## Controle (TCP)

Toda mensagem, nos dois sentidos: `[tipo: u8][tamanho: u32 big-endian][payload: tamanho bytes]`.
O iPhone responde usando o mesmo `tipo` da requisição.

| # | PC → iPhone | iPhone → PC | Observação |
|---|---|---|---|
| 1 | `65` len 6: `04 06 04 00 00 00` | `65` len 2: `00 04` | Hello. `04 06 04` parece versão do cliente (4.6.4?) |
| 2 | `66` len 6: `02 02 00 00 EA 60` | `66` len 1: `00` | Configura mídia. Bytes 2..6 = porta UDP do PC (u32 BE, 0xEA60 = 60000). `02 02` desconhecido |
| 3 | `67` len 0 | `67` len 1: `00` | Inicia o envio de áudio (primeiro UDP chega ~250 ms depois) |
| — | `69` len 0, a cada 500 ms | (sem resposta) | Keepalive |
| — | TCP FIN | TCP FIN | Desconexão |

`00` nas respostas = sucesso (hipótese).

## Áudio (UDP)

Um datagrama a cada 20 ms. Cabeçalho de 11 bytes:

| Offset | Tamanho | Valor | Significado |
|---|---|---|---|
| 0 | 1 | `04` | tipo |
| 1 | 1 | `00` | (talvez byte alto do tamanho) |
| 2 | 2 | u16 BE | tamanho do resto do datagrama (total − 4) |
| 4 | 2 | u16 BE | número de sequência, começa em 0 |
| 6 | 4 | u32 BE | timestamp em ms (relógio do iPhone) |
| 10 | 1 | `05` | desconhecido (constante) |
| 11 | resto | — | pacote Opus |

Opus: TOC `0xF8` em todos os pacotes = CELT fullband, frame de 20 ms, mono, 1 frame por pacote.
48 kHz, ~128 bytes por pacote (~51 kbit/s, VBR). Não há criptografia.

## Ferramenta

`tools/pcap2opus` converte os payloads UDP (exportados pelo TShark) num `.opus` tocável.

```
tshark -r captura.pcapng -Y udp -T fields -e data.data > pacotes.txt
pcap2opus pacotes.txt saida.opus
```

## Descoberta na rede

O app **não se anuncia** na rede: com o app em Start e nenhum cliente conectado, o iPhone não
enviou nenhum pacote em 90 s (sem mDNS/Bonjour, broadcast ou multicast). Captura
`captures/discovery_02.pcapng`, 29/11/2026.

Por isso o `mic` procura ativamente (`src/discover.rs`): conecta na porta de controle de cada
endereço da rede /24 do PC e só aceita quem responde ao hello (`65`) com uma mensagem do tipo
`65`. A porta 8125 também é a padrão do StatsD, então a conferência da resposta é necessária.

## Pendências

- Significado de `02 02` (mensagem 66), de `00 04` (resposta 65) e do byte `05` no UDP.
- Se existe mensagem de "parar" (`68`?) antes do FIN.
- Comportamento com a tela do iPhone bloqueada.
