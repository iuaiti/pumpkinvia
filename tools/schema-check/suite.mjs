#!/usr/bin/env node
// Cross-version wire-schema test suite for PumpkinVia.
// Drives `pumpkinvia-xlate` across all 10 client versions (1.21.4 .. 26.4) and
// validates translated Login, Configuration, and Play clientbound packets against
// real `minecraft-data` ProtoDef schemas for every version minecraft-data ships
// (1.21.4, 1.21.5, 1.21.6, 1.21.8, 1.21.9, 1.21.11, 26.1), plus serverbound and
// diagnostics assertions across all 10 versions.

import { spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parsePacket, readVarInt, scanFrames } from './validate.mjs'

const HERE = dirname(fileURLToPath(import.meta.url))
const REPO_ROOT = resolve(HERE, '..', '..')
const XLATE_BIN = process.env.PUMPKINVIA_XLATE || resolve(REPO_ROOT, 'target', 'debug', 'pumpkinvia-xlate')

const VERSIONS = [
  { label: '1.21.4', proto: 769, mcData: '1.21.4', sbSetGameRule: null, sbCustomPayloadPlay: 20 },
  { label: '1.21.5', proto: 770, mcData: '1.21.5', sbSetGameRule: null, sbCustomPayloadPlay: 20 },
  { label: '1.21.6', proto: 771, mcData: '1.21.6', sbSetGameRule: null, sbCustomPayloadPlay: 21 },
  { label: '1.21.7/8', proto: 772, mcData: '1.21.8', sbSetGameRule: null, sbCustomPayloadPlay: 21 },
  { label: '1.21.9/10', proto: 773, mcData: '1.21.9', sbSetGameRule: null, sbCustomPayloadPlay: 21 },
  { label: '1.21.11', proto: 774, mcData: '1.21.11', sbSetGameRule: null, sbCustomPayloadPlay: 21 },
  { label: '26.1', proto: 775, mcData: '26.1', sbSetGameRule: 57, sbCustomPayloadPlay: 22 },
  { label: '26.2', proto: 776, mcData: null, sbSetGameRule: 57, sbCustomPayloadPlay: 22 },
  { label: '26.3', proto: 777, mcData: null, sbSetGameRule: 58, sbCustomPayloadPlay: 22 },
  { label: '26.4', proto: 778, mcData: null, sbSetGameRule: 58, sbCustomPayloadPlay: 22 }
]

class Buf {
  constructor () {
    this.chunks = []
  }

  u8 (v) {
    this.chunks.push(Buffer.from([v & 0xff]))
    return this
  }

  i8 (v) {
    const b = Buffer.alloc(1)
    b.writeInt8(v, 0)
    this.chunks.push(b)
    return this
  }

  bool (v) {
    return this.u8(v ? 1 : 0)
  }

  i16 (v) {
    const b = Buffer.alloc(2)
    b.writeInt16BE(v, 0)
    this.chunks.push(b)
    return this
  }

  u16 (v) {
    const b = Buffer.alloc(2)
    b.writeUInt16BE(v, 0)
    this.chunks.push(b)
    return this
  }

  i32 (v) {
    const b = Buffer.alloc(4)
    b.writeInt32BE(v, 0)
    this.chunks.push(b)
    return this
  }

  i64 (v) {
    const b = Buffer.alloc(8)
    b.writeBigInt64BE(BigInt(v), 0)
    this.chunks.push(b)
    return this
  }

  f32 (v) {
    const b = Buffer.alloc(4)
    b.writeFloatBE(v, 0)
    this.chunks.push(b)
    return this
  }

  f64 (v) {
    const b = Buffer.alloc(8)
    b.writeDoubleBE(v, 0)
    this.chunks.push(b)
    return this
  }

  bytes (b) {
    this.chunks.push(Buffer.from(b))
    return this
  }

  varint (v) {
    let u = v >>> 0
    const out = []
    for (;;) {
      let byte = u & 0x7f
      u >>>= 7
      if (u !== 0) byte |= 0x80
      out.push(byte)
      if (u === 0) break
    }
    this.chunks.push(Buffer.from(out))
    return this
  }

  varlong (v) {
    let u = BigInt.asUintN(64, BigInt(v))
    const out = []
    for (;;) {
      let byte = Number(u & 0x7fn)
      u >>= 7n
      if (u !== 0n) byte |= 0x80
      out.push(byte)
      if (u === 0n) break
    }
    this.chunks.push(Buffer.from(out))
    return this
  }

