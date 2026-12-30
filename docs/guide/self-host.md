# Развернуть на своём сервере

UserIO открыт по лицензии MIT. Всё ниже собирается из публичного репозитория: приватные реестры, ключи и файлы с чужих серверов не нужны.

## Быстрый запуск в Docker

Нужны Docker с BuildKit на Linux/amd64. Первая сборка компилирует программы на Rust и Go и занимает десятки минут. Backend и опциональные голосовые образы устанавливают один и тот же wheel UserIO с обязательным Rust-ядром ABI3; отдельной сборки ядра для голосовой роли нет.

```bash
git clone https://github.com/megamen32/universal-userio.git
cd universal-userio
docker build --target backend -t universal-userio .

umask 077
{ echo "USERIO_SEED_USERNAME=owner"; echo "USERIO_SEED_PASSWORD=$(openssl rand -hex 16)"; } > .env.owner-seed
{ cat <<'EOF'
USERIO_HOST=0.0.0.0
USERIO_DB_PATH=/var/lib/universal-userio/userio.sqlite3
USERIO_OWNER_SEED_FILE=/run/owner-seed
USERIO_AI_ENDPOINT=http://127.0.0.1:4000/v1
USERIO_AI_MODEL=ваша-модель
USERIO_AI_TOKEN=ваш-ключ
EOF
printf 'USERIO_%s=%s\n' API_TOKEN "$(openssl rand -hex 32)"; } > .env

docker run -d --name userio --init -p 127.0.0.1:18093:18093 \
  -v userio-data:/var/lib/universal-userio \
  -v "$PWD/.env.owner-seed:/run/owner-seed:ro" \
  --env-file .env \
  universal-userio python -m universal_userio.runtime
```

Строки `USERIO_AI_*` в `.env` укажите для любого сервиса с API в формате OpenAI. Без настоящего ключа сервер запустится, но черновики и сводки работать не будут.

Откройте `http://127.0.0.1:18093/` и войдите с именем и паролем из `.env.owner-seed`. Оба файла `.env*` не попадают в Git. База и сессии хранятся в томе `userio-data`.

Другие образы: `frontend` раздаёт сайт через nginx, `voice` добавляет звонки и встречи, `portable-voice` содержит только голосовой движок. Для звонков нужны свои сервисы распознавания и синтеза речи и набор записанных фраз ожидания: в репозитории их нет. `compose.yaml` описывает рабочую установку авторов с её каталогами на диске, для первого запуска он не подходит.

Дальше описана установка того же пакета без Docker. Для обычной работы голосовую роль запускать не нужно.

## Подготовьте окружение

Для текущего HTTP runtime со встроенным Fast Agent используйте Python 3.12+, Git, Rust/Cargo 1.95+ и системный компоновщик. Библиотека stdlib-адаптеров и metadata пакета допускают Python 3.10+, но это не заменяет требования Fast Agent 0.10.43. Зависимости каналов ставятся отдельно. Команда pip запускает тот же обязательный Rust build с Cargo.lock; если ядро собрать невозможно, установка завершается ошибкой, а не переходит на Python.

```bash
git clone https://github.com/megamen32/universal-userio.git
cd universal-userio
python3 -m venv .venv
. .venv/bin/activate
python -m pip install -e '.[fast-agent]'
```

Для нужного канала установите соответствующее дополнение, например:

```bash
python -m pip install -e '.[telegram]'
```

Проверить свою копию можно тестами на Python 3.12:

```bash
python -m pip install -e '.[test,fast-agent,telegram,max,chatgpt,matrix-calls,telemost]'
python -m pytest -q
```

Из системы тестам нужен `ffmpeg`, запускать их надо под обычным пользователем, не под root. В Ubuntu 24.04 двум тестам ещё мешает запрет сетевых пространств имён; команда, которая его снимает, есть там же, где сборка ниже.

Тестам архива звонков нужна собранная программа из `tools/userio-archive-intake`; команда есть в `.github/workflows/public-build.yml`.

## Задайте конфигурацию

Используйте `.env.example` как перечень настроек. Настоящие секреты храните вне Git с ограниченными правами. Для владельца предусмотрен отдельный seed-файл с именем пользователя и паролем.

Секреты должны быть переданы в окружение процесса или штатный механизм загрузки. Само создание файла с произвольным именем не настраивает службу.

## Запустите HTTP-сервис

При настроенном окружении:

```bash
python -m universal_userio.runtime
```

Проверенная конфигурация по умолчанию слушает `127.0.0.1:18093`. В systemd-развёртывании используются файлы из `deploy/` и отдельные постоянные каталоги состояния.

## Подключите транспорт

Запуск HTTP API не запускает все каналы автоматически. Telegram и WhatsApp используют отдельные коннекторы; почте нужен воркер; VK зависит от браузерного расширения; MAX настраивается своим ingress-процессом.

Для каждого канала проверьте привязку аккаунта к пользователю, входящее сообщение и исходящий маршрут. Начните без автоматической отправки.

## Опубликуйте HTTPS

Поставьте перед локальным сервисом reverse proxy с HTTPS. Он должен корректно передавать `Host` и `X-Forwarded-Proto`. OAuth discovery и `/mcp` должны быть доступны снаружи по одному согласованному адресу.

Не отключайте авторизацию API ради работы лендинга или документации. Публичная статика и приватные данные обслуживаются разными маршрутами.

## Обновляйте с возможностью отката

Для рабочего сервера используйте штатный `scripts/runtime_release.py` и [инструкцию развёртывания проекта](https://github.com/megamen32/universal-userio/blob/main/deploy/INSTALL.md). Процедура включает зафиксированную версию, манифест, резервную копию управляемых файлов, проверку и canary.

Храните базу, сессии каналов и секреты отдельно от кода. Перед обновлением проверьте резервные копии и ресурсные ограничения. Не заменяйте рабочее дерево командами, которые удаляют чужие незакоммиченные изменения.

<details>
<summary>Исходники и справка</summary>

- [UserIO · README и контракт каналов](https://github.com/megamen32/universal-userio/blob/main/README.md)
- [UserIO · развёртывание](https://github.com/megamen32/universal-userio/blob/main/deploy/INSTALL.md)
- [UserIO · универсальные адаптеры](https://github.com/megamen32/universal-userio/blob/main/docs/2026-09-03-universal-adapters-spec.md)

</details>
