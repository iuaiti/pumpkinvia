use crate::codec::{
    BufReader, BufWriter, CodecError, ceil_log2, convert_bitset_26_3_to_legacy, decode_block_pos,
    encode_block_pos,
};
use crate::generated::ids::{BED_STATE_MAX_26_4, BED_STATE_MIN_26_4, BLOCK_STATE_COUNTS};
use crate::generated::packets::cb_play;
use crate::mappings;
use crate::nbt::{NbtTag, nbt_to_text_json, read_nameless, write_nameless};
use crate::particles;
use crate::state::{ConnState, ExtraPacket, PacketAction, Version};
use crate::text;

const SIGN_BE_26_4: i32 = 7;
const HANGING_SIGN_BE_26_4: i32 = 8;
const DECORATED_POT_BE_26_4: i32 = 41;
const LEGACY_BED_BE_ID: i32 = 25;

#[inline]
const fn is_bed_26_4(state_id: i32) -> bool {
    state_id >= BED_STATE_MIN_26_4 && state_id <= BED_STATE_MAX_26_4
}

fn unpack_values(longs: &[i64], bits: u8, count: usize) -> Vec<i32> {
    let b = usize::from(bits);
    let per_long = 64 / b;
    let mask = if b >= 32 {
        u64::MAX >> (64 - b)
    } else {
        (1u64 << b) - 1
    };
    let mut out = Vec::with_capacity(count);
    for l in longs {
        let word = *l as u64;
        for j in 0..per_long {
            if out.len() == count {
                break;
            }
            let val = ((word >> (j * b)) & mask) as i32;
            out.push(val);
        }
    }
    while out.len() < count {
        out.push(0);
    }
    out
}

fn pack_values(values: &[i32], bits: u8) -> Vec<i64> {
    let b = usize::from(bits);
    let per_long = 64 / b;
    let mask = if b >= 32 {
        u64::MAX >> (64 - b)
    } else {
        (1u64 << b) - 1
    };
    let long_count = values.len().div_ceil(per_long);
    let mut out = Vec::with_capacity(long_count);
    for chunk in values.chunks(per_long) {
        let mut word = 0u64;
        for (j, &v) in chunk.iter().enumerate() {
            word |= ((v as u64) & mask) << (j * b);
        }
        out.push(word as i64);
    }
    out
}

enum DecodedPalette {
    Single(i32),
    Indexed(Vec<i32>), // unpacked 4096 values (already actual registry IDs)
}

fn read_paletted_container_26_4(
    r: &mut BufReader<'_>,
    entry_count: usize,
    highest_local_bits: u8,
    global_bits: u8,
) -> Result<(u8, DecodedPalette, Option<Vec<i32>>), CodecError> {
    let bpe = r.read_u8()?;
    if bpe == 0 {
        let val = r.read_varint()?;
        return Ok((0, DecodedPalette::Single(val), None));
    }
    if bpe <= highest_local_bits {
        let plen = r.read_varint_len("palette_len")?;
        let mut palette = Vec::with_capacity(plen.min(4096));
        for _ in 0..plen {
            palette.push(r.read_varint()?);
        }
        let per_long = 64 / usize::from(bpe);
        let long_count = entry_count.div_ceil(per_long);
        let mut longs = Vec::with_capacity(long_count);
        for _ in 0..long_count {
            longs.push(r.read_i64()?);
        }
        let indices = unpack_values(&longs, bpe, entry_count);
        let values = indices
            .into_iter()
            .map(|idx| palette.get(idx as usize).copied().unwrap_or(0))
            .collect();
        Ok((bpe, DecodedPalette::Indexed(values), Some(palette)))
    } else {
        let gb = global_bits.max(1);
        let per_long = 64 / usize::from(gb);
        let long_count = entry_count.div_ceil(per_long);
        let mut longs = Vec::with_capacity(long_count);
        for _ in 0..long_count {
            longs.push(r.read_i64()?);
        }
        let values = unpack_values(&longs, gb, entry_count);
        Ok((gb, DecodedPalette::Indexed(values), None))
    }
}

