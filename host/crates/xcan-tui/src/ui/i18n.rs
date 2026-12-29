//! Bilingual UI text (English and Chinese) and system locale detection.
//!
//! All UI strings live in [`Text`] and the formatting methods on [`Lang`].
//! Adding a field to [`Text`] or a variant to [`Lang`] without updating both
//! languages fails to compile.

use std::env;

use clap::ValueEnum;
use xcan_core::CanState;
use xcan_core::capture::CaptureFormat;
use xcan_core::session::SessionState;

/// CLI language selector (`--lang`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum LangArg {
    #[default]
    Auto,
    En,
    Zh,
}

/// Resolved UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Zh,
}

impl Lang {
    /// Resolve the UI language from the CLI flag and system locale.
    pub fn resolve(arg: LangArg) -> Self {
        match arg {
            LangArg::En => Self::En,
            LangArg::Zh => Self::Zh,
            LangArg::Auto => Self::detect_system(),
        }
    }

    fn detect_system() -> Self {
        let lc_all = env::var("LC_ALL").ok();
        let lc_messages = env::var("LC_MESSAGES").ok();
        let lang = env::var("LANG").ok();
        #[cfg(any(windows, target_os = "macos"))]
        let os_locale = sys_locale::get_locale();
        #[cfg(not(any(windows, target_os = "macos")))]
        let os_locale: Option<String> = None;

        Self::detect_from_sources(
            lc_all.as_deref(),
            lc_messages.as_deref(),
            lang.as_deref(),
            os_locale.as_deref(),
        )
    }

    /// Pure locale resolution for unit testing without mutating process env vars.
    ///
    /// Priority on POSIX: `LC_ALL` > `LC_MESSAGES` > `LANG`.
    /// When none of those environment variables are set (normal on Windows),
    /// falls back to `os_locale`.
    pub fn detect_from_sources(
        lc_all: Option<&str>,
        lc_messages: Option<&str>,
        lang: Option<&str>,
        os_locale: Option<&str>,
    ) -> Self {
        for candidate in [lc_all, lc_messages, lang] {
            if let Some(value) = candidate.map(str::trim).filter(|value| !value.is_empty()) {
                return if is_chinese_locale(value) {
                    Self::Zh
                } else {
                    Self::En
                };
            }
        }
        if let Some(value) = os_locale.map(str::trim).filter(|value| !value.is_empty())
            && is_chinese_locale(value)
        {
            return Self::Zh;
        }
        Self::En
    }

