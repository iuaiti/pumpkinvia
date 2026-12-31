# PumpkinVia

In-process Java Edition multiversion plugin for **Pumpkin 26.4.1** (protocol `779`), built against `pumpkin-plugin-api` (`0.3.1+26.4.1-26.70`, frozen `pumpkin:plugin@0.2.1` WIT ABI, git rev `cfe6444` until published on crates.io).

> [!WARNING]
> **Beta Release:** PumpkinVia is currently in early **beta** and under active development. Protocol translation (`1.21.4`–`26.4` → Pumpkin `26.4.1`) may still contain bugs, chunk/rendering glitches, intermittent lag, or proxy/compatibility issues, and upstream Pumpkin `26.4.1` is also changing rapidly. **Back up your worlds and test thoroughly before using on a live server.**

No external proxy is required: PumpkinVia registers older protocol versions directly with Pumpkin via `Context::register_java_versions` and translates Login, Configuration, and Play packets inside the server process.

## Supported Client Versions

| Minecraft Version | Protocol | Mode |
|---|---|---|
| `1.21.4` | `769` | Translated |
| `1.21.5` | `770` | Translated |
| `1.21.6` | `771` | Translated |
| `1.21.7` / `1.21.8` | `772` | Translated |
| `1.21.9` / `1.21.10` | `773` | Translated |
| `1.21.11` | `774` | Translated |
| `26.1` | `775` | Translated |
| `26.2` | `776` | Translated |
| `26.3` | `777` | Translated |
| `26.4` | `778` | Translated |
| `26.4.1` | `779` | Native (zero translation overhead) |

`1.21`–`1.21.3` are intentionally excluded.

## Installation (WASM)

Download `pumpkinvia.wasm` from the latest **[GitHub Releases](https://github.com/iuaiti/pumpkinvia/releases)** page (or download the `pumpkinvia-wasm` artifact from the latest **GitHub Actions** run) and drop it into your Pumpkin server's `plugins/` directory:

- **WebAssembly component (`wasm32-wasip3`)**: `pumpkinvia.wasm` (sandboxed via Wasmtime, supports unload/reload).

## Newer Item Preservation & Opt-In Resource Pack (`1.21.4` – `26.3`)

- **Always-on lossless item preservation:** When an older client (`1.21.4`–`26.3`) receives any newer item that does not exist in its version (such as `minecraft:sulfur` shown as `sandstone` on `1.21.11`, or any of the 301 items added in `1.21.5`–`26.4`), PumpkinVia automatically tags the stand-in item with a compact `PumpkinVia` entry in `minecraft:custom_data` (and a fallback `minecraft:item_name`, configurable via `inject_item_names`). This prevents stand-in items from stacking with unrelated vanilla items, preserves the real `26.4` item ID and incompatible/nested components across Creative mode (`SET_CREATIVE_MODE_SLOT`) and Survival/chest clicks (`CONTAINER_CLICK` via `HashOps` CRC-32C tracking), and strips all temporary metadata cleanly before reaching the server—so switching back to a newer version always shows the original item intact.
- **Opt-in resource pack (disabled by default):** When enabled, PumpkinVia offers a resource pack containing newer (`1.21.5`–`26.4`) item models, textures, worn armor equipment layers, and official item names to older clients (`1.21.4`–`26.3`), and attaches `minecraft:item_model` (plus worn `minecraft:equippable`) to downgraded items without touching native items or items with explicit custom models/names.

No Mojang assets are bundled in this repository or in plugin releases. To enable the optional resource pack:

1. Generate the resource pack `.zip` directly from Mojang's official `26.4.1` client JAR:
   ```bash
   # Single universal pack working across 1.21.4 - 26.3:
   python3 tools/build_item_pack.py --out pumpkinvia-items.zip

   # Or separate minimal packs per version:
   python3 tools/build_item_pack.py --per-version --out-dir packs/
   ```
2. Host the generated `.zip` on any HTTP(S) URL (or pass `--serve 8080` for local testing).
3. Edit `plugins/data/pumpkinvia/config.toml` (created automatically on first start; requires `fs.read.data` and `fs.write.data`):
   ```toml
   [resource_pack]
   enabled = true
   url = "https://your-host.example/pumpkinvia-items.zip"
   sha1 = "<40-char-sha1-from-script>"
   forced = false
   prompt = "Download PumpkinVia item textures for newer Minecraft items?"
   inject_item_names = true
   ```

## Version Compatibility & Encryption Notes

- Built against the frozen **`pumpkin:plugin@0.2.1`** WIT ABI (after Pumpkin PR `#5294` reverted the temporary `v-26-4-1` enum variant), so `v0.1.0-beta.3+` loads cleanly on current **Pumpkin `26.4.1`** servers (and avoids the `pumpkin:plugin/player@0.2.1` linker mismatch seen with `v0.1.0-beta.2` on post-`#5294` builds). For older **Pumpkin `26.4`** servers, use release `v0.1.0-beta.1`.
- Pumpkin `26.4.1` (`nightly` / PR #5079) now encodes RSA login requests and decodes responses using the `26.3` layout for `< 26.4` clients, and passes each client's own protocol version into the `26.4+` key exchange. Older Pumpkin `26.4` builds still require `encryption = false` when accepting `< 26.4` clients.

## Building & Testing

All formatting, lints, unit tests, ProtoDef wire-schema checks, and `wasm32-wasip3` builds are run on **GitHub Actions** via [`.github/workflows/ci.yml`](.github/workflows/ci.yml):

```bash
cargo fmt --all -- --check
cargo test -p pumpkinvia-core -p pumpkinvia-xlate --all-targets
cargo clippy -p pumpkinvia-core -p pumpkinvia-xlate --all-targets -- -D warnings
cargo clippy -p pumpkinvia --target wasm32-wasip3 -- -D warnings
cargo build --release -p pumpkinvia --target wasm32-wasip3
```

### Offline Packet Translator (`pumpkinvia-xlate`) & ProtoDef Schema Check

`crates/pumpkinvia-xlate` wraps the translation engine as a standalone CLI that reads uncompressed VarInt-framed Minecraft packets on `stdin`, emits translated frames on `stdout`, and reports structured JSON faults/diagnostics on `stderr`:

```bash
cargo build -p pumpkinvia-xlate
cd tools/schema-check && npm install && node suite.mjs
```

### Diagnostics

Per-connection diagnostics (`crates/pumpkinvia-core/src/diag.rs`) track packet counts, bounded fault tables, and routine drops with rate-limited live warnings (`ANNOUNCE_FAULTS = 3`) and a concise disconnect summary logged on `PlayerLeaveEvent`.

Regenerating tables from `.ref/ViaVersion`, `.ref/ViaBackwards`, and `.ref/Pumpkin`:

```bash
python3 tools/gen_tables.py
```

## License & Attribution

Licensed under **GPL-3.0-only** ([LICENSE](LICENSE)).

Packet schemas, registry mappings, tag rewrites, and protocol hop logic are derived from [ViaVersion](https://github.com/ViaVersion/ViaVersion) and [ViaBackwards](https://github.com/ViaVersion/ViaBackwards).
