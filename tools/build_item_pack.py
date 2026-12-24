#!/usr/bin/env python3
"""Build opt-in newer-item resource pack(s) for PumpkinVia (Java 1.21.4 - 26.3).

Extracts models, textures, equipment layers, and official item names for the 301 items
added between 1.21.5 and 26.4 from Mojang's official 26.4.1 (or 26.4) client JAR into
the isolated `pumpkinvia:` namespace, downgrading newer JSON syntax so older clients
(`1.21.4` through `26.3`) render every newer item cleanly without modifying vanilla assets.

No Mojang assets are stored in this repository or in plugin releases; operators run this
script locally or on their server to generate the `.zip` pack, host it on any HTTP(S) URL,
and enable `[resource_pack]` in `plugins/data/pumpkinvia/config.toml`.

Examples:
  # Universal pack working across 1.21.4 - 26.3 (downloads official 26.4.1 client JAR)
  python3 tools/build_item_pack.py --out pumpkinvia-items.zip

  # Reuse an already-downloaded client JAR
  python3 tools/build_item_pack.py --jar ~/.minecraft/versions/26.4.1/26.4.1.jar --out pumpkinvia-items.zip

  # Generate minimal per-version packs (1.21.4 .. 26.3)
  python3 tools/build_item_pack.py --per-version --out-dir packs/

  # Generate and immediately serve locally for testing
  python3 tools/build_item_pack.py --out pumpkinvia-items.zip --serve 8080
"""

from __future__ import annotations

import argparse
import functools
import hashlib
import http.server
import io
import json
import os
import re
import socketserver
import sys
import tempfile
import urllib.request
import zipfile
from dataclasses import dataclass

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
NEWER_ITEMS_RS = os.path.join(ROOT, "crates/pumpkinvia-core/src/generated/newer_items.rs")
MANIFEST_URL = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json"
NS = "pumpkinvia"

# Client versions that may receive newer-item packs (1.21.4 .. 26.3), paired with
# their index in PumpkinVia's `Version` enum, protocol number, and resource pack format.
TARGET_VERSIONS = [
    ("1.21.4", 0, 769, 46),
    ("1.21.5", 1, 770, 55),
    ("1.21.6", 2, 771, 63),
    ("1.21.7", 3, 772, 64),
    ("1.21.9", 4, 773, 69),
    ("1.21.11", 5, 774, 75),
    ("26.1", 6, 775, 84),
    ("26.2", 7, 776, 88),
    ("26.3", 8, 777, 97),
]

# Universal vanilla parent models present since 1.21.4 that do not need copying.
VANILLA_BUILTIN_PARENTS = {
    "builtin/generated",
    "builtin/entity",
    "item/generated",
    "item/handheld",
    "item/handheld_rod",
}


@dataclass(frozen=True)
class NewerItem:
    id_26_4: int
    first_version_idx: int
    name: str
    worn: tuple[int, str] | None


def load_newer_items(rs_path: str = NEWER_ITEMS_RS) -> list[NewerItem]:
    text = open(rs_path, encoding="utf-8").read()
    pattern = re.compile(
        r'NewerItemInfo\s*\{\s*id_26_4:\s*(\d+),\s*first_version_idx:\s*(\d+),\s*'
        r'name:\s*"([^"]+)",\s*worn:\s*(None|Some\(\((\d+),\s*"([^"]+)"\)\))\s*\}'
    )
    items: list[NewerItem] = []
    for m in pattern.finditer(text):
        worn = (int(m.group(5)), m.group(6)) if m.group(5) is not None else None
        items.append(NewerItem(int(m.group(1)), int(m.group(2)), m.group(3), worn))
    if not items:
        raise RuntimeError(f"failed to parse NewerItemInfo entries from {rs_path}")
    return items


def bare(rl: str) -> str:
    return rl.removeprefix("minecraft:")


def fetch_mojang_client_jar(mc_version: str, dest_path: str) -> None:
    print(f"Fetching Mojang version manifest for {mc_version}...", file=sys.stderr)
    with urllib.request.urlopen(MANIFEST_URL) as resp:
        manifest = json.loads(resp.read().decode("utf-8"))
    entry = next((v for v in manifest["versions"] if v["id"] == mc_version), None)
    if entry is None:
        raise RuntimeError(f"version {mc_version!r} not found in Mojang manifest")
    with urllib.request.urlopen(entry["url"]) as resp:
        vmeta = json.loads(resp.read().decode("utf-8"))
    jar_url = vmeta["downloads"]["client"]["url"]
    expected_sha1 = vmeta["downloads"]["client"].get("sha1", "")
    print(f"Downloading official Minecraft {mc_version} client JAR...", file=sys.stderr)
    urllib.request.urlretrieve(jar_url, dest_path)
    if expected_sha1:
        actual = hashlib.sha1(open(dest_path, "rb").read()).hexdigest()
        if actual != expected_sha1:
            raise RuntimeError(f"SHA-1 mismatch for {mc_version} JAR: {actual} != {expected_sha1}")


