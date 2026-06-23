"""E0 边缘节点验证关 — MuJoCo 单关节闭环 + 行为克隆

定位文档第 0 级里程碑：**验 LTC↔一阶机械系统同构是真本事还是 PPT**·纯软件·不买硬件·
不过这关不掏钱。本脚本两件事：

1. **闭环管线**：MuJoCo 单关节仿真 → 读关节状态 → TCM-Motion forward → 施加力矩 →
   mj_step → 循环。证「传感→模型→执行器→仿真」闭环集成跑通。
2. **行为克隆（真本事验证）**：以 PD 控制器作教师，训 TCM-Motion 模仿其力矩；然后让**训练后**的
   TCM-Motion 在 MuJoCo 闭环里从随机初角把关节驱动到目标，验末端跟踪误差小（且显著优于未训练）。
   → TCM-Motion **能学会控制一阶机械系统**，同构是真本事。

软件仿真（MuJoCo·pip·headless 物理·无需显示/硬件）。真硅片/电机/200Hz 实时环/总线 = E3+/E4-E6 硬件。

用法（宇 ~/tcm-env·已装 mujoco）：
    ~/tcm-env/venv/bin/python <repo>/agentx_tcm/scripts/verify_e0_mujoco_single_joint.py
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

# 确定性。
torch.manual_seed(0)
np.random.seed(0)

# 单关节铰链 + 电机执行器（mass 1·小阻尼·力矩控制·ctrl[0]=力矩）。
_XML = """
<mujoco>
  <option timestep="0.002"/>
  <worldbody>
    <body>
      <joint name="j" type="hinge" axis="0 0 1" damping="0.2"/>
      <geom type="capsule" fromto="0 0 0 0.2 0 0" size="0.02" mass="1"/>
    </body>
  </worldbody>
  <actuator>
    <motor joint="j" ctrlrange="-3 3"/>
  </actuator>
