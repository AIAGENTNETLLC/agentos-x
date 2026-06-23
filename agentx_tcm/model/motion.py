"""TCM-Motion 变体（边缘节点·机器人肢体控制）。

把认知域 TCM 的「事件→状态→动作」迁到运动控制域（定位文档 E0/E1）：
- ``SensorEventEncoder``：机器人传感事件（关节位/速/力矩 + IMU + 目标位姿 + 触觉）→ 运动状态嵌入。
- ``MotorActionSelector``：运动状态 → 连续电机指令（力矩/位置/速度）+ 阻抗参数（刚度/阻尼）+ 安全门。
- ``TCMMotion``：二者端到端（一拍闭环的神经部分：sensors → motion_state → motor_cmd）。

这是「实时控制核」的**神经部分**；时序动态（LTC ODE·与一阶机械系统同构）后续接 ``temporal_dynamics``（E1），
NPU 后端 / 200Hz 实时环 / 总线抽象是运行时（E3·真造）。本最小变体只 forward·shape 可单测·
**不需 MuJoCo / 真硬件**——MuJoCo 闭环与同构验证（需仿真/训练）是后续阻塞项，按计划跳过。

参数量目标：< 2.9M（INT8 量化后 ~2.9MB·适配 T527/RK3576 级 NPU·200Hz 推理 5-10ms）。
"""

from dataclasses import dataclass

import torch
from torch import nn

from .temporal_dynamics import LiquidTimeConstantCell


class _RMSNorm(nn.Module):
    """RMSNorm 原语实现（ONNX / NPU 可移植）。

    用 ``mul/mean/rsqrt/mul`` 原语，避开融合算子 ``aten::rms_norm``（ONNX opset 17 与多数 NPU
    工具链不支持）。数值等价 ``nn.RMSNorm``（elementwise_affine·weight 初值 1）。
    """

    def __init__(self, dim: int, eps: float = 1e-6):
        super().__init__()
        self.weight = nn.Parameter(torch.ones(dim))
        self.eps = eps

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        norm = x * torch.rsqrt(x.pow(2).mean(-1, keepdim=True) + self.eps)
        return norm * self.weight


@dataclass
class MotionConfig:
    """TCM-Motion 维度配置（一节点 = 一只手/脚·关节数可调）。"""

    # ── 传感输入 ──────────────────────────────────────────────
    num_joints: int = 6          # 关节自由度（一只手/脚）
    imu_dim: int = 9             # IMU：3 加速度 + 3 角速度 + 3 姿态
    tactile_dim: int = 8         # 触觉传感
    target_pose_dim: int = 7     # 目标位姿：3 位置 + 4 四元数
    # ── 隐层 ─────────────────────────────────────────────────
    hidden_dim: int = 256
    motion_state_dim: int = 256
    # ── 动作输出 ──────────────────────────────────────────────
    motor_cmd_per_joint: int = 3  # 每关节连续指令：力矩 + 位置 + 速度
    impedance_dim: int = 2        # 每关节阻抗：刚度 + 阻尼
    dropout: float = 0.0