def make_pack_mcmeta(target_format: int | None) -> dict:
    if target_format is None:
        # Universal pack compatible with 1.21.4 (format 46) through 26.3 (format 97).
        # Mojang's 1.21.9+ PackMetadataSection accepts pack_format + supported_formats
        # alongside min_format + max_format when min_format <= 64.
        return {
            "pack": {
                "pack_format": 46,
                "supported_formats": [46, 97],
                "min_format": 46,
                "max_format": 97,
                "description": "PumpkinVia newer item models (1.21.5 - 26.4)",
            }
        }
    if target_format > 64:
        return {
            "pack": {
                "min_format": target_format,
                "max_format": target_format,
                "description": f"PumpkinVia newer item models (pack format {target_format})",
            }
        }
    return {
        "pack": {
            "pack_format": target_format,
            "description": f"PumpkinVia newer item models (pack format {target_format})",
        }
    }


def chest_box_model(tex_ref: str) -> dict:
    """Self-contained 3D chest box model compatible with 1.21.4 - 26.3 (no CHEST_SHEET atlas)."""
    # Vanilla entity/chest/*.png is 64x64; UV coordinates in block-model 0..16 units (px / 4).
    return {
        "gui_light": "side",
        "textures": {"chest": tex_ref, "particle": tex_ref},
        "elements": [
            # Base box (14x10x14 centered)
            {
                "from": [1, 0, 1],
                "to": [15, 10, 15],
                "faces": {
                    "north": {"uv": [3.5, 8.25, 7.0, 10.75], "texture": "#chest"},
                    "east": {"uv": [0.0, 8.25, 3.5, 10.75], "texture": "#chest"},
                    "south": {"uv": [10.5, 8.25, 14.0, 10.75], "texture": "#chest"},
                    "west": {"uv": [7.0, 8.25, 10.5, 10.75], "texture": "#chest"},
                    "up": {"uv": [3.5, 4.75, 7.0, 8.25], "texture": "#chest"},
                    "down": {"uv": [7.0, 4.75, 10.5, 8.25], "texture": "#chest"},
                },
            },
            # Lid (14x5x14)
            {
                "from": [1, 9, 1],
                "to": [15, 14, 15],
                "faces": {
                    "north": {"uv": [3.5, 3.5, 7.0, 4.75], "texture": "#chest"},
                    "east": {"uv": [0.0, 3.5, 3.5, 4.75], "texture": "#chest"},
                    "south": {"uv": [10.5, 3.5, 14.0, 4.75], "texture": "#chest"},
                    "west": {"uv": [7.0, 3.5, 10.5, 4.75], "texture": "#chest"},
                    "up": {"uv": [3.5, 0.0, 7.0, 3.5], "texture": "#chest"},
                    "down": {"uv": [7.0, 0.0, 10.5, 3.5], "texture": "#chest"},
                },
            },
            # Latch
            {
                "from": [7, 7, 0],
                "to": [9, 11, 1],
                "faces": {
                    "north": {"uv": [0.25, 0.25, 0.75, 1.25], "texture": "#chest"},
                    "east": {"uv": [0.0, 0.25, 0.25, 1.25], "texture": "#chest"},
                    "south": {"uv": [1.0, 0.25, 1.5, 1.25], "texture": "#chest"},
                    "west": {"uv": [0.75, 0.25, 1.0, 1.25], "texture": "#chest"},
                    "up": {"uv": [0.25, 0.0, 0.75, 0.25], "texture": "#chest"},
                    "down": {"uv": [0.75, 0.0, 1.25, 0.25], "texture": "#chest"},
                },
            },
        ],
        "display": {
            "gui": {"rotation": [30, 45, 0], "translation": [0, 0, 0], "scale": [0.625, 0.625, 0.625]},
            "ground": {"rotation": [0, 0, 0], "translation": [0, 3, 0], "scale": [0.25, 0.25, 0.25]},
            "fixed": {"rotation": [0, 180, 0], "translation": [0, 0, 0], "scale": [0.5, 0.5, 0.5]},
            "thirdperson_righthand": {"rotation": [75, 315, 0], "translation": [0, 2.5, 0], "scale": [0.375, 0.375, 0.375]},
            "firstperson_righthand": {"rotation": [0, 315, 0], "translation": [0, 0, 0], "scale": [0.4, 0.4, 0.4]},
        },
    }


