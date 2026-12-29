//  v7.1 机动离线仿真 — 真实地图数据 + 多套 bot 逻辑对比
//  逻辑: 与 DLL 同一份源码 (include! bp_ort/src/bots/mv_core.rs)
//  地图: 真实 BSP 渲染几何 (tools 提取的 30u 网格: 墙/地面/天花板) + 真实路线 waypoints
//  口径: 只报可被实机日志证伪的数 (平均速度/完成率/蹲地帧/墙跑帧)

include!("../../../bp_ort/src/bots/mv_core.rs");

use std::collections::{HashMap, HashSet};

mod titan;
mod flow;

const DT: f32 = 1.0 / 60.0;
const CELL: f32 = 30.0;
const SIM_T: f32 = 15.0;
const WP_RADIUS: f32 = 130.0;
const TURN_RATE: f32 = 400.0; // deg/s 转向上限 (模拟人的视角速度)

struct Phys {
    sprint: f32, run: f32, crouch: f32,
    jump_vel: f32, gravity: f32,
    ground_accel: f32, friction: f32, stopspeed: f32,
    air_accel: f32, air_cap: f32,
    wallrun_cap: f32, wallrun_accel: f32, wallrun_max_v: f32, wallrun_accel_v: f32, wallrun_limit: f32,
    walljump_up: f32, walljump_out: f32,
    slide_decay: f32, slide_decel: f32,
}
impl Default for Phys {
    // 全部来自游戏文件: pilot_mp.set / pilot_base.set / client.dll convar (非估算)
    fn default() -> Self {
        Phys {
            sprint: 260.0,             // pilot_mp.set stand.sprintspeed
            run: 173.5,                // pilot_mp.set stand.speed
            crouch: 80.0,              // pilot_mp.set crouch.speed
            jump_vel: 277.0,           // jumpheight 60 × gravity 640 反解 sqrt(2gh)
            gravity: 640.0,            // sv_gravity 800 × pilot_mp.set gravityscale 0.80
            ground_accel: 10.0,        // sv_accelerate (引擎内, 未内联字符串 → 取 Source 默认)
            friction: 4.0,             // sv_friction
            stopspeed: 100.0,          // sv_stopspeed
            air_accel: 580.0,          // client.dll airAcceleration
            air_cap: 420.0,            // grapple_airSpeedMax / wallrunMaxSpeedHorizontal
            wallrun_cap: 420.0,        // pilot_mp.set wallrunMaxSpeedHorizontal
            wallrun_accel: 1500.0,     // pilot_mp.set wallrunAccelerateHorizontal
            wallrun_max_v: 225.0,      // pilot_mp.set wallrunMaxSpeedVertical
            wallrun_accel_v: 360.0,    // pilot_mp.set wallrunAccelerateVertical
            wallrun_limit: 1.75,       // pilot_mp.set wallrun_timeLimit
            walljump_up: 230.0,        // pilot_mp.set wallrunJumpUpSpeed
            walljump_out: 205.0,       // pilot_mp.set wallrunJumpOutwardSpeed
            slide_decay: 0.7,          // pilot_base.set slidevelocitydecay
            slide_decel: 50.0,         // pilot_base.set slidedecel
        }
    }
}

struct Geom {
    walls: HashSet<(i32, i32)>,
    floor: HashMap<(i32, i32), f32>,
    floor_raw: HashMap<(i32, i32), f32>,
    ceil: HashMap<(i32, i32), f32>,
}
fn cell(x: f32, y: f32) -> (i32, i32) { ((x / CELL).floor() as i32, (y / CELL).floor() as i32) }

impl Geom {
    fn load(path: &str) -> Geom {
        let mut g = Geom { walls: HashSet::new(), floor: HashMap::new(), floor_raw: HashMap::new(), ceil: HashMap::new() };
        let txt = std::fs::read_to_string(path).unwrap_or_default();
        for ln in txt.lines() {
            let p: Vec<&str> = ln.split_whitespace().collect();
            if p.len() < 3 { continue; }
            let a: i32 = p[1].parse().unwrap_or(0);
            let b: i32 = p[2].parse().unwrap_or(0);
            match p[0] {
                "W" => { g.walls.insert((a, b)); }
                "F" if p.len() > 3 => { g.floor.insert((a, b), p[3].parse().unwrap_or(0.)); }
                "C" if p.len() > 3 => { g.ceil.insert((a, b), p[3].parse().unwrap_or(1e9)); }
                _ => {}
            }
        }
        g.floor_raw = g.floor.clone();
        // 墙格与地面格重叠时: 以地面为准 (墙线糊进地面格会把通道切成 X 线孤岛)
        let mixed: Vec<(i32, i32)> = g.walls.iter().filter(|c| g.floor.contains_key(c)).copied().collect();
        for c in mixed { g.walls.remove(&c); }
        // 闭运算填洞: 真实几何 30u 采样会有缝, A* 直接断
        for _ in 0..5 {
            let mut add: Vec<((i32, i32), f32)> = vec![];
            for (&(x, y), &z) in g.floor.iter() {
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        let k = (x + dx, y + dy);
                        if !g.floor.contains_key(&k) { add.push((k, z)); }
                    }
                }
            }
            for (k, z) in add { g.floor.entry(k).or_insert(z); }
        }
        g
    }
    /// 沿方向探墙: 10u 步进, 命中墙格返回距离
    fn probe(&self, x: f32, y: f32, d: [f32; 2], max_d: f32) -> f32 {
        let mut t = 10.0;
        while t <= max_d {
            let cx = x + d[0] * t;
            let cy = y + d[1] * t;
            let (ix, iy) = cell(cx, cy);
            if self.walls.contains(&(ix, iy)) { return t; }
            t += 10.0;
        }
        f32::MAX
    }
    fn floor_z(&self, x: f32, y: f32) -> Option<f32> {
        let (cx, cy) = cell(x, y);
        if let Some(z) = self.floor.get(&(cx, cy)) { return Some(*z); }
        // 精确格没有 → 看 8 邻域 (栅格小洞), 取最近邻的
        let mut best: Option<f32> = None;
        for d in [(1,0),(-1,0),(0,1),(0,-1),(1,1),(1,-1),(-1,1),(-1,-1)] {
            if let Some(z) = self.floor.get(&(cx + d.0, cy + d.1)) {
                best = Some(best.map_or(*z, |b: f32| if (*z - b).abs() < 1.0 { *z } else { b }));
            }
        }
        best
    }
    fn head_blocked(&self, x: f32, y: f32, z: f32) -> bool {
        let Some(fz) = self.floor.get(&cell(x, y)).copied() else { return false };
        match self.ceil.get(&cell(x, y)) {
            // 只认"真正的低顶": 距地面 40~130u, 且低于头顶 72u
            Some(c) => *c > fz + 40.0 && *c < fz + 130.0 && (z - fz) + 72.0 > *c,
            None => false,
        }
    }
}

/// A*: 地面格图, 8 邻接, 高差 <=45 可走
fn astar(g: &Geom, from: (i32, i32), to: (i32, i32)) -> Vec<(i32, i32)> {
    use std::collections::BinaryHeap;
    use std::cmp::Reverse;
    let h = |a: (i32, i32)| -> f32 { (((a.0 - to.0) as f32).powi(2) + ((a.1 - to.1) as f32).powi(2)).sqrt() };
    let mut open: BinaryHeap<Reverse<(i64, (i32, i32))>> = BinaryHeap::new();
    let mut came: HashMap<(i32, i32), (i32, i32)> = HashMap::new();
    let mut cost: HashMap<(i32, i32), f32> = HashMap::new();
    cost.insert(from, 0.0);
    open.push(Reverse(((h(from) * 10.0) as i64, from)));
    let mut best = (f32::MAX, to);
    let mut found = false;
    while let Some(Reverse((_, cur))) = open.pop() {
        if cur == to { found = true; break; }
        let cc = cost[&cur];
        if cc > best.0 { continue; }
        let fcur = g.floor.get(&cur).copied().unwrap_or(0.0);
        for d in [(1,0),(-1,0),(0,1),(0,-1),(1,1),(1,-1),(-1,1),(-1,-1)] {
            let nb = (cur.0 + d.0, cur.1 + d.1);
            let Some(fz) = g.floor.get(&nb) else { continue };
            // 真实可行动规则: 往上最多跳一个 jumpheight(60), 往下不限 (可以掉下去)
            if *fz > fcur + 60.0 { continue; }
            // 30u 栅格把斜墙画成整条 X 线, 但真实地图上有门 -> "有地面又有墙"的格子按 4 倍代价允许通过
            if g.walls.contains(&nb) && !g.floor.contains_key(&nb) { continue; }
            let mut step = if d.0 != 0 && d.1 != 0 { 1.414 } else { 1.0 };
            if g.walls.contains(&nb) { step *= 4.0; }
            let nc = cc + step;
            if cost.get(&nb).map(|c| nc < *c - 1e-6).unwrap_or(true) {
                cost.insert(nb, nc);
                came.insert(nb, cur);
                open.push(Reverse(((nc + h(nb)) as i64 * 10, nb)));
                if h(nb) < best.0 { best = (h(nb), nb); }
            }
        }
    }
    // 目标不可达时: 返回"离目标最近的已探索格"的路径 (尽力而为, 别让 bot 直线撞墙/掉坑)
    let mut path = vec![]; let mut cur = if found { to } else { best.1 };
    let mut guard = 0;
    while cur != from && guard < 4000 { path.push(cur); match came.get(&cur) { Some(p) => cur = *p, None => break } guard += 1; }
    path.reverse();
    path
}

/// 把 waypoint 吸附到最近的真实地面格 (原 waypoint 可能悬空/在台沿 → A* 无解)
fn snap_floor(g: &Geom, c: (i32, i32), maxr: i32) -> Option<(i32, i32)> {
    if g.floor.contains_key(&c) { return Some(c); }
    for r in 1..=maxr {
        let mut best: Option<((i32, i32), f32)> = None;
        for dx in -r..=r {
            for dy in -r..=r {
                if dx.abs() != r && dy.abs() != r { continue; }
                let k = (c.0 + dx, c.1 + dy);
                if g.floor.contains_key(&k) {
                    let d = ((dx * dx + dy * dy) as f32).sqrt();
                    if best.map_or(true, |(_, bd)| d < bd) { best = Some((k, d)); }
                }
            }
        }
        if let Some((k, _)) = best { return Some(k); }
    }
    None
}

struct Body { x: f32, y: f32, z: f32, vx: f32, vy: f32, vz: f32, yaw: f32, on_ground: bool, crouch: bool }
impl Body { fn speed(&self) -> f32 { (self.vx * self.vx + self.vy * self.vy).sqrt() } }

fn accelerate(vel: &mut [f32; 2], wish: [f32; 2], wishspeed: f32, accel: f32, dt: f32) {
    let cur = vel[0] * wish[0] + vel[1] * wish[1];
    let add = wishspeed - cur;
    if add <= 0.0 { return; }
    let a = (accel * wishspeed * dt).min(add);
    vel[0] += wish[0] * a; vel[1] += wish[1] * a;
}
fn friction(vel: &mut [f32; 2], f: f32, stopspeed: f32, dt: f32) {
    let s = (vel[0] * vel[0] + vel[1] * vel[1]).sqrt();
    if s < 0.01 { return; }
    let ctl = if s < stopspeed { stopspeed } else { s };
    let ns = (s - ctl * f * dt).max(0.0) / s;
    vel[0] *= ns; vel[1] *= ns;
}

