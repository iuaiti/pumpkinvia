use crate::codec::{BufReader, BufWriter, CodecError, vel_to_legacy_i16};
use crate::generated::ids::{WHITE_CARPET_STATE_26_4, entity_26_4};
use crate::generated::packets::cb_play;
use crate::items;
use crate::mappings;
use crate::nbt::{NbtTag, nbt_to_text_json, read_nameless, write_nameless};
use crate::pack::ItemPackOptions;
use crate::particles;
use crate::state::{ConnState, ExtraPacket, PacketAction, Version};
use crate::text;

type InlinePaintingVariant = (i32, i32, String, Option<NbtTag>, Option<NbtTag>);

/// 26.4 `EntityDataType` IDs (`0..=43`)
#[derive(Clone)]
enum EntityDataVal {
    Byte(i8),
    VarInt(i32),
    VarLong(i64),
    Float(f32),
    String(String),
    Component(Option<NbtTag>),
    OptComponent(Option<NbtTag>),
    Item(Vec<u8>), // 26.4 Slot raw bytes
    Bool(bool),
    Rotations([f32; 3]),
    BlockPos(i64),
    OptBlockPos(Option<i64>),
    Direction(i32),
    OptUuid(Option<[u8; 16]>),
    BlockState(i32),
    OptBlockState(i32),
    Particle(Vec<u8>),
    Particles(Vec<Vec<u8>>),
    VillagerData([i32; 3]),
    OptVarInt(i32),
    Pose(i32),
    RegistryVarInt(i32), // cat/cow/wolf/frog/pig/chicken/sound variants & zombie nautilus
    OptGlobalPos(Option<(String, i64)>),
    PaintingVariant(i32, Option<InlinePaintingVariant>),
    SnifferState(i32),
    ArmadilloState(i32),
    CopperGolemState(i32),
    WeatheringState(i32),
    Vec3f([f32; 3]),
    Quaternion([f32; 4]),
    Profile(Vec<u8>), // 26.4 ResolvableProfile raw bytes
    HumanoidArm(i32),
    DyeColor(i32),
    LegacyCompound(Option<NbtTag>),
}

impl EntityDataVal {
    const fn type_26_4_id(&self) -> i32 {
        match self {
            Self::Byte(_) => 0,
            Self::VarInt(_) => 1,
            Self::VarLong(_) => 2,
            Self::Float(_) => 3,
            Self::String(_) => 4,
            Self::Component(_) => 5,
            Self::OptComponent(_) => 6,
            Self::Item(_) => 7,
            Self::Bool(_) => 8,
            Self::Rotations(_) => 9,
            Self::BlockPos(_) => 10,
            Self::OptBlockPos(_) => 11,
            Self::Direction(_) => 12,
            Self::OptUuid(_) => 13,
            Self::BlockState(_) => 14,
            Self::OptBlockState(_) => 15,
            Self::Particle(_) => 16,
            Self::Particles(_) => 17,
            Self::VillagerData(_) => 18,
            Self::OptVarInt(_) => 19,
            Self::Pose(_) => 20,
            Self::RegistryVarInt(_) => 21, // overridden per type_id_26_4 when writing
            Self::OptGlobalPos(_) => 33,
            Self::PaintingVariant(_, _) => 34,
            Self::SnifferState(_) => 35,
            Self::ArmadilloState(_) => 36,
            Self::CopperGolemState(_) => 37,
            Self::WeatheringState(_) => 38,
            Self::Vec3f(_) => 39,
            Self::Quaternion(_) => 40,
            Self::Profile(_) => 41,
            Self::HumanoidArm(_) => 42,
            Self::DyeColor(_) => 43,
            Self::LegacyCompound(_) => -1,
        }
    }
}

