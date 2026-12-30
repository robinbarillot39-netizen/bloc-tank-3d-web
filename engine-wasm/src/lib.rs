#![allow(static_mut_refs)]

use std::alloc::{alloc, dealloc, Layout};

// ============================================================================
// BLOC TANK 3D — RUST / WEBASSEMBLY ACCELERATION ENGINE
// Accelerates:
//   1. Procedural rolling-hills terrain heightfield + smooth normal mesh build
//   2. 34,000-tuft grass & wildflower culling directly into WebGL instance floats
//   3. Tank-to-building/obstacle AABB collision resolution & ray-marching LOS
// ============================================================================

static mut TERRAIN_H: Vec<f32> = Vec::new();
static mut TERRAIN_VERTS: Vec<f32> = Vec::new();
static mut TERRAIN_IDX: Vec<u16> = Vec::new();
static mut T_NX: u32 = 0;
static mut T_NZ: u32 = 0;
static mut T_X0: f32 = 0.0;
static mut T_Z0: f32 = 0.0;
static mut T_SX: f32 = 1.0;
static mut T_SZ: f32 = 1.0;

// Packed grass tufts: 12 f32 each: [x, y, z, sx, sy, rot, cr, cg, cb, fr, fg, fb] (fr < 0 => no flower)
static mut GRASS_DATA: Vec<f32> = Vec::new();
static mut GRASS_OUT: Vec<f32> = Vec::new();
static mut FLOWER_OUT: Vec<f32> = Vec::new();
static mut LAST_FLOWER_COUNT: u32 = 0;

// Colliders: obs [x, z, alive] (3 f32), bld [x, z, hw, hd, alive] (5 f32)
static mut OBS_DATA: Vec<f32> = Vec::new();
static mut BLD_DATA: Vec<f32> = Vec::new();
static mut RESOLVE_OUT_X: f32 = 0.0;
static mut RESOLVE_OUT_Z: f32 = 0.0;

#[no_mangle]
pub extern "C" fn alloc_f32(len: usize) -> *mut f32 {
    if len == 0 {
        return std::ptr::null_mut();
    }
    let layout = Layout::array::<f32>(len).unwrap();
    unsafe { alloc(layout) as *mut f32 }
}

#[no_mangle]
pub extern "C" fn free_f32(ptr: *mut f32, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    let layout = Layout::array::<f32>(len).unwrap();
    unsafe { dealloc(ptr as *mut u8, layout) };
}

#[inline(always)]
fn sstep(a: f32, b: f32, v: f32) -> f32 {
    let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline(always)]
fn pond_flat_d(x: f32, z: f32, cx: f32, cz: f32, rx: f32, rz: f32) -> f32 {
    if (x - cx).abs() > rx * 3.0 + 30.0 || (z - cz).abs() > rz * 3.0 + 30.0 {
        return 99.0;
    }
    let dx = (x - cx) / rx;
    let dz = (z - cz) / rz;
    ((dx * dx + dz * dz).sqrt() - 1.0) * (rx * rz).sqrt()
}

struct Bump {
    x: f32,
    z: f32,
    h: f32,
    sx: f32,
    sz: f32,
    c: f32,
    sn: f32,
    reach: f32,
}