def copper_golem_statue_box_model(tex_ref: str) -> dict:
    """Self-contained 3D miniature statue model using the official copper_golem texture sheet."""
    # Copper golem entity texture is 64x64; UV coords in 0..16 units (px / 4).
    return {
        "gui_light": "side",
        "textures": {"golem": tex_ref, "particle": tex_ref},
        "elements": [
            # Legs
            {
                "from": [4.5, 0, 6],
                "to": [7.5, 4, 10],
                "faces": {s: {"uv": [0.0, 7.75, 1.0, 9.0], "texture": "#golem"} for s in ("north", "east", "south", "west", "up", "down")},
            },
            {
                "from": [8.5, 0, 6],
                "to": [11.5, 4, 10],
                "faces": {s: {"uv": [0.0, 7.75, 1.0, 9.0], "texture": "#golem"} for s in ("north", "east", "south", "west", "up", "down")},
            },
            # Body
            {
                "from": [4.5, 4, 5.5],
                "to": [11.5, 9, 10.5],
                "faces": {s: {"uv": [1.5, 5.5, 3.25, 7.0], "texture": "#golem"} for s in ("north", "east", "south", "west", "up", "down")},
            },
            # Head
            {
                "from": [4, 9, 4.5],
                "to": [12, 14, 11.5],
                "faces": {
                    "north": {"uv": [2.0, 2.0, 4.0, 3.25], "texture": "#golem"},
                    "east": {"uv": [0.0, 2.0, 2.0, 3.25], "texture": "#golem"},
                    "south": {"uv": [6.0, 2.0, 8.0, 3.25], "texture": "#golem"},
                    "west": {"uv": [4.0, 2.0, 6.0, 3.25], "texture": "#golem"},
                    "up": {"uv": [2.0, 0.0, 4.0, 2.0], "texture": "#golem"},
                    "down": {"uv": [4.0, 0.0, 6.0, 2.0], "texture": "#golem"},
                },
            },
            # Lightning rod antenna
            {
                "from": [7.5, 14, 7.5],
                "to": [8.5, 16, 8.5],
                "faces": {s: {"uv": [9.5, 0.5, 10.0, 1.25], "texture": "#golem"} for s in ("north", "east", "south", "west", "up", "down")},
            },
            # Arms
            {
                "from": [2.5, 3.5, 6.5],
                "to": [4.5, 9, 9.5],
                "faces": {s: {"uv": [9.25, 4.75, 10.0, 6.5], "texture": "#golem"} for s in ("north", "east", "south", "west", "up", "down")},
            },
            {
                "from": [11.5, 3.5, 6.5],
                "to": [13.5, 9, 9.5],
                "faces": {s: {"uv": [9.25, 4.75, 10.0, 6.5], "texture": "#golem"} for s in ("north", "east", "south", "west", "up", "down")},
            },
        ],
        "display": {
            "gui": {"rotation": [30, 135, 0], "translation": [0, 0, 0], "scale": [0.625, 0.625, 0.625]},
            "ground": {"rotation": [0, 0, 0], "translation": [0, 3, 0], "scale": [0.35, 0.35, 0.35]},
            "fixed": {"rotation": [0, 0, 0], "translation": [0, 0, 0], "scale": [0.5, 0.5, 0.5]},
            "thirdperson_righthand": {"rotation": [75, 45, 0], "translation": [0, 2.5, 0], "scale": [0.375, 0.375, 0.375]},
            "firstperson_righthand": {"rotation": [0, 45, 0], "translation": [0, 0, 0], "scale": [0.4, 0.4, 0.4]},
        },
    }


def straw_bed_box_model(tex_ref: str) -> dict:
    """Self-contained 3D straw bed item model without 26.1+ composite `transformation`."""
    return {
        "gui_light": "side",
        "textures": {"bed": tex_ref, "particle": tex_ref},
        "elements": [
            {
                "from": [0, 0, 0],
                "to": [16, 4.5, 16],
                "faces": {
                    "up": {"uv": [0.0, 0.0, 4.0, 8.0], "texture": "#bed"},
                    "down": {"uv": [4.0, 0.0, 8.0, 8.0], "texture": "#bed"},
                    "north": {"uv": [0.0, 8.0, 4.0, 9.25], "texture": "#bed"},
                    "south": {"uv": [4.0, 8.0, 8.0, 9.25], "texture": "#bed"},
                    "east": {"uv": [8.0, 0.0, 9.25, 8.0], "texture": "#bed"},
                    "west": {"uv": [9.25, 0.0, 10.5, 8.0], "texture": "#bed"},
                },
            }
        ],
        "display": {
            "gui": {"rotation": [30, 160, 0], "translation": [0, 2, 0], "scale": [0.55, 0.55, 0.55]},
            "ground": {"rotation": [0, 0, 0], "translation": [0, 2, 0], "scale": [0.25, 0.25, 0.25]},
            "fixed": {"rotation": [270, 0, 0], "translation": [0, 2, -2], "scale": [0.5, 0.5, 0.5]},
            "thirdperson_righthand": {"rotation": [30, 160, 0], "translation": [0, 2.5, -1], "scale": [0.35, 0.35, 0.35]},
            "firstperson_righthand": {"rotation": [30, 160, 0], "translation": [0, 2.5, 0], "scale": [0.4, 0.4, 0.4]},
        },
    }


