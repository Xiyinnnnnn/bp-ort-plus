#![feature(c_variadic, iter_array_chunks, iter_collect_into, if_let_guard)]
#![allow(clippy::missing_transmute_annotations)] // too lazy to fix rn

use holoplus::HoloPlus;
use rrplug::{bindings::plugin_abi::PluginColor, prelude::*};

use crate::{
    admin_abuse::AdminAbuse,
    bindings::{
        CLIENT_FUNCTIONS, ClientFunctions, ENGINE_FUNCTIONS, EngineFunctions, MATSYS_FUNCTIONS,
        MatSysFunctions, SERVER_FUNCTIONS, ServerFunctions,
    },
    bots::Bots,
    devtoys::DevToys,
    disguise::Disguise,
    interfaces::Interfaces,
    navmesh::{NavigationPlugin, RECAST_DETOUR, RecastDetour},
    screen_detour::hook_materialsystem,
    scripts::Scripts,
    tickplus::TickPlus,
};

mod admin_abuse;
mod bindings;
mod bots;
mod devtoys;
mod disguise;
mod holoplus;
mod interfaces;
mod navmesh;
mod screen_detour;
mod scripts;
mod tickplus;
mod utils;

// v5.9 + v5.9.1 听声辨位与受击反击 (参考包 bp_ort_v5.9_audio_hit_react_complete_2026-12-28)
// 参考模块本体 0 改动 (文件名带点 → 用 #[path] 声明成合法模块名)
#[allow(dead_code)] // 参考模块有参考模块里未用到但保留下来的字段/变体
#[path = "bots/cmds/audio_awareness_v5.9.rs"]
mod audio_awareness_v5_9;
#[allow(dead_code)]
#[path = "bots/cmds/hit_react_evade_v5.9.rs"]
mod hit_react_evade_v5_9;
#[allow(dead_code)]
#[path = "bots/cmds/titan_audio_and_hit_react_v5.9.1.rs"]
mod titan_audio_and_hit_react_v5_9_1;

// v6.0 + v6.1 双通道跑打投影 + 三档高强度拟人 (参考包 bp_ort_v6.0_v6.1_merged_2026-12-28)
// 参考模块本体 0 改动 (文件名带点 → 用 #[path] 声明成合法模块名)
#[allow(dead_code)]
#[path = "bots/cmds/dual_channel_mixer_v6.0.rs"]
mod dual_channel_mixer_v6_0;
#[allow(dead_code)]
#[path = "bots/cmds/weapon_mobility_policy_v6.0.rs"]
mod weapon_mobility_policy_v6_0;
#[allow(dead_code)]
#[path = "bots/cmds/sweaty_human_preset_v6.1.rs"]
mod sweaty_human_preset_v6_1;

// v6.2 去挂感瞄准 + 赶路预瞄 + 长枪掩体纪律 + 飞天防空防扎堆
// 参考包 bp_ort_v6.2_human_aim_movement_discipline_2026-12-28；参考模块本体 0 改动 (文件名带点 → #[path])
#[allow(dead_code)]
#[path = "bots/cmds/aim_de_robot_and_preaim_v6.2.rs"]
mod aim_de_robot_and_preaim_v6_2;
#[allow(dead_code)]
#[path = "bots/cmds/scoped_cover_discipline_v6.2.rs"]
mod scoped_cover_discipline_v6_2;
#[allow(dead_code)]
#[path = "bots/cmds/pilot_air_bias_and_anti_clump_v6.2.rs"]
mod pilot_air_bias_and_anti_clump_v6_2;

// v6.3 底层 3 点微改 + 高速路线选择 + 边跑边打底线 + 真抛物线雷 + 预瞄狙击收口
// 参考包 bp_ort_v6.3_final_handoff_2026-12-28；参考模块本体 0 改动 (文件名带点 → #[path])
#[allow(dead_code)]
#[path = "bots/cmds/fast_route_selector_v6.3.rs"]
mod fast_route_selector_v6_3;
#[allow(dead_code)]
#[path = "bots/cmds/run_and_gun_enforcer_v6.3.rs"]
mod run_and_gun_enforcer_v6_3;
#[allow(dead_code)]
#[path = "bots/cmds/frag_ballistics_airburst_v6.3.rs"]
mod frag_ballistics_airburst_v6_3;
#[allow(dead_code)]
#[path = "bots/cmds/preaim_precision_and_sniper_v6.3.rs"]
mod preaim_precision_and_sniper_v6_3;

pub struct HooksPlugin {
    pub bots: Bots,
    pub disguise: Disguise,
    pub interfaces: Interfaces,
    pub admin_abuse: AdminAbuse,
    pub devtoys: DevToys,
    pub scripts: Scripts,
    pub navigation: NavigationPlugin,
    pub holoplus: HoloPlus,
    pub tickplus: TickPlus,
    is_dedicated_server: bool,
    is_dev: bool,
}

