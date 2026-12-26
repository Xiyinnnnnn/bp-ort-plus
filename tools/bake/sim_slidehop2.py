#!/usr/bin/env python3
"""v3.9.1b 空中侧移真实模型: 同向持续侧移 + 慢转视角 (经典 bhop/air strafe), 扫 yaw_rate 与蹲帧"""
import math, itertools
DT=1/60.0
G=750.0; MAXSPD=320.0; ACCEL=10.0; AIRACCEL=10.0; FR=4.0; STOP=100.0; JUMPZ=260.0

def friction(vx,vy):
    sp=math.hypot(vx,vy)
    if sp<1e-4: return vx,vy
    ns=max(0.0,sp-max(sp,STOP)*FR*DT)/sp
    return vx*ns,vy*ns

def acc(vx,vy,wx,wy,ws,a):
    cur=vx*wx+vy*wy
    add=ws-cur
    if add<=0: return vx,vy
    s=min(a*ws*DT,add)
    return vx+s*wx, vy+s*wy

def run(duck_ticks=1, yaw_rate=60.0, strafe_side=1.0, hold_strafe=True, max_air=0.9):
    vx,vy=MAXSPD,0.0; yaw=0.0; z=0.0; vz=0.0; on_ground=True; gt=0; air_t=0.0
    hist=[]
    for i in range(int(6.0/DT)):
        if on_ground:
            vx,vy=friction(vx,vy)
            wx,wy=math.cos(math.radians(yaw)),math.sin(math.radians(yaw))
            vx,vy=acc(vx,vy,wx,wy,MAXSPD,ACCEL)
            gt+=1
            if gt>duck_ticks:
                vz=JUMPZ; on_ground=False; gt=0; air_t=0.0
        else:
            vz-=G*DT; z+=vz*DT; air_t+=DT
            if hold_strafe:
                yaw += strafe_side*yaw_rate*DT
                wx=-math.sin(math.radians(yaw))*strafe_side
                wy= math.cos(math.radians(yaw))*strafe_side
                # Source: 空中 wishspeed 封顶 30
                vx,vy=acc(vx,vy,wx,wy,30.0,AIRACCEL)
            if z<=0.0:
                z=0.0; vz=0.0; on_ground=True
            elif air_t>max_air:
                on_ground=True  # 保护: 太久没落地
        hist.append(math.hypot(vx,vy))
    return sum(hist[60:])/len(hist[60:]), max(hist)

if __name__=="__main__":
    res=[]
    for d,yr in itertools.product([1,2,3,4,5],[20.,40.,60.,90.,120.,170.]):
        avg,peak=run(d,yr)
        res.append((avg,peak,d,yr))
    res.sort(reverse=True)
    print("top (duck_ticks, yaw_rate):")
    for a,p,d,y in res[:8]: print(f" duck={d} yaw_rate={y} -> avg={a:.0f} peak={p:.0f}")
    print("bottom:")
    for a,p,d,y in res[-4:]: print(f" duck={d} yaw_rate={y} -> avg={a:.0f} peak={p:.0f}")
    a,p=run(2,0.,hold_strafe=False); print(f"no strafe duck=2 -> avg={a:.0f} peak={p:.0f}")