fn frame(p: &Phys, g: &Geom, b: &mut Body, mv: &Out, wallrun: Option<[f32; 2]>, wall_t: f32) {
    let yr = b.yaw.to_radians();
    let (sy, cy) = yr.sin_cos();
    let wx = mv.move_x * cy + mv.move_y * sy;
    let wy = mv.move_x * sy - mv.move_y * cy;
    let wl = (wx * wx + wy * wy).sqrt();
    let wish = if wl > 1e-4 { [wx / wl, wy / wl] } else { [0.0, 0.0] };
    let mut vel = [b.vx, b.vy];
    b.crouch = mv.duck;

    if b.on_ground {
        // v7.7 Source 引擎特性: 下坡重力加速 (PM_WalkMove: 沿斜面把重力分量转成水平速度)
        //   —— 这是"利用引擎特性"提速的一条真实来源 (沙坡/屋顶坡/斜坡)
        let sp = (vel[0] * vel[0] + vel[1] * vel[1]).sqrt();
        if sp > 60.0 {
            let ux = vel[0] / sp; let uy = vel[1] / sp;
            let cur_fz = g.floor_z(b.x, b.y).unwrap_or(b.z);
            if let Some(ahead_fz) = g.floor_z(b.x + ux * 24.0, b.y + uy * 24.0) {
                let slope = (cur_fz - ahead_fz) / 24.0; // >0 = 下坡
                if slope.abs() > 0.02 && slope.abs() < 1.2 {
                    // 沿坡的重力分量 (Source: gravity * sin(theta) * cos(theta) 近似)
                    let acc = p.gravity * slope;
                    vel[0] += ux * acc * DT;
                    vel[1] += uy * acc * DT;
                }
            }
        }
        if b.crouch {
            // 滑铲: slidevelocitydecay 0.7/s + slidedecel 50 (pilot_base.set)
            let sp = (vel[0] * vel[0] + vel[1] * vel[1]).sqrt();
            if sp > 1.0 {
                let ns = (sp * (1.0 - p.slide_decay * DT) - p.slide_decel * DT).max(p.crouch * 0.0);
                vel[0] *= ns / sp; vel[1] *= ns / sp;
            }
            if mv.jump { b.vz = p.jump_vel; b.on_ground = false; }
        } else {
            friction(&mut vel, p.friction, p.stopspeed, DT);
            let ws = if mv.speed { p.sprint } else { p.run };
            accelerate(&mut vel, wish, ws, p.ground_accel, DT);
            if mv.jump { b.vz = p.jump_vel; b.on_ground = false; }
        }
    } else if let Some(normal) = wallrun {
        // 墙跑: 水平加速到 420 @1500, 竖直 225 @360, 时长上限 1.75s
        let dotn = wish[0] * normal[0] + wish[1] * normal[1];
        let mut tan = [wish[0] - normal[0] * dotn, wish[1] - normal[1] * dotn];
        let tl = (tan[0] * tan[0] + tan[1] * tan[1]).sqrt();
        if tl > 1e-4 {
            tan = [tan[0] / tl, tan[1] / tl];
            accelerate(&mut vel, tan, p.wallrun_cap, p.wallrun_accel, DT);
        }
        if wall_t < 0.35 {
            b.vz = (b.vz + p.wallrun_accel_v * DT).min(p.wallrun_max_v * 0.5);
        } else {
            b.vz -= p.gravity * DT * 0.35; // 贴墙后重力只吃一部分 (wallrun_gravityRampUpTime)
        }
        if wall_t > p.wallrun_limit { b.vz -= p.gravity * DT; }
    } else {
        // 空中: airAcceleration 580, 上限 420
        let sp = (vel[0] * vel[0] + vel[1] * vel[1]).sqrt();
        if sp < p.air_cap {
            accelerate(&mut vel, wish, p.air_cap, p.air_accel, DT);
        }
        b.vz -= p.gravity * DT;
    }
    b.vx = vel[0]; b.vy = vel[1];
    b.x += b.vx * DT; b.y += b.vy * DT; b.z += b.vz * DT;

    // 碰撞: 只挡「从非墙格走进墙格」; 已经在墙格里就放行 (否则一被判进墙格就永久卡死)
    {
        let cur_c = cell(b.x, b.y);
        let prev_c = cell(b.x - b.vx * DT, b.y - b.vy * DT);
        if g.walls.contains(&cur_c) && !g.walls.contains(&prev_c) {
            b.x -= b.vx * DT; b.y -= b.vy * DT;
            b.vx *= 0.2; b.vy *= 0.2;
        }
    }
    if let Some(fz) = g.floor_z(b.x, b.y) {
        if b.z <= fz { b.z = fz; b.vz = 0.0; b.on_ground = true; }
    }
    if b.on_ground {
        if let Some(fz) = g.floor_z(b.x, b.y) {
            if b.z > fz + 4.0 { b.on_ground = false; }
        }
    }
    b.yaw += mv.yaw_delta;
}

#[derive(Default)]
struct Agg { run: u32, done: u32, fell: u32, slow: u32, vsum: f32, vframes: u32, duck: u32, wr: u32, tsum: f32, frames: u32, vmax: f32 }

impl Agg {
    fn merge(&mut self, o: &Agg) {
        self.run += o.run; self.done += o.done; self.fell += o.fell; self.slow += o.slow;
        self.vsum += o.vsum; self.vframes += o.vframes; self.duck += o.duck; self.wr += o.wr;
        self.tsum += o.tsum; self.frames += o.frames; self.vmax = self.vmax.max(o.vmax);
    }
}

fn run_route(g: &Geom, p: &Phys, pol: &Policy, wps: &[[f32; 3]], agg: &mut Agg, trace: bool) {
    let mut b = Body { x: wps[0][0], y: wps[0][1], z: wps[0][2] + 1.0, vx: 0.0, vy: 0.0, vz: 0.0,
                       yaw: 0.0, on_ground: true, crouch: false };
    let mut st = State::default();
    let mut wp = 1usize;
    let mut path: Vec<(i32, i32)> = vec![];
    let mut node = 0usize;
    let mut repath_t = -1.0;
    let mut t = 0.0;
    let mut fell = false;
    let mut wall_t = 0.0f32;
    let mut stuck_frames = 0u32;
    let mut escape_until = -1.0f32;
    let mut escape_side = 1.0f32;
    let mut wr_stuck = 0u32;
    let mut hist: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let n = (SIM_T / DT) as u32;
    for k in 0..n {
        let now = k as f32 * DT;
        t = now;
        if wp >= wps.len() { break; }
        // 每 0.5s 或路径走完时重新 A* 到当前 waypoint
        if path.is_empty() || node >= path.len() || now - repath_t > 0.5 {
            repath_t = now;
            let raw_to = cell(wps[wp][0], wps[wp][1]);
            let to = match snap_floor(g, raw_to, 14) {
                Some(c) => c,
                // 14 格内没地面 → 全图找离 waypoint 最近的真实地面格 (否则 A* 目标不在图上 → 直接失败)
                None => g.floor.keys().min_by_key(|k| (k.0 - raw_to.0).abs() + (k.1 - raw_to.1).abs())
                          .copied().unwrap_or(raw_to),
            };
            path = astar(g, cell(b.x, b.y), to);
            if trace && k < 2 {
                // 连通性诊断: BFS 看起点能到多少格 (dz<=45)
                let sc0 = cell(b.x, b.y);
                let mut seen = std::collections::HashSet::new();
                let mut q = std::collections::VecDeque::new();
                seen.insert(sc0); q.push_back(sc0);
                while let Some(c) = q.pop_front() {
                    let fz0 = g.floor.get(&c).copied().unwrap_or(0.0);
                    for d in [(1,0),(-1,0),(0,1),(0,-1),(1,1),(1,-1),(-1,1),(-1,-1)] {
                        let nb = (c.0 + d.0, c.1 + d.1);
                        if seen.contains(&nb) || g.walls.contains(&nb) { continue; }
                        let Some(fz1) = g.floor.get(&nb) else { continue };
                        if *fz1 > fz0 + 60.0 { continue; }
                        seen.insert(nb); q.push_back(nb);
                    }
                }
                let comp = |m: &HashMap<(i32, i32), f32>| -> usize {
                    let mut seen2 = std::collections::HashSet::new();
                    let mut q2 = std::collections::VecDeque::new();
                    if !m.contains_key(&sc0) { return 0; }
                    seen2.insert(sc0); q2.push_back(sc0);
                    while let Some(c) = q2.pop_front() {
                        let z0 = m[&c];
                        for dz in [(1,0),(-1,0),(0,1),(0,-1),(1,1),(1,-1),(-1,1),(-1,-1)] {
                            let nb = (c.0 + dz.0, c.1 + dz.1);
                            if seen2.contains(&nb) { continue; }
                            let Some(z1) = m.get(&nb) else { continue };
                            if *z1 > z0 + 60.0 { continue; }
                            seen2.insert(nb); q2.push_back(nb);
                        }
                    }
                    seen2.len()
                };
                eprintln!("COMPONENT raw={} dilated={} (floor raw={} dilated={})",
                    comp(&g.floor_raw), comp(&g.floor), g.floor_raw.len(), g.floor.len());
                for dy in -18..=18 {
                    let mut row = String::new();
                    for dx in -25..=25 {
                        let c = (sc0.0 + dx, sc0.1 + dy);
                        let w = g.walls.contains(&c);
                        let f = g.floor.contains_key(&c);
                        row.push(match (w, f) { (true, true) => 'X', (true, false) => '#', (false, true) => '.', _ => ' ' });
                    }
                    eprintln!("MAP {:?}", row);
                }
                let sc = cell(b.x, b.y);
                eprintln!("ASTAR from {:?}(fz={:?}) to {:?}(fz={:?}) -> len={}", sc, g.floor.get(&sc), to, g.floor.get(&to), path.len());
            }
            node = 0;
            // 跳过已经走完/回头的路径点
            while node + 1 < path.len() {
                let p0 = (path[node].0 as f32 + 0.5) * CELL;
                let p1 = (path[node].1 as f32 + 0.5) * CELL;
                if (p0 - b.x).powi(2) + (p1 - b.y).powi(2) < 40.0 * 40.0 { node += 1; } else { break; }
            }
        }
        let (gx, gy) = if node < path.len() {
            ((path[node].0 as f32 + 0.5) * CELL, (path[node].1 as f32 + 0.5) * CELL)
        } else { (wps[wp][0], wps[wp][1]) };
        // 视角朝当前路径点转 (有角速度上限)
        let tx = gx - b.x; let ty = gy - b.y;
        let _ = (tx, ty);
        let want = ty.atan2(tx).to_degrees();
        let mut d = want - b.yaw;
        while d > 180.0 { d -= 360.0; }
        while d < -180.0 { d += 360.0; }
        b.yaw += d.clamp(-TURN_RATE * DT, TURN_RATE * DT);
        // 到达判定必须用**到 waypoint 本身**的距离 (之前误用了到路径点的距离 → waypoint 瞬间"到达", 完成率全是假的)
        let wdx = wps[wp][0] - b.x; let wdy = wps[wp][1] - b.y;
        let wdist = (wdx * wdx + wdy * wdy).sqrt();
        if wdist < WP_RADIUS { wp += 1; if wp >= wps.len() { break; } }
        if node < path.len() && (tx * tx + ty * ty).sqrt() < 30.0 { node += 1; }

        let yr = b.yaw.to_radians();
        let (sy, cy) = yr.sin_cos();
        let left = [-sy, cy]; let right = [sy, -cy];
        let wl = g.probe(b.x, b.y, left, 260.0);
        let wr = g.probe(b.x, b.y, right, 260.0);
        let inp = In { now, px: b.x, py: b.y, vx: b.vx, vy: b.vy, on_ground: b.on_ground,
            yaw_deg: b.yaw, goal_x: gx, goal_y: gy,
            wall_left: wl, wall_right: wr, head_blocked: g.head_blocked(b.x, b.y, b.z), ahead_blocked: false,
            no_jump: false, grapple_busy: false };
        let mut out = step(&mut st, &inp, pol);
        // (1) 前方 70u 没地面 → 不许往前冲 (之前直接跑出网格掉下去)
        {
            let fx = b.x + b.yaw.to_radians().cos() * 70.0;
            let fy = b.y + b.yaw.to_radians().sin() * 70.0;
            let cur_fz = g.floor_z(b.x, b.y).unwrap_or(b.z);
            let ahead_void = match g.floor_z(fx, fy) { None => true, Some(fz) => fz < cur_fz - 150.0 };
            if ahead_void && b.on_ground {
                out.move_x = 0.0;
                out.jump = false;
            }
        }
        // (1a) 地面台沿保护: 沿速度方向 90u 若落差 >250 (或没地面) → 停前推, 改沿等高线侧移找出路
        if b.on_ground && b.speed() > 60.0 {
            let sp = b.speed();
            let ux = b.vx / sp; let uy = b.vy / sp;
            let cur_fz = g.floor_z(b.x, b.y).unwrap_or(b.z);
            let drop = |x: f32, y: f32| -> f32 {
                match g.floor_z(x, y) { None => 999.0, Some(fz) => cur_fz - fz }
            };
            let ahead = drop(b.x + ux * 90.0, b.y + uy * 90.0);
            if ahead > 250.0 {
                // 试左右哪边有等高地面
                let (lx, ly) = (-uy, ux);
                let d_l = drop(b.x + lx * 90.0, b.y + ly * 90.0);
                let d_r = drop(b.x - lx * 90.0, b.y - ly * 90.0);
                let (px, py) = if d_l <= d_r { (lx, ly) } else { (-lx, -ly) };
                let yr = b.yaw.to_radians();
                let (sy, cy2) = yr.sin_cos();
                let mxl = px * cy2 + py * sy; let myl = px * sy - py * cy2;
                let ml = (mxl * mxl + myl * myl).sqrt().max(1.0);
                out.move_x = mxl / ml; out.move_y = myl / ml;
                out.jump = false;
            }
        }
        // (1b) 空中: 看落点 (0.25s / 0.5s 后) 有没有地面, 没有就空中刹车 + 不许再跳
        if !b.on_ground && b.speed() > 80.0 {
            let px1 = b.x + b.vx * 0.25; let py1 = b.y + b.vy * 0.25;
            let px2 = b.x + b.vx * 0.5; let py2 = b.y + b.vy * 0.5;
            if g.floor_z(px1, py1).is_none() && g.floor_z(px2, py2).is_none() {
                out.move_x = 0.0;
                out.move_y = 0.0;
                out.jump = false;
                // 往最近的地面格方向轻推
                if let Some(&(cx, cy)) = g.floor.keys().min_by_key(|k| {
                    ((k.0 as f32 * CELL + 15.0 - b.x).powi(2) + (k.1 as f32 * CELL + 15.0 - b.y).powi(2)) as i64
                }) {
                    let dx = cx as f32 * CELL + 15.0 - b.x;
                    let dy = cy as f32 * CELL + 15.0 - b.y;
                    let yr = b.yaw.to_radians();
                    let (sy, cy2) = yr.sin_cos();
                    let lx = dx * cy2 + dy * sy; let ly = dx * sy - dy * cy2;
                    let l = (lx * lx + ly * ly).sqrt().max(1.0);
                    out.move_x = lx / l; out.move_y = ly / l;
                }
            }
        }
        // 卡住脱困 (等价 DLL 的 corner escape): 连续 25 帧速度<50 且在地面 → 跳 + 侧移 0.35s
        if b.speed() < 50.0 && b.on_ground { stuck_frames += 1; } else { stuck_frames = 0; }
        if stuck_frames > 25 && now > escape_until {
            escape_until = now + 0.35;
            escape_side = -escape_side;
            stuck_frames = 0;
        }
        if out.state == ST_WALLRUN && b.speed() < 120.0 && b.on_ground == false {
            wr_stuck += 1;
            if wr_stuck > 36 {
                wr_stuck = 0;
                escape_until = now + 0.30;
                escape_side = -escape_side;
            }
        } else { wr_stuck = 0; }
        if now < escape_until {
            out.move_y = escape_side;
            out.jump = true;
            out.duck = false;
            out.move_x = 1.0;
        }

        let wr_flag = if !b.on_ground {
            if wl <= 64.0 { Some([-left[0], -left[1]]) }
            else if wr <= 64.0 { Some([-right[0], -right[1]]) }
            else { None }
        } else { None };
        if out.state == ST_WALLRUN { agg.wr += 1; }
        if out.duck && b.on_ground { agg.duck += 1; }
        if trace && k % 20 == 0 {
            eprintln!("t={:.2} x={:.0} y={:.0} z={:.0} spd={:.0} st={} gnd={} wall={:?} wp={} node={}/{} floor={:?}",
                now, b.x, b.y, b.z, b.speed(), out.state, b.on_ground as u8,
                wr_flag.is_some(), wp, node, path.len(), g.floor_z(b.x, b.y));
        }
        // 跑道横向纠偏: 偏出中线 50u 就拉回 (玩家会自己修正方向; 否则滑铲跳/侧移会横着飘出跑道)
        if wps.len() >= 2 {
            let (ax, ay) = (wps[0][0], wps[0][1]);
            let (bx, by) = (wps[wps.len() - 1][0], wps[wps.len() - 1][1]);
            let lx0 = bx - ax; let ly0 = by - ay;
            let ll = (lx0 * lx0 + ly0 * ly0).sqrt().max(1.0);
            let nx = -ly0 / ll; let ny = lx0 / ll;
            let err = (b.x - ax) * nx + (b.y - ay) * ny;
            if err.abs() > 60.0 {
                if err.abs() > 110.0 { out.move_x = out.move_x.min(0.3); }
                let sgn = -err.signum();
                let cxw = nx * sgn; let cyw = ny * sgn;
                let yr = b.yaw.to_radians();
                let (sy, cy2) = yr.sin_cos();
                let ml = (cxw * cy2 + cyw * sy, cxw * sy - cyw * cy2);
                out.move_y = ml.1.clamp(-1.0, 1.0) * 1.0;
            }
        }
        if wr_flag.is_some() { wall_t += DT; } else { wall_t = 0.0; }
        frame(p, g, &mut b, &out, wr_flag, wall_t);
        if std::env::var("MVSIM_FALL").is_ok() {
            hist.push_back(format!("t={:.2} pos=({:.0},{:.0},{:.0}) spd={:.0} st={} gnd={} floor={:?} mv=({:.2},{:.2}) jump={}",
                now, b.x, b.y, b.z, b.speed(), out.state, b.on_ground as u8, g.floor_z(b.x, b.y), out.move_x, out.move_y, out.jump as u8));
            if hist.len() > 12 { hist.pop_front(); }
        }
        if g.floor_z(b.x, b.y).is_none() && b.z < wps[0][2] - 300.0 {
            fell = true;
            if std::env::var("MVSIM_FALL").is_ok() {
                eprintln!("--- FALL in route (from {:?} to {:?}) ---", wps[0], wps[1]);
                for h in hist.iter() { eprintln!("{}", h); }
            }
            break;
        }
        agg.frames += 1;
        if now > 0.3 {
            agg.vsum += b.speed(); agg.vframes += 1; agg.vmax = agg.vmax.max(b.speed());
            if b.speed() < 60.0 { agg.slow += 1; }
        }
    }
    agg.run += 1;
    if wp >= wps.len() && !fell { agg.done += 1; agg.tsum += t; }
    if fell { agg.fell += 1; }
    let outcome = if fell { "fell" } else if wp >= wps.len() { "done" } else { "timeout" };
    if std::env::var("MVSIM_ROUTES").is_ok() {
        eprintln!("ROUTE {} route_wp={} last_wp={} t={:.1} avg={:.0} pos=({:.0},{:.0},{:.0}) goal=({:.0},{:.0})",
            outcome, wps.len(), wp, t,
            if agg.vframes > 0 { agg.vsum / agg.vframes as f32 } else { 0.0 }, b.x, b.y, b.z, wps[wp.min(wps.len()-1)][0], wps[wp.min(wps.len()-1)][1]);
    }
}

