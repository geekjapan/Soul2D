# Third-party notices

Current artwork replacements and dependency notice limits are described below.

The project-code license is [BSD-2-Clause](LICENSE). Existing copyright headers
and licenses remain applicable to inherited and third-party components.
Adding Soul2D copyright does not replace the rights of earlier contributors.

## Inherited code

| Component | Notice |
| --- | --- |
| Inochi2D code inherited through nijigenerate | Root LICENSE and [CONTRIBUTORS.md](CONTRIBUTORS.md) retain Inochi2D attribution. The inherited D sources were removed from the working tree in the Rust migration. |
| nijigenerate code | Root LICENSE and [CONTRIBUTORS.md](CONTRIBUTORS.md) retain upstream attribution. The D sources were removed likewise. |

## Optional Iki auto-rig

[Iki at 6f620623076b0cd351f7f1e128f42ab1fbcd23e2](https://github.com/zeikar/iki/tree/6f620623076b0cd351f7f1e128f42ab1fbcd23e2)
is copyright (c) 2026 Zeikar. The root and the editor 0.61.0, engine 0.17.2 and format 0.18.0 packages
share the [MIT license](tools/iki/LICENSE). Keep the complete notice alongside any copy of the bundle.
[setup.py](tools/iki/setup.py) pins the source files and their combined SHA-256, then bundles the TypeScript
with Bun without installing packages. No example artwork, corpus, third-party models or weights are included.
The optional macOS helper calls the system Vision framework. Apple supplies its models with the OS.

## Iki model interchange

The Rust reader, writer and playback code in `rust/src/iki/` follow
[Iki](https://github.com/zeikar/iki) v1. The curve, deformer and spring calculations
adapt the behavior of `@ikijs/engine` 0.17.2. The optional interoperability test
`tools/verify-iki.cjs` uses that engine, `@ikijs/format` 0.18.0 and
`@ikijs/editor` 0.61.0. These npm packages are development inputs. The Rust
binaries run independently of them. All three packages carry the following notice.

```text
MIT License

Copyright (c) 2026 Zeikar

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Bundled fonts

Notices were checked against the copyright and license records embedded in the
bundled font files.

| File | Copyright and license |
| --- | --- |
| `res/NotoSans-Regular.ttf` | Google LLC, 2015–2021. [SIL OFL 1.1](res/NotoSans-Regular-LICENSE). |
| `res/NotoSansCJK-Regular.ttc` | Adobe, 2014–2021. [SIL OFL 1.1](res/NotoSansCJK-Regular-LICENSE). |
| `res/OpenDyslexic.otf` | Abbie Gonzalez, 2019, with Reserved Font Name OpenDyslexic. [SIL OFL 1.1 and retained historical attribution](res/OpenDyslexic-LICENSE). |
| `res/MaterialSymbolsOutlined.ttf` | Google LLC, 2026. [Apache-2.0](res/MaterialSymbolsOutlined-LICENSE). |

From `res/`, the Rust editor embeds `NotoSans-Regular.ttf`, `NotoSansCJK-Regular.ttc` and
`OpenDyslexic.otf` (`rust/src/editor_ui.rs`; OpenDyslexic is used only when the `useOpenDyslexic`
setting is on). The Material Symbols file and its notice stay in `res/`; the Rust code does not load it.

eframe's `default_fonts` feature also compiles in egui's own default fonts, from the
`epaint_default_fonts` 0.33.3 crate. Their licence texts are copied verbatim from the crate into
[res/epaint_default_fonts-LICENSES.txt](res/epaint_default_fonts-LICENSES.txt):

| Font | Licence |
| --- | --- |
| Hack-Regular | MIT, Copyright 2018 Source Foundry Authors; derived from Bitstream Vera (Bitstream Vera License) and DejaVu (public domain). |
| Ubuntu-Light | Ubuntu Font Licence 1.0. |
| NotoEmoji-Regular | SIL OFL 1.1. |
| emoji-icon-font | MIT, Copyright 2014 John Slegers. |

Every distributed artifact (macOS bundle, Linux and Windows zips, MSI, Flatpak) ships `LICENSE`, the
two Noto licences, the OpenDyslexic licence, that egui font file, this document and the crate ledger below. `tools/copy-notices.sh`
defines the set; `build-aux/windows/wix/Product.wxs` lists the same files.

The Noto notices include the complete OFL text from the
[upstream Noto CJK license](https://github.com/notofonts/noto-cjk/blob/main/Sans/LICENSE).
OpenDyslexic's current OFL text is copied from the bundled font's metadata.
The earlier Bitstream Vera notice is retained as historical attribution.

## Artwork and branding

All current project artwork is self-authored and generated by
`tools/generate-project-artwork.py` (see [res/ARTWORK.md](res/ARTWORK.md)):
two offset quadrilateral planes joined by circular control points in a
dark-ink, warm-cream, vermilion, and cyan palette, plus a small bitmap
`SOUL2D` wordmark drawn from glyph data in the generator. This covers
`res/icon.png`, `res/logo*.png`, `res/ui/banner*.png`, `res/ui/grid.png`,
`res/ui/ui-ada.png`, `res/ui/ui-info.png`, `res/ui/ui-warning.png`,
`res/ui/ui-error.png`, `build-aux/osx/soul2d.iconset/`,
`build-aux/osx/dmgbg.png`, `build-aux/windows/soul2d.ico`, and the
WiX bitmaps under `build-aux/windows/wix/res/`. No prior project artwork
is reused in the generated files; they carry the project's BSD-2-Clause
terms.

Inherited artwork that previously occupied these paths was replaced on
2026-10-11 because its source-redistribution terms could not be
established. Historical attribution remains in
[CONTRIBUTORS.md](CONTRIBUTORS.md); those earlier works are not distributed
in this repository or its history. This repository does not claim rights over the
replaced third-party artwork or any trademark rights of upstream projects.

## External dependencies

Rust dependencies are listed in `rust/Cargo.toml` and resolved by
`rust/Cargo.lock`. The core uses base64, crc32fast, flate2, image, roxmltree,
serde, and serde_json; the optional `gui` feature adds eframe (egui, winit,
and OpenGL through glow) and rfd for the native file dialog. On Linux the GUI links against the system
libxkbcommon. The earlier D dependencies (i2d-imgui, psd-d, kra-d, the
nijilive-derived engine, SDL2, FreeType, OpenSSL) are no longer used.
`rust/src/psd.rs` and the binding evaluation in `rust/src/evaluation.rs` are
Rust ports derived from psd-d and the nijilive engine (BSD-2-Clause, Inochi2D
and nijigenerate copyright retained in the root `LICENSE`).

Each dependency keeps its own license. The root BSD license does not replace
those licenses. No binary distribution is currently supported.
The [Rust dependency ledger](doc/licenses/rust-dependencies.tsv) lists every
resolved non-workspace crate (name, version, declared license, repository and the
Linux, macOS or Windows graphs that include it) and ships in every artifact.
Regenerate it with `python3 tools/gen-third-party-crates.py` after `Cargo.lock` changes.
The same command writes [the crates' license texts](doc/licenses/rust-dependencies-licenses.txt):
every license, copying and notice file the crates ship, each distinct text once with the crates
that carry it. Crates that ship no such file are listed at its top with only their declared
license in the ledger. The earlier [macOS-only ledger](doc/licenses/rust-dependencies-macos.tsv) is kept
as the record cited by the license review.

### Studio RTMP publisher

Studio uses rml_rtmp 0.8.0 and its dependency rml_amf0 0.3.0 for RTMP and RTMPS on all platforms.
For RTMPS, rustls uses the aws-lc-rs provider and roots loaded by rustls-native-certs.
The Rust dependency ledger and license texts above cover these crates.
The two crates declare MIT and ship without a license file. Their respective upstream
revisions have the same [rml_rtmp license](https://github.com/KallDrexx/rust-media-libs/blob/a25df6bc35cdc33f21f7a35efc97e700dcc8fa17/LICENSE-MIT)
and [rml_amf0 license](https://github.com/KallDrexx/rust-media-libs/blob/bbc595788675ebd2b8a2c1f5f5220d55c309583f/LICENSE-MIT).

    MIT License

    Copyright (c) 2017 Matthew Shapiro

    Permission is hereby granted, free of charge, to any person obtaining a copy
    of this software and associated documentation files (the "Software"), to deal
    in the Software without restriction, including without limitation the rights
    to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
    copies of the Software, and to permit persons to whom the Software is
    furnished to do so, subject to the following conditions:

    The above copyright notice and this permission notice shall be included in all
    copies or substantial portions of the Software.

    THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
    IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
    FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
    AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
    LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
    OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
    SOFTWARE.

## External models and vendor software

Five `synthetic-depth-*.json` fixtures under
`rust/tests/fixtures/depthdraw/` are independent
local-contract records generated by
`tools/generate-synthetic-depth-fixtures.py` (see the fixture directory
README). The earlier external model/tool reference outputs at those
paths were retired to tombstones on 2026-10-11 pending rights clearance;
the tombstones contain no external data. Two pre-existing `local-*.json`
contract fixtures in the same directory are unchanged. The retired copies
are not part of this repository or its history. The synthetic
fixtures are a bounded replacement corpus, not a vendor-equivalence
claim and not a reproduction of the retired comparison coverage.

Live2D sample models, CMO3/CAN3 files, MOC3 files, PSD artwork, proprietary SDK
binaries, and vendor applications are not included as project-licensed inputs.
Verification tools expect separately acquired files in ignored local directories.

The [Live2D Free Material License Agreement](https://www.live2d.com/eula/live2d-free-material-license-agreement_en.html)
and each model's download-page conditions apply independently. Downloading a
sample for verification does not grant permission to publish its model, artwork,
or rendered outputs in this repository.
Section 4.1.7 also restricts combining output files with competing middleware.
Whether Soul2D verification falls within that restriction needs confirmation
before further use of those samples; keeping them outside Git does not resolve
the use conditions.
