// bp-ort v6.3 — 破片雷真抛物线弹道 + 移动提前量 + 空爆捏雷（修复往脚下丢雷问题）
// 关键 Source 约定：pitch 负值 = 向上抬头抛射，正值 = 向下看地面！

#[derive(Debug, Clone, Copy)]
pub struct FragSolution {
    pub valid: bool,
    pub launch_yaw_deg: f32,
    /// Source pitch（负值抬头抛）
    pub launch_pitch_deg: f32,
    /// 建议捏雷时长（s），到点立刻松手实现空爆
    pub cook_sec: f32,
    pub flight_time_sec: f32,
}

const FRAG_SPEED: f32 = 1100.0;
const FRAG_GRAVITY: f32 = 750.0;
const FRAG_FUSE: f32 = 3.5;

/// 求解命中移动目标的抛物线低弧解（含提前量与空爆时长）
pub fn solve_frag_airburst(
    self_eye_pos: [f32; 3],
    target_pos: [f32; 3],
    target_vel: [f32; 3],
    ceiling_clearance_ok: bool,
) -> FragSolution {
    let invalid = FragSolution {
        valid: false,
        launch_yaw_deg: 0.0,
        launch_pitch_deg: 0.0,
        cook_sec: 0.0,
        flight_time_sec: 0.0,
    };

    // 室内低顶头顶没空间时禁用高抛雷，防止反弹炸脚下
    if !ceiling_clearance_ok {
        return invalid;
    }

    let dx0 = target_pos[0] - self_eye_pos[0];
    let dy0 = target_pos[1] - self_eye_pos[1];
    let horiz0 = (dx0 * dx0 + dy0 * dy0).sqrt();

    // 最小安全扔雷距离 240u，最大有效距离 1150u
    if !(240.0..=1150.0).contains(&horiz0) {
        return invalid;
    }

    // 1. 粗估飞行时间并做 0.72 移动提前量
    let t_est = (horiz0 / (FRAG_SPEED * 0.88)).clamp(0.22, 1.35);
    let lead_x = target_pos[0] + target_vel[0] * t_est * 0.72;
    let lead_y = target_pos[1] + target_vel[1] * t_est * 0.72;
    // 稍微瞄目标脚上 40u，让雷在胸口-头顶之间空爆
    let lead_z = target_pos[2] + 40.0;

    let dx = lead_x - self_eye_pos[0];
    let dy = lead_y - self_eye_pos[1];
    let dz = lead_z - self_eye_pos[2];
    let x = (dx * dx + dy * dy).sqrt().max(1.0);

    // 2. 经典抛物线低弧仰角解：
    // tan(theta) = (v^2 - sqrt(v^4 - g*(g*x^2 + 2*dz*v^2))) / (g*x)
    let v2 = FRAG_SPEED * FRAG_SPEED;
    let disc = v2 * v2 - FRAG_GRAVITY * (FRAG_GRAVITY * x * x + 2.0 * dz * v2);
    if disc < 0.0 {
        return invalid;
    }

    let tan_theta = (v2 - disc.sqrt()) / (FRAG_GRAVITY * x);
    let elev_rad = tan_theta.atan();
    let cos_e = elev_rad.cos().max(0.25);
    let t_fly = (x / (FRAG_SPEED * cos_e)).clamp(0.20, 1.85);

    // 3. Source 俯仰角符号关键修正：抬头抛射必须是【负值】！
    let launch_yaw_deg = dy.atan2(dx).to_degrees();
    let launch_pitch_deg = (-elev_rad.to_degrees()).clamp(-62.0, 20.0);

    // 4. 空爆捏雷时长：引信 3.5s - 飞行时间 - 0.14s 提前引爆余量
    let cook_sec = (FRAG_FUSE - t_fly - 0.14).clamp(0.45, 2.45);

    FragSolution {
        valid: true,
        launch_yaw_deg,
        launch_pitch_deg,
        cook_sec,
        flight_time_sec: t_fly,
    }
}
