// bp-ort v5.5 — 投掷物（手雷/电弧/重力星/火焰星）与电烟规避模块（铁驭 & 泰坦通用）

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HazardKind {
    FragGrenade,
    ArcGrenade,
    GravityStar,
    Firestar,
    ElectricSmoke,
    Tick,
}

#[derive(Debug, Clone, Copy)]
pub struct HazardEntity {
    pub kind: HazardKind,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub is_enemy: bool,
    pub time_to_detonate: Option<f32>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct EvasionCmdOutput {
    pub active: bool,
    pub bail_rodeo: bool,      // 骑乘敌方泰坦时遇电烟：立刻跳车
    pub move_xy: [f32; 2],     // 世界坐标或需转换为相对视角方向
    pub trigger_dodge: bool,   // 泰坦冲刺 / 铁驭位移
    pub trigger_jump: bool,    // 铁驭起跳避开地面溅射/电烟
    pub urgency: f32,          // 0.0..=1.0
}

impl HazardKind {
    /// 触发规避的安全半径（Source 单位）
    pub fn danger_radius(self, is_titan: bool) -> f32 {
        match (self, is_titan) {
            (HazardKind::FragGrenade, false) => 270.0,
            (HazardKind::FragGrenade, true) => 220.0,
            (HazardKind::ArcGrenade, false) => 230.0,
            (HazardKind::ArcGrenade, true) => 260.0,
            (HazardKind::GravityStar, false) => 220.0,
            (HazardKind::GravityStar, true) => 120.0,
            (HazardKind::Firestar, false) => 210.0,
            (HazardKind::Firestar, true) => 240.0,
            (HazardKind::ElectricSmoke, false) => 280.0,
            (HazardKind::ElectricSmoke, true) => 340.0,
            (HazardKind::Tick, false) => 290.0,
            (HazardKind::Tick, true) => 250.0,
        }
    }
}

/// 评估当前最危险的雷/烟，返回立刻脱离向量
pub fn evaluate_hazard_evasion(
    self_pos: [f32; 3],
    is_titan: bool,
    is_rodeoing_enemy_titan: bool,
    taking_smoke_dmg: bool,
    hazards: &[HazardEntity],
) -> EvasionCmdOutput {
    let mut best_score = 0.0f32;
    let mut escape_x = 0.0f32;
    let mut escape_y = 0.0f32;
    let mut best_kind: Option<HazardKind> = None;

    for h in hazards {
        if !h.is_enemy {
            continue;
        }
        // 预测 0.35s 后的落点，提前闪避飞过来的雷
        let pred_x = h.pos[0] + h.vel[0] * 0.35;
        let pred_y = h.pos[1] + h.vel[1] * 0.35;
        let pred_z = h.pos[2] + h.vel[2] * 0.25;

        let dx = self_pos[0] - pred_x;
        let dy = self_pos[1] - pred_y;
        let dz = (self_pos[2] - pred_z).abs();
        let dist = (dx * dx + dy * dy).sqrt();

        let radius = h.kind.danger_radius(is_titan);
        if dist > radius || dz > 190.0 {
            continue;
        }

        // 威胁权重：距离越近、剩余引爆时间越短权重越高
        let proximity = 1.0 - (dist / radius);
        let fuse_boost = match h.time_to_detonate {
            Some(t) if t < 0.8 => 1.35,
            Some(t) if t < 1.5 => 1.15,
            _ => 1.0,
        };
        let type_mult = match h.kind {
            HazardKind::ElectricSmoke => if is_titan { 1.25 } else { 1.45 },
            HazardKind::FragGrenade | HazardKind::Tick => 1.30,
            HazardKind::Firestar => 1.20,
            HazardKind::ArcGrenade | HazardKind::GravityStar => 1.05,
        };
        let score = proximity * fuse_boost * type_mult;

        if score > 0.0 {
            let norm = dist.max(1.0);
            escape_x += (dx / norm) * score;
            escape_y += (dy / norm) * score;
            if score > best_score {
                best_score = score;
                best_kind = Some(h.kind);
            }
        }
    }

    // 铁驭骑乘敌方泰坦时：一旦检测到电烟或吃到烟伤，立刻跳车！
    let smoke_near_while_rodeo = is_rodeoing_enemy_titan
        && (taking_smoke_dmg || matches!(best_kind, Some(HazardKind::ElectricSmoke)));
    if smoke_near_while_rodeo {
        let len = (escape_x * escape_x + escape_y * escape_y).sqrt().max(1.0);
        return EvasionCmdOutput {
            active: true,
            bail_rodeo: true,
            move_xy: if escape_x.abs() + escape_y.abs() > 0.01 {
                [escape_x / len, escape_y / len]
            } else {
                [-1.0, 0.0] // 无方向向量时默认向后跳离
            },
            trigger_dodge: false,
            trigger_jump: true,
            urgency: 1.0,
        };
    }

    if best_score < 0.15 {
        return EvasionCmdOutput::default();
    }

    let len = (escape_x * escape_x + escape_y * escape_y).sqrt().max(1.0);
    let move_xy = [escape_x / len, escape_y / len];

    EvasionCmdOutput {
        active: true,
        bail_rodeo: false,
        move_xy,
        // 泰坦遇电烟/手雷/火焰星时优先交冲刺拉出去
        trigger_dodge: is_titan && best_score >= 0.35,
        // 铁驭远离中心的同时起跳，减少地面溅射与烟伤停留
        trigger_jump: !is_titan && best_score >= 0.28,
        urgency: best_score.clamp(0.0, 1.0),
    }
}
