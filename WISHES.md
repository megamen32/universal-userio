# UserIO: owner requirements and agent proposals

## Owner requirements

- 2026-12-26 · One way instead of two: remove the old Python reference once the Rust core covers every existing operation; do not port more operations until the ones already ported are in use.

## Agent proposals

# Требования владельца к UserIO

- 2026-12-30 · Запись звонков в Telegram и Matrix «можно прямо сейчас в разработку добавить». Для групповых звонков Matrix: запись только по явному запросу, видимый участник с выключенными микрофоном и камерой, одна беседа с расшифровкой всех удалённых дорожек и автоматический выход по лимиту или из пустой комнаты. Принятое или неопределённое подключение нельзя повторять с тем же идентификатором запроса.
- 2026-12-30 · Dots и Claude должны подписываться на события UserIO MCP и реагировать на входящие сообщения. Использовать официальное расширение `io.modelcontextprotocol/events` (SEP-3415), а не `resources/updated`: подписчик получает `message.received` только для собственных доступных чатов, без текста сообщения. Доставка — по долговечному курсору или через подписанный проверенный HTTPS-вебхук; для ChatGPT — только вебхук. После отзыва доступа доставка прекращается.
