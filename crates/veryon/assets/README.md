# Compositor assets

`notify-font.bin` is the glyph atlas Veryon draws its own interface with
(notifications, the menu, the sphere): Latin-1 and common punctuation
rasterized from Inter Regular (14 px, body), Inter Medium (14 px, labels and
the clock) and Inter SemiBold (22 px display, 14 px titles). Inter is © The
Inter Project Authors and licensed under the SIL Open Font License 1.1
(`OFL-Inter.txt`); the atlas is a derivative of it under the same license.

Regenerate it (needs network access for the `fontdue` crate) from the static
TTFs in Inter's release (`extras/ttf/`):

```sh
cargo run --release --manifest-path contrib/fontgen/Cargo.toml -- \
    Inter-Regular.ttf Inter-Medium.ttf Inter-SemiBold.ttf \
    crates/veryon/assets/notify-font.bin
```

`widget-font.bin` is a second atlas from the same Inter files for the
desktop widgets: Inter Regular at 64 px (only the digits and `: . / - – % °`,
for the big clock) and Inter Medium at 30 px (every character, for values).
Regenerate it with `--big`:

```sh
cargo run --release --manifest-path contrib/fontgen/Cargo.toml -- --big \
    Inter-Regular.ttf Inter-Medium.ttf Inter-SemiBold.ttf \
    crates/veryon/assets/widget-font.bin
```
