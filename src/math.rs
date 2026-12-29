//! Small self-contained vector / matrix math (column-major, WGSL-compatible).

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

pub const fn v3(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3 { x, y, z }
}

impl Vec3 {
    pub fn splat(v: f32) -> Self {
        Self { x: v, y: v, z: v }
    }
    pub fn dot(self, o: Vec3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(self, o: Vec3) -> Vec3 {
        v3(self.y * o.z - self.z * o.y, self.z * o.x - self.x * o.z, self.x * o.y - self.y * o.x)
    }
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }
    pub fn normalized(self) -> Vec3 {
        let l = self.length();
        if l > 1e-8 {
            self * (1.0 / l)
        } else {
            v3(0.0, 0.0, 0.0)
        }
    }
    pub fn lerp(self, o: Vec3, t: f32) -> Vec3 {
        self + (o - self) * t
    }
    pub fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }
    pub fn from_array(a: [f32; 3]) -> Self {
        v3(a[0], a[1], a[2])
    }
}

impl std::ops::Add for Vec3 {
    type Output = Vec3;
    fn add(self, o: Vec3) -> Vec3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl std::ops::Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, o: Vec3) -> Vec3 {
        v3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl std::ops::Mul<f32> for Vec3 {
    type Output = Vec3;
    fn mul(self, s: f32) -> Vec3 {
        v3(self.x * s, self.y * s, self.z * s)
    }
}
impl std::ops::MulAssign<f32> for Vec3 {
    fn mul_assign(&mut self, s: f32) {
        *self = *self * s;
    }
}
impl std::ops::AddAssign for Vec3 {
    fn add_assign(&mut self, o: Vec3) {
        *self = *self + o;
    }
}
impl std::ops::SubAssign for Vec3 {
    fn sub_assign(&mut self, o: Vec3) {
        *self = *self - o;
    }
}
impl std::ops::Neg for Vec3 {
    type Output = Vec3;
    fn neg(self) -> Vec3 {
        v3(-self.x, -self.y, -self.z)
    }
}

/// Column-major 4x4 matrix: cols[c][r].
#[derive(Debug, Clone, Copy)]
pub struct Mat4 {
    pub cols: [[f32; 4]; 4],
}

impl Mat4 {
    pub fn identity() -> Self {
        Self {
            cols: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }
    pub fn perspective(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> Self {
        let f = 1.0 / (fov_y_rad * 0.5).tan();
        Self {
            cols: [
                [f / aspect, 0.0, 0.0, 0.0],
                [0.0, f, 0.0, 0.0],
                [0.0, 0.0, far / (near - far), -1.0],
                [0.0, 0.0, (far * near) / (near - far), 0.0],
            ],
        }
    }
    /// Right-handed orthographic projection with WebGPU depth range [0, 1].
    #[allow(clippy::too_many_arguments)]
    pub fn ortho(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Self {
        Self {
            cols: [
                [2.0 / (right - left), 0.0, 0.0, 0.0],
                [0.0, 2.0 / (top - bottom), 0.0, 0.0],
                [0.0, 0.0, 1.0 / (near - far), 0.0],
                [
                    -(right + left) / (right - left),
                    -(top + bottom) / (top - bottom),
                    near / (near - far),
                    1.0,
                ],
            ],
        }
    }
    pub fn look_at(eye: Vec3, target: Vec3, up: Vec3) -> Self {
        let f = (target - eye).normalized();
        let s = f.cross(up).normalized();
        let u = s.cross(f);
        Self {
            cols: [
                [s.x, u.x, -f.x, 0.0],
                [s.y, u.y, -f.y, 0.0],
                [s.z, u.z, -f.z, 0.0],
                [-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0],
            ],
        }
    }
    pub fn mul(self, o: Mat4) -> Mat4 {
        let mut out = [[0.0f32; 4]; 4];
        for c in 0..4 {
            for r in 0..4 {
                out[c][r] = self.cols[0][r] * o.cols[c][0]
                    + self.cols[1][r] * o.cols[c][1]
                    + self.cols[2][r] * o.cols[c][2]
                    + self.cols[3][r] * o.cols[c][3];
            }
        }
        Mat4 { cols: out }
    }
    pub fn mul_vec4(self, v: [f32; 4]) -> [f32; 4] {
        let mut out = [0.0f32; 4];
        for r in 0..4 {
            out[r] = self.cols[0][r] * v[0] + self.cols[1][r] * v[1] + self.cols[2][r] * v[2] + self.cols[3][r] * v[3];
        }
        out
    }
    /// Returns NDC coordinates (x,y in -1..1, z in 0..1) and w.
    pub fn project(self, p: Vec3) -> ([f32; 3], f32) {
        let c = self.mul_vec4([p.x, p.y, p.z, 1.0]);
        if c[3].abs() < 1e-6 {
            return ([0.0, 0.0, 0.0], c[3]);
        }
        ([c[0] / c[3], c[1] / c[3], c[2] / c[3]], c[3])
    }
    pub fn to_cols_array(self) -> [[f32; 4]; 4] {
        self.cols
    }
}

/// Extracts 6 frustum planes (inward normals) from a column-major view-projection matrix.
/// Plane equation: nx*x + ny*y + nz*z + d >= 0 inside.
pub fn frustum_planes(vp: &Mat4) -> [[f32; 4]; 6] {
    let row = |r: usize| [vp.cols[0][r], vp.cols[1][r], vp.cols[2][r], vp.cols[3][r]];
    let r0 = row(0);
    let r1 = row(1);
    let r2 = row(2);
    let r3 = row(3);
    let add = |a: [f32; 4], b: [f32; 4], s: f32| [a[0] + b[0] * s, a[1] + b[1] * s, a[2] + b[2] * s, a[3] + b[3] * s];
    [
        add(r3, r0, 1.0),  // left
        add(r3, r0, -1.0), // right
        add(r3, r1, 1.0),  // bottom
        add(r3, r1, -1.0), // top
        r2,                // near (z >= 0)
        add(r3, r2, -1.0), // far
    ]
}

pub fn aabb_in_frustum(planes: &[[f32; 4]; 6], min: Vec3, max: Vec3) -> bool {
    for p in planes {
        let x = if p[0] >= 0.0 { max.x } else { min.x };
        let y = if p[1] >= 0.0 { max.y } else { min.y };
        let z = if p[2] >= 0.0 { max.z } else { min.z };
        if p[0] * x + p[1] * y + p[2] * z + p[3] < 0.0 {
            return false;
        }
    }
    true
}

/// Camera basis derived from yaw/pitch (degrees). Yaw 0 looks toward -Z, positive yaw turns right (+X).
pub fn camera_basis(yaw_deg: f32, pitch_deg: f32) -> (Vec3, Vec3, Vec3) {
    let yaw = yaw_deg.to_radians();
    let pitch = pitch_deg.to_radians();
    let fwd = v3(yaw.sin() * pitch.cos(), -pitch.sin(), -yaw.cos() * pitch.cos()).normalized();
    let right = fwd.cross(v3(0.0, 1.0, 0.0)).normalized();
    let up = right.cross(fwd).normalized();
    (fwd, right, up)
}
