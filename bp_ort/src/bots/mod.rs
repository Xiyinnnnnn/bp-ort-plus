use chrono::Datelike;
use mid::utils::from_char_ptr;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use rand::Rng;
use rrplug::{
    bindings::{
        class_types::{
            cbaseentity::CBaseEntity,
            client::{CClient, SignonState},
            cplayer::CPlayer,
        },
        cvar::convar::FCVAR_GAMEDLL,
    },
    exports::OnceCell,
    mid::{squirrel::SQVM_SERVER, utils::try_cstring},
    prelude::*,
};
use shared::{
    bindings::HostState,
    classes::TitanClass,
    utils::{get_player_index, nudge_type},
};
use simple_bot_manager::ManagerData;
use std::{
    cell::RefCell,
    collections::HashMap,
    ops::Not,
    sync::atomic::{AtomicI32, AtomicU32, Ordering},
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;

use crate::{
    PLUGIN,
    bindings::{ENGINE_FUNCTIONS, EngineFunctions, SERVER_FUNCTIONS, ServerFunctions},
    bots::{
        convars::register_required_convars,
        debug_commands::register_debug_concommands,
        detour::{hook_engine, hook_server},
    },
    interfaces::ENGINE_INTERFACES,
    navmesh::{Hull, navigation::Navigation},
    utils::{get_c_char_array, iterate_c_array_sized},
};

pub mod mv_core; // v7.0 机动判定纯逻辑核 (DLL + 离线仿真共用)
mod cmds;
mod cmds_exec;
mod cmds_helper;
mod cmds_interface;
pub mod cmds_utils;
mod convars;
mod debug_commands;
mod detour;
mod netvars;
mod persistence;
mod set_on_join;
mod simple_bot_manager;

pub const DEFAULT_SIMULATE_TYPE: i32 = 6;
pub const OCTBOTS_SIMULATE_TYPE: i32 = 100;

static BASE_AIM_PENALTY: OnceCell<ConVarStruct> = OnceCell::new();
static CLAN_TAG_CONVAR: OnceCell<ConVarStruct> = OnceCell::new();
pub static SIMULATE_TYPE_CONVAR: OnceCell<ConVarStruct> = OnceCell::new();
pub static UWUFY_CONVAR: OnceCell<ConVarStruct> = OnceCell::new();
static NAV_DEBUG_CONVAR: OnceCell<ConVarStruct> = OnceCell::new();

pub static AIM_PENALTY_VALUE: AtomicI32 = AtomicI32::new(100);

pub(super) static BOT_DATA_MAP: EngineGlobal<RefCell<Lazy<[BotData; 64]>>> =
    EngineGlobal::new(RefCell::new(Lazy::new(|| {
        std::array::from_fn(|_| BotData::default())
    })));
pub(super) static SHARED_BOT_DATA: EngineGlobal<Lazy<RefCell<BotShared>>> =
    EngineGlobal::new(Lazy::new(|| RefCell::new(BotShared::default())));

#[derive(Debug, Default)]
pub(super) struct BotData {
    sim_type: Option<i32>,
    edict: u16,
    titan: TitanClass,
    counter: u32,
    nav_query: Option<Navigation>,
    next_target_pos: Vector3,
    last_dodge: f32,
    jump_delay: f32,
    jump_delay_obstacle: f32,
    jump_hold: u32,
    last_bad_path: f32,
    last_target_index: usize,
    target_pos: Vector3,
    last_shot: f32,
    should_recalculate_path: bool,
    next_check: f32,
    has_started_to_slide_hop: bool,
    approach_range: Option<f32>,
    spread: [Vector3; 20],
    spread_offset: usize,
    patrol_target: Option<Vector3>,
    last_moved_from_cap: f32,
    opening_spread_since: Option<f32>,
    next_nav_retry: f32,
    next_path_jump: Option<u8>,
    path_progress_time: f32,
    waypoint_best_distance: f32,
    avoid_until: f32,
    avoid_start: f32,
    avoid_side: f32,
    next_obstacle_check: f32,
    next_lookahead_time: f32,
    last_path_tick: f32,
    last_jump_log_time: f32,
    titan_target_ok: bool,
    next_titan_target_check: f32,
    blocked_target_pos: [Vector3; 4],
    blocked_target_until: [f32; 4],
    blocked_target_slot: usize,
    last_move_origin: Vector3,
    last_move_time: f32,
    // ---- v2 拟人化状态 (瞄准/走位/飞天大草/滑铲跳) ----
    aim_cur: Vector3,
    aim_vel: Vector3,
    aim_goal: Vector3,
    aim_phase: f32,
    aim_last_time: f32,
    aim_target_since: f32,
    aim_target_idx: usize,
    aim_boot: bool,
    strafe_dir: f32,
    strafe_next: f32,
    jump_next: f32,
    dive_start: f32,
    dive_stage: u8,
    dive_next: f32,
    slide_next: f32,
    slide_duck_until: f32,
    // ---- v3 轻量仇恨表 (aggro) ----
    aggro_idx: usize,
    aggro_score: f32,
    aggro_time: f32,
    // ---- v6.24 仇恨记忆: 4 槽记「谁在打我」, 3s 半衰 (原来是即时 hint ×1.7, 不留记忆) ----
    threat_idx: [u32; 4],
    threat_val: [f32; 4],
    threat_tick: f32,
    seen_time: f32,
    seen_pos: Vector3,
    ordnance_next: f32,
    // ---- v3 装备个性 / 立体机动 ----
    weapon_class: u8,
    weapon_check: f32,
    wall_side: f32,
    wall_jump_next: f32,
    ability_next: f32,
    sonar_next: f32,
    melee_next: f32,
    awall_until: f32,
    last_path_target: Vector3,
    mob_samples: u32,
    mob_air_samples: u32,
    mob_peak_spd: f32,
    mob_grapple_ok: u32,
    grapple_release_at: f32,
    grapple_next: f32,
    grapple_mode: u8,
    grapple_hold_start: f32,
    grapple_start_yaw: f32,
    grapple_side: f32,
    grapple_anchor: Vector3, // v6.33 钩爪锚点坐标 (拉拽全程按住技能键 + 视线锁锚点)
    stim_rush_until: f32,
    cloak_flank_until: f32,
    frag_boost_next: f32,
    mob_wall_scrape: u32,
    wall_kick_next: f32,
    wall_chain_until: f32,
    mob_wall_kick: u32,
    wall_scrape_until: f32,   // v6.12 单次蹭墙窗口终点 (防原地贴墙磨)
    wall_scrape_cd: f32,      // v6.12 蹭墙放弃后冷却
    ground_ticks: u8,
    stuck_hop_next: f32,
    last_jump_time: f32,
    double_jumped: bool,
    titan_move_until: f32,
    titan_move_dir: f32,
    // ---- v4.1 交火躲枪线 / 滑铲状态机 / 连蹲嘲讽 / 滑索 / 泰坦人格 ----
    evade_dir: f32,
    evade_until: f32,
    evade_next: f32,
    slide_until: f32,
    seen_kills: i32,
    zipline_next: f32,
    mob_zipline_ok: u32,
    mob_slide_ok: u32,
    mob_duck_killed: u32, // v6.30 全局闸削掉的低速蹲次数
    mob_duck_log_next: f32,
    mob_jump_killed: u32,
    mob_jump_log_next: f32,
    decoy_next: f32, // v7.11 幻影诱骗冷却
    duck_latch_until: f32, // v7.11 蹲下闩锁(防蹲起抖动)
    low_speed_since: f32,  // v7.11 低速起始时间(防蹲着左右走)
    // ---- v7.0 机动单一权威状态 ----
    mv_state: u8,
    mv_since: f32,
    mv_kick_next: f32,
    mv_wall_side: i8,
    mv_wall_since: f32,
    mv_kicks: u32,
    mv_hops: u32,
    mv_log_next: f32,
    titan_ord_next: f32,
    titan_persona: u8,
    // ---- v4.2 贴墙卡死升级 (6s 内二次卡 -> 拉黑目标 + 强制侧移+跳离开墙) ----
    stuck_count: u8,
    stuck_last_time: f32,
    stuck_escape_until: f32,
    stuck_escape_side: f32,
    // ---- v4.3 兔子跳 bhop 计数 ----
    mob_bhop_ok: u32,
    // ---- v4.6 屋子角落防蹭 (地面低速计时) ----
    stuck_since: f32,
    // ---- v4.7 滑铲跳/原地蹦抑制 ----
    stuck_hop_last: f32,
    stuck_hop_cnt: u8,
    // ---- v4.15 (Gemini v4.5 suite): 泰坦主动战斗 / 铁驭掩体拉扯 / 反发呆看门狗 ----
    titan_phase: u8,
    titan_phase_until: f32,
    titan_unreach_since: f32,
    titan_hp_prev: f32,
    titan_recent_dmg: f32,
    titan_shield_next: f32,
    titan_core_next: f32,
    titan_ord2_next: f32,
    titan_push_next: f32,
    titan_push_recalc: bool,
    idle_since: f32,
    unstick_until: f32,
    unstick_side: f32,
    cover_mode: u8,
    cover_until: f32,
    cover_pos: Vector3,
    cover_next: f32,
    cover_orbit: f32,
    cover_peek_fire: bool,
    cover_peek_next: f32,
    window_phase: u8,
    window_until: f32,
    window_enter: f32,
    window_hp: f32,
    // ---- v4.6 受击急转 / 铁驭反泰坦 / 泰坦反铁驭 / 榴弹弹道 ----
    dmg_hp_prev: i32,
    react_idx: usize,
    react_start: f32,
    react_until: f32,
    react_delay: f32,
    // ---- v5.1 听枪声辨位 (PVP 铁驭): 声源 / 反应延迟 / 回头看窗口 ----
    sound_pos: Vector3,
    sound_start: f32,
    sound_delay: f32,
    sound_until: f32,
    sound_idx: usize,
    heard_fire: f32,
    // ---- v5.1.1 听声拟人化: 起转角 / 跨度 / 用时 / 冷却 (缓入缓出, 不再每帧累加) ----
    sound_yaw0: f32,
    sound_pitch0: f32,
    sound_span_yaw: f32,
    sound_span_pitch: f32,
    sound_dur: f32,
    sound_cool_until: f32,
    anti_state: u8,
    poke_next: f32,
    titan_smoke_next: f32,
    grenade_aim: Vector3,
    grenade_hold_until: f32,
    // ---- v4.18 (参考包 v4.7): 泰坦对泰坦拟人对决状态机 / 防面壁 ----
    titan_duel_phase: u8,
    titan_duel_until: f32,
    titan_reset_next: f32,
    titan_counter_until: f32,
    titan_counter_idx: usize,
    titan_counter_cd: f32,
    titan_facewall_until: f32,
    titan_facewall_side: f32,
    titan_stuck_since: f32,
    // ---- v5.3.2 (参考包 v5.2.1): 泰坦墙角口袋脱困 / 门口拉扯 (4 向墙距) ----
    titan_corner_escape_until: f32,
    titan_corner_escape_move: [f32; 2],
    titan_corner_strafe_dir: f32,
    // ---- v4.18b (参考包 v4.7/.1): 下机捡电池 / 反抽帧确认延迟 ----
    battery_run_until: f32,
    titan_disembark_cd: f32,
    aim_acquire_jit: f32,
    // ---- v4.19 (参考包 v4.9): 七大泰坦连招剧本状态机 ----
    titan_pb: crate::bots::cmds::titan_playbooks::PbState,
    titan_pb_t: f32,
    titan_enemy_hp_prev: f32,
    // ---- v4.22 (参考包 v4.9.1~v4.9.3): 泰坦感知解耦 / 重火力压制 ----
    titan_los_last: f32,
    titan_powershot_next: f32,
    titan_gunshield_next: f32,
    titan_widen_cone: bool,
    // ---- v5.0.2 (参考包 ion/scorch/ronin boost): 三机专项增强状态 ----
    titan_boost: crate::bots::cmds::titan_v502::TrioBoostState,
    // ---- v5.0.1 (参考包 titan_base + monarch split): Layer 0 全泰坦基础性格 ----
    titan_base: crate::bots::cmds::titan_v501::TitanBaseState,
    // ---- v5.3 (参考包 v5.1+v5.2 整合): 威胁仇恨 / 反站桩 / 六角色推线 / 军团动态锥角 ----
    titan_aggro: crate::bots::cmds::titan_v51::TitanAggroState,
    titan_antistatic: crate::bots::cmds::titan_v51::AntiStaticState,
    titan_role: Option<crate::bots::cmds::titan_v52::TitanSquadRole>,
    titan_role_class: Option<shared::classes::TitanClass>,
    titan_aim_cone: f32,
    // ---- v5.3.5 (参考包 v5.3 拟人化收尾): 北极星满蓄力 / 被偷电池捡回 / 骑乘事件记忆 ----
    titan_northstar_charge: crate::bots::cmds::titan_v53::NorthstarChargeState,
    titan_reclaim: crate::bots::cmds::titan_v53::ReclaimBatteryState,
    titan_rodeoed_prev: bool,
    // ---- v5.4 (参考包 community_taunts): 击杀后社区嘲讽状态机 (铁驭+泰坦通用) ----
    pub(super) taunt: crate::bots::cmds::taunt_v54::TauntState,
    // ---- v5.5+v5.6 (合并包 2026-12-27): 抓钩骑泰坦 / 蹭墙跳 / 北极星找枪线 ----
    v55_grapple: crate::bots::cmds::grapple_rodeo_v55::GrappleRodeoState,
    v55_parkour: crate::bots::cmds::wall_parkour_v55::WallParkourState,
    v56_ns_repo: crate::bots::cmds::northstar_repo_v56::NorthstarRepoState,
    // ---- v5.7 完整合并包 (参考包 bp_ort_v5.7_complete_2026-12-27, 含 v5.7.1 泰坦蹲射) ----
    v57_anti_titan: crate::bots::cmds::pilot_anti_titan_v57::AntiTitanState,
    v57_frag: crate::bots::cmds::pilot_frag_cook_v57::FragCookState,
    v57_slidehop: crate::bots::cmds::pilot_move_tact_v57::SlideHopState,
    v57_last_t: f32,
    /// basic_combat 存的「本 tick 目标快照」: 位置 / 有没有目标 / 是泰坦吗 / 有视线吗
    v57_tgt: Vector3,
    v57_tgt_valid: bool,
    v57_tgt_is_titan: bool,
    v57_tgt_visible: bool,
    /// 读盾近似: 「在开火却打不掉血」起始时间 + 最近一次开火时间
    v57_block_since: f32,
    v57_last_fire_t: f32,
    /// v5.7.2: 泰坦自己放电子烟的时刻 (留烟反骑乘 / 烟雾阵营缺失时的兜底)
    v57_own_smoke_t: f32,
    // ---- v6.2 去挂感瞄准 (参考包 aim_de_robot_and_preaim_v6.2): 预瞄加速反应 + 首次甩枪过冲 ----
    /// 切目标那一刻准星已经在预瞄角附近 (<= 22°)
    v62_preaimed: bool,
    /// 上一帧是否在甩枪 (只在 false→true 沿触发过冲)
    v62_flick_prev: bool,
    /// 过冲起始时刻 + 方向 (y=偏航, p=俯仰)
    v62_over_t: f32,
    v62_over_dir_y: f32,
    v62_over_dir_p: f32,
    // ---- v6.3 底层 3 点微改 + 跑打/弹道/预瞄 (参考包 bp_ort_v6.3_final_handoff_2026-12-28) ----
    /// 目标速度 (世界向量, basic_combat 取目标速度时顺手存, v6.3 提前量用)
    v63_tgt_vel: Vector3,
    /// 弹道武器初速 u/s (0 = 即时命中); 只给确实有飞行时间的枪填
    v63_proj_speed: f32,
    /// 高速路线选择: 上次重算时刻 / 相对导航方向的偏转角 (度) / 选的路线种类 / 要不要起跳
    v63_route_t: f32,
    v63_route_dyaw: f32,
    v63_route_kind: u8,
    v63_route_jump: bool,
    /// 路线起跳冷却 (别每 tick 蹦)
    v63_jump_next: f32,
    /// 路线偏转上次换线时刻 (滞回, 防每 0.5s 左右横跳)
    v63_route_chg_t: f32,
    /// 捏雷: 上次 v6.3 抛物线解日志时刻
    v63_frag_log_t: f32,
    // ---- v7.3 射速/压枪/预瞄区/远距受击/扎堆 ----
    v73_fire_mode: u8,
    v73_fire_rps: f32,
    v73_next_click: f32,
    v73_aim_off: f32,
    v73_dist: f32,
    v73_zone: bool,
    v73_spray_t: f32,
    v73_log_next: f32,
    v73_hit_att: u32,
    v73_hit_t: f32,
    v73_react_at: f32,
    v73_evade_until: f32,
    v73_clump_n: u32,
    v73_clump_log_next: f32,
    v73_suppress_until: f32, // v7.4 受击后 0.9s 立即开火(威慑)窗
    v74_prev_view: Vector3,  // v7.4 出口视角限速: 上一 tick 实际下发角
    v74_prev_t: f32,
    v74_clamp_n: u32,
    v74_clamp_log_next: f32,
    // ---- v7.5 距离精度 / 破片雷真值 / 被狙复仇 ----
    v75_grudge_idx: u32,
    v75_grudge_pos: Vector3,
    v75_grudge_until: f32,
    v75_throw_next: f32,
    v75_log_next: f32,
    // ---- v7.6 雷烟炸蛛闪避 / 距离反应-开火曲线 / 近身秒拳 ----
    v76_melee_next: f32,
    v76_escape_dir: [f32; 2],
    v76_last_t: f32,
    v76_log_next: f32,
    v76_melee_log_next: f32,
    // ---- v7.7 准度上调两档 / 胸头打点 / 受击爆发 ----
    v77_boost_until: f32,
    v77_log_next: f32,
    // ---- v7.8 开火频率两档 / 视距 / 残血掩体 ----
    v78_log_next: f32,
    // ---- v7.9 半自动全自动 / 刚枪左右机动(蹭墙跑) ----
    v79_strafe_dir: f32,
    v79_strafe_next: f32,
    v79_hop_next: f32,
    v79_wall_next: f32,
    v79_log_next: f32,
    v79_click_on: bool, // v7.9b 半自动松键/按键交替 (按住只响 1 枪)
    // ---- v7.11 预瞄增强: 最后见过的敌人 (胸口点 + 速度) ----
    v711_last_seen_pos: Vector3,
    v711_last_seen_vel: Vector3,
    v711_last_seen_t: f32,
    // ---- v7.12 真值命中盒 (trace 实测, 替掉拍脑袋的 36u/56u) ----
    v712_box_top: f32,
    v712_box_bot: f32,
    v712_head_top: f32,
    v712_head_bot: f32,
    v712_grp_top: i32,
    v712_grp_body: i32,
    v712_box_ok: bool,
    v712_box_t: f32,
    v712_box_idx: u32,
    v712_log_next: f32,
    // ---- v7.13 压枪钳位 (武器脚本真值算出: 稳态后坐×1.8) ----
    v713_pc_x: f32,
    v713_pc_y: f32,
    v713_punch_lx: f32, // v7.13 压枪滞后状态 (拟人: 0.08s 一阶滞后)
    v713_punch_ly: f32,
    v713_punch_t: f32,
}

#[derive(Debug)]
pub(super) struct BotShared {
    reserved_targets: [(f32, u32); 64],
    claimed_hardpoints: HashMap<Vector3, usize>,
    /// (到期时间, 认领者 player_index) —— 团队黑板: 同一目标不扎堆
    claimed_targets: [(f32, u32); 32],
}

impl Default for BotShared {
    fn default() -> Self {
        Self {
            reserved_targets: std::array::from_fn(|_| Default::default()),
            claimed_hardpoints: HashMap::new(),
            claimed_targets: std::array::from_fn(|_| Default::default()),
        }
    }
}

#[derive(Debug)]
pub struct Bots {
    pub clang_tag: Mutex<String>,
    pub generic_bot_names: Mutex<Vec<String>>,
    pub next_bot_names: Mutex<Vec<String>>,
    pub max_players: AtomicU32,
    pub max_teams: AtomicU32,
    pub player_names: Mutex<HashMap<[i8; 32], (String, String)>>,
    pub manager_data: Mutex<simple_bot_manager::ManagerData>,
    pub external_simulations: &'static cmds_interface::ExternalSimulations,
    pub bot_loadouts: persistence::BotLoadouts,
}

impl Plugin for Bots {
    const PLUGIN_INFO: PluginInfo =
        PluginInfo::new(c"Bots", c"BOTS_____", c"BOTS", PluginContext::all());

    fn new(_: bool) -> Self {
        register_sq_functions(bot_set_titan);
        register_sq_functions(bot_set_target_pos);
        register_sq_functions(bot_set_sim_type);
        register_sq_functions(bot_spawn);
        register_sq_functions(remember_name_override);
        register_sq_functions(remember_name_override_uid);
        simple_bot_manager::register_manager_sq_functions();
        let external_simulations = unsafe {
            register_interface(
                "ExternalSimulation001",
                cmds_interface::ExternalSimulations::new(),
            )
        };

        let mut bot_names = [
            "FiveBots",
            "bot",
            "botornot",
            "perhaps_bot",
            "synbotli",
            "thx_bob",
            "Botar",
            "hOlOB0t",
            "ctalover",
            "Bot3000",
            "okhuh",
            "BOT-7274",
            "Standby_For_BotFall",
            "rust<3",
            "FiftyBots",
            "yesbot",
            "bobthebot",
            "Ihatewarnings",
            "Triboty",
            "bornet",
            "4b",
            "BlueBot",
            "Bobby_McBotFace",
            "JustANormalBot",
            "Bot0358",
            "Bot9182",
            "ABotPlaysGames",
            "GeckoBot",
            "FrontierBotter",
            "UniBot",
            "Bolf109909",
            "ASillyBot",
            "peaceofthebots",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();

        let time = chrono::Utc::now();

        if time.month() == 12 && time.day() > 15 {
            bot_names = [
                "santa",
                "5minutes",
                "christmas_in_a_week",
                "overworked_elf",
                "santa_missile",
                "sled",
                "skates",
                "christmas_tree",
            ]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<String>>();

            bot_names.push(format!("waiting_for_{}", time.year() + 1));
        } else if time.month() == 1 && time.day() < 5 {
            bot_names.push(format!("it_s_{}_my_dudes", time.year()));
        }

        Self {
            clang_tag: Mutex::new("BOT".into()),
            next_bot_names: Mutex::new(bot_names.clone()),
            generic_bot_names: Mutex::new(bot_names),
            max_players: AtomicU32::new(32),
            max_teams: AtomicU32::new(2),
            player_names: Mutex::new(HashMap::new()),
            manager_data: Mutex::new(ManagerData::default()),
            external_simulations,
            bot_loadouts: persistence::BotLoadouts::new(),
        }
    }

    fn on_sqvm_created(&self, handle: &CSquirrelVMHandle, token: EngineToken) {
        match handle.get_context() {
            ScriptContext::SERVER => {}
            _ => return,
        }

        cmds::reset_on_new_game();

        SHARED_BOT_DATA.get(token).replace(BotShared::default());

        self.next_bot_names.lock().clear();

        let max_players: u32 = unsafe {
            from_char_ptr((ENGINE_FUNCTIONS.wait().get_current_playlist_var)(
                c"max_players"
                    .as_ptr()
                    .cast::<i8>()
                    .as_ref()
                    .unwrap_or_else(|| &*c"err".as_ptr()),
                false as i32,
            ))
        }
        .parse()
        .unwrap_or_else(|_| {
            log::warn!("max_players is undefined; using default of 32");
            32
        });

        let max_teams: u32 = unsafe {
            from_char_ptr((ENGINE_FUNCTIONS.wait().get_current_playlist_var)(
                c"max_teams"
                    .as_ptr()
                    .cast::<i8>()
                    .as_ref()
                    .unwrap_or_else(|| &*c"err".as_ptr()),
                false as i32,
            ))
        }
        .parse()
        .unwrap_or_else(|_| {
            log::warn!("max_teams is undefined; using default of 2");
            2
        });

        log::info!("MAX_PLAYERS is set to {max_players}");
        log::info!("MAX_TEAMS is set to {max_teams}");

        self.max_players.store(max_players, Ordering::Release);
        self.max_teams.store(max_teams, Ordering::Release);
    }

    fn on_sqvm_destroyed(&self, handle: &CSquirrelVMHandle, _token: EngineToken) {
        if let ScriptContext::SERVER = handle.get_context() {
            let engine_functions = ENGINE_FUNCTIONS.wait();
            unsafe {
                iterate_c_array_sized::<_, 32>(engine_functions.client_array.into())
                    .filter(|client| {
                        client.m_nSignonState == SignonState::FULL && client.m_bFakePlayer
                    })
                    .for_each(|client| {
                        (engine_functions.cclient_disconnect)(
                            (client as *const CClient).cast_mut(),
                            1,
                            c"no reason".as_ptr().cast(),
                        )
                    });
            }
        }
    }

    fn on_dll_load(&self, engine: Option<&EngineData>, dll_ptr: &DLLPointer, token: EngineToken) {
        match dll_ptr.which_dll() {
            rrplug::mid::engine::WhichDll::Engine => hook_engine(dll_ptr.get_dll_ptr()),
            rrplug::mid::engine::WhichDll::Server => hook_server(dll_ptr.get_dll_ptr()),
            _ => {}
        }

        let Some(engine) = engine else { return };

        let convar = ConVarStruct::try_new(
            &ConVarRegister {
                callback: Some(clang_tag_changed),
                ..ConVarRegister::mandatory(
                    "bot_clang_tag",
                    "BOT",
                    FCVAR_GAMEDLL as i32,
                    "the clan tag for the bot",
                )
            },
            token,
        )
        .expect("failed to register the convar");
        _ = CLAN_TAG_CONVAR.set(convar);

        let convar = ConVarStruct::try_new(
            &ConVarRegister {
                callback: Some(aim_penalty_changed),
                ..ConVarRegister::mandatory(
                    "bot_aim_penalty_speed",
                    "100",
                    FCVAR_GAMEDLL as i32,
                    "the speed at which bots start having random aim applied",
                )
            },
            token,
        )
        .expect("failed to register the convar");
        _ = BASE_AIM_PENALTY.set(convar);

        let simulate_convar = ConVarStruct::try_new(&ConVarRegister::new(
                "bot_cmds_type",
                if unsafe { GetModuleHandleA(c"octbots.dll".as_ptr().cast()) } == 0 {  DEFAULT_SIMULATE_TYPE.to_string()} else { OCTBOTS_SIMULATE_TYPE.to_string()  },
                FCVAR_GAMEDLL as i32,
                "the type of cmds running for bots; 0 = null, 1 = frog, 2 = following player 0, 3 = firing, 5 = firing and moving to a player, 5 = going forward",
            ), token
        ).expect("failed to register the convar");

        _ = SIMULATE_TYPE_CONVAR.set(simulate_convar);

        _ = UWUFY_CONVAR.set(
            ConVarStruct::try_new(
                &ConVarRegister::new(
                    "bot_uwufy",
                    "0",
                    FCVAR_GAMEDLL as i32,
                    "decides weather connecting player should have their name uwufyied",
                ),
                token,
            )
            .expect("failed to register the bot_uwufy convar"),
        );

        let nav_debug_default = std::env::var("TF2BOT_NAV_DEBUG")
            .ok()
            .and_then(|value| value.parse::<i32>().ok())
            .unwrap_or(0)
            .clamp(0, 2)
            .to_string();
        let nav_debug_convar = ConVarStruct::try_new(
            &ConVarRegister {
                callback: Some(nav_debug_changed),
                ..ConVarRegister::mandatory(
                    "bot_nav_debug",
                    nav_debug_default.as_str(),
                    FCVAR_GAMEDLL as i32,
                    "bot navigation logging: 0=off, 1=per-bot events, 2=verbose route events",
                )
            },
            token,
        )
        .expect("failed to register the bot_nav_debug convar");
        crate::navmesh::metrics::set_nav_debug_level(nav_debug_convar.get_value_i32());
        _ = NAV_DEBUG_CONVAR.set(nav_debug_convar);

        _ = engine.register_concommand_with_completion(
            "bot_spawn",
            spawn_fake_player_command,
            "spawns a bot",
            FCVAR_GAMEDLL as i32,
            spawn_fake_player_completion,
            token,
        );

        register_required_convars(engine, token);
        register_debug_concommands(engine, token);
        simple_bot_manager::register_manager_vars(engine, token);
    }

    fn runframe(&self, engine_token: EngineToken) {
        // v6.27 一次性: 把游戏真实移动 cvar 打出来 (仿真/手感全靠这几个数, 别再猜)
        {
            use std::sync::atomic::{AtomicBool, Ordering};
            static DUMPED: AtomicBool = AtomicBool::new(false);
            if !DUMPED.swap(true, Ordering::Relaxed) {
                let mut parts: Vec<String> = Vec::new();
                for name in [
                    "sv_gravity", "sv_accelerate", "sv_airaccelerate", "sv_airdecay", "sv_friction",
                    "sv_stopspeed", "sv_maxspeed", "sv_maxvelocity", "sv_walkspeed", "sv_wateraccelerate",
                    "sv_waterfriction", "sv_water_movespeed_mult", "sv_stepsize", "sv_jump_impulse",
                    "player_gravityscale", "sv_duck_collision_cylinder_total",
                ] {
                    if let Ok(c) = rrplug::prelude::ConVarStruct::find_convar_by_name(name, engine_token) {
                        parts.push(format!("{}={}", name, c.get_value_f32()));
                    }
                }
                log::info!("TF2BOT v6.27 realparams: {}", parts.join(" "));
            }
        }
        // v5.0.4 (2026-12-27): 撤掉每帧 sq_top_guard —— 03:26:20 崩点 server.dll+0x30312 (读 0xf8,
        // 槽 value=0 而类型位仍当引用型) 只有「守卫把还在用的槽也弹掉」能解释; 换成 30s 一条采样日志量漏速
        if let Some(sqvm) = SQVM_SERVER
            .get(engine_token)
            .try_borrow()
            .ok()
            .and_then(|s| *s)
        {
            rrplug::high::squirrel::sq_top_sample(sqvm);
        }
        if self.manager_data.lock().is_enabled()
            && SQVM_SERVER
                .get(engine_token)
                .try_borrow()
                .ok()
                .filter(|sqvm| sqvm.is_some())
                .is_some()
            && unsafe {
                ENGINE_FUNCTIONS
                    .wait()
                    .host_state
                    .as_ref()
                    .map(|state| state.current_state == HostState::Run)
                    .unwrap_or_default()
            }
            && let Err(err) = simple_bot_manager::check_player_amount(self, engine_token)
        {
            log::error!("bot manager: {err}");
        }
    }
}

fn spawn_fake_player(
    name: String,
    team: i32,
    sim_type: Option<i32>,
    server_funcs: &ServerFunctions,
    engine_funcs: &EngineFunctions,
    token: EngineToken,
) -> Option<i32> {
    let plugin = PLUGIN.wait();
    let engine_server = ENGINE_INTERFACES.wait().engine_server;
    let players = unsafe { iterate_c_array_sized::<_, 32>(engine_funcs.client_array.into()) }
        .filter(|c| c.m_nSignonState >= SignonState::CONNECTED)
        .count() as u32;
    let max_players = plugin.bots.max_players.load(Ordering::Acquire);
    if players >= max_players {
        log::warn!("max players({max_players}) reached({players}) can't add more");
        return None;
    }

    unsafe { engine_server.LockNetworkStringTables(true) };

    let c_name = try_cstring(&name).unwrap_or_default();
    let bot = unsafe {
        (engine_funcs.create_fake_client)(
            engine_funcs.server.cast_const(),
            c_name.as_ptr(),
            &'\0' as *const char as *const i8,
            &'\0' as *const char as *const i8,
            team,
            0,
        )
    };

    let client = match unsafe { bot.cast_mut().as_mut() } {
        Some(c) => c,
        None => {
            log::warn!("spawned a invalid bot");
            return None;
        }
    };

    let handle = client.m_nHandle;
    unsafe { (server_funcs.client_fully_connected)(std::ptr::null(), handle, true) };

    unsafe { engine_server.LockNetworkStringTables(false) };

    log::info!(
        "spawned a bot : {} with handle {handle} and {} : {}",
        get_c_char_array(&client.m_szServerName).unwrap_or("UNK"),
        handle - 1,
        unsafe {
            from_char_ptr((server_funcs.get_entity_name)((server_funcs
                .get_player_by_index)(
                handle as i32
            )))
        }
    );

    if let Ok(mut shared_data) = SHARED_BOT_DATA.get(token).try_borrow_mut()
        && let Some(hardpoint) = shared_data
            .claimed_hardpoints
            .iter()
            .find(|(_, index)| **index == handle as usize - 1)
            .map(|(v, _)| v)
            .cloned()
    {
        _ = shared_data
            .claimed_hardpoints
            .extract_if(|v, _| *v == hardpoint);
    }

    *BOT_DATA_MAP
        .get(token)
        .borrow_mut()
        .get_mut(handle as usize - 1)
        .expect("tried to get an invalid edict") = BotData {
        sim_type,
        nav_query: Navigation::new(Hull::Human),
        ..Default::default()
    };

    plugin
        .bots
        .external_simulations
        .simulations
        .read()
        .values()
        .filter_map(|sim| sim.init_func.as_ref())
        .for_each(|init_func| (init_func)(handle - 1, client));

    Some(handle as i32)
}

fn get_bot_name() -> String {
    let mut next_names = PLUGIN.wait().bots.next_bot_names.lock();
    let bot_names = PLUGIN.wait().bots.generic_bot_names.lock();
    let mut rng = rand::thread_rng();

    if next_names.is_empty() {
        next_names.extend_from_slice(bot_names.as_slice());
    };

    match next_names
        .is_empty()
        .not()
        .then(|| rng.gen_range(0..next_names.len()))
        .map(|i| next_names.swap_remove(i))
    {
        Some(name) => name,
        None => {
            next_names.extend_from_slice(bot_names.as_slice());
            next_names.pop().unwrap_or_else(|| "error".to_lowercase())
        }
    }
}

#[rrplug::concommand]
fn spawn_fake_player_command(command: CCommandResult) {
    let engine_funcs = ENGINE_FUNCTIONS.wait();

    let name = command
        .get_args()
        .first()
        .cloned()
        .unwrap_or_else(get_bot_name)
        .to_owned();
    let team = command
        .get_args()
        .get(1)
        .map(|t| t.parse::<i32>().ok())
        .unwrap_or_else(|| Some(choose_team()))
        .unwrap_or_else(choose_team);

    let sim_type = command
        .get_args()
        .get(2)
        .and_then(|t| t.parse::<i32>().ok());

    _ = spawn_fake_player(
        name,
        team,
        sim_type,
        SERVER_FUNCTIONS.wait(),
        engine_funcs,
        engine_token,
    );
}

#[rrplug::completion]
fn spawn_fake_player_completion(current: CurrentCommand, suggestions: CommandCompletion) -> i32 {
    let Some((name, team)) = current.partial.split_once(' ') else {
        _ = suggestions.push(&format!("{} {}", current.cmd, current.partial));
        _ = suggestions.push(&format!("{} bot_name", current.cmd));
        return suggestions.commands_used();
    };

    let Some((prev_team, _cmd_type)) = team.split_once(' ') else {
        if team.starts_with('i') {
            _ = suggestions.push(&format!("{} {} 2", current.cmd, name));
        } else if team.starts_with('m') {
            _ = suggestions.push(&format!("{} {} 3", current.cmd, name));
        } else {
            _ = suggestions.push(&format!("{} {} 2", current.cmd, name));
            _ = suggestions.push(&format!("{} {} 3", current.cmd, name));
        }

        return suggestions.commands_used();
    };

    (0..=12).for_each(|i| {
        _ = suggestions.push(&format!("{} {} {} {}", current.cmd, name, prev_team, i))
    });

    suggestions.commands_used()
}

fn choose_team_normal() -> i32 {
    let server_functions = SERVER_FUNCTIONS.wait();

    let mut total_players = 0;

    let team_2_count =
        unsafe { iterate_c_array_sized::<_, 32>(ENGINE_FUNCTIONS.wait().client_array.into()) }
            .enumerate()
            .filter(|(_, c)| c.m_nSignonState >= SignonState::CONNECTED)
            .inspect(|_| total_players += 1)
            .filter_map::<i32, _>(|(index, _)| {
                Some(unsafe {
                    (server_functions.get_player_by_index)(index as i32 + 1)
                        .as_ref()?
                        .m_iTeamNum
                })
            })
            .filter(|team| *team == 2)
            .count();
    let team_3_count = total_players - team_2_count;

    if team_3_count < team_2_count { 3 } else { 2 }
}

fn choose_team_ffa(max_teams: u32) -> i32 {
    // Northstar uses teams 7..=7 + max_teams - 1 for FFA. Teams 3..6 are
    // reserved/invalid for persistent loadouts and used to trigger
    // "Unsupported team N" crashes.
    const TEAM_FFA_START: u32 = 7;
    let server_functions = SERVER_FUNCTIONS.wait();
    let mut teams = vec![0u32; max_teams as usize];

    let max_players = PLUGIN.wait().bots.max_players.load(Ordering::Acquire) as i32;
    for i in 1..=max_players {
        let Some(player) = (unsafe { (server_functions.get_player_by_index)(i).as_ref() }) else {
            continue;
        };
        let Some(team) = (player.m_iTeamNum as u32).checked_sub(TEAM_FFA_START) else {
            continue;
        };
        if let Some(team_slot) = teams.get_mut(team as usize) {
            *team_slot += 1;
        }
    }

    teams
        .into_iter()
        .enumerate()
        .min_by_key(|(_, amount)| *amount)
        .map(|(team, _)| (team as u32 + TEAM_FFA_START) as i32)
        .unwrap_or(TEAM_FFA_START as i32)
}

fn choose_team() -> i32 {
    let max_teams = PLUGIN.wait().bots.max_teams.load(Ordering::Acquire);

    if max_teams > 2 {
        let team = choose_team_ffa(max_teams);
        log::info!("chosen {team}");
        team
    } else {
        choose_team_normal()
    }
}

#[rrplug::convar]
fn clang_tag_changed() {
    let new_clan_tag = match CLAN_TAG_CONVAR.wait().get_value_str() {
        Ok(c) => c.to_string(),
        Err(err) => return err.log(),
    };

    let mut clan_tag = PLUGIN.wait().bots.clang_tag.lock();
    *clan_tag = new_clan_tag;
}
#[rrplug::convar]
fn nav_debug_changed() {
    let level = match NAV_DEBUG_CONVAR.get() {
        Some(convar) => convar.get_value_i32(),
        None => 0,
    };
    crate::navmesh::metrics::set_nav_debug_level(level);
}

#[rrplug::convar]
fn aim_penalty_changed() -> Option<()> {
    AIM_PENALTY_VALUE.store(
        BASE_AIM_PENALTY
            .get()
            .map(|convar| convar.get_value_i32())?,
        Ordering::Relaxed,
    );

    None
}

// stub function for now
#[rrplug::sqfunction(VM = "Server", ExportName = "BotSetTitan")]
fn bot_set_titan(_bot: Option<&mut CPlayer>, _titan: String) -> Option<()> {
    None
}

#[rrplug::sqfunction(VM = "Server", ExportName = "BotSetTargetPos")]
fn bot_set_target_pos(bot: Option<&mut CPlayer>, target: Vector3) -> Option<()> {
    let mut data_maps = BOT_DATA_MAP.get(engine_token).try_borrow_mut().ok()?;
    let bot_data = data_maps.as_mut().get_mut(get_player_index(bot?))?; // index and edict should be the same; nope it isn't

    bot_data.target_pos = target;

    None
}

#[rrplug::sqfunction(VM = "Server", ExportName = "BotSetSimulationType")]
fn bot_set_sim_type(bot: Option<&mut CPlayer>, sim_type: i32) -> Option<()> {
    let mut data_maps = BOT_DATA_MAP.get(engine_token).try_borrow_mut().ok()?;
    let bot_data = data_maps.as_mut().get_mut(get_player_index(bot?))?; // index and edict should be the same; nope it isn't

    if sim_type >= 0 {
        bot_data.sim_type = Some(sim_type);
    } else {
        bot_data.sim_type = None;
    }

    None
}

#[rrplug::sqfunction(VM = "Server", ExportName = "BotSpawn")]
fn bot_spawn(bot_name: String) -> Option<&'static CBaseEntity> {
    spawn_fake_player(
        bot_name.is_empty().then(get_bot_name).unwrap_or(bot_name),
        choose_team(),
        None,
        SERVER_FUNCTIONS.wait(),
        ENGINE_FUNCTIONS.wait(),
        engine_token,
    )
    .and_then(|index| unsafe {
        (SERVER_FUNCTIONS.wait().get_player_by_index)(index)
            .as_ref()
            .map(|e| nudge_type::<&CBaseEntity>(e))
    })
}

#[rrplug::sqfunction(VM = "Server", ExportName = "AddBotName")]
fn add_bot_name(name: String) {
    let mut names = PLUGIN.wait().bots.generic_bot_names.lock();
    if !name.is_empty() {
        names.push(name);
    }
}

#[rrplug::sqfunction(VM = "Server", ExportName = "ClearBotNames")]
fn clear_bot_names() {
    let mut names = PLUGIN.wait().bots.generic_bot_names.lock();
    names.clear();
}

#[rrplug::sqfunction(VM = "Server", ExportName = "RememberNameOverride")]
fn remember_name_override(
    player: Option<&mut CPlayer>,
    name: String,
    clan_tag: String,
) -> Option<()> {
    let engine = ENGINE_FUNCTIONS.get()?;
    let client = unsafe {
        std::slice::from_raw_parts(
            engine.client_array,
            engine.globals.as_ref()?.maxClients as usize,
        )
        .get(get_player_index(player?))?
    };

    *PLUGIN
        .wait()
        .bots
        .player_names
        .lock()
        .entry(client.m_UID)
        .or_default() = (name, clan_tag);

    None
}

#[rrplug::sqfunction(VM = "Server", ExportName = "RememberNameOverrideUid")]
fn remember_name_override_uid(uid: String, name: String, clan_tag: String) -> Option<()> {
    *PLUGIN
        .wait()
        .bots
        .player_names
        .lock()
        .entry(std::array::from_fn(|i| {
            uid.as_bytes().get(i).copied().unwrap_or(0) as i8
        }))
        .or_default() = (name, clan_tag);

    None
}
