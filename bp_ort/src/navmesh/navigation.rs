#![deny(clippy::unwrap_used, clippy::expect_used)]
use rand::Rng;
use rrplug::prelude::*;
use std::mem::MaybeUninit;
use thiserror::Error;

use super::{
    Hull, JumpTypes, RECAST_DETOUR, RecastDetour,
    bindings::{dtNavMeshQuery, dtPolyRef, dtQueryFilter},
    metrics as nav_metrics,
};

const HUMAN_EXTENTS: Vector3 = Vector3::new(100.0, 100.0, 136.0);
const TITAN_EXTENTS: Vector3 = Vector3::new(200.0, 200.0, 500.0);
const TARGET_EXTENTS: Vector3 = Vector3::new(200.0, 200.0, 500.0);
const START_FALLBACK_EXTENTS: Vector3 = Vector3::new(400.0, 400.0, 1000.0);
const TARGET_FALLBACK_EXTENTS: Vector3 = Vector3::new(600.0, 600.0, 1200.0);
const PATH_CAPACITY: usize = 256;

#[derive(Error, Debug)]
pub enum NavigationError {
    #[error("failed to find start poly near {0:?}")]
    NoStartPoly(Vector3),

    #[error("failed to find end poly near {0:?}")]
    NoEndPoly(Vector3),

    #[error("path not found between {0:?} and {1:?}")]
    PathNotFound(Vector3, Vector3),

    #[error("path only partially reaches from {0:?} to {1:?}")]
    PathPartial(Vector3, Vector3),
}

#[derive(Debug)]
pub struct Navigation {
    query: dtNavMeshQuery,
    extents: &'static Vector3,
    pub hull: Hull,
    pub filter: dtQueryFilter,
    path: Vec<dtPolyRef>,
    pub path_points: Vec<Vector3>,
    path_jumps: Vec<u8>,
    pub end_point: Option<Vector3>,
    jump_types: Vec<u8>,
    straigth_path_points: Vec<Vector3>,
    straigth_path: Vec<dtPolyRef>,
    straigth_path_flags: Vec<u8>,
    straigth_path_jumps: Vec<u8>,
}

impl Navigation {
    pub fn new(hull: Hull) -> Option<Self> {
        let query = match generate_nav_query(hull, None) {
            Some(query) => {
                nav_metrics::bump(&nav_metrics::NAV_QUERY_INIT_OK);
                query
            }
            None => {
                nav_metrics::bump(&nav_metrics::NAV_QUERY_INIT_FAIL);
                return None;
            }
        };

        Some(Self {
            query,
            extents: hull_to_extents(hull),
            hull,
            filter: dtQueryFilter {
                m_areaCost: if hull == Hull::Human {
                    // [
                    //     1621.6901, 1274.1852, 1698.9136, 1158.3501, 1814.7485, 2123.6418, 0.0, 0.0,
                    //     3243.3801, 2123.6418, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
                    //     2123.6418, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
                    // ]
                    [0.0; 32]
                } else {
                    Default::default()
                },
                m_includeFlags: u16::MAX,
                m_excludeFlags: 0,
                m_traverseFlags: (JumpTypes::SmallObjectsCrossing.into_u32()
                    | JumpTypes::CratesTraversal.into_u32()
                    | JumpTypes::ShortWallTraversal.into_u32()
                    | JumpTypes::ShortJumpsAcrossSameLevel.into_u32())
                    * (hull == Hull::Human) as u32,
            },
            path: Vec::with_capacity(PATH_CAPACITY),
            path_points: Vec::with_capacity(PATH_CAPACITY),
            path_jumps: Vec::with_capacity(PATH_CAPACITY),
            end_point: None,
            jump_types: vec![u8::MAX; PATH_CAPACITY],
            straigth_path: Vec::with_capacity(PATH_CAPACITY),
            straigth_path_points: Vec::with_capacity(PATH_CAPACITY),
            straigth_path_flags: Vec::with_capacity(PATH_CAPACITY),
            straigth_path_jumps: Vec::with_capacity(PATH_CAPACITY),
        })
    }

    pub fn switch_query(&mut self, hull: Hull) -> Option<()> {
        self.path.clear();
        self.clear_path();

        let Some(query) = generate_nav_query(hull, Some(&self.query)) else {
            nav_metrics::bump(&nav_metrics::NAV_QUERY_SWITCH_FAIL);
            return None;
        };

        self.query = query;
        self.extents = hull_to_extents(hull);
        self.hull = hull;
        nav_metrics::bump(&nav_metrics::NAV_QUERY_SWITCH_OK);

        Some(())
    }

