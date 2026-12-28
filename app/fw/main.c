#include "app_health.h"
#include "board_clock.h"
#include "board_io.h"
#include "boot_handoff_if.h"
#include "can_if.h"
#include "can_task.h"
#include "can_timestamp.h"
#include "debounce.h"
#include "fdcan.h"
#include "inject.h"
#include "inject_policy.h"
#include "led_policy.h"
#include "osal_if.h"
#include "platform_clock.h"
#include "startup.h"
#include "uart_log.h"
#include "watchdog_if.h"

#define SYSTEM_PERIOD_MS 10U
#define TERM_STABLE_SAMPLES 3U
#define LOG_PERIOD_MS 1000U
/* 日志只由 system 任务格式化，使用静态缓冲保留任务栈余量。 */
#define LOG_LINE_SIZE 224U

_Static_assert(LOG_LINE_SIZE >= sizeof("uptime_ms=4294967295 dropped=4294967295 term=1"
                                      " stack_free_words=4294967295 can_stack_free_words=4294967295 usb_ready=1"
                                      " can_state=4 fdcan_irq_max_cycles=4294967295"
                                      " fdcan_error_events_lost=4294967295 rx_dropped=4294967295\r\n"),
               "Log buffer must fit the longest status line");

_Static_assert(LOG_LINE_SIZE >= sizeof("boot reset=0x00000000 sysclk_hz=0000000000 source=HSE_PLL_144 dev_id=0x000 optr=0x00000000 starts=4294967295\r\n"),
               "Log buffer must fit the boot line");
_Static_assert(LOG_LINE_SIZE >= sizeof("usb_ready=1 changes=4294967295\r\n"),
               "Log buffer must fit the USB line");

static platform_reset_info_t reset_info;

/**
 * @brief 向日志行追加一个文本字段。
 * @param p_end 当前行尾。
 * @param p_text 以 NUL 结尾的文本。
 * @return 追加后的行尾。
 */
static char * append_text(char * p_end, char const * p_text)
{
    while (*p_text != '\0')
    {
        *p_end++ = *p_text++;
    }
    return p_end;
}

/**
 * @brief 追加 uint32_t 的十进制或十六进制表示。
 * @param p_end 当前行尾。
 * @param value 待输出的数值。
 * @param base 进制，10 或 16。
 * @param width 最少位数，最多 10 位。
 * @return 追加后的行尾。
 */
static char * append_number(char * p_end, uint32_t value, uint32_t base, uint32_t width)
{
    static char const digits[] = "0123456789ABCDEF";
    char reversed[10];
    uint32_t length = 0U;

    do
    {
        reversed[length++] = digits[value % base];
        value /= base;
    } while ((value != 0U) || (length < width));

    while (length != 0U)
    {
        *p_end++ = reversed[--length];
    }
    return p_end;
}

/**
 * @brief 将启动时的硬件快照和时钟配置排入日志。
 * @param p_line 供单条日志格式化使用的缓冲。
 */
static void log_boot(char * p_line)
{
    char * p_end = append_text(p_line, "boot reset=0x");
    p_end = append_number(p_end, reset_info.reset_flags, 16U, 8U);
    p_end = append_text(p_end, " sysclk_hz=");
    p_end = append_number(p_end, platform_clock_hz(), 10U, 1U);
    p_end = append_text(p_end, " source=");
    p_end = append_text(p_end, (board_clock_source() == HSE_PLL_144) ? "HSE_PLL_144" : "HSI_16");
    p_end = append_text(p_end, " dev_id=0x");
    p_end = append_number(p_end, reset_info.device_id, 16U, 3U);
    p_end = append_text(p_end, " optr=0x");
    p_end = append_number(p_end, reset_info.option_bytes, 16U, 8U);
    /* Boot 会先清除复位标志，因此另外记录未确认健康的启动次数，含本次。 */
    p_end = append_text(p_end, " starts=");
    p_end = append_number(p_end, boot_handoff_failures(), 10U, 1U);
    p_end = append_text(p_end, "\r\n");
    (void)uart_log_write(p_line, (uint32_t)(p_end - p_line));
}

/**
 * @brief 记录当前运行状态和两个任务的栈余量。
 * @param p_line 单条日志的格式化缓冲。
 * @param now_ms 当前运行时间。
 * @param closed 终端开关去抖后的状态。
 * @param p_can 当前 CAN 状态。
 */
static void log_status(char * p_line, uint32_t now_ms, bool closed, can_status_t const * p_can)
{
    char * p_end = append_text(p_line, "uptime_ms=");
    p_end = append_number(p_end, now_ms, 10U, 1U);
    p_end = append_text(p_end, " dropped=");
    p_end = append_number(p_end, uart_log_dropped_count(), 10U, 1U);
    p_end = append_text(p_end, " term=");
    *p_end++ = closed ? '1' : '0';
    p_end = append_text(p_end, " stack_free_words=");
    p_end = append_number(p_end, osal_stack_min_free_words(OSAL_TASK_SYSTEM), 10U, 1U);
    p_end = append_text(p_end, " can_stack_free_words=");
    p_end = append_number(p_end, osal_stack_min_free_words(OSAL_TASK_CAN), 10U, 1U);

    can_task_usb_state_t usb;
    can_task_usb_state(&usb);
    p_end = append_text(p_end, " usb_ready=");
    *p_end++ = usb.ready ? '1' : '0';
    p_end = append_text(p_end, " can_state=");
    p_end = append_number(p_end, (uint32_t)p_can->state, 10U, 1U);
    p_end = append_text(p_end, " fdcan_irq_max_cycles=");
    p_end = append_number(p_end, fdcan_irq_max_cycles(), 10U, 1U);
    p_end = append_text(p_end, " fdcan_error_events_lost=");
    p_end = append_number(p_end, fdcan_error_events_lost(), 10U, 1U);
    p_end = append_text(p_end, " rx_dropped=");
    p_end = append_number(p_end, p_can->rx_dropped, 10U, 1U);
    p_end = append_text(p_end, "\r\n");
    (void)uart_log_write(p_line, (uint32_t)(p_end - p_line));
}