  str (s) {
    const raw = Buffer.from(s, 'utf8')
    this.varint(raw.length)
    this.chunks.push(raw)
    return this
  }

  byteArray (b) {
    const raw = Buffer.from(b)
    this.varint(raw.length)
    this.chunks.push(raw)
    return this
  }

  toBuffer () {
    return Buffer.concat(this.chunks)
  }
}

function framePacket (packetId, payloadBuf) {
  const body = new Buf().varint(packetId).bytes(payloadBuf).toBuffer()
  return new Buf().varint(body.length).bytes(body).toBuffer()
}

function encodeBlockPos (x, y, z) {
  const bx = BigInt(x) & 0x3ffffffn
  const bz = BigInt(z) & 0x3ffffffn
  const by = BigInt(y) & 0xfffn
  return BigInt.asIntN(64, (bx << 38n) | (bz << 12n) | by)
}

function encodeSectionPos (sx, sy, sz) {
  const bx = BigInt(sx) & 0x3fffffn
  const bz = BigInt(sz) & 0x3fffffn
  const by = BigInt(sy) & 0xfffffn
  return BigInt.asIntN(64, (bx << 42n) | (bz << 20n) | by)
}

// Minimal nameless NBT compound encoder for fixture packets.
function nbtKey (buf, typeId, name) {
  buf.u8(typeId)
  const raw = Buffer.from(name, 'utf8')
  buf.u16(raw.length)
  buf.bytes(raw)
}

function nbtStringVal (buf, value) {
  const raw = Buffer.from(value, 'utf8')
  buf.u16(raw.length)
  buf.bytes(raw)
}

function nbtCompound (writerFn) {
  const b = new Buf()
  b.u8(10) // TAG_Compound (nameless root)
  writerFn({
    byte: (k, v) => { nbtKey(b, 1, k); b.i8(v) },
    int: (k, v) => { nbtKey(b, 3, k); b.i32(v) },
    float: (k, v) => { nbtKey(b, 5, k); b.f32(v) },
    double: (k, v) => { nbtKey(b, 6, k); b.f64(v) },
    str: (k, v) => { nbtKey(b, 8, k); nbtStringVal(b, v) },
    compound: (k, fn) => {
      nbtKey(b, 10, k)
      const sub = nbtCompound(fn)
      b.bytes(sub.subarray(1)) // strip leading TAG_Compound byte
    }
  })
  b.u8(0) // TAG_End
  return b.toBuffer()
}