#[inline(always)]
fn hill_mask(
    x: f32,
    z: f32,
    is_conq: bool,
    half_w: f32,
    half_h: f32,
    ponds: &[f32], // 8 f32 per pond: [x, z, rx, rz, lx, lz, lrx, lrz] (lrx<=0 => no lobe)
    roads: &[f32], // 4 f32 per road: [cx, cz, hx, hz]
    flats: &[f32], // 3 f32 per flatSpot: [x, z, r]
) -> f32 {
    let ax = x.abs();
    let az = z.abs();
    let mut m = sstep(0.0, 28.0, half_w - ax).min(sstep(0.0, 28.0, half_h - az));
    if m <= 0.0 {
        return 0.0;
    }
    m = m.min(sstep(2.0, 28.0, ax.min(az) - 7.7));
    if is_conq {
        let cx = (ax - 170.0).max(0.0);
        let cz = (az - 134.0).max(0.0);
        m = m.min(sstep(2.0, 36.0, (cx * cx + cz * cz).sqrt()));
    } else {
        m = m.min(sstep(2.0, 28.0, (x * x + z * z).sqrt() - 16.6));
        {
            let dx = ((ax - 92.0).abs() - 5.7).max(0.0);
            let dz = (az - 75.7).max(0.0);
            m = m.min(sstep(2.0, 28.0, (dx * dx + dz * dz).sqrt()));
        }
        {
            let dx = (ax - 97.7).max(0.0);
            let dz = ((az - 70.0).abs() - 5.7).max(0.0);
            m = m.min(sstep(2.0, 28.0, (dx * dx + dz * dz).sqrt()));
        }
        const JUNCTIONS: [(f32, f32); 8] = [
            (-92.0, -70.0), (92.0, -70.0), (-92.0, 70.0), (92.0, 70.0),
            (-92.0, 0.0), (92.0, 0.0), (0.0, -70.0), (0.0, 70.0),
        ];
        for &(jx, jz) in &JUNCTIONS {
            let dx = x - jx;
            let dz = z - jz;
            m = m.min(sstep(2.0, 28.0, (dx * dx + dz * dz).sqrt() - 7.9));
        }
    }
    if m <= 0.0 {
        return 0.0;
    }

    let mut i = 0;
    while i + 7 < ponds.len() {
        let mut d = pond_flat_d(x, z, ponds[i], ponds[i + 1], ponds[i + 2], ponds[i + 3]);
        if ponds[i + 6] > 0.0 {
            d = d.min(pond_flat_d(x, z, ponds[i + 4], ponds[i + 5], ponds[i + 6], ponds[i + 7]));
        }
        m = m.min(sstep(5.0, 46.0, d));
        if m <= 0.0 {
            return 0.0;
        }
        i += 8;
    }

    let mut r = 0;
    while r + 3 < roads.len() {
        let ex = (x - roads[r]).abs() - roads[r + 2] - 1.2;
        if ex <= 28.0 {
            let ez = (z - roads[r + 1]).abs() - roads[r + 3] - 1.2;
            if ez <= 28.0 {
                let cx = ex.max(0.0);
                let cz = ez.max(0.0);
                m = m.min(sstep(1.0, 28.0, (cx * cx + cz * cz).sqrt()));
                if m <= 0.0 {
                    return 0.0;
                }
            }
        }
        r += 4;
    }

    let mut f = 0;
    while f + 2 < flats.len() {
        let dx = x - flats[f];
        let lim = flats[f + 2] + 30.0;
        if dx <= lim && dx >= -lim {
            let dz = z - flats[f + 1];
            m = m.min(sstep(1.0, 30.0, (dx * dx + dz * dz).sqrt() - flats[f + 2]));
            if m <= 0.0 {
                return 0.0;
            }
        }
        f += 3;
    }
    m
}

