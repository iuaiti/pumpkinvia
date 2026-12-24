use std::env;
use std::fmt::Write as _;
use std::io::{self, BufReader as IoBufReader, BufWriter as IoBufWriter, Read, Write};
use std::process::ExitCode;

use pumpkinvia_core::codec::{BufReader, BufWriter};
use pumpkinvia_core::diag::push_json_string;
use pumpkinvia_core::generated::packets::{cb_config, cb_play, sb_config, sb_play};
use pumpkinvia_core::{
    ConnRegistry, PacketAction, PacketBound, PacketState, PrePlayState, ResourcePackConfig,
    Version, packet_name, translate_play_clientbound, translate_play_serverbound,
    translate_preplay_clientbound, translate_preplay_serverbound,
};

const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const CB_LOGIN_FINISHED: i32 = 2;
const SB_LOGIN_ACKNOWLEDGED: i32 = 3;

const USAGE: &str = "\
usage: pumpkinvia-xlate --client <protocol|version> --state <login|config|play>
                        --bound <clientbound|serverbound|both> [--auto-state] [--diagnostics]
                        [--item-pack-url <url>] [--item-pack-sha1 <hex>]
                        [--item-pack-forced] [--item-pack-prompt <text>] [--no-item-names]

Translates a stream of uncompressed VarInt-framed Minecraft packets from stdin to stdout
against PumpkinVia's host protocol (26.4.1 / 779).

Options:
  --client <ver>           Target client protocol (769..778) or version (1.21.4 .. 26.4)
  --state <state>          Starting state: login | config | configuration | play
  --bound <dir>            Stream direction: clientbound | serverbound | both
  --auto-state             Advance protocol state automatically on state-transition packets
  --diagnostics            Print connection diagnostics summary JSON line to stderr at EOF
  --item-pack-url <url>    Enable opt-in newer-item resource pack with this URL
  --item-pack-sha1 <hex>   Optional 40-char SHA-1 hash for --item-pack-url
  --item-pack-forced       Mark the item resource pack as forced
  --item-pack-prompt <txt> Optional prompt message for the item resource pack
  --no-item-names          Disable injecting fallback minecraft:item_name components
  -h, --help               Show this help text";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundMode {
    Clientbound,
    Serverbound,
    Both,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Config {
    client: Version,
    state: PacketState,
    bound: BoundMode,
    auto_state: bool,
    diagnostics: bool,
    resource_pack: ResourcePackConfig,
}

fn parse_version(raw: &str) -> Result<Version, String> {
    if let Ok(proto) = raw.parse::<i32>() {
        return Version::from_protocol(proto)
            .ok_or_else(|| format!("unsupported client protocol {proto} (supported: 769..=778)"));
    }
    match raw {
        "1.21.4" => Ok(Version::V1_21_4),
        "1.21.5" => Ok(Version::V1_21_5),
        "1.21.6" => Ok(Version::V1_21_6),
        "1.21.7" | "1.21.8" => Ok(Version::V1_21_7),
        "1.21.9" | "1.21.10" => Ok(Version::V1_21_9),
        "1.21.11" => Ok(Version::V1_21_11),
        "26.1" => Ok(Version::V26_1),
        "26.2" => Ok(Version::V26_2),
        "26.3" => Ok(Version::V26_3),
        "26.4" => Ok(Version::V26_4),
        _ => Err(format!(
            "unsupported client version \"{raw}\" (supported: 1.21.4 .. 26.4 or 769..=778)"
        )),
    }
}

fn parse_state(raw: &str) -> Result<PacketState, String> {
    match raw.to_ascii_lowercase().as_str() {
        "login" => Ok(PacketState::Login),
        "config" | "configuration" => Ok(PacketState::Config),
        "play" => Ok(PacketState::Play),
        _ => Err(format!(
            "unknown state \"{raw}\" (expected login, config, configuration, or play)"
        )),
    }
}

