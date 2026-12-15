# Antigravity Proxy (macOS)

Упрощённая и изолированная сборка на базе [`confeden/Antigravity`](https://github.com/confeden/Antigravity) под **macOS 13+** (Apple Silicon и Intel).

Вся логика платных шлюзов, сторонних DNS-подмен (`dns-ai.ru`, DoH/DoT), публичных прокси-пулов и Windows/Linux-слоёв удалена. Задача одна: **весь трафик и DNS-запросы Antigravity идут строго через ваш прокси (fail-closed)**.

---

## Установка из готового релиза (рекомендуется)

1. Откройте [**Releases**](https://github.com/Borntowarn/ag-proxy/releases/latest) и скачайте архив **`Antigravity-Proxy-<версия>-macos-universal.zip`** (или `.tar.gz`).
2. Распакуйте архив и запустите установщик из папки архива в Терминале:
   ```bash
   ./install.sh
   ```
   Скрипт установит `Antigravity Proxy.app` в `~/Applications`, снимет `com.apple.quarantine`, переподпишет бандл и создаст CLI-ссылку `~/.local/bin/ag-proxy`.

   *Альтернативно вручную:* перенесите `Antigravity Proxy.app` в `~/Applications` и выполните в Терминале:
   ```bash
   xattr -dr com.apple.quarantine "$HOME/Applications/Antigravity Proxy.app"
   ```

---

## Первая настройка и ежедневное использование

1. Откройте **`Antigravity Proxy.app`** (из `~/Applications` или Spotlight).
2. Вставьте ваш апстрим-прокси:
   - `http://user:pass@host:port` (HTTP CONNECT)
   - или `socks5h://user:pass@host:port` (SOCKS5 с удалённым DNS)
3. Нажмите **«Проверить»**, чтобы убедиться, что внешний IP, регион и `daily-cloudcode-pa.googleapis.com` отвечают через прокси.
4. Нажмите **«Включить всё»** — поднимется фоновая служба `launchd`, пропишется `AG_LS_PROXY`, и пропатчатся бинарники Antigravity.
5. Для **Antigravity 2.0** нажмите **«Создать ярлык Antigravity (Proxied).app»** (создаёт `~/Applications/Antigravity (Proxied).app`).

После этого держать открытым `Antigravity Proxy.app` **не нужно**:
- **`Antigravity IDE`** и **`agy` (CLI / VS Code)** запускаются как обычно — всё идёт через прокси, включая DNS.
- **`Antigravity 2.0`** запускается через ярлык **`Antigravity (Proxied).app`** — тогда и Electron-оболочка (DNS, OAuth, без QUIC), и `language_server` идут строго через прокси.
- Опциональный патч **`ineligible → inexigible`** включается и выключается отдельным переключателем в окне (по умолчанию выключен).
- Чтобы временно убрать проксирование и вернуть оригинальные файлы — нажмите **«Выключить»** в окне (или выполните `ag-proxy off` в терминале).

---

## Как устроена изоляция трафика и DNS

1. **Локальный шлюз (`127.0.0.1:53129`) — строго fail-closed:**
   - Напрямую пропускается **только** `localhost` / `127.0.0.1` / `::1` (внутренний IPC между Electron и `language_server`).
   - Весь остальной `CONNECT` и HTTP-трафик направляется **только** в ваш апстрим-прокси (`http://` или `socks5h://`).
   - Локальный DNS для целевых доменов **не вызывается никогда**: доменное имя передаётся напрямую на прокси (`CONNECT host:port` или SOCKS5 `ATYP = 0x03`).
   - Если апстрим не задан или недоступен — возвращается `502 Bad Gateway` без отката на прямое соединение.

2. **Go-бэкенды (`language_server`, `agy`):**
   - Однопроходный same-length патч `https_proxy → AG_LS_PROXY`, атомарная запись, ad-hoc переподпись `codesign --force --sign -` и снятие `com.apple.quarantine`.
   - Изолированная переменная `AG_LS_PROXY` задаётся через `launchctl setenv` (`com.agproxy.env`), не затрагивая остальные программы на Mac.

3. **Electron / Chromium (DNS + QUIC):**
   - Для **Antigravity IDE.app** в `Contents/Resources/app/out/main.js` ставится обратимый bootstrap (оригинал сохраняется в `~/Library/Application Support/AGProxy/patch-backups/`) с `--proxy-server`, `--disable-quic`, `--host-resolver-rules="MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1"` и перехватом `app.setProxy` / `session.setProxy`.
   - Для **Antigravity.app (2.0)** подпись `app.asar` (`ElectronAsarIntegrity`) не ломается — те же флаги передаёт ярлык `Antigravity (Proxied).app`.

4. **Фоновая служба `launchd` (`com.agproxy.service`):**
   - Поднимает локальный прокси при входе в систему и (при включённом «Автопатче») восстанавливает патчи после обновлений Antigravity.

---

## CLI-команды

После установки доступна команда `ag-proxy` (если `~/.local/bin` в `PATH`):

```bash
# Задать прокси (HTTP CONNECT или SOCKS5 с удалённым DNS)
ag-proxy set socks5h://user:pass@1.2.3.4:1080
# или HTTP CONNECT:
ag-proxy set http://user:pass@1.2.3.4:8080

# Проверить прокси (IP, регион, доступность daily-cloudcode-pa.googleapis.com)
ag-proxy test

# Включить службу, выставить AG_LS_PROXY и применить патчи
ag-proxy on

# Запустить Antigravity 2.0 или Antigravity IDE с полной изоляцией DNS/QUIC
ag-proxy launch desktop
ag-proxy launch ide

# Создать ~/Applications/Antigravity (Proxied).app
ag-proxy install-launcher

# Посмотреть статус и найденные установки
ag-proxy status

# Выключить службу и полностью откатить все патчи
ag-proxy off
```

---

## Разрешения macOS

Если при первом патче приложения в `/Applications/Antigravity*.app` macOS вернёт `Operation not permitted`:
откройте **Системные настройки → Конфиденциальность и безопасность → Управление приложениями** и включите доступ для **Antigravity Proxy** (и при использовании CLI — для **Terminal** / **iTerm**).

---

## Сборка из исходников

Если Rust ещё не установлен:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

Сборка под текущую архитектуру и установка в `~/Applications`:

```bash
git clone git@github.com:Borntowarn/ag-proxy.git
cd ag-proxy
./macos/build_app.sh && ./macos/install.sh
```

Сборка Universal 2 (`arm64` + `x86_64`):

```bash
./macos/build_app.sh --universal
./macos/install.sh
```

Запуск в режиме разработки:

```bash
cargo run -- --gui
```

## Лицензия

Проект распространяется по условиям файла [LICENSE](LICENSE).