#[no_mangle]
pub extern "C" fn terrain_build(
    is_conquest: u32,
    half_w: f32,
    half_h: f32,
    cell: f32,
    ponds_ptr: *const f32,
    ponds_len: usize,
    roads_ptr: *const f32,
    roads_len: usize,
    flats_ptr: *const f32,
    flats_len: usize,
) -> u32 {
    let is_conq = is_conquest != 0;
    let ponds = if ponds_ptr.is_null() || ponds_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ponds_ptr, ponds_len) }
    };
    let roads = if roads_ptr.is_null() || roads_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(roads_ptr, roads_len) }
    };
    let flats = if flats_ptr.is_null() || flats_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(flats_ptr, flats_len) }
    };

    let mut sd: u32 = if is_conq { 54321 } else { 90210 };
    let mut rnd = || -> f32 {
        sd = sd.wrapping_mul(1664525).wrapping_add(1013904223);
        (sd as f64 / 4294967296.0) as f32
    };

    let mut bumps = Vec::with_capacity(if is_conq { 512 } else { 350 });
    let mut add_bumps = |n: usize, h_min: f32, h_max: f32, s_min: f32, s_max: f32| {
        for _ in 0..n {
            let sg = s_min + rnd() * (s_max - s_min);
            let el = 0.7 + rnd() * 0.8;
            let a = rnd() * std::f32::consts::PI;
            let bsx = sg * el;
            let bsz = sg / el;
            let x = (rnd() * 2.0 - 1.0) * half_w;
            let z = (rnd() * 2.0 - 1.0) * half_h;
            let h = h_min + rnd() * (h_max - h_min);
            bumps.push(Bump {
                x,
                z,
                h,
                sx: bsx,
                sz: bsz,
                c: a.cos(),
                sn: a.sin(),
                reach: 3.2 * bsx.max(bsz),
            });
        }
    };

    if is_conq {
        add_bumps(42, 4.8, 9.5, 34.0, 60.0);
        add_bumps(140, 2.0, 4.4, 14.0, 25.0);
        add_bumps(320, 0.5, 1.6, 5.0, 10.0);
    } else {
        add_bumps(26, 4.5, 9.0, 30.0, 52.0);
        add_bumps(90, 1.8, 4.2, 11.0, 22.0);
        add_bumps(220, 0.5, 1.5, 4.0, 8.5);
    }

    let w = half_w * 2.0 + 4.0;
    let d = half_h * 2.0 + 4.0;
    let nx = (w / cell).ceil() as usize;
    let nz = (d / cell).ceil() as usize;
    let gsx = w / nx as f32;
    let gsz = d / nz as f32;
    let x0 = -w * 0.5;
    let z0 = -d * 0.5;
    let cols = nx + 1;
    let rows = nz + 1;

    let mut h = vec![0.0f32; cols * rows];
    for j in 0..rows {
        let z = z0 + j as f32 * gsz;
        let row_off = j * cols;
        for i in 0..cols {
            let x = x0 + i as f32 * gsx;
            let m = hill_mask(x, z, is_conq, half_w, half_h, ponds, roads, flats);
            if m <= 0.0 {
                continue;
            }
            let mut v = 0.0f32;
            for b in &bumps {
                let dx = x - b.x;
                if dx > b.reach || dx < -b.reach {
                    continue;
                }
                let dz = z - b.z;
                if dz > b.reach || dz < -b.reach {
                    continue;
                }
                let u = (dx * b.c + dz * b.sn) / b.sx;
                let ww = (-dx * b.sn + dz * b.c) / b.sz;
                let q = u * u + ww * ww;
                if q > 10.0 {
                    continue;
                }
                v += b.h * (-0.5 * q).exp();
            }
            let und = 0.5 * (x * 0.019 + 1.3).sin() * (z * 0.016 + 0.4).cos()
                + 0.3 * (x * 0.041 + z * 0.033 + 2.0).sin()
                + 0.2 * (x * 0.07 - z * 0.06).cos();
            v += 0.55 * (und + 1.0);
            h[row_off + i] = v * m;
        }
    }

    let mut verts = Vec::with_capacity(cols * rows * 8);
    let inv_nx = 1.0 / nx as f32;
    let inv_nz = 1.0 / nz as f32;
    for j in 0..rows {
        let j0 = j.saturating_sub(1);
        let j1 = (j + 1).min(nz);
        let dz_span = (j1 - j0) as f32 * gsz;
        let z = z0 + j as f32 * gsz;
        for i in 0..cols {
            let i0 = i.saturating_sub(1);
            let i1 = (i + 1).min(nx);
            let dx_span = (i1 - i0) as f32 * gsx;
            let gxn = (h[j * cols + i0] - h[j * cols + i1]) / dx_span;
            let gzn = (h[j0 * cols + i] - h[j1 * cols + i]) / dz_span;
            let inv_nl = 1.0 / (gxn * gxn + 1.0 + gzn * gzn).sqrt();
            verts.push(x0 + i as f32 * gsx);
            verts.push(h[j * cols + i]);
            verts.push(z);
            verts.push(gxn * inv_nl);
            verts.push(inv_nl);
            verts.push(gzn * inv_nl);
            verts.push(i as f32 * inv_nx);
            verts.push(j as f32 * inv_nz);
        }
    }

    let mut idx = Vec::with_capacity(nx * nz * 6);
    for j in 0..nz {
        for i in 0..nx {
            let a = (j * cols + i) as u16;
            let b = a + 1;
            let c = a + cols as u16;
            let dd = c + 1;
            idx.push(a);
            idx.push(c);
            idx.push(b);
            idx.push(b);
            idx.push(c);
            idx.push(dd);
        }
    }

    unsafe {
        TERRAIN_H = h;
        TERRAIN_VERTS = verts;
        TERRAIN_IDX = idx;
        T_NX = nx as u32;
        T_NZ = nz as u32;
        T_X0 = x0;
        T_Z0 = z0;
        T_SX = gsx;
        T_SZ = gsz;
    }
    1
}

