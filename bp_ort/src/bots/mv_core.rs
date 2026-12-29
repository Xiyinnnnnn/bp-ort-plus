// 机动判定**纯逻辑核** —— 零引擎依赖, DLL 和离线仿真共用同一份代码 (不许各写一套)。
//
// DLL 侧: bots/cmds/mobility_v7.rs 用真实 trace 填 `In`, 把 `Out` 写进 CUserCmd。
// 仿真侧: tools/mvsim 用模拟世界填 `In`, 把 `Out` 喂给模拟物理。
//
// 口径 (唯一, 实机可测):
//   冲刺 260  (pilot_mp sprintspeed, 已在游戏内确认)
//   激素 ×1.3 = 338
//   墙跑 ≈ 420 / 蹬墙叠速 / 钩爪脱钩 620 / 捏雷爆发

pub const ST_SPRINT: u8 = 0;
pub const ST_APPROACH: u8 = 1;
pub const ST_WALLJUMP: u8 = 2;
pub const ST_WALLRUN: u8 = 3;
pub const ST_AIRSTRAFE: u8 = 4;
pub const ST_SLIDEHOP: u8 = 5;
pub const ST_DUCK_LOW: u8 = 6;

// ---- 可选策略 (批量对比用; DLL 用 Policy::default() = 当前最优) ----
#[derive(Clone, Copy)]
pub struct Policy {
    pub use_wallrun: bool,
    pub ride_wall: bool,      // true: 贴住一路跑 / false: 每 kick_cd 蹬一脚(旧行为)
    pub use_slidehop: bool,
    pub air_strafe: bool,
    pub strafe_to_wall: bool, // 空中朝侧墙侧移去接墙
    pub slide_gate: f32,   // 滑铲跳速度门
    pub wall_seek: f32,    // 多远开始找墙
    pub wall_near: f32,    // 多近起跳上墙
    pub kick_cd: f32,      // 蹬墙间隔
    pub air_c: f32,        // 空中侧移前向偏置 (wishspeed 前向分量, Source 空中加速只认侧向)
    pub kick_out: f32,     // 蹬墙时"离墙外推"的权重 (另一路是目标方向)
    pub wall_touch: f32,   // 空中算贴墙的距离
    pub vert_pref: f32,    // v7.10 垂直偏好 0..1: 越大越爱墙跑/上高处 (楼顶/墙/室内)
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            use_wallrun: true,
            ride_wall: true,
            use_slidehop: true,
            air_strafe: true,
            strafe_to_wall: true,
            // v7.7: 由 23 真实图 × 进化搜索(平跑道 + 墙走廊 两口径) 收敛出的折中参数
            //   平跑道最优: sg279 seek290 near113 ck0.35 ride0 air_c25.7 kout0.55 touch91  (score 331.9 vs 旧默认 308.6)
            //   墙走廊最优: sg325 seek262 near128 ck0.48 ride1 air_c15.5 kout0.77 touch73  (score 255.3 vs 214.4)
            slide_gate: 300.0, // v7.7 全图扫描确认: 320 总分最高 (250 会提速到 410u/s 但到达率掉到 70%/51%)
            wall_seek: 275.0,
            wall_near: 120.0,
            kick_cd: 0.40,
            air_c: 20.0,
            kick_out: 0.66,
            wall_touch: 82.0,
            vert_pref: 1.3, // v7.10 垂直偏好(楼顶/墙/室内): 全图四类场地总分 1133→1226 (+8%)
        }
    }
}

pub const SLIDE_GATE: f32 = 320.0; // 滑铲跳门槛: 冲刺 260 过不去, 必须靠加速技巧顶上来
pub const WALL_NEAR: f32 = 95.0; // 起跳上墙距离
pub const WALL_SEEK: f32 = 260.0; // 主动找墙距离
pub const WALL_TOUCH: f32 = 64.0; // 空中"贴住墙"判据
pub const KICK_CD: f32 = 0.18; // 蹬墙间隔
pub const KICK_AFTER: f32 = 0.05; // 贴墙多久后可以蹬

#[derive(Clone, Copy, Default)]
pub struct In {
    pub now: f32,
    pub px: f32,
    pub py: f32,
    pub vx: f32,
    pub vy: f32,
    pub on_ground: bool,
    pub yaw_deg: f32,
    pub goal_x: f32,
    pub goal_y: f32,
    /// 左右探墙距离, 探不到给 WALL_SEEK 以上 (如 f32::MAX)
    pub wall_left: f32,
    pub wall_right: f32,
    pub head_blocked: bool,
    pub ahead_blocked: bool, // 正前方 110u 有障碍(门框/箱子) → 不许把身子往侧墙压
    pub no_jump: bool,
    /// 是否允许跳跃/近战等动作被占用 (例如钩爪拉拽期间)
    pub grapple_busy: bool,
}

