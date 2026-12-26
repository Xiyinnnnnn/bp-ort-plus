//! v5.3 (参考包 `bp_ort_v5.1_v5.2_merged_2026-12-27`):
//!  - `titan_ray_and_aim_audit_v5.2.rs`: 全 7 台泰坦统一射线起点 / 瞄准质心 / Source 俯仰角
//!  - `titan_roles_and_push_combat_v5.2.rs`: 六大团队角色 + 边推战线边战斗 (move_goal 与 shoot_target 解耦)
//! 与参考片段差异:
//!  - 坐标用数组 `[f32; 3]` 收进/收出 (包原样), 由 titan_combat 转 Vector3
//!  - `target_is_crouching` 无可靠下蹲 API → 调用方恒传 false (铁驭一律站姿 +36u)

pub fn attacker_eye_pos(origin: [f32; 3], attacker_is_titan: bool) -> [f32; 3] {
    let eye_h = if attacker_is_titan { 120.0 } else { 60.0 };
    [origin[0], origin[1], origin[2] + eye_h]
}

pub fn target_center_pos(
    target_origin: [f32; 3],
    target_is_titan: bool,
    target_is_crouching: bool,
) -> [f32; 3] {
    let z_off = if target_is_titan {
        95.0 // 泰坦躯干偏中下，吃满射速，不飘驾驶舱顶部
    } else if target_is_crouching {
        24.0
    } else {
        36.0 // 铁驭胸口质心，绝不能误用泰坦的 +120u!
    };
    [target_origin[0], target_origin[1], target_origin[2] + z_off]
}

/// 计算 Source 引擎标准的 (pitch_deg, yaw_deg)
/// 规则: 目标更低 (dz < 0) 时 pitch_deg 为正值 (向下压枪)
pub fn compute_source_aim_angles(eye: [f32; 3], target_center: [f32; 3]) -> (f32, f32) {
    let dx = target_center[0] - eye[0];
    let dy = target_center[1] - eye[1];
    let dz = target_center[2] - eye[2];
    let horiz = (dx * dx + dy * dy).sqrt().max(1.0);

    let pitch_deg = (-dz).atan2(horiz).to_degrees().clamp(-85.0, 85.0);
    let yaw_deg = dy.atan2(dx).to_degrees();
    (pitch_deg, yaw_deg)
}

/// 只有 Tone 发射追踪飞弹那一瞬间才允许使用抬头角偏移 (-22°)，其他泰坦一律 0°
pub fn safe_rocket_arc_pitch(titan_class: &str, launching_tone_salvo_now: bool) -> f32 {
    if titan_class == "tone" && launching_tone_salvo_now {
        -22.0
    } else {
        0.0
    }
}

// ===================== titan_roles_and_push_combat_v5.2 =====================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitanSquadRole {
    FrontlineTank, // 当 T 顶在最前面抗压、推战线 (军团 / 烈焰 / 离子)
    Flanker,       // 走侧翼宽路绕后包抄背身 (浪人 / 烈焰)
    SoloRoamer,    // 单走抓落单铁驭/孤立泰坦 (浪人 / 帝王)
    SquadPair,     // 跟主 T 抱团集火同一个高威胁目标 (Tone / 离子 / 帝王)
    Support,       // 辅助保镖: 跟在主 T 身后补刀 + 秒拍骑乘友军的铁驭 (离子 / Tone / 帝王)
    SniperPoke,    // 偷摸打狙击: 拉到长射界墙后满蓄力偷血 (北极星)
}

/// 按机体与队伍索引稳定分配角色（同一队里自然形成坦克 + 辅助 + 绕后 + 狙击分工）
pub fn assign_titan_squad_role(titan_class: &str, team_slot_idx: usize) -> TitanSquadRole {
    match titan_class {
        "northstar" => TitanSquadRole::SniperPoke,
        "legion" => TitanSquadRole::FrontlineTank,
        "ronin" => {
            if team_slot_idx % 2 == 0 {
                TitanSquadRole::Flanker
            } else {
                TitanSquadRole::SoloRoamer
            }
        }
        "scorch" => {
            if team_slot_idx % 2 == 0 {
                TitanSquadRole::FrontlineTank
            } else {
                TitanSquadRole::Flanker
            }
        }
        "ion" => {
            if team_slot_idx % 3 == 0 {
                TitanSquadRole::Support
            } else {
                TitanSquadRole::FrontlineTank
            }
        }
        "tone" => {
            if team_slot_idx % 3 == 0 {
                TitanSquadRole::Support
            } else {
                TitanSquadRole::SquadPair
            }
        }
        "monarch" => {
            if team_slot_idx % 2 == 0 {
                TitanSquadRole::SquadPair
            } else {
                TitanSquadRole::SoloRoamer
            }
        }
        _ => TitanSquadRole::SquadPair,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RolePushOut {
    pub role: TitanSquadRole,
    pub move_goal: [f32; 3],
    pub move_vec: [f32; 3],
    pub prefer_assist_rodeo: bool,      // Support 优先拍骑友军泰坦的铁驭
    pub prefer_focus_tank_target: bool, // SquadPair/Support 集火主 T 目标
}

/// 边推战线边战斗: 根据角色独立决定「往哪走」，同时不中断射击威胁最高目标
pub fn compute_titan_role_move_goal(
    role: TitanSquadRole,
    frontline_pos: [f32; 3],
    ally_tank_pos: Option<[f32; 3]>,
    baked_flank_wp: Option<[f32; 3]>,
    isolated_enemy_pos: Option<[f32; 3]>,
    long_sightline_pos: Option<[f32; 3]>,
    strafe_dir: f32,
) -> RolePushOut {
    match role {
        TitanSquadRole::FrontlineTank => RolePushOut {
            role,
            move_goal: frontline_pos,
            move_vec: [0.85, strafe_dir * 0.45, 0.0], // 稳步前压抗线，边走边打
            prefer_assist_rodeo: false,
            prefer_focus_tank_target: false,
        },
        TitanSquadRole::Flanker => RolePushOut {
            role,
            move_goal: baked_flank_wp.unwrap_or(frontline_pos),
            move_vec: [0.95, strafe_dir * 0.65, 0.0], // 侧翼宽路高速包抄
            prefer_assist_rodeo: false,
            prefer_focus_tank_target: false,
        },
        TitanSquadRole::SoloRoamer => RolePushOut {
            role,
            move_goal: isolated_enemy_pos.unwrap_or(frontline_pos),
            move_vec: [0.90, strafe_dir * 0.55, 0.0],
            prefer_assist_rodeo: false,
            prefer_focus_tank_target: false,
        },
        TitanSquadRole::SquadPair => RolePushOut {
            role,
            move_goal: ally_tank_pos.unwrap_or(frontline_pos),
            move_vec: [0.75, strafe_dir * 0.50, 0.0],
            prefer_assist_rodeo: false,
            prefer_focus_tank_target: true, // 集火主 T 正在打的目标
        },
        TitanSquadRole::Support => RolePushOut {
            role,
            move_goal: ally_tank_pos.unwrap_or(frontline_pos),
            move_vec: [0.55, strafe_dir * 0.70, 0.0],
            prefer_assist_rodeo: true, // 随时帮主 T 拍掉背上的铁驭
            prefer_focus_tank_target: true,
        },
        TitanSquadRole::SniperPoke => RolePushOut {
            role,
            move_goal: long_sightline_pos.unwrap_or(frontline_pos),
            move_vec: [0.25, strafe_dir * 0.85, 0.0],
            prefer_assist_rodeo: false,
            prefer_focus_tank_target: false,
        },
    }
}
