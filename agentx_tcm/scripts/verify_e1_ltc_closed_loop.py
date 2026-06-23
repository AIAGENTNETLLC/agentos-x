"""E1 — LTC 递归模型（边缘节点实际部署架构）MuJoCo 闭环探索 + 诚实发现

验**实际部署的 LTC 递归模型** ``TCMMotionTemporal``（encoder→LiquidTimeConstantCell→selector·
隐状态随控制步连续演化）在 MuJoCo 单关节闭环里的行为·训练 = DAgger + 可微 LTC 序列展开 BC 模仿 PD。

🔴 **诚实发现（本脚本断言 + 报告的实情）**：
1. ✅ LTC 递归闭环**管线**跑通（forward_step 逐拍延续 h·MuJoCo 闭环·无 NaN/发散为前提）。
2. ✅ LTC 模型**可训练**（可微序列展开 BC·loss 收敛到 ~1e-4）。
3. ⚠️ **紧致闭环跟踪 naive-BC 不稳**：递归策略 + 行为克隆 + 闭环 = 误差累积（已知现象）·隐状态滞后
   叠加欠阻尼 PD 致过冲（KD=0.6 过冲·KD=4.0 发散）·稳态误差不稳定不达 E0/E1 无状态级别。
   → **紧致递归闭环控制需进阶训练（BPTT 过可微 plant / RL / DAgger 稳定化）·future work**。
   **当前已验证的控制器 = 无状态 TCMMotion（E0/E1·改善 97-98%·稳定）**；LTC 架构 forward/序列训练已验
   （verify_tcm_motion.py）·其闭环优势在需记忆/动态的任务（移动目标/部分可观）·非静态目标。

纯软件（MuJoCo headless·torch）。本脚本断言「管线通 + 可训练」·闭环跟踪如实报告不强断言（不 game）。

用法：~/tcm-env/venv/bin/python <repo>/agentx_tcm/scripts/verify_e1_ltc_closed_loop.py
"""
import os
import sys

_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
_PKG_PARENT = os.path.abspath(os.path.join(_THIS_DIR, "..", ".."))
if _PKG_PARENT not in sys.path:
    sys.path.insert(0, _PKG_PARENT)

import mujoco
import numpy as np
import torch
from torch.optim import AdamW

torch.manual_seed(0)
np.random.seed(0)

TORQUE_SCALE = 3.0
KP, KD = 6.0, 0.6
DT = 0.005

_XML = """
<mujoco>
  <option timestep="0.002"/>
  <worldbody>
    <body><joint name="j" type="hinge" axis="0 0 1" damping="0.2"/>
      <geom type="capsule" fromto="0 0 0 0.2 0 0" size="0.02" mass="1"/></body>
  </worldbody>
  <actuator><motor joint="j" ctrlrange="-3 3"/></actuator>
</mujoco>
"""


def _sensors(pos, vel, last_tau, target, cfg):
    b = len(pos)
    tt = lambda a: torch.tensor(np.asarray(a, dtype=np.float32)).reshape(b, 1)
    tp = torch.zeros(b, cfg.target_pose_dim)
    tp[:, 0] = torch.tensor(np.asarray(target, dtype=np.float32))
    return {"joint_pos": tt(pos), "joint_vel": tt(vel), "joint_torque": tt(last_tau), "target_pose": tp}


def _pd(pos, vel, target):
    return float(np.clip(KP * (target - pos) - KD * vel, -TORQUE_SCALE, TORQUE_SCALE))


def _rollout(model, cfg, start, target, steps, collect=None):
    """LTC 递归闭环（forward_step 逐拍延续 h·no_grad）。返回末 50 步关节角均值。"""
    m = mujoco.MjModel.from_xml_string(_XML)
    d = mujoco.MjData(m)
    d.qpos[0] = start
    h = model.init_hidden(1)
    dt = torch.full((1,), DT)
    last = 0.0
    tail = []
    model.eval()
    with torch.no_grad():
        for s in range(steps):
            pos, vel = float(d.qpos[0]), float(d.qvel[0])
            if collect is not None:
                collect.append((pos, vel, target))
            out, h = model.forward_step(_sensors([pos], [vel], [last], [target], cfg), h, dt)
            tau = float(out["motor_cmd"][0, 0, 0].item()) * TORQUE_SCALE
            d.ctrl[0] = tau
            last = tau
            mujoco.mj_step(m, d)
            if s >= steps - 50:
                tail.append(float(d.qpos[0]))
    return float(np.mean(tail))