fn policy_list() -> Vec<(&'static str, Policy)> {
    let mut v: Vec<(&'static str, Policy)> = vec![
        ("BASE 只冲刺", Policy { use_wallrun: false, use_slidehop: false, air_strafe: false, ..Default::default() }),
    ];
    for &sg in &[250.0f32, 280.0, 320.0] {
        for &ck in &[0.10f32, 0.18, 0.35] {
            for &rw in &[true, false] {
                for &sw in &[true, false] {
                    let name: &'static str = Box::leak(format!("sg{} ck{} ride{} sw{}", sg as i32, (ck * 100.0) as i32, rw as u8, sw as u8).into_boxed_str());
                    v.push((name, Policy { slide_gate: sg, kick_cd: ck, ride_wall: rw, strafe_to_wall: sw, ..Default::default() }));
                }
            }
        }
    }
    v
}

fn gen_segs(g: &Geom, map: &str, want: usize) -> Vec<Vec<[f32; 3]>> {
    let m = std::env::var("MVSIM_MODE").unwrap_or_else(|_| "flat".into());
    gen_segs_mode(g, map, want, m == "wall")
}
fn gen_segs_mode(g: &Geom, map: &str, want: usize, want_wall: bool) -> Vec<Vec<[f32; 3]>> {
    let mode = std::env::var("MVSIM_MODE").unwrap_or_else(|_| "flat".into());
    let mut segs: Vec<Vec<[f32; 3]>> = vec![];
    let mut keys: Vec<(i32, i32)> = g.floor.keys().copied().collect();
    keys.sort();
    if keys.is_empty() { return segs; }
    let mut seed: u64 = 0x12345678 ^ (map.len() as u64) ^ ((keys.len() as u64) << 7);
    let mut rnd = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (seed >> 33) as usize };
    let mut made = 0;
    for _ in 0..want * 6 {
        if made >= want { break; }
        let c0 = keys[rnd() % keys.len()];
        if !g.floor.contains_key(&c0) { continue; }
        let mut comp = std::collections::HashSet::new();
        let mut q = std::collections::VecDeque::new();
        comp.insert(c0); q.push_back(c0);
        while let Some(c) = q.pop_front() {
            if comp.len() > 40000 { break; }
            let z0 = g.floor[&c];
            for d in [(1,0),(-1,0),(0,1),(0,-1),(1,1),(1,-1),(-1,1),(-1,-1)] {
                let nb = (c.0 + d.0, c.1 + d.1);
                if comp.contains(&nb) || g.walls.contains(&nb) { continue; }
                let Some(z1) = g.floor.get(&nb) else { continue };
                if *z1 > z0 + 60.0 { continue; }
                comp.insert(nb); q.push_back(nb);
            }
        }
        if comp.len() < 300 { continue; }
        let cv: Vec<(i32, i32)> = comp.iter().copied().collect();
        for _ in 0..8 {
            let a = cv[rnd() % cv.len()];
            let b = cv[rnd() % cv.len()];
            let d = (((a.0 - b.0) as f32 * CELL).powi(2) + ((a.1 - b.1) as f32 * CELL).powi(2)).sqrt();
            // 只取"直线全程有真实地面、无墙阻挡、高差<=60"的跑道段 (否则测的是导航不是机动)
            let mut clear_center = true;
            let mut clear_wide = true;
            {
                let mut okw = true;
                let n = ((d / 30.0).ceil() as usize).max(2);
                let z0 = g.floor[&a];
                let dxn = (b.0 - a.0) as f32; let dyy = (b.1 - a.1) as f32;
                let ln = (dxn * dxn + dyy * dyy).sqrt().max(1.0);
                let px = -dyy / ln; let py = dxn / ln;
                for t in 0..=n {
                    let f = t as f32 / n as f32;
                    let x = a.0 as f32 + dxn * f;
                    let y = a.1 as f32 + dyy * f;
                    for off in -5..=5 {
                        let k = ((x + px * off as f32).round() as i32, (y + py * off as f32).round() as i32);
                        let mut bad = g.walls.contains(&k);
                        match g.floor.get(&k) { Some(z) => { if (*z - z0).abs() > 60.0 { bad = true; } }, None => { bad = true; } }
                        if bad {
                            okw = false;
                            if off == 0 { clear_center = false; }
                        }
                    }
                }
                clear_wide = okw;
            }
            let clear = clear_wide;
            // wall 模式: 要求一侧 2~6 格内有墙 (真实墙跑走廊), 且另一侧畅通
            let wall_ok = if !want_wall { clear } else {
                if !clear_center { false } else {
                    let dxn2 = (b.0 - a.0) as f32; let dyy2 = (b.1 - a.1) as f32;
                    let ln2 = (dxn2 * dxn2 + dyy2 * dyy2).sqrt().max(1.0);
                    let pxn = -dyy2 / ln2; let pyn = dxn2 / ln2;
                    let n2 = ((d / 45.0).ceil() as usize).max(2);
                    let mut hit_l = 0; let mut hit_r = 0;
                    for t in 0..=n2 {
                        let f = t as f32 / n2 as f32;
                        let x = a.0 as f32 + dxn2 * f; let y = a.1 as f32 + dyy2 * f;
                        let mut l = false; let mut r = false;
                        for off in 1..=4 {
                            if g.walls.contains(&(((x - pxn * off as f32).round()) as i32, ((y - pyn * off as f32).round()) as i32)) { l = true; }
                            if g.walls.contains(&(((x + pxn * off as f32).round()) as i32, ((y + pyn * off as f32).round()) as i32)) { r = true; }
                        }
                        if l { hit_l += 1; } if r { hit_r += 1; }
                    }
                    (hit_l as f32 / n2 as f32 > 0.4) ^ (hit_r as f32 / n2 as f32 > 0.4)
                }
            };
            // v7.10 三类 "垂直/室内" 场地偏好段:
            //   roof   = 段中点台面明显高于全图地面中位 (楼顶/高台)
            //   indoor = 段上 70% 采样点头顶 200u 内有天花板
            let mut extra_ok = true;
            if mode == "roof" {
                let zmed = {
                    let mut zs: Vec<f32> = g.floor.values().copied().collect();
                    zs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    zs.get(zs.len() * 7 / 10).copied().unwrap_or(0.0)
                };
                extra_ok = g.floor[&a] > zmed;
            } else if mode == "indoor" {
                let n2 = ((d / 40.0).ceil() as usize).max(2);
                let mut hit = 0;
                for t in 0..=n2 {
                    let f = t as f32 / n2 as f32;
                    let x = a.0 as f32 + (b.0 - a.0) as f32 * f;
                    let y = a.1 as f32 + (b.1 - a.1) as f32 * f;
                    let k = (x.round() as i32, y.round() as i32);
                    if let (Some(fz), Some(cz)) = (g.floor.get(&k), g.ceil.get(&k)) {
                        if *cz > *fz && *cz < *fz + 220.0 { hit += 1; }
                    }
                }
                extra_ok = (hit as f32 / n2 as f32) > 0.7;
            }
            if wall_ok && extra_ok && d >= 600.0 && d <= 2500.0 {
                segs.push(vec![
                    [a.0 as f32 * CELL + 15.0, a.1 as f32 * CELL + 15.0, g.floor[&a] + 2.0],
                    [b.0 as f32 * CELL + 15.0, b.1 as f32 * CELL + 15.0, g.floor[&b] + 2.0],
                ]);
                made += 1;
                if made >= want { break; }
            }
        }
    }
    segs
}


