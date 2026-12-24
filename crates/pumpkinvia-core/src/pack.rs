use std::collections::HashMap;

use crate::codec::BufWriter;
use crate::diag::PacketState;
use crate::generated::newer_items::{NEWER_ITEMS, NewerItemInfo};
use crate::generated::packets::{cb_config, cb_play};
use crate::mappings;
use crate::nbt::{NbtTag, write_nameless};
use crate::state::{ExtraPacket, Version};

/// Dedicated resource-pack namespace used by PumpkinVia for newer item models,
/// equipment layers, and translations so it never collides with vanilla or server packs.
pub const ITEM_PACK_NAMESPACE: &str = "pumpkinvia";

/// Default `plugins/data/pumpkinvia/config.toml` written on first load.
/// The newer-item resource pack feature is disabled by default.
pub const DEFAULT_CONFIG_TOML: &str = r#"# PumpkinVia configuration
#
# Opt-in newer-item resource pack delivery for older Java clients (1.21.4 - 26.3).
# Disabled by default: when enabled, older clients receive a resource pack containing
# item models/textures from 26.4 and PumpkinVia attaches `minecraft:item_model` (and
# optionally `minecraft:item_name` / worn `minecraft:equippable`) to newer items that
# do not exist natively on the client's version.
#
# Generate a pack from Mojang's official 26.4.1 client JAR with:
#   python3 tools/build_item_pack.py --out pumpkinvia-items.zip
# Host the resulting `.zip` on any HTTP(S) URL, set `url` and `sha1` below,
# then set `enabled = true`.

[resource_pack]
enabled = false
url = ""
sha1 = ""
forced = false
prompt = ""
inject_item_names = true

# Optional per-version overrides (take precedence over `url` / `sha1` above).
# `url` above also supports `{version}` (e.g. `1.21.11`) and `{protocol}` (e.g. `774`).
#
# [resource_pack.versions."1.21.4"]
# url = "https://example.com/pumpkinvia-items-1.21.4.zip"
# sha1 = ""
"#;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionPackOverride {
    pub url: String,
    pub sha1: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourcePackConfig {
    pub enabled: bool,
    pub url: String,
    pub sha1: String,
    pub forced: bool,
    pub prompt: String,
    pub inject_item_names: bool,
    pub versions: HashMap<Version, VersionPackOverride>,
}

impl Default for ResourcePackConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            sha1: String::new(),
            forced: false,
            prompt: String::new(),
            inject_item_names: true,
            versions: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedItemPack {
    pub uuid: [u8; 16],
    pub url: String,
    pub sha1: String,
    pub forced: bool,
    pub prompt: String,
    pub inject_item_names: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ItemPackOptions {
    pub inject_models: bool,
    pub inject_names: bool,
}

impl ItemPackOptions {
    pub const DISABLED: Self = Self {
        inject_models: false,
        inject_names: false,
    };
}

impl ResourcePackConfig {
    /// Parses a `config.toml` document for PumpkinVia's `[resource_pack]` section.
    pub fn from_toml(input: &str) -> Result<Self, String> {
        let mut cfg = Self::default();
        let mut section = Section::Root;

        for (line_idx, raw_line) in input.lines().enumerate() {
            let line_no = line_idx + 1;
            let line = strip_toml_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                let header = line[1..line.len() - 1].trim();
                section = parse_section_header(header)
                    .map_err(|e| format!("config.toml:{line_no}: {e}"))?;
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                return Err(format!("config.toml:{line_no}: expected `key = value`"));
            };
            let key = raw_key.trim();
            let val = raw_val.trim();

            match section {
                Section::Root => {
                    return Err(format!(
                        "config.toml:{line_no}: key `{key}` must be inside `[resource_pack]`"
                    ));
                }
                Section::ResourcePack => match key {
                    "enabled" => {
                        cfg.enabled = parse_toml_bool(val)
                            .map_err(|e| format!("config.toml:{line_no}: {e}"))?;
                    }
                    "url" => {
                        cfg.url = parse_toml_string(val)
                            .map_err(|e| format!("config.toml:{line_no}: {e}"))?;
                    }
                    "sha1" => {
                        cfg.sha1 = normalize_sha1(
                            &parse_toml_string(val)
                                .map_err(|e| format!("config.toml:{line_no}: {e}"))?,
                        )
                        .map_err(|e| format!("config.toml:{line_no}: {e}"))?;
                    }
                    "forced" => {
                        cfg.forced = parse_toml_bool(val)
                            .map_err(|e| format!("config.toml:{line_no}: {e}"))?;
                    }
                    "prompt" => {
                        cfg.prompt = parse_toml_string(val)
                            .map_err(|e| format!("config.toml:{line_no}: {e}"))?;
                    }
                    "inject_item_names" => {
                        cfg.inject_item_names = parse_toml_bool(val)
                            .map_err(|e| format!("config.toml:{line_no}: {e}"))?;
                    }
                    other => {
                        return Err(format!(
                            "config.toml:{line_no}: unknown key `{other}` in `[resource_pack]`"
                        ));
                    }
                },
                Section::VersionOverride(version) => {
                    let entry = cfg.versions.entry(version).or_default();
                    match key {
                        "url" => {
                            entry.url = parse_toml_string(val)
                                .map_err(|e| format!("config.toml:{line_no}: {e}"))?;
                        }
                        "sha1" => {
                            entry.sha1 = normalize_sha1(
                                &parse_toml_string(val)
                                    .map_err(|e| format!("config.toml:{line_no}: {e}"))?,
                            )
                            .map_err(|e| format!("config.toml:{line_no}: {e}"))?;
                        }
                        other => {
                            return Err(format!(
                                "config.toml:{line_no}: unknown key `{other}` in version override"
                            ));
                        }
                    }
                }
            }
        }

        Ok(cfg)
    }

    /// Resolves the item resource pack to push for `version`, or `None` if disabled,
    /// not needed (`version >= 26.4`), or no URL is configured.
    #[must_use]
    pub fn resolve_for(&self, version: Version) -> Option<ResolvedItemPack> {
        if !self.enabled || version >= Version::V26_4 {
            return None;
        }
        let (url, sha1) = if let Some(ov) = self.versions.get(&version)
            && !ov.url.trim().is_empty()
        {
            (ov.url.trim().to_owned(), ov.sha1.trim().to_owned())
        } else {
            let expanded = self
                .url
                .trim()
                .replace("{version}", version.as_str())
                .replace("{protocol}", &version.protocol().to_string());
            if expanded.is_empty() {
                return None;
            }
            (expanded, self.sha1.trim().to_owned())
        };

        let uuid = derive_pack_uuid(version, &url, &sha1);
        Some(ResolvedItemPack {
            uuid,
            url,
            sha1,
            forced: self.forced,
            prompt: self.prompt.clone(),
            inject_item_names: self.inject_item_names,
        })
    }
}

