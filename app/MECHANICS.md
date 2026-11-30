# WindOver mechanics

This sheet records what the original WindowShift `.app` does and what this
rebuild does with it. It was written from the original Mach-O executable, not
from source code. No decompiled code is pasted into this project.

- Original: `/Users/knight/Desktop/WindowShift.app/Contents/MacOS/WindowShift`
- Format: arm64 Mach-O, Swift + AppKit + SwiftUI, stripped
- SHA-256: `573bcedf624cd9a3a9ffac79f437ec391fa8ddcc5227102571359fda30f91105`
- Version in `Info.plist`: 0.1.4 (build 16), `LSUIElement = 1` (menu-bar-only)
- Analysis: strings and cross-references, then per-function pseudo-code
  (`native_function_pseudocode`) checked against the built-in disassembler.
  The Ghidra backend reported that this macOS Ghidra install has no decompiler
  native library, so the built-in lifter was used. Function addresses below are
  virtual addresses in the original executable.

## Function map

| Address | Role |
|---|---|
| `0x10000417c` | Build a Display: id, frame, visible frame and `physicalSize` (mm, rotation-aware) |
| `0x1000044cc` | Build the destination-display candidate list and pick the nearest centre |
| `0x1000049a0` | Direction predicate (centre comparison + perpendicular overlap) |
| `0x100004cdc` | Map the window frame: calls `0x100004fdc` for X and Y, then clamps |
| `0x100004fdc` | One-axis interval mapping (four cases below) |
| `0x1000050a8` | Read frame/settings, leave full screen, size, map, apply via AX |
| `0x100005884` | New width/height for logical, relative and physical modes |
| `0x100005a70` | Default for `keepWindowFullyVisible` when the key is absent (true) |
| `0x100016dd8` | Read `AXPosition` (CGPoint) and `AXSize` (CGSize) |
| `0x100016fe8` | Reposition a non-resizable window in up to 10 steps |
| `0x100017304` | Choose the source display from a probe point |
| `0x1000177c4` | Read one AX attribute as a CGPoint or CGSize |
| `0x100017ca8` | Poll until `AXFullScreen` is false, or time out |
| `0x10000d7b4` | General settings: `resizingMode`, `keepWindowFullyVisible`, login item |
| `0x10001090c` | `HotKeyHandler` initialiser (empty default bindings) |

## What the original does

The original has no ordinary window. It installs a status-bar item whose menu
contains only **Preferences…** and **Quit** (status-bar controller around
`0x10001880c`). The preferences window has General, Controls, Display and About
sections. Moving is done from global shortcuts that the person records; the
Controls list starts with **no shortcuts assigned**.

The four moves are:

1. Move to left screen
2. Move to right screen
3. Move to upper screen
4. Move to lower screen

The direction enumeration and menu labels are in `0x1000080e0`: raw values
`left = 0`, `right = 1`, `up = 2`, `down = 3`. Labels are exactly
“Move to Left Screen”, “Move to Right Screen”, “Move to Upper Screen”,
“Move to Lower Screen”.

## The move pipeline

### 1. Read the window and leave full screen

`0x1000050a8` is the move/apply routine. It reads the window's `AXPosition` and
`AXSize` through `0x100016dd8`. If `AXFullScreen` is true, `0x100016ee4` and
`0x100017ca8` set it to false and poll until the transition finishes: 20 checks
at 0.05 s intervals (1.0 s maximum), using the constants at
`0x10001ea48`–`0x10001ea50`. See “Apply the frame” below.

The same routine reads two UserDefaults values:

- `resizingMode` (string): `logical`, `relative` or `physical`
- `keepWindowFullyVisible` (Bool): default **true**

The default values are installed by the General settings view at
`0x10000d7b4`. It constructs two SwiftUI `AppStorage` values:

- `resizingMode` (a `RawRepresentable` string enum) with the default raw value
  `logical`; the three literals `logical`, `relative`, `physical` sit at
  `0x10001ba60`, `0x10001ba68` and `0x10001ba71`.
- `keepWindowFullyVisible` with the literal default **1** (`true`). If the key
  is absent when the move runs, `0x100005a70` supplies the same default.

The mode strings are read in `0x1000050a8` and mapped to 0/1/2 in that order.

### 2. Choose the destination size

`0x100005884` computes the new width and height.

- **logical** (0): unchanged width and height.
- **relative** (1): multiply width by
  `destination.visibleWidth / source.visibleWidth` and height by
  `destination.visibleHeight / source.visibleHeight`.
  This is a per-axis ratio, so a different aspect ratio changes the shape.
- **physical** (2): the original divides each display's millimetre dimensions by
  its point dimensions and then divides the source ratio by the destination
  ratio, per axis:
  `(source.physicalWidth / source.frameWidth) / (destination.physicalWidth /
  destination.frameWidth)`, and the same for height.
  `physicalSize` is built by `0x10000417c` from
  `CGDisplayScreenSize(displayID)` (millimetres) and `CGDisplayRotation`:
  when the display is rotated 90° or 270° the pair is swapped so width matches
  the frame orientation. The fields are at `Screen + 0x48/+0x50`; the frame is
  at `+0x08` (origin) and `+0x18` (size), and the visible frame at `+0x28`.
  This is **millimetres per point**, not a pixel or
  backing-scale ratio. If any of the four physical components is zero the
  original leaves the size unchanged.

  > Correction from this decompilation pass: the earlier sheet called these
  > fields pixel dimensions and said `backingScaleFactor` was exactly their
  > ratio. That was wrong. The binary imports `CGDisplayScreenSize` and
  > `CGDisplayRotation`, imports no `CGDisplayPixelsWide/High`, and
  > `0x10000417c` calls exactly those two while filling `+0x48/+0x50`. Pixel
  > density is unrelated to apparent size: a Retina and a non-Retina panel of
  > the same size can have very different point counts, so a backing-scale
  > ratio resizes the window when the millimetre rule would leave its
  > real-world size alone. The rebuild now stores `Display::physical` (mm) and
  > uses the per-axis rule above.
- If **keep fully visible** is on, both dimensions are then clamped to
  `min(max(size, 1), destination.visible.size)` at `0x100005958`. The minimum
  of 1 point applies only inside this clamp: with the setting off, the
  original returns the scaled size unchanged.

### 3. Map the position

`0x100004cdc` maps the window frame with its helper `0x100004fdc`, once for X
and once for Y. For one axis, let the window interval be `[a0,a1]`, the source
visible interval `[b0,b1]`, the destination visible interval `[c0,c1]`, and the
new window length `size`. `gap = a1 - a0`. The helper takes four branches in
this exact order (the instruction addresses are the branch targets):

1. **Fully inside** — `b0 <= a0 && a1 <= b1` (`0x100005024`):
   ```
   available = (b1 - b0) - gap
   f = 0.5 if available <= 0 else (a0 - b0) / available
   result = c0 + ((c1 - c0) - size) * f
   ```
   This is the free-travel fraction: a window at the left edge stays at the
   left edge, one at the right edge stays at the right edge.

2. **Hangs past the low edge** — `a0 < b0 && a1 <= b1`
   (`0x100005054`):
   ```
   result = c0 - ((b0 - a0) / gap) * size
   ```
   The fraction of the window that was beyond the left/top edge is kept beyond
   the destination's left/top edge, scaled to the new size.

3. **Hangs past the high edge** — `b0 <= a0 && a1 > b1`
   (`0x100005008`):
   ```
   result = c1 - (1 - ((a1 - b1) / gap)) * size
   ```
   The same overhang rule at the right/bottom edge.

4. **Spans both edges** — otherwise (`0x100005068`):
   ```
   result = center(c0,c1)
          + (c1 - c0) * ((center(a0,a1) - center(b0,b1)) / (b1 - b0))
          - size / 2
   ```