    /// Static string catalog for this language.
    pub const fn text(self) -> &'static Text {
        match self {
            Self::En => &EN,
            Self::Zh => &ZH,
        }
    }

    pub const fn session_state(self, state: SessionState) -> &'static str {
        match (self, state) {
            (Self::En, SessionState::Opening) => "OPENING",
            (Self::En, SessionState::Running) => "RUNNING",
            (Self::En, SessionState::BusOff) => "BUS-OFF",
            (Self::En, SessionState::Stopped) => "STOPPED",
            (Self::En, SessionState::Disconnected) => "DISCONNECTED",
            (Self::En, SessionState::Failed) => "FAILED",
            (Self::En, SessionState::Closed) => "CLOSED",
            (Self::Zh, SessionState::Opening) => "正在打开",
            (Self::Zh, SessionState::Running) => "运行中",
            (Self::Zh, SessionState::BusOff) => "Bus-Off",
            (Self::Zh, SessionState::Stopped) => "已停止",
            (Self::Zh, SessionState::Disconnected) => "已断开",
            (Self::Zh, SessionState::Failed) => "打开失败",
            (Self::Zh, SessionState::Closed) => "已关闭",
        }
    }

    pub const fn can_state(self, state: Option<CanState>) -> &'static str {
        match (self, state) {
            (_, Some(CanState::ErrorActive)) => "Error-Active",
            (_, Some(CanState::ErrorWarning)) => "Error-Warning",
            (_, Some(CanState::ErrorPassive)) => "Error-Passive",
            (_, Some(CanState::BusOff)) => "Bus-Off",
            (Self::En, Some(CanState::Stopped)) => "Stopped",
            (Self::Zh, Some(CanState::Stopped)) => "已停止",
            (Self::En, None) => "Unknown",
            (Self::Zh, None) => "未知",
        }
    }

    pub const fn capture_format(self, format: CaptureFormat) -> &'static str {
        let _ = self;
        match format {
            CaptureFormat::Csv => "CSV",
            CaptureFormat::Jsonl => "JSONL",
            CaptureFormat::Candump => "candump",
        }
    }

    pub fn terminal_too_small(self, width: u16, height: u16, min_w: u16, min_h: u16) -> String {
        match self {
            Self::En => format!(
                "Terminal too small ({width}x{height}). Resize to at least {min_w}x{min_h}, or press q to quit."
            ),
            Self::Zh => format!(
                "终端窗口过小（当前 {width}x{height}），请调整至至少 {min_w}x{min_h}，或按 q 退出。"
            ),
        }
    }

    pub fn recording_written(self, frames: u64) -> String {
        match self {
            Self::En => format!("Stopped ({frames} frames)"),
            Self::Zh => format!("已停止（写入 {frames} 帧）"),
        }
    }

    pub fn overwrite_prompt(self, path: &str) -> String {
        match self {
            Self::En => format!("File already exists:\n{path}\n\nOverwrite existing file?"),
            Self::Zh => format!("文件已存在：\n{path}\n\n是否覆盖已有文件？"),
        }
    }

    pub fn start_job_prompt(self, frame: &str, period_ms: u64, count: Option<u64>) -> String {
        match (self, count) {
            (Self::En, Some(n)) => {
                format!("Start periodic transmission?\n{frame} every {period_ms} ms (count: {n})")
            }
            (Self::En, None) => {
                format!("Start periodic transmission?\n{frame} every {period_ms} ms (continuous)")
            }
            (Self::Zh, Some(n)) => {
                format!("确认启动周期发送？\n{frame} 每 {period_ms} ms（共 {n} 次）")
            }
            (Self::Zh, None) => {
                format!("确认启动周期发送？\n{frame} 每 {period_ms} ms（持续发送）")
            }
        }
    }

    pub fn quitting_status(self, bus_closed: bool, rec_pending: bool, remaining_ms: u64) -> String {
        let secs = remaining_ms.div_ceil(1000);
        match self {
            Self::En => format!(
                "Shutting down cleanly...\nBus: {}\nRecording: {}\nTimeout in ~{secs}s (Ctrl-C again to force exit)",
                if bus_closed { "closed" } else { "closing..." },
                if rec_pending { "flushing..." } else { "done" }
            ),
            Self::Zh => format!(
                "正在安全退出...\n总线：{}\n录制：{}\n最长等待约 {secs}s（再次按 Ctrl-C 强制退出）",
                if bus_closed {
                    "已关闭"
                } else {
                    "关闭中..."
                },
                if rec_pending {
                    "刷盘中..."
                } else {
                    "已完成"
                }
            ),
        }
    }

    pub fn err_invalid_id(self, extended: bool) -> &'static str {
        match (self, extended) {
            (Self::En, false) => "Invalid standard ID (hex 0x000..=0x7FF)",
            (Self::En, true) => "Invalid extended ID (hex 0x00000000..=0x1FFFFFFF)",
            (Self::Zh, false) => "标准帧 ID 无效（十六进制 0x000..=0x7FF）",
            (Self::Zh, true) => "扩展帧 ID 无效（十六进制 0x00000000..=0x1FFFFFFF）",
        }
    }

    pub fn err_invalid_hex_payload(self, fd: bool) -> &'static str {
        match (self, fd) {
            (Self::En, false) => "Invalid hex data (even hex digits, 0..=8 bytes)",
            (Self::En, true) => {
                "Invalid CAN FD hex data (0..=8, 12, 16, 20, 24, 32, 48, or 64 bytes)"
            }
            (Self::Zh, false) => "十六进制数据无效（需偶数位十六进制字符，0..=8 字节）",
            (Self::Zh, true) => {
                "CAN FD 数据无效（长度须为 0..=8、12、16、20、24、32、48 或 64 字节）"
            }
        }
    }

    pub fn err_invalid_rtr_dlc(self) -> &'static str {
        match self {
            Self::En => "Invalid RTR DLC (0..=8)",
            Self::Zh => "远程帧 RTR DLC 无效（须为 0..=8）",
        }
    }

    pub fn err_invalid_period(self) -> &'static str {
        match self {
            Self::En => "Period must be a positive integer in ms",
            Self::Zh => "周期须为正整数（毫秒）",
        }
    }

    pub fn err_invalid_count(self) -> &'static str {
        match self {
            Self::En => "Count must be empty (unlimited) or a positive integer",
            Self::Zh => "次数须留空（持续）或为正整数",
        }
    }

    pub fn err_edit_running_count(self) -> &'static str {
        match self {
            Self::En => "Stop the job before changing its count",
            Self::Zh => "请先停止任务，再修改发送次数",
        }
    }

    pub fn err_invalid_filter_id(self) -> &'static str {
        match self {
            Self::En => "Invalid filter ID (hex 0..=1FFFFFFF)",
            Self::Zh => "过滤 ID 无效（十六进制 0..=1FFFFFFF）",
        }
    }

    pub fn err_invalid_filter_mask(self) -> &'static str {
        match self {
            Self::En => "Invalid filter mask (hex 0..=1FFFFFFF)",
            Self::Zh => "过滤掩码无效（十六进制 0..=1FFFFFFF）",
        }
    }

    pub fn err_empty_path(self) -> &'static str {
        match self {
            Self::En => "Recording file path cannot be empty",
            Self::Zh => "录制文件路径不能为空",
        }
    }

    pub fn err_fd_not_enabled(self) -> &'static str {
        match self {
            Self::En => "CAN FD is not enabled on this USB channel",
            Self::Zh => "当前 USB 通道未启用 CAN FD",
        }
    }

    pub fn err_listen_only_tx(self) -> &'static str {
        match self {
            Self::En => "Transmission disabled in Listen-Only mode",
            Self::Zh => "只听模式下禁止发送帧",
        }
    }

    pub fn err_channel_not_running(self) -> &'static str {
        match self {
            Self::En => "Channel is not running (check bus state)",
            Self::Zh => "通道未处于运行状态（请检查总线状态）",
        }
    }
}