// ================= 高级机动路线烘焙 (5 档) =================
// 用真实几何 + 真实物理仿真来**筛**路线: 跑得下 / 有墙可跑 / 直线不可直视(躲枪线) / 比平跑快
const TIERS: [(&str, f32, f32); 5] = [
    ("超短", 200.0, 500.0),
    ("短", 500.0, 1000.0),
    ("中", 1000.0, 1800.0),
    ("长", 1800.0, 3000.0),
    ("超长", 3000.0, 7000.0),
];

fn eval_seg(g: &Geom, p: &Phys, pol: &Policy, seg: &[[f32; 3]]) -> (bool, f32, f32, f32) {
    let mut agg = Agg::default();
    run_route(g, p, pol, seg, &mut agg, false);
    let arrived = agg.done > 0;
    let avg = if agg.vframes > 0 { agg.vsum / agg.vframes as f32 } else { 0.0 };
    let wr = if agg.frames > 0 { agg.wr as f32 / agg.frames as f32 } else { 0.0 };
    (arrived, avg, wr, agg.tsum)
}

fn bake_all_maps(dir: &str, maps: &[String], out: &str, per_tier: usize) {
    use std::io::Write;
    let handles: Vec<_> = maps.iter().map(|m| {
        let m = m.clone(); let dir = dir.to_string();
        std::thread::spawn(move || -> Vec<String> {
            let p = Phys::default();
            let pol = Policy::default();
            let base = Policy { use_wallrun: false, use_slidehop: false, air_strafe: false, ..Default::default() };
            let g = Geom::load(&format!("{}/{}.geom.txt", dir, &m));
            let mut keys: Vec<(i32, i32)> = g.floor.keys().copied().collect();
            keys.sort();
            if keys.is_empty() { return vec![]; }
            let mut seed: u64 = 0x9E3779B97F4A7C15 ^ (m.len() as u64) ^ ((keys.len() as u64) << 11);
            let mut rnd = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (seed >> 33) as usize };
            let mut out_lines: Vec<String> = vec![];
            // v8.0 增量: 只加杠杆(不改口径) — cap/尝试次数/场地过滤 从 env 读, 默认与线上一致
            let cap_env: usize = std::env::var("MVSIM_CAP").ok().and_then(|v| v.parse().ok()).unwrap_or(12);
            let att: usize = std::env::var("MVSIM_ATTEMPT").ok().and_then(|v| v.parse().ok()).unwrap_or(500);
            let modes: Vec<String> = match std::env::var("MVSIM_MODES") {
                Ok(s) if !s.is_empty() => s.split(',').map(|x| x.to_string()).collect(),
                _ => vec![std::env::var("MVSIM_MODE").unwrap_or_else(|_| "flat".into())],
            };
            let zmed70 = { let mut zs: Vec<f32> = g.floor.values().copied().collect();
                zs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                zs.get(zs.len() * 7 / 10).copied().unwrap_or(0.0) };
            for (tier, lo, hi) in TIERS.iter().copied() {
              for mode in modes.iter() {
                let mut made = 0usize;
                let cap = per_tier.min(cap_env);
                for _ in 0..(per_tier * att) {
                    if made >= cap { break; }
                    let a = keys[rnd() % keys.len()];
                    let b = keys[rnd() % keys.len()];
                    if !g.floor.contains_key(&a) || !g.floor.contains_key(&b) { continue; }
                    let d = (((a.0 - b.0) as f32 * CELL).powi(2) + ((a.1 - b.1) as f32 * CELL).powi(2)).sqrt();
                    if d < lo || d > hi { continue; }
                    let z0 = g.floor[&a];
                    // 条件1: 中线连续地面, 高差<=60, 线上无墙
                    let n = ((d / 30.0).ceil() as usize).max(2);
                    let dxn = (b.0 - a.0) as f32; let dyy = (b.1 - a.1) as f32;
                    let ln = (dxn * dxn + dyy * dyy).sqrt().max(1.0);
                    let px = -dyy / ln; let py = dxn / ln;
                    let mut ok = true; let mut wall_hits = 0i32; let mut los_blocked = false;
                    for t in 0..=n {
                        let f = t as f32 / n as f32;
                        let x = a.0 as f32 + dxn * f; let y = a.1 as f32 + dyy * f;
                        let k = (x.round() as i32, y.round() as i32);
                        if g.walls.contains(&k) { ok = false; break; }
                        match g.floor.get(&k) { Some(z) => { if (*z - z0).abs() > 60.0 { ok = false; break; } }, None => { ok = false; break; } }
                        // 侧墙统计 (墙跑机会) + 视线阻断 (躲枪线: 中段有墙挡住直线)
                        let mut side_wall = false;
                        for off in [-2i32, -1, 1, 2] {
                            let kk = ((x + px * off as f32).round() as i32, (y + py * off as f32).round() as i32);
                            if g.walls.contains(&kk) { side_wall = true; }
                            if off.abs() == 1 && g.walls.contains(&kk) && t > n / 4 && t < n * 3 / 4 { los_blocked = true; }
                        }
                        if side_wall { wall_hits += 1; }
                    }
                    if !ok { continue; }
                    // 场地过滤 (与 gen_segs_mode 同判据): wall 侧墙>=40%, roof 起点>=70分位高, indoor 头顶<220u 占 70%
                    if mode.as_str() != "flat" {
                        let mut hitm = 0.0; let mut totm = 0.0;
                        let mut k = 0usize;
                        while k < (n as usize) {
                            let f = k as f32 / n as f32;
                            let x = a.0 as f32 + dxn * f; let y = a.1 as f32 + dyy * f;
                            totm += 1.0;
                            match mode.as_str() {
                                "wall" => {
                                    let mut side = false;
                                    for off in 1..=4i32 {
                                        if g.walls.contains(&(((x + px * off as f32).round()) as i32, ((y + py * off as f32).round()) as i32)) { side = true; }
                                        if g.walls.contains(&(((x - px * off as f32).round()) as i32, ((y - py * off as f32).round()) as i32)) { side = true; }
                                    }
                                    if side { hitm += 1.0; }
                                }
                                "indoor" => {
                                    let kk = (x.round() as i32, y.round() as i32);
                                    if let (Some(fz), Some(cz)) = (g.floor.get(&kk), g.ceil.get(&kk)) {
                                        if *cz > *fz && *cz < *fz + 220.0 { hitm += 1.0; }
                                    }
                                }
                                _ => { hitm += 1.0; }
                            }
                            k += 2;
                        }
                        let frac = if totm > 0.0 { hitm / totm } else { 0.0 };
                        if mode.as_str() == "wall" && frac < 0.4 { continue; }
                        if mode.as_str() == "indoor" && frac < 0.7 { continue; }
                        if mode.as_str() == "roof" && z0 <= zmed70 { continue; }
                    }
                    let seg = vec![
                        [a.0 as f32 * CELL + 15.0, a.1 as f32 * CELL + 15.0, z0 + 2.0],
                        [b.0 as f32 * CELL + 15.0, b.1 as f32 * CELL + 15.0, g.floor[&b] + 2.0],
                    ];
                    let (arr, avg, wr, tset) = eval_seg(&g, &p, &pol, &seg);
                    if !arr { continue; }
                    let (barr, bavg, _, bset) = eval_seg(&g, &p, &base, &seg);
                    if !barr { continue; }
                    // 高级机动要求: 比平跑快 8% 以上, 或墙跑占比 >5%
                    // 用「同距离耗时比」判优 (短路线速度统计窗口太短), 或墙跑占比 >5%
                    let faster = tset > 0.0 && bset > 0.0 && bset / tset >= 1.08;
                    if !faster && wr < 0.05 { continue; }
                    made += 1;
                    let j = format!(
                        "{{\"map\":\"{}\",\"tier\":\"{}\",\"mode\":\"{}\",\"dist\":{:.0},\"start\":[{:.1},{:.1},{:.1}],\"goal\":[{:.1},{:.1},{:.1}],\"avg_speed\":{:.0},\"base_speed\":{:.0},\"wallrun_pct\":{:.1},\"time\":{:.2},\"base_time\":{:.2},\"dodge_line\":{}}}",
                        m, tier, mode, d,
                        seg[0][0], seg[0][1], seg[0][2], seg[1][0], seg[1][1], seg[1][2],
                        avg, bavg, wr * 100.0, tset.max(0.01), bset.max(0.01), los_blocked as u8
                    );
                    out_lines.push(j);
                }
              }
            }
            out_lines
        })
    }).collect();
    let mut f = std::fs::File::create(out).expect("out");
    let mut n = 0;
    for h in handles {
        if let Ok(lines) = h.join() {
            for l in lines { writeln!(f, "{}", l).ok(); n += 1; }
        }
    }
    println!("烘焙完成: {} 条路线 -> {}", n, out);
}