/// Derives a deterministic RFC 4122 UUID (version 5 / variant 1) for a PumpkinVia item pack.
#[must_use]
pub fn derive_pack_uuid(version: Version, url: &str, sha1: &str) -> [u8; 16] {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    let feed = |state: &mut u64, bytes: &[u8], prime: u64| {
        for &b in bytes {
            *state ^= u64::from(b);
            *state = state.wrapping_mul(prime);
        }
        *state ^= 0xff;
        *state = state.wrapping_mul(prime);
    };
    const P1: u64 = 0x0000_0100_0000_01b3;
    const P2: u64 = 0x9e37_79b9_7f4a_7c15;

    feed(&mut h1, b"pumpkinvia:item-pack", P1);
    feed(&mut h1, version.as_str().as_bytes(), P1);
    feed(&mut h1, url.as_bytes(), P1);
    feed(&mut h1, sha1.as_bytes(), P1);

    feed(&mut h2, sha1.as_bytes(), P2);
    feed(&mut h2, url.as_bytes(), P2);
    feed(&mut h2, &version.protocol().to_be_bytes(), P2);
    feed(&mut h2, b"pumpkinvia:item-pack-v1", P2);

    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&h1.to_be_bytes());
    bytes[8..].copy_from_slice(&h2.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x50; // UUID version 5
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    bytes
}

/// Builds a `RESOURCE_PACK_PUSH` packet in `target`'s protocol for Configuration or Play state.
#[must_use]
pub fn build_resource_pack_push_extra(
    target: Version,
    state: PacketState,
    pack: &ResolvedItemPack,
) -> Option<ExtraPacket> {
    let packet_id = match state {
        PacketState::Play => mappings::remap_cb_play(cb_play::RESOURCE_PACK_PUSH, target)?,
        PacketState::Config => mappings::remap_cb_config(cb_config::RESOURCE_PACK_PUSH, target)?,
        PacketState::Login => return None,
    };
    let mut w = BufWriter::with_capacity(32 + pack.url.len() + pack.sha1.len() + pack.prompt.len());
    w.write_bytes(&pack.uuid);
    w.write_string(&pack.url);
    w.write_string(&pack.sha1);
    w.write_bool(pack.forced);
    if pack.prompt.is_empty() {
        w.write_bool(false);
    } else {
        w.write_bool(true);
        let mut prompt_tag = NbtTag::empty_compound();
        prompt_tag.insert("text", NbtTag::String(pack.prompt.clone()));
        write_nameless(&mut w, Some(&prompt_tag));
    }
    Some(ExtraPacket {
        packet_id,
        payload: w.into_vec(),
    })
}

