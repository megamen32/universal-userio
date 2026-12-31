# Владелец звонков

UserIO владеет вызовом, ожиданием ответа и подключения, аудиопотоком, записью
и завершением. Канонический голосовой движок: `src/universal_userio/voice/`;
Matrix/Telegram transport workers находятся в основном пакете UserIO.
Notice Place определяет, какой инцидент требует уведомления, применяет тихие
часы ко всем автоматическим каналам и передаёт инцидент в UserIO. Exmanager
владеет адаптером своего секретаря и его диалоговой логикой.

ServersAdministartion хранит топологию, инструкции SSH/SIP/Android и сведения
о размещении. Старый каталог ai-bridge сохраняется как исторический источник
для незавершённого чужого WIP/PR5; новый runtime больше не исполняет его исходники.
Новые продуктовые правки движка публикуются из UserIO. Принятый код перенесён
из опубликованных Admin commits74fb73dc,c1d246f66d,7e6d46ce12; сохранены все
записи, конфигурация, банковские/внешние действия и прежние результаты.

Совместимые пути `/usr/local/lib/agentcall/*.py` ведут на опубликованный runtime
UserIO. Адаптер `agentcall_secretary_voice.py` ведёт на опубликованный Exmanager.
PCM greeting/wait-prompts и приватные настройки остаются в существующих
операторских каталогах; `AGENTCALL_ASSET_ROOT` по умолчанию указывает туда же.
Никакой новой очереди, модели, токена или демона перенос не создаёт.
Выбранный Rust STT transport использует исходный прямой HTTP без прокси,
включая incremental streaming/SSE, с исходными URL, model, key, timeout и
полями multipart. Также доступен только доказанный legacy HTTPS: явно
настроенный SSL_CERT_FILE, без действующего CA-directory и непропущенного
прокси, стандартный urllib SSL context. Тот же защищённый файл читается
из одного descriptor, его certificate-only DER roots точно совпадают с
legacy trust, и существующий pinned Rustls использует только эти roots,
HTTPS-only, без default-root merge, redirect или повторной отправки.
Default/mixed/lazy CA-directory, иной context и proxy остаются fail-closed;
явный Python rollback сохраняет прежний транспорт и доверенную конфигурацию.
SSE закрывает поток после done, ошибки либо callback; чтение ограничено
исходным socket timeout, не новым мгновенным interrupt.
Для qwen-warm TTS и исходного CPU Silero fallback используется тот же
выбранный HTTP/доказанный HTTPS transport, исходный text/language/engine form
и timeout. Silero сохраняет AGENTCALL_TTS_SILERO_URL, engine=silero и timeout=10;
порядок fallback не меняется. Остальные provider-specific TTS пути пока не
перенесены; проверка WAV/PCM остаётся в общей существующей цепочке.
Для qwen-site выполняется исходный POST /api/speak и затем GET выданного
провайдером относительного path-suffix на том же origin, с тем же x-tts-uid
и timeout/CA. Чужой origin, traversal, redirect или неверный ответ отклоняются
без повторной отправки. Никакого нового credential, endpoint или модели.
Настроенный MiniMax one-shot TTS использует тот же Rust HTTP/доказанный HTTPS
transport, исходный bearer/model/voice/text и фиксированные JSON audio/voice
settings; provider status, hex WAV и PCM quality интерпретируются прежним
caller. Неиспользуемый в фактическом call graph stream_synthesize и отдельные
Android/phone synthesis effects пока не перенесены.
Raw voice reply/opening и startup Ollama warm используют тот же выбранный
Rust HTTP/доказанный HTTPS transport с исходными Ollama/OpenAI/GLM payload,
URL/model/credential/timeout; provider routing, status fallback и history
остаются у существующего caller. Никакого tool replay. Native повторяет
только доказанный OS ConnectionReset при чтении уже полученного response body
в исходном одноразовом retry; reset/EOF на connect/write/status/header у ureq
не различим с legacy URLError/RemoteDisconnected и не повторяется.
Явный Python rollback сохраняет прежнюю точную retry семантику.
Фактический admitted private control callback использует typed Rust dispatch
question/Matrix/Telegram/PSTN/incoming маршрутов после прежнего lifecycle
admission; исходные account/session проверки и callbacks не заменены.
Dedicated incoming остаётся отдельной host-only проверкой. Сам host listener
пока Python: native-server содержит планы выбора/permissions, но не
доказанный native host admission/listener producer. Новый listener или grant
не создаётся.

Автоматические звонки:00:00–12:00 Europe/Moscow; все не emergency отменяются
до резервирования отправки. Уже неизвестные provider outcomes не повторяются.
Прямой контролируемый пользовательский вызов имеет отдельное явное назначение.
Ожидание ответаTelegram120с и подключения60с не входит во время разговора.

Бюджет gateway сохраняется: RAM1.5/2GiB, CPU200%, swap512MiB,tasks128,IOWeight50,
безGPU; один voice transport одновременно. Исходные проверки768MiB hard,
CPU2,tasks128,swap256MiB,IO10,temp128MiB; expected40s/emergency400s.

По просьбе владельца15октября Telegram setup увеличен: ответ120с/соединение60с.
Внешние gateway/manager окна разговора+340с; NoticePlace535с, HTTP550с.
Это конечное время на подготовку/ожидание, без повышенияCPU/RAM/parallelism;
время разговора начинается после установления медиа. Отказ собеседника или
завершение вызова самимTelegram прекращает ожидание раньше.

Telegram handshake budget15Oct: native8.0.0 fixture on this66-interface host
produced53packets/207307bytes (largest10358bytes). Two signalling queues are
bounded256KiB and256items each; up to8 outgoing RPCs per active voice transport,
also capped8 in the parent. This replaces64 eagerly created callback tasks and
one serial parent RPC. Native peer packets wait until connect_p2p initialization.
Fresh admission measurement: hostavailable33GiB; core197MiB/6tasks under384/512MiB,
64tasks; gateway40MiB/2tasks under1.5/2GiB,128tasks. Existing cgroup limits stay
unchanged; queue allowance512KiB aggregate, no extra provider account or worker.
Real recipient canary must confirm this budget after installation.
Native callbacks now wait for queue admission (maximum30s) instead of enqueueing
unlimited loop callbacks or aborting a valid burst. This provides backpressure
without increasing the256KiB queue caps; close releases a blocked producer.
Input packets have an admission acknowledgement: the connector sends the next
packet only after the worker admitted the previous one. A separate pending
admission task keeps crypto/discard RPC replies flowing even when input is full.
Slow100ms native8.0.0 loopback and full-input/RPC coexistence are focused
integration checks; neither requires a provider call or reuses a live receipt.
