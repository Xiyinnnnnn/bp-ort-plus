// bp-ort v6.0 + v6.1 接线层
// 参考包 bp_ort_v6.0_v6.1_merged_2026-12-28.zip (桌面)
//
// 参考模块本体 0 改动 (lib.rs 用 #[path] 声明成合法模块名):
//   dual_channel_mixer_v6.0.rs        BodyIntent / EyesIntent / FinalUserCmd / mix_dual_channel_to_usercmd
//   weapon_mobility_policy_v6.0.rs    WeaponMobilityClass / evaluate_weapon_mobility_policy
//   sweaty_human_preset_v6.1.rs       BotDifficultyTier / BotTuningPreset
//
// 本层做的事:
//   1. 双通道 (Body 世界方向 + Eyes 准星开火):
//      各层仍按老口径写 cmd.move_(视角本地) → 本层在 basic_combat 出口**立刻**把本地量反解成世界 XY 存下来,
//      等后面 v55/v57/v58/v59 改完视角 (抓钩/捏雷/滑铲跳/听声瞥枪/蹲射) 之后, 在 tick 末尾用**最终视角**
//      重新投影一次 (这才是「世界→视角」单点投影, 修的是「改视角后脚步方向被带偏」)
//   2. 开火不锁脚 (README 第 1 步): 开火/开镜且 move_ = 0 且不属显式停脚白名单 → 按武器机动策略的最小
//      移速比例补一段纯横移 (Body 通道注入, 经同一个混合器投影)
//   3. 武器边跑边打策略: 强腰射枪(SMG/霰弹/Volt)近中距 / 空中 → 抑制 ADS (清 Zoom 按钮), 保满速
//   4. 三档拟人预设: 默认 SweatyAce, 环境变量 BPORT_TIER=Casual|Veteran|SweatyAce 可切
//      常量映射在 basic_combat.rs (human_aim / 受击延迟 / 抖步换向 / 闪避跳 / 残血补刀) 与
//      titan_v493.rs (titan_optics) 里, 本层只导出 preset()
//   5. 判活串: TF2BOT v6.0 mixer selfcheck / TF2BOT v6.0 run_and_gun: iron|titan
//
// 近似口径:
//   - 引擎无「墙跑中」API → 离地即当高机动 (is_wallrunning_or_grapple 传 !on_ground)
//   - 后置层 (v55/v57/v58/v59) 自己覆写 move_ 时, 本层用「末尾视角」反解 → 等于放行它们原值, 只做显式停脚/腰射策略
//   - 显式停脚白名单: A-Wall / 掩体窗口蹲 / 滑铲 / 接电池 / 自己放烟 / 泰坦脱困 / v5.7 任一层接管 / 嘲讽(本层之后执行)
#![deny(clippy::unwrap_used, clippy::expect_used)]
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};
use std::sync::OnceLock;

use parking_lot::Mutex;
use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::{
    classes::{get_player_titan_class, TitanClass as TC},
    utils::{get_player_index, get_weaponx_name, lookup_ent, nudge_type},
};

use crate::bindings::{Action, CUserCmd};
use crate::bots::{cmds_helper::CUserCmdHelper, cmds_utils::*, BotData};
use crate::dual_channel_mixer_v6_0::{mix_dual_channel_to_usercmd, BodyIntent, EyesIntent};
use crate::sweaty_human_preset_v6_1::{BotDifficultyTier, BotTuningPreset};
use crate::weapon_mobility_policy_v6_0::{evaluate_weapon_mobility_policy, WeaponMobilityClass};

/// 开火时注入横移的最小/最大幅度
const INJECT_MIN_SCALE: f32 = 0.35;
/// body 长度小于这个值 = 停脚
const STOP_EPS: f32 = 0.05;
/// 判活串限频 (ms)
const LOG_MS: i32 = 1000;

// ---------------------------------------------------------------- 档位

static TIER: AtomicU8 = AtomicU8::new(255);