/// Returns `true` for Chinese locales such as `zh`, `zh_CN.UTF-8`, `zh-Hans-CN`, `zh_TW`.
pub fn is_chinese_locale(locale: &str) -> bool {
    let base = locale.trim().split(['.', '@']).next().unwrap_or_default();
    let primary = base.split(['_', '-']).next().unwrap_or_default();
    primary.eq_ignore_ascii_case("zh") || primary.eq_ignore_ascii_case("zho")
}

/// Complete catalog of static UI strings.
pub struct Text {
    pub app_title: &'static str,
    // Setup screen
    pub setup_title: &'static str,
    pub sources_panel: &'static str,
    pub settings_panel: &'static str,
    pub scanning_sources: &'static str,
    pub no_sources_found: &'static str,
    pub socketcan_system_note: &'static str,
    pub xcan_term_note: &'static str,
    pub xcan_data_rates_note: &'static str,
    pub label_nominal_bitrate: &'static str,
    pub label_data_bitrate: &'static str,
    pub label_sample_point: &'static str,
    pub label_data_sample_point: &'static str,
    pub label_mode: &'static str,
    pub value_classic_off: &'static str,
    pub value_same_as_nominal: &'static str,
    pub mode_normal_long: &'static str,
    pub mode_listen_only_long: &'static str,
    pub mode_normal_badge: &'static str,
    pub mode_listen_only_badge: &'static str,
    pub mode_system_badge: &'static str,
    pub setup_footer: &'static str,
    // Main tabs & views
    pub tab_live: &'static str,
    pub tab_per_id: &'static str,
    pub tab_transmit: &'static str,
    pub col_seq: &'static str,
    pub col_time: &'static str,
    pub col_dir: &'static str,
    pub col_id: &'static str,
    pub col_type: &'static str,
    pub col_flags: &'static str,
    pub col_dlc: &'static str,
    pub col_data: &'static str,
    pub col_count: &'static str,
    pub col_period: &'static str,
    pub col_job_state: &'static str,
    pub col_confirmed: &'static str,
    pub col_error: &'static str,
    // Badges & status
    pub badge_paused: &'static str,
    pub badge_follow: &'static str,
    pub badge_manual_scroll: &'static str,
    pub badge_filter_display_only: &'static str,
    pub label_bus: &'static str,
    pub label_load: &'static str,
    pub label_rec: &'static str,
    pub rec_starting: &'static str,
    pub rec_recording: &'static str,
    pub rec_flushing: &'static str,
    pub rec_unfiltered_tag: &'static str,
    pub loss_prefix: &'static str,
    pub loss_device: &'static str,
    pub loss_overflow: &'static str,
    pub loss_backend: &'static str,
    pub loss_ui_session: &'static str,
    pub loss_recording: &'static str,
    pub loss_jcan_tx: &'static str,
    pub loss_tx_fail: &'static str,
    pub loss_tx_missed_periods: &'static str,
    pub loss_io_err: &'static str,
    pub banner_bus_off: &'static str,
    pub banner_stopped: &'static str,
    pub banner_disconnected: &'static str,
    pub banner_failed: &'static str,
    pub per_id_legend: &'static str,
    pub live_empty: &'static str,
    pub per_id_empty: &'static str,
    pub tx_empty: &'static str,
    pub tx_single_status_label: &'static str,
    pub tx_sending: &'static str,
    pub tx_confirmed: &'static str,
    pub tx_socketcan_confirmation: &'static str,
    pub job_idle: &'static str,
    pub job_running: &'static str,
    pub job_done: &'static str,
    pub job_stopped: &'static str,
    // Footers
    pub session_footer_live: &'static str,
    pub session_footer_per_id: &'static str,
    pub session_footer_tx: &'static str,
    pub session_footer_controls: &'static str,
    // Modals
    pub modal_filter_title: &'static str,
    pub modal_filter_note: &'static str,
    pub field_filter_id: &'static str,
    pub field_filter_mask: &'static str,
    pub field_filter_type: &'static str,
    pub filter_type_any: &'static str,
    pub modal_send_title: &'static str,
    pub modal_periodic_add_title: &'static str,
    pub modal_periodic_edit_title: &'static str,
    pub field_id_hex: &'static str,
    pub field_id_format: &'static str,
    pub field_frame_kind: &'static str,
    pub field_data_hex: &'static str,
    pub field_rtr_dlc: &'static str,
    pub field_period_ms: &'static str,
    pub field_count_opt: &'static str,
    pub field_preview: &'static str,
    pub modal_record_title: &'static str,
    pub modal_record_note: &'static str,
    pub field_format: &'static str,
    pub field_path: &'static str,
    pub modal_overwrite_title: &'static str,
    pub modal_restart_title: &'static str,
    pub modal_restart_body: &'static str,
    pub modal_restart_socketcan_note: &'static str,
    pub modal_start_job_title: &'static str,
    pub modal_help_title: &'static str,
    pub modal_quitting_title: &'static str,
    pub modal_confirm_hint: &'static str,
    pub modal_form_hint: &'static str,
    pub modal_filter_hint: &'static str,
    pub help_body: &'static str,
}