class PackBuilder:
    def __init__(self, jar: zipfile.ZipFile, target_protocol: int, target_format: int | None):
        self.jar = jar
        self.jar_names = set(jar.namelist())
        self.target_protocol = target_protocol
        self.target_format = target_format
        self.files: dict[str, bytes] = {}
        self.visited_models: set[str] = set()
        self.visited_textures: set[str] = set()
        self.visited_equipment: set[str] = set()

    def put_bytes(self, path: str, data: bytes) -> None:
        self.files[path] = data

    def put_json(self, path: str, obj: dict) -> None:
        self.files[path] = json.dumps(obj, separators=(",", ":"), sort_keys=True).encode("utf-8")

    def copy_texture(self, raw_ref: str) -> str:
        """Copies a texture PNG (+ optional .mcmeta) into `pumpkinvia:` namespace when present."""
        if raw_ref.startswith("#"):
            return raw_ref
        rel = bare(raw_ref)
        if self.target_protocol < 773 and rel.endswith("_copper_darker"):
            rel = rel.removesuffix("_darker")
        # Armor trim palettes are stitched dynamically by vanilla's blocks.json atlas.
        if rel.startswith("trims/"):
            return f"minecraft:{rel}"

        src_png = f"assets/minecraft/textures/{rel}.png"
        if src_png not in self.jar_names:
            return f"minecraft:{rel}"

        if rel not in self.visited_textures:
            self.visited_textures.add(rel)
            self.put_bytes(f"assets/{NS}/textures/{rel}.png", self.jar.read(src_png))
            mcmeta = f"{src_png}.mcmeta"
            if mcmeta in self.jar_names:
                self.put_bytes(f"assets/{NS}/textures/{rel}.png.mcmeta", self.jar.read(mcmeta))
        return f"{NS}:{rel}"

    def copy_entity_texture_as_item(self, src_tex_path: str, out_rel: str) -> str:
        """Copies an entity texture PNG into `assets/pumpkinvia/textures/item/<out_rel>.png`."""
        rel = f"item/{out_rel}"
        if rel not in self.visited_textures and src_tex_path in self.jar_names:
            self.visited_textures.add(rel)
            self.put_bytes(f"assets/{NS}/textures/{rel}.png", self.jar.read(src_tex_path))
            mcmeta = f"{src_tex_path}.mcmeta"
            if mcmeta in self.jar_names:
                self.put_bytes(f"assets/{NS}/textures/{rel}.png.mcmeta", self.jar.read(mcmeta))
        return f"{NS}:{rel}"

    def copy_model(self, raw_model_ref: str) -> str:
        """Transitively copies and downgrades a model JSON into `assets/pumpkinvia/models/`."""
        rel = bare(raw_model_ref)
        if rel in VANILLA_BUILTIN_PARENTS:
            return f"minecraft:{rel}"

        src = f"assets/minecraft/models/{rel}.json"
        if src not in self.jar_names:
            return f"minecraft:{rel}"

        if rel in self.visited_models:
            return f"{NS}:{rel}"
        self.visited_models.add(rel)

        doc = json.loads(self.jar.read(src).decode("utf-8"))
        if "parent" in doc and isinstance(doc["parent"], str):
            doc["parent"] = self.copy_model(doc["parent"])

        if "textures" in doc and isinstance(doc["textures"], dict):
            new_tex = {}
            for k, v in doc["textures"].items():
                if isinstance(v, dict) and "sprite" in v:
                    # 26.1+ sprite object -> plain string for <= 1.21.11 / universal
                    tex_str = v["sprite"]
                elif isinstance(v, str):
                    tex_str = v
                else:
                    new_tex[k] = v
                    continue
                new_tex[k] = self.copy_texture(tex_str)
            doc["textures"] = new_tex

        if "elements" in doc and isinstance(doc["elements"], list):
            for el in doc["elements"]:
                if isinstance(el, dict) and "shade_direction_override" in el:
                    if self.target_protocol < 777:
                        el.pop("shade_direction_override", None)
                        el["shade"] = False

        if "display" in doc and isinstance(doc["display"], dict) and self.target_protocol < 773:
            doc["display"].pop("on_shelf", None)

        self.put_json(f"assets/{NS}/models/{rel}.json", doc)
        return f"{NS}:{rel}"

    def copy_equipment(self, asset: str) -> None:
        """Copies worn armor equipment definition & textures into `assets/pumpkinvia/`."""
        if asset in self.visited_equipment:
            return
        self.visited_equipment.add(asset)
        src = f"assets/minecraft/equipment/{asset}.json"
        if src not in self.jar_names:
            return
        doc = json.loads(self.jar.read(src).decode("utf-8"))
        layers = doc.get("layers", {})
        if isinstance(layers, dict):
            for layer_name, entries in layers.items():
                if not isinstance(entries, list):
                    continue
                for entry in entries:
                    if not isinstance(entry, dict) or "texture" not in entry:
                        continue
                    tex_rel = bare(entry["texture"])
                    tex_src = f"assets/minecraft/textures/entity/equipment/{layer_name}/{tex_rel}.png"
                    if tex_src in self.jar_names:
                        tex_dst = f"assets/{NS}/textures/entity/equipment/{layer_name}/{tex_rel}.png"
                        self.put_bytes(tex_dst, self.jar.read(tex_src))
                        entry["texture"] = f"{NS}:{tex_rel}"
        self.put_json(f"assets/{NS}/equipment/{asset}.json", doc)

    def downgrade_item_model_node(self, item_name: str, node: dict) -> dict:
        mtype = bare(str(node.get("type", "")))
        if mtype == "model":
            out = {"type": "minecraft:model", "model": self.copy_model(node["model"])}
            if "tints" in node:
                out["tints"] = node["tints"]
            return out

        if mtype == "select":
            prop = bare(str(node.get("property", "")))
            cases_out = []
            for case in node.get("cases", []):
                when = case.get("when")
                if prop == "display_context" and self.target_protocol < 773:
                    if isinstance(when, list):
                        filtered = [w for w in when if w != "on_shelf"]
                        if not filtered:
                            continue
                        when = filtered
                    elif when == "on_shelf":
                        continue
                cases_out.append({
                    "when": when,
                    "model": self.downgrade_item_model_node(item_name, case["model"]),
                })
            out = {
                "type": "minecraft:select",
                "property": node["property"],
                "cases": cases_out,
            }
            if "block_state_property" in node:
                out["block_state_property"] = node["block_state_property"]
            if "fallback" in node:
                out["fallback"] = self.downgrade_item_model_node(item_name, node["fallback"])
            return out

        if mtype == "composite":
            if item_name == "straw_bed" and self.target_protocol < 775:
                tex = self.copy_texture("minecraft:block/straw_bed")
                model_path = f"item/{item_name}_compat"
                self.put_json(f"assets/{NS}/models/{model_path}.json", straw_bed_box_model(tex))
                return {"type": "minecraft:model", "model": f"{NS}:{model_path}"}
            return {
                "type": "minecraft:composite",
                "models": [self.downgrade_item_model_node(item_name, sub) for sub in node.get("models", [])],
            }

        if mtype == "special":
            special = node.get("model", {})
            stype = bare(str(special.get("type", "")))
            if stype == "chest":
                tex_name = bare(str(special.get("texture", "copper")))
                src_tex = f"assets/minecraft/textures/entity/chest/{tex_name}.png"
                tex_ref = self.copy_entity_texture_as_item(src_tex, f"chest_{tex_name}")
                model_path = f"item/chest_{tex_name}_compat"
                self.put_json(f"assets/{NS}/models/{model_path}.json", chest_box_model(tex_ref))
                return {"type": "minecraft:model", "model": f"{NS}:{model_path}"}

            if stype == "copper_golem_statue":
                raw_tex = bare(str(special.get("texture", "textures/entity/copper_golem/copper_golem.png")))
                src_tex = f"assets/minecraft/{raw_tex}"
                stem = os.path.splitext(os.path.basename(raw_tex))[0]
                tex_ref = self.copy_entity_texture_as_item(src_tex, f"statue_{stem}")
                model_path = f"item/statue_{stem}_compat"
                self.put_json(
                    f"assets/{NS}/models/{model_path}.json",
                    copper_golem_statue_box_model(tex_ref),
                )
                return {"type": "minecraft:model", "model": f"{NS}:{model_path}"}

            # Generic fallback for any other special model: keep base model
            if "base" in node:
                return {"type": "minecraft:model", "model": self.copy_model(node["base"])}

        if mtype == "condition":
            out = dict(node)
            out["on_true"] = self.downgrade_item_model_node(item_name, node["on_true"])
            out["on_false"] = self.downgrade_item_model_node(item_name, node["on_false"])
            return out

        if mtype == "range_dispatch":
            out = dict(node)
            out["entries"] = [
                {**e, "model": self.downgrade_item_model_node(item_name, e["model"])}
                for e in node.get("entries", [])
            ]
            if "fallback" in node:
                out["fallback"] = self.downgrade_item_model_node(item_name, node["fallback"])
            return out

        return node

    def build(self, items: list[NewerItem]) -> bytes:
        self.put_json("pack.mcmeta", make_pack_mcmeta(self.target_format))

        en_us_src: dict[str, str] = {}
        lang_path = "assets/minecraft/lang/en_us.json"
        if lang_path in self.jar_names:
            en_us_src = json.loads(self.jar.read(lang_path).decode("utf-8"))
        lang_out: dict[str, str] = {}

        for item in items:
            def_path = f"assets/minecraft/items/{item.name}.json"
            if def_path not in self.jar_names:
                continue
            doc = json.loads(self.jar.read(def_path).decode("utf-8"))
            new_doc: dict = {
                "model": self.downgrade_item_model_node(item.name, doc["model"]),
            }
            if self.target_protocol >= 774 and "swap_animation_scale" in doc:
                new_doc["swap_animation_scale"] = doc["swap_animation_scale"]
            self.put_json(f"assets/{NS}/items/{item.name}.json", new_doc)

            if item.worn is not None:
                self.copy_equipment(item.worn[1])

            official_name = (
                en_us_src.get(f"item.minecraft.{item.name}")
                or en_us_src.get(f"block.minecraft.{item.name}")
            )
            if official_name:
                lang_out[f"{NS}.item.{item.name}"] = official_name

        if lang_out:
            self.put_json(f"assets/{NS}/lang/en_us.json", lang_out)

        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as out_zip:
            for path in sorted(self.files):
                zi = zipfile.ZipInfo(path, date_time=(2026, 1, 1, 0, 0, 0))
                zi.compress_type = zipfile.ZIP_DEFLATED
                out_zip.writestr(zi, self.files[path])
        return buf.getvalue()


