# Kebitx for Android

In C, with no Java, no Gradle and no library but the system's. `src/android.c` is the part for Android; the
window is the one every system but Windows shares, in `../desktop/src`.

```bash
export ANDROID_HOME=... ANDROID_NDK_HOME=... JAVA_HOME=...
rustup target add aarch64-linux-android x86_64-linux-android
bash apps/android/build.sh              # apps/android/out/kebitx-<version>.apk
bash apps/android/test.sh <apk> <pack.mcpack> <folder>   # on the phone or emulator adb sees
```

## The key

Android only updates an app with one signed by the same key. Without a key of its own the build uses a test
key, fine for trying it. Releases need the real one, which is made **once** and never lost: with another,
everyone would have to uninstall Kebitx before updating.

```bash
keytool -genkeypair -keystore kebitx.keystore -storetype PKCS12 -alias kebitx -keyalg RSA -keysize 4096 -validity 20000 -dname "CN=Kebitx"
```

Keep the file and its password outside the repository, with a copy somewhere else. The release workflow
reads them from two secrets of the repository (**Settings**, **Secrets and variables**, **Actions**):

| Secret | What it is |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | the file `kebitx.keystore`, in base64 |
| `ANDROID_KEYSTORE_PASSWORD` | its password |
