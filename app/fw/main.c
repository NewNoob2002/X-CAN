#include "board_clock.h"
#include "board_io.h"
#include "debounce.h"
#include "led_policy.h"
#include "osal_if.h"
#include "platform_clock.h"
#include "startup.h"
#include "uart_log.h"

#define SYSTEM_PERIOD_MS 10U
#define TERM_STABLE_SAMPLES 3U
#define LOG_PERIOD_MS 1000U
#define LOG_LINE_SIZE sizeof("boot reset=0x00000000 sysclk_hz=0000000000 source=HSE_PLL_144 dev_id=0x000 optr=0x00000000\r\n")

_Static_assert(LOG_LINE_SIZE >= sizeof("uptime_ms=4294967295 dropped=4294967295 term=1 stack_free_words=4294967295\r\n"),
               "Log buffer must fit the longest status line");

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
    p_end = append_text(p_end, "\r\n");
    (void)uart_log_write(p_line, (uint32_t)(p_end - p_line));
}

/**
 * @brief 记录当前运行状态和系统任务的栈余量。
 * @param p_line 单条日志的格式化缓冲。
 * @param now_ms 当前运行时间。
 * @param closed 终端开关去抖后的状态。
 */
static void log_status(char * p_line, uint32_t now_ms, bool closed)
{
    char * p_end = append_text(p_line, "uptime_ms=");
    p_end = append_number(p_end, now_ms, 10U, 1U);
    p_end = append_text(p_end, " dropped=");
    p_end = append_number(p_end, uart_log_dropped_count(), 10U, 1U);
    p_end = append_text(p_end, " term=");
    *p_end++ = closed ? '1' : '0';
    p_end = append_text(p_end, " stack_free_words=");
    p_end = append_number(p_end, osal_stack_min_free_words(), 10U, 1U);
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
    char line[LOG_LINE_SIZE];
    debounce_t termination;
    led_policy_t leds;
    led_policy_input_t const health = {.clock_fault = (board_clock_source() == HSI_16)};
    uint32_t release_ms = osal_uptime_ms();
    uint32_t last_log_ms = release_ms;

    (void)debounce_init(&termination, board_termination_closed(), TERM_STABLE_SAMPLES);
    led_policy_init(&leds, release_ms);
    led_policy_update(&leds, release_ms, &health);
    log_boot(line);
    for (;;)
    {
        osal_delay_until(&release_ms, SYSTEM_PERIOD_MS);
        uint32_t now_ms = osal_uptime_ms();
        /* 跳过错过的周期点，避免用同一时刻的读数补采样。 */
        uint32_t missed_ms = now_ms - release_ms;
        release_ms += missed_ms - (missed_ms % SYSTEM_PERIOD_MS);
        led_policy_update(&leds, now_ms, &health);
        if (debounce_update(&termination, board_termination_closed()))
        {
            char * p_end = append_text(line, "term_changed=");
            *p_end++ = debounce_state(&termination) ? '1' : '0';
            p_end = append_text(p_end, "\r\n");
            (void)uart_log_write(line, (uint32_t)(p_end - line));
        }

        uint32_t since_log_ms = release_ms - last_log_ms;
        if (since_log_ms >= LOG_PERIOD_MS)
        {
            last_log_ms += since_log_ms - (since_log_ms % LOG_PERIOD_MS);
            log_status(line, now_ms, debounce_state(&termination));
        }
    }
}

int main(void)
{
    reset_info = platform_read_reset_info();
    board_clock_init();
    board_io_init();
    uart_log_init(platform_clock_hz());
    osal_start(system_task);
}
