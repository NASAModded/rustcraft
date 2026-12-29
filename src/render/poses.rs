//! Per-frame poses/animations for the vanilla entity models in `vmodel.rs`.
//!
//! Each branch mirrors the corresponding vanilla `setAngles` / `animateModel` (1.21.1) for the
//! states RustCraft tracks from the network: look yaw/pitch, limb swing, age, sitting/sleeping
//! pose flags, shulker peek and armour-stand rotations. Models animated by keyframes in vanilla
//! (breeze, armadillo, bat, camel, frog, sniffer, warden) evaluate the exact vanilla animations
//! imported in `vanilla_anims.bin` through `vanim.rs`.

use crate::render::entities::MobDef;
use crate::render::vanim;
use crate::render::vmodel::{BabyXf, VPose};
use crate::render::MobRender;
use std::f32::consts::PI;

pub const POSE_SIT: u8 = 1;
pub const POSE_SLEEP: u8 = 2;

const R: f32 = PI / 180.0;

/// Vanilla `SinglePartEntityModel.updateAnimation`: keyframe animation driven by an animation
/// timer in seconds (`< 0` = stopped).
fn kf(p: &mut VPose, class: &str, name: &str, timer: f32, scale: f32) {
    if timer >= 0.0 {
        if let Some(a) = vanim::anim(class, name) {
            vanim::apply(p, a, timer * 1000.0, scale);
        }
    }
}

/// Vanilla `SinglePartEntityModel.animateMovement`: limb-swing driven keyframe animation.
fn kf_move(p: &mut VPose, class: &str, name: &str, limb: f32, amp: f32, angle_scale: f32, dist_scale: f32) {
    if let Some(a) = vanim::anim(class, name) {
        vanim::apply(p, a, limb * 50.0 * angle_scale, (amp * dist_scale).min(1.0));
    }
}

/// `ModelUtil.interpolateAngle(angle, target, progress)`: shortest-arc lerp.
fn interp_angle(from: f32, to: f32, progress: f32) -> f32 {
    let mut f = to - from;
    while f < -PI {
        f += PI * 2.0;
    }
    while f >= PI {
        f -= PI * 2.0;
    }
    from + f * progress
}

/// Selects the actual vanilla model layer for variant-dependent models (pufferfish puff state,
/// tropical fish small/large body).
pub fn mob_layer(def: &MobDef, m: &MobRender) -> &'static str {
    match def.layer {
        "pufferfish#main" => match m.puff {
            0 => "pufferfish_small#main",
            1 => "pufferfish_medium#main",
            _ => "pufferfish_big#main",
        },
        "tropical_fish#main" => {
            if m.large {
                "tropical_fish_large#main"
            } else {
                "tropical_fish_small#main"
            }
        }
        "boat" => ["boat/oak#main", "boat/spruce#main", "boat/birch#main", "boat/jungle#main", "boat/acacia#main", "boat/dark_oak#main", "boat/mangrove#main", "boat/cherry#main", "boat/bamboo#main"][(m.subtype as usize).min(8)],
        "chest_boat" => ["chest_boat/oak#main", "chest_boat/spruce#main", "chest_boat/birch#main", "chest_boat/jungle#main", "chest_boat/acacia#main", "chest_boat/dark_oak#main", "chest_boat/mangrove#main", "chest_boat/cherry#main", "chest_boat/bamboo#main"][(m.subtype as usize).min(8)],
        l => l,
    }
}

/// Vanilla `MathHelper.wrap(value, maxDeviation)`: periodic sway in [-1, 1] used by limb and
/// attack oscillation helpers (iron golem gait, ravager attack lunge).
fn wrap_dev(v: f32, max: f32) -> f32 {
    ((v % max - max * 0.5).abs() - max * 0.25) / (max * 0.25)
}

/// Vanilla `MathHelper.wrapDegrees`.
fn wrap_deg(v: f32) -> f32 {
    let mut f = v % 360.0;
    if f >= 180.0 {
        f -= 360.0;
    }
    if f < -180.0 {
        f += 360.0;
    }
    f
}

/// Vanilla `MathHelper.clampedLerp`.
fn clamped_lerp(a: f32, b: f32, t: f32) -> f32 {
    if t < 0.0 {
        a
    } else if t > 1.0 {
        b
    } else {
        a + (b - a) * t
    }
}

fn sw(p: &mut VPose, path: &str, pitch: f32, yaw: f32, roll: f32) {
    p.set(path, pitch, yaw, roll);
}

/// `CrossbowPosing.swingArm(arm, h, sigma)`.
fn swing_arm(p: &mut VPose, arm: &str, h: f32, sigma: f32) {
    let roll = sigma * ((h * 0.09).cos() * 0.05 + 0.05);
    let pitch = sigma * ((h * 0.067).sin() * 0.05);
    p.add_rot(arm, pitch, 0.0, roll);
}

/// `CrossbowPosing.meleeAttack(leftArm, rightArm, attacking, swingProgress, h)` (zombie arms).
fn zombie_melee(p: &mut VPose, attacking: bool, sp: f32, h: f32) {
    let f = (sp * PI).sin();
    let g = ((1.0 - (1.0 - sp) * (1.0 - sp)) * PI).sin();
    let hh = -PI / if attacking { 1.5 } else { 2.25 };
    let dp = f * 1.2 - g * 0.4;
    let yaw = 0.1 - f * 0.6;
    p.set("right_arm", hh + dp, -yaw, 0.0);
    p.set("left_arm", hh + dp, yaw, 0.0);
    swing_arm(p, "right_arm", h, 1.0);
    swing_arm(p, "left_arm", h, -1.0);
}

/// Shared `BipedEntityModel.setAngles` (no item-dependent arm poses): head look, walked arm and
/// leg swing, the small idle arm float, and head overlay copies.
fn biped(p: &mut VPose, limb: f32, amp: f32, hp: f32, hy: f32, h: f32) {
    // BipedEntityModel.setAngles base limb motion.
    let c = (limb * 0.6662).cos();
    let sw = c * amp;
    p.set("head", hp, hy, 0.0);
    p.set("body", 0.0, 0.0, 0.0);
    p.set("right_arm", -sw, 0.0, 0.0);
    p.set("left_arm", sw, 0.0, 0.0);
    p.set("right_leg", c * 1.4 * amp, 0.005, 0.005);
    p.set("left_leg", -c * 1.4 * amp, -0.005, -0.005);
    p.set_px("right_arm", -5.0);
    p.set_px("left_arm", 5.0);
    p.set_pz("right_arm", 0.0);
    p.set_pz("left_arm", 0.0);
    // CrossbowPosing.swingArm(right, h, 1.0); swingArm(left, h, -1.0);
    swing_arm(p, "right_arm", h, 1.0);
    swing_arm(p, "left_arm", h, -1.0);
    p.copy_rot("head", "hat");
}

/// Standard `QuadrupedEntityModel.setAngles` leg swing and head look.
fn quadruped(p: &mut VPose, limb: f32, amp: f32, hp: f32, hy: f32) {
    let c = (limb * 0.6662).cos() * 1.4 * amp;
    p.set("head", hp, hy, 0.0);
    p.set("right_hind_leg", c, 0.0, 0.0);
    p.set("left_hind_leg", -c, 0.0, 0.0);
    p.set("right_front_leg", -c, 0.0, 0.0);
    p.set("left_front_leg", c, 0.0, 0.0);
}

fn hide(p: &mut VPose, path: &str) {
    p.set_visible(path, false);
}

