# Starling • salvamento no Android e revisão C6/C7

Base de código `ef8a993` do PR #1. Proposta de Yuichi em `8f72bbb`, documento `docs/contratos-mundo-entidades.md`. Esta revisão pode ser aplicada sobre qualquer uma das duas bases. C1 a C5 continuam na versão 1.

## Como interpretar a falha

O diagnóstico anterior registrou uma recusa às 17h49min23s. A gravação seguinte terminou em 3,89 s. Essa sequência não permite concluir que houve perda, vazamento, retentativa automática ou relação causal com o pacote POCO.

Neste fork, todos os caminhos abaixo são relativos a `crates/sunrise-client/src/`.

1. A perda de foco e a suspensão da janela passam por `game/world/saving/starling.rs`. A janela registra uma tentativa por passagem ao segundo plano. O sinal `saved_for_background` indica que esse caminho já foi visitado. Ele é marcado até antes dos testes de elegibilidade. Não comprova escrita em disco.
2. O cliente com servidor integrado envia `OwnerRequest::SaveForBackground` e pode ativar a pausa. O envio não tem resposta de conclusão. `game/world/integrated.rs` atende a fila entre ticks e `game/world/owner_link.rs` chama `save_for_background_here`. A transição para pausa também pode chamar `save_game_with(false)` independentemente. Existe ainda o caminho local sem servidor integrado. Uma hipótese limitada a uma interrupção no meio do tick do próprio servidor é insuficiente.
3. `game/world/autosave.rs` verifica a admissão antes dos callbacks e das escritas. `join_seq/visibility.rs` mantém o contador global, inclusive para passes sem vínculo e dimensões estacionadas. O teste com duas threads reproduz o bloqueio entre threads. Só o rastreamento do episódio real pode atribuir origem no aparelho.
4. O envio aceito, a admissão, o enfileiramento de escrita e a confirmação dos gravadores são etapas diferentes. O observador de escrita espera pelo flush. Não antecipar sucesso nem usar `expire()` como reparo.

## Diagnóstico proposto

O erro mantém o prefixo `entity pass is lifted` e inclui `active`, lido uma vez na decisão. As mensagens de segundo plano distinguem o canal fechado, a operação local, o servidor integrado e a espera pelo disco. A instrumentação não altera o contador, o formato do save, o agendamento nem a política de retentativa.

Para investigar em uma build que contenha o patch, usar `STARLING_TRACE_ENTITY_PASSES=1` desde a inicialização. No Android a opção pertence ao `sunrise-args.txt` privado de uma instalação de desenvolvimento. Preservar as outras linhas e remover a opção após o teste. Reiniciar o processo ao mudar a opção. O rastreamento ativo adiciona sincronização e leitura do relógio nos empréstimos. Deixá-lo desligado ao medir desempenho.

Com a opção ativa, até 16 registros simultâneos mostram arquivo e linha, thread, idade e, quando há vínculo de residência, família e chave interna da dimensão. A posição pode apontar para uma função intermediária. O conjunto de amostras pode mudar depois da leitura do contador. `sampled=0` com `active>0` não prova vazamento. A chave de dimensão vale apenas dentro daquela sessão. Não há nomes de jogadores ou conteúdo de inventários.

Para o teste no aparelho, em mundo descartável, comparar minimizações com e sem o pacote, retornos rápidos, suspensão prolongada e saída. Registrar a sequência desde a perda de foco até o próximo flush ou erro. Após reabrir conferir o total no jogador, baú e entidades no chão. Se persistir uma mesma origem, investigar o caminho de devolução. Se a recusa for transitória, avaliar um pedido pendente com limite, atendido mesmo em pausa, preservando erros de disco e a saída final.

## Parecer sobre C6 e C7 v1

Aprovar a direção de leitura por valor em lote. Manter as duas interfaces como propostas até validar a fase 2 do Fabric Host no aparelho e alinhar os detalhes abaixo com o shim. Nenhuma capacidade nova deve ser anunciada ao analisador.

- O lote identifica versão, sessão do mundo, lado, dimensão e tick ou geração do snapshot. Uma resposta nunca mistura dois estados. Trocar de mundo ou dimensão invalida a leitura anterior. Cancelamento e reentrância não se aplicam a esses valores. Não chamar Java durante a captura.
- **C6.** O servidor captura apenas chunks já carregados em ponto seguro. O cliente usa apenas a cópia que conhece. Preservar ordem e posições duplicadas. Distinguir ar real de posição fora dos limites e chunk ausente. Por exemplo, ao ler duas posições vizinhas separadas pela borda de um chunk descarregado, a segunda deve apresentar recusa identificada e jamais provocar geração.
- **C7.** Capturar depois da restituição das entidades, com identificador válido para aquele snapshot. Diferenciar ausência de entidade e snapshot indisponível. Um ID reutilizado no tick seguinte não revalida a referência antiga. O cliente só recebe o estado já visível e autorizado. Definir os campos serializáveis antes de aceitar qualquer mod. Não expor NBT integral, ponteiros do motor ou escrita.
- Antes da ativação, testar versão incompatível, consulta durante empréstimo, invalidação ao trocar de mundo, dimensão estacionada, remoção e reuso do ID, visibilidade do cliente e leitura em lote sem JNI por posição ou entidade. Recusas devem identificar a capacidade conforme C1.
