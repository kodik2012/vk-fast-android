# Android (ARM64, experimental)

VK Fast собирается для Android как нативный `NativeActivity` без Gradle,
AndroidX и WebView: интерфейс egui/eframe рисуется через OpenGL ES (`glow` +
`glutin`/EGL), звук выводится через AAudio (`cpal` 0.18), сеть и декодирование
остаются на Rust. Небольшая Java-прослойка (`android/java`) владеет только
системной стороной воспроизведения: foreground-сервисом, уведомлением и
`MediaSession`. Целевая сборка — `aarch64-linux-android`, `minSdk 26` (Android 8.0+),
`targetSdk 34`.

Это перенос существующего кода, а не отдельное приложение: десктопная сборка
`cargo build` не меняется по поведению, а Android-ветки включаются `cfg(target_os = "android")`.

## Что изменено в коде

- `src/main.rs` — тонкая обёртка над библиотекой (`vk_fast::desktop_main()`), сама
  программа теперь в `src/lib.rs`.
- `android/entry` — отдельный крейт-член workspace, который собирает `cdylib`
  `libmain.so` и экспортирует `android_main(app: AndroidApp)`
  (`#[unsafe(no_mangle)]`). Он нужен, чтобы в основном коде приложения остался
  запрет `unsafe_code = "forbid"` (`AGENTS.md`). Вызов из `android_main` —
  `vk_fast::android_run(app)`.
- `eframe` включён с фичей `android-native-activity`; в `NativeOptions`
  передаётся `android_app: Some(app)` (иначе eframe отвечает ошибкой
  «missing required `android_app`»).
- `src/platform/android.rs` — инициализация путей и запись ошибки старта в
  `cache/start-error.txt` (на телефоне stderr не виден).
- `src/storage/app_paths.rs` — на Android нет XDG-каталогов: `internal_data_path()`
  из Activity (`/data/user/0/io.github.eml3ss.vkfast/files`) даёт `config/`,
  `state/` и `cache/` внутри приватной песочницы приложения.
- `src/audio/audio_output/android.rs` — вывод через AAudio (`cpal::HostId::AAudio`),
  48 кГц стерео F32 на входе, устройство выбирает свой формат/частоту и буфер
  (`BufferSize::Default`); каналы раскладываются общим `windows_channels::ChannelMapper`.
  Ошибки потока пишутся в диагностику с префиксом `aaudio` и приводят к
  пересозданию потока плеером, как на WASAPI/Core Audio.
- `src/platform/file_dialog.rs` — обёртки над `rfd`; на Android возвращают «отмену»
  (у `rfd` 0.17 нет Android-бэкенда). `rfd` перенесён в
  `[target.'cfg(not(target_os = "android"))'.dependencies]`.
- `src/platform/single_instance.rs` — на Android guard обходится: лаунчер
  поднимает существующую задачу (`singleTask`), а Unix-сокету негде лежать.
- `src/platform/link_router.rs` — `available()` на Android всегда `false`.
- `src/platform/window_shell.rs`, `src/storage/preferences.rs`,
  `src/ui/settings_search.rs` — на Android всегда системные панели
  (`system_titlebar` принудительно включён), трей, Discord RPC, глобальные
  клавиши громкости, обработчик ссылок и выбор папок скрыты; `discord_rpc_enabled()`
  и `minimize_to_tray()` возвращают `false`.
- `android/AndroidManifest.xml`, `android/res`, `android/java`, `android/build-apk.ps1` —
  манифест (`android:hasCode="true"`, `android.app.lib_name=main`), иконки из
  `assets/vk-fast-icon-512.png`, векторные иконки уведомления
  (`res/drawable/ic_stat_vkfast.xml`, `ic_play`, `ic_pause`, `ic_prev`, `ic_next`,
  `ic_stop`), сборка APK через `aapt2` → `javac` → `d8` → `zipalign` → `apksigner`.
  Разрешения только `INTERNET`, `ACCESS_NETWORK_STATE`, `FOREGROUND_SERVICE`,
  `FOREGROUND_SERVICE_MEDIA_PLAYBACK`, `WAKE_LOCK`; камеры и микрофона нет.