/// Applies the pose for the given resolved vanilla model layer.
pub fn pose_mob(layer: &str, _def: &MobDef, p: &mut VPose, m: &MobRender, head_rel: f32) {
    let base = layer.split('#').next().unwrap_or(layer);
    let limb = m.walk_phase;
    let amp = m.walk_amp.clamp(0.0, 1.0);
    let h = m.age * 20.0;
    let hp = m.pitch.to_radians();
    let hy = head_rel.to_radians();
    let sit = m.pose & POSE_SIT != 0;
    let sleep = m.pose & POSE_SLEEP != 0;
    let a = &m.anim;

    match base {
        // ============================ bipeds ============================
        "zombie" | "husk" | "drowned" | "giant" | "zombie_villager" => {
            biped(p, limb, amp, hp, hy, h);
            // AbstractZombieModel: CrossbowPosing.meleeAttack(leftArm, rightArm, attacking, …).
            zombie_melee(p, a.attacking, a.swing, h);
        }
        "skeleton" | "stray" | "bogged" | "wither_skeleton" => {
            // SkeletonEntityModel: bow-and-arrow arm pose while attacking with a bow, otherwise
            // the melee swing when attacking with anything (or nothing).
            biped(p, limb, amp, hp, hy, h);
            let bow = a.held_kind == crate::render::HELD_BOW && a.attacking;
            if bow {
                if !a.left_handed {
                    // rightArmPose = BOW_AND_ARROW, positionLeftArm then positionRightArm.
                    p.set("right_arm", -PI / 2.0 + hp, -0.1 + hy, 0.0);
                    p.set("left_arm", -PI / 2.0 + hp, 0.1 + hy + 0.4, 0.0);
                } else {
                    // leftArmPose = BOW_AND_ARROW.
                    p.set("right_arm", -PI / 2.0 + hp, -0.1 + hy - 0.4, 0.0);
                    p.set("left_arm", -PI / 2.0 + hp, 0.1 + hy, 0.0);
                }
                swing_arm(p, "right_arm", h, 1.0);
                swing_arm(p, "left_arm", h, -1.0);
            } else if a.attacking {
                let k = (a.swing * PI).sin();
                let l = ((1.0 - (1.0 - a.swing) * (1.0 - a.swing)) * PI).sin();
                p.set("right_arm", -PI / 2.0 - k * 1.2 + l * 0.4, -(0.1 - k * 0.6), 0.0);
                p.set("left_arm", -PI / 2.0 - k * 1.2 + l * 0.4, 0.1 - k * 0.6, 0.0);
                swing_arm(p, "right_arm", h, 1.0);
                swing_arm(p, "left_arm", h, -1.0);
            }
        }
        "piglin" | "piglin_brute" | "zombified_piglin" => {
            biped(p, limb, amp, hp, hy, h);
            // Ear wiggle (PiglinEntityModel.setAngles).
            let l = h * 0.1 + limb * 0.5;
            let k = 0.08 + amp * 0.4;
            sw(p, "head/left_ear", 0.0, 0.0, -PI / 6.0 - (l * 1.2).cos() * k);
            sw(p, "head/right_ear", 0.0, 0.0, PI / 6.0 + l.cos() * k);
            if base == "zombified_piglin" {
                zombie_melee(p, a.attacking, a.swing, h);
            } else if base == "piglin" && a.piglin_charging {
                // PiglinEntityModel charging: CrossbowPosing.charge(..., !leftHanded) with the
                // pull progress estimated at half draw (use time is not tracked).
                let right_armed = !a.left_handed;
                let pull = 0.5f32;
                let (hp_arm, pp_arm) = if right_armed { ("right_arm", "left_arm") } else { ("left_arm", "right_arm") };
                p.set(hp_arm, -0.97079635, if right_armed { -0.8 } else { 0.8 }, 0.0);
                let yaw = 0.4 + (0.85 - 0.4) * pull;
                let pitch = -0.97079635 + (-PI / 2.0 + 0.97079635) * pull;
                p.set(pp_arm, pitch, if right_armed { yaw } else { -yaw }, 0.0);
            }
            p.copy_rot("left_leg", "left_pants");
            p.copy_rot("right_leg", "right_pants");
            p.copy_rot("left_arm", "left_sleeve");
            p.copy_rot("right_arm", "right_sleeve");
            p.copy_rot("body", "jacket");
            p.copy_rot("head", "hat");
        }
        "enderman" => {
            biped(p, limb, amp, hp, hy, h);
            p.set("body", 0.0, 0.0, 0.0);
            p.set_py("body", -14.0);
            p.set_pz("body", 0.0);
            for arm in ["right_arm", "left_arm"] {
                if let Some(i) = p.idx(arm) {
                    p.rot[i][0] = (p.rot[i][0] * 0.5).clamp(-0.4, 0.4);
                }
            }
            for leg in ["right_leg", "left_leg"] {
                if let Some(i) = p.idx(leg) {
                    p.rot[i][0] = (p.rot[i][0] * 0.5).clamp(-0.4, 0.4);
                }
            }
            p.set_pz("right_leg", 0.0);
            p.set_pz("left_leg", 0.0);
            p.set_py("right_leg", -5.0);
            p.set_py("left_leg", -5.0);
            p.set_pz("head", 0.0);
            p.set_py("head", -13.0);
            p.pivot("hat", 0.0, -13.0, 0.0);
            p.copy_rot("head", "hat");
            p.pivot("right_arm", -5.0, -12.0, 0.0);
            p.pivot("left_arm", 5.0, -12.0, 0.0);
        }
        "villager" | "wandering_trader" => {
            let c = (limb * 0.6662).cos() * 1.4 * amp * 0.5;
            p.set("head", hp, hy, 0.0);
            p.set("right_leg", c, 0.0, 0.0);
            p.set("left_leg", -c, 0.0, 0.0);
        }
        "witch" => {
            let c = (limb * 0.6662).cos() * 1.4 * amp * 0.5;
            p.set("head", hp, hy, 0.0);
            p.set("right_leg", c, 0.0, 0.0);
            p.set("left_leg", -c, 0.0, 0.0);
            let f = 0.01 * (h * 0.05);
            p.set("head/nose", (m.age * f).sin() * 4.5 * R, 0.0, (m.age * f).cos() * 2.5 * R);
        }
        "pillager" | "vindicator" | "evoker" | "illusioner" => {
            // IllagerEntityModel.setAngles with the metadata-driven IllagerEntity.State.
            let c = (limb * 0.6662).cos();
            p.set("head", hp, hy, 0.0);
            p.set("right_arm", -c * amp, 0.0, 0.0);
            p.set("left_arm", c * amp, 0.0, 0.0);
            p.set("right_leg", c * 1.4 * amp * 0.5, 0.0, 0.0);
            p.set("left_leg", -c * 1.4 * amp * 0.5, 0.0, 0.0);
            match a.illager_state {
                1 => {
                    // ATTACKING
                    if a.held_kind == crate::render::HELD_NONE {
                        zombie_melee(p, true, a.swing, h);
                    } else {
                        // CrossbowPosing.meleeAttack(rightArm, leftArm, entity, swing, h).
                        let sp = a.swing;
                        let f = (sp * PI).sin();
                        let g = ((1.0 - (1.0 - sp) * (1.0 - sp)) * PI).sin();
                        let right_main = !a.left_handed;
                        let (lp, rp) = if right_main {
                            (-1.8849558 + (h * 0.09).cos() * 0.15 + f * 2.2 - g * 0.4, (h * 0.19).cos() * 0.5 + f * 1.2 - g * 0.4)
                        } else {
                            ((h * 0.19).cos() * 0.5 + f * 1.2 - g * 0.4, -1.8849558 + (h * 0.09).cos() * 0.15 + f * 2.2 - g * 0.4)
                        };
                        p.set("left_arm", lp, PI / 20.0, 0.0);
                        p.set("right_arm", rp, -PI / 20.0, 0.0);
                        swing_arm(p, "left_arm", h, 1.0);
                        swing_arm(p, "right_arm", h, -1.0);
                    }
                }
                2 => {
                    // SPELLCASTING
                    p.set("right_arm", (h * 0.6662).cos() * 0.25, 0.0, PI * 3.0 / 4.0);
                    p.set("left_arm", (h * 0.6662).cos() * 0.25, 0.0, -PI * 3.0 / 4.0);
                }
                3 => {
                    // BOW_AND_ARROW
                    p.set("right_arm", -PI / 2.0 + hp, -0.1 + hy, 0.0);
                    p.set("left_arm", -0.9424779 + hp, hy - 0.4, PI / 2.0);
                }
                4 => {
                    // CROSSBOW_HOLD (right armed)
                    p.set("right_arm", -PI / 2.0 + hp + 0.1, -0.3 + hy, 0.0);
                    p.set("left_arm", -1.5 + hp, 0.6 + hy, 0.0);
                }
                5 => {
                    // CROSSBOW_CHARGE (right armed); pull progress 0.5.
                    let pull = 0.5f32;
                    p.set("right_arm", -0.97079635, -0.8, 0.0);
                    p.set("left_arm", -0.97079635 + (-PI / 2.0 + 0.97079635) * pull, 0.4 + (0.85 - 0.4) * pull, 0.0);
                }
                6 => {
                    // CELEBRATING
                    p.set("right_arm", (h * 0.6662).cos() * 0.05, 0.0, 2.670354);
                    p.set("left_arm", (h * 0.6662).cos() * 0.05, 0.0, -PI * 3.0 / 4.0);
                }
                _ => {}
            }
            let crossed = a.illager_state == 0;
            p.set_visible("arms", crossed);
            p.set_visible("left_arm", !crossed);
            p.set_visible("right_arm", !crossed);
        }
        "armor_stand" => {
            hide(p, "hat");
            let flags = m.astand;
            p.set_visible("left_arm", flags & 4 != 0);
            p.set_visible("right_arm", flags & 4 != 0);
            p.set_visible("base_plate", flags & 8 == 0);
            let names = ["head", "body", "left_arm", "right_arm", "left_leg", "right_leg"];
            for (i, n) in names.iter().enumerate() {
                let r = m.armor_pose[i];
                p.set(n, r[0] * R, r[1] * R, r[2] * R);
            }
            p.copy_rot("head", "hat");
            p.copy_rot("body", "left_body_stick");
            p.copy_rot("body", "right_body_stick");
            p.copy_rot("body", "shoulder_stick");
            p.set("base_plate", 0.0, -m.yaw.to_radians(), 0.0);
        }
        "vex" => {
            // VexEntityModel.setAngles (charging switches the arm pose).
            let k = (h * 5.5 * R).cos() * 0.1;
            sw(p, "root/head", hp, hy, 0.0);
            if a.vex_charging {
                sw(p, "root/body", 0.0, 0.0, 0.0);
                let main = a.held_kind != crate::render::HELD_NONE;
                let off = a.off_held_kind != crate::render::HELD_NONE;
                let mut rp = if main { PI * 7.0 / 6.0 } else if !off { -1.2217305 } else { 0.0 };
                let mut lp = if off { PI * 7.0 / 6.0 } else if !main { -1.2217305 } else { 0.0 };
                let rr = if main || !off { -0.47123888 - k } else { PI / 5.0 + k };
                let lr = if off || !main { 0.47123888 + k } else { -(PI / 5.0 + k) };
                // When only one hand holds an item the other keeps the resting arm angle.
                if main && !off {
                    lp = 0.0;
                    rp = PI * 7.0 / 6.0;
                } else if off && !main {
                    lp = PI * 7.0 / 6.0;
                    rp = 0.0;
                }
                sw(p, "root/body/right_arm", rp, if main { PI / 12.0 } else if !off { PI / 12.0 } else { 0.0 }, rr);
                sw(p, "root/body/left_arm", lp, if off { -PI / 12.0 } else if !main { -PI / 12.0 } else { 0.0 }, lr);
            } else {
                sw(p, "root/body", PI / 20.0, 0.0, 0.0);
                sw(p, "root/body/right_arm", 0.0, 0.0, PI / 5.0 + k);
                sw(p, "root/body/left_arm", 0.0, 0.0, -(PI / 5.0 + k));
            }
            let lw = 1.0995574 + (h * 45.836624 * R).cos() * 16.2 * R;
            sw(p, "root/body/left_wing", 0.47123888, lw, -0.47123888);
            sw(p, "root/body/right_wing", 0.47123888, -lw, 0.47123888);
        }
        "allay" => {
            // AllayEntityModel.setAngles (dancing branch uses the synced DANCING flag).
            let k = h * 20.0 * R + limb;
            let l = k.cos() * PI * 0.15 + amp;
            let n = h * 9.0 * R;
            let o = (amp / 0.3).min(1.0);
            let pp = 1.0 - o;
            let q = a.allay_raise.clamp(0.0, 1.0);
            if a.allay_dancing {
                let r = h * 8.0 * R + limb;
                let s = r.cos() * 16.0 * R;
                let t = a.allay_spin.clamp(0.0, 1.0);
                let u = r.cos() * 14.0 * R;
                let v = r.cos() * 30.0 * R;
                let root_yaw = if a.allay_spinning { PI * 4.0 * t } else { 0.0 };
                p.set("root", 0.0, root_yaw, s * (1.0 - t));
                sw(p, "root/head", 0.0, v * (1.0 - t), u * (1.0 - t));
            } else {
                sw(p, "root/head", hp, hy, 0.0);
            }
            sw(p, "root/body/right_wing", 0.43633232 * (1.0 - o), -PI / 4.0 + l, 0.0);
            sw(p, "root/body/left_wing", 0.43633232 * (1.0 - o), PI / 4.0 - l, 0.0);
            sw(p, "root/body", o * PI / 4.0, 0.0, 0.0);
            p.shift_pivot("root", 0.0, n.cos() * 0.25 * pp, 0.0);
            let arm_r = q * lerp(o, -PI / 3.0, -1.134464);
            sw(p, "root/body/right_arm", arm_r, 0.27925268 * q, 0.0);
            sw(p, "root/body/left_arm", arm_r, -0.27925268 * q, 0.0);
            let s = pp * (1.0 - q);
            let t = 0.43633232 - (n + PI * 1.5).cos() * PI * 0.075 * s;
            sw(p, "root/body/left_arm", p.rot[p.idx("root/body/left_arm").unwrap_or(0)][0], p.rot[p.idx("root/body/left_arm").unwrap_or(0)][1], -t);
            sw(p, "root/body/right_arm", p.rot[p.idx("root/body/right_arm").unwrap_or(0)][0], p.rot[p.idx("root/body/right_arm").unwrap_or(0)][1], t);
        }
        "iron_golem" => {
            // IronGolemEntityModel: setAngles (head/legs) + animateModel (attack / look-at-villager
            // / gait arm swing).
            let w = wrap_dev(limb, 13.0);
            p.set("head", hp, hy, 0.0);
            p.set("right_leg", -1.5 * w * amp, 0.0, 0.0);
            p.set("left_leg", 1.5 * w * amp, 0.0, 0.0);
            if a.golem_attack > 0.0 {
                let v = -2.0 + 1.5 * wrap_dev(a.golem_attack, 10.0);
                p.set("right_arm", v, 0.0, 0.0);
                p.set("left_arm", v, 0.0, 0.0);
            } else if a.golem_look_villager > 0.0 {
                p.set("right_arm", -0.8 + 0.025 * wrap_dev(a.golem_look_villager, 70.0), 0.0, 0.0);
                p.set("left_arm", 0.0, 0.0, 0.0);
            } else {
                p.set("right_arm", (-0.2 + 1.5 * w) * amp, 0.0, 0.0);
                p.set("left_arm", (-0.2 - 1.5 * w) * amp, 0.0, 0.0);
            }
        }
        "snow_golem" => {
            let uy = hy * 0.25;
            let f = uy.sin();
            let g = uy.cos();
            p.set("head", hp, hy, 0.0);
            sw(p, "upper_body", 0.0, uy, 0.0);
            sw(p, "left_arm", 0.0, uy, 0.0);
            sw(p, "right_arm", 0.0, uy + PI, 0.0);
            p.set_px("left_arm", g * 5.0);
            p.set_pz("left_arm", -f * 5.0);
            p.set_px("right_arm", -g * 5.0);
            p.set_pz("right_arm", f * 5.0);
        }

        // ============================ creepers / spiders / insects ============================
        "creeper" => {
            let c = (limb * 0.6662).cos() * 1.4 * amp;
            p.set("head", hp, hy, 0.0);
            p.set("left_hind_leg", c, 0.0, 0.0);
            p.set("right_hind_leg", -c, 0.0, 0.0);
            p.set("left_front_leg", -c, 0.0, 0.0);
            p.set("right_front_leg", c, 0.0, 0.0);
        }
        "spider" | "cave_spider" => {
            p.set("head", hp, hy, 0.0);
            let data: [(&str, f32, f32, f32); 8] = [
                ("right_hind_leg", PI / 4.0, PI / 4.0, 0.0),
                ("left_hind_leg", PI / 4.0, -PI / 4.0, 0.0),
                ("right_middle_hind_leg", 0.58119464, PI / 8.0, PI / 2.0),
                ("left_middle_hind_leg", 0.58119464, -PI / 8.0, PI / 2.0),
                ("right_middle_front_leg", 0.58119464, -PI / 8.0, PI),
                ("left_middle_front_leg", 0.58119464, PI / 8.0, PI),
                ("right_front_leg", PI / 4.0, -PI / 4.0, 3.0 * PI / 2.0),
                ("left_front_leg", PI / 4.0, PI / 4.0, 3.0 * PI / 2.0),
            ];
            for (name, roll, yaw, phase) in data {
                let j = -((limb * 0.6662 * 2.0 + phase).cos() * 0.4) * amp;
                let m = ((limb * 0.6662 + phase).sin() * 0.4).abs() * amp;
                let right = name.starts_with("right");
                let y = yaw + if right { j } else { -j };
                let r = roll + if right { m } else { -m };
                sw(p, name, 0.0, y, r);
            }
        }
        "silverfish" => {
            for i in 0..7usize {
                let aa = h * 0.9 + i as f32 * 0.15 * PI;
                let k = (i as f32 - 2.0).abs();
                sw(p, &format!("segment{i}"), 0.0, aa.cos() * PI * 0.05 * (1.0 + k), 0.0);
                p.set_px(&format!("segment{i}"), aa.sin() * PI * 0.2 * k);
            }
            sw(p, "layer0", 0.0, p.idx("segment2").map(|i| p.rot[i][1]).unwrap_or(0.0), 0.0);
            sw(p, "layer1", 0.0, p.idx("segment4").map(|i| p.rot[i][1]).unwrap_or(0.0), 0.0);
            p.set_px("layer1", p.idx("segment4").map(|i| p.model.parts[i].pivot[0] + p.off[i][0]).unwrap_or(0.0));
            sw(p, "layer2", 0.0, p.idx("segment1").map(|i| p.rot[i][1]).unwrap_or(0.0), 0.0);
            p.set_px("layer2", p.idx("segment1").map(|i| p.model.parts[i].pivot[0] + p.off[i][0]).unwrap_or(0.0));
        }
        "endermite" => {
            for i in 0..4usize {
                let aa = h * 0.9 + i as f32 * 0.15 * PI;
                let k = (i as f32 - 2.0).abs();
                sw(p, &format!("segment{i}"), 0.0, aa.cos() * PI * 0.01 * (1.0 + k), 0.0);
                p.set_px(&format!("segment{i}"), aa.sin() * PI * 0.1 * k);
            }
        }
        "blaze" => {
            let mut f = h * PI * -0.1;
            for i in 0..4usize {
                let n = format!("part{i}");
                p.pivot(&n, f.cos() * 9.0, -2.0 + ((i as f32 * 2.0 + h) * 0.25).cos(), f.sin() * 9.0);
                f += 1.0;
            }
            f = PI / 4.0 + h * PI * 0.03;
            for i in 4..8usize {
                let n = format!("part{i}");
                p.pivot(&n, f.cos() * 7.0, 2.0 + ((i as f32 * 2.0 + h) * 0.25).cos(), f.sin() * 7.0);
                f += 1.0;
            }
            f = 0.47123894 + h * PI * -0.05;
            for i in 8..12usize {
                let n = format!("part{i}");
                p.pivot(&n, f.cos() * 5.0, 11.0 + ((i as f32 * 1.5 + h) * 0.5).cos(), f.sin() * 5.0);
                f += 1.0;
            }
            p.set("head", hp, hy, 0.0);
        }
        "ghast" => {
            for i in 0..9usize {
                let n = format!("tentacle{i}");
                p.set(&n, 0.2 * (h * 0.3 + i as f32).sin() + 0.4, 0.0, 0.0);
            }
        }

        // ============================ farm animals / quadrupeds ============================
        "cow" | "mooshroom" | "pig" => quadruped(p, limb, amp, hp, hy),
        "sheep" => {
            quadruped(p, limb, amp, hp, hy);
            // SheepEntityModel.animateModel / setAngles: grazing pose (neck/head angles).
            p.set_py("head", 6.0 + a.sheep_neck * 9.0);
            p.set_pitch("head", a.sheep_head);
        }
        "goat" => {
            quadruped(p, limb, amp, hp, hy);
            p.set_visible("head/left_horn", m.horns & 1 != 0);
            p.set_visible("head/right_horn", m.horns & 2 != 0);
        }
        "panda" => {
            quadruped(p, limb, amp, hp, hy);
            let hh = h;
            if a.panda_ask > 0 {
                p.set("head", p.rot[p.idx("head").unwrap_or(0)][0], 0.35 * (0.6 * hh).sin(), 0.35 * (0.6 * hh).sin());
                p.set("right_front_leg", -0.75 * (0.3 * hh).sin(), 0.0, 0.0);
                p.set("left_front_leg", 0.75 * (0.3 * hh).sin(), 0.0, 0.0);
            } else {
                p.set("head", p.rot[p.idx("head").unwrap_or(0)][0], p.rot[p.idx("head").unwrap_or(0)][1], 0.0);
            }
            if a.panda_sneezing {
                let k = a.panda_sneeze;
                if k < 15 {
                    p.set_pitch("head", -PI / 4.0 * k as f32 / 14.0);
                } else if k < 20 {
                    let l = (k - 15) as f32 / 5.0;
                    p.set_pitch("head", -PI / 4.0 + PI / 4.0 * l);
                }
            }
            let sitp = a.panda_sit.clamp(0.0, 1.0);
            if sitp > 0.0 {
                let bp = p.rot[p.idx("body").unwrap_or(0)][0];
                p.set_pitch("body", interp_angle(bp, 1.7407963, sitp));
                let hp0 = p.rot[p.idx("head").unwrap_or(0)][0];
                p.set_pitch("head", interp_angle(hp0, PI / 2.0, sitp));
                p.set("right_front_leg", p.rot[p.idx("right_front_leg").unwrap_or(0)][0], 0.0, -0.27079642);
                p.set("left_front_leg", p.rot[p.idx("left_front_leg").unwrap_or(0)][0], 0.0, 0.27079642);
                p.set("right_hind_leg", p.rot[p.idx("right_hind_leg").unwrap_or(0)][0], 0.0, 0.5707964);
                p.set("left_hind_leg", p.rot[p.idx("left_hind_leg").unwrap_or(0)][0], 0.0, -0.5707964);
                if a.panda_eating {
                    p.set_pitch("head", PI / 2.0 + 0.2 * (hh * 0.6).sin());
                    p.set_pitch("right_front_leg", -0.4 - 0.2 * (hh * 0.6).sin());
                    p.set_pitch("left_front_leg", -0.4 - 0.2 * (hh * 0.6).sin());
                }
                if a.panda_scared {
                    p.set_pitch("head", 2.1707964);
                    p.set_pitch("right_front_leg", -0.9);
                    p.set_pitch("left_front_leg", -0.9);
                }
            } else {
                for l in ["right_hind_leg", "left_hind_leg", "right_front_leg", "left_front_leg"] {
                    p.set(l, p.rot[p.idx(l).unwrap_or(0)][0], 0.0, 0.0);
                }
            }
            if a.panda_lie > 0.0 {
                p.set_pitch("right_hind_leg", -0.6 * (hh * 0.15).sin());
                p.set_pitch("left_hind_leg", 0.6 * (hh * 0.15).sin());
                p.set_pitch("right_front_leg", 0.3 * (hh * 0.25).sin());
                p.set_pitch("left_front_leg", -0.3 * (hh * 0.25).sin());
                let hp0 = p.rot[p.idx("head").unwrap_or(0)][0];
                p.set_pitch("head", interp_angle(hp0, PI / 2.0, a.panda_lie.clamp(0.0, 1.0)));
            }
            if a.panda_roll > 0.0 {
                let rp = a.panda_roll.clamp(0.0, 1.0);
                let hp0 = p.rot[p.idx("head").unwrap_or(0)][0];
                p.set_pitch("head", interp_angle(hp0, 2.0561945, rp));
                p.set_pitch("right_hind_leg", -0.5 * (hh * 0.5).sin());
                p.set_pitch("left_hind_leg", 0.5 * (hh * 0.5).sin());
                p.set_pitch("right_front_leg", 0.5 * (hh * 0.5).sin());
                p.set_pitch("left_front_leg", -0.5 * (hh * 0.5).sin());
            }
        }
        "polar_bear" => quadruped(p, limb, amp, hp, hy),
        "camel" => {
            // CamelEntityModel.setAngles: head clamp (+ dash jump tilt), tack visibility, walk +
            // keyframe states.
            let mut pitch_deg = m.pitch.clamp(-25.0, 45.0);
            if a.camel_jump_cd > 0.0 {
                pitch_deg = (pitch_deg + 45.0 * a.camel_jump_cd / 55.0).clamp(-25.0, 70.0);
            }
            sw(p, "body/head", pitch_deg.to_radians(), hy.clamp(-30.0 * R, 30.0 * R), 0.0);
            p.set_visible("body/saddle", a.horse_saddled);
            p.set_visible("body/head/bridle", a.horse_saddled);
            p.set_visible("body/head/reins", a.horse_saddled && a.has_passengers);
            kf_move(p, "CamelAnimations", "WALKING", limb, amp, 2.0, 2.5);
            kf(p, "CamelAnimations", "SITTING_TRANSITION", a.timers[1], 1.0);
            kf(p, "CamelAnimations", "SITTING", a.timers[2], 1.0);
            kf(p, "CamelAnimations", "STANDING_TRANSITION", a.timers[3], 1.0);
            kf(p, "CamelAnimations", "IDLING", a.timers[0], 1.0);
            kf(p, "CamelAnimations", "DASHING", a.timers[4], 1.0);
        }
        "sniffer" => {
            // SnifferEntityModel.setAngles.
            sw(p, "root/bone/body/head", hp, hy, 0.0);
            if a.state == 4 {
                kf_move(p, "SnifferAnimations", "SEARCHING", limb, amp, 9.0, 100.0);
            } else {
                kf_move(p, "SnifferAnimations", "WALKING", limb, amp, 9.0, 100.0);
            }
            kf(p, "SnifferAnimations", "DIGGING", a.timers[3], 1.0);
            kf(p, "SnifferAnimations", "SNIFFING", a.timers[2], 1.0);
            kf(p, "SnifferAnimations", "RISING", a.timers[4], 1.0);
            kf(p, "SnifferAnimations", "FEELING_HAPPY", a.timers[0], 1.0);
            kf(p, "SnifferAnimations", "SCENTING", a.timers[1], 1.0);
            if m.body_scale < 0.99 {
                kf(p, "SnifferAnimations", "BABY_GROWTH", 0.0, 1.0);
            }
        }
        "frog" => {
            // FrogEntityModel.setAngles.
            kf(p, "FrogAnimations", "LONG_JUMPING", a.timers[0], 1.0);
            kf(p, "FrogAnimations", "CROAKING", a.timers[1], 1.0);
            kf(p, "FrogAnimations", "USING_TONGUE", a.timers[2], 1.0);
            if a.in_water {
                kf_move(p, "FrogAnimations", "SWIMMING", limb, amp, 1.0, 2.5);
            } else {
                kf_move(p, "FrogAnimations", "WALKING", limb, amp, 1.5, 2.5);
            }
            kf(p, "FrogAnimations", "IDLING_IN_WATER", a.timers[3], 1.0);
            p.set_visible("root/body/croaking_body", a.timers[1] >= 0.0);
        }
        "armadillo" => {
            // ArmadilloEntityModel.setAngles.
            if a.rolled_up {
                p.set_hidden("body", true);
                p.set_visible("right_hind_leg", false);
                p.set_visible("left_hind_leg", false);
                p.set_visible("tail", false);
                p.set_visible("cube", true);
            } else {
                p.set_hidden("body", false);
                p.set_visible("right_hind_leg", true);
                p.set_visible("left_hind_leg", true);
                p.set_visible("tail", true);
                p.set_visible("cube", false);
                sw(p, "body/head", hp.clamp(-22.5 * R, 25.0 * R), hy.clamp(-32.5 * R, 32.5 * R), 0.0);
            }
            kf_move(p, "ArmadilloAnimations", "IDLE", limb, amp, 16.5, 2.5);
            kf(p, "ArmadilloAnimations", "UNROLLING", a.timers[2], 1.0);
            kf(p, "ArmadilloAnimations", "ROLLING", a.timers[0], 1.0);
            kf(p, "ArmadilloAnimations", "SCARED", a.timers[1], 1.0);
        }
        "rabbit" => {
            p.set("head", hp, hy, 0.0);
            p.set("nose", hp, hy, 0.0);
            p.set("right_ear", hp, hy - PI / 12.0, 0.0);
            p.set("left_ear", hp, hy + PI / 12.0, 0.0);
            p.set("left_haunch", -21.0 * R, 0.0, 0.0);
            p.set("right_haunch", -21.0 * R, 0.0, 0.0);
            p.set("left_hind_foot", 0.0, 0.0, 0.0);
            p.set("right_hind_foot", 0.0, 0.0, 0.0);
            p.set("left_front_leg", -11.0 * R, 0.0, 0.0);
            p.set("right_front_leg", -11.0 * R, 0.0, 0.0);
        }
        "fox" => {
            // FoxEntityModel.animateModel base
            p.set("body", PI / 2.0, 0.0, 0.0);
            p.set_pz("body", -6.0);
            p.set("body/tail", -0.05235988, 0.0, 0.0);
            let c = (limb * 0.6662).cos() * 1.4 * amp;
            p.set("right_hind_leg", c, 0.0, 0.0);
            p.set("left_hind_leg", -c, 0.0, 0.0);
            p.set("right_front_leg", -c, 0.0, 0.0);
            p.set("left_front_leg", c, 0.0, 0.0);
            p.pivot("head", -1.0, 16.5, -3.0);
            for l in ["right_hind_leg", "left_hind_leg", "right_front_leg", "left_front_leg"] {
                p.set_visible(l, true);
            }
            p.pivot("right_hind_leg", -5.0, 17.5, 7.0);
            p.pivot("left_hind_leg", -1.0, 17.5, 7.0);
            if sit {
                p.set("body", PI / 6.0, 0.0, 0.0);
                p.pivot("body", 0.0, 9.0, -3.0);
                p.set("body/tail", PI / 4.0, 0.0, 0.0);
                p.pivot("body/tail", -4.0, 15.0, -2.0);
                p.pivot("head", -1.0, 10.0, -0.25);
                p.set("head", 0.0, 0.0, 0.0);
                p.set("right_hind_leg", -PI * 5.0 / 12.0, 0.0, 0.0);
                p.pivot("right_hind_leg", -5.0, 21.5, 6.75);
                p.set("left_hind_leg", -PI * 5.0 / 12.0, 0.0, 0.0);
                p.pivot("left_hind_leg", -1.0, 21.5, 6.75);
                p.set("right_front_leg", -PI / 12.0, 0.0, 0.0);
                p.set("left_front_leg", -PI / 12.0, 0.0, 0.0);
            } else if sleep {
                p.set("body", PI / 2.0, 0.0, -PI / 2.0);
                p.pivot("body", 0.0, 21.0, -6.0);
                p.set("body/tail", -PI * 5.0 / 6.0, 0.0, 0.0);
                p.pivot("head", 1.0, 19.49, -3.0);
                p.set("head", 0.0, -PI * 2.0 / 3.0, (h * 0.027).cos() / 22.0);
                for l in ["right_hind_leg", "left_hind_leg", "right_front_leg", "left_front_leg"] {
                    p.set_visible(l, false);
                }
            } else {
                p.set("head", hp, hy, 0.0);
            }
        }
        "wolf" => {
            // WolfEntityModel.animateModel + setAngles.
            let c = (limb * 0.6662).cos();
            p.set("head", hp, hy, 0.0);
            if a.wolf_angry {
                p.set("tail", 0.0, 0.0, 0.0);
            } else {
                p.set("tail", 0.0, c * 1.4 * amp, 0.0);
            }
            if sit {
                p.pivot("upper_body", -1.0, 16.0, -3.0);
                p.set("upper_body", 2.0 * PI / 5.0, 0.0, 0.0);
                p.pivot("body", 0.0, 18.0, 0.0);
                p.set("body", PI / 4.0, 0.0, 0.0);
                p.pivot("tail", -1.0, 21.0, 6.0);
                p.pivot("right_hind_leg", -2.5, 22.7, 2.0);
                p.set("right_hind_leg", 3.0 * PI / 2.0, 0.0, 0.0);
                p.pivot("left_hind_leg", 0.5, 22.7, 2.0);
                p.set("left_hind_leg", 3.0 * PI / 2.0, 0.0, 0.0);
                p.set("right_front_leg", 5.811947, 0.0, 0.0);
                p.pivot("right_front_leg", -2.49, 17.0, -4.0);
                p.set("left_front_leg", 5.811947, 0.0, 0.0);
                p.pivot("left_front_leg", 0.51, 17.0, -4.0);
            } else {
                p.pivot("body", 0.0, 14.0, 2.0);
                p.set("body", PI / 2.0, 0.0, 0.0);
                p.pivot("upper_body", -1.0, 14.0, -3.0);
                p.set("upper_body", PI / 2.0, 0.0, 0.0);
                p.pivot("tail", -1.0, 12.0, 8.0);
                p.pivot("right_hind_leg", -2.5, 16.0, 7.0);
                p.pivot("left_hind_leg", 0.5, 16.0, 7.0);
                p.pivot("right_front_leg", -2.5, 16.0, -4.0);
                p.pivot("left_front_leg", 0.5, 16.0, -4.0);
                p.set("right_hind_leg", c * 1.4 * amp, 0.0, 0.0);
                p.set("left_hind_leg", (limb * 0.6662 + PI).cos() * 1.4 * amp, 0.0, 0.0);
                p.set("right_front_leg", (limb * 0.6662 + PI).cos() * 1.4 * amp, 0.0, 0.0);
                p.set("left_front_leg", c * 1.4 * amp, 0.0, 0.0);
            }
            p.set("head/real_head", p.rot[p.idx("head/real_head").unwrap_or(0)][0], p.rot[p.idx("head/real_head").unwrap_or(0)][1], a.wolf_beg);
            p.set("tail", p.rot[p.idx("tail").unwrap_or(0)][0], a.wolf_tail, p.rot[p.idx("tail").unwrap_or(0)][2]);
        }
        "cat" | "ocelot" => {
            // OcelotEntityModel.animateModel/setAngles plus CatEntityModel's sleep/head-down
            // animation blends.
            let is_cat = base == "cat";
            let sleep_anim = if is_cat { a.cat_sleep.clamp(0.0, 1.0) } else { 0.0 };
            // CatEntityModel.animateModel pre-reset.
            if is_cat && sleep_anim <= 0.0 {
                p.set_pitch("head", 0.0);
                p.set("head", 0.0, p.rot[p.idx("head").unwrap_or(0)][1], 0.0);
                for l in ["left_front_leg", "right_front_leg", "left_hind_leg", "right_hind_leg"] {
                    p.set(l, 0.0, 0.0, 0.0);
                }
                p.set_px("right_front_leg", -1.2);
                p.set_px("right_hind_leg", -1.1);
                p.set_py("right_hind_leg", 18.0);
            }
            // OcelotEntityModel.animateModel.
            p.pivot("body", 0.0, 12.0, -10.0);
            p.pivot("head", 0.0, 15.0, -9.0);
            p.pivot("tail1", 0.0, 15.0, 8.0);
            p.pivot("tail2", 0.0, 20.0, 14.0);
            p.pivot("left_front_leg", 1.2, 14.1, -5.0);
            p.pivot("right_front_leg", -1.2, 14.1, -5.0);
            p.pivot("left_hind_leg", 1.1, 18.0, 5.0);
            p.pivot("right_hind_leg", -1.1, 18.0, 5.0);
            p.set_pitch("tail1", 0.9);
            if sit {
                p.set_pitch("body", PI / 4.0);
                p.shift_pivot("body", 0.0, -4.0, 5.0);
                p.shift_pivot("head", 0.0, -3.3, 1.0);
                p.shift_pivot("tail1", 0.0, 8.0, -2.0);
                p.shift_pivot("tail2", 0.0, 2.0, -0.8);
                p.set_pitch("tail1", 1.7278761);
                p.set_pitch("tail2", 2.670354);
                p.set_pitch("left_front_leg", -PI / 20.0);
                p.set_py("left_front_leg", 16.1);
                p.set_pz("left_front_leg", -7.0);
                p.set_pitch("right_front_leg", -PI / 20.0);
                p.set_py("right_front_leg", 16.1);
                p.set_pz("right_front_leg", -7.0);
                p.set_pitch("left_hind_leg", -PI / 2.0);
                p.set_py("left_hind_leg", 21.0);
                p.set_pz("left_hind_leg", 1.0);
                p.set_pitch("right_hind_leg", -PI / 2.0);
                p.set_py("right_hind_leg", 21.0);
                p.set_pz("right_hind_leg", 1.0);
            }
            // OcelotEntityModel.setAngles.
            sw(p, "head", hp, hy, 0.0);
            if !sit {
                p.set_pitch("body", PI / 2.0);
                let cl = (limb * 0.6662).cos() * amp;
                let ch = (limb * 0.6662 + PI).cos() * amp;
                p.set_pitch("left_hind_leg", cl);
                p.set_pitch("right_hind_leg", ch);
                p.set_pitch("left_front_leg", ch);
                p.set_pitch("right_front_leg", cl);
                p.set_pitch("tail2", 1.7278761 + 0.47123894 * limb.cos() * amp);
            }
            if sleep_anim > 0.0 {
                let head_roll = p.rot[p.idx("head").unwrap_or(0)][2];
                let head_yaw = p.rot[p.idx("head").unwrap_or(0)][1];
                p.set("head", p.rot[p.idx("head").unwrap_or(0)][0], interp_angle(head_yaw, 1.2707963, sleep_anim), interp_angle(head_roll, -1.2707963, sleep_anim));
                p.set("left_front_leg", -1.2707963, 0.0, 0.0);
                p.set("right_front_leg", -0.47079635, 0.0, -0.2);
                p.set_px("right_front_leg", -0.2);
                p.set("left_hind_leg", -0.4, 0.0, 0.0);
                p.set("right_hind_leg", 0.5, 0.0, -0.5);
                p.set_px("right_hind_leg", -0.3);
                p.set_py("right_hind_leg", 20.0);
                let curl = a.cat_tail_curl.clamp(0.0, 1.0);
                let t1 = p.rot[p.idx("tail1").unwrap_or(0)][0];
                let t2 = p.rot[p.idx("tail2").unwrap_or(0)][0];
                p.set_pitch("tail1", interp_angle(t1, 0.8, curl));
                p.set_pitch("tail2", interp_angle(t2, -0.4, curl));
            }
            if a.cat_head_down > 0.0 {
                let head_pitch = p.rot[p.idx("head").unwrap_or(0)][0];
                p.set_pitch("head", interp_angle(head_pitch, -0.58177644, a.cat_head_down.clamp(0.0, 1.0)));
            }
        }

        // ============================ horse family ============================
        "horse" | "donkey" | "mule" | "skeleton_horse" | "zombie_horse" => {
            // HorseEntityModel: tack visibility + full animateModel (eating grass, angry, eating
            // mouth, tail wag) + renderer baby legs.
            let baby = m.body_scale < 0.99;
            for path in [
                "body/saddle",
                "head_parts/left_saddle_mouth",
                "head_parts/right_saddle_mouth",
                "head_parts/head_saddle",
                "head_parts/mouth_saddle_wrap",
            ] {
                p.set_visible(path, a.horse_saddled);
            }
            for path in ["head_parts/left_saddle_line", "head_parts/right_saddle_line"] {
                p.set_visible(path, a.horse_saddled && a.has_passengers);
            }
            for path in ["body/left_chest", "body/right_chest"] {
                p.set_visible(path, a.horse_chest);
            }
            let l_rad = hy.to_degrees().clamp(-20.0, 20.0) * R;
            let mut mp = hp;
            if amp > 0.2 {
                mp += (limb * 0.8).cos() * 0.15 * amp;
            }
            let n = a.horse_eat_grass.clamp(0.0, 1.0);
            let o = a.horse_angry.clamp(0.0, 1.0);
            let pp = 1.0 - o;
            let q = a.horse_eating.clamp(0.0, 1.0);
            let wag = a.horse_tail_wag > 0.0;
            let r = h;
            let s = if a.in_water { 0.2 } else { 1.0 };
            let t = (s * limb * 0.6662 + PI).cos();
            let u = t * 0.8 * amp;
            let v = (1.0 - o.max(n)) * (PI / 6.0 + mp + q * r.sin() * 0.05);
            let head_pitch = o * (PI / 12.0 + mp) + n * (2.1816616 + r.sin() * 0.05) + v;
            let head_yaw = o * l_rad + (1.0 - o.max(n)) * l_rad;
            let head_py = o * -4.0 + n * 11.0 + (1.0 - o.max(n)) * 4.0;
            let head_pz = o * -4.0 + n * -12.0 + (1.0 - o.max(n)) * -12.0;
            p.pivot("head_parts", 0.0, head_py, head_pz);
            p.set("head_parts", head_pitch, head_yaw, 0.0);
            p.set("body", o * (-PI / 4.0), 0.0, 0.0);
            let w = (PI / 12.0) * o;
            let x = (r * 0.6 + PI).cos();
            let lfy = 2.0 * o + 14.0 * pp;
            let lfz = -6.0 * o - 10.0 * pp;
            p.set_py("left_front_leg", lfy);
            p.set_pz("left_front_leg", lfz);
            p.set_py("right_front_leg", lfy);
            p.set_pz("right_front_leg", lfz);
            let y = (-PI / 3.0 + x) * o + u * pp;
            let z = (-PI / 3.0 - x) * o - u * pp;
            p.set("left_hind_leg", w - t * 0.5 * amp * pp, 0.0, 0.0);
            p.set("right_hind_leg", w + t * 0.5 * amp * pp, 0.0, 0.0);
            p.set("left_front_leg", y, 0.0, 0.0);
            p.set("right_front_leg", z, 0.0, 0.0);
            p.set("body/tail", PI / 6.0 + amp * 0.75, if wag { (r * 0.7).cos() } else { 0.0 }, 0.0);
            p.set_py("body/tail", -5.0 + amp);
            p.set_pz("body/tail", 2.0 + amp * 2.0);
            for l in ["right_hind_leg", "left_hind_leg", "right_front_leg", "left_front_leg"] {
                p.set_visible(l, !baby);
            }
            for l in ["right_hind_baby_leg", "left_hind_baby_leg", "right_front_baby_leg", "left_front_baby_leg"] {
                p.set_visible(l, baby);
            }
            if baby {
                p.set_py("body", 10.8);
                for (aa, b) in [
                    ("right_hind_leg", "right_hind_baby_leg"),
                    ("left_hind_leg", "left_hind_baby_leg"),
                    ("right_front_leg", "right_front_baby_leg"),
                    ("left_front_leg", "left_front_baby_leg"),
                ] {
                    p.copy_rot(aa, b);
                }
            }
        }
        "llama" | "trader_llama" => {
            quadruped(p, limb, amp, hp, hy);
            p.set_visible("left_chest", a.horse_chest);
            p.set_visible("right_chest", a.horse_chest);
        }

        // ============================ birds / flying ============================
        "chicken" => {
            p.set("head", hp, hy, 0.0);
            p.copy_rot("head", "beak");
            p.copy_rot("head", "red_thing");
            let c = (limb * 0.6662).cos() * 1.4 * amp;
            p.set("right_leg", c, 0.0, 0.0);
            p.set("left_leg", -c, 0.0, 0.0);
            let flap = 0.35 * (m.age * 9.0).sin() * amp + 0.06;
            p.set("right_wing", 0.0, 0.0, flap);
            p.set("left_wing", 0.0, 0.0, -flap);
        }
        "parrot" => {
            // ParrotEntityModel: animateModel(pose) then setAngles(pose, danceAngle, …) where
            // animationProgress = (sin(flapProgress) + 1) * maxWingDeviation.
            const STANDING: u8 = 0;
            const FLYING: u8 = 1;
            const SITTING: u8 = 2;
            const PARTY: u8 = 3;
            let pose = if a.parrot_party {
                PARTY
            } else if sit {
                SITTING
            } else if a.parrot_air {
                FLYING
            } else {
                STANDING
            };
            let age = a.parrot_flap;
            // animateModel
            p.set_pitch("head/feather", -0.2214);
            p.set_pitch("body", 0.4937);
            p.set("left_wing", -0.6981, -PI, 0.0);
            p.set("right_wing", -0.6981, -PI, 0.0);
            p.set("left_leg", -0.0299, 0.0, 0.0);
            p.set("right_leg", -0.0299, 0.0, 0.0);
            p.set_py("left_leg", 22.0);
            p.set_py("right_leg", 22.0);
            if pose == FLYING {
                p.set_pitch("left_leg", p.rot[p.idx("left_leg").unwrap_or(0)][0] + PI * 2.0 / 9.0);
                p.set_pitch("right_leg", p.rot[p.idx("right_leg").unwrap_or(0)][0] + PI * 2.0 / 9.0);
            } else if pose == SITTING {
                p.set_py("head", 17.59);
                p.set_pitch("tail", 1.5388988);
                p.set_py("tail", 22.97);
                p.set_py("body", 18.4);
                p.set("left_wing", p.rot[p.idx("left_wing").unwrap_or(0)][0], p.rot[p.idx("left_wing").unwrap_or(0)][1], -0.0873);
                p.set_py("left_wing", 18.84);
                p.set("right_wing", p.rot[p.idx("right_wing").unwrap_or(0)][0], p.rot[p.idx("right_wing").unwrap_or(0)][1], 0.0873);
                p.set_py("right_wing", 18.84);
                p.shift_pivot("left_leg", 0.0, 1.0, 0.0);
                p.shift_pivot("right_leg", 0.0, 1.0, 0.0);
                p.set_pitch("left_leg", p.rot[p.idx("left_leg").unwrap_or(0)][0] + 1.0);
                p.set_pitch("right_leg", p.rot[p.idx("right_leg").unwrap_or(0)][0] + 1.0);
            } else if pose == PARTY {
                p.set("left_leg", p.rot[p.idx("left_leg").unwrap_or(0)][0], 0.0, -PI / 9.0);
                p.set("right_leg", p.rot[p.idx("right_leg").unwrap_or(0)][0], 0.0, PI / 9.0);
            }
            // setAngles
            p.set("head", hp, hy, 0.0);
            p.set_px("head", 0.0);
            p.set_px("body", 0.0);
            p.set_px("tail", 0.0);
            p.set_px("right_wing", -1.5);
            p.set_px("left_wing", 1.5);
            if pose == STANDING {
                p.set_pitch("left_leg", p.rot[p.idx("left_leg").unwrap_or(0)][0] + (limb * 0.6662).cos() * 1.4 * amp);
                p.set_pitch("right_leg", p.rot[p.idx("right_leg").unwrap_or(0)][0] + (limb * 0.6662 + PI).cos() * 1.4 * amp);
            }
            if pose == STANDING || pose == FLYING {
                let hh = age * 0.3;
                p.set_py("head", 15.69 + hh);
                p.set("tail", 1.015 + (limb * 0.6662).cos() * 0.3 * amp, 0.0, 0.0);
                p.set_py("tail", 21.07 + hh);
                p.set_py("body", 16.5 + hh);
                p.set("left_wing", 0.0, 0.0, -0.0873 - age);
                p.set_py("left_wing", 16.94 + hh);
                p.set("right_wing", 0.0, 0.0, 0.0873 + age);
                p.set_py("right_wing", 16.94 + hh);
                p.set_py("left_leg", 22.0 + hh);
                p.set_py("right_leg", 22.0 + hh);
            } else if pose == PARTY {
                let dance = h.floor();
                let f = dance.cos();
                let g = dance.sin();
                p.set("head", 0.0, 0.0, g * 0.4);
                p.set_px("head", f);
                p.set_py("head", 15.69 + g);
                p.set_px("body", f);
                p.set_py("body", 16.5 + g);
                p.set("left_wing", p.rot[p.idx("left_wing").unwrap_or(0)][0], p.rot[p.idx("left_wing").unwrap_or(0)][1], -0.0873 - age);
                p.set_px("left_wing", 1.5 + f);
                p.set_py("left_wing", 16.94 + g);
                p.set("right_wing", p.rot[p.idx("right_wing").unwrap_or(0)][0], p.rot[p.idx("right_wing").unwrap_or(0)][1], 0.0873 + age);
                p.set_px("right_wing", -1.5 + f);
                p.set_py("right_wing", 16.94 + g);
                p.set_px("tail", f);
                p.set_py("tail", 21.07 + g);
            }
        }
        "bat" => {
            // BatEntityModel.setAngles.
            if sleep {
                sw(p, "head", 0.0, hy, 0.0);
            }
            kf(p, "BatAnimations", "FLYING", a.timers[0], 1.0);
            kf(p, "BatAnimations", "ROOSTING", a.timers[1], 1.0);
        }
        "bee" => {
            let k = h * 120.32113 * R;
            let flying = amp > 0.02 || m.pose & 4 != 0;
            if !flying {
                p.set("bone/right_wing", 0.0, -0.2618, 0.0);
                p.set("bone/left_wing", 0.0, 0.2618, 0.0);
                p.set("bone/front_legs", 0.0, 0.0, 0.0);
                p.set("bone/middle_legs", 0.0, 0.0, 0.0);
                p.set("bone/back_legs", 0.0, 0.0, 0.0);
            } else {
                let r = k.cos() * 0.15 * PI;
                p.set("bone/right_wing", 0.0, 0.0, r);
                p.set("bone/left_wing", 0.0, 0.0, -r);
                p.set("bone/front_legs", PI / 4.0, 0.0, 0.0);
                p.set("bone/middle_legs", PI / 4.0, 0.0, 0.0);
                p.set("bone/back_legs", PI / 4.0, 0.0, 0.0);
                p.set("bone/body", 0.0, 0.0, 0.0);
            }
            let mut c = (h * 0.18).cos();
            p.set("bone/body", 0.1 + c * 0.025 * PI, 0.0, 0.0);
            p.set("bone/body/left_antenna", c * 0.03 * PI, 0.0, 0.0);
            p.set("bone/body/right_antenna", c * 0.03 * PI, 0.0, 0.0);
            p.set("bone/front_legs", -c * 0.1 * PI + PI / 8.0, 0.0, 0.0);
            p.set("bone/back_legs", -c * 0.05 * PI + PI / 4.0, 0.0, 0.0);
            c = 19.0 - (h * 0.18).cos() * 0.9;
            p.set_py("bone", c);
        }
        "phantom" => {
            let k = (h * 7.448451) * R;
            let w = k.cos() * 16.0 * R;
            sw(p, "body/left_wing_base", 0.0, 0.0, w);
            sw(p, "body/left_wing_base/left_wing_tip", 0.0, 0.0, w);
            sw(p, "body/right_wing_base", 0.0, 0.0, -w);
            sw(p, "body/right_wing_base/right_wing_tip", 0.0, 0.0, -w);
            let t = -(5.0 + (k * 2.0).cos() * 5.0) * R;
            sw(p, "body/tail_base", t, 0.0, 0.0);
            sw(p, "body/tail_base/tail_tip", t, 0.0, 0.0);
        }
        "breeze" | "breeze_wind" => {
            // BreezeEntityModel.setAngles for the base layer and the wind shell overlay.
            if base == "breeze" {
                hide(p, "wind_body");
                hide(p, "body/head/eyes");
            } else {
                // Wind feature layer: only the swirling wind shell is visible (breeze_wind.png).
                hide(p, "body");
            }
            let k = h * PI * -0.1;
            let (sk, ck) = k.sin_cos();
            p.set_px("wind_body/wind_bottom/wind_mid/wind_top", ck * 0.6);
            p.set_pz("wind_body/wind_bottom/wind_mid/wind_top", sk * 0.6);
            p.set_px("wind_body/wind_bottom/wind_mid", sk * 0.4);
            p.set_pz("wind_body/wind_bottom/wind_mid", ck * 0.8);
            p.set_px("wind_body/wind_bottom", ck * -0.25);
            p.set_pz("wind_body/wind_bottom", sk * -0.25);
            p.set_py("body/head", 4.0 + ck / 4.0);
            p.set("body/rods", 0.0, h * PI * 0.1, 0.0);
            kf(p, "BreezeAnimations", "SHOOTING", a.timers[0], 1.0);
            kf(p, "BreezeAnimations", "SLIDING", a.timers[1], 1.0);
            kf(p, "BreezeAnimations", "field_47846", a.timers[2], 1.0);
            kf(p, "BreezeAnimations", "INHALING", a.timers[3], 1.0);
        }

        // ============================ ocean life ============================
        "dolphin" => {
            p.set("body", hp, hy, 0.0);
            if amp > 0.05 {
                p.add_pitch("body", -0.05 - 0.05 * (h * 0.3).cos());
                p.set("body/tail", -0.1 * (h * 0.3).cos(), 0.0, 0.0);
                p.set("body/tail/tail_fin", -0.2 * (h * 0.3).cos(), 0.0, 0.0);
            }
        }
        "cod" => {
            let f = if amp > 0.05 { 1.0 } else { 1.5 };
            p.set("tail_fin", 0.0, -f * 0.45 * (0.6 * h).sin(), 0.0);
        }
        "salmon" => {
            let f = if amp > 0.05 { 1.0 } else { 1.3 };
            let g = if amp > 0.05 { 1.0 } else { 1.7 };
            p.set("body_back", 0.0, -f * 0.25 * (g * 0.6 * h).sin(), 0.0);
        }
        "tropical_fish_small" | "tropical_fish_large" => {
            let f = if amp > 0.05 { 1.0 } else { 1.5 };
            p.set("tail", 0.0, -f * 0.45 * (0.6 * h).sin(), 0.0);
        }
        "pufferfish_small" => {
            let k = (h * 0.2).sin();
            p.set("right_fin", 0.0, 0.0, -0.2 + 0.4 * k);
            p.set("left_fin", 0.0, 0.0, 0.2 - 0.4 * k);
        }
        "pufferfish_medium" => {
            let k = (h * 0.2).sin();
            p.set("right_blue_fin", 0.0, 0.0, -0.2 + 0.4 * k);
            p.set("left_blue_fin", 0.0, 0.0, 0.2 - 0.4 * k);
        }
        "pufferfish_big" => {
            let k = (h * 0.2).sin();
            p.set("right_blue_fin", 0.0, 0.0, -0.2 + 0.4 * k);
            p.set("left_blue_fin", 0.0, 0.0, 0.2 - 0.4 * k);
        }
        "squid" | "glow_squid" => {
            // SquidEntityModel.setAngles: tentacle pitch = animationProgress (tentacle angle).
            let t = a.squid_tentacle;
            for i in 0..8usize {
                p.set(&format!("tentacle{i}"), t, 0.0, 0.0);
            }
        }
        "tadpole" => {
            p.set("tail", 0.0, -0.25 * (0.3 * h).sin(), 0.0);
        }
        "turtle" => {
            let c = (limb * 0.6662 * 0.6).cos() * 0.5 * amp;
            let cc = (limb * 0.6662 * 0.6 + PI).cos() * 0.5 * amp;
            p.set("right_hind_leg", c, 0.0, 0.0);
            p.set("left_hind_leg", cc, 0.0, 0.0);
            p.set("right_front_leg", 0.0, 0.0, cc);
            p.set("left_front_leg", 0.0, 0.0, c);
        }
        "axolotl" => {
            // AxolotlEntityModel.setAngles: playing dead / water (standing, moving) / ground
            // (standing, moving) / airborne branches. The vanilla per-part angle smoothing cache is
            // replaced by direct target angles.
            let dead = a.axolotl_playing_dead;
            p.set_px("body", 0.0);
            p.set_py("body", 20.0);
            p.set_py("body/head", 0.0);
            if dead {
                p.set("body/left_hind_leg", 1.4137167, 1.0995574, PI / 4.0);
                p.set("body/left_front_leg", PI / 4.0, 2.042035, 0.0);
                p.set("body/right_hind_leg", 1.4137167, -1.0995574, -PI / 4.0);
                p.set("body/right_front_leg", PI / 4.0, -2.042035, 0.0);
                p.set("body", -0.15, hy, 0.35);
                p.set("body/head", 0.0, 0.0, 0.0);
                p.set("body/tail", 0.0, 0.0, 0.0);
                p.set("body/head/top_gills", 0.0, 0.0, 0.0);
                p.set("body/head/left_gills", 0.0, 0.0, 0.0);
                p.set("body/head/right_gills", 0.0, 0.0, 0.0);
            } else if a.in_water {
                if amp > 1e-4 {
                    let f = h * 0.33;
                    let g = f.sin();
                    let hh = f.cos();
                    let i = 0.13 * g;
                    p.set("body", hp + i, hy, 0.0);
                    p.set_py("body", 20.0 - 0.45 * hh);
                    p.set("body/head", -i * 1.8, 0.0, 0.0);
                    p.set("body/head/top_gills", -0.5 * g - 0.8, 0.0, 0.0);
                    p.set("body/head/left_gills", 0.0, 0.3 * g + 0.9, 0.0);
                    p.set("body/head/right_gills", 0.0, -(0.3 * g + 0.9), 0.0);
                    p.set("body/tail", 0.0, 0.3 * (f * 0.9).cos(), 0.0);
                    p.set("body/left_hind_leg", 1.8849558, -0.4 * g, PI / 2.0);
                    p.set("body/left_front_leg", 1.8849558, -0.2 * hh - 0.1, PI / 2.0);
                    p.set("body/right_hind_leg", 1.8849558, 0.4 * g, -PI / 2.0);
                    p.set("body/right_front_leg", 1.8849558, 0.2 * hh + 0.1, -PI / 2.0);
                } else {
                    let f = h * 0.075;
                    let g = f.cos();
                    let hh = f.sin() * 0.15;
                    let bp = -0.15 + 0.075 * g;
                    p.set("body", bp, hy, 0.0);
                    p.set_py("body", 20.0 - hh);
                    p.set("body/head", -bp, 0.0, 0.0);
                    p.set("body/head/top_gills", 0.2 * g, 0.0, 0.0);
                    p.set("body/head/left_gills", 0.0, -0.3 * g - 0.19, 0.0);
                    p.set("body/head/right_gills", 0.0, 0.3 * g + 0.19, 0.0);
                    p.set("body/left_hind_leg", PI * 3.0 / 4.0 - g * 0.11, 0.47123894, 1.7278761);
                    p.set("body/left_front_leg", PI / 4.0 - g * 0.2, 2.042035, 0.0);
                    p.set("body/right_hind_leg", PI * 3.0 / 4.0 - g * 0.11, -0.47123894, -1.7278761);
                    p.set("body/right_front_leg", PI / 4.0 - g * 0.2, -2.042035, 0.0);
                    p.set("body/tail", 0.0, 0.5 * g, 0.0);
                }
            } else if m.anim.on_ground {
                if amp > 1e-4 {
                    let f = h * 0.11;
                    let g = f.cos();
                    let hh = (g * g - 2.0 * g) / 5.0;
                    let i = 0.7 * g;
                    p.set("body", 0.2, hy, 0.0);
                    p.set_py("body", 20.0);
                    p.set("body/head", 0.0, 0.09 * g, 0.0);
                    p.set("body/tail", 0.0, 0.09 * g, 0.0);
                    p.set("body/head/top_gills", 0.6 - 0.08 * (g * g + 2.0 * f.sin()), 0.0, 0.0);
                    p.set("body/left_hind_leg", 0.9424779, 1.5 - hh, -0.1);
                    p.set("body/left_front_leg", 1.0995574, PI / 2.0 - i, 0.0);
                    p.set("body/right_hind_leg", 0.9424779, -1.0 - hh, 0.0);
                    p.set("body/right_front_leg", 1.0995574, -PI / 2.0 - i, 0.0);
                } else {
                    let f = h * 0.09;
                    let g = f.sin();
                    let hh = f.cos();
                    let i = g * g - 2.0 * g;
                    let j = hh * hh - 3.0 * g;
                    p.set("body", 0.2, hy, 0.0);
                    p.set_py("body", 20.0);
                    p.set("body/head", -0.09 * i, 0.0, -0.2);
                    p.set("body/tail", 0.0, -0.1 + 0.1 * i, 0.0);
                    p.set("body/head/top_gills", 0.6 + 0.05 * j, 0.0, 0.0);
                    p.set("body/left_hind_leg", 1.1, 1.0, 0.0);
                    p.set("body/left_front_leg", 0.8, 2.3, -0.5);
                    p.set("body/right_hind_leg", 1.1, -1.0, 0.0);
                    p.set("body/right_front_leg", 0.8, -2.3, 0.5);
                }
            } else {
                p.set("body", hp, hy, 0.0);
                p.set("body/head", 0.0, 0.0, 0.0);
                p.set("body/tail", 0.0, 0.0, 0.0);
                p.set("body/left_hind_leg", 0.0, 0.0, 0.0);
                p.set("body/right_hind_leg", 0.0, 0.0, 0.0);
                p.set("body/left_front_leg", 0.0, 0.0, 0.0);
                p.set("body/right_front_leg", 0.0, 0.0, 0.0);
                p.set("body/head/top_gills", 0.0, 0.0, 0.0);
                p.set("body/head/left_gills", 0.0, 0.0, 0.0);
                p.set("body/head/right_gills", 0.0, 0.0, 0.0);
            }
            if !dead {
                let top = p.rot[p.idx("body/head/top_gills").unwrap_or(0)][0];
                let (lg, rg) = if a.in_water {
                    if amp > 1e-4 {
                        let g = (h * 0.33).sin();
                        let l = 0.3 * g + 0.9;
                        (l, -l)
                    } else {
                        let g = (h * 0.075).cos();
                        let l = -0.3 * g - 0.19;
                        (l, -l)
                    }
                } else if m.anim.on_ground {
                    (-top, top)
                } else {
                    (0.0, 0.0)
                };
                if let Some(i) = p.idx("body/head/left_gills") {
                    p.rot[i] = [0.0, lg, 0.0];
                }
                if let Some(i) = p.idx("body/head/right_gills") {
                    p.rot[i] = [0.0, rg, 0.0];
                }
            }
        }

        // ============================ guardians / shulker ============================
        "guardian" | "elder_guardian" => {
            p.set("head", hp, hy, 0.0);
            let ext = 0.5 + 0.5 * (m.age * 1.7).sin();
            let mag = (1.0 - ext) * 0.55;
            const PX: [f32; 12] = [0.0, 0.0, 8.0, -8.0, -8.0, 8.0, 8.0, -8.0, 0.0, 0.0, 8.0, -8.0];
            const PY: [f32; 12] = [-8.0, -8.0, -8.0, -8.0, 0.0, 0.0, 0.0, 0.0, 8.0, 8.0, 8.0, 8.0];
            const PZ: [f32; 12] = [8.0, -8.0, 0.0, 0.0, -8.0, -8.0, 8.0, 8.0, 8.0, -8.0, 0.0, 0.0];
            for i in 0..12usize {
                let ang = 1.0 + (h * 1.5 + i as f32).cos() * 0.01 - mag;
                let n = format!("head/spike{i}");
                p.pivot(&n, PX[i] * ang, 16.0 + PY[i] * ang, PZ[i] * ang);
            }
            let t = m.age * 2.3;
            p.set("head/tail0", 0.0, t.sin() * PI * 0.05, 0.0);
            p.set("head/tail0/tail1", 0.0, t.sin() * PI * 0.1, 0.0);
            p.set("head/tail0/tail1/tail2", 0.0, t.sin() * PI * 0.15, 0.0);
        }
        "shulker" => {
            let l = (0.5 + m.peek) * PI;
            let mm = -1.0 + l.sin();
            let n = if l > PI { (h * 0.1).sin() * 0.7 } else { 0.0 };
            p.pivot("lid", 0.0, 16.0 + l.sin() * 8.0 + n, 0.0);
            let ly = if m.peek > 0.3 { mm * mm * mm * mm * PI * 0.125 } else { 0.0 };
            p.set("lid", 0.0, ly, 0.0);
            p.set("head", hp, hy - PI, 0.0);
        }
        "slime" | "magma_cube" => {}

        // ============================ nether / bosses ============================
        "hoglin" | "zoglin" => {
            let baby = m.body_scale < 0.99;
            let s = limb.sin();
            sw(p, "head/right_ear", 0.0, 0.0, -2.0 * PI / 9.0 - amp * s);
            sw(p, "head/left_ear", 0.0, 0.0, 2.0 * PI / 9.0 + amp * s);
            sw(p, "head", 0.87266463, hy, 0.0);
            p.pivot("head", 0.0, if baby { 5.0 } else { 2.0 }, -7.0);
            p.set("body/mane", 0.0, 0.0, 0.0);
            let l = ((limb + PI).cos()) * 1.2 * amp;
            let r = limb.cos() * 1.2 * amp;
            p.set("right_front_leg", r, 0.0, 0.0);
            p.set("left_front_leg", l, 0.0, 0.0);
            p.set("right_hind_leg", l, 0.0, 0.0);
            p.set("left_hind_leg", r, 0.0, 0.0);
        }
        "strider" => {
            let g = amp.min(0.25);
            let f = limb;
            p.set("body", hp, hy, 0.1 * (f * 1.5).sin() * 4.0 * g);
            p.set_py("body", 2.0 - 2.0 * (f * 1.5).cos() * 2.0 * g);
            p.set("left_leg", (f * 1.5 * 0.5).sin() * 2.0 * g, 0.0, PI / 18.0 * (f * 1.5 * 0.5).cos() * g);
            p.set("right_leg", (f * 1.5 * 0.5 + PI).sin() * 2.0 * g, 0.0, PI / 18.0 * (f * 1.5 * 0.5 + PI).cos() * g);
            p.set_py("left_leg", 8.0 + 2.0 * (f * 1.5 * 0.5 + PI).sin() * 2.0 * g);
            p.set_py("right_leg", 8.0 + 2.0 * (f * 1.5 * 0.5).sin() * 2.0 * g);
            let l = (f * 1.5 + PI).cos() * g;
            let rb = -1.2217305 + l * 1.3 + 0.05 * (h * 1.0 * -0.4).sin();
            let rm = -1.134464 + l * 1.2 + 0.1 * (h * 0.2).sin();
            let rt = -0.87266463 + l * 0.6 + 0.1 * (h * 0.4).sin();
            let lt = 0.87266463 + l * 0.6 + 0.1 * (h * 0.4).sin();
            let lm = 1.134464 + l * 1.2 + 0.1 * (h * 0.2).sin();
            let lb = 1.2217305 + l * 1.3 + 0.05 * (h * -0.4).sin();
            p.set("body/right_bottom_bristle", 0.0, 0.0, rb);
            p.set("body/right_middle_bristle", 0.0, 0.0, rm);
            p.set("body/right_top_bristle", 0.0, 0.0, rt);
            p.set("body/left_top_bristle", 0.0, 0.0, lt);
            p.set("body/left_middle_bristle", 0.0, 0.0, lm);
            p.set("body/left_bottom_bristle", 0.0, 0.0, lb);
        }
        "ravager" => {
            // RavagerEntityModel: setAngles (head look, leg gait) + animateModel (attack lunge,
            // stunned, roar).
            p.set("neck/head", hp, hy, 0.0);
            let k = 0.4 * amp;
            p.set("right_hind_leg", (limb * 0.6662).cos() * k, 0.0, 0.0);
            p.set("left_hind_leg", (limb * 0.6662 + PI).cos() * k, 0.0, 0.0);
            p.set("right_front_leg", (limb * 0.6662 + PI).cos() * k, 0.0, 0.0);
            p.set("left_front_leg", (limb * 0.6662).cos() * k, 0.0, 0.0);
            let l = a.ravager_attack;
            if l > 0.0 {
                let n = wrap_dev(l, 10.0);
                let o = (1.0 + n) * 0.5;
                let pp = o * o * o * 12.0;
                p.set_px("neck", 0.0);
                p.set_pz("neck", -6.5 + pp);
                p.set_py("neck", -7.0);
                let jaw = if l > 5.0 {
                    ((-4.0 + l) / 4.0).sin() * PI * 0.4
                } else {
                    PI / 20.0 * (PI * l / 10.0).sin()
                };
                p.set_pitch("neck/head/mouth", jaw);
            } else {
                let stunned = a.ravager_stun > 0.0;
                p.set_px("neck", 0.0);
                p.set_py("neck", -7.0);
                p.set_pz("neck", 5.5);
                p.set_pitch("neck", if stunned { 0.21991149 } else { 0.0 });
                let mut jaw = PI * if stunned { 0.05 } else { 0.01 };
                if stunned {
                    let d = a.ravager_stun / 40.0;
                    p.set_px("neck", (d * 10.0).sin() * 3.0);
                } else if a.ravager_roar > 0.0 {
                    let q = ((20.0 - a.ravager_roar) / 20.0 * PI * 0.25).sin();
                    jaw = PI / 2.0 * q;
                }
                p.set_pitch("neck/head/mouth", jaw);
            }
        }
        "warden" => {
            // WardenEntityModel.setAngles: reset, head/limb helpers, idle sway, tendrils, then
            // the six keyframe animation states additively on top.
            let f = (3.0 * amp).min(0.5);
            let g = limb * 0.8662;
            let ch = g.cos();
            let sh = g.sin();
            let j = f.min(0.35);
            let head_roll = 0.3 * sh * f;
            let head_pitch = hp + 1.2 * (g + PI / 2.0).cos() * j;
            let body_roll = 0.1 * sh * f;
            let body_pitch = ch * j;
            sw(p, "bone/body/head", head_pitch, hy, head_roll);
            sw(p, "bone/body", body_pitch, 0.0, body_roll);
            sw(p, "bone/left_leg", ch * f, 0.0, 0.0);
            sw(p, "bone/right_leg", (g + PI).cos() * f, 0.0, 0.0);
            sw(p, "bone/body/left_arm", -(0.8 * ch * f), 0.0, 0.0);
            sw(p, "bone/body/right_arm", -(0.8 * sh * f), 0.0, 0.0);
            // setArmPivots
            p.pivot("bone/body/left_arm", 13.0, -13.0, 1.0);
            p.pivot("bone/body/right_arm", -13.0, -13.0, 1.0);
            // setHeadAndBodyAngles
            let fa = h * 0.1;
            p.add_rot("bone/body/head", 0.06 * fa.sin(), 0.0, 0.06 * fa.cos());
            p.add_rot("bone/body", 0.025 * fa.cos(), 0.0, 0.025 * fa.sin());
            // setTendrilPitches
            let tp = a.tendril.clamp(0.0, 1.0) * ((h * 2.25).cos() * PI * 0.1);
            sw(p, "bone/body/head/left_tendril", tp, 0.0, 0.0);
            sw(p, "bone/body/head/right_tendril", -tp, 0.0, 0.0);
            kf(p, "WardenAnimations", "ATTACKING", a.timers[4], 1.0);
            kf(p, "WardenAnimations", "CHARGING_SONIC_BOOM", a.timers[5], 1.0);
            kf(p, "WardenAnimations", "DIGGING", a.timers[1], 1.0);
            kf(p, "WardenAnimations", "EMERGING", a.timers[0], 1.0);
            kf(p, "WardenAnimations", "ROARING", a.timers[2], 1.0);
            kf(p, "WardenAnimations", "SNIFFING", a.timers[3], 1.0);
        }
        "wither" => {
            // WitherEntityModel: ribcage/tail idle sway, center head look, side heads tracking
            // (animateModel).
            let k = (h * 0.1).cos();
            let rib = (0.065 + 0.05 * k) * PI;
            p.set("ribcage", rib, 0.0, 0.0);
            p.pivot("tail", -2.0, 6.9 + rib.cos() * 10.0, -0.5 + rib.sin() * 10.0);
            p.set("tail", (0.265 + 0.1 * k) * PI, 0.0, 0.0);
            p.set("center_head", hp, hy, 0.0);
            let ry0 = wrap_deg(a.wither_head_yaw[0] - m.yaw) * R;
            let ry1 = wrap_deg(a.wither_head_yaw[1] - m.yaw) * R;
            p.set("right_head", a.wither_head_pitch[0] * R, ry0, 0.0);
            p.set("left_head", a.wither_head_pitch[1] * R, ry1, 0.0);
        }
        "ender_dragon" => {
            // The Ender Dragon is rendered by a custom segment-chain builder in player.rs
            // (dragon_pose below provides the procedural transforms).
        }

        // ============================ vehicles ============================
        _ => {}
    }
}

