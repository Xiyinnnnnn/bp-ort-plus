// bp-ort v7.14 反哨戒炮塔 (铁驭侧)
//
// 之前: npc_turret_sentry 只在 PvE(tf2bot_pve_targets=1 且无敌方玩家) 才进候选 → 混战里炮塔被无视
// 现在: 混战里只要有敌方哨戒炮塔 (npc_turret_sentry / npc_turret_mega) 在 2000u 内看得见,
//       就接管这一 tick: 瞄炮塔本体开火 + 横向移动 (炮塔不会动, 命中简单)
// 让位: 600u 内有敌方玩家 → 交给常规铁驭对枪逻辑 (不为了拆炮塔被铁驭白打)
#![deny(clippy::unwrap_used, clippy::expect_used)]
use rrplug::{
    bindings::class_types::cplayer::CPlayer,
    prelude::*,
};
use shared::utils::get_player_index;

use crate::{
    bindings::{Action, CUserCmd},
    bots::{BotData, cmds_helper::CUserCmdHelper, cmds_utils::*},
    utils::get_ents_by_class_name,
};

use super::basic_combat::{human_aim, human_combat_move};

// vpk scripts/aisettings/npc_turret_sentry.txt: maxEnemyDist 2000 (= 炮塔开火距离真值)
const TURRET_MAX_DIST: f32 = 2000.0;
const NEAR_ENEMY_YIELD: f32 = 600.0;

/// 铁驭侧: 发现敌哨戒炮塔 → 瞄准 + 开火 + 横移。返回 Some 表示本 tick 接管。
pub(super) fn pilot_turret_engage(
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
    origin: Vector3,
) -> Option<CUserCmd> {
    let team = player.m_iTeamNum;
    let now = helper.globals.curTime;
    let mut vv = Vector3::ZERO;

    // 贴脸敌铁驭优先 (不为了拆炮塔被铁驭白打)
    for t in enemy_player_iterator(team, helper) {
        let pos = unsafe { *t.get_origin(&mut vv) };
        if distance(origin, pos) < NEAR_ENEMY_YIELD {
            return None;
        }
    }

    let classes: [&std::ffi::CStr; 2] = [c"npc_turret_sentry", c"npc_turret_mega"];
    let mut best: Option<(f32, Vector3, usize)> = None;
    for cls in classes {
        for ent in get_ents_by_class_name(cls, helper.sv_funcs) {
            let Some(e) = (unsafe { ent.cast::<CPlayer>().as_ref() }) else {
                continue;
            };
            if e.m_iHealth <= 0 || e.m_iTeamNum == team || e.m_iTeamNum == 0 {
                continue;
            }
            let pos = unsafe { *e.get_origin(&mut vv) };
            let d = distance(origin, pos);
            if d > TURRET_MAX_DIST {
                continue;
            }
            let (frac, _) = view_rate(helper, origin, pos, player, false);
            if frac < 0.98 {
                continue;
            }
            if best.map_or(true, |(bd, _, _)| d < bd) {
                best = Some((d, pos, unsafe { (*ent).m_entIndex } as usize));
            }
        }
    }
    let (dist, target_pos, eidx) = best?;

    let mut cmd = CUserCmd::new_basic_move(Vector3::ZERO, 0, helper);
    let (aim_angles, can_fire) =
        human_aim(local_data, helper, origin, target_pos, eidx, 0., false, false);
    cmd.world_view_angles.x = aim_angles.x;
    cmd.world_view_angles.y = aim_angles.y;
    cmd.world_view_angles.z = 0.;
    if can_fire && helper.globals.frameCount / 2 % 4 != 0 {
        cmd.buttons |= Action::Attack as u32;
    }
    human_combat_move(&mut cmd, local_data, helper, player, dist, true, target_pos);

    turret_log(now, get_player_index(player), eidx, dist);
    Some(cmd)
}

fn turret_log(now: f32, my_idx: usize, eidx: usize, d: f32) {
    use parking_lot::Mutex;
    use std::sync::OnceLock;
    static T: OnceLock<Mutex<f32>> = OnceLock::new();
    let m = T.get_or_init(|| Mutex::new(-999.0));
    let mut t = m.lock();
    if now - *t < 2.0 {
        return;
    }
    *t = now;
    log::info!(
        "TF2BOT v7.14 turret: pilot={} ent={} d={:.0} mode=engage",
        my_idx,
        eidx,
        d
    );
}
