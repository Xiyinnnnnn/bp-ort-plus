// bp-ort v7.13 — 压枪按武器脚本真值 (viewkick + 弹簧), 不是拍脑袋的 ±14°/±8°
//
// 数据来源 (vpks 解包, 本机 ~/work/tf2-weapons/):
//   scripts/weapons/mp_weapon_*.txt  → viewkick_pitch_base/random/softScale/hardScale,
//                                      viewkick_yaw_*, viewkick_spring, viewkick_scale_*_hipfire
//   scripts/weapons/springs.txt      → 每根弹簧的 hipfire_pitch/yaw springConstant + damping
//
// 每发 viewkick (度) = (base + random*0.5) * 0.5*(soft+hard) * 0.5*(min_hip+max_hip)   [脚本原值算]
// 弹簧稳态后坐 = 射速 × |每发 kick| / damping   (x''=-k x - d x', 稳态 <x> = r·K/d)
// → 压枪补偿的上限就用这个稳态值 ×1.8 当钳位 (而不是随手写 ±7°/±14°)。
//
// 真值精度: 铁驭武器稳态后坐最大的是 Wingman 0.60° / 半自动手枪 0.44° / 狙击 0.27° / EVA-8 0.16°;
// SMG 只有 0.02~0.08° —— 与实测日志里 punch 只有 ±0.7° 完全吻合 (说明老代码 ±7° 钳位从未生效过)。
#![deny(clippy::unwrap_used, clippy::expect_used)]

/// (弹簧k_pitch, 阻尼_pitch, 弹簧k_yaw, 阻尼_yaw, 每发pitch kick°, 每发yaw kick°)
#[derive(Debug, Clone, Copy)]
pub(super) struct Recoil {
    pub kp: f32,
    pub dp: f32,
    pub ky: f32,
    pub dy: f32,
    pub p_shot: f32,
    pub y_shot: f32,
}

const fn r(kp: f32, dp: f32, ky: f32, dy: f32, p: f32, y: f32) -> Recoil {
    Recoil { kp, dp, ky, dy, p_shot: p, y_shot: y }
}

/// 全部数值逐条抄自 vpk 里的武器脚本 (见 ~/work/tf2-weapons/recoil_table.txt)
pub(super) fn recoil_of(name: &str) -> Recoil {
    match name {
        "mp_weapon_r97" => r(300., 30., 300., 30., -0.032, 0.255),
        "mp_weapon_car" => r(300., 30., 300., 30., 0.141, 1.406),
        "mp_weapon_rspn101" | "mp_weapon_rspn101_og" => r(110., 10., 85., 7., 0.000, 0.328),
        "mp_weapon_lstar" => r(60., 20., 95., 20., 0.000, 0.000),
        "mp_weapon_pulse_lmg" => r(60., 20., 95., 20., 0.263, 1.050),
        "mp_weapon_autopistol" => r(76., 13., 76., 13., -0.138, -0.072),
        "mp_weapon_hemlok_smg" => r(300., 30., 300., 30., 0.034, 0.410),
        "mp_weapon_alternator_smg" => r(300., 30., 300., 30., 0.225, 2.025),
        "mp_weapon_vinson" => r(110., 10., 85., 7., 0.044, 0.273),
        "mp_weapon_lmg" => r(35., 12., 35., 12., -0.405, 0.276),
        "mp_weapon_smr" => r(20., 5., 40., 5., -0.040, 0.228),
        "mp_weapon_esaw" => r(35., 12., 35., 12., 0.017, 0.525),
        "mp_weapon_hemlok" => r(50., 15., 40., 6., -0.202, 0.188),
        "mp_weapon_g2" => r(50., 15., 40., 6., -0.050, 0.132),
        "mp_weapon_semipistol" => r(70., 12., 60., 10., -1.045, 0.475),
        "mp_weapon_dmr" => r(75., 25., 110., 20., -0.578, -0.452),
        "mp_weapon_wingman" => r(35., 12., 45., 8., -2.400, -1.200),
        "mp_weapon_shotgun_pistol" => r(350., 22., 350., 18., -1.662, -0.665),
        "mp_weapon_shotgun" => r(350., 22., 350., 18., -1.238, -0.414),
        "mp_weapon_wingman_n" => r(35., 12., 45., 8., -0.480, 0.060),
        "mp_weapon_doubletake" => r(75., 25., 110., 20., -0.578, 0.126),
        "mp_weapon_sniper" => r(15., 4., 40., 6., -0.772, -0.158),
        "mp_weapon_mastiff" => r(110., 10., 85., 7., -0.712, -0.095),
        "mp_weapon_softball" => r(30., 9., 40., 9., -0.994, 0.298),
        "mp_weapon_epg" => r(60., 20., 95., 20., 0.142, 0.570),
        "mp_weapon_rocket_launcher" => r(30., 9., 40., 9., -7.875, 4.725),
        _ => r(300., 30., 300., 30., 0.0, 0.0),
    }
}

/// 稳态后坐 (°): r*|K|/d —— 压枪钳位由它决定
pub(super) fn steady_punch(rc: &Recoil, rps: f32) -> (f32, f32) {
    let sp = rps * rc.p_shot.abs() / rc.dp.max(0.5);
    let sy = rps * rc.y_shot.abs() / rc.dy.max(0.5);
    (sp, sy)
}

/// 压枪钳位 (°): 稳态 × 1.8 (留 80% 余量给连发瞬时超调), 下限 0.20° (别把噪声当后坐力)
pub(super) fn punch_clamp(name: &str, rps: f32) -> (f32, f32) {
    let rc = recoil_of(name);
    let (sp, sy) = steady_punch(&rc, rps);
    ((sp * 1.8).max(0.20), (sy * 1.8).max(0.20))
}

// ---------------- 拟人化: 压枪不能像挂 ----------------
// 真人压枪的四个特征 (全部按人类行为设, 不是完美抵消):
//   1) 只压掉 72% 的后坐 —— 会留一点上飘
//   2) 反应延迟 ~80ms (一阶滞后) —— 不会瞬时顶回去
//   3) 死区 0.25° —— SMG 那种 0.02~0.08° 的后坐人根本不理, 手不动
//   4) ±12% 力度抖动 —— 每发压得不一样

/// 压枪力度 (只抵消 72% 的后坐)
pub(super) const COMP_GAIN: f32 = 0.72;
/// 压枪反应延迟 (s, 一阶滞后)
pub(super) const COMP_LAG_S: f32 = 0.08;
/// 死区 (°): 后坐小于此值手不动
pub(super) const COMP_DEADZONE: f32 = 0.25;

/// 一步拟人压枪: state = 上一拍滞后值; 返回本拍要减掉的角度
pub(super) fn comp_step(state: &mut f32, raw: f32, dt: f32, jitter: f32) -> f32 {
    if raw.abs() < COMP_DEADZONE {
        // 小后坐不动手, 并且慢慢松回 0 (人类不会一直僵着)
        *state *= 0.90;
        return 0.0;
    }
    let a = (dt / COMP_LAG_S).clamp(0.0, 1.0);
    *state += (raw - *state) * a;
    *state * COMP_GAIN * (1.0 + jitter)
}

/// 便宜的确定性抖动 (-1..1), 同一 now 稳定
pub(super) fn jitter01(now: f32, salt: f32) -> f32 {
    let x = (now * 91.7 + salt * 13.3).sin() * 43758.5453;
    (x - x.floor()) * 2.0 - 1.0
}

/// 压枪力度抖动幅度 (±12%)
pub(super) const COMP_JITTER: f32 = 0.12;
