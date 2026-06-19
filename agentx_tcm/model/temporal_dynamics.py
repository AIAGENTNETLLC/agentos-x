import math
import torch
from torch import nn
import torch.nn.functional as F
from typing import Optional

from ..config import TemporalDynamicsConfig, TemporalDynamicsType


class LiquidTimeConstantCell(nn.Module):
    def __init__(self, input_dim: int, hidden_dim: int):
        super().__init__()
        self.hidden_dim = hidden_dim

        self.w_i = nn.Linear(input_dim + hidden_dim, hidden_dim)
        self.w_f = nn.Linear(input_dim + hidden_dim, hidden_dim)
        self.w_o = nn.Linear(input_dim + hidden_dim, hidden_dim)
        self.w_z = nn.Linear(input_dim + hidden_dim, hidden_dim)

        self.tau_i = nn.Linear(input_dim + hidden_dim, hidden_dim)
        self.tau_f = nn.Linear(input_dim + hidden_dim, hidden_dim)

        self.A_i = nn.Parameter(torch.randn(hidden_dim) * 0.01)
        self.A_f = nn.Parameter(torch.randn(hidden_dim) * 0.01)

    def forward(self, x: torch.Tensor, h: torch.Tensor, dt: torch.Tensor) -> torch.Tensor:
        combined = torch.cat([x, h], dim=-1)

        f_gate = torch.sigmoid(self.w_f(combined))
        i_gate = torch.sigmoid(self.w_i(combined))
        o_gate = torch.sigmoid(self.w_o(combined))
        z = torch.tanh(self.w_z(combined))

        tau_i = F.softplus(self.tau_i(combined))
        tau_f = F.softplus(self.tau_f(combined))

        decay_i = torch.exp(-dt.unsqueeze(-1) / tau_i)
        decay_f = torch.exp(-dt.unsqueeze(-1) / tau_f)

        h_new = (
            f_gate * h * (self.A_f * decay_f + 1.0 - decay_f)
            + i_gate * z * (self.A_i * decay_i + 1.0 - decay_i)
        )

        return o_gate * torch.tanh(h_new)


class ClosedFormContinuousCell(nn.Module):
    def __init__(self, input_dim: int, hidden_dim: int):
        super().__init__()
        self.hidden_dim = hidden_dim

        self.w_i = nn.Linear(input_dim + hidden_dim, hidden_dim)
        self.w_f = nn.Linear(input_dim + hidden_dim, hidden_dim)
        self.w_o = nn.Linear(input_dim + hidden_dim, hidden_dim)
        self.w_z = nn.Linear(input_dim + hidden_dim, hidden_dim)

        self.tau_i = nn.Linear(input_dim + hidden_dim, hidden_dim)
        self.tau_f = nn.Linear(input_dim + hidden_dim, hidden_dim)

        self.A_i = nn.Parameter(torch.randn(hidden_dim) * 0.01)
        self.A_f = nn.Parameter(torch.randn(hidden_dim) * 0.01)

    def forward(self, x: torch.Tensor, h: torch.Tensor, dt: torch.Tensor) -> torch.Tensor:
        combined = torch.cat([x, h], dim=-1)

        f_gate = torch.sigmoid(self.w_f(combined))
        i_gate = torch.sigmoid(self.w_i(combined))
        o_gate = torch.sigmoid(self.w_o(combined))
        z = torch.tanh(self.w_z(combined))

        tau_i = F.softplus(self.tau_i(combined)).clamp(min=1e-4)
        tau_f = F.softplus(self.tau_f(combined)).clamp(min=1e-4)

        dt_expanded = dt.unsqueeze(-1)

        exp_neg_dt_tau_i = torch.exp(-dt_expanded / tau_i)
        exp_neg_dt_tau_f = torch.exp(-dt_expanded / tau_f)

        h_i = i_gate * z * (self.A_i + (1.0 - self.A_i) * tau_i * (1.0 - exp_neg_dt_tau_i) / dt_expanded)
        h_f = f_gate * (self.A_f + (1.0 - self.A_f) * exp_neg_dt_tau_f)

        h_new = h_f * h + h_i
        return o_gate * torch.tanh(h_new)