def run_self_test() -> int:
    """Runs an offline synthetic-JAR self-test verifying all pack downgrade paths."""
    all_items = load_newer_items()
    assert len(all_items) == 301, f"expected 301 newer items, got {len(all_items)}"

    jar_buf = io.BytesIO()
    with zipfile.ZipFile(jar_buf, "w") as zf:
        # 1) wooden_spear: display_context with on_shelf + swap_animation_scale + parent model
        zf.writestr(
            "assets/minecraft/items/wooden_spear.json",
            json.dumps({
                "swap_animation_scale": 1.95,
                "model": {
                    "type": "minecraft:select",
                    "property": "minecraft:display_context",
                    "cases": [
                        {
                            "when": ["gui", "ground", "fixed", "on_shelf"],
                            "model": {"type": "minecraft:model", "model": "minecraft:item/wooden_spear"},
                        }
                    ],
                    "fallback": {"type": "minecraft:model", "model": "minecraft:item/wooden_spear_in_hand"},
                },
            }),
        )
        zf.writestr(
            "assets/minecraft/models/item/wooden_spear.json",
            json.dumps({
                "parent": "minecraft:item/generated",
                "textures": {"layer0": {"sprite": "minecraft:item/wooden_spear", "force_translucent": True}},
            }),
        )
        zf.writestr(
            "assets/minecraft/models/item/wooden_spear_in_hand.json",
            json.dumps({
                "parent": "minecraft:item/spear_in_hand",
                "textures": {"layer0": "minecraft:item/wooden_spear_in_hand"},
            }),
        )
        zf.writestr(
            "assets/minecraft/models/item/spear_in_hand.json",
            json.dumps({
                "elements": [{"from": [0, 0, 0], "to": [16, 16, 16], "shade_direction_override": "up"}],
                "display": {"on_shelf": {"scale": [1, 1, 1]}},
            }),
        )
        zf.writestr("assets/minecraft/textures/item/wooden_spear.png", b"\x89PNG\r\n\x1a\nfake1")
        zf.writestr("assets/minecraft/textures/item/wooden_spear.png.mcmeta", b'{"animation":{}}')
        zf.writestr("assets/minecraft/textures/item/wooden_spear_in_hand.png", b"\x89PNG\r\n\x1a\nfake2")

        # 2) copper_chest: special minecraft:chest
        zf.writestr(
            "assets/minecraft/items/copper_chest.json",
            json.dumps({
                "model": {
                    "type": "minecraft:special",
                    "base": "minecraft:item/copper_chest",
                    "model": {"type": "minecraft:chest", "texture": "minecraft:copper"},
                }
            }),
        )
        zf.writestr("assets/minecraft/textures/entity/chest/copper.png", b"\x89PNG\r\n\x1a\nchest")

        # 3) copper_golem_statue: special minecraft:copper_golem_statue
        zf.writestr(
            "assets/minecraft/items/copper_golem_statue.json",
            json.dumps({
                "model": {
                    "type": "minecraft:special",
                    "base": "minecraft:item/template_copper_golem_statue",
                    "model": {
                        "type": "minecraft:copper_golem_statue",
                        "pose": "standing",
                        "texture": "minecraft:textures/entity/copper_golem/copper_golem.png",
                    },
                }
            }),
        )
        zf.writestr("assets/minecraft/textures/entity/copper_golem/copper_golem.png", b"\x89PNG\r\n\x1a\ngolem")

        # 4) straw_bed: composite with 26.1+ transformation
        zf.writestr(
            "assets/minecraft/items/straw_bed.json",
            json.dumps({
                "model": {
                    "type": "minecraft:composite",
                    "models": [
                        {"type": "minecraft:model", "model": "minecraft:block/straw_bed_head", "transformation": {"scale": [1, 1, 1]}}
                    ],
                }
            }),
        )
        zf.writestr("assets/minecraft/textures/block/straw_bed.png", b"\x89PNG\r\n\x1a\nbed")

        # 5) copper_helmet: trim with _copper_darker + worn equipment layer
        zf.writestr(
            "assets/minecraft/items/copper_helmet.json",
            json.dumps({
                "model": {
                    "type": "minecraft:select",
                    "property": "minecraft:trim_material",
                    "cases": [
                        {"when": "minecraft:copper", "model": {"type": "minecraft:model", "model": "minecraft:item/copper_helmet_copper_trim"}}
                    ],
                    "fallback": {"type": "minecraft:model", "model": "minecraft:item/copper_helmet"},
                }
            }),
        )
        zf.writestr(
            "assets/minecraft/models/item/copper_helmet.json",
            json.dumps({"parent": "minecraft:item/generated", "textures": {"layer0": "minecraft:item/copper_helmet"}}),
        )
        zf.writestr(
            "assets/minecraft/models/item/copper_helmet_copper_trim.json",
            json.dumps({
                "parent": "minecraft:item/generated",
                "textures": {
                    "layer0": "minecraft:item/copper_helmet",
                    "layer1": "minecraft:trims/items/helmet_trim_copper_darker",
                },
            }),
        )
        zf.writestr("assets/minecraft/textures/item/copper_helmet.png", b"\x89PNG\r\n\x1a\nhelm")
        zf.writestr(
            "assets/minecraft/equipment/copper.json",
            json.dumps({"layers": {"humanoid": [{"texture": "minecraft:copper"}]}}),
        )
        zf.writestr("assets/minecraft/textures/entity/equipment/humanoid/copper.png", b"\x89PNG\r\n\x1a\narmor")

        # 6) lang/en_us.json
        zf.writestr(
            "assets/minecraft/lang/en_us.json",
            json.dumps({
                "item.minecraft.wooden_spear": "Wooden Spear",
                "block.minecraft.copper_chest": "Copper Chest",
                "item.minecraft.copper_helmet": "Copper Helmet",
            }),
        )

    jar_buf.seek(0)
    with zipfile.ZipFile(jar_buf, "r") as jar:
        universal = PackBuilder(jar, target_protocol=769, target_format=None).build(all_items)

    with zipfile.ZipFile(io.BytesIO(universal), "r") as out:
        names = set(out.namelist())
        mcmeta = json.loads(out.read("pack.mcmeta"))
        assert mcmeta["pack"]["pack_format"] == 46
        assert mcmeta["pack"]["min_format"] == 46 and mcmeta["pack"]["max_format"] == 97

        spear_def = json.loads(out.read("assets/pumpkinvia/items/wooden_spear.json"))
        assert "swap_animation_scale" not in spear_def
        assert "on_shelf" not in spear_def["model"]["cases"][0]["when"]
        spear_model = json.loads(out.read("assets/pumpkinvia/models/item/wooden_spear.json"))
        assert spear_model["textures"]["layer0"] == "pumpkinvia:item/wooden_spear"
        assert "assets/pumpkinvia/textures/item/wooden_spear.png.mcmeta" in names
        parent_model = json.loads(out.read("assets/pumpkinvia/models/item/spear_in_hand.json"))
        assert "shade_direction_override" not in parent_model["elements"][0]
        assert parent_model["elements"][0]["shade"] is False
        assert "on_shelf" not in parent_model["display"]

        chest_def = json.loads(out.read("assets/pumpkinvia/items/copper_chest.json"))
        assert chest_def["model"]["type"] == "minecraft:model"
        assert "assets/pumpkinvia/textures/item/chest_copper.png" in names

        golem_def = json.loads(out.read("assets/pumpkinvia/items/copper_golem_statue.json"))
        assert golem_def["model"]["type"] == "minecraft:model"
        assert "assets/pumpkinvia/textures/item/statue_copper_golem.png" in names

        bed_def = json.loads(out.read("assets/pumpkinvia/items/straw_bed.json"))
        assert bed_def["model"]["type"] == "minecraft:model"

        trim_model = json.loads(out.read("assets/pumpkinvia/models/item/copper_helmet_copper_trim.json"))
        assert trim_model["textures"]["layer1"] == "minecraft:trims/items/helmet_trim_copper"
        eq = json.loads(out.read("assets/pumpkinvia/equipment/copper.json"))
        assert eq["layers"]["humanoid"][0]["texture"] == "pumpkinvia:copper"
        assert "assets/pumpkinvia/textures/entity/equipment/humanoid/copper.png" in names

        lang = json.loads(out.read("assets/pumpkinvia/lang/en_us.json"))
        assert lang["pumpkinvia.item.wooden_spear"] == "Wooden Spear"
        assert lang["pumpkinvia.item.copper_chest"] == "Copper Chest"

    print("build_item_pack self-test passed (universal pack + all compatibility rewrites verified).")
    return 0


