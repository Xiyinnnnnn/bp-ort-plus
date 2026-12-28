// bp-ort v5.6 — 北极星视野被挡时主动找点位模块（横移探头 / VTOL 升空 / 超时换线）
// 目标：LOS 被挡时绝不原地死瞄墙；全程维持磁轨炮蓄力，露出视野即高伤出手。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NorthstarRepoMode {
    HasLos,
    PeekLeft,
    PeekRight,
    VtolHoverPeek,
    RelocateFlank,
}

#[derive(Debug, Clone, Copy)]
pub struct NorthstarRepoCtx {
    pub now: f32,
    pub is_northstar: bool,
    pub has_los_now: bool,
    pub los_left_160_ok: bool,
    pub los_right_160_ok: bool,
    pub los_left_280_ok: bool,
    pub los_right_280_ok: bool,
    /// 从当前位置抬高到 VTOL 悬停高度（约 +255u）能否打通 LOS
    pub los_vtol_high_ok: bool,
    pub vtol_ready: bool,
    pub dash_ready: bool,
    pub self_hp_ratio: f32,
    pub visible_enemy_titans: u8,
    pub self_pos: [f32; 3],
    pub target_pos: [f32; 3],
    pub preferred_flank_sign: f32, // +1.0 或 -1.0，来自小队分工或上次成功侧
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NorthstarRepoOutput {
    pub active: bool,
    pub mode: Option<NorthstarRepoMode>,
    pub move_xy: [f32; 2],
    pub trigger_dash: bool,
    pub trigger_vtol_hover: bool,
    /// 找点位期间继续保持 Zoom 蓄力并清空 Attack（配合 v5.3 蓄力覆写）
    pub keep_railgun_charging: bool,
    pub clear_attack: bool,
}

#[derive(Debug, Clone)]
pub struct NorthstarRepoState {
    pub los_blocked_since: Option<f32>,
    pub last_mode: NorthstarRepoMode,
    pub relocate_dir_sign: f32,
    pub last_switch_time: f32,
}

impl Default for NorthstarRepoState {
    fn default() -> Self {
        Self {
            los_blocked_since: None,
            last_mode: NorthstarRepoMode::HasLos,
            relocate_dir_sign: 1.0,
            last_switch_time: -999.0,
        }
    }
}

impl NorthstarRepoState {
    pub fn tick(&mut self, ctx: NorthstarRepoCtx) -> NorthstarRepoOutput {
        if !ctx.is_northstar {
            return NorthstarRepoOutput::default();
        }

        // 有视野：重置阻塞计时，交还常规射击与蓄力逻辑
        if ctx.has_los_now {
            self.los_blocked_since = None;
            self.last_mode = NorthstarRepoMode::HasLos;
            return NorthstarRepoOutput::default();
        }

        let blocked_start = *self.los_blocked_since.get_or_insert(ctx.now);
        let blocked_dur = (ctx.now - blocked_start).max(0.0);

        let dx = ctx.target_pos[0] - ctx.self_pos[0];
        let dy = ctx.target_pos[1] - ctx.self_pos[1];
        let dist = (dx * dx + dy * dy).sqrt().max(1.0);
        let fwd_x = dx / dist;
        let fwd_y = dy / dist;
        // 垂直右侧单位向量（Source Z-up，右 = (fwd_y, -fwd_x)，左 = (-fwd_y, fwd_x)）
        let right_x = fwd_y;
        let right_y = -fwd_x;
        let left_x = -fwd_y;
        let left_y = fwd_x;

        // 1. 优先尝试 VTOL 升空过矮掩体（血量安全且不被多泰坦集火）
        let safe_to_hover = ctx.vtol_ready
            && ctx.los_vtol_high_ok
            && ctx.self_hp_ratio >= 0.35
            && ctx.visible_enemy_titans <= 1;

        if safe_to_hover && blocked_dur >= 0.25 && blocked_dur <= 2.2 {
            self.last_mode = NorthstarRepoMode::VtolHoverPeek;
            // 升空同时略微横移，避免垂直原地当活靶子
            let s = if ctx.preferred_flank_sign >= 0.0 { 1.0 } else { -1.0 };
            return NorthstarRepoOutput {
                active: true,
                mode: Some(NorthstarRepoMode::VtolHoverPeek),
                move_xy: [right_x * s * 0.45, right_y * s * 0.45],
                trigger_dash: false,
                trigger_vtol_hover: true,
                keep_railgun_charging: true,
                clear_attack: true,
            };
        }

        // 2. 横移探头拉视野（左右探测 160u 优先于 280u）
        let left_score = (if ctx.los_left_160_ok { 2.0 } else { 0.0 })
            + (if ctx.los_left_280_ok { 1.0 } else { 0.0 })
            + (if ctx.preferred_flank_sign < 0.0 { 0.25 } else { 0.0 });
        let right_score = (if ctx.los_right_160_ok { 2.0 } else { 0.0 })
            + (if ctx.los_right_280_ok { 1.0 } else { 0.0 })
            + (if ctx.preferred_flank_sign >= 0.0 { 0.25 } else { 0.0 });

        if blocked_dur < 1.5 && (left_score >= 1.0 || right_score >= 1.0) {
            let pick_left = left_score > right_score;
            let (mode, mx, my) = if pick_left {
                (NorthstarRepoMode::PeekLeft, left_x, left_y)
            } else {
                (NorthstarRepoMode::PeekRight, right_x, right_y)
            };
            let need_wide_dash = if pick_left {
                !ctx.los_left_160_ok && ctx.los_left_280_ok
            } else {
                !ctx.los_right_160_ok && ctx.los_right_280_ok
            };
            self.last_mode = mode;

            return NorthstarRepoOutput {
                active: true,
                mode: Some(mode),
                move_xy: [mx, my],
                trigger_dash: ctx.dash_ready && need_wide_dash && blocked_dur > 0.2,
                trigger_vtol_hover: false,
                keep_railgun_charging: true,
                clear_attack: true,
            };
        }

        // 3. 死角超时（>= 1.5s）或左右都没视野 -> 主动换侧翼/保持狙击距离，绝不直冲贴脸
        if ctx.now - self.last_switch_time > 2.5 {
            self.relocate_dir_sign = if ctx.preferred_flank_sign >= 0.0 { 1.0 } else { -1.0 };
            self.last_switch_time = ctx.now;
        }
        self.last_mode = NorthstarRepoMode::RelocateFlank;

        // 距离调节：太近(<750u)边退边绕，太远(>1450u)斜前推进找新枪线
        let radial = if dist < 750.0 {
            -0.45
        } else if dist > 1450.0 {
            0.35
        } else {
            0.05
        };
        let sx = right_x * self.relocate_dir_sign;
        let sy = right_y * self.relocate_dir_sign;
        let mx = sx * 0.90 + fwd_x * radial;
        let my = sy * 0.90 + fwd_y * radial;
        let mlen = (mx * mx + my * my).sqrt().max(1.0);

        NorthstarRepoOutput {
            active: true,
            mode: Some(NorthstarRepoMode::RelocateFlank),
            move_xy: [mx / mlen, my / mlen],
            trigger_dash: ctx.dash_ready && blocked_dur > 1.6,
            trigger_vtol_hover: false,
            keep_railgun_charging: true,
            clear_attack: true,
        }
    }
}
