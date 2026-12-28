// bp-ort v5.7.2 — 泰坦电子烟阵营校验 & 自己放烟反骑乘留烟短蹲模块
// 配合 hazard_evasion_v5.5 使用：确保泰坦不会误躲自己/队友的电子烟，并把骑乘铁驭电死在烟里。

/// 判断某团电子烟是否应被泰坦视为“敌方威胁烟”
/// - 优先按阵营 (`smoke_team != self_team`) 判定
/// - 若 `smoke_team` 暂时缺失（None），且刚放完自己的烟 2.5s 内且距自身很近，默认视为己方烟，防止误逃
pub fn is_enemy_electric_smoke(
    self_team: i32,
    smoke_team: Option<i32>,
    smoke_dist_xy: f32,
    now: f32,
    last_own_smoke_pop_time: f32,
) -> bool {
    if let Some(st) = smoke_team {
        return st != self_team;
    }
    let recently_popped_own = now - last_own_smoke_pop_time <= 2.5;
    if recently_popped_own && smoke_dist_xy <= 320.0 {
        return false;
    }
    true
}

#[derive(Debug, Clone, Copy)]
pub struct OwnSmokeHoldCtx {
    pub now: f32,
    pub is_titan: bool,
    pub is_rodeod: bool,
    pub last_own_smoke_pop_time: f32,
    pub enemy_nuke_nearby: bool,
    pub heavy_external_titan_threat: bool,
    pub inside_enemy_smoke: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct OwnSmokeHoldOutput {
    pub active: bool,
    pub hold_position: bool,
    pub hold_duck_in_smoke: bool,
}

/// 自己放烟反骑乘：无核爆/外部集火/敌方重叠烟时，留在自己烟里并短蹲逼杀背上铁驭
pub fn evaluate_own_smoke_rodeo_hold(ctx: OwnSmokeHoldCtx) -> OwnSmokeHoldOutput {
    if !ctx.is_titan
        || !ctx.is_rodeod
        || ctx.enemy_nuke_nearby
        || ctx.heavy_external_titan_threat
        || ctx.inside_enemy_smoke
    {
        return OwnSmokeHoldOutput::default();
    }

    let smoke_age = ctx.now - ctx.last_own_smoke_pop_time;
    if (0.0..=2.2).contains(&smoke_age) {
        OwnSmokeHoldOutput {
            active: true,
            hold_position: true,
            hold_duck_in_smoke: true,
        }
    } else {
        OwnSmokeHoldOutput::default()
    }
}
