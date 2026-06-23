"""边缘节点软件验证套件 — 一条命令复现全部 E0/E1/E3 验证

把 TCM-Motion 边缘节点的软件验证脚本串成一个可复现入口（CI/交接友好）：
逐个跑、捕获 exit code、最后给汇总表。任一失败则整体非零退出。

覆盖（纯软件·MuJoCo/torch/onnxruntime·无硬件）：
  - verify_tcm_motion.py        : E0/E1 TCM-Motion forward/shape/train
  - verify_e0_mujoco_single_joint.py : E0 单关节闭环 + 行为克隆（同构真本事）
  - verify_e1_mujoco_hand.py    : E1 一只手 4 关节闭环 + DAgger（多关节协调）
  - export_tcm_motion_onnx.py   : E3 ONNX 导出 + INT8 量化 + 实时基准（NPU 部署路径）
  - verify_e1_ltc_closed_loop.py: E1 LTC 递归模型闭环探索（诚实发现·管线+可训练）

硬件半边（NPU SDK 执行 / 200Hz 硬实时 / EtherCAT·CAN 总线 / 真硅片·电机）= E3+/E4-E6·不在此。

用法：~/tcm-env/venv/bin/python <repo>/agentx_tcm/scripts/verify_edge_node_all.py
"""
import os
import subprocess
import sys

_THIS_DIR = os.path.dirname(os.path.abspath(__file__))

SUITE = [
    ("E0/E1 TCM-Motion 前向/shape/train", "verify_tcm_motion.py"),
    ("E0 单关节闭环+行为克隆(同构真本事)", "verify_e0_mujoco_single_joint.py"),
    ("E1 一只手4关节闭环+DAgger(协调控制)", "verify_e1_mujoco_hand.py"),
    ("E3 ONNX导出+INT8量化+实时基准(NPU)", "export_tcm_motion_onnx.py"),
    ("E1 LTC递归闭环探索(管线+可训练·诚实)", "verify_e1_ltc_closed_loop.py"),
]


def main() -> int:
    print("=" * 64)
    print("边缘节点软件验证套件（纯软件·MuJoCo/torch/onnxruntime·无硬件）")
    print("=" * 64)
    results = []
    for label, script in SUITE:
        path = os.path.join(_THIS_DIR, script)
        print(f"\n▶ 跑 {script} — {label}")
        rc = subprocess.run([sys.executable, path]).returncode
        results.append((label, script, rc))
        print(f"  → {'PASS' if rc == 0 else 'FAIL'}（exit {rc}）")

    print("\n" + "=" * 64)
    print("汇总：")
    n_pass = 0
    for label, script, rc in results:
        mark = "✓ PASS" if rc == 0 else "✗ FAIL"
        if rc == 0:
            n_pass += 1
        print(f"  {mark}  {script:<36} {label}")
    print(f"\n{n_pass}/{len(results)} 通过")
    print("=" * 64)
    return 0 if n_pass == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())
