# Compositor assets

`notify-font.bin` is the glyph atlas Veyron draws its notifications with:
Latin-1 and common punctuation rasterized from Noto Sans Regular (13 px, body)
and Noto Sans Bold (14 px, titles). Noto Sans is © The Noto Project Authors and
licensed under the SIL Open Font License 1.1 (`OFL-NotoSans.txt`); the atlas
is a derivative of it under the same license.

Regenerate it (needs network access for the `fontdue` crate):

```sh
cargo run --release --manifest-path contrib/fontgen/Cargo.toml -- \
    /usr/share/fonts/noto/NotoSans-Regular.ttf \
    /usr/share/fonts/noto/NotoSans-Bold.ttf \
    crates/veyron/assets/notify-font.bin
```
