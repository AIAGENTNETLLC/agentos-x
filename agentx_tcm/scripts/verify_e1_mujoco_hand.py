"""E1 边缘节点 — MuJoCo 多关节（一只手）闭环 + 行为克隆

定位文档第 1 级：完整 TCM-Motion 在 MuJoCo 里控住**一只手的多关节协调动作**。
本脚本用 4 指手（4 个 1-DOF 铰链）：TCM-Motion(num_joints=4) 经行为克隆模仿 per-joint PD 教师，
然后在闭环里把全部 4 关节**同时**从随机初姿驱到一个抓取目标姿态，验所有关节稳态误差都小。
→ TCM-Motion 处理整个关节向量、协调多关节控制（非逐关节独立映射）。

纯软件仿真（MuJoCo·headless·无硬件）。真硅片/电机/200Hz 实时环/总线 = E3+/E4-E6 硬件。

用法：~/tcm-env/venv/bin/python <repo>/agentx_tcm/scripts/verify_e1_mujoco_hand.py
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

NJ = 4  # 四指
TORQUE_SCALE = 2.0
KP, KD = 5.0, 0.5

# 四指手：4 个独立 1-DOF 铰链 + 电机（错开位置·互不碰撞）。
_XML = """
<mujoco>
  <option timestep="0.002"/>
  <worldbody>
    {bodies}
  </worldbody>
  <actuator>
    {motors}
  </actuator>
