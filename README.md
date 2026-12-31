# Mycel

Mycel — P2P-мессенджер с личными и групповыми чатами, файлами, голосовыми и видеозвонками. В [версии 0.8.1](https://github.com/psoniik2000-tech/Mycel/releases/tag/v0.8.1) Windows x64 и Android ARM64 используют общий интерфейс на Rust и egui без WebView.

Перед обновлением сохраните резервную копию. На Windows полностью закройте прежний Mycel, включая значок в трее. Новый ярлык называется **Mycel Native**. В Android устанавливайте APK поверх приложения, подписанного тем же ключом. При конфликте подписей сохраните установленное приложение и его данные.

## Нативный клиент

Сначала установите Rust, инструменты сборки MSVC, CMake, Ninja, LLVM и Perl. Для Android нужны JDK 17, Android SDK 37, NDK и цель `aarch64-linux-android`. Команда npm устанавливает в том числе графику Twemoji для встраивания в приложение.

```powershell
npm ci --prefix apps/mycel-app
cargo test --locked -p mycel-native --lib
.\scripts\native-release.ps1 -Platform windows
.\scripts\native-release.ps1 -Platform android -LocalAndroidKey
```

Файлы появятся в `target/release/bundle/nsis` и `target/release/bundle/android`. Ключ для локальной проверки Android отличается от ключа GitHub. Для выпуска используйте `keystore.properties` или подпись в GitHub Actions. Публичный APK должен иметь сертификат прежних релизов. Локальный APK публиковать нельзя.

Исходники прежней версии с Tauri остались в `apps/mycel-app`. [Состояние проекта](docs/STATUS.md) · [Проверки на устройствах](docs/TASKS.md) · [Архитектура](docs/DESIGN.md)

Эмодзи — [Twemoji](https://github.com/jdecked/twemoji) (© Twitter, Inc и участники), графика под [CC-BY 4.0](https://creativecommons.org/licenses/by/4.0/).

## Якорь (ПК или сервер, включённый 24/7)

Якорь — обычный участник, который хранит сообщения для тех, кто офлайн (30 дней), и держит relay для тех, кто за NAT.

**Проще всего — в приложении:** на ПК включите режим пространств («Настройки» → «Другие способы»), затем «Настройки» → «Связь» → «Сделать этот ПК якорем». Порт на роутере откроется сам (UPnP), отдельная программа не нужна. Работает, пока Mycel запущен (можно свернуть в трей).

**Без экрана (VPS, сервер, ПК без входа в систему)** — программа `mycel-anchor`:

1. Скачать: GitHub → Actions → последний успешный запуск CI на `main` → Artifacts → `mycel-anchor-linux-x64` или `mycel-anchor-windows-x64`. Или собрать: `cargo build --release -p mycel-anchor`.
2. Открыть TCP-порт (например 3340): на VPS — в файрволе хостера; дома — проброс на роутере. Узнать внешний IP (например, на 2ip.ru).
3. Вступить в пространство по инвайту из приложения (пока своего relay нет, через публичные n0):
   `mycel-anchor --n0-relay --dir ./mycel-data join mycel://join/...` (спросит пароль якоря; после «joined» — Ctrl+C).
4. Запустить: `mycel-anchor --dir ./mycel-data serve http://ВНЕШНИЙ-IP:3340`. Если пишет `WARNING: cannot reach own relay` — порт снаружи закрыт.
5. Адрес `http://ВНЕШНИЙ-IP:3340` можно добавить участникам в «Настройки» → «Связь» → «Резервные серверы»; новые приглашения получат его сами.

Автозапуск на Linux (systemd), от root:

```sh
install -m 755 mycel-anchor /usr/local/bin/
mkdir -p /var/lib/mycel && cd /var/lib/mycel
MYCEL_PASSWORD=ПАРОЛЬ mycel-anchor --n0-relay --dir . join 'mycel://join/...'
cat > /etc/systemd/system/mycel-anchor.service <<EOF
[Unit]
After=network-online.target
[Service]
Environment=MYCEL_PASSWORD=ПАРОЛЬ
ExecStart=/usr/local/bin/mycel-anchor --dir /var/lib/mycel serve http://ВНЕШНИЙ-IP:3340
Restart=always
[Install]
WantedBy=multi-user.target
EOF
systemctl enable --now mycel-anchor
```

Автозапуск на Windows (Планировщик заданий, при включении ПК, без входа в систему), в PowerShell от администратора:

```powershell
$a = New-ScheduledTaskAction -Execute "cmd.exe" -Argument '/c set MYCEL_PASSWORD=ПАРОЛЬ&& C:\MycelAnchor\mycel-anchor.exe --dir C:\MycelAnchor serve http://ВНЕШНИЙ-IP:3340'
Register-ScheduledTask MycelAnchor -Action $a -Trigger (New-ScheduledTaskTrigger -AtStartup) -User SYSTEM -RunLevel Highest
New-NetFirewallRule -DisplayName MycelAnchor -Direction Inbound -Protocol TCP -LocalPort 3340 -Action Allow
```

Пароль хранится открытым текстом (в задании или в unit-файле) — используйте отдельный пароль только для якоря. Остановить: `Stop-ScheduledTask MycelAnchor` / `systemctl stop mycel-anchor`.