The X and Y axes are computed independently with the source and destination
visible frames.

If **keep fully visible** is on (`0x100004cdc`, flag in `w19`), the origin is
clamped after mapping. The instruction order at `0x100004d18`–`0x100004d68`
is:

```
origin = min(max(origin, low), high - size)
```

applied separately to X (with `c0`, `c1`, width) and Y (with the destination
visible frame's Y bounds and height). The `max(low, …)` is applied first and
the `high - size` bound is **not** floored at `low`. For a normal window the
two forms agree, because the sizing step keeps `size <= high - low`. They
differ for a non-resizable window larger than the destination: the original
then keeps its right/bottom edge on the destination's high edge. The rebuild
uses `clamp_origin()` in this exact order and has a test for that case.

If the setting is off, the original performs no origin clamp at all. The
implementation is `map_interval` and `move_to_display` in `app/src/model.rs`.

> Correction from this decompilation pass: the two off-edge formulas were
> previously recorded the wrong way round. The low-edge case uses `c0` and the
> low overhang; the high-edge case uses `c1` and the high overhang. The old
> version put a window hanging off the left of one screen on the right of the
> destination. Tests `near_edge_keeps_the_same_overhang` and
> `far_edge_keeps_the_same_overhang` pin the corrected behaviour.

### 4. Apply the frame

`0x1000050a8` sets `AXPosition` and `AXSize`. Its order is exactly:

- if the new height is smaller than the old height: set `AXSize`, then
  `AXPosition`, then `AXSize` again;
- otherwise: `AXPosition`, then `AXSize`.

This avoids the bottom edge shifting the window while it is resized. The
rebuild uses this order.

If the window's `AXSize` attribute is not settable, the original skips
`0x100005884`, keeps the original size for the position map, and only moves the
window. For these non-resizable windows it also runs `0x100016fe8`: `10` steps
computed as `0.01 / 0.001`, sleeping `0.001` s between steps, stopping early
when both axes are within `1.0` point of the target. This rebuild sets the final
frame directly; that 10 ms nudge is cosmetic and is **not** reproduced. The
final geometry is identical.

While leaving full screen, `0x100017ca8` polls until `AXFullScreen` is false or
`1.0` second has passed: `20` checks with a `0.05` s wait (constants at
`0x10001ea48` = 0.1 and `0x10001ea50` = 0.05; the 0.05 value is the poll
interval, 20 × 0.05 = 1.0 s). This rebuild now uses that poll loop instead of a
fixed sleep.

## Choosing source and destination displays

### Source

`0x100017304` probes the point `(window.midX, window.minY)` against every
display frame and returns the **first** display, in system order, whose frame
contains it. It does not compare display areas in that branch. If none contains
the point, it scans every display and returns the one with the largest
intersection area between the window frame and that display's **frame** (not
its visible frame).

"System order" means the order of `NSScreen.screens` (the primary display
first); `0x10000417c` builds one Display per screen in that order. An earlier
rebuild sorted the list by X/Y for the arrangement map, which changes which
display is the source when two frames overlap or are mirrored. The rebuild now
keeps `NSScreen.screens` order and lays the map out from the frame coordinates
instead.

> Correction: an earlier note said the smallest containing display wins. The
> pseudo-code jumps straight out of the loop on the first containment hit, so
> the first match is what the original returns.

### Destination

`0x1000044cc` builds the candidate list: every display whose frame is not
equal to the source frame (the `CGRectEqualToRect` filter, so mirrored
displays are excluded too), then `0x1000049a0` keeps only displays in the
requested direction.

The direction predicate uses the display frames and requires overlap on the
perpendicular axis:

- left: candidate center X < source center X, and vertical overlap > 0
- right: candidate center X > source center X, and vertical overlap > 0
- up: candidate center Y < source center Y, and horizontal overlap > 0
- down: candidate center Y > source center Y, and horizontal overlap > 0

