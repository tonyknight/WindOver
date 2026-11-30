# WindOver

A small macOS window manager built with Rust and egui. It keeps the original
program's four screen-to-screen moves and adds halves, maximize, center, fill,
display cycling and restore.

## Open it

Double-click **WindOver.app**. It is already compiled, signed and ready to run;
no build step is needed.

On first launch, click **Request access**, then turn WindOver on under
System Settings → Privacy & Security → Accessibility. macOS requires this before
any app can read or move other apps' windows.

If the banner still says permission is needed even though WindOver is already
enabled in System Settings, the saved grant belongs to an older build. Open
**Settings → Accessibility** in the app and use **Repair permission…**, then
turn WindOver on again.

## Build it yourself

You need the Rust toolchain from <https://rustup.rs> and macOS 11 or later.

```sh
cd app
cargo build --release
./target/release/windover
```

The release build is a single native executable. To refresh the double-clickable
bundle after a rebuild, copy `target/release/windover` to
`WindOver.app/Contents/MacOS/WindOver` and sign it again with the Qroma
Developer ID:

```sh
codesign --force --options runtime \
  --sign "Developer ID Application: Qroma LLC (PVL89J3W6C)" \
  --identifier com.qroma.windover \
  WindOver.app
```

The Developer ID signature has a stable designated requirement (bundle ID plus
the Qroma LLC team certificate), so rebuilding and re-signing with the same
identity keeps the Accessibility grant. Do not add an identifier-only `-r`
override when signing with the certificate; that would weaken the requirement.
If a grant from an older build is already stuck, use **Settings → Accessibility
→ Repair permission…** and turn WindOver on again.

## Screenshot mode

The build supports a non-focus-taking screenshot mode used by the checks:

```sh
./target/release/windover --screenshot shots/now.png
```

It draws about 120 frames, writes the PNG and exits.

## Notes

- Settings live in `~/Library/Application Support/WindOver/config.json`.
- The original was a menu-bar-only utility; this build uses a normal window.
- No network calls, accounts or update checker.
