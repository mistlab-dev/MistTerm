//! SSH 管理器 - 管理多个 SSH 会话
#![allow(dead_code)]

use super::client::{SshClient, SshConfig};
use super::SessionBlockingGuard;
use crate::ssh::lrzsz::UploadPtyBypass;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::mpsc::{self, sync_channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

/// UI 唤醒：SSH 线程收到输出后主动请求重绘，不再依赖光标闪烁定时器。
static REPAINT_CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();
static PROBE_EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
/// 最早一条尚未被 UI 取走的输出到达时刻（微秒+1，相对 PROBE_EPOCH）；0 = 无积压。
static OLDEST_PENDING_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// UI 每帧调用一次即可（只有第一次生效）。
pub fn set_repaint_context(ctx: &egui::Context) {
    if REPAINT_CTX.get().is_none() {
        let _ = REPAINT_CTX.set(ctx.clone());
        log::info!(
            target: crate::diag_walkthrough::TARGET,
            "set_repaint_context: first set (SSH pump can request_repaint now)"
        );
    }
}

pub fn has_repaint_context() -> bool {
    REPAINT_CTX.get().is_some()
}

pub fn probe_now_us() -> u64 {
    PROBE_EPOCH.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64 + 1
}

/// UI 取走消息时调用：返回最早积压输出的到达时刻并清零。
pub fn take_oldest_pending_us() -> Option<u64> {
    match OLDEST_PENDING_US.swap(0, Ordering::AcqRel) {
        0 => None,
        v => Some(v),
    }
}

/// 只记字节数与时间，绝不记录内容。
fn notify_ui(session_id: SshSessionId, kind: &str, bytes: usize) {
    let now = probe_now_us();
    if kind == "output" {
        let _ = OLDEST_PENDING_US.compare_exchange(0, now, Ordering::AcqRel, Ordering::Relaxed);
    }
    log::debug!(target: "repaint_lag", "ssh {} queued session={} bytes={} t_us={}", kind, session_id, bytes, now);
    let ctx_set = REPAINT_CTX.get().is_some();
    let request_repaint = if let Some(ctx) = REPAINT_CTX.get() {
        ctx.request_repaint();
        log::trace!(target: "repaint_lag", "repaint requested session={}", session_id);
        true
    } else {
        log::debug!(target: "repaint_lag", "repaint ctx not set yet session={}", session_id);
        false
    };
    // Small / non-output events always; large mid-transfer chunks are rate-limited.
    if kind != "output" || bytes <= 64 || crate::diag_walkthrough::should_log_ssh_output() {
        log::info!(
            target: crate::diag_walkthrough::TARGET,
            "ssh pump notify session={session_id} kind={kind} bytes={bytes} request_repaint={request_repaint} ctx_set={ctx_set}"
        );
    }
}
use std::time::{Duration, Instant};
use ssh2::Channel;

/// SSH 会话 ID
pub type SshSessionId = usize;

/// Shell 泵命令（经 `std::sync::mpsc::sync_channel` 入队，**专用 OS 线程**顺序执行 PTY I/O）
///
/// 说明：`ExecRemote` 必须在泵线程执行，与 PTY `Channel` **互斥**使用同一底层 `Session`，
/// 不得在其他 OS 线程并发 `exec_remote`（否则易出现 PTY「假死」、终端无法交互）。
pub enum ShellPumpCommand {
    /// 用户键盘 → PTY（带序号与入队时间，便于排查「输入晚半拍才回显」）
    PtyInput {
        seq: u64,
        enqueued_at: std::time::Instant,
        data: Vec<u8>,
    },
    /// 本机 ZMODEM 上传（sz→rz）二进制帧 → 同一 PTY
    ZmodemWrite(Vec<u8>),
    ExecRemote {
        cmd: String,
        reply: mpsc::Sender<Result<String, String>>,
        /// 可选短超时（毫秒）。`None` = 用泵默认 `PUMP_EXEC_TIMEOUT_MS`（15s）。
        /// 交互刷新类查询传短值，避免慢 exec 长时间占用泵线程、冻结 PTY 读写。
        timeout_ms: Option<u32>,
    },
    /// 在 shell 泵线程内独占执行的 Session 任务（SFTP 等）。
    ///
    /// shell 泵处理本命令时已 `drop(ch)` 释放 PTY channel 锁，并暂停 PTY 读循环，
    /// 闭包在该期间独占 Session：可放心 `set_blocking(true)`，期间 libssh2 的
    /// 内部 mutex 不会与 PTY 读争抢，避免 `Timeout waiting for status message`。
    /// 闭包负责自己的失败回执（通过捕获的 `mpsc::Sender`）。
    SessionJob(Box<dyn FnOnce(&::ssh2::Session) + Send>),
}

impl ShellPumpCommand {
    /// 只返回变体名（用于日志，避免泄露输入内容 / ZMODEM 字节 / 命令串）。
    pub(crate) fn variant_name(cmd: &ShellPumpCommand) -> &'static str {
        match cmd {
            ShellPumpCommand::PtyInput { .. } => "PtyInput",
            ShellPumpCommand::ZmodemWrite(_) => "ZmodemWrite",
            ShellPumpCommand::ExecRemote { .. } => "ExecRemote",
            ShellPumpCommand::SessionJob(_) => "SessionJob",
        }
    }
}

impl std::fmt::Debug for ShellPumpCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShellPumpCommand::PtyInput { seq, data, .. } => f
                .debug_struct("ShellPumpCommand::PtyInput")
                .field("seq", seq)
                .field("n", &data.len())
                .finish(),
            ShellPumpCommand::ZmodemWrite(v) => {
                f.debug_tuple("ShellPumpCommand::ZmodemWrite").field(v).finish()
            }
            ShellPumpCommand::ExecRemote { cmd, .. } => {
                f.debug_struct("ShellPumpCommand::ExecRemote").field("cmd", cmd).finish()
            }
            ShellPumpCommand::SessionJob(_) => {
                f.debug_struct("ShellPumpCommand::SessionJob").finish_non_exhaustive()
            }
        }
    }
}

fn pty_input_kind(data: &[u8]) -> &'static str {
    match data {
        [b'\t'] => "tab",
        [b'\r'] | [b'\n'] | [b'\r', b'\n'] => "enter",
        [0x03] => "ctrl_c",
        [0x04] => "ctrl_d",
        [0x7f] | [0x08] => "bs",
        [b] if b.is_ascii_graphic() || *b == b' ' => "key",
        _ => "bytes",
    }
}

static PTY_INPUT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// 有界同步队列发送端（与 [`SHELL_PUMP_QUEUE_CAP`] 一致；任意线程 `send` 阻塞直至泵取走）
pub type ShellPumpTx = std::sync::mpsc::SyncSender<ShellPumpCommand>;

/// shell 泵命令队列容量（条）
const SHELL_PUMP_QUEUE_CAP: usize = 512;

/// 泵 poll.wait 的最长等待：到点 tick keepalive 兜底。
/// socket 数据到达 / 命令入队都会提前唤醒，此值只影响 keepalive 精度。
const PUMP_POLL_KEEPALIVE_MS: u64 = 10_000;

/// `polling::Poller` 里 SSH socket fd 的 key。
const PUMP_POLL_SOCKET_KEY: usize = 0;

/// shell 泵注册到 `polling` 的 SSH socket 句柄类型：`ssh2` 与 `polling` 在
/// Unix 用 `RawFd`、Windows 用 `RawSocket`。rearm 借用必须与之同型。
#[cfg(unix)]
type PumpSocket = std::os::fd::RawFd;
#[cfg(windows)]
type PumpSocket = std::os::windows::io::RawSocket;

const RESIZE_QUEUE_CAP: usize = 16;
/// 泵线程上一次 `exec_remote` 单次阻塞调用最长等待（毫秒）。
const PUMP_EXEC_TIMEOUT_MS: u32 = 15_000;

/// SSH 消息类型
#[derive(Debug, Clone)]
pub enum SshMessage {
    /// 终端输出数据
    Output {
        session_id: SshSessionId,
        data: Vec<u8>,
    },
    /// 连接成功
    Connected {
        session_id: SshSessionId,
    },
    /// 连接错误
    Error {
        session_id: SshSessionId,
        error: String,
    },
    /// 断开连接
    Disconnected {
        session_id: SshSessionId,
    },
    /// 用户在终端回车提交的一条命令
    UserCommand {
        session_id: SshSessionId,
        command: String,
    },
}

/// SSH 会话句柄
#[derive(Clone)]
pub struct SshSessionHandle {
    pub session_id: SshSessionId,
    pump_tx: ShellPumpTx,
    interrupt_tx: std::sync::mpsc::SyncSender<Vec<u8>>,
    resize_tx: std::sync::mpsc::SyncSender<(u32, u32)>,
    upload_bypass_slot: Arc<Mutex<Option<Arc<UploadPtyBypass>>>>,
    /// 泵线程的 poller：`pump_send` 入队后 `notify()` 唤醒 `poll.wait`，
    /// 替代旧的 8ms 轮询（PTY 回显与命令都零轮询间隙）。
    pump_poller: Arc<polling::Poller>,
}

/// 把一帧 ZMODEM 写出排进 shell 泵，并 `notify()` 唤醒 `poll.wait`。
///
/// 必须用阻塞 `send`（上传线程可等，不能丢帧），入队后立刻唤醒泵。
/// 只 `send`、不 `notify` 时，泵会停在 `poll.wait`（最长 keepalive 10s），
/// 直到用户按键走 `send_input`（会 notify）才把数据写到 PTY——这就是
/// `rz -bye` 上传必须一直按回车才继续传数据的原因（#494）。
/// UI 路径的 [`SshSessionHandle::send_zmodem`] 用 `try_send` 以免卡住 UI；
/// 上传线程不能用那条，队满时应阻塞等待而不是丢包。
pub(crate) fn enqueue_zmodem_write(
    pump_tx: &ShellPumpTx,
    pump_poller: &polling::Poller,
    data: Vec<u8>,
) -> Result<(), String> {
    pump_tx
        .send(ShellPumpCommand::ZmodemWrite(data))
        .map_err(|e| format!("SSH shell 泵已关闭或队列断开: {e}"))?;
    let _ = pump_poller.notify();
    Ok(())
}

impl SshSessionHandle {
    /// 写入 shell 泵命令队列。
    ///
    /// 使用 `try_send`（非阻塞）：当 shell 泵线程被 `write_pty_with_drain` 或长读卡住、队列满时，
    /// **不阻塞调用方（UI 线程）**，而是返回错误让上层决定丢弃或降级。
    /// 这是 Tab 补全触发「UI 整个不动 10+ 秒」的根因之一：旧代码用阻塞 `send`，
    /// 泵一旦慢于 UI 输入（`SHELL_PUMP_QUEUE_CAP=512` 被打满），UI 线程就卡在同步队列上。
    fn pump_send(&self, cmd: ShellPumpCommand) -> Result<(), String> {
        let queued = self.pump_tx.try_send(cmd);
        // 成功→唤醒泵处理新命令；满→唤醒泵立刻看到拥塞并排空 PTY。
        let _ = self.pump_poller.notify();
        queued.map_err(|e| match e {
                std::sync::mpsc::TrySendError::Full(c) => {
                    format!(
                        "shell pump queue full (cap={}), dropped cmd variant={}",
                        SHELL_PUMP_QUEUE_CAP,
                        ShellPumpCommand::variant_name(&c)
                    )
                }
                std::sync::mpsc::TrySendError::Disconnected(c) => {
                    format!(
                        "shell pump queue disconnected, dropped cmd variant={}",
                        ShellPumpCommand::variant_name(&c)
                    )
                }
            })
    }

    /// 发送输入数据（与 ZMODEM 写入同一 FIFO，由 shell 泵线程顺序执行）。
    ///
    /// 当 shell 泵队列满时本调用**不会阻塞 UI**，而是丢弃该次输入并返回错误 ——
    /// 避免用户在 Tab / 持续按键时 UI 线程同步死在发送端。
    pub fn send_input(&self, data: &[u8]) -> Result<(), String> {
        let seq = PTY_INPUT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let kind = pty_input_kind(data);
        log::debug!(
            "INPUT_ENQ session={} seq={} kind={} n={} first={:02x}",
            self.session_id,
            seq,
            kind,
            data.len(),
            data.first().copied().unwrap_or(0)
        );
        let res = self.pump_send(ShellPumpCommand::PtyInput {
            seq,
            enqueued_at: std::time::Instant::now(),
            data: data.to_vec(),
        });
        if let Err(ref e) = res {
            log::warn!(
                "INPUT_DROP session={} seq={} kind={} err={}",
                self.session_id,
                seq,
                kind,
                e
            );
        }
        res
    }

