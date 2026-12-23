#!/usr/bin/env node
// Standalone ProtoDef packet stream validator for pumpkinvia-xlate.
// Reads an uncompressed VarInt-framed packet stream and parses every packet
// with minecraft-data + minecraft-protocol's ProtoDef codecs, verifying that
// every packet parses cleanly with zero trailing bytes.

import { createRequire } from 'node:module'
import { readFileSync } from 'node:fs'
import { parseArgs } from 'node:util'
import { fileURLToPath } from 'node:url'
import { resolve } from 'node:path'

const require = createRequire(import.meta.url)
const mcData = require('minecraft-data')
const { ProtoDef } = require('protodef')
const { ProtoDefCompiler } = require('protodef').Compiler
const nbt = require('prismarine-nbt')
const compilerMinecraft = require('minecraft-protocol/src/datatypes/compiler-minecraft')
const interpMinecraft = require('minecraft-protocol/src/datatypes/minecraft')

const STATES = {
  handshake: 'handshaking',
  handshaking: 'handshaking',
  status: 'status',
  login: 'login',
  config: 'configuration',
  configuration: 'configuration',
  play: 'play'
}

const BOUNDS = {
  clientbound: 'toClient',
  toclient: 'toClient',
  serverbound: 'toServer',
  toserver: 'toServer'
}

export function normState (raw) {
  const mapped = STATES[String(raw).toLowerCase()]
  if (!mapped) throw new Error(`unknown state "${raw}"`)
  return mapped
}

export function normBound (raw) {
  const mapped = BOUNDS[String(raw).toLowerCase()]
  if (!mapped) throw new Error(`unknown bound "${raw}"`)
  return mapped
}

export function readVarInt (buf, offset = 0) {
  let val = 0
  let shift = 0
  let pos = offset
  while (pos < buf.length) {
    const b = buf[pos++]
    val |= (b & 0x7f) << shift
    if ((b & 0x80) === 0) {
      return { value: val | 0, size: pos - offset }
    }
    shift += 7
    if (shift >= 35) return { error: 'varint exceeds 5 bytes' }
  }
  return { error: 'unexpected EOF inside varint' }
}

export function scanFrames (buf) {
  const frames = []
  let pos = 0
  while (pos < buf.length) {
    const start = pos
    const lenRes = readVarInt(buf, pos)
    if (lenRes.error) {
      return { frames, error: `frame ${frames.length} at offset ${start}: ${lenRes.error}` }
    }
    if (lenRes.value <= 0) {
      return { frames, error: `frame ${frames.length} at offset ${start}: non-positive length ${lenRes.value}` }
    }
    pos += lenRes.size
    if (pos + lenRes.value > buf.length) {
      return {
        frames,
        error: `frame ${frames.length} at offset ${start}: truncated (expected ${lenRes.value} bytes, got ${buf.length - pos})`
      }
    }
    frames.push({ offset: start, payload: buf.subarray(pos, pos + lenRes.value) })
    pos += lenRes.value
  }
  return { frames, error: null }
}

const protoCache = new Map()
const tableCache = new Map()

function loadProtocol (version) {
  const data = mcData(version)
  if (!data || !data.protocol) {
    throw new Error(`minecraft-data has no protocol schema for version "${version}"`)
  }
  return {
    gameVersion: data.version.minecraftVersion,
    protocol: data.version.version,
    protocolJson: data.protocol
  }
}

export function packetTable (version, state, direction) {
  const k = `${version}:${state}:${direction}`
  if (tableCache.has(k)) return tableCache.get(k)
  const v = loadProtocol(version)
  const section = v.protocolJson[state]?.[direction]
  const byId = new Map()
  const byName = new Map()
  if (section?.types?.packet) {
    const mappings = section.types.packet[1][0].type[1].mappings
    for (const [hex, name] of Object.entries(mappings)) {
      const id = Number(hex)
      byId.set(id, name)
      byName.set(name, id)
    }
  }
  const tbl = { byId, byName }
  tableCache.set(k, tbl)
  return tbl
}

