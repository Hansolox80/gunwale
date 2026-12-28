# Números públicos do Gunwale

Leitura de 28/12/2026. O que mudar é decisão sua; aqui nada foi trocado fora do README.

- **Site e notas da release:** lidos na web, sem edição.
- **Instagram:** não abri. Os valores são os que você passou.
- **Nenhuma medição nova.** Os valores defensáveis vêm das tabelas do [README](../../README.md#benchmarks-windows): notebook com i7-11800H e 16 GB, Windows 11, WebView2 159.0.4402.78, perfil limpo, 27/12/2026.

## O que resolver primeiro

| # | Onde | Diz hoje | Defensável hoje | Como se sabe |
|---|---|---|---|---|
| 1 | Bio do Instagram | ~90 MB em repouso | "23 MB em repouso, com uma Nova aba" | RAM (conjunto privado, o número do Gerenciador de Tarefas), 30 s depois de abrir, mediana de 3. Os 90 e poucos MB valem para a b7.1 (95,5) ou para a b8 em uso (cerca de 95) |
| 2 | Legenda do reel | ~97 MB | O mesmo da linha 1, ou "~97 MB na versão da época" | 97,9 MB foi medido na b7, com uma Nova aba. Bio e legenda podiam estar certas, cada uma na sua versão |
| 3 | Site, abertura | "70 MB of RAM or less at rest on Windows, with a New Tab or one light page open" | Com a Nova aba, sim: 22 a 32 MB em até 5 min de repouso. **Com uma página leve, não confirmado** | O repositório não tem medição da b8 com uma só página. Medir antes, ou tirar "or one light page" |
| 4 | Site e notas da b8: macOS | "macOS 11 or newer" | macOS 12 | `LSMinimumSystemVersion` é `12.0` em `packaging/macos/build_app.sh`; README e CONTRIBUTING dizem 12. O site e `packaging/release-notes.md` ficam fora do meu território |
| 5 | Site, "antivirus engines" | Instalador do Windows com 2 detecções | 3 de 70 | VirusTotal, análise de 28/12/2026 13:16 UTC: entrou a Microsoft (`Trojan:Win32/Wacatac.B!ml`). README corrigido nesta branch |
| 6 | "18 MB em repouso" (citado por você) | 18 MB | Não use | Não achei medição da b8 com esse valor. Os próximos são 23,2 (Nova aba) e 21,3 (minimizado). Os "18 MB" do `CLAUDE.md` são de um teste da b4 com outro recurso |

## Os outros números

| Onde | Valor | Situação | Origem |
|---|---|---|---|
| Notas da b8 | Nova aba em repouso: 23 MB, era 95 | Confere | README: 23,2 e 95,5 |
| Notas da b8 | Quatro sites reais: 156 MB, era 288 | Confere | README, 60 s depois do último |
| Site | ~23 MB e ~156 MB de bytes privados | Confere | README. Cuidado: "156 MB" também é a RAM de quatro sites, outra medida |
| Site | Quatro sites: "about 150 MB" parado, 390 MB em uso | Confere | README: 142 e 156 em duas séries; 390 rolando as páginas |
| Site | −86% com 50 abas leves suspensas | Confere | Bytes privados, 2.145 para 299 MB |
| Site | 567, 225, 2.145 e 299 MB (gráfico) | Confere | README, bytes privados |
| Site | Linux: ~157 MB (PSS) | Confere | README, máquina virtual sem placa de vídeo |
| Site | Linux: ~42 MB só dele | **Não confirmado** | Não está no README nem em `benchmarks/results` |
| README, pergunta dos 700 MB | 302, 706 ou 807 MB | **Corrigido** para 156, 723 ou 297 | Eram de uma compilação anterior; a tabela da mesma página já tinha os novos |
| README | Programa do Windows: cerca de 7 MB | Confere | 7.030.784 bytes na release |
| Site | Instalador: 2,7 MB, "under 3 MB" | Confere | 2.843.114 bytes = 2,71 MiB (2,84 MB em base decimal) |
| README e site | Lista de bloqueio "Balanced" | Confere | `tierStandard` = "Balanced" em `ui/locales/en.json`. "Standard" é outra coisa: o nível de privacidade |
| README | 1.753 textos, 4 idiomas | Confere | Contados nos 4 arquivos |
| README e site | 18 temas | Confere | `Theme` em `src/config.rs`, sem contar o personalizado |
| README e site | 47 comandos de teclado | Confere | Contados na tabela `COMMANDS` de `src/keys.rs` |
| README, limitações | 95 MB em uso, 155 MB de bytes privados | Confere com a tabela | A tabela de quatro sites mostra 104 MB "just opened": outro momento |

## Por que o número em repouso varia

20 s depois do último uso, a b8 devolve RAM ao Windows, e a pega de volta quando você usa. Por isso a mesma Nova aba aparece com 104 MB (recém-aberta), 23 (30 s) e 32 (5 min). Os bytes privados quase não mudam: 155 na b7.1 e 156 na b8.

Uma frase que serve em qualquer lugar:

> Cerca de 23 MB de RAM em repouso com uma Nova aba no Windows (perto de 100 MB em uso), medidos na 1.0-b8 com o número do Gerenciador de Tarefas.

Para "70 MB ou menos", falta esta medição: b8 da release, perfil vazio (`MB_PROFILE_DIR`), uma página leve, 60 s sem uso, soma do conjunto privado de todos os processos, 3 rodadas.

## Textos que se contradizem, sem número

- As notas da b8 dizem que a versão da Store "is planned"; README e site dizem que já foi enviada.
- A resposta na issue 19 diz que a Store resolve os avisos pela raiz. Isso só vale para a cópia da Store.