- `android/java/io/github/eml3ss/vkfast/VkFastActivity.java` — наследник
  `NativeActivity`: вся отрисовка, звук и логика в `libmain.so`, а `onDestroy`
  (Back, удаление задачи, завершение процесса) останавливает медиасервис, чтобы
  уведомление не пережило приложение. Пауза от выключения экрана или ухода в фон
  активность не уничтожает. Метод `openExternalUrl` открывает проверенную ссылку
  входа (`Intent.ACTION_VIEW`) в браузере или приложении VK, а `saveAudioTrack`
  передаёт готовый файл в `MusicSaver`.
- `android/java/io/github/eml3ss/vkfast/MusicSaver.java` — сохранение скачанных
  треков в общую медиатеку: на Android 10+ (API 29+) вставка в `MediaStore.Audio`
  с `RELATIVE_PATH = Music/VK Fast` и `IS_PENDING`, без разрешений на хранилище
  (Android 15 разрешает приложению создавать свои медиафайлы без запроса прав);
  на Android 8–9 — в собственную внешнюю папку `Music/VK Fast` приложения
  (`getExternalFilesDir`, тоже без разрешений). Имя при совпадении система
  меняет сама («(2)»), исходный файл остаётся во временной папке приложения.
- `android/java/io/github/eml3ss/vkfast/MediaPlaybackService.java` — foreground-сервис
  типа `mediaPlayback` (без AndroidX): уведомление `Notification.MediaStyle` с
  действиями предыдущий/пауза-плей/следующий/стоп, `MediaSession` для экрана
  блокировки, гарнитуры и кнопок Bluetooth, аудиофокус (`AUDIOFOCUS_GAIN`,
  `USAGE_MEDIA`/`CONTENT_TYPE_MUSIC`; временная или постоянная потеря ставит паузу,
  возврат фокуса после временной потери возобновляет), partial `WakeLock` только
  пока музыка играет, фоновая загрузка и уменьшение обложки (~384 px) для
  уведомления и экрана блокировки. Сервис стартует из foreground-активности при
  первом активном состоянии и живёт с уведомлением на паузе, пока сессия
  открыта: так Android 12+ не запрещает старт из фона. `START_NOT_STICKY`;
  `onTaskRemoved` и `onDestroy` активности останавливают сервис.
- `android/entry/src/lib.rs` — JNI-мост `Rust ↔ Java`: `MediaPlaybackService.publishState`
  (класс ищется через class loader Activity, а не `FindClass` на нативной нити)
  получает состояние трека и позицию, а экспортированный
  `Java_io_github_eml3ss_vkfast_MediaPlaybackService_nativeOnMediaCommand`
  принимает команды `play/pause/toggle/next/previous/stop/seek`. Команды идут в
  `vk_fast::android_deliver_media_command` и `platform::android`, публикация — в
  `platform::android::publish_media`. Там же JNI-обёртка `open_external_url`
  вызывает `VkFastActivity.openExternalUrl` для входа по ссылке, а
  `save_audio_track` — `VkFastActivity.saveAudioTrack` для сохранения
  скачанного трека (`vk_fast::set_android_audio_saver`).
- `src/platform/system_media.rs` — на Android вместо `souvlaki` бэкенд
  `SystemMedia`: те же типы `Status`/`TrackMetadata`/`Snapshot`/`Command`,
  `PublishCache` и `normalize`, но `publish` передаёт снимок в Java, а
  `drain_commands` читает очередь от JNI; `rebind_window` — no-op. Десктопный путь
  `souvlaki` не изменён.
- `vendor/winit` (0.30.13, локальный патч `[patch.crates-io]`, см.
  `vendor/winit/VK_FAST_PATCH.md`) и `vendor/eframe` (см.
  `vendor/eframe/VK_FAST_PATCH.md`) — пока Activity на паузе (экран выключен,
  блокировка, фон), цикл событий продолжает обрабатывать пользовательские события
  и дедлайны `WaitUntil`, а eframe при отсутствии окна запускает
  `App::logic`-проход без UI и GPU. Поэтому воспроизведение, автопереход на
  следующий трек и системные медиакоманды работают без кадров интерфейса; при
  возврате окна UI восстанавливается без изменений.