fn parse_bound(raw: &str) -> Result<BoundMode, String> {
    match raw.to_ascii_lowercase().as_str() {
        "clientbound" | "toclient" | "s2c" => Ok(BoundMode::Clientbound),
        "serverbound" | "toserver" | "c2s" => Ok(BoundMode::Serverbound),
        "both" => Ok(BoundMode::Both),
        _ => Err(format!(
            "unknown bound \"{raw}\" (expected clientbound, serverbound, or both)"
        )),
    }
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Option<Config>, String> {
    let mut iter = args.into_iter();
    let mut client: Option<Version> = None;
    let mut state: Option<PacketState> = None;
    let mut bound: Option<BoundMode> = None;
    let mut auto_state = false;
    let mut diagnostics = false;
    let mut resource_pack = ResourcePackConfig::default();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--client" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--client requires a value".to_owned())?;
                client = Some(parse_version(&val)?);
            }
            "--state" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--state requires a value".to_owned())?;
                state = Some(parse_state(&val)?);
            }
            "--bound" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--bound requires a value".to_owned())?;
                bound = Some(parse_bound(&val)?);
            }
            "--auto-state" => auto_state = true,
            "--diagnostics" => diagnostics = true,
            "--item-pack-url" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--item-pack-url requires a value".to_owned())?;
                resource_pack.enabled = true;
                resource_pack.url = val;
            }
            "--item-pack-sha1" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--item-pack-sha1 requires a value".to_owned())?;
                if !val.is_empty()
                    && (val.len() != 40 || !val.bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    return Err(format!(
                        "invalid --item-pack-sha1 `{val}` (expected 40 hex chars)"
                    ));
                }
                resource_pack.sha1 = val.to_ascii_lowercase();
            }
            "--item-pack-forced" => resource_pack.forced = true,
            "--item-pack-prompt" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--item-pack-prompt requires a value".to_owned())?;
                resource_pack.prompt = val;
            }
            "--no-item-names" => resource_pack.inject_item_names = false,
            other => return Err(format!("unknown argument \"{other}\"")),
        }
    }

    let client = client.ok_or_else(|| "missing required option --client".to_owned())?;
    let state = state.ok_or_else(|| "missing required option --state".to_owned())?;
    let bound = bound.ok_or_else(|| "missing required option --bound".to_owned())?;
    Ok(Some(Config {
        client,
        state,
        bound,
        auto_state,
        diagnostics,
        resource_pack,
    }))
}