    pub fn new_path(
        &mut self,
        start_point: Vector3,
        end_point: Vector3,
        dt_funcs: &RecastDetour,
    ) -> Result<(), NavigationError> {
        nav_metrics::bump(&nav_metrics::NAV_PATH_REQUESTS);
        self.clear_path();

        let (ref_start, start) = match find_nearest_poly(
            &mut self.query,
            &start_point,
            self.extents,
            &self.filter,
            dt_funcs,
        ) {
            Some(value) => value,
            None => {
                nav_metrics::bump(&nav_metrics::NAV_PATH_SNAP_FALLBACK);
                match find_nearest_poly(
                    &mut self.query,
                    &start_point,
                    &START_FALLBACK_EXTENTS,
                    &self.filter,
                    dt_funcs,
                ) {
                    Some(value) => value,
                    None => {
                        nav_metrics::bump(&nav_metrics::NAV_PATH_NO_START);
                        return Err(NavigationError::NoStartPoly(start_point));
                    }
                }
            }
        };

        let (ref_end, end) = match find_nearest_poly(
            &mut self.query,
            &end_point,
            &TARGET_EXTENTS,
            &self.filter,
            dt_funcs,
        ) {
            Some(value) => value,
            None => {
                nav_metrics::bump(&nav_metrics::NAV_PATH_SNAP_FALLBACK);
                match find_nearest_poly(
                    &mut self.query,
                    &end_point,
                    &TARGET_FALLBACK_EXTENTS,
                    &self.filter,
                    dt_funcs,
                ) {
                    Some(value) => value,
                    None => {
                        nav_metrics::bump(&nav_metrics::NAV_PATH_NO_END);
                        return Err(NavigationError::NoEndPoly(end_point));
                    }
                }
            }
        };

        let mut path_size = 0;

        self.path.clear();

        let path_status = unsafe {
            (dt_funcs.dtNavMeshQuery__findPath)(
                &mut self.query,
                ref_start,
                ref_end,
                &start,
                &end,
                &self.filter,
                self.path.as_mut_ptr(),
                self.jump_types.as_mut_ptr(),
                &mut path_size,
                self.path.capacity() as i32,
            )
        };

        let path_count = path_size.min(self.path.capacity() as u32) as usize;
        if (path_size as usize) > path_count {
            nav_metrics::bump(&nav_metrics::NAV_PATH_TRUNCATED);
        }
        unsafe {
            self.path.set_len(path_count);
        }
        self.path_points.clear();

        if path_count == 0 {
            nav_metrics::bump(&nav_metrics::NAV_PATH_NOT_FOUND);
            return Err(NavigationError::PathNotFound(start, end));
        }
        let path_partial = (path_status & 0x40000000) == 0;
        if path_partial {
            nav_metrics::bump(&nav_metrics::NAV_PATH_PARTIAL);
            log::debug!(
                "navigation path status 0x{path_status:08x} with {path_count} polys"
            );
        } else {
            nav_metrics::bump(&nav_metrics::NAV_PATH_SUCCESS);
        }

        // A partial path ends wherever the Titan query ran out of navmesh.
        // Following it makes a Titan push into doorways and small rooms that
        // its hull cannot enter, then repath and oscillate. Titans must only
        // follow complete paths; human-sized bots keep the existing partial
        // fallback behavior.
        if path_partial && self.hull == Hull::Titan {
            self.clear_path();
            return Err(NavigationError::PathPartial(start, end));
        }

        self.end_point = Some(end);

        let mut straight_size = 0;
        unsafe {
            (dt_funcs.dtNavMeshQuery__findStraightPath)(
                &mut self.query,
                &start,
                &end,
                self.path.as_ptr(),
                self.jump_types.as_ptr(),
                path_count as i32,
                self.straigth_path_points.as_mut_ptr(),
                self.straigth_path_flags.as_mut_ptr(),
                self.straigth_path.as_mut_ptr(),
                self.straigth_path_jumps.as_mut_ptr(),
                &mut straight_size,
                PATH_CAPACITY as i32,
                -1,
                0,
            );
        }

        if straight_size != 0 {
            let straight_count = (straight_size as usize).min(PATH_CAPACITY);
            unsafe {
                self.straigth_path_jumps.set_len(straight_count);
                self.straigth_path_points.set_len(straight_count);
                self.straigth_path.set_len(straight_count);
                self.straigth_path_points.clone_into(&mut self.path_points);
                self.straigth_path_jumps.clone_into(&mut self.path_jumps);
                let append_end = self.straigth_path_points.last().map_or(true, |point| {
                    let dx = point.x - end.x;
                    let dy = point.y - end.y;
                    let dz = point.z - end.z;
                    dx * dx + dy * dy + dz * dz > 1.0
                });
                if append_end {
                    self.path_points.push(end);
                    self.path_jumps.push(u8::MAX);
                }
                self.path_points.reverse();
                self.path_jumps.reverse();
                self.straigth_path.clone_into(&mut self.path);
            }
        } else if path_count == 1 {
            nav_metrics::bump(&nav_metrics::NAV_STRAIGHT_FALLBACK);
            self.path_points.push(end);
            self.path_points.push(start);
            self.path_jumps.push(u8::MAX);
            self.path_jumps.push(u8::MAX);
        } else {
            nav_metrics::bump(&nav_metrics::NAV_STRAIGHT_FALLBACK);
            let mut prev_point = start;
            self.path
                .iter()
                .cloned()
                .map(|polyref| (polyref, Vector3::ZERO))
                .map(|(next_ref, mut next_point)| {
                    unsafe {
                        (dt_funcs.dtNavMeshQuery__closestPointOnPolyBoundary__variant)(
                            &self.query,
                            next_ref,
                            &prev_point,
                            &mut next_point,
                            &self.filter,
                        );
                        // let mut tile = std::ptr::null_mut();
                        // let mut poly = std::ptr::null_mut();
                        // (dt_funcs.dtNavMesh__)(self.query.nav, next_ref, &mut tile, &mut poly);

                        // let poly = poly.as_mut().unwrap();
                    }
                    prev_point = next_point;
                    next_point
                })
                .rev()
                .collect_into(&mut self.path_points);
            let append_end = self.path_points.first().map_or(true, |point| {
                let dx = point.x - end.x;
                let dy = point.y - end.y;
                let dz = point.z - end.z;
                dx * dx + dy * dy + dz * dz > 1.0
            });
            if append_end {
                // path_points is consumed from the back, so the final target
                // belongs at the front of the reversed list.
                self.path_points.insert(0, end);
            }
            self.path_jumps.clear();
            self.path_jumps.resize(self.path_points.len(), u8::MAX);
        }

        Ok(())
    }