- `android/entry/src/lib.rs`, `src/platform/android.rs`, `src/app.rs` (`raw_input_hook`,
  `clear_color`, `render`) — системные панели Android. `android/entry` сохраняет
  `JavaVM` и Activity и регистрирует в `vk_fast` чтение `WindowInsets`
  (`getRootWindowInsets`; на API 30+ `Type.systemBars() | displayCutout() | ime()`,
  на 26–29 `getSystemWindowInset*`). `MusicApp::raw_input_hook` каждый кадр кладёт
  отступы (пиксели ÷ `pixels_per_point`) в `RawInput.safe_area_insets`, поэтому
  `ctx.content_rect()` — безопасная область без статус-бара, выреза и навигации;
  `render` рисует панели внутри `content_rect()`, а `clear_color` на Android
  всегда тёмный (`#0f1115`), чтобы белые системные значки читались на полосах
  за барами в любой теме. `android/res/values/styles.xml` и `colors.xml`:
  `AppTheme` (`Theme.Material.NoActionBar`) с тёмными `windowBackground`,
  `statusBarColor` и `navigationBarColor`, `windowLightStatusBar=false`.
- `src/app/phone_layout_app.rs`, `src/app/player_bar_app.rs` — телефонный
  интерфейс при ширине окна меньше `PHONE_LAYOUT_WIDTH` (600 точек) или высоте
  меньше `PHONE_LAYOUT_HEIGHT` (480 точек — телефон в ландшафте). Левая
  боковая панель скрыта и открывается кнопкой меню в шапке как ящик поверх
  страницы (затемнение, закрытие по нажатию мимо или по выбору пункта; в
  настройках там же список разделов). Очередь и тексты открываются поверх
  страницы над плеером, а вместе делят её тем же перетаскиваемым разделителем;
  на пустом месте панели нажатия не проходят к странице под ней. Если страница
  ниже 360 точек (ландшафт), ящик и панель очереди/текстов занимают всю высоту
  под шапкой, перекрывая и плеер. Плеер — в три ряда: обложка,
  название/исполнитель и предыдущий/пауза/следующий; полоса позиции со
  временем; перемешивание, повтор, звук, очередь и тексты. Ползунка громкости,
  кнопок действий у трека и битрейта в компактном плеере нет: громкость меняют
  кнопки устройства или наушников, действия над треком остаются в меню списков.
  При ширине 600 точек и высоте 480 точек и больше остаётся прежняя десктопная
  раскладка.

- `android/entry/src/lib.rs` собран с `jni = "0.22.4"`; это единственное место с
  JNI-вызовами, крейт приложения по-прежнему без `unsafe`.
- На Android очередь/тексты, ящик навигации и компактный плеер включаются по
  размеру окна (`PHONE_LAYOUT_WIDTH`/`PHONE_LAYOUT_HEIGHT`), а не по `cfg`: на
  телефоне окно уже 600 точек или ниже 480 точек в ландшафте, на планшете
  остаётся десктопная раскладка.

## Что отключено или отличается от десктопа

- Нет трея, MPRIS/SMTC/`souvlaki` (на Android у `souvlaki` пустая платформа;
  вместо неё `MediaSession` и медиауведомление из `MediaPlaybackService`),
  Discord RPC, глобальных медиаклавиш, OTA-обновлений и обработчика ссылок.
- Воспроизведение и автопереход работают с выключенным/заблокированным экраном и в
  фоне: foreground-сервис `mediaPlayback` с уведомлением и `MediaSession` не даёт
  системе заморозить процесс, partial wake lock удерживает CPU во сне, а патчи
  `winit`/`eframe` продолжают тикать логику без окна. Уведомление и экран
  блокировки показывают название, исполнителя, обложку и кнопки
  предыдущий/пауза-плей/следующий/стоп, перемотка доступна через `MediaSession`.
  Android 13+ не требует `POST_NOTIFICATIONS` для уведомлений медиасессии.
  Если система всё же завершит процесс, приложение восстановит сохранённую сессию
  и позицию из состояния.
- Сессия (`music-session.json`) на Android сохраняется **без шифрования ключом
  системного хранилища**: `keyring-core` не имеет Android-бэкенда
  (`SystemSecrets` возвращает `Unsupported`), поэтому `save_record_at` пишет
  обычный JSON с правами `0600` в приватную папку `state/` (как на десктопе без
  keyring). Файл недоступен другим приложениям без root.