    pub fn send_zmodem(&self, data: Vec<u8>) -> Result<(), String> {
        self.pump_send(ShellPumpCommand::ZmodemWrite(data))
    }

    /// 高优先级写入 PTY，绕过普通输入/ZMODEM 队列；用于中止 ZMODEM 等紧急控制。
    ///
    /// 与 [`Self::pump_send`] 同理使用 `try_send`（非阻塞）：泵线程被长读/写卡住、
    /// `interrupt_tx` 队列打满时**绝不阻塞调用方（UI 线程）**，避免整界面冻死。
    pub fn send_priority_interrupt(&self, data: Vec<u8>) -> Result<(), String> {
        let queued = self.interrupt_tx.try_send(data);
        // 成功或队满都要唤醒泵：泵在 poll.wait 里睡觉时，只入队不 notify
        // 会等到下一次按键或最多约 10s keepalive（#423 改成事件驱动后的同类缺口）。
        // 队满时唤醒是为了让泵立刻排空；断开则不必 notify。
        if !matches!(queued, Err(std::sync::mpsc::TrySendError::Disconnected(_))) {
            let _ = self.pump_poller.notify();
        }
        queued.map_err(|e| match e {
            std::sync::mpsc::TrySendError::Full(_) => {
                "interrupt queue full, dropped".to_string()
            }
            std::sync::mpsc::TrySendError::Disconnected(_) => {
                "interrupt queue disconnected".to_string()
            }
        })
    }

    pub fn shell_pump_tx(&self) -> ShellPumpTx {
        self.pump_tx.clone()
    }

    pub fn shell_pump_poller(&self) -> Arc<polling::Poller> {
        self.pump_poller.clone()
    }

    /// 排入一次 PTY 尺寸变更。
    ///
    /// **必须用 `try_send`（非阻塞）**：切换终端标签、拖拽/最大化窗口时 UI 线程会频繁调用本方法；
    /// 若此刻该会话的 shell 泵线程正卡在阻塞网络读（`recv`）或 `write_pty_with_drain` 上、
    /// 没在排空 `resize_rx`，有界队列（`RESIZE_QUEUE_CAP`）很快填满。旧代码用阻塞 `send`，
    /// 一旦队满就把 UI 线程 park 在同步队列上 → **整个界面在切 tab 时冻死**
    /// （主线程栈表现为 `SyncSender::send` → `_pthread_cond_wait`）。
    /// resize 是幂等的、下一帧会按最新尺寸再发一次，队满时直接丢弃本次无害。
    pub fn resize_pty(&self, cols: u32, rows: u32) -> Result<(), String> {
        let cols = cols.clamp(20, 512);
        let rows = rows.clamp(5, 256);
        let queued = self.resize_tx.try_send((cols, rows));
        // 与 send_priority_interrupt 相同：只拉窗口、不按键时也要叫醒泵。
        if !matches!(queued, Err(std::sync::mpsc::TrySendError::Disconnected(_))) {
            let _ = self.pump_poller.notify();
        }
        queued.map_err(|e| match e {
            std::sync::mpsc::TrySendError::Full(_) => {
                "resize queue full, dropped (will re-send next frame)".to_string()
            }
            std::sync::mpsc::TrySendError::Disconnected(_) => {
                "resize queue disconnected".to_string()
            }
        })
    }

    /// 将远程一次 `exec` 排入 **shell 泵线程**，与 PTY 读写在同一 OS 线程互斥执行。
    ///
    /// 不得在其它线程对本会话并行调用 [`SshManager::exec_remote`]，否则会与 PTY `Channel` 争用底层
    /// `Session`（常见症状：终端卡死、`set_blocking` 状态错乱）。
    pub fn enqueue_remote_exec(
        &self,
        command: &str,
    ) -> Result<mpsc::Receiver<Result<String, String>>, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.pump_send(ShellPumpCommand::ExecRemote {
            cmd: command.to_string(),
            reply: reply_tx,
            timeout_ms: None,
        })?;
        Ok(reply_rx)
    }

    /// 同 [`Self::enqueue_remote_exec`]，但给整个 exec 一个更短的 libssh2 阻塞超时。
    ///
    /// #419 产品点查后的目录继承刷新：开新标签/分屏前对源会话再查一次 `/proc` cwd。
    /// 这类查询必须在用户可感知的时间内结束（建议 1s 量级），否则泵线程被占住时
    /// PTY 读写暂停，终端会「假死」。超时/失败一律由调用方退回缓存目录。
    pub fn enqueue_remote_exec_with_timeout(
        &self,
        command: &str,
        timeout_ms: u32,
    ) -> Result<mpsc::Receiver<Result<String, String>>, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.pump_send(ShellPumpCommand::ExecRemote {
            cmd: command.to_string(),
            reply: reply_tx,
            timeout_ms: Some(timeout_ms),
        })?;
        Ok(reply_rx)
    }

    /// 将一段 Session 任务（如 SFTP 操作）排入 **shell 泵线程** 独占执行。
    ///
    /// shell 泵在处理本命令期间已 `drop(ch)` 释放 PTY channel 锁、并暂停 `channel.read` 轮询，
    /// 闭包独占底层 `ssh2::Session`，可放心 `set_blocking(true)`，避免 `Timeout waiting for status message`。
    /// 闭包应自行通过捕获的 `mpsc::Sender` 回传结果与错误。
    pub fn enqueue_session_job<F>(&self, job: F) -> Result<(), String>
    where
        F: FnOnce(&::ssh2::Session) + Send + 'static,
    {
        self.pump_send(ShellPumpCommand::SessionJob(Box::new(job)))
    }

    /// ZMODEM→`rz` 上传：注册后 shell 泵在每次 `channel.read` 时同步旁路到 `upload_pty_rx`（见 [`crate::ssh::lrzsz::LrzszTransfer`]）。
    pub fn set_upload_pty_bypass(&self, bypass: Option<Arc<UploadPtyBypass>>) {
        if let Ok(mut g) = self.upload_bypass_slot.lock() {
            *g = bypass;
        }
    }

    /// 测试专用：构造一个仅用于入队路径的句柄（无真实泵线程，接收端由调用方持有）。
    /// 供 UI 层单测模拟「带外 exec 已入队」；调用方必须持有返回的接收端避免通道断开。
    #[cfg(test)]
    pub(crate) fn new_for_test(
        session_id: SshSessionId,
    ) -> (SshSessionHandle, Receiver<ShellPumpCommand>, Receiver<Vec<u8>>, Receiver<(u32, u32)>) {
        let (pump_tx, pump_rx) = sync_channel::<ShellPumpCommand>(SHELL_PUMP_QUEUE_CAP);
        let (interrupt_tx, interrupt_rx) = sync_channel::<Vec<u8>>(8);
        let (resize_tx, resize_rx) = sync_channel::<(u32, u32)>(RESIZE_QUEUE_CAP);
        let handle = SshSessionHandle {
            session_id,
            pump_tx,
            interrupt_tx,
            resize_tx,
            upload_bypass_slot: Arc::new(Mutex::new(None)),
            pump_poller: Arc::new(polling::Poller::new().expect("test poller")),
        };
        (handle, pump_rx, interrupt_rx, resize_rx)
    }
}

/// SSH 管理器
pub struct SshManager {
    sessions: Arc<Mutex<HashMap<SshSessionId, SshClient>>>,
    message_tx: Sender<SshMessage>,
    next_session_id: Arc<AtomicUsize>,
}

impl Clone for SshManager {
    fn clone(&self) -> Self {
        Self {
            sessions: self.sessions.clone(),
            message_tx: self.message_tx.clone(),
            next_session_id: self.next_session_id.clone(),
        }
    }
}

impl SshManager {
    fn allocate_session_id(&self) -> SshSessionId {
        self.next_session_id.fetch_add(1, Ordering::Relaxed)
    }