fn map_entity_data_type_id(type_26_4: i32, target: Version) -> Option<i32> {
    if target >= Version::V26_3 {
        return Some(type_26_4);
    }
    match type_26_4 {
        0..=15 => Some(type_26_4),
        // 1.21.4..1.21.7 had CompoundTag at 16, shifting 16..=21 -> 17..=22
        16..=21 => Some(if target <= Version::V1_21_7 {
            type_26_4 + 1
        } else {
            type_26_4
        }),
        22 | 24 | 29 | 31 => (target >= Version::V26_1).then_some(type_26_4), // sound variants (cat/cow/pig/chicken)
        23 => match target {
            Version::V26_1 | Version::V26_2 => Some(23),
            Version::V1_21_11 | Version::V1_21_9 => Some(22),
            Version::V1_21_5 | Version::V1_21_6 | Version::V1_21_7 => Some(23),
            Version::V1_21_4 => None,
            Version::V26_3 | Version::V26_4 => Some(23),
        },
        25 => match target {
            Version::V26_1 | Version::V26_2 => Some(25),
            Version::V1_21_11 | Version::V1_21_9 => Some(23),
            Version::V1_21_5 | Version::V1_21_6 | Version::V1_21_7 => Some(24),
            Version::V1_21_4 => Some(23), // Holder<WolfVariant>
            Version::V26_3 | Version::V26_4 => Some(25),
        },
        26 => match target {
            Version::V26_1 | Version::V26_2 => Some(26),
            Version::V1_21_11 | Version::V1_21_9 => Some(24),
            Version::V1_21_5 | Version::V1_21_6 | Version::V1_21_7 => Some(25),
            Version::V1_21_4 => None,
            Version::V26_3 | Version::V26_4 => Some(26),
        },
        27 => match target {
            Version::V26_1 | Version::V26_2 => Some(27),
            Version::V1_21_11 | Version::V1_21_9 => Some(25),
            Version::V1_21_5 | Version::V1_21_6 | Version::V1_21_7 => Some(26),
            Version::V1_21_4 => Some(24),
            Version::V26_3 | Version::V26_4 => Some(27),
        },
        28 => match target {
            Version::V26_1 | Version::V26_2 => Some(28),
            Version::V1_21_11 | Version::V1_21_9 => Some(26),
            Version::V1_21_5 | Version::V1_21_6 | Version::V1_21_7 => Some(27),
            Version::V1_21_4 => None,
            Version::V26_3 | Version::V26_4 => Some(28),
        },
        30 => match target {
            Version::V26_1 | Version::V26_2 => Some(30),
            Version::V1_21_11 | Version::V1_21_9 => Some(27),
            Version::V1_21_5 | Version::V1_21_6 | Version::V1_21_7 => Some(28),
            Version::V1_21_4 => None,
            Version::V26_3 | Version::V26_4 => Some(30),
        },
        32 => match target {
            Version::V26_1 | Version::V26_2 => Some(32),
            Version::V1_21_11 => Some(28),
            _ => None,
        },
        33..=36 => Some(match target {
            Version::V26_1 | Version::V26_2 | Version::V26_3 | Version::V26_4 => type_26_4,
            Version::V1_21_11 => type_26_4 - 4,
            Version::V1_21_9 => type_26_4 - 5,
            Version::V1_21_5 | Version::V1_21_6 | Version::V1_21_7 => type_26_4 - 4,
            Version::V1_21_4 => type_26_4 - 8,
        }),
        37 | 38 => match target {
            Version::V26_1 | Version::V26_2 | Version::V26_3 => Some(type_26_4),
            Version::V1_21_11 => Some(type_26_4 - 4),
            Version::V1_21_9 => Some(type_26_4 - 5),
            _ => None,
        },
        39 | 40 => Some(match target {
            Version::V26_1 | Version::V26_2 | Version::V26_3 | Version::V26_4 => type_26_4,
            Version::V1_21_11 => type_26_4 - 4,
            Version::V1_21_9 => type_26_4 - 5,
            Version::V1_21_5 | Version::V1_21_6 | Version::V1_21_7 => type_26_4 - 6,
            Version::V1_21_4 => type_26_4 - 10,
        }),
        41 => match target {
            Version::V26_1 | Version::V26_2 | Version::V26_3 => Some(41),
            Version::V1_21_11 => Some(37),
            Version::V1_21_9 => Some(36),
            _ => None,
        },
        42 => match target {
            Version::V26_1 | Version::V26_2 | Version::V26_3 => Some(42),
            Version::V1_21_11 => Some(38),
            _ => None,
        },
        43 => None,
        _ => None,
    }
}