- Вход по QR-коду на Android заменён входом по ссылке: в окне входа та же
  ссылка `qr_auth` открывается кнопкой «Открыть ссылку» в браузере или
  приложении VK, после подтверждения вход завершается автоматически. Это тот же
  прямой токен-вход без cookies и без камеры; QR-код остаётся на десктопе.
- Сенсорные жесты списка треков: свайп по строке прокручивает список и после
  отпускания продолжает движение по инерции с затуханием, а касание экрана
  останавливает его (короткое касание для остановки не нажимает строку);
  удержание 1 с в переставляемом списке («Моя музыка», свои плейлисты) поднимает
  строку для перестановки, удержание 2 с открывает меню трека (скачать, убрать
  из моей музыки и т. д.); подробности — в `docs/features/library.md`.
- Нет выбора файлов/папок (`rfd`): загрузка своих MP3, смена обложки плейлиста,
  сохранение картинки, выбор папок загрузок и локальной музыки на Android не
  работают и скрыты в настройках.
- Скачивание треков сохраняет готовый файл (с нашим ID3-тегом) в общую папку
  «Музыка → VK Fast» (`Music/VK Fast`) через `MediaStore.Audio` на Android 10+ —
  файл сразу виден в проводнике и музыкальных плеерах, разрешения на хранилище не
  нужны; на Android 8–9 — в `Android/data/io.github.eml3ss.vkfast/files/Music/VK Fast`.
  Сборка идёт во временную папку `cache/downloads` приватного каталога и
  удаляется после сохранения. Папка сохранения в настройках Android по-прежнему
  скрыта: системный выбор папки (`rfd`) там недоступен.
- Кэш аудио и обложек ограничен размером по умолчанию; при нехватке памяти
  Android сам выгружает процесс.

## Сборка

Нужны:

1. Rust 1.98 с целью `aarch64-linux-android`:
   ```powershell
   rustup toolchain install 1.98.0-x86_64-pc-windows-gnu --profile minimal
   rustup target add aarch64-linux-android --toolchain 1.98.0-x86_64-pc-windows-gnu
   ```
   GNU-хост нужен на машинах без Visual Studio Build Tools; если MSVC и Windows
   SDK установлены, можно собирать и `cargo +1.98.0-x86_64-pc-windows-msvc`.
   В `rust-mingw` нет ассемблера: `dlltool.exe` ищет `as.exe` рядом с собой, в
   `%USERPROFILE%\.rustup\toolchains\1.98.0-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained`.
   Туда нужно положить `as.exe` из MinGW-w64 (winlibs) вместе с его DLL:
   `libintl-8.dll`, `libiconv-2.dll`, `zlib1.dll`, `libzstd.dll`.
2. Android NDK r26+ (проверено на r27c), переменная `ANDROID_NDK_HOME` или `-Ndk`.
   Распаковывайте NDK в короткий путь (`C:\android-ndk-r27c`): длинные пути
   `sysroot` иначе могут не распаковаться, и clang не найдёт `assert.h`.
   Целостность архива: 781 511 249 байт.
3. Android build-tools (`aapt2`, `d8`, `zipalign`, `apksigner`) и `android.jar` API 34+
   (`C:\nd\bt\android-14`, `C:\nd\plat\android-34\android.jar` на этой машине).
4. JDK 17 (`javac`; `JAVA_HOME` или `C:\nd\jdk\jdk-*`) — компилирует Java-сервис,
   `d8` превращает классы в `classes.dex`.
5. Keystore для подписи (`C:\nd\debug.keystore`, отладный ключ Android).

Скрипт сам находит NDK, build-tools, `android.jar`, keystore и `cargo`:

```powershell
cd vk-fast
pwsh -File android/build-apk.ps1 -Toolchain 1.98.0-x86_64-pc-windows-gnu
# результат: vk-fast-android-0.15.0-arm64.apk
```

Если путь к проекту содержит не-ASCII символы, `target/` автоматически выносится
в `%TEMP%\vkfast-target` (GNU `dlltool` не переваривает такие пути); при
необходимости путь задаётся `-TargetDir`.

Вручную те же шаги:

