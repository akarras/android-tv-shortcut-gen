# APKGen — Android TV Deep Link Shortcut Builder

Create super-simple Android TV launcher tiles that instantly open deep links (e.g., Hulu URLs). This desktop app uses an `egui` UI, builds per-tile APKs from a tiny Android project template, and can install/launch them via ADB from within the app.

Status: UI + ADB wiring is implemented; Gradle build is stubbed (placeholder APK). See “Next steps” to enable real APK builds.

## Features

- Desktop UI using `egui`/`eframe`
- Enter app name, deep link URL, optional target package (e.g., force Hulu)
- Optional banner/icon (320x180 recommended)
- Per-tile package naming (`tv.shortcut.<suffix>`)
- ADB actions from the app:
  - Install (`adb install -r`)
  - Uninstall (`adb uninstall`)
  - Launch (`adb shell monkey …`)
- Persists history of builds and settings

## Prerequisites

- Rust toolchain (latest stable recommended)
- Java (JDK 17+) available on PATH
- Android SDK installed; `ANDROID_SDK_ROOT` (or `ANDROID_HOME`) set
- ADB on PATH (`adb devices` must work)
- Windows/macOS/Linux supported (Windows primary target here)

For real APK builds (not yet wired):
- Android Gradle Plugin + Gradle wrapper present inside the template (see “Next steps”)

## Project layout

- `src/main.rs` — Desktop app (UI, build orchestration, ADB integration)
- `Cargo.toml` — Dependencies (`eframe`, `egui`, `rfd`, `image`, `which`, etc.)
- `android_template/` — Android TV template skeleton with placeholders (see `TEMPLATE_README.txt`)
- App data directory (runtime): platform-specific user data dir used for:
  - `state.json` — persisted UI/build state
  - `builds/<package_name>/...` — per-build output and logs

## Build and run

- Debug: `cargo run`
- Release: `cargo build --release` then run the produced binary

If you’re on Windows and missing C++ build tools, install “Microsoft C++ Build Tools” (for `eframe`/wgpu native deps).

## UI workflow

1) Fill out fields:
   - App name (e.g., Fox News)
   - Deep link URL (e.g., a Hulu watch URL)
   - Optional: Force package (e.g., `com.hulu.plus`)
   - Base package (default `tv.shortcut`)
   - Suffix (e.g., `foxnews` produces `tv.shortcut.foxnews`)
   - Version code / version name
   - Optional: Banner/Icon (320x180 is a good fit for TV banners)

2) Click “Generate APK”
   - Currently writes a placeholder `.apk` file in the per-build folder.
   - Build logs stream in the UI under each item.

3) From the build item:
   - “Open folder” — opens the output directory
   - “ADB install -r” — installs the APK onto the connected device
   - “ADB uninstall” — removes by package name
   - “ADB launch (monkey)” — simulates a launcher start for testing

## ADB notes

- Verify device connectivity with `adb devices` before using install/launch
- The UI prints stdout/stderr from ADB calls in the item logs
- Launch uses:
  - `adb shell monkey -p <package> -c android.intent.category.LEANBACK_LAUNCHER 1`

## Where files go

- Builds and state are stored under your OS user data directory:
  - Windows example: `%APPDATA%\com\apkgen\apkgen\data\`
  - Inside: `state.json` and `builds/<package>/...`

## Known limitations (current)

- The “build” step is a placeholder (a dummy `.apk` is written).
- The Android template does not yet include a Gradle wrapper or the fully wired `build.gradle`/`AndroidManifest.xml` with token replacement.
- Icons/banners are previewed, but not embedded yet (until the Gradle build is wired).

## How it will work (target flow)

- Copy `android_template/` to a temp build dir
- Replace placeholders in:
  - `app/build.gradle` (`{PACKAGE_NAME}`, `{DEEPLINK}`, `{TARGET_PACKAGE}`, `{VERSION_*}`)
  - `src/main/AndroidManifest.xml` (TV launcher categories, label, banner)
  - `src/main/java/{JAVA_PACKAGE_DIR}/MainActivity.kt` (deep link open code)
  - `res/values/strings.xml` (`app_name`)
- Drop the banner into `res/drawable/tv_banner.png` (copy/convert as needed)
- Invoke Gradle wrapper:
  - Windows: `gradlew.bat assembleDebug`
  - macOS/Linux: `./gradlew assembleDebug`
- Collect `app/build/outputs/apk/debug/app-debug.apk` and name it consistently

## Next steps (implementation plan)

1) Android template
   - Add `gradlew`, `gradlew.bat`, `gradle/wrapper/...`
   - Add `settings.gradle`, root `build.gradle`, and `app/build.gradle`
   - Provide minimal Kotlin `MainActivity.kt` that:
     - On launch: `Intent.ACTION_VIEW` the deep link (from `BuildConfig.DEEP_LINK_URL`)
     - Optionally `setPackage(BuildConfig.TARGET_PACKAGE)` if not empty
     - `finish()` immediately
   - Include TV-specific manifest entries:
     - `LEANBACK_LAUNCHER`, `LAUNCHER`, TV features, banner, label
   - Ship `res/values/strings.xml` and a placeholder `drawable/tv_banner.png`

2) Placeholder replacement
   - Use `tinytemplate` or direct string replacement for tokens:
     - `{PACKAGE_NAME}`, `{APP_NAME}`, `{DEEPLINK}`, `{TARGET_PACKAGE}`, `{VERSION_CODE}`, `{VERSION_NAME}`, `{JAVA_PACKAGE_DIR}`

3) Build orchestration
   - Spawn Gradle wrapper with platform-correct command
   - Stream logs back into the UI
   - On success, copy/rename APK to `builds/<package>/<slug>-<version>...apk`
   - On failure, keep logs and surface actionable hints

4) Banner/icon handling
   - Validate and convert user image to PNG 320x180 if needed
   - Save as `res/drawable/tv_banner.png` in the build dir

5) Signing
   - Start with debug signing (default)
   - Later: optional custom keystore for stable updates

6) UX polish
   - Persist per-shortcut icon path (optional)
   - “Duplicate”/“Rebuild” buttons keeping prior inputs
   - Batch generation

## Troubleshooting

- ADB:
  - Ensure a single active device (or specify a target via `adb -s <serial>`)
  - Approve debugging prompt on TV/device
- Android SDK:
  - Set `ANDROID_SDK_ROOT` or `ANDROID_HOME`
  - Accept licenses: `sdkmanager --licenses`
- Java:
  - `java -version` should show a supported JDK (17+ recommended)
- Gradle wrapper:
  - Ensure wrapper files exist and are executable (on macOS/Linux)

## License

This project is dual-licensed under `MIT` or `Apache-2.0`.

## Credits

- Egui/eframe for the desktop UI
- Android TV manifest patterns from standard Leanback launcher docs
