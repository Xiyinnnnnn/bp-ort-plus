// bp-ort v6.0 — 武器边跑边打机动策略（区分强腰射跑打 vs 精确短开镜 vs 泰坦蓄力不锁脚）

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeaponMobilityClass {
    /// CAR / R-97 / Alternator / Volt / EVA-8 / Mastiff / Mozambique
    HipfireRunAndGun,
    /// R-201 / R-101 / Flatline / Hemlok / G2 / L-STAR / Spitfire
    PrecisionBurst,
    /// Kraber / DMR / Double Take / Charge Rifle
    SniperQuickScope,
    /// 北极星磁轨炮：保持蓄力同时允许冲刺/横移/VTOL 移动
    NorthstarRailgun,
    /// 军团/离子/巨妖/帝王/烈焰/浪人等泰坦主武器：开火不锁脚
    TitanPrimary,
}

#[derive(Debug, Clone, Copy)]
pub struct WeaponMobilityDecision {
    pub allow_ads: bool,
    pub prefer_hipfire_speed: bool,
    /// 建议移速比例（绝不无故清零）
    pub min_move_scale: f32,
}

pub fn evaluate_weapon_mobility_policy(
    class: WeaponMobilityClass,
    target_dist: f32,
    on_ground: bool,
    is_wallrunning_or_grapple: bool,
) -> WeaponMobilityDecision {
    match class {
        WeaponMobilityClass::HipfireRunAndGun => {
            // TF2 强腰射枪：近中距或空中/墙跑时全程满速腰射，不开镜降速
            let far = target_dist > 1050.0 && on_ground && !is_wallrunning_or_grapple;
            WeaponMobilityDecision {
                allow_ads: far,
                prefer_hipfire_speed: !far,
                min_move_scale: 1.0,
            }
        }
        WeaponMobilityClass::PrecisionBurst => {
            // 空中/墙跑/近距优先腰射保速，中远距落地短开镜拉枪
            let use_ads = on_ground && !is_wallrunning_or_grapple && target_dist > 520.0;
            WeaponMobilityDecision {
                allow_ads: use_ads,
                prefer_hipfire_speed: !use_ads,
                min_move_scale: if use_ads { 0.72 } else { 1.0 },
            }
        }
        WeaponMobilityClass::SniperQuickScope => {
            // 狙击：只要有射击窗口允许开镜，但仍然保留轻微横移避免变活靶子
            WeaponMobilityDecision {
                allow_ads: true,
                prefer_hipfire_speed: false,
                min_move_scale: 0.55,
            }
        }
        WeaponMobilityClass::NorthstarRailgun => {
            // 北极星：蓄力 Zoom 与横移/冲刺/VTOL 解耦，绝不锁脚
            WeaponMobilityDecision {
                allow_ads: true,
                prefer_hipfire_speed: false,
                min_move_scale: 0.85,
            }
        }
        WeaponMobilityClass::TitanPrimary => WeaponMobilityDecision {
            allow_ads: target_dist > 900.0,
            prefer_hipfire_speed: target_dist <= 900.0,
            min_move_scale: 1.0,
        },
    }
}