/// Vanilla `AnimalModel` child (baby) transform for a model layer, mirroring the constructor
/// arguments each model passes to `AnimalModel` (`headScaled`, child offsets, inverted scales).
/// Returns `None` for models without a baby transform (those use a uniform 0.5 scale).
pub fn baby_spec(layer_base: &str) -> Option<BabyXf> {
    const HEAD: &[&str] = &["head"];
    const HEAD_PARTS: &[&str] = &["head_parts"];
    const CHICKEN_HEAD: &[&str] = &["head", "beak", "red_thing"];
    const NONE: &[&str] = &[];
    // (head_parts, head_s, head_y_off, head_z_off, body_s, body_y_off)
    let (hp, hs, hy, hz, bs, by): (&'static [&'static str], f32, f32, f32, f32, f32) = match layer_base {
        // BipedEntityModel: super(true, 16, 0, 2, 2, 24): head 1.5/2, body 1/2.
        "zombie" | "husk" | "drowned" | "giant" | "zombie_villager" | "zombified_piglin" | "piglin" | "piglin_brute" | "skeleton"
        | "stray" | "bogged" | "wither_skeleton" | "enderman" => (HEAD, 0.75, 16.0, 0.0, 0.5, 24.0),
        // QuadrupedEntityModel subclasses.
        "cow" | "mooshroom" => (HEAD, 1.0, 10.0, 4.0, 0.5, 24.0),
        "pig" => (HEAD, 1.0, 4.0, 4.0, 0.5, 24.0),
        "sheep" => (HEAD, 1.0, 8.0, 4.0, 0.5, 24.0),
        "goat" => (HEAD, 1.5 / 2.5, 19.0, 1.0, 0.5, 24.0),
        "polar_bear" => (HEAD, 1.5 / 2.25, 16.0, 4.0, 0.5, 24.0),
        "panda" => (HEAD, 1.5 / 2.7, 23.0, 4.8, 1.0 / 3.0, 49.0),
        "turtle" => (HEAD, 1.5 / 9.0, 120.0, 0.0, 1.0 / 6.0, 120.0),
        "horse" | "donkey" | "mule" | "skeleton_horse" | "zombie_horse" => (HEAD_PARTS, 1.5 / 2.7272, 16.2, 1.36, 0.5, 20.0),
        "wolf" => (HEAD, 1.5 / 2.0, 5.0, 2.0, 0.5, 24.0),
        "cat" | "ocelot" => (HEAD, 0.75, 10.0, 4.0, 0.5, 24.0),
        "fox" => (HEAD, 0.75, 8.0, 3.35, 0.5, 24.0),
        "chicken" => (CHICKEN_HEAD, 1.0, 5.0, 2.0, 0.5, 24.0),
        "hoglin" | "zoglin" => (HEAD, 1.5 / 1.9, 8.0, 6.0, 0.5, 24.0),
        "axolotl" | "bee" => (NONE, 1.0, 0.0, 0.0, 0.5, 24.0),
        // SinglePartEntityModelWithChildTransform(childScale, childTranslation px).
        "sniffer" => (NONE, 1.0, 0.0, 0.0, 0.5, 24.0),
        "camel" => (NONE, 1.0, 0.0, 0.0, 0.45, 29.35),
        "armadillo" => (NONE, 1.0, 0.0, 0.0, 0.6, 16.02),
        _ => return None,
    };
    Some(BabyXf { head_parts: hp, head_s: hs, head_off: [hy, hz], body_s: bs, body_off_y: by })
}

