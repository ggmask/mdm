use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use mdm_database::credentials::unprotect_secret;
use mdm_models::{DownloadState, DownloadTask, EngineMetadata, ErrorCategory, StructuredError};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::security::{is_non_public_ip, redact_url_for_logs, validate_url};
use crate::throttle::BandwidthLimiter;
use crate::traits::{EngineUpdate, EngineUpdateTx};

const IO_TIMEOUT: Duration = Duration::from_secs(30);

struct FtpReply {
    code: u16,
    message: String,
}

/// Pure-Rust async RFC 959 FTP client (`PASV` / `EPSV`, `SIZE`, `MDTM`, `REST`, `RETR`)
/// with SSRF target validation and resume support.
#[allow(clippy::too_many_arguments)]
pub async fn execute_ftp_download(
    task: DownloadTask,
    tx: EngineUpdateTx,
    cancel: CancellationToken,
    allow_local_targets: bool,
    global_limiter: BandwidthLimiter,
    task_limiter: BandwidthLimiter,
    mark_of_the_web: bool,
    use_server_timestamp: bool,
) -> Result<(), StructuredError> {
    let (url, _) = validate_url(&task.url, true, allow_local_targets)?;
    if url.scheme() != "ftp" {
        return Err(StructuredError::invalid_url(format!(
            "Unsupported FTP scheme '{}'.",
            url.scheme()
        )));
    }
    let host = url
        .host_str()
        .ok_or_else(|| StructuredError::invalid_url("FTP URL missing host."))?
        .trim_matches(|c| c == '[' || c == ']')
        .to_string();
    let port = url.port().unwrap_or(21);
    let remote_path = percent_decode_path(url.path());
    if remote_path.is_empty() || remote_path.ends_with('/') {
        return Err(StructuredError::invalid_url(
            "FTP URL does not name a downloadable file.",
        ));
    }
    if [&remote_path, &host]
        .iter()
        .any(|s| s.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')))
    {
        return Err(StructuredError::security_violation(
            "Control characters in FTP URL blocked.",
        ));
    }

    let (username, password) = extract_ftp_credentials(&url, &task.metadata)?;
    if username.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0'))
        || password.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0'))
    {
        return Err(StructuredError::security_violation(
            "Control characters in FTP credentials blocked.",
        ));
    }

    let _ = tx.send(EngineUpdate::StateChanged {
        task_id: task.id.clone(),
        state: DownloadState::Preparing,
    });
    let _ = tx.send(EngineUpdate::LogEvent {
        task_id: task.id.clone(),
        event_type: "ftp".into(),
        message: format!(
            "Connecting to FTP {}:{port}",
            redact_url_for_logs(&task.url)
        ),
    });

    // Resolve and SSRF-validate remote address.
    let ctrl_addr = resolve_safe_addr(&host, port, allow_local_targets).await?;
    let stream = tokio::time::timeout(IO_TIMEOUT, TcpStream::connect(ctrl_addr))
        .await
        .map_err(|_| ftp_net_err("FTP connection timed out."))?
        .map_err(|e| ftp_net_err(format!("FTP connect failed: {e}")))?;

    let (rd, mut wr) = stream.into_split();
    let mut reader = BufReader::new(rd);

    let greet = read_reply(&mut reader).await?;
    if !(200..300).contains(&greet.code) {
        return Err(ftp_net_err(format!(
            "FTP greeting rejected ({}): {}",
            greet.code, greet.message
        )));
    }

    // Login
    send_cmd(&mut wr, &format!("USER {username}")).await?;
    let user_r = read_reply(&mut reader).await?;
    if user_r.code == 331 {
        send_cmd(&mut wr, &format!("PASS {password}")).await?;
        let pass_r = read_reply(&mut reader).await?;
        if !(200..300).contains(&pass_r.code) {
            return Err(StructuredError::new(
                ErrorCategory::AuthenticationFailure,
                "FTP authentication failed.",
                format!("PASS returned {}: {}", pass_r.code, pass_r.message),
                "Verify the FTP username and password.",
                false,
            ));
        }
    } else if !(200..300).contains(&user_r.code) {
        return Err(StructuredError::new(
            ErrorCategory::AuthenticationFailure,
            "FTP login rejected.",
            format!("USER returned {}: {}", user_r.code, user_r.message),
            "Check FTP username/credentials.",
            false,
        ));
    }

    // Binary transfer mode
    send_cmd(&mut wr, "TYPE I").await?;
    let _ = read_reply(&mut reader).await?;

    // Optional SIZE query
    send_cmd(&mut wr, &format!("SIZE {remote_path}")).await?;
    let size_r = read_reply(&mut reader).await?;
    let total_size = if size_r.code == 213 {
        size_r.message.trim().parse::<u64>().ok()
    } else {
        None
    };

    // Optional MDTM timestamp query
    send_cmd(&mut wr, &format!("MDTM {remote_path}")).await?;
    let mdtm_r = read_reply(&mut reader).await?;
    let mdtm_raw = if mdtm_r.code == 213 {
        Some(mdtm_r.message.trim().to_string())
    } else {
        None
    };

    // Determine partial resume offset
    let partial_path = task.partial_path();
    if let Some(parent) = task.file_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let existing_len = std::fs::metadata(&partial_path)
        .map(|m| m.len())
        .unwrap_or(0);
    let mut resume_from = if existing_len > 0 && total_size.is_some_and(|t| existing_len < t) {
        existing_len
    } else {
        0
    };

    // Open passive data channel (prefer EPSV for IPv4/IPv6 compatibility, fall back to PASV).
    let data_addr = open_passive_addr(&mut reader, &mut wr, ctrl_addr, allow_local_targets).await?;
    let mut data_stream = tokio::time::timeout(IO_TIMEOUT, TcpStream::connect(data_addr))
        .await
        .map_err(|_| ftp_net_err("FTP data connection timed out."))?
        .map_err(|e| ftp_net_err(format!("FTP data connect failed: {e}")))?;

    if resume_from > 0 {
        send_cmd(&mut wr, &format!("REST {resume_from}")).await?;
        let rest_r = read_reply(&mut reader).await?;
        if rest_r.code != 350 {
            resume_from = 0;
        }
    }

    send_cmd(&mut wr, &format!("RETR {remote_path}")).await?;
    let retr_r = read_reply(&mut reader).await?;
    if retr_r.code != 125 && retr_r.code != 150 {
        return Err(ftp_net_err(format!(
            "FTP RETR rejected ({}): {}",
            retr_r.code, retr_r.message
        )));
    }

    let mut file: File = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(resume_from == 0)
        .open(&partial_path)
        .map_err(|e| {
            StructuredError::new(
                ErrorCategory::Internal,
                "Failed to open FTP partial output file.",
                e.to_string(),
                "Check disk space and folder permissions.",
                false,
            )
        })?;
    if resume_from > 0 {
        let _ = file.seek(SeekFrom::Start(resume_from));
    }

    let _ = tx.send(EngineUpdate::StateChanged {
        task_id: task.id.clone(),
        state: DownloadState::Downloading,
    });

    let mut downloaded = resume_from;
    let mut buf = vec![0_u8; 64 * 1024];
    let started = Instant::now();
    let mut last_tick = Instant::now();
    let mut last_bytes = downloaded;

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = file.flush();
                let _ = send_cmd(&mut wr, "QUIT").await;
                return Ok(());
            }
            read_res = tokio::time::timeout(IO_TIMEOUT, data_stream.read(&mut buf)) => {
                let n = read_res
                    .map_err(|_| ftp_net_err("FTP data stream timed out."))?
                    .map_err(|e| ftp_net_err(format!("FTP read error: {e}")))?;
                if n == 0 {
                    break;
                }
                global_limiter.acquire(n).await;
                task_limiter.acquire(n).await;
                file.write_all(&buf[..n]).map_err(|e| {
                    StructuredError::new(
                        ErrorCategory::Internal,
                        "Failed writing FTP data to disk.",
                        e.to_string(),
                        "Check available disk space.",
                        false,
                    )
                })?;
                downloaded = downloaded.saturating_add(n as u64);

                let now = Instant::now();
                if now.duration_since(last_tick) >= Duration::from_millis(250) {
                    let dt = now.duration_since(last_tick).as_secs_f64().max(0.001);
                    let speed = ((downloaded.saturating_sub(last_bytes)) as f64 / dt) as u64;
                    let eta = total_size
                        .filter(|&t| t > downloaded && speed > 0)
                        .map(|t| (t - downloaded) / speed);
                    let _ = tx.send(EngineUpdate::Progress {
                        task_id: task.id.clone(),
                        downloaded_size: downloaded,
                        total_size,
                        speed_bps: speed,
                        upload_speed_bps: 0,
                        uploaded_size: 0,
                        eta_seconds: eta,
                        connections: 1,
                    });
                    last_tick = now;
                    last_bytes = downloaded;
                }
            }
        }
    }

    file.flush().map_err(|e| {
        StructuredError::new(
            ErrorCategory::Internal,
            "Failed flushing FTP file.",
            e.to_string(),
            "Verify disk health.",
            false,
        )
    })?;
    drop(file);
    drop(data_stream);

    let _ = read_reply(&mut reader).await;
    let _ = send_cmd(&mut wr, "QUIT").await;

    if let Some(expected) = total_size
        && downloaded != expected
    {
        return Err(ftp_net_err(format!(
            "FTP transfer incomplete: got {downloaded} of {expected} bytes."
        )));
    }

    if partial_path != task.file_path {
        std::fs::rename(&partial_path, &task.file_path).map_err(|e| {
            StructuredError::new(
                ErrorCategory::Internal,
                "Failed finalizing FTP download file.",
                e.to_string(),
                "Ensure destination file is not locked.",
                false,
            )
        })?;
    }

    if mark_of_the_web {
        crate::postprocess::write_mark_of_the_web(&task.file_path, &task.url, None);
    }
    if use_server_timestamp
        && let Some(ref mdtm) = mdtm_raw
        && let Some(rfc2822) = mdtm_to_rfc2822(mdtm)
    {
        crate::postprocess::apply_server_timestamp(&task.file_path, &rfc2822);
    }

    let _elapsed = started.elapsed().as_secs_f64().max(0.001);
    let _ = tx.send(EngineUpdate::Completed {
        task_id: task.id,
        final_path: task.file_path,
        total_size: downloaded,
        checksum_verified: None,
    });
    Ok(())
}

