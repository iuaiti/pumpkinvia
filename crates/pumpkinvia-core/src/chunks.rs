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

#[inline]
fn remap_bs_fast(bs_table: &[u16], state_id: i32) -> i32 {
    if state_id < 0 {
        return 0;
    }
    bs_table
        .get(state_id as usize)
        .copied()
        .map_or(0, i32::from)
}

#[inline]
fn write_packed_u8_indices(w: &mut BufWriter, indices: &[u8], bpe: u8, with_long_len: bool) {
    let b = usize::from(bpe.max(1));
    let per_long = 64 / b;
    if with_long_len {
        w.write_varint(indices.len().div_ceil(per_long) as i32);
    }
    for chunk in indices.chunks(per_long) {
        let mut word = 0u64;
        for (j, &idx) in chunk.iter().enumerate() {
            word |= u64::from(idx) << (j * b);
        }
        w.write_i64(word as i64);
    }
}

#[inline]
fn write_packed_i32_values(w: &mut BufWriter, values: &[i32], bpe: u8, with_long_len: bool) {
    let b = usize::from(bpe.max(1));
    let per_long = 64 / b;
    let mask = if b >= 64 { u64::MAX } else { (1u64 << b) - 1 };
    if with_long_len {
        w.write_varint(values.len().div_ceil(per_long) as i32);
    }
    for chunk in values.chunks(per_long) {
        let mut word = 0u64;
        for (j, &val) in chunk.iter().enumerate() {
            word |= ((val as u64) & mask) << (j * b);
        }
        w.write_i64(word as i64);
    }
}

struct BlockSectionCtx<'a> {
    bs_table: &'a [u16],
    target_global_bits: u8,
    with_len_1_21_4: bool,
    collect_beds: bool,
    base_y: i32,
}

#[inline]
fn push_bed_pos(beds: &mut Vec<(u8, i16)>, block_idx: usize, base_y: i32) {
    let lx = block_idx & 0xF;
    let lz = (block_idx >> 4) & 0xF;
    let ly = (block_idx >> 8) & 0xF;
    beds.push((((lx << 4) | lz) as u8, (base_y + ly as i32) as i16));
}

