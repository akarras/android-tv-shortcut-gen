Gradle Wrapper JAR (gradle/wrapper/gradle-wrapper.jar)
======================================================

Why this file matters
- The Android template relies on the Gradle Wrapper to build without a system-wide Gradle install.
- The wrapper requires the file: gradle/wrapper/gradle-wrapper.jar (this JAR contains the org.gradle.wrapper.GradleWrapperMain entrypoint).
- The distribution URL is already configured in gradle/wrapper/gradle-wrapper.properties to use Gradle 8.7 (compatible with AGP 8.5.x).

This repository intentionally does NOT include the binary JAR. Provide it using one of the options below.

Option A — Copy an existing wrapper JAR (recommended)
1) From a machine that has a Gradle project configured for Gradle 8.7, copy:
   <your_project>/gradle/wrapper/gradle-wrapper.jar
2) Paste it here as:
   apkgen/android_template/gradle/wrapper/gradle-wrapper.jar

Option B — Generate the wrapper from any Gradle install
1) On a machine with Gradle installed, in any temporary directory, run:
   gradle wrapper --gradle-version 8.7
2) Copy the generated file:
   ./gradle/wrapper/gradle-wrapper.jar
   into:
   apkgen/android_template/gradle/wrapper/gradle-wrapper.jar

Option C — Embed as Base64 and decode (no global Gradle required)
If you can’t easily copy the file, you can store a base64-encoded blob alongside this README and decode it locally.

Steps:
1) Create a file next to this README named:
   gradle-wrapper.jar.b64
2) Put the base64 of the Gradle 8.7 wrapper JAR into that file. Use the placeholder block below as a template.
3) Decode it using your shell of choice:

   PowerShell (Windows):
     $b64 = Get-Content -Raw ".\gradle-wrapper.jar.b64"
     [IO.File]::WriteAllBytes(".\gradle-wrapper.jar", [Convert]::FromBase64String($b64))

   Bash (macOS/Linux):
     base64 -d gradle-wrapper.jar.b64 > gradle-wrapper.jar

4) Verify:
   - File exists at: apkgen/android_template/gradle/wrapper/gradle-wrapper.jar
   - Size is non-zero (typically ~60–80 KB depending on Gradle release)

Base64 placeholder block
Paste the real base64 between the markers and save as gradle-wrapper.jar.b64 (do NOT commit secrets; this is just a binary artifact).

-----BEGIN GRADLE-WRAPPER-JAR-BASE64 (Gradle 8.7)-----
PASTE_BASE64_CONTENT_OF_gradle-wrapper.jar_HERE
-----END GRADLE-WRAPPER-JAR-BASE64-----

Notes and troubleshooting
- The wrapper properties file (gradle-wrapper.properties) points to:
    distributionUrl=https://services.gradle.org/distributions/gradle-8.7-bin.zip
  Ensure your JAR comes from a Gradle 8.x wrapper (preferably 8.7) to avoid incompatibilities.
- If you see:
    Error: Could not find or load main class org.gradle.wrapper.GradleWrapperMain
  it means gradle-wrapper.jar is missing or corrupted. Provide a valid JAR using one of the options above.
- Once the JAR is present, calling the wrapper script (gradlew/gradlew.bat) should work without a system Gradle install.

File placement recap
- Place the binary here:
  apkgen/android_template/gradle/wrapper/gradle-wrapper.jar
- Optional (if using Base64 method), place this next to it until you decode:
  apkgen/android_template/gradle/wrapper/gradle-wrapper.jar.b64