// ================= 千场战斗仿真 (真实几何遮挡 + 真实武器参数) =================
#[derive(Clone, Copy)]
struct Weapon { name: &'static str, fire_rate: f32, dmg_near: f32, dmg_far: f32, near_d: f32, far_d: f32, bspeed: f32 }

pub static WEAPON_DECK: [Weapon; 20] = [
    Weapon { name: "r97", fire_rate: 1.8e+01, dmg_near: 20.0, dmg_far: 12.0, near_d: 1e+03, far_d: 2e+03, bspeed: 3e+03 },
    Weapon { name: "alternator_smg", fire_rate: 1e+01, dmg_near: 35.0, dmg_far: 18.0, near_d: 1e+03, far_d: 2e+03, bspeed: 3e+03 },
    Weapon { name: "car", fire_rate: 1.4e+01, dmg_near: 25.0, dmg_far: 13.0, near_d: 1e+03, far_d: 2e+03, bspeed: 3e+03 },
    Weapon { name: "hemlok_smg", fire_rate: 1.1e+01, dmg_near: 25.0, dmg_far: 15.0, near_d: 1e+03, far_d: 2e+03, bspeed: 3e+03 },
    Weapon { name: "lmg", fire_rate: 9.0, dmg_near: 35.0, dmg_far: 25.0, near_d: 2e+03, far_d: 2e+03, bspeed: 3e+03 },
    Weapon { name: "lstar", fire_rate: 1.2e+01, dmg_near: 25.0, dmg_far: 18.0, near_d: 2e+03, far_d: 2e+03, bspeed: 3e+03 },
    Weapon { name: "esaw", fire_rate: 5.0, dmg_near: 25.0, dmg_far: 20.0, near_d: 2e+03, far_d: 2e+03, bspeed: 3e+03 },
    Weapon { name: "rspn101", fire_rate: 1.4e+01, dmg_near: 25.0, dmg_far: 17.0, near_d: 2e+03, far_d: 2e+03, bspeed: 3e+03 },
    Weapon { name: "vinson", fire_rate: 1e+01, dmg_near: 30.0, dmg_far: 20.0, near_d: 2e+03, far_d: 2e+03, bspeed: 3e+03 },
    Weapon { name: "hemlok", fire_rate: 1.6e+01, dmg_near: 33.0, dmg_far: 25.0, near_d: 2e+03, far_d: 2e+03, bspeed: 3e+03 },
    Weapon { name: "g2", fire_rate: 5.5, dmg_near: 40.0, dmg_far: 35.0, near_d: 2e+03, far_d: 2e+03, bspeed: 3e+03 },
    Weapon { name: "shotgun", fire_rate: 2.8, dmg_near: 200.0, dmg_far: 10.0, near_d: 1e+02, far_d: 8e+02, bspeed: 3e+03 },
    Weapon { name: "mastiff", fire_rate: 1.3, dmg_near: 20.0, dmg_far: 12.0, near_d: 4e+02, far_d: 8e+02, bspeed: 3e+03 },
    Weapon { name: "dmr", fire_rate: 3.0, dmg_near: 55.0, dmg_far: 55.0, near_d: 4e+03, far_d: 4e+03, bspeed: 6e+03 },
    Weapon { name: "doubletake", fire_rate: 2.0, dmg_near: 30.0, dmg_far: 30.0, near_d: 4e+03, far_d: 2e+04, bspeed: 6e+03 },
    Weapon { name: "sniper", fire_rate: 1.9, dmg_near: 350.0, dmg_far: 350.0, near_d: 2e+03, far_d: 2e+04, bspeed: 6e+03 },
    Weapon { name: "epg", fire_rate: 1.0, dmg_near: 100.0, dmg_far: 100.0, near_d: 2e+03, far_d: 2e+03, bspeed: 3e+03 },
    Weapon { name: "smr", fire_rate: 9.0, dmg_near: 50.0, dmg_far: 50.0, near_d: 2e+03, far_d: 2e+04, bspeed: 3e+03 },
    Weapon { name: "pulse_lmg", fire_rate: 1.2e+01, dmg_near: 30.0, dmg_far: 30.0, near_d: 1e+03, far_d: 2e+04, bspeed: 3e+03 },
    Weapon { name: "softball", fire_rate: 2.0, dmg_near: 10.0, dmg_far: 10.0, near_d: 1e+02, far_d: 2e+03, bspeed: 3e+03 },
];

fn los(g: &Geom, x0: f32, y0: f32, x1: f32, y1: f32) -> bool {
    let dx = x1 - x0; let dy = y1 - y0;
    let d = (dx * dx + dy * dy).sqrt();
    let n = (d / 30.0).ceil().max(1.0) as usize;
    for t in 0..=n {
        let f = t as f32 / n as f32;
        if g.walls.contains(&cell(x0 + dx * f, y0 + dy * f)) { return false; }
    }
    true
}

#[derive(Default, Clone)]
struct DuelStat { n: u32, win_a: u32, win_b: u32, draw: u32, ttk_a: f32, ttk_b: f32, v_a: f32, v_b: f32, hit_a: f32, hit_b: f32, shots_a: f32, shots_b: f32 }

fn duel(g: &Geom, pa: &Policy, pb: &Policy, wa: &Weapon, wb: &Weapon,
        skill_a: f32, skill_b: f32, rng: &mut impl FnMut() -> u64) -> (u8, f32, f32, f32, f32, f32, f32) {
    // 起点: 随机一对有视线、距离 600~1500u 的地面格
    let keys: Vec<(i32, i32)> = g.floor.keys().copied().collect();
    if keys.len() < 50 { return (2, 0., 0., 0., 0., 0., 0.); }
    let mut sa = keys[(rng() as usize) % keys.len()];
    let mut sb = sa;
    let mut found = false;
    for _ in 0..200 {
        sb = keys[(rng() as usize) % keys.len()];
        let d = (((sa.0 - sb.0) as f32 * CELL).powi(2) + ((sa.1 - sb.1) as f32 * CELL).powi(2)).sqrt();
        if d > 600.0 && d < 1500.0 && (g.floor[&sa] - g.floor[&sb]).abs() < 80.0 && los(g, sa.0 as f32 * CELL, sa.1 as f32 * CELL, sb.0 as f32 * CELL, sb.1 as f32 * CELL) { found = true; break; }
    }
    if !found { return (2, 0., 0., 0., 0., 0., 0.); }

    let mut a = Body { x: sa.0 as f32 * CELL + 15.0, y: sa.1 as f32 * CELL + 15.0, z: g.floor[&sa] + 2.0, vx: 0.0, vy: 0.0, vz: 0.0, yaw: 0.0, on_ground: true, crouch: false };
    let mut b = Body { x: sb.0 as f32 * CELL + 15.0, y: sb.1 as f32 * CELL + 15.0, z: g.floor[&sb] + 2.0, vx: 0.0, vy: 0.0, vz: 0.0, yaw: 180.0, on_ground: true, crouch: false };
    let p = Phys::default();
    let mut sta = State::default(); let mut stb = State::default();
    let mut hp_a = 100.0f32; let mut hp_b = 100.0f32;
    let mut next_a = 0.0f32; let mut next_b = 0.0f32; // 反应时间
    let mut last_a = 0.0f32; let mut last_b = 0.0f32; // 上次开火
    let mut shots_a = 0.0f32; let mut hits_a = 0.0f32; let mut shots_b = 0.0f32; let mut hits_b = 0.0f32;
    let mut vsum_a = 0.0f32; let mut vsum_b = 0.0f32; let mut vf = 0.0f32;
    // 飞行中的子弹: (到达时间, 伤害, 谁打的)
    let mut bullets: Vec<(f32, f32, u8)> = vec![];
    let mut t = 0.0f32;
    let mut winner = 2u8;
    const T_MAX: f32 = 8.0;

    while t < T_MAX {
        t += DT;
        let d = ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt();
        let vis = los(g, a.x, a.y, b.x, b.y) && d < 2000.0;
        // 双方按各自机动策略朝对方跑
        let yr_a = (b.y - a.y).atan2(b.x - a.x).to_degrees();
        let yr_b = (a.y - b.y).atan2(a.x - b.x).to_degrees();
        let mut da = yr_a - a.yaw; while da > 180.0 { da -= 360.0; } while da < -180.0 { da += 360.0; }
        let mut db = yr_b - b.yaw; while db > 180.0 { db -= 360.0; } while db < -180.0 { db += 360.0; }
        a.yaw += da.clamp(-6.0, 6.0); b.yaw += db.clamp(-6.0, 6.0);

        let mk_in = |s: &Body, tx: f32, ty: f32, yaw: f32| In {
            now: t, px: s.x, py: s.y, vx: s.vx, vy: s.vy, on_ground: s.on_ground, yaw_deg: yaw,
            goal_x: tx, goal_y: ty,
            wall_left: g.probe(s.x, s.y, [-yaw.to_radians().sin(), yaw.to_radians().cos()], 260.0),
            wall_right: g.probe(s.x, s.y, [yaw.to_radians().sin(), -yaw.to_radians().cos()], 260.0),
            head_blocked: g.head_blocked(s.x, s.y, s.z), ahead_blocked: false, no_jump: false, grapple_busy: false,
        };
        let ina = mk_in(&a, b.x, b.y, a.yaw);
        let inb = mk_in(&b, a.x, a.y, b.yaw);
        let oa = step(&mut sta, &ina, pa);
        let ob = step(&mut stb, &inb, pb);
        let wra = { let (sy, cy) = a.yaw.to_radians().sin_cos(); let l = [-sy, cy]; if ina.wall_left <= 64.0 { Some([-l[0], -l[1]]) } else { None } };
        let wrb = { let (sy, cy) = b.yaw.to_radians().sin_cos(); let l = [-sy, cy]; if inb.wall_left <= 64.0 { Some([-l[0], -l[1]]) } else { None } };
        frame(&p, g, &mut a, &oa, wra, 0.0);
        frame(&p, g, &mut b, &ob, wrb, 0.0);
        vsum_a += a.speed(); vsum_b += b.speed(); vf += 1.0;

        // 开火判定: 有视线 + 在武器射程 + 反应时间已过 + 射速间隔到
        let rate_a = 1.0 / wa.fire_rate; let rate_b = 1.0 / wb.fire_rate;
        if vis && d < wa.far_d && t >= next_a && t - last_a >= rate_a {
            last_a = t; shots_a += 1.0;
            // 命中率: 目标越飘越难打 (机动性在这里体现) + 射手水平
            let sigma = (1.0 - skill_a) * 4.0 + 0.6 + (b.speed() / 260.0) * 1.4;
            let ang = (30.0 / d.max(50.0)).to_degrees();
            let phit = (ang / (sigma * 1.6)).clamp(0.03, 0.92);
            if (rng() % 1000) as f32 / 1000.0 < phit {
                let dmg = if d <= wa.near_d { wa.dmg_near } else if d <= wa.far_d { wa.dmg_far } else { wa.dmg_far * 0.5 };
                bullets.push((t + d / wa.bspeed, dmg, 0));
                hits_a += 1.0;
            }
        }
        if vis && d < wb.far_d && t >= next_b && t - last_b >= rate_b {
            last_b = t; shots_b += 1.0;
            let sigma = (1.0 - skill_b) * 4.0 + 0.6 + (a.speed() / 260.0) * 1.4;
            let ang = (30.0 / d.max(50.0)).to_degrees();
            let phit = (ang / (sigma * 1.6)).clamp(0.03, 0.92);
            if (rng() % 1000) as f32 / 1000.0 < phit {
                let dmg = if d <= wb.near_d { wb.dmg_near } else if d <= wb.far_d { wb.dmg_far } else { wb.dmg_far * 0.5 };
                bullets.push((t + d / wb.bspeed, dmg, 1));
                hits_b += 1.0;
            }
        }
        // 子弹落地
        let mut i = 0;
        while i < bullets.len() {
            if bullets[i].0 <= t {
                let (_, dmg, who) = bullets.remove(i);
                if who == 0 { hp_b -= dmg; } else { hp_a -= dmg; }
            } else { i += 1; }
        }
        if hp_a <= 0.0 { winner = 1; break; }
        if hp_b <= 0.0 { winner = 0; break; }
    }
    (
        winner,
        if winner == 0 { t } else { 0.0 },
        if winner == 1 { t } else { 0.0 },
        vsum_a / vf.max(1.0),
        vsum_b / vf.max(1.0),
        if shots_a > 0.0 { hits_a / shots_a } else { 0.0 },
        if shots_b > 0.0 { hits_b / shots_b } else { 0.0 },
    )
}

fn combat_batch(dir: &str, maps: &[String], duels_per: usize) {
    let pol_names = ["基线(只冲刺)", "默认(sg320)", "sg250"];
    let handles: Vec<_> = maps.iter().map(|m| {
        let m = m.clone(); let dir = dir.to_string();
        std::thread::spawn(move || -> Vec<DuelStat> {
            let g = Geom::load(&format!("{}/{}.geom.txt", dir, &m));
            let mut seed: u64 = 0xC0FFEE ^ (m.len() as u64) * 7919;
            let mut rng = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); seed >> 17 };
            let pols = [
                Policy { use_wallrun: false, use_slidehop: false, air_strafe: false, ..Default::default() },
                Policy::default(),
                Policy { slide_gate: 250.0, ..Default::default() },
            ];
            let mut out: Vec<DuelStat> = vec![DuelStat::default(); 9];
            for ia in 0..3 {
                for ib in 0..3 {
                    for _ in 0..duels_per {
                        let wa = &WEAPON_DECK[(rng() as usize) % WEAPON_DECK.len()];
                        let wb = &WEAPON_DECK[(rng() as usize) % WEAPON_DECK.len()];
                        let skill_a = 0.35 + 0.3 * ((rng() % 3) as f32);
                        let skill_b = 0.35 + 0.3 * ((rng() % 3) as f32);
                        let (w, ta, tb, va, vb, ha, hb) = duel(&g, &pols[ia], &pols[ib], wa, wb, skill_a, skill_b, &mut rng);
                        let st = &mut out[ia * 3 + ib];
                        st.n += 1;
                        match w { 0 => { st.win_a += 1; st.ttk_a += ta; }, 1 => { st.win_b += 1; st.ttk_b += tb; }, _ => st.draw += 1 }
                        st.v_a += va; st.v_b += vb; st.hit_a += ha; st.hit_b += hb;
                    }
                }
            }
            out
        })
    }).collect();
    let mut tot: Vec<DuelStat> = vec![DuelStat::default(); 9];
    for h in handles {
        if let Ok(v) = h.join() {
            for i in 0..9 {
                tot[i].n += v[i].n; tot[i].win_a += v[i].win_a; tot[i].win_b += v[i].win_b; tot[i].draw += v[i].draw;
                tot[i].ttk_a += v[i].ttk_a; tot[i].ttk_b += v[i].ttk_b; tot[i].v_a += v[i].v_a; tot[i].v_b += v[i].v_b;
                tot[i].hit_a += v[i].hit_a; tot[i].hit_b += v[i].hit_b;
            }
        }
    }
    let total: u32 = tot.iter().map(|t| t.n).sum();
    println!("=== 战斗仿真矩阵: {} 场 (23 真实图 / 真实遮挡 / 真实武器 4 把 / 枪法 3 档) ===", total);
    println!("{:<14} {:<14} {:>5} {:>5} {:>5} {:>7} {:>6} {:>6} {:>6} {:>6}", "A方策略", "B方策略", "A胜", "B胜", "平", "A胜率", "A均速", "B均速", "A命中", "TTK");
    for ia in 0..3 {
        for ib in 0..3 {
            let t = &tot[ia * 3 + ib];
            let dec = t.win_a + t.win_b;
            println!("{:<14} {:<14} {:>5} {:>5} {:>5} {:>6.1}% {:>6.0} {:>6.0} {:>5.1}% {:>5.2}s",
                pol_names[ia], pol_names[ib], t.win_a, t.win_b, t.draw,
                if dec > 0 { 100.0 * t.win_a as f32 / dec as f32 } else { 0.0 },
                t.v_a / t.n.max(1) as f32, t.v_b / t.n.max(1) as f32,
                100.0 * t.hit_a / t.n.max(1) as f32,
                t.ttk_a / t.win_a.max(1) as f32);
        }
    }
}



