// bp-ort v5.9 — 听声辨位与提前预瞄（无透视，按真实可听半径 + 反应延迟 + 轻微角度误差）

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundKind {
    PilotGunshot,
    PilotJumpJet,
    PilotGrapple,
    PilotReload,
    TitanFootstepOrDash,
    RodeoOrBatteryPull,
    ElectricSmokePop,
}

impl SoundKind {
    /// 真实可听半径（Source 单位）
    pub fn audible_radius(self) -> f32 {
        match self {
            SoundKind::PilotGunshot => 1450.0,
            SoundKind::TitanFootstepOrDash => 1280.0,
            SoundKind::ElectricSmokePop => 900.0,
            SoundKind::RodeoOrBatteryPull => 780.0,
            SoundKind::PilotGrapple => 760.0,
            SoundKind::PilotJumpJet => 620.0,
            SoundKind::PilotReload => 420.0,
        }
    }

    pub fn base_priority(self, self_is_titan: bool) -> f32 {
        match (self, self_is_titan) {
            (SoundKind::RodeoOrBatteryPull, true) => 100.0,
            (SoundKind::RodeoOrBatteryPull, false) => 60.0,
            (SoundKind::PilotGrapple, true) => 82.0,
            (SoundKind::PilotGrapple, false) => 68.0, // v5.9 接入补: 原包漏了这一支 (非穷尽 match, 编不过)
            (SoundKind::PilotGunshot, _) => 75.0,
            (SoundKind::TitanFootstepOrDash, _) => 72.0,
            (SoundKind::PilotJumpJet, _) => 62.0,
            (SoundKind::ElectricSmokePop, _) => 55.0,
            (SoundKind::PilotReload, _) => 48.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SoundEvent {
    pub now: f32,
    pub kind: SoundKind,
    pub pos: [f32; 3],
    pub is_enemy: bool,
    pub suppressed: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct HeardCue {
    pub kind: SoundKind,
    pub heard_at: f32,
    pub ready_at: f32, // 拟人反应延迟后的生效时间
    pub est_pos: [f32; 3],
    pub yaw_jitter_deg: f32,
    pub priority: f32,
}

#[derive(Debug, Clone, Default)]
pub struct PreAimOutput {
    pub active: bool,
    pub target_yaw: f32,
    pub target_pitch: f32,
    pub high_alert: bool,
    pub walk_quietly: bool,
    pub cue_kind: Option<SoundKind>,
}

#[derive(Debug, Clone)]
pub struct AudioAwareness {
    pub cues: Vec<HeardCue>,
    rng_state: u64,
}

impl AudioAwareness {
    pub fn new(bot_seed: u64) -> Self {
        Self {
            cues: Vec::with_capacity(12),
            rng_state: bot_seed.wrapping_mul(0xD1B5_4A32_D192_ED03) ^ 0x51A7_9E37,
        }
    }

    #[inline]
    fn next_signed_f32(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        let u = ((x >> 40) as f32) / ((1u32 << 24) as f32);
        u * 2.0 - 1.0 // -1.0..=1.0
    }

    /// 收到一个声音事件（枪声、红点、喷气背包、泰坦重步、抓钩、偷电池等）
    pub fn push_event(&mut self, self_pos: [f32; 3], self_is_titan: bool, ev: SoundEvent) {
        if !ev.is_enemy {
            return;
        }
        let dx = ev.pos[0] - self_pos[0];
        let dy = ev.pos[1] - self_pos[1];
        let dz = ev.pos[2] - self_pos[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();

        let mut max_r = ev.kind.audible_radius();
        if ev.suppressed && ev.kind == SoundKind::PilotGunshot {
            max_r *= 0.45; // 消音器大幅缩短可听半径
        }
        if dist > max_r {
            return;
        }

        // 拟人反应延迟 0.16~0.30s + 声音方向估计误差 ±7°~±16°（越远越模糊）
        let dist_frac = (dist / max_r).clamp(0.0, 1.0);
        let delay = 0.16 + 0.14 * dist_frac;
        let max_jitter = 7.0 + 9.0 * dist_frac;
        let yaw_jitter_deg = self.next_signed_f32() * max_jitter;

        let proximity_bonus = (1.0 - dist_frac) * 35.0;
        let priority = ev.kind.base_priority(self_is_titan) + proximity_bonus;

        self.cues.push(HeardCue {
            kind: ev.kind,
            heard_at: ev.now,
            ready_at: ev.now + delay,
            est_pos: ev.pos,
            yaw_jitter_deg,
            priority,
        });

        // 保留最近 10 条线索
        if self.cues.len() > 10 {
            self.cues.remove(0);
        }
    }

    /// 仅在当前没有视野目标时查询：返回提前预瞄方向与警觉状态
    pub fn query_preaim(&mut self, now: f32, self_pos: [f32; 3], has_visual_target: bool) -> PreAimOutput {
        // 清理超过 3.2s 的过期声音记忆
        self.cues.retain(|c| now - c.heard_at <= 3.2);

        if has_visual_target {
            return PreAimOutput::default();
        }

        let mut best: Option<(HeardCue, f32)> = None;
        for &cue in &self.cues {
            if now < cue.ready_at {
                continue;
            }
            let age = (now - cue.heard_at).max(0.0);
            let decayed_prio = cue.priority * (1.0 - age / 3.4).max(0.0);
            if best.map_or(true, |(_, bp)| decayed_prio > bp) {
                best = Some((cue, decayed_prio));
            }
        }

        let Some((cue, prio)) = best else {
            return PreAimOutput::default();
        };

        let dx = cue.est_pos[0] - self_pos[0];
        let dy = cue.est_pos[1] - self_pos[1];
        let dz = cue.est_pos[2] - self_pos[2];
        let horiz = (dx * dx + dy * dy).sqrt().max(1.0);

        let yaw = dy.atan2(dx).to_degrees() + cue.yaw_jitter_deg;
        // Source 约定：正 pitch 向下看
        let pitch = (-dz).atan2(horiz).to_degrees().clamp(-45.0, 45.0);

        PreAimOutput {
            active: true,
            target_yaw: yaw,
            target_pitch: pitch,
            high_alert: prio >= 75.0,
            // 听到很近的枪声/换弹时，短时静音慢摸过去架枪
            walk_quietly: matches!(cue.kind, SoundKind::PilotReload | SoundKind::PilotGunshot) && horiz < 550.0,
            cue_kind: Some(cue.kind),
        }
    }
}
