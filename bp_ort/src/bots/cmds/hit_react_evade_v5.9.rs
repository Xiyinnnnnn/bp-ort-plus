// bp-ort v5.9 — 被枪打中后的拟人走位与反击模块（先扭身位保命 -> 平滑甩枪反击/残血撤掩体）

#[derive(Debug, Clone, Copy)]
pub struct HitReactCtx {
    pub now: f32,
    pub is_titan: bool,
    pub self_pos: [f32; 3],
    pub self_hp_ratio: f32,
    pub current_yaw: f32,
    pub dash_ready: bool,
    pub has_los_to_attacker: bool,
    pub nearest_cover_dir: Option<[f32; 2]>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HitReactOutput {
    pub active: bool,
    /// 先打断敌人准星的横向/躲避移动方向
    pub move_xy: Option<[f32; 2]>,
    pub trigger_jump: bool,
    pub trigger_crouch_dip: bool,
    pub trigger_titan_dash: bool,
    /// 希望朝向的平滑甩枪目标角（交给外层按 max_turn_deg_per_sec 限速转过去，严禁 1 帧瞬移锁头）
    pub desired_yaw: Option<f32>,
    pub max_turn_deg_per_sec: f32,
    pub prefer_evade_over_duel: bool,
    pub request_escape_tactical: bool, // 残血挨打可触发兴奋剂/相位转移
}

#[derive(Debug, Clone)]
pub struct HitReactState {
    pub last_hit_time: f32,
    pub reaction_ready_time: f32,
    pub evade_until: f32,
    pub attacker_pos: Option<[f32; 3]>,
    pub strafe_sign: f32,
    pub flick_jitter_deg: f32,
    pub recent_damage_sum: f32,
    rng_state: u64,
}

impl HitReactState {
    pub fn new(bot_seed: u64) -> Self {
        Self {
            last_hit_time: -999.0,
            reaction_ready_time: -999.0,
            evade_until: -999.0,
            attacker_pos: None,
            strafe_sign: 1.0,
            flick_jitter_deg: 0.0,
            recent_damage_sum: 0.0,
            rng_state: bot_seed.wrapping_mul(0x94D0_49BB_1331_11EB) ^ 0xBF58_476D,
        }
    }

    #[inline]
    fn next_f32(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        ((x >> 40) as f32) / ((1u32 << 24) as f32)
    }

    /// 受到枪击/爆炸伤害时调用
    pub fn on_damaged(&mut self, now: f32, attacker_pos: Option<[f32; 3]>, damage: f32, is_titan: bool) {
        if now - self.last_hit_time > 1.2 {
            self.recent_damage_sum = 0.0;
        }
        self.recent_damage_sum += damage;

        // 刚受击时的短反应窗口（0.09~0.17s），避免 1 帧像机器人瞬间回头
        if now - self.last_hit_time > 0.45 {
            let react_delay = 0.09 + self.next_f32() * 0.08;
            self.reaction_ready_time = now + react_delay;
            // 随机切换左右扭身方向，打破固定往左/往右的套路
            self.strafe_sign = if self.next_f32() < 0.5 { 1.0 } else { -1.0 };
            // 尚未目视确认前的首次回头误差 ±6°~±11°
            let sign = if self.next_f32() < 0.5 { 1.0 } else { -1.0 };
            self.flick_jitter_deg = sign * (6.0 + self.next_f32() * 5.0);
        }

        self.last_hit_time = now;
        self.evade_until = now + if is_titan { 0.95 } else { 0.85 };
        if attacker_pos.is_some() {
            self.attacker_pos = attacker_pos;
        }
    }

    /// 每帧在常规走位与瞄准层调用
    pub fn tick(&mut self, ctx: HitReactCtx) -> HitReactOutput {
        if ctx.now > self.evade_until {
            return HitReactOutput::default();
        }

        let Some(apos) = self.attacker_pos else {
            return HitReactOutput::default();
        };

        let dx = apos[0] - ctx.self_pos[0];
        let dy = apos[1] - ctx.self_pos[1];
        let dist = (dx * dx + dy * dy).sqrt().max(1.0);
        let dir_x = dx / dist;
        let dir_y = dy / dist;

        // 垂直于子弹方向的左右躲避向量
        let perp_x = -dir_y * self.strafe_sign;
        let perp_y = dir_x * self.strafe_sign;

        let low_hp = ctx.self_hp_ratio < 0.42;
        let far_sniper_hit = dist > 1150.0 && !ctx.is_titan;
        let prefer_evade = low_hp || far_sniper_hit;

        // 走位策略：残血/远距挨黑枪优先斜切进掩体；否则横向扭身破坏对面跟枪
        let move_xy = if prefer_evade {
            if let Some(cover) = ctx.nearest_cover_dir {
                let mx = cover[0] * 0.78 + perp_x * 0.35;
                let my = cover[1] * 0.78 + perp_y * 0.35;
                let len = (mx * mx + my * my).sqrt().max(1.0);
                [mx / len, my / len]
            } else {
                // 没有已知掩体向量时，斜后拉脱战
                let mx = -dir_x * 0.52 + perp_x * 0.85;
                let my = -dir_y * 0.52 + perp_y * 0.85;
                let len = (mx * mx + my * my).sqrt().max(1.0);
                [mx / len, my / len]
            }
        } else {
            [perp_x, perp_y]
        };

        // 铁驭被打后的随机跳/蹲抖动，让对方很难连续爆头
        let elapsed_since_hit = (ctx.now - self.last_hit_time).max(0.0);
        let trigger_jump = !ctx.is_titan && elapsed_since_hit < 0.14 && self.next_f32() < 0.65;
        let trigger_crouch_dip = !ctx.is_titan && elapsed_since_hit >= 0.18 && elapsed_since_hit <= 0.42;

        // 泰坦挨重击或背后黑枪时直接横向冲刺
        let trigger_titan_dash = ctx.is_titan
            && ctx.dash_ready
            && (low_hp || self.recent_damage_sum >= 900.0 || !ctx.has_los_to_attacker);

        // 反应窗口已过 -> 平滑甩枪回头反击（目视确认后去掉误差）
        let (desired_yaw, max_turn_deg_per_sec) = if ctx.now >= self.reaction_ready_time {
            let base_yaw = dy.atan2(dx).to_degrees();
            let err = if ctx.has_los_to_attacker { 0.0 } else { self.flick_jitter_deg };
            let turn_speed = if ctx.is_titan { 265.0 } else { 410.0 };
            (Some(base_yaw + err), turn_speed)
        } else {
            (Some(ctx.current_yaw), 0.0)
        };

        HitReactOutput {
            active: true,
            move_xy: Some(move_xy),
            trigger_jump,
            trigger_crouch_dip,
            trigger_titan_dash,
            desired_yaw,
            max_turn_deg_per_sec,
            prefer_evade_over_duel: prefer_evade,
            request_escape_tactical: !ctx.is_titan && low_hp,
        }
    }
}
