#ifndef XCAN_STARTUP_H
#define XCAN_STARTUP_H

#include <stdbool.h>
#include <stdint.h>

typedef struct
{
    uint32_t reset_flags;
    bool     power_on; /* 上电或欠压复位 */
    uint32_t device_id;
    uint32_t option_bytes;
    uint32_t unique_id[3]; /* 96 位 UID */
} platform_reset_info_t;

/**
 * @brief 读取复位标志、器件 ID、唯一 ID 和选项字节，随后清除复位标志。
 * @return 启动时的寄存器快照。
 */
platform_reset_info_t platform_read_reset_info(void);

/** @brief 屏蔽 IRQ，重新装载 MSP，进入板级安全态后停机。 */
_Noreturn void platform_halt(void);

/** @brief 屏蔽 IRQ 并触发 Cortex-M4 系统复位（SCB->AIRCR.SYSRESETREQ）。 */
_Noreturn void platform_system_reset(void);

/** @brief BSP 必须提供无栈、可重复调用的安全态钩子。 */
void bsp_safe_state(void);

/** @brief BSP 必须提供无栈的故障灯钩子，仅在安全态后调用。 */
void bsp_failure_led_on(void);

#endif
