# Brewhale

Локальный VPN-клиент для macOS 13+: логика, CLI и интерфейс GPUI на Rust,
сетевой движок Xray. Поддерживает подписки VLESS, Trojan и Shadowsocks.

## Установка

Для Mac с Apple Silicon:

```sh
brew tap nagraver/brewhale https://github.com/nagraver/brewhale.git
brew trust --formula nagraver/brewhale/brewhale
brew install brewhale
open "$(brew --prefix brewhale)/Brewhale.app"
```

Имя пакета — `brewhale`: для обновления достаточно `brew update` и `brew upgrade brewhale`.
`nagraver/brewhale` — имя источника Homebrew, оно требуется только при его подключении.
`brew trust` разрешает загрузку одной формулы в новых версиях Homebrew; в старых
версиях без этой команды этот шаг можно пропустить. Если другой подключённый tap
тоже содержит `brewhale`, укажите полное имя `nagraver/brewhale/brewhale`, чтобы выбрать источник.
Архивы также доступны в [Releases](https://github.com/nagraver/brewhale/releases).

Если профиль ещё находится в `~/.config/vctl`, сначала выполните
[перенос профиля](#перенос-профиля) старой версией приложения. При этом VPN временно
отключается. Последующие обновления интерфейса не требуют отключения VPN.

Если уже установлен `whale` из `nagraver/whale`, закройте его интерфейс через **⌘Q**
и обновите пакет:

```sh
HOMEBREW_NO_AUTO_UPDATE=1 brew tap nagraver/brewhale https://github.com/nagraver/brewhale.git
brew trust --formula nagraver/brewhale/brewhale
HOMEBREW_NO_AUTO_UPDATE=1 brew migrate --formula nagraver/brewhale/whale
HOMEBREW_NO_AUTO_UPDATE=1 \
  brew upgrade --formula nagraver/brewhale/brewhale
brewhale --version
brewhale status
open "$(brew --prefix nagraver/brewhale/brewhale)/Brewhale.app"
```

`formula_renames.json` сообщает Homebrew о смене имени: установленные версии
переносятся в каталог пакета `brewhale`. После обновления старые сборки можно удалить
командой `brew cleanup brewhale`, чтобы macOS не предлагала прежнее приложение Whale.
Homebrew не переносит пользовательский профиль и не устанавливает
системного помощника: эти действия выполняются отдельно.
Старый tap можно оставить; пока подключены оба источника, для следующих обновлений
используйте `brew upgrade nagraver/brewhale/brewhale`, чтобы явно выбрать новый.
Установленная служба предыдущей версии доступна новому клиенту до обновления помощника
через **Settings → Install helper**. Обновляйте помощника после отключения VPN;
новая служба получает имя Brewhale.

Обновление с версий до **0.7.12** требует также обновить системного помощника:
в этой версии исправлены подтверждение восстановления DNS и ошибка 22 при обмене
со службой. После обновления пакета отключите VPN и нажмите **Update helper**
на вкладке **Servers** либо **Settings → Install helper**. Подтвердите установку
в системном окне macOS. До этого старое соединение можно отключить, но запуск
нового соединения со старым помощником заблокирован.

Если после предыдущего сбоя DNS не восстановился, при отключённом VPN используйте
**Settings → Recover DNS** после обновления помощника. Клиент проверяет фактические
настройки после записи, сохраняет журнал при неудаче и повторяет восстановление
в фоне. DNS, который пользователь уже изменил вручную, не заменяется старым значением.

## Использование

Откройте **Brewhale.app**. Во вкладке **Servers** добавьте подписку, выберите сервер
и нажмите **Connect**. Здесь же находятся состояние подключения, **Disconnect**
и автоматический выбор сервера. Для выбора нажмите на строку сервера; выбранная
строка выделена нейтральной заливкой. Рядом с названием показаны протокол,
транспорт и защита соединения, например **VLESS · TCP · REALITY · Vision**. При отключённом VPN
выбор не подключает его; при активном VPN служба применяет новый сервер.
Повторное нажатие выбранной строки ничего не меняет. С клавиатуры используйте
**Tab**, затем **Enter** или **Space**; фокус сам по себе не меняет сервер.
Отдельная кнопка **Ping** проверяет доступность, не меняя выбор. Результат появляется
на самой кнопке; повторное нажатие запускает новую проверку. Кнопки **Ping**
подписки и серверов находятся в одной правой колонке. **Update** обновляет подписку,
а меню **Manage** позволяет изменить название, ссылку и интервал обновления,
скопировать ссылку или удалить подписку.

В **Settings → Subscription information → Choose visible fields…** выберите,
что показывать возле подписки на экране Servers: трафик, срок действия, время
обновления, сообщение провайдера и другие данные. Настройка общая для подписок;
скрытые поля доступны в меню **⋯ → Subscription details**. В этом же меню есть
**Display options…**. Данные провайдера обновляются вместе с подпиской; отсутствующий
лимит не означает безлимит. Выбор полей хранится в `ui.json` и не переподключает VPN.
Кнопки **Show all / Hide all** включают или скрывают все поля сразу.

При первой настройке macOS запросит права администратора для установки системного
помощника. Обновляйте помощника в **Settings**, если приложение сообщает, что
установленная служба несовместима, или релиз содержит изменения самой службы.
Закрытие окна не отключает VPN: для этого нажмите **Disconnect**.
**⌘M** сворачивает окно, **⌘H** скрывает Brewhale, **⌘W** закрывает окно.
**⌘,** открывает настройки. Ход подключения и других операций виден в верхней
строке состояния.
Вернуть окно можно нажатием на значок Brewhale в Dock.

- **Routing** — вкладки Direct / Proxy / Block фильтруют правила по направлению;
  внутри правила сгруппированы по доменам, IP-адресам и приложениям. **Priority**
  показывает общий порядок: меньший номер проверяется раньше. Первое совпадение
  определяет маршрут. **Unmatched traffic** задаёт маршрут для соединений, которые
  не подошли ни под одно правило. Добавление учитывает открытую вкладку.
- **Presets** — наборы правил из файла, HTTPS-ссылки или встроенных `builtin:lan` / `builtin:ads`.
- **DNS** — отдельные HTTPS-резолверы для прямого и VPN-трафика.
- **Settings** — базы GeoIP/GeoSite, профиль и системная служба.

Автовыбор проверяет серверы на этом Mac и продолжает измерять задержку после
подключения. Он оценивает время ответа, а не скорость скачивания.

```sh
brewhale up       # подключить VPN
brewhale down     # отключить VPN
brewhale status   # показать состояние
```

Профиль хранится в `~/.config/brewhale`. Приложение не подхватывает настройки из
каталога со старым именем. Если они ещё не перенесены, запуск останавливается с
объяснением вместо создания пустого профиля.
GUI и CLI используют один профиль; подписки, правила и оформление сохраняются.
Другой профиль задаётся через `BREWHALE_HOME` или параметр CLI `--home`.
Старые переменные `WHALE_HOME` и `VCTL_HOME` больше не используются.
Профиль содержит секретные ссылки и ключи; он не включается ни в исходники,
ни в релизный архив. Упаковка копирует только собранное приложение, CLI, движок,
документацию и лицензии.
Перед удалением приложения отключите VPN и выберите **Settings → Uninstall service**.

## Перенос профиля

Перенос из `~/.config/vctl` нужен один раз. Системная служба связывается с полным
путём профиля, поэтому сначала необходимо остановить и удалить её прежнюю установку.

1. В старой версии приложения нажмите **Disconnect**, затем
   **Settings → Uninstall service**. Дождитесь завершения и закройте приложение
   через **⌘Q**. Если приложение уже обновлено, удалите старую службу командой:

   ```sh
   "$(brew --prefix brewhale)/libexec/brewhale-helper" \
     --home "$HOME/.config/vctl" control uninstall
   ```

   Продолжайте только после успешного удаления службы. При ошибке профиль остаётся
   на месте до исправления службы; принудительно завершать её процесс не нужно.

2. Переместите весь каталог, включая `state.json`, `ui.json`, `themes/` и `geodata/`:

   ```sh
   if [ -d "$HOME/.config/vctl" ] && [ ! -e "$HOME/.config/brewhale" ]; then
     mv "$HOME/.config/vctl" "$HOME/.config/brewhale"
   else
     echo "Проверьте каталоги профиля: автоматическое объединение не выполняется."
   fi
   ```

   Если оба каталога существуют, сначала сравните их содержимое. Не заменяйте
   существующий профиль и не создавайте символическую ссылку вместо переноса.

3. Установите актуальную версию Brewhale, откройте её и выберите
   **Settings → Install helper**. Подтвердите системный запрос администратора,
   затем подключитесь. Подписки, выбранный сервер, правила и оформление сохраняются.

Если новая служба не устанавливается, настройки остаются в новом каталоге.
Для возврата старой версии сначала удалите новую службу, если она успела установиться,
переместите каталог обратно при закрытом приложении и установите помощник старой версии.

## Оформление

В **Settings → Appearance** доступны **Brewhale Dark**, **Brewhale Light** и импорт
локальных JSON-файлов тем Zed. **Import theme…** добавляет все варианты из файла;
после импорта их можно выбирать без перезапуска. Например, подходят JSON-темы
[Catppuccin для Zed](https://github.com/catppuccin/zed).

Brewhale использует интерфейсные цвета из
[формата тем Zed](https://zed.dev/schema/themes/v0.2.0.json): `background`,
`panel.background`, `surface.background`, `elevated_surface.background`,
`element.*`, `border.*`, `text.*`, `success`, `error` и `warning`.
Неуказанные цвета берутся из встроенной светлой или тёмной палитры.
Подсветка кода, иконки и расширения редактора не импортируются.

Единая палитра и соответствие цветов компонентам находятся в `src/gui/theme.rs`.
Базовая тёмная палитра: фон `#1e222a`, панели `#252a33`, поверхности `#2d333e`,
текст `#d9dfe8`, вторичный текст `#a1aab8`, нейтральный акцент `#aeb4be`, успех `#79d7c5`,
ошибка `#f18b91`. Кнопки, формы, выпадающие списки и состояния используют эти роли.
Выбранные кнопки, вкладки и пункты меню выделяются нейтральной серой заливкой:
`#3f444c` в тёмной теме и `#d9dde2` в светлой. Наведение немного меняет фон,
а фокус клавиатуры обозначается тонким внутренним контуром. Размеры и положение
содержимого не меняются. Цветные индикаторы состояния, предупреждений и ошибок
сохраняют своё значение; импортированные темы используют собственную палитру.

Выпадающие списки используют единые крупные поля и пункты, плавно открываются
и закрываются. Меню и диалоги
закрываются нажатием снаружи или Escape; закрытие редактора отменяет несохранённый ввод.

Выбранная тема хранится в `ui.json`, импортированные файлы — в `themes/` внутри
каталога профиля. Оформление не меняет `state.json` и подключение VPN.

## Локальная сборка

Требуются macOS, Command Line Tools (`xcode-select --install`) и Rust через rustup.
Версия Rust закреплена в `rust-toolchain.toml`, зависимости — в `Cargo.lock`.
`Cargo.toml` и `VERSION` должны содержать одинаковую версию приложения.
GPUI использует Metal; шейдеры компилируются при запуске, поэтому для сборки
достаточно Command Line Tools, полный Xcode не требуется.

Положите Xray версии из `XRAY_VERSION` в `.tools/xray` либо задайте
`BREWHALE_BUILD_CORE=/absolute/path/xray`. Сборка проверяет версию и контрольную сумму
движка по `XRAY_SHA256`.

```sh
make app
open dist/Brewhale.app
```

Приложение получает локальную ad-hoc подпись. `make app` только собирает
`dist/Brewhale.app`; установка приложения и системного помощника выполняется отдельно.
`make build` собирает только CLI и помощник, без графических зависимостей.
Готовая иконка берётся из `assets/app-icon.png`; стандартные инструменты macOS
`sips` и `iconutil` создают её размеры и формат `.icns`. Swift для сборки не нужен.

## Ручная установка через Homebrew

Создайте архив для Apple Silicon:

```sh
make package
```

Команда создаёт `dist/brewhale-<version>-macos-arm64.tar.gz` и файл `.sha256`.
Лицензии зависимостей и контрольные суммы файлов собирает отдельный инструмент
на Rust в `tools/package-notices`. Он не входит в приложение. Go нужен только
при упаковке: прочитать список зависимостей готового Xray и проверить их исходники
для лицензионных уведомлений. Python не требуется.
Архив содержит приложение, CLI, помощник, Xray, автодополнение команд и лицензии.
Упаковка ничего не публикует и не устанавливает.

Проверки инструмента упаковки запускаются отдельно от приложения:

```sh
cargo fmt --manifest-path tools/package-notices/Cargo.toml -- --check
cargo clippy --locked --offline --manifest-path tools/package-notices/Cargo.toml --target-dir target/package-tools --all-targets -- -D warnings
cargo test --locked --offline --manifest-path tools/package-notices/Cargo.toml --target-dir target/package-tools
```

Для собственного локального tap:

```sh
brew tap-new local/brewhale
cp Formula/brewhale.rb "$(brew --repository local/brewhale)/Formula/brewhale.rb"
```

В скопированной формуле вручную укажите:

- `url` — полный адрес локального архива вида `file:///absolute/path/brewhale-<version>-macos-arm64.tar.gz`;
- `version` — версию из `VERSION`;
- `sha256` — сумму из созданного файла `.sha256`.

Пробелы в адресе `file://` замените на `%20`. Архив сохраните в постоянном каталоге
вне `dist`, если планируете очищать сборку. Затем установите приложение:

```sh
HOMEBREW_NO_AUTO_UPDATE=1 brew install --formula local/brewhale/brewhale
open "$(brew --prefix local/brewhale/brewhale)/Brewhale.app"
```

Для следующей версии обновите эти три поля и выполните
`HOMEBREW_NO_AUTO_UPDATE=1 brew upgrade --formula local/brewhale/brewhale`.
Если Brewhale уже установлен из другого tap, меняйте формулу именно этого tap.

Формула в исходниках ссылается на опубликованный архив соответствующего релиза.
Публикация нового архива и изменение публичной формулы выполняются вручную,
только когда это необходимо. В проекте нет GitHub Actions или автопубликации.


## Ручной выпуск релиза и обновление формулы

Ниже пример для `0.7.13`; каждый следующий релиз получает новый номер.
Уже опубликованные архивы и теги не заменяйте. Все команды выполняются вручную
из корня репозитория. Сначала публикуется архив, затем формула: пока архив не доступен,
пользователи Homebrew продолжают получать предыдущий рабочий релиз.

1. Подготовьте версию и проверьте приложение. Поменяйте номер в `VERSION` и
   `[package].version` в `Cargo.toml`. Обновите запись Brewhale в `Cargo.lock`
   обычной проверкой Cargo, затем соберите архив:

   ```sh
   release_version=0.7.13
   release_tag="v$release_version"
   release_archive="brewhale-$release_version-macos-arm64.tar.gz"
   MACOSX_DEPLOYMENT_TARGET=13.0 cargo check --offline --features gui
   cargo fmt --all -- --check
   MACOSX_DEPLOYMENT_TARGET=13.0 cargo clippy --locked --all-targets --features gui -- -D warnings
   make package
   open dist/Brewhale.app
   ```

   Проверьте изменённые экраны и команды. `make package` уже проверяет версии,
   подпись приложения, архитектуру и контрольную сумму Xray. Не перестраивайте
   архив после вычисления его суммы и загрузки в релиз.

2. Зафиксируйте проверенные изменения приложения; `Formula/brewhale.rb` пока оставьте
   на предыдущем релизе. Посмотрите `git status` и содержимое коммита, затем
   отправьте код и тег:

   ```sh
   git status --short
   git add -A
   git diff --cached --stat
   git commit -m "Release Brewhale $release_version"
   git push origin main
   git tag -a "$release_tag" -m "Brewhale $release_version"
   git push origin "$release_tag"
   ```

3. Создайте описание изменений в `/tmp/brewhale-release-notes.md`. Для публикации
   через GitHub CLI установите `gh` (`brew install gh`), проверьте `gh auth status`;
   если вход ещё не выполнен, используйте `gh auth login --web`. Создайте черновик
   с обоими файлами из `dist`:

   ```sh
   gh release create "$release_tag" \
     "dist/$release_archive" "dist/$release_archive.sha256" \
     --repo nagraver/brewhale --verify-tag --draft \
     --title "Brewhale $release_version" --notes-file /tmp/brewhale-release-notes.md
   gh release view "$release_tag" --repo nagraver/brewhale --web
   ```

   Убедитесь, что описание и оба вложения присутствуют. `--verify-tag` привязывает
   выпуск к уже отправленному тегу, а `--draft` оставляет его неопубликованным.
   См. [команду создания релиза](https://cli.github.com/manual/gh_release_create).

4. Опубликуйте черновик и проверьте скачивание архива по публичной ссылке:

   ```sh
   gh release edit "$release_tag" --repo nagraver/brewhale --draft=false --latest
   release_check_dir=$(mktemp -d)
   curl --fail --location \
     "https://github.com/nagraver/brewhale/releases/download/$release_tag/$release_archive" \
     --output "$release_check_dir/$release_archive"
   cmp "dist/$release_archive" "$release_check_dir/$release_archive"
   ```

   `cmp` завершается без вывода, если опубликованный файл совпадает с проверенной
   сборкой. См. [публикацию черновика](https://cli.github.com/manual/gh_release_edit).

5. Теперь обновите три поля в `Formula/brewhale.rb`: `version`, `url` и `sha256`.
   Для примера выше версия — `0.7.13`, ссылка —
   `https://github.com/nagraver/brewhale/releases/download/v0.7.13/brewhale-0.7.13-macos-arm64.tar.gz`,
   сумма — первые 64 символа из `dist/brewhale-0.7.13-macos-arm64.tar.gz.sha256`.
   Отправьте формулу отдельным коммитом:

   ```sh
   cat "dist/$release_archive.sha256"
   ruby -c Formula/brewhale.rb
   git diff --check
   git add Formula/brewhale.rb
   git commit -m "Update Homebrew formula to $release_version"
   git push origin main
   ```

   Формула живёт в этом же репозитории; отдельный репозиторий Homebrew и workflow
   не нужны. Тег релиза остаётся на коммите приложения, а формула обновляется в `main`.

6. Закройте интерфейс Brewhale через **⌘Q**, обновите установленный пакет и откройте его:

   ```sh
   brew update
   brew upgrade brewhale
   brewhale --version
   open "$(brew --prefix brewhale)/Brewhale.app"
   brewhale status
   ```

   `upgrade` устанавливает новую
   версию; `reinstall` нужен только для повторной установки той же версии.

Обновление интерфейса само по себе не требует перезапуска совместимого системного
помощника. Если релиз меняет службу или её протокол, отключите VPN старой версией,
обновите пакет, выберите **Settings → Install helper** и подключитесь снова.
