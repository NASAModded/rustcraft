//! Vanilla keyframe animations (the `net.minecraft.client.render.entity.animation.*Animations`
//! data of 1.21.1): parser for `vanilla_anims.bin` and the `AnimationHelper.animate` evaluator.
//!
//! Each animation is a list of per-bone transformations (rotate / translate / scale) with timed
//! keyframes interpolated linearly or with Catmull-Rom splines. Rotations are in radians,
//! translations in model pixels and scales as (value - 1), all additive on top of the model's
//! reset rest pose - exactly like vanilla's `ModelPart.translate/rotate/scale`.

use crate::render::vmodel::VPose;
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug)]
pub struct KfKey {
    pub t: f32,
    pub v: [f32; 3],
    pub cubic: bool,
}

#[derive(Clone, Debug)]
pub struct KfTrans {
    /// 0 = rotate, 1 = translate, 2 = scale.
    pub target: u8,
    pub keys: Vec<KfKey>,
}

#[derive(Debug)]
pub struct KfAnim {
    pub name: String,
    pub len: f32,
    pub looping: bool,
    pub bones: Vec<(String, Vec<KfTrans>)>,
}

const DATA: &[u8] = include_bytes!("vanilla_anims.bin");

struct Cur<'a> {
    b: &'a [u8],
    p: usize,
}
impl<'a> Cur<'a> {
    fn u8(&mut self) -> u8 {
        let v = self.b[self.p];
        self.p += 1;
        v
    }
    fn u16(&mut self) -> u16 {
        let v = u16::from_le_bytes([self.b[self.p], self.b[self.p + 1]]);
        self.p += 2;
        v
    }
    fn f32(&mut self) -> f32 {
        let v = f32::from_le_bytes([self.b[self.p], self.b[self.p + 1], self.b[self.p + 2], self.b[self.p + 3]]);
        self.p += 4;
        v
    }
    fn str(&mut self) -> String {
        let n = self.u16() as usize;
        let s = String::from_utf8_lossy(&self.b[self.p..self.p + n]).into_owned();
        self.p += n;
        s
    }
}

fn parse_all() -> HashMap<String, Vec<KfAnim>> {
    let mut out: HashMap<String, Vec<KfAnim>> = HashMap::new();
    if DATA.len() < 6 || &DATA[0..4] != b"FVA1" {
        return out;
    }
    let mut c = Cur { b: DATA, p: 4 };
    let models = c.u16() as usize;
    for _ in 0..models {
        let mname = c.str();
        let nanim = c.u16() as usize;
        let mut anims = Vec::with_capacity(nanim);
        for _ in 0..nanim {
            let name = c.str();
            let len = c.f32();
            let looping = c.u8() != 0;
            let nb = c.u16() as usize;
            let mut bones = Vec::with_capacity(nb);
            for _ in 0..nb {
                let bname = c.str();
                let nt = c.u16() as usize;
                let mut trans = Vec::with_capacity(nt);
                for _ in 0..nt {
                    let target = c.u8();
                    let nk = c.u16() as usize;
                    let mut keys = Vec::with_capacity(nk);
                    for _ in 0..nk {
                        let t = c.f32();
                        let x = c.f32();
                        let y = c.f32();
                        let z = c.f32();
                        let cubic = c.u8() != 0;
                        keys.push(KfKey { t, v: [x, y, z], cubic });
                    }
                    trans.push(KfTrans { target, keys });
                }
                bones.push((bname, trans));
            }
            anims.push(KfAnim { name, len, looping, bones });
        }
        out.insert(mname, anims);
    }
    out
}

fn store() -> &'static HashMap<String, Vec<KfAnim>> {
    static STORE: OnceLock<HashMap<String, Vec<KfAnim>>> = OnceLock::new();
    STORE.get_or_init(parse_all)
}

/// Looks up an animation by its holder class short name (`"WardenAnimations"`) and field name
/// (`"SNIFFING"`).
pub fn anim(model: &str, name: &str) -> Option<&'static KfAnim> {
    store().get(model)?.iter().find(|a| a.name == name)
}

fn catmull_rom(delta: f32, p0: f32, p1: f32, p2: f32, p3: f32) -> f32 {
    0.5 * (2.0 * p1 + (p2 - p0) * delta + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * delta * delta + (3.0 * p1 - p0 - 3.0 * p2 + p3) * delta * delta * delta)
}

