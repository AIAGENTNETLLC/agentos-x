"""TCM-Motion ONNX 导出 — E3 NPU 部署半边：export + onnxruntime roundtrip 比对

把 TCM-Motion 无状态单拍映射（sensors → 电机指令/阻抗/安全）导出为 ONNX，验证
onnxruntime 推理与 torch 输出数值一致（NPU 部署前置·CPU onnxruntime 作 fallback）。

**确定性·可验**（torch + onnx + onnxruntime·无硬件）。NPU SDK 加载执行（T527/RK3576）、
200Hz 实时环、EtherCAT/CAN 总线 = 硬件/集成·后续·跳过。

用法（宇 ~/tcm-env·已装 onnx+onnxruntime）：
    ~/tcm-env/venv/bin/python <repo>/agentx_tcm/scripts/export_tcm_motion_onnx.py
"""
import os
import sys
import tempfile

_THIS_DIR = os.path.dirname(os.path.abspath(__file__))
_PKG_PARENT = os.path.abspath(os.path.join(_THIS_DIR, "..", ".."))
if _PKG_PARENT not in sys.path:
    sys.path.insert(0, _PKG_PARENT)

import numpy as np
import torch


def main() -> int:
    print("=" * 60)
    print("TCM-Motion ONNX 导出 E3 smoke：export + onnxruntime roundtrip")
    print("=" * 60)

    from agentx_tcm.model.motion import MotionConfig, TCMMotion, OnnxMotionWrapper

    cfg = MotionConfig()
    model = TCMMotion(cfg).eval()
    wrapper = OnnxMotionWrapper(model).eval()

    # 固定 batch=1（NPU 单拍推理）的样例输入·命名轴。
    inputs = (
        torch.randn(1, cfg.num_joints),       # joint_pos
        torch.randn(1, cfg.num_joints),       # joint_vel
        torch.randn(1, cfg.num_joints),       # joint_torque
        torch.randn(1, cfg.target_pose_dim),  # target_pose
        torch.randn(1, cfg.imu_dim),          # imu
        torch.randn(1, cfg.tactile_dim),      # tactile
    )
    input_names = [
        "joint_pos",
        "joint_vel",
        "joint_torque",
        "target_pose",
        "imu",
        "tactile",
    ]
    output_names = ["motor_cmd", "impedance", "safety_stop"]

    # ── torch 参考输出 ───────────────────────────────────────
    with torch.no_grad():
        ref = wrapper(*inputs)
    print(f"torch 参考输出 shape：motor_cmd={tuple(ref[0].shape)} impedance={tuple(ref[1].shape)} safety={tuple(ref[2].shape)}")

    # ── 导出 ONNX（batch 维动态·适配变长推理）───────────────
    onnx_path = os.path.join(tempfile.gettempdir(), "tcm_motion.onnx")
    dynamic_axes = {n: {0: "batch"} for n in input_names + output_names}
    # dynamo=False 走 legacy TorchScript 导出器（不依赖 onnxscript·稳定·NPU 工具链常用 opset）。
    torch.onnx.export(
        wrapper,
        inputs,
        onnx_path,
        input_names=input_names,
        output_names=output_names,
        dynamic_axes=dynamic_axes,
        opset_version=17,
        dynamo=False,
    )
    size_kb = os.path.getsize(onnx_path) / 1024
    print(f"ONNX 导出 OK：{onnx_path}（{size_kb:.1f} KB）")

    # ── onnx 模型结构校验 ─────────────────────────────────────
    import onnx

    onnx_model = onnx.load(onnx_path)
    onnx.checker.check_model(onnx_model)
    print("onnx.checker 结构校验通过")

    # ── onnxruntime 推理 + 与 torch 数值比对 ─────────────────
    import onnxruntime as ort

    sess = ort.InferenceSession(onnx_path, providers=["CPUExecutionProvider"])
    feed = {n: t.numpy() for n, t in zip(input_names, inputs)}
    ort_out = sess.run(output_names, feed)
    for name, torch_t, ort_t in zip(output_names, ref, ort_out):
        max_diff = np.abs(torch_t.detach().numpy() - ort_t).max()
        assert max_diff < 1e-4, f"{name} torch vs onnxruntime 最大差 {max_diff} 超阈值"
        print(f"roundtrip OK：{name} 最大差 {max_diff:.2e}（< 1e-4）")

    # ── 动态 batch 验证（batch=4 同样跑通）──────────────────
    big = tuple(torch.randn(4, t.shape[1]) for t in inputs)
    feed4 = {n: t.numpy() for n, t in zip(input_names, big)}
    out4 = sess.run(output_names, feed4)
    assert out4[0].shape == (4, cfg.num_joints, cfg.motor_cmd_per_joint), out4[0].shape
    print("动态 batch（batch=4）onnxruntime 推理 OK")

    os.remove(onnx_path)
    print("=" * 60)
    print("TCM-Motion ONNX 导出 E3 smoke 全部通过 ✓（NPU 部署路径打通）")
    print("（NPU SDK 加载执行 + 200Hz 实时环 + EtherCAT/CAN 总线 = 硬件/集成·后续）")
    print("=" * 60)
    return 0


if __name__ == "__main__":
    sys.exit(main())
