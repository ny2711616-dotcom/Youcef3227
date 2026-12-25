//! The server's ClientboundPlayerAbilitiesPacket on the local player (`ClientPacketListener
//! .handlePlayerAbilities`).
use super::*;

/// `Abilities.walkingSpeed` before the server sends one.
const WALKING_SPEED: f32 = 0.1;

/// The walking speed `AbstractClientPlayer.getFieldOfViewModifier` divides the movement speed by:
/// the last abilities packet's (`Abilities.setWalkingSpeed`), else the default.
fn walking_speed(abilities: Option<&play::PlayerAbilities>) -> f32 {
    abilities.map_or(WALKING_SPEED, |a| a.walking_speed)
}

impl Game<'_> {
    /// ClientPacketListener.handlePlayerAbilities: the player flies, may fly
    /// and is invulnerable as the server says (bits 2, 4 and 1). The walking
    /// speed is read where the field of view needs it
    /// ([`Game::remote_walking_speed`]), the instabuild bit where the packet
    /// is handled (`Game::creative`).
    ///
    /// Starling: also for a LocalPlayer made after the packet came (it follows Login): without
    /// one since the last respawn, the game mode's (GameType.updatePlayerAbilities).
    pub(super) fn apply_remote_abilities(&mut self) {
        let abilities = self.remote.as_ref().and_then(|r| r.abilities.clone());
        let spectator = self.spectator();
        let creative = self.creative;
        let Some(player) = self.player.as_mut() else {
            return;
        };
        match abilities {
            Some(a) => {
                player.invulnerable = a.flags & 1 != 0;
                player.flying = a.flags & 2 != 0;
                player.may_fly = a.flags & 4 != 0;
                player.flying_speed = a.flying_speed;
            }
            None => {
                player.invulnerable = creative || spectator;
                player.may_fly = creative || spectator;
                player.flying = spectator;
            }
        }
    }
        pub(super) fn shield_auto_mod(&self, flip: bool) -> bool {
        use std::sync::atomic::{AtomicBool, Ordering};
        static ON: AtomicBool = AtomicBool::new(false);
        if flip {
            !ON.fetch_xor(true, Ordering::Relaxed)
        } else {
            ON.load(Ordering::Relaxed)
        }
    }
    pub(super) fn shield_auto_tick(&mut self) {
        use horizon_core::geometry::Vec3;
        use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
        static PREV: AtomicUsize = AtomicUsize::new(usize::MAX);
        static HOLD: AtomicU32 = AtomicU32::new(0);
        static WAIT: AtomicU32 = AtomicU32::new(0);
        const RANGE: f64 = 5.0;
        const REACH: f64 = 2.9;
        const TURN_STEP: f32 = 66.0;
        const GIVE_UP: u32 = 100;
        let prev = PREV.load(Ordering::Relaxed);
        if !self.shield_auto_mod(false) {
            if prev != usize::MAX {
                self.selected = prev;
                PREV.store(usize::MAX, Ordering::Relaxed);
            }
            return;
        }
        let wait = WAIT.load(Ordering::Relaxed);
        if wait > 0 {
            WAIT.store(wait - 1, Ordering::Relaxed);
            return;
        }
        let Some(eye) = self.eye_position() else {
            return;
        };
        let own = self.remote.as_ref().map_or(-1, |r| r.entity_id);
        let mut foe: Option<(i32, [f64; 3], f64)> = None;
        for m in &self.mobs {
            if &*m.kind.id != "minecraft:player" || m.id as i32 == own {
                continue;
            }
            if m.extra.using_item <= 0
                || !matches!(
                    m.extra.use_animation,
                    horizon_core::use_animation::UseAnimation::Block
                )
            {
                continue;
            }
            let c = m.center();
            let d = ((c[0] - eye[0]).powi(2) + (c[1] - eye[1]).powi(2) + (c[2] - eye[2]).powi(2))
                .sqrt();
            if d <= RANGE && foe.is_none_or(|(_, _, b)| d < b) {
                foe = Some((m.id as i32, c, d));
            }
        }
        let Some((id, c, _)) = foe else {
            if prev != usize::MAX {
                self.selected = prev;
                PREV.store(usize::MAX, Ordering::Relaxed);
            }
            return;
        };
        let swapped = prev != usize::MAX;
        if !swapped {
            let Some(axe) = (0..9).find(|&i| {
                self.inventory[i]
                    .as_ref()
                    .is_some_and(|s| s.item.ends_with("_axe"))
            }) else {
                return;
            };
            if self.selected != axe {
                PREV.store(self.selected, Ordering::Relaxed);
                self.selected = axe;
                self.remote_send_carried();
                HOLD.store(0, Ordering::Relaxed);
                return;
            }
        }
        let speed = self
            .own_attribute("minecraft:attack_speed")
            .unwrap_or_else(|| self.main_hand_attack_speed());
        let need = horizon_client::attack_strength::delay(speed) as u32 + 2;
        let held = if swapped {
            HOLD.fetch_add(1, Ordering::Relaxed) + 1
        } else {
            need
        };
        if swapped && held > GIVE_UP {
            self.selected = prev;
            PREV.store(usize::MAX, Ordering::Relaxed);
            return;
        }
        if held < need {
            return;
        }
        let (yaw, pitch) = self.interaction_rotation();
        let start = Vec3::new(eye[0], eye[1], eye[2]);
        let end = start.add_vector(Vec3::direction_from_rotation(pitch, yaw).scale(REACH));
        let pad = Vec3::new(0.1, 0.1, 0.1);
        let hit = self
            .mobs
            .iter()
            .find(|m| m.id as i32 == id)
            .and_then(|m| m.hitbox().inflate(pad).clip(start, end))
            .map(|h| start.vector_to(h).length());
        if let Some(distance) = hit {
            if self.remote_attack_entity(id, distance) {
                self.remote_swing_packet();
                if swapped {
                    self.selected = prev;
                    PREV.store(usize::MAX, Ordering::Relaxed);
                }
                WAIT.store(10, Ordering::Relaxed);
            }
            return;
        }
        let (dx, dy, dz) = (c[0] - eye[0], c[1] - eye[1], c[2] - eye[2]);
        let want_yaw = (-dx).atan2(dz).to_degrees() as f32;
        let want_pitch = (-dy.atan2((dx * dx + dz * dz).sqrt())).to_degrees() as f32;
        let mut dyaw = (want_yaw - self.yaw) % 360.0;
        if dyaw > 180.0 {
            dyaw -= 360.0;
        } else if dyaw < -180.0 {
            dyaw += 360.0;
        }
        self.yaw += dyaw.clamp(-TURN_STEP, TURN_STEP);
        self.pitch =
            (self.pitch + (want_pitch - self.pitch).clamp(-TURN_STEP, TURN_STEP)).clamp(-90.0, 90.0);
    }
    pub(super) fn respawn_auto_mod(&self, flip: bool) -> bool {
        use std::sync::atomic::{AtomicBool, Ordering};
        static ON: AtomicBool = AtomicBool::new(false);
        if flip {
            !ON.fetch_xor(true, Ordering::Relaxed)
        } else {
            ON.load(Ordering::Relaxed)
        }
    }
    pub(super) fn respawn_auto_tick(&mut self) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static DEAD: AtomicU32 = AtomicU32::new(0);
        if !self.respawn_auto_mod(false) || self.screen != Screen::Dead {
            DEAD.store(0, Ordering::Relaxed);
            return;
        }
        let n = DEAD.fetch_add(1, Ordering::Relaxed) + 1;
        if n == 25 {
            self.remote_respawn();
        }
        if n > 120 {
            DEAD.store(0, Ordering::Relaxed);
        }
    }
    pub(super) fn hold_mod(&self, flip: bool) -> bool {
        use std::sync::atomic::{AtomicBool, Ordering};
        static ON: AtomicBool = AtomicBool::new(false);
        static HELD: AtomicBool = AtomicBool::new(false);
        if flip {
            ON.fetch_xor(true, Ordering::Relaxed);
        }
        let on = ON.load(Ordering::Relaxed);
        let want = on && self.remote.is_some();
        if want != HELD.swap(want, Ordering::Relaxed) {
            crate::platform::keep_working("connection", "Starling is holding the server connection", want);
        }
        on
            }
        pub(super) fn mace_auto_mod(&self, flip: bool) -> bool {
        use std::sync::atomic::{AtomicBool, Ordering};
        static ON: AtomicBool = AtomicBool::new(false);
        if flip {
            !ON.fetch_xor(true, Ordering::Relaxed)
        } else {
            ON.load(Ordering::Relaxed)
        }
    }
        fn mace_auto_tick_old(&mut self) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static WAIT: AtomicU32 = AtomicU32::new(0);
        const AIR_ONLY: bool = true;
        const GAP_TICKS: u32 = 10;
        if !self.mace_auto_mod(false) || !self.holds_mace() {
            return;
        }
        let wait = WAIT.load(Ordering::Relaxed);
        if wait > 0 {
            WAIT.store(wait - 1, Ordering::Relaxed);
            return;
        }
        let Some(p) = self.player.as_ref() else {
            return;
        };
        if AIR_ONLY && p.ground.on_ground {
            return;
        }
        let Some(eye) = self.eye_position() else {
            return;
        };
        let own = self.remote.as_ref().map_or(-1, |r| r.entity_id);
        let mut best: Option<(i32, f64)> = None;
        for m in &self.mobs {
            if &*m.kind.id != "minecraft:player" || m.id as i32 == own {
                continue;
            }
            let c = m.center();
            let d = ((c[0] - eye[0]).powi(2) + (c[1] - eye[1]).powi(2) + (c[2] - eye[2]).powi(2))
                .sqrt()
                - 0.4;
            if best.is_none_or(|(_, b)| d < b) {
                best = Some((m.id as i32, d));
            }
        }
        let Some((id, distance)) = best else {
            return;
        };
        if self.remote_attack_entity(id, distance) {
            self.remote_swing_packet();
            WAIT.store(GAP_TICKS - 1, Ordering::Relaxed);
        }
        }
        pub(super) fn scaffold_mod(&self, flip: bool) -> bool {
        use std::sync::atomic::{AtomicBool, Ordering};
        static ON: AtomicBool = AtomicBool::new(false);
        if flip {
            !ON.fetch_xor(true, Ordering::Relaxed)
        } else {
            ON.load(Ordering::Relaxed)
        }
    }
        fn mace_auto_tick_v2(&mut self) {
        use horizon_core::geometry::Vec3;
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
        static WAIT: AtomicU32 = AtomicU32::new(0);
        static SEED: AtomicU32 = AtomicU32::new(12345);
        static SEEN: AtomicBool = AtomicBool::new(false);
        const AIR_ONLY: bool = true;
        const REACH: f64 = 2.9;
        const AIM_RANGE: f64 = 3.6;
        const TURN_STEP: f32 = 18.0;
        fn rnd() -> u32 {
            let s = SEED
                .load(std::sync::atomic::Ordering::Relaxed)
                .wrapping_mul(1103515245)
                .wrapping_add(12345);
            SEED.store(s, std::sync::atomic::Ordering::Relaxed);
            s >> 16
        }
        if !self.mace_auto_mod(false) || !self.holds_mace() {
            SEEN.store(false, Ordering::Relaxed);
            return;
        }
        let wait = WAIT.load(Ordering::Relaxed);
        if wait > 0 {
            WAIT.store(wait - 1, Ordering::Relaxed);
            return;
        }
        let Some(p) = self.player.as_ref() else {
            return;
        };
        if AIR_ONLY && p.ground.on_ground {
            return;
        }
        let Some(eye) = self.eye_position() else {
            return;
        };
        let own = self.remote.as_ref().map_or(-1, |r| r.entity_id);
        let mut near: Option<([f64; 3], f64)> = None;
        for m in &self.mobs {
            if &*m.kind.id != "minecraft:player" || m.id as i32 == own {
                continue;
            }
            let c = m.center();
            let d = ((c[0] - eye[0]).powi(2) + (c[1] - eye[1]).powi(2) + (c[2] - eye[2]).powi(2))
                .sqrt();
            if d <= AIM_RANGE && near.is_none_or(|(_, b)| d < b) {
                near = Some((c, d));
            }
        }
        let Some((c, _)) = near else {
            SEEN.store(false, Ordering::Relaxed);
            return;
        };
        if !SEEN.swap(true, Ordering::Relaxed) {
            WAIT.store(3 + rnd() % 5, Ordering::Relaxed);
            return;
        }
        let (dx, dy, dz) = (c[0] - eye[0], c[1] - eye[1], c[2] - eye[2]);
        let want_yaw = (-dx).atan2(dz).to_degrees() as f32;
        let want_pitch = (-dy.atan2((dx * dx + dz * dz).sqrt())).to_degrees() as f32;
        let mut dyaw = (want_yaw - self.yaw) % 360.0;
        if dyaw > 180.0 {
            dyaw -= 360.0;
        } else if dyaw < -180.0 {
            dyaw += 360.0;
        }
        self.yaw += dyaw.clamp(-TURN_STEP, TURN_STEP);
        self.pitch =
            (self.pitch + (want_pitch - self.pitch).clamp(-TURN_STEP, TURN_STEP)).clamp(-90.0, 90.0);
        let (yaw, pitch) = self.interaction_rotation();
        let start = Vec3::new(eye[0], eye[1], eye[2]);
        let end = start.add_vector(Vec3::direction_from_rotation(pitch, yaw).scale(REACH));
        let pad = Vec3::new(0.1, 0.1, 0.1);
        let mut best: Option<(i32, f64)> = None;
        for m in &self.mobs {
            if &*m.kind.id != "minecraft:player" || m.id as i32 == own {
                continue;
            }
            let Some(hit) = m.hitbox().inflate(pad).clip(start, end) else {
                continue;
            };
            let d = start.vector_to(hit).length();
            if best.is_none_or(|(_, b)| d < b) {
                best = Some((m.id as i32, d));
            }
        }
        let Some((id, distance)) = best else {
            return;
        };
        if self.remote_attack_entity(id, distance) {
            self.remote_swing_packet();
            let r = rnd();
            let gap = if r % 100 < 8 {
                18 + (r >> 8) % 12
            } else {
                7 + (r >> 4) % 8
            };
            WAIT.store(gap, Ordering::Relaxed);
        }
}
    pub(super) fn mace_auto_tick(&mut self) {
        use horizon_core::geometry::Vec3;
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
        static WAIT: AtomicU32 = AtomicU32::new(0);
        static SEED: AtomicU32 = AtomicU32::new(12345);
        static SEEN: AtomicBool = AtomicBool::new(false);
        const AIR_ONLY: bool = true;
        const REACH: f64 = 2.9;
        const AIM_RANGE: f64 = 3.6;
        const TURN_STEP: f32 = 66.0;
        fn rnd() -> u32 {
            let s = SEED
                .load(std::sync::atomic::Ordering::Relaxed)
                .wrapping_mul(1103515245)
                .wrapping_add(12345);
            SEED.store(s, std::sync::atomic::Ordering::Relaxed);
            s >> 16
        }
        if !self.mace_auto_mod(false) || !self.holds_mace() {
            SEEN.store(false, Ordering::Relaxed);
            return;
        }
        let wait = WAIT.load(Ordering::Relaxed);
        if wait > 0 {
            WAIT.store(wait - 1, Ordering::Relaxed);
            return;
        }
        let Some(p) = self.player.as_ref() else {
            return;
        };
        if AIR_ONLY && p.ground.on_ground {
            return;
        }
        let Some(eye) = self.eye_position() else {
            return;
        };
        let own = self.remote.as_ref().map_or(-1, |r| r.entity_id);
        let mut near: Option<([f64; 3], f64)> = None;
        for m in &self.mobs {
            if &*m.kind.id != "minecraft:player" || m.id as i32 == own {
                continue;
            }
            let c = m.center();
            let d = ((c[0] - eye[0]).powi(2) + (c[1] - eye[1]).powi(2) + (c[2] - eye[2]).powi(2))
                .sqrt();
            if d <= AIM_RANGE && near.is_none_or(|(_, b)| d < b) {
                near = Some((c, d));
            }
        }
        let Some((c, _)) = near else {
            SEEN.store(false, Ordering::Relaxed);
            return;
        };
        if !SEEN.swap(true, Ordering::Relaxed) {
            WAIT.store(1 + rnd() % 2, Ordering::Relaxed);
            return;
        }
        let (yaw, pitch) = self.interaction_rotation();
        let start = Vec3::new(eye[0], eye[1], eye[2]);
        let end = start.add_vector(Vec3::direction_from_rotation(pitch, yaw).scale(REACH));
        let pad = Vec3::new(0.1, 0.1, 0.1);
        let mut best: Option<(i32, f64)> = None;
        for m in &self.mobs {
            if &*m.kind.id != "minecraft:player" || m.id as i32 == own {
                continue;
            }
            let Some(hit) = m.hitbox().inflate(pad).clip(start, end) else {
                continue;
            };
            let d = start.vector_to(hit).length();
            if best.is_none_or(|(_, b)| d < b) {
                best = Some((m.id as i32, d));
            }
        }
        if let Some((id, distance)) = best {
            if self.remote_attack_entity(id, distance) {
                self.remote_swing_packet();
                let r = rnd();
                let gap = if r % 100 < 6 {
                    12 + (r >> 8) % 6
                } else {
                    8 + (r >> 4) % 6
                };
                WAIT.store(gap, Ordering::Relaxed);
            }
            return;
        }
        let (dx, dy, dz) = (c[0] - eye[0], c[1] - eye[1], c[2] - eye[2]);
        let want_yaw = (-dx).atan2(dz).to_degrees() as f32;
        let want_pitch = (-dy.atan2((dx * dx + dz * dz).sqrt())).to_degrees() as f32;
        let mut dyaw = (want_yaw - self.yaw) % 360.0;
        if dyaw > 180.0 {
            dyaw -= 360.0;
        } else if dyaw < -180.0 {
            dyaw += 360.0;
        }
        self.yaw += dyaw.clamp(-TURN_STEP, TURN_STEP);
        self.pitch =
            (self.pitch + (want_pitch - self.pitch).clamp(-TURN_STEP, TURN_STEP)).clamp(-90.0, 90.0);
}
    pub(super) fn scaffold_tick(&mut self) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static TICKS: AtomicU32 = AtomicU32::new(0);
        if !self.scaffold_mod(false) {
            return;
        }
        let Some(p) = self.player.as_ref() else {
            return;
        };
        let (x, y, z) = (p.position.x, p.position.y, p.position.z);
        let held = self.held().cloned();
        let is_block = held
            .as_ref()
            .and_then(|h| self.items().get(&h.item))
            .is_some_and(|i| i.block.is_some());
        if !is_block {
            return;
        }
        let (bx, by, bz) = (x.floor() as i32, (y - 1.0).floor() as i32, z.floor() as i32);
        let air = |g: &Self, a: i32, b: i32, c: i32| g.res.facts().is_air(g.world.block(a, b, c));
        if !air(self, bx, by, bz) {
            return;
        }
        if TICKS.fetch_add(1, Ordering::Relaxed) % 2 != 0 {
            return;
        }
        let options: [([i32; 3], i32, [f32; 3]); 5] = [
            ([bx, by - 1, bz], 1, [0.5, 1.0, 0.5]),
            ([bx - 1, by, bz], 5, [1.0, 0.5, 0.5]),
            ([bx + 1, by, bz], 4, [0.0, 0.5, 0.5]),
            ([bx, by, bz - 1], 3, [0.5, 0.5, 1.0]),
            ([bx, by, bz + 1], 2, [0.5, 0.5, 0.0]),
        ];
        let Some((pos, face, cursor)) = options
            .into_iter()
            .find(|(n, _, _)| !air(self, n[0], n[1], n[2]))
        else {
            return;
        };
        let sequence = self.next_sequence();
        self.send(S::UseItemOn(play::UseItemOn {
            hand: hand_id(Hand::Main),
            pos,
            face,
            cursor,
            inside: false,
            world_border: false,
            sequence,
        }));
        self.remote_swing_packet();
        }

    /// `Abilities.getWalkingSpeed()` of the local player: the server's, on a server.
    pub(in crate::game) fn remote_walking_speed(&self) -> f32 {
        walking_speed(self.remote.as_ref().and_then(|r| r.abilities.as_ref()))
    }

    /// ClientPacketListener.handleRotatePlayer: the server's yaw and pitch, each added to the
    /// current one when its bit says relative, then sent back as a `Rot` move with both
    /// flags false.
    pub(super) fn remote_rotation(&mut self, p: &play::PlayerRotation) {
        self.yaw = if p.relative_yaw {
            self.yaw + p.yaw
        } else {
            p.yaw
        };
        self.pitch = (if p.relative_pitch {
            self.pitch + p.pitch
        } else {
            p.pitch
        })
        .clamp(-90.0, 90.0);
        self.snap_player_model_pitch();
        self.send(S::MovePlayerRot(play::MovePlayerRot {
            yaw: self.yaw,
            pitch: self.pitch,
            flags: 0,
        }));
    }


        pub(super) fn seed_mod(&self, flip: bool) -> bool {
        use std::sync::atomic::{AtomicBool, Ordering};
        static ON: AtomicBool = AtomicBool::new(false);
        if flip { !ON.fetch_xor(true, Ordering::Relaxed) } else { ON.load(Ordering::Relaxed) }
    }
        pub(super) fn seed_tick(&mut self) {
        use bedrock_cracker::{search_bedrock_pattern, CrackProgress};
        use bedrock_cracker::raw_data::block::Block;
        use bedrock_cracker::raw_data::block_type::BlockType;
        use bedrock_cracker::raw_data::modes::{BedrockGeneration, OutputMode};
        use std::sync::{Mutex, mpsc::Receiver, atomic::{AtomicBool, Ordering}};
        static SAMPLES: Mutex<Vec<Block>> = Mutex::new(Vec::new());
        static SEARCHING: AtomicBool = AtomicBool::new(false);
        static RX: Mutex<Option<Receiver<CrackProgress>>> = Mutex::new(None);
        if let Ok(mut rx) = RX.lock() {
            if let Some(r) = rx.as_ref() {
                loop {
                    match r.try_recv() {
                        Ok(CrackProgress::Seed(s)) => {
                            self.add_chat_line(
                                horizon_client::text::Text::literal(format!("Seed: {s}")),
                                horizon_client::chat::ChatSource::Server,
                            );
                        }
                        Ok(CrackProgress::Progress(_)) => {}
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            *rx = None;
                            SEARCHING.store(false, Ordering::Relaxed);
                            self.add_chat_line(
                                horizon_client::text::Text::literal("Seed search: finished"),
                                horizon_client::chat::ChatSource::Server,
                            );
                            break;
                        }
                    }
                }
            }
        }
        if !self.seed_mod(false) || self.dim != Dim::Nether {
            return;
        }
        let Some(p) = self.player.as_ref() else {
            return;
        };
        let y = p.position.y.floor() as i32;
        if !(0..=6).contains(&y) && !(116..=127).contains(&y) {
            return;
        }
        let (px, pz) = (p.position.x.floor() as i32, p.position.z.floor() as i32);
        if let Ok(mut samples) = SAMPLES.lock() {
            for dx in -5..=5 {
                for dz in -5..=5 {
                    let (bx, bz) = (px + dx, pz + dz);
                    if samples.iter().any(|b| b.x == bx && b.y == y && b.z == bz) {
                        continue;
                    }
                    let name = self.res.facts().get(self.world.block(bx, y, bz)).name.clone();
                    let kind = if &*name == "minecraft:bedrock" {
                        BlockType::BEDROCK
                    } else {
                        BlockType::OTHER
                    };
                    samples.push(Block::new(bx, y, bz, kind));
                }
            }
            if samples.len() >= 24 && !SEARCHING.swap(true, Ordering::Relaxed) {
                let (tx, new_rx) = std::sync::mpsc::channel();
                if let Ok(mut rx) = RX.lock() {
                    *rx = Some(new_rx);
                }
                let blocks = samples.clone();
                self.add_chat_line(
                    horizon_client::text::Text::literal(format!("Seed search: started ({} samples)", blocks.len())),
                    horizon_client::chat::ChatSource::Server,
                );
                search_bedrock_pattern(&blocks, 4, BedrockGeneration::Normal, OutputMode::WorldSeed, tx);
            }
        }
    }
    pub(super) fn combo_mod(&self, flip: bool) -> bool {
        use std::sync::atomic::{AtomicBool, Ordering};
        static ON: AtomicBool = AtomicBool::new(false);
        if flip { !ON.fetch_xor(true, Ordering::Relaxed) } else { ON.load(Ordering::Relaxed) }
    }
    pub(super) fn combo_tick(&mut self) {
        use horizon_core::geometry::Vec3;
        use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
        static PHASE: AtomicU8 = AtomicU8::new(0);
        static WAIT: AtomicU32 = AtomicU32::new(0);
        const REACH: f64 = 3.0;
        const AIM_RANGE: f64 = 3.6;
        if !self.combo_mod(false) {
            PHASE.store(0, Ordering::Relaxed);
            return;
        }
        let wait = WAIT.load(Ordering::Relaxed);
        if wait > 0 {
            WAIT.store(wait - 1, Ordering::Relaxed);
            return;
        }
        let Some(spear_slot) = (0..=8).find(|&s| {
            self.stack_in(s).is_some_and(|i| i.item.ends_with("_spear"))
        }) else {
            return;
        };
        let Some(shield_slot) = (0..=8).find(|&s| {
            self.stack_in(s).is_some_and(|i| &*i.item == "minecraft:shield")
        }) else {
            return;
        };
        if PHASE.load(Ordering::Relaxed) == 0 {
            let _ = self.select_hotbar_slot(spear_slot as u8);
                        self.remote_swing_packet();
            if let Some(eye) = self.eye_position() {
                let own = self.remote.as_ref().map_or(-1, |r| r.entity_id);
                let mut near: Option<([f64; 3], f64)> = None;
                for m in &self.mobs {
                    if &*m.kind.id != "minecraft:player" || m.id as i32 == own {
                        continue;
                    }
                    let c = m.center();
                    let d = ((c[0] - eye[0]).powi(2) + (c[1] - eye[1]).powi(2) + (c[2] - eye[2]).powi(2)).sqrt();
                    if d <= AIM_RANGE && near.is_none_or(|(_, b)| d < b) {
                        near = Some((c, d));
                    }
                }
                if let Some((c, _)) = near {
                    let (dx, dy, dz) = (c[0] - eye[0], c[1] - eye[1], c[2] - eye[2]);
                    self.yaw = (-dx).atan2(dz).to_degrees() as f32;
                    self.pitch = (-dy.atan2((dx * dx + dz * dz).sqrt())).to_degrees() as f32;
                    let (yaw, pitch) = self.interaction_rotation();
                    let start = Vec3::new(eye[0], eye[1], eye[2]);
                    let end = start.add_vector(Vec3::direction_from_rotation(pitch, yaw).scale(REACH));
                    let pad = Vec3::new(0.1, 0.1, 0.1);
                    let mut best: Option<(i32, f64)> = None;
                    for m in &self.mobs {
                        if &*m.kind.id != "minecraft:player" || m.id as i32 == own {
                            continue;
                        }
                        if let Some(hit) = m.hitbox().inflate(pad).clip(start, end) {
                            let d = start.vector_to(hit).length();
                            if best.is_none_or(|(_, b)| d < b) {
                                best = Some((m.id as i32, d));
                            }
                        }
                    }
                    if let Some((id, distance)) = best
                        && self.remote_attack_entity(id, distance)
                    {
                        self.remote_swing_packet();
                    }
                }
            }
            PHASE.store(1, Ordering::Relaxed);
        } else {
            let _ = self.select_hotbar_slot(shield_slot as u8);
            PHASE.store(0, Ordering::Relaxed);
        }
        WAIT.store(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_client::camera::{FovPlayer, field_of_view_modifier};

    fn fov(walking: f32, movement: f64) -> f32 {
        let player = FovPlayer {
            flying: false,
            walking_speed: walking,
            movement_speed: movement,
            using: None,
        };
        field_of_view_modifier(&player, true, 1.0)
    }

    #[test]
    fn the_field_of_view_divides_by_the_servers_walking_speed() {
        // A server that sets the walking speed to 0.2 and the movement speed to 0.2: vanilla's
        // getFieldOfViewModifier is (0.2 / 0.2 + 1) / 2 = 1. Kept at 0.1 it would be
        // (0.2 / 0.1 + 1) / 2 = 1.5, a zoomed-out view.
        let packet = play::PlayerAbilities {
            flags: 0,
            flying_speed: 0.05,
            walking_speed: 0.2,
        };
        assert_eq!(fov(walking_speed(Some(&packet)), 0.2), 1.0);
        // Before any packet: vanilla's default 0.1, a still player at the base speed 0.1.
        assert_eq!(walking_speed(None), 0.1);
        assert_eq!(fov(walking_speed(None), 0.1), 1.0);
    }
}
