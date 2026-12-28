// bp-ort v5.5 — 铁驭蹭墙跳（Wall-kick）与蹭墙爬（Wall-climb / 高台翻越）模块

#[derive(Debug, Clone, Copy)]
pub struct WallHit {
    pub dist: f32,
    pub normal_xy: [f32; 2], // 指向墙外侧的单位法线
}

#[derive(Debug, Clone, Copy)]
pub struct ParkourContext {
    pub now: f32,
    pub is_titan: bool,
    pub on_ground: bool,
    pub is_wallrunning: bool,
    pub speed_xy: f32,
    pub self_pos: [f32; 3],
    pub goal_pos: [f32; 3],
    pub wall_left: Option<WallHit>,
    pub wall_right: Option<WallHit>,
    pub wall_front: Option<WallHit>,
    pub stuck_time: f32,
    pub wants_fast_traverse: bool, // 跑图/转点/绕后/追泰坦
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ParkourCmdOutput {
    pub active: bool,
    pub trigger_jump: bool,
    pub force_crouch_release: bool,
    pub move_xy: Option<[f32; 2]>, // 朝向墙外推开 + 前向保留动量
    pub yaw_bias_deg: f32,
}

#[derive(Debug, Clone, Default)]
pub struct WallParkourState {
    pub wall_contact_start: Option<f32>,
    pub last_wall_kick_time: f32,
    pub last_climb_jump_time: f32,
    pub last_wall_side: i8, // -1 左墙, +1 右墙, 0 无
}

impl WallParkourState {
    pub fn tick(&mut self, ctx: ParkourContext) -> ParkourCmdOutput {
        // 泰坦不执行铁驭蹭墙逻辑
        if ctx.is_titan {
            self.wall_contact_start = None;
            return ParkourCmdOutput::default();
        }

        let dz_to_goal = ctx.goal_pos[2] - ctx.self_pos[2];
        let want_climb = dz_to_goal > 85.0 || (ctx.stuck_time > 0.35 && ctx.wall_front.is_some());

        // 1. 蹭墙爬（Wall-climb / 高台翻越）
        if want_climb {
            if let Some(front) = ctx.wall_front {
                if front.dist <= 62.0 && ctx.now - self.last_climb_jump_time >= 0.24 {
                    self.last_climb_jump_time = ctx.now;
                    // 若左右也有墙，做轻微交替蹬墙爬升
                    let side_push = if let Some(l) = ctx.wall_left {
                        if l.dist < 58.0 { Some(l.normal_xy) } else { None }
                    } else if let Some(r) = ctx.wall_right {
                        if r.dist < 58.0 { Some(r.normal_xy) } else { None }
                    } else {
                        None
                    };

                    let move_xy = if let Some(n) = side_push {
                        let tx = -front.normal_xy[0] * 0.75 + n[0] * 0.45;
                        let ty = -front.normal_xy[1] * 0.75 + n[1] * 0.45;
                        let len = (tx * tx + ty * ty).sqrt().max(1.0);
                        [tx / len, ty / len]
                    } else {
                        [-front.normal_xy[0], -front.normal_xy[1]]
                    };

                    return ParkourCmdOutput {
                        active: true,
                        trigger_jump: true,
                        force_crouch_release: true,
                        move_xy: Some(move_xy),
                        yaw_bias_deg: 0.0,
                    };
                }
            }
        }

        // 2. 蹭墙跳（Wall-kick）：滑墙 0.08~0.26s 后蹬墙加速，保留动量
        let near_side = match (ctx.wall_left, ctx.wall_right) {
            (Some(l), Some(r)) => {
                if l.dist <= r.dist { Some((-1i8, l)) } else { Some((1i8, r)) }
            }
            (Some(l), None) => Some((-1i8, l)),
            (None, Some(r)) => Some((1i8, r)),
            (None, None) => None,
        };

        let Some((side, hit)) = near_side else {
            self.wall_contact_start = None;
            return ParkourCmdOutput::default();
        };

        // 仅在移动速度足够、且不是站在小死角里发呆时蹭墙
        if hit.dist > 54.0 || ctx.speed_xy < 185.0 || (!ctx.wants_fast_traverse && !ctx.is_wallrunning) {
            self.wall_contact_start = None;
            return ParkourCmdOutput::default();
        }

        // 如果已经在地面但紧贴墙并想加速，先起跳上墙
        if ctx.on_ground && !ctx.is_wallrunning && ctx.now - self.last_wall_kick_time > 0.55 {
            self.wall_contact_start = Some(ctx.now);
            self.last_wall_side = side;
            return ParkourCmdOutput {
                active: true,
                trigger_jump: true,
                force_crouch_release: true,
                move_xy: None,
                yaw_bias_deg: (side as f32) * -8.0,
            };
        }

        // 贴墙计时
        let start = *self.wall_contact_start.get_or_insert(ctx.now);
        let contact_dur = ctx.now - start;

        // 贴墙 0.10~0.28s 之间或刚换到另一面墙 -> 立刻蹭墙跳推出去
        let switched_wall = self.last_wall_side != 0 && self.last_wall_side != side;
        if (ctx.is_wallrunning && (contact_dur >= 0.10 || switched_wall))
            && ctx.now - self.last_wall_kick_time >= 0.22
        {
            self.last_wall_kick_time = ctx.now;
            self.last_wall_side = side;
            self.wall_contact_start = None;

            // 目标方向 + 墙法线外推（经典 Source wall-kick 加速向量）
            let gx = ctx.goal_pos[0] - ctx.self_pos[0];
            let gy = ctx.goal_pos[1] - ctx.self_pos[1];
            let glen = (gx * gx + gy * gy).sqrt().max(1.0);
            let mx = (gx / glen) * 0.72 + hit.normal_xy[0] * 0.68;
            let my = (gy / glen) * 0.72 + hit.normal_xy[1] * 0.68;
            let mlen = (mx * mx + my * my).sqrt().max(1.0);

            return ParkourCmdOutput {
                active: true,
                trigger_jump: true,
                force_crouch_release: true,
                move_xy: Some([mx / mlen, my / mlen]),
                // 略微向墙外甩视角，像真人一样 air-strafe
                yaw_bias_deg: (side as f32) * 14.0,
            };
        }

        ParkourCmdOutput::default()
    }
}