/// Evaluates `anim` at `time_ms` (scaled by `scale`, like `AnimationHelper.animate`) and applies
/// the results additively to `pose`.
pub fn apply(pose: &mut VPose, anim: &KfAnim, time_ms: f32, scale: f32) {
    let mut f = time_ms / 1000.0;
    if anim.looping && anim.len > 1e-6 {
        f %= anim.len;
        if f < 0.0 {
            f += anim.len;
        }
    }
    for (bone, trans) in &anim.bones {
        let Some(idx) = pose.model.find_by_name(bone) else { continue };
        for tr in trans {
            let keys = &tr.keys;
            let n = keys.len();
            if n == 0 {
                continue;
            }
            // i = max(0, first keyframe with timestamp >= f minus 1); j = min(n-1, i+1)
            let mut first = n;
            for (k, key) in keys.iter().enumerate() {
                if f <= key.t {
                    first = k;
                    break;
                }
            }
            let i = first.saturating_sub(1);
            let j = (i + 1).min(n - 1);
            let h = f - keys[i].t;
            let k = if j != i {
                let d = keys[j].t - keys[i].t;
                if d.abs() > 1e-9 {
                    (h / d).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            } else {
                0.0
            };
            let val = if keys[j].cubic {
                let k0 = keys[i.saturating_sub(1)].v;
                let k1 = keys[i].v;
                let k2 = keys[j].v;
                let k3 = keys[(j + 1).min(n - 1)].v;
                [
                    catmull_rom(k, k0[0], k1[0], k2[0], k3[0]) * scale,
                    catmull_rom(k, k0[1], k1[1], k2[1], k3[1]) * scale,
                    catmull_rom(k, k0[2], k1[2], k2[2], k3[2]) * scale,
                ]
            } else {
                let a = keys[i].v;
                let b = keys[j].v;
                [(a[0] + (b[0] - a[0]) * k) * scale, (a[1] + (b[1] - a[1]) * k) * scale, (a[2] + (b[2] - a[2]) * k) * scale]
            };
            match tr.target {
                0 => {
                    pose.rot[idx][0] += val[0];
                    pose.rot[idx][1] += val[1];
                    pose.rot[idx][2] += val[2];
                }
                1 => {
                    pose.off[idx][0] += val[0];
                    pose.off[idx][1] += val[1];
                    pose.off[idx][2] += val[2];
                }
                _ => {
                    pose.scale[idx][0] += val[0];
                    pose.scale[idx][1] += val[1];
                    pose.scale[idx][2] += val[2];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animations_load() {
        assert!(anim("WardenAnimations", "SNIFFING").is_some());
        assert!(anim("BreezeAnimations", "SHOOTING").is_some());
        assert!(anim("BatAnimations", "FLYING").unwrap().looping);
        assert!(anim("Nope", "X").is_none());
    }

    #[test]
    fn evaluator_matches_reference_values() {
        use crate::render::vmodel::{model, VPose};
        // Camel WALKING (looping, cubic): root roll at 0.5 s and 1.4 s.
        let cm = model("camel#main").unwrap();
        let mut p = VPose::new(cm);
        let root = p.model.find_by_name("root").unwrap();
        apply(&mut p, anim("CamelAnimations", "WALKING").unwrap(), 500.0, 1.0);
        assert!((p.rot[root][2] - (-0.00545)).abs() < 1e-4, "camel root roll {}", p.rot[root][2]);
        let mut p = VPose::new(cm);
        apply(&mut p, anim("CamelAnimations", "WALKING").unwrap(), 1400.0, 1.0);
        assert!((p.rot[root][2] - 0.02897).abs() < 1e-4, "camel root roll 1.4s {}", p.rot[root][2]);
        // Breeze SHOOTING: head pitch/translate mid-animation, then final-frame hold.
        let bm = model("breeze#main").unwrap();
        let mut p = VPose::new(bm);
        let head = p.model.find_by_name("head").unwrap();
        apply(&mut p, anim("BreezeAnimations", "SHOOTING").unwrap(), 400.0, 1.0);
        assert!((p.rot[head][0] - (-0.21817)).abs() < 1e-4);
        assert!((p.off[head][2] - 0.55381).abs() < 1e-4, "head translate z {}", p.off[head][2]);
        let mut p = VPose::new(bm);
        apply(&mut p, anim("BreezeAnimations", "SHOOTING").unwrap(), 1400.0, 1.0);
        assert!(p.off[head][2].abs() < 1e-6 && p.rot[head][0].abs() < 1e-6);
        // Armadillo IDLE (cubic splines) at limbAngle 0.6, timeScale 16.5, distance scale 0.9.
        let am = model("armadillo#main").unwrap();
        let mut p = VPose::new(am);
        let lfl = p.model.find_by_name("left_front_leg").unwrap();
        let tail = p.model.find_by_name("tail").unwrap();
        apply(&mut p, anim("ArmadilloAnimations", "IDLE").unwrap(), 0.6 * 16.5 * 50.0, 0.9);
        assert!((p.off[lfl][2] - (-0.009)).abs() < 1e-3, "armadillo lfl z {}", p.off[lfl][2]);
        // The tail part has a non-zero rest pitch; keyframes add on top of the rest pose.
        let tail_delta = p.rot[tail][0] - p.model.parts[tail].rest[0];
        assert!((tail_delta - (-0.1426)).abs() < 1e-3, "armadillo tail delta {}", tail_delta);
    }
}