```powershell
$ndk = "C:\android-ndk-r27c"
$bin = "$ndk\toolchains\llvm\prebuilt\windows-x86_64\bin"
$env:ANDROID_NDK_HOME = $ndk
$env:CC_aarch64_linux_android = "$bin\aarch64-linux-android26-clang.cmd"
$env:CXX_aarch64_linux_android = "$bin\aarch64-linux-android26-clang++.cmd"
$env:AR_aarch64_linux_android = "$bin\llvm-ar.exe"
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = "$bin\aarch64-linux-android26-clang.cmd"
cargo +1.98.0-x86_64-pc-windows-gnu build -p vk-fast-android --lib --release --target aarch64-linux-android --locked
```

Сборка APK:

```powershell
$aapt2 = "C:\nd\bt\android-14\aapt2.exe"
$jar = "C:\nd\plat\android-34\android.jar"
$so = "target\aarch64-linux-android\release\libmain.so" # или %TEMP%\vkfast-target\...
& $aapt2 compile --dir android\res -o target\res.zip
& $aapt2 link -o target\base.apk -I $jar --manifest android\AndroidManifest.xml `
  --java target\gen --min-sdk-version 26 --target-sdk-version 34 `
  --version-code 1500 --version-name 0.15.0 target\res.zip
# Java-сервис + сгенерированный R.java -> classes.dex (в путях без кириллицы)
& "C:\nd\jdk\jdk-17.0.21+9\bin\javac.exe" -encoding UTF-8 -source 8 -target 8 -Xlint:-options `
  -bootclasspath $jar -classpath $jar -d target\classes `
  android\java\io\github\eml3ss\vkfast\*.java target\gen\io\github\eml3ss\vkfast\R.java
& "C:\nd\bt\android-14\d8.bat" --release --min-api 26 --lib $jar --output target\dex `
  (Get-ChildItem target\classes -Recurse -Filter *.class | ForEach-Object { $_.FullName })
# положить $so как lib/arm64-v8a/libmain.so (без сжатия) и target\dex\classes.dex внутрь base.apk
& "C:\nd\bt\android-14\zipalign.exe" -f -p 4 target\base.apk target\aligned.apk
& "C:\nd\bt\android-14\apksigner.bat" sign --ks C:\nd\debug.keystore --ks-pass pass:android `
  --ks-key-alias androiddebugkey --key-pass pass:android --v1-signing-enabled true --v2-signing-enabled true `
  --out vk-fast-android-0.15.0-arm64.apk target\aligned.apk
```

## Установка и запуск на телефоне

```powershell
& C:\adb\adb.exe devices
& C:\adb\adb.exe install -r vk-fast-android-0.15.0-arm64.apk
& C:\adb\adb.exe shell am start -n io.github.eml3ss.vkfast/.VkFastActivity
& C:\adb\adb.exe logcat -d -s RustStdoutStderr VKFast VkFastMedia AndroidRuntime ActivityTaskManager | Select-Object -Last 60
```

Диагностика:

```powershell
# файлы приложения (config/state/cache) — только на debug-сборке или через run-as
& C:\adb\adb.exe shell run-as io.github.eml3ss.vkfast ls -R files
# ошибка старта, если окно не появилось
& C:\adb\adb.exe shell run-as io.github.eml3ss.vkfast cat files/cache/start-error.txt
# логи воспроизведения (при включённой настройке «Включить логи»)
& C:\adb\adb.exe shell run-as io.github.eml3ss.vkfast ls files/cache
# медиасервис, уведомление, MediaSession и wake lock
& C:\adb\adb.exe shell dumpsys activity services io.github.eml3ss.vkfast
& C:\adb\adb.exe shell dumpsys notification --noredact | Select-String -Pattern 'vkfast|MediaStyle|mMediaSessionToken' -Context 2,4
& C:\adb\adb.exe shell dumpsys media_session | Select-String -Pattern 'VKFast|state=PlaybackState|metadata:' -Context 1,3
& C:\adb\adb.exe shell dumpsys power | Select-String -Pattern 'VK Fast:playback|PARTIAL_WAKE_LOCK'
# проверить, что камеры и микрофона нет в разрешениях
& C:\nd\bt\android-14\aapt2.exe dump permissions vk-fast-android-0.15.0-arm64.apk
```
