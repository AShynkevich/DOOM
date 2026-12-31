// SPDX-License-Identifier: GPL-2.0-only

//! Multiplayer protocol and deterministic lockstep command scheduler.
//!
//! The in-game packet layout follows Linux Doom's `doomdata_t` wire format
//! built with `NORMALUNIX` (big-endian flags/checksum word, raw byte header
//! fields, big-endian 16-bit command fields, 8 bytes per `ticcmd_t`, zero
//! checksum bits). Setup/arbitration uses an explicit fixed-size Rust-Rust
//! handshake packet; the transport and OS sockets live in `doom-platform` and
//! `doom`, keeping this module platform-independent.

use crate::game::{MAXPLAYERS, Skill, TicCmd};
use crate::player::BT_SPECIAL;

pub const MAXNETNODES: usize = 8;
pub const BACKUPTICS: usize = 12;
pub const RESENDCOUNT: i32 = 10;
pub const PL_DRONE: u8 = 0x80;
pub const NCMD_EXIT: u32 = 0x8000_0000;
pub const NCMD_RETRANSMIT: u32 = 0x4000_0000;
pub const NCMD_SETUP: u32 = 0x2000_0000;
pub const NCMD_KILL: u32 = 0x1000_0000;
pub const NCMD_CHECKSUM: u32 = 0x0fff_ffff;
pub const DEFAULT_DOOM_PORT: u16 = 5029;

/// Wire packet equivalent to `doomdata_t` for one batch of commands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetPacket {
    /// Flag bits (`NCMD_*`); NORMALUNIX checksum bits are zero on the wire.
    pub flags: u32,
    pub retransmitfrom: u8,
    pub starttic: u8,
    pub player: u8,
    pub cmds: Vec<TicCmd>,
}

impl NetPacket {
    pub fn new(flags: u32, player: u8, starttic: u8, cmds: Vec<TicCmd>) -> Self {
        Self {
            flags,
            retransmitfrom: 0,
            starttic,
            player,
            cmds,
        }
    }

    pub fn numtics(&self) -> u8 {
        self.cmds.len() as u8
    }

    /// Encode to the C `doomdata_t` byte layout (8 + 8*numtics bytes).
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        if self.cmds.len() > BACKUPTICS {
            return Err(format!(
                "network packet has too many tics: {}",
                self.cmds.len()
            ));
        }
        let mut out = Vec::with_capacity(8 + self.cmds.len() * 8);
        out.extend_from_slice(&self.flags.to_be_bytes());
        out.push(self.retransmitfrom);
        out.push(self.starttic);
        out.push(self.player);
        out.push(self.numtics());
        for cmd in &self.cmds {
            out.push(cmd.forward_move as u8);
            out.push(cmd.side_move as u8);
            out.extend_from_slice(&cmd.angle_turn.to_be_bytes());
            out.extend_from_slice(&cmd.consistancy.to_be_bytes());
            out.push(cmd.chat_char);
            out.push(cmd.buttons);
        }
        Ok(out)
    }

    /// Decode and validate a network packet. Invalid or truncated packets are
    /// rejected without panicking.
    pub fn decode(data: &[u8]) -> Result<Self, String> {
        if data.len() < 8 {
            return Err("network packet shorter than header".into());
        }
        let flags = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        if flags & NCMD_CHECKSUM != 0 {
            return Err("network packet has non-zero checksum bits".into());
        }
        let retransmitfrom = data[4];
        let starttic = data[5];
        let player = data[6];
        let numtics = data[7] as usize;
        if numtics > BACKUPTICS {
            return Err(format!("network packet numtics out of range: {numtics}"));
        }
        let expected = 8 + numtics * 8;
        if data.len() != expected {
            return Err(format!(
                "bad network packet length {} (expected {expected})",
                data.len()
            ));
        }
        let mut cmds = Vec::with_capacity(numtics);
        let mut off = 8;
        for _ in 0..numtics {
            let forward_move = data[off] as i8;
            let side_move = data[off + 1] as i8;
            let angle_turn = i16::from_be_bytes([data[off + 2], data[off + 3]]);
            let consistancy = i16::from_be_bytes([data[off + 4], data[off + 5]]);
            let chat_char = data[off + 6];
            let buttons = data[off + 7];
            off += 8;
            cmds.push(TicCmd {
                forward_move,
                side_move,
                angle_turn,
                consistancy,
                chat_char,
                buttons,
            });
        }
        Ok(Self {
            flags,
            retransmitfrom,
            starttic,
            player,
            cmds,
        })
    }
}