class LiquidS4Layer(nn.Module):
    def __init__(self, input_dim: int, hidden_dim: int, state_dim: int = 64):
        super().__init__()
        self.hidden_dim = hidden_dim
        self.state_dim = state_dim

        self.input_proj = nn.Linear(input_dim, hidden_dim)
        self.A_log = nn.Parameter(torch.log(torch.randn(state_dim, state_dim) * 0.5 + 1.0))
        self.B = nn.Linear(input_dim, state_dim)
        self.C = nn.Linear(state_dim, hidden_dim)
        self.D = nn.Parameter(torch.ones(hidden_dim))
        self.dt_proj = nn.Linear(input_dim, 1)

        self.output_proj = nn.Linear(hidden_dim, hidden_dim)

    def forward(self, x: torch.Tensor, state: Optional[torch.Tensor] = None) -> tuple:
        batch_size, seq_len, _ = x.shape

        if state is None:
            state = torch.zeros(batch_size, self.state_dim, device=x.device)

        A = -torch.exp(self.A_log)
        dt = F.softplus(self.dt_proj(x)).clamp(min=1e-4)

        outputs = []
        for t in range(seq_len):
            dA = torch.diag_embed(dt[:, t].expand(self.state_dim))
            A_step = torch.matmul(A.unsqueeze(0), dA).exp()
            B_step = self.B(x[:, t]).unsqueeze(-1)
            state = torch.bmm(A_step, state.unsqueeze(-1)).squeeze(-1) + B_step.squeeze(-1) * dt[:, t].squeeze(-1).unsqueeze(-1)
            y = self.C(state) + self.D * x[:, t]
            outputs.append(y)

        output = torch.stack(outputs, dim=1)
        output = self.output_proj(output)
        return output, state


class TemporalDynamicsUnit(nn.Module):
    def __init__(self, config: TemporalDynamicsConfig, input_dim: int = 512):
        super().__init__()
        self.config = config
        self.dynamics_type = config.dynamics_type

        if config.dynamics_type == TemporalDynamicsType.LTC:
            self.cell = LiquidTimeConstantCell(input_dim, config.hidden_dim)
        elif config.dynamics_type == TemporalDynamicsType.CFC:
            self.cell = ClosedFormContinuousCell(input_dim, config.hidden_dim)
        elif config.dynamics_type == TemporalDynamicsType.LIQUID_S4:
            self.cell = LiquidS4Layer(input_dim, config.hidden_dim, config.ssm_state_dim)
        elif config.dynamics_type == TemporalDynamicsType.LSTM:
            self.cell = nn.LSTM(input_dim, config.hidden_dim, num_layers=config.num_ode_layers, batch_first=True)
        elif config.dynamics_type == TemporalDynamicsType.GRU:
            self.cell = nn.GRU(input_dim, config.hidden_dim, num_layers=config.num_ode_layers, batch_first=True)
        elif config.dynamics_type == TemporalDynamicsType.SSM:
            self.cell = LiquidS4Layer(input_dim, config.hidden_dim, config.ssm_state_dim)
        else:
            raise ValueError(f"Unknown dynamics type: {config.dynamics_type}")

        self.output_proj = nn.Linear(config.hidden_dim, input_dim)
        self.norm = nn.RMSNorm(input_dim)

    def forward(
        self,
        x: torch.Tensor,
        hidden_state: Optional[torch.Tensor] = None,
        dt: Optional[torch.Tensor] = None,
    ) -> dict:
        if self.config.dynamics_type in (TemporalDynamicsType.LTC, TemporalDynamicsType.CFC):
            if hidden_state is None:
                hidden_state = torch.zeros(x.shape[0], self.config.hidden_dim, device=x.device)
            if dt is None:
                dt = torch.ones(x.shape[0], device=x.device) * self.config.ode_solver_step

            if x.dim() == 3:
                outputs = []
                for t in range(x.shape[1]):
                    hidden_state = self.cell(x[:, t], hidden_state, dt)
                    outputs.append(hidden_state)
                output = torch.stack(outputs, dim=1)
            else:
                output = self.cell(x, hidden_state, dt)
                hidden_state = output

        elif self.config.dynamics_type == TemporalDynamicsType.LSTM:
            if hidden_state is None:
                h0 = torch.zeros(self.config.num_ode_layers, x.shape[0], self.config.hidden_dim, device=x.device)
                c0 = torch.zeros_like(h0)
                hidden_state = (h0, c0)
            output, hidden_state = self.cell(x, hidden_state)

        elif self.config.dynamics_type == TemporalDynamicsType.GRU:
            if hidden_state is None:
                hidden_state = torch.zeros(self.config.num_ode_layers, x.shape[0], self.config.hidden_dim, device=x.device)
            output, hidden_state = self.cell(x, hidden_state)

        elif self.config.dynamics_type in (TemporalDynamicsType.LIQUID_S4, TemporalDynamicsType.SSM):
            output, hidden_state = self.cell(x, hidden_state)

        else:
            raise ValueError(f"Unsupported dynamics type: {self.config.dynamics_type}")

        if isinstance(output, tuple):
            output = output[0] if len(output) > 0 else output

        # Collapse sequence dimension: take last step → (B, hidden_dim) → project → (B, event_dim)
        # When output is 3D (B, SEQ, hidden_dim), take the final time step as the summary.
        if output.dim() == 3:
            last_step = output[:, -1, :]   # (B, hidden_dim)
        else:
            last_step = output             # already (B, hidden_dim)

        projected = self.output_proj(last_step)  # (B, event_dim / input_dim)
        projected = self.norm(projected)

        return {
            "output": projected,
            "hidden_state": hidden_state,
        }