/// Procedural Ender Dragon flight pose (1:1 with `EnderDragonEntityRenderer` + its inner
/// `DragonEntityModel`): interpolated segment-chain neck/head/tail transforms, wing and leg
/// cycle, jaw and body orientation.
pub struct DragonPose {
    pub root_yaw: f32,
    pub root_pitch_deg: f32,
    pub jaw_pitch: f32,
    pub body_roll: f32,
    pub body_off: [f32; 3],
    /// Vertical body bob value from the wing beat (block units).
    pub bob_g: f32,
    pub wing_pitch: f32,
    pub wing_yaw: f32,
    pub wing_roll: f32,
    pub wing_tip_roll: f32,
    pub front_leg: [f32; 3],
    pub front_tip: [f32; 3],
    pub front_foot: [f32; 3],
    pub hind_leg: [f32; 3],
    pub hind_tip: [f32; 3],
    pub hind_foot: [f32; 3],
    /// Per-segment neck rotations (pitch, yaw, roll) and pivots (px) for the 5 neck segments.
    pub neck: [([f32; 3], [f32; 3]); 5],
    pub head: ([f32; 3], [f32; 3]),
    /// Per-segment tail rotations/pivots for the 12 tail segments.
    pub tail: [([f32; 3], [f32; 3]); 12],
}

