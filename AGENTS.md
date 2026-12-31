# UserIO communications boundary

## Connector unification direction

Use Rust for new runtime work and migrate existing runtime code toward Rust as
practical, following the functional paradigm and separating pure transformations
from I/O. Connector interfaces remain language-neutral: core selects by declared
account capabilities and must not depend on provider internals. Do not perform a
retroactive bulk rewrite. The living rollout is
[.planning/connector-unification.md](.planning/connector-unification.md).

Implement **one reusable MCP facade** over the existing language-neutral
HTTP/JSON connector contract. Configure each instance for one or multiple
providers; never implement or fork an MCP gateway per provider. Providers
declare different subsets of shared semantic operations and retain their
native transports behind the contract. Capabilities are not permissions:
authenticate and authorize each exact user/account/operation before dispatch,
preserve request identity and authoritative readback, and keep provider-specific
logic out of the gateway. See the authoritative
[architecture](docs/COMMUNICATIONS-ARCHITECTURE.md#one-reusable-mcp-facade-target)
and [connector protocol](docs/connector-contract-v1.md).
For ChatGPT, execution is primarily in Agent Herder; audit existing consumers
before replacing legacy CDP/Web paths, prefer a thin Herder-backed connector
or retire proven-unused paths. Keep the same interface and ownership rules;
this target is not a claim of deployed support or authorization to migrate live users.

For new text files in any language, warn above 400 lines and fail above 600.
Lightweight Python complexity checks are advisory only. Existing files are not
subject to a retroactive bulk rewrite.

Read the parent source-ownership rules and
[docs/COMMUNICATIONS-ARCHITECTURE.md](docs/COMMUNICATIONS-ARCHITECTURE.md) before
changing communications, calls, channel documentation or runtime placement.

UserIO is the universal gateway for accounts, messages, chats, files, history,
calls and meetings. Telegram, Matrix/MatrixRTC, Telemost and cellular/SIM are
separate account-scoped channels. Never reduce the product to Android calling.

Notice Place owns the agent/operator notification and question API/MCP, contact
policy, escalation, deduplication and canonical answers. It delegates actual
communications to UserIO. Ordinary UserIO reading and messaging remain available
directly. Calling primitives are not permission to bypass the owner's contact policy.

UserIO Voice / AgentCall is an internal media/AI implementation, not a third
public calling product. Asterisk and GSM2SIP belong to the cellular transport,
not every internet channel. Keep live ownership distinct from old service names.
Do not restart/remove a working voice runtime to simplify a diagram or migrate
an adapter without checking active calls, authorization, verified replacement
and rollback. Never expose credentials, phone numbers or private transcripts.

Guard only effects UserIO owns. Let harmless replays through or consult the
component that owns the state. Keep and log fences for harmful repeats under
an exact event identity, not a chat, person or payload. Preserve sign-in,
permissions, and owner limits.

Discover exact installed API/MCP schemas and capabilities before use. Accepted,
queued, ringing, answered and explicitly confirmed decisions are different.
Actively verify an unknown delivery against the original request identity,
provider and recipient history, current state, and available audit evidence.
Continue independent work while investigating. Use a confirmed delivery; when
the evidence establishes that no delivery occurred, a corrected authorized
attempt linked to the original may proceed. Do not assume that missing evidence
proves absence or bypass a stop, access refusal, or mandatory check.

Write operational instructions, code comments and agent coordination in English;
keep Russian user-facing guides/responses in Russian and preserve raw evidence.
Keep the canonical architecture in one place with links from guides and runbooks;
regenerate the documentation site with the existing builder after guide edits.


<!-- owner-rule:no-personal-phone-tests:2026-10-23:begin -->
## СТРОГОЕ ПРАВИЛО ВЛАДЕЛЬЦА: тестовые звонки только Matrix
Решение владельца от 23.10.2026 02:36 UTC. Действует постоянно, в любое время суток, для всех агентов, дочерних сессий, проверок, демонстраций, канареек и приёмки. Это более позднее ограничение заменяет прежние общие разрешения на голосовые тесты.

1. Запрещено звонить на реальный телефон владельца или любого человека ради разработки, проверки, отладки, демонстрации, приёмки или проверки эскалации. Нельзя использовать PSTN/GSM/SIM/внешний SIP, Android dialer, телефонный fallback или перенаправление для такого теста. Нельзя будить владельца звонком, сигналом вызова либо уведомлением о тесте.
2. Голосовые тесты проводятся только между отдельными тестовыми бот-аккаунтами Matrix/MatrixRTC в изолированной тестовой комнате: агент звонит тестовому агенту/самому себе. Личный аккаунт Matrix владельца, его рабочая комната и его мобильный клиент не являются тестовым собеседником. Перед вызовом подтвердить тестовые account_ref, target и room_id и отсутствие телефонного маршрута/fallback. Если изоляция неизвестна, вызов не выполнять.
3. Немедленно прекратить уже идущий тестовый вызов человеку и отменить относящиеся к нему ожидающие/повторные вызовы. UNKNOWN/accepted вызов не повторять; читать квитанцию и состояние. Не делать новый звонок для проверки этого запрета.
4. Общие фразы «протестируй», «проверь end-to-end», «разрешаю тесты», старые QA-разрешения и наличие контакта/токена не дают разрешения звонить человеку. Исключение возможно только по НОВОМУ явному указанию владельца на конкретный реальный адресат и конкретный звонок. Не запрашивать его ради продолжения обычных тестов: использовать Matrix.
5. Не маркировать тест как боевой инцидент для обхода правила. Тестовые события должны идти в тестовые контакты/комнаты без эскалации на телефон. Настоящие нетестовые инциденты и явно заказанные владельцем реальные звонки сохраняют отдельную действующую политику; не отключать всю связь или чужие вызовы.
6. Руководитель передаёт это правило каждому уже назначенному голосовому/уведомительному исполнителю и включает его в существующий TEST_ACCESS/план приёмки. Доказательство приёмки: тестовые Matrix-участники и квитанция; реальных телефонных наборов/уведомлений владельцу ноль.
<!-- owner-rule:no-personal-phone-tests:2026-10-23:end -->

## Owner requirements go to the herder tree

When you hear an owner requirement about this project, file it in the shared list of herder (agent-herder) in the same turn: `goal_set` with `topic: "universal-userio"`, `parent` if the topic has a goal, and `gain: "owner"`; the first line of `text` is their own words with the date and link. Work that is put off always gets a `due` date; set `remind: true` when the owner put it off. Start agent proposals with «Предложение агента <name>», without `gain: owner`. Put standing requirements in this guide. The shared goal tree is the only wish list. The repository is public: no secrets, addresses or personal details.

If UserIO is inconvenient or broken for agents, repair it yourself instead of asking the owner or working around it.