// ---- 真实 bot 难度 preset (从 bp_ort/src/bots/cmds/sweaty_human_preset_v6.1.rs 抄, 默认 SweatyAce) ----
#[derive(Clone, Copy)]
struct BotPreset { acq_min: f32, acq_max: f32, fire_cone_scale: f32, air_pen: f32, strafe_interval: f32, evade_jump: f32 }
const PRESETS: [BotPreset; 3] = [
    BotPreset { acq_min: 0.24, acq_max: 0.36, fire_cone_scale: 1.18, air_pen: 1.15, strafe_interval: 0.58, evade_jump: 0.40 },
    BotPreset { acq_min: 0.14, acq_max: 0.21, fire_cone_scale: 0.85, air_pen: 0.82, strafe_interval: 0.42, evade_jump: 0.62 },
    BotPreset { acq_min: 0.09, acq_max: 0.14, fire_cone_scale: 0.72, air_pen: 0.68, strafe_interval: 0.31, evade_jump: 0.78 },
];
fn preset_of(i: usize) -> BotPreset { PRESETS[i.min(2)] }

// ---- 真实 bot 装备池 (gnut offline_delayed_bots.gnut) ----
const SUIT_POOL: [&str; 9] = ["grapple","grapple","grapple","nomad","nomad","medium","geist","stalker","heavy"];
const SNIPER_POOL: [&str; 3] = ["mp_weapon_sniper","mp_weapon_dmr","mp_weapon_doubletake"];

// ================= 16 人满配对局仿真 (8v8, 真实几何 + 真实武器) =================
struct MBot {
    b: Body, st: State, pol: Policy, w: usize, preset: BotPreset, suit: usize, persona: u8, team: u8,
    hp: f32, respawn_at: f32, last_shot: f32, react_until: f32,
    kills: u32, deaths: u32, shots: f32, hits: f32, vsum: f32, vf: f32,
    tgt: i32, tgt_at: f32, spawn_t: f32,
}

fn random_spawn(g: &Geom, keys: &[(i32, i32)], rng: &mut impl FnMut() -> u64) -> (f32, f32, f32) {
    for _ in 0..50 {
        let k = keys[(rng() as usize) % keys.len()];
        if g.floor.contains_key(&k) {
            return (k.0 as f32 * CELL + 15.0, k.1 as f32 * CELL + 15.0, g.floor[&k] + 2.0);
        }
    }
    (0.0, 0.0, 0.0)
}

fn match_sim(g: &Geom, pa: &Policy, pb: &Policy, dur: f32, rng: &mut impl FnMut() -> u64, tier_idx: usize) -> Vec<f32> {
    // 返回 [A队击杀, B队击杀, A队死亡, B队死亡, A总速, A帧, B总速, B帧, A命中, A射击, B命中, B射击]
    let keys: Vec<(i32, i32)> = g.floor.keys().copied().collect();
    if keys.len() < 100 { return vec![0.0; 12]; }
    // 16 份装备按 gnut 规则建表后**打乱**再分给两队 (否则 A 队永远拿到槽位6狙击人格 → 队位偏差 1.38)
    let mut loadouts: Vec<(usize, usize, u8)> = (0..16).map(|i| {
        let mut slot = i % 20;
        match i % 10 {
            5 => slot = 4,
            6 => slot = 13 + (rng() as usize) % 3,
            _ => {}
        }
        (slot, (rng() as usize) % SUIT_POOL.len(), (i % 10) as u8)
    }).collect();
    for i in (1..16).rev() {
        let j = (rng() as usize) % (i + 1);
        loadouts.swap(i, j);
    }
    let mut bots: Vec<MBot> = vec![];
    for i in 0..16 {
        let team = if i < 8 { 0u8 } else { 1u8 };
        let (x, y, z) = random_spawn(g, &keys, rng);
        bots.push(MBot {
            b: Body { x, y, z, vx: 0.0, vy: 0.0, vz: 0.0, yaw: (rng() % 360) as f32, on_ground: true, crouch: false },
            st: State::default(),
            pol: if team == 0 { *pa } else { *pb },
            w: loadouts[i].0, // 真实牌组+人格槽位 (已打乱)
            preset: preset_of(tier_idx),
            suit: loadouts[i].1,
            persona: loadouts[i].2,
            team, hp: 100.0, respawn_at: 0.0, last_shot: 0.0, react_until: 0.0,
            kills: 0, deaths: 0, shots: 0.0, hits: 0.0, vsum: 0.0, vf: 0.0,
            tgt: -1, tgt_at: 0.0, spawn_t: 0.0,
        });
    }
    let p = Phys::default();
    let mut bullets: Vec<(f32, f32, usize, usize)> = vec![];
    let mut out = vec![0.0f32; 12];
    let mut t = 0.0f32;
    let n = (dur / DT) as u32;
    for _ in 0..n {
        t += DT;
        // 目标选择 + 移动
        for i in 0..16 {
            if bots[i].hp <= 0.0 {
                if t >= bots[i].respawn_at {
                    let (x, y, z) = random_spawn(g, &keys, rng);
                    bots[i].b.x = x; bots[i].b.y = y; bots[i].b.z = z;
                    bots[i].b.vx = 0.0; bots[i].b.vy = 0.0; bots[i].b.vz = 0.0;
                    bots[i].hp = 100.0;
                    let pr = bots[i].preset;
                    bots[i].react_until = t + pr.acq_min + ((rng() % 100) as f32 / 100.0) * (pr.acq_max - pr.acq_min);
                    bots[i].last_shot = 0.0;
                }
                continue;
            }
            if t >= bots[i].tgt_at {
                bots[i].tgt_at = t + 0.2;
                let mut best = -1i32; let mut bestd = f32::MAX;
                let hfov: f32 = std::env::var("MVSIM_FOV").ok().and_then(|v| v.parse().ok()).unwrap_or(80.0);
                for j in 0..16 {
                    if bots[j].team == bots[i].team || bots[j].hp <= 0.0 || j == i { continue; }
                    let dx = bots[j].b.x - bots[i].b.x; let dy = bots[j].b.y - bots[i].b.y;
                    let d = (dx * dx + dy * dy).sqrt();
                    // v7.9 视锥门控: 只有正面 ±hfov 内的目标才被"看见" (旧 55° → 新 80°)
                    let ang = (dy.atan2(dx).to_degrees() - bots[i].b.yaw).abs() % 360.0;
                    let ang = if ang > 180.0 { 360.0 - ang } else { ang };
                    if ang > hfov { continue; }
                    if d < bestd && d < 2500.0 && los(g, bots[i].b.x, bots[i].b.y, bots[j].b.x, bots[j].b.y) {
                        bestd = d; best = j as i32;
                    }
                }
                bots[i].tgt = best;
            }
            // 没有可见目标 → 朝最近敌人跑
            let mut tx = bots[i].b.x; let mut ty = bots[i].b.y;
            let mut td = f32::MAX;
            if bots[i].tgt >= 0 {
                let j = bots[i].tgt as usize;
                tx = bots[j].b.x; ty = bots[j].b.y;
                td = ((bots[i].b.x - tx).powi(2) + (bots[i].b.y - ty).powi(2)).sqrt();
            } else {
                for j in 0..16 {
                    if bots[j].team == bots[i].team || bots[j].hp <= 0.0 { continue; }
                    let d = ((bots[i].b.x - bots[j].b.x).powi(2) + (bots[i].b.y - bots[j].b.y).powi(2)).sqrt();
                    if d < td { td = d; tx = bots[j].b.x; ty = bots[j].b.y; }
                }
            }
            let still = std::env::var("MVSIM_STILL").is_ok() && bots[i].team == 1;
            if still { bots[i].b.vx = 0.0; bots[i].b.vy = 0.0; continue; }
            let want = (ty - bots[i].b.y).atan2(tx - bots[i].b.x).to_degrees();
            let mut dy = want - bots[i].b.yaw;
            while dy > 180.0 { dy -= 360.0; } while dy < -180.0 { dy += 360.0; }
            bots[i].b.yaw += dy.clamp(-6.0, 6.0);
            let yr = bots[i].b.yaw.to_radians();
            let (sy, cy) = yr.sin_cos();
            let inp = In {
                now: t, px: bots[i].b.x, py: bots[i].b.y, vx: bots[i].b.vx, vy: bots[i].b.vy,
                on_ground: bots[i].b.on_ground, yaw_deg: bots[i].b.yaw, goal_x: tx, goal_y: ty,
                wall_left: g.probe(bots[i].b.x, bots[i].b.y, [-sy, cy], 260.0),
                wall_right: g.probe(bots[i].b.x, bots[i].b.y, [sy, -cy], 260.0),
                head_blocked: g.head_blocked(bots[i].b.x, bots[i].b.y, bots[i].b.z),
                ahead_blocked: false, no_jump: false, grapple_busy: false,
            };
            let pol_i = bots[i].pol;
            let mut o = step(&mut bots[i].st, &inp, &pol_i);
            if bots[i].b.on_ground && o.state == ST_SPRINT {
                // v7.9 冲刺左右抖动 (preset strafe_interval), 让对面不好提前量
                let iv = bots[i].preset.strafe_interval.max(0.16) * (0.7 + 0.6 * ((t * 7.13) % 1.0));
                if (t * 1000.0) as u64 % ((iv * 1000.0) as u64) < 18 {
                    o.move_y = if ((rng() % 2) == 0) { 0.85 } else { -0.85 };
                }
            }
            let wr = if inp.wall_left <= 64.0 { Some([sy, -cy]) } else { None };
            frame(&p, g, &mut bots[i].b, &o, wr, 0.0);
        }
        // 抖步: 有可见目标时按 preset.strafe_interval 换向 (真实 DLL 的抖步节奏)
        for i in 0..16 {
            if bots[i].hp <= 0.0 || bots[i].tgt < 0 { continue; }
            let pr = bots[i].preset;
            if (t * 1000.0) as u64 % ((pr.strafe_interval * 1000.0) as u64) < 17 {
                bots[i].b.vx += if ((rng() % 2) == 0) { 1.0 } else { -1.0 } * 40.0;
            }
        }
        // 开火
        for i in 0..16 {
            if bots[i].hp <= 0.0 { continue; }
            let j = bots[i].tgt;
            if j < 0 { continue; }
            let j = j as usize;
            if bots[j].hp <= 0.0 { continue; }
            let d = ((bots[i].b.x - bots[j].b.x).powi(2) + (bots[i].b.y - bots[j].b.y).powi(2)).sqrt();
            let w = &WEAPON_DECK[bots[i].w];
            if d > w.far_d || t < bots[i].react_until || t - bots[i].last_shot < 1.0 / w.fire_rate { continue; }
            if !los(g, bots[i].b.x, bots[i].b.y, bots[j].b.x, bots[j].b.y) { continue; }
            bots[i].last_shot = t; bots[i].shots += 1.0;
            // 真实 preset: fire_cone_scale 缩放散布; 打空中目标乘 air_spread_penalty_scale
            let base_sigma = 2.2;
            let sigma = base_sigma * bots[i].preset.fire_cone_scale
                * if bots[j].b.on_ground { 1.0 } else { bots[i].preset.air_pen }
                + (bots[j].b.speed() / 260.0) * 1.4;
            let ang = (30.0 / d.max(50.0)).to_degrees();
            let phit = (ang / (sigma * 1.6)).clamp(0.02, 0.92);
            if (rng() % 1000) as f32 / 1000.0 < phit {
                let dmg = if d <= w.near_d { w.dmg_near } else if d <= w.far_d { w.dmg_far } else { w.dmg_far * 0.5 };
                bullets.push((t + d / w.bspeed, dmg, j, i));
                bots[i].hits += 1.0;
            }
        }
        // 子弹命中
        let mut k = 0;
        while k < bullets.len() {
            if bullets[k].0 <= t {
                let (_, dmg, j, by) = bullets.remove(k);
                if bots[j].hp > 0.0 {
                    bots[j].hp -= dmg;
                    if bots[j].hp <= 0.0 {
                        bots[j].deaths += 1;
                        bots[j].respawn_at = t + 2.5;
                        bots[by].kills += 1;
                    }
                }
            } else { k += 1; }
        }
        // 统计
        for i in 0..16 {
            if bots[i].hp > 0.0 {
                let sp = bots[i].b.speed();
                if bots[i].team == 0 { out[4] += sp; out[5] += 1.0; } else { out[6] += sp; out[7] += 1.0; }
            }
        }
    }
    for i in 0..16 {
        if bots[i].team == 0 {
            out[0] += bots[i].kills as f32; out[2] += bots[i].deaths as f32;
            out[8] += bots[i].hits; out[9] += bots[i].shots;
        } else {
            out[1] += bots[i].kills as f32; out[3] += bots[i].deaths as f32;
            out[10] += bots[i].hits; out[11] += bots[i].shots;
        }
    }
    out
}