function buildFullClientboundStream () {
  const frames = []

  // --- LOGIN (26.4.1 host) ---
  // 2: login_finished (uuid, username, props, session_id, options)
  frames.push(framePacket(2, new Buf()
    .bytes(Buffer.alloc(16, 0x11))
    .str('SchemaTester')
    .varint(0)
    .bytes(Buffer.alloc(16, 0x22))
    .u8(0)
    .toBuffer()))

  // 3: login_compression (note: placed BEFORE login_finished? Wait: with --auto-state,
  // login_finished advances to Config! So place login_compression and apply_options BEFORE login_finished.)
  const loginFrames = [
    framePacket(3, new Buf().varint(256).toBuffer()),
    framePacket(6, new Buf().u8(1).toBuffer()), // apply_options (26.4+, dropped <= 26.3)
    frames[0] // login_finished -> transitions to Config
  ]

  // --- CONFIGURATION (26.4.1 host) ---
  const configFrames = []

  // 15: select_known_packs
  configFrames.push(framePacket(15, new Buf()
    .varint(1)
    .str('minecraft')
    .str('core')
    .str('26.4.1')
    .toBuffer()))

  // 7: registry_data - dimension_type (overworld)
  const overworldNbt = nbtCompound(t => {
    t.byte('has_skylight', 1)
    t.byte('has_ceiling', 0)
    t.byte('has_fixed_time', 0)
    t.double('coordinate_scale', 1.0)
    t.int('min_y', -64)
    t.int('height', 384)
    t.int('logical_height', 384)
    t.str('infiniburn', '#minecraft:infiniburn_overworld')
    t.float('ambient_light', 0.0)
    t.int('monster_spawn_light_level', 0)
    t.int('monster_spawn_block_light_limit', 0)
    t.str('skybox', 'overworld')
    t.str('cardinal_light', 'default')
    t.byte('has_ender_dragon_fight', 0)
    t.compound('attributes', () => {})
    t.str('timelines', '#minecraft:in_overworld')
  })
  configFrames.push(framePacket(7, new Buf()
    .str('minecraft:dimension_type')
    .varint(1)
    .str('minecraft:overworld')
    .bool(true)
    .bytes(overworldNbt)
    .toBuffer()))

  // 7: registry_data - worldgen/biome
  const biomeNbt = nbtCompound(t => {
    t.byte('has_precipitation', 1)
    t.float('temperature', 0.8)
    t.float('downfall', 0.4)
    t.compound('effects', e => {
      e.int('water_color', 4159204)
    })
    t.compound('attributes', () => {})
  })
  configFrames.push(framePacket(7, new Buf()
    .str('minecraft:worldgen/biome')
    .varint(2)
    .str('minecraft:plains').bool(true).bytes(biomeNbt)
    .str('minecraft:cherry_grove').bool(true).bytes(biomeNbt)
    .toBuffer()))

  // 7: registry_data - wolf_variant (with baby_assets)
  const wolfNbt = nbtCompound(t => {
    t.compound('assets', a => {
      a.str('wild', 'minecraft:entity/wolf/wolf')
      a.str('tame', 'minecraft:entity/wolf/wolf_tame')
      a.str('angry', 'minecraft:entity/wolf/wolf_angry')
    })
    t.compound('baby_assets', a => {
      a.str('wild', 'minecraft:entity/wolf/wolf_baby')
      a.str('tame', 'minecraft:entity/wolf/wolf_baby_tame')
      a.str('angry', 'minecraft:entity/wolf/wolf_baby_angry')
    })
  })
  configFrames.push(framePacket(7, new Buf()
    .str('minecraft:wolf_variant')
    .varint(1)
    .str('minecraft:pale')
    .bool(true)
    .bytes(wolfNbt)
    .toBuffer()))

  // 7: registry_data - test_environment (26.1+ clock_time -> <=1.21.11 time_of_day; stripped on 1.21.4)
  const testEnvNbt = nbtCompound(t => {
    t.str('type', 'minecraft:clock_time')
    t.str('clock', 'minecraft:overworld')
    t.int('time', 1000)
  })
  configFrames.push(framePacket(7, new Buf()
    .str('minecraft:test_environment')
    .varint(1)
    .str('pumpkin:clock_env')
    .bool(true)
    .bytes(testEnvNbt)
    .toBuffer()))

  // 14: update_tags (block + item + potion with 26.4 IDs 46, 47)
  configFrames.push(framePacket(14, new Buf()
    .varint(3)
    .str('minecraft:block').varint(1).str('minecraft:mineable/pickaxe').varint(2).varint(1).varint(2)
    .str('minecraft:item').varint(1).str('minecraft:planks').varint(1).varint(1)
    .str('minecraft:potion').varint(1).str('minecraft:tradeable').varint(4).varint(0).varint(1).varint(46).varint(47)
    .toBuffer()))

  // 20: code_of_conduct (dropped <= 1.21.7, kept >= 1.21.9)
  configFrames.push(framePacket(20, new Buf().str('Be kind.').toBuffer()))

  // 3: finish_configuration -> transitions to Play
  configFrames.push(framePacket(3, Buffer.alloc(0)))

  // --- PLAY (26.4.1 host) ---
  const playFrames = []

  // 51: login
  playFrames.push(framePacket(51, new Buf()
    .i32(42) // entity_id
    .bool(false) // is_hardcore
    .varint(1).str('minecraft:overworld')
    .varint(20) // max_players
    .varint(10) // view_distance
    .varint(10) // simulation_distance
    .bool(false) // reduced_debug_info
    .bool(true) // enable_respawn_screen
    .bool(false) // limited_crafting
    .varint(0) // dim_type
    .str('minecraft:overworld') // dim_name
    .varint(0) // gamemode
    .varint(0) // prev_gamemode (opt varint 0 = -1)
    .bool(false) // is_flat
    .bool(false) // has_death_location
    .varint(0) // portal_cooldown
    .varint(63) // sealevel
    .bool(false) // online_mode (26.2+)
    .bool(false) // enforce_secure_chat
    .toBuffer()))

  // 97: set_chunk_cache_center, 98: set_chunk_cache_radius, 114: set_simulation_distance
  playFrames.push(framePacket(97, new Buf().varint(0).varint(0).toBuffer()))
  playFrames.push(framePacket(98, new Buf().varint(8).toBuffer()))
  playFrames.push(framePacket(114, new Buf().varint(8).toBuffer()))

  // 47: level_chunk_with_light (24 overworld sections, including 1 indirect palette section)
  const chunkSections = new Buf()
  for (let s = 0; s < 24; s++) {
    if (s === 4) {
      chunkSections.i16(2048).i16(0) // non_air, fluid_count
      chunkSections.u8(4).varint(3).varint(0).varint(1).varint(9) // 4 bpe indirect palette
      // 4096 blocks at 4 bpe = 16 blocks/long -> 256 longs
      chunkSections.bytes(Buffer.alloc(256 * 8, 0x10))
      chunkSections.u8(0).varint(0) // single biome (plains)
    } else {
      chunkSections.i16(0).i16(0)
      chunkSections.u8(0).varint(0) // single air block
      chunkSections.u8(0).varint(0) // single biome
    }
  }
  const chunkPayload = new Buf()
    .i32(0).i32(0) // chunk x, z
    .varint(1).varint(4).varint(37).bytes(Buffer.alloc(37 * 8, 0)) // heightmap MOTION_BLOCKING
    .byteArray(chunkSections.toBuffer())
    .varint(0) // block entities
    .varint(0).varint(0).varint(0).varint(0) // 4 empty 26.3+ byte-array bitsets
    .varint(0).varint(0) // sky + block light arrays
    .toBuffer()
  playFrames.push(framePacket(47, chunkPayload))

  // 9: block_update
  playFrames.push(framePacket(9, new Buf().i64(encodeBlockPos(0, 64, 0)).varint(1).toBuffer()))

  // 87: section_blocks_update
  playFrames.push(framePacket(87, new Buf()
    .i64(encodeSectionPos(0, 4, 0))
    .varint(1)
    .varlong((1n << 12n) | 0n)
    .toBuffer()))

  // 116: set_time (26.4 clock map)
  playFrames.push(framePacket(116, new Buf()
    .i64(1200)
    .varint(1)
    .varint(0)
    .varlong(6000)
    .f32(0.0)
    .f32(1.0)
    .toBuffer()))

  // 11: change_difficulty, 66: player_abilities, 108: set_held_slot
  playFrames.push(framePacket(11, new Buf().varint(2).bool(false).toBuffer()))
  playFrames.push(framePacket(66, new Buf().i8(0).f32(0.05).f32(0.1).toBuffer()))
  playFrames.push(framePacket(108, new Buf().varint(0).toBuffer()))

  // 107: set_health, 106: set_experience
  playFrames.push(framePacket(107, new Buf().f32(20.0).varint(20).f32(5.0).toBuffer()))
  playFrames.push(framePacket(106, new Buf().f32(0.5).varint(10).varint(100).toBuffer()))

  // 100: set_default_spawn_position
  playFrames.push(framePacket(100, new Buf()
    .str('minecraft:overworld')
    .i64(encodeBlockPos(0, 64, 0))
    .f32(0.0)
    .f32(0.0)
    .toBuffer()))

  // 74: player_position
  playFrames.push(framePacket(74, new Buf()
    .varint(1)
    .f64(0.5).f64(64.0).f64(0.5)
    .f64(0.0).f64(0.0).f64(0.0)
    .f32(0.0).f32(0.0)
    .i32(0)
    .toBuffer()))

  // 1: add_entity (Pig id=103 in 26.4) + (ExperienceOrb id=50 in 26.4 -> ADD_EXPERIENCE_ORB in 1.21.4)
  playFrames.push(framePacket(1, new Buf()
    .varint(101)
    .bytes(Buffer.alloc(16, 0x33))
    .varint(103)
    .f64(1.5).f64(64.0).f64(2.5)
    .u8(0) // lp_vec3 zero velocity
    .i8(0).i8(0).i8(0)
    .varint(0)
    .toBuffer()))
  playFrames.push(framePacket(1, new Buf()
    .varint(102)
    .bytes(Buffer.alloc(16, 0x44))
    .varint(50)
    .f64(2.0).f64(64.0).f64(2.0)
    .u8(0)
    .i8(0).i8(0).i8(0)
    .varint(5)
    .toBuffer()))

  // 102: set_entity_data (self player entity 42)
  playFrames.push(framePacket(102, new Buf()
    .varint(42)
    .u8(15).varint(42).varint(1) // main_hand (HumanoidArm)
    .u8(16).varint(0).i8(0x7f) // skin_parts (Byte)
    .u8(0xff)
    .toBuffer()))

  // 104: set_entity_motion
  playFrames.push(framePacket(104, new Buf().varint(101).u8(0).toBuffer()))

  // 55: move_entity_pos, 56: move_entity_pos_rot, 58: move_entity_rot
  playFrames.push(framePacket(55, new Buf().varint(101).varint(1).i16(16).i16(0).i16(-16).toBuffer()))
  playFrames.push(framePacket(56, new Buf().varint(101).varint(1).i16(8).i16(0).i16(8).i8(10).i8(0).toBuffer()))
  playFrames.push(framePacket(58, new Buf().varint(101).bool(true).i8(20).i8(5).toBuffer()))

  // 36: entity_position_sync (also emits extra ROTATE_HEAD)
  playFrames.push(framePacket(36, new Buf()
    .varint(101)
    .varint(0)
    .f64(2.0).f64(64.0).f64(3.0)
    .f32(0.0).f32(0.0).f32(45.0)
    .bool(true)
    .toBuffer()))

  // 124: swing_animation, 3: animate
  playFrames.push(framePacket(124, new Buf().varint(42).varint(0).varint(1).varint(6).toBuffer()))
  playFrames.push(framePacket(3, new Buf().varint(42).u8(1).toBuffer()))

  // 120: sound, 122: stop_sound
  playFrames.push(framePacket(120, new Buf()
    .varint(1).varint(0).i32(0).i32(512).i32(0).f32(1.0).f32(1.0).i64(42)
    .toBuffer()))
  playFrames.push(framePacket(122, new Buf().u8(3).varint(0).str('minecraft:ambient.cave').toBuffer()))

  // 49: level_particles (26.4 format: particle first, sx/sy/sz, varint count + rand_type)
  playFrames.push(framePacket(49, new Buf()
    .varint(0) // simple particle id
    .bool(false).bool(false)
    .f64(0.0).f64(65.0).f64(0.0)
    .f32(0.0).f32(0.0).f32(0.0)
    .f32(0.1).f32(0.1).f32(0.1)
    .varint(4).varint(0)
    .toBuffer()))

  // 37: explode
  playFrames.push(framePacket(37, new Buf()
    .f64(0.0).f64(64.0).f64(0.0)
    .f32(4.0).i32(0)
    .bool(false).bool(false).varint(0)
    .toBuffer()))

  // 40: game_event, 46: keep_alive
  playFrames.push(framePacket(40, new Buf().u8(3).f32(1.0).toBuffer()))
  playFrames.push(framePacket(46, new Buf().i64(123456789).toBuffer()))

  // 125: system_chat
  playFrames.push(framePacket(125, new Buf()
    .bytes(nbtCompound(t => { t.str('text', 'Hello PumpkinVia!') }))
    .bool(false)
    .toBuffer()))

  // 61: open_screen, 21: container_set_slot, 19: container_set_content, 18: container_close
  playFrames.push(framePacket(61, new Buf()
    .varint(1).varint(2)
    .bytes(nbtCompound(t => { t.str('text', 'Chest') }))
    .toBuffer()))
  playFrames.push(framePacket(21, new Buf()
    .varint(1).varint(1).i16(0)
    .varint(1).varint(1).varint(0).varint(0) // 1x stone, 0 add, 0 rem
    .toBuffer()))
  // 21: container_set_slot with sulfur (38, added in 26.2) -> verifies always-on
  // PumpkinVia custom_data + fallback item_name preservation against real ProtoDef!
  playFrames.push(framePacket(21, new Buf()
    .varint(0).varint(2).i16(36)
    .varint(1).varint(38).varint(0).varint(0)
    .toBuffer()))
  playFrames.push(framePacket(19, new Buf()
    .varint(1).varint(2)
    .varint(1).varint(0) // 1 empty slot
    .varint(0) // empty carried
    .toBuffer()))
  playFrames.push(framePacket(18, new Buf().varint(1).toBuffer()))

  // 79: remove_entities
  playFrames.push(framePacket(79, new Buf().varint(2).varint(101).varint(102).toBuffer()))

  // 85: respawn
  playFrames.push(framePacket(85, new Buf()
    .varint(0).str('minecraft:overworld')
    .varint(0).varint(1)
    .bool(false).bool(false)
    .varint(0).varint(63)
    .u8(3)
    .toBuffer()))

  return Buffer.concat([...loginFrames, ...configFrames, ...playFrames])
}

