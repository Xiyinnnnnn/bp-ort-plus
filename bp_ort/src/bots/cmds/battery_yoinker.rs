use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::utils::nudge_type;

use crate::{
    bindings::{Action, CUserCmd},
    bots::{BotData, cmds_helper::CUserCmdHelper, cmds_utils::*},
    utils::get_net_var,
};

pub(crate) fn battery_yoinker(
    helper: &CUserCmdHelper,
    player: &mut CPlayer,
    local_data: &mut BotData,
) -> CUserCmd {
    let mut v = Vector3::ZERO;
    let v = &mut v;
    let mut cmd =
        CUserCmd::new_basic_move(Vector3::new(1., 0., 0.), Action::Forward as u32, helper);
    let origin = unsafe { *player.get_origin(v) };
    let team = player.m_iTeamNum;
    local_data.counter = local_data.counter.wrapping_add(1);
    let battery_count = get_net_var(player, c"batteryCount", 191, helper.sv_funcs).unwrap_or(0);

    if player.m_titanSoulBeingRodeoed != -1 {
        if is_timedout(local_data.last_shot, helper, 10.)
            && local_data.counter.div_euclid(10).is_multiple_of(4)
        {
            cmd.buttons |= Action::Jump as u32 | Action::WeaponDiscard as u32;
        }
        return cmd;
    } else {
        local_data.last_shot = helper.globals.curTime;
    }

    let is_team = move |player: &CPlayer| -> bool { player.m_iTeamNum == team };
    let maybe_rodeo_target = if battery_count == 0 {
        // No battery: hunt the nearest enemy titan.
        distance_iterator(
            &origin,
            enemy_player_iterator(team, helper)
                .chain(enemy_titan_iterator(helper, team))
                .filter(|ent| unsafe {
                    (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(ent))
                }),
        )
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, player)| unsafe { *player.get_origin(v) })
    } else {
        // Carrying a battery: deliver it to the nearest friendly titan.
        distance_iterator(
            &origin,
            player_iterator(&is_team, helper)
                .chain(titan_iterator(&is_team, helper))
                .filter(|ent| unsafe {
                    (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(ent))
                }),
        )
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, player)| unsafe { *player.get_origin(v) })
    };

    if let Some(rodeo_target) = maybe_rodeo_target {
        if distance(origin, rodeo_target) > 100. {
            path_to_target(&mut cmd, local_data, player, origin, rodeo_target, false, helper);
        } else if unsafe { (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player)) } != 0
            && local_data.counter.div_euclid(10).is_multiple_of(4)
        {
            cmd.buttons |= Action::Jump as u32;
        }
    } else {
        cmd.move_ = Vector3::ZERO;
    }

    cmd
}
