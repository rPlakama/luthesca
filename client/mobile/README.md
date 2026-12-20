# Luthesca Mobile

Native Android (Jetpack Compose / Material 3) client for Luthesca.

## Development

From the repository root:

```sh
nix develop
cd client/mobile
gradle :app:assembleDebug
```

The APK is exposed by the root flake as `nix build .#mobile`.
