# Lumen (Rust)

A free, fast, Photoshop-style image editor, rewritten in Rust.

- **Fast.** Pictures are stored in 256×256 tiles that are only copied when they change, so undo history is cheap. The screen is composited in parallel, one tile at a time, and a tile is redrawn only when something under it changed. A 48-megapixel photo opens and paints smoothly.
- **Plugins you choose.** Filters and other extras are plugins. They're downloaded from the catalogue in **Plugins ▸ Plugins…**, which shows an animated preview of what each one does. Each plugin is a single WebAssembly file: no Python, no `pip`, and nothing else to install.
- **Secure.** Plugins run in a sandbox and can't touch your files, the network or anything else on the PC. Lumen only installs plugins that you signed, and it checks the signature on every start. App updates are signed and checked the same way.

## What's in this folder

| Folder | What it is |
|---|---|
| `crates/lumen-core` | The image engine: tiles, layers, 27 blend modes, selections, brushes, fill, gradients, shapes, text, transforms, and PSD/PNG/JPEG/WebP/GIF/BMP/TIFF/ICO files. |
| `crates/lumen-app` | The Lumen program (egui): menus, tools, panels, dialogs, themes, the plugin catalogue and the updater. |
| `crates/lumen-media` | Pictures and animations for the media plugins: reading, resizing, GIF/WebP/PNG writing, the optimisers, converters, Flipbook, Overlay and the AI picture steps. Pure Rust, so it runs in the plugin sandbox. |
| `crates/lumen-pixels` | Pixel maths shared by the filter plugins (blurs, sampling, min/max). |
| `crates/lumen-plugins` | The plugin host: signed packages, the signed catalogue, safe downloads, and the WebAssembly sandbox. |
| `crates/lumen-plugin-sdk` | What a plugin is written against (`export_plugin!`). |
| `crates/lumen-tools` | Developer tools: signing keys, packaging and signing plugins, preview animations, the catalogue, and releases. |
| `plugins/*` | The plugins themselves. Each folder has `Cargo.toml`, `manifest.json` and `src/lib.rs`. |
| `dist/plugins` | Published plugins and their previews, plus the signed `catalogue.json`. This folder is committed, and Lumen downloads from it. |
| `dist/app` | The signed `latest.json` that installed copies read to find updates. Committed. |
| `keys/` | `plugin_public.key` (committed) and `plugin_signing.key` (**private, never committed**). |

## One-time setup (Windows)