#[no_mangle]
pub extern "C" fn terrain_set_active(
    h_ptr: *const f32,
    h_len: usize,
    nx: u32,
    nz: u32,
    x0: f32,
    z0: f32,
    sx: f32,
    sz: f32,
) {
    unsafe {
        if !h_ptr.is_null() && h_len > 0 {
            let slice = std::slice::from_raw_parts(h_ptr, h_len);
            TERRAIN_H.clear();
            TERRAIN_H.extend_from_slice(slice);
        }
        T_NX = nx;
        T_NZ = nz;
        T_X0 = x0;
        T_Z0 = z0;
        T_SX = sx;
        T_SZ = sz;
    }
}

#[no_mangle]
pub extern "C" fn terrain_get_nx() -> u32 { unsafe { T_NX } }
#[no_mangle]
pub extern "C" fn terrain_get_nz() -> u32 { unsafe { T_NZ } }
#[no_mangle]
pub extern "C" fn terrain_get_x0() -> f32 { unsafe { T_X0 } }
#[no_mangle]
pub extern "C" fn terrain_get_z0() -> f32 { unsafe { T_Z0 } }
#[no_mangle]
pub extern "C" fn terrain_get_sx() -> f32 { unsafe { T_SX } }
#[no_mangle]
pub extern "C" fn terrain_get_sz() -> f32 { unsafe { T_SZ } }
#[no_mangle]
pub extern "C" fn terrain_h_ptr() -> *const f32 { unsafe { TERRAIN_H.as_ptr() } }
#[no_mangle]
pub extern "C" fn terrain_h_len() -> usize { unsafe { TERRAIN_H.len() } }
#[no_mangle]
pub extern "C" fn terrain_verts_ptr() -> *const f32 { unsafe { TERRAIN_VERTS.as_ptr() } }
#[no_mangle]
pub extern "C" fn terrain_verts_len() -> usize { unsafe { TERRAIN_VERTS.len() } }
#[no_mangle]
pub extern "C" fn terrain_idx_ptr() -> *const u16 { unsafe { TERRAIN_IDX.as_ptr() } }
#[no_mangle]
pub extern "C" fn terrain_idx_len() -> usize { unsafe { TERRAIN_IDX.len() } }

#[inline(always)]
fn sample_terrain_h(x: f32, z: f32) -> f32 {
    unsafe {
        if TERRAIN_H.is_empty() || T_NX == 0 || T_NZ == 0 {
            return 0.0;
        }
        let fx = ((x - T_X0) / T_SX).clamp(0.0, T_NX as f32 - 1e-4);
        let fz = ((z - T_Z0) / T_SZ).clamp(0.0, T_NZ as f32 - 1e-4);
        let i = fx as usize;
        let j = fz as usize;
        let tx = fx - i as f32;
        let tz = fz - j as f32;
        let cols = T_NX as usize + 1;
        let base = j * cols + i;
        let h00 = *TERRAIN_H.get_unchecked(base);
        let h10 = *TERRAIN_H.get_unchecked(base + 1);
        let h01 = *TERRAIN_H.get_unchecked(base + cols);
        let h11 = *TERRAIN_H.get_unchecked(base + cols + 1);
        if tx + tz <= 1.0 {
            h00 + tx * (h10 - h00) + tz * (h01 - h00)
        } else {
            h11 + (1.0 - tx) * (h01 - h11) + (1.0 - tz) * (h10 - h11)
        }
    }
}

