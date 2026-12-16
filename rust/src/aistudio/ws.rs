use super::*;

// ---- Minimal Loopback RFC 6455 WebSocket Client (zero extra crates) ----

pub(super) fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < bytes.len() {
        let b0 = bytes[i];
        let b1 = if i + 1 < bytes.len() { bytes[i + 1] } else { 0 };
        let b2 = if i + 2 < bytes.len() { bytes[i + 2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < bytes.len() {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < bytes.len() {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

pub(super) fn encode_ws_client_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mask: [u8; 4] = rand::random();
    let len = payload.len();
    let mut frame = Vec::with_capacity(14 + len);
    frame.push(0x80 | (opcode & 0x0f));
    if len < 126 {
        frame.push(0x80 | (len as u8));
    } else if len <= 65535 {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (i, b) in payload.iter().enumerate() {
        frame.push(b ^ mask[i & 3]);
    }
    frame
}

pub(crate) struct WsWriter {
    tx: OwnedWriteHalf,
}

impl WsWriter {
    pub(crate) async fn send_text(&mut self, text: &str) -> Result<()> {
        let frame = encode_ws_client_frame(0x1, text.as_bytes());
        self.tx.write_all(&frame).await?;
        self.tx.flush().await?;
        Ok(())
    }

    pub(crate) async fn send_pong(&mut self, payload: &[u8]) -> Result<()> {
        let frame = encode_ws_client_frame(0xA, payload);
        self.tx.write_all(&frame).await?;
        self.tx.flush().await?;
        Ok(())
    }

    pub(crate) async fn send_close(&mut self) -> Result<()> {
        let frame = encode_ws_client_frame(0x8, &[]);
        let _ = self.tx.write_all(&frame).await;
        let _ = self.tx.flush().await;
        Ok(())
    }
}

pub(crate) struct WsReader {
    rx: OwnedReadHalf,
    buf: Vec<u8>,
    pos: usize,
    frag_buf: Vec<u8>,
    in_frag: bool,
}

pub(crate) enum WsEvent {
    Text(String),
    Ping(Vec<u8>),
    Closed,
}

impl WsReader {
    async fn read_exact_buffered(&mut self, n: usize) -> Result<Vec<u8>> {
        while self.buf.len().saturating_sub(self.pos) < n {
            if self.pos > 0 && self.pos == self.buf.len() {
                self.buf.clear();
                self.pos = 0;
            } else if self.pos >= 65_536 {
                self.buf.drain(..self.pos);
                self.pos = 0;
            }
            let mut tmp = vec![0u8; 32_768];
            let got = self.rx.read(&mut tmp).await?;
            if got == 0 {
                bail!("WebSocket EOF");
            }
            self.buf.extend_from_slice(&tmp[..got]);
        }
        let end = self.pos + n;
        let out = self.buf[self.pos..end].to_vec();
        self.pos = end;
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        }
        Ok(out)
    }

    async fn read_frame(&mut self) -> Result<(bool, u8, Vec<u8>)> {
        let h = self.read_exact_buffered(2).await?;
        let fin = (h[0] & 0x80) != 0;
        let opcode = h[0] & 0x0f;
        let masked = (h[1] & 0x80) != 0;
        let len_code = h[1] & 0x7f;
        let payload_len: usize = if len_code < 126 {
            len_code as usize
        } else if len_code == 126 {
            let b = self.read_exact_buffered(2).await?;
            u16::from_be_bytes([b[0], b[1]]) as usize
        } else {
            let b = self.read_exact_buffered(8).await?;
            let v = u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
            if v > 72 * 1024 * 1024 {
                bail!("WebSocket frame too large: {v}");
            }
            v as usize
        };
        let mask_key = if masked {
            let m = self.read_exact_buffered(4).await?;
            Some([m[0], m[1], m[2], m[3]])
        } else {
            None
        };
        let mut payload = self.read_exact_buffered(payload_len).await?;
        if let Some(m) = mask_key {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i & 3];
            }
        }
        Ok((fin, opcode, payload))
    }

    pub(crate) async fn next_event(&mut self) -> Result<WsEvent> {
        loop {
            let (fin, opcode, payload) = match self.read_frame().await {
                Ok(f) => f,
                Err(_) => {
                    self.frag_buf.clear();
                    self.in_frag = false;
                    return Ok(WsEvent::Closed);
                }
            };
            match opcode {
                0x8 => {
                    self.frag_buf.clear();
                    self.in_frag = false;
                    return Ok(WsEvent::Closed);
                }
                // RFC 6455 §5.4: control frames (Ping/Pong) may be injected in the middle of a fragmented message.
                0x9 => return Ok(WsEvent::Ping(payload)),
                0xA => continue,
                0x1 | 0x2 => {
                    if fin {
                        self.frag_buf.clear();
                        self.in_frag = false;
                        let s = String::from_utf8_lossy(&payload).into_owned();
                        return Ok(WsEvent::Text(s));
                    }
                    self.frag_buf.clear();
                    self.frag_buf.extend_from_slice(&payload);
                    self.in_frag = true;
                }
                0x0 => {
                    if self.in_frag {
                        if self.frag_buf.len().saturating_add(payload.len()) > 72 * 1024 * 1024 {
                            self.frag_buf.clear();
                            self.in_frag = false;
                            return Ok(WsEvent::Closed);
                        }
                        self.frag_buf.extend_from_slice(&payload);
                        if fin {
                            let bytes = std::mem::take(&mut self.frag_buf);
                            self.in_frag = false;
                            let s = String::from_utf8_lossy(&bytes).into_owned();
                            return Ok(WsEvent::Text(s));
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

pub(crate) async fn connect_loopback_ws(port: u16, ws_path: &str) -> Result<(WsReader, WsWriter)> {
    let addr = format!("{LOOPBACK_HOST}:{port}");
    let mut stream = tokio::time::timeout(Duration::from_secs(4), TcpStream::connect(&addr))
        .await
        .with_context(|| format!("Timeout connecting to CDP at {addr}"))??;
    let _ = stream.set_nodelay(true);

    let key_bytes: [u8; 16] = rand::random();
    let ws_key = base64_encode(&key_bytes);
    let clean_path = if ws_path.starts_with('/') {
        ws_path.to_string()
    } else {
        format!("/{ws_path}")
    };
    let req = format!(
        "GET {clean_path} HTTP/1.1\r\nHost: {LOOPBACK_HOST}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;

    let mut header_buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let header_end = loop {
        let n = tokio::time::timeout(Duration::from_secs(25), stream.read(&mut tmp))
            .await
            .context("Timeout waiting for CDP WebSocket handshake (if your browser displayed a remote-debugging approval dialog, click Allow and retry)")??;
        if n == 0 {
            bail!("CDP closed connection during WebSocket handshake");
        }
        header_buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = header_buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if header_buf.len() > 16384 {
            bail!("CDP WebSocket handshake header too large");
        }
    };
    let head_str = String::from_utf8_lossy(&header_buf[..header_end]);
    let status_line = head_str.lines().next().unwrap_or("");
    if !status_line.contains(" 101 ") {
        bail!("CDP WebSocket handshake rejected: {status_line}");
    }
    let leftover = header_buf[header_end..].to_vec();
    let (rx, tx) = stream.into_split();
    Ok((
        WsReader {
            rx,
            buf: leftover,
            pos: 0,
            frag_buf: Vec::new(),
            in_frag: false,
        },
        WsWriter { tx },
    ))
}