1. **Install Rust** from https://rustup.rs. When it asks, let it install the Visual Studio C++ build tools.
2. **Install Inno Setup 6** from https://jrsoftware.org/isdl.php. It's only needed to make the installer.
3. **Install Git** (https://git-scm.com) and the **GitHub CLI** (https://cli.github.com). You probably have both already from the Python Lumen.
4. Run **`build.bat`**. The first time, it:
   - adds the WebAssembly target (`rustup target add wasm32-unknown-unknown`)
   - makes your signing keys in `keys\`

   **Back up the `keys` folder** somewhere safe, such as a USB stick or a password manager. If `plugin_signing.key` is lost, installed copies of Lumen won't accept new plugins or updates from you. Never share it or commit it; `.gitignore` keeps it out of git, and `publish.bat` refuses to run if it's tracked.

## Everyday use

| To… | Run |
|---|---|
| Try Lumen from the source | `run.bat` |
| Run all tests | `run_tests.bat` |
| Build everything: tests, plugins, app, installer, signed update info | `build.bat` → `release\LumenSetup-<version>.exe` |
| Publish the app (GitHub release + update info, then the App Updates bot) | `publish.bat` |
| Rebuild just the plugins | `build_plugins.bat` |
| Publish just the plugins | `publish_plugins.bat` |

The version number is in the root `Cargo.toml` (`[workspace.package] version`).

`publish.bat` creates the `TRYPWiRE/Lumen-RS` repo the first time. It's a separate repo from the Python Lumen, so the old app's updater doesn't pick up these releases by accident. After publishing, it opens the App Updates bot (`..\UpdatesBot\announce.py`, or the folder in the `UPDATESBOT_DIR` environment variable) so you can check the post before it goes to Discord.

## Releasing an update (one click)

1. Change `version` in `Cargo.toml` (under `[workspace.package]`) to a higher number.
2. Double-click **`release.bat`**. It runs every test, builds and signs every plugin, builds the app and installer, signs the update info, publishes it all to GitHub and opens the App Updates bot. Installed copies offer the update the next time they start; new and updated plugins appear in **Plugins ▸ Plugins…** straight away.

(`build.bat` and `publish.bat` still work on their own if you'd rather test the installer before publishing.)

The AI tools download their engine (Microsoft's ONNX Runtime, from GitHub) and models the first time they're used, and every download is checked against a SHA-256 fingerprint built into Lumen before it's used.

## Plugins so far

| Plugin | What it does |
|---|---|
| **Basic Filters** | Blur, Box Blur, Gaussian Blur, Sharpen, Unsharp Mask, Add Noise, Mosaic, Brightness/Contrast, Posterize, Threshold. |
| **Creative Filters** | Motion & Radial Blur, Pinch, Polar Coordinates, Ripple, Spherize, Twirl, Wave, Dust & Scratches, Median, Color Halftone, Crystallize, Clouds, Difference Clouds, Vignette, Diffuse, Emboss, Find Edges, Oil Paint, Solarize, High Pass, Maximum, Minimum, Offset. |
| **Adjustments Pro** | Levels (Ctrl+L), Curves with a real curve editor (Ctrl+M), Exposure, Vibrance, Hue/Saturation with Colorize (Ctrl+U), Color Balance (Ctrl+B), Black & White, Photo Filter, Gradient Map, Shadows/Highlights, Equalize, Auto Tone/Contrast/Color. |
| **Layer Effects** | Drop Shadow, Outer Glow, Inner Shadow, Inner Glow, Stroke, Color Overlay, Gradient Overlay, Bevel & Emboss - each on its own layer with the right blend mode, with a live preview. |
| **Image Optimiser** / **GIF Optimiser** | Shrink a picture or GIF: Compression slider, Discord Emoji/Sticker presets, 1-500 MB target sizes (it finds the gentlest setting that fits), output sizes, before/after preview. |
| **Batch Converter** | Up to 50 files to PNG, JPEG, WebP (lossy or lossless), GIF, BMP, TIFF or ICO, resized if you like. Animations stay animated as GIF/WebP. Never overwrites. |
| **WebP to GIF** | Batch WebP to GIF with Quality, Frames and Width, and a preview of every result. |
| **WebP Flipbook** | Animated WebPs and sprite sheets to GIF: finds the grid, shows it, previews the animation, exports PNG frames. |
| **Overlay Studio** | One picture over another (both can be animated): drag or snap to 9 places, scale, fade, save GIF/WebP/PNG. |
| **Video to GIF** / **Video to Image** | MP4, MOV, M4V, WebM, MKV (H.264, HEVC, VP8, VP9, AV1): make a GIF/WebP from a clip, or save, copy or open the exact frame. Uses Windows' own video decoders when it can, pure Rust otherwise. |
| **Background Remover** | Pictures and short videos (up to 30 s). AI cut-outs (5 models: Silueta, IS-Net, U²-Net human/large/small), Keep/Erase brushes, edge hardness and shrink. Pictures: save PNG, open or add as a layer. Videos: steady, edge-snapped cut-outs saved as a transparent MOV (PNG frames + original AAC sound, for video editors), transparent WebP or GIF, a folder of PNG frames, or an MP4 on a solid colour (green screen). |
| **Watermark Remover** | Pictures and short videos (up to 30 s): AI finds text watermarks (paint over logos), then Smart fill (PatchMatch texture synthesis with seamless blending; in videos the camera is tracked and the real background is taken from nearby frames first) or Effective (LaMa AI). Marks grow slightly to catch soft edges and shadows. Videos are saved as MP4 (H.264) with the original sound copied across. |
| **Web Images** | Opens pages in a real **Microsoft Edge** window (or Chrome), using its own Lumen profile so your logins stay signed in. It collects every image on the page, including lazy-loaded images and full-size wiki files, and gets past bot checks such as Fandom's and Cloudflare's. You can then save the images with smart names ("Loaded 1", "In The End"), add them as layers, or open them. Before installing, Lumen asks permission for it to use the browser. |

How Web Images gets past bot checks:
1. Images the page already loaded are read straight from the browser's memory.
2. Anything else is downloaded with the browser's own identity (cookies, user agent).
3. If a site still refuses, a minimised helper tab of the same browser opens the image, just as a person would, and waits out any "checking your browser" page.

It also asks the browser to redraw formats Lumen can't read (AVIF, SVG) as PNG.

## Writing a plugin

1. Copy `plugins/basic-filters` to `plugins/<your-id>` and change the `name` in its `Cargo.toml` to the same id.
2. Add `"plugins/<your-id>"` to `members` in the root `Cargo.toml`.
3. Describe the commands in `manifest.json`:
   - `menu` says where each command appears, e.g. `Filter/Blur` or `Image/Adjustments`.
   - `params` builds its dialog: `float`, `int`, `bool`, `choice` or `color`.
   - `demo` holds the settings used for the catalogue's preview animation.
4. Write `run(command, params, image)` in `src/lib.rs`. It gets straight RGBA pixels and changes them in place. To report progress and support Cancel, call `host::progress` and check `host::cancelled()` now and then.
5. Run `build_plugins.bat`. It compiles the plugin to WebAssembly, runs it in the sandbox to make the preview, signs it, and adds it to the catalogue. Then run `publish_plugins.bat`.

Plugins can only use the five functions Lumen gives them: `progress`, `cancelled`, `error`, `log` and `reply`.
A plugin can also answer questions that aren't about pixels: `export_plugin!(call = …)` takes JSON in and gives JSON out. Web Images uses this. Anything more, such as a browser window, is a **permission** listed in `manifest.json`, which Lumen explains and asks the person about before installing. If a plugin asks for anything else, it's refused when it loads. Each run gets a fresh sandbox, with memory capped at twice the picture plus 256 MB and a 15-minute limit; Cancel stops it within 25 ms.

## Moving Python Lumen users over

When the Rust Lumen reaches parity, release it as 1.0:

```
cargo run --release -p lumen-tools -- bridge ..\Lumen\updates\manifest.json release\LumenSetup-1.0.0.exe 1.0.0
```

Then push the old `Lumen` repo. Each Python Lumen will offer 1.0 as its next update. The installer uses the same install id, so it replaces the old app in place, and themes carry over because both versions keep them in `%APPDATA%\Lumen\themes`.

## Stage 2

Every plugin from the Python Lumen is now ported. The AI tools download Microsoft's ONNX Runtime and their models the first time they're used; each download is checked against its SHA-256 before use, and nothing ever has to be installed with `pip`.
