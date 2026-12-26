# 烘焙工具链

官方 VPK → 运行时机动表 / 锚点。环境变量：`TF2BOT_MOBILITY_DIR`（DLL 侧表目录）、`TF2LZHAM_SO`（`libtf2lzham.so` 路径）。
依赖：`python3` + `numpy` + `bsp_tool`。

## 链路

| 步 | 脚本 | 输入 → 输出 |
|---|---|---|
| 1 解包 | `tf2vpk_extract.py <_dir.vpk> <entry> <out>` | `englishclient_<map>.bsp.pak000_dir.vpk` → `<map>.bsp` + `_*.ent` |
| 2 采样 | `static_map_sampler2.py <map.bsp> <log> 60` | `.bsp` → `MP2_G x,y,z,roof,wh,wmask,tit,titd,flat,sky,knee` |
| 3 烘焙 | `static_mobility_bake.py` | `~/tf2-maps/static_logs_hi/nslog-hi-<map>.txt` → `~/tf2bot-bake/v47_static_mobility/*.json` |
| 4 导出 | `export_mob_tables_rt.py` | JSON → `rt/<map>.txt`（= 仓库 `data/mobility/`） |
| 5 内联 | `patch_gnut_anchors.py` | `grapple_anchors_*.json` → 重写 gnut `tf2botBakedAnchors` |

批处理：`static_batch_extract.sh`（21 图解包+采样）、`static_batch_hi.sh`（21 图 60u 采样）。

## 运行时表格式

60u 量化格 `k = floor(coord / 60)`：

```
J kx ky kz           禁跳格（低天花板）
S kx ky kz mask      膝高障碍，4 向位掩码
H kx ky kz dir       滑铲跳直线段 + 走向 0:+X 1:+Y 2:+X+Y 3:+X-Y
```

DLL 读取：`bp_ort/src/bots/cmds/basic_combat.rs::mob_probe`（按地图名懒加载，缺表不报错）。

## 其它脚本

| 脚本 | 用途 |
|---|---|
| `bake_titan_flank_routes.py` / `bake_pilot_indoor_anchors.py` | v4.5.4 / v4.5.5 版绕后路线与室内锚点烘焙（游戏内 LEDGE/WALL 采样） |
| `bake_v45_from_v2.py` / `bake_v45_tables_local.py` | MP2 探针日志 → 绕后路线 / 室内锚点 |
| `bake_mobility_v42.py` / `bake_mobility_v43.py` / `bake_all_maps.py` | 早期机动表版本 |
| `mapdata_mp2.py` / `mapdata_local.py` | nslog 探针日志解析 |
| `probe_map_geometry.gnut` / `dump_tf2_physics.gnut` | 游戏内采样探针 |
| `mvp_probe_v4.7_standalone.gnut` | 真人 MVP 探针独立参考版（正式版内联在 gnut） |
| `analyze_mvp_logs.py` | 解析 `MVP_SAMPLE` / `MVP_KILL`，输出速度 / 空中占比 / 击杀距离 / 残血反杀统计 |
| `sim_*.py` | 滑铲跳、连跳、3D 路线、泰坦对枪物理仿真（调参用，不参与运行时） |

## 局限

采样是量化网格而非 navmesh；无出生点 / 据点真值 → 绕后路线由节点云主轴与侧翼极值生成；`door_peek_pairs` 由室内点朝最开阔方向 190u 构造。详见 `data/anchors/_report.md`。