fn capture_bytes(
    r: &mut BufReader<'_>,
    f: impl FnOnce(&mut BufReader<'_>) -> Result<(), CodecError>,
) -> Result<Vec<u8>, CodecError> {
    let full = r.remaining_slice();
    let start_rem = r.remaining();
    f(r)?;
    let consumed = start_rem - r.remaining();
    Ok(full[..consumed].to_vec())
}

fn skip_slot_26_4(r: &mut BufReader<'_>) -> Result<(), CodecError> {
    let count = r.read_varint()?;
    if count <= 0 {
        return Ok(());
    }
    let _item = r.read_varint()?;
    let add = r.read_varint_len("slot_add")?;
    let rem = r.read_varint_len("slot_rem")?;
    for _ in 0..add {
        let cid = r.read_varint()?;
        items::skip_component_26_4(r, cid)?;
    }
    for _ in 0..rem {
        let _ = r.read_varint()?;
    }
    Ok(())
}

fn skip_particle_26_4(r: &mut BufReader<'_>) -> Result<(), CodecError> {
    let mut dummy = BufWriter::new();
    particles::translate_particle_n2o(r, &mut dummy, Version::V26_3)
}

fn skip_profile_26_4(r: &mut BufReader<'_>) -> Result<(), CodecError> {
    let is_static = r.read_bool()?;
    if is_static {
        let _ = r.read_uuid()?;
        let _ = r.read_string()?;
    } else {
        if r.read_bool()? {
            let _ = r.read_string()?;
        }
        if r.read_bool()? {
            let _ = r.read_uuid()?;
        }
    }
    let plen = r.read_varint_len("prof_props")?;
    for _ in 0..plen {
        let _ = r.read_string()?;
        let _ = r.read_string()?;
        if r.read_bool()? {
            let _ = r.read_string()?;
        }
    }
    for _ in 0..3 {
        if r.read_bool()? {
            let _ = r.read_string()?;
        }
    }
    if r.read_bool()? {
        let _ = r.read_varint()?;
    }
    Ok(())
}

fn read_entity_data_value(
    r: &mut BufReader<'_>,
    type_id: i32,
) -> Result<EntityDataVal, CodecError> {
    match type_id {
        0 => Ok(EntityDataVal::Byte(r.read_i8()?)),
        1 => Ok(EntityDataVal::VarInt(r.read_varint()?)),
        2 => Ok(EntityDataVal::VarLong(r.read_varlong()?)),
        3 => Ok(EntityDataVal::Float(r.read_f32()?)),
        4 => Ok(EntityDataVal::String(r.read_string()?)),
        5 => Ok(EntityDataVal::Component(read_nameless(r)?)),
        6 => Ok(EntityDataVal::OptComponent(if r.read_bool()? {
            read_nameless(r)?
        } else {
            None
        })),
        7 => Ok(EntityDataVal::Item(capture_bytes(r, skip_slot_26_4)?)),
        8 => Ok(EntityDataVal::Bool(r.read_bool()?)),
        9 => Ok(EntityDataVal::Rotations([
            r.read_f32()?,
            r.read_f32()?,
            r.read_f32()?,
        ])),
        10 => Ok(EntityDataVal::BlockPos(r.read_i64()?)),
        11 => Ok(EntityDataVal::OptBlockPos(if r.read_bool()? {
            Some(r.read_i64()?)
        } else {
            None
        })),
        12 => Ok(EntityDataVal::Direction(r.read_varint()?)),
        13 => Ok(EntityDataVal::OptUuid(if r.read_bool()? {
            Some(r.read_uuid()?)
        } else {
            None
        })),
        14 => Ok(EntityDataVal::BlockState(r.read_varint()?)),
        15 => Ok(EntityDataVal::OptBlockState(r.read_varint()?)),
        16 => Ok(EntityDataVal::Particle(capture_bytes(
            r,
            skip_particle_26_4,
        )?)),
        17 => {
            let len = r.read_varint_len("ed_particles")?;
            let mut list = Vec::with_capacity(len);
            for _ in 0..len {
                list.push(capture_bytes(r, skip_particle_26_4)?);
            }
            Ok(EntityDataVal::Particles(list))
        }
        18 => Ok(EntityDataVal::VillagerData([
            r.read_varint()?,
            r.read_varint()?,
            r.read_varint()?,
        ])),
        19 => Ok(EntityDataVal::OptVarInt(r.read_varint()?)),
        20 => Ok(EntityDataVal::Pose(r.read_varint()?)),
        21..=32 => Ok(EntityDataVal::RegistryVarInt(r.read_varint()?)),
        33 => Ok(EntityDataVal::OptGlobalPos(if r.read_bool()? {
            Some((r.read_string()?, r.read_i64()?))
        } else {
            None
        })),
        34 => {
            let raw = r.read_varint()?;
            let inline = if raw == 0 {
                let w = r.read_i32()?;
                let h = r.read_i32()?;
                let asset = r.read_string()?;
                let title = if r.read_bool()? {
                    read_nameless(r)?
                } else {
                    None
                };
                let author = if r.read_bool()? {
                    read_nameless(r)?
                } else {
                    None
                };
                Some((w, h, asset, title, author))
            } else {
                None
            };
            Ok(EntityDataVal::PaintingVariant(raw, inline))
        }
        35 => Ok(EntityDataVal::SnifferState(r.read_varint()?)),
        36 => Ok(EntityDataVal::ArmadilloState(r.read_varint()?)),
        37 => Ok(EntityDataVal::CopperGolemState(r.read_varint()?)),
        38 => Ok(EntityDataVal::WeatheringState(r.read_varint()?)),
        39 => Ok(EntityDataVal::Vec3f([
            r.read_f32()?,
            r.read_f32()?,
            r.read_f32()?,
        ])),
        40 => Ok(EntityDataVal::Quaternion([
            r.read_f32()?,
            r.read_f32()?,
            r.read_f32()?,
            r.read_f32()?,
        ])),
        41 => Ok(EntityDataVal::Profile(capture_bytes(r, skip_profile_26_4)?)),
        42 => Ok(EntityDataVal::HumanoidArm(r.read_varint()?)),
        43 => Ok(EntityDataVal::DyeColor(r.read_varint()?)),
        other => Err(CodecError::InvalidFormat(format!(
            "unknown 26.4 EntityDataType {other}"
        ))),
    }
}

fn write_entity_data_entry(
    w: &mut BufWriter,
    index: u8,
    orig_type_id: i32,
    val: EntityDataVal,
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<(), CodecError> {
    let target_type_id = match val {
        EntityDataVal::LegacyCompound(_) => {
            if target <= Version::V1_21_7 {
                16
            } else {
                return Ok(());
            }
        }
        EntityDataVal::RegistryVarInt(_) => {
            let Some(id) = map_entity_data_type_id(orig_type_id, target) else {
                return Ok(());
            };
            id
        }
        _ => {
            let tid = val.type_26_4_id();
            let Some(id) = map_entity_data_type_id(tid, target) else {
                return Ok(());
            };
            id
        }
    };

    w.write_u8(index);
    w.write_varint(target_type_id);
    match val {
        EntityDataVal::Byte(b) => w.write_i8(b),
        EntityDataVal::VarInt(v)
        | EntityDataVal::Direction(v)
        | EntityDataVal::OptVarInt(v)
        | EntityDataVal::Pose(v)
        | EntityDataVal::SnifferState(v)
        | EntityDataVal::ArmadilloState(v)
        | EntityDataVal::CopperGolemState(v)
        | EntityDataVal::WeatheringState(v)
        | EntityDataVal::HumanoidArm(v)
        | EntityDataVal::DyeColor(v) => w.write_varint(v),
        EntityDataVal::VarLong(v) => w.write_varlong(v),
        EntityDataVal::Float(v) => w.write_f32(v),
        EntityDataVal::String(s) => w.write_string(&s),
        EntityDataVal::Component(mut tag) => {
            if let Some(ref mut t) = tag
                && target <= Version::V1_21_9
            {
                text::downgrade_text_nbt(t, target);
            }
            write_nameless(w, tag.as_ref());
        }
        EntityDataVal::OptComponent(mut tag) => {
            w.write_bool(tag.is_some());
            if let Some(ref mut t) = tag {
                if target <= Version::V1_21_9 {
                    text::downgrade_text_nbt(t, target);
                }
                write_nameless(w, Some(t));
            }
        }
        EntityDataVal::Item(bytes) => {
            let mut sr = BufReader::new(&bytes);
            items::translate_slot_n2o_with_pack(&mut sr, w, target, pack_opts)?;
        }
        EntityDataVal::Bool(b) => w.write_bool(b),
        EntityDataVal::Rotations(r) | EntityDataVal::Vec3f(r) => {
            for f in r {
                w.write_f32(f);
            }
        }
        EntityDataVal::BlockPos(p) => w.write_i64(p),
        EntityDataVal::OptBlockPos(p) => {
            w.write_bool(p.is_some());
            if let Some(v) = p {
                w.write_i64(v);
            }
        }
        EntityDataVal::OptUuid(u) => {
            w.write_bool(u.is_some());
            if let Some(bytes) = u {
                w.write_bytes(&bytes);
            }
        }
        EntityDataVal::BlockState(st) => {
            w.write_varint(mappings::remap_block_state(st, target));
        }
        EntityDataVal::OptBlockState(st) => {
            if st == 0 {
                w.write_varint(0);
            } else {
                w.write_varint(mappings::remap_block_state(st, target));
            }
        }
        EntityDataVal::Particle(bytes) => {
            let mut pr = BufReader::new(&bytes);
            particles::translate_particle_n2o_with_pack(&mut pr, w, target, pack_opts)?;
        }
        EntityDataVal::Particles(list) => {
            w.write_varint(list.len() as i32);
            for bytes in list {
                let mut pr = BufReader::new(&bytes);
                particles::translate_particle_n2o_with_pack(&mut pr, w, target, pack_opts)?;
            }
        }
        EntityDataVal::VillagerData(d) => {
            for v in d {
                w.write_varint(v);
            }
        }
        EntityDataVal::RegistryVarInt(v) => {
            if target <= Version::V1_21_4 {
                match orig_type_id {
                    // CatVariant: Pumpkin 26.4 alphabetical order -> 1.21.4 registry order
                    21 => {
                        const CAT_26_4_TO_1_21_4: [i32; 11] = [10, 1, 4, 5, 9, 6, 7, 2, 3, 0, 8];
                        let mapped = usize::try_from(v)
                            .ok()
                            .and_then(|i| CAT_26_4_TO_1_21_4.get(i).copied())
                            .unwrap_or(1);
                        w.write_varint(mapped);
                    }
                    // 1.21.4 WolfVariant is Holder (id + 1)
                    25 => w.write_varint(v + 1),
                    // FrogVariant: Pumpkin 26.4 (0=cold, 1=temperate, 2=warm) -> 1.21.4 (0=temperate, 1=warm, 2=cold)
                    27 => w.write_varint(match v {
                        0 => 2,
                        1 => 0,
                        2 => 1,
                        _ => 0,
                    }),
                    _ => w.write_varint(v),
                }
            } else {
                w.write_varint(v);
            }
        }
        EntityDataVal::OptGlobalPos(gp) => {
            w.write_bool(gp.is_some());
            if let Some((dim, pos)) = gp {
                w.write_string(&dim);
                w.write_i64(pos);
            }
        }
        EntityDataVal::PaintingVariant(raw, inline) => {
            w.write_varint(raw);
            if raw == 0
                && let Some((pw, ph, asset, mut title, mut author)) = inline
            {
                w.write_i32(pw);
                w.write_i32(ph);
                w.write_string(&asset);
                w.write_bool(title.is_some());
                if let Some(ref mut t) = title {
                    if target <= Version::V1_21_9 {
                        text::downgrade_text_nbt(t, target);
                    }
                    write_nameless(w, Some(t));
                }
                w.write_bool(author.is_some());
                if let Some(ref mut a) = author {
                    if target <= Version::V1_21_9 {
                        text::downgrade_text_nbt(a, target);
                    }
                    write_nameless(w, Some(a));
                }
            }
        }
        EntityDataVal::Quaternion(q) => {
            for f in q {
                w.write_f32(f);
            }
        }
        EntityDataVal::Profile(bytes) => {
            w.write_bytes(&bytes);
        }
        EntityDataVal::LegacyCompound(tag) => {
            write_nameless(w, tag.as_ref());
        }
    }
    Ok(())
}

pub fn translate_add_entity(
    mapped_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let uuid = r.read_uuid()?;
    let type_26_4 = r.read_varint()?;
    let x = r.read_f64()?;
    let y = r.read_f64()?;
    let z = r.read_f64()?;
    let vel = r.read_lp_vec3()?;
    let pitch = r.read_i8()?;
    let yaw = r.read_i8()?;
    let head_yaw = r.read_i8()?;
    let data = r.read_varint()?;

    conn.entity_types.insert(entity_id, type_26_4);

    // 1.21.4: experience_orb is a separate packet (ADD_EXPERIENCE_ORB = 2)
    if target <= Version::V1_21_4 && type_26_4 == entity_26_4::EXPERIENCE_ORB {
        let mut w = BufWriter::new();
        w.write_varint(entity_id);
        w.write_f64(x);
        w.write_f64(y);
        w.write_f64(z);
        w.write_i16(data as i16);
        return Ok(PacketAction::Rewrite {
            packet_id: 2, // 1.21.4 ADD_EXPERIENCE_ORB
            payload: w.into_vec(),
            extras: Vec::new(),
        });
    }

    let mapped_type = mappings::remap_entity(type_26_4, target);
    let safe_type = if mapped_type >= 0 { mapped_type } else { 0 };

    let mut out_vel = vel;
    let mut out_data = data;
    let mut extras = Vec::new();

    if type_26_4 == entity_26_4::CUSHION && target <= Version::V26_2 {
        out_vel = [0.0, 0.0, 0.0];
        out_data = mappings::remap_block_state(WHITE_CARPET_STATE_26_4, target);
        if let Some(sed_id) = mappings::remap_cb_play(cb_play::SET_ENTITY_DATA, target) {
            let mut ew = BufWriter::new();
            ew.write_varint(entity_id);
            ew.write_u8(5); // NoGravity
            ew.write_varint(8); // Bool
            ew.write_bool(true);
            ew.write_u8(0xFF);
            extras.push(ExtraPacket {
                packet_id: sed_id,
                payload: ew.into_vec(),
            });
        }
    } else if type_26_4 == entity_26_4::FALLING_BLOCK {
        out_data = mappings::remap_block_state(data, target);
    }

    let mut w = BufWriter::new();
    w.write_varint(entity_id);
    w.write_bytes(&uuid);
    w.write_varint(safe_type);
    w.write_f64(x);
    w.write_f64(y);
    w.write_f64(z);
    if target >= Version::V1_21_9 {
        w.write_lp_vec3(out_vel);
        w.write_i8(pitch);
        w.write_i8(yaw);
        w.write_i8(head_yaw);
        w.write_varint(out_data);
    } else {
        w.write_i8(pitch);
        w.write_i8(yaw);
        w.write_i8(head_yaw);
        w.write_varint(out_data);
        w.write_i16(vel_to_legacy_i16(out_vel[0]));
        w.write_i16(vel_to_legacy_i16(out_vel[1]));
        w.write_i16(vel_to_legacy_i16(out_vel[2]));
    }

    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras,
    })
}

