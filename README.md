# PumpkinVia

In-process Java Edition multiversion plugin for **Pumpkin 26.4** (protocol `778`), built against `pumpkin-plugin-api` (`0.3.0+26.4-26.70`).

> [!WARNING]
> **Beta Release:** PumpkinVia is currently in early **beta** and under active development. Protocol translation (`1.21.4`–`26.3` → Pumpkin `26.4`) may still contain bugs, chunk/rendering glitches, intermittent lag, or proxy/compatibility issues, and upstream Pumpkin `26.4` is also changing rapidly. **Back up your worlds and test thoroughly before using on a live server.**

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
| `26.4` | `778` | Native (zero translation overhead) |

`1.21`–`1.21.3` are intentionally excluded.

## Installation (WASM)

Download `pumpkinvia.wasm` from the latest **[GitHub Releases](https://github.com/iuaiti/pumpkinvia/releases)** page (or download the `pumpkinvia-wasm` artifact from the latest **GitHub Actions** run) and drop it into your Pumpkin server's `plugins/` directory:

- **WebAssembly component (`wasm32-wasip3`)**: `pumpkinvia.wasm` (sandboxed via Wasmtime, supports unload/reload).

## Known Upstream Pumpkin 26.4 Limitation (Encryption)

In Pumpkin `26.4` master, `PendingConnection::send_packet_now` and `handle_login_packet` always encode `CEncryptionRequest` and decode `SEncryptionResponse` using `CURRENT_MC_VERSION = V_26_4` (X25519 key exchange without RSA `verify_token`), even when `send_encryption_request` constructs an RSA request for `< 26.4`.

Until upstream Pumpkin fixes that login encryption mismatch, set `encryption = false` in Pumpkin's configuration when accepting `< 26.4` clients.

## Building & Testing

All formatting, lints, unit tests, and `wasm32-wasip3` builds are run on **GitHub Actions** via [`.github/workflows/ci.yml`](.github/workflows/ci.yml):

```bash
cargo fmt --all -- --check
cargo test -p pumpkinvia-core --all-targets
cargo clippy -p pumpkinvia-core --all-targets -- -D warnings
cargo clippy -p pumpkinvia --target wasm32-wasip3 -- -D warnings
cargo build --release -p pumpkinvia --target wasm32-wasip3
```

Regenerating tables from `.ref/ViaVersion`, `.ref/ViaBackwards`, and `.ref/Pumpkin`:

```bash
python3 tools/gen_tables.py
```

## License & Attribution

Licensed under **GPL-3.0-only** ([LICENSE](LICENSE)).

Packet schemas, registry mappings, tag rewrites, and protocol hop logic are derived from [ViaVersion](https://github.com/ViaVersion/ViaVersion) and [ViaBackwards](https://github.com/ViaVersion/ViaBackwards).