const EN: Text = Text {
    app_title: "X-CAN Analyzer",
    setup_title: "Channel Setup",
    sources_panel: "Sources",
    settings_panel: "Channel Settings",
    scanning_sources: "Scanning CAN sources...",
    no_sources_found: "No CAN sources found. Connect an adapter and press [r] to refresh.",
    socketcan_system_note: "SocketCAN bit timing, CAN FD, listen-only and termination come from the system interface (configure via `ip link set <iface> type can ...`).",
    xcan_term_note: "X-CAN termination: hardware switch on the adapter",
    xcan_data_rates_note: "X-CAN CAN FD data rates: 1 / 2 / 4 / 8 Mbit/s",
    label_nominal_bitrate: "Nominal bitrate",
    label_data_bitrate: "CAN FD data rate",
    label_sample_point: "Sample point (‰)",
    label_data_sample_point: "Data sample pt (‰)",
    label_mode: "Mode",
    value_classic_off: "Off (Classic CAN)",
    value_same_as_nominal: "Same as nominal",
    mode_normal_long: "Normal (ACK enabled)",
    mode_listen_only_long: "Listen-Only (no ACK, TX off)",
    mode_normal_badge: "NORMAL (ACK)",
    mode_listen_only_badge: "LISTEN-ONLY",
    mode_system_badge: "SYSTEM",
    setup_footer: "↑↓:Select  Tab:Settings  ←→/Space:Change  r:Refresh  Enter:Open  ?:Help  q:Quit",
    tab_live: "1:Frames",
    tab_per_id: "2:Per-ID",
    tab_transmit: "3:Transmit",
    col_seq: "#",
    col_time: "Time",
    col_dir: "Dir",
    col_id: "ID",
    col_type: "Type",
    col_flags: "Flags",
    col_dlc: "DLC",
    col_data: "Data",
    col_count: "Count",
    col_period: "Period",
    col_job_state: "State",
    col_confirmed: "Confirmed",
    col_error: "Error",
    badge_paused: "PAUSED",
    badge_follow: "FOLLOW",
    badge_manual_scroll: "SCROLL",
    badge_filter_display_only: "display only; rec=all",
    label_bus: "Bus",
    label_load: "Load",
    label_rec: "Rec",
    rec_starting: "Starting...",
    rec_recording: "REC",
    rec_flushing: "Flushing...",
    rec_unfiltered_tag: "all frames",
    loss_prefix: "LOSS",
    loss_device: "dev",
    loss_overflow: "ovf",
    loss_backend: "backend",
    loss_ui_session: "ui/sess",
    loss_recording: "rec",
    loss_jcan_tx: "jcan-tx",
    loss_tx_fail: "tx-fail",
    loss_tx_missed_periods: "missed-periods",
    loss_io_err: "io-err",
    banner_bus_off: "BUS-OFF: Press [R] to manually restart channel (never auto-restarts)",
    banner_stopped: "CHANNEL STOPPED: Press [R] to restart or [S] to change source",
    banner_disconnected: "ADAPTER DISCONNECTED: Press [S] to pick another source or [q] to quit",
    banner_failed: "CHANNEL ERROR: Press [S] to return to setup or [q] to quit",
    per_id_legend: "Changed bytes marked with * + bold/underline | STD and EXT IDs tracked separately",
    live_empty: "Waiting for CAN frames...",
    per_id_empty: "No CAN IDs observed yet.",
    tx_empty: "No periodic jobs. Press [a] to add a periodic job or [t] for single send.",
    tx_single_status_label: "Last single TX",
    tx_sending: "Sending...",
    tx_confirmed: "Confirmed",
    tx_socketcan_confirmation: "SocketCAN kernel echo (driver on hardware) is weaker than USB.",
    job_idle: "Idle",
    job_running: "Running",
    job_done: "Done",
    job_stopped: "Stopped",
    session_footer_live: "Tab/1-3:View  Space:Pause  f/G:Follow  c:Clear  /:Filter  w:Rec  t:Send",
    session_footer_per_id: "Tab/1-3:View  Space:Pause  c:Clear  /:Filter  w:Rec  t:Send",
    session_footer_tx: "Tab/1-3:View  t:SingleTX  a:AddJob  e:Edit  Enter:Start  x:Stop  d:Del  w:Rec",
    session_footer_controls: "R:Restart  S:Setup  ?:Help  q:Quit",
    modal_filter_title: "Display Filter (ID / Mask)",
    modal_filter_note: "Note: Filters display only. Recording always saves ALL frames.",
    field_filter_id: "ID (hex, empty=clear)",
    field_filter_mask: "Mask (hex, empty=exact)",
    field_filter_type: "ID format",
    filter_type_any: "Any (STD+EXT)",
    modal_send_title: "Single Frame Transmit",
    modal_periodic_add_title: "Add Periodic Job",
    modal_periodic_edit_title: "Edit Periodic Job",
    field_id_hex: "ID (hex)",
    field_id_format: "ID format",
    field_frame_kind: "Frame kind",
    field_data_hex: "Data (hex bytes)",
    field_rtr_dlc: "RTR DLC (0..8)",
    field_period_ms: "Period (ms)",
    field_count_opt: "Count (empty=∞)",
    field_preview: "Preview",
    modal_record_title: "Start Recording",
    modal_record_note: "Note: Recording captures ALL frames (display filter is not applied).",
    field_format: "Format",
    field_path: "File path",
    modal_overwrite_title: "Confirm Overwrite",
    modal_restart_title: "Manual Bus Restart",
    modal_restart_body: "Restart the CAN channel now?\nPending transmissions will be cancelled.",
    modal_restart_socketcan_note: "SocketCAN restart requires system network admin permission and affects the interface system-wide.",
    modal_start_job_title: "Confirm Periodic Send",
    modal_help_title: "Key Reference",
    modal_quitting_title: "Closing Session",
    modal_confirm_hint: "y: Confirm   n/Esc: Cancel",
    modal_form_hint: "↑↓/Tab: Field  ←→: Toggle  Enter: Confirm  Esc: Cancel",
    modal_filter_hint: "↑↓/Tab: Field  ←→: Toggle  Enter: Apply  Ctrl-U: Clear  Esc: Cancel",
    help_body: "Views: Tab or 1 (Frames), 2 (Per-ID), 3 (Transmit)\n\
Live: Space/p Pause (RX/counters/recording keep running), ↑↓/jk/PgUp/PgDn Scroll, f/G Follow newest, c Clear\n\
Filter: / Open ID/mask display filter (does not filter recording)\n\
Record: w Start/stop CSV, JSONL, or candump recording (asks before overwrite)\n\
Transmit: t Single send modal; in TX tab: a Add periodic, e Edit, Enter Start (confirmed), x Stop, d Delete\n\
Control: R Manual bus restart (after Bus-Off/Stop), S Return to channel setup, q / Ctrl-C Quit cleanly",
};

