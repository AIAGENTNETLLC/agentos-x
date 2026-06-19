# AgentX-OS 容器镜像（模型 B·AgentX 当 PID1/init）。
# 用预编译 agentx 二进制（宇 host cargo build --release 产出），不在 docker 内编整 workspace。
# 容器 entrypoint = agentx run-init → AgentX 作为容器 PID1 boot 起整机服务。
FROM debian:stable-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates procps \
    && rm -rf /var/lib/apt/lists/*
COPY agentx /usr/local/bin/agentx
COPY system.json /etc/agentx/system.json
# AgentX 当 PID1（容器 init）：boot 服务 + 监督自愈 + 收割孤儿 + SIGTERM 优雅停。
ENTRYPOINT ["/usr/local/bin/agentx", "run-init", "--manifest", "/etc/agentx/system.json"]