async fn resolve_safe_addr(
    host: &str,
    port: u16,
    allow_local: bool,
) -> Result<SocketAddr, StructuredError> {
    let addrs = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| ftp_net_err(format!("DNS resolution failed for '{host}': {e}")))?;
    let mut selected = None;
    for addr in addrs {
        if !allow_local && is_non_public_ip(addr.ip()) {
            return Err(StructuredError::security_violation(format!(
                "FTP host '{host}' resolved to blocked non-public IP '{}'.",
                addr.ip()
            )));
        }
        if selected.is_none() {
            selected = Some(addr);
        }
    }
    selected.ok_or_else(|| ftp_net_err(format!("No IP addresses resolved for '{host}'.")))
}

async fn open_passive_addr<R: tokio::io::AsyncBufRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    reader: &mut R,
    wr: &mut W,
    ctrl_addr: SocketAddr,
    allow_local: bool,
) -> Result<SocketAddr, StructuredError> {
    // Try EPSV first.
    send_cmd(wr, "EPSV").await?;
    let epsv_r = read_reply(reader).await?;
    if epsv_r.code == 229
        && let Some(port) = parse_epsv_port(&epsv_r.message)
    {
        return Ok(SocketAddr::new(ctrl_addr.ip(), port));
    }

    // Fallback to IPv4 PASV.
    send_cmd(wr, "PASV").await?;
    let pasv_r = read_reply(reader).await?;
    if pasv_r.code != 227 {
        return Err(ftp_net_err(format!(
            "FTP passive mode failed ({}): {}",
            pasv_r.code, pasv_r.message
        )));
    }
    let addr = parse_pasv_addr(&pasv_r.message)
        .ok_or_else(|| ftp_net_err(format!("Unparseable PASV reply: {}", pasv_r.message)))?;
    if !allow_local && is_non_public_ip(addr.ip()) {
        return Err(StructuredError::security_violation(format!(
            "FTP PASV returned blocked non-public IP '{}'.",
            addr.ip()
        )));
    }
    Ok(addr)
}

