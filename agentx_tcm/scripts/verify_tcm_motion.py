"""TCM-Motion 变体验证 — E0/E1 smoke：forward + shape + tiny train

边缘节点「实时控制核」的神经部分（SensorEventEncoder + MotorActionSelector）。
只验 forward 可跑、输出 shape/范围正确、可反向训练——**不需 MuJoCo / 真硬件**。
MuJoCo 单关节闭环与 LTC↔一阶机械系统同构验证（需仿真/训练）是后续阻塞项，本脚本不涉及。

用法（宇 ~/tcm-env·torch 已装）：
    source ~/tcm-env/bin/activate   # 或对应 venv
    python <repo>/agentx_tcm/scripts/verify_tcm_motion.py
"""
import os
import sys

# 脚本在 agentx_tcm/scripts/，包在 agentx_tcm/，把包的父目录加入 path（import agentx_tcm.*）。
_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
_PKG_PARENT = os.path.abspath(os.path.join(_THIS_DIR, "..", ".."))
if _PKG_PARENT not in sys.path:
    sys.path.insert(0, _PKG_PARENT)

import torch
from torch.optim import AdamW


def _dummy_sensors(batch: int, cfg) -> dict:
    """构造一批 dummy 传感事件（关节位/速/力矩 + IMU + 目标位姿 + 触觉）。"""
    return {
        "joint_pos": torch.randn(batch, cfg.num_joints),
        "joint_vel": torch.randn(batch, cfg.num_joints),
        "joint_torque": torch.randn(batch, cfg.num_joints),
        "target_pose": torch.randn(batch, cfg.target_pose_dim),
        "imu": torch.randn(batch, cfg.imu_dim),
        "tactile": torch.randn(batch, cfg.tactile_dim),
    }


def main() -> int:
    print("=" * 60)
    print("TCM-Motion 变体 E0/E1 smoke：forward + shape + tiny train")
    print("=" * 60)

    from agentx_tcm.model.motion import MotionConfig, TCMMotion

    cfg = MotionConfig()
    model = TCMMotion(cfg)
    n_params = model.num_parameters()
    print(f"参数量 = {n_params:,}（目标 < 2.9M·INT8 后 ~{n_params * 1 / 1e6:.2f}MB）")
    assert n_params < 2_900_000, f"参数量 {n_params} 超 2.9M 目标"

    batch = 4
    sensors = _dummy_sensors(batch, cfg)

    # ── forward + shape/范围断言 ──────────────────────────────
    out = model(**sensors)
    assert out["motor_cmd"].shape == (batch, cfg.num_joints, cfg.motor_cmd_per_joint), out["motor_cmd"].shape
    assert out["impedance"].shape == (batch, cfg.num_joints, cfg.impedance_dim), out["impedance"].shape
    assert out["safety_stop"].shape == (batch, 1), out["safety_stop"].shape
    assert out["motion_state"].shape == (batch, cfg.motion_state_dim), out["motion_state"].shape
    # 连续指令 tanh ∈ [-1,1]；阻抗 softplus > 0；安全门 sigmoid ∈ [0,1]。
    assert out["motor_cmd"].abs().max().item() <= 1.0 + 1e-5, "motor_cmd 应 ∈ [-1,1]"
    assert out["impedance"].min().item() >= 0.0, "impedance 应 > 0"
    assert 0.0 <= out["safety_stop"].min().item() and out["safety_stop"].max().item() <= 1.0, "safety ∈ [0,1]"
    print("forward OK：motor_cmd / impedance / safety_stop / motion_state shape + 范围全对")

    # ── 缺省可选传感（无 IMU/触觉）也能 forward（零兜底）──────────
    out2 = model(
        joint_pos=sensors["joint_pos"],
        joint_vel=sensors["joint_vel"],
        joint_torque=sensors["joint_torque"],
        target_pose=sensors["target_pose"],
    )
    assert out2["motor_cmd"].shape == (batch, cfg.num_joints, cfg.motor_cmd_per_joint)
    print("forward OK（缺 IMU/触觉·零兜底）")

    # ── tiny train：随机目标力矩回归一步·证可反向训练 ──────────
    opt = AdamW(model.parameters(), lr=1e-3)
    target_torque = torch.randn(batch, cfg.num_joints, cfg.motor_cmd_per_joint).tanh()
    loss0 = None
    for step in range(20):
        opt.zero_grad()
        out = model(**sensors)
        loss = torch.nn.functional.mse_loss(out["motor_cmd"], target_torque)
        loss.backward()
        opt.step()
        if step == 0:
            loss0 = loss.item()
    loss_final = loss.item()
    print(f"tiny train：loss {loss0:.4f} → {loss_final:.4f}（降 {(1 - loss_final / loss0) * 100:.1f}%）")
    assert loss_final < loss0, "tiny train 应下降（可反向优化）"

    # ── 单关节配置（E0 MuJoCo 单关节闭环的神经部分·num_joints=1）──
    single = TCMMotion(MotionConfig(num_joints=1))
    s1 = _dummy_sensors(2, single.config)
    o1 = single(**s1)
    assert o1["motor_cmd"].shape == (2, 1, single.config.motor_cmd_per_joint)
    print("单关节配置（num_joints=1·E0 闭环神经部分）forward OK")

    print("=" * 60)
    print("TCM-Motion E0/E1 smoke 全部通过 ✓")
    print("（MuJoCo 单关节闭环 + LTC↔机械系统同构验证 = 后续·需仿真/训练环境）")
    print("=" * 60)
    return 0


if __name__ == "__main__":
    sys.exit(main())