fn read_frame_varint<R: Read>(reader: &mut R) -> Result<Option<usize>, String> {
    let mut val: u32 = 0;
    let mut shift = 0u32;
    let mut byte = [0u8; 1];
    loop {
        match reader.read(&mut byte) {
            Ok(0) if shift == 0 => return Ok(None),
            Ok(0) => return Err("unexpected EOF inside frame length varint".to_owned()),
            Ok(_) => {
                let b = byte[0];
                val |= u32::from(b & 0x7F) << shift;
                if (b & 0x80) == 0 {
                    let signed = val as i32;
                    if signed < 0 {
                        return Err(format!("negative frame length {signed}"));
                    }
                    let len = signed as usize;
                    if len == 0 {
                        return Err("zero-length frame".to_owned());
                    }
                    if len > MAX_FRAME_BYTES {
                        return Err(format!(
                            "frame length {len} exceeds limit {MAX_FRAME_BYTES}"
                        ));
                    }
                    return Ok(Some(len));
                }
                shift += 7;
                if shift >= 35 {
                    return Err("frame length varint exceeds 5 bytes".to_owned());
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(format!("read error: {err}")),
        }
    }
}

fn write_single_frame<W: Write>(
    out: &mut W,
    packet_id: i32,
    payload: &[u8],
) -> Result<(), io::Error> {
    let mut body = BufWriter::with_capacity(5 + payload.len());
    body.write_varint(packet_id);
    body.write_bytes(payload);
    let mut header = BufWriter::with_capacity(5);
    header.write_varint(body.as_slice().len() as i32);
    out.write_all(header.as_slice())?;
    out.write_all(body.as_slice())
}

fn write_both_frame<W: Write>(
    out: &mut W,
    bound: PacketBound,
    input_index: i32,
    packet_id: i32,
    payload: &[u8],
) -> Result<(), io::Error> {
    let mut body = BufWriter::with_capacity(11 + payload.len());
    body.write_u8(match bound {
        PacketBound::Clientbound => 0,
        PacketBound::Serverbound => 1,
    });
    body.write_varint(input_index);
    body.write_varint(packet_id);
    body.write_bytes(payload);
    let mut header = BufWriter::with_capacity(5);
    header.write_varint(body.as_slice().len() as i32);
    out.write_all(header.as_slice())?;
    out.write_all(body.as_slice())
}

fn write_error_json<W: Write>(err_out: &mut W, kind: &str, packet: i64, message: &str) {
    let mut line = String::with_capacity(128);
    let _ = write!(
        line,
        "{{\"kind\":\"{kind}\",\"packet\":{packet},\"message\":"
    );
    push_json_string(&mut line, message);
    line.push_str("}\n");
    let _ = err_out.write_all(line.as_bytes());
}

#[allow(clippy::too_many_arguments)]
fn write_fault_json<W: Write>(
    err_out: &mut W,
    packet: u64,
    version: Version,
    state: PacketState,
    bound: PacketBound,
    packet_id: i32,
    message: &str,
) {
    let name = packet_name(version, state, bound, packet_id);
    let mut line = String::with_capacity(192);
    let _ = write!(
        line,
        "{{\"kind\":\"handler_failed\",\"packet\":{packet},\"protocol\":{},\"state\":\"{}\",\"bound\":\"{}\",\"id\":{packet_id},\"name\":\"{name}\",\"message\":",
        version.protocol(),
        state.as_str(),
        bound.as_str(),
    );
    push_json_string(&mut line, message);
    line.push_str("}\n");
    let _ = err_out.write_all(line.as_bytes());
}

fn maybe_advance_state(
    state: &mut PacketState,
    version: Version,
    bound: PacketBound,
    packet_id: i32,
) {
    match (*state, bound) {
        (PacketState::Login, PacketBound::Clientbound) if packet_id == CB_LOGIN_FINISHED => {
            *state = PacketState::Config;
        }
        (PacketState::Login, PacketBound::Serverbound) if packet_id == SB_LOGIN_ACKNOWLEDGED => {
            *state = PacketState::Config;
        }
        (PacketState::Config, PacketBound::Clientbound)
            if packet_id == cb_config::FINISH_CONFIGURATION =>
        {
            *state = PacketState::Play;
        }
        (PacketState::Config, PacketBound::Serverbound)
            if pumpkinvia_core::mappings::remap_sb_config(packet_id, version)
                == Some(sb_config::FINISH_CONFIGURATION) =>
        {
            *state = PacketState::Play;
        }
        (PacketState::Play, PacketBound::Clientbound)
            if packet_id == cb_play::START_CONFIGURATION =>
        {
            *state = PacketState::Config;
        }
        (PacketState::Play, PacketBound::Serverbound)
            if pumpkinvia_core::mappings::remap_sb_play(packet_id, version)
                == Some(sb_play::CONFIGURATION_ACKNOWLEDGED) =>
        {
            *state = PacketState::Config;
        }
        _ => {}
    }
}

fn run_stream<R: Read, W: Write, E: Write>(
    cfg: Config,
    input: &mut R,
    output: &mut W,
    err_out: &mut E,
) -> ExitCode {
    let Config {
        client,
        state: start_state,
        bound: bound_mode,
        auto_state,
        diagnostics,
        resource_pack,
    } = cfg;
    let registry = ConnRegistry::with_resource_pack(resource_pack);
    let conn_id: u64 = 1;
    let mut state = start_state;
    let mut packet_index: u64 = 0;
    let mut had_error = false;
    let mut frame_buf = Vec::new();

    loop {
        let frame_len = match read_frame_varint(input) {
            Ok(Some(len)) => len,
            Ok(None) => break,
            Err(msg) => {
                write_error_json(err_out, "bad_input", packet_index as i64, &msg);
                had_error = true;
                break;
            }
        };

        frame_buf.resize(frame_len, 0);
        if let Err(err) = input.read_exact(&mut frame_buf) {
            write_error_json(
                err_out,
                "bad_input",
                packet_index as i64,
                &format!("truncated frame ({frame_len} bytes expected): {err}"),
            );
            had_error = true;
            break;
        }

        let mut reader = BufReader::new(&frame_buf);
        let bound = match bound_mode {
            BoundMode::Clientbound => PacketBound::Clientbound,
            BoundMode::Serverbound => PacketBound::Serverbound,
            BoundMode::Both => match reader.read_u8() {
                Ok(0) => PacketBound::Clientbound,
                Ok(1) => PacketBound::Serverbound,
                Ok(other) => {
                    write_error_json(
                        err_out,
                        "bad_input",
                        packet_index as i64,
                        &format!("invalid direction byte {other} (expected 0 or 1)"),
                    );
                    had_error = true;
                    break;
                }
                Err(err) => {
                    write_error_json(
                        err_out,
                        "bad_input",
                        packet_index as i64,
                        &format!("missing direction byte: {err}"),
                    );
                    had_error = true;
                    break;
                }
            },
        };

        let packet_id = match reader.read_varint() {
            Ok(id) => id,
            Err(err) => {
                write_error_json(
                    err_out,
                    "bad_input",
                    packet_index as i64,
                    &format!("invalid packet ID: {err}"),
                );
                had_error = true;
                break;
            }
        };
        let payload = reader.remaining_slice();

        let result = match (state, bound) {
            (PacketState::Login, PacketBound::Clientbound) => translate_preplay_clientbound(
                &registry,
                conn_id,
                client,
                PrePlayState::Login,
                packet_id,
                payload,
            ),
            (PacketState::Login, PacketBound::Serverbound) => translate_preplay_serverbound(
                &registry,
                conn_id,
                client,
                PrePlayState::Login,
                packet_id,
                payload,
            ),
            (PacketState::Config, PacketBound::Clientbound) => translate_preplay_clientbound(
                &registry,
                conn_id,
                client,
                PrePlayState::Config,
                packet_id,
                payload,
            ),
            (PacketState::Config, PacketBound::Serverbound) => translate_preplay_serverbound(
                &registry,
                conn_id,
                client,
                PrePlayState::Config,
                packet_id,
                payload,
            ),
            (PacketState::Play, PacketBound::Clientbound) => {
                translate_play_clientbound(&registry, conn_id, client, packet_id, payload)
            }
            (PacketState::Play, PacketBound::Serverbound) => {
                translate_play_serverbound(&registry, conn_id, client, packet_id, payload)
            }
        };

        let emit = |out: &mut W, out_id: i32, out_payload: &[u8]| -> Result<(), io::Error> {
            match bound_mode {
                BoundMode::Clientbound | BoundMode::Serverbound => {
                    write_single_frame(out, out_id, out_payload)
                }
                BoundMode::Both => {
                    write_both_frame(out, bound, packet_index as i32, out_id, out_payload)
                }
            }
        };

        let write_res = match result {
            Ok(PacketAction::Pass) => emit(output, packet_id, payload),
            Ok(PacketAction::Rewrite {
                packet_id: new_id,
                payload: new_payload,
                extras,
            }) => {
                let mut res = emit(output, new_id, &new_payload);
                for extra in &extras {
                    if res.is_ok() {
                        res = emit(output, extra.packet_id, &extra.payload);
                    }
                }
                res
            }
            Ok(PacketAction::Cancel { extras }) => {
                let mut res = Ok(());
                for extra in &extras {
                    if res.is_ok() {
                        res = emit(output, extra.packet_id, &extra.payload);
                    }
                }
                res
            }
            Err(err) => {
                write_fault_json(
                    err_out,
                    packet_index,
                    client,
                    state,
                    bound,
                    packet_id,
                    &err.to_string(),
                );
                had_error = true;
                Ok(())
            }
        };

        if let Err(err) = write_res {
            write_error_json(
                err_out,
                "io_error",
                packet_index as i64,
                &format!("failed to write output frame: {err}"),
            );
            return ExitCode::from(1);
        }

        if auto_state {
            maybe_advance_state(&mut state, client, bound, packet_id);
        }
        packet_index = packet_index.saturating_add(1);
    }

    if let Err(err) = output.flush() {
        write_error_json(err_out, "io_error", -1, &format!("flush failed: {err}"));
        return ExitCode::from(1);
    }

    if diagnostics {
        if let Some(summary) = registry.remove_with_summary(conn_id) {
            let mut line = summary.to_json();
            line.push('\n');
            let _ = err_out.write_all(line.as_bytes());
        } else {
            let empty = pumpkinvia_core::ConnDiag::new().summary(conn_id, client);
            let mut line = empty.to_json();
            line.push('\n');
            let _ = err_out.write_all(line.as_bytes());
        }
    }

    if had_error {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn main() -> ExitCode {
    let mut stderr = io::stderr().lock();
    let cfg = match parse_args(env::args().skip(1)) {
        Ok(Some(cfg)) => cfg,
        Ok(None) => {
            let _ = writeln!(io::stdout().lock(), "{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(msg) => {
            write_error_json(&mut stderr, "usage", -1, &msg);
            let _ = writeln!(stderr, "{USAGE}");
            return ExitCode::from(2);
        }
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = IoBufReader::new(stdin.lock());
    let mut writer = IoBufWriter::new(stdout.lock());
    run_stream(cfg, &mut reader, &mut writer, &mut stderr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn frame(packet_id: i32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let _ = write_single_frame(&mut out, packet_id, payload);
        out
    }

    fn read_all_single_frames(bytes: &[u8]) -> Vec<(i32, Vec<u8>)> {
        let mut cur = Cursor::new(bytes);
        let mut frames = Vec::new();
        while let Ok(Some(len)) = read_frame_varint(&mut cur) {
            let mut buf = vec![0u8; len];
            if cur.read_exact(&mut buf).is_err() {
                break;
            }
            let mut r = BufReader::new(&buf);
            if let Ok(id) = r.read_varint() {
                frames.push((id, r.remaining_slice().to_vec()));
            }
        }
        frames
    }

    #[test]
    fn parses_protocol_numbers_and_version_names() {
        assert_eq!(parse_version("769"), Ok(Version::V1_21_4));
        assert_eq!(parse_version("1.21.8"), Ok(Version::V1_21_7));
        assert_eq!(parse_version("1.21.11"), Ok(Version::V1_21_11));
        assert_eq!(parse_version("26.4"), Ok(Version::V26_4));
        assert!(parse_version("779").is_err());
        assert!(parse_version("1.20.4").is_err());
    }

    #[test]
    fn translates_login_and_auto_advances_to_config_and_play() {
        // 1) LoginFinished (26.4.1 layout with session_id + options byte)
        let mut login_finished = BufWriter::new();
        login_finished.write_bytes(&[1u8; 16]);
        login_finished.write_string("Tester");
        login_finished.write_varint(0);
        login_finished.write_bytes(&[2u8; 16]);
        login_finished.write_u8(1);

        // 2) Config SelectKnownPacks (15) -> rewritten to 0 packs, then FinishConfiguration (3)
        let mut known_packs = BufWriter::new();
        known_packs.write_varint(1);
        known_packs.write_string("minecraft");
        known_packs.write_string("core");
        known_packs.write_string("26.4.1");

        // 3) Play KeepAlive (46 in 26.4.1 -> 38 in 1.21.11)
        let mut keep_alive = BufWriter::new();
        keep_alive.write_i64(0x1122_3344_5566_7788);

        let mut input = Vec::new();
        input.extend_from_slice(&frame(CB_LOGIN_FINISHED, login_finished.as_slice()));
        input.extend_from_slice(&frame(
            cb_config::SELECT_KNOWN_PACKS,
            known_packs.as_slice(),
        ));
        input.extend_from_slice(&frame(cb_config::FINISH_CONFIGURATION, &[]));
        input.extend_from_slice(&frame(cb_play::KEEP_ALIVE, keep_alive.as_slice()));

        let cfg = Config {
            client: Version::V1_21_11,
            state: PacketState::Login,
            bound: BoundMode::Clientbound,
            auto_state: true,
            diagnostics: true,
            resource_pack: ResourcePackConfig::default(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_stream(cfg, &mut Cursor::new(&input), &mut out, &mut err);
        assert_eq!(code, ExitCode::SUCCESS);

        let frames = read_all_single_frames(&out);
        assert_eq!(frames.len(), 4);
        assert_eq!(frames[0].0, CB_LOGIN_FINISHED);
        // 1.21.11 LoginFinished strips session_id (16B) and options (1B)
        assert_eq!(frames[0].1.len(), login_finished.as_slice().len() - 17);
        assert_eq!(frames[1].0, 14); // 1.21.11 select_known_packs
        assert_eq!(frames[1].1, vec![0]);
        assert_eq!(frames[2].0, 3); // finish_configuration
        assert_eq!(frames[3].0, 43); // 1.21.11 keep_alive (CB_PLAY_REMAP[5][46] == 43)

        let err_str = String::from_utf8_lossy(&err);
        assert!(err_str.contains("\"kind\":\"summary\""));
        assert!(err_str.contains("\"faults\":0"));
    }

    #[test]
    fn reports_handler_fault_as_json_and_exits_nonzero() {
        // Truncated LoginFinished payload triggers CodecError::UnexpectedEof
        let input = frame(CB_LOGIN_FINISHED, &[0u8; 4]);
        let cfg = Config {
            client: Version::V1_21_11,
            state: PacketState::Login,
            bound: BoundMode::Clientbound,
            auto_state: false,
            diagnostics: true,
            resource_pack: ResourcePackConfig::default(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_stream(cfg, &mut Cursor::new(&input), &mut out, &mut err);
        assert_eq!(code, ExitCode::from(1));
        assert!(out.is_empty());

        let err_str = String::from_utf8_lossy(&err);
        assert!(err_str.contains("\"kind\":\"handler_failed\""));
        assert!(err_str.contains("\"name\":\"login_finished\""));
        assert!(err_str.contains("\"faults\":1"));
    }
}
