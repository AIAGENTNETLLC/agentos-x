//! Minimal CoAP client (UDP) using coap-lite message codec.

use crate::error::{EdgeError, Result};
use crate::profiles::DeviceProfile;
use coap_lite::{CoapRequest, Packet, RequestType};
use serde_json::Value;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::time::timeout;

fn endpoint(host: &str, port: u16) -> Result<SocketAddr> {
    format!("{host}:{port}")
        .parse()
        .map_err(|e| EdgeError::Config(format!("coap endpoint: {e}")))
}

async fn exchange(
    host: &str,
    port: u16,
    path: &str,
    method: RequestType,
    payload: Option<&[u8]>,
    timeout_ms: u64,
) -> Result<Vec<u8>> {
    let addr = endpoint(host, port)?;
    let sock = UdpSocket::bind("0.0.0.0:0")
        .await
        .map_err(|e| EdgeError::Transport(format!("udp bind: {e}")))?;
    sock.connect(addr)
        .await
        .map_err(|e| EdgeError::Transport(format!("udp connect {addr}: {e}")))?;

    let mut request: CoapRequest<SocketAddr> = CoapRequest::new();
    request.set_method(method);
    request.set_path(path);
    if let Some(p) = payload {
        request.message.payload = p.to_vec();
    }
    // Confirmable GET/PUT
    request.message.header.set_type(coap_lite::MessageType::Confirmable);
    let bytes = request
        .message
        .to_bytes()
        .map_err(|e| EdgeError::Transport(format!("coap encode: {e}")))?;

    let fut = async {
        sock.send(&bytes)
            .await
            .map_err(|e| EdgeError::Transport(format!("coap send: {e}")))?;
        let mut buf = vec![0u8; 2048];
        let n = sock
            .recv(&mut buf)
            .await
            .map_err(|e| EdgeError::Transport(format!("coap recv: {e}")))?;
        let packet = Packet::from_bytes(&buf[..n])
            .map_err(|e| EdgeError::Transport(format!("coap decode: {e}")))?;
        Ok(packet.payload)
    };
    timeout(Duration::from_millis(timeout_ms), fut)
        .await
        .map_err(|_| EdgeError::Timeout(format!("coap {path}")))?
}

pub async fn coap_get_tag(
    host: &str,
    port: u16,
    profile: &DeviceProfile,
    tag_id: &str,
    timeout_ms: u64,
) -> Result<Value> {
    let path = profile.coap_tag_path(tag_id);
    let payload = exchange(host, port, &path, RequestType::Get, None, timeout_ms).await?;
    if payload.is_empty() {
        return Err(EdgeError::NotFound(format!("coap empty for {tag_id}")));
    }
    Ok(serde_json::from_slice(&payload).unwrap_or_else(|_| {
        Value::String(String::from_utf8_lossy(&payload).into_owned())
    }))
}

pub async fn coap_put_tag(
    host: &str,
    port: u16,
    profile: &DeviceProfile,
    tag_id: &str,
    value: &Value,
    timeout_ms: u64,
) -> Result<()> {
    let path = profile.coap_tag_path(tag_id);
    let body = serde_json::to_vec(value).map_err(|e| EdgeError::Transport(e.to_string()))?;
    let _ = exchange(
        host,
        port,
        &path,
        RequestType::Put,
        Some(&body),
        timeout_ms,
    )
    .await?;
    Ok(())
}

pub async fn coap_probe(
    host: &str,
    port: u16,
    profile: &DeviceProfile,
    timeout_ms: u64,
) -> Result<Value> {
    let path = format!("{}/.well-known/core", profile.coap.path_prefix.trim_end_matches('/'));
    match exchange(host, port, &path, RequestType::Get, None, timeout_ms).await {
        Ok(payload) => Ok(serde_json::json!({
            "coap_ok": true,
            "host": host,
            "port": port,
            "core": String::from_utf8_lossy(&payload),
            "tag_paths": profile.tags.iter().map(|t| profile.coap_tag_path(&t.id)).collect::<Vec<_>>(),
        })),
        Err(e) => {
            // Endpoint may not implement core; still report configured paths
            Ok(serde_json::json!({
                "coap_ok": false,
                "probe_error": e.to_string(),
                "host": host,
                "port": port,
                "tag_paths": profile.tags.iter().map(|t| profile.coap_tag_path(&t.id)).collect::<Vec<_>>(),
            }))
        }
    }
}