    pub fn clear_path(&mut self) {
        self.path_points.clear();
        self.path_jumps.clear();
        self.end_point = None;
    }

    pub fn next_point(&mut self) -> Option<Vector3> {
        let point = self.path_points.pop()?;
        self.path_jumps.pop();
        Some(point)
    }

    pub fn next_point_with_jump(&mut self) -> Option<(Vector3, Option<u8>)> {
        let point = self.path_points.pop()?;
        let raw_jump = self.path_jumps.pop();
        if let Some(value) = raw_jump.filter(|jump| *jump != u8::MAX) {
            nav_metrics::count_jump_type(value);
        }
        Some((point, raw_jump.filter(|jump| *jump != u8::MAX)))
    }

    /// Peek at the next waypoint without consuming it. The returned jump is
    /// the traversal type that must be performed at this waypoint, if any.
    pub fn peek_next_with_jump(&self) -> Option<(Vector3, Option<u8>)> {
        let point = self.path_points.last().copied()?;
        let jump = self.path_jumps.last().copied().filter(|jump| *jump != u8::MAX);
        Some((point, jump))
    }

    /// Find the closest navmesh point to `point` using a hull-sized query.
    pub fn nearest_point(&mut self, point: Vector3, extents: &Vector3) -> Option<Vector3> {
        let funcs = RECAST_DETOUR.wait();
        find_nearest_poly(&mut self.query, &point, extents, &self.filter, &funcs)
            .map(|(_, nearest)| nearest)
    }