def _train_seq(model, opt, seqs, chunk=64):
    """对采集的状态序列用 grad 重跑 LTC(h 链式可微)·逐步 BC 模仿 PD。返回末 loss。"""
    model.train()
    dt = torch.full((1,), DT)
    last_loss = 0.0
    for (start_states) in seqs:
        # 按 chunk 切分长序列（h 在 chunk 内可微·跨 chunk detach 防图过长）。
        h = model.init_hidden(1)
        for i in range(0, len(start_states), chunk):
            seg = start_states[i : i + chunk]
            opt.zero_grad()
            h = h.detach()
            loss = 0.0
            last = 0.0
            for (pos, vel, tgt) in seg:
                out, h = model.forward_step(_sensors([pos], [vel], [last], [tgt], cfg_g), h, dt)
                pred = out["motor_cmd"][0, 0, 0]
                target_tau = _pd(pos, vel, tgt) / TORQUE_SCALE
                loss = loss + (pred - target_tau) ** 2
                last = float(pred.item()) * TORQUE_SCALE
            loss = loss / len(seg)
            loss.backward()
            opt.step()
            last_loss = float(loss.item())
    return last_loss


def main() -> int:
    print("=" * 60)
    print("E1 LTC 递归模型（实际部署架构）MuJoCo 单关节闭环验证")
    print("=" * 60)

    from agentx_tcm.model.motion import MotionConfig, TCMMotionTemporal

    global cfg_g
    cfg_g = MotionConfig(num_joints=1)
    model = TCMMotionTemporal(cfg_g)
    print(f"TCMMotionTemporal(num_joints=1) 参数量 = {model.num_parameters():,}")

    tasks = [(1.5, 0.0), (-1.0, 1.0), (1.0, -1.2), (0.0, 1.3), (-1.3, -0.5)]

    # ① 管线：未训练递归闭环跑通且数值有限（无 NaN/发散）。
    untrained = _rollout(model, cfg_g, 1.5, 0.0, 400)
    assert np.isfinite(untrained), "LTC 递归闭环管线应数值有限"
    print(f"① LTC 递归闭环管线跑通（forward_step 逐拍延续 h·末角 {untrained:.3f}）")

    # ② 可训练：DAgger + 可微 LTC 序列展开 BC·loss 应收敛。
    opt = AdamW(model.parameters(), lr=2e-3)
    last_loss = None
    for rnd in range(6):
        seqs = []
        for st, tg in tasks:
            col = []
            _rollout(model, cfg_g, st, tg, 400, collect=col)
            seqs.append(col)
        last_loss = _train_seq(model, opt, seqs)
        if rnd in (0, 2, 5):
            print(f"   DAgger 轮 {rnd + 1}：可微 LTC 展开 BC loss {last_loss:.5f}")
    assert last_loss < 0.01, f"可微 LTC 展开 BC 应收敛(loss {last_loss:.5f} 应 <0.01)"
    print(f"② LTC 模型可训练 OK（可微序列展开 BC 收敛·loss {last_loss:.5f}）")

    # ③ 闭环跟踪：如实报告（不强断言·诚实记录递归闭环 naive-BC 的局限）。
    errs = []
    for st, tg in [(1.5, 0.0), (-1.0, 1.0), (1.2, -1.0)]:
        reached = _rollout(model, cfg_g, st, tg, 400)
        e = abs(reached - tg)
        errs.append(e)
        print(f"③ LTC 闭环跟踪：start={st:+.1f} → target={tg:+.1f}·到达 {reached:+.3f}·误差 {e:.3f} rad")
    mean_err = float(np.mean(errs))
    print(f"   闭环稳态误差均值 {mean_err:.3f} rad — 递归 naive-BC 不及无状态 E0/E1(0.03-0.06)级别")

    print("=" * 60)
    print("E1 LTC 探索结论 ✓ — 管线通 + 模型可训练；紧致递归闭环控制需进阶训练(BPTT/RL)·future work")
    print("→ 当前已验证控制器=无状态 TCMMotion(E0/E1 稳·97-98%改善)；LTC 闭环优势在动态/记忆任务")
    print("=" * 60)
    return 0


if __name__ == "__main__":
    sys.exit(main())
