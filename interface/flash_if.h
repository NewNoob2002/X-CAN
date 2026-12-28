#ifndef XCAN_FLASH_IF_H
#define XCAN_FLASH_IF_H

#include <stdbool.h>
#include <stdint.h>

#define FLASH_PAGE_SIZE         2048U
/* 编程粒度与对齐要求（RM0440：64 位双字）。 */
#define FLASH_PROGRAM_UNIT      8U

/* 分区与 docs/ARCHITECTURE.md D2、platform/stm32g431/linker/ 一致。 */
#define FLASH_BOOT_BASE         0x08000000U
#define FLASH_BOOT_SIZE         0x0000C000U
#define FLASH_APP_BASE          0x0800C000U
#define FLASH_APP_SIZE          0x00013000U
#define FLASH_CONFIG_BASE       0x0801F000U
#define FLASH_CONFIG_PAGE_COUNT 2U
#define FLASH_END               0x08020000U

_Static_assert(FLASH_BOOT_BASE + FLASH_BOOT_SIZE == FLASH_APP_BASE, "Boot 与 App 分区不连续");
_Static_assert(FLASH_APP_BASE + FLASH_APP_SIZE == FLASH_CONFIG_BASE, "App 与配置分区不连续");
_Static_assert(FLASH_CONFIG_BASE + (FLASH_CONFIG_PAGE_COUNT * FLASH_PAGE_SIZE) == FLASH_END, "配置分区越界");

/**
 * @brief 复制 Flash 内容，仅由 Boot 主循环调用。
 *
 * 编程或擦除中断电会留下双位 ECC 错误，读到时硬件触发 NMI。实现必须接住该 NMI 并返回 false，
 * 不得停机，否则断电后的设备无法再升级。
 *
 * @return 地址越界，或范围内出现双位 ECC 错误时返回 false，此时 p_data 内容无效。
 */
bool flash_read(uint32_t address, void * p_data, uint32_t length);

/**
 * @brief 擦除一页并确认全为 0xFF。最长约 25 ms，期间 CPU 停止取指，中断一并延迟。
 * @param address 页首地址，只允许 App 区和配置区。
 */
bool flash_erase_page(uint32_t address);

/**
 * @brief 编程并回读比较。目标须已擦除，只允许 App 区和配置区。
 * @param address 按 FLASH_PROGRAM_UNIT 对齐。
 * @param length 非零且为 FLASH_PROGRAM_UNIT 的倍数。
 */
bool flash_program(uint32_t address, void const * p_data, uint32_t length);

/**
 * @brief 登记擦除和编程前后各调用一次的函数。擦写时 CPU 停止取指，供外设驱动避开这段停顿。
 *        未登记时不调用。仅在初始化时由 Boot 主循环调用。
 * @param begin 擦写即将开始，可以有界等待。
 * @param end 擦写已经结束，无论成败。
 */
void flash_set_stall_hooks(void (*begin)(void), void (*end)(void));

#endif