fn write_paletted_container_for_target(
    w: &mut BufWriter,
    values: &DecodedPalette,
    min_local_bits: u8,
    highest_local_bits: u8,
    global_bits: u8,
    with_long_len_prefix: bool,
) {
    match values {
        DecodedPalette::Single(val) => {
            w.write_u8(0);
            w.write_varint(*val);
            if with_long_len_prefix {
                w.write_varint(0);
            }
        }
        DecodedPalette::Indexed(vals) => {
            let mut palette: Vec<i32> = Vec::new();
            let mut indices = Vec::with_capacity(vals.len());
            let mut overflow = false;
            let max_local_entries = 1usize << usize::from(highest_local_bits);
            for &v in vals {
                if let Some(pos) = palette.iter().position(|&p| p == v) {
                    indices.push(pos as i32);
                } else {
                    if palette.len() >= max_local_entries {
                        overflow = true;
                        break;
                    }
                    indices.push(palette.len() as i32);
                    palette.push(v);
                }
            }
            if !overflow && palette.len() == 1 {
                w.write_u8(0);
                w.write_varint(palette[0]);
                if with_long_len_prefix {
                    w.write_varint(0);
                }
            } else if !overflow {
                let bpe = ceil_log2(palette.len()).max(min_local_bits);
                w.write_u8(bpe);
                w.write_varint(palette.len() as i32);
                for p in palette {
                    w.write_varint(p);
                }
                let longs = pack_values(&indices, bpe);
                if with_long_len_prefix {
                    w.write_varint(longs.len() as i32);
                }
                for l in longs {
                    w.write_i64(l);
                }
            } else {
                let gb = global_bits.max(1);
                w.write_u8(gb);
                let longs = pack_values(vals, gb);
                if with_long_len_prefix {
                    w.write_varint(longs.len() as i32);
                }
                for l in longs {
                    w.write_i64(l);
                }
            }
        }
    }
}

fn shrink_biomes_26_4(vals_16: &[i32]) -> Vec<i32> {
    let mut out = Vec::with_capacity(64);
    for y in 0..4 {
        for z in 0..4 {
            for x in 0..4 {
                let sx = x * 4 + 2;
                let sy = y * 4 + 2;
                let sz = z * 4 + 2;
                let idx16 = (sy << 8) | (sz << 4) | sx;
                out.push(vals_16.get(idx16).copied().unwrap_or(0));
            }
        }
    }
    out
}

