// SPDX-License-Identifier: GPL-2.0-only

//! Blocking Rust-Rust setup handshake and in-session network runtime.
//!
//! The wire data for gameplay stays in `doom-engine::net`; this module owns
//! the non-blocking UDP socket (`doom-platform::net::UdpNet`) and the setup
//! arbitration loop (Announce -> Ack -> Confirm) with a bounded timeout.

use std::time::{Duration, Instant};

use doom_engine::game::MAXPLAYERS;
use doom_engine::net::{NetGame, NetPacket, SetupInfo, SetupKind, SetupPacket};
use doom_platform::net::UdpNet;

use crate::cli::NetOptions;

const SETUP_TIMEOUT: Duration = Duration::from_secs(30);

pub struct NetRuntime {
    pub transport: UdpNet,
    pub game: NetGame,
    pub info: SetupInfo,
    pub players_in_game: [bool; MAXPLAYERS],
    pub budget: u32,
    quit_sent: bool,
}

impl NetRuntime {
    pub fn new(transport: UdpNet, info: SetupInfo, consoleplayer: usize) -> Result<Self, String> {
        let numnodes = transport.num_remote_nodes() + 1;
        let game = NetGame::new(
            consoleplayer,
            numnodes,
            numnodes,
            i32::from(info.ticdup),
            info.extratic,
        )?;
        let mut players_in_game = [false; MAXPLAYERS];
        for p in players_in_game.iter_mut().take(numnodes) {
            *p = true;
        }
        Ok(Self {
            transport,
            game,
            info,
            players_in_game,
            budget: 0,
            quit_sent: false,
        })
    }

    pub fn send_packets(&mut self, packets: &[(usize, NetPacket)]) -> Result<(), String> {
        for (node, packet) in packets {
            let bytes = packet.encode()?;
            self.transport.send_to_node(*node, &bytes)?;
        }
        Ok(())
    }

    pub fn disconnect(&mut self) {
        if self.quit_sent {
            return;
        }
        self.quit_sent = true;
        let packets = self.game.exit_packets();
        for _ in 0..4 {
            for (node, packet) in &packets {
                if let Ok(bytes) = packet.encode() {
                    let _ = self.transport.send_to_node(*node, &bytes);
                }
            }
        }
    }
}

impl Drop for NetRuntime {
    fn drop(&mut self) {
        self.disconnect();
    }
}

/// Run the setup handshake on a freshly bound transport. The key player
/// (`consoleplayer == 0`) sends Announce until every remote player ACKs and
/// then broadcasts Confirm; followers wait for Announce, ACK it, and wait for
/// Confirm. The key player's chosen options are returned to all peers.
pub fn establish(
    options: &NetOptions,
    leader_info: SetupInfo,
) -> Result<(NetRuntime, SetupInfo), String> {
    let mut transport = UdpNet::bind(options.port, &options.hosts, options.port)?;
    let numnodes = options.numnodes();
    let info = if options.consoleplayer == 0 {
        key_handshake(&mut transport, numnodes, leader_info)?
    } else {
        follower_handshake(&mut transport, numnodes, options.consoleplayer)?
    };
    let runtime = NetRuntime::new(transport, info, options.consoleplayer)?;
    Ok((runtime, info))
}

fn key_handshake(
    transport: &mut UdpNet,
    numnodes: usize,
    info: SetupInfo,
) -> Result<SetupInfo, String> {
    let announce = SetupPacket {
        kind: SetupKind::Announce,
        sender: 0,
        info,
    }
    .encode();
    let confirm = SetupPacket {
        kind: SetupKind::Confirm,
        sender: 0,
        info,
    }
    .encode();
    let mut acks = [false; MAXPLAYERS];
    acks[0] = true;
    let deadline = Instant::now() + SETUP_TIMEOUT;
    let mut next_announce = Instant::now();
    loop {
        if Instant::now() >= next_announce {
            for node in 1..numnodes {
                let _ = transport.send_to_node(node, &announce);
            }
            next_announce = Instant::now() + Duration::from_millis(20);
        }
        for (node, bytes) in transport.recv_all()? {
            if node == 0 || node >= numnodes {
                continue;
            }
            let Ok(pkt) = SetupPacket::decode(&bytes) else {
                continue;
            };
            if pkt.kind == SetupKind::Ack {
                let sender = usize::from(pkt.sender);
                if sender >= 1 && sender < numnodes && pkt.info == info {
                    acks[sender] = true;
                }
            }
        }
        if (1..numnodes).all(|p| acks[p]) {
            // Send Confirm multiple times to make setup loss-tolerant on UDP.
            for _ in 0..5 {
                for node in 1..numnodes {
                    let _ = transport.send_to_node(node, &confirm);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            return Ok(info);
        }
        if Instant::now() >= deadline {
            return Err("network setup timeout waiting for players".into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn follower_handshake(
    transport: &mut UdpNet,
    numnodes: usize,
    consoleplayer: usize,
) -> Result<SetupInfo, String> {
    let deadline = Instant::now() + SETUP_TIMEOUT;
    let mut setup: Option<SetupInfo> = None;
    let me = consoleplayer as u8;
    loop {
        for (node, bytes) in transport.recv_all()? {
            let Ok(pkt) = SetupPacket::decode(&bytes) else {
                continue;
            };
            match pkt.kind {
                SetupKind::Announce if pkt.sender == 0 => {
                    setup = Some(pkt.info);
                    let ack = SetupPacket {
                        kind: SetupKind::Ack,
                        sender: me,
                        info: pkt.info,
                    }
                    .encode();
                    if node >= 1 && node < numnodes {
                        let _ = transport.send_to_node(node, &ack);
                    }
                }
                SetupKind::Confirm if pkt.sender == 0 && setup == Some(pkt.info) => {
                    return Ok(pkt.info);
                }
                _ => {}
            }
        }
        if let Some(info) = setup {
            // Re-ACK periodically until the key player has collected everyone.
            let ack = SetupPacket {
                kind: SetupKind::Ack,
                sender: me,
                info,
            }
            .encode();
            for node in 1..numnodes {
                let _ = transport.send_to_node(node, &ack);
            }
        }
        if Instant::now() >= deadline {
            return Err("network setup timeout waiting for key player".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
