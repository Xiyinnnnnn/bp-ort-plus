#!/usr/bin/env python3
"""v3.9.2 滑铲(slide)模型仿真 —— 为下一轮机动优化定参
假设(待实测校正): 滑铲期不加速(无 wish 推力), 摩擦系数按 friction_mult 缩放, 出滑铲立即 Jump 接空中侧移
扫: 入滑速度 / friction_mult / 滑行时长(帧) -> 出滑速度 & 滑行距离
"""
import math
DT=1/60.0
SV_FRICTION=4.0; SV_STOPSPEED=100.0; G=750.0; JUMPZ=260.0; AIRACCEL=10.0

def slide(vx,vy,fmult,ticks):
    sp=math.hypot(vx,vy); traj=[]
    for _ in range(ticks):
        if sp>1e-4:
            drop=max(sp,SV_STOPSPEED)*SV_FRICTION*fmult*DT
            sp=max(0.0,sp-drop)
        traj.append(sp)
    return sp, traj

def air_after(v0, yaw_rate=40.0, air_time=0.6):
    # 从速度 v0 起跳, 空中同向侧移 40°/s (sim_slidehop2 最优), 落回地面时速度
    vx,vy=v0,0.0; yaw=0.0; z=0.0; vz=JUMPZ
    while z>=0.0:
        vz-=G*DT; z+=vz*DT
        yaw+=yaw_rate*DT
        wx=-math.sin(math.radians(yaw)); wy=math.cos(math.radians(yaw))
        cur=vx*wx+vy*wy; add=30.0-cur
        if add>0:
            s=min(AIRACCEL*30.0*DT, add)
            vx+=s*wx; vy+=s*wy
        if air_time is not None and z<0: break
    return math.hypot(vx,vy)

if __name__=="__main__":
    print("slide friction_mult / ticks -> exit speed ; after air-strafe")
    best=None
    for fmult in (0.3,0.5,0.7,1.0):
        row=[]
        for ticks in (0, 6, 12, 18, 24, 36, 48):
            v,traj=slide(320.0,0.0,fmult,ticks)
            v_air=air_after(v)
            row.append((ticks, round(v), round(v_air)))
        print(f"fmult={fmult}: "+" | ".join(f"{t}t:{v}->{va}" for t,v,va in row))
    print()
    print("说明: 滑铲越久速度越低, 但出滑铲+空侧移后的峰值可能更高; 0 tick = 不入滑(纯跳)")
