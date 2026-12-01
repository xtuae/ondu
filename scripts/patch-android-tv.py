#!/usr/bin/env python3
"""Make the generated Tauri Android project installable and launchable on Google TV.

Run after `tauri android init`. Adds the LEANBACK_LAUNCHER category and a TV banner to the
main activity, and keeps native libraries extracted so the bundled lyrebird binary
(jniLibs/<abi>/liblyrebird.so) can be executed. Idempotent.
"""
import re
import shutil
import sys
from pathlib import Path

root = Path(__file__).resolve().parent.parent
android = root / "apps/freevpn/src-tauri/gen/android"
manifest = android / "app/src/main/AndroidManifest.xml"
if not manifest.exists():
    sys.exit(f"{manifest} not found: run `pnpm tauri android init` first")

xml = manifest.read_text()

if "LEANBACK_LAUNCHER" not in xml:
    xml = xml.replace(
        '<category android:name="android.intent.category.LAUNCHER" />',
        '<category android:name="android.intent.category.LAUNCHER" />\n'
        '                <category android:name="android.intent.category.LEANBACK_LAUNCHER" />',
        1,
    )

if "android:banner" not in xml:
    xml = re.sub(r"<application\b", '<application\n        android:banner="@drawable/tv_banner"', xml, count=1)

if "extractNativeLibs" not in xml:
    xml = re.sub(r"<application\b", '<application\n        android:extractNativeLibs="true"', xml, count=1)

manifest.write_text(xml)

# 320x180 TV banner.
drawable = android / "app/src/main/res/drawable"
drawable.mkdir(parents=True, exist_ok=True)
shutil.copy(root / "apps/freevpn/android/tv_banner.xml", drawable / "tv_banner.xml")

# Gradle: package native libs uncompressed-and-extracted (needed to exec liblyrebird.so).
gradle = android / "app/build.gradle.kts"
g = gradle.read_text()
if "useLegacyPackaging" not in g:
    g = g.replace(
        "android {",
        "android {\n    packaging {\n        jniLibs {\n            useLegacyPackaging = true\n        }\n    }",
        1,
    )
    gradle.write_text(g)

print("Patched Android project for Google TV")