fn translate_block_section_26_4(
    sr: &mut BufReader<'_>,
    sw: &mut BufWriter,
    ctx: &BlockSectionCtx<'_>,
    beds: &mut Vec<(u8, i16)>,
) -> Result<(), CodecError> {
    let bpe = sr.read_u8()?;
    if bpe == 0 {
        let st = sr.read_varint()?;
        if ctx.collect_beds && is_bed_26_4(st) {
            for ly in 0..16 {
                for lz in 0..16 {
                    for lx in 0..16 {
                        beds.push((
                            ((lx & 0xF) << 4 | (lz & 0xF)) as u8,
                            (ctx.base_y + ly) as i16,
                        ));
                    }
                }
            }
        }
        sw.write_u8(0);
        sw.write_varint(remap_bs_fast(ctx.bs_table, st));
        if ctx.with_len_1_21_4 {
            sw.write_varint(0);
        }
        return Ok(());
    }

    if bpe <= 8 {
        let plen = sr.read_varint_len("palette_len")?;
        let eff_plen = plen.min(256);
        let mut orig_pal = [0i32; 256];
        for slot in &mut orig_pal[..eff_plen] {
            *slot = sr.read_varint()?;
        }
        for _ in eff_plen..plen {
            let _ = sr.read_varint()?;
        }
        let b_in = usize::from(bpe);
        let per_long_in = 64 / b_in;
        let long_count_in = 4096usize.div_ceil(per_long_in);
        let raw_longs = sr.read_bytes(long_count_in * 8)?;

        if eff_plen == 0 {
            sw.write_u8(0);
            sw.write_varint(0);
            if ctx.with_len_1_21_4 {
                sw.write_varint(0);
            }
            return Ok(());
        }

        let mask_in = (1u64 << b_in) - 1;
        if ctx.collect_beds && orig_pal[..eff_plen].iter().any(|&st| is_bed_26_4(st)) {
            let mut block_i = 0usize;
            for &chunk in raw_longs.as_chunks::<8>().0 {
                let word = u64::from_be_bytes(chunk);
                for j in 0..per_long_in {
                    if block_i >= 4096 {
                        break;
                    }
                    let p_idx = ((word >> (j * b_in)) & mask_in) as usize;
                    if p_idx < eff_plen && is_bed_26_4(orig_pal[p_idx]) {
                        push_bed_pos(beds, block_i, ctx.base_y);
                    }
                    block_i += 1;
                }
            }
        }

        let mut dedup_pal = [0i32; 256];
        let mut dedup_len = 0usize;
        let mut idx_remap = [0u8; 256];
        let mut has_dup = false;
        for (remap_slot, &orig_st) in idx_remap[..eff_plen].iter_mut().zip(&orig_pal[..eff_plen]) {
            let mapped = remap_bs_fast(ctx.bs_table, orig_st);
            if let Some(pos) = dedup_pal[..dedup_len].iter().position(|&p| p == mapped) {
                *remap_slot = pos as u8;
                has_dup = true;
            } else {
                *remap_slot = dedup_len as u8;
                dedup_pal[dedup_len] = mapped;
                dedup_len += 1;
            }
        }

        if dedup_len == 1 {
            sw.write_u8(0);
            sw.write_varint(dedup_pal[0]);
            if ctx.with_len_1_21_4 {
                sw.write_varint(0);
            }
        } else if !has_dup && bpe >= 4 && ceil_log2(dedup_len).max(4) == bpe {
            sw.write_u8(bpe);
            sw.write_varint(dedup_len as i32);
            for &p in &dedup_pal[..dedup_len] {
                sw.write_varint(p);
            }
            if ctx.with_len_1_21_4 {
                sw.write_varint(long_count_in as i32);
            }
            sw.write_bytes(raw_longs);
        } else {
            let new_bpe = ceil_log2(dedup_len).max(4);
            sw.write_u8(new_bpe);
            sw.write_varint(dedup_len as i32);
            for &p in &dedup_pal[..dedup_len] {
                sw.write_varint(p);
            }
            let b_out = usize::from(new_bpe);
            let per_long_out = 64 / b_out;
            let long_count_out = 4096usize.div_ceil(per_long_out);
            if ctx.with_len_1_21_4 {
                sw.write_varint(long_count_out as i32);
            }
            let mut out_word = 0u64;
            let mut out_j = 0usize;
            let mut block_i = 0usize;
            for &chunk in raw_longs.as_chunks::<8>().0 {
                let in_word = u64::from_be_bytes(chunk);
                for j in 0..per_long_in {
                    if block_i >= 4096 {
                        break;
                    }
                    let p_idx = ((in_word >> (j * b_in)) & mask_in) as usize;
                    let new_idx = if p_idx < eff_plen {
                        u64::from(idx_remap[p_idx])
                    } else {
                        u64::from(idx_remap[0])
                    };
                    out_word |= new_idx << (out_j * b_out);
                    out_j += 1;
                    if out_j == per_long_out {
                        sw.write_i64(out_word as i64);
                        out_word = 0;
                        out_j = 0;
                    }
                    block_i += 1;
                }
            }
            if out_j > 0 {
                sw.write_i64(out_word as i64);
            }
        }
        return Ok(());
    }

    // Direct 26.4 block states (16 bits/entry -> 4 entries/long -> 1024 longs)
    let per_long_in = 64 / 16;
    let long_count_in = 4096usize.div_ceil(per_long_in);
    let raw_longs = sr.read_bytes(long_count_in * 8)?;
    let mut vals = [0i32; 4096];
    let mut block_i = 0usize;
    for &chunk in raw_longs.as_chunks::<8>().0 {
        let word = u64::from_be_bytes(chunk);
        for j in 0..per_long_in {
            if block_i >= 4096 {
                break;
            }
            let raw_st = ((word >> (j * 16)) & 0xFFFF) as i32;
            if ctx.collect_beds && is_bed_26_4(raw_st) {
                push_bed_pos(beds, block_i, ctx.base_y);
            }
            vals[block_i] = remap_bs_fast(ctx.bs_table, raw_st);
            block_i += 1;
        }
    }

    const HT_SIZE: usize = 512;
    const HT_MASK: usize = 511;
    let mut ht_keys = [-1i32; HT_SIZE];
    let mut ht_vals = [0u8; HT_SIZE];
    let mut pal = [0i32; 256];
    let mut pal_len = 0usize;
    let mut idxs = [0u8; 4096];
    let mut overflow = false;

    for (i, &v) in vals.iter().enumerate() {
        let mut h = ((v as u32).wrapping_mul(0x9E37_79B9) >> 23) as usize & HT_MASK;
        loop {
            let k = ht_keys[h];
            if k == v {
                idxs[i] = ht_vals[h];
                break;
            }
            if k == -1 {
                if pal_len >= 256 {
                    overflow = true;
                    break;
                }
                ht_keys[h] = v;
                ht_vals[h] = pal_len as u8;
                pal[pal_len] = v;
                idxs[i] = pal_len as u8;
                pal_len += 1;
                break;
            }
            h = (h + 1) & HT_MASK;
        }
        if overflow {
            break;
        }
    }

    if !overflow && pal_len == 1 {
        sw.write_u8(0);
        sw.write_varint(pal[0]);
        if ctx.with_len_1_21_4 {
            sw.write_varint(0);
        }
    } else if !overflow {
        let new_bpe = ceil_log2(pal_len).max(4);
        sw.write_u8(new_bpe);
        sw.write_varint(pal_len as i32);
        for &p in &pal[..pal_len] {
            sw.write_varint(p);
        }
        write_packed_u8_indices(sw, &idxs, new_bpe, ctx.with_len_1_21_4);
    } else {
        let gb = ctx.target_global_bits.max(1);
        sw.write_u8(gb);
        write_packed_i32_values(sw, &vals, gb, ctx.with_len_1_21_4);
    }
    Ok(())
}

