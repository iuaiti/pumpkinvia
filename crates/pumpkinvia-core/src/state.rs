use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use crate::diag::{ConnDiag, ConnSummary};
use crate::pack::{ItemPackOptions, ResolvedItemPack, ResourcePackConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Version {
    V1_21_4 = 0,
    V1_21_5 = 1,
    V1_21_6 = 2,
    V1_21_7 = 3,
    V1_21_9 = 4,
    V1_21_11 = 5,
    V26_1 = 6,
    V26_2 = 7,
    V26_3 = 8,
    V26_4 = 9,
}

impl Version {
    pub const ALL: [Self; 10] = [
        Self::V1_21_4,
        Self::V1_21_5,
        Self::V1_21_6,
        Self::V1_21_7,
        Self::V1_21_9,
        Self::V1_21_11,
        Self::V26_1,
        Self::V26_2,
        Self::V26_3,
        Self::V26_4,
    ];

    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[must_use]
    pub const fn protocol(self) -> i32 {
        match self {
            Self::V1_21_4 => 769,
            Self::V1_21_5 => 770,
            Self::V1_21_6 => 771,
            Self::V1_21_7 => 772,
            Self::V1_21_9 => 773,
            Self::V1_21_11 => 774,
            Self::V26_1 => 775,
            Self::V26_2 => 776,
            Self::V26_3 => 777,
            Self::V26_4 => 778,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::V1_21_4 => "1.21.4",
            Self::V1_21_5 => "1.21.5",
            Self::V1_21_6 => "1.21.6",
            Self::V1_21_7 => "1.21.7",
            Self::V1_21_9 => "1.21.9",
            Self::V1_21_11 => "1.21.11",
            Self::V26_1 => "26.1",
            Self::V26_2 => "26.2",
            Self::V26_3 => "26.3",
            Self::V26_4 => "26.4",
        }
    }

    #[must_use]
    pub const fn from_protocol(protocol: i32) -> Option<Self> {
        match protocol {
            769 => Some(Self::V1_21_4),
            770 => Some(Self::V1_21_5),
            771 => Some(Self::V1_21_6),
            772 => Some(Self::V1_21_7),
            773 => Some(Self::V1_21_9),
            774 => Some(Self::V1_21_11),
            775 => Some(Self::V26_1),
            776 => Some(Self::V26_2),
            777 => Some(Self::V26_3),
            778 => Some(Self::V26_4),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrePlayState {
    Login,
    Config,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraPacket {
    pub packet_id: i32,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PacketAction {
    Pass,
    Rewrite {
        packet_id: i32,
        payload: Vec<u8>,
        extras: Vec<ExtraPacket>,
    },
    Cancel {
        extras: Vec<ExtraPacket>,
    },
}

#[derive(Debug, Clone)]
pub struct DimensionInfo {
    pub name: String,
    pub min_y: i32,
    pub height: i32,
    pub coord_scale: f64,
}

impl DimensionInfo {
    #[must_use]
    pub fn section_count(&self) -> usize {
        (self.height.max(16) / 16) as usize
    }
}

/// Maximum number of client `custom_data` CRC-32C hashes remembered per connection for
/// 1.21.5+ `CONTAINER_CLICK` (`HashedSlot`) restoration.
pub const MAX_HASHED_ITEMS: usize = 512;

/// Remembered mapping from a client-side `custom_data` CRC-32C hash to the real 26.4 item
/// identity and synthetic component mask so `CONTAINER_CLICK` (`HashedSlot`) matches the
/// server's real `ItemStack` without resyncing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HashedItemEntry {
    pub real_item_id_26_4: i32,
    pub client_item_id: i32,
    pub had_orig_custom_data: bool,
    pub orig_custom_data_hash: i32,
    /// Bitmask of synthetic components added by PumpkinVia:
    /// bit 0 (1): `ITEM_NAME`, bit 1 (2): `ITEM_MODEL`, bit 2 (4): `EQUIPPABLE`.
    pub synthetic_mask: u8,
}

#[derive(Debug, Clone)]
pub struct ConnState {
    pub version: Version,
    pub client_entity_id: i32,
    pub gamemode: u8,
    pub dimensions: Vec<DimensionInfo>,
    pub current_dim_min_y: i32,
    pub current_dim_sections: usize,
    pub current_dim_coord_scale: f64,
    pub biomes_sent: usize,
    /// entity_id -> 26.4 EntityType ID
    pub entity_types: HashMap<i32, i32>,
    pub pending_teleport_id: Option<i32>,
    pub last_yaw: f32,
    pub last_pitch: f32,
    pub game_time: i64,
    pub day_time: i64,
    pub advance_time: bool,
    /// window_id -> 26.4 menu type ID
    pub open_window_types: HashMap<i32, i32>,
    /// entity_ids currently wearing a saddle in equipment slot 7 (for 1.21.4 metadata)
    pub saddled_entities: HashSet<i32>,
    pub sent_mod_list: bool,
    pub last_seen: u64,
    pub diag: ConnDiag,
    pub item_pack: Option<ResolvedItemPack>,
    pub item_pack_declined: bool,
    pub inject_item_names: bool,
    pub hashed_items: HashMap<i32, HashedItemEntry>,
}

impl ConnState {
    #[must_use]
    pub fn new(version: Version) -> Self {
        Self {
            version,
            client_entity_id: -1,
            gamemode: 0,
            dimensions: Vec::new(),
            current_dim_min_y: -64,
            current_dim_sections: 24,
            current_dim_coord_scale: 1.0,
            biomes_sent: 68,
            entity_types: HashMap::new(),
            pending_teleport_id: None,
            last_yaw: 0.0,
            last_pitch: 0.0,
            game_time: 0,
            day_time: 0,
            advance_time: true,
            open_window_types: HashMap::new(),
            saddled_entities: HashSet::new(),
            sent_mod_list: false,
            last_seen: 0,
            diag: ConnDiag::new(),
            item_pack: None,
            item_pack_declined: false,
            inject_item_names: true,
            hashed_items: HashMap::new(),
        }
    }

    #[must_use]
    pub fn item_pack_options(&self) -> ItemPackOptions {
        let inject_models = self.item_pack.is_some() && !self.item_pack_declined;
        let inject_names = match &self.item_pack {
            Some(pack) => pack.inject_item_names,
            None => self.inject_item_names,
        };
        ItemPackOptions {
            inject_models,
            inject_names,
        }
    }

    pub fn record_hashed_item(&mut self, client_custom_data_hash: i32, entry: HashedItemEntry) {
        if self.hashed_items.len() >= MAX_HASHED_ITEMS
            && !self.hashed_items.contains_key(&client_custom_data_hash)
        {
            self.hashed_items.clear();
        }
        self.hashed_items.insert(client_custom_data_hash, entry);
    }

    pub fn set_dimension_by_id(&mut self, dim_id: i32) {
        if let Some(info) = usize::try_from(dim_id)
            .ok()
            .and_then(|i| self.dimensions.get(i))
        {
            self.current_dim_min_y = info.min_y;
            self.current_dim_sections = info.section_count();
            self.current_dim_coord_scale = info.coord_scale;
        }
    }
}

#[derive(Default)]
pub struct ConnRegistry {
    conns: Mutex<(u64, HashMap<u64, ConnState>, ResourcePackConfig)>,
}

impl ConnRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self {
            conns: Mutex::new((0, HashMap::new(), ResourcePackConfig::default())),
        }
    }

    #[must_use]
    pub fn with_resource_pack(resource_pack: ResourcePackConfig) -> Self {
        Self {
            conns: Mutex::new((0, HashMap::new(), resource_pack)),
        }
    }

    pub fn set_resource_pack(&self, resource_pack: ResourcePackConfig) {
        let mut guard = self
            .conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.2 = resource_pack;
    }

    #[must_use]
    pub fn resource_pack(&self) -> ResourcePackConfig {
        let guard = self
            .conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.2.clone()
    }

    pub fn with_conn<R>(
        &self,
        conn_id: u64,
        version: Version,
        f: impl FnOnce(&mut ConnState) -> R,
    ) -> R {
        let mut guard = self
            .conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.0 = guard.0.saturating_add(1);
        let tick = guard.0;
        let needs_pack = match guard.1.get(&conn_id) {
            Some(existing) => existing.version != version,
            None => true,
        };
        let resolved_pack = if needs_pack {
            guard.2.resolve_for(version)
        } else {
            None
        };
        let inject_item_names = guard.2.inject_item_names;
        let map = &mut guard.1;
        if !map.contains_key(&conn_id) && map.len() >= 1024 {
            map.retain(|_, s| tick.saturating_sub(s.last_seen) <= 50_000);
            if map.len() >= 1024 {
                let oldest = map
                    .iter()
                    .min_by_key(|(_, s)| s.last_seen)
                    .map(|(&id, _)| id);
                if let Some(oldest_id) = oldest {
                    map.remove(&oldest_id);
                }
            }
        }
        let state = map.entry(conn_id).or_insert_with(|| {
            let mut s = ConnState::new(version);
            s.item_pack = resolved_pack.clone();
            s.inject_item_names = inject_item_names;
            s
        });
        if state.version != version {
            state.version = version;
            state.item_pack = resolved_pack;
            state.item_pack_declined = false;
            state.inject_item_names = inject_item_names;
            state.hashed_items.clear();
        }
        state.last_seen = tick;
        f(state)
    }

    pub fn remove(&self, conn_id: u64) {
        let mut guard = self
            .conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.1.remove(&conn_id);
    }

    #[must_use]
    pub fn remove_with_summary(&self, conn_id: u64) -> Option<ConnSummary> {
        let mut guard = self
            .conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .1
            .remove(&conn_id)
            .map(|state| state.diag.summary(conn_id, state.version))
    }

    #[must_use]
    pub fn snapshot_summary(&self, conn_id: u64) -> Option<ConnSummary> {
        let guard = self
            .conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .1
            .get(&conn_id)
            .map(|state| state.diag.summary(conn_id, state.version))
    }

    pub fn clear(&self) {
        let mut guard = self
            .conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.1.clear();
    }
}
