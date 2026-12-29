# Документация UserIO

**[Открыть руководство с поиском](https://msg.bezrabotnyi.com/docs/)** · [Начать](guide/quickstart.md) · [README](../README.md)


## Начало

- [Ваши чаты. Ваш ИИ.](guide/overview.md) — Почта и мессенджеры становятся инструментами вашего ИИ.
- [Первый аккаунт и первый результат](guide/quickstart.md) — От регистрации до полезного ответа по вашей переписке.
- [Аккаунт и доступ](guide/account.md) — Что требуется для регистрации и как связаны ваши подключения.

## Каналы

- [Выберите канал](guide/channels.md) — Способы подключения и условия работы каждой интеграции.
- [Telegram](guide/telegram.md) — Подключите личный и рабочий аккаунты независимыми сессиями.
- [Вход в Telegram](telegram-sign-in.md) — QR, код, облачный пароль и восстановление свежей переписки.
- [Gmail](guide/gmail.md) — Своя IMAP-почта, пароль приложения; отправка отдельно.
- [Яндекс.Почта](guide/yandex.md) — Самостоятельное IMAP-подключение; SMTP отдельно.
- [WhatsApp](guide/whatsapp.md) — Подключение личного WhatsApp через связанное устройство.
- [MAX](guide/max.md) — Личный аккаунт через отдельный неофициальный коннектор.
- [VK](guide/vk.md) — Одноразовый вход и серверное чтение личных чатов без постоянно открытого браузера.
- [Matrix](guide/matrix.md) — Подключение собственного homeserver для чтения.
- [Android SMS](guide/phone.md) — APK для Android с root и без root; native-архив отдельно.
- [Звонки](guide/calls.md) — Telegram, Matrix и сотовая связь: отдельные возможности одного UserIO.
- [Телемост](telemost.md) — Встречи, видимое подключение, запись и расшифровка.

## Работа в кабинете

- [Чтение и вложения](guide/reading.md) — Режим скрытности, авторы групп и история.
- [Сообщения и черновики](guide/drafts.md) — Ваш текст сразу, ИИ после подтверждения; редактирование MAX.

## ИИ и автоматизация

- [Подключите свой ИИ](guide/connect-ai.md) — Один MCP-адрес для работы с подключёнными переписками.
- [MiniMax Code и UserIO](guide/minimax-code.md) — Импортируйте UserIO как отдельный Agent Plugin на macOS.
- [Передача новых сообщений](guide/incoming-webhooks.md) — Пошаговый путь к HTTPS webhook для Agent Herder.
- [Webhook для новых входящих](incoming-webhooks.md) — Подписанные HTTPS-события для Agent Herder и других обработчиков.
- [Секретарь на новых входящих](guide/secretary.md) — Обычная оценка Fast Agent и отдельный подробный анализ.
- [Три полезных сценария](guide/recipes.md) — Готовые задания для переписки, продаж и договорённостей.

## Разработчикам

- [Как устроен User.io](guide/architecture.md) — UserIO выполняет связь; Notice Place управляет уведомлениями и вопросами.
- [Единая архитектура связи](COMMUNICATIONS-ARCHITECTURE.md) — Английский нормативный контракт владельцев, каналов и внутренних компонентов.
- [MCP: инструменты и вызовы](guide/mcp.md) — Обнаружение схем, чтение каналов и подтверждённые действия.
- [HTTP API](guide/http-api.md) — Основные маршруты, авторизация и правила интеграции.
- [Развернуть на своём сервере](guide/self-host.md) — Локальный запуск, подключение каналов и публикация HTTPS.

## Помощь

- [Приватность и отправка](guide/security.md) — Кому доступны сообщения и какие действия требуют отдельного решения.
- [Если что-то не работает](guide/troubleshooting.md) — От ошибки входа до задержек секретаря.
- [Частые вопросы](guide/faq.md) — Стоимость, аккаунты, ИИ и текущие ограничения.

## Справка

- [Полная техническая справка](guide/reference.md) — Все контракты, примеры и эксплуатация.

- [Версии и источники](guide/sources.md) — На каких контрактах основаны инструкции и что требует повторной проверки.


## Полные технические инструкции

- [Runtime: инструменты, политики, адаптеры](RUNTIME-REFERENCE.md)
- [Установка, релизы и откат](../deploy/INSTALL.md)
- [Adapter SDK](adapter-sdk.md)
- [Android: APK и отдельная телефония](PHONE-CONNECT.md)
- [SMS: native и непрерывная синхронизация](SMS.md)
- [Airlock: идентичность, курсоры, точное подтверждение](airlock.md)
- [Ресурсные бюджеты](resource-budget.md)
- [Matrix-мост MAX и VK](../deploy/matrix-provider-bridge/README.md)
- [WhatsApp bridge](../deploy/whatsapp-bridge/README.md)
- [VK extension](../extensions/vk-inbox/README.md) · [Установка](../extensions/vk-inbox/INSTALL.md)
- [Пример read-only API](../examples/userio/read_accounts.py)
- [Сборщик документации и проверки](../tools/userio_docs/README.md)


## История решений и проверки

Эти датированные документы сохраняют результаты конкретных проверок. Текущие формы и возможности описаны в руководстве выше.

- [Универсальные адаптеры: спецификация сентября](2026-09-03-universal-adapters-spec.md)
- [Telegram read parity, 10 октября](telegram-read-parity-2026-10-10.md)
- [Telegram unread history, 11 октября](telegram-unread-history-2026-10-11.md)


## Дополнительные справочники

- [Telegram Rust connector](../connectors/telegram-grammers/README.md)
- [Historical Node Telegram compatibility reference](../deploy/telegram-qr-connector/README.md)

[Поиск всей истории: текст, смысл и исходные сообщения](history-search.md).