The remaining candidates are ordered by distance between display centers; the
nearest one is the destination. If nothing is in that direction, there is no
move. This rebuild matches that, including returning no destination rather than
wrapping around.

The coordinate space is the Accessibility/CoreGraphics **top-left** space:
Y grows downward. The original's “up” predicate tests a smaller Y, which is
why its screen structs must be in that space (AppKit's own frames are
bottom-left and are flipped when read).

## Sizing mode labels and help

`0x10000c95c` and `0x10000ce14` define the settings text:

| raw value | UI label | original help text (abridged) |
|---|---|---|
| `logical` | Keep same size | dimensions in points and visible content stay unchanged |
| `relative` | Resize proportionally | occupies approximately the same fraction of the destination |
| `physical` | Keep physical size | apparent real-world dimensions stay unchanged |

`0x10000ce14` is the “Keep window fully visible” toggle, with the note that
oversized windows are reduced to fit and it applies only to resizable windows.

## Shortcuts and settings

`0x10001090c` initializes `HotKeyHandler`. It passes Swift's empty array
storage to the binding dictionaries, so **no global shortcuts exist on a fresh
install**. Bindings are JSON `Data` stored in UserDefaults under
`WindowShiftBindings`. Each binding has `keyCode` and `modifiers` (the HotKey
reflection fields at `0x10002208c`/`0x100022094`). The Controls view shows
“Click a shortcut to change it.” and a “Restore Defaults” button (`0x10000d368`).

The rebuild keeps the same model: no assigned shortcut is represented by an
empty key, the person can record one, and shortcuts are stored in
`~/Library/Application Support/WindOver/config.json`. The rebuild **adds**
Control+Option defaults so the app is usable immediately; that is an addition,
not a recovered original value.

Start at login is not an AppStorage default. `0x10000d7b4` checks whether a
LaunchAgent plist exists under `Library/LaunchAgents/` and shows that state.
A fresh install is therefore **off** until the person turns it on. The rebuild
uses the same idea with `com.windover.app.plist`.

## Original preferences outline

- **General**: start at login.
- **Controls**: the four move rows, shortcut recorder, Restore Defaults.
- **Display**: “View and arrange your displays.”, a “Display Settings…” button,
  and “WindowShift moves windows relative to your system display layout.”
  The button opens either `/System/Library/PreferencePanes/Displays.prefPane`
  or the newer `x-apple.systempreferences:…Displays-Settings…arrangementSection`.
- **About**: version, project link, Check for Updates.

Accessibility is requested with `AXIsProcessTrusted`; when missing, the app
shows an “Accessibility Permission Required” alert (“WindowShift needs
Accessibility permission to move and resize other windows.”).

## This rebuild

Same core:

- Four directional screen moves on the original top-left geometry, including
  the corrected low-edge/high-edge overhang formulas.
- Three sizing modes with the original ratios: the per-axis millimetre-per-point
  rule for physical size, the visible-frame ratio for proportional, and the
  keep-visible 1-point floor/clamp.
- Source display and destination display selection as above (first containment
  hit; equal-frame and mirrored displays excluded).
- Last-used external app as the shortcut target; a window can also be pinned.
- Accessibility permission, display-layout link and start-at-login login item.
- Fullscreen exit polls `AXFullScreen` for up to 1.0 s in 0.05 s steps.

Added on top:

- Left/right/top/bottom halves, Maximize, Center, Fill screen.
- Next/previous display cycling.
- Restore the previous frame (one level).
- A visible control panel and a shortcut editor; defaults of Control+Option
  plus arrow/digit/letter keys.
- A neutral application icon drawn by the app (the original's status item uses
  a custom `TrayIcon` template asset, which was not copied).

Differences and unknowns:

- The original was menu-bar-only, with no main window. This build is a normal
  eframe window; closing it ends the shortcuts.