#[no_mangle]
pub extern "C" fn terrain_h(x: f32, z: f32) -> f32 {
    sample_terrain_h(x, z)
}

// ============================================================================
// GRASS & WILDFLOWER ZERO-GC CULLING ENGINE (writes 16-f32 WebGL instances!)
// ============================================================================

#[no_mangle]
pub extern "C" fn grass_load(ptr: *const f32, count: usize) {
    unsafe {
        GRASS_DATA.clear();
        if ptr.is_null() || count == 0 {
            return;
        }
        let src = std::slice::from_raw_parts(ptr, count * 12);
        GRASS_DATA.extend_from_slice(src);
        // Precompute exact terrain ground height y for every tuft once!
        for i in 0..count {
            let o = i * 12;
            let gx = GRASS_DATA[o];
            let gz = GRASS_DATA[o + 2];
            GRASS_DATA[o + 1] = sample_terrain_h(gx, gz);
        }
    }
}

#[no_mangle]
pub extern "C" fn grass_cull_emit(
    cam_x: f32,
    cam_z: f32,
    range: f32,
    grass_mult: f32,
    flower_em: f32,
    grass_cap: usize,
    flower_cap: usize,
) -> u32 {
    let range2 = range * range;
    let fade_start = range * 0.76;
    let inv_fade_span = 1.0 / (range - fade_start).max(1e-4);
    let mut g_count: usize = 0;
    let mut f_count: usize = 0;

    unsafe {
        if GRASS_OUT.len() < grass_cap * 16 {
            GRASS_OUT.resize(grass_cap * 16, 0.0);
        }
        if FLOWER_OUT.len() < flower_cap * 16 {
            FLOWER_OUT.resize(flower_cap * 16, 0.0);
        }
        let n = GRASS_DATA.len() / 12;
        for i in 0..n {
            if g_count >= grass_cap {
                break;
            }
            let o = i * 12;
            let gx = *GRASS_DATA.get_unchecked(o);
            let dx = gx - cam_x;
            if dx > range || dx < -range {
                continue;
            }
            let gz = *GRASS_DATA.get_unchecked(o + 2);
            let dz = gz - cam_z;
            if dz > range || dz < -range {
                continue;
            }
            let d2 = dx * dx + dz * dz;
            if d2 > range2 {
                continue;
            }
            let d = d2.sqrt();
            let fade = if d > fade_start {
                1.0 - (d - fade_start) * inv_fade_span
            } else {
                1.0
            };
            if fade <= 0.05 {
                continue;
            }

            let gy = *GRASS_DATA.get_unchecked(o + 1);
            let sx = *GRASS_DATA.get_unchecked(o + 3);
            let sy = *GRASS_DATA.get_unchecked(o + 4);
            let rot = *GRASS_DATA.get_unchecked(o + 5);
            let cr = *GRASS_DATA.get_unchecked(o + 6) * grass_mult;
            let cg = *GRASS_DATA.get_unchecked(o + 7) * grass_mult;
            let cb = *GRASS_DATA.get_unchecked(o + 8) * grass_mult;

            let go = g_count * 16;
            let out = GRASS_OUT.as_mut_ptr().add(go);
            *out.add(0) = gx;
            *out.add(1) = gy;
            *out.add(2) = gz;
            *out.add(3) = sx * fade;
            *out.add(4) = sy * fade;
            *out.add(5) = sx * fade;
            *out.add(6) = 0.0;
            *out.add(7) = rot;
            *out.add(8) = 0.0;
            *out.add(9) = cr;
            *out.add(10) = cg;
            *out.add(11) = cb;
            *out.add(12) = 0.0;
            *out.add(13) = 0.74;
            *out.add(14) = 0.0;
            *out.add(15) = 7.0;
            g_count += 1;

            let fr = *GRASS_DATA.get_unchecked(o + 9);
            if fr >= 0.0 && d < 52.0 && f_count < flower_cap {
                let fo = f_count * 16;
                let fout = FLOWER_OUT.as_mut_ptr().add(fo);
                *fout.add(0) = gx;
                *fout.add(1) = gy + sy * 0.85 * fade;
                *fout.add(2) = gz;
                *fout.add(3) = 0.22 * fade;
                *fout.add(4) = 0.16 * fade;
                *fout.add(5) = 0.22 * fade;
                *fout.add(6) = 0.0;
                *fout.add(7) = 0.0;
                *fout.add(8) = 0.0;
                *fout.add(9) = fr;
                *fout.add(10) = *GRASS_DATA.get_unchecked(o + 10);
                *fout.add(11) = *GRASS_DATA.get_unchecked(o + 11);
                *fout.add(12) = flower_em;
                *fout.add(13) = 0.55;
                *fout.add(14) = 0.0;
                *fout.add(15) = 2.0;
                f_count += 1;
            }
        }
        LAST_FLOWER_COUNT = f_count as u32;
    }
    g_count as u32
}

