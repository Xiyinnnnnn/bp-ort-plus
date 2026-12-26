use rrplug::bindings::cvar::convar::FCVAR_GAMEDLL;
use rrplug::prelude::*;

macro_rules! bot_convar {
    ($engine: expr,$name: expr, $default_text: expr, $flag: expr, $help_text: expr, $token: expr) => {
        $engine
            // v5.3.1: 原宏丢掉了 $default_text (恒注册成 "") → 改回真默认值 (两个现存 convar 默认都是 "0", 行为不变)
            .register_convar($name.to_string(), $default_text, $help_text, $flag as i32, $token)
            .expect("failed to register convar")
    };
}

pub fn register_required_convars(engine: &EngineData, token: EngineToken) {
    bot_convar!(
        engine,
        "tf2bot_pve_targets",
        "0",
        FCVAR_GAMEDLL,
        "1 = let bots also target PvE wave npcs (frontier defense)",
        token
    );
    bot_convar!(
        engine,
        "tf2bot_mvp_probe",
        "0",
        FCVAR_GAMEDLL,
        "1 = v4.18 real-player MVP sampling probe (gnut TF2BOT_MvpProbe), default off",
        token
    );
    bot_convar!(
        engine,
        "bot_pilot_settings",
        "",
        FCVAR_GAMEDLL,
        "force pilot playersettings for bots",
        token
    );
    bot_convar!(
        engine,
        "bot_force_pilot_primary",
        "",
        FCVAR_GAMEDLL,
        "force pilot primary weapon for bots",
        token
    );
    bot_convar!(
        engine,
        "bot_force_pilot_secondary",
        "",
        FCVAR_GAMEDLL,
        "force pilot secondary weapon for bots",
        token
    );
    bot_convar!(
        engine,
        "bot_force_pilot_weapon3",
        "",
        FCVAR_GAMEDLL,
        "force pilot 3rd weapon for bots",
        token
    );
    bot_convar!(
        engine,
        "bot_force_pilot_ordnance",
        "",
        FCVAR_GAMEDLL,
        "force pilot ordnance for bots",
        token
    );
    bot_convar!(
        engine,
        "bot_force_pilot_ability",
        "",
        FCVAR_GAMEDLL,
        "force pilot ability for bots",
        token
    );

    bot_convar!(
        engine,
        "bot_titan_settings",
        "",
        FCVAR_GAMEDLL,
        "force titan playersettings for bots",
        token
    );
    bot_convar!(
        engine,
        "bot_force_titan_ordnance",
        "",
        FCVAR_GAMEDLL,
        "force titan ordnance for bots",
        token
    );
    bot_convar!(
        engine,
        "bot_force_titan_ability",
        "",
        FCVAR_GAMEDLL,
        "force titan ability for bots",
        token
    );
}