    fn is_retryable_write_error(err: &std::io::Error) -> bool {
        match err.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted => true,
            _ => {
                let msg = err.to_string().to_lowercase();
                msg.contains("would block")
                    || msg.contains("try again")
                    || msg.contains("eagain")
                    || msg.contains("resource temporarily unavailable")
                    // libssh2：远端窗口满时常见，须先读入站再重试写
                    || msg.contains("unable to send")
                    || msg.contains("window")
                    || msg.contains("flow")
            }
        }
    }

    fn is_retryable_read_error(err: &std::io::Error) -> bool {
        let msg = err.to_string().to_lowercase();
        msg.contains("would block") || msg.contains("try again")
    }

    /// 非阻塞读：直到 EAGAIN / WouldBlock 或达到单次上限，把数据发到 UI（libssh2 写之前必须先排空入站）。
    ///
    /// **单次调用上限**：`max_bytes_per_call`。Tab 补全 / `ls` 大目录 / `cat 大文件` 时远端会持续吐数据，
    /// 若不加上限，`write_pty_with_drain` 内部的「写失败 → pump_channel_reads 再试」路径会卡在不断读输出
    /// 上，导致 PTY 写入久久不能推进（表现：输入的 Tab/字符「没反应」过很久才发出去）。
    /// 传入 `None` 时使用默认 `DEFAULT_READ_BYTES_PER_CALL`（64KB，约 4 轮 16KB buffer）。
    pub(crate) fn pump_channel_reads(
        channel: &mut Channel,
        read_buffer: &mut [u8],
        message_tx: &Sender<SshMessage>,
        session_id: SshSessionId,
        upload_bypass: &Arc<Mutex<Option<Arc<UploadPtyBypass>>>>,
        max_bytes_per_call: Option<usize>,
    ) -> Result<(), ()> {
        const DEFAULT_READ_BYTES_PER_CALL: usize = 64 * 1024;
        let cap = max_bytes_per_call.unwrap_or(DEFAULT_READ_BYTES_PER_CALL);
        let mut pumped = 0usize;
        loop {
            if pumped >= cap {
                log::debug!("PUMP_READ session={} total={} (hit cap)", session_id, pumped);
                return Ok(());
            }
            match channel.read(read_buffer) {
                Ok(0) => {
                    let _ = message_tx.send(SshMessage::Disconnected { session_id });
                    notify_ui(session_id, "disconnected", 0);
                    return Err(());
                }
                Ok(n) => {
                    pumped += n;
                    // 上传旁路开启时协议字节已同步进 `upload_pty_rx`；再拷一份进 UI mpsc
                    // 只会拖慢泵线程，并让主线程做无用的 detect/utf8（ACK 路径尤其伤吞吐）。
                    let mut via_bypass = false;
                    if let Ok(guard) = upload_bypass.lock() {
                        if let Some(ref b) = *guard {
                            b.feed_from_shell_pump(&read_buffer[..n]);
                            via_bypass = true;
                        }
                    }
                    if !via_bypass {
                        let _ = message_tx.send(SshMessage::Output {
                            session_id,
                            data: read_buffer[..n].to_vec(),
                        });
                        notify_ui(session_id, "output", n);
                        if n <= 64 || crate::diag_walkthrough::should_log_ssh_output() {
                            log::info!(
                                target: crate::diag_walkthrough::TARGET,
                                "ssh pump received session={} via_bypass=false {}",
                                session_id,
                                crate::diag_walkthrough::bytes_brief(&read_buffer[..n])
                            );
                        }
                    } else if n <= 64 || crate::diag_walkthrough::should_log_ssh_output() {
                        log::info!(
                            target: crate::diag_walkthrough::TARGET,
                            "ssh pump received session={} via_bypass=true (UI mpsc skipped) {}",
                            session_id,
                            crate::diag_walkthrough::bytes_brief(&read_buffer[..n])
                        );
                    }
                }
                Err(e) if Self::is_retryable_read_error(&e) => {
                    if pumped > 0 {
                        log::debug!("PUMP_READ session={} total={}", session_id, pumped);
                    }
                    return Ok(());
                }
                Err(e) => {
                    // Mid-session channel death: toast the read error, then tear the
                    // session down like Ok(0). Leaving only Error left `connected=true`
                    // with a dead shell pump (#258) — monitor then saw
                    // "shell pump queue disconnected" against a still-green tab.
                    let _ = message_tx.send(SshMessage::Error {
                        session_id,
                        error: format!("Read error: {}", e),
                    });
                    let _ = message_tx.send(SshMessage::Disconnected { session_id });
                    notify_ui(session_id, "error", 0);
                    return Err(());
                }
            }
        }
    }

    /// 写入 PTY：按 libssh2 **写窗口**分块，遇窗口满 / EAGAIN 时先读入站再短睡，避免 ZMODEM 大包死循环。
    ///
    /// 不能调用 `Channel::flush()`：ssh2 的 flush 是 `libssh2_channel_flush_ex`，会丢弃尚未读取的入站数据，
    /// 且 libssh2 ≤1.11.1 对不足 4 字节的数据包会算出约 2^32 的窗口退还量，服务端随即关闭通道（libssh2#2020）。
    pub(crate) fn write_pty_with_drain(
        channel: &mut Channel,
        data: &[u8],
        read_buffer: &mut [u8],
        message_tx: &Sender<SshMessage>,
        session_id: SshSessionId,
        upload_bypass: &Arc<Mutex<Option<Arc<UploadPtyBypass>>>>,
    ) -> std::io::Result<()> {
        // 无进展墙钟上限 900ms。旧实现用「6000 轮 ×150µs」表达超时：机器忙时
        // `pump_channel_reads` 变慢会把真实等待拉长到数秒，报错却写「长时间无进展」。
        // 历史：60_000 轮 ×150µs = 9 秒，是「Tab 卡住半天 UI 还不动」的两大元凶之一
        // （另一个是 UI 线程同步 send 到泵队列；见 SshSessionHandle::pump_send）。
        const NO_PROGRESS_BUDGET: Duration = Duration::from_millis(900);
        const CHUNK_CEIL: usize = 256 * 1024;
        let mut rest = data;
        let mut no_progress_since = Instant::now();

        while !rest.is_empty() {
            let len_before = rest.len();

            let win = channel.write_window().remaining as usize;
            if win == 0 {
                if Self::pump_channel_reads(
                    channel,
                    read_buffer,
                    message_tx,
                    session_id,
                    upload_bypass,
                    None,
                )
                .is_err()
                {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::ConnectionAborted,
                        "channel closed",
                    ));
                }
            } else {
                let chunk = rest.len().min(win).min(CHUNK_CEIL).max(1);
                let chunk = chunk.min(rest.len());

                match channel.write(&rest[..chunk]) {
                    Ok(0) => {
                        if Self::pump_channel_reads(
                            channel,
                            read_buffer,
                            message_tx,
                            session_id,
                            upload_bypass,
                            None,
                        )
                        .is_err()
                        {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::ConnectionAborted,
                                "channel closed",
                            ));
                        }
                    }
                    Ok(raw_n) => {
                        let n = raw_n.min(chunk);
                        if raw_n > chunk {
                            log::warn!(
                                "channel.write 声称写入 {} bytes，本段请求仅 {} bytes，按请求长度截断",
                                raw_n,
                                chunk
                            );
                        }
                        if n > 0 {
                            rest = &rest[n..];
                            if !rest.is_empty() {
                                let _ = Self::pump_channel_reads(
                                    channel,
                                    read_buffer,
                                    message_tx,
                                    session_id,
                                    upload_bypass,
                                    None,
                                );
                            }
                        } else if Self::pump_channel_reads(
                            channel,
                            read_buffer,
                            message_tx,
                            session_id,
                            upload_bypass,
                            None,
                        )
                        .is_err()
                        {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::ConnectionAborted,
                                "channel closed",
                            ));
                        }
                    }
                    Err(e) if Self::is_retryable_write_error(&e) => {
                        if Self::pump_channel_reads(
                            channel,
                            read_buffer,
                            message_tx,
                            session_id,
                            upload_bypass,
                            None,
                        )
                        .is_err()
                        {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::ConnectionAborted,
                                "channel closed",
                            ));
                        }
                    }
                    Err(e) => return Err(e),
                }
            }

            if rest.len() < len_before {
                no_progress_since = Instant::now();
            } else if no_progress_since.elapsed() >= NO_PROGRESS_BUDGET {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!(
                        "write_pty_with_drain: {}ms 无进展（写窗口或 write 阻塞），剩 {} bytes",
                        no_progress_since.elapsed().as_millis(),
                        rest.len()
                    ),
                ));
            } else {
                thread::sleep(Duration::from_micros(150));
            }
        }
        Ok(())
    }

    /// 创建新的 SSH 管理器
    pub fn new() -> (Self, Receiver<SshMessage>) {
        let (tx, rx) = mpsc::channel();
        let manager = Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            message_tx: tx,
            next_session_id: Arc::new(AtomicUsize::new(0)),
        };

        (manager, rx)
    }

    /// 创建新的 SSH 连接（异步）
    pub fn create_session_async(&self, config: SshConfig) -> Result<SshSessionId, String> {
        let session_id = self.allocate_session_id();

        let sessions = self.sessions.clone();
        let message_tx = self.message_tx.clone();

        thread::spawn(move || {
            let mut client = SshClient::new(config);

            match client.connect() {
                Ok(_) => {
                    {
                        let mut sess_list = sessions.lock().unwrap();
                        sess_list.insert(session_id, client);
                    }
                    let _ = message_tx.send(SshMessage::Connected { session_id });
                    log::info!("Session {} connected successfully", session_id);
                }
                Err(e) => {
                    log::error!("Session {} connection failed: {}", session_id, e);
                    let _ = message_tx.send(SshMessage::Error {
                        session_id,
                        error: e,
                    });
                    notify_ui(session_id, "error", 0);
                }
            }
        });

        Ok(session_id)
    }

    /// 启动交互式 shell：泵在**专用线程**内顺序执行 PTY 读写（`sync_channel` 与 UI/上传线程解耦）。
    pub fn start_interactive_shell(
        &self,
        session_id: SshSessionId,
        initial_cols: u32,
        initial_rows: u32,
    ) -> Result<SshSessionHandle, String> {
        let message_tx = self.message_tx.clone();
        let sessions = self.sessions.clone();

        let (pump_tx, pump_rx) = sync_channel::<ShellPumpCommand>(SHELL_PUMP_QUEUE_CAP);
        let (interrupt_tx, interrupt_rx) = sync_channel::<Vec<u8>>(8);
        let (resize_tx, resize_rx) = sync_channel::<(u32, u32)>(RESIZE_QUEUE_CAP);
        let upload_bypass_slot = Arc::new(Mutex::new(None::<Arc<UploadPtyBypass>>));

        let mgr_for_pump = self.clone();

        // 全局 `sessions` 锁只用来取句柄；开通道是网络往返，必须在锁外做，
        // 否则一台主机卡住会连带所有会话与 UI 线程。
        let session = {
            let sessions = sessions.lock().unwrap();
            let client = sessions
                .get(&session_id)
                .ok_or_else(|| format!("Session {} not found", session_id))?;
            if !client.is_connected() {
                return Err(format!("Session {} is not connected", session_id));
            }
            client.get_session().clone()
        };
        let channel = super::client::open_shell_channel(&session, initial_cols, initial_rows)?;

        // 泵线程 poll 事件驱动（#419 后继性能改造）：注册 SSH socket fd 为 readable。
        // 注意：`polling` v3 默认是 `PollMode::Oneshot`（非 level-triggered）——
        // 事件送达一次后注册即失效，泵线程在每次 readable 事件处理完后必须
        // `modify(Event::readable)` 重新武装（rearm），否则后续数据到达不再唤醒
        // （表现：回显已入队但 PUMP_READ 不再出现，直到 PUMP_STUCK）。
        let pump_poller = Arc::new(
            polling::Poller::new().map_err(|e| format!("poller create failed: {e}"))?,
        );
        // 捕获注册句柄（同时供 add 与后续 rearm 用）：ssh2::Channel 不实现
        // AsRawFd，也无法从 Channel 取回 Session，故从 Session 捕获一次。
        // 类型与 ssh2 / polling 平台分支一致（Unix RawFd / Windows RawSocket）；
        // add 用 AsRawSource 接受裸句柄，rearm 用 AsSource 需借用（见 rearm 函数）。
        // 句柄生命周期由 Session 保证覆盖泵线程（会话销毁前泵先退出）。
        let shell_socket: PumpSocket = {
            #[cfg(unix)]
            {
                use std::os::fd::AsRawFd;
                session.as_raw_fd()
            }
            #[cfg(windows)]
            {
                use std::os::windows::io::AsRawSocket;
                session.as_raw_socket()
            }
        };
        // SAFETY：句柄由 Session 持有（生命周期覆盖泵线程），注册不与其它 poller 竞争。
        unsafe {
            pump_poller
                .add(shell_socket, polling::Event::readable(PUMP_POLL_SOCKET_KEY))
                .map_err(|e| format!("poller register failed: {e}"))?;
        }

        shell_pump::spawn_shell_pump(
            channel,
            shell_socket,
            pump_rx,
            interrupt_rx,
            resize_rx,
            message_tx,
            session_id,
            upload_bypass_slot.clone(),
            mgr_for_pump,
            pump_poller.clone(),
        );

        Ok(SshSessionHandle {
            session_id,
            pump_tx,
            interrupt_tx,
            resize_tx,
            upload_bypass_slot,
            pump_poller,
        })
    }

    pub fn session_count(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }

    pub fn get_session(&self, session_id: SshSessionId) -> Option<::ssh2::Session> {
        let sessions = self.sessions.lock().unwrap();
        sessions.get(&session_id).map(|c| c.get_session().clone())
    }

    pub(crate) fn tick_session_keepalive(&self, session_id: SshSessionId) {
        if let Some(session) = self.get_session(session_id) {
            super::client::tick_keepalive(&session);
        }
    }

    /// 在独立 exec 通道执行远程命令（与交互式 shell 并存）。
    ///
    /// 与 SFTP/SCP 相同，使用 [`get_session`] 克隆的会话句柄并短期切为阻塞模式完成读写，
    /// 执行结束后恢复非阻塞供 shell 泵使用。
    pub fn exec_remote(&self, session_id: SshSessionId, command: &str) -> Result<String, String> {
        let session = self
            .get_session(session_id)
            .ok_or_else(|| format!("会话 {} 不可用（未连接或已移除）", session_id))?;
        Self::exec_on_cloned_session(&session, command, PUMP_EXEC_TIMEOUT_MS)
    }

    /// 同 [`Self::exec_remote`]，但覆盖 libssh2 阻塞超时（短查询用）。
    pub fn exec_remote_with_timeout(
        &self,
        session_id: SshSessionId,
        command: &str,
        timeout_ms: u32,
    ) -> Result<String, String> {
        let session = self
            .get_session(session_id)
            .ok_or_else(|| format!("会话 {} 不可用（未连接或已移除）", session_id))?;
        Self::exec_on_cloned_session(&session, command, timeout_ms)
    }

    fn exec_on_cloned_session(
        session: &ssh2::Session,
        command: &str,
        timeout_ms: u32,
    ) -> Result<String, String> {
        use std::io::Read;
        // 在 shell 泵线程执行，期间 PTY 读写暂停；超时由调用方按需给短值。
        let _guard = SessionBlockingGuard::with_timeout(session, timeout_ms);
        let mut channel = session
            .channel_session()
            .map_err(|e| format!("打开 exec 通道失败: {}", e))?;
        channel
            .exec(command)
            .map_err(|e| format!("exec 失败: {} — {}", command, e))?;
        let mut output = Vec::new();
        channel
            .read_to_end(&mut output)
            .map_err(|e| format!("读取命令输出失败: {}", e))?;
        let _ = channel.wait_close();
        String::from_utf8(output).map_err(|e| format!("输出非 UTF-8: {}", e))
    }

    /// 取出连接时启动的会话配置转发控制柄（每会话一次）。
    /// `None` = 会话尚未进入管理器（仍在连接中）；`Some(vec)` = 已连接（可能为空）。
    pub fn take_profile_forwards(
        &self,
        session_id: SshSessionId,
    ) -> Option<Vec<super::client::ProfileForward>> {
        let mut sessions = self.sessions.lock().unwrap();
        sessions
            .get_mut(&session_id)
            .map(|c| c.take_profile_forwards())
    }

    pub fn spawn_local_forward(
        &self,
        session_id: SshSessionId,
        fwd: super::port_forward::LocalPortForward,
    ) -> Result<super::port_forward::ForwardControl, String> {
        let session = self
            .get_session(session_id)
            .ok_or_else(|| format!("会话 {} 不可用", session_id))?;
        super::port_forward::spawn_local_forward_controllable(session, fwd)
    }

    pub fn spawn_remote_forward(
        &self,
        session_id: SshSessionId,
        fwd: super::port_forward::RemotePortForward,
    ) -> Result<super::port_forward::ForwardControl, String> {
        let session = self
            .get_session(session_id)
            .ok_or_else(|| format!("会话 {} 不可用", session_id))?;
        super::port_forward::spawn_remote_forward_controllable(session, fwd)
    }

    pub fn spawn_dynamic_forward(
        &self,
        session_id: SshSessionId,
        fwd: super::socks_proxy::DynamicPortForward,
    ) -> Result<super::port_forward::ForwardControl, String> {
        let session = self
            .get_session(session_id)
            .ok_or_else(|| format!("会话 {} 不可用", session_id))?;
        super::socks_proxy::spawn_dynamic_forward_controllable(session, fwd)
    }
}