pub fn translate_level_chunk_with_light(
    mapped_id: i32,
    payload: &[u8],
    conn: &ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());

    let chunk_x = r.read_i32()?;
    let chunk_z = r.read_i32()?;
    w.write_i32(chunk_x);
    w.write_i32(chunk_z);

    // Heightmaps
    let hm_count = r.read_varint_len("heightmap_count")?;
    if target <= Version::V1_21_4 {
        let mut compound = NbtTag::empty_compound();
        for _ in 0..hm_count {
            let hm_type = r.read_varint()?;
            let long_len = r.read_varint_len("heightmap_longs")?;
            let mut longs = Vec::with_capacity(long_len);
            for _ in 0..long_len {
                longs.push(r.read_i64()?);
            }
            let key = match hm_type {
                0 => Some("WORLD_SURFACE_WG"),
                1 => Some("WORLD_SURFACE"),
                2 => Some("OCEAN_FLOOR_WG"),
                3 => Some("OCEAN_FLOOR"),
                4 => Some("MOTION_BLOCKING"),
                5 => Some("MOTION_BLOCKING_NO_LEAVES"),
                _ => None,
            };
            if let Some(k) = key {
                compound.insert(k, NbtTag::LongArray(longs));
            }
        }
        write_nameless(&mut w, Some(&compound));
    } else {
        w.write_varint(hm_count as i32);
        for _ in 0..hm_count {
            w.write_varint(r.read_varint()?);
            let long_len = r.read_varint_len("heightmap_longs")?;
            w.write_varint(long_len as i32);
            for _ in 0..long_len {
                w.write_i64(r.read_i64()?);
            }
        }
    }

    // Chunk sections data
    let sec_byte_len = r.read_varint_len("chunk_data_len")?;
    let sec_bytes = r.read_bytes(sec_byte_len)?;
    let mut sr = BufReader::new(sec_bytes);
    let mut sw = BufWriter::with_capacity(sec_byte_len);

    let y_sections = conn.current_dim_sections.max(1);
    let biome_global_bits = ceil_log2(conn.biomes_sent.max(2)).max(1);
    let target_block_global_bits = ceil_log2(usize::from(BLOCK_STATE_COUNTS[target.index()]));
    let with_len_1_21_4 = target <= Version::V1_21_4;
    let mut bed_positions: Vec<(u8, i16)> = Vec::new();
    let collect_beds = target <= Version::V26_1;

    for sec_idx in 0..y_sections {
        if sr.remaining() == 0 {
            break;
        }
        let non_air = sr.read_i16()?;
        let fluid_count = sr.read_i16()?;
        sw.write_i16(non_air);
        if target >= Version::V26_1 {
            sw.write_i16(fluid_count);
        }

        // Block states (26.4: 4096 entries, local 4..8, direct 16b, no long len)
        let (_bpe, blocks, _pal) = read_paletted_container_26_4(&mut sr, 4096, 8, 16)?;
        let mapped_blocks = match blocks {
            DecodedPalette::Single(st) => {
                if collect_beds && is_bed_26_4(st) {
                    let base_y = conn.current_dim_min_y + (sec_idx as i32 * 16);
                    for ly in 0..16 {
                        for lz in 0..16 {
                            for lx in 0..16 {
                                bed_positions.push((
                                    ((lx & 0xF) << 4 | (lz & 0xF)) as u8,
                                    (base_y + ly) as i16,
                                ));
                            }
                        }
                    }
                }
                DecodedPalette::Single(mappings::remap_block_state(st, target))
            }
            DecodedPalette::Indexed(vals) => {
                let mut out = Vec::with_capacity(4096);
                let base_y = conn.current_dim_min_y + (sec_idx as i32 * 16);
                for (i, st) in vals.into_iter().enumerate() {
                    if collect_beds && is_bed_26_4(st) {
                        let lx = i & 0xF;
                        let lz = (i >> 4) & 0xF;
                        let ly = (i >> 8) & 0xF;
                        bed_positions.push((((lx << 4) | lz) as u8, (base_y + ly as i32) as i16));
                    }
                    out.push(mappings::remap_block_state(st, target));
                }
                DecodedPalette::Indexed(out)
            }
        };
        write_paletted_container_for_target(
            &mut sw,
            &mapped_blocks,
            4,
            8,
            target_block_global_bits,
            with_len_1_21_4,
        );

        // Biomes (26.4: 4096 entries, local 1..8, direct biome_global_bits, no long len)
        let (_bbpe, biomes, _bpal) =
            read_paletted_container_26_4(&mut sr, 4096, 8, biome_global_bits)?;
        let out_biomes = match biomes {
            DecodedPalette::Single(b) => DecodedPalette::Single(b),
            DecodedPalette::Indexed(vals_16) => {
                DecodedPalette::Indexed(shrink_biomes_26_4(&vals_16))
            }
        };
        write_paletted_container_for_target(
            &mut sw,
            &out_biomes,
            1,
            3,
            biome_global_bits,
            with_len_1_21_4,
        );
    }

    w.write_byte_array(sw.as_slice());

    // Block Entities
    let be_count = r.read_varint_len("chunk_be_count")?;
    let mut out_bes: Vec<(u8, i16, i32, Option<NbtTag>)> =
        Vec::with_capacity(be_count + bed_positions.len());
    for _ in 0..be_count {
        let packed_xz = r.read_u8()?;
        let y = r.read_i16()?;
        let ty = r.read_varint()?;
        let mut nbt = read_nameless(&mut r)?;
        let mapped_ty = mappings::remap_block_entity(ty, target);
        if mapped_ty < 0 {
            continue;
        }
        if let Some(ref mut tag) = nbt {
            rewrite_block_entity_nbt(ty, tag, target);
        }
        out_bes.push((packed_xz, y, mapped_ty, nbt));
    }
    for (xz, y) in bed_positions {
        out_bes.push((xz, y, LEGACY_BED_BE_ID, Some(NbtTag::empty_compound())));
    }

    w.write_varint(out_bes.len() as i32);
    for (xz, y, ty, nbt) in out_bes {
        w.write_u8(xz);
        w.write_i16(y);
        w.write_varint(ty);
        write_nameless(&mut w, nbt.as_ref());
    }

    // Light Data
    translate_light_data(&mut r, &mut w, target)?;

    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_chunks_biomes(
    mapped_id: i32,
    payload: &[u8],
    conn: &ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    let count = r.read_varint_len("chunks_biomes_count")?;
    w.write_varint(count as i32);
    let y_sections = conn.current_dim_sections.max(1);
    let biome_global_bits = ceil_log2(conn.biomes_sent.max(2)).max(1);
    let with_len = target <= Version::V1_21_4;

    for _ in 0..count {
        let key = r.read_i64()?;
        let blen = r.read_varint_len("chunks_biomes_bytes")?;
        let bytes = r.read_bytes(blen)?;
        let mut br = BufReader::new(bytes);
        let mut bw = BufWriter::new();
        for _ in 0..y_sections {
            if br.remaining() == 0 {
                break;
            }
            let (_bpe, biomes, _) =
                read_paletted_container_26_4(&mut br, 4096, 8, biome_global_bits)?;
            let shrunk = match biomes {
                DecodedPalette::Single(b) => DecodedPalette::Single(b),
                DecodedPalette::Indexed(vals) => DecodedPalette::Indexed(shrink_biomes_26_4(&vals)),
            };
            write_paletted_container_for_target(
                &mut bw,
                &shrunk,
                1,
                3,
                biome_global_bits,
                with_len,
            );
        }
        w.write_i64(key);
        w.write_byte_array(bw.as_slice());
    }

    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn translate_light_data(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
) -> Result<(), CodecError> {
    for _ in 0..4 {
        if target <= Version::V26_2 {
            convert_bitset_26_3_to_legacy(r, w)?;
        } else {
            let bytes = r.read_byte_array()?;
            w.write_byte_array(&bytes);
        }
    }
    for _ in 0..2 {
        let arr_count = r.read_varint_len("light_arrays")?;
        w.write_varint(arr_count as i32);
        for _ in 0..arr_count {
            let arr = r.read_byte_array()?;
            w.write_byte_array(&arr);
        }
    }
    Ok(())
}

pub fn translate_light_update(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target >= Version::V26_3 {
        if mapped_id == cb_play::LIGHT_UPDATE {
            return Ok(PacketAction::Pass);
        }
        return Ok(PacketAction::Rewrite {
            packet_id: mapped_id,
            payload: payload.to_vec(),
            extras: Vec::new(),
        });
    }
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(r.read_varint()?);
    w.write_varint(r.read_varint()?);
    translate_light_data(&mut r, &mut w, target)?;
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn rewrite_block_entity_nbt(be_type_26_4: i32, tag: &mut NbtTag, target: Version) {
    if target <= Version::V26_2
        && be_type_26_4 == DECORATED_POT_BE_26_4
        && let Some(NbtTag::Compound(_)) = tag.get("sherds")
        && let Some(sherds) = tag.remove("sherds")
    {
        let mut out = Vec::with_capacity(4);
        for side in ["back", "left", "right", "front"] {
            let val = match sherds.get(side) {
                Some(NbtTag::Compound(_)) => sherds
                    .get(side)
                    .and_then(|c| c.get_str("id"))
                    .unwrap_or("minecraft:brick"),
                Some(NbtTag::String(s)) => s.as_str(),
                _ => "minecraft:brick",
            };
            let mapped = mappings::remap_name("items", val, target)
                .unwrap_or_else(|| "minecraft:brick".to_owned());
            out.push(NbtTag::String(mapped));
        }
        tag.insert("sherds", NbtTag::List(8, out));
    }

    if target <= Version::V1_21_9
        && let Some(custom) = tag.get_mut("CustomName")
    {
        text::downgrade_text_nbt(custom, target);
    }

    if target <= Version::V1_21_4 {
        if let Some(custom) = tag.get("CustomName").cloned() {
            tag.insert("CustomName", NbtTag::String(nbt_to_text_json(&custom)));
        }
        if matches!(be_type_26_4, SIGN_BE_26_4 | HANGING_SIGN_BE_26_4) {
            for side in ["front_text", "back_text"] {
                if let Some(side_tag) = tag.get_mut(side) {
                    for list_key in ["messages", "filtered_messages"] {
                        if let Some(NbtTag::List(_, msgs)) = side_tag.get_mut(list_key) {
                            for msg in msgs.iter_mut() {
                                text::downgrade_text_nbt(msg, target);
                                let json = nbt_to_text_json(msg);
                                *msg = NbtTag::String(json);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn synthetic_bed_be_extra(pos_packed: i64, target: Version) -> Option<ExtraPacket> {
    let be_pkt_id = mappings::remap_cb_play(cb_play::BLOCK_ENTITY_DATA, target)?;
    let mut w = BufWriter::new();
    w.write_i64(pos_packed);
    w.write_varint(LEGACY_BED_BE_ID);
    write_nameless(&mut w, Some(&NbtTag::empty_compound()));
    Some(ExtraPacket {
        packet_id: be_pkt_id,
        payload: w.into_vec(),
    })
}

pub fn translate_block_update(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let pos = r.read_i64()?;
    let state = r.read_varint()?;
    let mapped_state = mappings::remap_block_state(state, target);

    let mut extras = Vec::new();
    if target <= Version::V26_1
        && is_bed_26_4(state)
        && let Some(extra) = synthetic_bed_be_extra(pos, target)
    {
        extras.push(extra);
    }

    let mut w = BufWriter::new();
    w.write_i64(pos);
    w.write_varint(mapped_state);
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras,
    })
}

pub fn translate_section_blocks_update(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let sec_pos = r.read_i64()?;
    let sx = (sec_pos >> 42) as i32;
    let sz = ((sec_pos << 22) >> 42) as i32;
    let sy = ((sec_pos << 44) >> 44) as i32;

    let count = r.read_varint_len("section_blocks")?;
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_i64(sec_pos);
    w.write_varint(count as i32);

    let mut extras = Vec::new();
    let collect_beds = target <= Version::V26_1;

    for _ in 0..count {
        let packed = r.read_varlong()?;
        let state = (packed >> 12) as i32;
        let local = (packed & 0xFFF) as i32;
        if collect_beds && is_bed_26_4(state) {
            let lx = (local >> 8) & 0xF;
            let lz = (local >> 4) & 0xF;
            let ly = local & 0xF;
            let pos = encode_block_pos((sx << 4) + lx, (sy << 4) + ly, (sz << 4) + lz);
            if let Some(extra) = synthetic_bed_be_extra(pos, target) {
                extras.push(extra);
            }
        }
        let mapped_state = mappings::remap_block_state(state, target);
        let out_packed = (i64::from(mapped_state) << 12) | i64::from(local);
        w.write_varlong(out_packed);
    }

    let _ = decode_block_pos;
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras,
    })
}

pub fn translate_block_event(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let pos = r.read_i64()?;
    let action_id = r.read_u8()?;
    let action_param = r.read_u8()?;
    let block_id = r.read_varint()?;
    let mapped_block = mappings::remap_block(block_id, target);
    if mapped_block < 0 {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    let mut w = BufWriter::new();
    w.write_i64(pos);
    w.write_u8(action_id);
    w.write_u8(action_param);
    w.write_varint(mapped_block);
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_block_entity_data(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let pos = r.read_i64()?;
    let ty = r.read_varint()?;
    let mapped_ty = mappings::remap_block_entity(ty, target);
    if mapped_ty < 0 {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    let mut nbt = read_nameless(&mut r)?;
    if let Some(ref mut tag) = nbt {
        rewrite_block_entity_nbt(ty, tag, target);
    }
    let mut w = BufWriter::new();
    w.write_i64(pos);
    w.write_varint(mapped_ty);
    write_nameless(&mut w, nbt.as_ref());
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_level_event(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let event = r.read_i32()?;
    let pos = r.read_i64()?;
    let data = r.read_i32()?;
    let disable_rel = r.read_bool()?;

    let mapped_data = match event {
        2001 | 2014 | 3008 => mappings::remap_block_state(data, target),
        _ => data,
    };
    let mut w = BufWriter::new();
    w.write_i32(event);
    w.write_i64(pos);
    w.write_i32(mapped_data);
    w.write_bool(disable_rel);
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn write_empty_block_particle(w: &mut BufWriter, target: Version) {
    let block_pid = mappings::remap_particle(1, target);
    w.write_varint(if block_pid >= 0 { block_pid } else { 1 });
    w.write_varint(0); // air block state
}

fn write_empty_sound_holder(w: &mut BufWriter) {
    w.write_varint(0);
    w.write_string("minecraft:intentionally_empty");
    w.write_bool(false);
}

pub fn translate_explode(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let x = r.read_f64()?;
    let y = r.read_f64()?;
    let z = r.read_f64()?;
    let radius = r.read_f32()?;
    let block_count = r.read_i32()?;

    let has_particle = r.read_bool()?;
    let mut particle_buf = BufWriter::new();
    if has_particle {
        particles::translate_particle_n2o(&mut r, &mut particle_buf, target)?;
    } else {
        write_empty_block_particle(&mut particle_buf, target);
    }

    let has_sound = r.read_bool()?;
    let mut sound_buf = BufWriter::new();
    if has_sound {
        let raw_s = r.read_varint()?;
        if raw_s == 0 {
            let sname = r.read_string()?;
            let has_range = r.read_bool()?;
            let range = if has_range { Some(r.read_f32()?) } else { None };
            sound_buf.write_varint(0);
            sound_buf.write_string(&mappings::remap_sound_name(&sname, target));
            sound_buf.write_bool(range.is_some());
            if let Some(rv) = range {
                sound_buf.write_f32(rv);
            }
        } else {
            let mapped = mappings::remap_sound(raw_s - 1, target);
            if mapped >= 0 {
                sound_buf.write_varint(mapped + 1);
            } else {
                write_empty_sound_holder(&mut sound_buf);
            }
        }
    } else {
        write_empty_sound_holder(&mut sound_buf);
    }

    let bp_count = r.read_varint_len("explode_block_particles")?;
    let mut bp_entries = Vec::with_capacity(bp_count);
    for _ in 0..bp_count {
        let mut pbuf = BufWriter::new();
        particles::translate_particle_n2o(&mut r, &mut pbuf, target)?;
        let scaling = r.read_f32()?;
        let speed = r.read_f32()?;
        let weight = r.read_varint()?;
        bp_entries.push((pbuf.into_vec(), scaling, speed, weight));
    }

    let mut w = BufWriter::with_capacity(payload.len());
    w.write_f64(x);
    w.write_f64(y);
    w.write_f64(z);
    if target >= Version::V1_21_9 {
        w.write_f32(radius);
        w.write_i32(block_count);
    }
    w.write_bool(false); // no knockback in EXPLODE (comes via ADD_ENTITY_MOTION)
    w.write_bytes(particle_buf.as_slice());
    w.write_bytes(sound_buf.as_slice());
    if target >= Version::V1_21_9 {
        w.write_varint(bp_entries.len() as i32);
        for (pbytes, scaling, speed, weight) in bp_entries {
            w.write_bytes(&pbytes);
            w.write_f32(scaling);
            w.write_f32(speed);
            w.write_varint(weight);
        }
    }
    if target == Version::V26_3 {
        w.write_bool(has_sound);
    }

    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_add_entity_motion(
    payload: &[u8],
    conn: &ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let [kx, ky, kz] = r.read_lp_vec3()?;

    if entity_id != conn.client_entity_id {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    let Some(explode_id) = mappings::remap_cb_play(cb_play::EXPLODE, target) else {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    };

    let mut w = BufWriter::new();
    w.write_f64(0.0);
    w.write_f64(20_000.0);
    w.write_f64(0.0);
    if target >= Version::V1_21_9 {
        w.write_f32(0.0);
        w.write_i32(0);
    }
    w.write_bool(true);
    w.write_f64(kx);
    w.write_f64(ky);
    w.write_f64(kz);
    write_empty_block_particle(&mut w, target);
    write_empty_sound_holder(&mut w);
    if target >= Version::V1_21_9 {
        w.write_varint(0);
    }
    if target == Version::V26_3 {
        w.write_bool(false);
    }
    Ok(PacketAction::Rewrite {
        packet_id: explode_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_sound(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
    is_entity: bool,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::new();

    let raw = r.read_varint()?;
    if raw == 0 {
        let name = r.read_string()?;
        let has_range = r.read_bool()?;
        let range = if has_range { Some(r.read_f32()?) } else { None };
        let Some(mapped_name) = mappings::remap_name("sounds", &name, target) else {
            return Ok(PacketAction::Cancel { extras: Vec::new() });
        };
        w.write_varint(0);
        w.write_string(&mapped_name);
        w.write_bool(range.is_some());
        if let Some(rv) = range {
            w.write_f32(rv);
        }
    } else {
        let mapped = mappings::remap_sound(raw - 1, target);
        if mapped < 0 {
            return Ok(PacketAction::Cancel { extras: Vec::new() });
        }
        w.write_varint(mapped + 1);
    }

    let mut cat = r.read_varint()?;
    if target <= Version::V1_21_5 && cat == 10 {
        cat = 0; // SoundCategory::Ui -> Master
    }
    w.write_varint(cat);

    if is_entity {
        w.write_varint(r.read_varint()?);
    } else {
        w.write_i32(r.read_i32()?);
        w.write_i32(r.read_i32()?);
        w.write_i32(r.read_i32()?);
    }
    w.write_f32(r.read_f32()?);
    w.write_f32(r.read_f32()?);
    w.write_i64(r.read_i64()?);

    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_stop_sound(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::new();
    let flags = r.read_u8()?;
    w.write_u8(flags);
    if (flags & 1) != 0 {
        let mut cat = r.read_varint()?;
        if target <= Version::V1_21_5 && cat == 10 {
            cat = 0;
        }
        w.write_varint(cat);
    }
    if (flags & 2) != 0 {
        let name = r.read_string()?;
        let Some(mapped) = mappings::remap_name("sounds", &name, target) else {
            return Ok(PacketAction::Cancel { extras: Vec::new() });
        };
        w.write_string(&mapped);
    }
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_map_item_data(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(r.read_varint()?);
    w.write_i8(r.read_i8()?);
    w.write_bool(r.read_bool()?);
    let has_icons = r.read_bool()?;
    w.write_bool(has_icons);
    if has_icons {
        let count = r.read_varint_len("map_icons")?;
        w.write_varint(count as i32);
        for _ in 0..count {
            let mut ty = r.read_varint()?;
            if target <= Version::V26_2 && ty > 34 {
                ty = 4; // target_x fallback
            }
            w.write_varint(ty);
            w.write_i8(r.read_i8()?);
            w.write_i8(r.read_i8()?);
            w.write_i8(r.read_i8()?);
            let has_name = r.read_bool()?;
            w.write_bool(has_name);
            if has_name {
                text::rewrite_text_component_wire(&mut r, &mut w, target)?;
            }
        }
    }
    w.write_bytes(r.read_remaining());
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}
