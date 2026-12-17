use crate::codec::{BufReader, BufWriter, CodecError};
use crate::mappings;
use crate::nbt::{NbtTag, read_nameless, write_nameless};
use crate::state::Version;

/// Downgrades a 26.4 NBT text component in-place for `target` (1.21.4 .. 26.3).
pub fn downgrade_text_nbt(tag: &mut NbtTag, target: Version) {
    match tag {
        NbtTag::List(_, items) => {
            for item in items {
                downgrade_text_nbt(item, target);
            }
        }
        NbtTag::Compound(_) => downgrade_compound_text(tag, target),
        _ => {}
    }
}

fn downgrade_compound_text(tag: &mut NbtTag, target: Version) {
    if let Some(NbtTag::List(_, extra)) = tag.get_mut("extra") {
        for item in extra {
            downgrade_text_nbt(item, target);
        }
    }
    if let Some(NbtTag::List(_, with)) = tag.get_mut("with") {
        for item in with {
            downgrade_text_nbt(item, target);
        }
    }

    // 1.21.11 -> 1.21.9: atlas "minecraft:items" -> "minecraft:blocks" on object components
    if target <= Version::V1_21_9
        && tag
            .get_str("atlas")
            .is_some_and(|a| a == "minecraft:items" || a == "items")
    {
        tag.insert("atlas", NbtTag::String("minecraft:blocks".to_owned()));
    }

    // <= 1.21.7: object components (`sprite` / `player`) did not exist
    if target <= Version::V1_21_7
        && (tag.get("sprite").is_some()
            || tag.get("player").is_some()
            || tag
                .get_str("type")
                .is_some_and(|t| t == "object" || t == "minecraft:object"))
    {
        let fallback = tag
            .remove("fallback")
            .unwrap_or_else(|| NbtTag::String(String::new()));
        *tag = fallback;
        downgrade_text_nbt(tag, target);
        return;
    }

    // <= 1.21.5: drop click_event actions `show_dialog` and `custom`
    if target <= Version::V1_21_5
        && let Some(click) = tag.get("click_event")
        && click
            .get_str("action")
            .is_some_and(|a| a == "show_dialog" || a == "custom")
    {
        tag.remove("click_event");
    }

    // <= 1.21.4: major click_event -> clickEvent & hover_event -> hoverEvent changes
    if target <= Version::V1_21_4 {
        if let Some(mut click) = tag.remove("click_event") {
            let action = click.get_str("action").unwrap_or("").to_owned();
            let value = match action.as_str() {
                "open_url" => click.remove("url"),
                "open_file" => click.remove("path"),
                "run_command" | "suggest_command" => click.remove("command"),
                "change_page" => click.remove("page").map(|p| match p {
                    NbtTag::Int(n) => NbtTag::String(n.to_string()),
                    NbtTag::String(s) => NbtTag::String(s),
                    other => NbtTag::String(format!("{other:?}")),
                }),
                _ => click.remove("value"),
            };
            if let Some(v) = value {
                click.insert("value", v);
            }
            tag.insert("clickEvent", click);
        }

        if let Some(mut hover) = tag.remove("hover_event") {
            let action = hover.get_str("action").unwrap_or("").to_owned();
            match action.as_str() {
                "show_text" => {
                    if let Some(mut val) = hover.remove("value") {
                        downgrade_text_nbt(&mut val, target);
                        hover.insert("contents", val);
                    }
                    tag.insert("hoverEvent", hover);
                }
                "show_entity" => {
                    let mut contents = NbtTag::empty_compound();
                    if let Some(NbtTag::String(id)) = hover.remove("id") {
                        let mapped = mappings::remap_name("entities", &id, target)
                            .unwrap_or_else(|| "minecraft:pig".to_owned());
                        contents.insert("type", NbtTag::String(mapped));
                    }
                    if let Some(uuid) = hover.remove("uuid") {
                        contents.insert("id", uuid);
                    }
                    if let Some(mut name) = hover.remove("name") {
                        downgrade_text_nbt(&mut name, target);
                        contents.insert("name", name);
                    }
                    hover.insert("contents", contents);
                    tag.insert("hoverEvent", hover);
                }
                "show_item" => {
                    let mut contents = NbtTag::empty_compound();
                    if let Some(NbtTag::String(id)) = hover.remove("id") {
                        let mapped = mappings::remap_name("items", &id, target)
                            .unwrap_or_else(|| "minecraft:stone".to_owned());
                        contents.insert("id", NbtTag::String(mapped));
                    }
                    if let Some(count) = hover.remove("count") {
                        contents.insert("count", count);
                    }
                    hover.remove("components");
                    hover.insert("contents", contents);
                    tag.insert("hoverEvent", hover);
                }
                _ => {
                    tag.insert("hoverEvent", hover);
                }
            }
        }
    }
}

/// Reads a nameless NBT text component from `r`, downgrades if needed, and writes to `w`.
pub fn rewrite_text_component_wire(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
) -> Result<(), CodecError> {
    let mut tag = read_nameless(r)?;
    if let Some(ref mut inner) = tag
        && target <= Version::V1_21_9
    {
        downgrade_text_nbt(inner, target);
    }
    write_nameless(w, tag.as_ref());
    Ok(())
}