#[inline]
fn sample_biome_point(
    raw_longs: &[u8],
    idx16: usize,
    per_long: usize,
    bpe: usize,
    mask: u64,
) -> usize {
    let li = idx16 / per_long;
    let bi = (idx16 % per_long) * bpe;
    let off = li * 8;
    let word = raw_longs
        .get(off..off + 8)
        .and_then(|s| s.try_into().ok())
        .map_or(0, u64::from_be_bytes);
    ((word >> bi) & mask) as usize
}

fn write_biome_64_container(
    sw: &mut BufWriter,
    shrunk: &[i32; 64],
    biome_global_bits: u8,
    with_len_1_21_4: bool,
) {
    let mut pal = [0i32; 8];
    let mut pal_len = 0usize;
    let mut idxs = [0u8; 64];
    let mut overflow = false;
    for (i, &b) in shrunk.iter().enumerate() {
        if let Some(pos) = pal[..pal_len].iter().position(|&p| p == b) {
            idxs[i] = pos as u8;
        } else if pal_len >= 8 {
            overflow = true;
            break;
        } else {
            idxs[i] = pal_len as u8;
            pal[pal_len] = b;
            pal_len += 1;
        }
    }

    if !overflow && pal_len == 1 {
        sw.write_u8(0);
        sw.write_varint(pal[0]);
        if with_len_1_21_4 {
            sw.write_varint(0);
        }
    } else if !overflow {
        let bpe = ceil_log2(pal_len).max(1);
        sw.write_u8(bpe);
        sw.write_varint(pal_len as i32);
        for &p in &pal[..pal_len] {
            sw.write_varint(p);
        }
        write_packed_u8_indices(sw, &idxs, bpe, with_len_1_21_4);
    } else {
        let gb = biome_global_bits.max(1);
        sw.write_u8(gb);
        write_packed_i32_values(sw, shrunk, gb, with_len_1_21_4);
    }
}

fn shrink_biome_container_26_4(
    sr: &mut BufReader<'_>,
    sw: &mut BufWriter,
    biome_global_bits: u8,
    with_len_1_21_4: bool,
) -> Result<(), CodecError> {
    let bbpe = sr.read_u8()?;
    if bbpe == 0 {
        let b = sr.read_varint()?;
        sw.write_u8(0);
        sw.write_varint(b);
        if with_len_1_21_4 {
            sw.write_varint(0);
        }
        return Ok(());
    }

    let is_direct = bbpe > 8;
    let mut pal = [0i32; 256];
    let eff_plen = if !is_direct {
        let plen = sr.read_varint_len("biome_palette_len")?;
        let eff = plen.min(256);
        for slot in &mut pal[..eff] {
            *slot = sr.read_varint()?;
        }
        for _ in eff..plen {
            let _ = sr.read_varint()?;
        }
        eff
    } else {
        0
    };

    let bits = if is_direct {
        usize::from(biome_global_bits.max(1))
    } else {
        usize::from(bbpe)
    };
    let per_long = 64 / bits;
    let long_count = 4096usize.div_ceil(per_long);
    let raw_longs = sr.read_bytes(long_count * 8)?;
    let mask = if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };

    let mut shrunk = [0i32; 64];
    let mut out_i = 0usize;
    for y in 0..4 {
        let sy = y * 4 + 2;
        for z in 0..4 {
            let sz = z * 4 + 2;
            for x in 0..4 {
                let sx = x * 4 + 2;
                let idx16 = (sy << 8) | (sz << 4) | sx;
                let raw_v = sample_biome_point(raw_longs, idx16, per_long, bits, mask);
                shrunk[out_i] = if is_direct {
                    raw_v as i32
                } else if raw_v < eff_plen {
                    pal[raw_v]
                } else {
                    0
                };
                out_i += 1;
            }
        }
    }

    write_biome_64_container(sw, &shrunk, biome_global_bits, with_len_1_21_4);
    Ok(())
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
            let byte_len = long_len.checked_mul(8).ok_or(CodecError::UnexpectedEof)?;
            w.write_bytes(r.read_bytes(byte_len)?);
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
    let bs_table = mappings::block_state_table(target);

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

        let sec_ctx = BlockSectionCtx {
            bs_table,
            target_global_bits: target_block_global_bits,
            with_len_1_21_4,
            collect_beds,
            base_y: conn.current_dim_min_y + (sec_idx as i32 * 16),
        };
        translate_block_section_26_4(&mut sr, &mut sw, &sec_ctx, &mut bed_positions)?;
        shrink_biome_container_26_4(&mut sr, &mut sw, biome_global_bits, with_len_1_21_4)?;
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
            shrink_biome_container_26_4(&mut br, &mut bw, biome_global_bits, with_len)?;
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
            let len = r.read_varint_len("light_bitset_bytes")?;
            w.write_byte_array(r.read_bytes(len)?);
        }
    }
    for _ in 0..2 {
        let arr_count = r.read_varint_len("light_arrays")?;
        w.write_varint(arr_count as i32);
        for _ in 0..arr_count {
            let len = r.read_varint_len("light_array")?;
            w.write_byte_array(r.read_bytes(len)?);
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
