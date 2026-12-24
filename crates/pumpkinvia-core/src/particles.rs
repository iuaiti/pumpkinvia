use crate::codec::{BufReader, BufWriter, CodecError};
use crate::items;
use crate::mappings;
use crate::pack::ItemPackOptions;
use crate::state::Version;

/// 26.4 `Particle` IDs (`pumpkin_data::particle::Particle`)
const P_GHAST_GEYSER: i32 = 7;
const P_GEYSER_BASE: i32 = 8;
const P_GEYSER_POOF: i32 = 9;
const P_GEYSER_PLUME: i32 = 10;
const P_BLOCK: i32 = 1;
const P_BLOCK_MARKER: i32 = 2;
const P_DRAGON_BREATH: i32 = 15;
const P_DUST: i32 = 21;
const P_DUST_COLOR_TRANSITION: i32 = 22;
const P_EFFECT: i32 = 23;
const P_ENTITY_EFFECT: i32 = 28;
const P_FALLING_DUST: i32 = 37;
const P_ORANGE_POPLAR_LEAVES: i32 = 45;
const P_YELLOW_POPLAR_LEAVES: i32 = 46;
const P_TINTED_LEAVES: i32 = 47;
const P_SCULK_CHARGE: i32 = 49;
const P_FLASH: i32 = 53;
const P_INSTANT_EFFECT: i32 = 57;
const P_ITEM: i32 = 58;
const P_VIBRATION: i32 = 59;
const P_TRAIL: i32 = 60;
const P_CURRENT_DOWN: i32 = 83;
const P_BUBBLE_COLUMN_UP: i32 = 84;
const P_SHRIEK: i32 = 115;
const P_DUST_PILLAR: i32 = 121;
const P_BLOCK_CRUMBLE: i32 = 125;

/// Translates a 26.4 `Particle` (`particle_id: VarInt` + particle data) into `target` format.
pub fn translate_particle_n2o(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
) -> Result<(), CodecError> {
    translate_particle_n2o_with_pack(r, w, target, ItemPackOptions::DISABLED)
}