def serve_directory(directory: str, bind: str, port: int) -> None:
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=directory)
    with socketserver.TCPServer((bind, port), handler) as httpd:
        print(f"Serving {directory} on http://{bind}:{port}/ (Ctrl+C to stop)", file=sys.stderr)
        try:
            httpd.serve_forever()
        except KeyboardInterrupt:
            pass


def main() -> int:
    parser = argparse.ArgumentParser(description="Build PumpkinVia newer-item resource pack(s).")
    parser.add_argument("--mc-version", default="26.4.1", help="Mojang client version to fetch (default: 26.4.1)")
    parser.add_argument("--jar", help="Path to an existing Minecraft 26.4/26.4.1 client JAR")
    parser.add_argument("--out", default="pumpkinvia-items.zip", help="Output .zip path (universal mode)")
    parser.add_argument("--per-version", action="store_true", help="Emit separate minimal packs per version (1.21.4..26.3)")
    parser.add_argument("--out-dir", default="packs", help="Output directory when --per-version is set")
    parser.add_argument("--serve", type=int, help="Optional HTTP port to serve the generated pack(s)")
    parser.add_argument("--bind", default="127.0.0.1", help="Bind address for --serve (default: 127.0.0.1)")
    parser.add_argument("--self-test", action="store_true", help="Run offline synthetic-JAR self-test and exit")
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    all_items = load_newer_items()

    with tempfile.TemporaryDirectory() as tmpdir:
        jar_path = args.jar
        if not jar_path:
            jar_path = os.path.join(tmpdir, f"{args.mc_version}.jar")
            fetch_mojang_client_jar(args.mc_version, jar_path)

        with zipfile.ZipFile(jar_path, "r") as jar:
            if args.per_version:
                os.makedirs(args.out_dir, exist_ok=True)
                print("[resource_pack]")
                print("enabled = true")
                print('url = ""')
                print('sha1 = ""')
                print("forced = false")
                print("inject_item_names = true")
                for label, vi, proto, pack_fmt in TARGET_VERSIONS:
                    subset = [it for it in all_items if vi < it.first_version_idx]
                    data = PackBuilder(jar, target_protocol=proto, target_format=pack_fmt).build(subset)
                    fname = f"pumpkinvia-items-{label}.zip"
                    out_path = os.path.join(args.out_dir, fname)
                    with open(out_path, "wb") as f:
                        f.write(data)
                    sha1 = hashlib.sha1(data).hexdigest()
                    print(f'\n[resource_pack.versions."{label}"]')
                    if args.serve:
                        print(f'url = "http://{args.bind}:{args.serve}/{fname}"')
                    else:
                        print(f'url = "https://your-host.example/{fname}"')
                    print(f'sha1 = "{sha1}"  # {len(subset)} items, {len(data)} bytes')
                serve_dir = os.path.abspath(args.out_dir)
            else:
                out_dir = os.path.dirname(os.path.abspath(args.out))
                os.makedirs(out_dir, exist_ok=True)
                data = PackBuilder(jar, target_protocol=769, target_format=None).build(all_items)
                with open(args.out, "wb") as f:
                    f.write(data)
                sha1 = hashlib.sha1(data).hexdigest()
                fname = os.path.basename(args.out)
                url_hint = (
                    f"http://{args.bind}:{args.serve}/{fname}"
                    if args.serve
                    else f"https://your-host.example/{fname}"
                )
                print(f"Wrote {args.out} ({len(all_items)} items, {len(data)} bytes, sha1={sha1})\n")
                print("# Paste into plugins/data/pumpkinvia/config.toml:")
                print("[resource_pack]")
                print("enabled = true")
                print(f'url = "{url_hint}"')
                print(f'sha1 = "{sha1}"')
                print("forced = false")
                print('prompt = "Download PumpkinVia item textures for newer Minecraft items?"')
                print("inject_item_names = true")
                serve_dir = out_dir

    if args.serve:
        serve_directory(serve_dir, args.bind, args.serve)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