/// 当前难度档 (默认 SweatyAce, 可由环境变量 BPORT_TIER 覆盖)
pub(super) fn tier() -> BotDifficultyTier {
    let cur = TIER.load(Ordering::Relaxed);
    if cur != 255 {
        return match cur {
            0 => BotDifficultyTier::Casual,
            1 => BotDifficultyTier::Veteran,
            _ => BotDifficultyTier::SweatyAce,
        };
    }
    let env = std::env::var("BPORT_TIER")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let t = match env.as_str() {
        "casual" => BotDifficultyTier::Casual,
        "veteran" => BotDifficultyTier::Veteran,
        _ => BotDifficultyTier::SweatyAce,
    };
    TIER.store(
        match t {
            BotDifficultyTier::Casual => 0,
            BotDifficultyTier::Veteran => 1,
            BotDifficultyTier::SweatyAce => 2,
        },
        Ordering::Relaxed,
    );
    t
}

/// v6.1 三档拟人预设 (basic_combat / titan_v493 的常量映射源)
pub(super) fn preset() -> BotTuningPreset {
    tier().preset()
}

// ---------------------------------------------------------------- 每 bot 状态 (全局表, 不动 BotData)

#[derive(Default)]
struct V60Bot {
    /// capture 下来的身体方向 (世界 XY, 未归一化, 长度 = 当时的移速比例)
    world_xy: [f32; 2],
    /// capture 时 cmd.move_ 的本地值 (用来判「后面的层有没有覆写」)
    local_ref: [f32; 2],
    /// capture 之后已被本层消费 (防跨 tick 读旧值)
    have_body: bool,
}

static G: OnceLock<Mutex<HashMap<usize, V60Bot>>> = OnceLock::new();

fn global() -> &'static Mutex<HashMap<usize, V60Bot>> {
    G.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 换局/换图: 清空 capture 缓存 (其余状态本来就是每 tick 重算的)
pub(super) fn reset() {
    global().lock().clear();
}

// ---------------------------------------------------------------- 数学 / 自检

/// 本地 (前, 右) → 世界 XY: fwd=(cos,sin), right=(sin,-cos)  (与 apply_move_local 同一套)
fn local_to_world(local: [f32; 2], yaw_deg: f32) -> [f32; 2] {
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    [
        local[0] * cy + local[1] * sy,
        local[0] * sy - local[1] * cy,
    ]
}

/// README 第 2 步的符号自检: 朝正东 (yaw=0) 时世界移动目标正南 (0,-1) 必须输出纯向右横移 (side=+1)
fn mixer_selfcheck() -> (f32, f32) {
    let body = BodyIntent {
        world_move_xy: [0.0, -1.0],
        move_scale: 1.0,
        explicit_stop: false,
        jump: false,
        duck: false,
        dash: false,
    };
    let eyes = EyesIntent {
        aim_yaw_deg: 0.0,
        aim_pitch_deg: 0.0,
        attack: true,
        zoom_ads: false,
        reload: false,
        prefer_hipfire_speed: false,
    };
    let out = mix_dual_channel_to_usercmd(body, eyes);
    (out.forward_move, out.side_move)
}

fn log_selfcheck_once() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::Relaxed) {
        return;
    }
    let (f, s) = mixer_selfcheck();
    let ok = f.abs() < 1e-3 && (s - 1.0).abs() < 1e-3;
    log::info!(
        "TF2BOT v6.0 mixer selfcheck: east body south dir -> forward={:.2} side={:.2} right_positive={} tier={:?}",
        f,
        s,
        ok,
        tier()
    );
}

fn log_rate(slot: &AtomicI32, now: f32, f: impl FnOnce()) {
    let ms = (now * 1000.0) as i32;
    if ms - slot.load(Ordering::Relaxed) >= LOG_MS {
        slot.store(ms, Ordering::Relaxed);
        f();
    }
}

// ---------------------------------------------------------------- 武器分类 (v6.0 policy 的入参)

fn weapon_mobility_class(name: &str) -> WeaponMobilityClass {
    match name {
        // 强腰射跑打
        "mp_weapon_car" | "mp_weapon_r97" | "mp_weapon_alternator_smg" | "mp_weapon_hemlok_smg"
        | "mp_weapon_shotgun" | "mp_weapon_mastiff" | "mp_weapon_shotgun_pistol"
        | "mp_weapon_smart_pistol" => WeaponMobilityClass::HipfireRunAndGun,
        // 狙击 / 精确点射 需要短开镜
        "mp_weapon_sniper" | "mp_weapon_dmr" | "mp_weapon_doubletake"
        | "mp_weapon_charge_rifle" | "mp_weapon_defender" => WeaponMobilityClass::SniperQuickScope,
        // 其余主武器 (R-201/平线/机枪/榴弹/能量) 走「落地短开镜 + 移动腰射」折中
        _ => WeaponMobilityClass::PrecisionBurst,
    }
}

