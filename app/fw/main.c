#include "board_clock.h"
#include "board_io.h"
#include "led_if.h"
#include "osal_if.h"
#include "platform_clock.h"
#include "startup.h"
#include "uart_log.h"

#define LOG_INTERVAL_TICKS 1000U
/* 启动行最长，模板含十位十进制频率与完整的寄存器十六进制字段。 */
#define LOG_LINE_SIZE sizeof("boot reset=0x00000000 sysclk_hz=0000000000 source=HSE_PLL_144 dev_id=0x000 optr=0x00000000\r\n")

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
 * @brief 每秒翻转状态灯并记录运行时间、日志丢弃数和拨杆原始电平。
 * @param p_argument 任务参数，本任务不使用。
 */
static void system_task(void * p_argument)
{
    (void)p_argument;
    char line[LOG_LINE_SIZE];
    bool status_on = false;

    log_boot(line);
    for (;;)
    {
        osal_delay_ticks(LOG_INTERVAL_TICKS);
        status_on = !status_on;
        led_set(LED_STATUS, status_on);

        char * p_end = append_text(line, "uptime_ms=");
        p_end = append_number(p_end, osal_uptime_ms(), 10U, 1U);
        p_end = append_text(p_end, " dropped=");
        p_end = append_number(p_end, uart_log_dropped_count(), 10U, 1U);
        p_end = append_text(p_end, " term=");
        *p_end++ = board_termination_closed() ? '1' : '0';
        p_end = append_text(p_end, "\r\n");
        (void)uart_log_write(line, (uint32_t)(p_end - line));
    }
}

int main(void)
{
    reset_info = platform_read_reset_info();
    board_clock_init();
    board_io_init();
    led_set(LED_ERROR, board_clock_source() == HSI_16);
    uart_log_init(platform_clock_hz());
    osal_start(system_task);
}