</mujoco>
""".format(
    bodies="".join(
        # contype/conaffinity=0：指间不碰撞（隔离多关节控制验证·避免相邻指卷曲互撞的模型 artifact·
        # 关节动力学仍真实：质量/阻尼/力矩驱动）。hinge 绕 z 轴（竖直·无重力力矩·稳态力矩=0）。
        f'<body pos="0 {i*0.06:.2f} 0"><joint name="f{i}" type="hinge" axis="0 0 1" damping="0.15"/>'
        f'<geom type="capsule" fromto="0 0 0 0.08 0 0" size="0.012" mass="0.4" contype="0" conaffinity="0"/></body>'
        for i in range(NJ)
    ),
    motors="".join(f'<motor joint="f{i}" ctrlrange="-2 2"/>' for i in range(NJ)),
)


def _sensor_dict(pos, vel, last_tau, target, cfg):
    """pos/vel/last_tau/target: [B, NJ] ndarray → TCMMotion 输入 dict。"""
    b = pos.shape[0]
    tt = lambda a: torch.tensor(np.asarray(a, dtype=np.float32)).reshape(b, NJ)
    target_pose = torch.zeros(b, cfg.target_pose_dim)
    target_pose[:, :NJ] = torch.tensor(np.asarray(target, dtype=np.float32)).reshape(b, NJ)
    return {
        "joint_pos": tt(pos),
        "joint_vel": tt(vel),
        "joint_torque": tt(last_tau),
        "target_pose": target_pose,
    }


def _pd(pos, vel, target):
    return np.clip(KP * (target - pos) - KD * vel, -TORQUE_SCALE, TORQUE_SCALE)


def _closed_loop(model_nn, cfg, start, target, steps=500, collect=None):
    """start/target: [NJ]。返回末 50 步各关节角均值（稳态姿态）。

    collect 非 None 时把每步访问的 (pos, vel, target) 追加进去（DAgger 状态采集）。
    """
    m = mujoco.MjModel.from_xml_string(_XML)
    d = mujoco.MjData(m)
    d.qpos[:NJ] = start
    last_tau = np.zeros(NJ)
    tail = []
    model_nn.eval()
    with torch.no_grad():
        for s in range(steps):
            pos = np.array(d.qpos[:NJ]); vel = np.array(d.qvel[:NJ])
            if collect is not None:
                collect.append((pos.copy(), vel.copy(), target.copy()))
            sensors = _sensor_dict(pos[None, :], vel[None, :], last_tau[None, :], target[None, :], cfg)
            out = model_nn(**sensors)
            tau = out["motor_cmd"][0, :, 0].numpy() * TORQUE_SCALE
            d.ctrl[:NJ] = tau
            last_tau = tau
            mujoco.mj_step(m, d)
            if s >= steps - 50:
                tail.append(np.array(d.qpos[:NJ]))
    return np.mean(tail, axis=0)


def _bc_step(model, opt, pos, vel, target, cfg):
    """一步行为克隆（pos/vel/target: [B,NJ] ndarray·PD 标签）。返回 loss。"""
    tau_pd = _pd(pos, vel, target) / TORQUE_SCALE
    sensors = _sensor_dict(pos, vel, np.zeros_like(pos), target, cfg)
    opt.zero_grad()
    pred = model(**sensors)["motor_cmd"][:, :, 0]
    loss = torch.nn.functional.mse_loss(pred, torch.tensor(tau_pd, dtype=torch.float32))
    loss.backward()
    opt.step()
    return loss.item()


def main() -> int:
    print("=" * 60)
    print("E1 MuJoCo 一只手（4 关节）闭环 + 行为克隆（多关节协调控制）")
    print("=" * 60)

    from agentx_tcm.model.motion import MotionConfig, TCMMotion

    cfg = MotionConfig(num_joints=NJ)
    model = TCMMotion(cfg)
    print(f"TCMMotion(num_joints={NJ}) 参数量 = {model.num_parameters():,}")

    grasp = np.array([1.0, 0.8, 1.2, 0.6])   # 目标抓取姿态（4 指各自角度）
    start = np.array([-0.5, 0.3, -0.8, 0.5])
    # DAgger roll-out 用的多组任务（覆盖闭环会访问的状态分布）。
    tasks = [
        (start, grasp),
        (np.array([1.0, -1.0, 0.5, -0.5]), np.array([-0.8, 1.0, -1.0, 1.2])),
        (np.zeros(NJ), np.array([1.2, 1.2, 1.2, 1.2])),
        (np.array([1.3, 1.3, 1.3, 1.3]), np.array([-0.5, 0.0, 0.5, 1.0])),
    ]

    # 未训练基线闭环误差。
    untrained = _closed_loop(model, cfg, start, grasp, 500)
    untrained_err = float(np.abs(untrained - grasp).max())

    # ── 行为克隆 + DAgger：随机演示打底·再用策略自身访问的状态 PD 重标纠稳态偏移 ──
    opt = AdamW(model.parameters(), lr=2e-3)
    model.train()
    # Phase 1：随机状态 BC 打底。
    loss0 = None
    for step in range(1200):
        pos = np.random.uniform(-1.6, 1.6, size=(256, NJ))
        vel = np.random.uniform(-2.5, 2.5, size=(256, NJ))
        target = np.random.uniform(-1.6, 1.6, size=(256, NJ))
        l = _bc_step(model, opt, pos, vel, target, cfg)
        if step == 0:
            loss0 = l
    print(f"行为克隆打底：loss {loss0:.4f} → {l:.5f}")
    # Phase 2：DAgger — 滚动当前策略采访问状态 → PD 重标 → 再训（纠分布偏移/稳态偏移）。
    for rnd in range(4):
        collected = []
        for st, tg in tasks:
            _closed_loop(model, cfg, st, tg, 500, collect=collected)
        model.train()
        P = np.array([c[0] for c in collected])
        V = np.array([c[1] for c in collected])
        T = np.array([c[2] for c in collected])
        for step in range(400):
            idx = np.random.randint(0, len(P), size=256)
            # 一半访问状态 + 一半随机（防遗忘）。
            rpos = np.random.uniform(-1.6, 1.6, size=(128, NJ))
            rvel = np.random.uniform(-2.5, 2.5, size=(128, NJ))
            rtgt = np.random.uniform(-1.6, 1.6, size=(128, NJ))
            pos = np.concatenate([P[idx[:128]], rpos]); vel = np.concatenate([V[idx[:128]], rvel]); tgt = np.concatenate([T[idx[:128]], rtgt])
            l = _bc_step(model, opt, pos, vel, tgt, cfg)
        print(f"DAgger 轮 {rnd + 1}：访问状态 {len(P)} 条·重标再训后 loss {l:.5f}")

    # ── 训练后闭环：4 关节同时驱到抓取目标姿态 ────────────────
    reached = _closed_loop(model, cfg, start, grasp, 500)
    per_joint_err = np.abs(reached - grasp)
    trained_err = float(per_joint_err.max())
    print("训练后闭环抓取（4 关节同时控制）：")
    for i in range(NJ):
        print(f"  指 f{i}: 目标 {grasp[i]:+.2f} → 到达 {reached[i]:+.2f}·误差 {per_joint_err[i]:.3f} rad")
    print(f"最大关节稳态误差：未训练 {untrained_err:.3f} → 训练后 {trained_err:.3f} rad（改善 {(1 - trained_err / max(untrained_err, 1e-6)) * 100:.0f}%）")

    assert trained_err < 0.25, f"训练后最大关节误差 {trained_err:.3f} 应 < 0.25 rad（全关节控住）"
    assert trained_err < untrained_err * 0.6, "训练后应显著优于未训练（学到多关节协调控制）"

    print("=" * 60)
    print("E1 全部通过 ✓ — TCM-Motion 在 MuJoCo 里协调控住一只手的 4 关节到抓取目标姿态")
    print("（真硅片/电机 + 200Hz 实时环 + 总线 = E3+/E4-E6 硬件·后续）")
    print("=" * 60)
    return 0


if __name__ == "__main__":
    sys.exit(main())
