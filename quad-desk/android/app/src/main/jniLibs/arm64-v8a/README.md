# `jniLibs/arm64-v8a/` — Native Libraries for Meta Quest 3

Place the Meta OpenXR Mobile SDK loader binary here before packaging an APK with the default `openxr-loaded` feature:

- **`libopenxr_loader.so`**: Copy from Meta OpenXR Mobile SDK:
  `ovr_openxr_mobile_sdk/OpenXR/Libs/Android/arm64-v8a/Release/libopenxr_loader.so`
- **`libquad_desk_client_quest.so`**: Generated automatically here when you run:
  ```bash
  cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs build --release -p quad-desk-client-quest
  ```

### Alternative: Static OpenXR Loader (No `libopenxr_loader.so` File Needed)

If you prefer linking the OpenXR loader statically into `libquad_desk_client_quest.so`, build with:

```bash
cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs build --release \
  -p quad-desk-client-quest --no-default-features --features openxr-static
```