#[no_mangle]
pub extern "C" fn grass_out_ptr() -> *const f32 { unsafe { GRASS_OUT.as_ptr() } }
#[no_mangle]
pub extern "C" fn flower_out_ptr() -> *const f32 { unsafe { FLOWER_OUT.as_ptr() } }
#[no_mangle]
pub extern "C" fn flower_out_count() -> u32 { unsafe { LAST_FLOWER_COUNT } }

// ============================================================================
// SPATIAL COLLISION & RAY-MARCHING LINE-OF-SIGHT ENGINE
// ============================================================================

#[no_mangle]
pub extern "C" fn colliders_load(
    obs_ptr: *const f32,
    obs_n: usize,
    bld_ptr: *const f32,
    bld_n: usize,
) {
    unsafe {
        OBS_DATA.clear();
        if !obs_ptr.is_null() && obs_n > 0 {
            OBS_DATA.extend_from_slice(std::slice::from_raw_parts(obs_ptr, obs_n * 3));
        }
        BLD_DATA.clear();
        if !bld_ptr.is_null() && bld_n > 0 {
            BLD_DATA.extend_from_slice(std::slice::from_raw_parts(bld_ptr, bld_n * 5));
        }
    }
}

#[no_mangle]
pub extern "C" fn collider_set_obs_alive(idx: usize, alive: u32) {
    unsafe {
        let o = idx * 3 + 2;
        if o < OBS_DATA.len() {
            OBS_DATA[o] = if alive != 0 { 1.0 } else { 0.0 };
        }
    }
}

#[no_mangle]
pub extern "C" fn collider_set_bld_alive(idx: usize, alive: u32) {
    unsafe {
        let o = idx * 5 + 4;
        if o < BLD_DATA.len() {
            BLD_DATA[o] = if alive != 0 { 1.0 } else { 0.0 };
        }
    }
}