- The exact visual design, spacing and colours of the original preferences
  window were not reproduced; the layout is an original design using the
  original labels and behaviour.
- The status item uses a custom template asset named `TrayIcon`
  (`icon_symbolic.svg`, 24/48 px, GA8) from `Assets.car`; this build draws its
  own neutral glyph rather than copying that asset.
- The original's updater and GitHub links are not reproduced (no network).
- The exact interpolation curve for non-resizable windows is not reproduced;
  the original's 10-step, 1 ms reposition nudge is cosmetic and the final
  position is set directly. Final geometry is the same.

## Decompilation pass

Every routine in the function map was re-read from the original Mach-O with
`native_function_pseudocode` (the built-in clean-room lifter; the installed
Ghidra has no macOS decompiler library). The rules in this sheet are that
function-level reading:

- `0x100004fdc` — the four ordered interval cases. Operands: `d0/d1` window
  start/end, `d2/d3` source-visible start/end, `d4/d5` destination-visible
  start/end, `d6` new size; `d7 = d1 - d0` is the gap. The free-travel
  fraction uses `f = 0.5` when `(b1-b0)-gap <= 0`.
- `0x100004cdc` — maps X then Y with that helper, then the exact clamp order
  above; the keep-visible flag is bit 0 of `w19`.
- `0x100005884` — mode byte in `w2`: 0 logical, 1 relative, 2 physical. The
  relative branch divides destination visible by source visible per axis. The
  physical branch divides `+0x48/+0x50` by the frame width/height per axis.
  The keep-visible block is `fmaxnm(size, 1.0)` then `min(size, destination
  visible size)`.
- `0x1000050a8` — reads settings and the frame, leaves full screen, calls the
  sizing routine only when `AXSize` is settable, maps, then applies
  size/position/size (shorter window) or position/size.
- `0x1000044cc` + `0x1000049a0` — equal-frame filter, direction plus
  perpendicular overlap, nearest display-centre distance (`hypot`).
- `0x100017304` — probe `(midX, minY)`, first containing frame, else largest
  intersection area with the display frame.
- `0x10000417c` — Display initialiser: `NSScreenNumber` → `CGDisplayScreenSize`
  and `CGDisplayRotation`, storing the rotation-adjusted millimetre pair.
- `0x100017ca8` — poll count `trunc(total / interval)` = 1.0 / 0.05 = 20.
- `0x10000d7b4` — AppStorage defaults (mode `logical`, keep-visible `1`),
  plus the LaunchAgent check.
- `0x1000080e0` — direction raw values 0=left, 1=right, 2=up, 3=down and the
  four menu labels.
- `0x10001090c` — reads `WindowShiftBindings` JSON Data; a fresh install has
  no bindings.

The float constants were read directly from `__const`:

| Address | Value | Use |
|---|---|---|
| `0x10001ea48` | 0.1 | initial delay before fullscreen polling |
| `0x10001ea50` | 0.05 | fullscreen poll interval (1.0 / 0.05 = 20) |
| `0x10001ea58` | 0.01 | non-resizable nudge distance (10 steps of 0.001) |
| `0x10001ea60` | 0.001 | non-resizable nudge sleep |

## Verification

- `cargo test`: 12 tests pass. New in this pass:
  `physical_resize_uses_physical_mm_ratio` (two displays with the same backing
  scale but different mm-per-point now scale 2×, which the old pixel rule got
  wrong), `physical_resize_with_unknown_panel_size_keeps_size`, and
  `oversized_window_pins_the_high_edge` for the exact clamp order.
- `cargo build --release`: succeeds.
- `--screenshot`: writes a 2240 × 1800 PNG and exits (last run:
  `app/shots/after-decompile.png`).
- `rebuild_check`: build and app-screenshot pass. Runtime mechanics comparison
  is still unverified because this account has no Accessibility permission to
  drive another app's windows.