const SETUP_MAGIC: &[u8; 4] = b"RDSU";
const SETUP_VERSION: u8 = 1;
pub const SETUP_PACKET_SIZE: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupKind {
    Announce = 1,
    Ack = 2,
    Confirm = 3,
}

impl SetupKind {
    fn from_u8(v: u8) -> Result<Self, String> {
        match v {
            1 => Ok(Self::Announce),
            2 => Ok(Self::Ack),
            3 => Ok(Self::Confirm),
            _ => Err(format!("invalid setup packet kind {v}")),
        }
    }
}

/// Shared deterministic start configuration negotiated by the key player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupInfo {
    pub skill: Skill,
    pub episode: u8,
    pub map: u8,
    pub deathmatch: u8,
    pub nomonsters: bool,
    pub respawn: bool,
    pub fast: bool,
    pub ticdup: u8,
    pub extratic: bool,
    /// Deathmatch level timer in minutes (`-timer N` / `-avg` = 20); 0 = off.
    pub timer_minutes: u16,
}

impl Default for SetupInfo {
    fn default() -> Self {
        Self {
            skill: Skill::Medium,
            episode: 1,
            map: 1,
            deathmatch: 0,
            nomonsters: false,
            respawn: false,
            fast: false,
            ticdup: 1,
            extratic: false,
            timer_minutes: 0,
        }
    }
}

fn skill_to_u8(skill: Skill) -> u8 {
    match skill {
        Skill::Baby => 0,
        Skill::Easy => 1,
        Skill::Medium => 2,
        Skill::Hard => 3,
        Skill::Nightmare => 4,
    }
}