/// Returns `true` if a `ServerboundResourcePackPacket` status code indicates the client did not
/// apply the pack (`DECLINED`, `FAILED_DOWNLOAD`, `INVALID_URL`, `FAILED_RELOAD`, `DISCARDED`).
#[must_use]
pub const fn is_pack_declined_status(status: i32) -> bool {
    matches!(status, 1 | 2 | 5 | 6 | 7)
}

/// Returns metadata for a 26.4 item if it did not exist natively on `target` (`1.21.4`..`26.3`).
#[must_use]
pub fn lookup_missing_item(item_id_26_4: i32, target: Version) -> Option<&'static NewerItemInfo> {
    if target >= Version::V26_4 {
        return None;
    }
    let id = u16::try_from(item_id_26_4).ok()?;
    let idx = NEWER_ITEMS.binary_search_by_key(&id, |e| e.id_26_4).ok()?;
    let info = NEWER_ITEMS.get(idx)?;
    if (target.index() as u8) < info.first_version_idx {
        Some(info)
    } else {
        None
    }
}

/// Looks up a newer item by its bare 26.4 identifier (e.g. `"copper_sword"`).
#[must_use]
pub fn lookup_newer_item_by_name(name: &str) -> Option<&'static NewerItemInfo> {
    NEWER_ITEMS.iter().find(|e| e.name == name)
}

/// Formats a readable fallback English item name from its bare snake_case identifier.
#[must_use]
pub fn display_name_for_item(name: &str) -> String {
    if name.starts_with("music_disc_") {
        return "Music Disc".to_owned();
    }
    let mut out = String::with_capacity(name.len());
    for (idx, part) in name.split('_').enumerate() {
        if part.is_empty() {
            continue;
        }
        if idx > 0 {
            out.push(' ');
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            for up in first.to_uppercase() {
                out.push(up);
            }
            out.push_str(chars.as_str());
        }
    }
    out
}

fn parse_section_header(header: &str) -> Result<Section, String> {
    if header == "resource_pack" {
        return Ok(Section::ResourcePack);
    }
    if let Some(rest) = header.strip_prefix("resource_pack.versions.") {
        let ver_raw = unquote_key(rest.trim())?;
        let version = parse_version_key(&ver_raw)?;
        return Ok(Section::VersionOverride(version));
    }
    Err(format!("unknown section `[{header}]`"))
}

#[derive(Clone, Copy)]
enum Section {
    Root,
    ResourcePack,
    VersionOverride(Version),
}

fn parse_version_key(raw: &str) -> Result<Version, String> {
    if let Ok(proto) = raw.parse::<i32>()
        && let Some(v) = Version::from_protocol(proto)
    {
        return Ok(v);
    }
    match raw {
        "1.21.4" | "1_21_4" => Ok(Version::V1_21_4),
        "1.21.5" | "1_21_5" => Ok(Version::V1_21_5),
        "1.21.6" | "1_21_6" => Ok(Version::V1_21_6),
        "1.21.7" | "1.21.8" | "1_21_7" | "1_21_8" => Ok(Version::V1_21_7),
        "1.21.9" | "1.21.10" | "1_21_9" | "1_21_10" => Ok(Version::V1_21_9),
        "1.21.11" | "1_21_11" => Ok(Version::V1_21_11),
        "26.1" | "26_1" => Ok(Version::V26_1),
        "26.2" | "26_2" => Ok(Version::V26_2),
        "26.3" | "26_3" => Ok(Version::V26_3),
        "26.4" | "26_4" => Ok(Version::V26_4),
        _ => Err(format!("unknown version `{raw}` in section header")),
    }
}

fn unquote_key(raw: &str) -> Result<String, String> {
    if raw.starts_with('"') || raw.starts_with('\'') {
        parse_toml_string(raw)
    } else if !raw.is_empty() {
        Ok(raw.to_owned())
    } else {
        Err("empty version key".to_owned())
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '#' => return &line[..idx],
                _ => {}
            }
        }
    }
    line
}

fn parse_toml_bool(val: &str) -> Result<bool, String> {
    match val {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("expected boolean (`true` or `false`), got `{val}`")),
    }
}

fn parse_toml_string(val: &str) -> Result<String, String> {
    if let Some(inner) = val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return Ok(inner.to_owned());
    }
    let Some(inner) = val.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return Err(format!("expected quoted string, got `{val}`"));
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => return Err(format!("unsupported escape sequence `\\{other}`")),
            None => return Err("unterminated escape sequence in string".to_owned()),
        }
    }
    Ok(out)
}

fn normalize_sha1(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.len() != 40 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "invalid sha1 `{trimmed}` (expected empty string or 40 hex characters)"
        ));
    }
    Ok(trimmed.to_ascii_lowercase())
}