pub fn dragon_pose(m: &MobRender) -> DragonPose {
    let a = &m.anim;
    let hist = &a.dragon_hist;
    let latest = a.dragon_latest as i32;
    let frac = a.dragon_frac.clamp(0.0, 1.0);
    let live = [m.yaw, m.pos[1]];
    // Segment k (ticks in the past) = interpolation between samples at (latest-k) and (latest-k+1);
    // the live entity pose stands in for the not-yet-sampled newest tick.
    let sample = |k: i32| -> [f32; 2] {
        if latest < 0 {
            return live;
        }
        let get = |i: i32| -> [f32; 2] {
            if i > latest {
                live
            } else {
                hist[i.rem_euclid(64) as usize]
            }
        };
        let s0 = get(latest - k);
        let s1 = get(latest - k + 1);
        let dy = wrap_deg(s1[0] - s0[0]);
        [s0[0] + dy * frac, s0[1] + (s1[1] - s0[1]) * frac]
    };
    let phase = a.dragon_phase;
    let sitting = matches!(phase, 5 | 6 | 7 | 10);
    let change_pitch = |offset: i32, s1: [f32; 2], s2: [f32; 2]| -> f32 {
        if phase == 3 || phase == 4 || sitting {
            offset as f32
        } else if offset == 6 {
            0.0
        } else {
            s2[1] - s1[1]
        }
    };
    let seg5 = sample(5);
    let seg6 = sample(6);
    let seg7 = sample(7);
    let seg10 = sample(10);
    let root_yaw = seg7[0];
    let root_pitch_deg = (seg5[1] - seg10[1]) * 10.0;
    let f = a.dragon_wing;
    let q = f * std::f32::consts::TAU;
    let jaw_pitch = (q.sin() + 1.0) * 0.2;
    let mut gb = (q - 1.0).sin() + 1.0;
    gb = (gb * gb + gb * 2.0) * 0.05;
    let l = wrap_deg(seg5[0] - seg10[0]);
    let m_mid = wrap_deg(seg5[0] + l / 2.0);
    let th = (-l * 1.5) * R;
    let (st, ct) = th.sin_cos();
    // Body transform: translate(0, g-2, -3 blocks) * translate(0,1,0) * rotZ(-l*1.5 deg) *
    // translate(0,-1,0) folded into the body part's rotation/pivot (body has no own rotation).
    let body_off = [12.0 * st, 12.0 - 12.0 * ct, 0.0];
    let mut neck = [([0.0f32; 3], [0.0f32; 3]); 5];
    let mut iy = 20.0f32;
    let mut iz = -12.0f32;
    let mut ix = 0.0f32;
    for o in 0..5 {
        let es = sample(5 - o as i32);
        let p = (o as f32 * 0.45 + q).cos() * 0.15;
        let yaw = wrap_deg(es[0] - seg6[0]) * R * 1.5;
        let pitch = p + change_pitch(o as i32, seg6, es) * R * 1.5 * 5.0;
        let roll = -wrap_deg(es[0] - m_mid) * R * 1.5;
        neck[o] = ([pitch, yaw, roll], [ix, iy, iz]);
        iy += pitch.sin() * 10.0;
        iz -= yaw.cos() * pitch.cos() * 10.0;
        ix -= yaw.sin() * pitch.cos() * 10.0;
    }
    let fs = sample(0);
    let head_rot = [
        wrap_deg(change_pitch(6, seg6, fs)) * R * 1.5 * 5.0,
        wrap_deg(fs[0] - seg6[0]) * R,
        -wrap_deg(fs[0] - m_mid) * R,
    ];
    let head = (head_rot, [ix, iy, iz]);
    let mut tail = [([0.0f32; 3], [0.0f32; 3]); 12];
    let mut iy = 10.0f32;
    let mut iz = 60.0f32;
    let mut ix = 0.0f32;
    let mut p_tail = 0.0f32;
    let seg11 = sample(11);
    for r in 0..12 {
        let es = sample(12 + r as i32);
        p_tail += (r as f32 * 0.45 + q).sin() * 0.05;
        let yaw = (wrap_deg(es[0] - seg11[0]) * 1.5 + 180.0) * R;
        let pitch = p_tail + (es[1] - seg11[1]) * R * 1.5 * 5.0;
        let roll = wrap_deg(es[0] - m_mid) * R * 1.5;
        tail[r] = ([pitch, yaw, roll], [ix, iy, iz]);
        iy += pitch.sin() * 10.0;
        iz -= yaw.cos() * pitch.cos() * 10.0;
        ix -= yaw.sin() * pitch.cos() * 10.0;
    }
    let wing_pitch = 0.125 - q.cos() * 0.2;
    let wing_roll = -(q.sin() + 0.125) * 0.8;
    let wing_tip_roll = ((q + 2.0).sin() + 0.5) * 0.75;
    DragonPose {
        root_yaw,
        root_pitch_deg,
        jaw_pitch,
        body_roll: th,
        body_off,
        bob_g: gb,
        wing_pitch,
        wing_yaw: 0.25,
        wing_roll,
        wing_tip_roll,
        front_leg: [1.3 + gb * 0.1, 0.0, 0.0],
        front_tip: [-0.5 - gb * 0.1, 0.0, 0.0],
        front_foot: [0.75 + gb * 0.1, 0.0, 0.0],
        hind_leg: [1.0 + gb * 0.1, 0.0, 0.0],
        hind_tip: [0.5 + gb * 0.1, 0.0, 0.0],
        hind_foot: [0.75 + gb * 0.1, 0.0, 0.0],
        neck,
        head,
        tail,
    }
}

