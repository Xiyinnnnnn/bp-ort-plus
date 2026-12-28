// bp-ort v6.0 — 双通道解耦混合器（Body 世界方向通道 + Eyes 准星开火通道 + 末尾统一世界转视角投影）
// 目标：实现真正的 TF2 高机动边跑边打（背身滑铲跳甩枪、侧身蹭墙跑压枪、泰坦死盯弱点倒退拉掩体）。

/// 身体通道（只负责世界空间移动与机动按键，绝不改写 aim_yaw / aim_pitch）
#[derive(Debug, Clone, Copy, Default)]
pub struct BodyIntent {
    /// 世界空间期望移动方向（XY，不必提前归一化）
    pub world_move_xy: [f32; 2],
    /// 移动强度缩放 0.0..=1.0（例如静音摸点时 0.45，全速跑打 1.0）
    pub move_scale: f32,
    /// 仅用于显式停脚特例：蹲下接电池 / 蹲射矮门 / 自己放烟反骑乘 / 嘲讽
    pub explicit_stop: bool,
    pub jump: bool,
    pub duck: bool,
    pub dash: bool,
}

/// 眼睛通道（只负责准星朝向与武器按键，绝不清零 move_）
#[derive(Debug, Clone, Copy, Default)]
pub struct EyesIntent {
    pub aim_yaw_deg: f32,
    pub aim_pitch_deg: f32,
    pub attack: bool,
    pub zoom_ads: bool,
    pub reload: bool,
    /// 若武器允许边跑边打（如腰射 SMG/霰弹枪），抑制无意义的 ADS 减速
    pub prefer_hipfire_speed: bool,
}

/// 最终写回 Source / Northstar CUserCmd 的干净指令
#[derive(Debug, Clone, Copy, Default)]
pub struct FinalUserCmd {
    /// 相对当前 aim_yaw 的前后输入 (-1.0..=1.0)
    pub forward_move: f32,
    /// 相对当前 aim_yaw 的左右输入 (-1.0..=1.0，正值向右；接入时按仓库约定自检符号)
    pub side_move: f32,
    pub view_yaw_deg: f32,
    pub view_pitch_deg: f32,
    pub jump: bool,
    pub duck: bool,
    pub dash: bool,
    pub attack: bool,
    pub zoom: bool,
    pub reload: bool,
}

/// 合成两个优先级加权的 BodyIntent（例如：低优先寻路 + 高优先受击闪避）
pub fn blend_body_intents(
    base: BodyIntent,
    override_intent: BodyIntent,
    override_weight: f32,
) -> BodyIntent {
    if override_intent.explicit_stop {
        return override_intent;
    }
    let w = override_weight.clamp(0.0, 1.0);
    let bw = 1.0 - w;

    let mx = base.world_move_xy[0] * bw + override_intent.world_move_xy[0] * w;
    let my = base.world_move_xy[1] * bw + override_intent.world_move_xy[1] * w;

    BodyIntent {
        world_move_xy: [mx, my],
        move_scale: (base.move_scale.max(override_intent.move_scale)).clamp(0.0, 1.0),
        explicit_stop: false,
        jump: base.jump || override_intent.jump,
        duck: base.duck || override_intent.duck,
        dash: base.dash || override_intent.dash,
    }
}

/// Tick Pipeline 最后一步调用：把 Body 世界方向投影到 Eyes 当前视角 (`aim_yaw_deg`)
pub fn mix_dual_channel_to_usercmd(body: BodyIntent, eyes: EyesIntent) -> FinalUserCmd {
    let zoom = if eyes.prefer_hipfire_speed {
        false
    } else {
        eyes.zoom_ads
    };

    if body.explicit_stop {
        return FinalUserCmd {
            forward_move: 0.0,
            side_move: 0.0,
            view_yaw_deg: eyes.aim_yaw_deg,
            view_pitch_deg: eyes.aim_pitch_deg,
            jump: body.jump,
            duck: body.duck,
            dash: body.dash,
            attack: eyes.attack,
            zoom,
            reload: eyes.reload,
        };
    }

    let wx = body.world_move_xy[0];
    let wy = body.world_move_xy[1];
    let len = (wx * wx + wy * wy).sqrt();

    let (forward_move, side_move) = if len > 1e-4 {
        let ux = wx / len;
        let uy = wy / len;

        // Source Z-up 右手系：
        // yaw = 0° 朝 +X；yaw = 90° 朝 +Y
        let rad = eyes.aim_yaw_deg.to_radians();
        let (sin_y, cos_y) = rad.sin_cos();

        let fwd_x = cos_y;
        let fwd_y = sin_y;
        // 右侧单位向量（yaw=0° 时指向 -Y）
        let right_x = sin_y;
        let right_y = -cos_y;

        let scale = body.move_scale.clamp(0.0, 1.0);
        let fwd = (ux * fwd_x + uy * fwd_y) * scale;
        let side = (ux * right_x + uy * right_y) * scale;
        (fwd.clamp(-1.0, 1.0), side.clamp(-1.0, 1.0))
    } else {
        (0.0, 0.0)
    };

    FinalUserCmd {
        forward_move,
        side_move,
        view_yaw_deg: eyes.aim_yaw_deg,
        view_pitch_deg: eyes.aim_pitch_deg,
        jump: body.jump,
        duck: body.duck,
        dash: body.dash,
        attack: eyes.attack,
        zoom,
        reload: eyes.reload,
    }
}
