# Repository Agent Guidelines

## Publishing Releases
- Before publishing a new GitHub release, inspect previous releases (e.g., `gh release list` and `gh release view <latest-tag> --json tagName,name,body,assets`) and match their style:
  - Tag format: `v<major>.<minor>.<patch>`
  - Title format: `VoxTether v<major>.<minor>.<patch>`
  - Notes structure: `## VoxTether v<version>`, `### Highlights`, optional platform notes, and `### Assets` matching the existing markdown style.
  - Asset naming convention:
    - Android: `VoxTether_<version>_android.apk` (zipaligned and signed)
    - Windows: `VoxTether_<version>_x64-setup.exe`, `VoxTether_<version>_x64_en-US.msi`, and `VoxTether_<version>_x64-portable.zip` (containing `VoxTether\VoxTether.exe` and `VoxTether\LICENSE`)
- If either Windows or Android was not updated/rebuilt for a new release, download and copy over the latest built artifacts from the previous release for the unchanged platform into the new release assets (preserving their `<version>` filenames so per-asset updaters do not loop), and clearly note in the changelog which platform is unchanged and which version its assets come from.
- Only bump `shared/protocol_version.txt` when wire compatibility between Android and desktop actually breaks; keep `app_version` free to advance independently per platform.