async fn send_cmd<W: tokio::io::AsyncWrite + Unpin>(
    wr: &mut W,
    cmd: &str,
) -> Result<(), StructuredError> {
    let mut line = String::with_capacity(cmd.len() + 2);
    line.push_str(cmd);
    line.push_str("\r\n");
    tokio::time::timeout(IO_TIMEOUT, wr.write_all(line.as_bytes()))
        .await
        .map_err(|_| ftp_net_err("FTP command write timed out."))?
        .map_err(|e| ftp_net_err(format!("FTP command write error: {e}")))
}

async fn read_reply<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<FtpReply, StructuredError> {
    let mut line = String::new();
    let n = tokio::time::timeout(IO_TIMEOUT, reader.read_line(&mut line))
        .await
        .map_err(|_| ftp_net_err("FTP reply timed out."))?
        .map_err(|e| ftp_net_err(format!("FTP reply read error: {e}")))?;
    if n == 0 || line.len() < 3 {
        return Err(ftp_net_err(
            "FTP server closed control connection unexpectedly.",
        ));
    }
    let code: u16 = line[..3]
        .parse()
        .map_err(|_| ftp_net_err(format!("Malformed FTP reply: {}", line.trim())))?;
    let mut message = line.get(4..).unwrap_or("").trim().to_string();

    // Multi-line reply (`123-...`) ends on `123 `.
    if line.as_bytes().get(3) == Some(&b'-') {
        let prefix = format!("{code} ");
        loop {
            line.clear();
            let k = tokio::time::timeout(IO_TIMEOUT, reader.read_line(&mut line))
                .await
                .map_err(|_| ftp_net_err("FTP multi-line reply timed out."))?
                .map_err(|e| ftp_net_err(format!("FTP multi-line read error: {e}")))?;
            if k == 0 {
                break;
            }
            if line.starts_with(&prefix) {
                message = line.get(4..).unwrap_or("").trim().to_string();
                break;
            }
        }
    }

    Ok(FtpReply { code, message })
}

