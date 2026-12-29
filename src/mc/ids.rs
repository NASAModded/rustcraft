//! Packet IDs for Minecraft Java Edition 1.21.1 (protocol 767), taken from the
//! vanilla 1.21.1 data generator's `packets.json` report.

pub mod login_s2c {
    pub const DISCONNECT: i32 = 0x00;
    pub const HELLO: i32 = 0x01;
    pub const SUCCESS: i32 = 0x02;
    pub const COMPRESSION: i32 = 0x03;
    pub const CUSTOM_QUERY: i32 = 0x04;
    pub const COOKIE_REQUEST: i32 = 0x05;
}
pub mod login_c2s {
    pub const HELLO: i32 = 0x00;
    pub const KEY: i32 = 0x01;
    pub const CUSTOM_QUERY_ANSWER: i32 = 0x02;
    pub const LOGIN_ACKNOWLEDGED: i32 = 0x03;
    pub const COOKIE_RESPONSE: i32 = 0x04;
}
pub mod config_s2c {
    pub const COOKIE_REQUEST: i32 = 0x00;
    pub const CUSTOM_PAYLOAD: i32 = 0x01;
    pub const DISCONNECT: i32 = 0x02;
    pub const FINISH_CONFIGURATION: i32 = 0x03;
    pub const KEEP_ALIVE: i32 = 0x04;
    pub const PING: i32 = 0x05;
    pub const RESET_CHAT: i32 = 0x06;
    pub const REGISTRY_DATA: i32 = 0x07;
    pub const RESOURCE_PACK_POP: i32 = 0x08;
    pub const RESOURCE_PACK_PUSH: i32 = 0x09;
    pub const STORE_COOKIE: i32 = 0x0A;
    pub const TRANSFER: i32 = 0x0B;
    pub const UPDATE_ENABLED_FEATURES: i32 = 0x0C;
    pub const UPDATE_TAGS: i32 = 0x0D;
    pub const SELECT_KNOWN_PACKS: i32 = 0x0E;
    pub const CUSTOM_REPORT_DETAILS: i32 = 0x0F;
    pub const SERVER_LINKS: i32 = 0x10;
}
pub mod config_c2s {
    pub const CLIENT_INFORMATION: i32 = 0x00;
    pub const COOKIE_RESPONSE: i32 = 0x01;
    pub const CUSTOM_PAYLOAD: i32 = 0x02;
    pub const FINISH_CONFIGURATION: i32 = 0x03;
    pub const KEEP_ALIVE: i32 = 0x04;
    pub const PONG: i32 = 0x05;
    pub const RESOURCE_PACK: i32 = 0x06;
    pub const SELECT_KNOWN_PACKS: i32 = 0x07;
}
pub mod play_s2c {
    pub const ADD_ENTITY: i32 = 0x01;
    pub const ADD_EXPERIENCE_ORB: i32 = 0x02;
    pub const ENTITY_ANIMATION: i32 = 0x03;
    pub const BLOCK_DESTRUCTION: i32 = 0x06;
    pub const BLOCK_ENTITY_DATA: i32 = 0x07;
    pub const BLOCK_EVENT: i32 = 0x08;
    pub const BLOCK_UPDATE: i32 = 0x09;
    pub const BOSS_BAR: i32 = 0x0A;
    pub const CHUNK_BATCH_FINISHED: i32 = 0x0C;
    pub const CHUNK_BATCH_START: i32 = 0x0D;
    pub const CLEAR_TITLES: i32 = 0x0F;
    pub const CONTAINER_CLOSE: i32 = 0x12;
    pub const CONTAINER_SET_CONTENT: i32 = 0x13;
    pub const CONTAINER_SET_DATA: i32 = 0x14;
    pub const CONTAINER_SET_SLOT: i32 = 0x15;
    pub const COOKIE_REQUEST: i32 = 0x16;
    pub const COOLDOWN: i32 = 0x17;
    pub const DAMAGE_EVENT: i32 = 0x1A;
    pub const DISCONNECT: i32 = 0x1D;
    pub const ENTITY_EVENT: i32 = 0x1F;
    pub const EXPLODE: i32 = 0x20;
    pub const UNLOAD_CHUNK: i32 = 0x21;
    pub const GAME_EVENT: i32 = 0x22;
    pub const HURT_ANIMATION: i32 = 0x24;
    pub const KEEP_ALIVE: i32 = 0x26;
    pub const CHUNK_DATA: i32 = 0x27;
    pub const LEVEL_EVENT: i32 = 0x28;
    pub const LEVEL_PARTICLES: i32 = 0x29;
    pub const LIGHT_UPDATE: i32 = 0x2A;
    pub const LOGIN: i32 = 0x2B;
    pub const MOVE_ENTITY_POS: i32 = 0x2E;
    pub const MOVE_ENTITY_POS_ROT: i32 = 0x2F;
    pub const MOVE_ENTITY_ROT: i32 = 0x30;
    pub const PING: i32 = 0x35;
    pub const OPEN_SCREEN: i32 = 0x33;
    pub const OPEN_SIGN_EDITOR: i32 = 0x34;
    pub const PLAYER_ABILITIES: i32 = 0x38;
    pub const PLAYER_CHAT: i32 = 0x39;
    pub const PLAYER_INFO_REMOVE: i32 = 0x3D;
    pub const PLAYER_INFO_UPDATE: i32 = 0x3E;
    pub const PLAYER_POSITION: i32 = 0x40;
    pub const REMOVE_ENTITIES: i32 = 0x42;
    pub const RESET_SCORE: i32 = 0x44;
    pub const RESOURCE_PACK_POP: i32 = 0x45;
    pub const RESOURCE_PACK_PUSH: i32 = 0x46;
    pub const RESPAWN: i32 = 0x47;
    pub const ENTITY_HEAD_ROTATION: i32 = 0x48;
    pub const SECTION_BLOCKS_UPDATE: i32 = 0x49;
    pub const ACTION_BAR: i32 = 0x4C;
    pub const SET_CARRIED_ITEM: i32 = 0x53;
    pub const SET_CHUNK_CACHE_CENTER: i32 = 0x54;
    pub const SET_CHUNK_CACHE_RADIUS: i32 = 0x55;
    pub const SET_DEFAULT_SPAWN: i32 = 0x56;
    pub const SCOREBOARD_DISPLAY_OBJECTIVE: i32 = 0x57;
    pub const SET_ENTITY_DATA: i32 = 0x58;
    pub const SET_ENTITY_MOTION: i32 = 0x5A;
    pub const SET_PASSENGERS: i32 = 0x5F;
    pub const SET_EQUIPMENT: i32 = 0x5B;
    pub const SET_EXPERIENCE: i32 = 0x5C;
    pub const SET_HEALTH: i32 = 0x5D;
    pub const SCOREBOARD_OBJECTIVE: i32 = 0x5E;
    pub const TEAMS: i32 = 0x60;
    pub const SCOREBOARD_SCORE: i32 = 0x61;
    pub const SET_TITLE_SUBTITLE: i32 = 0x63;
    pub const SET_TIME: i32 = 0x64;
    pub const SET_TITLE_TEXT: i32 = 0x65;
    pub const SET_TITLE_TIME: i32 = 0x66;
    pub const ENTITY_SOUND_EFFECT: i32 = 0x67;
    pub const SOUND_EFFECT: i32 = 0x68;
    pub const START_CONFIGURATION: i32 = 0x69;
    pub const STOP_SOUND: i32 = 0x6A;
    pub const SYSTEM_CHAT: i32 = 0x6C;
    pub const TAB_LIST: i32 = 0x6D;
    pub const TAKE_ITEM_ENTITY: i32 = 0x6F;
    pub const TELEPORT_ENTITY: i32 = 0x70;
    pub const UPDATE_ATTRIBUTES: i32 = 0x75;
    pub const UPDATE_MOB_EFFECT: i32 = 0x76;
    pub const REMOVE_MOB_EFFECT: i32 = 0x43;
}
pub mod play_c2s {
    pub const TELEPORT_CONFIRM: i32 = 0x00;
    pub const CHAT_COMMAND: i32 = 0x04;
    pub const CHAT_MESSAGE: i32 = 0x06;
    pub const CHUNK_BATCH_RECEIVED: i32 = 0x08;
    pub const CLIENT_COMMAND: i32 = 0x09;
    pub const CLIENT_INFORMATION: i32 = 0x0A;
    pub const CONTAINER_CLICK: i32 = 0x0E;
    pub const CLOSE_CONTAINER: i32 = 0x0F;
    pub const COOKIE_RESPONSE: i32 = 0x11;
    pub const CUSTOM_PAYLOAD: i32 = 0x12;
    pub const INTERACT: i32 = 0x16;
    pub const KEEP_ALIVE: i32 = 0x18;
    pub const MOVE_PLAYER_POS: i32 = 0x1A;
    pub const MOVE_PLAYER_POS_ROT: i32 = 0x1B;
    pub const MOVE_PLAYER_ROT: i32 = 0x1C;
    pub const MOVE_PLAYER_STATUS_ONLY: i32 = 0x1D;
    pub const PLAYER_ABILITIES: i32 = 0x23;
    pub const PLAYER_ACTION: i32 = 0x24;
    pub const PLAYER_COMMAND: i32 = 0x25;
    pub const PONG: i32 = 0x27;
    pub const PICK_ITEM: i32 = 0x20;
    pub const RESOURCE_PACK: i32 = 0x2B;
    pub const SET_CARRIED_ITEM: i32 = 0x2F;
    pub const SET_CREATIVE_SLOT: i32 = 0x32;
    pub const SWING: i32 = 0x36;
    pub const USE_ITEM_ON: i32 = 0x38;
    pub const USE_ITEM: i32 = 0x39;
}