class SensorEventEncoder(nn.Module):
    """机器人传感事件 → 运动状态嵌入。

    输入（每个 ``[batch, ...]``·可选项缺失用零兜底）：
      - ``joint_pos`` / ``joint_vel`` / ``joint_torque``：``[B, num_joints]``
      - ``target_pose``：``[B, target_pose_dim]``
      - ``imu``：``[B, imu_dim]``（可选）
      - ``tactile``：``[B, tactile_dim]``（可选）
    输出：``motion_state`` ``[B, motion_state_dim]``
    """

    def __init__(self, config: MotionConfig):
        super().__init__()
        self.config = config
        j = config.num_joints
        # 三路关节信号（位/速/力矩）拼接后一路投影。
        self.joint_proj = nn.Linear(j * 3, config.hidden_dim)
        self.imu_proj = nn.Linear(config.imu_dim, config.hidden_dim)
        self.target_proj = nn.Linear(config.target_pose_dim, config.hidden_dim)
        self.tactile_proj = nn.Linear(config.tactile_dim, config.hidden_dim)
        self.merge = nn.Sequential(
            nn.Linear(config.hidden_dim * 4, config.hidden_dim),
            nn.SiLU(),
            nn.Linear(config.hidden_dim, config.motion_state_dim),
        )
        self.norm = _RMSNorm(config.motion_state_dim)

    def forward(
        self,
        joint_pos: torch.Tensor,
        joint_vel: torch.Tensor,
        joint_torque: torch.Tensor,
        target_pose: torch.Tensor,
        imu: torch.Tensor = None,
        tactile: torch.Tensor = None,
    ) -> torch.Tensor:
        b = joint_pos.shape[0]
        dev = joint_pos.device
        joints = torch.cat([joint_pos, joint_vel, joint_torque], dim=-1)
        jh = self.joint_proj(joints)
        ih = (
            self.imu_proj(imu)
            if imu is not None
            else torch.zeros(b, self.config.hidden_dim, device=dev)
        )
        th = self.target_proj(target_pose)
        ch = (
            self.tactile_proj(tactile)
            if tactile is not None
            else torch.zeros(b, self.config.hidden_dim, device=dev)
        )
        merged = self.merge(torch.cat([jh, ih, th, ch], dim=-1))
        return self.norm(merged)


class MotorActionSelector(nn.Module):
    """运动状态 → 连续电机指令 + 阻抗 + 安全门。

    输出 dict：
      - ``motor_cmd``：``[B, num_joints, motor_cmd_per_joint]``·tanh 归一化 ``[-1, 1]``（力矩/位置/速度）
      - ``impedance``：``[B, num_joints, impedance_dim]``·softplus 保正（刚度/阻尼）
      - ``safety_stop``：``[B, 1]``·sigmoid ``[0, 1]``（> 阈值触发安全停）
    """

    def __init__(self, config: MotionConfig):
        super().__init__()
        self.config = config
        j = config.num_joints
        self.trunk = nn.Sequential(
            nn.Linear(config.motion_state_dim, config.hidden_dim),
            nn.SiLU(),
            nn.Linear(config.hidden_dim, config.hidden_dim),
            nn.SiLU(),
        )
        self.motor_head = nn.Linear(config.hidden_dim, j * config.motor_cmd_per_joint)
        self.impedance_head = nn.Linear(config.hidden_dim, j * config.impedance_dim)
        self.safety_head = nn.Linear(config.hidden_dim, 1)

    def forward(self, motion_state: torch.Tensor) -> dict:
        b = motion_state.shape[0]
        j = self.config.num_joints
        h = self.trunk(motion_state)
        motor = torch.tanh(self.motor_head(h)).view(b, j, self.config.motor_cmd_per_joint)
        impedance = nn.functional.softplus(self.impedance_head(h)).view(
            b, j, self.config.impedance_dim
        )
        safety = torch.sigmoid(self.safety_head(h))
        return {"motor_cmd": motor, "impedance": impedance, "safety_stop": safety}


class TCMMotion(nn.Module):
    """最小 TCM-Motion：SensorEventEncoder + MotorActionSelector 端到端（感知→动作）。

    一拍闭环的神经部分：sensors → motion_state → motor_cmd（+阻抗+安全）。
    时序动态（LTC ODE·与一阶机械系统同构）= 后续接 ``temporal_dynamics``（E1）；本最小变体先打通
    编码→选择 shape·验 forward 可跑可训（torch·无 MuJoCo / 硬件）。
    """

    def __init__(self, config: MotionConfig = None):
        super().__init__()
        self.config = config or MotionConfig()
        self.encoder = SensorEventEncoder(self.config)
        self.selector = MotorActionSelector(self.config)

    def forward(self, **sensors) -> dict:
        motion_state = self.encoder(**sensors)
        out = self.selector(motion_state)
        out["motion_state"] = motion_state
        return out

    def num_parameters(self) -> int:
        return sum(p.numel() for p in self.parameters())