fn parse_epsv_port(msg: &str) -> Option<u16> {
    let start = msg.find('(')?;
    let end = msg[start + 1..].find(')')?;
    let inner = &msg[start + 1..start + 1 + end];
    let mut parts = inner.split('|');
    let _empty = parts.next()?;
    let _proto = parts.next()?;
    let _addr = parts.next()?;
    parts.next()?.parse::<u16>().ok()
}

fn parse_pasv_addr(msg: &str) -> Option<SocketAddr> {
    let start = msg.find('(')?;
    let end = msg[start + 1..].find(')')?;
    let nums: Vec<u8> = msg[start + 1..start + 1 + end]
        .split(',')
        .filter_map(|s| s.trim().parse::<u8>().ok())
        .collect();
    if nums.len() != 6 {
        return None;
    }
    let ip = std::net::Ipv4Addr::new(nums[0], nums[1], nums[2], nums[3]);
    let port = (u16::from(nums[4]) << 8) | u16::from(nums[5]);
    Some(SocketAddr::new(std::net::IpAddr::V4(ip), port))
}

fn extract_ftp_credentials(
    url: &Url,
    meta: &EngineMetadata,
) -> Result<(String, String), StructuredError> {
    if !url.username().is_empty() {
        return Ok((
            percent_decode_path(url.username()),
            url.password().map(percent_decode_path).unwrap_or_default(),
        ));
    }
    if let EngineMetadata::Http(h) = meta
        && let Some(ref user) = h.auth_username
        && !user.trim().is_empty()
    {
        let pass = match h.auth_password_protected.as_deref() {
            Some(enc) if !enc.trim().is_empty() => unprotect_secret(enc).map_err(|e| {
                StructuredError::new(
                    ErrorCategory::AuthenticationFailure,
                    "Failed to decrypt stored FTP password.",
                    e.to_string(),
                    "Re-enter credentials for this download.",
                    false,
                )
            })?,
            _ => String::new(),
        };
        return Ok((user.trim().to_string(), pass));
    }
    Ok(("anonymous".to_string(), "anonymous@".to_string()))
}

fn percent_decode_path(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_s) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_s, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn mdtm_to_rfc2822(mdtm: &str) -> Option<String> {
    let clean = mdtm.trim();
    if clean.len() < 14 {
        return None;
    }
    let dt = chrono::NaiveDateTime::parse_from_str(&clean[..14], "%Y%m%d%H%M%S").ok()?;
    Some(dt.and_utc().to_rfc2822())
}

fn ftp_net_err(msg: impl Into<String>) -> StructuredError {
    let s = msg.into();
    StructuredError::new(
        ErrorCategory::NetworkUnavailable,
        s.clone(),
        s,
        "Check FTP server availability and retry.",
        true,
    )
}

#[allow(dead_code)]
fn _ignore_io_err(_: io::Error) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_epsv_and_pasv() {
        assert_eq!(
            parse_epsv_port("Entering Extended Passive Mode (|||6446|)"),
            Some(6446)
        );
        assert_eq!(
            parse_pasv_addr("Entering Passive Mode (192,168,1,10,195,149)."),
            Some("192.168.1.10:50069".parse().unwrap())
        );
    }

    #[test]
    fn parses_mdtm() {
        assert!(mdtm_to_rfc2822("20261228103000").is_some());
        assert!(mdtm_to_rfc2822("bad").is_none());
    }
}
