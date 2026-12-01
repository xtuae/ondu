#!/usr/bin/env python3
"""Prepare the generated Tauri Android project (run after `pnpm tauri android init`).

    python3 scripts/patch-android.py          # phones and tablets
    python3 scripts/patch-android.py --tv     # Android TV / Google TV

Always:
  * keep native libraries extracted, so the bundled lyrebird binary
    (jniLibs/<abi>/liblyrebird.so) can be executed;
  * sign release builds with the key described by ONDU_ANDROID_SIGNING, or
    ~/.android-keys/ondu-release.properties (storeFile, storePassword, keyAlias, keyPassword).
    The key never enters the repo; without it the release APK is unsigned.

With --tv: add the Leanback launcher entry, a 320x180 TV banner, and mark touchscreen as not
required, so the app installs and shows up on TV launchers. Without --tv those are removed again,
so the same generated project can be switched back and forth. Idempotent.
"""
import re
import shutil
import sys
from pathlib import Path

TV = "--tv" in sys.argv[1:]
root = Path(__file__).resolve().parent.parent
android = root / "apps/freevpn/src-tauri/gen/android"
manifest = android / "app/src/main/AndroidManifest.xml"
gradle = android / "app/build.gradle.kts"
if not manifest.exists():
    sys.exit(f"{manifest} not found: run `pnpm tauri android init` first")

LEANBACK = '                <category android:name="android.intent.category.LEANBACK_LAUNCHER" />\n'
FEATURES = (
    '    <uses-feature android:name="android.software.leanback" android:required="false" />\n'
    '    <uses-feature android:name="android.hardware.touchscreen" android:required="false" />\n'
)
BANNER = '\n        android:banner="@drawable/tv_banner"'

xml = manifest.read_text()

# Common: executable native libs.
if "extractNativeLibs" not in xml:
    xml = re.sub(r"<application\b", '<application\n        android:extractNativeLibs="true"', xml, count=1)

# TV-only bits: remove (including the ones Tauri's template adds), then add back for --tv.
xml = re.sub(r"[ \t]*<!-- AndroidTV support -->\n", "", xml)
xml = re.sub(r"[ \t]*<category android:name=\"android.intent.category.LEANBACK_LAUNCHER\" />\n", "", xml)
xml = re.sub(r"[ \t]*<uses-feature android:name=\"android.(software.leanback|hardware.touchscreen)\"[^>]*/>\n", "", xml)
xml = xml.replace(BANNER, "")
if TV:
    xml = xml.replace(
        '<category android:name="android.intent.category.LAUNCHER" />\n',
        '<category android:name="android.intent.category.LAUNCHER" />\n' + LEANBACK,
        1,
    )
    xml = re.sub(r"(<manifest\b[^>]*>\n)", lambda m: m.group(1) + FEATURES, xml, count=1)
    xml = re.sub(r"<application\b", "<application" + BANNER, xml, count=1)
    drawable = android / "app/src/main/res/drawable"
    drawable.mkdir(parents=True, exist_ok=True)
    shutil.copy(root / "apps/freevpn/android/tv_banner.xml", drawable / "tv_banner.xml")
manifest.write_text(xml)

g = gradle.read_text()
# Common: package native libs uncompressed-and-extracted (needed to exec liblyrebird.so).
if "useLegacyPackaging" not in g:
    g = g.replace(
        "android {",
        "android {\n    packaging {\n        jniLibs {\n            useLegacyPackaging = true\n        }\n    }",
        1,
    )
# Common: release signing from a key kept outside the repo.
if "onduSigning" not in g:
    g = g.replace(
        "android {\n",
        """val onduSigning = Properties().apply {
    val f = file(System.getenv("ONDU_ANDROID_SIGNING") ?: (System.getProperty("user.home") + "/.android-keys/ondu-release.properties"))
    if (f.exists()) f.inputStream().use { load(it) }
}

android {
    signingConfigs {
        if (onduSigning.containsKey("storeFile")) {
            create("release") {
                storeFile = file(onduSigning.getProperty("storeFile"))
                storePassword = onduSigning.getProperty("storePassword")
                keyAlias = onduSigning.getProperty("keyAlias")
                keyPassword = onduSigning.getProperty("keyPassword")
            }
        }
    }
""",
        1,
    )
    g = g.replace(
        'getByName("release") {\n',
        'getByName("release") {\n            signingConfigs.findByName("release")?.let { signingConfig = it }\n',
        1,
    )
gradle.write_text(g)

print(f"Patched Android project for {'Android TV' if TV else 'phones and tablets'}")
