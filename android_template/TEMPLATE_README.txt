Android TV Deep-Link APK Template
=================================

This directory contains a minimal Android Gradle project template used by the apkgen desktop app to produce per-shortcut APKs for Android TV. The generated APK appears on the TV home screen and immediately launches your provided deep link (e.g., a Hulu URL).

Overview
- The generator copies this template into a temporary build directory.
- It replaces placeholder tokens with your inputs (app name, package name, deep link, etc).
- It optionally injects an uploaded banner/icon.
- It invokes the Gradle wrapper to build the APK and returns it for installation via ADB.

Directory layout (expected after generation)
- settings.gradle
- build.gradle
- gradle/
  - wrapper/gradle-wrapper.jar
  - wrapper/gradle-wrapper.properties
- gradlew
- gradlew.bat
- app/
  - build.gradle
  - src/main/
    - AndroidManifest.xml
    - java/{JAVA_PACKAGE_DIR}/MainActivity.kt
    - res/
      - values/strings.xml
      - drawable/tv_banner.png
      - mipmap-anydpi-v26/ic_launcher.xml
      - mipmap-*/ic_launcher.png (and related densities)

Placeholders (to be replaced during generation)
- {PACKAGE_NAME}
  - Example: tv.shortcut.foxnews
  - Used in applicationId, namespace, and AndroidManifest.
- {APP_NAME}
  - Example: Fox News
  - Used as the human-readable app label (shown on TV).
- {VERSION_CODE}
  - Integer, monotonically increasing (e.g., 1, 2, 3).
- {VERSION_NAME}
  - Human-readable version (e.g., 1.0.0).
- {DEEPLINK}
  - The URL to open, e.g., https://www.hulu.com/watch/...
  - Must be a valid URI string; will be compiled into BuildConfig.
- {TARGET_PACKAGE}
  - Optional. Example: com.hulu.plus
  - If non-empty, forces the VIEW intent to be handled by this package.
- {JAVA_PACKAGE_DIR}
  - The folder path corresponding to {PACKAGE_NAME}, e.g.,
    tv.shortcut.foxnews -> tv/shortcut/foxnews
  - The generator must rename/move the template source folder to this path.

Gradle and Android config (recommended defaults in this template)
- Android Gradle Plugin: recent, compatible with Gradle wrapper in /gradle/wrapper.
- Kotlin plugin: recent 1.9.x line.
- compileSdk: 34
- targetSdk: 34
- minSdk: 21
- app signing:
  - Debug: default debug keystore, suitable for sideloading via ADB.
  - Release: can point to debug signing for simplicity in early usage; switch to a user keystore later.

Key files (with tokens)
1) app/build.gradle
   - Sets applicationId, versionCode, versionName from placeholders.
   - Injects BuildConfig fields for the deep link and optional target package:

       buildConfigField "String", "DEEP_LINK_URL", "\"{DEEPLINK}\""
       buildConfigField "String", "TARGET_PACKAGE", "\"{TARGET_PACKAGE}\""

2) src/main/AndroidManifest.xml
   - Declares TV-specific features and launcher intent:

       <uses-feature android:name="android.software.leanback" android:required="true" />
       <uses-feature android:name="android.hardware.type.television" android:required="true" />
       <uses-feature android:name="android.hardware.touchscreen" android:required="false" />

       <application
           android:label="@string/app_name"
           android:icon="@mipmap/ic_launcher"
           android:banner="@drawable/tv_banner">
         <activity
             android:name=".MainActivity"
             android:exported="true">
           <intent-filter>
             <action android:name="android.intent.action.MAIN" />
             <category android:name="android.intent.category.LEANBACK_LAUNCHER" />
             <category android:name="android.intent.category.LAUNCHER" />
           </intent-filter>
         </activity>
       </application>

3) src/main/java/{JAVA_PACKAGE_DIR}/MainActivity.kt
   - Minimal launcher that opens the deep link and finishes:

       class MainActivity : Activity() {
           override fun onCreate(savedInstanceState: Bundle?) {
               super.onCreate(savedInstanceState)
               try {
                   val uri = Uri.parse(BuildConfig.DEEP_LINK_URL)
                   val intent = Intent(Intent.ACTION_VIEW, uri)
                   if (BuildConfig.TARGET_PACKAGE.isNotEmpty()) {
                       intent.setPackage(BuildConfig.TARGET_PACKAGE)
                   }
                   intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                   startActivity(intent)
               } catch (e: Exception) {
                   Toast.makeText(this, "Could not open link", Toast.LENGTH_LONG).show()
               } finally {
                   finish()
               }
           }
       }

4) src/main/res/values/strings.xml
   - Contains app_name referencing {APP_NAME}.

5) src/main/res/drawable/tv_banner.png
   - 320x180 recommended for TV banner.
   - The generator can replace this with a user-provided image or an auto-generated banner.

Build instructions (manual, for reference)
- Windows:
    gradlew.bat assembleDebug
- macOS/Linux:
    ./gradlew assembleDebug

- Output APK:
    app/build/outputs/apk/debug/app-debug.apk

ADB quick commands (manual, for reference)
- Verify connection:
    adb devices
- Install or update:
    adb install -r app-debug.apk
- Launch test (simulate launcher press):
    adb shell monkey -p {PACKAGE_NAME} -c android.intent.category.LEANBACK_LAUNCHER 1
- Uninstall:
    adb shell pm uninstall {PACKAGE_NAME}

Validation and escaping guidance for the generator
- Ensure {DEEPLINK} is a valid URI string. Wrap in double quotes within Gradle using proper escaping.
- If the deep link contains backslashes or double quotes, escape accordingly before writing into build.gradle.
- Derive {JAVA_PACKAGE_DIR} from {PACKAGE_NAME} by replacing dots with slashes.
- Rename the template Java/Kotlin source directory to match the final {JAVA_PACKAGE_DIR} so that the Activity is in the correct package.

TV UX notes
- Banner image is prominently shown on TV launchers; supply a readable 320x180 image with adequate contrast.
- App label (strings.xml -> app_name) should be concise and legible at TV distance.
- Consider keeping one consistent base package prefix (e.g., tv.shortcut) and vary the suffix per tile to avoid package collisions.

Troubleshooting
- First build may download Gradle/Android plugin components; internet is required.
- Ensure Java (JDK 17+) is installed and discoverable.
- Ensure ANDROID_SDK_ROOT (or ANDROID_HOME) is set; required SDK platforms and build-tools should be installed.
- If license acceptance is required, run:
    sdkmanager --licenses
- On macOS/Linux, the Gradle wrapper may need execute permission:
    chmod +x gradlew

Security and signing
- Debug-signed APKs are fine for personal sideloading via ADB.
- For long-term updates of the same package on the same device, use a consistent signing key. Move to release signing when you want stable updatability across devices.

Notes for maintainers
- Keep versions (AGP, Kotlin, compileSdk) up-to-date together.
- This template is intentionally minimal; avoid adding runtime dependencies that aren’t needed for instant deep-link launch.
- If adopting Java instead of Kotlin, mirror the same logic in a Java Activity and adjust the Gradle plugin accordingly.