fn skill_from_u8(v: u8) -> Result<Skill, String> {
    match v {
        0 => Ok(Skill::Baby),
        1 => Ok(Skill::Easy),
        2 => Ok(Skill::Medium),
        3 => Ok(Skill::Hard),
        4 => Ok(Skill::Nightmare),
        _ => Err(format!("invalid skill value {v} in setup packet")),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupPacket {
    pub kind: SetupKind,
    pub sender: u8,
    pub info: SetupInfo,
}

impl SetupPacket {
    pub fn encode(&self) -> [u8; SETUP_PACKET_SIZE] {
        let mut out = [0u8; SETUP_PACKET_SIZE];
        out[0..4].copy_from_slice(SETUP_MAGIC);
        out[4] = SETUP_VERSION;
        out[5] = self.kind as u8;
        out[6] = self.sender;
        out[7] = skill_to_u8(self.info.skill);
        out[8] = self.info.episode;
        out[9] = self.info.map;
        out[10] = self.info.deathmatch;
        let mut flags = 0u8;
        if self.info.nomonsters {
            flags |= 1;
        }
        if self.info.respawn {
            flags |= 2;
        }
        if self.info.fast {
            flags |= 4;
        }
        if self.info.extratic {
            flags |= 8;
        }
        out[11] = flags;
        out[12] = self.info.ticdup;
        out[13] = 0;
        out[14..16].copy_from_slice(&self.info.timer_minutes.to_le_bytes());
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, String> {
        if data.len() != SETUP_PACKET_SIZE || &data[0..4] != SETUP_MAGIC {
            return Err("invalid setup packet".into());
        }
        if data[4] != SETUP_VERSION {
            return Err(format!("unsupported network setup version {}", data[4]));
        }
        let kind = SetupKind::from_u8(data[5])?;
        let sender = data[6];
        if usize::from(sender) >= MAXPLAYERS {
            return Err(format!("invalid setup sender {sender}"));
        }
        let skill = skill_from_u8(data[7])?;
        let episode = data[8];
        let map = data[9];
        let deathmatch = data[10];
        if deathmatch > 2 {
            return Err(format!("invalid deathmatch mode {deathmatch}"));
        }
        let flags = data[11];
        let ticdup = data[12];
        if !(1..=9).contains(&ticdup) {
            return Err(format!("invalid ticdup {ticdup}"));
        }
        let timer_minutes = u16::from_le_bytes([data[14], data[15]]);
        Ok(Self {
            kind,
            sender,
            info: SetupInfo {
                skill,
                episode,
                map,
                deathmatch,
                nomonsters: flags & 1 != 0,
                respawn: flags & 2 != 0,
                fast: flags & 4 != 0,
                ticdup,
                extratic: flags & 8 != 0,
                timer_minutes,
            },
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetEvent {
    PlayerExit { player: usize, node: usize },
}

/// Pure lockstep network state corresponding to `d_net.c` globals.
#[derive(Debug, Clone)]
pub struct NetGame {
    pub consoleplayer: usize,
    pub numplayers: usize,
    pub numnodes: usize,
    pub ticdup: i32,
    pub extratic: i32,
    pub nodeingame: [bool; MAXNETNODES],
    pub nettics: [i32; MAXNETNODES],
    pub nodeforplayer: [usize; MAXPLAYERS],
    pub remoteresend: [bool; MAXNETNODES],
    pub resendto: [i32; MAXNETNODES],
    pub resendcount: [i32; MAXNETNODES],
    pub localcmds: [TicCmd; BACKUPTICS],
    pub netcmds: [[TicCmd; BACKUPTICS]; MAXPLAYERS],
    pub maketic: i32,
    pub maxsend: i32,
    pub skiptics: i32,
    consistancy: [[i16; BACKUPTICS]; MAXPLAYERS],
    resend_pending: bool,
}

impl NetGame {
    pub fn new(
        consoleplayer: usize,
        numnodes: usize,
        numplayers: usize,
        ticdup: i32,
        extratic: bool,
    ) -> Result<Self, String> {
        if numnodes == 0
            || numnodes > MAXNETNODES
            || numplayers == 0
            || numplayers > MAXPLAYERS
            || numplayers > numnodes
        {
            return Err(format!(
                "invalid network player/node counts: {numplayers} players, {numnodes} nodes"
            ));
        }
        if consoleplayer >= numnodes {
            return Err(format!(
                "consoleplayer {consoleplayer} out of range for {numnodes} nodes"
            ));
        }
        let ticdup = ticdup.clamp(1, 9);
        let mut nodeingame = [false; MAXNETNODES];
        for entry in nodeingame.iter_mut().take(numnodes) {
            *entry = true;
        }
        let mut nodeforplayer = [0usize; MAXPLAYERS];
        nodeforplayer[consoleplayer] = 0;
        let maxsend = (BACKUPTICS as i32 / (2 * ticdup) - 1).max(1);
        Ok(Self {
            consoleplayer,
            numplayers,
            numnodes,
            ticdup,
            extratic: i32::from(extratic),
            nodeingame,
            nettics: [0; MAXNETNODES],
            nodeforplayer,
            remoteresend: [false; MAXNETNODES],
            resendto: [0; MAXNETNODES],
            resendcount: [0; MAXNETNODES],
            localcmds: [TicCmd::default(); BACKUPTICS],
            netcmds: [[TicCmd::default(); BACKUPTICS]; MAXPLAYERS],
            maketic: 0,
            maxsend,
            skiptics: 0,
            consistancy: [[0; BACKUPTICS]; MAXPLAYERS],
            resend_pending: false,
        })
    }

    /// `ExpandTics`: reconstruct the full tic number from a wrapped byte using
    /// the receiver's current `maketic`.
    pub fn expand_tics(&self, low: u8) -> Result<i32, String> {
        let low = i32::from(low);
        let delta = low - (self.maketic & 0xff);
        if (-64..=64).contains(&delta) {
            Ok((self.maketic & !0xff) + low)
        } else if delta > 64 {
            Ok((self.maketic & !0xff) - 256 + low)
        } else {
            Ok((self.maketic & !0xff) + 256 + low)
        }
    }

    /// `GetPackets` packet handling. Returns player-exit events and fatal
    /// protocol errors; malformed/duplicate/out-of-order packets are ignored.
    pub fn receive_packet(
        &mut self,
        node: usize,
        packet: &NetPacket,
    ) -> Result<Vec<NetEvent>, String> {
        if packet.flags & NCMD_SETUP != 0 || node >= self.numnodes {
            return Ok(Vec::new());
        }
        let netconsole = usize::from(packet.player & !PL_DRONE);
        if netconsole >= MAXPLAYERS {
            return Ok(Vec::new());
        }
        let realstart = self.expand_tics(packet.starttic)?;
        let realend = realstart + packet.cmds.len() as i32;

        if packet.flags & NCMD_EXIT != 0 {
            if !self.nodeingame[node] {
                return Ok(Vec::new());
            }
            self.nodeingame[node] = false;
            return Ok(vec![NetEvent::PlayerExit {
                player: netconsole,
                node,
            }]);
        }
        if packet.flags & NCMD_KILL != 0 {
            return Err("Killed by network driver".into());
        }
        self.nodeforplayer[netconsole] = node;

        if self.resendcount[node] <= 0 && (packet.flags & NCMD_RETRANSMIT) != 0 {
            self.resendto[node] = self.expand_tics(packet.retransmitfrom)?;
            self.resendcount[node] = RESENDCOUNT;
            self.resend_pending = true;
        } else {
            self.resendcount[node] -= 1;
        }

        if realend <= self.nettics[node] {
            return Ok(Vec::new());
        }
        if realstart > self.nettics[node] {
            self.remoteresend[node] = true;
            return Ok(Vec::new());
        }
        let mut src_idx = (self.nettics[node] - realstart) as usize;
        if src_idx >= packet.cmds.len() && self.nettics[node] < realend {
            return Ok(Vec::new());
        }
        self.remoteresend[node] = false;
        while self.nettics[node] < realend && src_idx < packet.cmds.len() {
            let buf = (self.nettics[node] as usize) % BACKUPTICS;
            self.netcmds[netconsole][buf] = packet.cmds[src_idx];
            self.nettics[node] += 1;
            src_idx += 1;
        }
        Ok(Vec::new())
    }

    /// `NetUpdate` send half: build one packet per active node from the local
    /// command ring, advancing `resendto` like C. Node 0 is delivered to the
    /// local rebound slot immediately; remote packets are returned for sending.
    pub fn build_packets(&mut self) -> Result<Vec<(usize, NetPacket)>, String> {
        let mut outgoing = Vec::new();
        for node in 0..self.numnodes {
            if !self.nodeingame[node] {
                continue;
            }
            let realstart = self.resendto[node];
            let numtics = self.maketic - realstart;
            if numtics < 0 || numtics as usize > BACKUPTICS {
                return Err("NetUpdate: netbuffer->numtics > BACKUPTICS".into());
            }
            let mut cmds = Vec::with_capacity(numtics as usize);
            for j in 0..numtics {
                let idx = ((realstart + j) as usize) % BACKUPTICS;
                cmds.push(self.localcmds[idx]);
            }
            self.resendto[node] = self.maketic - self.extratic;
            let (flags, retransmitfrom) = if self.remoteresend[node] {
                (NCMD_RETRANSMIT, (self.nettics[node] & 0xff) as u8)
            } else {
                (0, 0)
            };
            let packet = NetPacket {
                flags,
                retransmitfrom,
                starttic: (realstart & 0xff) as u8,
                player: self.consoleplayer as u8,
                cmds,
            };
            if node == 0 {
                let events = self.receive_packet(0, &packet)?;
                debug_assert!(events.is_empty());
            } else {
                outgoing.push((node, packet));
            }
        }
        self.resend_pending = false;
        Ok(outgoing)
    }

    /// Add a local command at `maketic` and build outgoing packets.
    pub fn add_local_cmd(&mut self, cmd: TicCmd) -> Result<Vec<(usize, NetPacket)>, String> {
        let idx = (self.maketic as usize) % BACKUPTICS;
        self.localcmds[idx] = cmd;
        self.maketic += 1;
        self.build_packets()
    }

    /// Stamp `consistancy` from the slot this command will occupy.
    pub fn stamp_local_consistency(&mut self, cmd: &mut TicCmd) {
        let buf = (self.maketic as usize) % BACKUPTICS;
        cmd.consistancy = self.consistancy[self.consoleplayer.min(MAXPLAYERS - 1)][buf];
    }

    /// Check/update C's periodic consistency probe for one player.
    pub fn consistency_step(
        &mut self,
        player: usize,
        gametic: i32,
        cmd: &TicCmd,
        next_value: i16,
    ) -> Result<(), String> {
        if player >= MAXPLAYERS || gametic % self.ticdup != 0 {
            return Ok(());
        }
        let buf = ((gametic / self.ticdup) as usize) % BACKUPTICS;
        if gametic > BACKUPTICS as i32 && self.consistancy[player][buf] != cmd.consistancy {
            return Err(format!(
                "consistency failure ({} should be {})",
                cmd.consistancy, self.consistancy[player][buf]
            ));
        }
        self.consistancy[player][buf] = next_value;
        Ok(())
    }

    /// Number of network tics available relative to `gametic/ticdup`.
    pub fn available_tics(&self, gametic: i32) -> i32 {
        let mut lowtic = i32::MAX;
        for node in 0..self.numnodes {
            if self.nodeingame[node] && self.nettics[node] < lowtic {
                lowtic = self.nettics[node];
            }
        }
        if lowtic == i32::MAX {
            return 0;
        }
        lowtic - gametic / self.ticdup
    }

    /// Command for `player` at simulation tic `gametic`, including C's
    /// duplicate-tic masking of chat/special buttons after the first tick.
    pub fn cmd_for_player(&self, player: usize, gametic: i32) -> TicCmd {
        let buf = ((gametic / self.ticdup) as usize) % BACKUPTICS;
        let mut cmd = self.netcmds[player.min(MAXPLAYERS - 1)][buf];
        if self.ticdup > 1 && gametic % self.ticdup != 0 {
            cmd.chat_char = 0;
            if cmd.buttons & BT_SPECIAL != 0 {
                cmd.buttons = 0;
            }
        }
        cmd
    }

    pub fn take_resend_pending(&mut self) -> bool {
        std::mem::take(&mut self.resend_pending)
    }

    pub fn any_remoteresend(&self) -> bool {
        self.remoteresend.iter().any(|&v| v)
    }

    /// `D_QuitNetGame` exit packets for all remote active nodes.
    pub fn exit_packets(&self) -> Vec<(usize, NetPacket)> {
        let mut out = Vec::new();
        for node in 1..self.numnodes {
            if self.nodeingame[node] {
                out.push((
                    node,
                    NetPacket {
                        flags: NCMD_EXIT,
                        retransmitfrom: 0,
                        starttic: 0,
                        player: self.consoleplayer as u8,
                        cmds: Vec::new(),
                    },
                ));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(fwd: i8, turn: i16, buttons: u8) -> TicCmd {
        TicCmd {
            forward_move: fwd,
            side_move: -3,
            angle_turn: turn,
            consistancy: 0x1234,
            chat_char: b'a',
            buttons,
        }
    }

    #[test]
    fn packet_codec_matches_c_layout_and_roundtrips() {
        let pkt = NetPacket {
            flags: NCMD_RETRANSMIT,
            retransmitfrom: 0xfe,
            starttic: 0x80,
            player: 2,
            cmds: vec![cmd(50, -1280, 0x81), cmd(-7, 1279, 0)],
        };
        let bytes = pkt.encode().unwrap();
        assert_eq!(bytes.len(), 8 + 16);
        assert_eq!(&bytes[0..4], &[0x40, 0x00, 0x00, 0x00]);
        assert_eq!(&bytes[4..8], &[0xfe, 0x80, 2, 2]);
        assert_eq!(bytes[8], 50);
        assert_eq!(bytes[9], (-3i8) as u8);
        assert_eq!(&bytes[10..12], &(-1280i16).to_be_bytes());
        assert_eq!(&bytes[12..14], &0x1234i16.to_be_bytes());
        assert_eq!(NetPacket::decode(&bytes).unwrap(), pkt);

        // Zero commands is a valid 8-byte EXIT/setup-ish packet.
        let exit = NetPacket {
            flags: NCMD_EXIT,
            retransmitfrom: 0,
            starttic: 0,
            player: 1,
            cmds: Vec::new(),
        };
        let eb = exit.encode().unwrap();
        assert_eq!(eb.len(), 8);
        assert_eq!(NetPacket::decode(&eb).unwrap(), exit);

        // Malformed inputs are rejected safely.
        assert!(NetPacket::decode(&bytes[..7]).is_err());
        assert!(NetPacket::decode(&bytes[..bytes.len() - 1]).is_err());
        let mut bad = bytes.clone();
        bad[7] = 13;
        assert!(NetPacket::decode(&bad).is_err());
        let mut non_normal = bytes.clone();
        non_normal[3] = 1;
        assert!(NetPacket::decode(&non_normal).is_err());
    }

    #[test]
    fn setup_packet_codec_roundtrips_and_rejects_bad_data() {
        let info = SetupInfo {
            skill: Skill::Hard,
            episode: 2,
            map: 4,
            deathmatch: 2,
            nomonsters: true,
            respawn: true,
            fast: true,
            ticdup: 3,
            extratic: true,
            timer_minutes: 20,
        };
        let pkt = SetupPacket {
            kind: SetupKind::Ack,
            sender: 2,
            info,
        };
        let bytes = pkt.encode();
        assert_eq!(bytes.len(), SETUP_PACKET_SIZE);
        assert_eq!(SetupPacket::decode(&bytes).unwrap(), pkt);
        let mut bad = bytes;
        bad[4] = 2;
        assert!(SetupPacket::decode(&bad).is_err());
        bad[4] = SETUP_VERSION;
        bad[12] = 0;
        assert!(SetupPacket::decode(&bad).is_err());
        assert!(SetupPacket::decode(&bytes[..8]).is_err());
    }

    #[test]
    fn expand_tics_wraps_in_both_directions_and_holds_boundaries() {
        let mut game = NetGame::new(0, 2, 2, 1, false).unwrap();
        game.maketic = 250;
        assert_eq!(game.expand_tics(250).unwrap(), 250);
        assert_eq!(game.expand_tics(0).unwrap(), 256);
        assert_eq!(game.expand_tics(186).unwrap(), 186);
        game.maketic = 257;
        assert_eq!(game.expand_tics(1).unwrap(), 257);
        assert_eq!(game.expand_tics(255).unwrap(), 255);
        game.maketic = 100;
        assert_eq!(game.expand_tics(36).unwrap(), 36);
        assert_eq!(game.expand_tics(164).unwrap(), 164);
    }

    #[test]
    fn lockstep_commands_duplicates_exit_and_retransmit() {
        let mut game = NetGame::new(0, 2, 2, 1, false).unwrap();
        // One local command goes into the node-0 rebound slot and is available.
        let out = game.add_local_cmd(cmd(10, 0, 0)).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, 1);
        assert_eq!(game.nettics[0], 1);
        // Remote node 1 has not sent tic 0 yet, so lowtic is still 0.
        assert_eq!(game.available_tics(0), 0);
        assert_eq!(game.cmd_for_player(0, 0).forward_move, 10);

        // Remote packet for player 1, tic 0.
        let remote = NetPacket::new(0, 1, 0, vec![cmd(-5, 128, 1), cmd(20, 0, 0x80)]);
        let packets = game.receive_packet(1, &remote).unwrap();
        assert!(packets.is_empty());
        assert_eq!(game.nettics[1], 2);
        assert_eq!(game.available_tics(0), 1);
        assert_eq!(game.cmd_for_player(1, 0).forward_move, -5);
        assert_eq!(game.cmd_for_player(1, 1).buttons, 0x80);
        // Duplicate packet is ignored.
        game.receive_packet(1, &remote).unwrap();
        assert_eq!(game.nettics[1], 2);

        // Out-of-order old tic ignored; gap sets retransmit request state.
        let old = NetPacket::new(0, 1, 0, vec![cmd(1, 0, 0)]);
        game.receive_packet(1, &old).unwrap();
        assert_eq!(game.nettics[1], 2);
        let gap = NetPacket::new(0, 1, 3, vec![cmd(1, 0, 0)]);
        game.receive_packet(1, &gap).unwrap();
        assert!(game.remoteresend[1]);

        // Missing tics are recovered from a packet that starts before nettics.
        let resend = NetPacket::new(0, 1, 2, vec![cmd(30, 0, 0)]);
        game.receive_packet(1, &resend).unwrap();
        assert!(!game.remoteresend[1]);
        assert_eq!(game.nettics[1], 3);
        assert_eq!(game.cmd_for_player(1, 2).forward_move, 30);

        // Exit event removes the node/player and stops contributing to lowtic.
        let exit = NetPacket {
            flags: NCMD_EXIT,
            retransmitfrom: 0,
            starttic: 0,
            player: 1,
            cmds: Vec::new(),
        };
        let events = game.receive_packet(1, &exit).unwrap();
        assert_eq!(events, vec![NetEvent::PlayerExit { player: 1, node: 1 }]);
        assert!(!game.nodeingame[1]);
        assert_eq!(game.exit_packets().len(), 0);
    }

    #[test]
    fn retransmit_request_rewinds_sender_and_builds_flagged_packet() {
        let mut game = NetGame::new(0, 2, 2, 1, false).unwrap();
        game.add_local_cmd(cmd(1, 0, 0)).unwrap();
        game.add_local_cmd(cmd(2, 0, 0)).unwrap();
        // Peer asks for tics from 0.
        let req = NetPacket {
            flags: NCMD_RETRANSMIT,
            retransmitfrom: 0,
            starttic: 0,
            player: 1,
            cmds: Vec::new(),
        };
        game.receive_packet(1, &req).unwrap();
        assert!(game.take_resend_pending());
        assert_eq!(game.resendto[1], 0);
        let out = game.build_packets().unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].1.starttic, 0);
        assert_eq!(out[0].1.cmds.len(), 2);
        assert_eq!(out[0].1.cmds[0].forward_move, 1);
        assert_eq!(out[0].1.cmds[1].forward_move, 2);
    }

    #[test]
    fn ticdup_repeats_command_and_clears_chat_special_on_duplicates() {
        let mut game = NetGame::new(0, 2, 2, 2, false).unwrap();
        game.add_local_cmd(cmd(10, 5, 0x80 | 2)).unwrap();
        game.add_local_cmd(cmd(20, 0, 0)).unwrap();
        let first = game.cmd_for_player(0, 0);
        let second = game.cmd_for_player(0, 1);
        let third = game.cmd_for_player(0, 2);
        assert_eq!(first.buttons, 0x82);
        assert_eq!(first.chat_char, b'a');
        assert_eq!(second.buttons, 0);
        assert_eq!(second.chat_char, 0);
        assert_eq!(third.forward_move, 20);
    }

    #[test]
    fn consistency_check_trips_after_backuptics() {
        let mut game = NetGame::new(0, 2, 2, 1, false).unwrap();
        let mut c = cmd(0, 0, 0);
        c.consistancy = 7;
        game.consistency_step(1, 0, &c, 7).unwrap();
        let expected = game.cmds_consistency_for_test(1, 0);
        assert_eq!(expected, 7);
        // Later slot mismatch reports the C-style error.
        let buf = (13usize) % BACKUPTICS;
        game.set_consistency_for_test(1, buf, 42);
        let mut bad = c;
        bad.consistancy = 43;
        let err = game.consistency_step(1, 13, &bad, 0).unwrap_err();
        assert!(err.contains("consistency failure (43 should be 42)"));
    }

    impl NetGame {
        fn cmds_consistency_for_test(&self, player: usize, buf: usize) -> i16 {
            self.consistancy[player][buf]
        }
        fn set_consistency_for_test(&mut self, player: usize, buf: usize, v: i16) {
            self.consistancy[player][buf] = v;
        }
    }
}