fn active_weapon_name(player: &CPlayer, helper: &CUserCmdHelper) -> String {
    lookup_ent(player.m_inventory.activeWeapon, helper.sv_funcs)
        .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
        .unwrap_or_default()
        .to_string()
}

/// 移动按钮与 `cmd.move_` 对齐 (清掉旧的进退位, 按前向量重刷)
fn refresh_move_buttons(cmd: &mut CUserCmd) {
    cmd.buttons &= !(Action::Forward as u32
        | Action::Back as u32
        | Action::Walk as u32
        | Action::Speed as u32);
    if cmd.move_.x > 0.2 {
        cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
    } else if cmd.move_.x < -0.2 {
        cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
    }
}

// ---------------------------------------------------------------- 铁驭

/// basic_combat 出口调用: 把「刚决定好的身体方向」从视角本地反解成世界 XY 存下来
pub(super) fn pilot_capture_body(cmd: &CUserCmd, player: &CPlayer) {
    let idx = get_player_index(player);
    let local = [cmd.move_.x, cmd.move_.y];
    let world = local_to_world(local, cmd.world_view_angles.y);
    let mut g = global().lock();
    let e = g.entry(idx).or_default();
    e.world_xy = world;
    e.local_ref = local;
    e.have_body = true;
}

/// tick 末尾调用 (v5.9 之后 / taunt 之前): 世界→最终视角 投影 + 武器腰射策略 + 开火不锁脚
pub(super) fn pilot_tick_and_apply_v60(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
) {
    log_selfcheck_once();
    let now = helper.globals.curTime;
    let idx = get_player_index(player);

    // ---- 武器机动策略 ----
    let wname = active_weapon_name(player, helper);
    let cls = weapon_mobility_class(&wname);
    let dist = if local_data.v57_tgt_valid {
        distance(player.m_vecAbsOrigin, local_data.v57_tgt)
    } else {
        9999.0
    };
    let on_ground =
        unsafe { (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player)) } != 0;
    // 近似: 引擎无墙跑 API → 离地/高速即当高机动
    let dec = evaluate_weapon_mobility_policy(cls, dist, on_ground, !on_ground);

    // ---- 取回 body (world XY) ----
    let (mut world, local_ref, had_body) = {
        let mut g = global().lock();
        match g.get_mut(&idx) {
            Some(b) if b.have_body => {
                b.have_body = false;
                (b.world_xy, b.local_ref, true)
            }
            _ => ([0.0, 0.0], [0.0, 0.0], false),
        }
    };
    // v6.3: rewritten 提到外层 (路线选择 / 边跑边打底线只在没有后置层覆写时介入)
    let mut rewritten = false;
    if !had_body {
        // 没 capture 到 (被上游短路的分支): 直接按当前视角反解, 保证不丢走位
        world = local_to_world([cmd.move_.x, cmd.move_.y], cmd.world_view_angles.y);
    } else {
        rewritten = (cmd.move_.x - local_ref[0]).abs() > 1e-6
            || (cmd.move_.y - local_ref[1]).abs() > 1e-6;
        if rewritten {
            // 后置层 (v55/v57/v58/v59) 自己改了 move_ → 用末尾视角反解 = 放行原值
            world = local_to_world([cmd.move_.x, cmd.move_.y], cmd.world_view_angles.y);
        }
    }

    // ---- 显式停脚白名单 ----
    let explicit_stop = local_data.awall_until > now
        || local_data.window_enter > 0.0
        || local_data.slide_until > now
        || local_data.battery_run_until > now
        || (local_data.v57_own_smoke_t > 0.0 && now - local_data.v57_own_smoke_t < 3.0);

    let firing = cmd.buttons & Action::Attack as u32 != 0;
    let zooming = cmd.buttons & Action::Zoom as u32 != 0;

    // ---- v6.3 ① 高速路线选择 (赶路期: 墙跑 > 高点 > 滑铲跳 > 掩体边缘 > 平地) ----
    let mut move_scale = 1.0;
    if !explicit_stop && !rewritten {
        if let Some((w, jump)) = super::v63_apply::pilot_route_select(
            cmd, player, helper, local_data, world, firing || zooming,
        ) {
            world = w;
            if jump {
                cmd.buttons |= Action::Jump as u32;
            }
        }
    }

    // ---- v6.3 ② 边跑边打硬性底线 (开火/跟枪期: 最小移速 + 战斗横移) ----
    let mut enforced = false;
    if !explicit_stop && !rewritten {
        if let Some((w, s)) = super::v63_apply::pilot_run_and_gun(
            cmd, player, helper, local_data, world, explicit_stop, firing, zooming,
        ) {
            world = w;
            move_scale = s;
            enforced = true;
        }
    }

    // ---- 开火不锁脚 (v6.0 兜底): v6.3 底线没接管时, 开火/开镜且停脚 → 按策略最小移速补横移 ----
    let blen = (world[0] * world[0] + world[1] * world[1]).sqrt();
    let mut injected = false;
    if !enforced && !explicit_stop && (firing || zooming) && blen < STOP_EPS {
        let s = dec.min_move_scale.clamp(INJECT_MIN_SCALE, 1.0);
        // strafe_dir 默认 0.0 → 惰性当 +1 (右)
        let dir = if local_data.strafe_dir >= 0.0 { 1.0 } else { -1.0 };
        let (sy, cy) = cmd.world_view_angles.y.to_radians().sin_cos();
        // 纯横移: 世界方向 = right * dir, right = (sin, -cos)
        world = [sy * dir * s, -cy * dir * s];
        injected = true;
    }

    // ---- Eyes 通道 (视角/开火/开镜) + 末尾统一投影 ----
    let eyes = EyesIntent {
        aim_yaw_deg: cmd.world_view_angles.y,
        aim_pitch_deg: cmd.world_view_angles.x,
        attack: firing,
        zoom_ads: zooming,
        reload: cmd.buttons & Action::Reload as u32 != 0,
        // 强腰射枪近中距/空中 → 抑制 ADS 减速
        prefer_hipfire_speed: dec.prefer_hipfire_speed || !dec.allow_ads,
    };
    let body = BodyIntent {
        world_move_xy: world,
        move_scale,
        explicit_stop,
        jump: cmd.buttons & Action::Jump as u32 != 0,
        duck: cmd.buttons & Action::Duck as u32 != 0,
        dash: cmd.buttons & Action::Dodge as u32 != 0,
    };
    let out = mix_dual_channel_to_usercmd(body, eyes);
    cmd.move_ = Vector3::new(out.forward_move, out.side_move, 0.0);
    if out.zoom {
        cmd.buttons |= Action::Zoom as u32;
    } else {
        cmd.buttons &= !(Action::Zoom as u32);
    }
    refresh_move_buttons(cmd);

    static SLOT: AtomicI32 = AtomicI32::new(-1000000);
    log_rate(&SLOT, now, || {
        log::info!(
            "TF2BOT v6.0 run_and_gun: iron w={} dist={:.0} ground={} ads={} hip={} scale={:.2} inject={} stop={} tier={:?} v63_enforce={} v63_scale={:.2}",
            if wname.is_empty() { "?" } else { &wname },
            dist,
            on_ground,
            out.zoom,
            eyes.prefer_hipfire_speed,
            dec.min_move_scale,
            injected,
            explicit_stop,
            tier(),
            enforced,
            move_scale
        );
    });
}

