use crate::codec::{BufReader, BufWriter, CodecError};
use crate::state::{PacketAction, Version};

const CB_LOGIN_FINISHED: i32 = 2;
const CB_APPLY_OPTIONS: i32 = 6;

pub fn translate_clientbound(
    packet_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    // 26.4 shares the 26.4.1 login layout (including session_id, options byte, and CApplyOptions).
    if target >= Version::V26_4 {
        return Ok(PacketAction::Pass);
    }
    if packet_id == CB_APPLY_OPTIONS {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    if packet_id != CB_LOGIN_FINISHED {
        return Ok(PacketAction::Pass);
    }

    // 26.4 CLoginSuccess:
    //   uuid (16B), username (String), properties (Array<(String, String, Option<String>)>),
    //   session_id (16B), options (u8)
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_bytes(&r.read_uuid()?);
    w.write_string(&r.read_string()?);
    let prop_count = r.read_varint_len("login_props")?;
    w.write_varint(prop_count as i32);
    for _ in 0..prop_count {
        w.write_string(&r.read_string()?);
        w.write_string(&r.read_string()?);
        let has_sig = r.read_bool()?;
        w.write_bool(has_sig);
        if has_sig {
            w.write_string(&r.read_string()?);
        }
    }
    if r.remaining() >= 16 {
        let session_id = r.read_uuid()?;
        if target >= Version::V26_2 {
            w.write_bytes(&session_id);
        }
    }
    // 26.4 trailing `options: u8` is stripped for all <= 26.3 versions.
    Ok(PacketAction::Rewrite {
        packet_id: CB_LOGIN_FINISHED,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

pub fn translate_serverbound(
    _packet_id: i32,
    _payload: &[u8],
    _from: Version,
) -> Result<PacketAction, CodecError> {
    Ok(PacketAction::Pass)
}