fn match_batch(dir: &str, maps: &[String], reps: usize, dur: f32) {
    let pol_names = ["基线", "默认sg320", "sg250"];
    let pols = [
        Policy { use_wallrun: false, use_slidehop: false, air_strafe: false, ..Default::default() },
        Policy::default(),
        Policy { slide_gate: 250.0, ..Default::default() },
    ];
    let handles: Vec<_> = maps.iter().map(|m| {
        let m = m.clone(); let dir = dir.to_string();
        std::thread::spawn(move || -> Vec<f32> {
            let g = Geom::load(&format!("{}/{}.geom.txt", dir, &m));
            let mut seed: u64 = 0xBEEF ^ (m.len() as u64) * 104729;
            let mut rng = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); seed >> 17 };
            let mut out = vec![0.0f32; 9 * 12];
            for ia in 0..3 {
                for ib in 0..3 {
                    for _ in 0..reps {
                        let tier: usize = std::env::var("MVSIM_TIER").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
                        let r = match_sim(&g, &pols[ia], &pols[ib], dur, &mut rng, tier);
                        for k in 0..12 { out[(ia * 3 + ib) * 12 + k] += r[k]; }
                    }
                }
            }
            out
        })
    }).collect();
    let mut tot = vec![0.0f32; 9 * 12];
    for h in handles { if let Ok(v) = h.join() { for k in 0..(9 * 12) { tot[k] += v[k]; } } }
    let matches = reps * 23;
    println!("=== 16 人满配对局仿真: {} 策略组合 × {} 图 × {} 轮 = {} 场 (每场 8v8, {} 秒) ===",
        pol_names.len() * pol_names.len(), maps.len(), reps, matches * 9, dur);
    println!("{:<12} {:<12} {:>6} {:>6} {:>6} {:>8} {:>8} {:>7} {:>7}", "A队策略", "B队策略", "A击杀", "B击杀", "A K/D", "A均速", "B均速", "A命中%", "B命中%");
    for ia in 0..3 {
        for ib in 0..3 {
            let o = &tot[(ia * 3 + ib) * 12..(ia * 3 + ib) * 12 + 12];
            let ka = o[0]; let kb = o[1]; let da = o[2].max(1.0); let db = o[3].max(1.0);
            let va = o[4] / o[5].max(1.0); let vb = o[6] / o[7].max(1.0);
            let ha = if o[9] > 0.0 { 100.0 * o[8] / o[9] } else { 0.0 };
            let hb = if o[11] > 0.0 { 100.0 * o[10] / o[11] } else { 0.0 };
            println!("{:<12} {:<12} {:>6.0} {:>6.0} {:>6.2} {:>8.0} {:>8.0} {:>6.1}% {:>6.1}%",
                pol_names[ia], pol_names[ib], ka, kb, ka / da, va, vb, ha, hb);
        }
    }
}


// ================= 机动策略进化搜索 =================
// 旋钮: slide_gate / wall_seek / wall_near / kick_cd / ride_wall / strafe_to_wall / air_strafe / air_c / kick_out / wall_touch
fn rand_policy(rng: &mut impl FnMut() -> u64) -> Policy {
    let mut p = Policy::default();
    let f = |rng: &mut dyn FnMut() -> u64, lo: f32, hi: f32| lo + (rng() % 10000) as f32 / 10000.0 * (hi - lo);
    p.slide_gate = f(rng, 240.0, 420.0);
    p.wall_seek = f(rng, 80.0, 340.0);
    p.wall_near = f(rng, 50.0, 140.0);
    p.kick_cd = f(rng, 0.08, 0.55);
    p.ride_wall = (rng() % 2) == 0;
    p.strafe_to_wall = (rng() % 2) == 0;
    p.air_strafe = true;
    p.air_c = f(rng, 10.0, 45.0);
    p.kick_out = f(rng, 0.35, 1.0);
    p.wall_touch = f(rng, 45.0, 90.0);
    p
}

fn mutate(base: &Policy, rng: &mut impl FnMut() -> u64, scale: f32) -> Policy {
    let mut p = *base;
    let mut jitter = |rng: &mut dyn FnMut() -> u64, v: f32, lo: f32, hi: f32, rng_scale: f32| -> f32 {
        if (rng() % 100) as f32 / 100.0 < 0.45 {
            let d = ((rng() % 2000) as f32 / 1000.0 - 1.0) * rng_scale;
            (v * (1.0 + d)).clamp(lo, hi)
        } else { v }
    };
    p.slide_gate = jitter(rng, p.slide_gate, 240.0, 440.0, scale);
    p.wall_seek = jitter(rng, p.wall_seek, 80.0, 360.0, scale);
    p.wall_near = jitter(rng, p.wall_near, 45.0, 150.0, scale);
    p.kick_cd = jitter(rng, p.kick_cd, 0.06, 0.6, scale);
    p.air_c = jitter(rng, p.air_c, 8.0, 50.0, scale);
    p.kick_out = jitter(rng, p.kick_out, 0.3, 1.05, scale);
    p.wall_touch = jitter(rng, p.wall_touch, 40.0, 95.0, scale);
    if (rng() % 100) < 12 { p.ride_wall = !p.ride_wall; }
    if (rng() % 100) < 12 { p.strafe_to_wall = !p.strafe_to_wall; }
    p
}

/// 返回 (score, avg_speed, arrival_rate, falls)
fn eval_policies(dir: &str, maps: &[String], cands: &[Policy]) -> Vec<(f32, f32, f32, u32)> {
    let handles: Vec<_> = maps.iter().map(|m| {
        let m = m.clone(); let dir = dir.to_string();
        let cands = cands.to_vec();
        std::thread::spawn(move || -> Vec<(f32, f32, u32, u32, u32)> {
            let g = Geom::load(&format!("{}/{}.geom.txt", dir, &m));
            let p = Phys::default();
            let segs = gen_segs(&g, &m, 24);
            let mut out = vec![];
            for pol in cands.iter() {
                let mut agg = Agg::default();
                for seg in segs.iter() { run_route(&g, &p, pol, seg, &mut agg, false); }
                out.push((agg.vsum, agg.vframes as f32, agg.done, agg.run, agg.fell));
            }
            out
        })
    }).collect();
    let nc = cands.len();
    let mut acc = vec![(0.0f32, 0.0f32, 0u32, 0u32, 0u32); nc];
    for h in handles {
        if let Ok(v) = h.join() {
            for i in 0..nc {
                acc[i].0 += v[i].0; acc[i].1 += v[i].1; acc[i].2 += v[i].2; acc[i].3 += v[i].3; acc[i].4 += v[i].4;
            }
        }
    }
    acc.iter().map(|a| {
        let avg = if a.1 > 0.0 { a.0 / a.1 } else { 0.0 };
        let arr = if a.3 > 0 { a.2 as f32 / a.3 as f32 } else { 0.0 };
        // 分数 = 平均速度 × 到达率 (摔死/卡住都会压到达率)
        (avg * arr, avg, arr, a.4)
    }).collect()
}

fn search(dir: &str, maps: &[String], gens: usize, pop: usize) {
    let mut seed: u64 = 0x5EED1234;
    let mut rng = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); seed >> 17 };
    let mut popv: Vec<Policy> = (0..pop).map(|_| rand_policy(&mut rng)).collect();
    // 第一代掺入当前默认策略, 保证不会比现状差
    popv[0] = dflt_policy();
    popv[1] = Policy { use_wallrun: false, use_slidehop: false, air_strafe: false, ..Default::default() }; // 基线
    let mut best = dflt_policy();
    let mut best_score = 0.0f32;
    let mut hall: Vec<(f32, Policy)> = vec![];
    for gen in 0..gens {
        let res = eval_policies(dir, maps, &popv);
        let mut idx: Vec<usize> = (0..pop).collect();
        idx.sort_by(|&a, &b| res[b].0.partial_cmp(&res[a].0).unwrap_or(std::cmp::Ordering::Equal));
        if res[idx[0]].0 > best_score { best_score = res[idx[0]].0; best = popv[idx[0]]; }
        println!("gen {:2}: best score={:6.1} (speed={:4.0} 到达={:4.1}% 掉落={:3})  当前最优={:6.1}",
            gen, res[idx[0]].0, res[idx[0]].1, res[idx[0]].2 * 100.0, res[idx[0]].3, best_score);
        for &i in idx.iter().take(6) { hall.push((res[i].0, popv[i])); }
        // 下一代: 前 8 名保留 + 变异
        let elites: Vec<Policy> = idx.iter().take(8).map(|&i| popv[i]).collect();
        let scale = 0.35 / (1.0 + gen as f32 * 0.15);
        let mut next: Vec<Policy> = elites.clone();
        while next.len() < pop {
            let parent = &elites[(rng() as usize) % elites.len()];
            next.push(mutate(parent, &mut rng, scale));
        }
        popv = next;
    }
    println!("\n=== 搜索完成 最优 score={:.1} ===", best_score);
    println!("slide_gate={:.0} wall_seek={:.0} wall_near={:.0} kick_cd={:.2} ride_wall={} strafe_to_wall={} air_c={:.1} kick_out={:.2} wall_touch={:.0}",
        best.slide_gate, best.wall_seek, best.wall_near, best.kick_cd, best.ride_wall, best.strafe_to_wall, best.air_c, best.kick_out, best.wall_touch);
    let d = eval_policies(dir, maps, &[Policy::default(), Policy { use_wallrun: false, use_slidehop: false, air_strafe: false, ..Default::default() }, best]);
    println!("对比: 默认 score={:.1} (speed {:.0}, 到达 {:.1}%) | 基线 score={:.1} | 搜索结果 score={:.1} (speed {:.0}, 到达 {:.1}%, 掉落 {})",
        d[0].0, d[0].1, d[0].2 * 100.0, d[1].0, d[2].0, d[2].1, d[2].2 * 100.0, d[2].3);
}



// ================= 战斗口径进化搜索: 只用 16 人满配对局 K/D 打分, 全 23 图 =================
fn combat_score(dir: &str, maps: &[String], cand: &Policy, ref_pol: &Policy, reps: usize, dur: f32) -> (f32, f32, f32) {
    let handles: Vec<_> = maps.iter().map(|m| {
        let m = m.clone(); let dir = dir.to_string(); let c = *cand; let r = *ref_pol;
        std::thread::spawn(move || -> (f32, f32, f32, f32) {
            let g = Geom::load(&format!("{}/{}.geom.txt", dir, &m));
            let mut seed: u64 = 0x1234 ^ (m.len() as u64) * 7919;
            let mut rng = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); seed >> 17 };
            let (mut ka, mut kb, mut va, mut vb) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for _ in 0..reps {
                let o = match_sim(&g, &c, &r, dur, &mut rng, 2);
                ka += o[0]; kb += o[1];
                va += o[4]; vb += o[6];
            }
            (ka, kb, va, vb)
        })
    }).collect();
    let (mut ka, mut kb, mut va, mut vb) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for h in handles { if let Ok((a, b, c, d)) = h.join() { ka += a; kb += b; va += c; vb += d; } }
    (ka / kb.max(1.0), ka, va / (ka + kb).max(1.0))
}

fn combat_search(dir: &str, maps: &[String], gens: usize, pop: usize, reps: usize, dur: f32) {
    let mut seed: u64 = 0xC0BA7u64;
    let mut rng = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); seed >> 17 };
    let reference = Policy::default();
    let mut cands: Vec<Policy> = vec![reference];
    while cands.len() < pop { cands.push(mutate(&reference, &mut rng, 0.35)); }
    println!("=== 战斗口径搜索: {} 图 × {} 代 × {} 个体, 每代每人对局 {} 轮 (16人满配 60s, SweatyAce+真装备) ===",
        maps.len(), gens, pop, reps);
    let mut best = reference; let mut best_score = 0.0f32;
    for g in 0..gens {
        let mut rows: Vec<(f32, f32, usize)> = vec![];
        for (i, c) in cands.iter().enumerate() {
            let (kd, _, _) = combat_score(dir, maps, c, &reference, reps, dur);
            rows.push((kd, 0.0, i));
        }
        rows.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let b = rows[0];
        if b.0 > best_score { best_score = b.0; best = cands[b.2]; }
        println!("[代 {}] 最佳 K/D(vs 默认) = {:.3}   sg={:.0} seek={:.0} near={:.0} ck={:.2} air_c={:.0} kout={:.2} touch={:.0} ride={} sw={}",
            g, b.0, cands[b.2].slide_gate, cands[b.2].wall_seek, cands[b.2].wall_near, cands[b.2].kick_cd,
            cands[b.2].air_c, cands[b.2].kick_out, cands[b.2].wall_touch, cands[b.2].ride_wall as u8, cands[b.2].strafe_to_wall as u8);
        let keep = (pop / 3).max(2);
        let mut next: Vec<Policy> = rows.iter().take(keep).map(|&(_, _, i)| cands[i]).collect();
        while next.len() < pop {
            let base = next[(rng() as usize) % next.len()];
            next.push(mutate(&base, &mut rng, 0.30));
        }
        cands = next;
    }
    println!("\n搜索最优(对默认策略 K/D={:.3}): sg={:.0} seek={:.0} near={:.0} ck={:.2} air_c={:.0} kout={:.2} touch={:.0} ride={} sw={}",
        best_score, best.slide_gate, best.wall_seek, best.wall_near, best.kick_cd, best.air_c, best.kick_out,
        best.wall_touch, best.ride_wall as u8, best.strafe_to_wall as u8);
}