#[derive(Clone, Copy, Default)]
pub struct Out {
    pub jump: bool,
    pub duck: bool,
    pub speed: bool,
    pub forward: bool,
    pub move_x: f32,
    pub move_y: f32,
    pub yaw_delta: f32,
    pub state: u8,
}

#[derive(Clone, Copy, Default)]
pub struct State {
    pub wall_since: f32,
    pub kick_next: f32,
    pub kicks: u32,
    pub hops: u32,
    pub state: u8,
    pub log_next: f32,
}

pub fn world_to_local(wx: f32, wy: f32, yaw_deg: f32) -> (f32, f32) {
    let (s, c) = yaw_deg.to_radians().sin_cos();
    (wx * c + wy * s, wx * s - wy * c)
}

pub fn step(st: &mut State, i: &In, p: &Policy) -> Out {
    let mut o = Out::default();
    let speed_xy = (i.vx * i.vx + i.vy * i.vy).sqrt();

    let gx = i.goal_x - i.px;
    let gy = i.goal_y - i.py;
    let glen = (gx * gx + gy * gy).sqrt().max(1.0);
    let gdir = [gx / glen, gy / glen];

    let yr = i.yaw_deg.to_radians();
    let (sy, cy) = yr.sin_cos();
    let left = [-sy, cy];
    let right = [sy, -cy];

    // 最近侧墙: (side 左-1/右+1, 距离, 指向墙的世界方向)
    let wseek = if p.use_wallrun { p.wall_seek * (1.0 + 0.35 * p.vert_pref) } else { -1.0 };
    let side = if i.wall_left <= i.wall_right {
        if i.wall_left <= wseek { Some((-1i8, i.wall_left, left)) } else { None }
    } else if i.wall_right <= wseek {
        Some((1i8, i.wall_right, right))
    } else {
        None
    };

    let vdir = if speed_xy > 40.0 { [i.vx / speed_xy, i.vy / speed_xy] } else { gdir };
    let align = vdir[0] * gdir[0] + vdir[1] * gdir[1];
    let cross = vdir[0] * gdir[1] - vdir[1] * gdir[0];
    let turn = if cross > 0.0 { 1.0 } else { -1.0 };

    let can_jump = !i.no_jump && !i.grapple_busy;

    if i.on_ground {
        if i.head_blocked {
            o.duck = true;
            o.forward = true;
            o.speed = true;
            o.move_x = 1.0;
            o.state = ST_DUCK_LOW;
        } else if p.use_slidehop
            && speed_xy >= {
                // v7.13 大平地滑铲跳: 两侧开阔 (>350u 没墙) 时门槛降 70 → 冲刺 260 也能起链
                // (用户: "大平地还不用滑铲跳, 我都有用几次"; 窄走廊保持高门, 免得高速冲出去摔)
                let open_flat = i.wall_left > 350.0 && i.wall_right > 350.0 && !i.ahead_blocked;
                if open_flat { (p.slide_gate - 50.0).max(200.0) } else { p.slide_gate }
            }
            && align > 0.25
            && can_jump
        {
            // 滑铲跳: 着地当帧跳 + 一帧短蹲, 地面摩擦一点不吃
            o.jump = true;
            o.duck = true;
            o.forward = true;
            o.speed = true;
            o.move_x = 1.0;
            st.hops = st.hops.saturating_add(1);
            o.state = ST_SLIDEHOP;
        } else if let Some((s, d, _wd)) = side {
            if d <= p.wall_near && can_jump && glen > 200.0 && align > 0.10 && !i.ahead_blocked {
                o.jump = true;
                o.forward = true;
                o.speed = true;
                o.move_x = 1.0;
                o.move_y = s as f32 * 0.85;
                st.wall_since = i.now;
                st.kick_next = i.now + KICK_AFTER;
                o.state = ST_WALLJUMP;
            } else if d <= p.wall_seek * (1.0 + 0.35 * p.vert_pref) && glen > 450.0 * (1.0 - 0.80 * p.vert_pref) && align > -0.2 && !i.ahead_blocked {
                o.forward = true;
                o.speed = true;
                o.move_x = 1.0;
                o.move_y = s as f32 * 0.9;
                o.state = ST_APPROACH;
            } else {
                o = sprint();
            }
        } else {
            o = sprint();
        }
    } else {
        match side {
            Some((s, d, wdir)) if d <= p.wall_touch * (1.0 + 0.35 * p.vert_pref) && can_jump => {
                // v7.3 关键: 墙跑时**必须沿墙切线跑**, 不能朝目标方向冲 (目标常在墙后面 → 顶着墙原地不动)。
                // 切线两条, 取与目标同向那条; 再轻压墙 0.15 保持接触。
                let t1 = [-wdir[1], wdir[0]];
                let dot = t1[0] * gdir[0] + t1[1] * gdir[1];
                let sg = if dot >= 0.0 { 1.0 } else { -1.0 };
                let mx = t1[0] * sg - wdir[0] * 0.15;
                let my = t1[1] * sg - wdir[1] * 0.15;
                let (lx, ly) = world_to_local(mx, my, i.yaw_deg);
                o.forward = true;
                o.speed = true;
                o.move_x = lx;
                o.move_y = ly;
                let _ = s;
                // v7.1 关键: **贴住就一路跑下去**, 不要每 0.18s 就蹬一脚。
                // TF2 墙跑是"贴着墙就一直跑", 只在「要改方向 / 墙到头 / 要拔高」才蹬。
                // 旧版每 0.18s 强制蹬 → 仿真里墙跑只占 8.7% 帧, 速度刚要堆起来就自己跳下来。
                // 现在只在「目标方向与墙切向明显不一致 (夹角>55°=要拐)」或「贴墙超 1.2s」才蹬。
                let dur = i.now - st.wall_since;
                // v7.5 室内走廊: 两侧都是墙(150u 内) → 每 0.45s 蹬到对面墙, 左右交替闪避
                let both_walls = i.wall_left <= 150.0 && i.wall_right <= 150.0;
                if both_walls && dur > 0.45 && i.now >= st.kick_next {
                    let (lx, ly) = world_to_local(-wdir[0] * 1.0 + gdir[0] * 0.55, -wdir[1] * 1.0 + gdir[1] * 0.55, i.yaw_deg);
                    o.move_x = lx;
                    o.move_y = ly;
                    o.jump = true;
                    st.kick_next = i.now + 0.18;
                    st.wall_since = i.now;
                    st.kicks = st.kicks.saturating_add(1);
                    o.state = ST_WALLRUN;
                    return o;
                }
                // v7.4 墙跑原地僵死: 沿切线也跑不动 (速度<120 且贴墙 >0.35s) → 立刻蹬出去, 并锁定 0.35s 不许再吸墙
                if dur > 0.35 && speed_xy < 120.0 {
                    let (lx, ly) = world_to_local(-wdir[0] * 1.0 + gdir[0] * 0.3, -wdir[1] * 1.0 + gdir[1] * 0.3, i.yaw_deg);
                    o.move_x = lx;
                    o.move_y = ly;
                    o.jump = true;
                    st.kick_next = i.now + 0.35;
                    st.kicks = st.kicks.saturating_add(1);
                    o.state = ST_WALLRUN;
                    return o;
                }
                let wall_dot = gdir[0] * (-wdir[0]) + gdir[1] * (-wdir[1]); // 目标与"离墙方向"的点积
                // 只在「目标确实在墙那一侧之外 (夹角>55°)」才蹬; 直线通路上一直贴着跑 (去掉 1.2s 超时)
                let want_turn_off = if p.ride_wall { wall_dot > 0.57 } else { true };
                let _ = wall_dot;
                if want_turn_off && dur >= KICK_AFTER && i.now >= st.kick_next {
                    let mx = gdir[0] * (1.0 - p.kick_out) - wdir[0] * p.kick_out * 1.4;
                    let my = gdir[1] * (1.0 - p.kick_out) - wdir[1] * p.kick_out * 1.4;
                    let (lx, ly) = world_to_local(mx, my, i.yaw_deg);
                    o.move_x = lx.max(0.2);
                    o.move_y = ly.clamp(-1.0, 1.0);
                    o.jump = true;
                    st.kick_next = i.now + p.kick_cd;
                    st.wall_since = i.now;
                    st.kicks = st.kicks.saturating_add(1);
                }
                o.state = ST_WALLRUN;
            }
            _ => {
                // 空中纯侧移: wishdir 贴速度切线, 视角缓转朝目标
                let c = if p.air_strafe { (p.air_c / speed_xy.max(150.0)).clamp(0.0, 0.45) } else { 0.0 };
                o.forward = true;
                o.speed = true;
                o.move_x = c;
                let to_wall = if p.strafe_to_wall {
                    match side {
                        Some((s, d, _)) if d <= p.wall_seek => s as f32,
                        _ => -turn,
                    }
                } else {
                    -turn
                };
                o.move_y = to_wall;
                o.yaw_delta = ((360.0 / speed_xy.max(150.0)) * turn).clamp(-2.5, 2.5);
                o.state = ST_AIRSTRAFE;
            }
        }
    }

    if o.state != st.state {
        st.state = o.state;
    }
    o
}

fn sprint() -> Out {
    Out { forward: true, speed: true, move_x: 1.0, state: ST_SPRINT, ..Default::default() }
}