</mujoco>
"""

TORQUE_SCALE = 3.0  # TCM 输出 tanh[-1,1] → 力矩 [-3,3] Nm
KP, KD = 6.0, 0.6   # PD 教师增益


def _sensor_dict(pos, vel, last_torque, target, cfg):
    """单关节传感事件 → TCMMotion 输入 dict（batch=len(pos)）。

    target 角度编码进 target_pose[:,0]·其余传感按单关节维度填（imu/tactile 零兜底）。
    """
    b = len(pos)
    t = lambda a: torch.tensor(np.asarray(a, dtype=np.float32)).reshape(b, 1)
    target_pose = torch.zeros(b, cfg.target_pose_dim)
    target_pose[:, 0] = torch.tensor(np.asarray(target, dtype=np.float32))
    return {
        "joint_pos": t(pos),
        "joint_vel": t(vel),
        "joint_torque": t(last_torque),
        "target_pose": target_pose,
    }


def _pd_torque(pos, vel, target):
    return np.clip(KP * (target - pos) - KD * vel, -TORQUE_SCALE, TORQUE_SCALE)


def _closed_loop(model_nn, cfg, start, target, steps=400):
    """在 MuJoCo 单关节里跑 model_nn 闭环·返回每步关节角轨迹（末段均值=稳态）。"""
    m = mujoco.MjModel.from_xml_string(_XML)
    d = mujoco.MjData(m)
    d.qpos[0] = start
    d.qvel[0] = 0.0
    last_tau = 0.0
    traj = []
    model_nn.eval()
    with torch.no_grad():
        for _ in range(steps):
            pos, vel = float(d.qpos[0]), float(d.qvel[0])
            sensors = _sensor_dict([pos], [vel], [last_tau], [target], cfg)
            out = model_nn(**sensors)
            tau = float(out["motor_cmd"][0, 0, 0].item()) * TORQUE_SCALE
            d.ctrl[0] = tau
            last_tau = tau
            mujoco.mj_step(m, d)
            traj.append(float(d.qpos[0]))
    return np.array(traj)


def main() -> int:
    print("=" * 60)
    print("E0 MuJoCo 单关节闭环 + 行为克隆（验 LTC↔机械系统同构是真本事）")
    print("=" * 60)

    from agentx_tcm.model.motion import MotionConfig, TCMMotion

    cfg = MotionConfig(num_joints=1)
    model = TCMMotion(cfg)
    print(f"TCMMotion(num_joints=1) 参数量 = {model.num_parameters():,}")

    # ── ① 闭环管线（未训练·先证集成跑通·不要求控住）──────────
    traj0 = _closed_loop(model, cfg, start=1.5, target=0.0, steps=200)
    assert traj0.shape == (200,) and np.all(np.isfinite(traj0)), "闭环管线应跑通且数值有限"
    print(f"① 闭环管线跑通（200 步·sensors→TCM→力矩→mj_step·末角 {traj0[-1]:.3f}）")

    # 未训练闭环稳态误差（基线·应较大）。
    untrained_err = float(np.abs(_closed_loop(model, cfg, 1.5, 0.0, 400)[-50:]).mean())

    # ── ② 行为克隆：训 TCM-Motion 模仿 PD 教师力矩 ─────────────
    opt = AdamW(model.parameters(), lr=2e-3)
    model.train()
    loss0 = None
    for step in range(600):
        pos = np.random.uniform(-3.0, 3.0, size=128)
        vel = np.random.uniform(-3.0, 3.0, size=128)
        target = np.random.uniform(-3.0, 3.0, size=128)
        tau_pd = _pd_torque(pos, vel, target) / TORQUE_SCALE  # 归一化到 [-1,1]
        sensors = _sensor_dict(pos, vel, np.zeros(128), target, cfg)
        opt.zero_grad()
        out = model(**sensors)
        pred = out["motor_cmd"][:, 0, 0]
        loss = torch.nn.functional.mse_loss(pred, torch.tensor(tau_pd, dtype=torch.float32))
        loss.backward()
        opt.step()
        if step == 0:
            loss0 = loss.item()
    print(f"② 行为克隆训练：模仿 PD 力矩 loss {loss0:.4f} → {loss.item():.4f}（降 {(1 - loss.item() / loss0) * 100:.0f}%）")

    # ── ③ 训练后闭环：能把关节从随机初角驱到目标 ──────────────
    targets = [0.0, 1.0, -1.2]
    starts = [1.5, -1.0, 1.0]
    errs = []
    for st, tg in zip(starts, targets):
        traj = _closed_loop(model, cfg, start=st, target=tg, steps=400)
        steady = float(np.abs(traj[-50:] - tg).mean())  # 末 50 步稳态跟踪误差
        errs.append(steady)
        print(f"③ 闭环跟踪：start={st:+.1f} → target={tg:+.1f}·稳态误差 {steady:.3f} rad")
    trained_err = float(np.mean(errs))

    print(f"   未训练稳态误差 {untrained_err:.3f} → 训练后 {trained_err:.3f} rad（改善 {(1 - trained_err / max(untrained_err, 1e-6)) * 100:.0f}%）")
    # 真本事判据：训练后能把关节驱到目标（稳态误差小）且显著优于未训练。
    assert trained_err < 0.25, f"训练后稳态误差 {trained_err:.3f} 应 < 0.25 rad（控住目标）"
    assert trained_err < untrained_err * 0.6, "训练后应显著优于未训练（学到控制=同构真本事）"

    print("=" * 60)
    print("E0 全部通过 ✓ — TCM-Motion 在 MuJoCo 单关节闭环里学会驱动关节到目标")
    print("→ LTC↔一阶机械系统同构是真本事（非 PPT）·硬件腿地基这关过了（纯软件·零成本）")
    print("（真硅片/电机 + 200Hz 实时环 + 总线 = E3+/E4-E6 硬件·后续）")
    print("=" * 60)
    return 0


if __name__ == "__main__":
    sys.exit(main())