class OnnxMotionWrapper(nn.Module):
    """ONNX 导出适配（E3 NPU 部署半边）：把 ``TCMMotion`` 的 dict/kwargs I/O 摊成纯 tensor I/O。

    ONNX 不支持 ``**kwargs`` / dict 返回·故包一层固定位置参数 + tuple 返回，便于
    ``torch.onnx.export``。导出后由 NPU runtime（T527/RK3576 SDK·CPU onnxruntime 作 fallback）
    加载执行。这是无状态单拍映射（sensors → 指令）；带 LTC 隐状态的 200Hz 实时路径见
    ``TCMMotionTemporal.forward_step``（h 作额外 I/O·NPU 侧外部保留 h）。
    """

    def __init__(self, model: "TCMMotion"):
        super().__init__()
        self.model = model

    def forward(self, joint_pos, joint_vel, joint_torque, target_pose, imu, tactile):
        out = self.model(
            joint_pos=joint_pos,
            joint_vel=joint_vel,
            joint_torque=joint_torque,
            target_pose=target_pose,
            imu=imu,
            tactile=tactile,
        )
        return out["motor_cmd"], out["impedance"], out["safety_stop"]


class TCMMotionTemporal(nn.Module):
    """E1 完整 TCM-Motion：encoder → **LTC ODE 时序递归** → selector。

    LTC（Liquid Time-Constant）隐状态 ``h`` 随控制步以连续时间常数演化——**与一阶机械系统的
    状态演化同构**（这是「LTC↔一阶机械系统同构」论点的工程载体：隐状态 = 系统状态·dt = 控制周期）。
    处理传感序列（控制环逐拍）：每拍 ``sensors → encode → LTC(dt) → selector → motor_cmd``，
    隐状态跨拍延续（有惯性/记忆·非无状态映射）。

    单步用 ``forward_step``（200Hz 实时环每拍调一次·保留 ``h``）；离线/训练用 ``forward`` 跑整段序列。
    时序行为 torch 可验（shape + 隐状态演化）·**MuJoCo 闭环与同构数值验证需仿真/训练·跳过**。
    """

    def __init__(self, config: MotionConfig = None):
        super().__init__()
        self.config = config or MotionConfig()
        self.encoder = SensorEventEncoder(self.config)
        self.ltc = LiquidTimeConstantCell(
            self.config.motion_state_dim, self.config.motion_state_dim
        )
        self.selector = MotorActionSelector(self.config)

    def init_hidden(self, batch: int, device=None) -> torch.Tensor:
        """初始隐状态（系统静止态·零）。"""
        return torch.zeros(batch, self.config.motion_state_dim, device=device)

    def forward_step(self, sensors: dict, h: torch.Tensor, dt: torch.Tensor):
        """一拍：sensors + 上一隐状态 → 电机指令 + 新隐状态。

        ``dt``：``[B]``·控制周期秒数（200Hz=0.005）。返回 ``(out_dict, h_new)``。
        """
        x = self.encoder(**sensors)
        h_new = self.ltc(x, h, dt)
        out = self.selector(h_new)
        out["hidden"] = h_new
        return out, h_new

    def forward(self, sensor_seq, dt: float = 0.005):
        """跑整段传感序列（``list[dict]``·逐拍）。返回 ``(outputs: list[dict], h_final)``。"""
        if not sensor_seq:
            return [], None
        ref = sensor_seq[0]["joint_pos"]
        batch, device = ref.shape[0], ref.device
        h = self.init_hidden(batch, device)
        dt_t = torch.full((batch,), float(dt), device=device)
        outputs = []
        for sensors in sensor_seq:
            out, h = self.forward_step(sensors, h, dt_t)
            outputs.append(out)
        return outputs, h

    def num_parameters(self) -> int:
        return sum(p.numel() for p in self.parameters())