fn dflt_policy() -> Policy {
    let mut p = Policy::default();
    if let Ok(v) = std::env::var("MVSIM_VP") { p.vert_pref = v.parse().unwrap_or(0.0); }
    p
}


// ================= 全图全量网格评估: 一次载图, 四类场地 × 全部候选 =================
fn grid_eval(dir: &str, maps: &[String], cands: &[Policy], want: usize) -> Vec<[f32; 4]> {
    let handles: Vec<_> = maps.iter().map(|m| {
        let m = m.clone(); let dir = dir.to_string(); let cs = cands.to_vec();
        std::thread::spawn(move || -> Vec<[f32; 4]> {
            let g = Geom::load(&format!("{}/{}.geom.txt", dir, &m));
            let p = Phys::default();
            let mut sets: Vec<Vec<Vec<[f32; 3]>>> = vec![];
            for mode in ["flat", "wall", "roof", "indoor"] {
                std::env::set_var("MVSIM_MODE", mode);
                sets.push(gen_segs(&g, &m, want));
            }
            let mut out = vec![[0.0f32; 4]; cs.len()];
            for (ci, pol) in cs.iter().enumerate() {
                for (mi, segs) in sets.iter().enumerate() {
                    let mut agg = Agg::default();
                    for seg in segs.iter() { run_route(&g, &p, pol, seg, &mut agg, false); }
                    let avg = if agg.vframes > 0 { agg.vsum / agg.vframes as f32 } else { 0.0 };
                    let rate = if agg.run > 0 { agg.done as f32 / agg.run as f32 } else { 0.0 };
                    out[ci][mi] = avg * rate;
                }
            }
            out
        })
    }).collect();
    let mut tot = vec![[0.0f32; 4]; cands.len()];
    for h in handles { if let Ok(v) = h.join() { for (i, row) in v.iter().enumerate() { for k in 0..4 { tot[i][k] += row[k]; } } } }
    tot
}

fn main() {
    let dir = std::env::var("MVSIM_DATA").unwrap_or_else(|_| format!("{}/work/tf2-maps/simdata", std::env::var("HOME").unwrap_or_default()));
    let p = Phys::default();
    let mut maps: Vec<String> = std::fs::read_dir(&dir).ok().map(|rd| rd.filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".geom.txt")).map(|n| n.trim_end_matches(".geom.txt").to_string()).collect()).unwrap_or_default();
    maps.sort();

    if let Ok(what) = std::env::var("MVSIM_TITAN") {
        let reps: usize = std::env::var("MVSIM_REPS").ok().and_then(|v| v.parse().ok()).unwrap_or(200);
        match what.as_str() {
            "tt" => { let sk: usize = std::env::var("MVSIM_SK").ok().and_then(|v| v.parse().ok()).unwrap_or(1); titan::titan_tt_batch(&dir, &maps, reps, sk); }
            "tp" => titan::titan_tp_batch(&dir, &maps, reps),
            "rare" => { let n: u64 = std::env::var("MVSIM_N").ok().and_then(|v| v.parse().ok()).unwrap_or(1_000_000); titan::titan_rare(&dir, &maps, n); }
            _ => println!("unknown MVSIM_TITAN={}", what),
        }
        return;
    }


    if std::env::var("MVSIM_FLOW").is_ok() {
        let reps: usize = std::env::var("MVSIM_REPS").ok().and_then(|v| v.parse().ok()).unwrap_or(100);
        let dur: f32 = std::env::var("MVSIM_MATCH_T").ok().and_then(|v| v.parse().ok()).unwrap_or(240.0);
        let mode: usize = std::env::var("MVSIM_GAMEMODE").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        flow::flow_batch(&dir, &maps, reps, mode, dur);
        return;
    }
    if std::env::var("MVSIM_GRID").is_ok() {
        let want: usize = std::env::var("MVSIM_WANT").ok().and_then(|v| v.parse().ok()).unwrap_or(25);
        let mut cands: Vec<Policy> = vec![];
        let mut names: Vec<String> = vec![];
        for vp in [0.75f32, 1.0, 1.3] {
            for sg in [260.0f32, 300.0, 320.0] {
                let mut p = Policy::default();
                p.vert_pref = vp; p.slide_gate = sg;
                cands.push(p); names.push(format!("vp{:.2}_sg{:.0}", vp, sg));
            }
        }
        let t0 = std::time::Instant::now();
        let res = grid_eval(&dir, &maps, &cands, want);
        println!("=== 全图全量网格评估: {} 图 × 四类场地 × 每类 {} 段/图 ({} 组参数) 用时 {:.1}s ===",
            maps.len(), want, cands.len(), t0.elapsed().as_secs_f32());
        println!("{:<14} {:>8} {:>8} {:>8} {:>8} {:>9}", "参数", "flat", "wall", "roof", "indoor", "合计");
        for (i, n) in names.iter().enumerate() {
            let r = res[i];
            println!("{:<14} {:>8.1} {:>8.1} {:>8.1} {:>8.1} {:>9.1}", n, r[0], r[1], r[2], r[3], r[0] + r[1] + r[2] + r[3]);
        }
        return;
    }
    if std::env::var("MVSIM_SEARCH").is_ok() {
        let gens: usize = std::env::var("MVSIM_GENS").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
        let pop: usize = std::env::var("MVSIM_POP").ok().and_then(|v| v.parse().ok()).unwrap_or(24);
        search(&dir, &maps, gens, pop);
        return;
    }
    if std::env::var("MVSIM_VERIFY").is_ok() {
        // 复验搜索结果: 最优候选 vs 当前默认 / 基线, 23 图 × 大样本
        let reps: usize = std::env::var("MVSIM_REPS").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
        let dur: f32 = std::env::var("MVSIM_MATCH_T").ok().and_then(|v| v.parse().ok()).unwrap_or(60.0);
        let best = Policy { slide_gate: 324.0, wall_seek: 270.0, wall_near: 143.0, kick_cd: 0.60, air_c: 19.0,
                            kick_out: 0.36, wall_touch: 53.0, ride_wall: true, strafe_to_wall: false, ..Default::default() };
        let base = Policy { use_wallrun: false, use_slidehop: false, air_strafe: false, ..Default::default() };
        let (kd1, ka1, sp1) = combat_score(&dir, &maps, &best, &Policy::default(), reps, dur);
        let (kd2, ka2, sp2) = combat_score(&dir, &maps, &best, &base, reps, dur);
        println!("=== 复验 (23 图 × {} 轮 16 人对局) ===", reps);
        println!("  候选 vs 当前默认:   K/D = {:.3}  击杀 {:.0}  均速 {:.0}", kd1, ka1, sp1);
        println!("  候选 vs 基线只冲刺: K/D = {:.3}  击杀 {:.0}  均速 {:.0}", kd2, ka2, sp2);
        return;
    }
    if std::env::var("MVSIM_CSEARCH").is_ok() {
        let gens: usize = std::env::var("MVSIM_GENS").ok().and_then(|v| v.parse().ok()).unwrap_or(6);
        let pop: usize = std::env::var("MVSIM_POP").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
        let reps: usize = std::env::var("MVSIM_REPS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
        let dur: f32 = std::env::var("MVSIM_MATCH_T").ok().and_then(|v| v.parse().ok()).unwrap_or(60.0);
        combat_search(&dir, &maps, gens, pop, reps, dur);
        return;
    }
    if std::env::var("MVSIM_MATCH").is_ok() {
        let reps: usize = std::env::var("MVSIM_REPS").ok().and_then(|v| v.parse().ok()).unwrap_or(6);
        let dur: f32 = std::env::var("MVSIM_MATCH_T").ok().and_then(|v| v.parse().ok()).unwrap_or(45.0);
        match_batch(&dir, &maps, reps, dur);
        return;
    }
    if std::env::var("MVSIM_COMBAT").is_ok() {
        let n: usize = std::env::var("MVSIM_DUELS").ok().and_then(|v| v.parse().ok()).unwrap_or(200);
        combat_batch(&dir, &maps, n);
        return;
    }
    if std::env::var("MVSIM_BAKE").is_ok() {
        let out = std::env::var("MVSIM_OUT").unwrap_or_else(|_| "/home/xiyin/work/tf2bot-tune/routes_v75_tiered.jsonl".into());
        let per: usize = std::env::var("MVSIM_PER").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
        println!("=== 烘焙 5 档高级机动路线 ({} 图, 每档 {} 条) ===", maps.len(), per);
        bake_all_maps(&dir, &maps, &out, per);
        return;
    }
    let policies = policy_list();
    println!("=== mvsim v7.3 真实地图 · 模式={} ===", std::env::var("MVSIM_MODE").unwrap_or_else(|_| "flat".into()));
    println!("地图(真实几何): {} 张", maps.len());
    println!("物理常量(游戏文件): sprint={} jump={} grav={} air={}/cap{} wallrun={}@{} 蹬跳{}/{} 时长{}s slide_decay={}",
        p.sprint, p.jump_vel, p.gravity, p.air_accel, p.air_cap, p.wallrun_cap, p.wallrun_accel, p.walljump_up, p.walljump_out, p.wallrun_limit, p.slide_decay);

    // 一张图一个线程, 拉满 CPU
    let handles: Vec<_> = maps.iter().map(|m| {
        let m = m.clone();
        let dir = dir.clone();
        std::thread::spawn(move || -> (String, Vec<Agg>, usize, usize) {
            let p = Phys::default();
            let pols = policy_list();
            let g = Geom::load(&format!("{}/{}.geom.txt", dir, &m));
            let segs = gen_segs(&g, &m, 60);
            let mut aggs: Vec<Agg> = pols.iter().map(|_| Agg::default()).collect();
            for seg in segs.iter() {
                for (pi, (_, pol)) in pols.iter().enumerate() {
                    run_route(&g, &p, pol, seg, &mut aggs[pi], false);
                }
            }
            (format!("{} 墙{} 地面{} 段{}", m, g.walls.len(), g.floor.len(), segs.len()), aggs, segs.len(), g.floor.len())
        })
    }).collect();

    let mut totals: Vec<Agg> = policies.iter().map(|_| Agg::default()).collect();
    let mut total_segs = 0usize;
    for h in handles {
        match h.join() {
            Ok((desc, aggs, n, _)) => {
                println!("  {}", desc);
                total_segs += n;
                for i in 0..totals.len() { totals[i].merge(&aggs[i]); }
            }
            Err(_) => println!("  线程崩了"),
        }
    }

    println!("\n=== 排行榜 ({} 段真实几何位移 × {} 策略) ===", total_segs, policies.len());
    println!("{:<30} {:>8} {:>8} {:>9} {:>6} {:>8} {:>8} {:>8}", "策略", "平均速度", "峰值", "到达", "掉落", "卡住帧%", "蹲地帧%", "墙跑帧%");
    let mut order: Vec<usize> = (0..policies.len()).collect();
    order.sort_by(|&a, &b| {
        let va = if totals[a].vframes > 0 { totals[a].vsum / totals[a].vframes as f32 } else { 0.0 };
        let vb = if totals[b].vframes > 0 { totals[b].vsum / totals[b].vframes as f32 } else { 0.0 };
        vb.partial_cmp(&va).unwrap_or(std::cmp::Ordering::Equal)
    });
    for i in order {
        let a = &totals[i];
        let avg = if a.vframes > 0 { a.vsum / a.vframes as f32 } else { 0.0 };
        let slowp = 100.0 * a.slow as f32 / a.vframes.max(1) as f32;
        let duckp = 100.0 * a.duck as f32 / a.frames.max(1) as f32;
        let wrp = 100.0 * a.wr as f32 / a.frames.max(1) as f32;
        println!("{:<30} {:>8.0} {:>8.0} {:>7}/{} {:>6} {:>8.1}% {:>8.1}% {:>8.1}%",
            policies[i].0, avg, a.vmax, a.done, a.run, a.fell, slowp, duckp, wrp);
    }
}
