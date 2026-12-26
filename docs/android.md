# Android (ARM64, experimental)

VK Fast собирается для Android как нативный `NativeActivity` без Gradle, Java и
WebView: интерфейс egui/eframe рисуется через OpenGL ES (`glow` + `glutin`/EGL),
звук выводится через AAudio (`cpal` 0.18), сеть и декодирование остаются на Rust.
Целевая сборка — `aarch64-linux-android`, `minSdk 26` (Android 8.0+), `targetSdk 34`.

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
- `android/AndroidManifest.xml`, `android/res`, `android/build-apk.ps1` — манифест
  `NativeActivity` (`android:hasCode="false"`, `android.app.lib_name=main`),
  иконки из `assets/vk-fast-icon-512.png`, сборка APK через `aapt2`/`zipalign`/`apksigner`.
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

- Нет трея, MPRIS/SMTC/`souvlaki` (на Android у `souvlaki` пустая платформа),
  Discord RPC, глобальных медиаклавиш, OTA-обновлений и обработчика ссылок.
- **Фоновая игра не поддерживается**: нет foreground service, audio focus,
  wake lock и MediaSession. При уходе Activity в фон/уничтожении система может
  остановить или убить процесс; Android может уничтожить Activity при смене
  конфигурации — `android_main` тогда вызывается заново, приложение
  восстанавливает сохранённую сессию и позицию из состояния.
- Сессия (`music-session.json`) на Android сохраняется **без шифрования ключом
  системного хранилища**: `keyring-core` не имеет Android-бэкенда
  (`SystemSecrets` возвращает `Unsupported`), поэтому `save_record_at` пишет
  обычный JSON с правами `0600` в приватную папку `state/` (как на десктопе без
  keyring). Файл недоступен другим приложениям без root.
- Нет выбора файлов/папок (`rfd`): загрузка своих MP3, смена обложки плейлиста,
  сохранение картинки, выбор папок загрузок и локальной музыки на Android не
  работают и скрыты в настройках.
- Скачивание треков использует папку из настроек; на Android путь по умолчанию
  может быть недоступен для записи — папка сохранения в настройках не выбирается.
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
3. Android build-tools (`aapt2`, `zipalign`, `apksigner`) и `android.jar` API 34+
   (`C:\nd\bt\android-14`, `C:\nd\plat\android-34\android.jar` на этой машине).
4. Keystore для подписи (`C:\nd\debug.keystore`, отладный ключ Android).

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
  --min-sdk-version 26 --target-sdk-version 34 --version-code 1500 --version-name 0.15.0 target\res.zip
# положить $so как lib/arm64-v8a/libmain.so внутрь base.apk (без сжатия)
& "C:\nd\bt\android-14\zipalign.exe" -f -p 4 target\base.apk target\aligned.apk
& "C:\nd\bt\android-14\apksigner.bat" sign --ks C:\nd\debug.keystore --ks-pass pass:android `
  --ks-key-alias androiddebugkey --key-pass pass:android --v1-signing-enabled true --v2-signing-enabled true `
  --out vk-fast-android-0.15.0-arm64.apk target\aligned.apk
```

## Установка и запуск на телефоне

```powershell
& C:\adb\adb.exe devices
& C:\adb\adb.exe install -r vk-fast-android-0.15.0-arm64.apk
& C:\adb\adb.exe shell am start -n io.github.eml3ss.vkfast/android.app.NativeActivity
& C:\adb\adb.exe logcat -d -s RustStdoutStderr VKFast AndroidRuntime ActivityTaskManager | Select-Object -Last 60
```

Диагностика:

```powershell
# файлы приложения (config/state/cache) — только на debug-сборке или через run-as
& C:\adb\adb.exe shell run-as io.github.eml3ss.vkfast ls -R files
# ошибка старта, если окно не появилось
& C:\adb\adb.exe shell run-as io.github.eml3ss.vkfast cat files/cache/start-error.txt
# логи воспроизведения (при включённой настройке «Включить логи»)
& C:\adb\adb.exe shell run-as io.github.eml3ss.vkfast ls files/cache
```