/// Translates a 26.4 `Particle` into `target` format with optional newer-item pack injection.
pub fn translate_particle_n2o_with_pack(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<(), CodecError> {
    let pid = r.read_varint()?;
    let mapped = mappings::remap_particle(pid, target);
    let safe_id = if mapped >= 0 { mapped } else { 0 };
    w.write_varint(safe_id);

    match pid {
        P_BLOCK | P_BLOCK_MARKER | P_FALLING_DUST | P_DUST_PILLAR | P_BLOCK_CRUMBLE => {
            let state = r.read_varint()?;
            w.write_varint(mappings::remap_block_state(state, target));
        }
        P_ITEM => {
            items::translate_item_template_n2o_with_pack(r, w, target, pack_opts)?;
        }
        P_DUST => {
            w.write_i32(r.read_i32()?);
            w.write_f32(r.read_f32()?);
        }
        P_DUST_COLOR_TRANSITION => {
            w.write_i32(r.read_i32()?);
            w.write_i32(r.read_i32()?);
            w.write_f32(r.read_f32()?);
        }
        P_VIBRATION => {
            let src = r.read_varint()?;
            w.write_varint(src);
            if src == 0 {
                w.write_i64(r.read_i64()?);
            } else if src == 1 {
                w.write_varint(r.read_varint()?);
                w.write_f32(r.read_f32()?);
            }
            w.write_varint(r.read_varint()?);
        }
        P_SCULK_CHARGE => {
            w.write_f32(r.read_f32()?);
        }
        P_SHRIEK => {
            w.write_varint(r.read_varint()?);
        }
        P_ENTITY_EFFECT => {
            w.write_i32(r.read_i32()?);
        }
        P_TRAIL => {
            w.write_f64(r.read_f64()?);
            w.write_f64(r.read_f64()?);
            w.write_f64(r.read_f64()?);
            w.write_i32(r.read_i32()?);
            w.write_varint(r.read_varint()?);
        }
        P_CURRENT_DOWN | P_BUBBLE_COLUMN_UP => {
            let _speed = r.read_f32()?;
        }
        P_GHAST_GEYSER | P_GEYSER_PLUME => {
            let water_blocks = r.read_i32()?;
            if target >= Version::V26_2 {
                w.write_i32(water_blocks);
            }
        }
        P_GEYSER_BASE | P_GEYSER_POOF => {
            let water_blocks = r.read_i32()?;
            let burst_impulse = r.read_f32()?;
            if target >= Version::V26_2 {
                w.write_i32(water_blocks);
                w.write_f32(burst_impulse);
            }
        }
        P_ORANGE_POPLAR_LEAVES => {
            if (Version::V1_21_5..=Version::V26_2).contains(&target) {
                w.write_i32(0xFFDB_7A2Au32 as i32);
            }
        }
        P_YELLOW_POPLAR_LEAVES => {
            if (Version::V1_21_5..=Version::V26_2).contains(&target) {
                w.write_i32(0xFFE5_C13Au32 as i32);
            }
        }
        P_TINTED_LEAVES => {
            let argb = r.read_i32()?;
            if target >= Version::V1_21_5 {
                w.write_i32(argb);
            }
        }
        P_DRAGON_BREATH => {
            let power = r.read_f32()?;
            if target >= Version::V1_21_9 {
                w.write_f32(power);
            }
        }
        P_FLASH => {
            let argb = r.read_i32()?;
            if target >= Version::V1_21_9 {
                w.write_i32(argb);
            }
        }
        P_EFFECT | P_INSTANT_EFFECT => {
            let color = r.read_i32()?;
            let power = r.read_f32()?;
            if target >= Version::V1_21_9 {
                w.write_i32(color);
                w.write_f32(power);
            }
        }
        _ => {}
    }
    Ok(())
}

/// Translates 26.4 `LEVEL_PARTICLES` into `target` format (26.3 or <= 26.2).
pub fn translate_level_particles(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
) -> Result<(), CodecError> {
    translate_level_particles_with_pack(r, w, target, ItemPackOptions::DISABLED)
}

/// Translates 26.4 `LEVEL_PARTICLES` into `target` format with optional newer-item pack injection.
pub fn translate_level_particles_with_pack(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<(), CodecError> {
    let mut particle_buf = BufWriter::new();
    translate_particle_n2o_with_pack(r, &mut particle_buf, target, pack_opts)?;

    let override_limiter = r.read_bool()?;
    let always_show = r.read_bool()?;
    let x = r.read_f64()?;
    let y = r.read_f64()?;
    let z = r.read_f64()?;
    let ox = r.read_f32()?;
    let oy = r.read_f32()?;
    let oz = r.read_f32()?;
    let sx = r.read_f32()?;
    let sy = r.read_f32()?;
    let sz = r.read_f32()?;
    let count = r.read_varint()?;
    let rand_type = r.read_varint()?;

    if target >= Version::V26_3 {
        w.write_bytes(particle_buf.as_slice());
        w.write_bool(override_limiter);
        w.write_bool(always_show);
        w.write_f64(x);
        w.write_f64(y);
        w.write_f64(z);
        w.write_f32(ox);
        w.write_f32(oy);
        w.write_f32(oz);
        w.write_f32(sx);
        w.write_f32(sy);
        w.write_f32(sz);
        w.write_varint(count);
        w.write_varint(rand_type);
        return Ok(());
    }

    w.write_bool(override_limiter);
    w.write_bool(always_show);
    w.write_f64(x);
    w.write_f64(y);
    w.write_f64(z);
    let single_speed = (sx - sy).abs() <= f32::EPSILON && (sy - sz).abs() <= f32::EPSILON;
    if count <= 0 {
        if single_speed {
            w.write_f32(ox);
            w.write_f32(oy);
            w.write_f32(oz);
            w.write_f32(sx);
        } else {
            w.write_f32(ox * sx);
            w.write_f32(oy * sy);
            w.write_f32(oz * sz);
            w.write_f32(1.0);
        }
        w.write_i32(0);
    } else if rand_type == 0 && single_speed {
        w.write_f32(ox);
        w.write_f32(oy);
        w.write_f32(oz);
        w.write_f32(sx);
        w.write_i32(count);
    } else {
        let max_s = sx.max(sy).max(sz);
        if rand_type != 0 {
            w.write_f32(ox * 0.5);
            w.write_f32(oy * 0.5);
            w.write_f32(oz * 0.5);
        } else {
            w.write_f32(ox);
            w.write_f32(oy);
            w.write_f32(oz);
        }
        w.write_f32(max_s);
        w.write_i32(count);
    }
    w.write_bytes(particle_buf.as_slice());
    Ok(())
}
