use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};
use rrplug::high::vector::Vector3;

macro_rules! counter {
    ($name:ident) => {
        pub static $name: AtomicU64 = AtomicU64::new(0);
    };
}

counter!(NAV_QUERY_INIT_OK);
counter!(NAV_QUERY_INIT_FAIL);
counter!(NAV_QUERY_SWITCH_OK);
counter!(NAV_QUERY_SWITCH_FAIL);
counter!(NAV_PATH_REQUESTS);
counter!(NAV_PATH_SUCCESS);
counter!(NAV_PATH_PARTIAL);
counter!(NAV_PATH_NOT_FOUND);
counter!(NAV_PATH_NO_START);
counter!(NAV_PATH_NO_END);
counter!(NAV_PATH_SNAP_FALLBACK);
counter!(NAV_STRAIGHT_FALLBACK);
counter!(NAV_PATH_TRUNCATED);
counter!(NAV_NULL_QUERY);
counter!(NAV_INVALID_ORIGIN);
counter!(NAV_JUMP_TAGGED);
counter!(NAV_STUCK_RESET);
counter!(NAV_PROGRESS_STUCK);
counter!(NAV_LOOKAHEAD_SKIP);
counter!(NAV_AVOID_START);
counter!(NAV_TRACE_BLOCKED);
counter!(NAV_SEGMENT_CHECKS);
counter!(NAV_SEGMENT_REJECT);
counter!(NAV_TARGET_BLOCKED);
counter!(NAV_JUMP_START);
counter!(NAV_JUMP_SKIPPED);
counter!(NAV_TITAN_UNREACHABLE);

pub static NAV_JUMP_TYPE_COUNTS: [AtomicU64; 21] = [const { AtomicU64::new(0) }; 21];

pub fn count_jump_type(value: u8) {
    if let Some(slot) = NAV_JUMP_TYPE_COUNTS.get(value as usize) {
        slot.fetch_add(1, Ordering::Relaxed);
    }
}

static LAST_SUMMARY: AtomicU32 = AtomicU32::new(0);
static NAV_DEBUG_LEVEL: AtomicI32 = AtomicI32::new(0);

pub fn set_nav_debug_level(level: i32) {
    NAV_DEBUG_LEVEL.store(level.clamp(0, 2), Ordering::Relaxed);
}

pub fn nav_debug_level() -> i32 {
    NAV_DEBUG_LEVEL.load(Ordering::Relaxed)
}

/// Per-bot navigation event log. `level` 1 is enabled by `bot_nav_debug 1`;
/// level 2 adds verbose route/jump events. The convar defaults to the
/// `TF2BOT_NAV_DEBUG` environment variable so benchmark scripts can enable it
/// without changing the launch arguments.
pub fn log_nav_event(
    level: i32,
    event: &str,
    edict: u16,
    pos: Vector3,
    target: Vector3,
    jump: Option<u8>,
    side: f32,
    nodes: usize,
) {
    if nav_debug_level() < level {
        return;
    }
    log::info!(
        "nav event: bot={} event={} pos=({:.0},{:.0},{:.0}) target=({:.0},{:.0},{:.0}) jump={:?} side={:.1} nodes={}",
        edict,
        event,
        pos.x,
        pos.y,
        pos.z,
        target.x,
        target.y,
        target.z,
        jump,
        side,
        nodes
    );
}

pub fn bump(counter: &AtomicU64) {
    counter.fetch_add(1, Ordering::Relaxed);
}

fn get(counter: &AtomicU64) -> u64 {
    counter.load(Ordering::Relaxed)
}

pub fn maybe_log_summary(now: f32) {
    let now_bits = now.to_bits();
    let last_bits = LAST_SUMMARY.load(Ordering::Relaxed);
    let last = f32::from_bits(last_bits);

    // Game time can restart when a new map loads.
    if now < last {
        LAST_SUMMARY.store(now_bits, Ordering::Relaxed);
        return;
    }
    if now - last < 30.0 {
        return;
    }
    if LAST_SUMMARY
        .compare_exchange(last_bits, now_bits, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }

    log::info!(
        "nav stats: req={} ok={} partial={} notfound={} nostart={} noend={} snapfb={} straightfb={} trunc={} null={} badorigin={} init_ok={} init_fail={} switch_ok={} switch_fail={}",
        get(&NAV_PATH_REQUESTS),
        get(&NAV_PATH_SUCCESS),
        get(&NAV_PATH_PARTIAL),
        get(&NAV_PATH_NOT_FOUND),
        get(&NAV_PATH_NO_START),
        get(&NAV_PATH_NO_END),
        get(&NAV_PATH_SNAP_FALLBACK),
        get(&NAV_STRAIGHT_FALLBACK),
        get(&NAV_PATH_TRUNCATED),
        get(&NAV_NULL_QUERY),
        get(&NAV_INVALID_ORIGIN),
        get(&NAV_QUERY_INIT_OK),
        get(&NAV_QUERY_INIT_FAIL),
        get(&NAV_QUERY_SWITCH_OK),
        get(&NAV_QUERY_SWITCH_FAIL)
    );
    log::info!(
        "nav follow: jumptags={} jumpstart={} jumpskip={} stuck_reset={} progress_stuck={} lookahead={} avoid={} blocked={} seg_checks={} seg_reject={} target_blocked={} titan_unreach={}",
        get(&NAV_JUMP_TAGGED),
        get(&NAV_JUMP_START),
        get(&NAV_JUMP_SKIPPED),
        get(&NAV_STUCK_RESET),
        get(&NAV_PROGRESS_STUCK),
        get(&NAV_LOOKAHEAD_SKIP),
        get(&NAV_AVOID_START),
        get(&NAV_TRACE_BLOCKED),
        get(&NAV_SEGMENT_CHECKS),
        get(&NAV_SEGMENT_REJECT),
        get(&NAV_TARGET_BLOCKED),
        get(&NAV_TITAN_UNREACHABLE)
    );
    let jump_type_counts = NAV_JUMP_TYPE_COUNTS
        .iter()
        .enumerate()
        .filter_map(|(index, counter)| {
            let count = get(counter);
            (count > 0).then(|| format!("t{index}={count}"))
        })
        .collect::<Vec<_>>()
        .join(" ");
    if !jump_type_counts.is_empty() {
        log::info!("nav jump types: {jump_type_counts}");
    }
}