function protoFor (version, state, direction, { compiled = true } = {}) {
  const k = `${version}:${state}:${direction}:${compiled ? 'c' : 'i'}`
  if (protoCache.has(k)) return protoCache.get(k)
  const v = loadProtocol(version)
  const protocol = structuredClone(v.protocolJson)
  if (!protocol[state]?.[direction]) {
    throw new Error(`${version} has no ${state} ${direction} schema`)
  }
  let proto
  if (compiled) {
    const compiler = new ProtoDefCompiler()
    compiler.addTypes(compilerMinecraft)
    compiler.addProtocol(protocol, [state, direction])
    nbt.addTypesToCompiler('big', compiler)
    proto = compiler.compileProtoDefSync()
  } else {
    proto = new ProtoDef(false)
    proto.addTypes(interpMinecraft)
    proto.addProtocol(protocol, [state, direction])
    nbt.addTypesToInterperter('big', proto)
  }
  protoCache.set(k, proto)
  return proto
}

export function parsePacket (version, state, direction, payload, opts = {}) {
  const st = normState(state)
  const dir = normBound(direction)
  const buf = Buffer.from(payload)
  const idRes = readVarInt(buf, 0)
  const tbl = packetTable(version, st, dir)
  const id = idRes.error ? null : idRes.value
  const name = id === null ? null : (tbl.byId.get(id) ?? null)
  const result = {
    id,
    name,
    size: buf.length,
    read: 0,
    parsed: false,
    consumed: false,
    ok: false,
    error: null
  }
  if (id === null) {
    result.error = idRes.error
    return result
  }
  if (name === null) {
    result.error = `unknown packet ID 0x${id.toString(16).padStart(2, '0')} in ${version} ${st} ${dir}`
    return result
  }
  let proto
  try {
    proto = protoFor(version, st, dir, opts)
  } catch (err) {
    result.error = `schema compile failed: ${err.message}`
    return result
  }
  try {
    const parsed = proto.parsePacketBuffer('packet', buf)
    result.parsed = true
    result.read = parsed.metadata.size
    result.consumed = parsed.metadata.size === buf.length
    if (!result.consumed) {
      result.error = `${buf.length - parsed.metadata.size} trailing bytes after ${parsed.metadata.size - idRes.size} body bytes`
    } else {
      result.ok = true
    }
  } catch (err) {
    result.error = err.message || String(err)
  }
  return result
}

export function validateStream (stream, { version, state, bound, compiled = true }) {
  const st = normState(state)
  const dir = normBound(bound)
  const { frames, error } = scanFrames(stream)
  const packets = frames.map((f, index) => ({
    index,
    offset: f.offset,
    ...parsePacket(version, st, dir, f.payload, { compiled })
  }))
  const passed = packets.filter(p => p.ok).length
  const failed = packets.length - passed
  return {
    version,
    state: st,
    bound: dir === 'toClient' ? 'clientbound' : 'serverbound',
    ok: error === null && failed === 0,
    framingError: error,
    total: packets.length,
    passed,
    failed,
    packets
  }
}

const isMain = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)
if (isMain) {
  const { values } = parseArgs({
    options: {
      version: { type: 'string' },
      state: { type: 'string' },
      bound: { type: 'string' },
      input: { type: 'string' },
      interpreted: { type: 'boolean', default: false },
      summary: { type: 'boolean', default: false }
    }
  })
  if (!values.version || !values.state || !values.bound) {
    process.stderr.write(
      'usage: node validate.mjs --version <mc-version> --state <login|config|play> --bound <clientbound|serverbound> [--input <file>] [--interpreted] [--summary]\n'
    )
    process.exit(2)
  }
  const inputBuf = values.input && values.input !== '-'
    ? readFileSync(values.input)
    : readFileSync(0)
  const report = validateStream(inputBuf, {
    version: values.version,
    state: values.state,
    bound: values.bound,
    compiled: !values.interpreted
  })
  if (values.summary) {
    report.packets = report.packets.filter(p => !p.ok)
  }
  process.stdout.write(`${JSON.stringify(report, null, 2)}\n`)
  process.exit(report.ok ? 0 : 1)
}