impl Plugin for HooksPlugin {
    const PLUGIN_INFO: PluginInfo = PluginInfo::new_with_color(
        c"bp-ort",
        c"BP-ORT000",
        c"BP_ORT",
        PluginContext::all(),
        PluginColor {
            red: 183,
            green: 65,
            blue: 14,
        },
    );

    fn new(reloaded: bool) -> Self {
        if reloaded {
            panic!("bad things will happen if this is reloaded")
        }
        unsafe { std::env::set_var("RUST_BACKTRACE", "1") };

        Self {
            bots: Bots::new(reloaded),
            disguise: Disguise::new(reloaded),
            interfaces: Interfaces::new(reloaded),
            admin_abuse: AdminAbuse::new(reloaded),
            devtoys: DevToys::new(reloaded),
            scripts: Scripts::new(reloaded),
            navigation: NavigationPlugin::new(reloaded),
            holoplus: HoloPlus::new(reloaded),
            tickplus: TickPlus::new(reloaded),
            is_dedicated_server: std::env::args().any(|cmd| cmd.starts_with("-dedicated")),
            is_dev: std::env::args().any(|cmd| cmd.starts_with("-bp-ort-dev")),
        }
    }

    fn on_dll_load(&self, engine: Option<&EngineData>, dll_ptr: &DLLPointer, token: EngineToken) {
        unsafe {
            EngineFunctions::try_init(dll_ptr, &ENGINE_FUNCTIONS);
            ClientFunctions::try_init(dll_ptr, &CLIENT_FUNCTIONS);
            ServerFunctions::try_init(dll_ptr, &SERVER_FUNCTIONS);
            MatSysFunctions::try_init(dll_ptr, &MATSYS_FUNCTIONS);
            RecastDetour::try_init(dll_ptr, &RECAST_DETOUR);
        }

        match dll_ptr.which_dll() {
            WhichDll::Other(other) if *other == "materialsystem_dx11.dll" => {
                hook_materialsystem(dll_ptr.get_dll_ptr())
            }
            WhichDll::Server => unsafe {
                let base = SERVER_FUNCTIONS.wait().base as usize;
                // patch(
                //     base + 0x5a8241,
                //     &[
                //         0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90,
                //         0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90,
                //         0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90,
                //     ],
                // ); // removes the Client \'%s\' dropped %i packets to us spam
                // patch(
                //     base + 0x5a825d,
                //     &[
                //         0x90, 0x90, 0x90, 0x90, 0x90,
                //     ],
                // ); // same thing but less nops
                utils::patch(
                    base + 0x15191a,
                    &[0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90],
                ); // removes 1 max player on sp
                utils::patch(
                    base + 0x5aa016,
                    &[
                        0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90,
                        0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90,
                        0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90,
                    ],
                ); // removes the world view write in run_null_command
                utils::patch(
                    base + 0x5aa00c,
                    &[0xc7, 0x83, 0xc0, 0x1b, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01],
                ); // corrects fix up angles in run_null_command
            },
            _ => {}
        }
        self.bots.on_dll_load(engine, dll_ptr, token);
        self.disguise.on_dll_load(engine, dll_ptr, token);
        self.interfaces.on_dll_load(engine, dll_ptr, token);
        self.admin_abuse.on_dll_load(engine, dll_ptr, token);
        self.devtoys.on_dll_load(engine, dll_ptr, token);
        self.holoplus.on_dll_load(engine, dll_ptr, token);
        self.tickplus.on_dll_load(engine, dll_ptr, token);
    }

    fn on_sqvm_created(&self, sqvm_handle: &CSquirrelVMHandle, token: EngineToken) {
        self.bots.on_sqvm_created(sqvm_handle, token);
        self.interfaces.on_sqvm_created(sqvm_handle, token);
        self.admin_abuse.on_sqvm_created(sqvm_handle, token);
        self.holoplus.on_sqvm_created(sqvm_handle, token);
        self.tickplus.on_sqvm_created(sqvm_handle, token);
    }

    fn on_sqvm_destroyed(&self, sqvm_handle: &CSquirrelVMHandle, token: EngineToken) {
        self.bots.on_sqvm_destroyed(sqvm_handle, token);
        self.holoplus.on_sqvm_destroyed(sqvm_handle, token);
        self.tickplus.on_sqvm_destroyed(sqvm_handle, token);
    }

    fn runframe(&self, token: EngineToken) {
        self.interfaces.runframe(token);
        self.devtoys.runframe(token);
        self.bots.runframe(token);
        self.holoplus.runframe(token);
        self.tickplus.runframe(token);
    }
}

impl HooksPlugin {
    pub fn is_dedicated_server(&self) -> bool {
        self.is_dedicated_server
    }
}

entry!(HooksPlugin);