/// Shell 泵：专用 OS 线程 + `sync_channel`，避免 Tokio `block_on`/`recv` 与上传线程的调度死锁。
mod shell_pump {
    use crate::ssh::manager::{notify_ui, PumpSocket, PUMP_POLL_KEEPALIVE_MS, PUMP_POLL_SOCKET_KEY};
    use super::{ShellPumpCommand, SshManager, SshMessage, SshSessionId, UploadPtyBypass};
    use ssh2::Channel;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    pub(super) fn spawn_shell_pump(
        channel: Channel,
        shell_socket: PumpSocket,
        pump_rx: Receiver<ShellPumpCommand>,
        interrupt_rx: Receiver<Vec<u8>>,
        resize_rx: Receiver<(u32, u32)>,
        message_tx: Sender<SshMessage>,
        session_id: SshSessionId,
        upload_bypass_slot: Arc<Mutex<Option<Arc<UploadPtyBypass>>>>,
        mgr: SshManager,
        pump_poller: Arc<polling::Poller>,
    ) {
        let channel = Arc::new(Mutex::new(channel));
        thread::Builder::new()
            .name(format!("mistterm-shell-pump-{}", session_id))
            .spawn(move || {
                log::info!(
                    "shell 泵线程启动 session_id={} queue_cap={} poll=事件驱动",
                    session_id,
                    super::SHELL_PUMP_QUEUE_CAP
                );
                shell_pump_loop(
                    channel,
                    shell_socket,
                    pump_rx,
                interrupt_rx,
                    resize_rx,
                    message_tx,
                    session_id,
                    upload_bypass_slot,
                    mgr,
                    pump_poller,
                );
                log::warn!("shell pump thread exited session_id={}", session_id);
            })
            .expect("spawn shell pump thread");
    }

    /// Oneshot rearm：重新注册 socket readable。
    ///
    /// `polling` 3.11 的 `modify` 走 `AsSource`（Unix: `AsFd` → `BorrowedFd`；
    /// Windows: `AsSocket` → `BorrowedSocket`），不接受裸 `RawFd`/`RawSocket`。
    /// 这里按平台从捕获的裸句柄构造借用（`borrow_raw` 是唯一 unsafe 点，
    /// 调用合同与 `add` 相同：句柄在借用到 modify 返回期间必须保持打开）。
    /// `modify` 本身是 safe fn，失败返回 Err 由调用方走 Disconnected 清理。
    fn shell_pump_rearm_readable(
        pump_poller: &polling::Poller,
        shell_socket: PumpSocket,
    ) -> Result<(), std::io::Error> {
        #[cfg(unix)]
        {
            use std::os::fd::BorrowedFd;
            // SAFETY：句柄由 Session 持有，覆盖本次借用；与 add 同源同生命周期。
            let borrowed = unsafe { BorrowedFd::borrow_raw(shell_socket) };
            pump_poller.modify(borrowed, polling::Event::readable(PUMP_POLL_SOCKET_KEY))
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::BorrowedSocket;
            // SAFETY：socket 由 Session 持有，覆盖本次借用；与 add 同源同生命周期。
            let borrowed = unsafe { BorrowedSocket::borrow_raw(shell_socket) };
            pump_poller.modify(borrowed, polling::Event::readable(PUMP_POLL_SOCKET_KEY))
        }
    }

    /// 把 libssh2 通道里已经拿到的 PTY 输出立刻上送 UI，并重新武装 Oneshot。
    ///
    /// 带外查询 / `ExecRemote` 与交互 PTY 共用同一 TCP 套接字：exec 期间 libssh2
    /// 可能已把登录提示符收进通道缓冲，内核套接字此时不再可读。若只在 poll
    /// 报 readable 时才 `pump_channel_reads`，首屏会一直等到 keepalive（默认 30s）
    /// 才出现。超时路径同样要排空，避免其它漏掉的边沿把输出留在缓冲里。
    /// 失败时上送 Disconnected 并返回 false，由调用方退出泵线程。
    fn drain_pty_and_rearm(
        channel: &Arc<Mutex<Channel>>,
        read_buffer: &mut [u8; 16384],
        message_tx: &Sender<SshMessage>,
        session_id: SshSessionId,
        upload_bypass: &Arc<Mutex<Option<Arc<UploadPtyBypass>>>>,
        pump_poller: &polling::Poller,
        shell_socket: PumpSocket,
    ) -> bool {
        let mut ch = match channel.lock() {
            Ok(g) => g,
            Err(e) => {
                log::error!("shell pump drain: channel mutex poisoned: {}", e);
                let _ = message_tx.send(SshMessage::Disconnected { session_id });
                notify_ui(session_id, "disconnected", 0);
                return false;
            }
        };
        if SshManager::pump_channel_reads(
            &mut *ch,
            read_buffer,
            message_tx,
            session_id,
            upload_bypass,
            None,
        )
        .is_err()
        {
            return false;
        }
        if let Err(e) = shell_pump_rearm_readable(pump_poller, shell_socket) {
            log::warn!(
                "PUMP_REARM_ERR session={} {} —— 停止泵线程，走会话清理",
                session_id,
                e
            );
            let _ = message_tx.send(SshMessage::Disconnected { session_id });
            notify_ui(session_id, "disconnected", 0);
            return false;
        }
        true
    }