#[no_mangle]
pub extern "C" fn resolve_tank(
    mut x: f32,
    mut z: f32,
    r: f32,
    half_w: f32,
    half_h: f32,
) {
    let lim_x = half_w - r - 1.5;
    let lim_z = half_h - r - 1.5;
    x = x.clamp(-lim_x, lim_x);
    z = z.clamp(-lim_z, lim_z);
    let r2 = r * r;

    unsafe {
        let bn = BLD_DATA.len() / 5;
        for i in 0..bn {
            let o = i * 5;
            if *BLD_DATA.get_unchecked(o + 4) <= 0.0 {
                continue;
            }
            let bx = *BLD_DATA.get_unchecked(o);
            let hw = *BLD_DATA.get_unchecked(o + 2);
            if (x - bx).abs() > hw + r + 1.0 {
                continue;
            }
            let bz = *BLD_DATA.get_unchecked(o + 1);
            let hd = *BLD_DATA.get_unchecked(o + 3);
            if (z - bz).abs() > hd + r + 1.0 {
                continue;
            }
            let cx = x.clamp(bx - hw, bx + hw);
            let cz = z.clamp(bz - hd, bz + hd);
            let dx = x - cx;
            let dz = z - cz;
            let d2 = dx * dx + dz * dz;
            if d2 < r2 {
                let d = d2.sqrt().max(0.001);
                let push = r - d;
                x += (dx / d) * push;
                z += (dz / d) * push;
            }
        }

        let max_range = r + 1.0;
        let on = OBS_DATA.len() / 3;
        for i in 0..on {
            let o = i * 3;
            if *OBS_DATA.get_unchecked(o + 2) <= 0.0 {
                continue;
            }
            let ox = *OBS_DATA.get_unchecked(o);
            if (x - ox).abs() > max_range {
                continue;
            }
            let oz = *OBS_DATA.get_unchecked(o + 1);
            if (z - oz).abs() > max_range {
                continue;
            }
            let cx = x.clamp(ox - 0.5, ox + 0.5);
            let cz = z.clamp(oz - 0.5, oz + 0.5);
            let dx = x - cx;
            let dz = z - cz;
            let d2 = dx * dx + dz * dz;
            if d2 < r2 {
                let d = d2.sqrt().max(0.001);
                let push = r - d;
                x += (dx / d) * push;
                z += (dz / d) * push;
            }
        }

        RESOLVE_OUT_X = x;
        RESOLVE_OUT_Z = z;
    }
}

#[no_mangle]
pub extern "C" fn resolve_out_x() -> f32 { unsafe { RESOLVE_OUT_X } }
#[no_mangle]
pub extern "C" fn resolve_out_z() -> f32 { unsafe { RESOLVE_OUT_Z } }

#[no_mangle]
pub extern "C" fn has_los(x1: f32, z1: f32, x2: f32, z2: f32) -> u32 {
    let dx = x2 - x1;
    let dz = z2 - z1;
    let dist = (dx * dx + dz * dz).sqrt();
    if dist > 60.0 {
        return 0;
    }
    let min_x = x1.min(x2) - 1.0;
    let max_x = x1.max(x2) + 1.0;
    let min_z = z1.min(z2) - 1.0;
    let max_z = z1.max(z2) + 1.0;
    let steps = (dist / 1.6).ceil() as usize;
    if steps <= 1 {
        return 1;
    }
    let inv_steps = 1.0 / steps as f32;

    unsafe {
        let bn = BLD_DATA.len() / 5;
        for b in 0..bn {
            let o = b * 5;
            if *BLD_DATA.get_unchecked(o + 4) <= 0.0 {
                continue;
            }
            let bx = *BLD_DATA.get_unchecked(o);
            let bz = *BLD_DATA.get_unchecked(o + 1);
            let hw = *BLD_DATA.get_unchecked(o + 2) + 0.4;
            let hd = *BLD_DATA.get_unchecked(o + 3) + 0.4;
            if bx + hw < min_x || bx - hw > max_x || bz + hd < min_z || bz - hd > max_z {
                continue;
            }
            for s in 1..steps {
                let t = s as f32 * inv_steps;
                if (x1 + dx * t - bx).abs() < hw && (z1 + dz * t - bz).abs() < hd {
                    return 0;
                }
            }
        }
        let on = OBS_DATA.len() / 3;
        for i in 0..on {
            let o = i * 3;
            if *OBS_DATA.get_unchecked(o + 2) <= 0.0 {
                continue;
            }
            let ox = *OBS_DATA.get_unchecked(o);
            if ox < min_x || ox > max_x {
                continue;
            }
            let oz = *OBS_DATA.get_unchecked(o + 1);
            if oz < min_z || oz > max_z {
                continue;
            }
            for s in 1..steps {
                let t = s as f32 * inv_steps;
                if (x1 + dx * t - ox).abs() < 0.65 && (z1 + dz * t - oz).abs() < 0.65 {
                    return 0;
                }
            }
        }
    }
    1
}