fn lerp(d: f32, a: f32, b: f32) -> f32 {
    a + (b - a) * d.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baby_specs_match_animal_model_constructors() {
        let z = baby_spec("zombie").unwrap();
        assert!((z.head_s - 0.75).abs() < 1e-6 && (z.body_s - 0.5).abs() < 1e-6);
        let c = baby_spec("cow").unwrap();
        assert!((c.head_s - 1.0).abs() < 1e-6 && c.head_off == [10.0, 4.0] && c.body_off_y == 24.0);
        let h = baby_spec("horse").unwrap();
        assert_eq!(h.head_parts, &["head_parts"]);
        assert!((h.body_off_y - 20.0).abs() < 1e-6);
        let cam = baby_spec("camel").unwrap();
        assert!((cam.body_s - 0.45).abs() < 1e-6 && (cam.body_off_y - 29.35).abs() < 1e-6);
        assert!(baby_spec("villager").is_none());
    }

    #[test]
    fn keyframe_bones_resolve_in_models() {
        use crate::render::vmodel;
        let pairs: [(&str, &str); 7] = [
            ("BreezeAnimations", "breeze#main"),
            ("ArmadilloAnimations", "armadillo#main"),
            ("BatAnimations", "bat#main"),
            ("CamelAnimations", "camel#main"),
            ("FrogAnimations", "frog#main"),
            ("SnifferAnimations", "sniffer#main"),
            ("WardenAnimations", "warden#main"),
        ];
        for (class, layer) in pairs {
            let model = vmodel::model(layer).unwrap_or_else(|| panic!("missing model {layer}"));
            let mut names = Vec::new();
            for field in ["SHOOTING", "INHALING", "SLIDING", "field_47846", "ROLLING", "IDLE", "SCARED", "UNROLLING", "ROOSTING", "FLYING", "WALKING", "SITTING_TRANSITION", "SITTING", "STANDING_TRANSITION", "DASHING", "IDLING", "CROAKING", "LONG_JUMPING", "USING_TONGUE", "SWIMMING", "IDLING_IN_WATER", "BABY_GROWTH", "SCENTING", "SNIFFING", "SEARCHING", "DIGGING", "RISING", "FEELING_HAPPY", "EMERGING", "ROARING", "ATTACKING", "CHARGING_SONIC_BOOM"] {
                if let Some(anim) = vanim::anim(class, field) {
                    names.push((anim, field));
                }
            }
            assert!(!names.is_empty(), "no animations found for {class}");
            for (anim, field) in names {
                for (bone, _) in &anim.bones {
                    // Vanilla animation data may reference optional bones the model lacks
                    // (ModelPart lookup returns Optional.empty() and skips them).
                    if class == "WardenAnimations" && (bone == "left_ear" || bone == "right_ear") {
                        continue;
                    }
                    assert!(model.find_by_name(bone).is_some(), "{class}.{field}: bone {bone} missing from {layer}");
                }
            }
        }
    }
}