    fn shell_pump_loop(
        channel: Arc<Mutex<Channel>>,
        shell_socket: PumpSocket,
        pump_rx: Receiver<ShellPumpCommand>,
        interrupt_rx: Receiver<Vec<u8>>,
        resize_rx: Receiver<(u32, u32)>,
        message_tx: Sender<SshMessage>,
        session_id: SshSessionId,
        upload_bypass_slot: Arc<Mutex<Option<Arc<UploadPtyBypass>>>>,
        mgr: SshManager,
        pump_poller: Arc<polling::Poller>,
    ) {
        let mut read_buffer = [0u8; 16384];
        let mut input_line_buf: Vec<u8> = Vec::new();
        let mut esc_state = InputEscState::None;
        // 探针：泵线程心跳。每轮循环打点，若两轮间隔 > 1s 说明泵被某处卡住。
        let mut __last_beat = std::time::Instant::now();
        'pump_loop: loop {
            {
                let __gap = __last_beat.elapsed();
                if __gap.as_millis() as u64 >= 1_000 {
                    log::warn!(
                        "PUMP_STUCK session={} gap_ms={}（泵线程上一轮耗时异常）",
                        session_id,
                        __gap.as_millis()
                    );
                }
                __last_beat = std::time::Instant::now();
            }
            while let Ok(data) = interrupt_rx.try_recv() {
                if !process_priority_interrupt_sync(
                    &channel,
                    &message_tx,
                    session_id,
                    data,
                    &mut read_buffer,
                    &upload_bypass_slot,
                ) {
                    return;
                }
            }

            while let Ok((c, r)) = resize_rx.try_recv() {
                let pty_cols = c.clamp(20, 512);
                let pty_rows = r.clamp(5, 256);
                log::debug!("Resize to {}x{}", pty_cols, pty_rows);
                if let Ok(mut ch) = channel.lock() {
                    let px_w = pty_cols.saturating_mul(9);
                    let px_h = pty_rows.saturating_mul(16);
                    if let Err(e) =
                        ch.request_pty_size(pty_cols, pty_rows, Some(px_w), Some(px_h))
                    {
                        log::warn!("request_pty_size: {}", e);
                    }
                }
            }

            // 事件驱动等待（#419 后继性能改造）：poll 同时盯
            //   ① SSH socket fd readable —— PTY 回显/输出到达即醒（替代 8ms 轮询）
            //   ② poller notify —— pump_tx 入队新命令即醒
            //   ③ 超时（PUMP_POLL_KEEPALIVE_MS）—— tick keepalive 兜底
            let poll_timeout = Some(Duration::from_millis(PUMP_POLL_KEEPALIVE_MS));
            let mut poll_events =
                polling::Events::with_capacity(std::num::NonZeroUsize::new(8).unwrap());
            match pump_poller.wait(&mut poll_events, poll_timeout) {
                Ok(_) => {}
                Err(e) => {
                    log::warn!("PUMP_POLL_ERR session={} {}", session_id, e);
                    thread::sleep(Duration::from_millis(50));
                }
            }

            // socket 可读 → 先排空 PTY（回显/输出立即上送）并 rearm。
            // Mutex poison / EOF / rearm 失败由 drain_pty_and_rearm 走 Disconnected。
            if poll_events.iter().any(|ev| ev.key == PUMP_POLL_SOCKET_KEY) {
                if !drain_pty_and_rearm(
                    &channel,
                    &mut read_buffer,
                    &message_tx,
                    session_id,
                    &upload_bypass_slot,
                    &pump_poller,
                    shell_socket,
                ) {
                    return;
                }
            }

            // 命令：非阻塞取一条；poll 超时（keepalive 到点）时为 None。
            if let Some(cmd) = pump_rx.try_recv().ok() {
                    // PtyInput 合并：把泵队列中相邻的 PtyInput 小 Vec<u8> 拼成一条大的再下发。
                    // 这是「Tab + 连续按键挤满 pump_rx（SHELL_PUMP_QUEUE_CAP=512）」的治本方案：
                    // 过去每按一次字母/Tab 就是一条 PtyInput（哪怕只有 1-4 字节），512 条很快被占满，
                    // 现在合并后，同样的按键只占 1 条队列条目，大大降低 try_send 丢帧概率。
                    //
                    // 注意：PtyInput 的 capture_and_log_user_command + UserCommand 分发必须在
                    // **合并之后的数据**上跑，避免把一条按字节拆碎的命令（中间夹着方向键/Ctrl）
                    // 错切到多轮造成 esc_state 漂移或命令截断。
                    let cmd = match cmd {
                        ShellPumpCommand::PtyInput {
                            seq: seq_lo,
                            enqueued_at,
                            mut data,
                        } => {
                            let mut seq_hi = seq_lo;
                            while data.len() < PTY_INPUT_COALESCE_CAP {
                                match pump_rx.try_recv() {
                                    Ok(ShellPumpCommand::PtyInput {
                                        seq,
                                        data: more,
                                        ..
                                    }) => {
                                        seq_hi = seq;
                                        data.extend_from_slice(&more);
                                    }
                                    Ok(other) => {
                                        // 先提交合并好的这一块，把 other 留到下一轮
                                        let commands = capture_and_log_user_command(
                                            session_id,
                                            &data,
                                            &mut input_line_buf,
                                            &mut esc_state,
                                        );
                                        for command in commands {
                                            let _ = message_tx.send(SshMessage::UserCommand {
                                                session_id,
                                                command,
                                            });
                                        }
                                        if !dispatch_pump_command_coalesced(
                                            &mgr,
                                            &channel,
                                            &message_tx,
                                            session_id,
                                            ShellPumpCommand::PtyInput {
                                                seq: seq_lo,
                                                enqueued_at,
                                                data,
                                            },
                                            &pump_rx,
                                            &mut read_buffer,
                                            &upload_bypass_slot,
                                            &interrupt_rx,
                                            &pump_poller,
                                            shell_socket,
                                        ) {
                                            return;
                                        }
                                        // 显式再进 dispatch，确保 deferred 被执行
                                        let ok = dispatch_pump_command_coalesced(
                                            &mgr,
                                            &channel,
                                            &message_tx,
                                            session_id,
                                            other,
                                            &pump_rx,
                                            &mut read_buffer,
                                            &upload_bypass_slot,
                                            &interrupt_rx,
                                            &pump_poller,
                                            shell_socket,
                                        );
                                        if !ok {
                                            return;
                                        }
                                        // 本帧已整体处理完，跳到外层下一轮
                                        continue 'pump_loop;
                                    }
                                    Err(_) => break,
                                }
                            }
                            // 常规出口：合并完毕（要么凑够上限要么队列空）
                            let commands = capture_and_log_user_command(
                                session_id,
                                &data,
                                &mut input_line_buf,
                                &mut esc_state,
                            );
                            for command in commands {
                                let _ = message_tx.send(SshMessage::UserCommand {
                                    session_id,
                                    command,
                                });
                            }
                            if seq_hi != seq_lo {
                                log::debug!(
                                    "INPUT_COALESCE session={} seq={}..={} n={}",
                                    session_id,
                                    seq_lo,
                                    seq_hi,
                                    data.len()
                                );
                            }
                            ShellPumpCommand::PtyInput {
                                seq: seq_lo,
                                enqueued_at,
                                data,
                            }
                        }
                        other => other,
                    };

                if !dispatch_pump_command_coalesced(
                    &mgr,
                    &channel,
                    &message_tx,
                    session_id,
                    cmd,
                    &pump_rx,
                    &mut read_buffer,
                    &upload_bypass_slot,
                    &interrupt_rx,
                    &pump_poller,
                    shell_socket,
                ) {
                    return;
                }
            } else {
                // poll 超时：先排空通道里已有的 PTY 输出（内核套接字未必仍可读），
                // 再 tick keepalive；心跳若又读入数据，再排一次。
                if !drain_pty_and_rearm(
                    &channel,
                    &mut read_buffer,
                    &message_tx,
                    session_id,
                    &upload_bypass_slot,
                    &pump_poller,
                    shell_socket,
                ) {
                    return;
                }
                let __s = std::time::Instant::now();
                mgr.tick_session_keepalive(session_id);
                let __ka = __s.elapsed();
                if __ka.as_millis() as u64 >= 200 {
                    log::warn!("PUMP_IDLE_SLOW session={} keepalive_ms={}", session_id, __ka.as_millis());
                }
                if !drain_pty_and_rearm(
                    &channel,
                    &mut read_buffer,
                    &message_tx,
                    session_id,
                    &upload_bypass_slot,
                    &pump_poller,
                    shell_socket,
                ) {
                    return;
                }
                // pump_rx 断开：handle drop 后 try_send 会失败，泵由 Disconnected/EOF 读路径退出。
            }
        }
    }

    /// 连续 `ZmodemWrite` 合并为一次 `write_pty_with_drain`（一次 flush），显著减少 SSH 往返。
    const ZMODEM_WRITE_COALESCE_CAP: usize = 64 * 1024;

    /// 连续 `PtyInput` 合并上限（字节）。
    ///
    /// 每次 egui 帧里用户可能按 1 到几十个键（每个字母/Tab/方向键一条独立的 PtyInput），
    /// 合并为一条后写入 `write_pty_with_drain`，避免 pump_rx 队列被大量 1-4 字节小条目占满，
    /// 从根源减少 `try_send(PtyInput)` 的丢帧概率。
    const PTY_INPUT_COALESCE_CAP: usize = 32 * 1024;

    fn dispatch_pump_command_coalesced(
        mgr: &SshManager,
        channel: &Arc<Mutex<Channel>>,
        message_tx: &Sender<SshMessage>,
        session_id: SshSessionId,
        cmd: ShellPumpCommand,
        pump_rx: &Receiver<ShellPumpCommand>,
        read_buffer: &mut [u8; 16384],
        upload_bypass: &Arc<Mutex<Option<Arc<UploadPtyBypass>>>>,
        interrupt_rx: &Receiver<Vec<u8>>,
        pump_poller: &polling::Poller,
        shell_socket: PumpSocket,
    ) -> bool {
        let mut next = Some(cmd);
        while let Some(cmd) = next.take() {
            while let Ok(data) = interrupt_rx.try_recv() {
                if !process_priority_interrupt_sync(
                    channel,
                    message_tx,
                    session_id,
                    data,
                    read_buffer,
                    upload_bypass,
                ) {
                    return false;
                }
            }

            let (cmd, deferred) = match cmd {
                ShellPumpCommand::ZmodemWrite(mut data) => {
                    let mut deferred: Option<ShellPumpCommand> = None;
                    while data.len() < ZMODEM_WRITE_COALESCE_CAP {
                        match pump_rx.try_recv() {
                            Ok(ShellPumpCommand::ZmodemWrite(more)) => {
                                data.extend_from_slice(&more);
                            }
                            Ok(other) => {
                                deferred = Some(other);
                                break;
                            }
                            Err(_) => break,
                        }
                    }
                    (ShellPumpCommand::ZmodemWrite(data), deferred)
                }
                other => (other, None),
            };

            let needs_post_exec_drain = matches!(
                cmd,
                ShellPumpCommand::ExecRemote { .. } | ShellPumpCommand::SessionJob(_)
            );
            if !process_one_command_sync(
                mgr,
                channel,
                message_tx,
                session_id,
                cmd,
                read_buffer,
                upload_bypass,
            ) {
                return false;
            }
            // Exec / SessionJob 与 PTY 共用同一套接字，结束后必须立刻排空
            // 通道缓冲并 rearm，不能等到下一次 socket readable 或 30s 心跳。
            if needs_post_exec_drain
                && !drain_pty_and_rearm(
                    channel,
                    read_buffer,
                    message_tx,
                    session_id,
                    upload_bypass,
                    pump_poller,
                    shell_socket,
                )
            {
                return false;
            }

            next = deferred.or_else(|| pump_rx.try_recv().ok());
        }
        true
    }

    fn process_priority_interrupt_sync(
        channel: &Arc<Mutex<Channel>>,
        message_tx: &Sender<SshMessage>,
        session_id: SshSessionId,
        data: Vec<u8>,
        read_buffer: &mut [u8; 16384],
        upload_bypass: &Arc<Mutex<Option<Arc<UploadPtyBypass>>>>,
    ) -> bool {
        let mut ch = match channel.lock() {
            Ok(g) => g,
            Err(e) => {
                log::error!("shell pump priority interrupt: channel mutex poisoned: {}", e);
                return false;
            }
        };
        if let Err(e) = SshManager::write_pty_with_drain(
            &mut *ch,
            &data,
            read_buffer,
            message_tx,
            session_id,
            upload_bypass,
        ) {
            log::error!("Priority interrupt write error: {}", e);
        }
        true
    }

    fn process_one_command_sync(
        mgr: &SshManager,
        channel: &Arc<Mutex<Channel>>,
        message_tx: &Sender<SshMessage>,
        session_id: SshSessionId,
        cmd: ShellPumpCommand,
        read_buffer: &mut [u8; 16384],
        upload_bypass: &Arc<Mutex<Option<Arc<UploadPtyBypass>>>>,
    ) -> bool {
        let __t0 = std::time::Instant::now();
        let variant = ShellPumpCommand::variant_name(&cmd);
        let (data_n, pty_seq, queue_wait_ms, input_kind) = match &cmd {
            ShellPumpCommand::PtyInput {
                seq,
                enqueued_at,
                data,
            } => (
                data.len(),
                Some(*seq),
                Some(enqueued_at.elapsed().as_millis() as u64),
                Some(super::pty_input_kind(data)),
            ),
            ShellPumpCommand::ZmodemWrite(v) => (v.len(), None, None, None),
            _ => (0, None, None, None),
        };
        let mut ch = match channel.lock() {
            Ok(g) => g,
            Err(e) => {
                log::error!("shell pump: channel mutex poisoned: {}", e);
                return false;
            }
        };
        let __t_lock = __t0.elapsed();
        let mut __stage_read = std::time::Duration::ZERO;
        let mut __stage_write = std::time::Duration::ZERO;
        if let (Some(seq), Some(wait_ms), Some(kind)) = (pty_seq, queue_wait_ms, input_kind) {
            if wait_ms >= 50 {
                log::warn!(
                    "INPUT_DEQ session={} seq={} kind={} n={} queue_wait_ms={}",
                    session_id,
                    seq,
                    kind,
                    data_n,
                    wait_ms
                );
            } else {
                log::debug!(
                    "INPUT_DEQ session={} seq={} kind={} n={} queue_wait_ms={}",
                    session_id,
                    seq,
                    kind,
                    data_n,
                    wait_ms
                );
            }
        } else if matches!(cmd, ShellPumpCommand::ZmodemWrite(_)) {
            log::debug!(
                "PUMP_CONSUME session={} variant={} data_n={}",
                session_id,
                variant,
                data_n
            );
        } else if matches!(cmd, ShellPumpCommand::ExecRemote { .. } | ShellPumpCommand::SessionJob(_))
        {
            log::warn!(
                "PUMP_BLOCK session={} variant={} (PTY input will queue behind this)",
                session_id,
                variant
            );
        }
        match cmd {
            ShellPumpCommand::PtyInput { data, seq, .. } => {
                let __s = std::time::Instant::now();
                if SshManager::pump_channel_reads(
                    &mut *ch,
                    read_buffer,
                    message_tx,
                    session_id,
                    upload_bypass,
                    None,
                )
                .is_err()
                {
                    return false;
                }
                __stage_read = __s.elapsed();
                let __s = std::time::Instant::now();
                if let Err(e) = SshManager::write_pty_with_drain(
                    &mut *ch,
                    &data,
                    read_buffer,
                    message_tx,
                    session_id,
                    upload_bypass,
                ) {
                    log::error!("Write error: {}", e);
                }
                __stage_write = __s.elapsed();
                let write_ms = __stage_write.as_millis() as u64;
                let read_ms = __stage_read.as_millis() as u64;
                if write_ms >= 20 || read_ms >= 20 || queue_wait_ms.unwrap_or(0) >= 50 {
                    log::warn!(
                        "INPUT_WRITE session={} seq={} n={} read_ms={} write_ms={} queue_wait_ms={}",
                        session_id,
                        seq,
                        data.len(),
                        read_ms,
                        write_ms,
                        queue_wait_ms.unwrap_or(0)
                    );
                } else {
                    log::debug!(
                        "INPUT_WRITE session={} seq={} n={} read_ms={} write_ms={}",
                        session_id,
                        seq,
                        data.len(),
                        read_ms,
                        write_ms
                    );
                }
            }
            ShellPumpCommand::ZmodemWrite(data) => {
                let n = data.len();
                let __s = std::time::Instant::now();
                let w = SshManager::write_pty_with_drain(
                    &mut *ch,
                    &data,
                    read_buffer,
                    message_tx,
                    session_id,
                    upload_bypass,
                );
                __stage_write = __s.elapsed();
                if let Err(e) = w {
                    log::error!(
                        "shell 泵 session={} ZmodemWrite 失败 n={} {}",
                        session_id,
                        n,
                        e
                    );
                }
            }
            ShellPumpCommand::ExecRemote { cmd, reply, timeout_ms } => {
                // 阻塞 exec 前先排空已到的 PTY 输出，避免登录横幅卡在套接字里、
                // 终端在超时窗口内表现为全黑（Windows OpenSSH + 带外 cwd 尤甚）。
                let __s = std::time::Instant::now();
                if SshManager::pump_channel_reads(
                    &mut *ch,
                    read_buffer,
                    message_tx,
                    session_id,
                    upload_bypass,
                    None,
                )
                .is_err()
                {
                    return false;
                }
                __stage_read = __s.elapsed();
                drop(ch);
                let res = match timeout_ms {
                    Some(ms) => mgr.exec_remote_with_timeout(session_id, &cmd, ms),
                    None => mgr.exec_remote(session_id, &cmd),
                };
                let _ = reply.send(res);
            }
            ShellPumpCommand::SessionJob(job) => {
                let __s = std::time::Instant::now();
                if SshManager::pump_channel_reads(
                    &mut *ch,
                    read_buffer,
                    message_tx,
                    session_id,
                    upload_bypass,
                    None,
                )
                .is_err()
                {
                    return false;
                }
                __stage_read = __s.elapsed();
                drop(ch);
                if let Some(session) = mgr.get_session(session_id) {
                    job(&session);
                } else {
                    log::warn!(
                        "shell 泵 session={} SessionJob 找不到会话，已丢弃",
                        session_id
                    );
                }
            }
        }
        let __total = __t0.elapsed();
        if __total.as_millis() as u64 >= 50 {
            log::warn!(
                "PUMP_SLOW session={} variant={} data_n={} total_ms={} lock_ms={} read_ms={} write_ms={}",
                session_id,
                variant,
                data_n,
                __total.as_millis(),
                __t_lock.as_millis(),
                __stage_read.as_millis(),
                __stage_write.as_millis(),
            );
        }
        true
    }

    #[derive(Copy, Clone, Debug, Eq, PartialEq)]
    enum InputEscState {
        None,
        Esc,
        Csi,
        Ss3,
        Osc,
        OscEsc,
    }

    fn capture_and_log_user_command(
        session_id: SshSessionId,
        data: &[u8],
        line_buf: &mut Vec<u8>,
        esc_state: &mut InputEscState,
    ) -> Vec<String> {
        let mut commands = Vec::new();
        for b in data {
            match *esc_state {
                InputEscState::Esc => {
                    *esc_state = match *b {
                        b'[' => InputEscState::Csi,
                        b'O' => InputEscState::Ss3,
                        b']' => InputEscState::Osc,
                        _ => InputEscState::None,
                    };
                    continue;
                }
                InputEscState::Csi => {
                    // CSI 结束字节范围 0x40..=0x7E，期间全部忽略（方向键、Home/End 等）
                    if (0x40..=0x7e).contains(b) {
                        *esc_state = InputEscState::None;
                    }
                    continue;
                }
                InputEscState::Ss3 => {
                    // SS3 序列通常只有一个终止字节
                    *esc_state = InputEscState::None;
                    continue;
                }
                InputEscState::Osc => {
                    if *b == 0x07 {
                        *esc_state = InputEscState::None;
                    } else if *b == 0x1b {
                        *esc_state = InputEscState::OscEsc;
                    }
                    continue;
                }
                InputEscState::OscEsc => {
                    *esc_state = if *b == b'\\' {
                        InputEscState::None
                    } else {
                        InputEscState::Osc
                    };
                    continue;
                }
                InputEscState::None => {}
            }

            match *b {
                0x1b => *esc_state = InputEscState::Esc,
                b'\r' | b'\n' => {
                    if !line_buf.is_empty() {
                        let cmd = String::from_utf8_lossy(line_buf).trim().to_string();
                        // 过滤残留控制序列碎片，避免把全屏程序内部按键当命令。
                        if !cmd.is_empty() && !cmd.contains('[') && !cmd.contains('\u{1b}') {
                            log::info!("shell input session={} cmd={}", session_id, cmd);
                            commands.push(cmd);
                        }
                        line_buf.clear();
                    }
                }
                0x08 | 0x7f => {
                    let _ = line_buf.pop();
                }
                b' '..=b'~' => line_buf.push(*b),
                _ => {}
            }
        }
        if line_buf.len() > 4096 {
            line_buf.clear();
            *esc_state = InputEscState::None;
        }
        commands
    }

    #[allow(dead_code)]
    fn process_idle_read_sync(
        channel: &Arc<Mutex<Channel>>,
        message_tx: &Sender<SshMessage>,
        session_id: SshSessionId,
        read_buffer: &mut [u8; 16384],
        upload_bypass: &Arc<Mutex<Option<Arc<UploadPtyBypass>>>>,
    ) -> bool {
        let mut ch = match channel.lock() {
            Ok(g) => g,
            Err(e) => {
                log::error!("shell pump idle: mutex poisoned: {}", e);
                return false;
            }
        };
        SshManager::pump_channel_reads(
            &mut *ch,
            read_buffer,
            message_tx,
            session_id,
            upload_bypass,
            None,
        )
        .is_ok()
    }

    #[cfg(test)]
    mod tests {
        use super::super::ShellPumpCommand;
        use std::sync::mpsc::sync_channel;
        use std::thread;
        use std::time::Duration;

        #[test]
        fn pump_command_queue_fifo_order() {
            let (tx, rx) = sync_channel::<ShellPumpCommand>(16);
            tx.send(ShellPumpCommand::PtyInput {
                seq: 1,
                enqueued_at: std::time::Instant::now(),
                data: vec![0x61],
            })
            .unwrap();
            tx.send(ShellPumpCommand::ZmodemWrite(vec![0x2a, 0x2a]))
                .unwrap();
            drop(tx);
            match rx.recv().unwrap() {
                ShellPumpCommand::PtyInput { data: v, .. } => assert_eq!(v, vec![0x61]),
                other => panic!("unexpected: {:?}", other),
            }
            match rx.recv().unwrap() {
                ShellPumpCommand::ZmodemWrite(v) => assert_eq!(v, vec![0x2a, 0x2a]),
                other => panic!("unexpected: {:?}", other),
            }
            assert!(rx.recv().is_err());
        }

        #[test]
        fn bounded_sync_pump_queue_backpressure() {
            let (tx, rx) = sync_channel::<ShellPumpCommand>(2);
            tx.send(ShellPumpCommand::PtyInput {
                seq: 1,
                enqueued_at: std::time::Instant::now(),
                data: vec![1],
            })
            .unwrap();
            tx.send(ShellPumpCommand::PtyInput {
                seq: 2,
                enqueued_at: std::time::Instant::now(),
                data: vec![2],
            })
            .unwrap();
            let tx_c = tx.clone();
            let fill = thread::spawn(move || {
                tx_c
                    .send(ShellPumpCommand::PtyInput {
                        seq: 3,
                        enqueued_at: std::time::Instant::now(),
                        data: vec![3],
                    })
                    .unwrap();
            });
            thread::sleep(Duration::from_millis(20));
            match rx.recv().unwrap() {
                ShellPumpCommand::PtyInput { data: v, .. } => assert_eq!(v, vec![1]),
                other => panic!("unexpected: {:?}", other),
            }
            match rx.recv().unwrap() {
                ShellPumpCommand::PtyInput { data: v, .. } => assert_eq!(v, vec![2]),
                other => panic!("unexpected: {:?}", other),
            }
            fill.join().unwrap();
            match rx.recv().unwrap() {
                ShellPumpCommand::PtyInput { data: v, .. } => assert_eq!(v, vec![3]),
                other => panic!("unexpected: {:?}", other),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// 端到端：按 UI 粘贴的分片方式经 `write_pty_with_drain` 写入远端 PTY 上的 `cat > file`，
    /// 逐字节比对。需本地 sshd（`MISTTERM_TEST_SSH_*`），否则 skip。
    /// 多行文本(每行 ≤4095 字节)在 2KB–1MB 都不应丢；单行 >4095 字节是 tty 行模式内核限制。
    #[test]
    fn paste_roundtrip_via_remote_pty_cat() {
        use crate::terminal::paste::{next_chunk_len, PASTE_CHUNK};
        let Some(sess) = crate::test_support::ssh_local::skip_without_sshd() else {
            return;
        };
        let (msg_tx, _msg_rx) = mpsc::channel::<SshMessage>();
        let bypass: Arc<Mutex<Option<Arc<UploadPtyBypass>>>> = Arc::new(Mutex::new(None));
        let mut rb = [0u8; 16384];
        let ascii_line = format!("{}\n", "x".repeat(79));
        let zh_line = "中文粘贴测试，混合 ASCII abc 123 😀\n";
        for (label, unit) in [("ascii", ascii_line.as_str()), ("zh", zh_line)] {
            for size in [2048usize, 4096, 5120, 8192, 102_400, 1_048_576] {
                let mut body = unit.repeat(size / unit.len() + 1);
                while body.len() > size || !body.is_char_boundary(body.len()) {
                    body.pop();
                }
                if !body.ends_with('\n') {
                    body.push('\n');
                }
                let remote = format!("/tmp/mistterm_paste_{}_{}", label, size);
                let mut ch = sess.channel_session().expect("channel");
                ch.request_pty("xterm", None, Some((120, 40, 0, 0))).expect("pty");
                ch.exec(&format!("stty -echo; cat > {}", remote)).expect("exec");
                std::thread::sleep(Duration::from_millis(300));
                let mut rest = body.as_bytes();
                while !rest.is_empty() {
                    let n = next_chunk_len(rest, PASTE_CHUNK);
                    SshManager::write_pty_with_drain(&mut ch, &rest[..n], &mut rb, &msg_tx, 1, &bypass)
                        .expect("write");
                    rest = &rest[n..];
                }
                SshManager::write_pty_with_drain(&mut ch, b"\x04", &mut rb, &msg_tx, 1, &bypass).unwrap();
                ch.send_eof().ok();
                let mut sink = Vec::new();
                let _ = ch.read_to_end(&mut sink);
                ch.wait_close().ok();
                let got = crate::test_support::ssh_local::exec_remote(&sess, &format!("cat {0}; rm -f {0}", remote))
                    .unwrap_or_default();
                eprintln!("paste {} {}B -> {}B", label, body.len(), got.len());
                assert_eq!(got.len(), body.len(), "{} {}B length mismatch", label, size);
                assert!(got == body, "{} {}B content mismatch", label, size);
            }
        }
    }


    /// 真实场景：~50KB「一行一条 INSERT」的 SQL，经 MistTerm 粘贴路径写入远端 vim 并 :w。
    #[test]
    fn paste_sql_into_remote_vim_with_bracketed_paste() {
        use crate::terminal::paste::{build_paste_payload, next_chunk_len, PASTE_CHUNK};
        use std::io::Read;
        let Some(sess) = crate::test_support::ssh_local::skip_without_sshd() else {
            return;
        };
        let mut sql = String::new();
        for i in 0..400 {
            sql.push_str(&format!(
                "INSERT INTO orders (id,user_id,amount,created_at,note) VALUES ({},'{}','{:.2}','2026-10-20 12:00:00','note-{}-abcdefghijklmnopqrstuvwxyz');\n",
                i,
                i % 97,
                (i as f64) * 1.23,
                i,
            ));
        }
        assert!(sql.len() > 30_000 && sql.len() < 100_000);
        assert!(sql.lines().all(|l| l.len() < 200));

        let remote = format!("/tmp/mistterm_vim_sql_{}", std::process::id());
        {
            let s2 = crate::test_support::ssh_local::connect_local_sshd().expect("ssh2");
            let _ = crate::test_support::ssh_local::exec_remote(&s2, &format!("rm -f {remote}"));
        }

        let (msg_tx, msg_rx) = mpsc::channel::<SshMessage>();
        let bypass: Arc<Mutex<Option<Arc<UploadPtyBypass>>>> = Arc::new(Mutex::new(None));
        let mut rb = [0u8; 16384];

        let mut ch = sess.channel_session().expect("channel");
        ch.request_pty("xterm-256color", None, Some((120, 40, 0, 0)))
            .expect("pty");
        ch.exec(&format!(
            "export TERM=xterm-256color; vim -N -c 'set noswapfile fileformat=unix' {remote}"
        ))
        .expect("vim");
        sess.set_blocking(false);

        let mut saw_bp = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        let mut collected = Vec::new();
        while std::time::Instant::now() < deadline {
            match ch.read(&mut rb) {
                Ok(0) => break,
                Ok(n) => {
                    collected.extend_from_slice(&rb[..n]);
                    if collected.windows(5).any(|w| w == b"2004h") {
                        saw_bp = true;
                        break;
                    }
                }
                Err(e) if SshManager::is_retryable_read_error(&e) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
        assert!(saw_bp, "vim should request bracketed paste with xterm-256color");
        while msg_rx.try_recv().is_ok() {}

        SshManager::write_pty_with_drain(&mut ch, b"i", &mut rb, &msg_tx, 1, &bypass)
            .expect("enter insert");
        std::thread::sleep(Duration::from_millis(200));

        let payload = build_paste_payload(&sql, true);
        let mut rest = payload.as_slice();
        while !rest.is_empty() {
            let n = next_chunk_len(rest, PASTE_CHUNK);
            SshManager::write_pty_with_drain(&mut ch, &rest[..n], &mut rb, &msg_tx, 1, &bypass)
                .expect("paste chunk");
            rest = &rest[n..];
            std::thread::sleep(Duration::from_millis(5));
            while msg_rx.try_recv().is_ok() {}
        }
        std::thread::sleep(Duration::from_millis(800));
        SshManager::write_pty_with_drain(&mut ch, b"\x1b", &mut rb, &msg_tx, 1, &bypass).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        SshManager::write_pty_with_drain(&mut ch, b":w!\n", &mut rb, &msg_tx, 1, &bypass).unwrap();
        std::thread::sleep(Duration::from_millis(1200));
        SshManager::write_pty_with_drain(&mut ch, b":q!\n", &mut rb, &msg_tx, 1, &bypass).unwrap();
        std::thread::sleep(Duration::from_millis(1000));
        let _ = ch.close();

        let s2 = crate::test_support::ssh_local::connect_local_sshd().expect("ssh2");
        let got = crate::test_support::ssh_local::exec_remote(
            &s2,
            &format!("cat {remote}; rm -f {remote}"),
        )
        .unwrap_or_default();
        let got_n = if got.ends_with("\n\n") {
            got[..got.len() - 1].to_string()
        } else {
            got
        };
        eprintln!("vim sql paste: sql={}B got={}B", sql.len(), got_n.len());
        assert_eq!(got_n, sql, "vim-saved SQL must match paste");
    }

    /// 对照：不包 bracketed paste、normal 模式粘贴 → 首字符被当成 vim 命令（main 行为）。
    #[test]
    fn paste_sql_vim_normal_mode_without_bp_loses_first_char() {
        use crate::terminal::paste::{next_chunk_len, PASTE_CHUNK};
        use std::io::Read;
        let Some(sess) = crate::test_support::ssh_local::skip_without_sshd() else {
            return;
        };
        let mut sql = String::new();
        for i in 0..80 {
            sql.push_str(&format!("INSERT INTO t VALUES ({i},'x');\n"));
        }
        let remote = format!("/tmp/mistterm_vim_nobp_{}", std::process::id());
        {
            let s2 = crate::test_support::ssh_local::connect_local_sshd().expect("ssh2");
            let _ = crate::test_support::ssh_local::exec_remote(&s2, &format!("rm -f {remote}"));
        }
        let (msg_tx, msg_rx) = mpsc::channel::<SshMessage>();
        let bypass: Arc<Mutex<Option<Arc<UploadPtyBypass>>>> = Arc::new(Mutex::new(None));
        let mut rb = [0u8; 16384];
        let mut ch = sess.channel_session().unwrap();
        ch.request_pty("xterm-256color", None, Some((120, 40, 0, 0))).unwrap();
        ch.exec(&format!(
            "export TERM=xterm-256color; vim -N -c 'set noswapfile fileformat=unix' {remote}"
        ))
        .unwrap();
        sess.set_blocking(false);
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            match ch.read(&mut rb) {
                Ok(n) if n > 0 && rb[..n].windows(5).any(|w| w == b"2004h") => break,
                Err(e) if SshManager::is_retryable_read_error(&e) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        while msg_rx.try_recv().is_ok() {}
        let mut rest = sql.as_bytes();
        while !rest.is_empty() {
            let n = next_chunk_len(rest, PASTE_CHUNK);
            SshManager::write_pty_with_drain(&mut ch, &rest[..n], &mut rb, &msg_tx, 1, &bypass)
                .unwrap();
            rest = &rest[n..];
            std::thread::sleep(Duration::from_millis(5));
            while msg_rx.try_recv().is_ok() {}
        }
        std::thread::sleep(Duration::from_millis(500));
        SshManager::write_pty_with_drain(&mut ch, b"\x1b:w!\n", &mut rb, &msg_tx, 1, &bypass)
            .unwrap();
        std::thread::sleep(Duration::from_millis(800));
        SshManager::write_pty_with_drain(&mut ch, b":q!\n", &mut rb, &msg_tx, 1, &bypass)
            .unwrap();
        std::thread::sleep(Duration::from_millis(800));
        let _ = ch.close();
        let s2 = crate::test_support::ssh_local::connect_local_sshd().expect("ssh2");
        let got = crate::test_support::ssh_local::exec_remote(
            &s2,
            &format!("cat {remote}; rm -f {remote}"),
        )
        .unwrap_or_default();
        let got_n = if got.ends_with("\n\n") {
            got[..got.len() - 1].to_string()
        } else {
            got
        };
        eprintln!(
            "no-bp normal got prefix: {:?}",
            &got_n.chars().take(30).collect::<String>()
        );
        assert!(
            got_n.starts_with("NSERT"),
            "without bracketed paste in normal mode, leading I is eaten as a vim command; got {:?}",
            got_n.chars().take(40).collect::<String>()
        );
    }

    fn manager_new_drops_cleanly() {
        let (mgr, _rx) = super::SshManager::new();
        drop(mgr);
    }

    /// 在独立线程里跑 `f`，`dur` 内完成返回 true；否则（被阻塞）返回 false。
    fn completes_within<F: FnOnce() + Send + 'static>(dur: Duration, f: F) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            f();
            let _ = tx.send(());
        });
        rx.recv_timeout(dur).is_ok()
    }

    /// 接收端三件套：`(pump_rx, interrupt_rx, resize_rx)`。持有它们即可让对应通道保持连通；
    /// **不去读** `resize_rx` 就等于模拟「shell 泵卡在阻塞读、没排空 resize 队列」。
    type SessionReceivers = (
        Receiver<ShellPumpCommand>,
        Receiver<Vec<u8>>,
        Receiver<(u32, u32)>,
    );

    /// 构造一个与真实 shell 会话同构（同样的有界 `sync_channel` 容量）的句柄 + 其接收端。
    fn new_session_handle(session_id: SshSessionId) -> (SshSessionHandle, SessionReceivers) {
        let (pump_tx, pump_rx) = sync_channel::<ShellPumpCommand>(SHELL_PUMP_QUEUE_CAP);
        let (interrupt_tx, interrupt_rx) = sync_channel::<Vec<u8>>(8);
        let (resize_tx, resize_rx) = sync_channel::<(u32, u32)>(RESIZE_QUEUE_CAP);
        let handle = SshSessionHandle {
            session_id,
            pump_tx,
            interrupt_tx,
            resize_tx,
            upload_bypass_slot: Arc::new(Mutex::new(None)),
            pump_poller: Arc::new(polling::Poller::new().expect("poller for test")),
        };
        (handle, (pump_rx, interrupt_rx, resize_rx))
    }

    /// 在 [`new_session_handle`] 基础上把 resize / interrupt 队列**预填满**，
    /// 且接收端一直不排空（模拟 shell 泵卡在阻塞读）。
    fn handle_with_full_queues() -> (SshSessionHandle, SessionReceivers) {
        let (handle, rxs) = new_session_handle(0);
        for _ in 0..RESIZE_QUEUE_CAP {
            handle.resize_tx.try_send((80, 24)).expect("prefill resize queue");
        }
        for _ in 0..8 {
            handle
                .interrupt_tx
                .try_send(vec![0x03])
                .expect("prefill interrupt queue");
        }
        (handle, rxs)
    }

    // 回归防护：切换主机 tab 时 UI 线程会调 `resize_pty`。若该会话的 shell 泵正卡在阻塞读、
    // 没排空 resize 队列，阻塞版 `send` 会把 UI 线程 park 在满队列上导致整界面冻死
    // （sample 主线程栈：SyncSender::send → _pthread_cond_wait）。这里要求它满队列时**立即返回**。
    #[test]
    fn resize_pty_does_not_block_when_queue_full() {
        let (handle, keep) = handle_with_full_queues();
        let finished = completes_within(Duration::from_secs(2), move || {
            let _ = handle.resize_pty(100, 40);
            drop(keep);
        });
        assert!(
            finished,
            "resize_pty blocked on a full queue — UI-thread freeze regression (use try_send)"
        );
    }

    #[test]
    fn send_priority_interrupt_does_not_block_when_queue_full() {
        let (handle, keep) = handle_with_full_queues();
        let finished = completes_within(Duration::from_secs(2), move || {
            let _ = handle.send_priority_interrupt(vec![0x03]);
            drop(keep);
        });
        assert!(
            finished,
            "send_priority_interrupt blocked on a full queue — UI-thread freeze regression (use try_send)"
        );
    }

    /// 端到端场景回归：**在两台主机的 tab 之间切换，而目标主机的 shell 泵正卡在阻塞读**。
    ///
    /// 切到某个终端 tab 会让它重新变可见、尺寸重算，UI 线程随即对该会话连发多次
    /// `resize_pty()`（响应式布局 / 拖拽 / 最大化都会连发）。若该会话的泵此刻卡在阻塞
    /// 网络读、没排空 `resize_rx`，有界队列（`RESIZE_QUEUE_CAP`）很快填满：
    /// 旧代码用阻塞 `send`，第 `RESIZE_QUEUE_CAP+1` 次就把 UI 线程 park 在同步队列上
    /// → **整界面在切 tab 时冻死**（对应用户 macOS `sample` 主线程栈
    /// `SyncSender::send → _pthread_cond_wait`）。
    ///
    /// 本用例还原该场景：主机 A 的泵健康（有后台线程持续排空），主机 B 的泵卡住
    /// （接收端一直不读）。模拟「切到 B 的 tab」时 UI 线程对 B 连发远超队列容量的 resize，
    /// 断言 UI 线程**全程不阻塞**。若把 `resize_pty` 改回阻塞 `send`，本用例会超时失败。
    #[test]
    fn switching_to_tab_whose_pump_is_stuck_does_not_freeze_ui() {
        // 主机 A：泵健康——起一个线程持续排空它的 resize 队列。
        let (host_a, a_rxs) = new_session_handle(0);
        let a_pump = std::thread::spawn(move || {
            let (_pump_rx, _int_rx, resize_rx) = a_rxs;
            while resize_rx.recv_timeout(Duration::from_millis(50)).is_ok() {}
        });

        // 主机 B：泵卡在阻塞读——接收端一直不读（drop 会断开通道，故必须持有到调用结束）。
        let (host_b, b_rxs) = new_session_handle(1);

        // 模拟一次「切到 B 的 tab」：UI 线程对 B 连发远超队列容量（16）的 resize，
        // 顺带切回 A 也发几次。全部必须在超时内完成 —— 即 UI 线程不被冻住。
        let finished = completes_within(Duration::from_secs(3), move || {
            for i in 0..(RESIZE_QUEUE_CAP as u32 * 4) {
                let _ = host_b.resize_pty(80 + i % 5, 24 + i % 3);
            }
            for _ in 0..8 {
                let _ = host_a.resize_pty(100, 40);
            }
            drop(b_rxs); // 调用结束后再断开 B 的通道
        });

        assert!(
            finished,
            "switching to a tab whose pump is stuck froze the UI thread — resize_pty must be non-blocking"
        );
        let _ = a_pump.join();
    }

    /// 一个 libssh2 内部锁被长期占住的会话：阻塞握手连到一个只 accept、从不回 banner 的服务端。
    /// drop 返回的 `TcpStream`（服务端一侧）后握手失败、锁释放。
    fn session_with_inner_lock_held() -> (ssh2::Session, std::net::TcpStream) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::net::TcpStream::connect(addr).unwrap();
        let (server_side, _) = listener.accept().unwrap();
        let mut session = ssh2::Session::new().unwrap();
        session.set_tcp_stream(client);
        session.set_blocking(true);
        let mut hs = session.clone();
        std::thread::spawn(move || {
            let _ = hs.handshake();
        });
        std::thread::sleep(Duration::from_millis(200));
        (session, server_side)
    }

    fn manager_with_stuck_session(id: SshSessionId) -> (SshManager, std::net::TcpStream) {
        let (mgr, _rx) = SshManager::new();
        let (session, server_side) = session_with_inner_lock_held();
        mgr.sessions
            .lock()
            .unwrap()
            .insert(id, SshClient::with_session_for_test(session));
        (mgr, server_side)
    }

    // 回归：某台主机网络卡住时，对它的 keepalive 不能占着全局 `sessions` 锁，
    // 否则其它会话的泵线程、UI 线程取 session 时全被连带卡死。
    #[test]
    fn keepalive_on_stuck_session_does_not_hold_global_lock() {
        let (mgr, server_side) = manager_with_stuck_session(7);
        let ka = mgr.clone();
        let ka_thread = std::thread::spawn(move || ka.tick_session_keepalive(7));
        std::thread::sleep(Duration::from_millis(200));

        let probe = mgr.clone();
        let unblocked = completes_within(Duration::from_secs(1), move || {
            let _ = probe.session_count();
        });
        drop(server_side);
        let _ = ka_thread.join();
        assert!(
            unblocked,
            "tick_session_keepalive held the global sessions lock while blocked on one session"
        );
    }

    #[test]
    fn open_shell_on_stuck_session_does_not_hold_global_lock() {
        let (mgr, server_side) = manager_with_stuck_session(8);
        let opener = mgr.clone();
        let open_thread = std::thread::spawn(move || {
            let _ = opener.start_interactive_shell(8, 80, 24);
        });
        std::thread::sleep(Duration::from_millis(200));

        let probe = mgr.clone();
        let unblocked = completes_within(Duration::from_secs(1), move || {
            let _ = probe.session_count();
        });
        drop(server_side);
        let _ = open_thread.join();
        assert!(
            unblocked,
            "start_interactive_shell held the global sessions lock while opening a channel"
        );
    }

    // ---------------- #423 后继：polling Oneshot rearm 回归（仅 Unix 编译） ----------------

    /// #423 修复回归：`polling` v3 默认 Oneshot —— 第一次 readable 事件送达后
    /// 注册即失效，必须 modify() rearm，否则同一 fd 后续数据不再唤醒。
    /// 用 UnixStream socket pair 模拟 SSH socket；写两段数据，验证 rearm 后
    /// 第二次 wait 能再醒并读出。用 #[cfg(unix)] 保证非 Unix 平台不编译本测试，
    /// 而不是靠运行时 `if cfg!(){return;}` 假装通过。
    #[cfg(unix)]
    #[test]
    fn oneshot_readable_needs_rearm_for_second_wakeup() {
        use std::io::{Read, Write};
        use std::num::NonZeroUsize;
        use std::os::fd::{AsRawFd, BorrowedFd};
        use std::os::unix::net::UnixStream;

        let poller = polling::Poller::new().expect("poller");
        let mut events = polling::Events::with_capacity(NonZeroUsize::new(1).unwrap());
        let (mut reader, mut writer) = UnixStream::pair().expect("socket pair");
        reader.set_nonblocking(true).expect("set_nonblocking");
        let raw = reader.as_raw_fd();

        // SAFETY：reader 在本函数作用域内存活，覆盖注册期；与 add 同源同生命周期。
        unsafe {
            poller
                .add(raw, polling::Event::readable(PUMP_POLL_SOCKET_KEY))
                .expect("add");
        }

        // 第一段数据：事件送达，读出。
        writer.write_all(b"first").expect("write 1");
        events.clear(); // wait 会追加而非覆盖；复用前必须清空
        poller
            .wait(&mut events, Some(Duration::from_secs(2)))
            .expect("wait 1");
        assert!(events.iter().any(|ev| ev.key == PUMP_POLL_SOCKET_KEY));
        let mut buf = [0u8; 16];
        let n = reader.read(&mut buf).expect("read 1");
        assert_eq!(&buf[..n], b"first");

        // Oneshot 事件已被消费；rearm（对应 shell_pump_rearm_readable 的借用写法）。
        // SAFETY：reader 仍存活，借用有效至函数末。
        let borrowed = unsafe { BorrowedFd::borrow_raw(raw) };
        poller
            .modify(borrowed, polling::Event::readable(PUMP_POLL_SOCKET_KEY))
            .expect("modify/rearm");

        // 第二段数据：rearm 后应再次唤醒。
        writer.write_all(b"second").expect("write 2");
        // capacity=1 时若不清空，wait 1 留下的 1 条会占满缓冲，spare_capacity=0，
        // epoll_wait(maxevents=0) 返回 EINVAL（Os 22）——必须 clear 后再 wait。
        events.clear();
        poller
            .wait(&mut events, Some(Duration::from_secs(2)))
            .expect("wait 2");
        assert!(
            events.iter().any(|ev| ev.key == PUMP_POLL_SOCKET_KEY),
            "rearm 后第二段数据应再次唤醒（#423 readable rearm 回归）"
        );
        let n = reader.read(&mut buf).expect("read 2");
        assert_eq!(&buf[..n], b"second");

        // delete 必须在 reader drop 前成对调用。
        poller.delete(borrowed).expect("delete");
    }

    /// `shell_pump_rearm_readable` 失败不可静默：polling 3.11 的 modify 对未注册
    /// fd 必须返回 Err（对应会话已关闭 / 句柄失效路径），由调用方走 Disconnected
    /// 清理而非吞错假死。用 UnixStream 验证底层 modify 错误路径；#[cfg(unix)]
    /// 保证非 Unix 平台不编译本测试。
    #[cfg(unix)]
    #[test]
    fn rearm_readable_failure_is_visible_not_silent() {
        use std::os::fd::{AsRawFd, BorrowedFd};
        use std::os::unix::net::UnixStream;

        let poller = polling::Poller::new().expect("poller");
        let (reader, _writer) = UnixStream::pair().expect("socket pair");
        // SAFETY：reader 存活覆盖借用；未 add 过，.modify 应返回 Err（注册不存在）。
        let borrowed = unsafe { BorrowedFd::borrow_raw(reader.as_raw_fd()) };
        let res = poller.modify(borrowed, polling::Event::readable(PUMP_POLL_SOCKET_KEY));
        assert!(res.is_err(), "modify on unregistered fd must be an error");
    }

    /// #258 回归：打开监控会触发布局 → PTY resize，随后仍应能经 shell 泵 `ExecRemote` 采集。
    /// 需本地 sshd（`MISTTERM_TEST_SSH_*`，含本机 mock `127.0.0.1:2222`），否则 skip。
    #[test]
    fn monitor_collect_survives_pty_resize_against_local_sshd() {
        let Some(sess) = crate::test_support::ssh_local::skip_without_sshd() else {
            return;
        };
        sess.set_blocking(false);
        let (mgr, _msg_rx) = SshManager::new();
        let sid = 258usize;
        mgr.sessions
            .lock()
            .unwrap()
            .insert(sid, SshClient::with_session_for_test(sess));
        let handle = mgr
            .start_interactive_shell(sid, 80, 24)
            .expect("start_interactive_shell");
        std::thread::sleep(Duration::from_millis(250));
        // Simulate opening the monitor dock (narrower terminal → resize).
        handle.resize_pty(120, 40).expect("resize");
        std::thread::sleep(Duration::from_millis(200));
        let rx = handle
            .enqueue_remote_exec(crate::monitor::Monitor::COLLECT_CMD)
            .expect("enqueue collect");
        let raw = rx
            .recv_timeout(Duration::from_secs(15))
            .expect("collect reply timed out")
            .expect("collect exec failed");
        assert!(
            raw.contains("---CPU---") && raw.contains("---DF---"),
            "unexpected collect output: {}",
            raw.chars().take(200).collect::<String>()
        );
        // Pump must still accept work after resize + exec.
        let rx2 = handle
            .enqueue_remote_exec("echo pump-alive")
            .expect("enqueue after collect");
        let out2 = rx2
            .recv_timeout(Duration::from_secs(8))
            .expect("second reply timed out")
            .expect("second exec failed");
        assert!(
            out2.contains("pump-alive"),
            "pump died after resize/collect: {out2}"
        );
    }

    /// #494：只把 ZmodemWrite 送进队列、不 notify，泵会一直停在 poll.wait，
    /// 表现为上传要靠回车（send_input 会 notify）才继续。
    #[test]
    fn zmodem_write_without_notify_does_not_wake_poll_wait() {
        use std::num::NonZeroUsize;
        let poller = polling::Poller::new().expect("poller");
        let (tx, rx) = sync_channel::<ShellPumpCommand>(8);
        tx.send(ShellPumpCommand::ZmodemWrite(vec![0x2a, 0x2a]))
            .expect("enqueue without notify");
        let mut events = polling::Events::with_capacity(NonZeroUsize::new(1).unwrap());
        let started = Instant::now();
        poller
            .wait(&mut events, Some(Duration::from_millis(80)))
            .expect("wait");
        assert!(
            started.elapsed() >= Duration::from_millis(50),
            "raw ZmodemWrite must not wake poll.wait; elapsed={:?}",
            started.elapsed()
        );
        match rx.try_recv() {
            Ok(ShellPumpCommand::ZmodemWrite(v)) => assert_eq!(v, vec![0x2a, 0x2a]),
            other => panic!("expected queued ZmodemWrite, got {other:?}"),
        }
    }

    /// #494：上传路径入队后必须 notify，这样不按回车也能立刻唤醒泵把数据写出。
    #[test]
    fn enqueue_zmodem_write_wakes_poll_wait_without_keypress() {
        use std::num::NonZeroUsize;
        let poller = polling::Poller::new().expect("poller");
        let (tx, rx) = sync_channel::<ShellPumpCommand>(8);
        enqueue_zmodem_write(&tx, &poller, vec![0x18, 0x42]).expect("enqueue+notify");
        let mut events = polling::Events::with_capacity(NonZeroUsize::new(1).unwrap());
        let started = Instant::now();
        poller
            .wait(&mut events, Some(Duration::from_secs(2)))
            .expect("wait");
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "enqueue_zmodem_write must wake poll.wait without a keypress; elapsed={:?}",
            started.elapsed()
        );
        match rx.try_recv() {
            Ok(ShellPumpCommand::ZmodemWrite(v)) => assert_eq!(v, vec![0x18, 0x42]),
            other => panic!("expected queued ZmodemWrite, got {other:?}"),
        }
    }

    /// #423 回归：interrupt / resize 旁路队列只 try_send、不 notify 时，
    /// 泵会停在 poll.wait（取消传输或只拉窗口、不按键就会卡住）。
    #[test]
    fn interrupt_or_resize_without_notify_does_not_wake_poll_wait() {
        use std::num::NonZeroUsize;

        let poller = polling::Poller::new().expect("poller");
        let (interrupt_tx, interrupt_rx) = sync_channel::<Vec<u8>>(8);
        interrupt_tx
            .try_send(vec![0x18, 0x03])
            .expect("enqueue interrupt without notify");
        let mut events = polling::Events::with_capacity(NonZeroUsize::new(1).unwrap());
        let started = Instant::now();
        poller
            .wait(&mut events, Some(Duration::from_millis(80)))
            .expect("wait");
        assert!(
            started.elapsed() >= Duration::from_millis(50),
            "raw interrupt enqueue must not wake poll.wait; elapsed={:?}",
            started.elapsed()
        );
        assert_eq!(
            interrupt_rx.try_recv().expect("queued interrupt"),
            vec![0x18, 0x03]
        );

        let poller = polling::Poller::new().expect("poller");
        let (resize_tx, resize_rx) = sync_channel::<(u32, u32)>(8);
        resize_tx
            .try_send((100, 40))
            .expect("enqueue resize without notify");
        let mut events = polling::Events::with_capacity(NonZeroUsize::new(1).unwrap());
        let started = Instant::now();
        poller
            .wait(&mut events, Some(Duration::from_millis(80)))
            .expect("wait");
        assert!(
            started.elapsed() >= Duration::from_millis(50),
            "raw resize enqueue must not wake poll.wait; elapsed={:?}",
            started.elapsed()
        );
        assert_eq!(resize_rx.try_recv().expect("queued resize"), (100, 40));
    }

    /// 取消 ZMODEM（send_priority_interrupt）入队后必须 notify，不按键也能立刻唤醒泵。
    #[test]
    fn send_priority_interrupt_wakes_poll_wait_without_keypress() {
        use std::num::NonZeroUsize;
        let (handle, (_pump_rx, interrupt_rx, _resize_rx)) = new_session_handle(0);
        handle
            .send_priority_interrupt(vec![0x18, 0x03])
            .expect("interrupt+notify");
        let mut events = polling::Events::with_capacity(NonZeroUsize::new(1).unwrap());
        let started = Instant::now();
        handle
            .pump_poller
            .wait(&mut events, Some(Duration::from_secs(2)))
            .expect("wait");
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "send_priority_interrupt must wake poll.wait without a keypress; elapsed={:?}",
            started.elapsed()
        );
        assert_eq!(
            interrupt_rx.try_recv().expect("queued interrupt"),
            vec![0x18, 0x03]
        );
    }

    /// 窗口缩放（resize_pty）入队后必须 notify，只拉窗口、不按键也能立刻唤醒泵。
    #[test]
    fn resize_pty_wakes_poll_wait_without_keypress() {
        use std::num::NonZeroUsize;
        let (handle, (_pump_rx, _interrupt_rx, resize_rx)) = new_session_handle(0);
        handle.resize_pty(100, 40).expect("resize+notify");
        let mut events = polling::Events::with_capacity(NonZeroUsize::new(1).unwrap());
        let started = Instant::now();
        handle
            .pump_poller
            .wait(&mut events, Some(Duration::from_secs(2)))
            .expect("wait");
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "resize_pty must wake poll.wait without a keypress; elapsed={:?}",
            started.elapsed()
        );
        assert_eq!(resize_rx.try_recv().expect("queued resize"), (100, 40));
    }
}