pub fn translate_set_entity_motion(
    mapped_id: i32,
    payload: &[u8],
    conn: &ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    if target <= Version::V26_2
        && conn.entity_types.get(&entity_id).copied() == Some(entity_26_4::CUSHION)
    {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    if target >= Version::V1_21_9 {
        return Ok(PacketAction::Rewrite {
            packet_id: mapped_id,
            payload: payload.to_vec(),
            extras: Vec::new(),
        });
    }
    let vel = r.read_lp_vec3()?;
    let mut w = BufWriter::new();
    w.write_varint(entity_id);
    w.write_i16(vel_to_legacy_i16(vel[0]));
    w.write_i16(vel_to_legacy_i16(vel[1]));
    w.write_i16(vel_to_legacy_i16(vel[2]));
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn read_move_deltas(
    r: &mut BufReader<'_>,
    target: Version,
) -> Result<(bool, [i16; 3], Vec<u8>), CodecError> {
    let props = r.read_varint()?;
    let on_ground = (props & 1) != 0;
    let steps = (props as u32) >> 1;
    if target >= Version::V26_3 {
        let mut out = BufWriter::new();
        out.write_varint(props);
        if steps > 0 {
            let _start_imm = r.read_bool()?;
            for _ in 0..steps {
                out.write_varint(r.read_varint()?);
                out.write_i16(r.read_i16()?);
                out.write_i16(r.read_i16()?);
                out.write_i16(r.read_i16()?);
            }
        } else {
            out.write_i16(r.read_i16()?);
            out.write_i16(r.read_i16()?);
            out.write_i16(r.read_i16()?);
        }
        return Ok((on_ground, [0; 3], out.into_vec()));
    }
    if steps == 0 {
        let dx = r.read_i16()?;
        let dy = r.read_i16()?;
        let dz = r.read_i16()?;
        return Ok((on_ground, [dx, dy, dz], Vec::new()));
    }
    let _start_imm = r.read_bool()?;
    let (mut dx, mut dy, mut dz) = (0i32, 0i32, 0i32);
    for _ in 0..steps {
        let _delay = r.read_varint()?;
        dx += i32::from(r.read_i16()?);
        dy += i32::from(r.read_i16()?);
        dz += i32::from(r.read_i16()?);
    }
    Ok((
        on_ground,
        [
            dx.clamp(-32768, 32767) as i16,
            dy.clamp(-32768, 32767) as i16,
            dz.clamp(-32768, 32767) as i16,
        ],
        Vec::new(),
    ))
}

pub fn translate_move_entity_pos(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let (on_ground, deltas, pass_26_3) = read_move_deltas(&mut r, target)?;
    let mut w = BufWriter::new();
    w.write_varint(entity_id);
    if target >= Version::V26_3 {
        w.write_bytes(&pass_26_3);
    } else {
        w.write_i16(deltas[0]);
        w.write_i16(deltas[1]);
        w.write_i16(deltas[2]);
        w.write_bool(on_ground);
    }
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_move_entity_pos_rot(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let (on_ground, deltas, pass_26_3) = read_move_deltas(&mut r, target)?;
    let yaw = r.read_i8()?;
    let pitch = r.read_i8()?;
    let mut w = BufWriter::new();
    w.write_varint(entity_id);
    if target >= Version::V26_3 {
        w.write_bytes(&pass_26_3);
        w.write_i8(yaw);
        w.write_i8(pitch);
    } else {
        w.write_i16(deltas[0]);
        w.write_i16(deltas[1]);
        w.write_i16(deltas[2]);
        w.write_i8(yaw);
        w.write_i8(pitch);
        w.write_bool(on_ground);
    }
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_move_entity_rot(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target >= Version::V26_3 {
        return Ok(PacketAction::Rewrite {
            packet_id: mapped_id,
            payload: payload.to_vec(),
            extras: Vec::new(),
        });
    }
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let on_ground = r.read_bool()?;
    let yaw = r.read_i8()?;
    let pitch = r.read_i8()?;
    let mut w = BufWriter::new();
    w.write_varint(entity_id);
    w.write_i8(yaw);
    w.write_i8(pitch);
    w.write_bool(on_ground);
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_entity_position_sync(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let path_type = r.read_varint()?;
    let mut steps_vec = Vec::new();
    let (mut x, mut y, mut z) = (0.0, 0.0, 0.0);
    let (mut px, mut py, mut pz) = (0.0, 0.0, 0.0);
    let mut tick_offset = 0;

    if path_type == 1 {
        let steps = r.read_varint_len("eps_steps")?;
        for _ in 0..steps {
            px = x;
            py = y;
            pz = z;
            x = r.read_f64()?;
            y = r.read_f64()?;
            z = r.read_f64()?;
            tick_offset = r.read_varint()?;
            steps_vec.push((x, y, z, tick_offset));
        }
        let _start_imm = r.read_bool()?;
    } else {
        x = r.read_f64()?;
        y = r.read_f64()?;
        z = r.read_f64()?;
    }

    let yaw = r.read_f32()?;
    let pitch = r.read_f32()?;
    let head_yaw = r.read_f32()?;
    let on_ground = r.read_bool()?;

    let mut w = BufWriter::new();
    w.write_varint(entity_id);
    if target >= Version::V26_3 {
        w.write_varint(path_type);
        if path_type == 1 {
            w.write_varint(steps_vec.len() as i32);
            for (sx, sy, sz, t) in steps_vec {
                w.write_f64(sx);
                w.write_f64(sy);
                w.write_f64(sz);
                w.write_varint(t);
            }
        } else {
            w.write_f64(x);
            w.write_f64(y);
            w.write_f64(z);
        }
        w.write_f32(yaw);
        w.write_f32(pitch);
        w.write_bool(on_ground);
    } else {
        w.write_f64(x);
        w.write_f64(y);
        w.write_f64(z);
        if path_type == 1 && steps_vec.len() > 1 && tick_offset > 0 {
            let t = f64::from(tick_offset);
            w.write_f64((x - px) / t);
            w.write_f64((y - py) / t);
            w.write_f64((z - pz) / t);
        } else {
            w.write_f64(0.0);
            w.write_f64(0.0);
            w.write_f64(0.0);
        }
        w.write_f32(yaw);
        w.write_f32(pitch);
        w.write_bool(on_ground);
    }

    let mut extras = Vec::new();
    if let Some(rot_head_id) = mappings::remap_cb_play(cb_play::ROTATE_HEAD, target) {
        let mut hw = BufWriter::new();
        hw.write_varint(entity_id);
        hw.write_i8((head_yaw * 256.0 / 360.0).floor() as i8);
        extras.push(ExtraPacket {
            packet_id: rot_head_id,
            payload: hw.into_vec(),
        });
    }

    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras,
    })
}

pub fn translate_animate(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target >= Version::V26_3 {
        return Ok(PacketAction::Rewrite {
            packet_id: mapped_id,
            payload: payload.to_vec(),
            extras: Vec::new(),
        });
    }
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let action = r.read_u8()?;
    let mapped_action = match action {
        0 => 2,
        1 => 4,
        2 => 5,
        other => other,
    };
    let mut w = BufWriter::new();
    w.write_varint(entity_id);
    w.write_u8(mapped_action);
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_swing_animation(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target >= Version::V26_3 {
        return Ok(PacketAction::Rewrite {
            packet_id: mapped_id,
            payload: payload.to_vec(),
            extras: Vec::new(),
        });
    }
    let Some(animate_id) = mappings::remap_cb_play(cb_play::ANIMATE, target) else {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    };
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let hand = r.read_varint()?;
    let swing_type = r.read_varint()?;
    let _duration = r.read_varint()?;
    if swing_type == 0 {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    let mut w = BufWriter::new();
    w.write_varint(entity_id);
    w.write_u8(if hand == 0 { 0 } else { 3 });
    Ok(PacketAction::Rewrite {
        packet_id: animate_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_set_equipment(
    mapped_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    let pack_opts = conn.item_pack_options();
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;

    let mut entries: Vec<(u8, Vec<u8>)> = Vec::new();
    let mut saddle_update: Option<bool> = None;

    loop {
        let slot_byte = r.read_u8()?;
        let has_more = (slot_byte & 0x80) != 0;
        let slot_id = slot_byte & 0x7F;
        let mut item_w = BufWriter::new();
        let count_peek = r.remaining_slice().first().copied().unwrap_or(0);
        items::translate_slot_n2o_with_pack(&mut r, &mut item_w, target, pack_opts)?;
        let item_bytes = item_w.into_vec();
        let is_non_empty = count_peek > 0 && item_bytes != [0];

        if target <= Version::V1_21_4 && slot_id == 7 {
            saddle_update = Some(is_non_empty);
        } else {
            entries.push((slot_id, item_bytes));
        }

        if !has_more {
            break;
        }
    }

    let mut extras = Vec::new();
    if let Some(saddled) = saddle_update {
        if saddled {
            conn.saddled_entities.insert(entity_id);
        } else {
            conn.saddled_entities.remove(&entity_id);
        }
        if let Some(&et) = conn.entity_types.get(&entity_id)
            && let Some(sed_id) = mappings::remap_cb_play(cb_play::SET_ENTITY_DATA, target)
        {
            let mut ew = BufWriter::new();
            ew.write_varint(entity_id);
            let mut wrote = false;
            if et == entity_26_4::PIG {
                ew.write_u8(17);
                ew.write_varint(8); // Bool
                ew.write_bool(saddled);
                wrote = true;
            } else if et == entity_26_4::STRIDER {
                ew.write_u8(19);
                ew.write_varint(8);
                ew.write_bool(saddled);
                wrote = true;
            } else if entity_26_4::ABSTRACT_HORSE.contains(&et) {
                ew.write_u8(17);
                ew.write_varint(0); // Byte
                ew.write_i8(if saddled { 0x04 } else { 0x00 });
                wrote = true;
            }
            if wrote {
                ew.write_u8(0xFF);
                extras.push(ExtraPacket {
                    packet_id: sed_id,
                    payload: ew.into_vec(),
                });
            }
        }
    }

    if entries.is_empty() {
        return Ok(PacketAction::Cancel { extras });
    }

    let mut w = BufWriter::new();
    w.write_varint(entity_id);
    let last_idx = entries.len() - 1;
    for (idx, (slot_id, item_bytes)) in entries.into_iter().enumerate() {
        let byte = if idx < last_idx {
            slot_id | 0x80
        } else {
            slot_id
        };
        w.write_u8(byte);
        w.write_bytes(&item_bytes);
    }

    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras,
    })
}

fn shift_indices_down(entries: &mut Vec<(u8, i32, EntityDataVal)>, threshold: u8) {
    entries.retain(|(idx, _, _)| *idx != threshold);
    for (idx, _, _) in entries.iter_mut() {
        if *idx > threshold {
            *idx -= 1;
        }
    }
}

fn shift_indices_up(entries: &mut [(u8, i32, EntityDataVal)], threshold: u8) {
    for (idx, _, _) in entries.iter_mut() {
        if *idx >= threshold {
            *idx = idx.saturating_add(1);
        }
    }
}

pub fn translate_set_entity_data(
    mapped_id: i32,
    payload: &[u8],
    conn: &ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let entity_type = conn.entity_types.get(&entity_id).copied().unwrap_or(-1);

    let mut entries: Vec<(u8, i32, EntityDataVal)> = Vec::new();
    loop {
        let idx = r.read_u8()?;
        if idx == 0xFF {
            break;
        }
        let type_id = r.read_varint()?;
        let val = read_entity_data_value(&mut r, type_id)?;
        entries.push((idx, type_id, val));
    }

    // Apply descending-hop metadata transformations (26.4 -> target)
    // 26.4 -> 26.3
    if target <= Version::V26_3 && entity_26_4::ZOMBIE_SUBCLASS.contains(&entity_type) {
        shift_indices_down(&mut entries, 19); // frostbite_conversion
    }

    // 26.3 -> 26.2
    if target <= Version::V26_2 && entity_type == entity_26_4::CUSHION {
        entries.retain(|(idx, _, _)| *idx <= 7);
    }

    // 26.2 -> 26.1
    if target <= Version::V26_1 && entity_26_4::ABSTRACT_CUBE_MOB.contains(&entity_type) {
        if entity_type == entity_26_4::SULFUR_CUBE {
            entries.retain(|(idx, _, _)| *idx != 19 && *idx != 20);
        }
        shift_indices_down(&mut entries, 17); // age_locked
        shift_indices_down(&mut entries, 16); // baby
    }

    // 26.1 -> 1.21.11
    if target <= Version::V1_21_11 {
        if entity_type == entity_26_4::VILLAGER {
            shift_indices_down(&mut entries, 20);
        } else if entity_type == entity_26_4::ZOMBIE_VILLAGER {
            shift_indices_down(&mut entries, 21);
        } else if entity_type == entity_26_4::CAT {
            entries.retain(|(idx, _, _)| *idx != 24);
        } else if entity_type == entity_26_4::CHICKEN || entity_type == entity_26_4::COW {
            entries.retain(|(idx, _, _)| *idx != 19);
        } else if entity_type == entity_26_4::PIG {
            entries.retain(|(idx, _, _)| *idx != 20);
        }
        if entity_type == entity_26_4::TADPOLE || entity_26_4::AGEABLE_26_1.contains(&entity_type) {
            shift_indices_down(&mut entries, 17); // age_locked
        }
    }

    // 1.21.11 -> 1.21.9
    if target <= Version::V1_21_9 {
        if entity_26_4::AVATAR.contains(&entity_type) {
            for (idx, tid, val) in &mut entries {
                if *idx == 15
                    && let EntityDataVal::HumanoidArm(arm) = val
                {
                    *tid = 0;
                    *val = EntityDataVal::Byte(*arm as i8);
                }
            }
        }
        if entity_type == entity_26_4::WOLF || entity_type == entity_26_4::BEE {
            let anger_idx = if entity_type == entity_26_4::WOLF {
                21
            } else {
                18
            };
            for (idx, tid, val) in &mut entries {
                if *idx == anger_idx
                    && let EntityDataVal::VarLong(end_tick) = val
                {
                    let rem = (*end_tick - conn.game_time).max(0) as i32;
                    *tid = 1;
                    *val = EntityDataVal::VarInt(rem);
                }
            }
        }
        if entity_26_4::ABSTRACT_NAUTILUS.contains(&entity_type) {
            entries.retain(|(idx, _, _)| *idx < 17 || *idx > 20);
        }
    }

    // 1.21.9 -> 1.21.7
    if target <= Version::V1_21_7 {
        if entity_type == entity_26_4::PLAYER {
            for (idx, tid, val) in &mut entries {
                match *idx {
                    15 => *idx = 18, // main_hand
                    16 => *idx = 17, // skin_parts
                    17 => *idx = 15, // absorption
                    18 => *idx = 16, // score
                    19 | 20 => {
                        if let EntityDataVal::OptVarInt(v) = val {
                            let tag = if *v > 0 {
                                let mut c = NbtTag::empty_compound();
                                c.insert("id", NbtTag::String("minecraft:parrot".to_owned()));
                                c.insert("Variant", NbtTag::Int(*v - 1));
                                c
                            } else {
                                NbtTag::empty_compound()
                            };
                            *tid = 16;
                            *val = EntityDataVal::LegacyCompound(Some(tag));
                        }
                    }
                    _ => {}
                }
            }
        } else if entity_type == entity_26_4::MANNEQUIN {
            entries.retain(|(idx, _, _)| *idx != 17 && *idx != 18 && *idx != 19);
            for (idx, _, _) in &mut entries {
                if *idx == 15 {
                    *idx = 18;
                } else if *idx == 16 {
                    *idx = 17;
                }
            }
        } else if entity_type == entity_26_4::COPPER_GOLEM {
            entries.retain(|(idx, _, _)| *idx != 16 && *idx != 17);
        }
    }

    // 1.21.6 -> 1.21.5
    if target <= Version::V1_21_5 {
        if entity_26_4::HANGING_ENTITY.contains(&entity_type) {
            shift_indices_down(&mut entries, 8);
        }
        if entity_type == entity_26_4::HAPPY_GHAST {
            entries.retain(|(idx, _, _)| !matches!(*idx, 16..=18));
        }
    }

    // 1.21.5 -> 1.21.4
    if target <= Version::V1_21_4 {
        if entity_type == entity_26_4::EXPERIENCE_ORB {
            entries.retain(|(idx, _, _)| *idx != 8);
        }
        if entity_26_4::ABSTRACT_MINECART.contains(&entity_type) {
            let mut has_custom = false;
            entries.retain_mut(|(idx, tid, val)| {
                if *idx == 11
                    && let EntityDataVal::OptBlockState(st) = *val
                {
                    if st == 0 {
                        return false;
                    }
                    has_custom = true;
                    let mapped = mappings::remap_block_state(st, target);
                    *tid = 1;
                    *val = EntityDataVal::VarInt(mapped);
                }
                true
            });
            shift_indices_up(&mut entries, 13);
            if has_custom {
                entries.push((13, 8, EntityDataVal::Bool(true)));
            }
        }
        if entity_type == entity_26_4::MOOSHROOM {
            for (idx, tid, val) in &mut entries {
                if *idx == 17
                    && let EntityDataVal::VarInt(v) = val
                {
                    let s = if *v == 1 { "brown" } else { "red" };
                    *tid = 4;
                    *val = EntityDataVal::String(s.to_owned());
                }
            }
        }
        if entity_26_4::ABSTRACT_HORSE.contains(&entity_type)
            && conn.saddled_entities.contains(&entity_id)
        {
            for (idx, _, val) in &mut entries {
                if *idx == 17
                    && let EntityDataVal::Byte(flags) = val
                {
                    *flags |= 0x04;
                }
            }
        }
        if entity_type == entity_26_4::PIG {
            entries.retain(|(idx, _, _)| *idx != 18); // pig variant
            shift_indices_up(&mut entries, 17);
            entries.push((
                17,
                8,
                EntityDataVal::Bool(conn.saddled_entities.contains(&entity_id)),
            ));
        }
        if entity_type == entity_26_4::STRIDER {
            shift_indices_up(&mut entries, 19);
            entries.push((
                19,
                8,
                EntityDataVal::Bool(conn.saddled_entities.contains(&entity_id)),
            ));
        }
        if entity_type == entity_26_4::DOLPHIN {
            shift_indices_up(&mut entries, 17);
        }
        if entity_type == entity_26_4::TURTLE {
            shift_indices_up(&mut entries, 17);
        }
        if entity_type == entity_26_4::CHICKEN || entity_type == entity_26_4::COW {
            entries.retain(|(idx, _, _)| *idx != 17);
        }
        if entity_type == entity_26_4::WOLF {
            entries.retain(|(idx, _, _)| *idx != 23);
        }
    }

    let pack_opts = conn.item_pack_options();
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(entity_id);
    for (idx, orig_tid, val) in entries {
        write_entity_data_entry(&mut w, idx, orig_tid, val, target, pack_opts)?;
    }
    w.write_u8(0xFF);

    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_update_attributes(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let prop_count = r.read_varint_len("attr_count")?;
    let mut out_props = Vec::with_capacity(prop_count);

    for _ in 0..prop_count {
        let attr_id = r.read_varint()?;
        let base = r.read_f64()?;
        let mod_count = r.read_varint_len("attr_mods")?;
        let mut mods = Vec::with_capacity(mod_count);
        for _ in 0..mod_count {
            let id = r.read_string()?;
            let amount = r.read_f64()?;
            let op = r.read_i8()?;
            mods.push((id, amount, op));
        }
        let mapped_attr = mappings::remap_attribute(attr_id, target);
        if mapped_attr >= 0 {
            out_props.push((mapped_attr, base, mods));
        }
    }

    let mut w = BufWriter::new();
    w.write_varint(entity_id);
    w.write_varint(out_props.len() as i32);
    for (attr_id, base, mods) in out_props {
        w.write_varint(attr_id);
        w.write_f64(base);
        w.write_varint(mods.len() as i32);
        for (id, amount, op) in mods {
            w.write_string(&id);
            w.write_f64(amount);
            w.write_i8(op);
        }
    }

    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_update_mob_effect(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let effect_id = r.read_varint()?;
    let mapped_eff = mappings::remap_mob_effect(effect_id, target);
    if mapped_eff < 0 {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    let amp = r.read_varint()?;
    let dur = r.read_varint()?;
    let mut flags = r.read_i8()?;
    if target <= Version::V1_21_4 {
        flags &= !0x08;
    }
    let mut w = BufWriter::new();
    w.write_varint(entity_id);
    w.write_varint(mapped_eff);
    w.write_varint(amp);
    w.write_varint(dur);
    w.write_i8(flags);
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_remove_mob_effect(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let effect_id = r.read_varint()?;
    let mapped_eff = mappings::remap_mob_effect(effect_id, target);
    if mapped_eff < 0 {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    let mut w = BufWriter::new();
    w.write_varint(entity_id);
    w.write_varint(mapped_eff);
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_remove_entities(
    mapped_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let count = r.read_varint_len("remove_entities")?;
    for _ in 0..count {
        let eid = r.read_varint()?;
        conn.entity_types.remove(&eid);
        conn.saddled_entities.remove(&eid);
    }
    let _ = nbt_to_text_json;
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: payload.to_vec(),
        extras: Vec::new(),
    })
}