    /// Check whether a straight segment stays on the navmesh. This is used
    /// for waypoint lookahead: it prevents bots from cutting corners through
    /// walls while still allowing them to skip redundant funnel corners.
    pub fn segment_walkable(&mut self, start: Vector3, end: Vector3, samples: usize) -> bool {
        const SEGMENT_EXTENTS: Vector3 = Vector3::new(72.0, 72.0, 110.0);
        const MAX_HORIZONTAL_ERROR_SQ: f32 = 32.0 * 32.0;
        const MAX_VERTICAL_ERROR: f32 = 48.0;

        let samples = samples.clamp(2, 16);
        let funcs = RECAST_DETOUR.wait();
        for index in 0..=samples {
            let t = index as f32 / samples as f32;
            let point = Vector3::new(
                start.x + (end.x - start.x) * t,
                start.y + (end.y - start.y) * t,
                start.z + (end.z - start.z) * t,
            );
            let Some((_, nearest)) = find_nearest_poly(
                &mut self.query,
                &point,
                &SEGMENT_EXTENTS,
                &self.filter,
                &funcs,
            ) else {
                return false;
            };

            let dx = nearest.x - point.x;
            let dy = nearest.y - point.y;
            if dx * dx + dy * dy > MAX_HORIZONTAL_ERROR_SQ
                || (nearest.z - point.z).abs() > MAX_VERTICAL_ERROR
            {
                return false;
            }
        }
        true
    }

    pub fn random_point_around(
        &mut self,
        point: Vector3,
        radius: f32,
        min_radius: Option<f32>,
    ) -> Option<Vector3> {
        const MAX_RANDOM_POINTS: usize = 65; // the game uses this amount
        let funcs = RECAST_DETOUR.wait();

        let len = MAX_RANDOM_POINTS.min(self.straigth_path_points.capacity());
        if unsafe {
            (funcs.dtFreeNavMeshQuery_findRandomPointsAroundCircle)(
                &mut self.query,
                &point,
                min_radius.unwrap_or(100f32).min(radius),
                radius,
                &self.filter,
                funcs.some_non_function_function,
                funcs.dtfrand,
                // straigth_path_points is only used as tmp storage so this won't break anything
                len as u32,
                self.straigth_path_points.as_mut_ptr(),
            )
        } == 0x40000000
        {
            // SAFETY: the function should have filled every point
            unsafe {
                self.straigth_path_points.set_len(len);
            }
            self.straigth_path_points
                .get(rand::thread_rng().gen_range(0..self.straigth_path_points.len()))
                .copied()
        } else {
            None
        }
    }
}

impl Drop for Navigation {
    fn drop(&mut self) {
        unsafe { (RECAST_DETOUR.wait().dtFreeNavMeshQuery_Destroy)(&mut self.query) }
    }
}

fn find_nearest_poly(
    query: &mut dtNavMeshQuery,
    center: &Vector3,
    extents: &Vector3,
    filter: &dtQueryFilter,
    dt_funcs: &RecastDetour,
) -> Option<(dtPolyRef, Vector3)> {
    let mut poly_ref = 0;
    let mut nearest = Vector3::ZERO;
    let status = unsafe {
        (dt_funcs.dtNavMeshQuery__findNearestPoly)(
            query, center, extents, filter, &mut poly_ref, &mut nearest,
        )
    };
    if (status & 0x40000000) != 0 && poly_ref != 0 {
        Some((poly_ref, nearest))
    } else {
        None
    }
}

fn generate_nav_query(hull: Hull, prev_query: Option<&dtNavMeshQuery>) -> Option<dtNavMeshQuery> {
    let mut query = prev_query
        .map(|query| MaybeUninit::new(query.clone()))
        .unwrap_or_else(MaybeUninit::zeroed);

    let dt_funcs = RECAST_DETOUR.wait();

    unsafe {
        (dt_funcs.ZeroOutdtNavMesh)(query.as_mut_ptr());
        let hull_index = (dt_funcs.GetNavMeshHullIndex)(hull as i32);

        let status = (dt_funcs.dtNavMeshQuery__init)(
            query.as_mut_ptr(),
            *dt_funcs.nav_mesh.add(hull_index as usize).as_ref()?,
            2048,
        );
        if (status & 0x40000000) == 0 {
            return None;
        }
    }

    Some(unsafe { query.assume_init() })
}

fn hull_to_extents(hull: Hull) -> &'static Vector3 {
    match hull {
        Hull::Human => &HUMAN_EXTENTS,
        Hull::Medium => &HUMAN_EXTENTS,
        Hull::FlyingVehicle => &TITAN_EXTENTS,
        Hull::Small => &HUMAN_EXTENTS,
        Hull::Titan => &TITAN_EXTENTS,
    }
}