function buildModListPayload (channel, modId, propId) {
  return new Buf()
    .str(channel)
    .varint(1)
    .str(modId)
    .varint(1)
    .str(propId)
    .str('1.0.0')
    .toBuffer()
}

function runXlate (args, inputBuf) {
  const res = spawnSync(XLATE_BIN, args, { input: inputBuf, maxBuffer: 32 * 1024 * 1024 })
  if (res.error) throw res.error
  return {
    status: res.status,
    stdout: res.stdout,
    stderr: res.stderr.toString('utf8')
  }
}

function splitAutoStateFrames (frames) {
  const login = []
  const config = []
  const play = []
  let phase = 'login'
  for (const frame of frames) {
    const idRes = readVarInt(frame.payload, 0)
    if (idRes.error) throw new Error(`bad output packet id: ${idRes.error}`)
    if (phase === 'login') {
      login.push(frame)
      if (idRes.value === 2) phase = 'configuration'
    } else if (phase === 'configuration') {
      config.push(frame)
      if (idRes.value === 3) phase = 'play'
    } else {
      play.push(frame)
    }
  }
  return { login, config, play }
}

function main () {
  if (!existsSync(XLATE_BIN)) {
    process.stderr.write(`pumpkinvia-xlate binary not found at ${XLATE_BIN}\n`)
    process.exit(2)
  }

  const cbStream = buildFullClientboundStream()
  let totalFailures = 0
  const rows = []

  for (const v of VERSIONS) {
    const res = runXlate(
      ['--client', String(v.proto), '--state', 'login', '--bound', 'clientbound', '--auto-state', '--diagnostics'],
      cbStream
    )
    const stderrLines = res.stderr.trim().split('\n').filter(Boolean).map(l => JSON.parse(l))
    const summary = stderrLines.find(l => l.kind === 'summary')
    const faults = stderrLines.filter(l => l.kind !== 'summary')

    if (res.status !== 0 || faults.length > 0 || !summary || summary.faults !== 0) {
      totalFailures++
      console.error(`[FAIL] ${v.label} (${v.proto}) xlate exited ${res.status}:`, stderrLines)
      continue
    }

    const scanned = scanFrames(res.stdout)
    if (scanned.error) {
      totalFailures++
      console.error(`[FAIL] ${v.label} (${v.proto}) output framing error: ${scanned.error}`)
      continue
    }

    const phases = splitAutoStateFrames(scanned.frames)
    let schemaChecked = 0
    let schemaFailed = 0
    const errors = []

    if (v.mcData) {
      for (const [phaseName, list] of [
        ['login', phases.login],
        ['configuration', phases.config],
        ['play', phases.play]
      ]) {
        for (let i = 0; i < list.length; i++) {
          const r = parsePacket(v.mcData, phaseName, 'clientbound', list[i].payload)
          schemaChecked++
          if (!r.ok) {
            schemaFailed++
            errors.push(`${phaseName}[${i}] id=${r.id} (${r.name ?? '?'}): ${r.error}`)
          }
        }
      }
    }

    // Serverbound config mod_list check (channel id 2 across all 10 versions)
    const sbConfigIn = Buffer.concat([
      framePacket(2, new Buf().str('minecraft:brand').str('vanilla').toBuffer()),
      framePacket(2, buildModListPayload('minecraft:mod_list', 'a'.repeat(256), 'b'.repeat(64))),
      framePacket(2, buildModListPayload('minecraft:mod_list', 'a'.repeat(257), 'v')),
      framePacket(2, buildModListPayload(':mod_list', 'ok', 'b'.repeat(65)))
    ])
    const sbCfgRes = runXlate(['--client', String(v.proto), '--state', 'config', '--bound', 'serverbound'], sbConfigIn)
    const sbCfgFrames = scanFrames(sbCfgRes.stdout)
    if (sbCfgRes.status !== 0 || sbCfgFrames.error || sbCfgFrames.frames.length !== 2) {
      schemaFailed++
      errors.push(`sb_config mod_list expected 2 surviving frames, got ${sbCfgFrames.frames.length} (status=${sbCfgRes.status})`)
    }

    // Serverbound play mod_list + set_game_rule check
    const sbPlayFramesIn = [
      framePacket(v.sbCustomPayloadPlay, buildModListPayload('minecraft:mod_list', 'ok', 'ok')),
      framePacket(v.sbCustomPayloadPlay, buildModListPayload('mod_list', 'x'.repeat(257), 'ok'))
    ]
    let expectedSbPlayOut = 1
    if (v.sbSetGameRule !== null) {
      // Valid with :keep_inventory + minecraft:pvp + overlong value (65 chars, skipped) + unknown (skipped)
      sbPlayFramesIn.push(framePacket(v.sbSetGameRule, new Buf()
        .varint(4)
        .str(':keep_inventory').str('true')
        .str('minecraft:pvp').str('false')
        .str('random_tick_speed').str('9'.repeat(65))
        .str('mymod:pvp').str('true')
        .toBuffer()))
      // Empty after filtering -> cancelled
      sbPlayFramesIn.push(framePacket(v.sbSetGameRule, new Buf()
        .varint(1)
        .str('mymod:nope').str('true')
        .toBuffer()))
      expectedSbPlayOut += 1
    }
    const sbPlayRes = runXlate(
      ['--client', String(v.proto), '--state', 'play', '--bound', 'serverbound'],
      Buffer.concat(sbPlayFramesIn)
    )
    const sbPlayOut = scanFrames(sbPlayRes.stdout)
    if (sbPlayRes.status !== 0 || sbPlayOut.error || sbPlayOut.frames.length !== expectedSbPlayOut) {
      schemaFailed++
      errors.push(`sb_play expected ${expectedSbPlayOut} frames, got ${sbPlayOut.frames.length} (status=${sbPlayRes.status})`)
    }

    // Verify always-on Creative roundtrip for sulfur (38) when resource pack is disabled
    if (v.proto <= 775) { // <= 26.1 (sulfur added in 26.2)
      const sbCreativeId = v.proto <= 770 ? 54 : (v.proto <= 774 ? 55 : 56)
      const sandstoneClientId = 198 // sandstone id on 1.21.4..26.1
      const pvCd = nbtCompound(t => {
        t.compound('PumpkinVia', pv => {
          pv.int('id', 38)
          pv.byte('s', 3)
        })
      })
      const synName = nbtCompound(t => {
        t.str('translate', 'pumpkinvia.item.sulfur')
        t.str('fallback', 'Sulfur')
      })
      const itemNameCid = v.proto <= 773 ? 6 : 9
      const crPayload = v.proto === 769
        ? new Buf()
          .i16(36).varint(1).varint(sandstoneClientId)
          .varint(2).varint(0)
          .varint(itemNameCid).bytes(synName)
          .varint(0).bytes(pvCd)
          .toBuffer()
        : new Buf()
          .i16(36).varint(1).varint(sandstoneClientId)
          .varint(2).varint(0)
          .varint(itemNameCid).byteArray(synName)
          .varint(0).byteArray(pvCd)
          .toBuffer()
      const crRes = runXlate(
        ['--client', String(v.proto), '--state', 'play', '--bound', 'serverbound'],
        framePacket(sbCreativeId, crPayload)
      )
      const crOut = scanFrames(crRes.stdout)
      // Expect pristine 26.4 SET_CREATIVE_MODE_SLOT (id=57): i16(36), count=1, item=38, add=0, rem=0
      const expectedCr = new Buf().varint(57).i16(36).varint(1).varint(38).varint(0).varint(0).toBuffer()
      if (crRes.status !== 0 || crOut.error || crOut.frames.length !== 1 || !crOut.frames[0].payload.equals(expectedCr)) {
        schemaFailed++
        errors.push(`sb_play creative sulfur restore failed (status=${crRes.status})`)
      }
    }

    if (schemaFailed > 0) {
      totalFailures += schemaFailed
      console.error(`[FAIL] ${v.label} (${v.proto}):`)
      for (const e of errors) console.error(`  - ${e}`)
    }

    rows.push({
      version: `${v.label} (${v.proto})`,
      mode: v.mcData ? `ProtoDef (${v.mcData})` : 'Frame + Diag',
      packets: `${phases.login.length}/${phases.config.length}/${phases.play.length}`,
      checked: v.mcData ? `${schemaChecked - schemaFailed}/${schemaChecked}` : 'n/a',
      status: schemaFailed === 0 ? 'PASS' : 'FAIL'
    })
  }

  // Negative test: truncated LoginFinished must report handler_failed JSON & exit 1
  const badRes = runXlate(
    ['--client', '774', '--state', 'login', '--bound', 'clientbound', '--diagnostics'],
    framePacket(2, Buffer.alloc(4))
  )
  const badJson = badRes.stderr.trim().split('\n').filter(Boolean).map(l => JSON.parse(l))
  const hasFault = badJson.some(j => j.kind === 'handler_failed' && j.name === 'login_finished')
  const hasSummaryFault = badJson.some(j => j.kind === 'summary' && j.faults === 1)
  if (badRes.status !== 1 || !hasFault || !hasSummaryFault) {
    totalFailures++
    console.error('[FAIL] negative fault-reporting test failed:', badRes.status, badJson)
  }

  // Opt-in newer-item resource pack sweep: validates RESOURCE_PACK_PUSH + injected
  // item_model, item_name, and worn equippable components against real minecraft-data ProtoDef!
  const packPlayStream = Buffer.concat([
    // 51: login (triggers extra RESOURCE_PACK_PUSH on 1.21.4..=26.3)
    framePacket(51, new Buf()
      .i32(42).bool(false).varint(1).str('minecraft:overworld')
      .varint(20).varint(10).varint(10).bool(false).bool(true).bool(false)
      .varint(0).str('minecraft:overworld').varint(0).varint(0)
      .bool(false).bool(false).varint(0).varint(63).bool(false).bool(false)
      .toBuffer()),
    // 21: container_set_slot with copper_sword (1053), copper_helmet (1095), wooden_spear (1472), ice_crystal (1597)
    framePacket(21, new Buf().varint(0).varint(1).i16(36).varint(1).varint(1053).varint(0).varint(0).toBuffer()),
    framePacket(21, new Buf().varint(0).varint(2).i16(5).varint(1).varint(1095).varint(0).varint(0).toBuffer()),
    framePacket(21, new Buf().varint(0).varint(3).i16(37).varint(1).varint(1472).varint(0).varint(0).toBuffer()),
    framePacket(21, new Buf().varint(0).varint(4).i16(38).varint(1).varint(1597).varint(0).varint(0).toBuffer()),
    // 105: set_equipment with copper_helmet (1095) in head slot (5)
    framePacket(105, new Buf().varint(42).u8(5).varint(1).varint(1095).varint(0).varint(0).toBuffer())
  ])

  let packCheckedTotal = 0
  for (const v of VERSIONS) {
    const packRes = runXlate(
      [
        '--client', String(v.proto),
        '--state', 'play',
        '--bound', 'clientbound',
        '--item-pack-url', 'https://example.com/pumpkinvia-items.zip',
        '--item-pack-sha1', '0123456789abcdef0123456789abcdef01234567',
        '--item-pack-prompt', 'Load newer items?',
        '--diagnostics'
      ],
      packPlayStream
    )
    const scanned = scanFrames(packRes.stdout)
    const expectedFrames = v.proto === 778 ? 6 : 7 // +1 RESOURCE_PACK_PUSH extra on <= 26.3
    if (packRes.status !== 0 || scanned.error || scanned.frames.length !== expectedFrames) {
      totalFailures++
      console.error(`[FAIL] item-pack ${v.label} (${v.proto}) status=${packRes.status} frames=${scanned.frames.length} expected=${expectedFrames}`, packRes.stderr)
      continue
    }
    if (v.mcData) {
      for (let i = 0; i < scanned.frames.length; i++) {
        const r = parsePacket(v.mcData, 'play', 'clientbound', scanned.frames[i].payload)
        packCheckedTotal++
        if (!r.ok) {
          totalFailures++
          console.error(`[FAIL] item-pack ProtoDef ${v.label} frame[${i}] id=${r.id} (${r.name ?? '?'}): ${r.error}`)
        }
      }
    }
  }

  console.log('\nPumpkinVia Schema-Check Results (Login / Config / Play):')
  console.table(rows)
  console.log(`Opt-in item resource pack ProtoDef checks: ${packCheckedTotal} packets checked across 7 minecraft-data versions.`)
  if (totalFailures > 0) {
    console.error(`\nSchema check failed with ${totalFailures} failure(s).`)
    process.exit(1)
  }
  console.log('\nAll schema, framing, serverbound, item-pack, and diagnostics checks passed.')
}

main()