/** @brief USB 可用状态变化时记录一行；10 ms 内的多次变化合并，但计数可见。 */
static void log_usb_change(char * p_line, uint32_t * p_logged_changes)
{
    can_task_usb_state_t usb;

    can_task_usb_state(&usb);
    if (usb.changes == *p_logged_changes)
    {
        return;
    }
    *p_logged_changes = usb.changes;

    char * p_end = append_text(p_line, "usb_ready=");
    *p_end++ = usb.ready ? '1' : '0';
    p_end = append_text(p_end, " changes=");
    p_end = append_number(p_end, usb.changes, 10U, 1U);
    p_end = append_text(p_end, "\r\n");
    (void)uart_log_write(p_line, (uint32_t)(p_end - p_line));
}

/**
 * @brief 周期更新灯和终端状态，终端变化立即记录，每秒另记运行状态。
 * @param p_argument 任务参数，本任务不使用。
 */
static void system_task(void * p_argument)
{
    (void)p_argument;
    static char line[LOG_LINE_SIZE];
    debounce_t termination;
    led_policy_t leds;
    app_health_t app_health;
    bool const clock_fault = board_clock_source() == HSI_16;
    led_policy_input_t health = { .clock_fault = clock_fault };
    uint32_t usb_changes = 0U;
    bool usb_failure_logged = false;
    bool can_failure_logged = false;
    uint32_t release_ms = osal_uptime_ms();
    uint32_t last_log_ms = release_ms;

    (void)debounce_init(&termination, board_termination_closed(), TERM_STABLE_SAMPLES);
    led_policy_init(&leds, release_ms);
    app_health_init(&app_health);
    led_policy_update(&leds, release_ms, &health);
    log_boot(line);
    for (;;)
    {
        osal_delay_until(&release_ms, SYSTEM_PERIOD_MS);
        uint32_t now_ms = osal_uptime_ms();
        /* 跳过错过的周期点，避免用同一时刻的读数补采样。 */
        uint32_t missed_ms = now_ms - release_ms;
        release_ms += missed_ms - (missed_ms % SYSTEM_PERIOD_MS);

        can_task_usb_state_t usb;
        can_task_usb_state(&usb);
        if (usb.init_failed && !usb_failure_logged)
        {
            usb_failure_logged = uart_log_write("usb_init_failed\r\n", sizeof("usb_init_failed\r\n") - 1U);
        }
        bool const can_failed = can_task_init_failed();
        if (can_failed && !can_failure_logged)
        {
            can_failure_logged = uart_log_write("can_init_failed\r\n", sizeof("can_init_failed\r\n") - 1U);
        }

        app_health_action_t const action = app_health_update(&app_health, &(app_health_input_t){
            .now_ms = now_ms,
            .can_heartbeat = can_task_heartbeat(),
            .clock_fault = clock_fault,
            .usb_init_ok = usb.init_ok,
            .usb_init_failed = usb.init_failed,
            .can_init_failed = can_failed,
        });
        if (action.feed_watchdog)
        {
            watchdog_feed();
        }
        if (action.confirm_health)
        {
            /* 与 can_task 的 ENTER_BOOT 交接互斥，防止并发改写备份寄存器。 */
            osal_critical_enter();
            boot_handoff_set_failures(0U);
            osal_critical_exit();
        }

        can_status_t can;
        can_get_status(&can);
        health.clock_fault = clock_fault || usb.init_failed || can_failed;
        health.can_error = (can.state == CAN_STATE_BUS_OFF) || (can.state == CAN_STATE_ERROR_PASSIVE);
        can_task_take_activity(&health.rx_activity, &health.tx_activity);
        led_policy_update(&leds, now_ms, &health);
        if (debounce_update(&termination, board_termination_closed()))
        {
            char * p_end = append_text(line, "term_changed=");
            *p_end++ = debounce_state(&termination) ? '1' : '0';
            p_end = append_text(p_end, "\r\n");
            (void)uart_log_write(line, (uint32_t)(p_end - line));
        }
        log_usb_change(line, &usb_changes);
        can_task_publish_health(&(can_task_health_t){
            .uptime_ms = now_ms,
            .log_dropped = uart_log_dropped_count(),
            .termination_on = debounce_state(&termination),
        });

        uint32_t since_log_ms = release_ms - last_log_ms;
        if (since_log_ms >= LOG_PERIOD_MS)
        {
            last_log_ms += since_log_ms - (since_log_ms % LOG_PERIOD_MS);
            log_status(line, now_ms, debounce_state(&termination), &can);
        }
    }
}

int main(void)
{
    reset_info = platform_read_reset_info();
    board_clock_init();
    board_io_init();
    boot_handoff_init();
    uart_log_init(platform_clock_hz());
    can_timestamp_init(platform_clock_hz());
    inject_init();
    inject_policy_init();
    /* 时钟降级时 USB 保持关闭，其余功能照常运行。 */
    can_task_create(reset_info.unique_id, board_clock_source() == HSE_PLL_144);
    osal_task_create(OSAL_TASK_SYSTEM, system_task);
    osal_start();
}