// ---------------------------------------------------------------- 泰坦

/// 泰坦: 主走位决策做完之后 (v5.7/v5.8/v5.9 之前) 调用, 记下身体世界方向
pub(super) fn titan_capture_body(cmd: &CUserCmd, player: &CPlayer) {
    pilot_capture_body(cmd, player);
}

/// 泰坦 tick 末尾 (v5.9 之后 / `cmd.camera_angles = ...` 之前) 调用
pub(super) fn titan_tick_and_apply_v60(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
    v57_t_active: bool,
) {
    if v57_t_active {
        // v5.7 任一层 (核爆逃生/雷烟/留烟反骑乘/团队配合/蹲射) 接管 → 让位
        return;
    }
    log_selfcheck_once();
    let now = helper.globals.curTime;
    let idx = get_player_index(player);

    let own_cls = get_player_titan_class(player).unwrap_or_default();
    let cls = if own_cls == TC::Northstar {
        WeaponMobilityClass::NorthstarRailgun
    } else {
        WeaponMobilityClass::TitanPrimary
    };
    let dist = if local_data.v57_tgt_valid {
        distance(player.m_vecAbsOrigin, local_data.v57_tgt)
    } else {
        9999.0
    };
    let dec = evaluate_weapon_mobility_policy(cls, dist, true, false);

    let (mut world, local_ref, had_body) = {
        let mut g = global().lock();
        match g.get_mut(&idx) {
            Some(b) if b.have_body => {
                b.have_body = false;
                (b.world_xy, b.local_ref, true)
            }
            _ => ([0.0, 0.0], [0.0, 0.0], false),
        }
    };
    let mut rewritten = false; // v6.3: 提到外层 (见铁驭段同名变量)
    if !had_body {
        world = local_to_world([cmd.move_.x, cmd.move_.y], cmd.world_view_angles.y);
    } else {
        rewritten = (cmd.move_.x - local_ref[0]).abs() > 1e-6
            || (cmd.move_.y - local_ref[1]).abs() > 1e-6;
        if rewritten {
            world = local_to_world([cmd.move_.x, cmd.move_.y], cmd.world_view_angles.y);
        }
    }

    // 显式停脚白名单 (泰坦侧): 脱困 / 自己放烟 / A-Wall
    let explicit_stop = local_data.titan_corner_escape_until > now
        || local_data.awall_until > now
        || (local_data.v57_own_smoke_t > 0.0 && now - local_data.v57_own_smoke_t < 3.0);

    let firing = cmd.buttons & Action::Attack as u32 != 0;
    let zooming = cmd.buttons & Action::Zoom as u32 != 0;

    // ---- v6.3 边跑边打硬性底线 (泰坦侧: 最小移速 0.90 + 战斗横移) ----
    let mut move_scale_t = 1.0;
    let mut enforced_t = false;
    if !explicit_stop && !rewritten {
        if let Some((w, s)) = super::v63_apply::titan_run_and_gun(
            cmd, player, helper, local_data, world, explicit_stop, firing, zooming,
        ) {
            world = w;
            move_scale_t = s;
            enforced_t = true;
        }
    }

    let blen = (world[0] * world[0] + world[1] * world[1]).sqrt();
    let mut injected = false;
    if !enforced_t && !explicit_stop && (firing || zooming) && blen < STOP_EPS {
        // 泰坦开火不锁脚: 按 titan_move_dir 交替横移
        let s = dec.min_move_scale.clamp(INJECT_MIN_SCALE, 1.0);
        let dir = if local_data.titan_move_dir >= 0.0 { 1.0 } else { -1.0 };
        let (sy, cy) = cmd.world_view_angles.y.to_radians().sin_cos();
        world = [sy * dir * s, -cy * dir * s];
        injected = true;
    }

    let eyes = EyesIntent {
        aim_yaw_deg: cmd.world_view_angles.y,
        aim_pitch_deg: cmd.world_view_angles.x,
        attack: firing,
        zoom_ads: zooming,
        reload: cmd.buttons & Action::Reload as u32 != 0,
        prefer_hipfire_speed: dec.prefer_hipfire_speed || !dec.allow_ads,
    };
    let body = BodyIntent {
        world_move_xy: world,
        move_scale: move_scale_t,
        explicit_stop,
        jump: cmd.buttons & Action::Jump as u32 != 0,
        duck: cmd.buttons & Action::Duck as u32 != 0,
        dash: cmd.buttons & Action::Dodge as u32 != 0,
    };
    let out = mix_dual_channel_to_usercmd(body, eyes);
    cmd.move_ = Vector3::new(out.forward_move, out.side_move, 0.0);
    if out.zoom {
        cmd.buttons |= Action::Zoom as u32;
    } else {
        cmd.buttons &= !(Action::Zoom as u32);
    }
    refresh_move_buttons(cmd);

    static SLOT_T: AtomicI32 = AtomicI32::new(-1000000);
    log_rate(&SLOT_T, now, || {
        log::info!(
            "TF2BOT v6.0 run_and_gun: titan cls={:?} dist={:.0} ads={} hip={} scale={:.2} inject={} stop={} tier={:?} v63_enforce={} v63_scale={:.2}",
            own_cls,
            dist,
            out.zoom,
            eyes.prefer_hipfire_speed,
            dec.min_move_scale,
            injected,
            explicit_stop,
            tier(),
            enforced_t,
            move_scale_t
        );
    });
}