const ZH: Text = Text {
    app_title: "X-CAN 总线分析仪",
    setup_title: "通道配置",
    sources_panel: "数据源列表",
    settings_panel: "通道参数",
    scanning_sources: "正在扫描 CAN 数据源...",
    no_sources_found: "未发现 CAN 数据源。请连接适配器后按 [r] 刷新。",
    socketcan_system_note: "SocketCAN 的比特率、CAN FD、只听模式与终端电阻均由系统接口决定（请使用 `ip link set <接口> type can ...` 配置）。",
    xcan_term_note: "X-CAN 终端电阻：由设备硬件拨码控制",
    xcan_data_rates_note: "X-CAN CAN FD 数据段速率：1 / 2 / 4 / 8 Mbit/s",
    label_nominal_bitrate: "标称比特率",
    label_data_bitrate: "CAN FD 数据速率",
    label_sample_point: "标称采样点 (‰)",
    label_data_sample_point: "数据采样点 (‰)",
    label_mode: "工作模式",
    value_classic_off: "关闭（经典 CAN）",
    value_same_as_nominal: "同标称采样点",
    mode_normal_long: "正常模式（发送 ACK）",
    mode_listen_only_long: "只听模式（不发 ACK，禁止发送）",
    mode_normal_badge: "正常(ACK)",
    mode_listen_only_badge: "只听模式",
    mode_system_badge: "系统配置",
    setup_footer: "↑↓:选择  Tab:切换参数  ←→/空格:调整  r:刷新  Enter:打开  ?:帮助  q:退出",
    tab_live: "1:实时帧",
    tab_per_id: "2:按 ID",
    tab_transmit: "3:发送任务",
    col_seq: "#",
    col_time: "时间",
    col_dir: "方向",
    col_id: "ID",
    col_type: "类型",
    col_flags: "标志",
    col_dlc: "DLC",
    col_data: "数据",
    col_count: "计数",
    col_period: "周期",
    col_job_state: "状态",
    col_confirmed: "已确认",
    col_error: "错误",
    badge_paused: "已暂停",
    badge_follow: "跟随最新",
    badge_manual_scroll: "手动滚动",
    badge_filter_display_only: "仅显示；录制全部",
    label_bus: "总线",
    label_load: "负载",
    label_rec: "录制",
    rec_starting: "启动中...",
    rec_recording: "录制中",
    rec_flushing: "刷盘中...",
    rec_unfiltered_tag: "全部帧",
    loss_prefix: "丢帧/异常",
    loss_device: "设备",
    loss_overflow: "溢出",
    loss_backend: "后端",
    loss_ui_session: "会话/UI",
    loss_recording: "录制",
    loss_jcan_tx: "JCAN发送",
    loss_tx_fail: "发送失败",
    loss_tx_missed_periods: "错过周期",
    loss_io_err: "I/O错误",
    banner_bus_off: "总线关闭 (Bus-Off)：按 [R] 手动重启通道（不会自动恢复）",
    banner_stopped: "通道已停止：按 [R] 重启通道，或按 [S] 切换数据源",
    banner_disconnected: "适配器已拔出：按 [S] 重新选择数据源，或按 [q] 退出",
    banner_failed: "通道故障：按 [S] 返回配置界面，或按 [q] 退出",
    per_id_legend: "变化字节以 * 与粗体下划线标出 | STD 与 EXT ID 独立统计",
    live_empty: "等待接收 CAN 帧...",
    per_id_empty: "暂未收到任何 CAN ID。",
    tx_empty: "暂无周期发送任务。按 [a] 新增周期任务，或按 [t] 单次发送。",
    tx_single_status_label: "最近单次发送",
    tx_sending: "发送中...",
    tx_confirmed: "已确认",
    tx_socketcan_confirmation: "SocketCAN 内核回显由实物驱动报告，弱于直连 USB。",
    job_idle: "就绪",
    job_running: "运行中",
    job_done: "已完成",
    job_stopped: "已停止",
    session_footer_live: "Tab/1-3:视图  空格:暂停  f/G:跟随  c:清空  /:过滤  w:录制  t:发送",
    session_footer_per_id: "Tab/1-3:视图  空格:暂停  c:清空  /:过滤  w:录制  t:发送",
    session_footer_tx: "Tab/1-3:视图  t:单次发送  a:新增周期  e:编辑  Enter:启动  x:停止  d:删除  w:录制",
    session_footer_controls: "R:重启  S:配置  ?:帮助  q:退出",
    modal_filter_title: "显示过滤器 (ID / 掩码)",
    modal_filter_note: "说明：仅过滤界面显示，录制仍保存全部帧。",
    field_filter_id: "ID（十六进制，留空清除）",
    field_filter_mask: "掩码（十六进制，留空精确匹配）",
    field_filter_type: "ID 类型",
    filter_type_any: "全部 (STD+EXT)",
    modal_send_title: "单次发送帧",
    modal_periodic_add_title: "新增周期发送任务",
    modal_periodic_edit_title: "编辑周期发送任务",
    field_id_hex: "ID（十六进制）",
    field_id_format: "ID 类型",
    field_frame_kind: "帧类型",
    field_data_hex: "数据（十六进制字节）",
    field_rtr_dlc: "RTR DLC (0..8)",
    field_period_ms: "周期 (ms)",
    field_count_opt: "次数（留空=持续）",
    field_preview: "帧预览",
    modal_record_title: "开始录制",
    modal_record_note: "说明：录制保存全部帧，不受显示过滤器影响。",
    field_format: "格式",
    field_path: "文件路径",
    modal_overwrite_title: "确认覆盖文件",
    modal_restart_title: "手动重启总线",
    modal_restart_body: "确认立即重启 CAN 通道？\n未完成的发送任务将被取消。",
    modal_restart_socketcan_note: "SocketCAN 重启需要系统网络管理权限，并会影响整个系统接口。",
    modal_start_job_title: "确认启动周期发送",
    modal_help_title: "快捷键说明",
    modal_quitting_title: "正在退出",
    modal_confirm_hint: "y: 确认   n/Esc: 取消",
    modal_form_hint: "↑↓/Tab: 切换项  ←→: 切换值  Enter: 确认  Esc: 取消",
    modal_filter_hint: "↑↓/Tab: 切换项  ←→: 切换值  Enter: 应用  Ctrl-U: 清空  Esc: 取消",
    help_body: "视图切换：Tab 或 1（实时帧）、2（按 ID）、3（发送任务）\n\
实时帧：空格/p 暂停（后台继续收帧、计数与录制），↑↓/jk/PgUp/PgDn 滚动，f/G 跟随最新，c 清空\n\
过滤：/ 设置 ID/掩码显示过滤（不影响录制内容）\n\
录制：w 开始或停止录制（CSV/JSONL/candump，覆盖已有文件前会确认）\n\
发送：t 打开单次发送弹窗；发送页：a 新增周期任务，e 编辑，Enter 确认启动，x 停止，d 删除\n\
控制：R 手动重启总线（Bus-Off/停止后），S 返回通道配置，q / Ctrl-C 安全退出",
};
