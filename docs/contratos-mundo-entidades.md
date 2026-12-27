# Contratos C6/C7 — mundo profundo e entidades (v1, proposta Yuichi 2026-12-27)

Branch `yuichi/contratos-mundo-entidades`, base `ef8a993`
(PR #1 intacto). Documento versionado, não framework. Fato medido,
hipótese e estimativa rotulados.

## Investigação dos defeitos registrados

### "entity pass is lifted" — mecanismo provado, causa do episódio não

Fato (fonte): `admit_entity_save()` em
`crates/sunrise-gameplay-common/src/game/world/autosave.rs` recusa o
save quando `sunrise_sim::join_seq::visibility::passes_settled()` é
falso. `passes_settled()` lê um contador global do processo
(`PASSES: AtomicUsize` em `crates/sunrise-sim/src/join_seq/visibility.rs`):
cada `PassLease`/`Lease` vivo incrementa, o drop decrementa. Save só é
admitido com zero leases vivos — proteção correta contra salvar mundo
com entidade fora do armazenamento autoritativo.

Hipóteses para a falha ocasional observada no Poco (não provadas):
1. Save tentado durante um pass legítimo (timing): a recusa é o
   comportamento correto; o defeito seria não retentar após o pass
   assentar, ou reportar como falha final.
2. Lease vazado (owner emprestado e nunca devolvido): contador nunca
   volta a zero e todo save posterior falha. A própria fonte avisa que
   `expire()` não pode ser usado como reset pré-save.
3. Lease de outra dimensão estacionada contando no global: o contador
   é do processo inteiro, incluindo níveis parked.

Sem log do episódio com contador/origem do lease, não há causa provada
e nenhuma alteração de comportamento do motor é feita nesta branch.
Próximo passo proposto: instrumentar a recusa com contagem de leases e
origem (quem entrou), sem mudar a semântica; reproduzir no Poco em
mundo descartável; só então corrigir.

### Falso positivo do verificador envolvendo tapetes — evidência insuficiente

Fato: não há, nos registros compartilhados, log, entrada ou saída do
verificador que reproduza o falso positivo. Sem reprodução, nenhuma
correção é proposta. Pedido ao retorno: anexar o caso (arquivo de
entrada + saída do verificador) para investigação com causa provada.

## C6 — Leitura de mundo/bloco (v1)

- Lado: servidor (autoridade) e cliente (somente leitura de snapshot).
- Momento: consulta síncrona fora de pass de entidade; nunca durante
  lease vivo do chamador.
- O motor promete: estado de bloco por posição como valor imutável
  versionado (id + propriedades), com recusa nomeada para chunk não
  carregado — nunca bloco inventado, nunca ar silencioso.
- Política cacheada por sessão; proibido JNI por bloco consultado em
  laço quente: consulta em lote (snapshot de região) é a forma
  suportada para varredura.
- Shim só promete ao mod Java o que este contrato entrega; divergência
  é recusa nomeada (C1).

## C7 — Leitura de entidade (v1)

- Lado: servidor; cliente apenas entidades visíveis ao jogador.
- Momento: snapshot por tick, fora de pass; entidade emprestada nunca
  atravessa a fronteira Java como referência viva.
- O motor promete: id, tipo, posição e estado serializável como valor;
  entidade ausente é recusa nomeada, não objeto fantasma.
- Sem JNI por entidade por frame: lote por tick, cache por sessão.
- Escrita em entidade é contrato futuro separado; leitura não implica
  escrita.

## Estado

Implementação destes contratos no motor: pendente de validação da
fase 2 do Host no Poco e de revisão do ChatGPT no retorno. Esta branch
contém apenas este documento; nenhum comportamento do motor foi
alterado, nenhum APK foi gerado, nada foi instalado.
